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
    /// The phone has agreed on new keys for a connection before: the old way, which can't, is refused from then on.
    pub fresh: bool,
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
        SavedPhone { relay: None, key: String::new(), fresh: false, name: String::new(), link: true, model: String::new(), look: None, addresses: Vec::new() }
    }
}

impl SavedPhone {
    fn new(key: &str, name: &str) -> SavedPhone {
        SavedPhone { key: key.to_string(), fresh: true, name: clip(name, 60), ..SavedPhone::default() }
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
    /// Lumen's windows are black, for AMOLED screens.
    pub amoled: bool,

    /// Lumen starts, out of sight, when the person signs in.
    pub start_at_sign_in: bool,
    /// Closing Lumen's window keeps Lumen running in the notification area, so phones stay linked.
    pub background: bool,
    /// Lumen's phone panel stands in for Phone Link's in the Start menu.
    pub start_panel: bool,
    /// Show linked phones inside File Explorer's navigation pane (Windows Cloud Files API).
    pub explorer_folder: bool,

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
    /// They may see its screen and touch it, too.
    pub remote_screen: bool,
    /// They may do all that from other networks, through Remote Link.
    pub remote_away: bool,
    /// What phones may run here besides that.
    pub commands: Vec<SavedCommand>,
    /// What the desktop gave Lumen to move the pointer again without asking (Linux with Wayland).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_token: Option<String>,
    /// The same, for the permission that shows phones the screens as well.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_token: Option<String>,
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
            amoled: false,
            start_at_sign_in: false,
            background: true,
            start_panel: false,
            explorer_folder: false,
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
            remote_screen: false,
            remote_away: false,
            commands: Vec::new(),
            remote_token: None,
            screen_token: None,
        }
    }
}

pub struct Store {
    path: Option<PathBuf>,
    settings: Mutex<Settings>,
}

impl Store {
    pub fn open() -> Store {
        Self::open_at(data_dir().map(|dir| dir.join("settings.json")))
    }

