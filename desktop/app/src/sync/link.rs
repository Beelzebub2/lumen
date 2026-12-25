//! Keeps this PC linked to saved phones: one connection per phone while it is reachable, opened again after a
//! drop, with longer waits after each failure. What a phone sends goes to the window thread as `LinkEvent`s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lumen_link::message::{features, Command};
use lumen_link::secure::PairError as WirePairError;
use lumen_link::{Hand, Hello, LinkError, Message, Notification, PcHandshake, Session, Status};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::{broadcast, Notify};
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::discovery::Discovery;
use crate::media::pc_sound::{Heard, PcSound};
use crate::notes::art::Arts;
use crate::store::Store;
use crate::sync::data::Door;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(4);
/// A phone that takes no data for this long is gone, however the connection looks.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline for an active ping triggered after a wake, unlock, or network change.
const WAKE_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Upper bound between supervisor passes even when no wake signal fires.
const TICK: Duration = Duration::from_secs(2);
/// Reconnect delays after a drop (`failures == 0`) or repeated failed attempts.
const BACKOFF_MS: [u64; 7] = [250, 500, 1000, 2000, 5000, 10_000, 15_000];
/// A phone that refused this PC is asked again this rarely, in case it saved the PC again with the same key.
const REFUSED_RETRY: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    BadPin,
    Locked(u64),
    Off,
    Unsupported,
    Failed(String),
}

impl std::fmt::Display for PairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PairError::BadPin => write!(f, "Wrong PIN. Check the PIN shown on your phone."),
            PairError::Locked(ms) => {
                let secs = ms.div_ceil(1000).max(1);
                write!(f, "Too many wrong PINs. Try again in {secs} s.")
            }
            PairError::Off => write!(f, "Link is turned off on the phone."),
            PairError::Unsupported => write!(f, "Update Lumen on the phone to pair without sharing."),
            PairError::Failed(reason) => write!(f, "{reason}"),
        }
    }
}

pub use lumen_link::message::Wants;

#[derive(Debug)]
pub enum LinkEvent {
    /// A phone linked, unlinked, or sent its hello or status: the windows may show something new.
    Changed,
    /// A phone sent something for the rest of the app.
    Message { phone: String, message: Message },
    /// A phone sent a notification. Its pictures are read already, which takes too long for the window thread.
    Notification { phone: String, notification: Box<Notification>, arts: Arts },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Not found on the network, or Link is off on the phone.
    Waiting,
    Connecting,
    Linked,
    /// The phone does not know this PC any more: save it again on the phone (with the PIN).
    Refused,
    /// The last try failed; Lumen tries again by itself.
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct PhoneLink {
    pub state: State,
    pub hello: Option<Hello>,
    pub status: Option<Status>,
    /// The phone is this PC's speaker. Stays on while the phone is away, so it goes on once the phone is back.
    pub speaker: bool,
}

impl PhoneLink {
    /// Whether the phone, linked now, can do `feature`.
    pub fn can(&self, feature: &str) -> bool {
        self.state == State::Linked && self.hello.as_ref().is_some_and(|hello| hello.can(feature))
    }
}

struct Slot {
    link: PhoneLink,
    key: String,
    address: Option<String>,
    was_seen: bool,
    outbox: Option<UnboundedSender<Message>>,
    probe: Option<Arc<Notify>>,
    /// Counts connection attempts, so a finished attempt does not overwrite a newer one.
    attempt: u64,
    running: bool,
    failures: u32,
    retry_at: Instant,
}

pub struct Links {
    store: Arc<Store>,
    slots: Mutex<HashMap<String, Slot>>,
    wants: Mutex<Wants>,
    wake: Arc<Notify>,
    events: Arc<dyn Fn(LinkEvent) + Send + Sync>,
    pc_id: String,
    offers: Mutex<Offers>,
    sound: Arc<PcSound>,
}

/// What this PC says about itself and what it can do for phones.
#[derive(Clone, PartialEq)]
struct Offers {
    hello: Hello,
    commands: Vec<Command>,
}

impl Offers {
    fn messages(&self) -> Vec<Message> {
        let mut messages = vec![Message::Hello(self.hello.clone())];
        if self.hello.can(features::REMOTE) {
            messages.push(Message::Commands { commands: self.commands.clone() });
        }
        messages
    }
}

/// What every PC with this Lumen can do, whatever the settings.
const ALWAYS: [&str; 6] = [features::NOTIFICATIONS, features::CLIPBOARD, features::PICTURES, features::STATUS, features::RING, features::SPEAKER];

impl Links {
    pub fn start(
        store: Arc<Store>,
        discovery: Arc<Discovery>,
        runtime: &tokio::runtime::Handle,
        pc_name: &str,
        events: Arc<dyn Fn(LinkEvent) + Send + Sync>,
    ) -> Arc<Links> {
        let hello = Hello {
            name: pc_name.to_string(),
            model: String::new(),
            system: crate::system::NAME.into(),
            app: env!("CARGO_PKG_VERSION").into(),
            features: ALWAYS.map(String::from).to_vec(),
            look: None,
        };
        let links = Arc::new(Links {
            slots: Mutex::new(HashMap::new()),
            wants: Mutex::new(Wants::default()),
            wake: Arc::new(Notify::new()),
            events,
            pc_id: store.get().pc_id,
            store,
            offers: Mutex::new(Offers { hello, commands: Vec::new() }),
            sound: PcSound::new(),
        });
        let supervisor = Arc::clone(&links);
        runtime.spawn(async move {
            loop {
                let next_retry = supervisor.tick(&discovery);
                let ceiling = tokio::time::Instant::now() + TICK;
                let deadline = next_retry.map_or(ceiling, |at| tokio::time::Instant::from_std(at).min(ceiling));
                tokio::select! {
                    _ = supervisor.wake.notified() => {}
                    _ = tokio::time::sleep_until(deadline) => {}
                }
            }
        });
        links
    }

