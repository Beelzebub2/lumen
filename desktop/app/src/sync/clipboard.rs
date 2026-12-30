//! Reading and writing the Windows clipboard: text and pictures.
//!
//! Password managers mark what they copy so clipboard tools leave it alone; Lumen honours those marks when asked
//! to, and marks sensitive copies from a phone the same way. Nothing from a phone is offered to the cloud
//! clipboard.

use std::sync::OnceLock;
use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};

use super::picture::Copied;

/// The window that owns what Lumen puts on the clipboard.
#[derive(Clone, Copy)]
pub struct Owner(pub HWND);

// Windows takes the window's name from any thread.
unsafe impl Send for Owner {}

/// The most text sent in one go; longer copies are not shared.
pub const MAX_TEXT: usize = 256 * 1024;
/// The largest copied picture looked at, unpacked: 8K in 32 bits.
const MAX_BITMAP: usize = 136 * 1024 * 1024;

/// What was copied.
pub enum Content {
    Text(String),
    Picture(Copied),
}

/// The clipboard, opened for as long as this lives. Another program may hold it for a moment, so opening tries
/// a few times.
struct Open;

impl Open {
    fn new(owner: Option<HWND>) -> Option<Open> {
        const WAITS_MS: [u64; 10] = [10, 15, 20, 30, 40, 50, 60, 60, 60, 60];
        for wait in WAITS_MS {
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(wait));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn cached_format(slot: &OnceLock<u32>, name: windows::core::PCWSTR) -> u32 {
    *slot.get_or_init(|| unsafe { RegisterClipboardFormatW(name) })
}

fn png_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("PNG"))
}

fn image_png_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("image/png"))
}

fn jfif_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("JFIF"))
}

fn image_jpeg_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("image/jpeg"))
}

fn exclude_monitor_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("ExcludeClipboardContentFromMonitorProcessing"))
}

fn viewer_ignore_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("Clipboard Viewer Ignore"))
}

fn include_history_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("CanIncludeInClipboardHistory"))
}

fn upload_cloud_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("CanUploadToCloudClipboard"))
}

fn local_sign_in_format() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    cached_format(&ID, w!("PhoneDeskSync.LocalSignIn.v1"))
}

/// Windows' monotonic clipboard sequence counter, usable without opening the clipboard.
pub fn sequence_number() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn available(format: u32) -> bool {
    format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// The DWORD stored under `format`, when there is one.
fn dword(format: u32) -> Option<u32> {
    if !available(format) {
        return None;
    }
    unsafe {
        let handle = GetClipboardData(format).ok()?;
        let memory = HGLOBAL(handle.0);
        if GlobalSize(memory) < 4 {
            return None;
        }
        let pointer = GlobalLock(memory) as *const u32;
        if pointer.is_null() {
            return None;
        }
        let value = pointer.read_unaligned();
        let _ = GlobalUnlock(memory);
        Some(value)
    }
}

/// Whether a password manager or another app asked clipboard tools to leave the current content alone.
fn marked_secret() -> bool {
    available(exclude_monitor_format())
        || available(viewer_ignore_format())
        || dword(include_history_format()) == Some(0)
}

/// Whether `window` put the current content there: Lumen itself, writing what a phone sent.
pub fn owned_by(window: Owner) -> bool {
    unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == window.0)
}

/// Result of reading the clipboard, distinguishing secret entries (never retry) from empty/delayed ones.
pub enum ReadResult {
    Content(Content),
    Secret,
    Empty,
}

/// What the clipboard holds, unless it is nothing Lumen shares, it is too large, or `skip_secret` is set and it is
/// marked secret. What a program offers as text and as a picture, such as cells of a table, counts as text.
pub fn read_checked(skip_secret: bool, pictures: bool) -> ReadResult {
    let Some(_open) = Open::new(None) else { return ReadResult::Empty };
    if available(local_sign_in_format()) || (skip_secret && marked_secret()) {
        return ReadResult::Secret;
    }
    if available(CF_UNICODETEXT.0 as u32) {
        if let Some(text) = text() {
            if local_sign_in_format() == 0 && lumen_link::remote::valid_google_code(&text) {
                return ReadResult::Secret;
            }
            return ReadResult::Content(Content::Text(text));
        }
    }
    if !pictures {
        return ReadResult::Empty;
    }
    // Prefer PNG to keep transparency, then direct JPEG, then raw DIB.
    let copied = bytes(png_format())
        .or_else(|| bytes(image_png_format()))
        .map(Copied::Png)
        .or_else(|| bytes(jfif_format()).or_else(|| bytes(image_jpeg_format())).map(Copied::Jpeg))
        .or_else(|| bytes(CF_DIB.0 as u32).map(Copied::Dib));
    copied.map_or(ReadResult::Empty, |c| ReadResult::Content(Content::Picture(c)))
}

