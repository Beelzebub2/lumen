//! This PC's screen on a phone, opened from there, and the phone's fingers on it. Off until the person turns it on, and
//! away from home only when they turn that on as well.
//!
//! The two agree inside their link (`Message::Desktop`), which has proven who they are:
//!
//! - phone to PC: `hello {screen?}`, `offer {sdp, presentMid}`, `ice {candidate}`, `screen {id}`, `bye`
//! - PC to phone: `wait` while the desktop may ask the person, `welcome {screens: [{id, width, height}], screen}`,
//!   `answer {sdp}`, `ice {candidate}`, `screen {id}` once another one is shown, `bye {reason}`
//!
//! Each message carries the `session` number the phone gave its hello. The picture goes over WebRTC, with the certificates'
//! fingerprints from the offer and the answer; the fingers come over its "control" channel, as `Message::Remote`.

mod stage;

use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use lumen_link::message::Remote as Asked;
use lumen_link::rate::Rates;
use lumen_link::Message;
use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::gfx::Gpu;
use crate::net::peer::{Media, Path, Peer, Place};
use crate::net::session::{AudioPacket, Event, VideoFrame};
use crate::present::limits::{AWAY, HOME};
use crate::present::screens;
use crate::store::{Settings, Store};
use crate::sync::link::{Links, Reach};
use stage::{News, Stage};

/// How fast the picture may go at home. Wi-Fi takes far more; a phone's screen doesn't need it.
const HOME_RATES: Rates = Rates { min: 2_000_000, start: HOME.bitrate, max: 24_000_000 };
/// The phone makes its offer, and the two find each other, within this long after the welcome.
const CONNECTS_WITHIN: Duration = Duration::from_secs(20);

/// One of this PC's screens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    /// What the system calls it.
    pub id: String,
    /// Where it stands among the others, and how large it is.
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub main: bool,
}

impl Screen {
    /// The point among all screens at this part of this one: 0 to 1 from its left and from its top.
    pub fn point(&self, x: f32, y: f32) -> (i32, i32) {
        let on = |part: f32, all: u32| (part.clamp(0.0, 1.0) * all as f32) as i32;
        (self.left + on(x, self.width).min(self.width as i32 - 1), self.top + on(y, self.height).min(self.height as i32 - 1))
    }
}

/// Whether a phone may see and touch this PC's screen, `far` when through a server.
pub fn allowed(settings: &Settings, far: bool) -> bool {
    settings.link && settings.remote && settings.remote_screen && (!far || settings.remote_away)
}

pub struct Desk {
    store: Arc<Store>,
    gpu: Arc<Gpu>,
    runtime: tokio::runtime::Handle,
    links: OnceLock<Weak<Links>>,
    /// Hears that a phone began to look, or stopped.
    changed: Arc<dyn Fn() + Send + Sync>,
    open: Mutex<Option<Open>>,
}

