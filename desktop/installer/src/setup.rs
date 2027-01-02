//! Installing and removing Lumen for the current user. Nothing here needs administrator rights.
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use windows_registry::CURRENT_USER;

use crate::files::{self, Fresh};
use crate::payload;
use crate::running;
use crate::system::{self, Folder};

/// The version of the Lumen app inside this setup.
pub const VERSION: &str = env!("LUMEN_APP_VERSION");
const PUBLISHER: &str = "PhoneDeskSync";
/// The app's identifier, which names the folder under the local app data that keeps its saved phones.
const APP_IDENTIFIER: &str = "dev.lumen.desktop";

const APP_EXE: &str = "Lumen.exe";
/// A copy of this setup, kept with the app so Windows can remove it later.
pub const UNINSTALLER_EXE: &str = "Uninstall Lumen.exe";
const SHORTCUT: &str = "Lumen.lnk";
const SHORTCUT_DESCRIPTION: &str = "PhoneDeskSync — see and hear your phone on this PC";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Lumen";
/// Where the app has Windows start it at sign-in, when that is on, and the value it does so with.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Lumen";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Install,
    Uninstall,
}

/// What this run of the setup was started to do.
pub struct Plan {
    pub mode: Mode,
    /// A folder given with --install-dir, used instead of the usual one.
    dir: Option<PathBuf>,
    /// Started by Lumen with --update: install at once, keeping the shortcuts as they are, then open Lumen again.
    update: bool,
    /// Started with --amoled by a Lumen that wears that theme: so does this window.
    pub amoled: bool,
}

impl Plan {
    /// Reads the command line: `--uninstall`, `--update`, `--amoled` and `--install-dir <folder>`. Started as the uninstaller
    /// copy, it uninstalls.
    pub fn from_args() -> Plan {
        Plan::parse(env::args_os().skip(1), env::current_exe().ok())
    }

    fn parse(args: impl IntoIterator<Item = OsString>, exe: Option<PathBuf>) -> Plan {
        let started_as_uninstaller = exe
            .as_deref()
            .and_then(Path::file_name)
            .is_some_and(|name| name.eq_ignore_ascii_case(UNINSTALLER_EXE));
        let mut mode = if started_as_uninstaller { Mode::Uninstall } else { Mode::Install };
        let mut dir = None;
        let (mut update, mut amoled) = (false, false);
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let text = arg.to_string_lossy();
            if text == "--uninstall" {
                mode = Mode::Uninstall;
            } else if text == "--update" {
                update = true;
            } else if text == "--amoled" {
                amoled = true;
            } else if text == "--install-dir" {
                dir = args.next().map(PathBuf::from);
            } else if let Some(value) = text.strip_prefix("--install-dir=") {
                dir = Some(PathBuf::from(value));
            }
        }
        let dir = dir.filter(|dir| !dir.as_os_str().is_empty()).map(|dir| {
            if dir.is_absolute() {
                dir
            } else {
                env::current_dir().map(|here| here.join(&dir)).unwrap_or(dir)
            }
        });
        Plan { mode, dir, update: update && mode == Mode::Install, amoled }
    }
}

/// What the setup window shows before anything is changed.
pub struct Overview {
    pub mode: Mode,
    /// The version this setup installs.
    pub version: &'static str,
    /// The version already installed in `dir`: `None` if there is none, empty if it can't be told.
    pub installed: Option<String>,
    /// Where Lumen goes, or where it is when uninstalling.
    pub dir: Option<String>,
    /// Whether a desktop shortcut to this Lumen exists now.
    pub desktop_shortcut: bool,
    /// Whether Lumen is open, in a window or out of sight: it is closed before it is replaced or removed.
    pub running: bool,
    /// Lumen started this setup to update itself.
    pub update: bool,
}

#[derive(Clone, Copy)]
pub struct Progress {
    pub step: &'static str,
    pub done: f32,
}

impl Progress {
    fn new(step: &'static str, done: f32) -> Progress {
        Progress { step, done }
    }
}

#[derive(Debug)]
pub struct Failure {
    /// `running` when Lumen is open and can't be closed, `missing` when there is nothing to remove, otherwise `failed`.
    pub kind: &'static str,
    pub message: String,
}

