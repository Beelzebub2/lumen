//! Linked PCs (`/link`): after the handshake (see lumen-link), the phone sends its notifications, what is
//! copied on it, its battery and Do Not Disturb, and takes the PC's copies, its answers to notifications and
//! its request to ring. Each PC first says what it wants; settings on the phone decide what may go at all.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use jni::objects::{JBooleanArray, JByteArray, JClass, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint, jlong};
use jni::JNIEnv;
use lumen_link::door::Door;
use lumen_link::message::{features, Clip, Look, Wants};
use lumen_link::{Action, Hand, Hello, LinkError, Message, PhoneHandshake, Status};
use tokio::sync::{broadcast, mpsc};
use lumen_link::secure::v2::Transport;
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::core::{self, Core, LinkedPc, Out};
use crate::jvm;
use crate::privacy::{self, Posted};
use crate::server::Socket;
use crate::signal::now_ms;
use crate::speaker;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long text shared while no PC is linked waits for one.
const SHARED_WAITS: Duration = Duration::from_secs(30);

static NEXT_LINK: AtomicU64 = AtomicU64::new(1);

pub async fn serve(mut ws: Socket, remote: SocketAddr, core: &'static Core) {
    let settings = core.store.get();
    if !settings.link {
        let _ = send_hand(&mut ws, &Hand::Error { code: lumen_link::secure::codes::OFF.into() }).await;
        let _ = ws.close(None).await;
        return;
    }
    let (handshake, challenge) = PhoneHandshake::start(&settings.id);
    if send_hand(&mut ws, &challenge).await.is_err() {
        return;
    }
    let hello = match tokio::time::timeout(HANDSHAKE_TIMEOUT, ws.next()).await {
        Ok(Some(Ok(Frame::Text(text)))) => serde_json::from_str::<Hand>(text.as_str()).ok(),
        _ => None,
    };
    let Some(hello) = hello else { return };
    let key_for = |pc: &str| settings.pcs.iter().find(|saved| saved.id == pc).and_then(|saved| saved.link_key());
    let (pc_id, ok, session) = match handshake.finish(&hello, key_for) {
        Ok(done) => done,
        Err(refusal) => {
            log::info!("Link from {} refused: {refusal:?}", remote.ip());
            let _ = send_hand(&mut ws, &refusal).await;
            let _ = ws.close(None).await;
            return;
        }
    };
    if send_hand(&mut ws, &ok).await.is_err() {
        return;
    }
    let Some(key) = key_for(&pc_id) else { return };
    exchange(ws, core, pc_id, key, Transport::Lan(session), None).await;
}

pub(crate) async fn exchange(mut ws: Socket, core: &'static Core, pc_id: String, key: [u8;32], mut session: Transport, door: Option<(String, Door)>) {
    let remote = session.remote();
    let mut network = core.network.subscribe();
    let mut lan = core.lan_changed.subscribe();
    let changes = core.watch_settings();
    if remote && core.state().linked.iter().any(|p| p.pc == pc_id && !p.remote) { return; }
    let name = core.store.update(|settings| {
        if !settings.link || (remote && !settings.relays.get(&pc_id).is_some_and(|r| r.enabled)) { return None; }
        let saved = settings.pcs.iter_mut().find(|saved| saved.id == pc_id)?;
        if saved.link_key() != Some(key) { return None; }
        saved.last_seen_at = now_ms();
        Some(saved.name.clone())
    });
    let Some(name) = name else { return };
    let id = NEXT_LINK.fetch_add(1, Ordering::Relaxed);
    let linked = LinkedPc { link: id, pc: pc_id.clone(), name: name.clone(), plays: false, copies: false, pictures: false, joins: false, remote };
    core.change(|state| state.linked.push(linked));
    if !remote { core.lan_changed.send_modify(|n| *n += 1); }
    log::info!("Linked to {name}");

    let mut out = core.link_out.subscribe();
    let mut link = Link { id, session: &mut session, ws: &mut ws, pc: pc_id, name: name.clone(), wants: Wants::default(), icons_sent: BTreeSet::new(), door, screen: None };
    let peer = link.pc.clone();
    let promoted = async {
        while lan.changed().await.is_ok() {
            if core.state().linked.iter().any(|p| p.pc == peer && !p.remote) { break; }
        }
    };
    let result = tokio::select! {
        result = link.run(core, &mut out, key, changes) => result,
        _ = network.changed() => Ok(()),
        _ = promoted, if remote => Ok(()),
        _ = tokio::time::sleep(lumen_link::secure::v2::LIFETIME), if remote => Ok(()),
    };
    if let Err(error) = result {
        log::info!("Link to {name} ended: {error}");
    }
    core.change(|state| state.linked.retain(|linked| linked.link != id));
    speaker::lost(core, id);
    if !remote { core.lan_changed.send_modify(|n| *n += 1); }
    let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
}