/// The phone that looks at this PC. One at a time: they would pull the same pointer.
struct Open {
    phone: String,
    session: u64,
    said: UnboundedSender<Value>,
    task: tokio::task::AbortHandle,
    /// It sees the screen now.
    sees: bool,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Desk {
    pub fn new(store: Arc<Store>, gpu: Arc<Gpu>, runtime: tokio::runtime::Handle, changed: Arc<dyn Fn() + Send + Sync>) -> Arc<Desk> {
        Arc::new(Desk { store, gpu, runtime, links: OnceLock::new(), changed, open: Mutex::new(None) })
    }

    /// The links it talks over. They exist only after it, as they tell it what phones say.
    pub fn over(&self, links: &Arc<Links>) {
        let _ = self.links.set(Arc::downgrade(links));
    }

    fn say(&self, phone: &str, session: u64, mut data: Value) {
        data["session"] = json!(session);
        if let Some(links) = self.links.get().and_then(Weak::upgrade) {
            links.send(phone, Message::Desktop { data });
        }
    }

    /// What a phone said.
    pub fn hear(self: &Arc<Self>, phone: &str, data: Value) {
        let session = data["session"].as_u64().unwrap_or_default();
        let mut open = self.open.lock().unwrap();
        if data["type"] != "hello" {
            if let Some(open) = open.as_ref().filter(|open| open.phone == phone && open.session == session) {
                let _ = open.said.send(data);
            }
            return;
        }
        if open.as_ref().is_some_and(|open| open.phone != phone) {
            drop(open);
            return self.say(phone, session, bye("busy"));
        }
        let (say, said) = unbounded_channel();
        let (desk, id) = (Arc::clone(self), phone.to_string());
        let task = self.runtime.spawn(async move {
            let why = desk.session(&id, session, &data, said).await;
            log::info!("Phone {id} no longer sees this PC's screen: {why}");
            desk.say(&id, session, bye(why));
            desk.end(|open| open.phone == id && open.session == session);
        });
        // A new hello ends the session before it.
        let before = open.replace(Open { phone: phone.into(), session, said: say, task: task.abort_handle(), sees: false });
        drop(open);
        if before.is_some_and(|before| before.sees) {
            (self.changed)();
        }
    }

    /// Ends the session, if it is one of these.
    fn end(&self, which: impl FnOnce(&Open) -> bool) -> Option<Open> {
        let mut open = self.open.lock().unwrap();
        let ended = if open.as_ref().is_some_and(which) { open.take() } else { None };
        drop(open);
        if ended.as_ref().is_some_and(|open| open.sees) {
            (self.changed)();
        }
        ended
    }

    /// Keeps a live screen session alive across brief link reconnects; ends only if the phone was forgotten or disabled.
    pub fn linked(&self, _phones: &[String]) {
        let settings = self.store.get();
        self.end(|open| !allowed(&settings, false) || !settings.phones.contains_key(&open.phone));
    }

    /// The person wants no phone to see this PC any more.
    pub fn stop(&self) {
        if let Some(open) = self.end(|_| true) {
            self.say(&open.phone, open.session, bye("stopped"));
        }
    }

    /// The phone that sees this PC's screen now.
    pub fn seen_by(&self) -> Option<String> {
        self.open.lock().unwrap().as_ref().filter(|open| open.sees).map(|open| open.phone.clone())
    }

    /// Runs until one side leaves, and says why: a word for the phone.
    async fn session(&self, phone: &str, number: u64, hello: &Value, said: UnboundedReceiver<Value>) -> &'static str {
        let reach = self.links.get().and_then(Weak::upgrade).and_then(|links| links.reach(phone));
        let Some(reach) = reach else { return "error" };
        let far = matches!(reach, Reach::Away(_));
        if !allowed(&self.store.get(), far) {
            return "off";
        }
        if !screens::supported() {
            return "unsupported";
        }
        self.say(phone, number, json!({ "type": "wait" }));
        let stage = Stage::open(Arc::clone(&self.store), Arc::clone(&self.gpu), if far { AWAY } else { HOME });
        let wanted = hello["screen"].as_str().unwrap_or_default().to_string();
        let mut looking = Looking { desk: self, phone, number, reach, far, stage, screens: Vec::new(), wanted, ready: false, connected: false, since: None };
        looking.run(said).await.unwrap_or_else(|error| {
            log::warn!("Could not show this PC to phone {phone}: {error}");
            "error"
        })
    }

    fn sees(&self, number: u64) {
        if let Some(open) = self.open.lock().unwrap().as_mut().filter(|open| open.session == number) {
            open.sees = true;
        }
        (self.changed)();
    }
}

fn bye(reason: &str) -> Value {
    json!({ "type": "bye", "reason": reason })
}

/// The phone sends neither picture nor sound here.
struct Nothing;

impl Media for Nothing {
    fn video(&self, _: VideoFrame) {}
    fn audio(&self, _: AudioPacket) {}
}

/// One phone looking at this PC.
struct Looking<'a> {
    desk: &'a Desk,
    phone: &'a str,
    number: u64,
    reach: Reach,
    far: bool,
    stage: Stage,
    screens: Vec<Screen>,
    /// The screen it asked for.
    wanted: String,
    /// It takes a picture, and there is a way for it.
    ready: bool,
    connected: bool,
    /// When it was welcome.
    since: Option<Instant>,
}