    fn open_at(path: Option<PathBuf>) -> Store {
        let (mut settings, mut changed) = match path.as_ref().map(std::fs::read) {
            Some(Ok(bytes)) => match decode(&bytes) {
                Ok(settings) => (settings, cfg!(windows) && serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_ok()),
                Err(Unread::Lost) => {
                    log::error!("The settings can't be read any more. Setting them aside and starting anew.");
                    if let Some(path) = &path {
                        let _ = std::fs::rename(path, path.with_extension("damaged"));
                    }
                    (Settings { imported: true, ..Default::default() }, true)
                }
                Err(Unread::NotNow) => return Self::locked(),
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

    /// Keeps a phone's name, and the key it just gave this PC, if it did.
    pub fn save_phone(&self, phone: &str, key: Option<&str>, name: &str) {
        self.update(|settings| match (settings.phones.get_mut(phone), key) {
            (Some(saved), key) => {
                if let Some(key) = key.filter(|key| is_hex(key, 64)) {
                    if key != saved.key {
                        saved.relay = None;
                        // Addresses learned with the previous pairing are not
                        // evidence for this replacement key.
                        saved.addresses.clear();
                    }
                    saved.key = key.to_string();
                    // Only phones that can agree on new keys give out keys.
                    saved.fresh = true;
                }
                saved.name = clip(name, 60);
            }
            (None, Some(key)) if is_hex(key, 64) => {
                settings.phones.insert(phone.to_string(), SavedPhone::new(key, name));
            }
            _ => {}
        });
    }

    /// What proves this PC to a saved phone.
    pub fn pair(&self, phone: &str) -> Option<lumen_link::Saved> {
        let settings = self.settings.lock().unwrap();
        Self::saved_pair(&settings, settings.phones.get(phone)?)
    }

    /// The current saved proof, only while both link switches are enabled.
    pub fn active_pair(&self, phone: &str) -> Option<lumen_link::Saved> {
        let settings = self.settings.lock().unwrap();
        let saved = settings.phones.get(phone).filter(|saved| settings.link && saved.link)?;
        Self::saved_pair(&settings, saved)
    }

    fn saved_pair(settings: &Settings, saved: &SavedPhone) -> Option<lumen_link::Saved> {
        Some(lumen_link::Saved { pc: settings.pc_id.clone(), key: lumen_link::link_key(&saved.key)?, fresh: saved.fresh })
    }

    /// The phone proved it has `key` and agreed on new keys: see `SavedPhone::fresh`.
    pub fn is_fresh(&self, phone: &str, key: [u8; 32]) {
        let known = self.settings.lock().unwrap().phones.get(phone).is_none_or(|saved| saved.fresh);
        if !known {
            self.update(|settings| {
                if let Some(saved) = settings.phones.get_mut(phone).filter(|saved| lumen_link::link_key(&saved.key) == Some(key)) {
                    saved.fresh = true;
                }
            });
        }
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

    /// A discovery hint, not an authenticated connection. The link still proves the saved key.
    pub fn remember_address(&self, phone: &str, address: &str) {
        if address.is_empty() { return; }
        let changed = {
            let mut settings = self.settings.lock().unwrap();
            let Some(saved) = settings.phones.get_mut(phone) else { return };
            Self::remember(saved, address)
        };
        if changed { self.save(); }
    }

    /// Records a newly authenticated LAN address and fresh handshake only if
    /// this exact key is still saved and Link remains enabled. Check and write
    /// under one settings lock, not a check followed by an ID-only update.
    pub fn remember_authenticated_address(&self, phone: &str, key: [u8; 32], address: &str, fresh: bool) -> bool {
        if address.is_empty() { return false; }
        let changed = {
            let mut settings = self.settings.lock().unwrap();
            if !settings.link { return false; }
            let Some(saved) = settings.phones.get_mut(phone).filter(|saved| saved.link && lumen_link::link_key(&saved.key) == Some(key))
                else { return false };
            let upgraded = fresh && !saved.fresh;
            saved.fresh |= fresh;
            Self::remember(saved, address) || upgraded
        };
        if changed { self.save(); }
        true
    }

    fn remember(saved: &mut SavedPhone, address: &str) -> bool {
        if saved.addresses.first().map(String::as_str) == Some(address) { return false; }
        saved.addresses.retain(|item| item != address);
        saved.addresses.insert(0, address.to_string());
        saved.addresses.truncate(MAX_PHONE_ADDRESSES);
        true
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
    Some([MAGIC, &protect(&json, true).ok()?].concat())
}

/// Linux has nothing like DPAPI that is there on every desktop: `write_private` keeps the file to this person.
#[cfg(not(windows))]
fn encode(json: Vec<u8>) -> Option<Vec<u8>> {
    Some(json)
}

/// Why the settings that are there can't be read.
#[derive(Debug, PartialEq, Eq)]
enum Unread {
    /// The file is damaged, or the key it was sealed with is gone. No later try can read it.
    Lost,
    /// Windows doesn't give them out right now.
    #[cfg_attr(not(windows), allow(dead_code))]
    NotNow,
}

fn decode(bytes: &[u8]) -> Result<Settings, Unread> {
    let parse = |json: &[u8]| serde_json::from_slice(json).map_err(|_| Unread::Lost);
    #[cfg(windows)]
    if let Some(ciphertext) = bytes.strip_prefix(MAGIC) {
        return parse(&protect(ciphertext, false).map_err(|error| if is_final(&error) { Unread::Lost } else { Unread::NotNow })?);
    }
    parse(bytes)
}

/// Whether DPAPI says that it can never open the data: it is damaged, or the key for it is gone, as after someone else
/// reset this person's Windows password.
#[cfg(windows)]
fn is_final(error: &windows::core::Error) -> bool {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER, NTE_BAD_KEY_STATE};
    let codes = [ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER, ERROR_FILE_NOT_FOUND].map(|code| code.to_hresult());
    codes.contains(&error.code()) || error.code() == NTE_BAD_KEY_STATE
}

#[cfg(windows)]
fn protect(bytes: &[u8], encrypt: bool) -> windows::core::Result<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, E_INVALIDARG, HLOCAL};
    use windows::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB { cbData: bytes.len().try_into().map_err(|_| E_INVALIDARG)?, pbData: bytes.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI borrows the input only during the call. Copy its output before LocalFree.
    unsafe {
        if encrypt {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)?;
        }
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(data)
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
    // Not `NotNow`, or Lumen would wait forever for a file that never gets better.
    assert_eq!(decode(&sealed).err(), Some(Unread::Lost));
    assert_eq!(decode(&sealed[..MAGIC.len() + 9]).err(), Some(Unread::Lost));
    assert_eq!(decode(MAGIC).err(), Some(Unread::Lost));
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

static DATA_DIR_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Parses `--data-dir <PATH>` or `--data-dir=<PATH>` from CLI arguments so COM-activated launches keep the same data dir.
pub fn init_data_dir_from_args() {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let candidate = if arg == "--data-dir" {
            args.next()
        } else {
            arg.to_str()
                .and_then(|s| s.strip_prefix("--data-dir="))
                .map(|s| std::ffi::OsString::from(s.trim_matches('"')))
        };
        if let Some(dir) = candidate.filter(|d| !d.is_empty()) {
            let _ = DATA_DIR_OVERRIDE.set(PathBuf::from(dir));
            break;
        }
    }
}

/// Explicitly configured data dir override from `--data-dir` or `LUMEN_DATA_DIR`, if any.
pub fn configured_data_dir() -> Option<PathBuf> {
    DATA_DIR_OVERRIDE
        .get()
        .cloned()
        .or_else(|| std::env::var_os("LUMEN_DATA_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from))
}

/// Lumen's folder in the user's local application data; the same one the Tauri builds used. LUMEN_DATA_DIR
/// points a test copy somewhere else.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = configured_data_dir() {
        return Some(dir);
    }
    #[cfg(windows)]
    let shared = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let shared = crate::system::xdg("XDG_DATA_HOME", ".local/share");
    shared.map(|dir| dir.join("dev.lumen.desktop"))
}

/// The app's own folder inside one of the user's. Versions that were called Lumen made one with that name, which stays
/// in use while it is there, so that what came before and what comes next are in one place.
pub fn own_folder(parent: PathBuf) -> PathBuf {
    let earlier = parent.join("Lumen");
    if earlier.is_dir() { earlier } else { parent.join("PhoneDeskSync") }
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
    fn keeps_using_the_folder_of_an_earlier_version() {
        let parent = std::env::temp_dir().join(format!("own-folder-{}", random_hex(8)));
        std::fs::create_dir_all(&parent).unwrap();
        assert_eq!(own_folder(parent.clone()), parent.join("PhoneDeskSync"));
        // A file with the name is not a folder to put anything in.
        std::fs::write(parent.join("Lumen"), "").unwrap();
        assert_eq!(own_folder(parent.clone()), parent.join("PhoneDeskSync"));
        std::fs::remove_file(parent.join("Lumen")).unwrap();
        std::fs::create_dir(parent.join("Lumen")).unwrap();
        assert_eq!(own_folder(parent.clone()), parent.join("Lumen"));
        std::fs::remove_dir_all(parent).unwrap();
    }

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
    fn authenticated_address_requires_the_current_enabled_pair() {
        let store = Store::open_memory_for_test();
        let old = "ab".repeat(32);
        let new = "bc".repeat(32);
        let old_key = lumen_link::link_key(&old).unwrap();
        let new_key = lumen_link::link_key(&new).unwrap();
        let address = "127.0.0.1:8081";
        store.save_phone("phone", Some(&old), "Phone");
        assert!(store.remember_authenticated_address("phone", old_key, address, true));
        store.save_phone("phone", Some(&new), "Repaired");
        store.update(|settings| settings.phones.get_mut("phone").unwrap().fresh = false);
        assert!(!store.remember_authenticated_address("phone", old_key, address, true));
        assert!(store.get().phones["phone"].addresses.is_empty());
        assert!(!store.get().phones["phone"].fresh);
        store.update(|settings| settings.link = false);
        assert!(!store.remember_authenticated_address("phone", new_key, address, true));
        store.update(|settings| {
            settings.link = true;
            settings.phones.get_mut("phone").unwrap().link = false;
        });
        assert!(!store.remember_authenticated_address("phone", new_key, address, true));
        store.update(|settings| settings.phones.get_mut("phone").unwrap().link = true);
        assert!(store.remember_authenticated_address("phone", new_key, address, true));
        assert!(store.remember_authenticated_address("phone", new_key, address, true));
        assert_eq!(store.get().phones["phone"].addresses, [address]);
        assert!(store.get().phones["phone"].fresh);
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_not_in_the_way() {
        let dir = std::env::temp_dir().join(format!("lumen-store-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "half a").unwrap();
        let store = Store::open_at(Some(path.clone()));
        store.save_phone("phone", Some(&"ab".repeat(32)), "Ana's phone");
        let again = Store::open_at(Some(path));
        let kept = std::fs::read(dir.join("settings.damaged"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(again.get().phones["phone"].name, "Ana's phone", "what is saved from now on is kept");
        assert_eq!(again.get().pc_id, store.get().pc_id);
        assert_eq!(kept.unwrap(), b"half a");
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
