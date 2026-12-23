//! Lumen's icon in the notification area, and the hidden window behind it. The same window hears when the
//! clipboard changes and when the PC is locked or unlocked.

use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, GetCursorPos, GetSystemMetrics,
    LoadImageW, PostMessageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenuEx, HICON, IMAGE_ICON,
    LR_DEFAULTCOLOR, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WINDOW_EX_STYLE, WM_APP, WM_CLIPBOARDUPDATE, WM_CONTEXTMENU, WM_NULL, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_OVERLAPPED,
};

/// The icon's callback message.
const CALLBACK: u32 = WM_APP + 1;
/// Sent by a Lumen that was started while this one runs.
pub const SHOW: u32 = WM_APP + 2;
/// With NOTIFYICON_VERSION_4, a click or Enter on the icon.
const NIN_SELECT: u32 = 0x400;
const NIN_KEYSELECT: u32 = 0x401;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

const OPEN: usize = 1;
const SETTINGS: usize = 2;
const QUIT: usize = 3;
/// Ring phone `n` of the menu's list is `RING + n`; play this PC's sound on it, `SPEAKER + n`.
const RING: usize = 100;
const SPEAKER: usize = 200;
/// The most phones the menu lists.
const LISTED: usize = 20;

#[derive(Debug)]
pub enum TrayEvent {
    Open,
    Settings,
    Ring(String),
    /// Play this PC's sound on that phone, or stop.
    Speaker(String, bool),
    Quit,
    /// The clipboard's content changed.
    Clipboard,
    /// The PC was locked (true) or unlocked (false).
    Locked(bool),
    /// The PC resumed from sleep or hibernation.
    Resumed,
}

/// A linked phone, and what the menu offers for it.
#[derive(Clone, Debug)]
pub struct TrayPhone {
    pub id: String,
    pub name: String,
    pub rings: bool,
    /// It can play this PC's sound.
    pub plays: bool,
    /// It plays this PC's sound now.
    pub speaker: bool,
}

/// Where the window procedure sends what happened.
static EVENTS: OnceLock<Box<dyn Fn(TrayEvent) + Send + Sync>> = OnceLock::new();
static PHONES: Mutex<Vec<TrayPhone>> = Mutex::new(Vec::new());
/// Sent to every top-level window when Explorer restarts; the icon must then be added again.
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

pub struct Tray {
    window: HWND,
    tip: String,
}

impl Tray {
    /// Creates the hidden window and the icon. Call once, on the window thread.
    pub fn new(events: impl Fn(TrayEvent) + Send + Sync + 'static) -> windows::core::Result<Tray> {
        let _ = EVENTS.set(Box::new(events));
        TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW { lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: w!("LumenTray"), ..Default::default() };
            RegisterClassW(&class);
            let title = HSTRING::from(crate::instance::name());
            let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("LumenTray"), &title, WS_OVERLAPPED, 0, 0, 0, 0, None, None, Some(instance), None)?;
            let tray = Tray { window, tip: "Lumen".into() };
            tray.add_icon();
            if let Err(error) = AddClipboardFormatListener(window) {
                log::warn!("Lumen will not see clipboard changes: {error}");
            }
            if let Err(error) = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) {
                log::warn!("Lumen will not see the PC being locked: {error}");
            }
            Ok(tray)
        }
    }

    pub fn window(&self) -> HWND {
        self.window
    }

    /// The linked phones the menu lists.
    pub fn set_phones(&self, phones: Vec<TrayPhone>) {
        *PHONES.lock().unwrap() = phones;
    }

    /// The text shown when the pointer rests on the icon.
    pub fn set_tip(&mut self, tip: &str) {
        if tip != self.tip {
            self.tip = tip.to_string();
            let data = self.data();
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
            }
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: CALLBACK,
            hIcon: icon(),
            ..Default::default()
        };
        for (slot, unit) in data.szTip.iter_mut().zip(self.tip.encode_utf16().take(127)) {
            *slot = unit;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        data
    }

    fn add_icon(&self) {
        let data = self.data();
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            } else {
                log::warn!("Could not add Lumen's icon to the notification area");
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let data = self.data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = RemoveClipboardFormatListener(self.window);
            let _ = WTSUnRegisterSessionNotification(self.window);
            let _ = DestroyWindow(self.window);
        }
    }
}

/// Lumen's icon at the small icon size, from the exe's resources.
fn icon() -> HICON {
    unsafe {
        let instance: Option<HINSTANCE> = GetModuleHandleW(None).ok().map(Into::into);
        let size = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        // Resource 1: the application icon build.rs embeds.
        match LoadImageW(instance, PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, size.0, size.1, LR_DEFAULTCOLOR) {
            Ok(handle) => HICON(handle.0),
            Err(_) => HICON::default(),
        }
    }
}

fn send(event: TrayEvent) {
    if let Some(events) = EVENTS.get() {
        events(event);
    }
}

fn menu(window: HWND) {
    let phones = PHONES.lock().unwrap().clone();
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Open Lumen"));
        let _ = AppendMenuW(menu, MF_STRING, SETTINGS, w!("Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        if phones.is_empty() {
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, w!("No phone is linked"));
        }
        for (index, phone) in phones.iter().enumerate().take(LISTED) {
            // An ampersand marks a menu shortcut; a real one is written twice.
            let name = phone.name.replace('&', "&&");
            if phone.plays || phone.speaker {
                let label = HSTRING::from(format!("Play this PC's sound on {name}"));
                let check = if phone.speaker { MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(menu, MF_STRING | check, SPEAKER + index, &label);
            }
            if phone.rings {
                let label = HSTRING::from(format!("Ring {name}"));
                let _ = AppendMenuW(menu, MF_STRING, RING + index, &label);
            }
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit Lumen"));
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        // Without this the menu stays open when the person clicks elsewhere.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0, point.x, point.y, window, None).0 as usize;
        let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match chosen {
            OPEN => send(TrayEvent::Open),
            SETTINGS => send(TrayEvent::Settings),
            QUIT => send(TrayEvent::Quit),
            speaker if speaker >= SPEAKER => {
                if let Some(phone) = phones.get(speaker - SPEAKER) {
                    send(TrayEvent::Speaker(phone.id.clone(), !phone.speaker));
                }
            }
            ring if ring >= RING => {
                if let Some(phone) = phones.get(ring - RING) {
                    send(TrayEvent::Ring(phone.id.clone()));
                }
            }
            _ => {}
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        CALLBACK => {
            match (lparam.0 & 0xffff) as u32 {
                NIN_SELECT | NIN_KEYSELECT => send(TrayEvent::Open),
                WM_CONTEXTMENU => menu(window),
                _ => {}
            }
            LRESULT(0)
        }
        SHOW => {
            send(TrayEvent::Open);
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            send(TrayEvent::Clipboard);
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            match wparam.0 {
                WTS_SESSION_LOCK => send(TrayEvent::Locked(true)),
                WTS_SESSION_UNLOCK => send(TrayEvent::Locked(false)),
                _ => {}
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if matches!(wparam.0, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) {
                send(TrayEvent::Resumed);
            }
            LRESULT(0)
        }
        message if Some(&message) == TASKBAR_CREATED.get() => {
            // Explorer restarted: the icon is gone and must be added again.
            let data = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: window,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
                uCallbackMessage: CALLBACK,
                hIcon: icon(),
                ..Default::default()
            };
            let mut data = data;
            for (slot, unit) in data.szTip.iter_mut().zip("Lumen".encode_utf16()) {
                *slot = unit;
            }
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}