impl Looking<'_> {
    async fn run(&mut self, mut said: UnboundedReceiver<Value>) -> Result<&'static str, String> {
        let mut peer: Option<Peer> = None;
        let (tell, told) = std::sync::mpsc::channel();
        let happened = move |event| drop(tell.send(event));
        let nothing: Arc<dyn Media> = Arc::new(Nothing);
        let mut look = tokio::time::interval(Duration::from_millis(500));
        loop {
            let mut wake = Instant::now() + Duration::from_secs(1);
            if let Some(peer) = &mut peer {
                wake = peer.drive(&happened, &nothing)?;
                for event in told.try_iter() {
                    self.on_event(event, peer);
                }
                for news in peer.news() {
                    self.desk.say(self.phone, self.number, news);
                }
                if peer.ended {
                    return Ok("lost");
                }
            }
            tokio::select! {
                packet = packet(&mut peer) => match (packet, &mut peer) {
                    (Some(packet), Some(peer)) => peer.receive(packet),
                    _ => return Err("network closed".into()),
                },
                message = said.recv() => {
                    let Some(message) = message else { return Ok("stopped") };
                    match (message["type"].as_str(), &mut peer) {
                        (Some("bye"), _) => return Ok("bye"),
                        (Some("offer"), Some(peer)) => {
                            for news in peer.accept_offer(&message)? {
                                self.desk.say(self.phone, self.number, news);
                            }
                        }
                        (Some("ice"), Some(peer)) => peer.add_candidate(&message),
                        (Some("screen"), Some(_)) => {
                            self.wanted = message["id"].as_str().unwrap_or_default().to_string();
                            self.show();
                        }
                        _ => {}
                    }
                }
                news = self.stage.news.recv() => match news {
                    Some(News::Open(screens)) => peer = Some(self.welcome(screens).await?),
                    Some(News::Shows(screen, cursor)) => {
                        let mut msg = json!({ "type": "screen", "id": screen.id });
                        if let Some((x, y)) = cursor {
                            msg["cursor"] = json!([x, y]);
                        }
                        self.desk.say(self.phone, self.number, msg);
                    }
                    Some(News::Picture(data, time)) => peer.iter_mut().for_each(|peer| peer.send_present(Arc::clone(&data), time)),
                    Some(News::Keyboard(show)) => {
                        if let Some(peer) = &mut peer {
                            peer.send_control(&json!({ "type": "keyboard", "show": show }).to_string(), false);
                        }
                    }
                    Some(News::Over(why)) => {
                        log::warn!("This PC's screen can't be shown on a phone: {why}");
                        return Ok(if self.since.is_some() { "gone" } else { "refused" });
                    }
                    None => return Ok("gone"),
                },
                _ = look.tick() => {
                    if !allowed(&self.desk.store.get(), self.far) {
                        return Ok("off");
                    }
                    if !self.connected && self.since.is_some_and(|since| since.elapsed() > CONNECTS_WITHIN) {
                        return Ok("lost");
                    }
                }
                _ = tokio::time::sleep_until(wake.into()) => {
                    if let Some(peer) = &mut peer {
                        peer.tick()?;
                    }
                }
            }
        }
    }

    /// The person allows it: tells the phone what there is to see, and gets ready for its offer.
    async fn welcome(&mut self, screens: Vec<Screen>) -> Result<Peer, String> {
        let place = match &self.reach {
            Reach::Here(phone) => Place::Here(*phone),
            Reach::Away(door) => Place::Away(door),
        };
        let mut peer = Peer::new(place).await?;
        peer.pace(if self.far { Rates::away(false) } else { HOME_RATES });
        self.screens = screens;
        self.since = Some(Instant::now());
        let list: Vec<Value> = self.screens.iter().map(|screen| json!({ "id": screen.id, "width": screen.width, "height": screen.height })).collect();
        let shown = self.shown().map(|screen| screen.id.clone());
        self.desk.say(self.phone, self.number, json!({ "type": "welcome", "screens": list, "screen": shown }));
        Ok(peer)
    }

    /// The screen the phone asked for, or the main one.
    fn shown(&self) -> Option<&Screen> {
        self.screens.iter().find(|screen| screen.id == self.wanted).or(self.screens.first())
    }

    fn show(&self) {
        if let Some(screen) = self.shown().filter(|_| self.ready && self.connected) {
            self.stage.show(screen);
        }
    }

    fn on_event(&mut self, event: Event, peer: &mut Peer) {
        match event {
            Event::PresentReady => {
                self.ready = true;
                self.show();
            }
            Event::Connected if !self.connected => {
                self.connected = true;
                log::info!("Phone {} sees this PC's screen", self.phone);
                self.desk.sees(self.number);
                self.show();
            }
            Event::PresentKeyframe => self.stage.keyframe(),
            Event::PresentRate(bits) => {
                if self.far {
                    peer.pace(Rates::away(peer.path == Path::Relayed));
                }
                self.stage.bitrate(bits);
            }
            Event::Remote(asked) => self.touch(asked),
            _ => {}
        }
    }

    /// Nothing happens unless the person allows it still.
    fn touch(&self, asked: Asked) {
        if allowed(&self.desk.store.get(), self.far) {
            self.stage.touch(asked);
        }
    }
}

async fn packet(peer: &mut Option<Peer>) -> Option<(Vec<u8>, std::net::SocketAddr, std::net::SocketAddr)> {
    match peer {
        Some(peer) => peer.packets.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_lands_on_the_screen_it_touches() {
        let screen = Screen { id: "2".into(), left: -1920, top: 40, width: 1920, height: 1080, main: false };
        assert_eq!(screen.point(0.0, 0.0), (-1920, 40));
        assert_eq!(screen.point(0.5, 0.5), (-960, 580));
        assert_eq!(screen.point(1.0, 7.0), (-1, 1119), "never on the screen beside it");
    }

    #[test]
    fn a_phone_sees_nothing_until_the_person_says_so() {
        let mut settings = Settings::default();
        assert!(!allowed(&settings, false) && !allowed(&settings, true));
        settings.remote = true;
        assert!(!allowed(&settings, false), "a mouse and keyboard is not yet a screen");
        settings.remote_screen = true;
        assert!(allowed(&settings, false) && !allowed(&settings, true), "at home only");
        settings.remote_away = true;
        assert!(allowed(&settings, true));
        settings.link = false;
        assert!(!allowed(&settings, false) && !allowed(&settings, true));
    }
}