impl Failure {
    fn running(error: io::Error) -> Failure {
        Failure { kind: "running", message: format!("PhoneDeskSync can't be closed: {error}") }
    }

    fn missing() -> Failure {
        Failure { kind: "missing", message: "PhoneDeskSync isn't installed.".into() }
    }

    /// The old files are in place still, or again.
    fn replacing(error: io::Error) -> Failure {
        match error.raw_os_error() {
            Some(code) if files::in_the_way(&error) => Failure::failed(format!(
                "Something keeps PhoneDeskSync’s files from being replaced, so nothing was changed. Try again in a moment. (Windows error {code})"
            )),
            _ => error.into(),
        }
    }

    pub fn failed(message: impl Into<String>) -> Failure {
        Failure { kind: "failed", message: message.into() }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Failure {
        Failure::failed(error.to_string())
    }
}

impl From<windows::core::Error> for Failure {
    fn from(error: windows::core::Error) -> Failure {
        Failure::failed(error.message())
    }
}

/// What came of an install that worked.
#[derive(Debug)]
pub struct Installed {
    /// Lumen was open, and was closed for this.
    pub was_open: bool,
    /// Windows, or a program that guards its folders, may refuse the shortcuts. Lumen works without them.
    pub shortcuts: bool,
}

struct Registration {
    version: String,
    dir: PathBuf,
}

fn registration() -> Option<Registration> {
    let key = CURRENT_USER.open(UNINSTALL_KEY).ok()?;
    Some(Registration {
        version: key.get_string("DisplayVersion").unwrap_or_default(),
        dir: PathBuf::from(key.get_string("InstallLocation").ok()?),
    })
}

/// Where to install: the folder given on the command line, else the folder Lumen is in now, else the usual one.
fn install_dir(plan: &Plan) -> io::Result<PathBuf> {
    if let Some(dir) = &plan.dir {
        return Ok(dir.clone());
    }
    if let Some(found) = registration().filter(|found| found.dir.join(APP_EXE).is_file()) {
        return Ok(found.dir);
    }
    Ok(system::folder(Folder::LocalAppData)?.join("Programs").join("Lumen"))
}

/// The folder to uninstall from: the uninstaller's own folder, else the given or registered one.
fn installed_dir(plan: &Plan) -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    let is_uninstaller = exe.file_name().is_some_and(|name| name.eq_ignore_ascii_case(UNINSTALLER_EXE));
    if is_uninstaller {
        return exe.parent().map(Path::to_path_buf);
    }
    plan.dir.clone().or_else(|| registration().map(|found| found.dir))
}

pub fn overview(plan: &Plan) -> Overview {
    let (dir, installed) = match plan.mode {
        Mode::Install => {
            let dir = install_dir(plan).ok();
            let installed = dir.as_deref().filter(|dir| dir.join(APP_EXE).is_file()).map(|dir| {
                registration()
                    .filter(|found| same_path(&found.dir, dir))
                    .map(|found| found.version)
                    .unwrap_or_default()
            });
            (dir, installed)
        }
        Mode::Uninstall => {
            let dir = installed_dir(plan);
            let present = dir.as_deref().is_some_and(|dir| dir.join(APP_EXE).is_file() || dir.join(UNINSTALLER_EXE).is_file());
            let installed = present.then(|| {
                registration()
                    .filter(|found| dir.as_deref().is_some_and(|dir| same_path(&found.dir, dir)))
                    .map(|found| found.version)
                    .unwrap_or_default()
            });
            (dir, installed)
        }
    };
    let app = dir.as_deref().map(|dir| dir.join(APP_EXE));
    let desktop_shortcut = match (&app, &installed) {
        (Some(app), Some(_)) => points_to(Folder::Desktop, app),
        // A first install adds one unless it's switched off.
        _ => plan.mode == Mode::Install,
    };
    Overview {
        mode: plan.mode,
        version: VERSION,
        installed,
        dir: dir.map(|dir| dir.display().to_string()),
        desktop_shortcut,
        running: app.as_deref().is_some_and(running::is_running),
        update: plan.update,
    }
}