struct Link<'a> {
    id: u64,
    session: &'a mut Transport,
    ws: &'a mut Socket,
    /// The saved PC's ID.
    pc: String,
    name: String,
    wants: Wants,
    /// Apps whose icon this PC has.
    icons_sent: BTreeSet<String>,
    /// The relay's way for video, on a remote link.
    door: Option<(String, Door)>,
    /// This PC watches the screen over this link: what it says goes here.
    screen: Option<mpsc::Sender<serde_json::Value>>,
}

/// What Android says about the screen, as it is turned now.
#[derive(serde::Deserialize)]
struct Turned {
    /// Quarter turns from how the device is held upright, as `Display.getRotation` counts them.
    turn: u32,
    #[serde(flatten)]
    look: Look,
}

/// What this phone looks like, as Android tells it.
pub fn look() -> Option<Look> {
    jvm::call_string("look", "()Ljava/lang/String;", &[]).and_then(|look| upright(&look))
}

/// The phone's look as the PC draws it: turned back upright.
fn upright(json: &str) -> Option<Look> {
    let Turned { turn, mut look } = serde_json::from_str(json).ok()?;
    let (across, down) = (look.width, look.height);
    let back = |[left, top, right, bottom]: [u32; 4]| match turn {
        1 => [down.saturating_sub(bottom), left, down.saturating_sub(top), right],
        2 => [across.saturating_sub(right), down.saturating_sub(bottom), across.saturating_sub(left), down.saturating_sub(top)],
        3 => [top, across.saturating_sub(right), bottom, across.saturating_sub(left)],
        _ => [left, top, right, bottom],
    };
    look.cutouts = look.cutouts.iter().copied().map(back).collect();
    if turn % 2 == 1 {
        (look.width, look.height) = (down, across);
    }
    Some(look)
}

