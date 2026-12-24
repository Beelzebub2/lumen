//! What Lumen does with linked phones, on the window thread: their notifications become the PC's,
//! copied text and pictures go both ways, and what the person does on this PC goes back to the phone. Every privacy
//! setting is applied here, at the last moment, so changing one takes effect at once.

#[cfg_attr(target_os = "linux", path = "../linux/clipboard.rs")]
pub mod clipboard;
pub mod data;
pub mod files;
#[cfg_attr(target_os = "linux", path = "../linux/hands.rs")]
mod hands;
pub mod link;
#[cfg_attr(target_os = "linux", path = "../linux/picture.rs")]
mod picture;
pub mod players;
#[cfg_attr(target_os = "linux", path = "../linux/playing.rs")]
pub mod playing;
#[cfg(test)]
mod real_phone;
pub mod remote;
pub mod shelf;
#[cfg_attr(target_os = "linux", path = "../linux/toast.rs")]
pub mod toast;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_link::data::What;
use lumen_link::message::{base64, features, page, Call, CallAction, CallState, Clip, Media, MediaAction, Offered};
use lumen_link::{Message, Notification};

use crate::shared::Shared;
use crate::start::message::{Recent, RECENT};
use crate::store::{self, Settings};
use crate::system;
use clipboard::{Content, ReadResult};
use files::Arrived;
use link::{LinkEvent, Links, Wants};
use players::Heard;
use playing::Playing;
use toast::{Shown, ToastEvent, Toaster};

/// How many notifications the list keeps, newest first. In memory only.
const HISTORY: usize = 100;
/// How much of a notification goes to the Start menu's panel, which shows two lines of it.
const RECENT_TEXT: usize = 160;
/// What Lumen calls its own notifications; a phone's keys never start like this.
const OWN: &str = "lumen:";
/// The notification that a phone rings.
const CALL: &str = "lumen:call";
/// How many of Lumen's notifications about files can still be clicked.
const FILE_TOASTS: usize = 20;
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

/// What this PC can do for phones besides the usual, from the settings.
pub fn offers(settings: &Settings) -> Vec<&'static str> {
    let all = [
        (settings.files, features::FILES),
        (settings.open_links, features::LINKS),
        (settings.media, features::MEDIA),
        (settings.calls || settings.pause_on_call, features::CALLS),
        (settings.texts, features::TEXTS),
        (settings.remote, features::REMOTE),
    ];
    all.into_iter().filter(|(on, _)| settings.link && *on).map(|(_, feature)| feature).collect()
}

/// What a linked phone does right now, besides its battery.
#[derive(Clone, Debug, Default)]
pub struct Doing {
    pub media: Option<Heard>,
    /// It rings, or someone talks on it.
    pub call: Option<Call>,
}

/// Something in the rest of the app that wants to be heard on the window thread.
#[derive(Debug)]
pub enum HubEvent {
    /// Files that were asked for together have all come or gone.
    Files(Arrived),
    /// What plays on this PC changed.
    Playing(Media),
    /// These players were paused because of a call.
    Paused(Vec<String>),
}

type Events = Arc<dyn Fn(HubEvent) + Send + Sync>;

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
    pub doing: HashMap<String, Doing>,
    playing: Playing,
    /// What plays here, as phones were last told.
    here: Media,
    /// What each phone was last told plays here.
    told: HashMap<String, Media>,
    /// Players that were paused because of a call, to go on after it.
    paused: Option<Vec<String>>,
    /// Lumen's notifications about files, and what they are about.
    file_toasts: VecDeque<(String, Vec<PathBuf>)>,
    toasts: u64,
    events: Events,
}

