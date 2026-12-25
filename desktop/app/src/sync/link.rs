//! Keeps this PC linked to saved phones: one connection per phone while it is reachable, opened again after a
//! drop, with longer waits after each failure. What a phone sends goes to the window thread as `LinkEvent`s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lumen_link::door::Door;
use lumen_link::message::{features, Command};
use lumen_link::relay::Role;
use lumen_link::remote::{Device, Socket};
use lumen_link::secure::v2::Transport;
use lumen_link::secure::PairError as WirePairError;
use lumen_link::{Hand, Hello, LinkError, Message, Notification, PcHandshake, Status};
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
/// A phone that takes no data for this long is gone, however the connection looks.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline for an active ping triggered after a wake, unlock, or network change.
const WAKE_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// The same three through a server, where a large message takes longer and a phone asleep may answer late.
const REMOTE_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const REMOTE_SILENT_FOR: Duration = Duration::from_secs(115);
/// Pings to a phone away from home that runs on its battery, while nothing else passes.
const REMOTE_IDLE_PING: Duration = Duration::from_secs(50);
/// Upper bound between supervisor passes even when no wake signal fires.
const TICK: Duration = Duration::from_secs(2);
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

struct Slot {
    link: PhoneLink,
    key: String,
    relay: Option<Device>,
    address: Option<String>,
    was_seen: bool,
    outbox: Option<UnboundedSender<Message>>,
    probe: Option<Arc<Notify>>,
    door: Option<(String, Door)>,
    /// The viewer that watches over the remote link.
    screen: Option<UnboundedSender<serde_json::Value>>,
    /// Counts connection attempts, so a finished attempt does not overwrite a newer one.
    attempt: u64,
    running: bool,
    failures: u32,
    retry_at: Instant,
}

impl Slot {
    /// Has the running link ask its phone for a sign of life now.
    fn check(&self) {
        if let Some(probe) = &self.probe {
            probe.notify_one();
        }
    }
}

pub struct Links {
    store: Arc<Store>,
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
}

impl Offers {
    /// What to tell a phone; `far` when it is on another network, where some of it doesn't work.
    fn messages(&self, far: bool) -> Vec<Message> {
        let mut hello = self.hello.clone();
        hello.features.retain(|feature| !far || features::goes_far(feature));
        let takes_commands = hello.can(features::REMOTE);
        let mut messages = vec![Message::Hello(hello)];
        if takes_commands {
            messages.push(Message::Commands { commands: self.commands.clone() });
        }
        messages
    }
}

