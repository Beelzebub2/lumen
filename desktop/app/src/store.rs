//! What Lumen keeps between runs: this PC's id, the phones that saved it, typed addresses and a few choices.
//! One file under %LOCALAPPDATA%\dev.lumen.desktop, protected with DPAPI, or ~/.local/share/dev.lumen.desktop on Linux,
//! where only this person can read it. It is written whole to a temporary file and moved into place, so a crash never
//! leaves half a file.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lumen_link::message::Look;
use serde::{Deserialize, Serialize};

/// How many typed addresses are kept and looked for again.
const MAX_ADDRESSES: usize = 8;
/// How many recently used addresses are remembered per saved phone for instant reconnection.
const MAX_PHONE_ADDRESSES: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SavedPhone {
    pub relay: Option<lumen_link::remote::Device>,
    /// The key the phone gave this PC (64 hex digits); it connects without a PIN.
    pub key: String,
    /// The phone's name when last seen.
    pub name: String,
    /// Keep in touch with this phone while it is reachable: notifications, clipboard and battery.
    pub link: bool,
    /// The phone's model and its look when it last linked, to draw it while it is away too.
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    /// Recently seen `ip:port` addresses for this phone, newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<String>,
}

impl Default for SavedPhone {
    fn default() -> Self {
        SavedPhone { relay: None, key: String::new(), name: String::new(), link: true, model: String::new(), look: None, addresses: Vec::new() }
    }
}

impl SavedPhone {
    fn new(key: &str, name: &str) -> SavedPhone {
        SavedPhone { key: key.to_string(), name: clip(name, 60), ..SavedPhone::default() }
    }
}

/// The corner of the screen that cards show in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    /// Where Windows shows its own.
    #[default]
    #[serde(other)]
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    pub fn is_left(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::BottomLeft)
    }

    pub fn is_top(self) -> bool {
        matches!(self, Corner::TopLeft | Corner::TopRight)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Random, made once: how phones tell this PC apart from others with the same name.
    pub pc_id: String,
    /// Open saved phones by themselves when they go live.
    pub open_saved: bool,
    /// Whether "Remember this PC" starts ticked on the PIN card.
    pub remember: bool,
    pub addresses: Vec<String>,
    pub phones: BTreeMap<String, SavedPhone>,
    /// Phones saved by the earlier Lumen (WebView2 storage) were copied over.
    pub imported: bool,
    /// The phone sound's volume, 0 to 100.
    pub volume: u8,
    pub muted: bool,
    /// Clicks, scrolling and keys go to phones that allow it.
    pub control: bool,
    /// The "Clicks, scrolling and keys now go to the phone" hint was shown once.
    pub control_hint: bool,
    /// The statistics panel opens with each phone.
    pub stats: bool,

    /// Lumen starts, out of sight, when the person signs in.
    pub start_at_sign_in: bool,
    /// Closing Lumen's window keeps Lumen running in the notification area, so phones stay linked.
    pub background: bool,
    /// Lumen's phone panel stands in for Phone Link's in the Start menu.
    pub start_panel: bool,

    /// Keep in touch with saved phones at all; each saved phone can also be left out.
    pub link: bool,

    /// Show phone notifications on this PC.
    pub notifications: bool,
    /// Show what notifications say; off shows only which app it is from.
    pub notification_text: bool,
    /// Show what sensitive notifications say, when the phone sends it.
    pub notification_sensitive: bool,
    /// Show nothing while a program covers the screen, or Windows is presenting.
    pub quiet_when_busy: bool,
    /// Show nothing while this PC is shown on a phone.
    pub quiet_when_presenting: bool,
    /// Leave out what notifications say while this PC is locked.
    pub hide_when_locked: bool,
    pub notification_sound: bool,
    /// Dismissing a notification on this PC dismisses it on the phone too.
    pub mirror_dismissals: bool,
    /// Apps (package names) whose notifications this PC does not show.
    pub muted_apps: BTreeMap<String, String>,
    /// Lumen draws notifications itself, on cards, rather than leaving that to the system. On from the start where Lumen
    /// can tell when the person wants none.
    pub cards: bool,
    pub card_corner: Corner,
    /// How long a card stays, in seconds; 0 until it is closed.
    pub card_seconds: u16,
    /// Get the pictures in notifications: who they are from, and what they show.
    pub notification_pictures: bool,
    /// List what goes on on the phone in the menu at Lumen's icon: downloads, timers, directions, calls in apps.
    pub notification_live: bool,

    /// Share copied text and pictures between this PC and linked phones.
    pub clipboard: bool,
    /// Send what is copied on this PC.
    pub clipboard_send: bool,
    /// Put what is copied on a phone on this PC's clipboard.
    pub clipboard_receive: bool,
    /// Never send what a password manager copied.
    pub clipboard_skip_secret: bool,

    /// Take the files phones send.
    pub files: bool,
    /// Open the links phones send in the browser.
    pub open_links: bool,
    /// Show and control what plays on phones, and let them do the same here.
    pub media: bool,
    /// Pause what plays on this PC while a phone rings or someone talks on it.
    pub pause_on_call: bool,
    /// Show who calls a phone, and calls in its apps and alarms while they ring, with buttons to answer and decline.
    pub calls: bool,
    /// Show phones' text messages.
    pub texts: bool,

    /// Phones may be this PC's mouse and keyboard.
    pub remote: bool,
    /// What phones may run here besides that.
    pub commands: Vec<SavedCommand>,
    /// What the desktop gave Lumen to move the pointer again without asking (Linux with Wayland).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_token: Option<String>,
}