    /// Wakes the supervisor immediately so newly discovered or saved phones connect without waiting for a tick.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Probes every linked phone immediately and clears backoff on waiting phones after wake, unlock, or network change.
    pub fn verify_and_wake(&self) {
        let now = Instant::now();
        {
            let mut slots = self.slots.lock().unwrap();
            for slot in slots.values_mut() {
                if slot.link.state == State::Linked {
                    if let Some(probe) = &slot.probe {
                        probe.notify_one();
                    }
                } else if !slot.running && slot.link.state != State::Refused {
                    slot.failures = 0;
                    slot.retry_at = now;
                }
            }
        }
        self.wake.notify_one();
    }

    /// Starts links that should be up and stops those that should not. Returns the earliest retry time, if any.
    fn tick(self: &Arc<Self>, discovery: &Discovery) -> Option<Instant> {
        let settings = self.store.get();
        let mut changed = false;
        let mut next_retry: Option<Instant> = None;
        let mut slots = self.slots.lock().unwrap();
        let wanted: HashMap<&String, &String> = settings
            .phones
            .iter()
            .filter(|(_, saved)| settings.link && saved.link)
            .map(|(id, saved)| (id, &saved.key))
            .collect();
        let before = slots.len();
        slots.retain(|id, _| wanted.contains_key(id));
        changed |= slots.len() != before;
        let now = Instant::now();
        for (id, key) in wanted {
            let slot = slots.entry(id.clone()).or_insert_with(|| {
                changed = true;
                Slot {
                    link: PhoneLink { state: State::Waiting, hello: None, status: None, speaker: false },
                    key: key.clone(),
                    address: None,
                    was_seen: false,
                    outbox: None,
                    probe: None,
                    attempt: 0,
                    running: false,
                    failures: 0,
                    retry_at: now,
                }
            });
            if slot.key != *key {
                // Saved again with a new key: start over with it.
                slot.key = key.clone();
                slot.outbox = None;
                slot.probe = None;
                slot.attempt += 1;
                slot.running = false;
                slot.failures = 0;
                slot.retry_at = now;
                if slot.link.state == State::Refused {
                    slot.link.state = State::Waiting;
                    changed = true;
                }
            }
            let Some(phone) = discovery.phone(id).filter(|phone| phone.link) else {
                slot.was_seen = false;
                if !slot.running && !matches!(slot.link.state, State::Waiting | State::Refused) {
                    slot.link.state = State::Waiting;
                    changed = true;
                }
                continue;
            };
            if !slot.was_seen {
                slot.was_seen = true;
                if slot.link.state != State::Refused {
                    slot.failures = 0;
                    slot.retry_at = now;
                }
            }
            if slot.address.as_deref() != Some(phone.address.as_str()) {
                if !slot.running {
                    slot.failures = 0;
                    slot.retry_at = now;
                } else if slot.link.state != State::Linked {
                    // Phone moved while a previous attempt was still connecting: replace it immediately.
                    slot.outbox = None;
                    slot.probe = None;
                    slot.attempt += 1;
                    slot.running = false;
                    slot.failures = 0;
                    slot.retry_at = now;
                } else {
                    slot.address = Some(phone.address.clone());
                    if let Some(probe) = &slot.probe {
                        probe.notify_one();
                    }
                }
            }
            if slot.running {
                continue;
            }
            if now < slot.retry_at {
                next_retry = Some(next_retry.map_or(slot.retry_at, |earliest| earliest.min(slot.retry_at)));
                continue;
            }
            let Some(key) = lumen_link::link_key(&slot.key) else { continue };
            let (sender, receiver) = unbounded_channel();
            let probe = Arc::new(Notify::new());
            slot.outbox = Some(sender);
            slot.probe = Some(Arc::clone(&probe));
            slot.address = Some(phone.address.clone());
            slot.running = true;
            slot.attempt += 1;
            if slot.link.state != State::Refused {
                slot.link.state = State::Connecting;
                changed = true;
            }
            let attempt = slot.attempt;
            let links = Arc::clone(self);
            let id = id.clone();
            tokio::spawn(async move {
                let result = links.run(&id, &phone.address, key, receiver, probe).await;
                links.finished(&id, attempt, result);
            });
        }
        drop(slots);
        if changed {
            (self.events)(LinkEvent::Changed);
        }
        next_retry
    }