impl Link<'_> {
    async fn run(&mut self, core: &'static Core, out: &mut broadcast::Receiver<Out>, key: [u8;32], mut changes: tokio::sync::watch::Receiver<u64>) -> Result<(), String> {
        let settings = core.store.get();
        let mut can = vec![features::NOTIFICATIONS, features::CLIPBOARD, features::PICTURES, features::STATUS, features::REMOTE];
        if settings.ring {
            can.push(features::RING);
        }
        if settings.speaker {
            can.extend([features::SPEAKER, features::SURROUND]);
        }
        if self.door.is_some() {
            can.push(features::SCREEN);
        }
        let hello = Hello {
            name: core.name.clone(),
            model: jvm::call_string("model", "()Ljava/lang/String;", &[]).unwrap_or_default(),
            system: jvm::call_string("system", "()Ljava/lang/String;", &[]).unwrap_or_default(),
            app: env!("CARGO_PKG_VERSION").into(),
            features: can.into_iter().map(String::from).collect(),
            look: look(),
        };
        self.send(&Message::Hello(hello)).await?;
        let mut heard = Instant::now();
        let remote = self.session.remote();
        let mut last_ping = Instant::now();
        loop {
            let idle = remote && !core.link_state_mut(|s| s.status.is_some_and(|s| s.charging)) && core.state().speaker.is_none();
            let interval = if idle { Duration::from_secs(50) } else { lumen_link::PING_AFTER };
            tokio::select! {
                frame = self.ws.next() => {
                    heard = Instant::now();
                    let bytes = match frame {
                        Some(Ok(Frame::Binary(bytes))) => bytes,
                        Some(Ok(Frame::Close(_))) | None => return Ok(()),
                        Some(Err(error)) => return Err(error.to_string()),
                        Some(Ok(_)) => continue,
                    };
                    let message = self.session.open(&bytes).map_err(|error| error.to_string())?;
                    self.take(message, core).await?;
                }
                message = out.recv() => match message {
                    Ok(message) => self.pass(message, core).await?,
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                },
                Ok(()) = changes.changed() => {
                    // Link turned off, or this PC forgotten: the link ends now.
                    let settings = core.store.get();
                    if !settings.link || !settings.pcs.iter().any(|saved| saved.id == self.pc && saved.link_key() == Some(key))
                        || (remote && !settings.relays.get(&self.pc).is_some_and(|d| d.enabled)) {
                        speaker::stopped(core, self.id);
                        return Ok(());
                    }
                    if !settings.speaker && core.state().speaker.is_some_and(|speaker| speaker.pc == self.pc) {
                        speaker::stop(core);
                    }
                }
                _ = tokio::time::sleep_until((last_ping + interval).into()) => {
                    last_ping = Instant::now();
                    let limit = if remote { Duration::from_secs(115) } else { lumen_link::SILENT_FOR };
                    if heard.elapsed() > limit {
                        return Err("the PC went quiet".into());
                    }
                    if !core.store.get().link {
                        return Ok(());
                    }
                    self.send(&Message::Ping).await?;
                }
            }
        }
    }

    /// What the PC sent.
    async fn take(&mut self, message: Message, core: &'static Core) -> Result<(), String> {
        let settings = core.store.get();
        match message {
            Message::Wants(wants) => {
                let first = self.wants == Wants::default();
                self.wants = wants;
                self.know(core, |linked| linked.copies = wants.clipboard);
                if first && wants.status && settings.status {
                    if let Some(status) = core.link_state().status {
                        self.send(&Message::Status(status)).await?;
                    }
                }
                if first && wants.clipboard {
                    let shared = core.link_state_mut(|state| state.shared.take());
                    if let Some((when, text)) = shared.filter(|(when, _)| when.elapsed() < SHARED_WAITS) {
                        log::info!("Sending text shared {} s ago", when.elapsed().as_secs());
                        self.send(&Message::Clip(Clip::text(text, false))).await?;
                    }
                }
            }
            Message::Clip(clip) if settings.clipboard => set_clip(core, &clip, &self.name),
            Message::Dismiss { key } if settings.notifications => {
                with_strings("dismiss", &[&key], &[]);
            }
            Message::Act { key, action, reply } if settings.notifications => {
                let index = action.parse::<i32>().unwrap_or(-1);
                with_strings("act", &[&key, reply.as_deref().unwrap_or("")], &[JValue::Int(index), JValue::Bool(reply.is_some() as u8)]);
            }
            Message::Open { key } if settings.notifications => {
                with_strings("open", &[&key], &[]);
            }
            Message::Ring { on } if settings.ring || !on => {
                jvm::call("ring", "(Z)V", &[JValue::Bool(on as u8)]);
            }
            Message::Hello(hello) => {
                self.know(core, |linked| {
                    linked.plays = hello.can(features::SPEAKER);
                    linked.pictures = hello.can(features::PICTURES);
                    linked.joins = hello.can(features::REMOTE);
                });
                crate::remote::hand_over(core, &self.pc);
            }
            Message::Speaker { on: true } => {
                if !speaker::start(core, self.id, &self.pc, &self.name) {
                    self.send(&Message::Speaker { on: false }).await?;
                }
            }
            Message::Speaker { on: false } => speaker::stopped(core, self.id),
            Message::Opus { data, channels } => speaker::push(self.id, channels, &data),
            Message::Sound { data, channels } => {
                if let Some(packet) = lumen_link::message::base64::decode(&data) {
                    speaker::push(self.id, channels, &packet);
                }
            }
            // The person turned on Remote Link on the PC. Never taken through a server.
            Message::Remote { server, code } if !self.session.remote() => {
                crate::remote::join(core, self.pc.clone(), server, code);
            }
            Message::Screen { data } => {
                if let (Some(door), true) = (&self.door, data["type"] == "hello") {
                    // A new hello ends the session before it, whose messages stop here.
                    let (say, said) = mpsc::channel(64);
                    self.screen = Some(say);
                    tokio::spawn(crate::signal::away(core, self.pc.clone(), self.name.clone(), door.clone(), said));
                } else if let Some(screen) = &self.screen {
                    let _ = screen.try_send(data);
                }
            }
            Message::Ping => self.send(&Message::Pong).await?,
            _ => {}
        }
        Ok(())
    }

    /// Notes what this PC can do or wants, for the rest of the app.
    fn know(&self, core: &Core, note: impl FnOnce(&mut LinkedPc)) {
        core.change(|state| {
            if let Some(linked) = state.linked.iter_mut().find(|linked| linked.link == self.id) {
                note(linked);
            }
        });
    }

    fn takes_pictures(&self, core: &Core) -> bool {
        core.state().linked.iter().any(|linked| linked.link == self.id && linked.pictures)
    }

    /// Something from the phone: sent if this PC wants it and the settings let it go.
    async fn pass(&mut self, out: Out, core: &'static Core) -> Result<(), String> {
        let settings = core.store.get();
        let Out { message, shared, to } = out;
        if to.is_some_and(|pc| pc != self.pc) {
            return Ok(());
        }
        match message {
            Message::Speaker { .. } => self.send(&message).await,
            Message::Screen { .. } if self.door.is_some() => self.send(&message).await,
            Message::Notification(mut notification) => {
                if !(self.wants.notifications && settings.notifications) {
                    return Ok(());
                }
                if self.icons_sent.insert(notification.app.clone()) {
                    notification.icon = core.link_state().icons.get(&notification.app).cloned();
                }
                self.send(&Message::Notification(notification)).await
            }
            Message::NotificationRemoved { .. } if self.wants.notifications && settings.notifications => self.send(&message).await,
            Message::Status(_) if self.wants.status && settings.status => self.send(&message).await,
            Message::Clip(ref clip) if clip.picture.is_some() && !self.takes_pictures(core) => Ok(()),
            Message::Clip(_) if self.wants.clipboard && (settings.clipboard || shared) => self.send(&message).await,
            _ => Ok(()),
        }
    }

    async fn send(&mut self, message: &Message) -> Result<(), String> {
        let frame = match self.session.seal(message) {
            Ok(frame) => frame,
            // The relay takes smaller messages than the local network does: a large copied picture stays here.
            Err(LinkError::TooBig) => {
                log::info!("Left out a message that is too large to send");
                return Ok(());
            }
            Err(error) => return Err(error.to_string()),
        };
        tokio::time::timeout(Duration::from_secs(10), self.ws.send(Frame::binary(frame)))
            .await.map_err(|_| "Link send timed out".to_string())?.map_err(|error| error.to_string())
    }
}

