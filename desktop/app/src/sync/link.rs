//! Keeps this PC linked to saved phones: one connection per phone while it is reachable, opened again after a
//! drop, with longer waits after each failure. What a phone sends goes to the window thread as `LinkEvent`s. A link with
//! nothing to say stays silent, so that the phone can sleep (see `lumen_link::pulse`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lumen_link::door::Door;
use lumen_link::greet::{introduce, Private, Proof, Trouble};
use lumen_link::message::{features, Command};
use lumen_link::pulse::{time_for, Beat, Pulse, ANSWER_WITHIN};
use lumen_link::relay::Role;
use lumen_link::remote::{Device, Socket};
use lumen_link::secure::v2::Transport;
use lumen_link::secure::{codes, Paired, Pairing};
use lumen_link::{Channel, Hello, LinkError, Message, Notification, Status};
use tokio::net::TcpStream;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::{broadcast, Notify};
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::discovery::Discovery;
use crate::media::pc_sound::{Heard, PcSound};
use crate::notes::art::Arts;
use crate::store::Store;
use crate::sync::data;

/// How long a phone that can also be reached through a server has to answer on the local network.
const LOCAL_PROBE: Duration = Duration::from_millis(800);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(4);
/// A phone that takes no data for this long is gone, however the connection looks. A large message gets more time.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline for an active ping triggered after a wake, unlock, or network change.
const WAKE_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// The same three through a server, where a large message takes longer and a phone asleep may answer late.
const REMOTE_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_SILENT_FOR: Duration = Duration::from_secs(115);
/// Pings to a phone away from home that runs on its battery, while nothing else passes.
const REMOTE_IDLE_PING: Duration = Duration::from_secs(50);
/// Upper bound between supervisor passes while waiting on a phone or retry.
const TICK: Duration = Duration::from_secs(2);
/// Upper bound between supervisor passes when every wanted phone is already running.
const IDLE_TICK: Duration = Duration::from_secs(30);
/// Older phones do not report ringing. Bound the local indication to their auto-stop time.
const RING_FOR: Duration = Duration::from_secs(30);
/// Reconnect delays after a drop (`failures == 0`) or repeated failed attempts.
const BACKOFF_MS: [u64; 7] = [250, 500, 1000, 2000, 5000, 10_000, 15_000];
/// A phone that refused this PC is asked again this rarely, in case it saved the PC again with the same key.
const REFUSED_RETRY: Duration = Duration::from_secs(300);
/// How long the server takes the code that enrolls the phone after this PC, a little less than its ten minutes.
const PARTNER_CODE_LASTS: Duration = Duration::from_secs(9 * 60);
/// Waits between tries to reach the server.
const RELAY_WAITS: [u64; 6] = [1, 3, 5, 10, 30, 60];

type Connected = (Socket, Transport);

/// Enrolls a phone on the server this PC just signed in to.
struct Partner {
    server: String,
    code: String,
    made: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairError {
    BadPin,
    Locked(u64),
    Off,
    /// The phone's Lumen is from before the PIN was kept to itself.
    Outdated,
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
            PairError::Outdated => write!(f, "Update PhoneDeskSync on the phone first. The one there can't pair safely."),
            PairError::Failed(reason) => write!(f, "{reason}"),
        }
    }
}

pub use lumen_link::message::Wants;

/// Ping follows buffered audio on the same ordered channel. A Pong proves the phone
/// consumed those frames. Discard new samples before allocating any AEAD counters
/// if the phone stalls, leaving room for control traffic on the relay.
#[derive(Default)]
struct AudioWindow {
    in_flight: u8,
    awaiting: Option<u8>,
}

impl AudioWindow {
    fn admit(&mut self) -> bool {
        if self.in_flight >= 16 { return false; }
        self.in_flight += 1;
        true
    }

    fn probe(&mut self, keepalive: bool) -> bool {
        if self.awaiting.is_some() || (!keepalive && self.in_flight < 4) { return false; }
        self.awaiting = Some(self.in_flight);
        true
    }

    fn acknowledge(&mut self) {
        self.in_flight -= self.awaiting.take().unwrap_or(0);
    }
}

#[derive(Debug)]
pub enum LinkEvent {
    /// A phone linked, unlinked, or sent its hello or status: the windows may show something new.
    Changed,
    /// A phone sent something for the rest of the app.
    Message { phone: String, message: Message },
    /// A phone sent a notification. Its pictures are read already, which takes too long for the window thread.
    Notification { phone: String, notification: Box<Notification>, arts: Arts },
    /// The link to a phone ended before it said that the last copy sent to it arrived.
    Undelivered { phone: String },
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
    pub remote: bool,
    /// The server's monthly allowance is used: away from home only messages pass, no sound.
    pub limited: bool,
    /// Why the server can't be used, while the phone isn't linked.
    pub trouble: Option<&'static str>,
    pub hello: Option<Hello>,
    pub status: Option<Status>,
    /// The phone is this PC's speaker. Stays on while the phone is away, so it goes on once the phone is back.
    pub speaker: bool,
    /// The phone is ringing to be found.
    pub ringing: bool,
}

impl PhoneLink {
    /// Whether the phone, linked now, can do `feature`.
    pub fn can(&self, feature: &str) -> bool {
        self.state == State::Linked && self.hello.as_ref().is_some_and(|hello| hello.can(feature))
    }

    /// The phone is on another network and can show its screen from there.
    pub fn shows_screen(&self) -> bool {
        self.remote && self.can(features::SCREEN)
    }
}

/// What a phone away from this network and its viewer say to each other, inside the remote link.
pub struct ScreenLine {
    links: Arc<Links>,
    phone: String,
    said: UnboundedReceiver<serde_json::Value>,
    /// The server's name and this PC's key to its way for video.
    pub door: (String, Door),
}

impl ScreenLine {
    pub fn send(&self, data: serde_json::Value) -> bool {
        self.links.send(&self.phone, Message::Screen { data })
    }

    /// What the phone said; `None` once the remote link has ended.
    pub async fn next(&mut self) -> Option<serde_json::Value> {
        self.said.recv().await
    }
}

/// Where a linked phone is.
pub enum Reach {
    /// On this network, at this address.
    Here(Option<std::net::IpAddr>),
    /// On another one: the server's name and this PC's key to its way for video.
    Away((String, Door)),
}

struct Slot {
    link: PhoneLink,
    key: String,
    relay: Option<Device>,
    address: Option<String>,
    /// The phone's last mDNS announcement, as discovery tells them apart.
    announced: Option<String>,
    was_seen: bool,
    outbox: Option<UnboundedSender<Message>>,
    probe: Option<Arc<Notify>>,
    door: Option<(String, Door)>,
    /// The viewer that watches over the remote link.
    screen: Option<UnboundedSender<serde_json::Value>>,
    running: bool,
    failures: u32,
    retry_at: Instant,
}

/// This probe allocation belongs to exactly one connection attempt. An old
/// task keeps its Arc alive, so even removing/recreating the same phone slot
/// cannot accidentally make that task current again.
struct Attempt {
    key: [u8; 32],
    probe: Arc<Notify>,
}

impl Slot {
    fn waiting(key: &str, now: Instant) -> Self {
        Self {
            link: PhoneLink { state: State::Waiting, remote: false, limited: false, trouble: None, hello: None, status: None, speaker: false, ringing: false },
            key: key.to_string(), relay: None, address: None, announced: None, was_seen: false,
            outbox: None, probe: None, door: None, screen: None,
            running: false, failures: 0, retry_at: now,
        }
    }

    fn belongs_to(&self, attempt: &Attempt) -> bool {
        self.running && self.probe.as_ref().is_some_and(|probe| Arc::ptr_eq(probe, &attempt.probe))
            && lumen_link::link_key(&self.key) == Some(attempt.key)
    }

    /// Has the running link ask its phone for a sign of life now.
    fn check(&self) {
        if let Some(probe) = &self.probe {
            probe.notify_one();
        }
    }
}

