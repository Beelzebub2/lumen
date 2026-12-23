//! What Lumen does with linked phones, on the window thread: their notifications become the PC's,
//! copied text and pictures go both ways, and what the person does on this PC goes back to the phone. Every privacy
//! setting is applied here, at the last moment, so changing one takes effect at once.

#[cfg_attr(target_os = "linux", path = "../linux/clipboard.rs")]
pub mod clipboard;
pub mod link;
#[cfg_attr(target_os = "linux", path = "../linux/picture.rs")]
mod picture;
#[cfg_attr(target_os = "linux", path = "../linux/toast.rs")]
pub mod toast;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lumen_link::message::{base64, features, Clip};
use lumen_link::{Message, Notification};

use crate::shared::Shared;
use crate::start::message::{Recent, RECENT};
use crate::store::{self, Settings};
use clipboard::Content;
use link::{LinkEvent, Links, Wants};
use toast::{Shown, ToastEvent, Toaster};

/// How many notifications the list keeps, newest first. In memory only.
const HISTORY: usize = 100;
/// How much of a notification goes to the Start menu's panel, which shows two lines of it.
const RECENT_TEXT: usize = 160;

/// A notification as it arrived, for the list in Settings.
#[derive(Clone)]
pub struct Entry {
    pub phone: String,
    pub notification: Notification,
}

/// What a notification shows on this PC, after the privacy settings.
#[derive(Debug, PartialEq, Eq)]
pub enum Showing {
    /// Not shown now; it is still listed.
    Nothing,
    /// The app's name, and "New notification".
    Hidden,
    Full,
}

/// Decides what a notification shows, from the settings and the PC's state at that moment.
pub fn showing(settings: &Settings, notification: &Notification, locked: bool, busy: bool, presenting: bool) -> Showing {
    if !settings.notifications || settings.muted_apps.contains_key(&notification.app) {
        return Showing::Nothing;
    }
    if (busy && settings.quiet_when_busy) || (presenting && settings.quiet_when_presenting) {
        return Showing::Nothing;
    }
    let hide = !settings.notification_text
        || (locked && settings.hide_when_locked)
        || (notification.sensitive && !settings.notification_sensitive)
        || (notification.title.is_empty() && notification.text.is_empty());
    if hide {
        Showing::Hidden
    } else {
        Showing::Full
    }
}

/// A notification as the Start menu's panel lists it, or `None` for one that must not show now.
fn recent(settings: &Settings, notification: &Notification, locked: bool, presenting: bool, icon: Option<PathBuf>) -> Option<Recent> {
    let app = if notification.app_name.is_empty() { "An app" } else { notification.app_name.as_str() };
    // The person opened Start to look, so it is no bad moment, whatever is on the screen.
    let (title, text) = match showing(settings, notification, locked, false, presenting) {
        Showing::Nothing => return None,
        Showing::Hidden => (app, "New notification"),
        Showing::Full if notification.title.is_empty() => (app, notification.text.as_str()),
        Showing::Full => (notification.title.as_str(), notification.text.as_str()),
    };
    let short = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(RECENT_TEXT).collect();
    let icon = icon.map(|path| path.display().to_string());
    Some(Recent { key: notification.key.clone(), title: short(title), text: short(text), icon })
}

