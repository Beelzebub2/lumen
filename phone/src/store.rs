//! What the phone keeps between runs: its settings, its PIN and discovery ID, and the PCs it saved. One Keystore-protected file
//! in the app's private files folder, written whole to a temporary file and then renamed over the old one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::gate::SavedPc;

/// Upper bound for the shorter side of the captured picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Resolution {
    /// The phone's own resolution.
    #[default]
    Native,
    P1440,
    P1080,
    P720,
}

impl Resolution {
    pub const ALL: [Resolution; 4] = [Resolution::Native, Resolution::P1440, Resolution::P1080, Resolution::P720];

    pub fn short_side_cap(self) -> Option<u32> {
        match self {
            Resolution::Native => None,
            Resolution::P1440 => Some(1440),
            Resolution::P1080 => Some(1080),
            Resolution::P720 => Some(720),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Resolution::Native => "Native",
            Resolution::P1440 => "1440p",
            Resolution::P1080 => "1080p",
            Resolution::P720 => "720p",
        }
    }
}

pub const FRAME_RATES: [u32; 4] = [30, 60, 90, 120];
pub const BITRATES_MBPS: [u32; 5] = [8, 16, 30, 50, 80];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub relays: BTreeMap<String, lumen_link::remote::Device>,
    pub pending_forget: Vec<lumen_link::remote::Device>,
    /// A random ID that lets PCs recognise this phone when its address changes. It identifies the install, not the
    /// person, and never leaves the local network.
    pub id: String,
    /// The six digits a new PC types to watch.
    pub pin: String,
    pub resolution: Resolution,
    pub fps: u32,
    pub bitrate_mbps: u32,
    /// Whether the phone's own sound goes along with the picture.
    pub sound: bool,
    /// Whether PCs may control the phone once Lumen's accessibility service is on.
    pub control: bool,
    /// PCs that connect with their key instead of the PIN, most recently seen first.
    pub pcs: Vec<SavedPc>,

    /// Whether saved PCs stay linked to this phone while nothing is shared.
    pub link: bool,
    /// Whether notifications go to linked PCs (once Android lets Lumen read them).
    pub notifications: bool,
    /// Whether notifications marked private, and one-time codes, are sent with their text; off sends them as
    /// "Hidden".
    pub notification_sensitive: bool,
    /// Whether calls and alarms that ring go too, and what goes on for a while: downloads, timers, directions.
    pub notification_live: bool,
    /// Send only the notifications of `picked_apps`, instead of every app's but those in `muted_apps`.
    pub only_picked_apps: bool,
    /// Apps the person picked for `only_picked_apps`: package name to the app's label.
    pub picked_apps: BTreeMap<String, String>,
    /// Apps left out while every app's notifications are sent: package name to the app's label.
    pub muted_apps: BTreeMap<String, String>,
    /// Banks, password managers and the like that the person turned on, by package name: they don't start muted.
    pub allowed_apps: BTreeSet<String>,
    pub clipboard: bool,
    /// Whether copies an app marks sensitive (passwords, codes) stay on the phone.
    pub clipboard_skip_sensitive: bool,
    /// Apps that posted notifications, so the person can mute them: package name to the app's label.
    pub notification_apps: BTreeMap<String, String>,
    /// Whether the person closed the home screen's tip about notification access.
    pub hide_notification_tip: bool,
    pub hide_screenshot_tip: bool,
    pub hide_clipboard_tip: bool,
    /// Whether the person closed the home screen's word that control stopped. It is back once control has run again.
    pub hide_control_tip: bool,
    /// Battery and Do Not Disturb.
    pub status: bool,
    /// Whether a PC may make this phone ring to find it.
    pub ring: bool,
    /// Whether this phone may play a linked PC's sound, as its speaker.
    pub speaker: bool,
    /// Whether a PC's sound plays alongside other apps here instead of pausing them.
    pub speaker_mix: bool,
    /// Whether linked PCs may put files in Lumen's folder in the downloads.
    pub files: bool,
    /// Whether a linked PC may open a web page here.
    pub open_links: bool,
    /// Whether linked PCs show what plays here, and may pause and skip it.
    pub media: bool,
    /// Whether linked PCs may look through the photos and videos.
    pub photos: bool,
    /// Whether linked PCs may look through the phone's folders, and put files there.
    pub storage: bool,
    /// Whether linked PCs draw this phone with its wallpaper, and not only in its colours.
    pub wallpaper: bool,
    /// Whether linked PCs may read and send text messages.
    pub texts: bool,
    /// Whether linked PCs hear of calls, and may answer, decline and start them.
    pub calls: bool,

    /// Whether Lumen's own screens are black, for AMOLED screens.
    pub amoled: bool,

    /// Whether the Kotlin app's settings were brought over (done once).
    pub imported: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            relays: BTreeMap::new(),
            pending_forget: Vec::new(),
            id: String::new(),
            pin: String::new(),
            resolution: Resolution::Native,
            fps: 60,
            bitrate_mbps: 50,
            sound: true,
            control: true,
            pcs: Vec::new(),
            link: true,
            notifications: true,
            notification_sensitive: false,
            notification_live: true,
            only_picked_apps: false,
            picked_apps: BTreeMap::new(),
            muted_apps: BTreeMap::new(),
            allowed_apps: BTreeSet::new(),
            // Off until the person turns it on, like notification access.
            clipboard: false,
            clipboard_skip_sensitive: true,
            notification_apps: BTreeMap::new(),
            hide_notification_tip: false,
            hide_screenshot_tip: false,
            hide_clipboard_tip: false,
            hide_control_tip: false,
            status: true,
            ring: true,
            speaker: true,
            speaker_mix: false,
            files: true,
            open_links: true,
            media: true,
            // These also need Android's permission, which Lumen asks for when they are turned on.
            photos: false,
            storage: false,
            wallpaper: false,
            texts: false,
            calls: false,
            amoled: false,
            imported: false,
        }
    }
}

