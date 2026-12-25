//! A viewer's signaling WebSocket. JSON text frames:
//!
//! - viewer to phone: `hello {pin, remember?, name?, pc?}` or `hello {key}`, `answer {sdp}`,
//!   `ice {candidate, sdpMid, sdpMLineIndex}`, `present {on, source?}`, `bye`
//! - phone to viewer: `welcome {device, id, codec, sound, saved, key?}`, `offer {sdp, presentMid?}`, `ice {...}`,
//!   `present {on: false}`, `error {code, retryAfter?}`, `bye {reason}`
//!
//! `remember` asks the phone to save the PC once the PIN is right: the welcome then carries a `key` the PC sends
//! instead of the PIN from then on. `name` is how the phone lists the PC and `pc` the PC's own lasting ID, so saving
//! the same PC again replaces its entry. `saved` says the PC is saved. A key the phone no longer knows gets
//! `error {code: "unknown_key"}`.
//!
//! A saved PC away from this network says the same things over its remote link instead (`Message::Screen`). That link
//! has proven who it is, so its hello carries no key. It gets a smaller picture, and only while nobody watches here:
//! the phone has one encoder for everyone.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use lumen_link::door::Door;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message;

use crate::control;
use crate::core::{Core, Out, ToViewer, Viewer, MAX_VIEWERS};
use crate::gate::{self, Outcome};
use crate::meter::Sent;
use crate::peer::{Happening, Peer, Place};
use crate::present;
use crate::server::Socket;
use crate::share;

const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
/// The viewer's socket is pinged this often, and let go after this long without a word.
const PING_EVERY: Duration = Duration::from_secs(10);
const SILENCE_LIMIT: Duration = Duration::from_secs(30);
const MEASURE_EVERY: Duration = Duration::from_secs(1);

static NEXT_VIEWER: AtomicU64 = AtomicU64::new(1);

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_millis() as u64).unwrap_or(0)
}

/// What a viewer says to the phone and hears from it.
enum Line {
    Socket(Socket),
    /// Inside the remote link of the saved PC with this ID.
    Link(String, mpsc::Receiver<Value>, &'static Core),
}

impl Line {
    /// What the viewer said: `None` when it said nothing to act on, an error once it is gone.
    async fn next(&mut self) -> Result<Option<Value>, ()> {
        match self {
            Line::Socket(ws) => match ws.next().await {
                Some(Ok(Message::Text(text))) => Ok(serde_json::from_str(text.as_str()).ok()),
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => Err(()),
                Some(Ok(_)) => Ok(None),
            },
            Line::Link(_, said, _) => said.recv().await.map(Some).ok_or(()),
        }
    }

    async fn send(&mut self, message: Value) -> Result<(), String> {
        match self {
            Line::Socket(ws) => send(ws, message).await,
            Line::Link(pc, _, core) => {
                let out = Out { to: Some(pc.clone()), ..Out::new(lumen_link::Message::Screen { data: message }) };
                core.link_out.send(out).map(drop).map_err(|_| "no link".into())
            }
        }
    }

    /// Whether the line still works, as far as this side can tell. The link has its own pings.
    async fn ping(&mut self) -> bool {
        match self {
            Line::Socket(ws) => ws.send(Message::Ping(Vec::new().into())).await.is_ok(),
            Line::Link(..) => true,
        }
    }

