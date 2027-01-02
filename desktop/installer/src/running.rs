//! The PhoneDeskSync that runs while the setup replaces or removes its files. Closing its window is not enough to end
//! it: it stays in the notification area, out of sight. So the setup closes it, rather than asking the person to.

use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{Owned, BOOL, PWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SendMessageTimeoutW,
    SMTO_ABORTIFHUNG, WM_APP, WM_CLOSE,
};

use crate::setup::same_path;

/// Asks PhoneDeskSync to quit, and what it answers when it will: the same as in `desktop/app/src/tray.rs`. Versions up
/// to 1.17.0 do not know the question and answer 0.
const QUIT: u32 = WM_APP + 3;
const QUITTING: usize = 1;

/// How long PhoneDeskSync gets to say goodbye to the phones once it said that it quits.
const GOODBYE: Duration = Duration::from_secs(10);
/// How long one that does not know the question gets, after its windows were told to close.
const GRACE: Duration = Duration::from_secs(2);
/// How long Windows gets to clear away a program that was ended.
const ENDING: Duration = Duration::from_secs(5);

/// A running program. Its number is not given to another one for as long as this is kept.
struct Program {
    id: u32,
    handle: Owned<HANDLE>,
}

pub fn is_running(app: &Path) -> bool {
    !find(app).is_empty()
}

/// Waits until `app` has closed by itself, for `limit` at most.
pub fn wait(app: &Path, limit: Duration) {
    let started = Instant::now();
    while is_running(app) && started.elapsed() < limit {
        thread::sleep(Duration::from_millis(100));
    }
}

/// Closes `app` if it runs, and says whether it did. An error means that it still runs.
pub fn close(app: &Path) -> io::Result<bool> {
    let mut closed = false;
    // Early versions could run twice, and one may be started right now.
    for _ in 0..3 {
        let found = find(app);
        if found.is_empty() {
            return Ok(closed);
        }
        for program in found {
            program.close()?;
        }
        closed = true;
    }
    if is_running(app) {
        return Err(io::Error::other("it keeps starting again"));
    }
    Ok(closed)
}

/// The programs that run from the file `app`. A PhoneDeskSync in another folder is none of the setup's business.
fn find(app: &Path) -> Vec<Program> {
    let Some(name) = app.file_name() else { return Vec::new() };
    let mut found = Vec::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let list = Owned::new(list);
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(*list, &mut entry);
        while more.is_ok() {
            if name.eq_ignore_ascii_case(text(&entry.szExeFile)) {
                found.extend(Program::open(entry.th32ProcessID).filter(|program| program.file().is_some_and(|file| same_path(&file, app))));
            }
            more = Process32NextW(*list, &mut entry);
        }
    }
    found
}

impl Program {
    /// `None` when it is gone already.
    fn open(id: u32) -> Option<Program> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, id) }.ok()?;
        let program = Program { id, handle: unsafe { Owned::new(handle) } };
        (!program.gone_within(Duration::ZERO)).then_some(program)
    }

    fn file(&self) -> Option<PathBuf> {
        let mut buffer = vec![0u16; 32 * 1024];
        let mut length = buffer.len() as u32;
        unsafe { QueryFullProcessImageNameW(*self.handle, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length) }.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize])))
    }

    fn gone_within(&self, limit: Duration) -> bool {
        unsafe { WaitForSingleObject(*self.handle, limit.as_millis() as u32) == WAIT_OBJECT_0 }
    }

    fn close(&self) -> io::Result<()> {
        let windows = self.windows();
        let tray = windows.iter().copied().find(|&window| is_tray(window));
        if tray.is_some_and(asks_to_quit) && self.gone_within(GOODBYE) {
            return Ok(());
        }
        // A version that can't be asked. Closing its windows ends what they do in good order: the phone is told, and a
        // recording is finished. It quits by itself then, unless it is to stay in the notification area.
        for window in windows.into_iter().filter(|&window| unsafe { IsWindowVisible(window) }.as_bool()) {
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        if self.gone_within(GRACE) {
            return Ok(());
        }
        // Its settings are safe: it writes them to a new file first, and then puts that in the old one's place.
        unsafe {
            let handle = Owned::new(OpenProcess(PROCESS_TERMINATE, false, self.id)?);
            if let Some(tray) = tray {
                remove_icon(tray);
            }
            // Fails when the program just quit by itself.
            if let Err(error) = TerminateProcess(*handle, 1) {
                return if self.gone_within(ENDING) { Ok(()) } else { Err(error.into()) };
            }
        }
        if self.gone_within(ENDING) {
            Ok(())
        } else {
            Err(io::Error::other("it does not end"))
        }
    }

    /// Its windows, the hidden ones too.
    fn windows(&self) -> Vec<HWND> {
        struct Search {
            id: u32,
            found: Vec<HWND>,
        }
        unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
            let search = &mut *(search.0 as *mut Search);
            let mut id = 0;
            GetWindowThreadProcessId(window, Some(&mut id));
            if id == search.id {
                search.found.push(window);
            }
            true.into()
        }
        let mut search = Search { id: self.id, found: Vec::new() };
        let _ = unsafe { EnumWindows(Some(look), LPARAM(&mut search as *mut Search as isize)) };
        search.found
    }
}

