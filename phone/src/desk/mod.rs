//! A PC's screen on this phone, opened from here, and the fingers on it. The other way round from `present`, where the PC
//! decides to show itself. What the two say to each other is in the desktop app's `desk` module.
//!
//! Here is the session, which is plain Rust; `android` has what draws it and where the touches come from.

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
pub use android::hear;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_link::door::Door;
use lumen_link::message::Remote;
use lumen_link::Message;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::mpsc::{Receiver, UnboundedReceiver};

use crate::peer::{ControlSend, Happening, Peer, Place};

/// The PC says something to a hello within this long, if only that it asks the person there.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// The picture's own connection stands within this long after the PC's welcome.
const CONNECTS_WITHIN: Duration = Duration::from_secs(20);
/// More screens than anybody has.
const MOST_SCREENS: usize = 16;
/// Minimum interval between PLI keyframe requests so packet bursts do not storm the encoder.
const KEYFRAME_MIN_GAP: Duration = Duration::from_millis(350);
/// Grace period keeping a live WebRTC session alive across transient `/link` reconnects.
// Preserve the existing teardown window; a missing capability may also mean explicit revocation.
const LIVE_LINK_GRACE: Duration = Duration::from_secs(8);
/// Bounded local UI queue. On overflow the session ends rather than dropping a position or button.
pub const ASK_QUEUE_CAPACITY: usize = 256;
/// Coalesce only contiguous updates, with a bounded amount of work before servicing the network.
const MAX_COALESCE: usize = 64;
const CONTROL_RETRY: Duration = Duration::from_millis(20);
const CONTROL_STALL: Duration = Duration::from_secs(1);

/// Where the PC is.
pub enum Where {
    /// On one of this phone's networks, at these addresses of the phone.
    Here(Vec<IpAddr>),
    /// On another one: the server's name, and this phone's key to its way for video.
    Away(String, Door),
}

/// One of the PC's screens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Screen {
    pub id: String,
    pub width: u32,
    pub height: u32,
}

/// What the person wants.
pub enum Ask {
    Touch(Remote),
    /// Shows this screen.
    Show(String),
    /// The decoder has nothing to start from.
    Keyframe,
}

pub enum News {
    /// The PC may be asking the person there.
    Waits,
    /// It has these screens.
    Welcome(Vec<Screen>),
    /// It shows this one from now on, with an optional normalized cursor position from the PC.
    Shows(String, Option<[f32; 2]>),
    /// Pictures come, and touches arrive.
    Live,
    /// A picture (H.264, Annex B), and whether none before it were lost.
    Picture(Arc<[u8]>, bool),
    /// The PC reports whether a text input gained focus so the phone can show its keyboard.
    Keyboard(bool),
}