pub fn install(plan: &Plan, desktop_shortcut: bool, report: impl Fn(Progress)) -> Result<Installed, Failure> {
    let dir = install_dir(plan)?;
    fs::create_dir_all(&dir)?;
    let (app, uninstaller) = (dir.join(APP_EXE), dir.join(UNINSTALLER_EXE));
    let write_app = |to: &Path| payload::unpack(to, |share| report(Progress::new("unpack", share * 0.75)));
    let was_open = replace(&app, &uninstaller, write_app, plan.update, &report)?;

    report(Progress::new("shortcuts", 0.86));
    let shortcuts = add_shortcuts(&app, desktop_shortcut).is_ok();
    report(Progress::new("register", 0.94));
    if let Err(failure) = register(&dir, &app, &uninstaller) {
        reopen(&app, was_open);
        return Err(failure);
    }
    report(Progress::new("done", 1.0));
    Ok(Installed { was_open, shortcuts })
}

fn add_shortcuts(app: &Path, desktop_shortcut: bool) -> io::Result<()> {
    system::create_shortcut(&system::folder(Folder::Programs)?.join(SHORTCUT), &app, SHORTCUT_DESCRIPTION)?;
    let desktop = system::folder(Folder::Desktop)?.join(SHORTCUT);
    if desktop_shortcut {
        system::create_shortcut(&desktop, &app, SHORTCUT_DESCRIPTION)?;
    } else if points_to(Folder::Desktop, &app) {
        fs::remove_file(&desktop)?;
    }
    Ok(())
}

/// Puts the new app and its uninstaller, this setup, in the place of the old ones, and closes the app for it. Returns
/// whether it was open, which one that started this setup to `update` itself was. After a failure the old ones are
/// back, and open again if they were.
fn replace(
    app: &Path,
    uninstaller: &Path,
    write_app: impl FnOnce(&Path) -> io::Result<()>,
    update: bool,
    report: &impl Fn(Progress),
) -> Result<bool, Failure> {
    if update {
        // Lumen closes itself right after starting this setup; give it a moment to go.
        running::wait(app, Duration::from_secs(20));
    }
    let mut was_open = update;
    let replaced = replace_files(app, uninstaller, write_app, &mut was_open, report);
    if replaced.is_err() {
        reopen(app, was_open);
    }
    replaced.map(|()| was_open)
}

fn replace_files(
    app: &Path,
    uninstaller: &Path,
    write_app: impl FnOnce(&Path) -> io::Result<()>,
    was_open: &mut bool,
    report: &impl Fn(Progress),
) -> Result<(), Failure> {
    files::tidy(app);
    files::tidy(uninstaller);

    // Everything is written next to the old files first: whatever goes wrong with that, an open Lumen does not notice.
    report(Progress::new("unpack", 0.0));
    let new_app = Fresh::new(app, write_app)?;
    let me = env::current_exe()?;
    let new_uninstaller = if same_path(&me, uninstaller) {
        None
    } else {
        Some(Fresh::new(uninstaller, |to| fs::copy(&me, to).map(drop))?)
    };

    if running::is_running(app) {
        report(Progress::new("close", 0.8));
    }
    *was_open |= running::close(app).map_err(Failure::running)?;
    let new_app = new_app.place().map_err(Failure::replacing)?;
    match new_uninstaller.map(Fresh::place).transpose() {
        Ok(new_uninstaller) => {
            new_app.keep();
            if let Some(new_uninstaller) = new_uninstaller {
                new_uninstaller.keep();
            }
            Ok(())
        }
        Err(error) => {
            new_app.undo();
            Err(Failure::replacing(error))
        }
    }
}

/// Opens Lumen again out of sight, where it links to the phones as before, if it `was_open` and no longer is.
fn reopen(app: &Path, was_open: bool) {
    if was_open && !running::is_running(app) {
        let _ = start(app, &["--background"]);
    }
}

/// Lists Lumen in Settings > Apps, with its version and the uninstaller.
fn register(dir: &Path, app: &Path, uninstaller: &Path) -> Result<(), Failure> {
    let bytes: u64 = [app, uninstaller].iter().filter_map(|file| fs::metadata(file).ok()).map(|meta| meta.len()).sum();
    let key = CURRENT_USER.create(UNINSTALL_KEY)?;
    key.set_string("DisplayName", "PhoneDeskSync")?;
    key.set_string("DisplayVersion", VERSION)?;
    key.set_string("Publisher", PUBLISHER)?;
    key.set_string("DisplayIcon", format!("{},0", app.display()))?;
    key.set_string("InstallLocation", dir.display().to_string())?;
    key.set_string("UninstallString", format!("\"{}\" --uninstall", uninstaller.display()))?;
    key.set_u32("EstimatedSize", u32::try_from(bytes.div_ceil(1024)).unwrap_or(u32::MAX))?;
    key.set_u32("NoModify", 1)?;
    key.set_u32("NoRepair", 1)?;
    Ok(())
}

