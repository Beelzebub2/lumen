//! The panel's side of the two pipes to Lumen. When they close, Lumen has quit or the panel was turned off, and Start
//! gets its own content back.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use crate::bindings::{CoreDispatcher, GetNamedPipeServerProcessId};
use crate::message::{self, Act, State};
use crate::{on_window_thread, panel};

/// Where presses go, while Lumen listens. A thread writes them, so that Start never waits for Lumen.
static ACTS: Mutex<Option<Sender<String>>> = Mutex::new(None);
/// The process Lumen runs as.
static LUMEN: AtomicU32 = AtomicU32::new(0);

fn lumen() -> u32 {
    LUMEN.load(Ordering::Relaxed)
}

/// Tells Lumen. Quietly does nothing once it is gone.
pub fn send(act: &Act) {
    let Ok(line) = serde_json::to_string(act) else { return };
    if let Some(acts) = acts().as_ref() {
        let _ = acts.send(line + "\n");
    }
}

fn acts() -> MutexGuard<'static, Option<Sender<String>>> {
    ACTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Shows what Lumen sends until it stops. Runs on a thread of its own.
pub fn run(lumen: u32, session: u32, dispatcher: &CoreDispatcher) {
    let Some(state) = open(&message::state_pipe(lumen), lumen, false) else { return };
    let Some(mut pressed) = open(&message::act_pipe(lumen), lumen, true) else { return };
    let (sender, lines) = channel::<String>();
    let write = move || lines.into_iter().try_for_each(|line| pressed.write_all(line.as_bytes()));
    if std::thread::Builder::new().name("lumen-start-acts".into()).spawn(write).is_err() {
        return;
    }
    LUMEN.store(lumen, Ordering::Relaxed);
    *acts() = Some(sender);
    for line in BufReader::new(state).lines() {
        let Ok(line) = line else { break };
        let Ok(state) = serde_json::from_str::<State>(&line) else { break };
        on_window_thread(dispatcher, move || panel::show(session, state.clone()));
    }
    on_window_thread(dispatcher, move || panel::remove(session));
    if lumen == self::lumen() {
        *acts() = None;
    }
}

/// Opens one of Lumen's pipes, and makes sure that it is Lumen's.
fn open(name: &str, lumen: u32, write: bool) -> Option<File> {
    for _ in 0..20 {
        if let Ok(pipe) = OpenOptions::new().read(!write).write(write).open(name) {
            let mut server = 0;
            let known = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) };
            return (known.as_bool() && server == lumen).then_some(pipe);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}
