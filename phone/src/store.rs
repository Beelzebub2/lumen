//! What the phone keeps between runs: its settings, its PIN and discovery ID, and the PCs it saved. One JSON file
//! in the app's private files folder, written whole to a temporary file and then renamed over the old one.

use std::collections::BTreeMap;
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
    /// Apps whose notifications are never sent: package name to the app's label.
    pub muted_apps: BTreeMap<String, String>,
    pub clipboard: bool,
    /// Whether copies an app marks sensitive (passwords, codes) stay on the phone.
    pub clipboard_skip_sensitive: bool,
    /// Apps that posted notifications, so the person can mute them: package name to the app's label.
    pub notification_apps: BTreeMap<String, String>,
    /// Whether the person closed the home screen's tip about notification access.
    pub hide_notification_tip: bool,
    /// Battery and Do Not Disturb.
    pub status: bool,
    /// Whether a PC may make this phone ring to find it.
    pub ring: bool,

    /// Whether the Kotlin app's settings were brought over (done once).
    pub imported: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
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
            muted_apps: BTreeMap::new(),
            // Off until the person turns it on, like notification access.
            clipboard: false,
            clipboard_skip_sensitive: true,
            notification_apps: BTreeMap::new(),
            hide_notification_tip: false,
            status: true,
            ring: true,
            imported: false,
        }
    }
}

impl Settings {
    /// Fills in what a fresh or damaged file lacks: an ID and a valid PIN.
    fn complete(&mut self) -> bool {
        let mut changed = false;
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
        if first && crate::privacy::starts_muted(app, label) {
            self.muted_apps.insert(app.to_string(), label.to_string());
        }
        while self.notification_apps.len() > MAX_NOTIFICATION_APPS {
            let Some(drop) = self.notification_apps.keys().find(|known| !self.muted_apps.contains_key(*known)).cloned() else { break };
            self.notification_apps.remove(&drop);
        }
        true
    }
}

pub struct Store {
    path: PathBuf,
    settings: Mutex<Settings>,
}

impl Store {
    /// Opens the settings in `dir`, creating them on first use.
    pub fn open(dir: &Path) -> Store {
        let path = dir.join("settings.json");
        let mut settings: Settings =
            std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let changed = settings.complete();
        let store = Store { path, settings: Mutex::new(settings) };
        if changed {
            store.save(&store.settings.lock().unwrap());
        }
        store
    }

    pub fn get(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    /// Changes the settings and saves them if anything changed. Returns what `change` returned.
    pub fn update<T>(&self, change: impl FnOnce(&mut Settings) -> T) -> T {
        let mut settings = self.settings.lock().unwrap();
        let before = settings.clone();
        let result = change(&mut settings);
        settings.complete();
        if *settings != before {
            self.save(&settings);
        }
        result
    }

    fn save(&self, settings: &Settings) {
        let Ok(json) = serde_json::to_vec_pretty(settings) else { return };
        let temporary = self.path.with_extension("json.new");
        let written = std::fs::write(&temporary, json).and_then(|_| std::fs::rename(&temporary, &self.path));
        if let Err(error) = written {
            log::warn!("Could not save the settings: {error}");
        }
    }
}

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
fn new_device_id() -> String {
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
}