pub fn uninstall(plan: &Plan, remove_data: bool, report: impl Fn(Progress)) -> Result<(), Failure> {
    let dir = installed_dir(plan).ok_or_else(Failure::missing)?;
    let app = dir.join(APP_EXE);
    if running::is_running(&app) {
        report(Progress::new("close", 0.05));
    }
    running::close(&app).map_err(Failure::running)?;

    report(Progress::new("shortcuts", 0.15));
    for place in [Folder::Programs, Folder::Desktop] {
        let link = system::folder(place)?.join(SHORTCUT);
        if system::shortcut_target(&link).is_some_and(|target| same_path(&target, &app)) {
            fs::remove_file(&link)?;
        }
    }

    // Only the files Lumen put there are removed, never the rest of the folder.
    report(Progress::new("files", 0.35));
    files::remove(&app)?;
    files::tidy(&app);
    files::tidy(&dir.join(UNINSTALLER_EXE));

    // Only now: until the app is gone, it can be removed from Settings > Apps once more.
    report(Progress::new("register", 0.55));
    if registration().is_some_and(|found| same_path(&found.dir, &dir)) {
        CURRENT_USER.remove_tree(UNINSTALL_KEY)?;
    }
    stop_starting_at_sign_in(&app);

    let data = system::folder(Folder::LocalAppData)?.join(APP_IDENTIFIER);
    remove_start_panel(&data);
    remove_explorer_roots(&data);
    if remove_data {
        report(Progress::new("data", 0.75));
        if data.is_dir() {
            fs::remove_dir_all(&data)?;
        }
    }

    let uninstaller = dir.join(UNINSTALLER_EXE);
    if env::current_exe().is_ok_and(|me| same_path(&me, &uninstaller)) {
        // A running program can't delete itself; this removes it as soon as the window closes.
        self_replace::self_delete_outside_path(&dir)?;
    } else {
        files::remove(&uninstaller)?;
    }
    // Goes only if nothing else was left in it.
    let _ = fs::remove_dir(&dir);
    report(Progress::new("done", 1.0));
    Ok(())
}

/// Opens Lumen's window.
pub fn launch(plan: &Plan) -> Result<(), Failure> {
    Ok(start(&install_dir(plan)?.join(APP_EXE), &[])?)
}

/// Opens Lumen out of sight, if the setup closed it and the person did not open it since.
pub fn resume(plan: &Plan, installed: &Installed) {
    if let Ok(dir) = install_dir(plan) {
        reopen(&dir.join(APP_EXE), installed.was_open);
    }
}

fn start(app: &Path, args: &[&str]) -> io::Result<()> {
    let mut command = Command::new(app);
    if let Some(dir) = app.parent() {
        command.current_dir(dir);
    }
    command.args(args).spawn().map(drop)
}

/// The app has Windows start it at sign-in when the person wants that; without the app there is nothing to start.
fn stop_starting_at_sign_in(app: &Path) {
    let Ok(key) = CURRENT_USER.options().read().write().open(RUN_KEY) else { return };
    let starts_it = |command: String| command.to_lowercase().contains(&app.display().to_string().to_lowercase());
    if key.get_string(RUN_VALUE).is_ok_and(starts_it) {
        let _ = key.remove_value(RUN_VALUE);
    }
}

fn points_to(place: Folder, app: &Path) -> bool {
    system::folder(place)
        .ok()
        .and_then(|folder| system::shortcut_target(&folder.join(SHORTCUT)))
        .is_some_and(|target| same_path(&target, app))
}

