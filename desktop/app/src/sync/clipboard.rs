//! Reading and writing the Windows clipboard's text.
//!
//! Password managers mark what they copy so clipboard tools leave it alone; Lumen honours those marks when asked
//! to, and marks sensitive text from a phone the same way. Text from a phone is never offered to the cloud
//! clipboard.

use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;

/// The window that owns what Lumen puts on the clipboard.
pub type Owner = HWND;

/// The most text sent in one go; longer copies are not shared.
pub const MAX_TEXT: usize = 256 * 1024;

/// The clipboard, opened for as long as this lives. Another program may hold it for a moment, so opening tries
/// a few times.
struct Open;

impl Open {
    fn new(owner: Option<HWND>) -> Option<Open> {
        for attempt in 0..5 {
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(Duration::from_millis(10 * (attempt + 1)));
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

fn format(name: windows::core::PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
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
    available(format(w!("ExcludeClipboardContentFromMonitorProcessing")))
        || available(format(w!("Clipboard Viewer Ignore")))
        || dword(format(w!("CanIncludeInClipboardHistory"))) == Some(0)
}

/// Whether `window` put the current content there: Lumen itself, writing what a phone sent.
pub fn owned_by(window: HWND) -> bool {
    unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == window)
}

/// The clipboard's text, unless there is none, it is too long, or `skip_secret` is set and it is marked secret.
pub fn read_text(skip_secret: bool) -> Option<String> {
    let _open = Open::new(None)?;
    if skip_secret && marked_secret() {
        return None;
    }
    if !available(CF_UNICODETEXT.0 as u32) {
        return None;
    }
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

/// Puts `text` on the clipboard, owned by `window`. Sensitive text is kept out of clipboard history and other
/// clipboard tools; no text from a phone goes to the cloud clipboard.
pub fn write_text(window: HWND, text: &str, sensitive: bool) -> bool {
    let Some(_open) = Open::new(Some(window)) else { return false };
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    unsafe {
        if EmptyClipboard().is_err() {
            return false;
        }
        let Some(memory) = global(&bytes) else { return false };
        if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(memory)).is_err() {
            return false;
        }
        let zero = 0u32.to_le_bytes();
        if let Some(memory) = global(&zero) {
            let _ = SetClipboardData(format(w!("CanUploadToCloudClipboard")), Some(memory));
        }
        if sensitive {
            if let Some(memory) = global(&zero) {
                let _ = SetClipboardData(format(w!("CanIncludeInClipboardHistory")), Some(memory));
            }
            if let Some(memory) = global(&[]) {
                let _ = SetClipboardData(format(w!("ExcludeClipboardContentFromMonitorProcessing")), Some(memory));
            }
        }
    }
    true
}