#[cfg(test)]
pub fn read(skip_secret: bool, pictures: bool) -> Option<Content> {
    match read_checked(skip_secret, pictures) {
        ReadResult::Content(content) => Some(content),
        ReadResult::Secret | ReadResult::Empty => None,
    }
}

/// The bytes stored under `format`, when there are any.
fn bytes(format: u32) -> Option<Vec<u8>> {
    if !available(format) {
        return None;
    }
    unsafe {
        let handle = GetClipboardData(format).ok()?;
        let memory = HGLOBAL(handle.0);
        let size = GlobalSize(memory);
        if size == 0 || size > MAX_BITMAP {
            return None;
        }
        let pointer = GlobalLock(memory) as *const u8;
        if pointer.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(pointer, size).to_vec();
        let _ = GlobalUnlock(memory);
        Some(bytes)
    }
}

fn text() -> Option<String> {
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
        let memory = HGLOBAL(handle.0);
        let size = GlobalSize(memory) / 2;
        let pointer = GlobalLock(memory) as *const u16;
        if pointer.is_null() {
            return None;
        }
        let units = std::slice::from_raw_parts(pointer, size);
        let length = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..length]);
        let _ = GlobalUnlock(memory);
        (!text.is_empty() && text.len() <= MAX_TEXT).then_some(text)
    }
}

/// Copies `bytes` into memory the clipboard can own.
fn global(bytes: &[u8]) -> Option<HANDLE> {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).ok()?;
        let pointer = GlobalLock(memory) as *mut u8;
        if pointer.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
        let _ = GlobalUnlock(memory);
        Some(HANDLE(memory.0))
    }
}

/// Puts `text` on the clipboard, owned by `window`. Returns the new clipboard sequence number on success.
pub fn write_text(window: Owner, text: &str, sensitive: bool) -> Option<u32> {
    let units = text.encode_utf16().chain([0]);
    let bytes: Vec<u8> = units.flat_map(|unit| unit.to_le_bytes()).collect();
    write(window, &[(CF_UNICODETEXT.0 as u32, &bytes)], sensitive)
}

/// Writes the private code only once all required Windows privacy formats were set.
fn private_formats(markers: [u32; 4], bytes: &[u8], mut set: impl FnMut(u32, &[u8]) -> bool) -> bool {
    if markers.contains(&0) { return false; }
    let zero = 0u32.to_le_bytes();
    if !markers.into_iter().all(|format| set(format, &zero)) { return false; }
    set(CF_UNICODETEXT.0 as u32, bytes)
}

/// Never falls back to the ordinary clipboard writer if a required marker fails.
pub fn write_private_text(window: Owner, text: &str) -> Option<u32> {
    if !lumen_link::remote::valid_google_code(text) { return None; }
    let markers = [exclude_monitor_format(), include_history_format(), upload_cloud_format(), local_sign_in_format()];
    if markers.contains(&0) { return None; }
    {
        let _open = Open::new(Some(window.0))?;
        unsafe { EmptyClipboard() }.ok()?;
        let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(|unit| unit.to_le_bytes()).collect();
        if !private_formats(markers, &bytes, |format, data| {
            global(data).is_some_and(|memory| unsafe { SetClipboardData(format, Some(memory)) }.is_ok())
        }) { return None; }
    }
    Some(sequence_number())
}

/// Puts a picture on the clipboard, owned by `window`: as the bitmap every program can paste, and as the PNG when
/// it came as one, for programs that show what is see-through. Returns the new clipboard sequence number on success.
pub fn write_picture(window: Owner, file: &[u8], dib: &[u8], sensitive: bool) -> Option<u32> {
    let mut formats = vec![(CF_DIB.0 as u32, dib)];
    if file.starts_with(b"\x89PNG") {
        formats.insert(0, (png_format(), file));
    }
    write(window, &formats, sensitive)
}

/// Replaces what the clipboard holds. A sensitive copy is kept out of clipboard history and other clipboard tools;
/// nothing from a phone goes to the cloud clipboard.
fn write(window: Owner, formats: &[(u32, &[u8])], sensitive: bool) -> Option<u32> {
    {
        let Some(_open) = Open::new(Some(window.0)) else {
            log::warn!("Could not open clipboard for writing");
            return None;
        };
        unsafe {
            if let Err(error) = EmptyClipboard() {
                log::warn!("Could not empty clipboard: {error}");
                return None;
            }
            for (format, bytes) in formats {
                let Some(memory) = global(bytes) else {
                    log::warn!("Could not allocate clipboard buffer for format {format}");
                    return None;
                };
                if let Err(error) = SetClipboardData(*format, Some(memory)) {
                    log::warn!("Could not set clipboard data for format {format}: {error}");
                    return None;
                }
            }
            let zero = 0u32.to_le_bytes();
            if let Some(memory) = global(&zero) {
                let _ = SetClipboardData(upload_cloud_format(), Some(memory));
            }
            if sensitive {
                if let Some(memory) = global(&zero) {
                    let _ = SetClipboardData(include_history_format(), Some(memory));
                }
                if let Some(memory) = global(&[]) {
                    let _ = SetClipboardData(exclude_monitor_format(), Some(memory));
                }
            }
        }
    }
    Some(sequence_number())
}

