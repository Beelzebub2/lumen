//! Small things asked of Windows about a window.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongW, SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WINDOW_EX_STYLE, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_ACCEPTFILES, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_POPUP,
};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;
use winit::platform::windows::MonitorHandleExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// A part of the desktop, in physical pixels.
pub type Area = RECT;

pub fn hwnd(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// The part of the window's display that windows may use (without the taskbar), in physical pixels.
pub fn work_area(window: &Window) -> Option<RECT> {
    let hwnd = hwnd(window)?;
    usable(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
}

/// The part of a display that windows may use.
pub fn usable_area(monitor: &MonitorHandle) -> Option<Area> {
    usable(HMONITOR(monitor.hmonitor() as *mut _))
}

fn usable(monitor: HMONITOR) -> Option<Area> {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.ok().ok()?;
    Some(info.rcWork)
}

/// Whether windows can float above others at a place of Lumen's choice.
pub fn floats(_event_loop: &ActiveEventLoop) -> bool {
    true
}

/// Turns a new window into one that floats: it has no place in the taskbar or in Alt+Tab, no frame and no animation of
/// Windows' own, and a click on it leaves the keyboard where it is. winit knows no such windows, so this asks Windows
/// itself; winit leaves these styles alone as long as nothing else is asked of the window through it.
pub(crate) fn float(window: &Window, see_through: bool) {
    let Some(hwnd) = hwnd(window) else { return };
    unsafe {
        SetWindowLongW(hwnd, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as i32);
        let style = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32) & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_ACCEPTFILES);
        SetWindowLongW(hwnd, GWL_EXSTYLE, (style | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE).0 as i32);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        let set = |attribute, value: u32| {
            // Windows 10 knows only some of these.
            let _ = DwmSetWindowAttribute(hwnd, attribute, &value as *const _ as *const _, 4);
        };
        set(DWMWA_TRANSITIONS_FORCEDISABLED, 1);
        set(DWMWA_WINDOW_CORNER_PREFERENCE, if see_through { DWMWCP_DONOTROUND } else { DWMWCP_ROUND }.0 as u32);
        if see_through {
            set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
        }
    }
}

/// Moves a floating window, above all others, and shows it when `show` is on.
pub(crate) fn put(window: &Window, at: PhysicalPosition<i32>, size: PhysicalSize<u32>, show: bool) {
    let Some(hwnd) = hwnd(window) else { return };
    let flags = if show { SWP_NOACTIVATE | SWP_SHOWWINDOW } else { SWP_NOACTIVATE };
    if let Err(error) = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), at.x, at.y, size.width as i32, size.height as i32, flags) } {
        log::warn!("Could not place a window: {error}");
    }
}

/// Takes a floating window out of sight.
pub(crate) fn put_away(window: &Window) {
    if let Some(hwnd) = hwnd(window) {
        let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    }
}

/// The window that had the keyboard before a floating one took it.
static BEFORE: AtomicIsize = AtomicIsize::new(0);

/// Gives a floating window the keyboard. Windows allows it right after the person clicked on something of Lumen's.
pub(crate) fn take_keyboard(window: &Window) {
    if let Some(hwnd) = hwnd(window) {
        let before = unsafe { GetForegroundWindow() };
        if before != hwnd && unsafe { SetForegroundWindow(hwnd) }.as_bool() {
            BEFORE.store(before.0 as isize, Ordering::Relaxed);
        }
    }
}

/// Gives the keyboard back to the window that had it before, unless it is elsewhere by now.
pub(crate) fn give_back_keyboard(window: &Window) {
    if hwnd(window).is_some_and(|hwnd| unsafe { GetForegroundWindow() } == hwnd) {
        let before = HWND(BEFORE.swap(0, Ordering::Relaxed) as *mut _);
        if !before.is_invalid() {
            let _ = unsafe { SetForegroundWindow(before) };
        }
    }
}
