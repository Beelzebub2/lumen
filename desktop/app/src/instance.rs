//! One Lumen at a time. Starting it again, from the Start menu or by signing in, brings up the one that runs: two
//! would each link to every phone, show every notification, and keep an update from installing.

use std::time::{Duration, Instant};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW};

use crate::tray;

/// How long a Lumen that is starting or quitting gets. One that hangs must not keep Lumen from opening.
const PATIENCE: Duration = Duration::from_secs(8);

/// Keeps other copies from running for as long as it lives.
pub struct Only(HANDLE);

impl Drop for Only {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What the running Lumen is found by. A test copy with its own data dir is a Lumen of its own.
pub fn name() -> String {
    match crate::store::configured_data_dir() {
        Some(dir) => format!("Lumen {}", dir.display().to_string().replace('\\', "/").to_lowercase()),
        None => "Lumen".into(),
    }
}

/// Makes this the one Lumen that runs. `None` when there is one already; it shows its window then, if `open`.
pub fn claim(open: bool) -> Option<Only> {
    let name = name();
    let lock = HSTRING::from(format!("Local\\{name}"));
    let title = HSTRING::from(name);
    let started = Instant::now();
    loop {
        let (handle, taken) = unsafe {
            let handle = CreateMutexW(None, false, &lock);
            (handle, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        let only = match handle {
            Ok(handle) => Only(handle),
            Err(error) => {
                log::warn!("Could not see whether PhoneDeskSync runs already: {error}");
                return Some(Only(HANDLE::default()));
            }
        };
        if !taken {
            return Some(only);
        }
        if let Ok(window) = unsafe { FindWindowW(w!("LumenTray"), &title) } {
            if open {
                unsafe {
                    // Only the program the person just started may hand over the foreground.
                    let mut process = 0;
                    GetWindowThreadProcessId(window, Some(&mut process));
                    let _ = AllowSetForegroundWindow(process);
                    let _ = PostMessageW(Some(window), tray::SHOW, WPARAM(0), LPARAM(0));
                }
            }
            log::info!("PhoneDeskSync runs already");
            return None;
        }
        if started.elapsed() > PATIENCE {
            log::warn!("Another PhoneDeskSync does not answer; starting anyway");
            return Some(only);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
