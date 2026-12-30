//! Linked PCs (`/link`): after the handshake (see lumen-link), the phone sends its notifications, what is
//! copied on it, its battery and Do Not Disturb, what plays on it and who calls, and takes the PC's copies, its answers
//! to notifications and calls, and its request to ring. Each PC first says what it wants; settings on the phone decide
//! what may go at all. What is large or asked for goes over a connection of its own (see `shelf`).

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use jni::objects::{JBooleanArray, JByteArray, JClass, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint, jlong};
use jni::JNIEnv;
use lumen_link::door::Door;
use lumen_link::greet::send_hand;
use lumen_link::message::{base64, features, page, CallAction, Clip, Kind, Look, MediaAction, Progress, Role, Wants};
use lumen_link::pulse::{time_for, Beat, Pulse, ANSWER_WITHIN};
use lumen_link::secure::v2::Transport;
use lumen_link::secure::{codes, Paired, Pairing};
use lumen_link::{Action, Channel, Hand, Hello, LinkError, Message, Notification, Session, Status};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::core::{self, Core, LinkedPc, Out};
use crate::jvm;
use crate::{gate, greet};
use crate::privacy::{self, Posted};
use crate::server::Socket;
use crate::signal::now_ms;
use crate::store::Settings;
use crate::{speaker, touch};

/// How long a PC that knows the PIN may take to say who it is.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(10);
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
const NETWORK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Through a server a large message takes longer, and a phone asleep may answer late.
const REMOTE_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_IDLE_PING: Duration = Duration::from_secs(50);
const REMOTE_SILENT_FOR: Duration = Duration::from_secs(115);
/// How long text shared while no PC is linked waits for one.
const SHARED_WAITS: Duration = Duration::from_secs(30);
/// How long a regular copy waits in memory while no PC is linked.
const PENDING_CLIP_TTL: Duration = Duration::from_secs(300);

fn clip_hash(clip: &Clip) -> u64 {
    let mut hasher = DefaultHasher::new();
    (&clip.text, clip.picture.as_deref()).hash(&mut hasher);
    hasher.finish()
}

fn should_skip_incoming_echo(state: &mut core::LinkState, h: u64) -> bool {
    if state.last_clip_hash == Some(h) {
        return true;
    }
    state.last_clip_hash = Some(h);
    false
}

/// Something sent to a PC that ended its link before it said that this arrived. It gets it when it links again.
#[derive(Clone, Debug)]
pub struct Unproven {
    pc: String,
    at: Instant,
    message: Message,
    /// The person sent it on purpose.
    shared: bool,
    /// What the link's pulse gave for it.
    receipt: u64,
}

impl Unproven {
    /// Whether the settings still let it go to that PC.
    pub fn may_wait(&self, settings: &Settings) -> bool {
        let sends = match &self.message {
            Message::Clip(clip) if !self.shared => settings.sends_copy(clip.sensitive),
            _ => settings.link,
        };
        sends && settings.pcs.iter().any(|saved| saved.id == self.pc)
    }
}

/// What to give `pc` now that it is back: nothing too old, and of the copies none but the last one here or from a PC.
fn take_unproven(state: &mut core::LinkState, pc: &str, now: Instant) -> Vec<Unproven> {
    let (back, others): (Vec<_>, Vec<_>) = state.unproven.drain(..).partition(|one| one.pc == pc);
    state.unproven = others;
    let last = state.last_clip_hash;
    back.into_iter()
        .filter(|one| {
            let age = now.saturating_duration_since(one.at);
            match &one.message {
                _ if one.shared => age < SHARED_WAITS,
                Message::Clip(clip) => age < PENDING_CLIP_TTL && last == Some(clip_hash(clip)),
                _ => false,
            }
        })
        .collect()
}

fn take_pending_clip(state: &mut core::LinkState, now: Instant, takes_pictures: bool, settings: &Settings) -> Option<Clip> {
    let (at, clip, _) = state.pending_clip.as_ref()?;
    if !settings.sends_copy(clip.sensitive) || now.saturating_duration_since(*at) >= PENDING_CLIP_TTL {
        state.pending_clip = None;
        return None;
    }
    if clip.picture.is_some() && !takes_pictures {
        return None;
    }
    state.pending_clip.take().map(|(_, clip, _)| clip)
}

static NEXT_LINK: AtomicU64 = AtomicU64::new(1);

pub async fn serve(mut ws: crate::server::PendingSocket, remote: SocketAddr, core: &'static Core) {
    let settings = core.store.get();
    if !settings.link {
        let _ = send_hand(&mut ws, &Hand::refusal(codes::OFF)).await;
        let _ = ws.close(None).await;
        return;
    }
    let Some((who, session)) = greet::arrive(&mut ws, remote, core, Channel::Link).await else {
        let _ = ws.close(None).await;
        return;
    };
    let ws = crate::server::established(ws, Channel::Link).await;
    let greet::Identity::Saved(pc) = who else { return pair(ws, session, remote, core).await };
    let Some(key) = pc.link_key() else { return };
    exchange(ws, core, pc.id, key, Transport::Lan(session), None).await;
}