/// Something a phone can have this PC do. The phone only learns its name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SavedCommand {
    pub id: String,
    pub name: String,
    /// What is run, as one types it in a terminal.
    pub run: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            pc_id: String::new(),
            open_saved: true,
            remember: true,
            addresses: Vec::new(),
            phones: BTreeMap::new(),
            imported: false,
            volume: 100,
            muted: false,
            control: true,
            control_hint: false,
            stats: false,
            start_at_sign_in: false,
            background: true,
            start_panel: false,
            link: true,
            notifications: true,
            notification_text: true,
            notification_sensitive: false,
            quiet_when_busy: true,
            quiet_when_presenting: true,
            hide_when_locked: true,
            notification_sound: true,
            mirror_dismissals: true,
            muted_apps: BTreeMap::new(),
            cards: cfg!(windows),
            card_corner: Corner::default(),
            card_seconds: 7,
            notification_pictures: true,
            notification_live: true,
            clipboard: true,
            clipboard_send: true,
            clipboard_receive: true,
            clipboard_skip_secret: true,
            files: true,
            open_links: true,
            media: true,
            pause_on_call: true,
            calls: true,
            texts: true,
            remote: false,
            commands: Vec::new(),
            remote_token: None,
        }
    }
}

pub struct Store {
    path: Option<PathBuf>,
    settings: Mutex<Settings>,
}

impl Store {
    pub fn open() -> Store {
        let path = data_dir().map(|dir| dir.join("settings.json"));
        let (mut settings, mut changed) = match path.as_ref().map(std::fs::read) {
            Some(Ok(bytes)) => match decode(&bytes) {
                Some(settings) => (settings, cfg!(windows) && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_ok()),
                None => return Self::locked(),
            },
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => return Self::locked(),
            _ => (Settings::default(), false),
        };
        if !is_pc_id(&settings.pc_id) {
            settings.pc_id = random_hex(16);
            changed = true;
        }
        let before = settings.phones.len();
        settings.phones.retain(|id, phone| !id.is_empty() && id.len() <= 64 && is_hex(&phone.key, 64));
        changed |= settings.phones.len() != before;
        let store = Store { path, settings: Mutex::new(settings) };
        if changed {
            store.save();
        }
        store
    }

    fn locked() -> Self {
        log::error!("Settings unavailable. Leaving the original file intact.");
        Self { path: None, settings: Mutex::new(Settings { pc_id: random_hex(16), imported: true, ..Default::default() }) }
    }

    pub fn get(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn update(&self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings.lock().unwrap());
        self.save();
    }

    pub fn saved_key(&self, phone: &str) -> Option<String> {
        self.settings.lock().unwrap().phones.get(phone).map(|saved| saved.key.clone())
    }

    pub fn save_phone(&self, phone: &str, key: Option<&str>, name: &str) {
        self.update(|settings| match (settings.phones.get_mut(phone), key) {
            (Some(saved), key) => {
                if let Some(key) = key.filter(|key| is_hex(key, 64)) {
                    if key != saved.key { saved.relay = None; }
                    saved.key = key.to_string();
                }
                saved.name = clip(name, 60);
            }
            (None, Some(key)) if is_hex(key, 64) => {
                settings.phones.insert(phone.to_string(), SavedPhone::new(key, name));
            }
            _ => {}
        });
    }

