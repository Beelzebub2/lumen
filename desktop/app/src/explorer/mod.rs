//! Optional File Explorer integration on Windows (Cloud Files API + per-user navigation pane entry).
//! Phones stay read + upload only, matching Lumen's storage policy: files stay on the phone until opened,
//! and copying a file into a phone folder sends it there.

#[cfg(any(windows, test))]
mod icon;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod status_ui;
#[cfg(windows)]
mod sync;
#[cfg(windows)]
mod thumb;
#[cfg(target_os = "linux")]
#[path = "../linux/explorer.rs"]
mod sync;

use lumen_link::data::Entry;
use lumen_link::message::Look;
use sha2::{Digest, Sha256};

#[cfg_attr(not(windows), allow(unused_imports))]
pub use sync::{available, is_packaged, Explorer};

/// Action triggered from Windows 11 File Explorer's native status flyout.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ExplorerAction {
    OpenFiles(String),
    OpenPhotos(String),
    OpenSettings(String),
    Ring(String),
    Refresh(String),
    Reconnect(String),
}

/// What Explorer needs to know about a saved phone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneSpec {
    pub id: String,
    pub name: String,
    /// Reachable on the local network (data channel available).
    pub online: bool,
    /// The phone allows browsing its storage (`features::STORAGE`).
    pub storage: bool,
    /// Phone model and look for rendering its sidebar icon.
    pub model: String,
    pub look: Option<Look>,
    /// Battery percentage reported by the phone (`0..=100`).
    pub battery: Option<u8>,
    /// External storage bytes used and total reported by the phone.
    pub storage_used: Option<u64>,
    pub storage_total: Option<u64>,
}

/// Sync root ID stored by `StorageProviderSyncRootManager` for a packaged Explorer entry.
#[allow(dead_code)]
pub fn sync_root_id(user_sid: &str, phone_id: &str) -> String {
    format!("PhoneDeskSync!{user_sid}!{phone_id}")
}

/// Legacy pre-rebrand sync root ID cleaned up on upgrade.
#[allow(dead_code)]
pub fn legacy_sync_root_id(user_sid: &str, phone_id: &str) -> String {
    format!("Lumen!{user_sid}!{phone_id}")
}

/// Extracts the phone ID from a PhoneDeskSync (or legacy Lumen) sync root ID.
#[allow(dead_code)]
pub fn parse_phone_id_from_sync_root_id(id: &str) -> Option<&str> {
    let rest = id.strip_prefix("PhoneDeskSync!").or_else(|| id.strip_prefix("Lumen!"))?;
    let (_, phone_id) = rest.split_once('!')?;
    (!phone_id.is_empty()).then_some(phone_id)
}

/// Formats phone storage usage for the Windows 11 File Explorer quota bar.
#[allow(dead_code)]
pub fn format_quota_label(used: u64, total: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    let clamped = used.min(total);
    let pct = if total == 0 { 0.0 } else { (clamped as f64 / total as f64) * 100.0 };
    if total >= (GIB as u64) {
        format!("{:.1} GB used of {:.1} GB ({:.1}%)", clamped as f64 / GIB, total as f64 / GIB, pct)
    } else {
        format!("{:.0} MB used of {:.0} MB ({:.1}%)", clamped as f64 / MIB, total as f64 / MIB, pct)
    }
}

/// Deterministic CLSID/ProviderId bytes (RFC 4122 v5-style) and uppercase braced GUID string.
/// The returned `String` matches `windows::core::GUID::from_values` built from `bytes` bit-for-bit.
#[allow(dead_code)]
pub fn phone_clsid(phone_id: &str) -> ([u8; 16], String) {
    let mut hasher = Sha256::new();
    hasher.update(b"lumen-explorer-v1:");
    hasher.update(phone_id.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let d1 = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let d2 = u16::from_le_bytes([bytes[4], bytes[5]]);
    let d3 = u16::from_le_bytes([bytes[6], bytes[7]]);
    let guid = format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    );
    (bytes, guid)
}

