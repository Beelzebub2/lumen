//! How the panel gets into Start, and how Lumen talks with it.
//!
//! Lumen sets a window hook on Start's window thread, which has Windows load the panel's module there, and sends that
//! window one message. The module then connects to two pipes of Lumen's: one for what to show, one for what was
//! pressed. Once it has, the hook goes. The panel lives as long as the pipes do, so when Lumen quits, however it does,
//! the module takes the panel out and Start is as it was. Only Start may connect, and only this user can reach the pipes.

use std::ffi::c_void;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::{oneshot, watch};
use windows::core::{s, w, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FreeLibrary, LocalFree, HANDLE, HINSTANCE, HLOCAL, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{AppVisibility, IAppVisibility};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetForegroundWindow, GetWindowThreadProcessId, RegisterWindowMessageW, SendNotifyMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_CALLWNDPROC,
};

use super::message::{self, Act, State};
use super::{StartEvent, Status};
use crate::store;

/// The panel's module, built before the app and carried in it. Empty in a debug build made without it.
const MODULE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/lumen_start.dll"));

/// Start closing sooner than this after it took the panel counts against the panel. Long, because Start takes the panel
/// while it is out of sight, and a panel that harms it may only do so once somebody opens it.
const SOON: Duration = Duration::from_secs(60 * 60);
/// After this many times in a row, Lumen leaves Start alone.
const ENOUGH: u32 = 3;
/// How long to wait before trying again: at first, and at most.
const RETRY: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(120));

/// The programs the Start menu consists of.
const START: &str = "startmenuexperiencehost.exe";
const SEARCH: &str = "searchhost.exe";
/// How often the Start menu is told to close, and how long it gets each time.
const CLOSING: (u32, Duration) = (8, Duration::from_millis(100));

type States = watch::Receiver<Option<State>>;

pub struct Report {
    pub status: Arc<Mutex<Status>>,
    pub events: Arc<dyn Fn(StartEvent) + Send + Sync>,
}

impl Report {
    fn status(&self, status: Status) {
        let mut current = self.status.lock().unwrap();
        // Having given up stays known while the panel is off.
        if *current == status || (*current == Status::GaveUp && status == Status::Off) {
            return;
        }
        *current = status;
        drop(current);
        (self.events)(StartEvent::Changed);
    }

    async fn act(&self, act: Act) {
        if matches!(act, Act::Screen(_) | Act::Notification { .. } | Act::Lumen | Act::Settings) {
            let closed = tokio::task::spawn_blocking(|| {
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let closed = close_menu();
                if com.is_ok() {
                    unsafe { CoUninitialize() };
                }
                closed
            });
            if let Ok(Err(error)) = closed.await {
                log::warn!("Could not close the Start menu: {error}");
            }
        }
        match act {
            Act::Shown => self.status(Status::Shown),
            Act::NoRoom => self.status(Status::NoRoom),
            Act::Problem(problem) => log::warn!("Start menu: {problem}"),
            act => (self.events)(StartEvent::Act(act)),
        }
    }
}

/// Closes the Start menu, as it does by itself when an app is started from it: while it is open, Windows lets no other
/// window come forward. Esc is what closes it. The key goes to the window in front, so it is only pressed while that is
/// Start's: in another program it could cancel something.
fn close_menu() -> Result<(), String> {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_ESCAPE, dwFlags: flags, ..Default::default() } },
    };
    let apps: IAppVisibility = unsafe { CoCreateInstance(&AppVisibility, None, CLSCTX_ALL) }.map_err(|error| error.to_string())?;
    let open = || unsafe { apps.IsLauncherVisible() }.is_ok_and(|open| open.as_bool());
    // Start misses a key that comes while it still deals with the click, so there is more than one try.
    for _ in 0..CLOSING.0 {
        if !open() {
            return Ok(());
        }
        if menu_in_front() {
            unsafe { SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
        }
        let since = Instant::now();
        while open() && since.elapsed() < CLOSING.1 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if open() { Err("it stayed open".into()) } else { Ok(()) }
}

/// Whether the window in front is the Start menu, or the search box at its top, which is a program of its own.
fn menu_in_front() -> bool {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut process)) };
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }) else { return false };
    let path = program(handle);
    let _ = unsafe { CloseHandle(handle) };
    path.is_some_and(|path| [START, SEARCH].iter().any(|name| is_windows_app(&path, name, &windows_folder())))
}

