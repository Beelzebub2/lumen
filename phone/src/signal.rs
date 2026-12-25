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

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message;

use crate::control;
use crate::core::{Core, ToViewer, Viewer, MAX_VIEWERS};
use crate::gate::{self, Outcome};
use crate::meter::Sent;
use crate::peer::{Happening, Peer, Rates};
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
    let mut viewer = Viewer { id, address: remote.ip(), pc: saved.as_ref().map(|pc| pc.name.clone()) };
    if !core.add_viewer(viewer.clone(), MAX_VIEWERS) {
        return reject(ws, "busy", 0).await;
    }
    // Saved only once a slot is free, so a PC turned away never gets a key it can't use.
    let new_key = if save {
        let pc_id = text("pc");
        let (pc, key) = core.store.update(|settings| gate::add(&mut settings.pcs, &text("name"), Some(&pc_id).filter(|id| !id.is_empty()).map(String::as_str), now_ms()));
        viewer.pc = Some(pc.name);
        core.change(|state| {
            if let Some(entry) = state.viewers.iter_mut().find(|entry| entry.id == id) {
                entry.pc = viewer.pc.clone();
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
    if send(&mut ws, welcome).await.is_ok() {
        session(&mut ws, core, id).await;
    }
    core.remove_viewer(id);
    log::info!("Viewer from {client} left");
}

/// The connection after the welcome: offers the stream, then carries pictures until the viewer leaves or
/// sharing stops.
async fn session(ws: &mut Socket, core: &'static Core, id: u64) {
    let Some((min, start, max)) = share::plan() else { return };
    let addresses: Vec<IpAddr> = core.addresses().into_iter().map(IpAddr::V4).collect();
    let (mut peer, offer) = match Peer::new(&addresses, crate::sound::on(), Rates { min, start, max }).await {
        Ok(made) => made,
        Err(error) => {
            log::warn!("No connection for the viewer: {error}");
            let _ = send(ws, json!({ "type": "bye", "reason": "error" })).await;
            return;
        }
    };
    if send(ws, offer).await.is_err() {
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
                    share::request_keyframe();
                }
                Happening::Keyframe => share::request_keyframe(),
                Happening::Estimate(bps) => share::estimate(id, Some(bps)),
                Happening::ControlOpen => {
                    let state = *control_state.borrow_and_update();
                    peer.send_control(&control::state_message(state));
                    if let Some(notice) = control::away_notice() {
                        peer.send_control(&notice);
                    }
                }
                Happening::Control(text) => control::handle(core, id, &text),
                Happening::Picture(data, whole) => present::picture(id, data, whole),
            }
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
            message = ws.next() => {
                heard = Instant::now();
                let message = match message {
                    Some(Ok(Message::Text(text))) => serde_json::from_str::<Value>(text.as_str()).unwrap_or(Value::Null),
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => continue,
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
                        if !present::start(core, id, message["source"].as_str().unwrap_or("")) {
                            let _ = send(ws, json!({ "type": "present", "on": false })).await;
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
                    if send(ws, message).await.is_err() {
                        break;
                    }
                }
                Err(_) => {}
            },
            _ = measure.tick() => {
                let seconds = measured.elapsed().as_secs_f32();
                if seconds > 0.5 {
                    let sent = Sent { fps: sent_frames as f32 / seconds, bps: (sent_bytes as f32 * 8.0 / seconds) as u64 };
                    (sent_frames, sent_bytes, measured) = (0, 0, Instant::now());
                    core.change(|state| state.meter.record(id, sent));
                }
            }
            changed = sharing.changed() => {
                if changed.is_err() || !*sharing.borrow() {
                    let _ = send(ws, json!({ "type": "bye", "reason": "stopped" })).await;
                    break;
                }
            }
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE_LIMIT || ws.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            _ = tokio::time::sleep(wait) => peer.tick(),
        }
    }
    share::estimate(id, None);
    control::release(id);
    present::stop(core, id);
    let _ = ws.close(None).await;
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
