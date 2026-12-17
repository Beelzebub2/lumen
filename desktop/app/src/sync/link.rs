//! Keeps this PC linked to saved phones: one connection per phone while it is reachable, opened again after a
//! drop, with longer waits after each failure. What a phone sends goes to the window thread as `LinkEvent`s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lumen_link::message::features;
use lumen_link::{Hand, Hello, LinkError, Message, PcHandshake, Status};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::Message as Frame;

use crate::discovery::Discovery;
use crate::store::Store;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often the list of phones to link is looked at again.
const TICK: Duration = Duration::from_secs(2);
/// A phone that refused this PC is asked again this rarely, in case it saved the PC again with the same key.
const REFUSED_RETRY: Duration = Duration::from_secs(300);

pub use lumen_link::message::Wants;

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
    pub hello: Option<Hello>,
    pub status: Option<Status>,
}

struct Slot {
    link: PhoneLink,
    key: String,
    outbox: Option<UnboundedSender<Message>>,
    /// Counts connection attempts, so a finished attempt does not overwrite a newer one.
    attempt: u64,
    running: bool,
    failures: u32,
    retry_at: Instant,
}

pub struct Links {
    slots: Mutex<HashMap<String, Slot>>,
    wants: Mutex<Wants>,
    events: Arc<dyn Fn(LinkEvent) + Send + Sync>,
    pc_id: String,
    hello: Hello,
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
            system: "Windows".into(),
            app: env!("CARGO_PKG_VERSION").into(),
            features: [features::NOTIFICATIONS, features::CLIPBOARD, features::STATUS, features::RING].map(String::from).to_vec(),
        };
        let links = Arc::new(Links {
            slots: Mutex::new(HashMap::new()),
            wants: Mutex::new(Wants::default()),
            events,
            pc_id: store.get().pc_id,
            hello,
        });
        let supervisor = Arc::clone(&links);
        runtime.spawn(async move {
            loop {
                supervisor.tick(&store, &discovery);
                tokio::time::sleep(TICK).await;
            }
        });
        links
    }

    /// Starts links that should be up and stops those that should not.
    fn tick(self: &Arc<Self>, store: &Store, discovery: &Discovery) {
        let settings = store.get();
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
                    link: PhoneLink { state: State::Waiting, hello: None, status: None },
                    key: key.clone(),
                    outbox: None,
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
                slot.failures = 0;
                slot.retry_at = now;
                if slot.link.state == State::Refused {
                    slot.link.state = State::Waiting;
                    changed = true;
                }
            }
            if slot.running || now < slot.retry_at {
                continue;
            }
            let Some(phone) = discovery.phone(id).filter(|phone| phone.link) else {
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
            tokio::spawn(async move {
                let result = links.run(&id, &phone.address, key, receiver).await;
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

    async fn run(&self, phone: &str, address: &str, key: [u8; 32], mut outbox: UnboundedReceiver<Message>) -> Result<(), String> {
        let url = format!("ws://{address}{}", lumen_link::PATH);
        let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(&url))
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

        log::info!("Linked phone {phone} at {address}");
        self.update(phone, |link| {
            link.state = State::Linked;
        });
        let wants = *self.wants.lock().unwrap();
        for message in [Message::Hello(self.hello.clone()), Message::Wants(wants)] {
            ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
        }

        let mut last_sent = Instant::now();
        let mut last_heard = Instant::now();
        loop {
            let ping_at = last_sent + lumen_link::PING_AFTER;
            let silent_at = last_heard + lumen_link::SILENT_FOR;
            tokio::select! {
                frame = ws.next() => {
                    last_heard = Instant::now();
                    match frame {
                        Some(Ok(Frame::Binary(bytes))) => match session.open(&bytes) {
                            Ok(Message::Ping) => {
                                ws.send(Frame::binary(session.seal(&Message::Pong))).await.map_err(|error| error.to_string())?;
                                last_sent = Instant::now();
                            }
                            Ok(Message::Pong | Message::Unknown) => {}
                            Ok(Message::Hello(hello)) => self.update(phone, |link| link.hello = Some(hello)),
                            Ok(Message::Status(status)) => self.update(phone, |link| link.status = Some(status)),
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
                    ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
                    last_sent = Instant::now();
                }
                _ = tokio::time::sleep_until(ping_at.into()) => {
                    ws.send(Frame::binary(session.seal(&Message::Ping))).await.map_err(|error| error.to_string())?;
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

/// The error text `run` ends with when the phone refused this PC.
const REFUSED: &str = "refused";

fn read_hand(frame: Option<Result<Frame, tokio_tungstenite::tungstenite::Error>>) -> Result<Hand, String> {
    match frame {
        Some(Ok(Frame::Text(text))) => serde_json::from_str(text.as_str()).map_err(|_| "the phone sent an unreadable handshake".to_string()),
        Some(Ok(_)) => Err("the phone sent an unexpected handshake frame".into()),
        Some(Err(error)) => Err(error.to_string()),
        None => Err("the phone closed the link".into()),
    }
}
