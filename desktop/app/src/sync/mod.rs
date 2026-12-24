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

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_link::message::{base64, features, Clip};
use lumen_link::{Message, Notification};

use crate::shared::Shared;
use crate::start::message::{Recent, RECENT};
use crate::store::{self, Settings};
use clipboard::{Content, ReadResult};
use link::{LinkEvent, Links, Wants};
use toast::{Shown, ToastEvent, Toaster};

/// How many notifications the list keeps, newest first. In memory only.
const HISTORY: usize = 100;
/// How much of a notification goes to the Start menu's panel, which shows two lines of it.
const RECENT_TEXT: usize = 160;
/// How long a copy waits in memory for phones that reconnect.
const PENDING_CLIP_TTL: Duration = Duration::from_secs(300);

/// A notification as it arrived.
#[derive(Clone)]
pub struct Entry {
    pub phone: String,
    pub notification: Notification,
}

/// A notification as Lumen's window lists it: only what the privacy settings let it say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub phone: String,
    pub key: String,
    /// The app's package name, and its name.
    pub app: String,
    pub app_name: String,
    pub title: String,
    pub text: String,
    /// When it was posted, in milliseconds since 1970.
    pub time: u64,
    pub icon: Option<PathBuf>,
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

fn app_name(notification: &Notification) -> &str {
    if notification.app_name.is_empty() { "An app" } else { notification.app_name.as_str() }
}

/// What a list says about a notification, its title and text, or `None` for one that must not show now.
fn listed<'a>(settings: &Settings, notification: &'a Notification, locked: bool, presenting: bool) -> Option<(&'a str, &'a str)> {
    // The person opened the list to look, so it is no bad moment, whatever is on the screen.
    match showing(settings, notification, locked, false, presenting) {
        Showing::Nothing => None,
        Showing::Hidden => Some((app_name(notification), "New notification")),
        Showing::Full if notification.title.is_empty() => Some((app_name(notification), notification.text.as_str())),
        Showing::Full => Some((notification.title.as_str(), notification.text.as_str())),
    }
}

/// A notification as Lumen's window lists it, or `None` for one that must not show now.
fn item(settings: &Settings, entry: &Entry, locked: bool, presenting: bool, icon: Option<PathBuf>) -> Option<Item> {
    let notification = &entry.notification;
    let (title, text) = listed(settings, notification, locked, presenting)?;
    Some(Item {
        phone: entry.phone.clone(),
        key: notification.key.clone(),
        app: notification.app.clone(),
        app_name: app_name(notification).to_string(),
        title: title.to_string(),
        text: text.trim().to_string(),
        time: notification.time,
        icon,
    })
}

/// By when the phones got them: one that links later brings notifications older than those already here. Those without a
/// time came just now.
fn newest_first(items: &mut [Item]) {
    items.sort_by_key(|item| std::cmp::Reverse(if item.time == 0 { u64::MAX } else { item.time }));
}