impl Settings {
    /// What linked PCs are told this phone can do, as the settings are now.
    pub fn features(&self) -> Vec<&'static str> {
        use lumen_link::message::features::*;
        let optional = [
            (self.ring, RING),
            (self.speaker, SPEAKER),
            (self.speaker, SURROUND),
            (self.files, FILES),
            (self.open_links, LINKS),
            (self.media, MEDIA),
            (self.photos, PHOTOS),
            (self.storage, STORAGE),
            (self.texts, TEXTS),
            (self.calls, CALLS),
            (self.calls, DIAL),
        ];
        let always = [NOTIFICATIONS, CLIPBOARD, PICTURES, STATUS, AWAY, CALM, WALLPAPER, RING_STATE];
        always.into_iter().chain(optional.into_iter().filter(|(on, _)| *on).map(|(_, feature)| feature)).collect()
    }

    /// Whether something that is on needs Lumen's accessibility service.
    pub fn uses_control(&self) -> bool {
        self.control || (!cfg!(feature = "play-distribution") && self.link && self.clipboard)
    }

    /// Also checked when an automatic copy leaves the reconnect queue.
    pub fn sends_copy(&self, sensitive: bool) -> bool {
        self.link && self.clipboard && !(sensitive && self.clipboard_skip_sensitive)
    }

    /// Fills in what a fresh or damaged file lacks: an ID and a valid PIN.
    fn complete(&mut self) -> bool {
        let mut changed = false;
        self.relays.retain(|id, device| {
            let current = self.pcs.iter().find(|pc| pc.id == *id).and_then(|pc| pc.link_key());
            if current.is_some_and(|key| lumen_link::relay::mailbox(&key) == device.mailbox) { return true; }
            self.pending_forget.push(device.clone());
            changed = true;
            false
        });
        if !is_device_id(&self.id) {
            self.id = new_device_id();
            changed = true;
        }
        if !is_pin(&self.pin) {
            self.pin = new_pin();
            changed = true;
        }
        if !FRAME_RATES.contains(&self.fps) {
            self.fps = 60;
            changed = true;
        }
        if !BITRATES_MBPS.contains(&self.bitrate_mbps) {
            self.bitrate_mbps = 50;
            changed = true;
        }
        changed
    }
}