/// Converts a single Android entry name into a valid Windows file/folder name.
#[allow(dead_code)]
pub fn safe_windows_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|ch| if ch < ' ' || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { ch })
        .collect();
    safe = safe.trim_end_matches(['.', ' ']).to_string();
    if safe.is_empty() || safe == "." || safe == ".." {
        return "file".into();
    }
    let stem = safe.split('.').next().unwrap_or(&safe);
    let reserved = ["CON", "PRN", "AUX", "NUL"].iter().any(|word| stem.eq_ignore_ascii_case(word))
        || (stem.len() == 4
            && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT"))
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        safe.insert(0, '_');
    }
    if safe.len() > 200 {
        let (base, ext) = split_ext(&safe);
        let keep = 200usize.saturating_sub(ext.len());
        let mut end = keep.min(base.len());
        while !base.is_char_boundary(end) {
            end -= 1;
        }
        safe = format!("{}{ext}", &base[..end]);
    }
    safe
}

/// Sanitizes entries and disambiguates Windows case-insensitive collisions in a single folder.
#[allow(dead_code)]
pub fn dedup_windows_names(entries: &[Entry]) -> Vec<(String, &Entry)> {
    let mut used = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let base = safe_windows_name(&entry.name);
        let mut candidate = base.clone();
        let mut index = 2u32;
        while !used.insert(candidate.to_lowercase()) {
            candidate = if entry.folder {
                format!("{base} ({index})")
            } else {
                let (stem, ext) = split_ext(&base);
                format!("{stem} ({index}){ext}")
            };
            index += 1;
        }
        out.push((candidate, entry));
    }
    out
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    }
}

/// Unix epoch milliseconds to Windows FILETIME (100 ns intervals since 1601-01-01).
#[allow(dead_code)]
pub fn unix_ms_to_filetime(ms: u64) -> i64 {
    if ms == 0 {
        0
    } else {
        (ms as i64).saturating_add(11_644_473_600_000).saturating_mul(10_000)
    }
}

/// Rounds a hydration offset down to a 4 KiB Cloud Files boundary.
#[allow(dead_code)]
pub fn align_down_4k(offset: u64) -> u64 {
    offset & !4095
}

/// Rounds a hydration end offset up to a 4 KiB boundary, clamped to `file_size`.
#[allow(dead_code)]
pub fn align_up_4k(end: u64, file_size: u64) -> u64 {
    end.saturating_add(4095).checked_div(4096).map_or(file_size, |pages| pages.saturating_mul(4096)).min(file_size)
}