    fn finished(&self, phone: &str, attempt: u64, result: Result<(), String>) {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get_mut(phone).filter(|slot| slot.attempt == attempt) else { return };
        slot.running = false;
        slot.outbox = None;
        slot.probe = None;
        let linked = slot.link.state == State::Linked;
        match result {
            Ok(()) => {
                slot.link.state = State::Waiting;
                slot.failures = 0;
                slot.retry_at = Instant::now() + Duration::from_millis(BACKOFF_MS[0]);
            }
            Err(error) if error == REFUSED => {
                log::info!("Phone {phone} does not know this PC any more");
                slot.link.state = State::Refused;
                slot.retry_at = Instant::now() + REFUSED_RETRY;
            }
            Err(error) => {
                if linked {
                    log::info!("Link to phone {phone} dropped: {error}");
                    slot.failures = 0;
                } else {
                    log::debug!("Could not link phone {phone}: {error}");
                    slot.failures += 1;
                }
                let wait = BACKOFF_MS[slot.failures.min((BACKOFF_MS.len() - 1) as u32) as usize];
                slot.link.state = State::Failed(error);
                slot.retry_at = Instant::now() + Duration::from_millis(wait);
            }
        }
        slot.link.hello = None;
        drop(slots);
        self.wake.notify_one();
        (self.events)(LinkEvent::Changed);
    }

    /// Pairs this PC with a phone over `/link` using the 6-digit PIN without screen sharing.
    pub async fn pair(&self, phone_id: &str, address: &str, pin: &str) -> Result<String, PairError> {
        let name = self.offers.lock().unwrap().hello.name.clone();
        pair_with(phone_id, address, pin, &self.pc_id, &name).await
    }

    fn update(&self, phone: &str, change: impl FnOnce(&mut PhoneLink)) {
        if let Some(slot) = self.slots.lock().unwrap().get_mut(phone) {
            change(&mut slot.link);
        }
        (self.events)(LinkEvent::Changed);
    }