impl Settings {
    /// Reads the Kotlin app's preferences. Anything missing or unreadable keeps its value.
    fn take_over(&mut self, old: &serde_json::Value) {
        let text = |name: &str| old[name].as_str();
        if let Some(id) = text("device_id").filter(|id| is_device_id(id)) {
            self.id = id.into();
        }
        if let Some(pin) = text("pin").filter(|pin| is_pin(pin)) {
            self.pin = pin.into();
        }
        match text("resolution") {
            Some("NATIVE") => self.resolution = Resolution::Native,
            Some("P1440") => self.resolution = Resolution::P1440,
            Some("P1080") => self.resolution = Resolution::P1080,
            Some("P720") => self.resolution = Resolution::P720,
            _ => {}
        }
        let number = |name: &str, prefix: &str| text(name).and_then(|value| value.strip_prefix(prefix)).and_then(|value| value.parse::<u32>().ok());
        if let Some(fps) = number("fps", "FPS").filter(|fps| FRAME_RATES.contains(fps)) {
            self.fps = fps;
        }
        if let Some(mbps) = number("bitrate", "MBPS").filter(|mbps| BITRATES_MBPS.contains(mbps)) {
            self.bitrate_mbps = mbps;
        }
        if let Some(sound) = old["sound"].as_bool() {
            self.sound = sound;
        }
        if let Some(control) = old["control"].as_bool() {
            self.control = control;
        }
        if let Some(pcs) = text("saved_pcs").map(crate::gate::decode_legacy).filter(|pcs| !pcs.is_empty()) {
            self.pcs = pcs;
        }
    }
}

/// At most this many apps are remembered for the notification list; muted ones are always kept.
pub const MAX_NOTIFICATION_APPS: usize = 150;

impl Settings {
    /// Remembers an app that posted a notification; a bank, payment app, password manager or authenticator
    /// seen for the first time starts muted. Returns true when anything changed.
    pub fn remember_app(&mut self, app: &str, label: &str) -> bool {
        if self.notification_apps.get(app).is_some_and(|known| known == label) {
            return false;
        }
        let first = self.notification_apps.insert(app.to_string(), label.to_string()).is_none();
        if first && !self.allowed_apps.contains(app) && crate::privacy::starts_muted(app, label) {
            self.muted_apps.insert(app.to_string(), label.to_string());
        }
        while self.notification_apps.len() > MAX_NOTIFICATION_APPS {
            let Some(drop) = self.notification_apps.keys().find(|known| !self.muted_apps.contains_key(*known)).cloned() else { break };
            self.notification_apps.remove(&drop);
        }
        true
    }

    /// Whether this app's notifications go to linked PCs.
    pub fn sends_app(&self, app: &str, label: &str) -> bool {
        if self.only_picked_apps {
            return self.picked_apps.contains_key(app);
        }
        // An app that hasn't posted yet is as `remember_app` will have it.
        let seen = self.notification_apps.contains_key(app) || self.allowed_apps.contains(app);
        !self.muted_apps.contains_key(app) && (seen || !crate::privacy::starts_muted(app, label))
    }

    /// The person turned an app on or off. Sending every app and sending only picked ones each keep their own list,
    /// so going from one to the other and back loses nothing.
    pub fn choose_app(&mut self, app: &str, label: &str, on: bool) {
        if !self.only_picked_apps {
            if on && crate::privacy::starts_muted(app, label) {
                self.allowed_apps.insert(app.to_string());
            } else {
                self.allowed_apps.remove(app);
            }
        }
        let (list, listed) = if self.only_picked_apps { (&mut self.picked_apps, on) } else { (&mut self.muted_apps, !on) };
        if listed {
            list.insert(app.to_string(), label.to_string());
        } else {
            list.remove(app);
        }
    }
}

pub struct Store {
    path: PathBuf,
    locked: bool,
    settings: Mutex<Settings>,
    #[cfg(any(target_os = "android", test))]
    sessions: Mutex<crate::pair_session::Sessions>,
}

impl Store {
    /// Opens the settings in `dir`, creating them on first use.
    pub fn open(dir: &Path) -> Store {
        let path = dir.join("settings.json");
        let (loaded, legacy) = match std::fs::read(&path) {
            Ok(bytes) => match bytes.strip_prefix(MAGIC) {
                Some(sealed) => (unseal(sealed).and_then(|data| parse(&data)), false),
                None => (parse(&bytes), true),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Ok(Settings::default()), false),
            Err(_) => (Err(Unread::NotNow), false),
        };
        let locked = matches!(loaded, Err(Unread::NotNow));
        let mut settings = loaded.unwrap_or_else(|why| {
            if why == Unread::Lost {
                log::error!("The settings can't be read any more. Setting them aside and starting anew.");
                let _ = std::fs::rename(&path, path.with_extension("damaged"));
            } else {
                log::error!("Settings unavailable. Leaving the original file intact.");
            }
            Settings { imported: true, ..Default::default() }
        });
        let changed = settings.complete() || legacy;
        let store = Store {
            path, locked, settings: Mutex::new(settings),
            #[cfg(any(target_os = "android", test))]
            sessions: Mutex::default(),
        };
        if changed {
            store.save(&store.settings.lock().unwrap());
        }
        store
    }

