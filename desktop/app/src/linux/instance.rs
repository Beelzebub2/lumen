//! One Lumen at a time. Starting it again, from the menu or by signing in, brings up the one that runs: two would each
//! link to every phone and show every notification.

use std::fs::{File, TryLockError};
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use crate::events::TrayEvent;
use crate::system;

const SHOW: &str = "show ";
const QUIT: &str = "quit";

/// Where later copies knock, from when Lumen starts until something listens there.
static DOOR: Mutex<Option<UnixListener>> = Mutex::new(None);

/// Keeps other copies from running for as long as it lives.
pub struct Only {
    _lock: Option<File>,
}

/// The folder for the lock and the socket: the person's own, emptied when they sign out. A test copy with its own
/// LUMEN_DATA_DIR is a Lumen of its own.
fn place() -> Option<PathBuf> {
    match std::env::var_os("LUMEN_DATA_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(dir.into()),
        None => system::xdg("XDG_RUNTIME_DIR", ".cache").map(|dir| dir.join("lumen")),
    }
}

/// Makes this the one Lumen that runs. `None` when there is one already; it shows its window then, if `open`. Started
/// with --quit, Lumen only asks the one that runs to quit.
pub fn claim(open: bool) -> Option<Only> {
    let quit = std::env::args().any(|arg| arg == "--quit");
    let open_lock = || {
        let place = place().ok_or("no folder to keep it in")?;
        std::fs::create_dir_all(&place).map_err(|error| error.to_string())?;
        let lock = File::create(place.join("lock")).map_err(|error| error.to_string())?;
        Ok::<_, String>((lock, place.join("socket")))
    };
    let (lock, socket) = match open_lock() {
        Ok(opened) => opened,
        Err(error) => {
            log::warn!("Could not see whether PhoneDeskSync runs already: {error}");
            return (!quit).then_some(Only { _lock: None });
        }
    };
    match lock.try_lock() {
        Err(TryLockError::WouldBlock) => {
            log::info!("PhoneDeskSync runs already");
            let message = match (quit, open) {
                (true, _) => QUIT.to_string(),
                // Coming to the front takes a permission that the desktop gave to this copy.
                (false, true) => format!("{SHOW}{}", system::pass_activation_token(None).unwrap_or_default()),
                (false, false) => return None,
            };
            // The other one may only just have started.
            for _ in 0..30 {
                if UnixStream::connect(&socket).and_then(|mut stream| stream.write_all(message.as_bytes())).is_ok() {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            log::warn!("The PhoneDeskSync that runs does not answer");
            return None;
        }
        Err(TryLockError::Error(error)) => log::warn!("Could not see whether PhoneDeskSync runs already: {error}"),
        Ok(()) => {}
    }
    if quit {
        return None;
    }
    // Left by a Lumen that ended without tidying up: the lock says no one listens there.
    let _ = std::fs::remove_file(&socket);
    match UnixListener::bind(&socket) {
        Ok(listener) => *DOOR.lock().unwrap() = Some(listener),
        Err(error) => log::warn!("Starting PhoneDeskSync again will not bring up this one: {error}"),
    }
    Some(Only { _lock: Some(lock) })
}

/// Tells `events` what later copies ask for.
pub fn listen(events: impl Fn(TrayEvent) + Send + 'static) {
    let Some(listener) = DOOR.lock().unwrap().take() else { return };
    let listening = std::thread::Builder::new().name("lumen-door".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut message = String::new();
            let _ = stream.take(4096).read_to_string(&mut message);
            if message == QUIT {
                events(TrayEvent::Pick(crate::notes::menu::Pick::Quit));
            } else if let Some(token) = message.strip_prefix(SHOW) {
                system::pass_activation_token(Some(token.to_string()));
                events(TrayEvent::Open);
            }
        }
    });
    if let Err(error) = listening {
        log::warn!("Starting PhoneDeskSync again will not bring up this one: {error}");
    }
}