pub(crate) async fn exchange(mut ws: Socket, core: &'static Core, pc_id: String, key: [u8;32], mut session: Transport, door: Option<(String, Door)>) {
    let remote = session.remote();
    let mut network = core.network.subscribe();
    let changes = core.watch_settings();
    let name = core.store.update(|settings| {
        if !settings.link || (remote && !settings.relays.get(&pc_id).is_some_and(|r| r.enabled)) { return None; }
        let saved = settings.pcs.iter_mut().find(|saved| saved.id == pc_id)?;
        if saved.link_key() != Some(key) { return None; }
        saved.last_seen_at = now_ms();
        Some(saved.name.clone())
    });
    let Some(name) = name else { return };
    let id = NEXT_LINK.fetch_add(1, Ordering::Relaxed);
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let old_id = {
        let mut cancels = core.link_cancels.lock().unwrap();
        // A link on this network takes the place of any other. One through a server never does.
        if remote && cancels.contains_key(&pc_id) {
            return;
        }
        cancels.insert(pc_id.clone(), (id, cancel_tx)).map(|(old_id, old_tx)| {
            let _ = old_tx.send(());
            old_id
        })
    };
    let linked = LinkedPc { link: id, pc: pc_id.clone(), name: name.clone(), away: remote, door: door.clone(), ..LinkedPc::default() };
    core.change(|state| {
        if let Some(old_id) = old_id {
            state.linked.retain(|existing| existing.link != old_id);
        }
        state.linked.push(linked);
    });
    if !remote {
        core.lan_changed.send_modify(|n| *n += 1);
    }
    sync_service(core);
    log::info!("Linked to {name}");

    let mut out = core.link_out.subscribe();
    let mut link = Link {
        id,
        session: &mut session,
        ws: &mut ws,
        pc: pc_id.clone(),
        name: name.clone(),
        wants: Wants::default(),
        can: BTreeSet::new(),
        said: Vec::new(),
        look: None,
        icons_sent: BTreeSet::new(),
        going: BTreeMap::new(),
        pulse: Pulse::new(Instant::now()),
        unproven: Vec::new(),
        door,
        screen: None,
    };
    let result = tokio::select! {
        result = link.run(core, &mut out, cancel_rx, key, changes) => result,
        // The server is reached over another network now. A link on this network finds out by itself.
        _ = network.changed(), if remote => Ok(()),
        _ = tokio::time::sleep(lumen_link::secure::v2::LIFETIME), if remote => Ok(()),
    };
    let unproven = std::mem::take(&mut link.unproven);
    if let Err(error) = result {
        log::info!("Link to {name} ended: {error}");
    }
    if !unproven.is_empty() {
        log::info!("{name} left before {} of what was sent arrived", unproven.len());
        core.link_state_mut(|state| state.unproven.extend(unproven));
    }
    {
        let mut cancels = core.link_cancels.lock().unwrap();
        if cancels.get(&pc_id).is_some_and(|(current, _)| *current == id) {
            cancels.remove(&pc_id);
        }
    }
    core.change(|state| state.linked.retain(|linked| linked.link != id));
    speaker::lost(core, id);
    if !remote {
        core.lan_changed.send_modify(|n| *n += 1);
    }
    sync_service(core);
    let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(None)).await;
}

/// Saves a PC that knows the PIN. It says who it is, and gets its key, over the encrypted connection.
async fn pair(mut ws: Socket, mut session: Session, remote: SocketAddr, core: &'static Core) {
    let said = tokio::time::timeout(PAIRING_TIMEOUT, ws.next()).await;
    if let Ok(Some(Ok(Frame::Binary(frame)))) = said {
        if let Ok(Pairing { pc, name }) = session.open_json(&frame) {
            let (saved, key) = core.store.update(|settings| gate::add(&mut settings.pcs, &name, Some(pc.as_str()).filter(|id| !id.is_empty()), now_ms()));
            log::info!("Paired PC {} from {}", saved.name, remote.ip());
            // Ends a link that used the old key, and Remote Link with it.
            core.settings_updated();
            let _ = ws.send(Frame::binary(session.seal_json(&Paired { key }))).await;
        }
    }
    let _ = ws.close(None).await;
}

struct Link<'a> {
    id: u64,
    session: &'a mut Transport,
    ws: &'a mut Socket,
    /// The saved PC's ID.
    pc: String,
    name: String,
    wants: Wants,
    /// What it can do.
    can: BTreeSet<String>,
    /// What it was told this phone can do.
    said: Vec<&'static str>,
    /// What it was told this phone looks like.
    look: Option<Look>,
    /// Apps whose icon this PC has.
    icons_sent: BTreeSet<String>,
    /// What goes on on this phone that the PC shows, such as a call or a download, by its key.
    going: BTreeMap<String, Going>,
    pulse: Pulse,
    /// What was sent and may not have arrived.
    unproven: Vec<Unproven>,
    /// The relay's way for video, on a remote link.
    door: Option<(String, Door)>,
    /// This PC watches the screen over this link: what it says goes here.
    screen: Option<mpsc::Sender<serde_json::Value>>,
}

/// Something that goes on on this phone, as a PC last heard of it.
struct Going {
    app: String,
    app_name: String,
    kind: Kind,
    /// Of everything it said. Android tells of these again and again, often with nothing new.
    hash: u64,
}

fn hash_of(notification: &Notification) -> u64 {
    // Android has a new time for it whenever the app touches it.
    let said = serde_json::to_string(&Notification { time: 0, ..notification.clone() }).unwrap_or_default();
    let mut hasher = DefaultHasher::new();
    said.hash(&mut hasher);
    hasher.finish()
}

/// What Android says about the screen, as it is turned now.
#[derive(serde::Deserialize)]
struct Turned {
    /// Quarter turns from how the device is held upright, as `Display.getRotation` counts them.
    turn: u32,
    #[serde(flatten)]
    look: Look,
}

/// What this phone looks like, as Android tells it. The wallpaper's number is there when Android lets Lumen read it.
pub fn look() -> Option<Look> {
    jvm::call_string("look", "()Ljava/lang/String;", &[]).and_then(|look| upright(&look))
}