pub struct Links {
    store: Arc<Store>,
    discovery: Option<Arc<Discovery>>,
    slots: Mutex<HashMap<String, Slot>>,
    wants: Mutex<Wants>,
    partners: Mutex<HashMap<String, Partner>>,
    wake: Arc<Notify>,
    /// Discovery saw something change: links through a server look for their phone on this network again.
    sighted: Notify,
    /// This PC woke up or changed networks: waits for a server end early.
    stirred: Notify,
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
    /// Phones may control this PC from other networks too.
    far_controls: bool,
}

impl Offers {
    /// What to tell a phone; `far` when it is on another network, where some of it doesn't work.
    fn messages(&self, far: bool) -> Vec<Message> {
        let mut hello = self.hello.clone();
        let controls = |feature: &str| self.far_controls && features::CONTROLS.contains(&feature);
        hello.features.retain(|feature| !far || features::goes_far(feature) || controls(feature));
        let takes_commands = hello.can(features::REMOTE);
        let mut messages = vec![Message::Hello(hello)];
        if takes_commands {
            messages.push(Message::Commands { commands: self.commands.clone() });
        }
        messages
    }
}

/// What every PC with this Lumen can do, whatever the settings.
const ALWAYS: [&str; 9] = [
    features::NOTIFICATIONS,
    features::CLIPBOARD,
    features::PICTURES,
    features::STATUS,
    features::RING,
    features::RING_STATE,
    features::SPEAKER,
    features::AWAY,
    features::CALM,
];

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
            partners: Mutex::default(),
            wake: Arc::new(Notify::new()),
            sighted: Notify::new(),
            stirred: Notify::new(),
            events,
            pc_id: store.get().pc_id,
            store,
            discovery: Some(Arc::clone(&discovery)),
            offers: Mutex::new(Offers { hello, commands: Vec::new(), far_controls: false }),
            sound: PcSound::new(),
        });
        let supervisor = Arc::clone(&links);
        runtime.spawn(async move {
            loop {
                let (next_retry, all_running) = supervisor.tick(&discovery);
                let ceiling = tokio::time::Instant::now() + if all_running { IDLE_TICK } else { TICK };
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
        self.sighted.notify_waiters();
        self.wake.notify_one();
    }

    /// Probes every linked phone immediately and clears backoff on waiting phones after wake, unlock, or network change.
    pub fn verify_and_wake(&self) {
        let now = Instant::now();
        {
            let mut slots = self.slots.lock().unwrap();
            for slot in slots.values_mut() {
                if slot.link.state == State::Linked {
                    slot.check();
                } else if !slot.running && slot.link.state != State::Refused {
                    slot.failures = 0;
                    slot.retry_at = now;
                }
            }
        }
        self.stirred.notify_waiters();
        self.wake.notify_one();
    }

    /// Someone looks at the phones now: makes sure that those shown as linked are. One heard a moment ago isn't asked.
    pub fn look(&self) {
        for slot in self.slots.lock().unwrap().values().filter(|slot| slot.link.state == State::Linked) {
            if let Some(outbox) = &slot.outbox {
                let _ = outbox.send(Message::Ping);
            }
        }
    }

    /// How long the link to `phone` may be silent before this PC asks. A phone that left without a word and came back
    /// announces itself; where this PC doesn't hear that, only asking shows that the old connection is dead. One with
    /// Remote Link may have left for good and waits at the server until this PC notices.
    fn calm_for(&self, phone: &str) -> Duration {
        let returns = self.slots.lock().unwrap().get(phone).is_some_and(|slot| slot.announced.is_some() && slot.relay.is_none());
        if returns { lumen_link::CALM_FOR } else { lumen_link::CALM_UNHEARD_FOR }
    }

    /// Starts links that should be up and stops those that should not. Returns the earliest retry time
    /// and whether every wanted phone is already running (allowing a longer idle sleep).
    fn tick(self: &Arc<Self>, discovery: &Arc<Discovery>) -> (Option<Instant>, bool) {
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
        let mut all_running = true;
        let before = slots.len();
        slots.retain(|id, _| wanted.contains_key(id));
        changed |= slots.len() != before;
        let now = Instant::now();
        for (id, key) in wanted {
            let slot = slots.entry(id.clone()).or_insert_with(|| {
                changed = true;
                Slot::waiting(key, now)
            });
            let relay = settings.phones[id].relay.clone().filter(|r| r.enabled);
            if slot.key != *key || slot.relay != relay {
                slot.relay = relay.clone();
                // Saved again with a new key: start over with it.
                slot.key = key.clone();
                slot.outbox = None;
                slot.probe = None;
                slot.running = false;
                slot.failures = 0;
                slot.retry_at = now;
                slot.link.trouble = None;
                if slot.link.state == State::Refused {
                    slot.link.state = State::Waiting;
                    changed = true;
                }
            }
            // With Remote Link on, a phone that is not on this network is asked for through the server.
            let seen = discovery.phone(id).filter(|phone| phone.link);
            if let Some(phone) = &seen {
                if !slot.was_seen {
                    slot.was_seen = true;
                    if slot.link.state != State::Refused {
                        slot.failures = 0;
                        slot.retry_at = now;
                    }
                }
                // It came back to the network: the connection from before is likely dead, though nothing said so.
                if slot.announced != phone.announced {
                    slot.announced = phone.announced.clone();
                    if slot.link.state == State::Linked && !slot.link.remote {
                        slot.check();
                    }
                }
                if slot.address.as_deref() != Some(phone.address.as_str()) {
                    if !slot.running {
                        slot.failures = 0;
                        slot.retry_at = now;
                    } else if slot.link.state == State::Linked {
                        // A link through a server looks for the phone here by itself.
                        if !slot.link.remote {
                            slot.address = Some(phone.address.clone());
                            slot.check();
                        }
                    } else if relay.is_none() {
                        // Phone moved while a previous attempt was still connecting: replace it immediately.
                        slot.outbox = None;
                        slot.probe = None;
                        slot.running = false;
                        slot.failures = 0;
                        slot.retry_at = now;
                    }
                }
            } else {
                if std::mem::take(&mut slot.was_seen) && slot.link.state == State::Linked && !slot.link.remote {
                    // It left this network, or only its page is slow to answer: the link itself knows.
                    slot.check();
                }
                if relay.is_none() {
                    all_running = false;
                    if !slot.running && !matches!(slot.link.state, State::Waiting | State::Refused) {
                        slot.link.state = State::Waiting;
                        changed = true;
                    }
                    continue;
                }
            }
            if slot.running {
                continue;
            }
            all_running = false;
            if now < slot.retry_at {
                next_retry = Some(next_retry.map_or(slot.retry_at, |earliest| earliest.min(slot.retry_at)));
                continue;
            }
            let Some(key) = lumen_link::link_key(&slot.key) else { continue };
            let (sender, receiver) = unbounded_channel();
            let probe = Arc::new(Notify::new());
            slot.outbox = Some(sender);
            slot.probe = Some(Arc::clone(&probe));
            slot.address = seen.map(|phone| phone.address);
            slot.running = true;
            slot.link.ringing = false;
            if slot.link.state != State::Refused {
                slot.link.state = State::Connecting;
                changed = true;
            }
            let attempt = Attempt { key, probe };
            let links = Arc::clone(self);
            let id = id.clone();
            let discovery = discovery.clone();
            tokio::spawn(async move {
                let result = links.run(&id, &discovery, relay, &attempt, receiver).await;
                links.finished(&id, &attempt, result);
            });
        }
        drop(slots);
        if changed {
            (self.events)(LinkEvent::Changed);
        }
        (next_retry, all_running)
    }

    fn attempt_slot<'a>(&self, slots: &'a mut HashMap<String, Slot>, phone: &str, attempt: &Attempt) -> Option<&'a mut Slot> {
        let slot = slots.get_mut(phone).filter(|slot| slot.belongs_to(attempt))?;
        self.store.active_pair(phone).filter(|saved| saved.key == attempt.key)?;
        Some(slot)
    }

    fn finished(&self, phone: &str, attempt: &Attempt, result: Result<(), String>) {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = self.attempt_slot(&mut slots, phone, attempt) else { return };
        slot.running = false;
        slot.outbox = None;
        slot.screen = None;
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
        slot.link.ringing = false;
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

    async fn lan(&self, phone: &str, address: &str, key: [u8; 32]) -> Result<Connected, String> {
        let url = format!("ws://{address}{}", lumen_link::PATH);
        // No Nagle: sound goes out in small packets that must not wait for each other.
        let (mut ws, _) = tokio::time::timeout(HANDSHAKE_TIMEOUT, tokio_tungstenite::connect_async_with_config(&url, None, true))
            .await
            .map_err(|_| "the phone did not answer".to_string())?
            .map_err(|error| format!("could not connect: {error}"))?;

        let saved = self.store.active_pair(phone).filter(|saved| saved.key == key).ok_or(SUPERSEDED)?;
        let proof = Proof::Saved(saved);
        let greeting = tokio::time::timeout(HANDSHAKE_TIMEOUT, introduce(&mut ws, Channel::Link, phone, &proof)).await;
        let session = greeting.map_err(|_| "the phone did not finish the handshake".to_string())?.map_err(|trouble| match trouble {
            Trouble::Turned(LinkError::Refused(code)) if code == codes::UNKNOWN_PC || code == codes::BAD_PROOF => REFUSED.to_string(),
            trouble => trouble.to_string(),
        })?;
        Ok((ws, Transport::Lan(session)))
    }

    /// Publish only the successful LAN proof for the still-current attempt.
    /// The discovery check and key-checked persistent write happen while the
    /// slot cannot be replaced by the supervisor.
    fn confirm_lan(&self, phone: &str, attempt: &Attempt, address: &str, fresh: bool,
                   still_discovered: impl FnOnce() -> bool) -> Result<(), String> {
        let mut slots = self.slots.lock().unwrap();
        let slot = self.attempt_slot(&mut slots, phone, attempt).ok_or(SUPERSEDED)?;
        if !still_discovered() || !self.store.remember_authenticated_address(phone, attempt.key, address, fresh) {
            return Err(SUPERSEDED.into());
        }
        slot.address = Some(address.to_string());
        log::info!("Phone {phone} answered at {address}");
        Ok(())
    }

    /// The phone on the local network, where discovery sees it now.
    async fn nearby(&self, phone: &str, discovery: &Discovery, attempt: &Attempt) -> Result<Connected, String> {
        let local = discovery.phone(phone).filter(|p| p.link).ok_or("Waiting for Wi-Fi")?;
        let connected = self.lan(phone, &local.address, attempt.key).await?;
        let fresh = matches!(&connected.1, Transport::Lan(session) if session.is_fresh());
        self.confirm_lan(phone, attempt, &local.address, fresh, || {
            discovery.phone(phone).is_some_and(|p| p.link && p.address == local.address && p.announced == local.announced)
        })?;
        Ok(connected)
    }

    /// The same, for a phone that can also be reached through a server: that must not wait long for this.
    async fn probe(&self, phone: &str, discovery: &Discovery, attempt: &Attempt) -> Result<Connected, String> {
        tokio::time::timeout(LOCAL_PROBE, self.nearby(phone, discovery, attempt)).await.map_err(|_| "Wi-Fi timed out".to_string())?
    }

    async fn rediscover(&self, phone: &str, discovery: &Discovery, attempt: &Attempt) -> Result<Connected, String> {
        loop {
            tokio::select! {
                // Discovery has news: the phone may just have come home.
                _ = self.sighted.notified() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
            let current = {
                let mut slots = self.slots.lock().unwrap();
                self.attempt_slot(&mut slots, phone, attempt).is_some()
            };
            if !current { return Err(SUPERSEDED.into()); }
            if let Ok(connected) = self.probe(phone, discovery, attempt).await {
                return Ok(connected);
            }
        }
    }

    /// The phone through the server. A server that is full, away or done with this PC never stops the search for the
    /// phone on the local network, which goes on next to this.
    async fn through_relay(&self, phone: &str, relay: &Device, attempt: &Attempt) -> Result<Connected, String> {
        let mut failures = 0;
        loop {
            let trouble = match relay.connect(Role::Pc, &attempt.key).await {
                Ok(remote) => {
                    let mut slots = self.slots.lock().unwrap();
                    let slot = self.attempt_slot(&mut slots, phone, attempt).ok_or(SUPERSEDED)?;
                    slot.link.limited = remote.limited;
                    slot.door = remote.door;
                    return Ok((remote.socket, remote.transport));
                }
                Err(trouble) => trouble,
            };
            log::debug!("No link to phone {phone} through the server: {}", trouble.text());
            {
                let mut slots = self.slots.lock().unwrap();
                let slot = self.attempt_slot(&mut slots, phone, attempt).ok_or(SUPERSEDED)?;
                slot.link.state = State::Waiting;
                slot.link.trouble = Some(trouble.text());
            }
            (self.events)(LinkEvent::Changed);
            let Some(wait) = trouble.wait() else { return std::future::pending().await };
            let least = Duration::from_secs(RELAY_WAITS[failures.min(RELAY_WAITS.len() - 1)]);
            failures += 1;
            tokio::select! {
                _ = tokio::time::sleep(wait.max(least)) => {}
                // This PC woke up or changed networks. A server that asked for time still gets it.
                _ = self.stirred.notified(), if wait.is_zero() => failures = 0,
            }
        }
    }

    async fn run(
        &self,
        phone: &str,
        discovery: &Discovery,
        relay: Option<Device>,
        attempt: &Attempt,
        mut outbox: UnboundedReceiver<Message>,
    ) -> Result<(), String> {
        let connection = async {
            let Some(relay) = &relay else { return self.nearby(phone, discovery, attempt).await };
            match self.probe(phone, discovery, attempt).await {
                Ok(lan) => Ok(lan),
                Err(_) => tokio::select! {
                    lan = self.rediscover(phone, discovery, attempt) => lan,
                    remote = self.through_relay(phone, relay, attempt) => remote,
                }
            }
        };
        // Prefer cancellation if both the outbox closure and a proof are ready.
        let connected = tokio::select! {
            biased;
            _ = outbox.recv() => return Ok(()),
            result = connection => result?,
        };
        if connected.1.remote() {
            tokio::select! {
                result = self.exchange(phone, connected, &mut outbox, attempt) => return result,
                lan = self.rediscover(phone, discovery, attempt) => {
                    // The authenticated LAN session is ready. Dropping exchange closes WSS.
                    return self.exchange(phone, lan?, &mut outbox, attempt).await;
                }
            }
        }
        self.exchange(phone, connected, &mut outbox, attempt).await
    }

    async fn exchange(
        &self,
        phone: &str,
        (mut ws, mut session): Connected,
        outbox: &mut UnboundedReceiver<Message>,
        attempt: &Attempt,
    ) -> Result<(), String> {
        let remote = session.remote();
        {
            let mut slots = self.slots.lock().unwrap();
            let slot = self.attempt_slot(&mut slots, phone, attempt).ok_or(SUPERSEDED)?;
            // Publish the first linked state only for the same attempt that
            // completed its proof. Never initialize a replacement's data door.
            slot.screen = None;
            slot.link.hello = None;
            slot.link.ringing = false;
            slot.link.state = State::Linked;
            slot.link.trouble = None;
            slot.link.remote = remote;
            slot.link.limited &= remote;
        }
        (self.events)(LinkEvent::Changed);
        let mut first = self.offers.lock().unwrap().messages(remote);
        first.push(Message::Wants(*self.wants.lock().unwrap()));
        for message in first {
            send(&mut ws, &mut session, &message).await?;
        }
        let mut pulse = Pulse::new(Instant::now());
        // What tells whether the last copy arrived.
        let mut copy: Option<u64> = None;
        let result = self.keep(phone, &mut ws, &mut session, outbox, attempt, &mut pulse, &mut copy).await;
        // Here and not in `finished`, which leaves out a phone that was removed or has Phone Link off now.
        if let Some(discovery) = self.discovery.as_ref().filter(|_| !remote) {
            discovery.not_told(phone);
        }
        let unsent = std::iter::from_fn(|| outbox.try_recv().ok()).any(|message| matches!(message, Message::Clip(_)));
        if unsent || copy.is_some_and(|receipt| !pulse.arrived(receipt)) {
            (self.events)(LinkEvent::Undelivered { phone: phone.to_string() });
        }
        result
    }

    /// Passes messages both ways until the link ends.
    #[allow(clippy::too_many_arguments)]
    async fn keep(
        &self,
        phone: &str,
        ws: &mut WebSocketStream<MaybeTlsStream<TcpStream>>,
        session: &mut Transport,
        outbox: &mut UnboundedReceiver<Message>,
        attempt: &Attempt,
        pulse: &mut Pulse,
        copy: &mut Option<u64>,
    ) -> Result<(), String> {
        let remote = session.remote();
        let limited = self.get(phone).is_some_and(|link| link.limited);
        // This PC's sound, while the phone is its speaker.
        let mut listening: Option<broadcast::Receiver<Heard>> = None;
        let mut ring_until: Option<tokio::time::Instant> = None;
        let mut audio = AudioWindow::default();
        let started = Instant::now();
        loop {
            if remote {
                let idle = listening.is_none() && !self.get(phone).is_some_and(|p| p.status.is_some_and(|s| s.charging));
                pulse.by_clock(if idle { REMOTE_IDLE_PING } else { lumen_link::PING_AFTER }, REMOTE_SILENT_FOR);
            } else if pulse.is_calm() {
                // Sound keeps the phone awake as it is, and must not play to a phone that left.
                pulse.calm(if listening.is_some() { lumen_link::PING_AFTER } else { self.calm_for(phone) });
            }
            tokio::select! {
                _ = tokio::time::sleep_until((started + lumen_link::secure::v2::LIFETIME).into()), if remote => return Ok(()),
                frame = ws.next() => {
                    pulse.heard(Instant::now());
                    match frame {
                        Some(Ok(Frame::Binary(bytes))) => match session.open(&bytes) {
                            Ok(Message::Ping) => {
                                send(ws, session, &Message::Pong).await?;
                                pulse.sent(Instant::now(), false);
                            }
                            Ok(Message::Pong) => {
                                pulse.answered();
                                audio.acknowledge();
                            }
                            Ok(Message::Unknown) => {}
                            Ok(Message::Live { on }) if !remote => {
                                if let Some(discovery) = &self.discovery {
                                    discovery.told(phone, on);
                                }
                            }
                            Ok(Message::Hello(hello)) => {
                                if hello.can(features::CALM) && !remote {
                                    pulse.calm(self.calm_for(phone));
                                } else {
                                    pulse.steady();
                                }
                                // The phone was this PC's speaker before the link dropped: it is again.
                                let resume = hello.can(features::SPEAKER) && self.get(phone).is_some_and(|link| link.speaker);
                                self.store.phone_looks(phone, &hello.model, hello.look.as_ref());
                                let can_ring = hello.can(features::RING);
                                let reports_ring = hello.can(features::RING_STATE);
                                if !can_ring || reports_ring { ring_until = None; }
                                {
                                    let mut slots = self.slots.lock().unwrap();
                                    let slot = self.attempt_slot(&mut slots, phone, attempt).ok_or(SUPERSEDED)?;
                                    slot.link.hello = Some(hello);
                                    if !can_ring && !reports_ring { slot.link.ringing = false; }
                                }
                                (self.events)(LinkEvent::Changed);
                                self.hand_over(phone);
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
                            Ok(Message::Ring { on }) => {
                                // Only phones advertising state reports are authoritative.
                                self.report_ring(phone, attempt, on, true)?;
                            }
                            // The person turned on Remote Link on the phone. Never taken through a server.
                            Ok(Message::Away { server, code }) if !remote => self.join(phone, server, code),
                            Ok(Message::Screen { data }) => {
                                if let Some(screen) = self.slots.lock().unwrap().get(phone).and_then(|slot| slot.screen.as_ref()) {
                                    let _ = screen.send(data);
                                }
                            }
                            // Not offered that far away, unless the person allows it.
                            Ok(Message::Remote(_) | Message::Run { .. } | Message::Desktop { .. }) if remote && !self.store.get().remote_away => {
                                log::warn!("Phone {phone} asked to control this PC through a server; ignored");
                            }
                            Ok(Message::Status(status)) => self.update(phone, |link| link.status = Some(status)),
                            Ok(Message::Notification(mut notification)) => {
                                let arts = Arts::take(&mut notification);
                                (self.events)(LinkEvent::Notification { phone: phone.to_string(), notification: Box::new(notification), arts });
                            }
                            Ok(message) => (self.events)(LinkEvent::Message { phone: phone.to_string(), message }),
                            Err(LinkError::Malformed) if !remote => log::debug!("Skipped a link message from {phone} that could not be read"),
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
                    if limited && message == (Message::Speaker { on: true }) {
                        self.update(phone, |link| link.speaker = false);
                        continue;
                    }
                    if let Message::Speaker { on } = message {
                        let surround = self.get(phone).and_then(|link| link.hello).is_some_and(|hello| hello.can(features::SURROUND));
                        listening = on.then(|| self.sound.listen(surround));
                    }
                    if let Message::Ring { on } = &message {
                        let mut slots = self.slots.lock().unwrap();
                        let slot = self.attempt_slot(&mut slots, phone, attempt).ok_or(SUPERSEDED)?;
                        if *on && !slot.link.can(features::RING) { continue; }
                        if !slot.link.can(features::RING_STATE) {
                            ring_until = (*on).then(|| tokio::time::Instant::now() + RING_FOR);
                        }
                    }
                    if message == Message::Ping {
                        if !pulse.is_fresh(Instant::now()) {
                            ask(ws, session, pulse, &mut audio, if remote { REMOTE_PROBE_TIMEOUT } else { ANSWER_WITHIN }).await?;
                        }
                        continue;
                    }
                    if matches!(message, Message::Clip(_)) {
                        *copy = pulse.receipt();
                    }
                    send(ws, session, &message).await?;
                    pulse.sent(Instant::now(), true);
                }
                heard = async { listening.as_mut().expect("guarded").recv().await }, if listening.is_some() => match heard {
                    Ok(Heard::Sound { data, channels }) => {
                        if remote && !audio.admit() { continue; }
                        send(ws, session, &Message::Opus { data: data.to_vec(), channels }).await?;
                        if remote && audio.probe(false) {
                            send(ws, session, &Message::Ping).await?;
                        }
                        pulse.sent(Instant::now(), false);
                    }
                    Ok(Heard::Failed) | Err(broadcast::error::RecvError::Closed) => {
                        listening = None;
                        send(ws, session, &Message::Speaker { on: false }).await?;
                        pulse.sent(Instant::now(), true);
                        self.update(phone, |link| link.speaker = false);
                    }
                    // The network held this link up: the sound it missed is too old to play.
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                },
                _ = async { tokio::time::sleep_until(ring_until.expect("guarded")).await }, if ring_until.is_some() => {
                    ring_until = None;
                    self.report_ring(phone, attempt, false, false)?;
                }
                _ = attempt.probe.notified() => ask(ws, session, pulse, &mut audio, if remote { REMOTE_PROBE_TIMEOUT } else { WAKE_PROBE_TIMEOUT }).await?,
                _ = tokio::time::sleep_until(pulse.next().into()) => match pulse.beat(Instant::now()) {
                    // Through a server a late answer is fine, and the silence tells in the end.
                    Some(Beat::Ask) => ask(ws, session, pulse, &mut audio, if remote { REMOTE_SILENT_FOR } else { pulse.answer_within() }).await?,
                    Some(Beat::Unanswered) => return Err("the phone stopped answering".into()),
                    Some(Beat::Silent) => return Err("the phone went quiet".into()),
                    None => {}
                },
            }
        }
    }

    /// Sends `message` to `phone`, if it is linked.
    pub fn send(&self, phone: &str, message: Message) -> bool {
        let slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get(phone).filter(|slot| slot.link.state == State::Linked) else { return false };
        slot.outbox.as_ref().is_some_and(|outbox| outbox.send(message).is_ok())
    }

    /// A line to the screen of a phone on another network, for one viewer. Ends the line before it.
    pub fn screen(self: &Arc<Self>, phone: &str) -> Option<ScreenLine> {
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.get_mut(phone).filter(|slot| slot.link.shows_screen())?;
        let door = slot.door.clone()?;
        let (screen, said) = unbounded_channel();
        slot.screen = Some(screen);
        Some(ScreenLine { links: Arc::clone(self), phone: phone.into(), said, door })
    }

    /// Gives the phone the code that enrolls it on the same server, now or once it is on the local network.
    pub fn share_remote(&self, phone: &str, server: &str, code: String) {
        let partner = Partner { server: server.into(), code, made: Instant::now() };
        self.partners.lock().unwrap().insert(phone.into(), partner);
        self.hand_over(phone);
    }

    fn hand_over(&self, phone: &str) {
        if !self.get(phone).is_some_and(|link| !link.remote && link.can(features::AWAY)) {
            return;
        }
        let Some(partner) = self.partners.lock().unwrap().remove(phone) else { return };
        if partner.made.elapsed() < PARTNER_CODE_LASTS {
            self.send(phone, Message::Away { server: partner.server, code: partner.code });
        }
    }

    /// Enrolls this PC with the code of a phone that signed in.
    fn join(&self, phone: &str, server: String, code: String) {
        let (store, phone) = (self.store.clone(), phone.to_string());
        let Some(key) = store.get().phones.get(&phone).and_then(|saved| lumen_link::link_key(&saved.key)) else { return };
        tokio::spawn(async move {
            match Device::enroll(&server, &code, Role::Pc, &key).await {
                Ok(device) => store.update(|settings| {
                    // Unless the phone was saved again in the meantime.
                    if let Some(saved) = settings.phones.get_mut(&phone).filter(|saved| lumen_link::link_key(&saved.key) == Some(key)) {
                        saved.relay = Some(device);
                    }
                }),
                Err(error) => log::info!("Could not follow phone {phone} to its server: {error}"),
            }
        });
    }

    /// Makes `phone` this PC's speaker, or stops that. The PC keeps playing on its own device too.
    pub fn set_speaker(&self, phone: &str, on: bool) {
        self.update(phone, |link| link.speaker = on);
        self.send(phone, Message::Speaker { on });
    }

    /// Update the ring indication only for the current authenticated session.
    fn report_ring(&self, phone: &str, attempt: &Attempt, on: bool, authoritative: bool) -> Result<bool, String> {
        let mut slots = self.slots.lock().unwrap();
        let slot = self.attempt_slot(&mut slots, phone, attempt).ok_or(SUPERSEDED)?;
        if slot.link.state != State::Linked || slot.link.can(features::RING_STATE) != authoritative {
            return Ok(false);
        }
        let changed = slot.link.ringing != on;
        slot.link.ringing = on;
        drop(slots);
        if changed { (self.events)(LinkEvent::Changed); }
        Ok(true)
    }

    /// Starts or stops ringing a currently authenticated, still-saved phone.
    pub fn set_ring(&self, phone: &str, on: bool) -> bool {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get_mut(phone) else { return false };
        if !slot.running || slot.link.state != State::Linked ||
            self.store.active_pair(phone).is_none_or(|saved| lumen_link::link_key(&slot.key) != Some(saved.key)) ||
            (on && !slot.link.can(features::RING)) {
            return false;
        }
        let sent = slot.outbox.as_ref().is_some_and(|outbox| outbox.send(Message::Ring { on }).is_ok());
        if !sent { return false; }
        // Old phones cannot acknowledge: retain a bounded local estimate.
        // On newer phones, wait for the real playback state, not queue success.
        if !slot.link.can(features::RING_STATE) {
            slot.link.ringing = on;
            drop(slots);
            (self.events)(LinkEvent::Changed);
        }
        true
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
    /// changed. `far_controls` when phones may also control it through a server.
    pub fn set_offers(&self, features: &[&str], commands: Vec<Command>, far_controls: bool) {
        let mut current = self.offers.lock().unwrap();
        let features = ALWAYS.iter().chain(features).map(|feature| feature.to_string()).collect();
        let offers = Offers { hello: Hello { features, ..current.hello.clone() }, commands, far_controls };
        if *current != offers {
            *current = offers.clone();
            drop(current);
            for (phone, link) in self.linked() {
                for message in offers.messages(link.remote) {
                    self.send(&phone, message);
                }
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

    /// The way to `phone` for a WebRTC connection, while it is linked and there is one.
    pub fn reach(&self, phone: &str) -> Option<Reach> {
        let slots = self.slots.lock().unwrap();
        let slot = slots.get(phone).filter(|slot| slot.link.state == State::Linked)?;
        if slot.link.remote {
            return slot.door.clone().map(Reach::Away);
        }
        Some(Reach::Here(slot.address.as_deref().and_then(|address| address.parse::<std::net::SocketAddr>().ok()).map(|address| address.ip())))
    }

    /// How to open a data connection to `phone`, while it is linked on this network.
    pub fn door(&self, phone: &str) -> Option<data::Door> {
        let slots = self.slots.lock().unwrap();
        let slot = slots.get(phone).filter(|slot| slot.link.state == State::Linked && !slot.link.remote)?;
        let saved = self.store.active_pair(phone).filter(|saved| lumen_link::link_key(&slot.key) == Some(saved.key))?;
        Some(data::Door { phone: phone.into(), address: slot.address.clone()?, saved })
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

#[test]
fn stalled_audio_drops_samples_until_the_phone_catches_up() {
    let mut window = AudioWindow::default();
    for index in 1..=16 {
        assert!(window.admit());
        assert_eq!(window.probe(false), index == 4);
    }
    assert!(!window.admit());
    window.acknowledge();
    assert!(window.admit());
    assert!(window.probe(false));
    window.acknowledge();
    assert_eq!(window.in_flight, 0);
    assert!(window.probe(true));
    assert!(window.admit());
    window.acknowledge();
    assert_eq!(window.in_flight, 1);
}

/// The error text `run` ends with when the phone refused this PC.
const REFUSED: &str = "refused";
const SUPERSEDED: &str = "the connection attempt changed";

async fn send(ws: &mut WebSocketStream<MaybeTlsStream<TcpStream>>, session: &mut Transport, message: &Message) -> Result<(), String> {
    let frame = match session.seal(message) {
        Ok(frame) => frame,
        // The server takes smaller messages than the local network does: a large copied picture stays here.
        Err(LinkError::TooBig) => {
            log::info!("Left out a message that is too large to send");
            return Ok(());
        }
        Err(error) => return Err(error.to_string()),
    };
    let patience = if session.remote() { REMOTE_SEND_TIMEOUT } else { SEND_TIMEOUT + time_for(frame.len()) };
    match tokio::time::timeout(patience, ws.send(Frame::binary(frame))).await {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(_) => Err("the phone takes no more data".into()),
    }
}

/// Asks the phone whether it is still there.
async fn ask(
    ws: &mut WebSocketStream<MaybeTlsStream<TcpStream>>,
    session: &mut Transport,
    pulse: &mut Pulse,
    audio: &mut AudioWindow,
    within: Duration,
) -> Result<(), String> {
    // With sound on its way through a server, a ping is too: its answer counts.
    if !session.remote() || audio.probe(true) {
        send(ws, session, &Message::Ping).await?;
    }
    pulse.asked(Instant::now(), within);
    Ok(())
}

async fn pair_with(phone_id: &str, address: &str, pin: &str, pc_id: &str, pc_name: &str) -> Result<String, PairError> {
    let url = format!("ws://{address}{}", lumen_link::PATH);
    let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async_with_config(&url, None, true))
        .await
        .map_err(|_| PairError::Failed("The phone did not answer.".into()))?
        .map_err(|error| PairError::Failed(format!("Could not connect: {error}")))?;

    let result = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let session = introduce(&mut ws, Channel::Link, phone_id, &Proof::Pin(pin.into())).await.map_err(pair_trouble)?;
        be_saved(Private::new(ws, session), pc_id, pc_name).await.map_err(PairError::Failed)
    });
    result.await.map_err(|_| PairError::Failed("The phone did not finish pairing.".into()))?
}

/// Tells the phone who to save, over the connection that the PIN opened, and gets this PC's key.
async fn be_saved(mut line: Private<Socket>, pc: &str, name: &str) -> Result<String, String> {
    line.say(&Pairing { pc: pc.into(), name: name.into() }).await?;
    let paired = line.hear::<Paired>().await?;
    line.close().await;
    paired.map(|paired| paired.key).filter(|key| lumen_link::link_key(key).is_some()).ok_or_else(|| "The phone gave no usable key.".into())
}

fn pair_trouble(trouble: Trouble) -> PairError {
    match trouble {
        Trouble::Turned(LinkError::Locked(wait)) => PairError::Locked(wait),
        Trouble::Turned(LinkError::Outdated) => PairError::Outdated,
        Trouble::Turned(LinkError::Refused(code)) => match code.as_str() {
            codes::BAD_PIN => PairError::BadPin,
            codes::OFF => PairError::Off,
            codes::VERSION => PairError::Failed("Update PhoneDeskSync on this PC first.".into()),
            other => PairError::Failed(format!("The phone refused pairing ({other}).")),
        },
        Trouble::Turned(LinkError::Impostor) => PairError::Failed("What answers there doesn't know the PIN, so it isn't your phone.".into()),
        trouble => PairError::Failed(format!("Pairing failed: {trouble}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::greet::{welcome, Welcomer};
    use lumen_link::{Hand, Saved, Who};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn pair_with_handles_success_and_refusals() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            for mode in ["ok", "bad-pin", "locked", "off", "old"] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let first = match mode {
                    "off" => Some(Hand::refusal(codes::OFF)),
                    "old" => Some(Hand::Challenge { v: 1, phone: "phone-1".into(), nonce: "00".repeat(32), fresh: None }),
                    _ => None,
                };
                if let Some(first) = first {
                    ws.send(Frame::text(serde_json::to_string(&first).unwrap())).await.unwrap();
                    let said = ws.next().await;
                    assert!(!matches!(said, Some(Ok(Frame::Text(_)))), "{mode}: the PC says no more: {said:?}");
                    continue;
                }
                let phone = Welcomer { phone_id: "phone-1", saved: &[], pin: Some("123456") };
                let greeting = welcome(&mut ws, Channel::Link, phone, |right| match mode {
                    "locked" => Err(Hand::Error { code: codes::LOCKED.into(), retry_after: Some(15_000) }),
                    _ => right.then_some(()).ok_or_else(|| Hand::refusal(codes::BAD_PIN)),
                });
                let greeting = greeting.await;
                assert_eq!(greeting.is_ok(), mode == "ok");
                let Ok((Who::Guest, mut session)) = greeting else { continue };
                let Some(Ok(Frame::Binary(frame))) = ws.next().await else { panic!("expected who to save") };
                assert_eq!(session.open_json(&frame), Ok(Pairing { pc: "pc-1".into(), name: "Desk".into() }));
                ws.send(Frame::binary(session.seal_json(&Paired { key: "ab".repeat(32) }))).await.unwrap();
            }
        });
        assert_eq!(pair_with("phone-1", &addr, "123456", "pc-1", "Desk").await, Ok("ab".repeat(32)));
        assert_eq!(pair_with("phone-1", &addr, "000000", "pc-1", "Desk").await, Err(PairError::BadPin));
        assert_eq!(pair_with("phone-1", &addr, "123456", "pc-1", "Desk").await, Err(PairError::Locked(15_000)));
        assert_eq!(pair_with("phone-1", &addr, "123456", "pc-1", "Desk").await, Err(PairError::Off));
        assert_eq!(pair_with("phone-1", &addr, "123456", "pc-1", "Desk").await, Err(PairError::Outdated));
        server.await.unwrap();
    }

    const RAW_KEY: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

    /// Takes a PC's link, as the phone.
    async fn accept(listener: TcpListener, key: [u8; 32]) -> (WebSocketStream<TcpStream>, lumen_link::Session) {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let saved = [Saved { pc: "pc-1234567890123456".into(), key, fresh: false }];
        let phone = Welcomer { phone_id: "phone-1", saved: &saved, pin: None };
        let (who, session) = welcome(&mut ws, Channel::Link, phone, |_| Ok(())).await.unwrap();
        assert_eq!(who, Who::Saved(saved[0].pc.clone()));
        (ws, session)
    }

    fn links(events: Arc<dyn Fn(LinkEvent) + Send + Sync>) -> Arc<Links> {
        let store = Arc::new(Store::open_memory_for_test());
        store.save_phone("phone-1", Some(RAW_KEY), "Phone");
        store.update(|settings| {
            settings.pc_id = "pc-1234567890123456".into();
            settings.phones.get_mut("phone-1").unwrap().fresh = false;
        });
        Arc::new(Links {
            store,
            discovery: None,
            slots: Mutex::new(HashMap::new()),
            wants: Mutex::new(Wants::default()),
            partners: Mutex::default(),
            wake: Arc::new(Notify::new()),
            sighted: Notify::new(),
            stirred: Notify::new(),
            events,
            pc_id: "pc-1234567890123456".into(),
            offers: Mutex::new(Offers { hello: Hello::default(), commands: Vec::new(), far_controls: false }),
            sound: PcSound::new(),
        })
    }

    fn test_attempt(links: &Links, probe: Arc<Notify>) -> Attempt {
        let key = lumen_link::link_key(RAW_KEY).unwrap();
        let mut slot = Slot::waiting(RAW_KEY, Instant::now());
        slot.running = true;
        slot.probe = Some(Arc::clone(&probe));
        links.slots.lock().unwrap().insert("phone-1".into(), slot);
        Attempt { key, probe }
    }

    #[test]
    fn replaced_attempt_cannot_publish_or_finish_the_current_slot() {
        let links = links(Arc::new(|_| {}));
        let old = test_attempt(&links, Arc::new(Notify::new()));
        let current = test_attempt(&links, Arc::new(Notify::new()));
        let address = "127.0.0.1:8081";
        assert!(links.confirm_lan("phone-1", &old, address, true, || true).is_err());
        links.finished("phone-1", &old, Ok(()));
        assert!(links.slots.lock().unwrap()["phone-1"].belongs_to(&current));
        assert!(links.slots.lock().unwrap()["phone-1"].address.is_none());
        assert!(links.store.get().phones["phone-1"].addresses.is_empty());
        assert!(!links.store.get().phones["phone-1"].fresh);
        assert!(links.confirm_lan("phone-1", &current, address, true, || true).is_ok());
        assert_eq!(links.slots.lock().unwrap()["phone-1"].address.as_deref(), Some(address));
        assert_eq!(links.store.get().phones["phone-1"].addresses, [address]);
    }

    #[test]
    fn stale_discovery_or_replaced_saved_key_cannot_publish_a_proof() {
        let links = links(Arc::new(|_| {}));
        let attempt = test_attempt(&links, Arc::new(Notify::new()));
        let address = "127.0.0.1:8081";
        assert!(links.confirm_lan("phone-1", &attempt, address, true, || false).is_err());
        assert!(links.store.get().phones["phone-1"].addresses.is_empty());
        assert!(links.slots.lock().unwrap()["phone-1"].address.is_none());

        links.store.save_phone("phone-1", Some(&"bc".repeat(32)), "Repaired");
        assert!(links.confirm_lan("phone-1", &attempt, address, true, || true).is_err());
        assert!(links.store.get().phones["phone-1"].addresses.is_empty());
        assert!(links.slots.lock().unwrap()["phone-1"].address.is_none());
    }

    /// Links to a phone that says it can do `features`, sends it a copy, and tells what came before `quiet` went by with
    /// nothing more. The phone answers no ping. Returns how the link ended, if it did, and the phones that were reported
    /// not to have got their copy.
    async fn copy_to_phone(features: &[&str], quiet: Duration) -> (Vec<Message>, Option<Result<(), String>>, Vec<String>) {
        let key = lumen_link::link_key(RAW_KEY).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let (greeted, undelivered) = (Arc::new(Notify::new()), Arc::new(Mutex::new(Vec::new())));
        let (greet, report) = (Arc::clone(&greeted), Arc::clone(&undelivered));
        let links = links(Arc::new(move |event| match event {
            LinkEvent::Message { .. } => greet.notify_one(),
            LinkEvent::Undelivered { phone } => report.lock().unwrap().push(phone),
            LinkEvent::Changed | LinkEvent::Notification { .. } => {}
        }));
        let (tx, mut rx) = unbounded_channel();
        let attempt = test_attempt(&links, Arc::new(Notify::new()));
        let mut task = tokio::spawn(async move {
            let connected = links.lan("phone-1", &addr, key).await?;
            links.exchange("phone-1", connected, &mut rx, &attempt).await
        });
        let (mut ws, mut session) = accept(listener, key).await;
        let hello = Message::Hello(Hello { features: features.iter().map(|feature| feature.to_string()).collect(), ..Hello::default() });
        for message in [hello, Message::TextsChanged] {
            ws.send(Frame::binary(session.seal(&message))).await.unwrap();
        }
        // Once the PC passes on the second, it has read the first.
        greeted.notified().await;
        tx.send(Message::Clip(lumen_link::message::Clip::text("copied", false))).unwrap();
        let mut came = Vec::new();
        while let Ok(Some(Ok(Frame::Binary(bytes)))) = tokio::time::timeout(quiet, ws.next()).await {
            came.push(session.open(&bytes).unwrap());
        }
        let copy = came.iter().position(|message| matches!(message, Message::Clip(_))).expect("the copy");
        let ended = tokio::time::timeout(Duration::from_millis(200), &mut task).await.ok().map(|joined| joined.unwrap());
        task.abort();
        let undelivered = undelivered.lock().unwrap().clone();
        (came.split_off(copy + 1), ended, undelivered)
    }

    #[tokio::test]
    async fn a_calm_link_asks_whether_a_copy_arrived() {
        // Longer than the PC waits for the answer.
        let quiet = Duration::from_secs(16);
        let (after, ended, undelivered) = copy_to_phone(&[features::CALM], quiet).await;
        assert_eq!(after, [Message::Ping]);
        assert_eq!(ended, Some(Err("the phone stopped answering".into())));
        assert_eq!(undelivered, ["phone-1"]);
    }

    #[tokio::test]
    async fn an_older_phone_is_asked_by_the_clock_only() {
        let quiet = ANSWER_WITHIN + Duration::from_secs(1);
        assert_eq!(copy_to_phone(&[features::CLIPBOARD], quiet).await, (vec![], None, vec![]));
    }

    /// Both ends of a link through a server, without the server.
    fn far() -> (Transport, Transport) {
        use lumen_link::secure::v2;
        let secret = [7; 32];
        let ((phone, phone_hello), (pc, pc_hello)) = (v2::Hello::start(Role::Phone), v2::Hello::start(Role::Pc));
        let ((phone, phone_proof), (pc, pc_proof)) = (phone.exchange(&secret, &pc_hello).unwrap(), pc.exchange(&secret, &phone_hello).unwrap());
        (Transport::Remote(phone.finish(&pc_proof).unwrap()), Transport::Remote(pc.finish(&phone_proof).unwrap()))
    }

    #[test]
    fn a_pc_offers_its_controls_through_a_server_only_when_that_is_on() {
        let offers = |far_controls| Offers {
            hello: Hello { features: [features::MEDIA, features::FILES, features::REMOTE, features::DESKTOP].map(String::from).into(), ..Hello::default() },
            commands: vec![Command { id: "1".into(), name: "Lock".into() }],
            far_controls,
        };
        let said = |far_controls, far| {
            let messages = offers(far_controls).messages(far);
            let Message::Hello(hello) = &messages[0] else { panic!("a hello comes first") };
            (hello.features.clone(), messages.len() > 1)
        };
        assert_eq!(said(false, false), (vec!["media".into(), "files".into(), "remote".into(), "desktop".into()], true), "at home");
        assert_eq!(said(false, true), (vec!["media".into()], false), "no commands either");
        assert_eq!(said(true, true), (vec!["media".into(), "remote".into(), "desktop".into()], true));
    }

    /// What the PC passes on when a phone sends all that controls it through a server, and then a sign that it is done.
    async fn control_from_afar(allowed: bool) -> Vec<Message> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (mut phone, pc) = far();
        let (_tx, mut rx) = unbounded_channel();
        let (came, mut heard) = unbounded_channel();
        let links = links(Arc::new(move |event| {
            if let LinkEvent::Message { message, .. } = event {
                let _ = came.send(message);
            }
        }));
        links.store.update(|settings| settings.remote_away = allowed);
        let attempt = test_attempt(&links, Arc::new(Notify::new()));
        let task = tokio::spawn(async move {
            let (ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
            links.exchange("phone-1", (ws, pc), &mut rx, &attempt).await
        });
        let mut ws = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0).await.unwrap();
        let look = Message::Desktop { data: serde_json::json!({ "type": "look" }) };
        let touch = Message::Remote(lumen_link::message::Remote::At { x: 0.5, y: 0.5 });
        for message in [Message::Hello(Hello::default()), touch, Message::Run { id: "1".into() }, look, Message::TextsChanged] {
            ws.send(Frame::binary(phone.seal(&message).unwrap())).await.unwrap();
        }
        let mut passed = Vec::new();
        loop {
            match tokio::time::timeout(Duration::from_secs(5), heard.recv()).await.unwrap().unwrap() {
                Message::TextsChanged => break,
                message => passed.push(message),
            }
        }
        task.abort();
        passed
    }

    #[tokio::test]
    async fn a_phone_controls_the_pc_through_a_server_only_when_that_is_on() {
        assert_eq!(control_from_afar(false).await, []);
        assert!(matches!(&control_from_afar(true).await[..], [Message::Remote(_), Message::Run { .. }, Message::Desktop { .. }]));
    }

    #[tokio::test]
    async fn a_link_through_a_server_is_asked_by_the_clock_only() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (mut phone, pc) = far();
        let (tx, mut rx) = unbounded_channel();
        let probe = Arc::new(Notify::new());
        let trigger = Arc::clone(&probe);
        let links = links(Arc::new(|_| {}));
        let attempt = test_attempt(&links, probe);
        let task = tokio::spawn(async move {
            let (ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
            links.exchange("phone-1", (ws, pc), &mut rx, &attempt).await
        });
        let mut ws = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0).await.unwrap();
        // The server would drop a calm link, whatever this phone says.
        let hello = Message::Hello(Hello { features: vec![features::CALM.into()], ..Hello::default() });
        ws.send(Frame::binary(phone.seal(&hello).unwrap())).await.unwrap();
        let mut come = async |quiet: u64| {
            let mut came = Vec::new();
            while let Ok(Some(Ok(Frame::Binary(bytes)))) = tokio::time::timeout(Duration::from_millis(quiet), ws.next()).await {
                came.push(phone.open(&bytes).unwrap());
            }
            came
        };
        let first = come(500).await;
        assert!(first.iter().all(|message| !matches!(message, Message::Hello(hello) if hello.can(features::CALM))), "{first:?}");
        let copy = Message::Clip(lumen_link::message::Clip::text("copied", false));
        tx.send(copy.clone()).unwrap();
        assert_eq!(come(500).await, [copy]);
        // A phone asleep may answer this late.
        trigger.notify_one();
        assert_eq!(come(6_000).await, [Message::Ping]);
        assert!(!task.is_finished());
        task.abort();
    }

    #[tokio::test]
    async fn wake_probe_drops_silent_connection_promptly() {
        let key = lumen_link::link_key(RAW_KEY).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let _open = accept(listener, key).await;
            // Hold the socket open silently without replying to pings.
            tokio::time::sleep(Duration::from_secs(6)).await;
        });

        let links = links(Arc::new(|_| {}));
        let (tx, mut rx) = unbounded_channel();
        let probe = Arc::new(Notify::new());
        let trigger = Arc::clone(&probe);
        let attempt = test_attempt(&links, probe);
        let task = tokio::spawn(async move {
            let connected = links.lan("phone-1", &addr, key).await?;
            links.exchange("phone-1", connected, &mut rx, &attempt).await
        });
        tokio::time::sleep(Duration::from_millis(150)).await;
        let started = Instant::now();
        trigger.notify_one();
        let result = task.await.unwrap();
        assert_eq!(result, Err("the phone stopped answering".into()));
        assert!(started.elapsed() < Duration::from_secs(4), "took {:?}", started.elapsed());
        drop(tx);
        server.abort();
    }

    /// Without a slot, as when the phone was removed or Phone Link switched off while it was linked.
    #[tokio::test]
    async fn a_phone_is_asked_again_once_its_link_ended() {
        let key = lumen_link::link_key(RAW_KEY).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let nothing: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let store = Arc::new(Store::open_memory_for_test());
        let discovery = Arc::new(Discovery::resting(store, tokio::runtime::Handle::current(), Arc::clone(&nothing), nothing));
        let greeted = Arc::new(Notify::new());
        let greet = Arc::clone(&greeted);
        let mut links = Arc::into_inner(links(Arc::new(move |event| {
            if matches!(event, LinkEvent::Message { .. }) {
                greet.notify_one();
            }
        })))
        .unwrap();
        links.discovery = Some(Arc::clone(&discovery));
        let links = Arc::new(links);
        let (tx, mut rx) = unbounded_channel();
        let attempt = test_attempt(&links, Arc::new(Notify::new()));
        let task_links = Arc::clone(&links);
        let task = tokio::spawn(async move {
            let connected = task_links.lan("phone-1", &addr, key).await?;
            task_links.exchange("phone-1", connected, &mut rx, &attempt).await
        });
        let (mut ws, mut session) = accept(listener, key).await;
        for message in [Message::Live { on: true }, Message::TextsChanged] {
            ws.send(Frame::binary(session.seal(&message))).await.unwrap();
        }
        greeted.notified().await;
        assert!(discovery.is_told("phone-1"));
        links.slots.lock().unwrap().remove("phone-1");
        drop(tx);
        assert_eq!(task.await.unwrap(), Ok(()));
        assert!(!discovery.is_told("phone-1"));
    }

    #[tokio::test]
    async fn ring_toggles_and_clears_from_phone_or_disconnect() {
        let key = lumen_link::link_key(RAW_KEY).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let links = links(Arc::new(|_| {}));
        let (tx, mut rx) = unbounded_channel();
        let attempt = test_attempt(&links, Arc::new(Notify::new()));
        links.slots.lock().unwrap().get_mut("phone-1").unwrap().outbox = Some(tx.clone());
        let task_attempt = Attempt { key: attempt.key, probe: Arc::clone(&attempt.probe) };
        let run = Arc::clone(&links);
        let task = tokio::spawn(async move {
            let connected = run.lan("phone-1", &addr, key).await?;
            run.exchange("phone-1", connected, &mut rx, &task_attempt).await
        });
        let (mut ws, mut session) = accept(listener, key).await;

        assert!(!links.set_ring("phone-1", true));
        assert!(!links.get("phone-1").unwrap().ringing);

        let hello = Message::Hello(Hello { features: vec![features::RING.into()], ..Hello::default() });
        ws.send(Frame::binary(session.seal(&hello))).await.unwrap();
        let wait_for = |pred: fn(&PhoneLink) -> bool| {
            let links = Arc::clone(&links);
            async move {
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline {
                    if links.get("phone-1").is_some_and(|link| pred(&link)) {
                        return true;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                false
            }
        };
        assert!(wait_for(|link| link.can(features::RING)).await);

        let next_ring = async |ws: &mut WebSocketStream<TcpStream>, session: &mut lumen_link::Session| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while let Ok(Some(Ok(Frame::Binary(bytes)))) = tokio::time::timeout_at(deadline.into(), ws.next()).await {
                if let Ok(Message::Ring { on }) = session.open(&bytes) {
                    return Some(on);
                }
            }
            None
        };

        assert!(links.set_ring("phone-1", true));
        assert!(links.get("phone-1").unwrap().ringing);
        assert_eq!(next_ring(&mut ws, &mut session).await, Some(true));

        assert!(links.set_ring("phone-1", false));
        assert!(!links.get("phone-1").unwrap().ringing);
        assert_eq!(next_ring(&mut ws, &mut session).await, Some(false));

        // A newer phone advertises actual state; queued commands alone do not change it.
        let hello = Message::Hello(Hello { features: vec![features::RING.into(), features::RING_STATE.into()], ..Hello::default() });
        ws.send(Frame::binary(session.seal(&hello))).await.unwrap();
        assert!(wait_for(|link| link.can(features::RING_STATE)).await);
        assert!(links.set_ring("phone-1", true));
        assert!(!links.get("phone-1").unwrap().ringing);
        assert_eq!(next_ring(&mut ws, &mut session).await, Some(true));
        ws.send(Frame::binary(session.seal(&Message::Ring { on: true }))).await.unwrap();
        assert!(wait_for(|link| link.ringing).await);
        assert!(links.set_ring("phone-1", false));
        assert!(links.get("phone-1").unwrap().ringing);
        assert_eq!(next_ring(&mut ws, &mut session).await, Some(false));
        ws.send(Frame::binary(session.seal(&Message::Ring { on: false }))).await.unwrap();
        assert!(wait_for(|link| !link.ringing).await);

        ws.send(Frame::binary(session.seal(&Message::Ring { on: true }))).await.unwrap();
        assert!(wait_for(|link| link.ringing).await);
        links.slots.lock().unwrap().get_mut("phone-1").unwrap().outbox = None;
        drop(tx);
        assert_eq!(task.await.unwrap(), Ok(()));
        links.finished("phone-1", &attempt, Ok(()));
        assert!(!links.get("phone-1").unwrap().ringing);
    }

    #[test]
    fn late_ring_report_cannot_mutate_recreated_slot_or_repaired_phone() {
        let links = links(Arc::new(|_| {}));
        let old = test_attempt(&links, Arc::new(Notify::new()));
        let current = test_attempt(&links, Arc::new(Notify::new()));
        {
            let mut slots = links.slots.lock().unwrap();
            let slot = slots.get_mut("phone-1").unwrap();
            slot.link.state = State::Linked;
            slot.link.hello = Some(Hello { features: vec![features::RING.into(), features::RING_STATE.into()], ..Hello::default() });
        }
        assert!(links.report_ring("phone-1", &old, true, true).is_err());
        assert!(!links.get("phone-1").unwrap().ringing);
        assert!(!links.report_ring("phone-1", &current, true, false).unwrap());
        assert!(!links.get("phone-1").unwrap().ringing);
        assert!(links.report_ring("phone-1", &current, true, true).unwrap());
        assert!(links.get("phone-1").unwrap().ringing);
        assert!(links.report_ring("phone-1", &old, false, true).is_err());
        assert!(links.get("phone-1").unwrap().ringing);
        links.store.save_phone("phone-1", Some(&"bc".repeat(32)), "Repaired");
        assert!(links.report_ring("phone-1", &current, false, true).is_err());
        assert!(!links.set_ring("phone-1", true));
    }

}
