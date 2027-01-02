//! Lumen's icon in the notification area, and the hidden window behind it. The same window hears when the
//! clipboard changes and when the PC is locked or unlocked. The icon's menu is Lumen's own (`notes::menu`).

use std::sync::OnceLock;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics, LoadImageW, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, HICON,
    IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, SM_CXSMICON, SM_CYSMICON, WINDOW_EX_STYLE, WM_APP, WM_CLIPBOARDUPDATE, WM_CONTEXTMENU, WM_WTSSESSION_CHANGE, WNDCLASSW,
    WS_OVERLAPPED,
};

use crate::notes::menu::Pick;
use crate::sync::clipboard;

pub use crate::events::TrayEvent;

/// The icon's callback message.
const CALLBACK: u32 = WM_APP + 1;
/// Sent by a Lumen that was started while this one runs.
pub const SHOW: u32 = WM_APP + 2;
/// Sent by PhoneDeskSync Setup, which has to replace or remove this program: quit, as the menu does. The setup knows the
/// number and the answer too (`desktop/installer/src/running.rs`), and ends a program that does not give it.
const QUIT: u32 = WM_APP + 3;
const QUITTING: LRESULT = LRESULT(1);
/// With NOTIFYICON_VERSION_4, a click or Enter on the icon.
const NIN_SELECT: u32 = 0x400;
const NIN_KEYSELECT: u32 = 0x401;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

/// Where the window procedure sends what happened.
static EVENTS: OnceLock<Box<dyn Fn(TrayEvent) + Send + Sync>> = OnceLock::new();
/// Sent to every top-level window when Explorer restarts; the icon must then be added again.
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

pub struct Tray {
    window: HWND,
    hicon: HICON,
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
            let tray = Tray { window, hicon: icon(), tip: "PhoneDeskSync".into() };
            tray.add_icon();
            if let Err(error) = AddClipboardFormatListener(window) {
                log::warn!("PhoneDeskSync will not see clipboard changes: {error}");
            }
            if let Err(error) = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) {
                log::warn!("PhoneDeskSync will not see the PC being locked: {error}");
            }
            Ok(tray)
        }
    }

    pub fn window(&self) -> clipboard::Owner {
        clipboard::Owner(self.window)
    }

    /// The text shown when the pointer rests on the icon.
    pub fn set_tip(&mut self, tip: &str) {
        if tip != self.tip {
            self.tip = tip.to_string();
            let mut data = self.data();
            data.uFlags = NIF_TIP | NIF_SHOWTIP;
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
            hIcon: self.hicon,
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
                log::warn!("Could not add PhoneDeskSync's icon to the notification area");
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
        match LoadImageW(instance, PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, size.0, size.1, LR_DEFAULTCOLOR | LR_SHARED) {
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

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        CALLBACK => {
            match (lparam.0 & 0xffff) as u32 {
                NIN_SELECT | NIN_KEYSELECT => send(TrayEvent::Open),
                WM_CONTEXTMENU => {
                    // Lumen just got the right to come to the front, for this click. Its menu makes use of it later, once
                    // it is drawn; until then this window keeps it.
                    let _ = SetForegroundWindow(window);
                    let place = wparam.0 as u32;
                    send(TrayEvent::Menu { x: (place as u16 as i16).into(), y: ((place >> 16) as u16 as i16).into() });
                }
                _ => {}
            }
            LRESULT(0)
        }
        SHOW => {
            send(TrayEvent::Open);
            LRESULT(0)
        }
        QUIT => {
            send(TrayEvent::Pick(Pick::Quit));
            QUITTING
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
            for (slot, unit) in data.szTip.iter_mut().zip("PhoneDeskSync".encode_utf16()) {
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
