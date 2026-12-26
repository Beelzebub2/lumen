//! This PC's screens on Windows.

use windows::core::{Result, BOOL};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

use super::capture::Item;
use crate::desk::Screen;

/// Whether this PC can show a phone its screens.
pub fn supported() -> bool {
    super::capture::supported()
}

/// Them all, the main one first.
pub fn all() -> Vec<Screen> {
    found().into_iter().map(|(_, screen)| screen).collect()
}

/// The screen with this name, to be captured. Windows asks nobody for that, so who may do it is up to the caller.
pub fn item(id: &str) -> Result<Item> {
    let (monitor, _) = found().into_iter().find(|(_, screen)| screen.id == id).ok_or_else(|| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "no such screen"))?;
    let interop = windows::core::factory::<Item, IGraphicsCaptureItemInterop>()?;
    unsafe { interop.CreateForMonitor(monitor) }
}

fn found() -> Vec<(HMONITOR, Screen)> {
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let found = &mut *(data.0 as *mut Vec<(HMONITOR, Screen)>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
            let at = info.monitorInfo.rcMonitor;
            let end = info.szDevice.iter().position(|unit| *unit == 0).unwrap_or(info.szDevice.len());
            let id = String::from_utf16_lossy(&info.szDevice[..end]);
            let main = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
            let (width, height) = ((at.right - at.left).max(1) as u32, (at.bottom - at.top).max(1) as u32);
            found.push((monitor, Screen { id, left: at.left, top: at.top, width, height, main }));
        }
        true.into()
    }
    let mut screens: Vec<(HMONITOR, Screen)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut screens as *mut _ as isize));
    }
    screens.sort_by_key(|(_, screen)| (!screen.main, screen.left, screen.top));
    screens
}