#[cfg(test)]
mod tests {
    use windows::core::PCWSTR;
    use windows::Win32::System::StationsAndDesktops::{
        CreateDesktopW, CreateWindowStationW, SetProcessWindowStation, SetThreadDesktop, DESKTOP_CONTROL_FLAGS, HDESK,
    };
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};

    use super::*;

    const ALL_ACCESS: u32 = 0x000F_01FF;

    /// A window with a clipboard apart from the person's, since each window station has its own, and its desktop.
    fn window_apart() -> (Owner, HDESK) {
        unsafe {
            let station = CreateWindowStationW(PCWSTR::null(), 0, 0x000F_037F, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            let desktop = CreateDesktopW(w!("Lumen test"), None, None, DESKTOP_CONTROL_FLAGS(0), ALL_ACCESS, None).unwrap();
            SetThreadDesktop(desktop).unwrap();
            let (style, message_only) = (WINDOW_STYLE(0), Some(HWND_MESSAGE));
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, style, 0, 0, 0, 0, message_only, None, None, None);
            let window = window.unwrap();
            // Programs of one sign-in share such a station, and one may have left something there.
            let _open = Open::new(Some(window)).unwrap();
            EmptyClipboard().unwrap();
            (Owner(window), desktop)
        }
    }

    #[test]
    fn private_formats_fail_closed_before_text() {
        let markers = [101, 102, 103, 104];
        for failed in markers {
            let mut seen = Vec::new();
            assert!(!private_formats(markers, b"synthetic", |format, _| {
                seen.push(format);
                failed != format
            }));
            assert!(!seen.contains(&(CF_UNICODETEXT.0 as u32)));
        }
        let mut seen = Vec::new();
        assert!(!private_formats([0, 102, 103, 104], b"synthetic", |format, _| { seen.push(format); true }));
        assert!(seen.is_empty());
        assert!(private_formats(markers, b"synthetic", |format, _| { seen.push(format); true }));
        assert_eq!(seen, [101, 102, 103, 104, CF_UNICODETEXT.0 as u32]);
    }

    // cargo test -p lumen-desktop -- --ignored copies_go_on_the_clipboard_and_come_off_it
    #[test]
    #[ignore = "moves the whole process to another window station, so run it by itself"]
    fn copies_go_on_the_clipboard_and_come_off_it() {
        let (window, desktop) = window_apart();
        assert!(read(false, true).is_none(), "a new clipboard is empty");

        assert!(write_text(window, "Olá \u{1F44B}\nsecond line", false).is_some());
        assert!(owned_by(window));
        assert!(matches!(read(true, true), Some(Content::Text(text)) if text == "Olá \u{1F44B}\nsecond line"));

        assert!(write_text(window, "a password", true).is_some());
        assert!(read(true, true).is_none(), "marked secret");
        assert!(matches!(read(false, true), Some(Content::Text(_))));

        let code = "ab".repeat(32);
        assert!(write_private_text(window, &code).is_some());
        assert!(owned_by(window));
        assert!(matches!(read_checked(false, true), ReadResult::Secret));
        assert!(write_text(window, "non-secret copy", false).is_some());
        assert!(matches!(read(false, true), Some(Content::Text(text)) if text == "non-secret copy"));

        // A red and a green pixel.
        let mut bitmap: Vec<u8> = [40, 2, 1, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].iter().flat_map(|value: &u32| value.to_le_bytes()).collect();
        bitmap.extend([0, 0, 255, 255, 0, 255, 0, 255]);
        let file = super::super::picture::to_send(Copied::Dib(bitmap)).unwrap();
        let dib = super::super::picture::to_paste(&file).unwrap();
        // Pictures are written from a thread other than the window's.
        std::thread::scope(|scope| {
            let desktop = desktop.0 as isize;
            let (file, dib) = (&file, &dib);
            let written = scope.spawn(move || {
                unsafe { SetThreadDesktop(HDESK(desktop as *mut _)) }.unwrap();
                write_picture(window, file, dib, false).is_some()
            });
            assert!(written.join().unwrap());
        });
        assert!(owned_by(window));
        assert!(read(true, false).is_none(), "no phone takes pictures");
        assert!(matches!(read(true, true), Some(Content::Picture(Copied::Png(back))) if back[..file.len()] == file[..]));
        // What Paint and others paste.
        let _open = Open::new(None).unwrap();
        assert_eq!(bytes(CF_DIB.0 as u32).unwrap()[..dib.len()], dib[..]);
    }
}
