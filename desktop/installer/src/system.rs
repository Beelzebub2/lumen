//! The Windows calls the setup needs: known folders, shortcuts, the WebView2 check, one setup at a time, and message boxes.
use std::io;
use std::path::{Path, PathBuf};

use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellExecuteW,
    ShellLink, KF_FLAG_DEFAULT,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, MessageBoxW, SetForegroundWindow, ShowWindow, IDYES, MB_ICONERROR, MB_ICONINFORMATION,
    MB_OK, MB_YESNO, SW_RESTORE, SW_SHOWNORMAL,
};

pub enum Folder {
    /// The Start menu's Programs folder of the current user.
    Programs,
    Desktop,
    LocalAppData,
}

pub fn folder(which: Folder) -> io::Result<PathBuf> {
    let id = match which {
        Folder::Programs => &FOLDERID_Programs,
        Folder::Desktop => &FOLDERID_Desktop,
        Folder::LocalAppData => &FOLDERID_LocalAppData,
    };
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let path = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        path.map(PathBuf::from).map_err(io::Error::other)
    }
}

/// Keeps COM open on this thread while shortcuts are read or written.
struct Com;

impl Com {
    fn open() -> io::Result<Com> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Com)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Writes a shortcut at `at` that starts `target` in its own folder.
pub fn create_shortcut(at: &Path, target: &Path, description: &str) -> io::Result<()> {
    let _com = Com::open()?;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target))?;
        if let Some(folder) = target.parent() {
            link.SetWorkingDirectory(&HSTRING::from(folder))?;
        }
        link.SetDescription(&HSTRING::from(description))?;
        link.SetIconLocation(&HSTRING::from(target), 0)?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)?;
    }
    Ok(())
}

/// The program a shortcut starts, or `None` when there is no readable shortcut at `at`.
pub fn shortcut_target(at: &Path) -> Option<PathBuf> {
    if !at.is_file() {
        return None;
    }
    let _com = Com::open().ok()?;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(at), STGM_READ).ok()?;
        let mut buffer = [0u16; 1024];
        link.GetPath(&mut buffer, std::ptr::null_mut(), 0).ok()?;
        let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
        (length > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..length])))
    }
}

/// Whether the Microsoft Edge WebView2 Runtime, which Lumen and this setup draw their windows with, is installed.
pub fn webview2_installed() -> bool {
    unsafe {
        let mut version = PWSTR::null();
        let found = GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version).is_ok();
        let named = !version.is_null();
        if named {
            CoTaskMemFree(Some(version.0 as *const _));
        }
        found && named
    }
}

/// Whether another Lumen Setup or uninstaller is open. The first one to ask holds the name until it exits.
pub fn another_setup_is_open() -> bool {
    unsafe {
        match CreateMutexW(None, false, w!("Local\\LumenSetup")) {
            // The handle stays open on purpose; Windows closes it when this process exits.
            Ok(_held) => GetLastError() == ERROR_ALREADY_EXISTS,
            Err(_) => false,
        }
    }
}

/// Brings the open setup's window to the front. Returns false if no such window was found.
pub fn show_other_setup() -> bool {
    for title in [w!("Lumen Setup"), w!("Uninstall Lumen")] {
        unsafe {
            if let Ok(window) = FindWindowW(None, title) {
                if IsIconic(window).as_bool() {
                    let _ = ShowWindow(window, SW_RESTORE);
                }
                let _ = SetForegroundWindow(window);
                return true;
            }
        }
    }
    false
}

/// Explains that WebView2 is missing and offers Microsoft's download page.
pub fn offer_webview2() {
    unsafe {
        let answer = MessageBoxW(
            None,
            w!("Lumen needs the Microsoft Edge WebView2 Runtime, and this PC doesn't have it yet.\n\nOpen Microsoft's download page now? Run this setup again once it's installed."),
            w!("Lumen Setup"),
            MB_YESNO | MB_ICONINFORMATION,
        );
        if answer == IDYES {
            ShellExecuteW(
                None,
                w!("open"),
                w!("https://developer.microsoft.com/microsoft-edge/webview2/"),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }
}

pub fn show_note(text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Lumen Setup"), MB_OK | MB_ICONINFORMATION);
    }
}

pub fn show_error(text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Lumen Setup"), MB_OK | MB_ICONERROR);
    }
}
