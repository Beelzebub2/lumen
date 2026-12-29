//! A viewer's signaling WebSocket. After the handshake (see lumen-link), with the PC's saved key or the PIN, both send
//! JSON in encrypted frames:
//!
//! - viewer to phone: `hello {remember?, name?, pc?}`, `answer {sdp}`, `ice {candidate, sdpMid, sdpMLineIndex}`,
//!   `present {on, source?}`, `bye`
//! - phone to viewer: `welcome {device, id, codec, sound, saved, key?}`, `offer {sdp, presentMid?}`, `ice {...}`,
//!   `present {on: false}`, `error {code}`, `bye {reason}`
//!
//! `remember` asks the phone to save a PC that came with the PIN: the welcome then carries the `key` it proves itself
//! with from then on. `name` is how the phone lists the PC and `pc` the PC's own lasting ID, so saving the same PC again
//! replaces its entry. `saved` says the PC is saved. The offer and the answer hold the fingerprints of both sides'
//! certificates, so what the handshake proved holds for the picture and the sound as well.
//!
//! A saved PC away from this network says the same things over its remote link instead (`Message::Screen`), which has
//! proven who it is. It gets a smaller picture, and only while nobody watches here: the phone has one encoder for
//! everyone.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lumen_link::door::Door;
use lumen_link::greet::{send_hand, Private};
use lumen_link::{Channel, Hand};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};

use crate::control;
use crate::core::{Core, Out, ToViewer, Viewer, MAX_VIEWERS};
use crate::gate;
use crate::greet;
use crate::meter::Sent;
use crate::pair_session::{Lease, Purpose};
use crate::peer::{Happening, Peer, Place, Rates};
use crate::present;
use crate::server::Socket;
use crate::share;

const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
/// The viewer's socket is pinged this often, and let go after this long without a word.
const PING_EVERY: Duration = Duration::from_secs(10);
const SILENCE_LIMIT: Duration = Duration::from_secs(30);
const MEASURE_EVERY: Duration = Duration::from_secs(1);
/// The code for a viewer that comes while nothing is shared.
const UNAVAILABLE: &str = "unavailable";

static NEXT_VIEWER: AtomicU64 = AtomicU64::new(1);

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_millis() as u64).unwrap_or(0)
}

/// What a viewer says to the phone and hears from it.
enum Line {
    /// On this network, encrypted.
    Socket(Box<Private<Socket>>),
    /// Inside the remote link of the saved PC with this ID.
    Link(String, mpsc::Receiver<Value>, &'static Core),
}

impl Line {
    /// What the viewer said: `None` when it said nothing to act on, an error once it is gone.
    async fn next(&mut self) -> Result<Option<Value>, ()> {
        match self {
            Line::Socket(line) => line.hear().await.map_err(drop),
            Line::Link(_, said, _) => said.recv().await.map(Some).ok_or(()),
        }
    }

    async fn send(&mut self, message: Value) -> Result<(), String> {
        match self {
            Line::Socket(line) => line.say(&message).await,
            Line::Link(pc, _, core) => {
                let out = Out { to: Some(pc.clone()), ..Out::new(lumen_link::Message::Screen { data: message }) };
                core.link_out.send(out).map(drop).map_err(|_| "no link".into())
            }
        }
    }

    /// Whether the line still works, as far as this side can tell. The link has its own pings.
    async fn ping(&mut self) -> bool {
        match self {
            Line::Socket(line) => line.ping().await,
            Line::Link(..) => true,
        }
    }

