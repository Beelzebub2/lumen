//! This PC's screens on Linux: what the X server says, or what the person picked in the desktop's own picker.

use ashpd::desktop::screencast::Stream;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::desk::Screen;

/// Whether this PC has all it takes to show a phone its screens. What the desktop allows shows once it is asked.
pub fn supported() -> bool {
    crate::media::h264::startup();
    let source = if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty()) { "pipewiresrc" } else { "ximagesrc" };
    super::has(source) && super::ENCODERS.iter().any(|encoder| super::has(encoder.name))
}

pub fn of_x11(x11: &RustConnection, root: u32) -> Result<Vec<Screen>, Box<dyn std::error::Error>> {
    let monitors = x11.randr_get_monitors(root, true)?.reply().map(|reply| reply.monitors).unwrap_or_default();
    let mut screens = Vec::new();
    for monitor in monitors.iter().filter(|monitor| monitor.width > 0 && monitor.height > 0) {
        let id = String::from_utf8_lossy(&x11.get_atom_name(monitor.name)?.reply()?.name).into_owned();
        let (left, top) = (i32::from(monitor.x), i32::from(monitor.y));
        screens.push(Screen { id, left, top, width: monitor.width.into(), height: monitor.height.into(), main: monitor.primary });
    }
    if screens.is_empty() {
        // An X server without RandR has one screen.
        let whole = x11.get_geometry(root)?.reply()?;
        screens.push(Screen { id: "screen".into(), left: 0, top: 0, width: whole.width.into(), height: whole.height.into(), main: true });
    }
    screens.sort_by_key(|screen| (!screen.main, screen.left, screen.top));
    Ok(screens)
}

/// The ones the desktop gives. It counts pointers on them in its own points, so one of unknown size can't be touched.
pub fn of_streams(streams: &[Stream]) -> Vec<Screen> {
    let screens = streams.iter().filter_map(|stream| {
        let (width, height) = stream.size().filter(|(width, height)| *width > 0 && *height > 0)?;
        let (left, top) = stream.position().unwrap_or((0, 0));
        Some(Screen { id: stream.pipe_wire_node_id().to_string(), left, top, width: width as u32, height: height as u32, main: false })
    });
    let mut screens: Vec<Screen> = screens.collect();
    screens.sort_by_key(|screen| (screen.left, screen.top));
    screens
}