/// A notification as the Start menu's panel lists it, or `None` for one that must not show now.
fn recent(settings: &Settings, notification: &Notification, locked: bool, presenting: bool, icon: Option<PathBuf>) -> Option<Recent> {
    let (title, text) = listed(settings, notification, locked, presenting)?;
    let short = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(RECENT_TEXT).collect();
    let icon = icon.map(|path| path.display().to_string());
    Some(Recent { key: notification.key.clone(), title: short(title), text: short(text), icon })
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn clip_hash(clip: &Clip) -> u64 {
    hash(&(&clip.text, clip.picture.as_deref()))
}

#[derive(Default)]
struct ClipState {
    /// Hash of the last copy sent from this PC or received from a phone, to avoid echo loops.
    last_hash: Option<u64>,
    /// Most recent outgoing PC copy kept in memory so phones that reconnect receive it.
    pending: Option<(Instant, Clip, u64)>,
    /// Phone IDs that already received `pending` (mapped to the clip hash sent).
    sent_to: HashMap<String, u64>,
}

impl ClipState {
    fn record_outgoing(&mut self, now: Instant, clip: Clip, copy_hash: u64) {
        self.last_hash = Some(copy_hash);
        self.pending = Some((now, clip, copy_hash));
        self.sent_to.clear();
    }

    fn record_incoming(&mut self, copy_hash: u64) {
        self.last_hash = Some(copy_hash);
        self.pending = None;
        self.sent_to.clear();
    }

    fn targets_for_pending(&mut self, now: Instant, peers: &[(String, bool)]) -> Option<Clip> {
        let (at, clip, copy_hash) = self.pending.as_ref()?;
        if now.saturating_duration_since(*at) >= PENDING_CLIP_TTL {
            self.pending = None;
            self.sent_to.clear();
            return None;
        }
        let is_picture = clip.picture.is_some();
        let copy_hash = *copy_hash;
        let clip_clone = clip.clone();
        let mut any = false;
        for (id, takes_pictures) in peers {
            if is_picture && !*takes_pictures {
                continue;
            }
            if self.sent_to.get(id) != Some(&copy_hash) {
                any = true;
            }
        }
        any.then_some(clip_clone)
    }

    fn mark_sent(&mut self, phone: &str, copy_hash: u64) {
        self.sent_to.insert(phone.to_string(), copy_hash);
    }
}

enum ClipJob {
    Read { generation: u64, skip_secret: bool, pictures: bool },
    Write { generation: u64, clip: Clip },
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
    clip_state: Arc<Mutex<ClipState>>,
    /// Sequence number of the last clipboard write performed by Lumen, to ignore self-echoes.
    last_written_seq: Arc<AtomicU32>,
    /// Counts copies either way. Newer copies supersede older queued reads/writes.
    copies: Arc<AtomicU64>,
    clip_tx: Sender<ClipJob>,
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
        let clip_state = Arc::new(Mutex::new(ClipState::default()));
        let last_written_seq = Arc::new(AtomicU32::new(0));
        let copies = Arc::new(AtomicU64::new(0));
        let (clip_tx, clip_rx) = mpsc::channel();
        {
            let links = Arc::clone(&links);
            let clip_state = Arc::clone(&clip_state);
            let last_written_seq = Arc::clone(&last_written_seq);
            let copies = Arc::clone(&copies);
            let _ = std::thread::Builder::new().name("lumen-clipboard".into()).spawn(move || {
                clipboard_worker(clip_rx, links, clip_state, last_written_seq, copies, window);
            });
        }
        let hub = Hub {
            shared,
            links,
            toaster,
            window,
            history: VecDeque::new(),
            locked: false,
            presenting: false,
            clip_state,
            last_written_seq,
            copies,
            clip_tx,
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
        if settings.link && settings.clipboard && settings.clipboard_send {
            self.flush_pending_clips();
        }
    }

    /// Handles what a link reported. Returns true when the windows should draw again.
    pub fn on_link(&mut self, event: LinkEvent) -> bool {
        let LinkEvent::Message { phone, message } = event else {
            self.prune();
            self.flush_pending_clips();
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
        let app_name = app_name(notification);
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

    /// The clipboard changed on this PC. Work runs on the dedicated clipboard worker thread so the UI never blocks.
    pub fn on_clipboard(&mut self) {
        let settings = self.shared.store.get();
        if !(settings.link && settings.clipboard && settings.clipboard_send) || settings.phones.is_empty() {
            return;
        }
        if clipboard::owned_by(self.window) {
            return;
        }
        let seq = clipboard::sequence_number();
        if seq != 0 && seq == self.last_written_seq.load(Ordering::Acquire) {
            return;
        }
        let generation = self.next_copy();
        let _ = self.clip_tx.send(ClipJob::Read { generation, skip_secret: settings.clipboard_skip_secret, pictures: true });
    }

    /// Puts what was copied on a phone on this PC's clipboard.
    fn take_copy(&mut self, clip: Clip) {
        let valid = clip.picture.is_some() || (!clip.text.is_empty() && clip.text.len() <= clipboard::MAX_TEXT);
        if !valid {
            return;
        }
        let copy_hash = clip_hash(&clip);
        self.clip_state.lock().unwrap().record_incoming(copy_hash);
        let generation = self.next_copy();
        let _ = self.clip_tx.send(ClipJob::Write { generation, clip });
    }

    fn flush_pending_clips(&self) {
        let settings = self.shared.store.get();
        if !(settings.link && settings.clipboard && settings.clipboard_send) {
            return;
        }
        let linked = self.links.linked();
        let ready: Vec<(String, bool)> = linked
            .into_iter()
            .filter(|(_, link)| link.hello.is_some())
            .map(|(id, link)| (id, link.can(features::PICTURES)))
            .collect();
        if ready.is_empty() {
            return;
        }
        let (clip, copy_hash) = {
            let mut state = self.clip_state.lock().unwrap();
            let Some(clip) = state.targets_for_pending(Instant::now(), &ready) else { return };
            let Some((_, _, copy_hash)) = state.pending.as_ref() else { return };
            (clip, *copy_hash)
        };
        let is_picture = clip.picture.is_some();
        for (id, takes_pictures) in ready {
            if is_picture && !takes_pictures {
                continue;
            }
            let already_sent = self.clip_state.lock().unwrap().sent_to.get(&id) == Some(&copy_hash);
            if already_sent {
                continue;
            }
            if self.links.send(&id, Message::Clip(clip.clone())) {
                self.clip_state.lock().unwrap().mark_sent(&id, copy_hash);
            }
        }
    }

    fn next_copy(&self) -> u64 {
        self.copies.fetch_add(1, Ordering::Relaxed) + 1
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

    /// The person dismissed a notification in Lumen's window: it goes from the PC's own list too, and from the phone's
    /// when that is on.
    pub fn dismiss(&mut self, phone: String, key: String) {
        if let Some(toaster) = &self.toaster {
            toaster.remove(&phone, &key);
        }
        self.on_toast(ToastEvent::Dismissed { phone, key });
    }

    pub fn ring(&self, phone: &str) -> bool {
        self.links.send(phone, Message::Ring { on: true })
    }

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

    /// Forgets the list, and takes Lumen's notifications off the screen.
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

    /// The phones' notifications for Lumen's window, newest first, with what the privacy settings let them say.
    pub fn feed(&self, settings: &Settings) -> Vec<Item> {
        // Each app's icon is looked for once.
        let mut icons: HashMap<&str, Option<PathBuf>> = HashMap::new();
        let entries = self.history.iter().filter_map(|entry| {
            let icon = icons.entry(&entry.notification.app).or_insert_with(|| self.icon_path(&entry.notification.app)).clone();
            item(settings, entry, self.locked, self.presenting, icon)
        });
        let mut items: Vec<Item> = entries.collect();
        newest_first(&mut items);
        items
    }

    /// Apps that posted, newest first, for muting: package name and name.
    pub fn apps(&self) -> BTreeMap<String, String> {
        self.history.iter().map(|entry| (entry.notification.app.clone(), entry.notification.app_name.clone())).collect()
    }
}

fn clipboard_worker(
    rx: mpsc::Receiver<ClipJob>,
    links: Arc<Links>,
    clip_state: Arc<Mutex<ClipState>>,
    last_written_seq: Arc<AtomicU32>,
    copies: Arc<AtomicU64>,
    window: clipboard::Owner,
) {
    let mut last_read_seq = 0u32;
    while let Ok(job) = rx.recv() {
        match job {
            ClipJob::Read { generation, skip_secret, pictures } => {
                if generation != copies.load(Ordering::Relaxed) {
                    continue;
                }
                let seq = clipboard::sequence_number();
                if seq != 0 && (seq == last_read_seq || seq == last_written_seq.load(Ordering::Acquire)) {
                    continue;
                }
                let content = match clipboard::read_checked(skip_secret, pictures) {
                    ReadResult::Content(content) => content,
                    ReadResult::Secret => {
                        let read_seq = clipboard::sequence_number();
                        if read_seq != 0 {
                            last_read_seq = read_seq;
                        }
                        continue;
                    }
                    ReadResult::Empty => {
                        if !cfg!(windows) {
                            continue;
                        }
                        // Retry once for delayed-rendered images (screenshots, browsers, Electron).
                        if generation != copies.load(Ordering::Relaxed) {
                            continue;
                        }
                        std::thread::sleep(Duration::from_millis(120));
                        if generation != copies.load(Ordering::Relaxed) {
                            continue;
                        }
                        match clipboard::read_checked(skip_secret, pictures) {
                            ReadResult::Content(content) => content,
                            ReadResult::Secret | ReadResult::Empty => {
                                let read_seq = clipboard::sequence_number();
                                if read_seq != 0 {
                                    last_read_seq = read_seq;
                                }
                                continue;
                            }
                        }
                    }
                };
                let read_seq = clipboard::sequence_number();
                if read_seq != 0 {
                    last_read_seq = read_seq;
                }
                let clip = match content {
                    Content::Text(text) => Clip::text(text, false),
                    Content::Picture(copied) => {
                        if generation != copies.load(Ordering::Relaxed) {
                            continue;
                        }
                        let Some(file) = picture::to_send(copied) else { continue };
                        let Some(clip) = Clip::picture(&file, false) else { continue };
                        clip
                    }
                };
                if generation != copies.load(Ordering::Relaxed) {
                    continue;
                }
                let copy_hash = clip_hash(&clip);
                {
                    let mut state = clip_state.lock().unwrap();
                    if state.last_hash == Some(copy_hash) {
                        continue;
                    }
                    state.record_outgoing(Instant::now(), clip.clone(), copy_hash);
                }
                let is_picture = clip.picture.is_some();
                for (id, link) in links.linked() {
                    if is_picture && !link.can(features::PICTURES) {
                        continue;
                    }
                    if links.send(&id, Message::Clip(clip.clone())) {
                        clip_state.lock().unwrap().mark_sent(&id, copy_hash);
                    }
                }
            }
            ClipJob::Write { generation, clip } => {
                if generation != copies.load(Ordering::Relaxed) {
                    continue;
                }
                let mut paste_cache = None;
                let file_cache = if clip.picture.is_some() {
                    let Some(file) = clip.picture_file() else { continue };
                    let Some(paste) = picture::to_paste(&file) else { continue };
                    paste_cache = Some(paste);
                    Some(file)
                } else {
                    None
                };
                let mut seq = None;
                for attempt in 0..2 {
                    if generation != copies.load(Ordering::Relaxed) {
                        break;
                    }
                    seq = match (&file_cache, &paste_cache) {
                        (Some(file), Some(paste)) => clipboard::write_picture(window, file, paste, clip.sensitive),
                        _ => clipboard::write_text(window, &clip.text, clip.sensitive),
                    };
                    if seq.is_some() || attempt == 1 || generation != copies.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                if let Some(seq) = seq {
                    if seq != 0 {
                        last_written_seq.store(seq, Ordering::Release);
                        last_read_seq = seq;
                    }
                }
            }
        }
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
    fn the_window_says_no_more_than_the_settings_allow() {
        let mut settings = Settings::default();
        let list = |settings: &Settings, notification: Notification, presenting: bool| {
            item(settings, &Entry { phone: "phone".into(), notification }, false, presenting, None).map(|item| (item.app_name, item.title, item.text))
        };
        let said = |app: &str, title: &str, text: &str| Some((app.to_string(), title.to_string(), text.to_string()));
        assert_eq!(list(&settings, notification(), false), said("Chat", "Ana", "Lunch?"));
        assert_eq!(list(&settings, Notification { title: String::new(), ..notification() }, false), said("Chat", "Chat", "Lunch?"));
        assert_eq!(list(&settings, Notification { sensitive: true, ..notification() }, false), said("Chat", "Chat", "New notification"));
        assert_eq!(list(&settings, notification(), true), None, "presenting");
        settings.notification_text = false;
        assert_eq!(list(&settings, notification(), false), said("Chat", "Chat", "New notification"));
        settings.notifications = false;
        assert_eq!(list(&settings, notification(), false), None, "off");
    }

    #[test]
    fn the_window_lists_the_newest_first_whichever_phone_came_last() {
        let at = |phone: &str, time: u64| item(&Settings::default(), &Entry { phone: phone.into(), notification: Notification { time, ..notification() } }, false, false, None).unwrap();
        let mut items = vec![at("tablet", 500), at("phone", 900), at("phone", 0), at("phone", 300)];
        newest_first(&mut items);
        assert_eq!(items.iter().map(|item| item.time).collect::<Vec<_>>(), [0, 900, 500, 300]);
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

    #[test]
    fn clip_state_flushes_pending_dedups_expires_and_clears_on_incoming() {
        let mut state = ClipState::default();
        let now = Instant::now();
        let clip = Clip::text("hello", false);
        let h = clip_hash(&clip);
        state.record_outgoing(now, clip.clone(), h);
        let peers = vec![("p1".into(), true), ("p2".into(), false)];
        assert_eq!(state.targets_for_pending(now, &peers), Some(clip.clone()));
        state.mark_sent("p1", h);
        assert_eq!(state.targets_for_pending(now, &peers), Some(clip.clone()));
        state.mark_sent("p2", h);
        assert_eq!(state.targets_for_pending(now, &peers), None);
        // A newly connected peer still gets the pending clip.
        let with_p3 = vec![("p1".into(), true), ("p3".into(), false)];
        assert_eq!(state.targets_for_pending(now, &with_p3), Some(clip));
        // Incoming clip clears pending and records incoming hash.
        let incoming = Clip::text("from phone", false);
        let ih = clip_hash(&incoming);
        state.record_incoming(ih);
        assert_eq!(state.last_hash, Some(ih));
        assert_eq!(state.targets_for_pending(now, &with_p3), None);
        // Expired pending clip is dropped.
        let old = Clip::text("stale", false);
        state.record_outgoing(now, old, 42);
        assert_eq!(state.targets_for_pending(now + PENDING_CLIP_TTL, &with_p3), None);
    }
}