/// The look that PCs are told: without the wallpaper's number unless the person shows them the wallpaper.
fn told(look: Look, settings: &Settings) -> Look {
    Look { wallpaper: look.wallpaper.filter(|_| settings.wallpaper), ..look }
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
    async fn run(
        &mut self,
        core: &'static Core,
        out: &mut broadcast::Receiver<Out>,
        mut cancel: oneshot::Receiver<()>,
        key: [u8; 32],
        mut changes: watch::Receiver<u64>,
    ) -> Result<(), String> {
        let mut ring = core.ring.watch();
        self.hello(core).await?;
        let remote = self.session.remote();
        let lets_live = |settings: &Settings| settings.notifications && settings.notification_live;
        let mut let_live = lets_live(&core.store.get());
        let mut network = core.watch_network();
        let mut looks = core.watch_look();
        let mut looked_at = core.watch_looked_at();
        let mut sharing = core.watch_sharing();
        loop {
            if remote {
                let idle = !core.link_state_mut(|s| s.status.is_some_and(|s| s.charging)) && core.state().speaker.is_none();
                self.pulse.by_clock(if idle { REMOTE_IDLE_PING } else { lumen_link::PING_AFTER }, REMOTE_SILENT_FOR);
            } else if self.pulse.is_calm() {
                // Playing the PC's sound keeps the phone awake: it stops soon after the PC is gone.
                let plays = speaker::plays_for(self.id);
                self.pulse.calm(if plays { lumen_link::PING_AFTER } else { lumen_link::PHONE_CALM_FOR });
            }
            tokio::select! {
                _ = &mut cancel => return Ok(()),
                frame = self.ws.next() => {
                    self.pulse.heard(Instant::now());
                    let bytes = match frame {
                        Some(Ok(Frame::Binary(bytes))) => bytes,
                        Some(Ok(Frame::Close(_))) | None => return Ok(()),
                        Some(Err(error)) => return Err(error.to_string()),
                        Some(Ok(_)) => continue,
                    };
                    let message = self.session.open(&bytes).map_err(|error| error.to_string())?;
                    self.take(message, core, key).await?;
                }
                Ok(()) = ring.changed(), if self.can.contains(features::RING_STATE) => {
                    let _ = *ring.borrow_and_update();
                    self.report_ring(core, key).await?;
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
                    let lets = lets_live(&settings);
                    if lets && !std::mem::replace(&mut let_live, lets) {
                        self.ask_what_goes_on();
                    }
                    let_live = lets;
                    let stays = |going: &Going| privacy::lets(&settings, &going.app, &going.app_name, going.kind);
                    let over: Vec<String> = self.going.iter().filter(|(_, going)| !stays(going)).map(|(key, _)| key.clone()).collect();
                    for key in over {
                        self.going.remove(&key);
                        self.send(&Message::NotificationRemoved { key }).await?;
                    }
                    self.hello_anew(core, &settings).await?;
                }
                Ok(()) = looks.changed() => self.hello_anew(core, &core.store.get()).await?,
                Ok(()) = network.changed(), if !remote => self.ask(NETWORK_PROBE_TIMEOUT).await?,
                Ok(()) = looked_at.changed() => {
                    if !self.pulse.is_fresh(Instant::now()) {
                        self.ask(if remote { REMOTE_PROBE_TIMEOUT } else { ANSWER_WITHIN }).await?;
                    }
                }
                Ok(()) = sharing.changed(), if self.pulse.is_calm() => {
                    let on = *sharing.borrow_and_update();
                    self.send(&Message::Live { on }).await?;
                }
                _ = tokio::time::sleep_until(self.pulse.next().into()) => match self.pulse.beat(Instant::now()) {
                    Some(Beat::Ask) if !core.store.get().link => return Ok(()),
                    // Through a server a late answer is fine, and the silence tells in the end.
                    Some(Beat::Ask) => self.ask(if remote { REMOTE_SILENT_FOR } else { self.pulse.answer_within() }).await?,
                    Some(Beat::Unanswered) => return Err("the PC stopped answering".into()),
                    Some(Beat::Silent) => return Err("the PC went quiet".into()),
                    None => {}
                },
            }
        }
    }

    /// What this phone can do for the PC, as the settings are now. Through a server that is less, but for the screen,
    /// which has a way of its own there.
    fn offers(&self, settings: &Settings) -> Vec<&'static str> {
        let mut can = settings.features();
        if self.session.remote() {
            can.retain(|feature| features::goes_far(feature));
            can.extend(self.door.as_ref().map(|_| features::SCREEN));
        }
        can
    }

    /// Asks the PC whether it is still there.
    async fn ask(&mut self, within: Duration) -> Result<(), String> {
        self.send(&Message::Ping).await?;
        self.pulse.asked(Instant::now(), within);
        Ok(())
    }

    /// Tells the PC about this phone, first and when what it may do changes.
    async fn hello(&mut self, core: &Core) -> Result<(), String> {
        let settings = core.store.get();
        self.said = self.offers(&settings);
        self.look = look().map(|look| told(look, &settings));
        let hello = Hello {
            name: core.name.clone(),
            model: jvm::call_string("model", "()Ljava/lang/String;", &[]).unwrap_or_default(),
            system: jvm::call_string("system", "()Ljava/lang/String;", &[]).unwrap_or_default(),
            app: env!("CARGO_PKG_VERSION").into(),
            features: self.said.iter().map(|feature| feature.to_string()).collect(),
            look: self.look.clone(),
        };
        self.send(&Message::Hello(hello)).await
    }

    /// Says hello again if this phone can do something else now, or looks different.
    async fn hello_anew(&mut self, core: &Core, settings: &Settings) -> Result<(), String> {
        let looks_different = look().is_some_and(|look| self.look.as_ref() != Some(&told(look, settings)));
        if self.offers(settings) == self.said && !looks_different {
            return Ok(());
        }
        let before = self.said.clone();
        self.hello(core).await?;
        self.catch_up(core, |feature| !before.contains(&feature)).await
    }

    /// Whether both sides do this now.
    fn both(&self, feature: &str) -> bool {
        self.can.contains(feature) && self.said.contains(&feature)
    }

    /// Sends what goes on already, for what this PC only now can or may know.
    async fn catch_up(&mut self, core: &Core, new: impl Fn(&str) -> bool) -> Result<(), String> {
        if new(features::MEDIA) && self.both(features::MEDIA) {
            if let Some((_, media)) = core.link_state().media.filter(|(_, media)| !media.players.is_empty()) {
                self.send(&Message::Media(media)).await?;
            }
        }
        if new(features::CALLS) && self.both(features::CALLS) {
            let call = core.link_state().call;
            if call.state != Default::default() {
                self.send(&Message::Call(call)).await?;
            }
        }
        if new(features::FILES) && self.can.contains(features::FILES) {
            let waiting = core.link_state_mut(|state| state.shared_files.take());
            if let Some((_, files)) = waiting.filter(|(when, _)| when.elapsed() < SHARED_WAITS) {
                self.send_kept(Message::Offer { files }, true).await?;
            }
        }
        Ok(())
    }

    fn ring_owner(&self, key: [u8; 32]) -> crate::ring::Owner {
        crate::ring::Owner { pc: self.pc.clone(), key, link: self.id, remote: self.session.remote() }
    }

    /// Check the current saved generation and active attempt again before disclosing the ring state.
    async fn report_ring(&mut self, core: &Core, key: [u8; 32]) -> Result<(), String> {
        if self.can.contains(features::RING_STATE) {
            if let Some(on) = crate::ring::report_to(core, &self.ring_owner(key)) {
                self.send(&Message::Ring { on }).await?;
            }
        }
        Ok(())
    }

    /// What the PC sent.
    async fn take(&mut self, message: Message, core: &'static Core, key: [u8; 32]) -> Result<(), String> {
        let settings = core.store.get();
        match message {
            Message::Wants(wants) => {
                let before = std::mem::replace(&mut self.wants, wants);
                let first = before == Wants::default();
                self.know(core, |linked| linked.wants = wants);
                if (wants.live && !before.live) || (wants.calls && !before.calls) {
                    self.ask_what_goes_on();
                }
                if first && wants.status && settings.status {
                    if let Some(status) = core.link_state().status {
                        self.send(&Message::Status(status)).await?;
                    }
                }
                if first && wants.clipboard {
                    let shared = core.link_state_mut(|state| state.shared.take());
                    if let Some((when, clip)) = shared.filter(|(when, _)| when.elapsed() < SHARED_WAITS) {
                        log::info!("Sending text shared {} s ago", when.elapsed().as_secs());
                        self.send_kept(Message::Clip(clip), true).await?;
                    } else {
                        let takes_pictures = self.takes_pictures(core);
                        let pending = core.link_state_mut(|state| take_pending_clip(state, Instant::now(), takes_pictures, &settings));
                        if let Some(clip) = pending {
                            log::info!("Sending pending clipboard copy after reconnect");
                            self.send_kept(Message::Clip(clip), false).await?;
                        }
                    }
                }
                if first {
                    for one in core.link_state_mut(|state| take_unproven(state, &self.pc, Instant::now())) {
                        log::info!("Sending again what did not arrive {} s ago", one.at.elapsed().as_secs());
                        let before = self.unproven.len();
                        let passed = self.pass(Out { message: one.message, shared: one.shared, to: None }, core).await;
                        // Its time runs from the first try, or what never gets through would end one link after another.
                        for again in &mut self.unproven[before..] {
                            again.at = one.at;
                        }
                        passed?;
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
            Message::Ring { on } => {
                if !crate::ring::command(core, self.ring_owner(key), on) {
                    self.report_ring(core, key).await?;
                }
            }
            Message::Hello(hello) => {
                let pictures = hello.can(features::PICTURES);
                self.know(core, |linked| {
                    linked.plays = hello.can(features::SPEAKER);
                    linked.pictures = pictures;
                    linked.joins = hello.can(features::AWAY);
                    linked.files = hello.can(features::FILES);
                    linked.links = hello.can(features::LINKS);
                    linked.remote = hello.can(features::REMOTE);
                    linked.screen = hello.can(features::DESKTOP);
                    if !linked.remote {
                        linked.commands.clear();
                    }
                    if !hello.can(features::MEDIA) {
                        linked.media = Default::default();
                    }
                });
                crate::remote::hand_over(core, &self.pc);
                let before = std::mem::replace(&mut self.can, hello.features.into_iter().collect());
                if !self.both(features::CALM) {
                    self.pulse.steady();
                } else if !self.pulse.is_calm() {
                    self.pulse.calm(lumen_link::PHONE_CALM_FOR);
                    self.send(&Message::Live { on: core.sharing() }).await?;
                }
                self.catch_up(core, |feature| !before.contains(feature)).await?;
                self.report_ring(core, key).await?;
                if self.wants.clipboard && pictures {
                    let pending = core.link_state_mut(|state| take_pending_clip(state, Instant::now(), true, &settings));
                    if let Some(clip) = pending {
                        log::info!("Sending pending image clipboard copy after hello");
                        self.send_kept(Message::Clip(clip), false).await?;
                    }
                }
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
            Message::OpenLink { url } if settings.open_links => {
                if let Some(url) = page(&url) {
                    jvm::tell("openPage", &[url, &self.name]);
                }
            }
            Message::Media(media) if self.can.contains(features::MEDIA) => self.know(core, |linked| linked.media = media),
            Message::Wallpaper { picture } => {
                let bytes = picture.as_deref().and_then(lumen_link::message::shown_file);
                if picture.is_none() || bytes.is_some() {
                    core.set_pc_wallpaper(&self.pc, bytes);
                }
            }
            Message::MediaDo { player, action, at } if settings.media => {
                let action = match action {
                    MediaAction::Play => "play",
                    MediaAction::Pause => "pause",
                    MediaAction::Next => "next",
                    MediaAction::Previous => "previous",
                    MediaAction::Seek if at.is_some() => "seek",
                    _ => return Ok(()),
                };
                jvm::tell("mediaDo", &[&player, action, &at.unwrap_or(0).to_string()]);
            }
            Message::CallDo { action } if settings.calls => {
                let action = match action {
                    CallAction::Answer => "answer",
                    CallAction::End => "end",
                    CallAction::Silence => "silence",
                    CallAction::Unknown => return Ok(()),
                };
                jvm::tell("callDo", &[action]);
            }
            Message::Dial { number } if settings.calls => {
                if let Some(number) = touch::callable(&number) {
                    jvm::tell("dial", &[&number]);
                }
            }
            Message::Commands { commands } if self.can.contains(features::REMOTE) => {
                self.know(core, |linked| linked.commands = commands.into_iter().take(50).collect());
            }
            // The person turned on Remote Link on the PC. Never taken through a server.
            Message::Away { server, code } if !self.session.remote() => {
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
            Message::Desktop { data } => crate::desk::hear(&self.pc, data),
            Message::Ping => self.send(&Message::Pong).await?,
            Message::Pong => {
                self.pulse.answered();
                self.unproven.retain(|one| !self.pulse.arrived(one.receipt));
            }
            _ => {}
        }
        Ok(())
    }

    /// Has Android tell again of the calls, downloads and so on there are now. PCs that know already do not hear of it.
    fn ask_what_goes_on(&self) {
        jvm::call("whatGoesOn", "()V", &[]);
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
            Message::Desktop { .. } => self.send(&message).await,
            Message::Notification(notification) if settings.notifications => {
                let key = notification.key.clone();
                let Some(mut notification) = privacy::fit(notification, &self.wants) else {
                    // It may be something this PC did want before: a call that rang, and was taken.
                    return if self.going.remove(&key).is_some() { self.send(&Message::NotificationRemoved { key }).await } else { Ok(()) };
                };
                if notification.kind == Kind::Plain {
                    self.going.remove(&key);
                } else {
                    let Notification { app, app_name, kind, .. } = notification.clone();
                    let hash = hash_of(&notification);
                    if self.going.insert(key, Going { app, app_name, kind, hash }).is_some_and(|before| before.hash == hash) {
                        return Ok(());
                    }
                }
                if self.icons_sent.insert(notification.app.clone()) {
                    notification.icon = core.link_state().icons.get(&notification.app).cloned();
                }
                self.send(&Message::Notification(notification)).await
            }
            Message::NotificationRemoved { ref key } if self.wants.notifications && settings.notifications => {
                self.going.remove(key);
                self.send(&message).await
            }
            Message::Status(_) if self.wants.status && settings.status => self.send(&message).await,
            Message::Clip(ref clip) if clip.picture.is_some() && !self.takes_pictures(core) => Ok(()),
            Message::Clip(ref clip) if self.wants.clipboard && (shared || settings.sends_copy(clip.sensitive)) => self.send_kept(message, shared).await,
            Message::Media(_) if self.both(features::MEDIA) => self.send(&message).await,
            Message::Call(_) if self.both(features::CALLS) => self.send(&message).await,
            Message::TextsChanged if self.both(features::TEXTS) => self.send(&message).await,
            Message::Offer { .. } if self.can.contains(features::FILES) => self.send_kept(message, true).await,
            Message::OpenLink { .. } if self.can.contains(features::LINKS) => self.send_kept(message, true).await,
            Message::MediaDo { .. } if self.can.contains(features::MEDIA) => self.send(&message).await,
            Message::Remote(_) | Message::Run { .. } if self.can.contains(features::REMOTE) => self.send(&message).await,
            _ => Ok(()),
        }
    }

    /// Sends something the PC gets later if it turns out not to be there.
    async fn send_kept(&mut self, message: Message, shared: bool) -> Result<(), String> {
        if let Some(receipt) = self.pulse.receipt() {
            self.unproven.push(Unproven { pc: self.pc.clone(), at: Instant::now(), message: message.clone(), shared, receipt });
        }
        self.send(&message).await
    }

    async fn send(&mut self, message: &Message) -> Result<(), String> {
        let Some(frame) = seal(&mut self.session, message).map_err(|error| error.to_string())? else {
            log::info!("Left out a message that is too large to send");
            return Ok(());
        };
        let patience = if self.session.remote() { REMOTE_SEND_TIMEOUT } else { SEND_TIMEOUT + time_for(frame.len()) };
        match tokio::time::timeout(patience, self.ws.send(Frame::binary(frame))).await {
            Ok(Ok(())) => {
                self.pulse.sent(Instant::now(), !matches!(message, Message::Ping | Message::Pong));
                Ok(())
            }
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("the PC takes no more data".into()),
        }
    }
}

/// The message as this link carries it. The relay takes smaller ones than the local network does: a notification goes
/// without the picture it shows then, and `None` is for one that stays here, such as a large copied picture.
fn seal(session: &mut Transport, message: &Message) -> Result<Option<Vec<u8>>, LinkError> {
    match (session.seal(message), message) {
        (Err(LinkError::TooBig), Message::Notification(notification)) if notification.picture.is_some() => {
            seal(session, &Message::Notification(Notification { picture: None, ..notification.clone() }))
        }
        (Err(LinkError::TooBig), _) => Ok(None),
        (frame, _) => frame.map(Some),
    }
}

fn service_notice(linked: &[LinkedPc], has_lan: bool, away: Option<&'static str>) -> (String, String) {
    let title = match linked {
        [] => "Ready to link".into(),
        [pc] => format!("Linked with {}", pc.name),
        pcs => format!("Linked with {} PCs", pcs.len()),
    };
    let text = match (linked, away) {
        ([], Some(away)) => away,
        ([], None) if has_lan => "Waiting for your PC on Wi-Fi",
        ([], None) => "Waiting for Wi-Fi",
        (pcs, _) if pcs.iter().all(|pc| pc.away) => "Connected over the internet",
        (pcs, _) if pcs.iter().any(|pc| pc.away) => "Connected on Wi-Fi and over the internet",
        _ => "Connected on Wi-Fi",
    };
    (title, text.into())
}

/// Keeps Android's background LinkService and its notification in step with settings and active links.
pub fn sync_service(core: &Core) {
    let settings = core.store.get();
    let should_run = settings.link && !settings.pcs.is_empty();
    let linked = core.state().linked;
    let has_lan = !core.addresses().is_empty();
    let (title, text) = service_notice(&linked, has_lan, crate::remote::waits(core));
    let notice = (should_run, title.clone(), text.clone());
    let changed = core.link_state_mut(|state| {
        if state.service_notice.as_ref() == Some(&notice) {
            false
        } else {
            state.service_notice = Some(notice);
            true
        }
    });
    if !changed {
        return;
    }
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let (title, text) = (env.new_string(&title)?, env.new_string(&text)?);
        env.call_static_method(
            class,
            "updateLinkService",
            "(ZLjava/lang/String;Ljava/lang/String;)V",
            &[JValue::Bool(should_run as u8), JValue::Object(&title), JValue::Object(&text)],
        )?;
        Ok(())
    });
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
    let h = clip_hash(clip);
    core.link_state_mut(|state| {
        state.last_clip_hash = Some(h);
        state.pending_clip = None;
    });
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
    core.state().linked.into_iter().filter(|linked| linked.wants.clipboard && (linked.pictures || !picture)).map(|linked| linked.name).collect()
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

/// Removes the mDNS announcement when neither Link nor screen sharing is on.
pub fn unannounce() {
    jvm::call("unannounce", "()V", &[]);
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_networkChanged(_env: JNIEnv, _class: JClass) {
    let Some(core) = core::get() else { return };
    core.network_changed();
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_linkShouldRun(_env: JNIEnv, _class: JClass) -> jboolean {
    let Some(core) = core::get() else { return 0 };
    let settings = core.store.get();
    (settings.link && !settings.pcs.is_empty()) as jboolean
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
    kind: JString,
    about: JString,
    progress: jint,
    action_roles: JObjectArray,
    avatar: JByteArray,
    picture: JByteArray,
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
        let role = env.get_object_array_element(&action_roles, index).map(|role| string(&mut env, &role.into())).unwrap_or_default();
        let role = match role.as_str() {
            "answer" => Role::Answer,
            "end" => Role::End,
            _ => Role::Usual,
        };
        actions.push(Action { id: index.to_string(), title, reply: replies[index as usize] != 0, role });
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
        kind: match string(&mut env, &kind).as_str() {
            "ringing" => Kind::Ringing,
            "live" => Kind::Live,
            _ => Kind::Plain,
        },
        about: string(&mut env, &about),
        // -1 is a bar that does not say how far it is, and anything less no bar at all.
        progress: (progress >= -1).then(|| Progress { percent: u8::try_from(progress).ok().map(|percent| percent.min(100)) }),
        avatar: encoded(&mut env, &avatar),
        picture: encoded(&mut env, &picture),
        actions,
    };
    if let Some(icon) = encoded(&mut env, &icon) {
        core.link_state_mut(|state| {
            state.icons.insert(posted.app.clone(), icon);
        });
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

/// A picture's file as links carry it. `None` for no picture, and for one that is too large.
fn encoded(env: &mut JNIEnv, file: &JByteArray) -> Option<String> {
    if file.is_null() {
        return None;
    }
    let file = env.convert_byte_array(file).ok()?;
    (file.len() <= lumen_link::MAX_SHOWN).then(|| base64::encode(&file))
}

/// What of this app's notifications a linked PC wants now, as bits: 1 pictures, 2 calls and alarms, 4 what goes on for a
/// while. Android's side does no work for what nobody gets.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_notificationWanted(mut env: JNIEnv, _class: JClass, app: JString, app_name: JString) -> jint {
    let Some(core) = core::get() else { return 0 };
    let settings = core.store.get();
    let (app, app_name) = (string(&mut env, &app), string(&mut env, &app_name));
    let lets = |kind| settings.link && privacy::lets(&settings, &app, &app_name, kind);
    if !lets(Kind::Plain) {
        return 0;
    }
    let wanted = |what: fn(&Wants) -> bool| core.state().linked.iter().any(|linked| linked.wants.notifications && what(&linked.wants));
    let live = lets(Kind::Live);
    (wanted(|wants| wants.pictures) as jint) | ((live && wanted(|wants| wants.calls)) as jint) << 1 | ((live && wanted(|wants| wants.live)) as jint) << 2
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_notificationRemoved(mut env: JNIEnv, _class: JClass, key: JString) {
    let Some(core) = core::get() else { return };
    let key = string(&mut env, &key);
    let _ = core.link_out.send(Out::new(Message::NotificationRemoved { key }));
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_status(
    _env: JNIEnv,
    _class: JClass,
    battery: jint,
    charging: jboolean,
    dnd: jboolean,
    storage_used: jni::sys::jlong,
    storage_total: jni::sys::jlong,
) {
    let Some(core) = core::get() else { return };
    let (storage_used, storage_total) = if storage_total > 0 && storage_used >= 0 {
        (Some(storage_used as u64), Some(storage_total as u64))
    } else {
        (None, None)
    };
    let status = Status {
        battery: (0..=100).contains(&battery).then_some(battery as u8),
        charging: charging != 0,
        dnd: dnd != 0,
        storage_used,
        storage_total,
    };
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

/// Whether a copy made now would go to a PC (or wait briefly for a saved PC to reconnect):
/// 0 when not, 1 unless an app marked it sensitive, 2 in any case. Lumen leaves the clipboard alone otherwise.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_clipWanted(_env: JNIEnv, _class: JClass) -> jint {
    let Some(core) = core::get() else { return 0 };
    let settings = core.store.get();
    if !(settings.link && settings.clipboard) {
        return 0;
    }
    let has_target = !copies_go_to(core, false).is_empty() || (core.state().linked.is_empty() && !settings.pcs.is_empty());
    if has_target { 2 - settings.clipboard_skip_sensitive as jint } else { 0 }
}

/// The native boundary also excludes a currently displayed Google code, including manual-only sign-in.
fn active_google_code(core: &Core, text: &str) -> bool {
    lumen_link::remote::valid_google_code(text)
        && core.state().remote.values().any(|state| state.holds_google_code(text))
}

/// Sends what was copied on this phone: a text, or a picture's file. Returns the names of the PCs it went to, or
/// null when it went nowhere (or was queued for reconnect).
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_clipCopied<'a>(
    mut env: JNIEnv<'a>,
    _class: JClass<'a>,
    text: JString<'a>,
    picture: JByteArray<'a>,
    sensitive: jboolean,
) -> JString<'a> {
    let sent = core::get().and_then(|core| {
        let settings = core.store.get();
        let sensitive = sensitive != 0;
        if !settings.sends_copy(sensitive) {
            return None;
        }
        let clip = if picture.is_null() {
            let text = string(&mut env, &text);
            if text.is_empty() || text.len() > lumen_link::MAX_MESSAGE / 2 || active_google_code(core, &text) {
                return None;
            }
            Clip::text(text, sensitive)
        } else {
            Clip::picture(&env.convert_byte_array(&picture).ok()?, sensitive)?
        };
        let h = clip_hash(&clip);
        let echo = core.link_state_mut(|state| should_skip_incoming_echo(state, h));
        if echo {
            return None;
        }
        let names = copies_go_to(core, clip.picture.is_some());
        if !names.is_empty() {
            core.link_state_mut(|state| state.pending_clip = None);
            let _ = core.link_out.send(Out::new(Message::Clip(clip)));
            Some(names.join(", "))
        } else if core.state().linked.is_empty() && !settings.pcs.is_empty() {
            core.link_state_mut(|state| state.pending_clip = Some((Instant::now(), clip, h)));
            None
        } else {
            None
        }
    });
    sent.and_then(|names| env.new_string(names).ok()).unwrap_or_default()
}

/// Text the person sends on purpose, from the share sheet's "Send to PC" or a widget. Returns how many PCs it went to:
/// -2 for an active private sign-in code, -1 when Link is off, 0 when no PC is linked (the next one to link within 30 seconds gets it).
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_textSharedRaw(mut env: JNIEnv, _class: JClass, text: JString, sensitive: jboolean) -> jint {
    let Some(core) = core::get() else { return -1 };
    let text = string(&mut env, &text);
    if active_google_code(core, &text) { return -2; }
    if !core.store.get().link {
        return -1;
    }
    if text.trim().is_empty() || text.len() > lumen_link::MAX_MESSAGE / 2 {
        return 0;
    }
    let clip = Clip::text(text, sensitive != 0);
    let linked = core.state().linked.len();
    if linked == 0 {
        core.link_state_mut(|state| state.shared = Some((Instant::now(), clip)));
        return 0;
    }
    let _ = core.link_out.send(Out { shared: true, ..Out::new(Message::Clip(clip)) });
    linked as jint
}

/// A picture's file the person sends on purpose. Returns how many PCs it went to: -1 when Link is off, 0 when none
/// that takes pictures is linked. It doesn't wait for one.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_pictureShared(env: JNIEnv, _class: JClass, picture: JByteArray, sensitive: jboolean) -> jint {
    let Some(core) = core::get().filter(|core| core.store.get().link) else { return -1 };
    let Some(clip) = env.convert_byte_array(&picture).ok().and_then(|file| Clip::picture(&file, sensitive != 0)) else { return 0 };
    let linked = core.state().linked.iter().filter(|linked| linked.pictures).count();
    if linked > 0 {
        let _ = core.link_out.send(Out { shared: true, ..Out::new(Message::Clip(clip)) });
    }
    linked as jint
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_that_says_nothing_new_is_known() {
        let loading = Notification { key: "k".into(), title: "videos.zip".into(), kind: Kind::Live, time: 1, ..Default::default() };
        assert_eq!(hash_of(&loading), hash_of(&Notification { time: 2, ..loading.clone() }));
        assert_ne!(hash_of(&loading), hash_of(&Notification { progress: Some(Progress { percent: Some(3) }), ..loading.clone() }));
    }

    #[test]
    fn a_turned_phone_still_looks_upright() {
        // A 1080 by 2400 screen with its camera 100 from the left and 30 from the top, 60 wide and 80 tall.
        let expected = Look { width: 1080, height: 2400, corner: Some(90), cutouts: vec![[100, 30, 160, 110]], colors: vec![0xffb547], wallpaper: None };
        for (turn, width, height, camera) in
            [(0, 1080, 2400, "100,30,160,110"), (1, 2400, 1080, "30,920,110,980"), (2, 1080, 2400, "920,2290,980,2370"), (3, 2400, 1080, "2290,100,2370,160")]
        {
            let json = format!(r#"{{"width":{width},"height":{height},"turn":{turn},"corner":90,"cutouts":[[{camera}]],"colors":[16758087]}}"#);
            assert_eq!(upright(&json), Some(expected.clone()), "turned {turn} times");
        }
    }

    #[test]
    fn a_notification_goes_through_a_server_without_a_picture_that_is_too_large() {
        use lumen_link::relay::{random, Role};
        use lumen_link::secure::v2::Hello;
        let secret = random();
        let ((phone, a), (pc, b)) = (Hello::start(Role::Phone), Hello::start(Role::Pc));
        let ((phone, x), (pc, y)) = (phone.exchange(&secret, &b).unwrap(), pc.exchange(&secret, &a).unwrap());
        let (mut phone, mut pc) = (Transport::Remote(phone.finish(&y).unwrap()), Transport::Remote(pc.finish(&x).unwrap()));

        let shows = |bytes: usize| {
            let picture = Some(base64::encode(&vec![0; bytes]));
            Notification { key: "1".into(), title: "Ana".into(), text: "Look at this".into(), avatar: Some("aa".into()), picture, ..Notification::default() }
        };
        let small = Message::Notification(shows(100 * 1024));
        assert_eq!(pc.open(&seal(&mut phone, &small).unwrap().unwrap()).unwrap(), small);
        let large = Message::Notification(shows(lumen_link::MAX_SHOWN));
        let without = Message::Notification(Notification { picture: None, ..shows(0) });
        assert_eq!(pc.open(&seal(&mut phone, &large).unwrap().unwrap()).unwrap(), without);
        assert!(seal(&mut phone, &Message::Clip(Clip::text("a".repeat(300 * 1024), false))).unwrap().is_none());
        assert_eq!(pc.open(&seal(&mut phone, &Message::Ping).unwrap().unwrap()).unwrap(), Message::Ping);
    }

    #[test]
    fn the_wallpaper_stays_here_until_the_person_shows_it() {
        let look = upright(r#"{"width":1080,"height":2220,"turn":0,"cutouts":[],"colors":[],"wallpaper":7}"#).unwrap();
        assert_eq!(told(look.clone(), &Settings::default()).wallpaper, None);
        assert_eq!(told(look, &Settings { wallpaper: true, ..Settings::default() }).wallpaper, Some(7));
    }

    #[test]
    fn a_phone_may_not_know_its_corners() {
        let look = upright(r#"{"width":1080,"height":2220,"turn":0,"cutouts":[],"colors":[]}"#).unwrap();
        assert_eq!((look.corner, look.height), (None, 2220));
        assert_eq!(upright("no"), None);
    }

    #[test]
    fn service_notice_reflects_links_and_network() {
        let pc = |name: &str, away| LinkedPc { link: 1, pc: name.into(), name: name.into(), away, ..LinkedPc::default() };
        let expect = |title: &str, text: &str| (title.to_string(), text.to_string());
        assert_eq!(service_notice(&[], false, None), expect("Ready to link", "Waiting for Wi-Fi"));
        assert_eq!(service_notice(&[], true, None), expect("Ready to link", "Waiting for your PC on Wi-Fi"));
        assert_eq!(service_notice(&[], true, Some("Waiting for the server")), expect("Ready to link", "Waiting for the server"));
        assert_eq!(service_notice(&[pc("Desk", false)], true, None), expect("Linked with Desk", "Connected on Wi-Fi"));
        assert_eq!(service_notice(&[pc("Desk", true)], false, None), expect("Linked with Desk", "Connected over the internet"));
        let both = [pc("Desk", false), pc("Laptop", true)];
        assert_eq!(service_notice(&both, true, None), expect("Linked with 2 PCs", "Connected on Wi-Fi and over the internet"));
        let home = [pc("Desk", false), pc("Laptop", false)];
        assert_eq!(service_notice(&home, true, Some("Waiting for the server")), expect("Linked with 2 PCs", "Connected on Wi-Fi"));
    }

    #[test]
    fn clip_echo_suppression_and_pending_queue() {
        let mut settings = crate::store::Settings { clipboard: true, ..Default::default() };
        let mut state = core::LinkState::default();
        let now = Instant::now();
        let text = Clip::text("copied", false);
        let h = clip_hash(&text);
        assert!(!should_skip_incoming_echo(&mut state, h));
        assert!(should_skip_incoming_echo(&mut state, h));
        let other = Clip::text("other", false);
        assert!(!should_skip_incoming_echo(&mut state, clip_hash(&other)));

        state.pending_clip = Some((now, text.clone(), h));
        assert_eq!(take_pending_clip(&mut state, now, false, &settings), Some(text.clone()));
        assert!(state.pending_clip.is_none());

        state.pending_clip = Some((now, text, h));
        assert_eq!(take_pending_clip(&mut state, now + PENDING_CLIP_TTL, true, &settings), None);
        assert!(state.pending_clip.is_none());

        let pic = Clip { text: String::new(), sensitive: false, picture: Some("iVBORw0KGgo=".into()) };
        state.pending_clip = Some((now, pic.clone(), clip_hash(&pic)));
        assert_eq!(take_pending_clip(&mut state, now, false, &settings), None);
        assert_eq!(take_pending_clip(&mut state, now, true, &settings), Some(pic.clone()));
        state.pending_clip = Some((now, pic.clone(), clip_hash(&pic)));
        settings.clipboard = false;
        assert_eq!(take_pending_clip(&mut state, now, true, &settings), None);
        assert!(state.pending_clip.is_none());
    }

    #[test]
    fn what_did_not_arrive_waits_for_the_same_pc() {
        let now = Instant::now();
        let (text, newer) = (Clip::text("older", false), Clip::text("newer", false));
        let unproven = |pc: &str, message: Message, shared: bool| Unproven { pc: pc.into(), at: now, message, shared, receipt: 1 };
        let offer = Message::Offer { files: Vec::new() };
        let mut state = core::LinkState {
            last_clip_hash: Some(clip_hash(&newer)),
            unproven: vec![
                unproven("desk", Message::Clip(text.clone()), false),
                unproven("desk", Message::Clip(newer.clone()), false),
                unproven("desk", Message::Clip(text), true),
                unproven("desk", offer.clone(), true),
                unproven("laptop", offer.clone(), true),
            ],
            ..Default::default()
        };
        let messages = |waiting: Vec<Unproven>| waiting.into_iter().map(|one| (one.message, one.shared)).collect::<Vec<_>>();
        let mut late = state.clone();
        // A copy only if nothing was copied since, and all of what was sent on purpose.
        let older = Message::Clip(Clip::text("older", false));
        let back = messages(take_unproven(&mut state, "desk", now + Duration::from_secs(20)));
        assert_eq!(back, [(Message::Clip(newer.clone()), false), (older, true), (offer.clone(), true)]);
        assert!(take_unproven(&mut state, "desk", now).is_empty());
        assert_eq!(messages(take_unproven(&mut state, "laptop", now)), [(offer, true)]);
        // What was sent on purpose is not expected to arrive any more after a while, and a copy a bit longer.
        assert_eq!(messages(take_unproven(&mut late, "desk", now + SHARED_WAITS)), [(Message::Clip(newer), false)]);
        assert!(take_unproven(&mut late, "laptop", now + PENDING_CLIP_TTL).is_empty());
    }

    #[test]
    fn what_did_not_arrive_goes_by_the_settings() {
        let mut settings = Settings { link: true, clipboard: true, ..Settings::default() };
        let desk = crate::gate::add(&mut settings.pcs, "Desk", None, 0).0.id;
        let copy = |sensitive, shared| Unproven {
            pc: desk.clone(),
            at: Instant::now(),
            message: Message::Clip(Clip::text("a", sensitive)),
            shared,
            receipt: 1,
        };
        settings.clipboard_skip_sensitive = true;
        assert!(copy(false, false).may_wait(&settings) && !copy(true, false).may_wait(&settings));
        settings.clipboard = false;
        assert!(copy(true, true).may_wait(&settings) && !copy(false, false).may_wait(&settings));
        settings.pcs.clear();
        assert!(!copy(false, true).may_wait(&settings));
    }
}