async fn send_hand(ws: &mut Socket, hand: &Hand) -> Result<(), String> {
    let text = serde_json::to_string(hand).map_err(|error| error.to_string())?;
    ws.send(Frame::text(text)).await.map_err(|error| error.to_string())
}

/// Calls a Bridge method that takes the given strings, then the other arguments, and returns nothing.
fn with_strings(method: &str, texts: &[&str], rest: &[JValue]) {
    let signature = match (method, texts.len()) {
        ("act", _) => "(Ljava/lang/String;Ljava/lang/String;IZ)V",
        (_, 1) => "(Ljava/lang/String;)V",
        _ => "(Ljava/lang/String;Ljava/lang/String;)V",
    };
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let strings = texts.iter().map(|text| env.new_string(text)).collect::<Result<Vec<_>, _>>()?;
        let mut args: Vec<JValue> = strings.iter().map(|string| JValue::Object(string)).collect();
        args.extend_from_slice(rest);
        env.call_static_method(class, method, signature, &args)?;
        Ok(())
    });
}

/// Puts what a PC copied on the phone's clipboard.
fn set_clip(core: &Core, clip: &Clip, pc: &str) {
    if let Some(file) = clip.picture_file() {
        jvm::with_env(|env| {
            let class = jvm::bridge(env)?;
            let (file, pc) = (env.byte_array_from_slice(&file)?, env.new_string(pc)?);
            let args = [JValue::Object(&file), JValue::Bool(clip.sensitive as u8), JValue::Object(&pc)];
            env.call_static_method(class, "setPicture", "([BZLjava/lang/String;)V", &args)?;
            Ok(())
        });
        return;
    }
    if clip.text.is_empty() || clip.text.len() > lumen_link::MAX_MESSAGE {
        return;
    }
    core.link_state_mut(|state| state.from_pc = Some(clip.text.clone()));
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let (text, pc) = (env.new_string(&clip.text)?, env.new_string(pc)?);
        let args = [JValue::Object(&text), JValue::Bool(clip.sensitive as u8), JValue::Object(&pc)];
        env.call_static_method(class, "setClip", "(Ljava/lang/String;ZLjava/lang/String;)V", &args)?;
        Ok(())
    });
}