/// Looks at a PC's screen until one side ends it, and returns why, in a word: the PC's, `lost`, or `bye` once the other
/// ends of `said` and `asks` are gone. `say` sends to the PC over the link, and `said` has what it answers. `linked` tells
/// whether that link still stands.
pub async fn look(
    place: Where,
    screen: Option<String>,
    say: impl Fn(Value),
    mut said: UnboundedReceiver<Value>,
    mut asks: Receiver<Ask>,
    linked: impl Fn() -> bool,
    mut tell: impl FnMut(News),
) -> String {
    say(json!({ "type": "hello", "screen": screen }));
    let mut peer: Option<Peer> = None;
    let mut happenings = Vec::new();
    let mut by = Some(Instant::now() + ANSWERS_WITHIN);
    let mut live = false;
    let mut unlinked_since: Option<Instant> = None;
    let mut keyframes = Keyframes::default();
    let mut pending_ask: Option<Ask> = None;
    let mut pending_control: Option<PendingControl> = None;
    let mut check = tokio::time::interval(Duration::from_millis(500));
    loop {
        // Closing the producing side cancels any queued actions, including a pending blocked write.
        if asks.is_closed() {
            say(json!({ "type": "bye" }));
            return "bye".into();
        }
        let mut wake = Instant::now() + Duration::from_secs(1);
        if let Some(peer) = &mut peer {
            wake = peer.drive(&mut |happening| happenings.push(happening));
            for happening in happenings.drain(..) {
                match happening {
                    Happening::Connected => {
                        by = None;
                        live = true;
                        tell(News::Live);
                    }
                    Happening::Picture(data, whole) => tell(News::Picture(data, whole)),
                    Happening::Control(text) => {
                        if let Ok(message) = serde_json::from_str::<Value>(&text) {
                            if message["type"] == "keyboard" {
                                tell(News::Keyboard(message["show"].as_bool().unwrap_or(true)));
                            }
                        }
                    }
                    _ => {}
                }
            }
            peer.news().into_iter().for_each(&say);
            // A decoder callback may have closed a full local input queue while RTC output was drained.
            if asks.is_closed() {
                say(json!({ "type": "bye" }));
                return "bye".into();
            }
            if peer.ended {
                say(json!({ "type": "bye" }));
                return "lost".into();
            }
            if let Some(control) = pending_control.as_mut() {
                let now = Instant::now();
                let attempted = now >= control.retry;
                match control.service(now, |body| peer.try_ordered_control(body)) {
                    ControlSend::Accepted => {
                        pending_control = None;
                        // Drain the RTC's output after its write, before the next mutation.
                        continue;
                    }
                    ControlSend::Backpressured => {
                        // A write returning Ok(false) is still an attempted RTC mutation; drain it.
                        if attempted { continue; }
                    }
                    ControlSend::Failed => {
                        say(json!({ "type": "bye" }));
                        return "lost".into();
                    }
                }
            }
            if live && pending_control.is_none() && keyframes.service(Instant::now(), || peer.try_ask_for_keyframe()) {
                // A PLI is also an RTC mutation; drive before sending another one.
                continue;
            }
        }
        let retry = pending_control.as_ref().map_or(wake, |control| control.retry);
        let pli_due = keyframes.due(Instant::now());
        tokio::select! {
            packet = packet(&mut peer) => match (packet, &mut peer) {
                (Some(packet), Some(peer)) => peer.receive(packet),
                _ => return "lost".into(),
            },
            message = said.recv() => {
                let Some(message) = message else {
                    say(json!({ "type": "bye" }));
                    return "bye".into();
                };
                match (message["type"].as_str(), &mut peer) {
                    (Some("wait"), None) => {
                        by = None;
                        tell(News::Waits);
                    }
                    (Some("welcome"), None) => {
                        tell(News::Welcome(screens(&message["screens"])));
                        if let Some(screen) = message["screen"].as_str() {
                            tell(News::Shows(screen.into(), None));
                        }
                        let place = match &place {
                            Where::Here(addresses) => Place::Here(addresses),
                            Where::Away(relay, door) => Place::Away(relay, door),
                        };
                        match Peer::looking(place).await {
                            Ok((made, offer)) => {
                                say(offer);
                                peer = Some(made);
                                by = Some(Instant::now() + CONNECTS_WITHIN);
                            }
                            Err(error) => {
                                log::warn!("No connection for the PC's screen: {error}");
                                say(json!({ "type": "bye" }));
                                return "lost".into();
                            }
                        }
                    }
                    (Some("answer"), Some(peer)) => {
                        if let Err(error) = peer.accept_answer(&message) {
                            log::warn!("The PC's answer: {error}");
                            say(json!({ "type": "bye" }));
                            return "error".into();
                        }
                    }
                    (Some("ice"), Some(peer)) => peer.add_candidate(&message),
                    (Some("screen"), _) => tell(News::Shows(message["id"].as_str().unwrap_or_default().into(), cursor(&message["cursor"]))),
                    (Some("bye"), _) => return message["reason"].as_str().unwrap_or("error").into(),
                    _ => {}
                }
            }
            ask = next_ask(&mut pending_ask, &mut asks), if pending_control.is_none() => match (ask, &mut peer) {
                (None, _) => {
                    say(json!({ "type": "bye" }));
                    return "bye".into();
                }
                (Some(mut first), Some(_)) => {
                    for _ in 1..MAX_COALESCE {
                        if !is_coalescible(&first) { break; }
                        let Ok(next) = asks.try_recv() else { break };
                        if let Some(other) = coalesce_ask(&mut first, next) {
                            pending_ask = Some(other);
                            break;
                        }
                    }
                    match first {
                        Ask::Touch(what) => {
                            pending_control = Some(PendingControl::new(json!(Message::Remote(what)).to_string(), Instant::now()));
                        }
                        Ask::Show(id) => say(json!({ "type": "screen", "id": id })),
                        Ask::Keyframe => keyframes.request(),
                    }
                }
                (Some(Ask::Keyframe), None) => keyframes.request(),
                _ => {}
            },
            _ = check.tick() => {
                let link_ok = linked();
                if link_ok {
                    unlinked_since = None;
                }
                let link_lost = if link_ok {
                    false
                } else if live {
                    // Grace period lets a live WebRTC session survive brief WebSocket reconnects.
                    unlinked_since.get_or_insert_with(Instant::now).elapsed() >= LIVE_LINK_GRACE
                } else {
                    true
                };
                if link_lost || by.is_some_and(|by| Instant::now() > by) {
                    say(json!({ "type": "bye" }));
                    return "lost".into();
                }
            }
            _ = tokio::time::sleep_until(retry.into()), if pending_control.is_some() => {}
            _ = tokio::time::sleep_until(pli_due.unwrap_or(wake).into()), if live && pli_due.is_some() && peer.is_some() && pending_control.is_none() => {}
            _ = tokio::time::sleep_until(wake.into()) => {
                if let Some(peer) = &mut peer {
                    peer.tick();
                }
            }
        }
    }
}