/// Removes the panel Lumen showed in the Start menu; it left there when Lumen quit. Start keeps the file until it runs
/// anew, and Windows lets a file in use move but not go: such a file ends up with the temporary ones.
fn remove_start_panel(data: &Path) {
    let dir = data.join("start");
    for file in fs::read_dir(&dir).into_iter().flatten().flatten() {
        if fs::remove_file(file.path()).is_err() {
            let _ = fs::rename(file.path(), env::temp_dir().join(file.file_name()));
        }
    }
    let _ = fs::remove_dir(&dir);
}

/// Unregisters any Cloud Files sync roots and removes per-user File Explorer sidebar entries created by Lumen.
fn remove_explorer_roots(data: &Path) {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;

    const TRACK_KEY: &str = r"Software\Lumen\Explorer";
    const NAMESPACE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Desktop\NameSpace";
    const HIDE_DESKTOP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\NewStartPanel";

    let remove_tree = |path: &str| match CURRENT_USER.remove_tree(path) {
        Err(error) if error.code() != ERROR_FILE_NOT_FOUND.to_hresult() => {}
        _ => {}
    };

    let Ok(track) = CURRENT_USER.open(TRACK_KEY) else { return };
    let Ok(ids) = track.keys() else { return };
    let mut parents = Vec::new();
    for phone_id in ids {
        let Ok(entry) = track.open(&phone_id) else { continue };
        let clsid = entry.get_string("Clsid").ok();
        let path = entry.get_string("Path").ok().map(PathBuf::from);
        if let Some(ref root) = path {
            unregister_and_remove_placeholders(root);
            if let Some(parent) = root.parent() {
                parents.push(parent.to_path_buf());
            }
        }
        if let Some(clsid) = clsid {
            remove_tree(&format!(r"{NAMESPACE_KEY}\{clsid}"));
            if let Ok(hide) = CURRENT_USER.open(HIDE_DESKTOP_KEY) {
                let _ = hide.remove_value(&clsid);
            }
            remove_tree(&format!(r"Software\Classes\CLSID\{clsid}"));
        }
    }
    drop(track);
    remove_tree(TRACK_KEY);
    let empty_lumen = CURRENT_USER
        .open(r"Software\Lumen")
        .and_then(|key| Ok(key.keys()?.next().is_none() && key.values()?.next().is_none()))
        .unwrap_or(false);
    if empty_lumen {
        remove_tree(r"Software\Lumen");
    }
    for parent in parents {
        let _ = fs::remove_dir(parent);
    }
    let icons_dir = data.join("explorer-icons");
    for file in fs::read_dir(&icons_dir).into_iter().flatten().flatten() {
        if fs::remove_file(file.path()).is_err() {
            let _ = fs::rename(file.path(), env::temp_dir().join(file.file_name()));
        }
    }
    let _ = fs::remove_dir(&icons_dir);
}

/// Collects Lumen-managed files before unregistering (since `CfUnregisterSyncRoot` strips placeholder tags from hydrated
/// files), unregisters the sync root so `cldflt.sys` allows deletion, then deletes only those files and empty dirs.
fn unregister_and_remove_placeholders(root: &Path) {
    use windows::core::HSTRING;
    use windows::Win32::Storage::CloudFilters::CfUnregisterSyncRoot;

    let mut files = Vec::new();
    collect_managed_files(root, true, &mut files);
    let _ = unsafe { CfUnregisterSyncRoot(&HSTRING::from(root.as_os_str())) };
    for file in files {
        let _ = fs::remove_file(file);
    }
    remove_empty_dirs(root);
}

fn collect_managed_files(dir: &Path, is_root: bool, files: &mut Vec<PathBuf>) {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::CloudFilters::{CfGetPlaceholderStateFromAttributeTag, CF_PLACEHOLDER_STATE_PLACEHOLDER};
    use windows::Win32::Storage::FileSystem::{
        FindClose, FindFirstFileW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, WIN32_FIND_DATAW,
    };

    let pattern: Vec<u16> = format!(r"{}\*", dir.display()).encode_utf16().chain(std::iter::once(0)).collect();
    let mut data = WIN32_FIND_DATAW::default();
    let Ok(handle) = (unsafe { FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut data) }) else { return };
    loop {
        let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
        let name = String::from_utf16_lossy(&data.cFileName[..len]);
        if name != "." && name != ".." {
            let path = dir.join(&name);
            let is_dir = (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
            if is_dir {
                collect_managed_files(&path, false, files);
            } else {
                let state = unsafe { CfGetPlaceholderStateFromAttributeTag(data.dwFileAttributes, data.dwReserved0) };
                let placeholder = state.contains(CF_PLACEHOLDER_STATE_PLACEHOLDER)
                    || (data.dwFileAttributes & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0 | FILE_ATTRIBUTE_OFFLINE.0)) != 0
                    || has_placeholder_info(&path);
                let root_lnk = is_root && name.to_lowercase().ends_with(".lnk");
                if placeholder || root_lnk {
                    files.push(path);
                }
            }
        }
        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }
    let _ = unsafe { FindClose(handle) };
}

