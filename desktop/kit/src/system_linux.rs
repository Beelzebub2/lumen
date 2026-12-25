//! Small things asked of the desktop about a window.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::monitor::MonitorHandle;
use winit::platform::wayland::ActiveEventLoopExtWayland;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt, InputFocus, MapState, StackMode};
use x11rb::rust_connection::RustConnection;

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

/// The part of a display that windows may use, in physical pixels: where X11 desktops say so, without their panels.
pub fn usable_area(monitor: &MonitorHandle) -> Option<Area> {
    let (at, size) = (monitor.position(), monitor.size());
    let all = Area { left: at.x, top: at.y, right: at.x + size.width as i32, bottom: at.y + size.height as i32 };
    let Some([left, top, width, height]) = desktop_area() else { return Some(all) };
    // The desktop gives one area for all its displays.
    let free = Area { left: all.left.max(left), top: all.top.max(top), right: all.right.min(left + width), bottom: all.bottom.min(top + height) };
    Some(if free.right - free.left > 200 && free.bottom - free.top > 200 { free } else { all })
}

/// Lumen's own line to the X server, for what winit does not ask it.
fn x11() -> Option<&'static (RustConnection, u32)> {
    static X11: OnceLock<Option<(RustConnection, u32)>> = OnceLock::new();
    X11.get_or_init(|| {
        let (connection, screen) = x11rb::connect(None).inspect_err(|error| log::warn!("No line to the X server: {error}")).ok()?;
        let root = connection.setup().roots.get(screen)?.root;
        Some((connection, root))
    })
    .as_ref()
}

fn atom(connection: &RustConnection, name: &str) -> Option<u32> {
    Some(connection.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
}

/// The desktop without its panels: left, top, width and height.
fn desktop_area() -> Option<[i32; 4]> {
    let (connection, root) = x11()?;
    let name = atom(connection, "_NET_WORKAREA")?;
    let reply = connection.get_property(false, *root, name, AtomEnum::CARDINAL, 0, 4).ok()?.reply().ok()?;
    let values: Vec<i32> = reply.value32()?.map(|value| value as i32).collect();
    values.try_into().ok()
}

/// Whether somebody on this X11 desktop puts windows together, so what is behind one can show through it.
pub(crate) fn composited() -> bool {
    // For testing a debug build: LUMEN_OPAQUE=1 does without.
    if cfg!(debug_assertions) && std::env::var_os("LUMEN_OPAQUE").is_some() {
        return false;
    }
    let owner = || {
        let (connection, _) = x11()?;
        let name = atom(connection, "_NET_WM_CM_S0")?;
        Some(connection.get_selection_owner(name).ok()?.reply().ok()?.owner)
    };
    owner().is_some_and(|owner| owner != x11rb::NONE)
}

/// Whether windows can float above others at a place of Lumen's choice: on X11, but not on Wayland.
pub fn floats(event_loop: &ActiveEventLoop) -> bool {
    !event_loop.is_wayland() && x11().is_some()
}

fn x11_window(window: &Window) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => Some(handle.window as u32),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    }
}

/// Moves a floating window, above all others, and shows it when `show` is on.
pub(crate) fn put(window: &Window, at: PhysicalPosition<i32>, size: PhysicalSize<u32>, show: bool) {
    if let (Some((connection, _)), Some(id)) = (x11(), x11_window(window)) {
        let place = ConfigureWindowAux::new().x(at.x).y(at.y).width(size.width.max(1)).height(size.height.max(1)).stack_mode(StackMode::ABOVE);
        // Waits until it is done: the window is drawn at this size next.
        if let Err(error) = connection.configure_window(id, &place).map_err(|error| error.to_string()).and_then(|sent| sent.check().map_err(|error| error.to_string())) {
            log::warn!("Could not place a window: {error}");
        }
    }
    if show {
        window.set_visible(true);
    }
}

/// Takes a floating window out of sight.
pub(crate) fn put_away(window: &Window) {
    window.set_visible(false);
}

/// Gives a floating window the keyboard. The desktop's window manager knows nothing of such windows, so this asks the X
/// server itself.
pub(crate) fn take_keyboard(window: &Window) {
    if let (Some((connection, _)), Some(id)) = (x11(), x11_window(window)) {
        // Only a window on the screen can have it, and this one may be on its way there.
        let there = || Some(connection.get_window_attributes(id).ok()?.reply().ok()?.map_state == MapState::VIEWABLE);
        for _ in 0..10 {
            if there() != Some(false) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        if let Some(before) = focused(connection).filter(|before| *before != id) {
            BEFORE.store(before, Ordering::Relaxed);
        }
        let asked = connection.set_input_focus(InputFocus::POINTER_ROOT, id, x11rb::CURRENT_TIME).map_err(|error| error.to_string());
        if let Err(error) = asked.and_then(|sent| sent.check().map_err(|error| error.to_string())) {
            log::debug!("No keyboard for a window: {error}");
        }
    }
}

/// The window that had the keyboard before a floating one took it.
static BEFORE: AtomicU32 = AtomicU32::new(x11rb::NONE);

fn focused(connection: &RustConnection) -> Option<u32> {
    Some(connection.get_input_focus().ok()?.reply().ok()?.focus)
}

/// Gives the keyboard back to the window that had it before, unless it is elsewhere by now.
pub(crate) fn give_back_keyboard(window: &Window) {
    let (Some((connection, _)), Some(id)) = (x11(), x11_window(window)) else { return };
    if focused(connection) != Some(id) {
        return;
    }
    let before = BEFORE.swap(x11rb::NONE, Ordering::Relaxed);
    if before != x11rb::NONE {
        // It may be gone, which is no reason to say anything.
        let _ = connection.set_input_focus(InputFocus::POINTER_ROOT, before, x11rb::CURRENT_TIME).map(|sent| sent.check());
    }
}
