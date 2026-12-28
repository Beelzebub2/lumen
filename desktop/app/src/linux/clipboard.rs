//! Reading and writing the desktop's clipboard, and hearing when it changes.
//!
//! On Wayland only the program in front may use the clipboard, except through "data control", which KDE and most
//! others offer to clipboard tools. GNOME does not, but it shares its clipboard with X11 programs, so Lumen listens as
//! one of those there.
//!
//! Password managers mark what they copy so clipboard tools leave it alone; Lumen honours that mark when asked to, and
//! marks sensitive copies from a phone the same way.

use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use arboard::{ImageData, SetExtLinux};
use image::{ImageFormat, RgbaImage};
use wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client as ext;
use wayland_protocols_wlr::data_control::v1::client as wlr;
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

/// The type pictures are offered as, and the largest file Lumen takes.
const PICTURE_TYPE: &str = "image/png";
const MAX_PICTURE: usize = 128 * 1024 * 1024;

/// How long another program gets to say whether what it copied is secret.
const PATIENCE: Duration = Duration::from_secs(2);

/// Who puts something on the clipboard. The desktop does not tell, so there is nothing to know about it.
#[derive(Clone, Copy)]
pub struct Owner;

/// Whether Lumen put the current content there. The desktop does not say: the content itself has to tell.
pub fn owned_by(_owner: Owner) -> bool {
    false
}

/// Lumen's hold on the clipboard on X11. It has to stay for as long as others may paste what Lumen put there.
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

/// Linux has no clipboard sequence counter usable without querying the selection owner.
pub fn sequence_number() -> u32 {
    0
}

/// Result of reading the clipboard, distinguishing secret entries from empty ones.
pub enum ReadResult {
    Content(Content),
    Secret,
    Empty,
}

/// What the clipboard holds, unless it is nothing Lumen shares, it is too large, or `skip_secret` is set and it is
/// marked secret. What a program offers as text and as a picture, such as cells of a table, counts as text.
///
/// The program that copied hands it over in its own time. If something else is copied by then, this gives nothing: that
/// is for the read that follows the newer copy.
pub fn read_checked(skip_secret: bool, pictures: bool) -> ReadResult {
    static READS: AtomicU64 = AtomicU64::new(0);
    let read = READS.fetch_add(1, Ordering::Relaxed) + 1;
    let (text, picture) = match control() {
        Some(control) => {
            let Some(offered) = control.offered() else { return ReadResult::Empty };
            if skip_secret && offered.is_secret() {
                return ReadResult::Secret;
            }
            (offered.text(), offered.kinds.contains(PICTURE_TYPE))
        }
        None => {
            if skip_secret && x11_secret().unwrap_or(false) {
                return ReadResult::Secret;
            }
            let text = with_clipboard(arboard::Clipboard::get_text).ok();
            // A secret may have been copied in between.
            if skip_secret && x11_secret().unwrap_or(false) {
                return ReadResult::Secret;
            }
            // Whether there is a picture shows when it is fetched.
            (text, true)
        }
    };
    if READS.load(Ordering::Relaxed) != read {
        return ReadResult::Empty;
    }
    match text {
        Some(text) if !text.is_empty() && text.len() <= MAX_TEXT => {
            picture::forget();
            ReadResult::Content(Content::Text(text))
        }
        None if pictures && picture => ReadResult::Content(Content::Picture(Copied::now())),
        _ => ReadResult::Empty,
    }
}

/// The picture on the clipboard. It takes as long as the program it was copied in does.
pub fn picture() -> Option<RgbaImage> {
    if let Some(control) = control() {
        let file = control.offered()?.fetch(PICTURE_TYPE, MAX_PICTURE).filter(|file| file.len() <= MAX_PICTURE)?;
        return image::load_from_memory_with_format(&file, ImageFormat::Png).ok().map(|picture| picture.into_rgba8());
    }
    let picture = with_clipboard(arboard::Clipboard::get_image).ok()?;
    RgbaImage::from_raw(picture.width as u32, picture.height as u32, picture.bytes.into_owned())
}