    async fn run(
        &self,
        phone: &str,
        address: &str,
        key: [u8; 32],
        mut outbox: UnboundedReceiver<Message>,
        probe: Arc<Notify>,
    ) -> Result<(), String> {
        let url = format!("ws://{address}{}", lumen_link::PATH);
        // No Nagle: sound goes out in small packets that must not wait for each other.
        let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async_with_config(&url, None, true))
            .await
            .map_err(|_| "the phone did not answer".to_string())?
            .map_err(|error| format!("could not connect: {error}"))?;

        let mut session = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            let challenge: Hand = read_hand(ws.next().await)?;
            let (handshake, hello) = PcHandshake::answer(&challenge, phone, &self.pc_id, key).map_err(|error| error.to_string())?;
            ws.send(Frame::text(serde_json::to_string(&hello).expect("hands serialise"))).await.map_err(|error| error.to_string())?;
            let reply: Hand = read_hand(ws.next().await)?;
            match handshake.finish(&reply) {
                Ok(session) => Ok(session),
                Err(LinkError::Refused(code)) if code == lumen_link::secure::codes::UNKNOWN_PC || code == lumen_link::secure::codes::BAD_PROOF => {
                    Err(REFUSED.to_string())
                }
                Err(error) => Err(error.to_string()),
            }
        })
        .await
        .map_err(|_| "the phone did not finish the handshake".to_string())??;

        self.store.remember_address(phone, address);
        log::info!("Linked phone {phone} at {address}");
        self.update(phone, |link| {
            link.state = State::Linked;
        });
        let mut first = self.offers.lock().unwrap().messages();
        first.push(Message::Wants(*self.wants.lock().unwrap()));
        for message in first {
            send(&mut ws, &mut session, &message).await?;
        }
        // This PC's sound, while the phone is its speaker.
        let mut listening: Option<broadcast::Receiver<Heard>> = None;

        let mut last_sent = tokio::time::Instant::now();
        let mut last_heard = tokio::time::Instant::now();
        let mut awaiting_pong: Option<tokio::time::Instant> = None;
        loop {
            let ping_at = last_sent + lumen_link::PING_AFTER;
            let silent_at = last_heard + lumen_link::SILENT_FOR;
            tokio::select! {
                frame = ws.next() => {
                    last_heard = tokio::time::Instant::now();
                    awaiting_pong = None;
                    match frame {
                        Some(Ok(Frame::Binary(bytes))) => match session.open(&bytes) {
                            Ok(Message::Ping) => {
                                send(&mut ws, &mut session, &Message::Pong).await?;
                                last_sent = tokio::time::Instant::now();
                            }
                            Ok(Message::Pong | Message::Unknown) => {}
                            Ok(Message::Hello(hello)) => {
                                // The phone was this PC's speaker before the link dropped: it is again.
                                let resume = hello.can(features::SPEAKER) && self.get(phone).is_some_and(|link| link.speaker);
                                self.store.phone_looks(phone, &hello.model, hello.look.as_ref());
                                self.update(phone, |link| link.hello = Some(hello));
                                if resume {
                                    self.send(phone, Message::Speaker { on: true });
                                }
                            }
                            // Asked for on the phone, or stopped there.
                            Ok(Message::Speaker { on }) => {
                                log::info!("Phone {phone} {} this PC's sound", if on { "asks for" } else { "stops" });
                                if on {
                                    self.set_speaker(phone, true);
                                } else {
                                    listening = None;
                                    self.update(phone, |link| link.speaker = false);
                                }
                            }
                            Ok(Message::Status(status)) => self.update(phone, |link| link.status = Some(status)),
                            Ok(Message::Notification(mut notification)) => {
                                let arts = Arts::take(&mut notification);
                                (self.events)(LinkEvent::Notification { phone: phone.to_string(), notification: Box::new(notification), arts });
                            }
                            Ok(message) => (self.events)(LinkEvent::Message { phone: phone.to_string(), message }),
                            Err(LinkError::Malformed) => log::debug!("Skipped a link message from {phone} that could not be read"),
                            Err(error) => return Err(error.to_string()),
                        },
                        Some(Ok(Frame::Close(_))) | None => return Ok(()),
                        Some(Ok(_)) => {}
                        Some(Err(error)) => return Err(error.to_string()),
                    }
                }
                message = outbox.recv() => {
                    let Some(message) = message else {
                        // Unlinked on this PC.
                        let _ = ws.close(None).await;
                        return Ok(());
                    };
                    if let Message::Speaker { on } = message {
                        let surround = self.get(phone).and_then(|link| link.hello).is_some_and(|hello| hello.can(features::SURROUND));
                        listening = on.then(|| self.sound.listen(surround));
                    }
                    send(&mut ws, &mut session, &message).await?;
                    last_sent = tokio::time::Instant::now();
                }
                heard = async { listening.as_mut().expect("guarded").recv().await }, if listening.is_some() => match heard {
                    Ok(Heard::Sound { data, channels }) => {
                        send(&mut ws, &mut session, &Message::Sound { data: data.to_string(), channels }).await?;
                        last_sent = tokio::time::Instant::now();
                    }
                    Ok(Heard::Failed) | Err(broadcast::error::RecvError::Closed) => {
                        listening = None;
                        send(&mut ws, &mut session, &Message::Speaker { on: false }).await?;
                        self.update(phone, |link| link.speaker = false);
                    }
                    // The network held this link up: the sound it missed is too old to play.
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                },
                _ = probe.notified() => {
                    send(&mut ws, &mut session, &Message::Ping).await?;
                    let now = tokio::time::Instant::now();
                    last_sent = now;
                    let deadline = now + WAKE_PROBE_TIMEOUT;
                    awaiting_pong = Some(awaiting_pong.map_or(deadline, |current| current.min(deadline)));
                }
                _ = tokio::time::sleep_until(ping_at) => {
                    send(&mut ws, &mut session, &Message::Ping).await?;
                    let now = tokio::time::Instant::now();
                    last_sent = now;
                    if awaiting_pong.is_none() {
                        awaiting_pong = Some(now + lumen_link::PONG_TIMEOUT);
                    }
                }
                _ = tokio::time::sleep_until(awaiting_pong.unwrap_or(silent_at)), if awaiting_pong.is_some() => {
                    return Err("the phone stopped answering".into());
                }
                _ = tokio::time::sleep_until(silent_at) => return Err("the phone went quiet".into()),
            }
        }
    }

    /// Sends `message` to `phone`, if it is linked.
    pub fn send(&self, phone: &str, message: Message) -> bool {
        let slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get(phone).filter(|slot| slot.link.state == State::Linked) else { return false };
        slot.outbox.as_ref().is_some_and(|outbox| outbox.send(message).is_ok())
    }

    /// Makes `phone` this PC's speaker, or stops that. The PC keeps playing on its own device too.
    pub fn set_speaker(&self, phone: &str, on: bool) {
        self.update(phone, |link| link.speaker = on);
        self.send(phone, Message::Speaker { on });
    }

    /// Sends `message` to every linked phone. Returns how many it went to.
    pub fn broadcast(&self, message: &Message) -> usize {
        let slots = self.slots.lock().unwrap();
        slots
            .values()
            .filter(|slot| slot.link.state == State::Linked)
            .filter(|slot| slot.outbox.as_ref().is_some_and(|outbox| outbox.send(message.clone()).is_ok()))
            .count()
    }

    /// Tells every phone what this PC can do for it besides the usual, and what the phone may run here, when that
    /// changed.
    pub fn set_offers(&self, features: &[&str], commands: Vec<Command>) {
        let mut current = self.offers.lock().unwrap();
        let features = ALWAYS.iter().chain(features).map(|feature| feature.to_string()).collect();
        let offers = Offers { hello: Hello { features, ..current.hello.clone() }, commands };
        if *current != offers {
            *current = offers.clone();
            drop(current);
            for message in offers.messages() {
                self.broadcast(&message);
            }
        }
    }

    /// Tells every phone what this PC wants sent, when that changed.
    pub fn set_wants(&self, wants: Wants) {
        let mut current = self.wants.lock().unwrap();
        if *current != wants {
            *current = wants;
            drop(current);
            self.broadcast(&Message::Wants(wants));
        }
    }

    /// How to open a data connection to `phone`, while it is linked.
    pub fn door(&self, phone: &str) -> Option<Door> {
        let slots = self.slots.lock().unwrap();
        let slot = slots.get(phone).filter(|slot| slot.link.state == State::Linked)?;
        Some(Door { phone: phone.into(), address: slot.address.clone()?, key: lumen_link::link_key(&slot.key)?, pc: self.pc_id.clone() })
    }

    pub fn get(&self, phone: &str) -> Option<PhoneLink> {
        self.slots.lock().unwrap().get(phone).map(|slot| slot.link.clone())
    }

    /// The phones that are linked now: (id, name from their hello).
    pub fn linked(&self) -> Vec<(String, PhoneLink)> {
        let slots = self.slots.lock().unwrap();
        let mut list: Vec<(String, PhoneLink)> =
            slots.iter().filter(|(_, slot)| slot.link.state == State::Linked).map(|(id, slot)| (id.clone(), slot.link.clone())).collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        list
    }
}