impl Hub {
    pub fn new(shared: Arc<Shared>, links: Arc<Links>, window: clipboard::Owner, toast_events: Arc<dyn Fn(ToastEvent) + Send + Sync>, events: Events) -> Hub {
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
        let playing = {
            let events = Arc::clone(&events);
            Playing::new(shared.runtime.clone(), Arc::new(move |media| events(HubEvent::Playing(media))))
        };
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
            doing: HashMap::new(),
            playing,
            here: Media::default(),
            told: HashMap::new(),
            paused: None,
            file_toasts: VecDeque::new(),
            toasts: 0,
            events,
        };
        hub.apply_settings();
        hub
    }

    /// Takes in changed settings.
    pub fn apply_settings(&self) {
        let settings = self.shared.store.get();
        self.links.set_wants(wants(&settings));
        self.links.set_offers(&offers(&settings), remote::names(&settings.commands));
        self.listen();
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
            self.follow_links();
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
            Message::Offer { files } if settings.files => {
                self.take_files(&phone, files);
                true
            }
            Message::OpenLink { url } if settings.open_links => {
                if let Some(url) = page(&url) {
                    log::info!("Opening a page from phone {phone}");
                    if let Err(error) = system::open_page(url) {
                        log::warn!("Could not open a page from the phone: {error}");
                    }
                }
                false
            }
            Message::Media(media) if settings.media => {
                self.doing.entry(phone).or_default().media = Some(media).filter(|media| !media.players.is_empty()).map(Heard::new);
                true
            }
            Message::MediaDo { player, action, at } if settings.media => {
                self.playing.act(&player, action, at);
                false
            }
            Message::Call(call) => {
                self.on_call(&settings, &phone, call);
                true
            }
            Message::TextsChanged => {
                self.shared.shelf.texts_changed(&phone);
                false
            }
            Message::Run { id } => {
                self.shared.remote.run(&id);
                false
            }
            _ => false,
        }
    }

    /// Hears from the rest of the app. Returns true when the windows should draw again.
    pub fn on_event(&mut self, event: HubEvent) -> bool {
        match event {
            HubEvent::Files(arrived) => {
                self.say_files(&arrived);
                true
            }
            HubEvent::Playing(media) => {
                self.here = media;
                self.tell_playing(None);
                false
            }
            HubEvent::Paused(players) => {
                match &mut self.paused {
                    Some(paused) => paused.extend(players),
                    // The call was over before they were.
                    None => self.playing.resume(players),
                }
                false
            }
        }
    }

    /// Phones linked or unlinked, or said they can do something else.
    fn follow_links(&mut self) {
        let linked = self.links.linked();
        let phones: Vec<String> = linked.iter().map(|(id, _)| id.clone()).collect();
        self.shared.shelf.linked(&phones);
        self.told.retain(|phone, _| phones.contains(phone));
        self.shared.remote.linked(phones);
        let can = |phone: &str, feature: &str| linked.iter().any(|(id, link)| id == phone && link.can(feature));
        let mut calls_over = Vec::new();
        self.doing.retain(|phone, doing| {
            if !can(phone, features::MEDIA) {
                doing.media = None;
            }
            if doing.call.is_some() && !can(phone, features::CALLS) {
                doing.call = None;
                calls_over.push(phone.clone());
            }
            doing.media.is_some() || doing.call.is_some()
        });
        for phone in calls_over {
            self.call_over(&phone);
        }
        self.listen();
        // One that can show what plays here only now has not heard it yet.
        for (phone, _) in linked.iter().filter(|(_, link)| link.can(features::MEDIA)) {
            self.tell_playing(Some(phone));
        }
    }

    /// Looks at what plays here while a phone shows it, and only then.
    fn listen(&self) {
        let settings = self.shared.store.get();
        let wanted = settings.link && settings.media && self.links.linked().iter().any(|(_, link)| link.can(features::MEDIA));
        self.playing.listen(wanted);
    }

    /// Tells one phone, or all of them, what plays here.
    fn tell_playing(&mut self, only: Option<&str>) {
        if !self.shared.store.get().media {
            return;
        }
        for (phone, link) in self.links.linked() {
            let told = self.told.get(&phone) == Some(&self.here);
            let nothing = self.here.players.is_empty() && !self.told.contains_key(&phone);
            if !link.can(features::MEDIA) || only.is_some_and(|only| only != phone) || told || nothing {
                continue;
            }
            if self.links.send(&phone, Message::Media(self.here.clone())) {
                self.told.insert(phone, self.here.clone());
            }
        }
    }

    /// Puts a picture from a phone's photos on this PC's clipboard, as if it was copied here.
    pub fn copy_picture(&mut self, file: &[u8]) {
        let Some(clip) = Clip::picture(file, false) else { return };
        let generation = self.next_copy();
        let _ = self.clip_tx.send(ClipJob::Write { generation, clip });
    }

    /// Opens a web page on a phone.
    pub fn open_page(&self, phone: &str, url: &str) {
        self.links.send(phone, Message::OpenLink { url: url.into() });
    }

    /// Does something with what plays on a phone.
    pub fn media(&self, phone: &str, player: &str, action: MediaAction, at: Option<u64>) {
        self.links.send(phone, Message::MediaDo { player: player.into(), action, at });
    }

    // ---------------------------------------------------------------------- calls

    fn on_call(&mut self, settings: &Settings, phone: &str, call: Call) {
        if call.state == CallState::Idle {
            if let Some(doing) = self.doing.get_mut(phone) {
                doing.call = None;
            }
            self.call_over(phone);
            return;
        }
        let before = self.doing.entry(phone.to_string()).or_default().call.replace(call.clone());
        if before.as_ref() == Some(&call) {
            return;
        }
        if settings.pause_on_call && self.paused.is_none() {
            self.paused = Some(Vec::new());
            let events = Arc::clone(&self.events);
            self.playing.pause_all(move |players| events(HubEvent::Paused(players)));
        }
        let Some(toaster) = &self.toaster else { return };
        if call.state == CallState::Active {
            // Answered: there is nothing more to choose.
            toaster.remove(phone, CALL);
            return;
        }
        let quiet = (settings.quiet_when_busy && system::busy()) || (settings.quiet_when_presenting && self.presenting);
        if !settings.calls || quiet {
            return;
        }
        let (title, body) = call_words(&call, !settings.notification_text || (self.locked && settings.hide_when_locked));
        let phone_name = self.phone_name(settings, phone);
        let shown = Shown {
            phone,
            phone_name: &phone_name,
            key: CALL,
            app_name: "Lumen",
            title: &title,
            body: &body,
            icon: None,
            actions: CALL_ACTS.iter().map(|(title, _)| (*title, false)).collect(),
            // The phone rings already.
            sound: false,
            stays: true,
        };
        if let Err(error) = toaster.show(&shown) {
            log::warn!("Could not show a call: {error}");
        }
    }

    /// No more call on this phone.
    fn call_over(&mut self, phone: &str) {
        if let Some(toaster) = &self.toaster {
            toaster.remove(phone, CALL);
        }
        if !self.doing.values().any(|doing| doing.call.is_some()) {
            if let Some(players) = self.paused.take().filter(|players| !players.is_empty()) {
                self.playing.resume(players);
            }
        }
    }

    pub fn call(&self, phone: &str, action: CallAction) {
        self.links.send(phone, Message::CallDo { action });
        if action == CallAction::Silence {
            if let Some(toaster) = &self.toaster {
                toaster.remove(phone, CALL);
            }
        }
    }

    pub fn dial(&self, phone: &str, number: &str) {
        self.links.send(phone, Message::Dial { number: number.into() });
    }

    // ---------------------------------------------------------------------- files

    /// The person sent files from the phone: this PC gets them.
    fn take_files(&self, phone: &str, files: Vec<Offered>) {
        log::info!("Phone {phone} sends {} files", files.len());
        let files = files.into_iter().map(|file| (file.name, file.size, What::Offered { id: file.id })).collect();
        self.shared.files.fetch(phone, files, &system::downloads_dir());
    }

    /// Says that files came, or that some did not get through. Files that went well say so on the phone.
    fn say_files(&mut self, arrived: &Arrived) {
        if arrived.files.is_empty() && arrived.failed == 0 || !arrived.incoming && arrived.failed == 0 {
            return;
        }
        if let (true, [file]) = (arrived.open, arrived.files.as_slice()) {
            if let Err(error) = system::open_file(file) {
                log::warn!("Could not open {}: {error}", file.display());
            }
            return;
        }
        let settings = self.shared.store.get();
        let quiet = (settings.quiet_when_busy && system::busy()) || (settings.quiet_when_presenting && self.presenting);
        let Some(toaster) = self.toaster.as_ref().filter(|_| !quiet) else { return };
        let phone_name = self.phone_name(&settings, &arrived.phone);
        let (title, body) = file_words(arrived, &phone_name);
        self.toasts += 1;
        let key = format!("{OWN}files:{}", self.toasts);
        let actions = match arrived.files.len() {
            0 => Vec::new(),
            1 => vec![("Open", false), ("Show in folder", false)],
            _ => vec![("Show in folder", false)],
        };
        let shown = Shown {
            phone: &arrived.phone,
            phone_name: &phone_name,
            key: &key,
            app_name: "Lumen",
            title: &title,
            body: &body,
            icon: None,
            actions,
            sound: settings.notification_sound,
            stays: false,
        };
        if let Err(error) = toaster.show(&shown) {
            log::warn!("Could not show that files came: {error}");
        }
        self.file_toasts.push_back((key, if arrived.incoming { arrived.files.clone() } else { Vec::new() }));
        while self.file_toasts.len() > FILE_TOASTS {
            self.file_toasts.pop_front();
        }
    }

    /// The person clicked one of Lumen's own notifications. `button` is the one they pressed, if it was one.
    fn on_own_toast(&mut self, phone: &str, key: &str, button: Option<usize>) {
        if key == CALL {
            if let Some((_, action)) = button.and_then(|button| CALL_ACTS.get(button)) {
                self.call(phone, *action);
            }
            return;
        }
        let Some((_, files)) = self.file_toasts.iter().find(|(known, _)| known == key) else { return };
        let Some(first) = files.first() else { return };
        let opened = match (files.len(), button) {
            (1, None | Some(0)) => system::open_file(first),
            _ => system::show_file(first),
        };
        if let Err(error) = opened {
            log::warn!("Could not open {}: {error}", first.display());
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
            stays: false,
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
            ToastEvent::Open { phone, key } if key.starts_with(OWN) => {
                self.on_own_toast(&phone, &key, None);
                None
            }
            ToastEvent::Act { phone, key, index, .. } if key.starts_with(OWN) => {
                self.on_own_toast(&phone, &key, Some(index));
                None
            }
            ToastEvent::Dismissed { key, .. } if key.starts_with(OWN) => None,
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

/// The buttons on the notification that a phone rings.
const CALL_ACTS: [(&str, CallAction); 3] = [("Answer", CallAction::Answer), ("Decline", CallAction::End), ("Silence", CallAction::Silence)];

/// Who calls, for the notification: a title and the line below it.
fn call_words(call: &Call, hidden: bool) -> (String, String) {
    if hidden {
        return ("Your phone rings".into(), "Someone calls. You talk on the phone.".into());
    }
    match (&call.name, &call.number) {
        (Some(name), Some(number)) => (format!("{name} calls"), format!("{number}. You talk on the phone.")),
        (Some(name), None) => (format!("{name} calls"), "You talk on the phone.".into()),
        (None, Some(number)) => (format!("{number} calls"), "You talk on the phone.".into()),
        // Hidden, or not told yet: Android tells of the number a moment after the ringing.
        (None, None) => ("Your phone rings".into(), "You talk on the phone.".into()),
    }
}

/// How files that came, or could not go, are told of.
fn file_words(arrived: &Arrived, phone: &str) -> (String, String) {
    let files = |count: usize| if count == 1 { "1 file".to_string() } else { format!("{count} files") };
    let why = arrived.why.clone().unwrap_or_default();
    match (arrived.incoming, arrived.files.as_slice(), arrived.failed) {
        (true, [file], 0) => (file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(), format!("From {phone}, in your downloads.")),
        (true, came, 0) => (format!("{} from {phone}", files(came.len())), "They are in your downloads, in the folder Lumen.".into()),
        (true, [], failed) => (format!("{} did not come from {phone}", files(failed)), why),
        (true, came, failed) => (format!("{} from {phone}", files(came.len())), format!("{} did not come. {why}", files(failed))),
        (false, _, failed) => (format!("{} did not get to {phone}", files(failed)), why),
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
    fn what_this_pc_offers_follows_the_settings() {
        let mut settings = Settings::default();
        let usual = [features::FILES, features::LINKS, features::MEDIA, features::CALLS, features::TEXTS];
        assert_eq!(offers(&settings), usual, "a phone is no mouse until the person says so");
        settings.remote = true;
        assert!(offers(&settings).contains(&features::REMOTE));
        (settings.calls, settings.pause_on_call) = (false, true);
        assert!(offers(&settings).contains(&features::CALLS), "needed to pause");
        settings.link = false;
        assert!(offers(&settings).is_empty());
    }

    #[test]
    fn calls_and_files_are_told_in_words() {
        let call = Call { state: CallState::Ringing, number: Some("+351 912".into()), name: Some("Ana".into()) };
        assert_eq!(call_words(&call, false).0, "Ana calls");
        assert!(!format!("{:?}", call_words(&call, true)).contains("Ana"));
        let arrived = |incoming, files: &[&str], failed| Arrived {
            phone: "a".into(),
            incoming,
            files: files.iter().map(PathBuf::from).collect(),
            failed,
            why: (failed > 0).then(|| "The phone has no room for it.".into()),
            open: false,
        };
        assert_eq!(file_words(&arrived(true, &["/d/a.pdf"], 0), "A7").0, "a.pdf");
        assert_eq!(file_words(&arrived(true, &["/d/a.pdf", "/d/b.pdf"], 0), "A7").0, "2 files from A7");
        assert_eq!(file_words(&arrived(false, &[], 3), "A7"), ("3 files did not get to A7".into(), "The phone has no room for it.".into()));
        assert_eq!(file_words(&arrived(true, &["/d/a"], 1), "A7").1, "1 file did not come. The phone has no room for it.");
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