/// Puts `text` on the clipboard. Sensitive text is marked, so clipboard histories leave it out.
pub fn write_text(_owner: Owner, text: &str, sensitive: bool) -> Option<u32> {
    if let Some(control) = control() {
        return control.put(&PLAIN_TEXT, text.as_bytes(), sensitive).then_some(0);
    }
    let written = with_clipboard(|clipboard| {
        let set = clipboard.set();
        if sensitive { set.exclude_from_history().text(text) } else { set.text(text) }
    });
    written.inspect_err(|error| log::warn!("Could not copy what the phone sent: {error}")).is_ok().then_some(0)
}

/// Puts a phone's picture on the clipboard, marked in the same way when it is sensitive.
pub fn write_picture(_owner: Owner, _file: &[u8], picture: &RgbaImage, sensitive: bool) -> Option<u32> {
    picture::remember(picture);
    if let Some(control) = control() {
        let mut file = Vec::new();
        let written = picture.write_to(&mut Cursor::new(&mut file), ImageFormat::Png);
        return (written.is_ok() && control.put(&[PICTURE_TYPE], &file, sensitive)).then_some(0);
    }
    let data = ImageData { width: picture.width() as usize, height: picture.height() as usize, bytes: picture.as_raw().into() };
    let written = with_clipboard(|clipboard| {
        let set = clipboard.set();
        if sensitive { set.exclude_from_history().image(data) } else { set.image(data) }
    });
    written.inspect_err(|error| log::warn!("Could not copy the phone's picture: {error}")).is_ok().then_some(0)
}

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

/// An X11 connection with a window of its own, out of sight, to ask questions from.
fn x11() -> Outcome<(x11rb::rust_connection::RustConnection, u32, u32)> {
    let (x11, screen) = x11rb::connect(None)?;
    let root = x11rb::connection::Connection::setup(&x11).roots[screen].root;
    let window = x11rb::connection::Connection::generate_id(&x11)?;
    let aux = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    x11.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &aux)?;
    Ok((x11, root, window))
}