    /// Keeps what a saved phone says about its model and look.
    pub fn phone_looks(&self, phone: &str, model: &str, look: Option<&Look>) {
        let model = clip(model, 60);
        let look = look.cloned().map(|mut look| {
            look.cutouts.truncate(4);
            look.colors.truncate(3);
            look
        });
        let known = self.settings.lock().unwrap().phones.get(phone).is_none_or(|saved| saved.model == model && saved.look == look);
        if !known {
            self.update(|settings| {
                if let Some(saved) = settings.phones.get_mut(phone) {
                    (saved.model, saved.look) = (model, look);
                }
            });
        }
    }

    pub fn forget_phone(&self, phone: &str) {
        self.update(|settings| {
            settings.phones.remove(phone);
        });
    }

    /// Forgets every phone, address and choice, and gives this PC a new id, so no phone recognises it.
    pub fn forget_everything(&self) {
        self.update(|settings| {
            *settings = Settings { pc_id: random_hex(16), imported: true, ..Settings::default() };
        });
    }

    pub fn add_address(&self, address: &str) {
        self.update(|settings| {
            settings.addresses.retain(|item| item != address);
            settings.addresses.insert(0, address.to_string());
            settings.addresses.truncate(MAX_ADDRESSES);
        });
    }

    /// Remembers a working `ip:port` address for a saved phone, avoiding disk writes when unchanged.
    pub fn remember_address(&self, phone: &str, address: &str) {
        if address.is_empty() {
            return;
        }
        let changed = {
            let mut settings = self.settings.lock().unwrap();
            let Some(saved) = settings.phones.get_mut(phone) else { return };
            if saved.addresses.first().map(String::as_str) == Some(address) {
                false
            } else {
                saved.addresses.retain(|item| item != address);
                saved.addresses.insert(0, address.to_string());
                saved.addresses.truncate(MAX_PHONE_ADDRESSES);
                true
            }
        };
        if changed {
            self.save();
        }
    }

    /// Deduplicated candidate addresses to probe first: saved link-enabled phones' recent addresses, then typed ones.
    pub fn known_addresses(&self) -> Vec<String> {
        let settings = self.settings.lock().unwrap();
        let mut out = Vec::new();
        for saved in settings.phones.values().filter(|saved| settings.link && saved.link) {
            for address in &saved.addresses {
                if !out.contains(address) {
                    out.push(address.clone());
                }
            }
        }
        for address in &settings.addresses {
            if !out.contains(address) {
                out.push(address.clone());
            }
        }
        out
    }

    #[cfg(test)]
    pub fn open_memory_for_test() -> Store {
        let mut settings = Settings::default();
        settings.pc_id = random_hex(16);
        Store { path: None, settings: Mutex::new(settings) }
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let settings = self.settings.lock().unwrap();
        let json = match serde_json::to_vec(&*settings) {
            Ok(json) => json,
            Err(_) => return,
        };
        let Some(json) = encode(json) else {
            log::error!("Could not protect settings");
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let temporary = path.with_extension("json.tmp");
        if write_private(&temporary, &json).is_ok() && std::fs::rename(&temporary, path).is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
    }
}

#[cfg(windows)]
const MAGIC: &[u8] = b"LUMEN-DPAPI-1\0";

#[cfg(windows)]
fn encode(json: Vec<u8>) -> Option<Vec<u8>> {
    Some([MAGIC, &protect(&json, true)?].concat())
}

/// Linux has nothing like DPAPI that is there on every desktop: `write_private` keeps the file to this person.
#[cfg(not(windows))]
fn encode(json: Vec<u8>) -> Option<Vec<u8>> {
    Some(json)
}

fn decode(bytes: &[u8]) -> Option<Settings> {
    #[cfg(windows)]
    if let Some(ciphertext) = bytes.strip_prefix(MAGIC) {
        return serde_json::from_slice(&protect(ciphertext, false)?).ok();
    }
    serde_json::from_slice(bytes).ok()
}

#[cfg(windows)]
fn protect(bytes: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB { cbData: bytes.len().try_into().ok()?, pbData: bytes.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI borrows the input only during the call. Copy its output before LocalFree.
    unsafe {
        if encrypt {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output).ok()?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output).ok()?;
        }
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Some(data)
    }
}