    /// Takes over what the Kotlin app (Lumen 1.3 and older) kept, the first time this version runs: `old` reads it,
    /// as a JSON object of its preferences.
    pub fn import(&self, old: impl FnOnce() -> Option<String>) {
        if self.settings.lock().unwrap().imported {
            return;
        }
        let old = old();
        self.update(|settings| {
            if let Some(old) = old.as_deref().and_then(|old| serde_json::from_str::<serde_json::Value>(old).ok()) {
                settings.take_over(&old);
                log::info!("Took over the settings of an older Lumen, {} saved PCs among them", settings.pcs.len());
            }
            settings.imported = true;
        });
    }

    /// Local discovery only needs the ID and Link flag, never PINs or pairing records.
    #[cfg(target_os = "android")]
    pub(crate) fn discovery_identity(&self, live: bool) -> Option<(String, bool)> {
        let settings = self.settings.lock().unwrap();
        (live || settings.link).then(|| (settings.id.clone(), settings.link))
    }

    pub fn get(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    /// Bind to the exact entry used by authentication, under the same lock as changes to it.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn lease(&self, pc: &SavedPc, purpose: crate::pair_session::Purpose) -> Option<crate::pair_session::Lease> {
        let settings = self.settings.lock().unwrap();
        self.sessions.lock().unwrap().bind(&settings, pc, purpose)
    }

    /// Changes the settings and saves them if anything changed. Returns what `change` returned.
    pub fn update<T>(&self, change: impl FnOnce(&mut Settings) -> T) -> T {
        let mut settings = self.settings.lock().unwrap();
        let before = settings.clone();
        let result = change(&mut settings);
        settings.complete();
        #[cfg(any(target_os = "android", test))]
        if settings.link != before.link || settings.pcs != before.pcs {
            self.sessions.lock().unwrap().changed(&before, &settings);
        }
        if *settings != before {
            self.save(&settings);
        }
        result
    }

    fn save(&self, settings: &Settings) {
        if self.locked { return; }
        let Ok(plain) = serde_json::to_vec(settings) else { return };
        let Some(sealed) = seal(&plain) else {
            log::error!("Could not protect settings");
            return;
        };
        let json = [MAGIC, &sealed].concat();
        let temporary = self.path.with_extension("json.new");
        let written = std::fs::write(&temporary, json).and_then(|_| std::fs::rename(&temporary, &self.path));
        if let Err(error) = written {
            log::warn!("Could not save the settings: {error}");
        }
    }
}

const MAGIC: &[u8] = b"LUMEN-KEYSTORE-1\0";

/// Why the settings that are there can't be read.
#[derive(Debug, PartialEq, Eq)]
enum Unread {
    /// The file is damaged, or the key it was sealed with is gone. No later try can read it.
    Lost,
    /// The phone doesn't give them out right now, as can happen just after it starts.
    NotNow,
}

fn parse(json: &[u8]) -> Result<Settings, Unread> {
    serde_json::from_slice(json).map_err(|_| Unread::Lost)
}

fn seal(plain: &[u8]) -> Option<Vec<u8>> {
    protect(plain, true).flatten()
}

fn unseal(sealed: &[u8]) -> Result<Vec<u8>, Unread> {
    protect(sealed, false).ok_or(Unread::NotNow)?.ok_or(Unread::Lost)
}

/// None when Android's Keystore doesn't answer, and None inside when it can never open `input`.
#[cfg(target_os = "android")]
fn protect(input: &[u8], encrypt: bool) -> Option<Option<Vec<u8>>> {
    use jni::objects::{JByteArray, JValue};
    crate::jvm::with_env(|env| {
        let class = crate::jvm::bridge(env)?;
        let bytes = env.byte_array_from_slice(input)?;
        let result = env.call_static_method(class, "protect", "([BZ)[B", &[JValue::Object(&bytes), JValue::Bool(encrypt as u8)])?.l()?;
        if result.is_null() {
            return Ok(None);
        }
        env.convert_byte_array(JByteArray::from(result)).map(Some)
    })
}