    async fn close(&mut self) {
        if let Line::Socket(ws) = self {
            let _ = ws.close(None).await;
        }
    }
}

/// A saved PC watches from another network. `said` carries its messages after the hello and ends with its link.
pub async fn away(core: &'static Core, pc: String, name: String, (relay, door): (String, Door), said: mpsc::Receiver<Value>) {
    let mut line = Line::Link(pc.clone(), said, core);
    let id = NEXT_VIEWER.fetch_add(1, Ordering::Relaxed);
    let refused = |code: &str| json!({ "type": "error", "code": code });
    if !core.sharing() {
        let _ = line.send(refused("unavailable")).await;
        return;
    }
    // The PC left this network a moment ago, and its old connection hasn't noticed yet.
    for old in core.state().viewers.iter().filter(|viewer| viewer.pc_id.as_ref() == Some(&pc)) {
        let _ = core.to_viewer.send((old.id, ToViewer::Leave));
    }
    let viewer = Viewer { id, address: Ipv4Addr::UNSPECIFIED.into(), pc: Some(name.clone()), pc_id: Some(pc), remote: true, live: false };
    let mut tries = 0;
    while !core.add_viewer(viewer.clone(), 1) {
        tries += 1;
        if tries > 10 {
            let _ = line.send(refused("in_use")).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    log::info!("{name} watches from another network");
    let settings = core.store.get();
    let welcome = json!({
        "type": "welcome",
        "device": core.name,
        "id": settings.id,
        "codec": "H.264",
        "sound": crate::sound::on(),
        "saved": true,
    });
    if line.send(welcome).await.is_ok() {
        session(&mut line, core, id, Some((&relay, &door))).await;
    }
    core.remove_viewer(id);
    log::info!("{name} stopped watching from another network");
}

pub async fn viewer(mut ws: Socket, remote: SocketAddr, core: &'static Core) {
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, ws.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<Value>(text.as_str()).ok(),
        _ => None,
    };
    let Some(hello) = hello.filter(|hello| hello["type"] == "hello") else {
        return reject(ws, "protocol", 0).await;
    };
    if !core.sharing() {
        return reject(ws, "unavailable", 0).await;
    }
    let client = remote.ip().to_string();
    let text = |name: &str| hello[name].as_str().unwrap_or("").to_string();
    let pin = core.store.get().pin;
    let outcome = gate::admit(&core.guard, &pin, &client, &text("pin"), &text("key"), hello["remember"].as_bool() == Some(true), |key| {
        core.store.update(|settings| gate::find(&mut settings.pcs, key, now_ms()))
    });
    let (saved, save) = match outcome {
        Outcome::Refused { code, retry_after_ms } => {
            log::info!("Refused {client}: {code}");
            return reject(ws, code, retry_after_ms).await;
        }
        Outcome::Admitted { saved, save } => (saved, save),
    };
    let id = NEXT_VIEWER.fetch_add(1, Ordering::Relaxed);
    let mut viewer = Viewer { id, address: remote.ip(), pc: saved.as_ref().map(|pc| pc.name.clone()), pc_id: saved.as_ref().map(|pc| pc.id.clone()), remote: false, live: false };
    if !core.add_viewer(viewer.clone(), MAX_VIEWERS) {
        return reject(ws, "busy", 0).await;
    }
    // Saved only once a slot is free, so a PC turned away never gets a key it can't use.
    let new_key = if save {
        let pc_id = text("pc");
        let (pc, key) = core.store.update(|settings| gate::add(&mut settings.pcs, &text("name"), Some(&pc_id).filter(|id| !id.is_empty()).map(String::as_str), now_ms()));
        core.settings_updated();
        viewer.pc = Some(pc.name);
        viewer.pc_id = Some(pc.id);
        core.change(|state| {
            if let Some(entry) = state.viewers.iter_mut().find(|entry| entry.id == id) {
                *entry = viewer.clone();
            }
        });
        Some(key)
    } else {
        None
    };
    log::info!("{} connected from {client}", if viewer.pc.is_some() { "Saved PC" } else { "Viewer" });
    let settings = core.store.get();
    let mut welcome = json!({
        "type": "welcome",
        "device": core.name,
        "id": settings.id,
        "codec": "H.264",
        "sound": crate::sound::on(),
        "saved": viewer.pc.is_some(),
    });
    if let Some(key) = new_key {
        welcome["key"] = json!(key);
    }
    let mut line = Line::Socket(ws);
    if line.send(welcome).await.is_ok() {
        session(&mut line, core, id, None).await;
    }
    core.remove_viewer(id);
    log::info!("Viewer from {client} left");
}

/// The connection after the welcome: offers the stream, then carries pictures until the viewer leaves or
/// sharing stops.
async fn session(line: &mut Line, core: &'static Core, id: u64, relay: Option<(&str, &Door)>) {
    let Some(plan) = share::plan() else { return };
    let addresses: Vec<IpAddr> = core.addresses().into_iter().map(IpAddr::V4).collect();
    let (place, rates) = match relay {
        Some((relay, door)) => (Place::Away(relay, door), share::away_rates(false)),
        None => (Place::Here(&addresses), plan),
    };
    let (mut peer, offer) = match Peer::new(place, crate::sound::on(), rates).await {
        Ok(made) => made,
        Err(error) => {
            log::warn!("No connection for the viewer: {error}");
            let _ = line.send(json!({ "type": "bye", "reason": "error" })).await;
            return;
        }
    };
    if line.send(offer).await.is_err() {
        return;
    }
    let mut sharing = core.watch_sharing();
    let mut frames = core.frames.subscribe();
    let mut sound = core.sound.subscribe();
    let mut control_state = core.control.subscribe();
    let mut to_viewer = core.to_viewer.subscribe();
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut measure = tokio::time::interval(MEASURE_EVERY);
    let (mut sent_frames, mut sent_bytes, mut measured) = (0u32, 0usize, Instant::now());
    let mut heard = Instant::now();
    let mut happenings = Vec::new();
    loop {
        let wake = peer.drive(&mut |happening| happenings.push(happening));
        for happening in happenings.drain(..) {
            match happening {
                Happening::Connected => {
                    log::info!("Viewer {id} connected");
                    core.change(|state| state.viewers.iter_mut().filter(|viewer| viewer.id == id).for_each(|viewer| viewer.live = true));
                    share::request_keyframe();
                }
                Happening::Keyframe => share::request_keyframe(),
                Happening::Estimate(bps) => share::estimate(id, Some(bps)),
                Happening::ControlOpen => {
                    let state = *control_state.borrow_and_update();
                    peer.send_control(&control::state_message(state));
                    if let Some(notice) = control::hidden_notice() {
                        peer.send_control(&notice);
                    }
                }
                Happening::Control(text) => control::handle(core, id, &text),
                Happening::Picture(data, whole) => present::picture(id, data, whole),
            }
        }
        for news in peer.news() {
            let _ = line.send(news).await;
        }
        if present::wants_keyframe(id) {
            peer.ask_for_keyframe();
        }
        if peer.ended {
            log::info!("Viewer {id} lost");
            break;
        }
        let wait = wake.saturating_duration_since(Instant::now());
        tokio::select! {
            packet = peer.packets.recv() => match packet {
                Some(packet) => peer.receive(packet),
                None => break,
            },
            message = line.next() => {
                heard = Instant::now();
                let message = match message {
                    Ok(Some(message)) => message,
                    Ok(None) => continue,
                    Err(()) => break,
                };
                match message["type"].as_str() {
                    Some("answer") => {
                        if let Err(error) = peer.accept_answer(&message) {
                            log::warn!("Viewer {id}: {error}");
                            break;
                        }
                    }
                    Some("ice") => peer.add_candidate(&message),
                    Some("present") if message["on"] == true => {
                        // A PC's screen would cost far more than this phone's: only on the local network.
                        if relay.is_some() || !present::start(core, id, message["source"].as_str().unwrap_or("")) {
                            let _ = line.send(json!({ "type": "present", "on": false })).await;
                        }
                    }
                    Some("present") => present::stop(core, id),
                    Some("bye") => break,
                    _ => {}
                }
            }
            frame = frames.recv() => match frame {
                Ok(frame) => {
                    if peer.send_frame(&frame) {
                        sent_frames += 1;
                        sent_bytes += frame.data.len();
                    } else {
                        share::request_keyframe();
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    peer.wait_for_keyframe();
                    share::request_keyframe();
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            packet = sound.recv() => match packet {
                Ok(packet) => peer.send_sound(&packet.data, packet.time),
                // Sound that came too late is better dropped than played late.
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            _ = control_state.changed() => {
                let state = *control_state.borrow_and_update();
                // A finger held down from before must not stay down once control is off.
                control::release(id);
                peer.send_control(&control::state_message(state));
            }
            message = to_viewer.recv() => match message {
                Ok((to, _)) if to != id => {}
                Ok((_, ToViewer::Control(message))) => peer.send_control(&message),
                Ok((_, ToViewer::Signal(message))) => {
                    if line.send(message).await.is_err() {
                        break;
                    }
                }
                Ok((_, ToViewer::Leave)) => break,
                Err(_) => {}
            },
            _ = measure.tick() => {
                let seconds = measured.elapsed().as_secs_f32();
                if seconds > 0.5 {
                    let sent = Sent { fps: sent_frames as f32 / seconds, bps: (sent_bytes as f32 * 8.0 / seconds) as u64 };
                    (sent_frames, sent_bytes, measured) = (0, 0, Instant::now());
                    core.change(|state| state.meter.record(id, sent));
                }
                if relay.is_some() {
                    // The viewers here come first: the picture is as good for them as if this one never watched.
                    if core.state().viewers.iter().any(|viewer| !viewer.remote && viewer.live) {
                        let _ = line.send(json!({ "type": "bye", "reason": "in_use" })).await;
                        break;
                    }
                    peer.set_rates(share::away_rates(peer.relayed));
                } else if let Some(plan) = share::plan() {
                    peer.set_rates(plan);
                }
            }
            changed = sharing.changed() => {
                if changed.is_err() || !*sharing.borrow() {
                    let _ = line.send(json!({ "type": "bye", "reason": "stopped" })).await;
                    break;
                }
            }
            _ = ping.tick() => {
                if (relay.is_none() && heard.elapsed() > SILENCE_LIMIT) || !line.ping().await {
                    break;
                }
            }
            _ = tokio::time::sleep(wait) => peer.tick(),
        }
    }
    share::estimate(id, None);
    control::release(id);
    present::stop(core, id);
    line.close().await;
}

async fn reject(mut ws: Socket, code: &str, retry_after_ms: u64) {
    let mut error = json!({ "type": "error", "code": code });
    if retry_after_ms > 0 {
        error["retryAfter"] = json!(retry_after_ms.div_ceil(1000));
    }
    let _ = send(&mut ws, error).await;
    let _ = ws.close(None).await;
}

pub async fn send(ws: &mut Socket, message: Value) -> Result<(), String> {
    ws.send(Message::text(message.to_string())).await.map_err(|error| error.to_string())
}
