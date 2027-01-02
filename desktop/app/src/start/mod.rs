//! Lumen's phone panel in the Windows 11 Start menu, in the place Windows keeps for Phone Link. Windows lets no other
//! app in there, so Lumen puts a small module of its own (`desktop/start`) into Start, which draws the panel. This side
//! brings the module there, sends it what to show, and does what the person presses. See [`host`] for how.
//!
//! Where Smooth stands in for the taskbar, its own Start opens instead. Lumen then shows the panel next to that one, in a
//! window of its own: [`smooth`] tells when, and [`beside`] draws it.

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub mod beside;
#[cfg_attr(target_os = "linux", path = "../linux/start.rs")]
mod host;
#[cfg_attr(not(windows), allow(dead_code))]
#[path = "../../../start/src/message.rs"]
pub mod message;
#[cfg(windows)]
mod smooth;

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use lumen_kit::system::Area;
use lumen_link::message::features;
use tokio::sync::watch;

use crate::discovery;
use crate::store::{SavedPhone, Settings};
use crate::sync::link::{PhoneLink, State as LinkState};
use crate::scene::looks;
use message::{Act, Phone, Picture, Recent, Screen, Speaker, State};

/// How the panel is doing, for Lumen's settings.
#[cfg_attr(target_os = "linux", allow(dead_code))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Off,
    /// Start has not taken it yet. Windows lets Start sleep while it is closed.
    Waiting,
    Shown,
    /// Start shows no panel that Lumen's could stand in for.
    NoRoom,
    /// It did not work this time; Lumen tries again by itself.
    Failed(String),
    /// Start kept closing with the panel in it, so Lumen turned the panel off.
    GaveUp,
}

#[derive(Debug)]
pub enum StartEvent {
    /// The person pressed something in the panel.
    Act(Act),
    /// The status changed.
    Changed,
    /// The Start of Smooth is open there now, or closed.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Smooth(Option<Area>),
}

/// The panel, as the rest of Lumen sees it.
pub struct StartPanel {
    states: watch::Sender<Option<State>>,
    status: Arc<Mutex<Status>>,
    /// Watches for the Start of Smooth while there is something to show.
    #[cfg(windows)]
    smooth: Option<smooth::Watch>,
    #[cfg(windows)]
    events: Arc<dyn Fn(StartEvent) + Send + Sync>,
    /// The panel was next to the Start of Smooth, so it works, whatever the Start of Windows says.
    beside: bool,
}

impl StartPanel {
    pub fn new(runtime: &tokio::runtime::Handle, events: Arc<dyn Fn(StartEvent) + Send + Sync>) -> StartPanel {
        let (states, wanted) = watch::channel(None);
        let status = Arc::default();
        runtime.spawn(host::run(wanted, host::Report { status: Arc::clone(&status), events: Arc::clone(&events) }));
        StartPanel {
            states,
            status,
            #[cfg(windows)]
            smooth: None,
            #[cfg(windows)]
            events,
            beside: false,
        }
    }

    /// What the panel shows from now on. `None` takes it out of Start.
    pub fn show(&mut self, state: Option<State>) {
        #[cfg(windows)]
        if state.is_none() {
            (self.smooth, self.beside) = (None, false);
        } else if self.smooth.is_none() {
            let events = Arc::clone(&self.events);
            self.smooth = smooth::Watch::new(move |start| events(StartEvent::Smooth(start)));
        }
        self.states.send_if_modified(|current| {
            let changed = *current != state;
            *current = state;
            changed
        });
    }

    /// The panel stands next to the Start of Smooth. True when that is new.
    pub fn stands_beside(&mut self) -> bool {
        !std::mem::replace(&mut self.beside, true)
    }

    pub fn status(&self) -> Status {
        match self.status.lock().unwrap().clone() {
            Status::Waiting | Status::NoRoom if self.beside => Status::Shown,
            status => status,
        }
    }
}

/// Whether this PC can have the panel.
pub fn available() -> bool {
    host::available()
}

/// What the panel's contents come from.
pub struct Facts<'a> {
    pub settings: &'a Settings,
    pub links: &'a BTreeMap<String, PhoneLink>,
    /// The phones on the network.
    pub found: &'a [discovery::Phone],
    /// Phones whose screen is open in a window of its own.
    pub open: &'a HashSet<String>,
}

