//! Brings over what Lumen 1.2 and earlier kept in WebView2's storage: the phones that saved this PC, this PC's
//! id, typed addresses and the two switches. Runs once; the old files are only read, never changed.
//!
//! WebView2 keeps a page's localStorage in a LevelDB database. Each entry's key is `_` + origin + `\0` + the
//! script's key, and both the script's key and the value start with a byte saying how the text is stored:
//! `\x01` for Latin-1, `\0` for UTF-16LE.

use std::collections::BTreeMap;
use std::path::Path;

use crate::store::{self, SavedPhone, Store};

pub fn import(store: &Store) {
    if store.get().imported {
        return;
    }
    let found = store::data_dir()
        .map(|dir| dir.join("EBWebView").join("Default").join("Local Storage").join("leveldb"))
        .filter(|dir| dir.is_dir())
        .and_then(|dir| match read(&dir) {
            Ok(entries) => Some(entries),
            Err(error) => {
                log::warn!("Could not read the earlier Lumen's storage: {error}");
                None
            }
        });
    store.update(|settings| {
        settings.imported = true;
        let Some(entries) = found else { return };
        let legacy = Legacy::from_entries(&entries);
        for (id, phone) in legacy.phones {
            settings.phones.entry(id).or_insert(phone);
        }
        if let Some(pc) = legacy.pc_id {
            settings.pc_id = pc;
        }
        if let Some(open) = legacy.open_saved {
            settings.open_saved = open;
        }
        if let Some(remember) = legacy.remember {
            settings.remember = remember;
        }
        for address in legacy.addresses {
            if !settings.addresses.contains(&address) && settings.addresses.len() < 8 {
                settings.addresses.push(address);
            }
        }
        log::info!("Brought over {} saved phones from the earlier Lumen", settings.phones.len());
    });
}

/// Every localStorage entry of the app's own pages, as (key, value).
fn read(dir: &Path) -> Result<Vec<(String, String)>, String> {
    // A copy, so a running older Lumen keeps its lock and the original stays untouched.
    let copy = std::env::temp_dir().join(format!("lumen-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(&copy).map_err(|error| error.to_string())?;
    for entry in std::fs::read_dir(dir).map_err(|error| error.to_string())?.flatten() {
        let name = entry.file_name();
        if name == "LOCK" || !entry.path().is_file() {
            continue;
        }
        std::fs::copy(entry.path(), copy.join(&name)).map_err(|error| error.to_string())?;
    }
    let result = (|| {
        let options = rusty_leveldb::Options { create_if_missing: false, ..Default::default() };
        let mut db = rusty_leveldb::DB::open(&copy, options).map_err(|error| error.to_string())?;
        let mut iterator = db.new_iter().map_err(|error| error.to_string())?;
        let mut entries = Vec::new();
        use rusty_leveldb::LdbIterator;
        while let Some((key, value)) = iterator.next() {
            if let Some(entry) = decode(&key, &value) {
                entries.push(entry);
            }
        }
        Ok(entries)
    })();
    let _ = std::fs::remove_dir_all(&copy);
    result
}

/// One entry of an app page's localStorage, or `None` for other origins and LevelDB's own records.
fn decode(key: &[u8], value: &[u8]) -> Option<(String, String)> {
    let rest = key.strip_prefix(b"_")?;
    let split = rest.iter().position(|byte| *byte == 0)?;
    let origin = std::str::from_utf8(&rest[..split]).ok()?;
    if !origin.contains("tauri") {
        return None;
    }
    Some((text(&rest[split + 1..])?, text(value)?))
}

fn text(bytes: &[u8]) -> Option<String> {
    let (&kind, body) = bytes.split_first()?;
    match kind {
        1 => Some(body.iter().map(|&byte| byte as char).collect()),
        0 if body.len() % 2 == 0 => {
            let units: Vec<u16> = body.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

#[derive(Default, Debug)]
struct Legacy {
    phones: BTreeMap<String, SavedPhone>,
    pc_id: Option<String>,
    open_saved: Option<bool>,
    remember: Option<bool>,
    addresses: Vec<String>,
}

impl Legacy {
    fn from_entries(entries: &[(String, String)]) -> Legacy {
        let mut legacy = Legacy::default();
        let mut names = BTreeMap::new();
        for (key, value) in entries {
            if let Some(id) = key.strip_prefix("lumen.key.") {
                if !id.is_empty() && id.len() <= 64 && store::is_hex(value, 64) {
                    legacy.phones.insert(id.to_string(), SavedPhone { key: value.clone(), ..SavedPhone::default() });
                }
            } else if let Some(id) = key.strip_prefix("lumen.name.") {
                names.insert(id.to_string(), value.chars().take(60).collect::<String>());
            } else if key == "lumen.pc" && store::is_pc_id(value) {
                legacy.pc_id = Some(value.clone());
            } else if key == "lumen.openSaved" {
                legacy.open_saved = Some(value != "0");
            } else if key == "lumen.remember" {
                legacy.remember = Some(value != "0");
            } else if key == "lumen.addresses" {
                if let Ok(list) = serde_json::from_str::<Vec<String>>(value) {
                    legacy.addresses = list.into_iter().filter(|address| address.len() <= 80).take(8).collect();
                }
            }
        }
        for (id, phone) in legacy.phones.iter_mut() {
            phone.name = names.remove(id).unwrap_or_else(|| "Saved phone".into());
        }
        legacy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latin1(text: &str) -> Vec<u8> {
        let mut bytes = vec![1];
        bytes.extend(text.bytes());
        bytes
    }

    #[test]
    fn decodes_app_entries_only() {
        let mut key = b"_http://tauri.localhost\0".to_vec();
        key.extend(latin1("lumen.pc"));
        assert_eq!(decode(&key, &latin1("abcdef0123456789")), Some(("lumen.pc".into(), "abcdef0123456789".into())));
        let mut other = b"_https://example.com\0".to_vec();
        other.extend(latin1("lumen.pc"));
        assert_eq!(decode(&other, &latin1("x")), None);
        assert_eq!(decode(b"VERSION", b"1"), None);
    }

    #[test]
    fn reads_utf16_values() {
        let mut value = vec![0];
        for unit in "Pixel 9 · Ana".encode_utf16() {
            value.extend(unit.to_le_bytes());
        }
        assert_eq!(text(&value).as_deref(), Some("Pixel 9 · Ana"));
    }

    #[test]
    fn collects_saved_phones_with_names() {
        let key = "a".repeat(64);
        let entries = vec![
            ("lumen.key.phone-1".to_string(), key.clone()),
            ("lumen.name.phone-1".to_string(), "Galaxy A7".to_string()),
            ("lumen.key.phone-2".to_string(), "not a key".to_string()),
            ("lumen.openSaved".to_string(), "0".to_string()),
            ("lumen.addresses".to_string(), r#"["192.168.1.20:8080"]"#.to_string()),
        ];
        let legacy = Legacy::from_entries(&entries);
        assert_eq!(legacy.phones.len(), 1);
        assert_eq!(legacy.phones["phone-1"].name, "Galaxy A7");
        assert_eq!(legacy.phones["phone-1"].key, key);
        assert_eq!(legacy.open_saved, Some(false));
        assert_eq!(legacy.addresses, vec!["192.168.1.20:8080".to_string()]);
    }
}
