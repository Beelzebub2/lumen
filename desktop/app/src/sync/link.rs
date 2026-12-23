//! Keeps this PC linked to saved phones: one connection per phone while it is reachable, opened again after a
//! drop, with longer waits after each failure. What a phone sends goes to the window thread as `LinkEvent`s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lumen_link::door::Door;
use lumen_link::message::features;
use lumen_link::{Hand, Hello, LinkError, Message, PcHandshake, Status};
use lumen_link::relay::Role;
use lumen_link::remote::{Device, Socket};
use lumen_link::secure::v2::Transport;
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::discovery::Discovery;
use crate::media::pc_sound::{Heard, PcSound};
use crate::store::Store;

const LOCAL_PROBE: Duration = Duration::from_millis(800);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// A phone that takes no data for this long is gone, however the connection looks.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// How often the list of phones to link is looked at again.
const TICK: Duration = Duration::from_secs(2);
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
    outbox: Option<UnboundedSender<Message>>,
    door: Option<(String, Door)>,
    /// The viewer that watches over the remote link.
    screen: Option<UnboundedSender<serde_json::Value>>,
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
    partners: Mutex<HashMap<String, Partner>>,
    events: Arc<dyn Fn(LinkEvent) + Send + Sync>,
    pc_id: String,
    hello: Hello,
    sound: Arc<PcSound>,
}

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
            features: [
                features::NOTIFICATIONS,
                features::CLIPBOARD,
                features::PICTURES,
                features::STATUS,
                features::RING,
                features::SPEAKER,
                features::REMOTE,
            ]
            .map(String::from)
            .to_vec(),
            look: None,
        };
        let links = Arc::new(Links {
            slots: Mutex::new(HashMap::new()),
            wants: Mutex::new(Wants::default()),
            partners: Mutex::default(),
            events,
            pc_id: store.get().pc_id,
            store,
            hello,
            sound: PcSound::new(),
        });
        let supervisor = Arc::clone(&links);
        runtime.spawn(async move {
            loop {
                supervisor.tick(&discovery);
                tokio::time::sleep(TICK).await;
            }
        });
        links
    }

    /// Starts links that should be up and stops those that should not.
    fn tick(self: &Arc<Self>, discovery: &Arc<Discovery>) {
        let settings = self.store.get();
        let mut changed = false;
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
                    outbox: None,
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
                slot.failures = 0;
                slot.retry_at = now;
                slot.link.trouble = None;
                if slot.link.state == State::Refused {
                    slot.link.state = State::Waiting;
                    changed = true;
                }
            }
            if slot.running || now < slot.retry_at {
                continue;
            }
            if relay.is_none() && !discovery.phone(id).is_some_and(|phone| phone.link) {
                if !matches!(slot.link.state, State::Waiting | State::Refused) {
                    slot.link.state = State::Waiting;
                    changed = true;
                }
                continue;
            };
            let Some(key) = lumen_link::link_key(&slot.key) else { continue };
            let (sender, receiver) = unbounded_channel();
            slot.outbox = Some(sender);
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
                let result = links.run(&id, &discovery, relay, key, receiver).await;
                links.finished(&id, attempt, result);
            });
        }
        drop(slots);
        if changed {
            (self.events)(LinkEvent::Changed);
        }
    }

    fn finished(&self, phone: &str, attempt: u64, result: Result<(), String>) {
        let mut slots = self.slots.lock().unwrap();
        let Some(slot) = slots.get_mut(phone).filter(|slot| slot.attempt == attempt) else { return };
        slot.running = false;
        slot.outbox = None;
        slot.screen = None;
        let linked = slot.link.state == State::Linked;
        match result {
            Ok(()) => {
                slot.link.state = State::Waiting;
                slot.failures = 0;
                slot.retry_at = Instant::now() + Duration::from_secs(1);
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
                let wait = [1, 3, 5, 10, 30, 60][slot.failures.min(5) as usize];
                slot.link.state = State::Failed(error);
                slot.retry_at = Instant::now() + Duration::from_secs(wait);
            }
        }
        slot.link.hello = None;
        drop(slots);
        (self.events)(LinkEvent::Changed);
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

        Ok((ws, Transport::Lan(session)))
    }

    async fn probe(&self, phone: &str, discovery: &Discovery, key: [u8; 32]) -> Result<Connected, String> {
        let local = discovery.phone(phone).filter(|p| p.link).ok_or("Waiting for Wi-Fi")?;
        tokio::time::timeout(LOCAL_PROBE, self.lan(phone, &local.address, key))
            .await.map_err(|_| "Wi-Fi timed out".to_string())?
    }

    async fn rediscover(&self, phone: &str, discovery: &Discovery, key: [u8; 32]) -> Connected {
        loop {
            tokio::time::sleep(TICK).await;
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
            tokio::time::sleep(wait.max(least)).await;
        }
    }

    async fn run(&self, phone: &str, discovery: &Discovery, relay: Option<Device>, key: [u8; 32], mut outbox: UnboundedReceiver<Message>) -> Result<(), String> {
        let connection = async {
            match self.probe(phone, discovery, key).await {
                Ok(lan) => Ok(lan),
                Err(e) if relay.is_none() => Err(e),
                Err(_) => tokio::select! {
                    lan = self.rediscover(phone, discovery, key) => Ok(lan),
                    remote = self.through_relay(phone, relay.as_ref().unwrap(), key) => Ok(remote),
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
                result = self.exchange(phone, connected, &mut outbox) => return result,
                lan = self.rediscover(phone, discovery, key) => {
                    // The authenticated LAN session is ready. Dropping exchange closes WSS.
                    return self.exchange(phone, lan, &mut outbox).await;
                }
            }
        }
        self.exchange(phone, connected, &mut outbox).await
    }

    async fn exchange(&self, phone: &str, (mut ws, mut session): Connected, outbox: &mut UnboundedReceiver<Message>) -> Result<(), String> {
        let remote = session.remote();
        let started = Instant::now();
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
        let wants = *self.wants.lock().unwrap();
        for message in [Message::Hello(self.hello.clone()), Message::Wants(wants)] {
            send(&mut ws, &mut session, &message).await?;
        }
        // This PC's sound, while the phone is its speaker.
        let mut listening: Option<broadcast::Receiver<Heard>> = None;
        let mut audio = AudioWindow::default();

        let mut last_sent = Instant::now();
        let mut last_heard = Instant::now();
        loop {
            let idle = remote && listening.is_none() && !self.get(phone).is_some_and(|p| p.status.is_some_and(|s| s.charging));
            let ping_at = last_sent + if idle { Duration::from_secs(50) } else { lumen_link::PING_AFTER };
            let silent_at = last_heard + if remote { Duration::from_secs(115) } else { lumen_link::SILENT_FOR };
            tokio::select! {
                _ = tokio::time::sleep_until((started + lumen_link::secure::v2::LIFETIME).into()), if remote => return Ok(()),
                frame = ws.next() => {
                    last_heard = Instant::now();
                    match frame {
                        Some(Ok(Frame::Binary(bytes))) => match session.open(&bytes) {
                            Ok(Message::Ping) => {
                                send(&mut ws, &mut session, &Message::Pong).await?;
                                last_sent = Instant::now();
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
                            Ok(Message::Remote { server, code }) if !remote => self.join(phone, server, code),
                            Ok(Message::Screen { data }) => {
                                if let Some(screen) = self.slots.lock().unwrap().get(phone).and_then(|slot| slot.screen.as_ref()) {
                                    let _ = screen.send(data);
                                }
                            }
                            Ok(Message::Status(status)) => self.update(phone, |link| link.status = Some(status)),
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
                    last_sent = Instant::now();
                }
                heard = async { listening.as_mut().expect("guarded").recv().await }, if listening.is_some() => match heard {
                    Ok(Heard::Sound { data, channels }) => {
                        if remote && !audio.admit() { continue; }
                        send(&mut ws, &mut session, &Message::Opus { data: data.to_vec(), channels }).await?;
                        if remote && audio.probe(false) {
                            send(&mut ws, &mut session, &Message::Ping).await?;
                        }
                        last_sent = Instant::now();
                    }
                    Ok(Heard::Failed) | Err(broadcast::error::RecvError::Closed) => {
                        listening = None;
                        send(&mut ws, &mut session, &Message::Speaker { on: false }).await?;
                        self.update(phone, |link| link.speaker = false);
                    }
                    // The network held this link up: the sound it missed is too old to play.
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                },
                _ = tokio::time::sleep_until(ping_at.into()) => {
                    if !remote || audio.probe(true) {
                        send(&mut ws, &mut session, &Message::Ping).await?;
                    }
                    last_sent = Instant::now();
                }
                _ = tokio::time::sleep_until(silent_at.into()) => return Err("the phone went quiet".into()),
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
        if !self.get(phone).is_some_and(|link| !link.remote && link.can(features::REMOTE)) {
            return;
        }
        let Some(partner) = self.partners.lock().unwrap().remove(phone) else { return };
        if partner.made.elapsed() < PARTNER_CODE_LASTS {
            self.send(phone, Message::Remote { server: partner.server, code: partner.code });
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

    /// Tells every phone what this PC wants sent, when that changed.
    pub fn set_wants(&self, wants: Wants) {
        let mut current = self.wants.lock().unwrap();
        if *current != wants {
            *current = wants;
            drop(current);
            self.broadcast(&Message::Wants(wants));
        }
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
    match tokio::time::timeout(SEND_TIMEOUT, ws.send(Frame::binary(frame))).await {
        Ok(result) => result.map_err(|error| error.to_string()),
        Err(_) => Err("the phone takes no more data".into()),
    }
}

fn read_hand(frame: Option<Result<Frame, tokio_tungstenite::tungstenite::Error>>) -> Result<Hand, String> {
    match frame {
        Some(Ok(Frame::Text(text))) => serde_json::from_str(text.as_str()).map_err(|_| "the phone sent an unreadable handshake".to_string()),
        Some(Ok(_)) => Err("the phone sent an unexpected handshake frame".into()),
        Some(Err(error)) => Err(error.to_string()),
        None => Err("the phone closed the link".into()),
    }
}