/// What the panel shows: every saved phone, those that can be reached first. `recent` gives a phone's notifications,
/// and `wallpaper` its current wallpaper as base64 JPEG.
pub fn state(facts: &Facts, recent: impl Fn(&str) -> Vec<Recent>, wallpaper: impl Fn(&str) -> Option<String>) -> State {
    let mut phones: Vec<(bool, Phone)> = facts
        .settings
        .phones
        .iter()
        .map(|(id, saved)| {
            let live = facts.found.iter().any(|phone| phone.id == *id && phone.live);
            (live, phone(facts, id, saved, live, recent(id), wallpaper(id)))
        })
        .collect();
    phones.sort_by_key(|(live, phone)| (!live, !phone.here));
    State { phones: phones.into_iter().map(|(_, phone)| phone).collect() }
}

fn phone(facts: &Facts, id: &str, saved: &SavedPhone, live: bool, recent: Vec<Recent>, wallpaper: Option<String>) -> Phone {
    let link = facts.links.get(id);
    let linked = link.filter(|link| link.state == LinkState::Linked);
    let here = live || linked.is_some();
    let name = link.and_then(|link| link.hello.as_ref()).map(|hello| hello.name.as_str()).filter(|name| !name.is_empty()).unwrap_or(&saved.name);
    let name = if name.is_empty() { "Saved phone" } else { name };
    let status = linked.and_then(|link| link.status);
    let screen = match (live || linked.is_some_and(PhoneLink::shows_screen), facts.open.contains(id)) {
        (_, true) => Screen::Open,
        (true, false) => Screen::Ready,
        _ => Screen::Off,
    };
    let ring = linked.is_some_and(|link| link.can(features::RING));
    let ringing = linked.is_some_and(|link| link.ringing);
    let speaker = match linked {
        Some(link) if link.speaker => Speaker::Playing,
        Some(link) if link.can(features::SPEAKER) => Speaker::Ready,
        _ => Speaker::Unable,
    };
    Phone {
        id: id.to_string(),
        name: name.to_string(),
        status: doing(facts.settings, saved, link, live, screen).into(),
        here,
        battery: status.and_then(|status| status.battery),
        charging: status.is_some_and(|status| status.charging),
        picture: picture(saved, name, here, wallpaper),
        screen,
        ring,
        ringing,
        speaker,
        recent,
    }
}

/// What the phone is doing, as short as the panel is narrow.
fn doing(settings: &Settings, saved: &SavedPhone, link: Option<&PhoneLink>, live: bool, screen: Screen) -> &'static str {
    if live {
        return if screen == Screen::Open { "Screen is open" } else { "Sharing its screen" };
    }
    if !settings.link || !saved.link {
        return "Saved, not linked";
    }
    match link.map(|link| &link.state) {
        Some(LinkState::Linked) if link.is_some_and(|link| link.remote) => "Linked remotely",
        Some(LinkState::Linked) => "Linked",
        Some(LinkState::Connecting) => "Linking…",
        Some(LinkState::Refused) => "Forgot this PC",
        Some(LinkState::Failed(_)) => "Could not link",
        Some(LinkState::Waiting) | None => "Not on this network",
    }
}