/// Whether this Windows can have the panel: Start has a place for it since Windows 11.
pub fn available() -> bool {
    !MODULE.is_empty() && crate::system::windows_build().is_some_and(|build| build >= 22_000)
}

/// Keeps the panel in Start while there is something to show. Ends with Lumen.
pub async fn run(mut states: States, report: Report) {
    let (mut crashes, mut retry) = (0, RETRY.0);
    loop {
        if states.borrow_and_update().is_none() {
            report.status(Status::Off);
            (crashes, retry) = (0, RETRY.0);
            if states.changed().await.is_err() {
                return;
            }
            continue;
        }
        let Some(start) = Start::find() else {
            // Windows starts it again when it is not there.
            report.status(Status::Waiting);
            pause(&mut states, RETRY.0).await;
            continue;
        };
        report.status(Status::Waiting);
        let mut taken = None;
        let result = session(&start, &states, &report, &mut taken).await;
        if states.borrow().is_none() {
            continue;
        }
        if start.closes_within(Duration::from_secs(2)).await {
            let lived = taken.map_or(Duration::ZERO, |taken| taken.elapsed());
            crashes = closed_again(crashes, lived);
            log::warn!("Start closed after {} s with PhoneDeskSync's panel in it", lived.as_secs());
            if crashes >= ENOUGH {
                report.status(Status::GaveUp);
                pause(&mut states, Duration::MAX).await;
            }
            continue;
        }
        if let Err(error) = result {
            log::warn!("The Start menu panel stopped: {error}");
            report.status(Status::Failed(error));
        }
        if taken.is_some_and(|taken| taken.elapsed() > RETRY.1) {
            retry = RETRY.0;
        }
        pause(&mut states, retry).await;
        retry = (retry * 2).min(RETRY.1);
    }
}

/// How many times in a row Start has now closed soon after it took the panel, which it had for `lived` this time.
fn closed_again(crashes: u32, lived: Duration) -> u32 {
    if lived < SOON {
        crashes + 1
    } else {
        0
    }
}

/// Waits until the panel is turned off, or Lumen quits.
async fn off(states: &mut States) {
    while states.borrow_and_update().is_some() {
        if states.changed().await.is_err() {
            return;
        }
    }
}

async fn pause(states: &mut States, time: Duration) {
    let _ = tokio::time::timeout(time, off(states)).await;
}

/// Brings the panel into this Start and keeps it going. Returns when the panel is turned off or stops. `taken` is when
/// Start took it.
async fn session(start: &Start, states: &States, report: &Report, taken: &mut Option<Instant>) -> Result<(), String> {
    let lumen = std::process::id();
    let mut shows = pipe(&message::state_pipe(lumen), true).map_err(|error| format!("no pipe to show with: {error}"))?;
    let mut acts = pipe(&message::act_pipe(lumen), false).map_err(|error| format!("no pipe to listen on: {error}"))?;
    let hook = Hook::set(module().map_err(|error| format!("could not unpack the panel: {error}"))?, start, lumen).await?;
    let (mut turned_off, mut contents) = (states.clone(), states.clone());
    tokio::select! {
        // Start may be asleep: it takes the message, and connects, the next time it opens.
        result = async { tokio::try_join!(connected(&shows, start.process), connected(&acts, start.process)) } => { result?; }
        _ = off(&mut turned_off) => return Ok(()),
        _ = start.closed() => return Err("Start closed".into()),
    }
    drop(hook);
    *taken = Some(Instant::now());
    log::info!("Start took PhoneDeskSync's panel");

    let write = async {
        loop {
            let line = contents.borrow_and_update().as_ref().and_then(|state| serde_json::to_string(state).ok());
            if let Some(line) = line {
                shows.write_all(format!("{line}\n").as_bytes()).await.map_err(|error| error.to_string())?;
            }
            if contents.changed().await.is_err() {
                return Ok(());
            }
        }
    };
    let read = async {
        let mut lines = BufReader::new(&mut acts).lines();
        while let Some(line) = lines.next_line().await.map_err(|error| error.to_string())? {
            match serde_json::from_str(&line) {
                Ok(act) => report.act(act).await,
                Err(error) => log::warn!("Start sent something odd: {error}"),
            }
        }
        Err("Start closed the connection".to_string())
    };
    tokio::select! {
        result = write => result,
        result = read => result,
        // Not left to `write`, which waits for a Start that sleeps.
        _ = off(&mut turned_off) => Ok(()),
    }
}