/// The error text `run` ends with when the phone refused this PC.
const REFUSED: &str = "refused";

async fn send(ws: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, session: &mut Session, message: &Message) -> Result<(), String> {
    match tokio::time::timeout(SEND_TIMEOUT, ws.send(Frame::binary(session.seal(message)))).await {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(_) => Err("the phone takes no more data".into()),
    }
}

pub(super) fn read_hand(frame: Option<Result<Frame, tokio_tungstenite::tungstenite::Error>>) -> Result<Hand, String> {
    match frame {
        Some(Ok(Frame::Text(text))) => serde_json::from_str(text.as_str()).map_err(|_| "the phone sent an unreadable handshake".to_string()),
        Some(Ok(_)) => Err("the phone sent an unexpected handshake frame".into()),
        Some(Err(error)) => Err(error.to_string()),
        None => Err("the phone closed the link".into()),
    }
}

async fn pair_with(phone_id: &str, address: &str, pin: &str, pc_id: &str, pc_name: &str) -> Result<String, PairError> {
    let url = format!("ws://{address}{}", lumen_link::PATH);
    let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async_with_config(&url, None, true))
        .await
        .map_err(|_| PairError::Failed("The phone did not answer.".into()))?
        .map_err(|error| PairError::Failed(format!("Could not connect: {error}")))?;

    let result = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let challenge: Hand = read_hand(ws.next().await).map_err(PairError::Failed)?;
        if let Hand::Error { code, retry_after } = &challenge {
            return Err(map_pair_refusal(code, *retry_after));
        }
        let request = PcHandshake::pair_request(&challenge, phone_id, pin, pc_id, pc_name).map_err(|error| PairError::Failed(error.to_string()))?;
        ws.send(Frame::text(serde_json::to_string(&request).expect("hands serialise")))
            .await
            .map_err(|error| PairError::Failed(error.to_string()))?;
        let reply: Hand = read_hand(ws.next().await).map_err(PairError::Failed)?;
        PcHandshake::finish_pair(&reply).map_err(|error| match error {
            WirePairError::Refused { code, retry_after } => map_pair_refusal(&code, retry_after),
            WirePairError::Protocol(reason) => PairError::Failed(format!("Unexpected response: {reason}")),
        })
    })
    .await
    .map_err(|_| PairError::Failed("The phone did not finish pairing.".into()))?;
    let _ = ws.close(None).await;
    result
}