/// Counts one more copy, and says which it is.
fn next_copy(copies: &AtomicU64) -> u64 {
    copies.fetch_add(1, Ordering::Relaxed) + 1
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// What this PC wants phones to send, from the settings.
pub fn wants(settings: &Settings) -> Wants {
    Wants {
        notifications: settings.link && settings.notifications,
        clipboard: settings.link && settings.clipboard && settings.clipboard_receive,
        status: settings.link,
    }
}

pub struct Hub {
    shared: Arc<Shared>,
    pub links: Arc<Links>,
    toaster: Option<Toaster>,
    /// Who owns what Lumen puts on the clipboard.
    window: clipboard::Owner,
    pub history: VecDeque<Entry>,
    locked: bool,
    /// This PC is shown on a phone now.
    pub presenting: bool,
    /// What was last sent from this PC's clipboard or came from a phone, as a hash, so the same copy is not sent
    /// twice.
    last_copy: Arc<Mutex<Option<u64>>>,
    /// Counts copies either way. A picture takes a moment to convert: by then a newer copy may have taken its place.
    copies: Arc<AtomicU64>,
    icons: Option<PathBuf>,
}

impl Hub {
    pub fn new(shared: Arc<Shared>, links: Arc<Links>, window: clipboard::Owner, toast_events: Arc<dyn Fn(ToastEvent) + Send + Sync>) -> Hub {
        let toaster = match Toaster::new(toast_events) {
            Ok(toaster) => Some(toaster),
            Err(error) => {
                log::warn!("Phone notifications will not show: {error}");
                None
            }
        };
        let icons = store::data_dir().map(|dir| dir.join("icons"));
        let hub = Hub {
            shared,
            links,
            toaster,
            window,
            history: VecDeque::new(),
            locked: false,
            presenting: false,
            last_copy: Arc::default(),
            copies: Arc::default(),
            icons,
        };
        hub.apply_settings();
        hub
    }

    /// Takes in changed settings.
    pub fn apply_settings(&self) {
        let settings = self.shared.store.get();
        self.links.set_wants(wants(&settings));
        if !settings.notifications || !settings.link {
            if let Some(toaster) = &self.toaster {
                toaster.clear();
            }
        }
    }

    /// Handles what a link reported. Returns true when the windows should draw again.
    pub fn on_link(&mut self, event: LinkEvent) -> bool {
        let LinkEvent::Message { phone, message } = event else {
            self.prune();
            return true;
        };
        let settings = self.shared.store.get();
        match message {
            Message::Clip(clip) => {
                if settings.clipboard && settings.clipboard_receive {
                    self.take_copy(clip);
                }
                false
            }
            Message::Notification(mut notification) => {
                if let Some(icon) = notification.icon.take() {
                    self.save_icon(&notification.app, &icon);
                }
                self.history.retain(|entry| !(entry.phone == phone && entry.notification.key == notification.key));
                self.history.push_front(Entry { phone: phone.clone(), notification: notification.clone() });
                self.history.truncate(HISTORY);
                self.show(&settings, &phone, &notification);
                true
            }
            Message::NotificationRemoved { key } => {
                self.history.retain(|entry| !(entry.phone == phone && entry.notification.key == key));
                if let Some(toaster) = &self.toaster {
                    toaster.remove(&phone, &key);
                }
                true
            }
            _ => false,
        }
    }

    fn show(&self, settings: &Settings, phone: &str, notification: &Notification) {
        let Some(toaster) = &self.toaster else { return };
        let showing = showing(settings, notification, self.locked, crate::system::busy(), self.presenting);
        if showing == Showing::Nothing {
            return;
        }
        let phone_name = self.phone_name(settings, phone);
        let app_name = if notification.app_name.is_empty() { "An app" } else { notification.app_name.as_str() };
        let (title, body) = match showing {
            Showing::Full => (notification.title.as_str(), notification.text.as_str()),
            _ => (app_name, "New notification"),
        };
        let icon = self.icon_path(&notification.app);
        let actions = match showing {
            // A hidden notification shows no buttons: a reply box would invite answering unseen text.
            Showing::Full => notification.actions.iter().map(|action| (action.title.as_str(), action.reply)).collect(),
            _ => Vec::new(),
        };
        let shown = Shown {
            phone,
            phone_name: &phone_name,
            key: &notification.key,
            app_name,
            title,
            body,
            icon: icon.as_deref(),
            actions,
            sound: settings.notification_sound && !notification.silent,
        };
        if let Err(error) = toaster.show(&shown) {
            log::warn!("Could not show a phone notification: {error}");
        }
    }

    fn phone_name(&self, settings: &Settings, phone: &str) -> String {
        self.links
            .get(phone)
            .and_then(|link| link.hello.map(|hello| hello.name))
            .filter(|name| !name.is_empty())
            .or_else(|| settings.phones.get(phone).map(|saved| saved.name.clone()).filter(|name| !name.is_empty()))
            .unwrap_or_else(|| "Phone".into())
    }

    /// The file name an app's icon is kept under: its package name, which is letters, digits, dots and
    /// underscores, so nothing else gets near the file system.
    fn icon_path(&self, app: &str) -> Option<PathBuf> {
        let safe = !app.is_empty() && app.len() <= 128 && app.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'_');
        let path = self.icons.as_ref()?.join(format!("{app}.png"));
        (safe && path.is_file()).then_some(path)
    }

    fn save_icon(&self, app: &str, icon: &str) {
        let safe = !app.is_empty() && app.len() <= 128 && app.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'_');
        let (Some(dir), true) = (&self.icons, safe) else { return };
        let Some(png) = base64::decode(icon).filter(|png| png.starts_with(b"\x89PNG") && png.len() <= 256 * 1024) else { return };
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(dir.join(format!("{app}.png")), png);
    }

    /// The clipboard changed on this PC.
    pub fn on_clipboard(&mut self) {
        let settings = self.shared.store.get();
        if !(settings.link && settings.clipboard && settings.clipboard_send) || clipboard::owned_by(self.window) {
            return;
        }
        if self.links.linked().is_empty() {
            return;
        }
        let phones = self.takes_pictures();
        let (links, copies, last_copy) = (Arc::clone(&self.links), Arc::clone(&self.copies), Arc::clone(&self.last_copy));
        let share = move || {
            let Some(content) = clipboard::read(settings.clipboard_skip_secret, !phones.is_empty()) else { return };
            let copy = match &content {
                Content::Text(text) => hash(text),
                Content::Picture(copied) => hash(copied),
            };
            if *last_copy.lock().unwrap() == Some(copy) {
                return;
            }
            let turn = next_copy(&copies);
            match content {
                Content::Text(text) => {
                    if links.broadcast(&Message::Clip(Clip::text(text, false))) > 0 {
                        *last_copy.lock().unwrap() = Some(copy);
                    }
                }
                Content::Picture(copied) => {
                    *last_copy.lock().unwrap() = Some(copy);
                    std::thread::spawn(move || {
                        let Some(clip) = picture::to_send(&copied).and_then(|file| Clip::picture(&file, false)) else { return };
                        if copies.load(Ordering::Relaxed) == turn {
                            for phone in phones {
                                links.send(&phone, Message::Clip(clip.clone()));
                            }
                        }
                    });
                }
            }
        };
        // On Linux the program that copied hands it over in its own time. Lumen's windows don't wait for that.
        if cfg!(target_os = "linux") {
            std::thread::spawn(share);
        } else {
            share();
        }
    }

    /// Puts what was copied on a phone on this PC's clipboard.
    fn take_copy(&mut self, clip: Clip) {
        if clip.picture.is_some() {
            let turn = next_copy(&self.copies);
            let (copies, window) = (Arc::clone(&self.copies), self.window);
            std::thread::spawn(move || {
                let Some(file) = clip.picture_file() else { return };
                let Some(paste) = picture::to_paste(&file) else { return };
                if copies.load(Ordering::Relaxed) == turn {
                    clipboard::write_picture(window, &file, &paste, clip.sensitive);
                }
            });
            *self.last_copy.lock().unwrap() = None;
        } else if !clip.text.is_empty() && clip.text.len() <= clipboard::MAX_TEXT {
            next_copy(&self.copies);
            // Copying it back to the phone would only echo it. This is known before the clipboard says it changed.
            let before = self.last_copy.lock().unwrap().replace(hash(&clip.text));
            if !clipboard::write_text(self.window, &clip.text, clip.sensitive) {
                *self.last_copy.lock().unwrap() = before;
            }
        }
    }

    /// The linked phones that take pictures.
    fn takes_pictures(&self) -> Vec<String> {
        self.links.linked().into_iter().filter(|(_, link)| link.can(features::PICTURES)).map(|(phone, _)| phone).collect()
    }

    pub fn on_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    /// The person acted on one of Lumen's notifications. Returns the phone to show, when they clicked one.
    pub fn on_toast(&mut self, event: ToastEvent) -> Option<String> {
        match event {
            ToastEvent::Open { phone, key } => {
                self.links.send(&phone, Message::Open { key });
                Some(phone)
            }
            ToastEvent::Act { phone, key, index, reply } => {
                let action = self
                    .history
                    .iter()
                    .find(|entry| entry.phone == phone && entry.notification.key == key)
                    .and_then(|entry| entry.notification.actions.get(index))
                    .map(|action| action.id.clone());
                if let Some(action) = action {
                    self.links.send(&phone, Message::Act { key, action, reply });
                }
                None
            }
            ToastEvent::Dismissed { phone, key } => {
                if self.shared.store.get().mirror_dismissals {
                    self.links.send(&phone, Message::Dismiss { key: key.clone() });
                }
                self.history.retain(|entry| !(entry.phone == phone && entry.notification.key == key));
                None
            }
        }
    }

    pub fn ring(&self, phone: &str) -> bool {
        self.links.send(phone, Message::Ring { on: true })
    }

    /// Forgets the list, and takes Lumen's notifications off the screen.
    /// Takes away what came from phones that are no longer saved, or no longer linked.
    fn prune(&mut self) {
        let settings = self.shared.store.get();
        let keep = |phone: &str| settings.link && settings.phones.get(phone).is_some_and(|saved| saved.link);
        let gone: BTreeSet<String> = self.history.iter().map(|entry| entry.phone.clone()).filter(|phone| !keep(phone)).collect();
        if gone.is_empty() {
            return;
        }
        self.history.retain(|entry| keep(&entry.phone));
        if let Some(toaster) = &self.toaster {
            for phone in &gone {
                toaster.remove_phone(phone);
            }
        }
    }

    pub fn clear(&mut self) {
        self.history.clear();
        if let Some(toaster) = &self.toaster {
            toaster.clear();
        }
    }

    /// A phone's notifications for the Start menu's panel, newest first, with what the privacy settings let them say.
    pub fn recent(&self, settings: &Settings, phone: &str) -> Vec<Recent> {
        let entries = self.history.iter().filter(|entry| entry.phone == phone).map(|entry| &entry.notification);
        entries.filter_map(|notification| recent(settings, notification, self.locked, self.presenting, self.icon_path(&notification.app))).take(RECENT).collect()
    }

    /// Apps that posted, newest first, for muting: package name and name.
    pub fn apps(&self) -> BTreeMap<String, String> {
        self.history.iter().map(|entry| (entry.notification.app.clone(), entry.notification.app_name.clone())).collect()
    }
}

