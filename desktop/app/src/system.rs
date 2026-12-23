//! Small things asked of Windows.

use std::path::PathBuf;

use windows::core::PWSTR;
use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};

use winit::window::Window;

pub use lumen_kit::system::{hwnd, work_area};

/// What Lumen calls the system it runs on.
pub const NAME: &str = "Windows";

/// Where the system keeps icons such as Lumen's.
pub const TRAY: &str = "notification area";

/// What happens to text a phone sends, besides being copied.
pub const RECEIVED_TEXT: &str = "It is kept out of Windows' cloud clipboard.";

/// Gets the window's thread ready for what Windows is asked there: COM.
pub fn prepare() {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// Whether windows can be kept on top of others here.
pub fn keeps_on_top(_window: &Window) -> bool {
    true
}

/// The local date and time: year, month, day, hour, minute, second.
pub fn local_time() -> [i32; 6] {
    let time = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    [time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond].map(i32::from)
}

/// The computer's name as Windows shows it under Settings > System > About.
pub fn computer_name() -> Option<String> {
    let mut size = 0u32;
    // The first call fails on purpose and reports the size needed, ending null included.
    let _ = unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, None, &mut size) };
    let mut buffer = vec![0u16; size as usize];
    unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(buffer.as_mut_ptr())), &mut size) }.ok()?;
    buffer.truncate(size as usize);
    String::from_utf16(&buffer).ok().filter(|name| !name.trim().is_empty())
}

/// Where screenshots go: the user's Pictures folder, in a Lumen folder of its own.
pub fn screenshots_dir() -> PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let pictures = unsafe { SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None) }.ok().and_then(|path| {
        let text = unsafe { path.to_string() }.ok();
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _)) };
        text
    });
    pictures
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Pictures")))
        .unwrap_or_else(std::env::temp_dir)
        .join("Lumen")
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Lumen";

/// Starts Lumen, out of sight, when the person signs in to Windows; or stops doing so.
pub fn set_start_at_sign_in(on: bool) -> Result<(), String> {
    let key = windows_registry::CURRENT_USER.create(RUN_KEY).map_err(|error| error.to_string())?;
    if on {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        key.set_string(RUN_VALUE, format!("\"{}\" --background", exe.display())).map_err(|error| error.to_string())
    } else {
        match key.remove_value(RUN_VALUE) {
            Ok(()) => Ok(()),
            // Not there: nothing to remove.
            Err(error) if error.code() == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult() => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Whether Windows starts this Lumen at sign-in now.
pub fn starts_at_sign_in() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    windows_registry::CURRENT_USER
        .open(RUN_KEY)
        .and_then(|key| key.get_string(RUN_VALUE))
        .is_ok_and(|command| command.to_lowercase().contains(&exe.display().to_string().to_lowercase()))
}

/// Windows' build number, which tells its versions apart: Windows 11 starts at 22000.
pub fn windows_build() -> Option<u32> {
    let key = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").ok()?;
    key.get_string("CurrentBuildNumber").ok()?.parse().ok()
}

/// Whether Windows says now is a bad moment for notifications: a full-screen app, a game, or a presentation.
pub fn busy() -> bool {
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => state == QUNS_BUSY || state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE,
        Err(_) => false,
    }
}

/// Opens a web page in the person's browser. Only for addresses written into Lumen, never for one that was received.
pub fn open_page(address: &'static str) -> Result<(), String> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    // SAFETY: both strings end with a zero and outlive the call.
    let opened = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(address), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // Windows answers with a number over 32 when it worked.
    if opened.0 as usize > 32 { Ok(()) } else { Err("Windows could not open the browser".into()) }
}
