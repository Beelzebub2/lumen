//! Windows component names and the untrusted name returned after a phone upload.

fn invalid_char(ch: char) -> bool {
    ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

fn reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|number| matches!(number, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

/// Converts a single Android entry name into a valid Windows file/folder name.
#[allow(dead_code)]
pub fn safe_windows_name(name: &str) -> String {
    let mut safe: String = name.chars().map(|ch| if invalid_char(ch) { '_' } else { ch }).collect();
    safe = safe.trim_start_matches(' ').trim_end_matches(['.', ' ']).to_string();
    if safe.is_empty() {
        return "file".into();
    }
    if safe.len() > 200 {
        let (base, ext) = split_ext(&safe);
        let ext = if ext.len() < 200 { ext } else { "" };
        let mut end = (200 - ext.len()).min(base.len());
        while !base.is_char_boundary(end) {
            end -= 1;
        }
        safe = format!("{}{ext}", &base[..end]).trim_end_matches(['.', ' ']).to_string();
    }
    if safe.is_empty() {
        return "file".into();
    }
    // The string is UTF-8: never index a stem by raw byte offsets.
    if reserved_name(&safe) {
        safe.insert(0, '_');
    }
    safe
}

pub(super) fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    }
}

/// Acknowledgements are not display names to sanitize: an altered name could identify the wrong
/// Android file. Accept only one unambiguous Windows component, even when tested on Linux.
#[cfg(any(windows, test))]
pub(super) fn valid_upload_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(' ')
        && !name.ends_with(['.', ' '])
        && name.encode_utf16().count() <= 255
        && !name.chars().any(invalid_char)
        && !reserved_name(name)
}

#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};

/// Resolve the same local filename or rename without replacing any destination. On refusal,
/// no placeholder conversion or deletion should follow.
#[cfg(any(windows, test))]
pub(super) fn uploaded_path(source: &Path, saved_name: &str, rename: impl FnOnce(&Path, &Path) -> bool) -> Option<PathBuf> {
    if !valid_upload_name(saved_name) {
        return None;
    }
    let destination = source.parent()?.join(saved_name);
    if source == destination {
        return Some(destination);
    }
    rename(source, &destination).then_some(destination)
}

/// A filesystem-level no-replace operation, not a check followed by std::fs::rename (which can overwrite).
#[cfg(windows)]
pub(super) fn rename_no_replace(source: &Path, destination: &Path) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};

    // No MOVEFILE_REPLACE_EXISTING and no cross-volume copy.
    unsafe { MoveFileExW(&HSTRING::from(source.as_os_str()), &HSTRING::from(destination.as_os_str()), MOVE_FILE_FLAGS(0)) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn sanitizes_multibyte_names_without_panicking() {
        for name in ["😀", "a€", "éé", "éé.txt", "文a", "COM", "LPT", "COMx", "COMé"] {
            assert_eq!(safe_windows_name(name), name);
        }
        assert_eq!(safe_windows_name("com1.txt"), "_com1.txt");
        assert_eq!(safe_windows_name("LPT².bin"), "_LPT².bin");
        assert_eq!(safe_windows_name("CON .txt"), "_CON .txt");
        let long = format!("😀.{}", "é".repeat(150));
        let short = safe_windows_name(&long);
        assert!(short.len() <= 201 && valid_upload_name(&short));
    }

    #[test]
    fn accepts_only_unambiguous_single_components() {
        for name in ["notes.txt", "Photo (2).jpg", "résumé.pdf", "😀.txt", "COM10", ".gitignore", "a b.txt"] {
            assert!(valid_upload_name(name), "{name:?}");
        }
        for name in [
            "", ".", "..", "a/b", r"a\b", r"C:\notes.txt", "D:notes.txt", r"\notes.txt",
            r"\\server\share", "file.txt:stream", "a\0b", "a\nb", "bad*", "file.", "file ",
            " file", "CON", "con .txt", "AUX.txt", "prn", "nul.pdf", "COM9", "LPT1.foo",
            "COM¹", "lpt³.log", "CONIN$", "CONOUT$", "CLOCK$",
        ] {
            assert!(!valid_upload_name(name), "{name:?}");
        }
        assert!(valid_upload_name(&"x".repeat(255)));
        assert!(!valid_upload_name(&"x".repeat(256)));
        assert!(!valid_upload_name(&"😀".repeat(128)));
    }

    #[test]
    fn a_bad_ack_never_requests_a_move_and_a_collision_never_finalizes() {
        let original = Path::new("phone").join("local.txt");
        let called = Cell::new(false);
        for name in ["../other", "CON.txt", "file:stream", "local.txt."] {
            assert!(uploaded_path(&original, name, |_, _| { called.set(true); true }).is_none());
        }
        assert!(!called.get());
        assert_eq!(uploaded_path(&original, "local.txt", |_, _| panic!("unnecessary rename")), Some(original.clone()));
        let target = original.parent().unwrap().join("local (2).txt");
        assert!(uploaded_path(&original, "local (2).txt", |from, to| {
            assert_eq!(from, original);
            assert_eq!(to, target);
            false
        }).is_none());
        assert_eq!(uploaded_path(&original, "local (2).txt", |_, _| true), Some(target));
    }

    #[cfg(windows)]
    #[test]
    fn native_windows_rename_preserves_existing_files_and_folders() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!("pds-upload-name-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let source = directory.join("local.txt");
        let existing = directory.join("Existing.txt");
        std::fs::write(&source, b"local copy").unwrap();
        std::fs::write(&existing, b"other copy").unwrap();
        std::fs::create_dir(directory.join("folder")).unwrap();
        for name in ["Existing.txt", "existing.TXT", "folder"] {
            assert!(uploaded_path(&source, name, rename_no_replace).is_none());
            assert_eq!(std::fs::read(&source).unwrap(), b"local copy");
            assert_eq!(std::fs::read(&existing).unwrap(), b"other copy");
            assert!(directory.join("folder").is_dir());
        }
        let final_path = uploaded_path(&source, "local (2).txt", rename_no_replace).unwrap();
        assert_eq!(std::fs::read(final_path).unwrap(), b"local copy");
        assert!(!source.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