fn map_pair_refusal(code: &str, retry_after: Option<u64>) -> PairError {
    match code {
        lumen_link::secure::codes::BAD_PIN => PairError::BadPin,
        lumen_link::secure::codes::LOCKED => PairError::Locked(retry_after.unwrap_or(60_000)),
        lumen_link::secure::codes::OFF => PairError::Off,
        lumen_link::secure::codes::VERSION => PairError::Unsupported,
        other => PairError::Failed(format!("The phone refused pairing ({other}).")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::PhoneHandshake;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn pair_with_handles_success_and_refusals() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let expected_key = "ab".repeat(32);
        let server_key = expected_key.clone();
        let server = tokio::spawn(async move {
            for mode in ["ok", "bad-pin", "locked", "off"] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                if mode == "off" {
                    let err = Hand::Error { code: lumen_link::secure::codes::OFF.into(), retry_after: None };
                    ws.send(Frame::text(serde_json::to_string(&err).unwrap())).await.unwrap();
                    let _ = ws.next().await;
                    continue;
                }
                let (_, challenge) = PhoneHandshake::start("phone-1");
                ws.send(Frame::text(serde_json::to_string(&challenge).unwrap())).await.unwrap();
                let Some(Ok(Frame::Text(text))) = ws.next().await else { panic!("expected pair request") };
                let Hand::Pair { .. } = serde_json::from_str::<Hand>(text.as_str()).unwrap() else { panic!("expected Hand::Pair") };
                let reply = match mode {
                    "ok" => Hand::Paired { key: server_key.clone() },
                    "bad-pin" => Hand::Error { code: lumen_link::secure::codes::BAD_PIN.into(), retry_after: None },
                    "locked" => Hand::Error { code: lumen_link::secure::codes::LOCKED.into(), retry_after: Some(15_000) },
                    _ => unreachable!(),
                };
                ws.send(Frame::text(serde_json::to_string(&reply).unwrap())).await.unwrap();
            }
        });
        assert_eq!(pair_with("phone-1", &addr, "123456", "pc-1", "Desk").await, Ok(expected_key));
        assert_eq!(pair_with("phone-1", &addr, "000000", "pc-1", "Desk").await, Err(PairError::BadPin));
        assert_eq!(pair_with("phone-1", &addr, "000000", "pc-1", "Desk").await, Err(PairError::Locked(15_000)));
        assert_eq!(pair_with("phone-1", &addr, "123456", "pc-1", "Desk").await, Err(PairError::Off));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn wake_probe_drops_silent_connection_promptly() {
        let raw_key = "cd".repeat(32);
        let key = lumen_link::link_key(&raw_key).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let (hs, challenge) = PhoneHandshake::start("phone-1");
            ws.send(Frame::text(serde_json::to_string(&challenge).unwrap())).await.unwrap();
            let Some(Ok(Frame::Text(text))) = ws.next().await else { panic!("no hello") };
            let hello: Hand = serde_json::from_str(text.as_str()).unwrap();
            let (_, ok, _session) = hs.finish(&hello, |_| Some(key)).unwrap();
            ws.send(Frame::text(serde_json::to_string(&ok).unwrap())).await.unwrap();
            // Hold the socket open silently without replying to pings.
            tokio::time::sleep(Duration::from_secs(6)).await;
        });

        let store = Arc::new(Store::open_memory_for_test());
        let links = Arc::new(Links {
            store: Arc::clone(&store),
            slots: Mutex::new(HashMap::new()),
            wants: Mutex::new(Wants::default()),
            wake: Arc::new(Notify::new()),
            events: Arc::new(|_| {}),
            pc_id: "pc-1234567890123456".into(),
            offers: Mutex::new(Offers { hello: Hello::default(), commands: Vec::new() }),
            sound: PcSound::new(),
        });
        let (tx, rx) = unbounded_channel();
        let probe = Arc::new(Notify::new());
        let trigger = Arc::clone(&probe);
        let run_links = Arc::clone(&links);
        let task = tokio::spawn(async move { run_links.run("phone-1", &addr, key, rx, probe).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        let started = Instant::now();
        trigger.notify_one();
        let result = task.await.unwrap();
        assert_eq!(result, Err("the phone stopped answering".into()));
        assert!(started.elapsed() < Duration::from_secs(4), "took {:?}", started.elapsed());
        drop(tx);
        drop(store);
        server.abort();
    }
}
