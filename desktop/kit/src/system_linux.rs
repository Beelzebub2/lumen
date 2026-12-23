//! Small things asked of the desktop about a window.

use std::sync::Mutex;

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// Lumen's id on the desktop: the name of its .desktop file and of its icon, and what its windows are grouped by.
pub const APP_ID: &str = "dev.lumen.desktop";

/// A part of the desktop, in physical pixels.
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Whether the window is on Wayland, where programs can neither hide a window, nor place it, nor keep it on top.
pub fn on_wayland(window: &Window) -> bool {
    matches!(window.window_handle().map(|handle| handle.as_raw()), Ok(RawWindowHandle::Wayland(_)))
}

/// The desktop's permission for the next window to come to the front.
static TOKEN: Mutex<Option<String>> = Mutex::new(None);

/// Keeps `token` for the next window, or takes the one that is waiting. The first may have come with the start.
pub fn pass_activation_token(token: Option<String>) -> Option<String> {
    static STARTED_WITH: std::sync::Once = std::sync::Once::new();
    let mut waiting = TOKEN.lock().unwrap();
    STARTED_WITH.call_once(|| *waiting = std::env::var("XDG_ACTIVATION_TOKEN").or_else(|_| std::env::var("DESKTOP_STARTUP_ID")).ok());
    match token {
        Some(token) => std::mem::replace(&mut *waiting, Some(token).filter(|token| !token.is_empty())),
        None => waiting.take().filter(|token| !token.is_empty()),
    }
}

/// Whether a permission to come to the front is waiting.
pub fn may_activate() -> bool {
    TOKEN.lock().unwrap().is_some()
}

/// The part of the window's display that windows may use, in physical pixels. Desktops do not say where their panels
/// are, so some room is left for one above and one below.
pub fn work_area(window: &Window) -> Option<Area> {
    let monitor = window.current_monitor().or_else(|| window.primary_monitor()).or_else(|| window.available_monitors().next())?;
    let (at, size) = (monitor.position(), monitor.size());
    let panel = (40.0 * window.scale_factor()) as i32;
    let (width, height) = (size.width as i32, size.height as i32);
    (width > 0 && height > 4 * panel).then_some(Area { left: at.x, top: at.y + panel, right: at.x + width, bottom: at.y + height - panel })
}