/// The linked PCs that get what is copied on this phone now, by name.
fn copies_go_to(core: &Core, picture: bool) -> Vec<String> {
    let settings = core.store.get();
    if !(settings.link && settings.clipboard) {
        return Vec::new();
    }
    core.state().linked.into_iter().filter(|linked| linked.copies && (linked.pictures || !picture)).map(|linked| linked.name).collect()
}

/// Tells mDNS where this phone listens, so PCs find it.
pub fn announce(core: &Core, port: u16) {
    let id = core.store.get().id;
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let (name, id) = (env.new_string(&core.name)?, env.new_string(&id)?);
        env.call_static_method(class, "announce", "(ILjava/lang/String;Ljava/lang/String;)V", &[JValue::Int(port as i32), JValue::Object(&name), JValue::Object(&id)])?;
        Ok(())
    });
}

fn string(env: &mut JNIEnv, value: &JString) -> String {
    if value.is_null() {
        return String::new();
    }
    env.get_string(value).map(Into::into).unwrap_or_default()
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
extern "system" fn Java_dev_lumen_screencast_Bridge_notificationPosted(
    mut env: JNIEnv,
    _class: JClass,
    key: JString,
    app: JString,
    app_name: JString,
    title: JString,
    text: JString,
    time: jlong,
    private: jboolean,
    silent: jboolean,
    ongoing: jboolean,
    action_titles: JObjectArray,
    action_replies: JBooleanArray,
    icon: JByteArray,
) {
    let Some(core) = core::get() else { return };
    let mut actions = Vec::new();
    let count = env.get_array_length(&action_titles).unwrap_or(0);
    let mut replies = vec![0u8; count.max(0) as usize];
    if count > 0 {
        let _ = env.get_boolean_array_region(&action_replies, 0, &mut replies);
    }
    for index in 0..count {
        let Ok(title) = env.get_object_array_element(&action_titles, index) else { continue };
        let title = string(&mut env, &JString::from(title));
        actions.push(Action { id: index.to_string(), title, reply: replies[index as usize] != 0 });
    }
    let posted = Posted {
        key: string(&mut env, &key),
        app: string(&mut env, &app),
        app_name: string(&mut env, &app_name),
        title: string(&mut env, &title),
        text: string(&mut env, &text),
        time: time.max(0) as u64,
        private: private != 0,
        silent: silent != 0,
        ongoing: ongoing != 0,
        actions,
    };
    if !icon.is_null() {
        if let Ok(png) = env.convert_byte_array(&icon) {
            let encoded = lumen_link::message::base64::encode(&png);
            core.link_state_mut(|state| {
                state.icons.insert(posted.app.clone(), encoded);
            });
        }
    }
    if !posted.ongoing && !privacy::is_own(&posted.app) {
        let remembered = core.store.update(|settings| settings.remember_app(&posted.app, &posted.app_name));
        if remembered {
            core.notify();
        }
    }
    if let Some(notification) = privacy::shape(posted, &core.store.get()) {
        let _ = core.link_out.send(Out::new(Message::Notification(notification)));
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_notificationRemoved(mut env: JNIEnv, _class: JClass, key: JString) {
    let Some(core) = core::get() else { return };
    let key = string(&mut env, &key);
    let _ = core.link_out.send(Out::new(Message::NotificationRemoved { key }));
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_status(_env: JNIEnv, _class: JClass, battery: jint, charging: jboolean, dnd: jboolean) {
    let Some(core) = core::get() else { return };
    let status = Status { battery: (0..=100).contains(&battery).then_some(battery as u8), charging: charging != 0, dnd: dnd != 0 };
    let changed = core.link_state_mut(|state| {
        let changed = state.status != Some(status);
        state.status = Some(status);
        changed
    });
    if changed {
        let _ = core.link_out.send(Out::new(Message::Status(status)));
        core.notify();
    }
}

/// Whether a copy made now would go to a PC: 0 when not, 1 unless an app marked it sensitive, 2 in any case. Lumen
/// leaves the clipboard alone otherwise.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_clipWanted(_env: JNIEnv, _class: JClass) -> jint {
    match core::get() {
        Some(core) if !copies_go_to(core, false).is_empty() => 2 - core.store.get().clipboard_skip_sensitive as jint,
        _ => 0,
    }
}

/// Sends what was copied on this phone: a text, or a picture's file. Returns the names of the PCs it went to, or
/// null when it went nowhere.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_clipCopied<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    text: JString<'a>,
    picture: JByteArray<'a>,
    sensitive: jboolean,
) -> JString<'a> {
    let sent = core::get().and_then(|core| {
        let sensitive = sensitive != 0;
        if sensitive && core.store.get().clipboard_skip_sensitive {
            return None;
        }
        let clip = if picture.is_null() {
            let text = string(&mut env, &text);
            if text.is_empty() || text.len() > lumen_link::MAX_MESSAGE / 2 {
                return None;
            }
            // Text a PC just put there is not sent back.
            let echo = core.link_state_mut(|state| {
                let echo = state.from_pc.as_deref() == Some(text.as_str());
                if !echo {
                    state.from_pc = None;
                }
                echo
            });
            if echo {
                return None;
            }
            Clip::text(text, sensitive)
        } else {
            Clip::picture(&env.convert_byte_array(&picture).ok()?, sensitive)?
        };
        let names = copies_go_to(core, clip.picture.is_some());
        if names.is_empty() {
            return None;
        }
        let _ = core.link_out.send(Out::new(Message::Clip(clip)));
        Some(names.join(", "))
    });
    sent.and_then(|names| env.new_string(names).ok()).unwrap_or_default()
}

/// Text from the share sheet's "Send to PC". Returns how many PCs it went to: -1 when Link is off, 0 when no PC
/// is linked (the next one to link within 30 seconds gets it).
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_textShared(mut env: JNIEnv, _class: JClass, text: JString) -> jint {
    let Some(core) = core::get() else { return -1 };
    let text = string(&mut env, &text);
    if !core.store.get().link {
        return -1;
    }
    if text.trim().is_empty() || text.len() > lumen_link::MAX_MESSAGE / 2 {
        return 0;
    }
    let linked = core.state().linked.len();
    if linked == 0 {
        core.link_state_mut(|state| state.shared = Some((Instant::now(), text)));
        return 0;
    }
    let _ = core.link_out.send(Out { shared: true, ..Out::new(Message::Clip(Clip::text(text, false))) });
    linked as jint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_phone_still_looks_upright() {
        // A 1080 by 2400 screen with its camera 100 from the left and 30 from the top, 60 wide and 80 tall.
        let expected = Look { width: 1080, height: 2400, corner: Some(90), cutouts: vec![[100, 30, 160, 110]], colors: vec![0xffb547] };
        for (turn, width, height, camera) in
            [(0, 1080, 2400, "100,30,160,110"), (1, 2400, 1080, "30,920,110,980"), (2, 1080, 2400, "920,2290,980,2370"), (3, 2400, 1080, "2290,100,2370,160")]
        {
            let json = format!(r#"{{"width":{width},"height":{height},"turn":{turn},"corner":90,"cutouts":[[{camera}]],"colors":[16758087]}}"#);
            assert_eq!(upright(&json), Some(expected.clone()), "turned {turn} times");
        }
    }

    #[test]
    fn a_phone_may_not_know_its_corners() {
        let look = upright(r#"{"width":1080,"height":2220,"turn":0,"cutouts":[],"colors":[]}"#).unwrap();
        assert_eq!((look.corner, look.height), (None, 2220));
        assert_eq!(upright("no"), None);
    }
}