/// Whether a password manager asked clipboard tools to leave the current content alone.
fn x11_secret() -> Outcome<bool> {
    let (x11, _, window) = x11()?;
    let atom = |name: &str| -> Outcome<u32> { Ok(x11.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let (clipboard, hint, answer) = (atom("CLIPBOARD")?, atom(SECRET_TYPE)?, atom("LUMEN_HINT")?);
    x11.convert_selection(window, clipboard, hint, answer, x11rb::CURRENT_TIME)?;
    x11rb::connection::Connection::flush(&x11)?;
    let since = Instant::now();
    while since.elapsed() < PATIENCE {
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
    // It did not answer. Better to share nothing than a password.
    Ok(true)
}

/// Runs `changed` each time something is copied, from a thread of its own.
pub fn watch(changed: impl Fn() + Send + 'static) {
    let watching = std::thread::Builder::new().name("lumen-clipboard".into()).spawn(move || {
        if let Some(copied) = control().and_then(|control| control.copied.lock().unwrap().take()) {
            while copied.recv().is_ok() {
                changed();
            }
        } else if let Err(error) = watch_x11(&changed) {
            log::warn!("PhoneDeskSync does not see what is copied on this PC: {error}");
        }
    });
    if let Err(error) = watching {
        log::warn!("PhoneDeskSync does not see what is copied on this PC: {error}");
    }
}

fn watch_x11(changed: &dyn Fn()) -> Outcome<()> {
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

/// What a program, or Lumen, put on the clipboard on Wayland.
struct Offered {
    kinds: HashSet<String>,
    /// Asks for it as one of `kinds`, to be written to the pipe given.
    ask: Box<dyn Fn(&str, BorrowedFd) + Send + Sync>,
    /// Tells the desktop that nobody will ask any more.
    done: Box<dyn Fn() + Send + Sync>,
    wayland: Connection,
}

impl Offered {
    /// The content as `kind`. Of something longer than `most`, it is one byte more than that.
    fn fetch(&self, kind: &str, most: usize) -> Option<Vec<u8>> {
        let (content, pipe) = std::io::pipe().ok()?;
        (self.ask)(kind, pipe.as_fd());
        self.wayland.flush().ok()?;
        // The other program's end is the only one left, so its end is the end.
        drop(pipe);
        let mut bytes = Vec::new();
        content.take(most as u64 + 1).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    fn text(&self) -> Option<String> {
        let plain = PLAIN_TEXT.into_iter().find(|kind| self.kinds.contains(*kind))?;
        String::from_utf8(self.fetch(plain, MAX_TEXT)?).ok()
    }

    /// Whether a password manager asked clipboard tools to leave it alone.
    fn is_secret(&self) -> bool {
        self.kinds.contains(SECRET_TYPE) && self.fetch(SECRET_TYPE, SECRET.len()).is_none_or(|hint| hint.starts_with(SECRET))
    }
}

impl Drop for Offered {
    fn drop(&mut self) {
        (self.done)();
        let _ = self.wayland.flush();
    }
}

/// What Lumen puts on the clipboard: the same content under every type it is offered as.
type Given = Vec<(&'static str, Arc<[u8]>)>;

/// Lumen's way to the clipboard on Wayland. It is one connection for as long as Lumen runs: each time a program
/// connects, KDE stops to look up which one it is, and everything on the screen waits for that.
struct Control {
    wayland: Connection,
    give: Box<dyn Fn(Given) + Send + Sync>,
    current: Arc<Mutex<Option<Arc<Offered>>>>,
    /// Says each time something is copied, to the one who takes it.
    copied: Mutex<Option<Receiver<()>>>,
}

impl Control {
    fn offered(&self) -> Option<Arc<Offered>> {
        self.current.lock().unwrap().clone()
    }

    fn put(&self, kinds: &[&'static str], content: &[u8], sensitive: bool) -> bool {
        let content: Arc<[u8]> = content.into();
        let mut given: Given = kinds.iter().map(|kind| (*kind, Arc::clone(&content))).collect();
        if sensitive {
            given.push((SECRET_TYPE, SECRET.into()));
        }
        (self.give)(given);
        self.wayland.flush().inspect_err(|error| log::warn!("Could not copy what the phone sent: {error}")).is_ok()
    }
}

/// The way to the clipboard, where the desktop lets clipboard tools in on Wayland.
fn control() -> Option<&'static Control> {
    static CONTROL: OnceLock<Option<Control>> = OnceLock::new();
    CONTROL.get_or_init(|| connect().inspect_err(|why| log::info!("Using the clipboard through X11: {why}")).ok()).as_ref()
}

fn connect() -> Outcome<Control> {
    let wayland = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Listener>(&wayland)?;
    let handle = queue.handle();
    let seat: WlSeat = globals.bind(&handle, 1..=1, ())?;
    let give = through_ext(&globals, &handle, &seat).or_else(|| through_wlr(&globals, &handle, &seat));
    let give = give.ok_or("this desktop lets no clipboard tools in")?;
    let (sender, copied) = std::sync::mpsc::channel();
    let current = Arc::default();
    let mut listener = Listener { wayland: wayland.clone(), current: Arc::clone(&current), copied: None };
    // The desktop first tells what is there already. That was not copied just now.
    queue.roundtrip(&mut listener)?;
    listener.copied = Some(sender);
    std::thread::Builder::new().name("lumen-wayland".into()).spawn(move || loop {
        if let Err(error) = queue.blocking_dispatch(&mut listener) {
            return log::warn!("PhoneDeskSync no longer sees what is copied on this PC: {error}");
        }
    })?;
    Ok(Control { wayland, give, current, copied: Mutex::new(Some(copied)) })
}

/// Hears from the desktop.
struct Listener {
    wayland: Connection,
    current: Arc<Mutex<Option<Arc<Offered>>>>,
    copied: Option<Sender<()>>,
}

impl Listener {
    fn selection(&mut self, offered: Option<Offered>) {
        let filled = offered.is_some();
        *self.current.lock().unwrap() = offered.map(Arc::new);
        if let (true, Some(copied)) = (filled, &self.copied) {
            let _ = copied.send(());
        }
    }
}

/// Writes what Lumen gave to a program that pastes it, which takes it in its own time.
fn hand_over(given: &Given, kind: &str, pipe: std::os::fd::OwnedFd) {
    let Some((_, content)) = given.iter().find(|(offered, _)| *offered == kind) else { return };
    let content = Arc::clone(content);
    std::thread::spawn(move || {
        let _ = std::fs::File::from(pipe).write_all(&content);
    });
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Listener {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(Listener: ignore WlSeat);

/// Both kinds of data control say the same in their own words.
macro_rules! data_control {
    ($through:ident, $manager:ty, $device:ty, $device_event:path, $offer:ty, $offer_event:path, $source:ty, $source_event:path) => {
        fn $through(globals: &GlobalList, handle: &QueueHandle<Listener>, seat: &WlSeat) -> Option<Box<dyn Fn(Given) + Send + Sync>> {
            let manager: $manager = globals.bind(handle, 1..=1, ()).ok()?;
            let device = manager.get_data_device(seat, handle, ());
            let handle = handle.clone();
            Some(Box::new(move |given| {
                let kinds: Vec<&str> = given.iter().map(|(kind, _)| *kind).collect();
                let source = manager.create_data_source(&handle, given);
                kinds.into_iter().for_each(|kind| source.offer(kind.into()));
                device.set_selection(Some(&source));
            }))
        }

        delegate_noop!(Listener: ignore $manager);

        impl Dispatch<$device, ()> for Listener {
            fn event(listener: &mut Self, _: &$device, event: <$device as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
                use $device_event as Event;
                match event {
                    Event::Selection { id } => {
                        let offered = id.map(|offer| {
                            let kinds = offer.data::<Mutex<HashSet<String>>>().map(|kinds| std::mem::take(&mut *kinds.lock().unwrap()));
                            let asked = offer.clone();
                            Offered {
                                kinds: kinds.unwrap_or_default(),
                                ask: Box::new(move |kind, pipe| asked.receive(kind.into(), pipe)),
                                done: Box::new(move || offer.destroy()),
                                wayland: listener.wayland.clone(),
                            }
                        });
                        listener.selection(offered);
                    }
                    Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
                    _ => {}
                }
            }

            event_created_child!(Listener, $device, [0 => ($offer, Mutex::default())]);
        }

        impl Dispatch<$offer, Mutex<HashSet<String>>> for Listener {
            fn event(_: &mut Self, _: &$offer, event: <$offer as Proxy>::Event, kinds: &Mutex<HashSet<String>>, _: &Connection, _: &QueueHandle<Self>) {
                use $offer_event as Event;
                if let Event::Offer { mime_type } = event {
                    kinds.lock().unwrap().insert(mime_type);
                }
            }
        }

        impl Dispatch<$source, Given> for Listener {
            fn event(_: &mut Self, source: &$source, event: <$source as Proxy>::Event, given: &Given, _: &Connection, _: &QueueHandle<Self>) {
                use $source_event as Event;
                match event {
                    Event::Send { mime_type, fd } => hand_over(given, &mime_type, fd),
                    Event::Cancelled => source.destroy(),
                    _ => {}
                }
            }
        }
    };
}

data_control!(
    through_ext,
    ext::ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext::ext_data_control_device_v1::ExtDataControlDeviceV1,
    ext::ext_data_control_device_v1::Event,
    ext::ext_data_control_offer_v1::ExtDataControlOfferV1,
    ext::ext_data_control_offer_v1::Event,
    ext::ext_data_control_source_v1::ExtDataControlSourceV1,
    ext::ext_data_control_source_v1::Event
);
data_control!(
    through_wlr,
    wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    wlr::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
    wlr::zwlr_data_control_device_v1::Event,
    wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
    wlr::zwlr_data_control_offer_v1::Event,
    wlr::zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
    wlr::zwlr_data_control_source_v1::Event
);