    async fn close(&mut self) {
        if let Line::Socket(line) = self {
            line.close().await;
        }
    }
}

/// A saved PC watches from another network. `said` carries its messages after the hello and ends with its link.
pub async fn away(core: &'static Core, pc: String, name: String, (relay, door): (String, Door), said: mpsc::Receiver<Value>) {
    let mut line = Line::Link(pc.clone(), said, core);
    let id = NEXT_VIEWER.fetch_add(1, Ordering::Relaxed);
    let refused = |code: &str| json!({ "type": "error", "code": code });
    if !core.sharing() {
        let _ = line.send(refused(UNAVAILABLE)).await;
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
    run_viewer(&mut line, core, id, Some((&relay, &door)), welcome, Lease::default()).await;
    core.remove_viewer(id);
    log::info!("{name} stopped watching from another network");
}

pub async fn viewer(mut ws: crate::server::PendingSocket, remote: SocketAddr, core: &'static Core) {
    if !core.sharing() {
        let _ = send_hand(&mut ws, &Hand::refusal(UNAVAILABLE)).await;
        let _ = ws.close(None).await;
        return;
    }
    let Some((who, session)) = greet::arrive(&mut ws, remote, core, Channel::Screen).await else {
        let _ = ws.close(None).await;
        return;
    };
    let ws = crate::server::established(ws, Channel::Screen).await;
    let client = remote.ip();
    let mut line = Line::Socket(Box::new(Private::new(ws, session)));
    let (saved, mut lease) = match who {
        greet::Identity::Saved(pc) => {
            let Some(lease) = core.store.lease(&pc, Purpose::Screen) else { return };
            let saved = core.store.update(|settings| {
                if !settings.pcs.iter().any(|entry| entry.id == pc.id && entry.key_hash == pc.key_hash) { return None; }
                gate::seen(&mut settings.pcs, &pc.id, now_ms())
            });
            let Some(saved) = saved else { return };
            (Some(saved), lease)
        }
        greet::Identity::Guest => (None, Lease::default()),
    };
    let Some(Ok(Ok(Some(hello)))) = lease.during(tokio::time::timeout(HELLO_TIMEOUT, line.next())).await else { return };
    let id = NEXT_VIEWER.fetch_add(1, Ordering::Relaxed);
    let mut viewer = Viewer { id, address: client, pc: saved.as_ref().map(|pc| pc.name.clone()), pc_id: saved.as_ref().map(|pc| pc.id.clone()), remote: false, live: false };
    if !core.add_viewer(viewer.clone(), MAX_VIEWERS) {
        let _ = line.send(json!({ "type": "error", "code": "busy" })).await;
        return line.close().await;
    }
    // Saved only once a slot is free, so a PC turned away never gets a key it can't use.
    let new_key = if saved.is_none() && hello["remember"] == true {
        let text = |name: &str| hello[name].as_str().unwrap_or("");
        let (pc, key) = core.store.update(|settings| gate::add(&mut settings.pcs, text("name"), Some(text("pc")).filter(|id| !id.is_empty()), now_ms()));
        core.settings_updated();
        let Some(bound) = core.store.lease(&pc, Purpose::Screen) else {
            core.remove_viewer(id);
            return;
        };
        lease = bound;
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
    run_viewer(&mut line, core, id, None, welcome, lease).await;
    core.remove_viewer(id);
    log::info!("Viewer from {client} left");
}

/// Cancellation drops the peer (including its pacer and sockets) before releasing held touches.
async fn run_viewer(line: &mut Line, core: &'static Core, id: u64, relay: Option<(&str, &Door)>, welcome: Value, lease: Lease) {
    control::attach(id, lease.clone());
    lease.during(async {
        if line.send(welcome).await.is_ok() {
            carry(line, core, id, relay, &lease).await;
        }
    }).await;
    control::detach(id);
    share::estimate(id, None);
    control::release(id);
    present::stop(core, id);
    let _ = tokio::time::timeout(Duration::from_secs(2), line.close()).await;
}

/// The connection after the welcome: offers the stream, then carries pictures until the viewer leaves or
/// sharing stops.
async fn carry(line: &mut Line, core: &'static Core, id: u64, relay: Option<(&str, &Door)>, lease: &Lease) {
    let Some(plan) = share::plan() else { return };
    let addresses: Vec<IpAddr> = core.addresses().into_iter().map(IpAddr::V4).collect();
    let (place, rates) = match relay {
        Some((relay, door)) => (Place::Away(relay, door), Rates::away(false)),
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
    while lease.active() {
        let wake = peer.drive(&mut |happening| happenings.push(happening));
        for happening in happenings.drain(..) {
            if !lease.active() { return; }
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
                    if !lease.active() { break; }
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
                Ok(packet) if lease.active() => peer.send_sound(&packet.data, packet.time),
                Ok(_) => break,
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
                    peer.set_rates(Rates::away(peer.relayed));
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
}