/// What every PC with this Lumen can do, whatever the settings.
const ALWAYS: [&str; 7] =
    [features::NOTIFICATIONS, features::CLIPBOARD, features::PICTURES, features::STATUS, features::RING, features::SPEAKER, features::AWAY];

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

    /// Starts links that should be up and stops those that should not. Returns the earliest retry time, if any.
    fn tick(self: &Arc<Self>, discovery: &Arc<Discovery>) -> Option<Instant> {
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
                    link: PhoneLink { state: State::Waiting, remote: false, limited: false, trouble: None, hello: None, status: None, speaker: false },
                    key: key.clone(),
                    relay: None,
                    address: None,
                    was_seen: false,
                    outbox: None,
                    probe: None,
                    door: None,
                    screen: None,
                    attempt: 0,
                    running: false,
                    failures: 0,
                    retry_at: now,
                }
            });
            let relay = settings.phones[id].relay.clone().filter(|r| r.enabled);
            if slot.key != *key || slot.relay != relay {
                slot.relay = relay.clone();
                // Saved again with a new key: start over with it.
                slot.key = key.clone();
                slot.outbox = None;
                slot.probe = None;
                slot.attempt += 1;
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
                        slot.attempt += 1;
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
            slot.attempt += 1;
            if slot.link.state != State::Refused {
                slot.link.state = State::Connecting;
                changed = true;
            }
            let attempt = slot.attempt;
            let links = Arc::clone(self);
            let id = id.clone();
            let discovery = discovery.clone();
            tokio::spawn(async move {
                let result = links.run(&id, &discovery, relay, key, receiver, probe).await;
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

        let session = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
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
        log::info!("Phone {phone} answered at {address}");
        Ok((ws, Transport::Lan(session)))
    }

    /// The phone on the local network, where discovery sees it now.
    async fn nearby(&self, phone: &str, discovery: &Discovery, key: [u8; 32]) -> Result<Connected, String> {
        let local = discovery.phone(phone).filter(|p| p.link).ok_or("Waiting for Wi-Fi")?;
        self.lan(phone, &local.address, key).await
    }

    /// The same, for a phone that can also be reached through a server: that must not wait long for this.
    async fn probe(&self, phone: &str, discovery: &Discovery, key: [u8; 32]) -> Result<Connected, String> {
        tokio::time::timeout(LOCAL_PROBE, self.nearby(phone, discovery, key)).await.map_err(|_| "Wi-Fi timed out".to_string())?
    }

    async fn rediscover(&self, phone: &str, discovery: &Discovery, key: [u8; 32]) -> Connected {
        loop {
            tokio::select! {
                // Discovery has news: the phone may just have come home.
                _ = self.sighted.notified() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
            if let Ok(connected) = self.probe(phone, discovery, key).await {
                return connected;
            }
        }
    }

    /// The phone through the server. A server that is full, away or done with this PC never stops the search for the
    /// phone on the local network, which goes on next to this.
    async fn through_relay(&self, phone: &str, relay: &Device, key: [u8; 32]) -> Connected {
        let mut failures = 0;
        loop {
            let trouble = match relay.connect(Role::Pc, &key).await {
                Ok(remote) => {
                    if let Some(slot) = self.slots.lock().unwrap().get_mut(phone) {
                        slot.link.limited = remote.limited;
                        slot.door = remote.door;
                    }
                    return (remote.socket, remote.transport);
                }
                Err(trouble) => trouble,
            };
            log::debug!("No link to phone {phone} through the server: {}", trouble.text());
            self.update(phone, |link| {
                link.state = State::Waiting;
                link.trouble = Some(trouble.text());
            });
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
        key: [u8; 32],
        mut outbox: UnboundedReceiver<Message>,
        probe: Arc<Notify>,
    ) -> Result<(), String> {
        let connection = async {
            let Some(relay) = &relay else { return self.nearby(phone, discovery, key).await };
            match self.probe(phone, discovery, key).await {
                Ok(lan) => Ok(lan),
                Err(_) => tokio::select! {
                    lan = self.rediscover(phone, discovery, key) => Ok(lan),
                    remote = self.through_relay(phone, relay, key) => Ok(remote),
                }
            }
        };
        // A dropped outbox cancels a connection even while waiting for the peer.
        let connected = tokio::select! {
            result = connection => result?,
            _ = outbox.recv() => return Ok(()),
        };
        if connected.1.remote() {
            tokio::select! {
                result = self.exchange(phone, connected, &mut outbox, &probe) => return result,
                lan = self.rediscover(phone, discovery, key) => {
                    // The authenticated LAN session is ready. Dropping exchange closes WSS.
                    return self.exchange(phone, lan, &mut outbox, &probe).await;
                }
            }
        }
        self.exchange(phone, connected, &mut outbox, &probe).await
    }

    async fn exchange(
        &self,
        phone: &str,
        (mut ws, mut session): Connected,
        outbox: &mut UnboundedReceiver<Message>,
        probe: &Notify,
    ) -> Result<(), String> {
        let remote = session.remote();
        let started = tokio::time::Instant::now();
        if let Some(slot) = self.slots.lock().unwrap().get_mut(phone) {
            // Ends the viewer of an earlier remote link; it goes on over the new one.
            slot.screen = None;
            slot.link.hello = None;
        }
        self.update(phone, |link| {
            link.state = State::Linked;
            link.trouble = None;
            link.remote = remote;
            link.limited &= remote;
        });
        let limited = self.get(phone).is_some_and(|link| link.limited);
        let mut first = self.offers.lock().unwrap().messages(remote);
        first.push(Message::Wants(*self.wants.lock().unwrap()));
        for message in first {
            send(&mut ws, &mut session, &message).await?;
        }
        // This PC's sound, while the phone is its speaker.
        let mut listening: Option<broadcast::Receiver<Heard>> = None;
        let mut audio = AudioWindow::default();

        let mut last_sent = tokio::time::Instant::now();
        let mut last_heard = tokio::time::Instant::now();
        let mut awaiting_pong: Option<tokio::time::Instant> = None;
        loop {
            let idle = remote && listening.is_none() && !self.get(phone).is_some_and(|p| p.status.is_some_and(|s| s.charging));
            let ping_at = last_sent + if idle { REMOTE_IDLE_PING } else { lumen_link::PING_AFTER };
            let silent_at = last_heard + if remote { REMOTE_SILENT_FOR } else { lumen_link::SILENT_FOR };
            tokio::select! {
                _ = tokio::time::sleep_until((started + lumen_link::secure::v2::LIFETIME).into()), if remote => return Ok(()),
                frame = ws.next() => {
                    last_heard = tokio::time::Instant::now();
                    awaiting_pong = None;
                    match frame {
                        Some(Ok(Frame::Binary(bytes))) => match session.open(&bytes) {
                            Ok(Message::Ping) => {
                                send(&mut ws, &mut session, &Message::Pong).await?;
                                last_sent = tokio::time::Instant::now();
                            }
                            Ok(Message::Pong) => audio.acknowledge(),
                            Ok(Message::Unknown) => {}
                            Ok(Message::Hello(hello)) => {
                                // The phone was this PC's speaker before the link dropped: it is again.
                                let resume = hello.can(features::SPEAKER) && self.get(phone).is_some_and(|link| link.speaker);
                                self.store.phone_looks(phone, &hello.model, hello.look.as_ref());
                                self.update(phone, |link| link.hello = Some(hello));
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
                            // The person turned on Remote Link on the phone. Never taken through a server.
                            Ok(Message::Away { server, code }) if !remote => self.join(phone, server, code),
                            Ok(Message::Screen { data }) => {
                                if let Some(screen) = self.slots.lock().unwrap().get(phone).and_then(|slot| slot.screen.as_ref()) {
                                    let _ = screen.send(data);
                                }
                            }
                            // This PC never offers that so far away.
                            Ok(Message::Remote(_) | Message::Run { .. }) if remote => {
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
                    send(&mut ws, &mut session, &message).await?;
                    last_sent = tokio::time::Instant::now();
                }
                heard = async { listening.as_mut().expect("guarded").recv().await }, if listening.is_some() => match heard {
                    Ok(Heard::Sound { data, channels }) => {
                        if remote && !audio.admit() { continue; }
                        send(&mut ws, &mut session, &Message::Opus { data: data.to_vec(), channels }).await?;
                        if remote && audio.probe(false) {
                            send(&mut ws, &mut session, &Message::Ping).await?;
                        }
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
                    // With sound on its way through a server, a ping is too: its answer counts.
                    if !remote || audio.probe(true) {
                        send(&mut ws, &mut session, &Message::Ping).await?;
                    }
                    let now = tokio::time::Instant::now();
                    last_sent = now;
                    let deadline = now + if remote { REMOTE_PROBE_TIMEOUT } else { WAKE_PROBE_TIMEOUT };
                    awaiting_pong = Some(awaiting_pong.map_or(deadline, |current| current.min(deadline)));
                }
                _ = tokio::time::sleep_until(ping_at) => {
                    if !remote || audio.probe(true) {
                        send(&mut ws, &mut session, &Message::Ping).await?;
                    }
                    let now = tokio::time::Instant::now();
                    last_sent = now;
                    if awaiting_pong.is_none() && !remote {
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

    /// How to open a data connection to `phone`, while it is linked on this network.
    pub fn door(&self, phone: &str) -> Option<data::Door> {
        let slots = self.slots.lock().unwrap();
        let slot = slots.get(phone).filter(|slot| slot.link.state == State::Linked && !slot.link.remote)?;
        Some(data::Door { phone: phone.into(), address: slot.address.clone()?, key: lumen_link::link_key(&slot.key)?, pc: self.pc_id.clone() })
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
    let patience = if session.remote() { REMOTE_SEND_TIMEOUT } else { SEND_TIMEOUT };
    match tokio::time::timeout(patience, ws.send(Frame::binary(frame))).await {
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
            partners: Mutex::default(),
            wake: Arc::new(Notify::new()),
            sighted: Notify::new(),
            stirred: Notify::new(),
            events: Arc::new(|_| {}),
            pc_id: "pc-1234567890123456".into(),
            offers: Mutex::new(Offers { hello: Hello::default(), commands: Vec::new() }),
            sound: PcSound::new(),
        });
        let (tx, mut rx) = unbounded_channel();
        let probe = Arc::new(Notify::new());
        let trigger = Arc::clone(&probe);
        let run_links = Arc::clone(&links);
        let task = tokio::spawn(async move {
            let connected = run_links.lan("phone-1", &addr, key).await?;
            run_links.exchange("phone-1", connected, &mut rx, &probe).await
        });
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