impl Drop for Hub {
    /// A phone notification left on screen after Lumen quits could not be answered: take them all away.
    fn drop(&mut self) {
        if let Some(toaster) = &self.toaster {
            toaster.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification() -> Notification {
        Notification { key: "k".into(), app: "com.chat".into(), app_name: "Chat".into(), title: "Ana".into(), text: "Lunch?".into(), ..Default::default() }
    }

    #[test]
    fn shows_everything_by_default() {
        assert_eq!(showing(&Settings::default(), &notification(), false, false, false), Showing::Full);
    }

    #[test]
    fn privacy_settings_hide_or_hold_back() {
        let settings = Settings::default();
        assert_eq!(showing(&settings, &notification(), true, false, false), Showing::Hidden, "locked");
        assert_eq!(showing(&settings, &notification(), false, true, false), Showing::Nothing, "busy");
        assert_eq!(showing(&settings, &notification(), false, false, true), Showing::Nothing, "presenting");
        let sensitive = Notification { sensitive: true, ..notification() };
        assert_eq!(showing(&settings, &sensitive, false, false, false), Showing::Hidden, "sensitive");

        let mut settings = Settings::default();
        settings.notification_text = false;
        assert_eq!(showing(&settings, &notification(), false, false, false), Showing::Hidden, "text off");
        settings.muted_apps.insert("com.chat".into(), "Chat".into());
        assert_eq!(showing(&settings, &notification(), false, false, false), Showing::Nothing, "muted");
        let mut settings = Settings::default();
        settings.notifications = false;
        assert_eq!(showing(&settings, &notification(), false, false, false), Showing::Nothing, "off");
    }

    #[test]
    fn the_start_menu_says_no_more_than_the_settings_allow() {
        let list = |settings: &Settings, notification: &Notification, presenting: bool| {
            recent(settings, notification, false, presenting, None).map(|recent| (recent.title, recent.text))
        };
        let said = |title: &str, text: &str| Some((title.to_string(), text.to_string()));
        let mut settings = Settings::default();
        let long = Notification { text: format!("Lunch?\n\n{}", "x".repeat(500)), ..notification() };
        assert_eq!(list(&settings, &notification(), false), said("Ana", "Lunch?"));
        assert_eq!(list(&settings, &long, false).unwrap().1.chars().count(), RECENT_TEXT);
        assert_eq!(list(&settings, &notification(), true), None, "presenting");
        assert_eq!(list(&settings, &Notification { sensitive: true, ..notification() }, false), said("Chat", "New notification"));
        settings.notification_text = false;
        assert_eq!(list(&settings, &notification(), false), said("Chat", "New notification"));
        settings.muted_apps.insert("com.chat".into(), "Chat".into());
        assert_eq!(list(&settings, &notification(), false), None, "muted");
    }

    #[test]
    fn the_person_can_choose_to_see_more() {
        let mut settings = Settings::default();
        settings.quiet_when_busy = false;
        settings.quiet_when_presenting = false;
        settings.hide_when_locked = false;
        settings.notification_sensitive = true;
        let sensitive = Notification { sensitive: true, ..notification() };
        assert_eq!(showing(&settings, &sensitive, true, true, true), Showing::Full);
    }

    #[test]
    fn wants_follow_the_settings() {
        let mut settings = Settings::default();
        assert_eq!(wants(&settings), Wants { notifications: true, clipboard: true, status: true });
        settings.clipboard_receive = false;
        settings.notifications = false;
        assert_eq!(wants(&settings), Wants { notifications: false, clipboard: false, status: true });
        settings.link = false;
        assert_eq!(wants(&settings), Wants::default());
    }
}