/// One of the two pipes. Only this user can open it, and nobody from another computer.
fn pipe(name: &str, out: bool) -> std::io::Result<NamedPipeServer> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:P(A;;GA;;;OW)"), SDDL_REVISION_1, &mut descriptor, None)?;
        let mut security =
            SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: false.into() };
        let pipe = ServerOptions::new()
            .access_inbound(!out)
            .access_outbound(out)
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .max_instances(1)
            .create_with_security_attributes_raw(name, &mut security as *mut _ as *mut c_void);
        LocalFree(Some(HLOCAL(descriptor.0)));
        pipe
    }
}

/// Waits until Start, and no other program, has opened the pipe.
async fn connected(pipe: &NamedPipeServer, start: u32) -> Result<(), String> {
    loop {
        pipe.connect().await.map_err(|error| format!("Start could not connect: {error}"))?;
        let mut client = 0;
        let known = unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut client) };
        if known.is_ok() && client == start {
            return Ok(());
        }
        log::warn!("Process {client} tried to pass for Start");
        let _ = pipe.disconnect();
    }
}

/// Puts the module on disk, where Start can load it from. Every version gets a name of its own: Start keeps the file
/// it loaded for as long as it runs.
fn module() -> std::io::Result<PathBuf> {
    let data = store::data_dir().ok_or_else(|| std::io::Error::other("Windows names no folder for app data"))?;
    let dir = std::path::absolute(data.join("start"))?;
    let hash: String = Sha256::digest(MODULE).iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    let name = format!("lumen-start-{hash}.dll");
    let path = dir.join(&name);
    if !std::fs::read(&path).is_ok_and(|found| found == MODULE) {
        std::fs::create_dir_all(&dir)?;
        let partial = path.with_extension("partial");
        std::fs::write(&partial, MODULE)?;
        std::fs::rename(&partial, &path)?;
    }
    // Earlier versions go, except one that Start still has.
    for file in std::fs::read_dir(&dir)?.flatten().filter(|file| file.file_name() != name.as_str()) {
        let _ = std::fs::remove_file(file.path());
    }
    Ok(path)
}

/// The Start menu's process, and the window it draws in.
struct Start {
    window: isize,
    thread: u32,
    process: u32,
    handle: isize,
}

impl Start {
    fn find() -> Option<Start> {
        let mut window = HWND::default();
        loop {
            window = unsafe { FindWindowExW(None, Some(window), w!("Windows.UI.Core.CoreWindow"), None) }.ok()?;
            let mut process = 0;
            let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
            let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, process) }) else { continue };
            let start = Start { window: window.0 as isize, thread, process, handle: handle.0 as isize };
            if start.is_start() {
                return Some(start);
            }
        }
    }

    /// Goes by the program's file: any program can give its window any name.
    fn is_start(&self) -> bool {
        program(self.handle()).is_some_and(|path| is_windows_app(&path, START, &windows_folder()))
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.handle as *mut c_void)
    }

    fn has_closed(&self) -> bool {
        unsafe { WaitForSingleObject(self.handle(), 0) == WAIT_OBJECT_0 }
    }

    async fn closed(&self) {
        while !self.has_closed() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn closes_within(&self, time: Duration) -> bool {
        tokio::time::timeout(time, self.closed()).await.is_ok()
    }
}

impl Drop for Start {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle()) };
    }
}

/// The file a process runs.
fn program(process: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut length = buffer.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length) }.ok()?;
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

fn windows_folder() -> String {
    std::env::var("SystemRoot").unwrap_or_default()
}

/// Whether `path` is the app `name` that comes with Windows, and not another program by that name.
fn is_windows_app(path: &str, name: &str, windows: &str) -> bool {
    let (path, folder) = (path.to_lowercase(), format!("{}\\systemapps\\", windows.to_lowercase()));
    !windows.is_empty() && path.starts_with(&folder) && path.ends_with(&format!("\\{name}"))
}

/// The hook that brings the module into Start, for as long as this lives. Windows ties a hook to the thread that set
/// it, so it has one of its own.
struct Hook {
    _release: std::sync::mpsc::Sender<()>,
}