#[allow(dead_code)]
pub fn join_android_path(dir: &str, name: &str) -> String {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Builds a `shell:::{clsid}\...` target URI pointing at a subfolder inside the phone's sidebar namespace.
#[allow(dead_code)]
pub fn sidebar_target(clsid: &str, subpath: &[String]) -> String {
    let mut target = format!("shell:::{clsid}");
    for segment in subpath {
        let trimmed = segment.trim();
        if !trimmed.is_empty() {
            target.push('\\');
            target.push_str(&safe_windows_name(trimmed));
        }
    }
    target
}

/// Windows/shell temporary files that should not be uploaded to the phone.
#[allow(dead_code)]
pub fn ignored_upload_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == "desktop.ini"
        || lower == "thumbs.db"
        || lower == ".ds_store"
        || lower.starts_with("~$")
        || lower.ends_with(".tmp")
        || lower.ends_with(".part")
        || lower.ends_with(".crdownload")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_clsid_is_stable_and_valid_v5_format() {
        let (b1, s1) = phone_clsid("phone-abc");
        let (b2, s2) = phone_clsid("phone-abc");
        let (_, s3) = phone_clsid("phone-xyz");
        assert_eq!((b1, &s1), (b2, &s2));
        assert_ne!(s1, s3);
        assert_eq!(s1.len(), 38);
        assert!(s1.starts_with('{') && s1.ends_with('}'));
        assert_eq!(b1[6] & 0xf0, 0x50);
        assert_eq!(b1[8] & 0xc0, 0x80);
    }

    #[test]
    fn sanitizes_and_deduplicates_windows_names() {
        assert_eq!(safe_windows_name("a:b?c*.txt "), "a_b_c_.txt");
        assert_eq!(safe_windows_name("CON.txt"), "_CON.txt");
        assert_eq!(safe_windows_name("com1"), "_com1");
        assert_eq!(safe_windows_name("..."), "file");

        let entry = |name: &str, folder: bool| Entry { name: name.into(), path: name.into(), folder, size: 0, modified: 0 };
        let list = vec![entry("Photo.jpg", false), entry("photo.jpg", false), entry("DCIM", true), entry("dcim", true)];
        let got: Vec<String> = dedup_windows_names(&list).into_iter().map(|(name, _)| name).collect();
        assert_eq!(got, ["Photo.jpg", "photo (2).jpg", "DCIM", "dcim (2)"]);
    }

    #[test]
    fn time_alignment_and_paths() {
        assert_eq!(unix_ms_to_filetime(0), 0);
        assert_eq!(unix_ms_to_filetime(1000), 116_444_736_010_000_000);
        assert_eq!(align_down_4k(0), 0);
        assert_eq!(align_down_4k(5000), 4096);
        assert_eq!(align_up_4k(1, 5000), 4096);
        assert_eq!(align_up_4k(5000, 5200), 5200);
        assert_eq!(join_android_path("", "notes.txt"), "notes.txt");
        assert_eq!(join_android_path("/storage/emulated/0/", "notes.txt"), "/storage/emulated/0/notes.txt");
        assert!(ignored_upload_name("Desktop.ini"));
        assert!(ignored_upload_name("~$doc.docx"));
        assert!(ignored_upload_name("file.crdownload"));
        assert!(!ignored_upload_name("photo.jpg"));
    }

    #[test]
    fn sidebar_target_appends_sanitized_subpath() {
        let clsid = "{611970E1-5BD1-FE58-85A0-410BFC7DE947}";
        assert_eq!(sidebar_target(clsid, &[]), format!("shell:::{clsid}"));
        let sub = vec!["Internal storage".into(), "".into(), "DCIM".into(), "a:b".into()];
        assert_eq!(sidebar_target(clsid, &sub), format!(r"shell:::{clsid}\Internal storage\DCIM\a_b"));
    }

    #[test]
    fn sync_root_id_and_quota_label_round_trip() {
        let id = sync_root_id("S-1-5-21-1001", "phone!abc");
        assert_eq!(id, "PhoneDeskSync!S-1-5-21-1001!phone!abc");
        assert_eq!(parse_phone_id_from_sync_root_id(&id), Some("phone!abc"));
        assert_eq!(parse_phone_id_from_sync_root_id("Lumen!S-1-5-21-1001!phone!abc"), Some("phone!abc"));
        assert_eq!(parse_phone_id_from_sync_root_id("Other!S-1!p"), None);
        assert_eq!(parse_phone_id_from_sync_root_id("PhoneDeskSync!S-1!"), None);
        assert_eq!(parse_phone_id_from_sync_root_id("Lumen!S-1!"), None);

        let gib = 1024u64 * 1024 * 1024;
        assert_eq!(format_quota_label(375 * gib, 512 * gib), "375.0 GB used of 512.0 GB (73.2%)");
        assert_eq!(format_quota_label(600 * gib, 512 * gib), "512.0 GB used of 512.0 GB (100.0%)");
        assert_eq!(format_quota_label(128 * 1024 * 1024, 512 * 1024 * 1024), "128 MB used of 512 MB (25.0%)");
    }
}