// The host runs the store's migration tests without an Android VM.
#[cfg(all(test, not(target_os = "android")))]
fn protect(input: &[u8], _: bool) -> Option<Option<Vec<u8>>> { Some(Some(input.to_vec())) }
#[cfg(all(not(test), not(target_os = "android")))]
fn protect(_: &[u8], _: bool) -> Option<Option<Vec<u8>>> { None }

pub fn is_pin(text: &str) -> bool {
    text.len() == 6 && text.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn new_pin() -> String {
    let mut bytes = [0u8; 6];
    crate::gate::random(&mut bytes);
    // 250 is the largest multiple of 10 that fits a byte: rejecting larger bytes keeps every digit equally likely.
    let mut digits = String::new();
    let mut pool = bytes.to_vec();
    while digits.len() < 6 {
        if pool.is_empty() {
            let mut more = [0u8; 8];
            crate::gate::random(&mut more);
            pool.extend_from_slice(&more);
        }
        let byte = pool.remove(0);
        if byte < 250 {
            digits.push(char::from(b'0' + byte % 10));
        }
    }
    digits
}

fn is_device_id(text: &str) -> bool {
    (8..=64).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// A random UUID (version 4), the form the Kotlin app used.
pub fn new_device_id() -> String {
    let mut bytes = [0u8; 16];
    crate::gate::random(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = lumen_link::to_hex(&bytes);
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_reads_the_phone_is_off_until_it_is_turned_on() {
        use lumen_link::message::features::*;
        let mut settings = Settings::default();
        let can = settings.features();
        assert!([FILES, LINKS, MEDIA].iter().all(|feature| can.contains(feature)));
        assert!([PHOTOS, STORAGE, TEXTS, CALLS, DIAL].iter().all(|feature| !can.contains(feature)));
        settings.photos = true;
        settings.files = false;
        assert!(settings.features().contains(&PHOTOS) && !settings.features().contains(&FILES));
    }

    #[test]
    fn a_new_store_has_an_id_and_a_pin() {
        let dir = std::env::temp_dir().join(format!("lumen-phone-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir);
        let settings = store.get();
        assert!(is_pin(&settings.pin));
        assert!(is_device_id(&settings.id) && settings.id.len() == 36);
        // Saved and read back the same.
        assert_eq!(Store::open(&dir).get(), settings);
        store.update(|settings| settings.sound = false);
        assert!(!Store::open(&dir).get().sound);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_not_in_the_way() {
        let dir = std::env::temp_dir().join(format!("lumen-phone-damaged-{}", std::process::id()));
        for damaged in [&b"half a"[..], b"", b"LUMEN-KEYSTORE-1\0half a"] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("settings.json"), damaged).unwrap();
            let store = Store::open(&dir);
            store.update(|settings| settings.sound = false);
            assert_eq!(Store::open(&dir).get(), store.get(), "what the person sets from now on is kept");
            assert!(!store.get().sound);
            assert_eq!(std::fs::read(dir.join("settings.damaged")).unwrap(), damaged);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn takes_over_the_kotlin_apps_settings_once() {
        let dir = std::env::temp_dir().join(format!("lumen-phone-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hash = "ab".repeat(32);
        let old = serde_json::json!({
            "device_id": "0b1c2d3e-0000-4000-8000-123456789abc",
            "pin": "135790",
            "resolution": "P1080",
            "fps": "FPS120",
            "bitrate": "MBPS30",
            "sound": false,
            "control": false,
            "saved_pcs": format!("pc-1\t{hash}\t1000\t2000\tDesk"),
        });
        let store = Store::open(&dir);
        store.import(|| Some(old.to_string()));
        let settings = Store::open(&dir).get();
        assert_eq!((settings.id.as_str(), settings.pin.as_str()), ("0b1c2d3e-0000-4000-8000-123456789abc", "135790"));
        assert_eq!((settings.resolution, settings.fps, settings.bitrate_mbps), (Resolution::P1080, 120, 30));
        assert!(!settings.sound && !settings.control && settings.imported);
        // Only once: what the person changes afterwards stays.
        store.update(|settings| settings.pin = "246802".into());
        store.import(|| panic!("asked again"));
        assert_eq!(store.get().pin, "246802");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keeps_its_own_values_where_the_old_ones_are_unreadable() {
        let mut settings = Settings::default();
        settings.take_over(&serde_json::json!({ "pin": "12", "fps": "FPS75", "resolution": 3, "sound": "yes", "saved_pcs": "" }));
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn every_app_is_sent_but_the_muted_ones() {
        let mut settings = Settings::default();
        assert!(settings.sends_app("com.chat", "Chat"));
        assert!(!settings.sends_app("com.bank", "My Bank"), "a bank starts muted, also before it posts");
        settings.choose_app("com.chat", "Chat", false);
        settings.choose_app("com.bank", "My Bank", true);
        assert!(!settings.sends_app("com.chat", "Chat") && settings.sends_app("com.bank", "My Bank"));
        // Its first notification changes nothing about the person's choice.
        settings.remember_app("com.bank", "My Bank");
        assert!(settings.sends_app("com.bank", "My Bank"));
        settings.choose_app("com.chat", "Chat", true);
        assert!(settings.sends_app("com.chat", "Chat") && settings.muted_apps.is_empty());
        // Choosing doesn't make it look as if the app had posted.
        assert!(!settings.notification_apps.contains_key("com.chat"));
        settings.choose_app("com.bank", "My Bank", false);
        assert!(!settings.sends_app("com.bank", "My Bank"));
    }

    #[test]
    fn only_picked_apps_are_sent_when_asked() {
        let mut settings = Settings::default();
        settings.choose_app("com.game", "Game", false);
        settings.only_picked_apps = true;
        assert!(!settings.sends_app("com.chat", "Chat"));
        settings.choose_app("com.chat", "Chat", true);
        settings.remember_app("com.new", "New");
        assert!(settings.sends_app("com.chat", "Chat") && !settings.sends_app("com.new", "New"));
        // Each way of choosing keeps its list.
        settings.only_picked_apps = false;
        assert!(settings.sends_app("com.new", "New") && !settings.sends_app("com.game", "Game"));
        settings.only_picked_apps = true;
        assert!(settings.sends_app("com.chat", "Chat") && !settings.sends_app("com.game", "Game"));
        settings.choose_app("com.chat", "Chat", false);
        assert!(!settings.sends_app("com.chat", "Chat"));
    }

    #[test]
    fn settings_from_before_picking_apps_keep_their_muted_ones() {
        let old = r#"{"muted_apps":{"com.game":"Game"},"notification_apps":{"com.game":"Game","com.bank":"My Bank"}}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert!(!settings.sends_app("com.game", "Game") && settings.sends_app("com.new", "New"));
        assert!(settings.sends_app("com.bank", "My Bank"), "a bank the person had unmuted stays so");
    }

    #[test]
    fn automatic_copies_follow_the_current_settings() {
        let mut settings = Settings::default();
        assert!(!settings.sends_copy(false));
        settings.clipboard = true;
        assert!(settings.sends_copy(false));
        assert!(!settings.sends_copy(true));
        settings.clipboard_skip_sensitive = false;
        assert!(settings.sends_copy(true));
        settings.link = false;
        assert!(!settings.sends_copy(false));
    }

    #[test]
    fn pins_are_six_digits() {
        for _ in 0..100 {
            assert!(is_pin(&new_pin()));
        }
        assert!(!is_pin("12345a"));
        assert!(!is_pin("1234567"));
    }

    #[test]
    fn a_damaged_file_gets_valid_values() {
        let mut settings: Settings = serde_json::from_str(r#"{"pin":"12","fps":75,"bitrate_mbps":3,"sound":false}"#).unwrap();
        assert!(settings.complete());
        assert!(is_pin(&settings.pin));
        assert_eq!((settings.fps, settings.bitrate_mbps, settings.sound), (60, 50, false));
    }

    #[test]
    fn speaker_mix_defaults_off_and_persists() {
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(!old.speaker_mix);
        assert!(!Settings::default().speaker_mix);
        let dir = std::env::temp_dir().join(format!("lumen-phone-speaker-mix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir);
        store.update(|settings| settings.speaker_mix = true);
        assert!(Store::open(&dir).get().speaker_mix);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
