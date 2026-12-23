//! Reading and writing the desktop's clipboard, and hearing when it changes.
//!
//! On Wayland only the program in front may use the clipboard, except through "data control", which KDE and most
//! others offer to clipboard tools. GNOME does not, but it shares its clipboard with X11 programs, so Lumen listens as
//! one of those there.
//!
//! Password managers mark what they copy so clipboard tools leave it alone; Lumen honours that mark when asked to, and
//! marks sensitive copies from a phone the same way.

use std::io::Read;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use arboard::{ImageData, SetExtLinux};
use image::RgbaImage;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client as ext;
use wayland_protocols_wlr::data_control::v1::client as wlr;
use wl_clipboard_rs::paste::{self, ClipboardType, MimeType, Seat};
use x11rb::protocol::xfixes::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, EventMask, WindowClass};
use x11rb::protocol::Event;

use super::picture::{self, Copied};

/// The most text sent in one go; longer copies are not shared.
pub const MAX_TEXT: usize = 256 * 1024;

/// How password managers mark a secret, first on KDE and now everywhere: this type, holding this word.
const SECRET_TYPE: &str = "x-kde-passwordManagerHint";
const SECRET: &[u8] = b"secret";

/// The types plain text is offered as, the best first. A copied picture often comes with HTML around it, which is not
/// what anyone means to paste as text.
const PLAIN_TEXT: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING", "TEXT"];

/// How long another program gets to hand over what it copied.
const PATIENCE: Duration = Duration::from_millis(800);

/// Who puts something on the clipboard. The desktop does not tell, so there is nothing to know about it.
#[derive(Clone, Copy)]
pub struct Owner;

/// Whether Lumen put the current content there. The desktop does not say: the content itself has to tell.
pub fn owned_by(_owner: Owner) -> bool {
    false
}

/// Whether the desktop lets clipboard tools in on Wayland.
fn controls() -> bool {
    static CONTROLS: OnceLock<bool> = OnceLock::new();
    *CONTROLS.get_or_init(|| {
        std::env::var_os("WAYLAND_DISPLAY").is_some()
            && !matches!(
                paste::get_mime_types(ClipboardType::Regular, Seat::Unspecified),
                Err(paste::Error::MissingProtocol { .. } | paste::Error::WaylandConnection(_) | paste::Error::SocketOpenError(_))
            )
    })
}