fn cursor(value: &Value) -> Option<[f32; 2]> {
    let arr = value.as_array()?;
    if arr.len() < 2 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    (x.is_finite() && y.is_finite() && (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some([x, y])
}

/// A blocked frame is retained verbatim and prevents decoding the next ask until accepted.
struct PendingControl {
    body: String,
    retry: Instant,
    expires: Instant,
}
impl PendingControl {
    fn new(body: String, now: Instant) -> Self {
        Self { body, retry: now, expires: now + CONTROL_STALL }
    }
    fn service(&mut self, now: Instant, send: impl FnOnce(&str) -> ControlSend) -> ControlSend {
        if now >= self.expires { return ControlSend::Failed; }
        if now < self.retry { return ControlSend::Backpressured; }
        let result = send(&self.body);
        if result == ControlSend::Backpressured {
            self.retry = (now + CONTROL_RETRY).min(self.expires);
        }
        result
    }
}

async fn next_ask(pending: &mut Option<Ask>, asks: &mut Receiver<Ask>) -> Option<Ask> {
    if let Some(ask) = pending.take() {
        Some(ask)
    } else {
        asks.recv().await
    }
}

fn is_coalescible(ask: &Ask) -> bool {
    matches!(ask, Ask::Touch(Remote::At { .. } | Remote::Move { .. } | Remote::Scroll { .. }))
}

fn coalesce_ask(current: &mut Ask, next: Ask) -> Option<Ask> {
    match (&mut *current, next) {
        (Ask::Touch(at @ Remote::At { .. }), Ask::Touch(next @ Remote::At { .. })) => {
            *at = next;
            None
        }
        (Ask::Touch(Remote::Move { dx, dy }), Ask::Touch(Remote::Move { dx: nx, dy: ny })) => {
            *dx += nx;
            *dy += ny;
            None
        }
        (Ask::Touch(Remote::Scroll { dx, dy }), Ask::Touch(Remote::Scroll { dx: nx, dy: ny })) => {
            *dx += nx;
            *dy += ny;
            None
        }
        (_, other) => Some(other),
    }
}

/// Coalesce keyframe requests but retain the last demand across the cooldown and an unopened writer.
#[derive(Default)]
struct Keyframes {
    last: Option<Instant>,
    pending: bool,
}
impl Keyframes {
    fn request(&mut self) { self.pending = true; }
    fn due(&self, now: Instant) -> Option<Instant> {
        self.pending.then_some(self.last.map_or(now, |at| at + KEYFRAME_MIN_GAP))
    }
    fn service(&mut self, now: Instant, ask: impl FnOnce() -> bool) -> bool {
        if !self.due(now).is_some_and(|due| now >= due) { return false; }
        self.last = Some(now);
        self.pending = !ask();
        true
    }
}

fn screens(list: &Value) -> Vec<Screen> {
    let size = |value: &Value| value.as_u64().and_then(|size| u32::try_from(size).ok()).filter(|size| *size > 0);
    let one = |screen: &Value| Some(Screen { id: screen["id"].as_str()?.into(), width: size(&screen["width"])?, height: size(&screen["height"])? });
    list.as_array().into_iter().flatten().filter_map(one).take(MOST_SCREENS).collect()
}

async fn packet(peer: &mut Option<Peer>) -> Option<crate::peer::Packet> {
    match peer {
        Some(peer) => peer.packets.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use tokio::sync::mpsc::{channel, unbounded_channel};

    fn here() -> Where {
        Where::Here(vec![IpAddr::from([127, 0, 0, 1])])
    }

    #[tokio::test]
    async fn a_pc_that_does_not_show_itself_says_why() {
        let (pc, said) = unbounded_channel();
        let (_asks, asked) = channel(ASK_QUEUE_CAPACITY);
        let told = RefCell::new(Vec::new());
        pc.send(json!({ "type": "wait" })).unwrap();
        pc.send(json!({ "type": "bye", "reason": "refused" })).unwrap();
        let waits = RefCell::new(0);
        let why = look(here(), Some("DP-1".into()), |data| told.borrow_mut().push(data), said, asked, || true, |news| {
            *waits.borrow_mut() += matches!(news, News::Waits) as usize;
        });
        assert_eq!(why.await, "refused");
        assert_eq!((told.take(), waits.take()), (vec![json!({ "type": "hello", "screen": "DP-1" })], 1));
    }

    #[tokio::test]
    async fn offers_to_receive_one_picture_and_nothing_else() {
        let (pc, said) = unbounded_channel();
        let (asks, asked) = channel(ASK_QUEUE_CAPACITY);
        let told = RefCell::new(Vec::<Value>::new());
        pc.send(json!({ "type": "welcome", "screens": [{ "id": "a", "width": 1920, "height": 1080 }, { "id": "b" }], "screen": "a" })).unwrap();
        let asks = RefCell::new(Some(asks));
        let seen = RefCell::new(Vec::new());
        let say = |data: Value| {
            // The person leaves once the offer is made.
            if data["type"] == "offer" {
                asks.take();
            }
            told.borrow_mut().push(data);
        };
        let tell = |news| if let News::Welcome(screens) = news { *seen.borrow_mut() = screens };
        assert_eq!(look(here(), None, say, said, asked, || true, tell).await, "bye");
        assert_eq!(seen.take(), [Screen { id: "a".into(), width: 1920, height: 1080 }], "one without a size can't be touched");
        let told = told.take();
        let sdp = told[1]["sdp"].as_str().unwrap();
        assert_eq!((sdp.matches("m=video").count(), sdp.matches("m=audio").count()), (1, 0));
        assert!(sdp.contains("a=recvonly") && !sdp.contains("a=sendonly"), "{sdp}");
        assert_eq!(told.last().unwrap(), &json!({ "type": "bye" }));
    }

    #[tokio::test]
    async fn ends_with_the_link_it_talks_over() {
        let (_pc, said) = unbounded_channel();
        let (_asks, asked) = channel(ASK_QUEUE_CAPACITY);
        assert_eq!(look(here(), None, |_| {}, said, asked, || false, |_| {}).await, "lost");
    }

    #[test]
    fn congestion_keeps_the_position_before_the_button_or_ends() {
        use lumen_link::message::Button;
        let now = Instant::now();
        let mut position = Ask::Touch(Remote::At { x: 0.1, y: 0.2 });
        assert!(coalesce_ask(&mut position, Ask::Touch(Remote::At { x: 0.8, y: 0.9 })).is_none());
        let next = coalesce_ask(&mut position, Ask::Touch(Remote::Button { button: Button::Left, down: true })).unwrap();
        assert!(matches!(next, Ask::Touch(Remote::Button { down: true, .. })));
        let Ask::Touch(what) = position else { panic!("position") };
        let body = json!(Message::Remote(what)).to_string();
        let mut control = PendingControl::new(body.clone(), now);
        let mut accepted = Vec::new();
        assert_eq!(control.service(now, |seen| {
            assert_eq!(seen, body);
            ControlSend::Backpressured
        }), ControlSend::Backpressured);
        assert_eq!(control.service(now + Duration::from_millis(5), |_| panic!("busy retry")), ControlSend::Backpressured);
        assert_eq!(control.service(now + CONTROL_RETRY, |seen| {
            accepted.push(seen.to_owned());
            ControlSend::Accepted
        }), ControlSend::Accepted);
        let Ask::Touch(button) = next else { panic!("button") };
        accepted.push(json!(Message::Remote(button)).to_string());
        assert_eq!(accepted[0], body);
        let mut stalled = PendingControl::new(body, now);
        assert_eq!(stalled.service(now + CONTROL_STALL, |_| panic!("expired input")), ControlSend::Failed);
    }

    #[test]
    fn coalesces_touch_asks_and_throttles_keyframes() {
        let mut at = Ask::Touch(Remote::At { x: 0.2, y: 0.3 });
        assert!(coalesce_ask(&mut at, Ask::Touch(Remote::At { x: 0.7, y: 0.8 })).is_none());
        assert!(matches!(at, Ask::Touch(Remote::At { x, y }) if (x - 0.7).abs() < 1e-6 && (y - 0.8).abs() < 1e-6));

        let mut mv = Ask::Touch(Remote::Move { dx: 2.0, dy: -1.0 });
        assert!(coalesce_ask(&mut mv, Ask::Touch(Remote::Move { dx: 3.0, dy: 4.0 })).is_none());
        assert!(matches!(mv, Ask::Touch(Remote::Move { dx, dy }) if (dx - 5.0).abs() < 1e-6 && (dy - 3.0).abs() < 1e-6));

        let mut scroll = Ask::Touch(Remote::Scroll { dx: 1.0, dy: 2.0 });
        assert!(coalesce_ask(&mut scroll, Ask::Touch(Remote::Scroll { dx: -0.5, dy: 0.5 })).is_none());
        assert!(matches!(scroll, Ask::Touch(Remote::Scroll { dx, dy }) if (dx - 0.5).abs() < 1e-6 && (dy - 2.5).abs() < 1e-6));

        assert!(coalesce_ask(&mut mv, Ask::Keyframe).is_some());

        let mut keyframes = Keyframes::default();
        let t0 = Instant::now();
        keyframes.request();
        assert!(keyframes.service(t0, || true));
        keyframes.request();
        assert!(!keyframes.service(t0 + Duration::from_millis(100), || panic!("too early")));
        // No subsequent picture or ask is needed to service the pending request.
        assert_eq!(keyframes.due(t0 + Duration::from_millis(100)), Some(t0 + KEYFRAME_MIN_GAP));
        assert!(keyframes.service(t0 + KEYFRAME_MIN_GAP, || false)); // writer not ready
        assert!(keyframes.service(t0 + KEYFRAME_MIN_GAP * 2, || true));
        assert_eq!(keyframes.due(t0 + KEYFRAME_MIN_GAP * 2), None);
    }
}