fn picture(saved: &SavedPhone, name: &str, here: bool, wallpaper: Option<String>) -> Picture {
    let outline = looks(Some(saved), name).outline(if here { 1.0 } else { 0.0 });
    Picture {
        height: outline.height,
        corner: outline.corner,
        round: outline.round,
        side: outline.side,
        ends: outline.ends,
        cameras: outline.cameras.iter().map(|hole| [hole.min.x, hole.min.y, hole.width(), hole.height()]).collect(),
        colors: outline.colors.map(|color| u32::from_be_bytes([0, color.r(), color.g(), color.b()])),
        lit: here,
        wallpaper,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::{Hello, Status as PhoneStatus};

    fn link(state: LinkState, can: &[&str], speaker: bool) -> PhoneLink {
        let hello = Hello { name: "Rui's phone".into(), features: can.iter().map(|feature| feature.to_string()).collect(), ..Hello::default() };
        let status = PhoneStatus { battery: Some(54), charging: true, dnd: false, ..PhoneStatus::default() };
        PhoneLink { state, remote: false, limited: false, trouble: None, hello: Some(hello), status: Some(status), speaker, ringing: false }
    }

    fn shared(id: &str, live: bool) -> discovery::Phone {
        discovery::Phone { id: id.into(), name: id.into(), address: "192.0.2.1:1".into(), via: discovery::Via::Nearby, live, link: true, pair: false, announced: None }
    }

    fn settings(ids: &[&str]) -> Settings {
        let phones = ids.iter().map(|id| (id.to_string(), SavedPhone { name: format!("Phone {id}"), ..SavedPhone::default() })).collect();
        Settings { phones, ..Settings::default() }
    }

    #[test]
    fn reachable_phones_come_first() {
        let settings = settings(&["a", "b", "c"]);
        let links = BTreeMap::from([("b".to_string(), link(LinkState::Linked, &[features::RING], false))]);
        let (found, open) = ([shared("c", true), shared("a", false)], HashSet::new());
        let state = state(&Facts { settings: &settings, links: &links, found: &found, open: &open }, |_| Vec::new(), |_| None);
        let shown: Vec<_> = state.phones.iter().map(|phone| (phone.name.as_str(), phone.status.as_str(), phone.here)).collect();
        assert_eq!(shown, [("Phone c", "Sharing its screen", true), ("Rui's phone", "Linked", true), ("Phone a", "Not on this network", false)]);
    }

    #[test]
    fn a_phone_offers_what_it_can_do_now() {
        let settings = settings(&["a"]);
        let open = HashSet::from(["a".to_string()]);
        let of = |link: PhoneLink, found: &[discovery::Phone], open: &HashSet<String>| {
            let links = BTreeMap::from([("a".to_string(), link)]);
            state(&Facts { settings: &settings, links: &links, found, open }, |_| Vec::new(), |id| (id == "a").then(|| "/9j/".into())).phones.remove(0)
        };
        let ready = of(link(LinkState::Linked, &[features::RING, features::SPEAKER], false), &[shared("a", true)], &HashSet::new());
        assert_eq!((ready.screen, ready.ring, ready.ringing, ready.speaker, ready.battery), (Screen::Ready, true, false, Speaker::Ready, Some(54)));
        let busy = of(PhoneLink { ringing: true, ..link(LinkState::Linked, &[features::RING, features::SPEAKER], true) }, &[shared("a", true)], &open);
        assert_eq!((busy.screen, busy.ring, busy.ringing, busy.speaker), (Screen::Open, true, true, Speaker::Playing));
        // On another network, it can show its screen all the same.
        let far = PhoneLink { remote: true, ..link(LinkState::Linked, &[features::SCREEN], false) };
        let far = of(far, &[shared("a", false)], &HashSet::new());
        assert_eq!((far.screen, far.status.as_str(), far.here), (Screen::Ready, "Linked remotely", true));
        // What a phone last said does not count once it is away.
        let away = of(link(LinkState::Waiting, &[features::RING, features::SPEAKER], true), &[], &HashSet::new());
        assert_eq!((away.screen, away.ring, away.ringing, away.speaker, away.battery, away.here), (Screen::Off, false, false, Speaker::Unable, None, false));
        assert_ne!(ready.picture.colors, away.picture.colors);
        assert!(ready.picture.lit && !away.picture.lit);
        assert_eq!(ready.picture.wallpaper.as_deref(), Some("/9j/"));
    }

    #[test]
    fn both_sides_read_the_same_lines() {
        let picture = Picture { lit: true, wallpaper: Some("/9j/".into()), ..Picture::default() };
        let phone = Phone { id: "a".into(), picture, recent: vec![Recent { key: "1".into(), title: "Ana \"A\"\n".into(), ..Recent::default() }], ..Phone::default() };
        let state = State { phones: vec![phone] };
        let line = serde_json::to_string(&state).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<State>(&line).unwrap(), state);
        assert_eq!(serde_json::from_str::<Act>(r#"{"Speaker":["a",true]}"#).unwrap(), Act::Speaker("a".into(), true));
        assert_eq!(serde_json::from_str::<Act>(r#"{"Ring":"a"}"#).unwrap(), Act::Ring("a".into()));
        assert_eq!(serde_json::from_str::<Act>(r#"{"SetRing":["a",false]}"#).unwrap(), Act::SetRing("a".into(), false));
        // Older helpers still receive a bool, and newer helpers accept the
        // older state without the additional ringing field.
        let mut old = serde_json::to_value(&state).unwrap();
        assert_eq!(old["phones"][0]["ring"], false);
        old["phones"][0].as_object_mut().unwrap().remove("ringing");
        assert_eq!(serde_json::from_value::<State>(old).unwrap(), state);
    }
}