/// Whether this is the hidden window behind PhoneDeskSync's icon in the notification area.
fn is_tray(window: HWND) -> bool {
    let mut name = [0u16; 32];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..length]) == "LumenTray"
}

fn asks_to_quit(tray: HWND) -> bool {
    let mut answer = 0usize;
    unsafe { SendMessageTimeoutW(tray, QUIT, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 3000, Some(&mut answer)) };
    answer == QUITTING
}

/// Takes the icon away for a program that won't get to: it would stay there until the pointer passes over it.
fn remove_icon(tray: HWND) {
    let data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: tray, uID: 1, ..Default::default() };
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(&units[..units.iter().position(|&unit| unit == 0).unwrap_or(units.len())])
}

/// A PhoneDeskSync for tests: this test program itself, copied and started under the app's name, with the window behind
/// the icon and nothing else.
#[cfg(test)]
pub mod pretend {
    use std::env;
    use std::fs;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG, WINDOW_EX_STYLE, WNDCLASSW,
        WS_OVERLAPPED,
    };

    const KNOWS: &str = "LUMEN_PRETEND_KNOWS_QUIT";
    const QUIT_BY_ITSELF: i32 = 7;

    /// The pretend app. It is ended with the test, however that goes.
    pub struct Pretend(Child);

    impl Pretend {
        pub fn runs(&mut self) -> bool {
            self.0.try_wait().unwrap().is_none()
        }

        /// Whether it quit by itself, once it is gone.
        pub fn quit_by_itself(&mut self) -> bool {
            self.0.wait().unwrap().code() == Some(QUIT_BY_ITSELF)
        }
    }

    impl Drop for Pretend {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Starts `app`, a copy of this program. It answers the setup when it `knows_quit`.
    pub fn start(app: &Path, knows_quit: bool) -> Pretend {
        let ready = app.with_file_name("ready");
        let _ = fs::remove_file(&ready);
        let child = Command::new(app)
            .args(["--exact", "running::pretend::program", "--ignored"])
            .env(KNOWS, if knows_quit { "yes" } else { "no" })
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let child = Pretend(child);
        let started = Instant::now();
        while !ready.exists() {
            assert!(started.elapsed() < Duration::from_secs(20), "the pretend app did not start");
            thread::sleep(Duration::from_millis(20));
        }
        child
    }

    #[test]
    #[ignore = "what `start` starts"]
    fn program() {
        let Ok(knows) = env::var(KNOWS) else { return };
        unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if message == super::QUIT && env::var(KNOWS).is_ok_and(|knows| knows == "yes") {
                // Answers first and goes a little later, as the app does.
                thread::spawn(|| {
                    thread::sleep(Duration::from_millis(200));
                    std::process::exit(QUIT_BY_ITSELF);
                });
                return LRESULT(super::QUITTING as isize);
            }
            DefWindowProcW(window, message, wparam, lparam)
        }
        assert!(knows == "yes" || knows == "no");
        unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(procedure), lpszClassName: w!("LumenTray"), ..Default::default() };
            RegisterClassW(&class);
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("LumenTray"), w!("Lumen test"), WS_OVERLAPPED, 0, 0, 0, 0, None, None, None, None).unwrap();
            fs::write(env::current_exe().unwrap().with_file_name("ready"), b"").unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn app(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumen-running-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let app = dir.join("Lumen.exe");
        fs::copy(std::env::current_exe().unwrap(), &app).unwrap();
        app
    }

    #[test]
    fn asks_an_app_to_quit_and_lets_it_say_goodbye() {
        let app = app("asks");
        let mut program = pretend::start(&app, true);
        assert!(close(&app).unwrap());
        assert!(program.quit_by_itself());
        fs::remove_dir_all(app.parent().unwrap()).unwrap();
    }

    #[test]
    fn ends_every_copy_of_an_earlier_version_and_no_other_app() {
        let (app, other) = (app("earlier"), app("other"));
        let mut programs = [pretend::start(&app, false), pretend::start(&app, false)];
        let mut elsewhere = pretend::start(&other, false);
        assert!(is_running(&app));
        assert!(close(&app).unwrap());
        assert!(!is_running(&app));
        assert!(!close(&app).unwrap(), "nothing is left to close");
        assert!(programs.iter_mut().all(|program| !program.runs()));
        assert!(elsewhere.runs(), "the one in another folder still runs");
        drop(elsewhere);
        for app in [app, other] {
            fs::remove_dir_all(app.parent().unwrap()).unwrap();
        }
    }
}
