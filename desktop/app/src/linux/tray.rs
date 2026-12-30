//! Lumen's icon among the desktop's status icons (StatusNotifierItem), and what the desktop reports: the clipboard
//! changing, the screen being locked, and Lumen being started again. GNOME shows such icons only with an extension,
//! which Ubuntu comes with; without one, starting Lumen again brings its window back.
//!
//! The icon's menu is the desktop's own, with the same things in it as Lumen's. Lumen's own opens with the middle button,
//! where windows can be put next to the icon: on X11.

use std::sync::Arc;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem, SubMenu};
use lumen_kit::ui::brand::decode_png;

pub use crate::events::TrayEvent;
use crate::events::ToastEvent;
use crate::notes::menu::Pick;
use crate::start::message::{Phone, Ring, Screen, Speaker};
use crate::instance;
use crate::sync::clipboard;
use crate::system::APP_ID;

/// How many phones and how many notifications the menu lists, and how much of a notification.
const LISTED: usize = 20;
const NOTES: usize = 8;
const LETTERS: usize = 60;

/// What the menu shows.
#[derive(Clone, Default, PartialEq)]
pub struct Listed {
    /// Saved phones that can be reached.
    pub phones: Vec<Phone>,
    /// Notifications, newest first: the phone, the key, and what it says.
    pub notes: Vec<(String, String, String)>,
    /// Notifications do not pop up for now. `None` while they are off altogether.
    pub quiet: Option<bool>,
}

type Events = Arc<dyn Fn(TrayEvent) + Send + Sync>;

struct Icon {
    events: Events,
    listed: Listed,
    tip: String,
    pictures: Vec<ksni::Icon>,
}

pub struct Tray {
    icon: Option<Handle<Icon>>,
    listed: Listed,
    tip: String,
}

impl Tray {
    /// Adds the icon and starts listening to the desktop. Call once.
    pub fn new(events: impl Fn(TrayEvent) + Send + Sync + 'static) -> Result<Tray, String> {
        let events: Events = Arc::new(events);
        let pictures = [&include_bytes!("../../../kit/assets/32x32.png")[..], lumen_kit::ui::brand::BRAND_PNG].into_iter().filter_map(picture).collect();
        let icon = Icon { events: Arc::clone(&events), listed: Listed::default(), tip: "PhoneDeskSync".into(), pictures };
        // The icon may come before the desktop's own part that shows it, when both start at sign-in.
        let icon = icon.assume_sni_available(true).spawn().inspect_err(|error| log::warn!("No status icon: {error}")).ok();
        {
            let events = Arc::clone(&events);
            instance::listen(move |event| events(event));
        }
        {
            let events = Arc::clone(&events);
            clipboard::watch(move || events(TrayEvent::Clipboard));
        }
        let locking = std::thread::Builder::new().name("lumen-lock".into()).spawn(move || {
            if let Err(error) = watch_lock(&events) {
                log::warn!("PhoneDeskSync will not see the screen being locked: {error}");
            }
        });
        if let Err(error) = locking {
            log::warn!("PhoneDeskSync will not see the screen being locked: {error}");
        }
        Ok(Tray { icon, listed: Listed::default(), tip: String::new() })
    }

    /// Who puts text on the clipboard for Lumen.
    pub fn window(&self) -> clipboard::Owner {
        clipboard::Owner
    }

    /// What the menu lists. The desktop hears of it only when it changed.
    pub fn set_listed(&mut self, listed: Listed) {
        if self.listed == listed {
            return;
        }
        self.listed = listed.clone();
        if let Some(icon) = &self.icon {
            icon.update(|icon| icon.listed = listed);
        }
    }

    /// The text shown when the pointer rests on the icon.
    pub fn set_tip(&mut self, tip: &str) {
        if self.tip == tip {
            return;
        }
        self.tip = tip.to_string();
        if let Some(icon) = &self.icon {
            icon.update(|icon| icon.tip = tip.to_string());
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(icon) = &self.icon {
            icon.shutdown();
        }
    }
}

/// A PNG as status icons want it: alpha, red, green, blue.
fn picture(png: &[u8]) -> Option<ksni::Icon> {
    let (width, height, rgba) = decode_png(png)?;
    let data = rgba.chunks_exact(4).flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]]).collect();
    Some(ksni::Icon { width: width as i32, height: height as i32, data })
}

/// An entry that does one thing.
fn entry(label: &str, event: impl Fn() -> TrayEvent + Send + 'static) -> MenuItem<Icon> {
    StandardItem { label: menu_text(label), activate: Box::new(move |icon: &mut Icon| (icon.events)(event())), ..Default::default() }.into()
}