/// Lumen's hold on the clipboard. It has to stay for as long as others may paste what Lumen put there.
fn with_clipboard<T>(act: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Result<T, arboard::Error> {
    static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut held = CLIPBOARD.lock().unwrap();
    let clipboard = match held.take() {
        Some(clipboard) => clipboard,
        None => arboard::Clipboard::new()?,
    };
    act(held.insert(clipboard))
}

/// What was copied.
pub enum Content {
    Text(String),
    Picture(Copied),
}

/// What the clipboard holds, unless it is nothing Lumen shares, it is too large, or `skip_secret` is set and it is
/// marked secret. What a program offers as text and as a picture, such as cells of a table, counts as text.
pub fn read(skip_secret: bool, pictures: bool) -> Option<Content> {
    // The program that copied hands the text over, and it may take its time: the window does not wait for that.
    let (sender, answer) = std::sync::mpsc::channel();
    let reading = std::thread::Builder::new().name("lumen-paste".into()).spawn(move || {
        let content = if skip_secret && marked_secret() {
            None
        } else {
            match plain_text() {
                Some(text) => (!text.is_empty() && text.len() <= MAX_TEXT).then_some(Content::Text(text)),
                None => (pictures && holds_picture()).then(|| Content::Picture(Copied::now())),
            }
        };
        let _ = sender.send(content);
    });
    reading.ok()?;
    let content = answer.recv_timeout(PATIENCE).ok()??;
    if matches!(content, Content::Text(_)) {
        picture::forget();
    }
    Some(content)
}

/// Whether there may be a picture. Only on Wayland can one ask without fetching it.
fn holds_picture() -> bool {
    !controls() || paste::get_mime_types(ClipboardType::Regular, Seat::Unspecified).is_ok_and(|types| types.contains("image/png"))
}

/// The picture on the clipboard. It takes as long as the program it was copied in does.
pub fn picture() -> Option<RgbaImage> {
    let picture = with_clipboard(arboard::Clipboard::get_image).ok()?;
    RgbaImage::from_raw(picture.width as u32, picture.height as u32, picture.bytes.into_owned())
}

fn plain_text() -> Option<String> {
    if !controls() {
        return with_clipboard(arboard::Clipboard::get_text).ok();
    }
    let types = paste::get_mime_types(ClipboardType::Regular, Seat::Unspecified).ok()?;
    let plain = PLAIN_TEXT.into_iter().find(|kind| types.contains(*kind))?;
    String::from_utf8(paste_as(plain, MAX_TEXT)?).ok()
}

/// What was copied, as `kind`. Of something longer than `most`, it is one byte more than that.
fn paste_as(kind: &str, most: usize) -> Option<Vec<u8>> {
    let (pipe, _) = paste::get_contents(ClipboardType::Regular, Seat::Unspecified, MimeType::Specific(kind)).ok()?;
    let mut bytes = Vec::new();
    pipe.take(most as u64 + 1).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Puts `text` on the clipboard. Sensitive text is marked, so clipboard histories leave it out.
pub fn write_text(_owner: Owner, text: &str, sensitive: bool) -> bool {
    let written = with_clipboard(|clipboard| {
        let set = clipboard.set();
        if sensitive { set.exclude_from_history().text(text) } else { set.text(text) }
    });
    written.inspect_err(|error| log::warn!("Could not copy what the phone sent: {error}")).is_ok()
}

/// Puts a phone's picture on the clipboard, marked in the same way when it is sensitive.
pub fn write_picture(_owner: Owner, _file: &[u8], picture: &RgbaImage, sensitive: bool) -> bool {
    picture::remember(picture);
    let data = ImageData { width: picture.width() as usize, height: picture.height() as usize, bytes: picture.as_raw().into() };
    let written = with_clipboard(|clipboard| {
        let set = clipboard.set();
        if sensitive { set.exclude_from_history().image(data) } else { set.image(data) }
    });
    written.inspect_err(|error| log::warn!("Could not copy the phone's picture: {error}")).is_ok()
}

/// Whether a password manager asked clipboard tools to leave the current content alone.
fn marked_secret() -> bool {
    if !controls() {
        return x11_secret().unwrap_or(false);
    }
    let Ok(types) = paste::get_mime_types(ClipboardType::Regular, Seat::Unspecified) else { return false };
    types.contains(SECRET_TYPE) && paste_as(SECRET_TYPE, SECRET.len()).is_none_or(|hint| hint.starts_with(SECRET))
}

type X11Result<T> = Result<T, Box<dyn std::error::Error>>;

/// An X11 connection with a window of its own, out of sight, to ask questions from.
fn x11() -> X11Result<(x11rb::rust_connection::RustConnection, u32, u32)> {
    let (x11, screen) = x11rb::connect(None)?;
    let root = x11rb::connection::Connection::setup(&x11).roots[screen].root;
    let window = x11rb::connection::Connection::generate_id(&x11)?;
    let aux = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    x11.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &aux)?;
    Ok((x11, root, window))
}

fn x11_secret() -> X11Result<bool> {
    let (x11, _, window) = x11()?;
    let atom = |name: &str| -> X11Result<u32> { Ok(x11.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let (clipboard, hint, answer) = (atom("CLIPBOARD")?, atom(SECRET_TYPE)?, atom("LUMEN_HINT")?);
    x11.convert_selection(window, clipboard, hint, answer, x11rb::CURRENT_TIME)?;
    x11rb::connection::Connection::flush(&x11)?;
    let since = Instant::now();
    while since.elapsed() < PATIENCE / 2 {
        match x11rb::connection::Connection::poll_for_event(&x11)? {
            Some(Event::SelectionNotify(event)) if event.property == x11rb::NONE => return Ok(false),
            Some(Event::SelectionNotify(_)) => {
                let value = x11.get_property(false, window, answer, x11rb::NONE, 0, 16)?.reply()?.value;
                return Ok(value.starts_with(SECRET));
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
    Ok(false)
}

/// Runs `changed` each time something is copied, from a thread of its own.
pub fn watch(changed: impl Fn() + Send + 'static) {
    let watching = std::thread::Builder::new().name("lumen-clipboard".into()).spawn(move || {
        let ended = if controls() { watch_wayland(&changed) } else { watch_x11(&changed) };
        if let Err(error) = ended {
            log::warn!("Lumen does not see what is copied on this PC: {error}");
        }
    });
    if let Err(error) = watching {
        log::warn!("Lumen does not see what is copied on this PC: {error}");
    }
}

fn watch_x11(changed: &dyn Fn()) -> X11Result<()> {
    let (x11, root, _) = x11()?;
    x11.xfixes_query_version(5, 0)?.reply()?;
    let clipboard = x11.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
    x11.xfixes_select_selection_input(root, clipboard, xfixes::SelectionEventMask::SET_SELECTION_OWNER)?;
    x11rb::connection::Connection::flush(&x11)?;
    loop {
        if let Event::XfixesSelectionNotify(event) = x11rb::connection::Connection::wait_for_event(&x11)? {
            if event.owner != x11rb::NONE {
                changed();
            }
        }
    }
}

/// Hears of new selections on Wayland. The first one is what was there before.
struct Watcher<'a> {
    changed: &'a dyn Fn(),
    known: bool,
}

impl Watcher<'_> {
    fn selection(&mut self, filled: bool) {
        if std::mem::replace(&mut self.known, true) && filled {
            (self.changed)();
        }
    }
}

fn watch_wayland(changed: &dyn Fn()) -> X11Result<()> {
    let wayland = Connection::connect_to_env()?;
    // The registry's own events ask for a state that lives forever; what is copied is heard through a channel.
    let (sender, copied) = std::sync::mpsc::channel();
    let listening = std::thread::Builder::new().name("lumen-wayland".into()).spawn(move || -> Result<(), String> {
        let tell = move || {
            let _ = sender.send(());
        };
        let tell: &'static dyn Fn() = Box::leak(Box::new(tell));
        let (globals, mut queue) = registry_queue_init::<Watcher<'static>>(&wayland).map_err(|error| error.to_string())?;
        let handle = queue.handle();
        let seat: WlSeat = globals.bind(&handle, 1..=1, ()).map_err(|error| error.to_string())?;
        if let Ok(manager) = globals.bind::<ext::ext_data_control_manager_v1::ExtDataControlManagerV1, _, _>(&handle, 1..=1, ()) {
            manager.get_data_device(&seat, &handle, ());
        } else {
            let manager: wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 = globals.bind(&handle, 1..=1, ()).map_err(|error| error.to_string())?;
            manager.get_data_device(&seat, &handle, ());
        }
        let mut watcher = Watcher { changed: tell, known: false };
        loop {
            queue.blocking_dispatch(&mut watcher).map_err(|error| error.to_string())?;
        }
    })?;
    while !listening.is_finished() {
        if copied.recv_timeout(Duration::from_secs(1)).is_ok() {
            changed();
        }
    }
    listening.join().map_err(|_| "the listener stopped")??;
    Ok(())
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Watcher<'static> {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(Watcher<'static>: ignore WlSeat);
delegate_noop!(Watcher<'static>: ignore ext::ext_data_control_manager_v1::ExtDataControlManagerV1);
delegate_noop!(Watcher<'static>: ignore ext::ext_data_control_offer_v1::ExtDataControlOfferV1);
delegate_noop!(Watcher<'static>: ignore wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1);
delegate_noop!(Watcher<'static>: ignore wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1);

/// Both kinds of data control say the same in their own words.
macro_rules! device {
    ($device:ty, $event:path, $offer:ty) => {
        impl Dispatch<$device, ()> for Watcher<'static> {
            fn event(watcher: &mut Self, _: &$device, event: <$device as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                use $event as Event;
                match event {
                    Event::Selection { id } => {
                        watcher.selection(id.is_some());
                        if let Some(offer) = id {
                            offer.destroy();
                        }
                    }
                    Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
                    _ => {}
                }
            }

            event_created_child!(Watcher<'static>, $device, [0 => ($offer, ())]);
        }
    };
}

device!(ext::ext_data_control_device_v1::ExtDataControlDeviceV1, ext::ext_data_control_device_v1::Event, ext::ext_data_control_offer_v1::ExtDataControlOfferV1);
device!(wlr::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, wlr::zwlr_data_control_device_v1::Event, wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1);