fn has_placeholder_info(path: &Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::CloudFilters::{CfGetPlaceholderInfo, CF_PLACEHOLDER_BASIC_INFO, CF_PLACEHOLDER_INFO_BASIC};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    let wide: Vec<u16> = path.display().to_string().encode_utf16().chain(std::iter::once(0)).collect();
    let Ok(handle) = (unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }) else {
        return false;
    };
    let mut buf = vec![0u8; std::mem::size_of::<CF_PLACEHOLDER_BASIC_INFO>() + 4096];
    let ok = unsafe { CfGetPlaceholderInfo(handle, CF_PLACEHOLDER_INFO_BASIC, buf.as_mut_ptr().cast(), buf.len() as u32, None) }.is_ok();
    let _ = unsafe { CloseHandle(handle) };
    ok
}

fn remove_empty_dirs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_empty_dirs(&path);
        }
    }
    let _ = fs::remove_dir(dir);
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => plain(a) == plain(b),
    }
}

/// A path as text for comparing: lower case, backslashes, no slash at the end.
fn plain(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(args: &[&str], exe: &str) -> Plan {
        Plan::parse(args.iter().map(OsString::from), Some(PathBuf::from(exe)))
    }

    #[test]
    fn reads_the_command_line() {
        let fresh = plan(&[], r"C:\Downloads\Lumen-Setup-1.1.0.exe");
        assert!(fresh.mode == Mode::Install && fresh.dir.is_none());

        let removing = plan(&["--uninstall"], r"C:\Downloads\Lumen-Setup-1.1.0.exe");
        assert!(removing.mode == Mode::Uninstall);

        let elsewhere = plan(&["--install-dir", r"D:\Apps\Lumen"], r"C:\Downloads\setup.exe");
        assert_eq!(elsewhere.dir.as_deref(), Some(Path::new(r"D:\Apps\Lumen")));

        let joined = plan(&[r"--install-dir=D:\Apps\Lumen"], r"C:\Downloads\setup.exe");
        assert_eq!(joined.dir.as_deref(), Some(Path::new(r"D:\Apps\Lumen")));

        let updating = plan(&["--update", "--install-dir", r"D:\Apps\Lumen"], r"C:\Temp\Lumen-Setup-1.2.0.exe");
        assert!(updating.update && updating.mode == Mode::Install);
        assert!(!fresh.update && !fresh.amoled && !updating.amoled);
        assert!(plan(&["--update", "--amoled"], r"C:\Temp\setup.exe").amoled);
        // Only an install can be an update.
        assert!(!plan(&["--update", "--uninstall"], r"C:\Temp\setup.exe").update);
    }

    #[test]
    fn the_uninstaller_copy_uninstalls_without_arguments() {
        let copy = plan(&[], r"C:\Users\me\AppData\Local\Programs\Lumen\uninstall lumen.EXE");
        assert!(copy.mode == Mode::Uninstall);
    }

    #[test]
    fn a_panel_the_start_menu_still_uses_does_not_keep_the_data() {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::FreeLibrary;
        use windows::Win32::System::LibraryLoader::LoadLibraryW;

        let data = env::temp_dir().join(format!("lumen-setup-test-{}", std::process::id()));
        let name = format!("lumen-start-test-{}.dll", std::process::id());
        let file = data.join("start").join(&name);
        fs::create_dir_all(data.join("start")).unwrap();
        fs::write(data.join("start").join("lumen-start-old.dll"), b"old").unwrap();
        // Any small library will do.
        fs::copy(Path::new(&env::var("SystemRoot").unwrap()).join(r"System32\version.dll"), &file).unwrap();
        let library = unsafe { LoadLibraryW(&HSTRING::from(file.as_path())) }.unwrap();
        assert!(fs::remove_file(&file).is_err(), "a loaded library cannot be deleted");
        remove_start_panel(&data);
        assert!(!data.join("start").exists());
        unsafe { FreeLibrary(library) }.unwrap();
        fs::remove_file(env::temp_dir().join(&name)).unwrap();
        fs::remove_dir(&data).unwrap();
    }

    /// A folder with an old app and an old uninstaller in it. The app is one that runs, and doesn't know how to quit.
    fn old_install(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir = env::temp_dir().join(format!("lumen-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (app, uninstaller) = (dir.join(APP_EXE), dir.join(UNINSTALLER_EXE));
        fs::copy(env::current_exe().unwrap(), &app).unwrap();
        fs::write(&uninstaller, b"old uninstaller").unwrap();
        (dir, app, uninstaller)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn an_open_app_is_closed_and_replaced() {
        let (dir, app, uninstaller) = old_install("open");
        fs::write(dir.join("Lumen.exe.partial"), b"left by a setup that was cut short").unwrap();
        let mut old = running::pretend::start(&app, false);
        let was_open = replace(&app, &uninstaller, |to| fs::write(to, b"new app"), false, &|_| {}).unwrap();
        assert!(was_open && !old.runs());
        assert_eq!(fs::read(&app).unwrap(), b"new app");
        assert_eq!(fs::metadata(&uninstaller).unwrap().len(), fs::metadata(env::current_exe().unwrap()).unwrap().len());
        assert_eq!(names(&dir), [APP_EXE, UNINSTALLER_EXE, "ready"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_app_that_cannot_be_written_leaves_the_old_one_open() {
        let (dir, app, uninstaller) = old_install("full");
        let mut old = running::pretend::start(&app, false);
        let full = |to: &Path| fs::write(to, b"half").and(Err(io::Error::from_raw_os_error(112)));
        let failure = replace(&app, &uninstaller, full, false, &|_| {}).unwrap_err();
        assert_eq!(failure.kind, "failed");
        assert!(old.runs());
        assert_eq!(names(&dir), [APP_EXE, UNINSTALLER_EXE, "ready"]);
        drop(old);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn both_files_are_replaced_or_neither() {
        use std::os::windows::fs::OpenOptionsExt;

        let (dir, app, uninstaller) = old_install("both");
        fs::write(&app, b"old app").unwrap();
        // Opened by a program that lets nobody move it.
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&uninstaller).unwrap();
        let new_app = |to: &Path| fs::write(to, b"new app");
        let failure = replace(&app, &uninstaller, new_app, false, &|_| {}).unwrap_err();
        assert!(failure.message.contains("nothing was changed"), "{}", failure.message);
        drop(held);
        assert_eq!(fs::read(&app).unwrap(), b"old app");
        assert_eq!(fs::read(&uninstaller).unwrap(), b"old uninstaller");
        assert_eq!(names(&dir), [APP_EXE, UNINSTALLER_EXE]);

        // The next try works.
        assert!(!replace(&app, &uninstaller, new_app, false, &|_| {}).unwrap());
        assert_eq!(fs::read(&app).unwrap(), b"new app");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn compares_paths_like_windows() {
        assert!(same_path(Path::new(r"C:\Apps\Lumen\"), Path::new("c:/apps/lumen")));
        assert!(!same_path(Path::new(r"C:\Apps\Lumen"), Path::new(r"C:\Apps\Lumen2")));
    }

    #[test]
    fn explorer_cleanup_removes_shortcuts_and_empty_dirs_but_keeps_regular_files() {
        let root = env::temp_dir().join(format!("lumen-explorer-cleanup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("empty")).unwrap();
        fs::create_dir_all(root.join("keep")).unwrap();
        fs::write(root.join("Downloads.lnk"), b"lnk").unwrap();
        fs::write(root.join("keep/mine.txt"), b"user data").unwrap();
        unregister_and_remove_placeholders(&root);
        assert!(!root.join("Downloads.lnk").exists());
        assert!(!root.join("empty").exists());
        assert!(root.join("keep/mine.txt").is_file());
        let _ = fs::remove_dir_all(&root);
    }
}