/// An underscore marks a menu shortcut; a real one is written twice.
fn menu_text(text: &str) -> String {
    text.replace('_', "__")
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        APP_ID.into()
    }

    fn title(&self) -> String {
        "PhoneDeskSync".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pictures.clone()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: self.tip.clone(), ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.events)(TrayEvent::Open);
    }

    fn secondary_activate(&mut self, x: i32, y: i32) {
        (self.events)(TrayEvent::Menu { x, y });
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![entry("Open PhoneDeskSync", || TrayEvent::Open), pick("Settings", Pick::Settings), MenuItem::Separator];
        match self.listed.phones.as_slice() {
            [] => menu.push(StandardItem { label: "No phone is linked".into(), enabled: false, ..Default::default() }.into()),
            [phone] => {
                menu.push(StandardItem { label: menu_text(&title(phone)), enabled: false, ..Default::default() }.into());
                menu.extend(acts(phone));
            }
            phones => menu.extend(phones.iter().take(LISTED).map(|phone| SubMenu { label: menu_text(&title(phone)), submenu: acts(phone), ..Default::default() }.into())),
        }
        if let Some(quiet) = self.listed.quiet {
            menu.push(MenuItem::Separator);
            if !self.listed.notes.is_empty() {
                let mut notes: Vec<MenuItem<Self>> = self.listed.notes.iter().take(NOTES).map(note).collect();
                notes.extend([MenuItem::Separator, pick("Clear all", Pick::Clear)]);
                menu.push(SubMenu { label: format!("Notifications ({})", self.listed.notes.len()), submenu: notes, ..Default::default() }.into());
            }
            menu.push(check("Only list notifications", quiet, Pick::Quiet(!quiet)));
        }
        menu.extend([MenuItem::Separator, pick("Quit PhoneDeskSync", Pick::Quit)]);
        menu
    }
}

fn pick(label: &str, pick: Pick) -> MenuItem<Icon> {
    entry(label, move || TrayEvent::Pick(pick.clone()))
}

fn check(label: &str, checked: bool, pick: Pick) -> MenuItem<Icon> {
    let activate = Box::new(move |icon: &mut Icon| (icon.events)(TrayEvent::Pick(pick.clone())));
    CheckmarkItem { label: menu_text(label), checked, activate, ..Default::default() }.into()
}

/// A phone's name, with its battery.
fn title(phone: &Phone) -> String {
    match phone.battery {
        Some(percent) => format!("{} · {percent}%", phone.name),
        None => phone.name.clone(),
    }
}

/// What can be done with a phone now.
fn acts(phone: &Phone) -> Vec<MenuItem<Icon>> {
    let mut acts = Vec::new();
    if phone.screen != Screen::Off {
        acts.push(pick("Show its screen", Pick::Screen(phone.id.clone())));
    }
    if phone.speaker != Speaker::Unable {
        let on = phone.speaker == Speaker::Playing;
        acts.push(check("Play this PC's sound on it", on, Pick::Speaker(phone.id.clone(), !on)));
    }
    if phone.ring != Ring::Unable {
        let on = phone.ring == Ring::Ringing;
        acts.push(check(if on { "Ringing (stop)" } else { "Ring it" }, on, Pick::Ring(phone.id.clone(), !on)));
    }
    acts
}

fn note((phone, key, text): &(String, String, String)) -> MenuItem<Icon> {
    let mut label: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LETTERS).collect();
    if label.chars().count() == LETTERS {
        label.push('…');
    }
    pick(&label, Pick::Note(ToastEvent::Open { phone: phone.clone(), key: key.clone() }))
}

/// Every desktop's lock screen says when it comes and goes, each under a name of its own that ends the same.
fn watch_lock(events: &Events) -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::session()?;
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).member("ActiveChanged")?.build();
    for message in zbus::blocking::MessageIterator::for_match_rule(rule, &bus, None)? {
        let message = message?;
        let header = message.header();
        let locker = header.interface().is_some_and(|name| name.ends_with(".ScreenSaver") || name.ends_with(".screensaver"));
        if let (true, Ok(locked)) = (locker, message.body().deserialize::<bool>()) {
            events(TrayEvent::Locked(locked));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;

    fn icon(phones: Vec<Phone>, notes: usize) -> Icon {
        let notes = (0..notes).map(|index| ("p".to_string(), index.to_string(), format!("Ana: {index}\n{}", "word ".repeat(40)))).collect();
        Icon { events: Arc::new(|_| {}), listed: Listed { phones, notes, quiet: Some(false) }, tip: String::new(), pictures: Vec::new() }
    }

    fn labels(menu: &[MenuItem<Icon>]) -> Vec<String> {
        let label = |item: &MenuItem<Icon>| match item {
            MenuItem::Standard(item) => item.label.clone(),
            MenuItem::Checkmark(item) => item.label.clone(),
            MenuItem::SubMenu(item) => format!("{} >", item.label),
            _ => "-".into(),
        };
        menu.iter().map(label).collect()
    }

    #[test]
    fn one_phone_needs_no_menu_of_its_own() {
        let phone = Phone { name: "Rui_s phone".into(), battery: Some(54), screen: Screen::Ready, speaker: Speaker::Playing, ..Default::default() };
        let one = labels(&icon(vec![phone.clone()], 0).menu());
        assert_eq!(one[3..6], ["Rui__s phone · 54%", "Show its screen", "Play this PC's sound on it"]);
        let two = labels(&icon(vec![phone.clone(), Phone { ring: Ring::Ready, ..phone.clone() }], 0).menu());
        assert_eq!(two[3..5], ["Rui__s phone · 54% >", "Rui__s phone · 54% >"]);
        let ringing = labels(&icon(vec![Phone { ring: Ring::Ringing, ..phone }], 0).menu());
        assert_eq!(ringing[6], "Ringing (stop)");
    }

    #[test]
    fn notifications_are_listed_on_one_line_each() {
        let menu = icon(Vec::new(), 12).menu();
        let notes = menu.iter().find_map(|item| if let MenuItem::SubMenu(item) = item { Some(item) } else { None }).unwrap();
        let listed = labels(&notes.submenu);
        assert_eq!((notes.label.as_str(), listed.len(), listed.last().unwrap().as_str()), ("Notifications (12)", NOTES + 2, "Clear all"));
        assert!(listed[0].starts_with("Ana: 0 word") && listed[0].ends_with('…') && !listed[0].contains('\n'));
    }
}
