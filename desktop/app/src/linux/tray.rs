//! Lumen's icon among the desktop's status icons (StatusNotifierItem), and what the desktop reports: the clipboard
//! changing, the screen being locked, and Lumen being started again. GNOME shows such icons only with an extension,
//! which Ubuntu comes with; without one, starting Lumen again brings its window back.

use std::sync::Arc;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use lumen_kit::ui::brand::decode_png;

pub use crate::events::{TrayEvent, TrayPhone};
use crate::instance;
use crate::sync::clipboard;
use crate::system::APP_ID;

/// How many phones the menu lists.
const LISTED: usize = 20;

type Events = Arc<dyn Fn(TrayEvent) + Send + Sync>;

struct Icon {
    events: Events,
    phones: Vec<TrayPhone>,
    tip: String,
    pictures: Vec<ksni::Icon>,
}

pub struct Tray {
    icon: Option<Handle<Icon>>,
}

impl Tray {
    /// Adds the icon and starts listening to the desktop. Call once.
    pub fn new(events: impl Fn(TrayEvent) + Send + Sync + 'static) -> Result<Tray, String> {
        let events: Events = Arc::new(events);
        let pictures = [&include_bytes!("../../../kit/assets/32x32.png")[..], lumen_kit::ui::brand::BRAND_PNG].into_iter().filter_map(picture).collect();
        let icon = Icon { events: Arc::clone(&events), phones: Vec::new(), tip: "Lumen".into(), pictures };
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
                log::warn!("Lumen will not see the screen being locked: {error}");
            }
        });
        if let Err(error) = locking {
            log::warn!("Lumen will not see the screen being locked: {error}");
        }
        Ok(Tray { icon })
    }

    /// Who puts text on the clipboard for Lumen.
    pub fn window(&self) -> clipboard::Owner {
        clipboard::Owner
    }

    /// The linked phones the menu lists.
    pub fn set_phones(&self, phones: Vec<TrayPhone>) {
        if let Some(icon) = &self.icon {
            icon.update(|icon| icon.phones = phones);
        }
    }

    /// The text shown when the pointer rests on the icon.
    pub fn set_tip(&mut self, tip: &str) {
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
        "Lumen".into()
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

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut menu = vec![entry("Open Lumen", || TrayEvent::Open), entry("Settings", || TrayEvent::Settings), MenuItem::Separator];
        if self.phones.is_empty() {
            menu.push(StandardItem { label: "No phone is linked".into(), enabled: false, ..Default::default() }.into());
        }
        for phone in self.phones.iter().take(LISTED) {
            if phone.plays || phone.speaker {
                let (id, on) = (phone.id.clone(), phone.speaker);
                let item = CheckmarkItem {
                    label: menu_text(&format!("Play this PC's sound on {}", phone.name)),
                    checked: on,
                    activate: Box::new(move |icon: &mut Icon| (icon.events)(TrayEvent::Speaker(id.clone(), !on))),
                    ..Default::default()
                };
                menu.push(item.into());
            }
            if phone.rings {
                let id = phone.id.clone();
                menu.push(entry(&format!("Ring {}", phone.name), move || TrayEvent::Ring(id.clone())));
            }
        }
        menu.extend([MenuItem::Separator, entry("Quit Lumen", || TrayEvent::Quit)]);
        menu
    }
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