#[cfg(all(test, windows))]
#[test]
fn dpapi_migrates_plaintext_and_rejects_corruption() {
    let old = br#"{"pcId":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
    let settings = decode(old).unwrap();
    let mut sealed = [MAGIC, &protect(old, true).unwrap()].concat();
    assert!(!sealed.windows(32).any(|w| w == settings.pc_id.as_bytes()));
    assert_eq!(decode(&sealed).unwrap().pc_id, settings.pc_id);
    *sealed.last_mut().unwrap() ^= 1;
    assert!(decode(&sealed).is_none());
}

/// Writes a file that only this person can read, as the keys of their phones are in it. On Windows its folder is
/// theirs alone already.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // One left behind would keep who could read it.
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

/// Lumen's folder in the user's local application data; the same one the Tauri builds used. LUMEN_DATA_DIR
/// points a test copy somewhere else.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LUMEN_DATA_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    #[cfg(windows)]
    let shared = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let shared = crate::system::xdg("XDG_DATA_HOME", ".local/share");
    shared.map(|dir| dir.join("dev.lumen.desktop"))
}

/// The shape of a PC id, as the viewer page has always made and checked them.
pub fn is_pc_id(text: &str) -> bool {
    (16..=64).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

pub fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    if getrandom::fill(&mut buffer).is_err() {
        // No system randomness: fall back to the clock, which is still unique enough for an id.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        for (index, byte) in buffer.iter_mut().enumerate() {
            *byte = (now.as_nanos() >> ((index % 16) * 8)) as u8 ^ index as u8;
        }
    }
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn clip(text: &str, chars: usize) -> String {
    text.trim().chars().take(chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_hex() {
        let id = random_hex(16);
        assert!(is_hex(&id, 32));
        assert!(!is_hex("ABCDEF", 6));
        assert!(!is_hex("abc", 4));
    }

    #[test]
    fn old_files_fill_in_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"addresses":["1.2.3.4:8080"]}"#).unwrap();
        assert!(settings.open_saved && settings.remember);
        assert_eq!(settings.addresses.len(), 1);
        assert!(settings.notification_pictures && settings.calls && settings.notification_live);
        assert_eq!((settings.card_corner, settings.card_seconds), (Corner::BottomRight, 7));
    }

    #[test]
    fn a_corner_this_lumen_does_not_know_is_the_usual_one() {
        let corner = |text: &str| serde_json::from_str::<Settings>(&format!(r#"{{"cardCorner":"{text}"}}"#)).unwrap().card_corner;
        assert_eq!((corner("top-left"), corner("middle")), (Corner::TopLeft, Corner::BottomRight));
        for known in Corner::ALL {
            assert_eq!(serde_json::from_str::<Corner>(&serde_json::to_string(&known).unwrap()).unwrap(), known);
        }
    }

    #[test]
    fn remembers_phone_addresses_deduplicated_and_capped() {
        let store = Store { path: None, settings: Mutex::new(Settings::default()) };
        let key = "a".repeat(64);
        store.save_phone("p1", Some(&key), "Phone");
        store.add_address("192.168.1.99:8080");
        for i in 1..=5 {
            store.remember_address("p1", &format!("192.168.1.{i}:8080"));
        }
        store.remember_address("p1", "192.168.1.3:8080");
        let saved = store.get().phones.remove("p1").unwrap();
        assert_eq!(saved.addresses, vec!["192.168.1.3:8080", "192.168.1.5:8080", "192.168.1.4:8080", "192.168.1.2:8080"]);
        let known = store.known_addresses();
        assert_eq!(known[0], "192.168.1.3:8080");
        assert_eq!(known.last().map(String::as_str), Some("192.168.1.99:8080"));
        let old_saved: SavedPhone = serde_json::from_str(r#"{"key":"abc","name":"Old"}"#).unwrap();
        assert!(old_saved.addresses.is_empty());
    }

    #[test]
    fn settings_are_saved_for_this_person_alone() {
        let dir = std::env::temp_dir().join(format!("lumen-store-{}", random_hex(8)));
        let path = dir.join("settings.json");
        let store = Store { path: Some(path.clone()), settings: Mutex::default() };
        // One left behind by a Lumen that was stopped while it saved.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(path.with_extension("json.tmp"), "half a").unwrap();
        store.save_phone("phone", Some(&"ab".repeat(32)), "Ana's phone");
        store.save_phone("phone", None, "Ana's new phone");
        let saved = decode(&std::fs::read(&path).unwrap()).unwrap();
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(saved.phones["phone"].name, "Ana's new phone");
    }
}