impl Hook {
    async fn set(module: PathBuf, start: &Start, lumen: u32) -> Result<Hook, String> {
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (ready, set) = oneshot::channel();
        let (window, thread) = (start.window, start.thread);
        let run = move || {
            let result = unsafe { hook(&module, window, thread, lumen) };
            let done = result.as_ref().map(|_| ()).map_err(|error| format!("Windows did not let the panel in: {error}"));
            if ready.send(done).is_ok() && result.is_ok() {
                let _ = released.recv();
            }
            if let Ok((hook, module)) = result {
                unsafe {
                    let _ = UnhookWindowsHookEx(hook);
                    let _ = FreeLibrary(module);
                }
            }
        };
        std::thread::Builder::new().name("lumen-start-hook".into()).spawn(run).map_err(|error| error.to_string())?;
        set.await.map_err(|_| "the panel could not be brought to Start".to_string())??;
        Ok(Hook { _release: release })
    }
}

unsafe fn hook(
    module: &Path,
    window: isize,
    thread: u32,
    lumen: u32,
) -> windows::core::Result<(windows::Win32::UI::WindowsAndMessaging::HHOOK, windows::Win32::Foundation::HMODULE)> {
    unsafe {
        let library = LoadLibraryW(&HSTRING::from(module))?;
        let placed = GetProcAddress(library, s!("lumen_start_hook")).ok_or_else(windows::core::Error::from_thread).and_then(|entry| {
            let entry = std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(i32, WPARAM, LPARAM) -> _>(entry);
            let hook = SetWindowsHookExW(WH_CALLWNDPROC, Some(entry), Some(HINSTANCE(library.0)), thread)?;
            let attach = RegisterWindowMessageW(&HSTRING::from(message::ATTACH));
            let sent = SendNotifyMessageW(HWND(window as *mut c_void), attach, WPARAM(lumen as usize), LPARAM(0));
            sent.inspect_err(|_| {
                let _ = UnhookWindowsHookEx(hook);
            })?;
            Ok(hook)
        });
        match placed {
            Ok(hook) => Ok((hook, library)),
            Err(error) => {
                let _ = FreeLibrary(library);
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_windows_own_start_counts() {
        let start = r"C:\Windows\SystemApps\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\StartMenuExperienceHost.exe";
        assert!(is_windows_app(start, START, r"C:\WINDOWS"));
        assert!(!is_windows_app(r"C:\Users\a\StartMenuExperienceHost.exe", START, r"C:\WINDOWS"));
        assert!(!is_windows_app(r"C:\Windows\SystemApps\Search\SearchHost.exe", START, r"C:\WINDOWS"));
        assert!(!is_windows_app(start, START, ""));
        let search = r"C:\Windows\SystemApps\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\SearchHost.exe";
        assert!(is_windows_app(search, SEARCH, r"C:\Windows"));
        assert!(!is_windows_app(r"C:\Windows\SystemApps\Evil\NotSearchHost.exe", SEARCH, r"C:\Windows"));
    }

    #[test]
    fn a_start_that_keeps_closing_is_left_alone() {
        let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
        // Closing the moment somebody opens it, minutes after it took the panel, counts too.
        let crashes = [0, 5, 30].into_iter().fold(0, |crashes, lived| closed_again(crashes, minutes(lived)));
        assert!(crashes >= ENOUGH);
        assert_eq!(closed_again(2, minutes(61)), 0, "a Start that ran well clears the count");
    }

    #[test]
    fn giving_up_stays_known_until_it_is_tried_again() {
        let report = Report { status: Arc::default(), events: Arc::new(|_| {}) };
        let after = |status: Status| {
            report.status(status);
            report.status.lock().unwrap().clone()
        };
        assert_eq!(after(Status::GaveUp), Status::GaveUp);
        assert_eq!(after(Status::Off), Status::GaveUp);
        assert_eq!(after(Status::Waiting), Status::Waiting);
        assert_eq!(after(Status::Off), Status::Off);
    }

    #[tokio::test]
    async fn another_program_cannot_pass_for_start() {
        let name = format!(r"\\.\pipe\lumen-start-test-{}", std::process::id());
        let server = pipe(&name, true).unwrap();
        // This test's own process opens the pipe; Start is said to be another one.
        let client = tokio::net::windows::named_pipe::ClientOptions::new().write(false).open(&name).unwrap();
        let waiting = tokio::time::timeout(Duration::from_millis(200), connected(&server, 1)).await;
        assert!(waiting.is_err(), "still waits for Start");
        drop(client);
        let _client = tokio::net::windows::named_pipe::ClientOptions::new().write(false).open(&name);
        assert_eq!(connected(&server, std::process::id()).await, Ok(()));
    }
}
