//! Per-user HKCU Explorer Navigation Pane integration, root shortcuts, and safe placeholder cleanup.

use std::fs;
use std::path::{Path, PathBuf};

use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND};
use windows::Win32::Storage::CloudFilters::{
    CfGetPlaceholderInfo, CfGetPlaceholderStateFromAttributeTag, CfUnregisterSyncRoot,
    CF_PLACEHOLDER_BASIC_INFO, CF_PLACEHOLDER_INFO_BASIC, CF_PLACEHOLDER_STATE_PLACEHOLDER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindFirstFileW, FindNextFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    IShellLinkW, SHChangeNotify, ShellExecuteW, ShellLink, SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM,
    SHCNF_IDLIST, SHCNF_PATHW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_registry::CURRENT_USER;

const TRACK_KEY: &str = r"Software\Lumen\Explorer";
const NAMESPACE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Desktop\NameSpace";
const HIDE_DESKTOP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\NewStartPanel";
const DELEGATE_CLSID: &str = "{0E5AAE11-A475-4c5b-AB00-C66DE400274E}";
const SHELL_FOLDER_ATTRIBUTES: u32 = 0xF080_004D;
const FOLDER_VALUE_FLAGS: u32 = 0x28;
const INIT_ATTRIBUTES: u32 = 0x11;
const SORT_ORDER: u32 = 0x42;

/// Pins `root_path` into File Explorer's left navigation pane for the current user only (no admin needed).
pub fn pin_sidebar(phone_id: &str, clsid: &str, display_name: &str, root_path: &Path, icon_location: &str) -> Result<(), String> {
    let class_path = format!(r"Software\Classes\CLSID\{clsid}");
    let shell32 = std::env::var("SystemRoot")
        .map(|root| format!(r"{root}\system32\shell32.dll"))
        .unwrap_or_else(|_| r"C:\Windows\system32\shell32.dll".into());
    let target = root_path.display().to_string();

    let class = CURRENT_USER.create(&class_path).map_err(|e| e.to_string())?;
    class.set_string("", display_name).map_err(|e| e.to_string())?;
    class.set_u32("System.IsPinnedToNameSpaceTree", 1).map_err(|e| e.to_string())?;
    class.set_u32("SortOrderIndex", SORT_ORDER).map_err(|e| e.to_string())?;

    CURRENT_USER.create(format!(r"{class_path}\DefaultIcon")).map_err(|e| e.to_string())?.set_string("", icon_location).map_err(|e| e.to_string())?;
    let inproc = CURRENT_USER.create(format!(r"{class_path}\InProcServer32")).map_err(|e| e.to_string())?;
    inproc.set_string("", &shell32).map_err(|e| e.to_string())?;
    inproc.set_string("ThreadingModel", "Both").map_err(|e| e.to_string())?;

    CURRENT_USER.create(format!(r"{class_path}\Instance")).map_err(|e| e.to_string())?.set_string("CLSID", DELEGATE_CLSID).map_err(|e| e.to_string())?;
    let bag = CURRENT_USER.create(format!(r"{class_path}\Instance\InitPropertyBag")).map_err(|e| e.to_string())?;
    bag.set_u32("Attributes", INIT_ATTRIBUTES).map_err(|e| e.to_string())?;
    bag.set_string("TargetFolderPath", &target).map_err(|e| e.to_string())?;

    let folder = CURRENT_USER.create(format!(r"{class_path}\ShellFolder")).map_err(|e| e.to_string())?;
    folder.set_u32("Attributes", SHELL_FOLDER_ATTRIBUTES).map_err(|e| e.to_string())?;
    folder.set_u32("FolderValueFlags", FOLDER_VALUE_FLAGS).map_err(|e| e.to_string())?;

    CURRENT_USER.create(format!(r"{NAMESPACE_KEY}\{clsid}")).map_err(|e| e.to_string())?.set_string("", display_name).map_err(|e| e.to_string())?;
    CURRENT_USER.create(HIDE_DESKTOP_KEY).map_err(|e| e.to_string())?.set_u32(clsid, 1).map_err(|e| e.to_string())?;

    let tracked = CURRENT_USER.create(format!(r"{TRACK_KEY}\{phone_id}")).map_err(|e| e.to_string())?;
    tracked.set_string("Clsid", clsid).map_err(|e| e.to_string())?;
    tracked.set_string("Path", &target).map_err(|e| e.to_string())?;

    notify_shell();
    Ok(())
}

/// Updates the phone's Explorer sidebar icon and asks Shell to refresh it immediately.
pub fn set_sidebar_icon(clsid: &str, icon_location: &str, root_path: &Path) -> Result<(), String> {
    let icon_key = format!(r"Software\Classes\CLSID\{clsid}\DefaultIcon");
    CURRENT_USER.create(&icon_key).map_err(|e| e.to_string())?.set_string("", icon_location).map_err(|e| e.to_string())?;
    notify_shell_item(root_path);
    Ok(())
}

/// Opens the phone's navigation pane namespace item (or a subfolder inside it) directly via `shell:::{clsid}\...`.
pub fn open_sidebar(clsid: &str, subpath: &[String]) -> Result<(), String> {
    let target = super::sidebar_target(clsid, subpath);
    let opened = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(&target), None, None, SW_SHOWNORMAL) };
    if opened.0 as isize > 32 {
        return Ok(());
    }
    std::process::Command::new("explorer.exe")
        .arg(&target)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Removes the phone's Explorer sidebar entry and tracking metadata.
pub fn unpin_sidebar(phone_id: &str, clsid: &str) {
    remove_tree(&format!(r"{NAMESPACE_KEY}\{clsid}"));
    if let Ok(hide) = CURRENT_USER.open(HIDE_DESKTOP_KEY) {
        let _ = hide.remove_value(clsid);
    }
    remove_tree(&format!(r"Software\Classes\CLSID\{clsid}"));
    remove_tree(&format!(r"{TRACK_KEY}\{phone_id}"));
    remove_if_empty(TRACK_KEY);
    remove_if_empty(r"Software\Lumen");
    notify_shell();
}

/// Lists all Explorer roots previously registered by Lumen: `(phone_id, clsid, path)`.
pub fn tracked_roots() -> Vec<(String, String, PathBuf)> {
    let Ok(key) = CURRENT_USER.open(TRACK_KEY) else { return Vec::new() };
    let Ok(names) = key.keys() else { return Vec::new() };
    let mut out = Vec::new();
    for phone_id in names {
        let Ok(entry) = key.open(&phone_id) else { continue };
        let (Ok(clsid), Ok(path)) = (entry.get_string("Clsid"), entry.get_string("Path")) else { continue };
        out.push((phone_id, clsid, PathBuf::from(path)));
    }
    out
}

fn remove_tree(path: &str) {
    match CURRENT_USER.remove_tree(path) {
        Ok(()) => {}
        Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() => {}
        Err(error) => log::warn!("Could not remove HKCU\\{path}: {error}"),
    }
}

fn remove_if_empty(path: &str) {
    let empty = CURRENT_USER
        .open(path)
        .and_then(|key| Ok(key.keys()?.next().is_none() && key.values()?.next().is_none()))
        .unwrap_or(false);
    if empty {
        remove_tree(path);
    }
}

fn notify_shell() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

pub fn notify_shell_item(path: &Path) {
    let wide = wide_str(&path.display().to_string());
    unsafe {
        SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(wide.as_ptr().cast()), None);
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

struct ComGuard(bool);

impl ComGuard {
    fn init() -> ComGuard {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        ComGuard(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Creates standard `.lnk` shortcuts at the sync root pointing into the phone's primary storage folder.
pub fn sync_shortcuts(root_path: &Path, volume_local: &Path, existing_top_folders: &[String]) {
    const SHORTCUTS: [(&str, &str, &str, i32); 6] = [
        ("Camera", "DCIM", r"DCIM\Camera", -113),
        ("Documents", "Documents", "Documents", -112),
        ("Downloads", "Download", "Download", -184),
        ("Music", "Music", "Music", -108),
        ("Pictures", "Pictures", "Pictures", -113),
        ("Videos", "Movies", "Movies", -189),
    ];
    let imageres = std::env::var("SystemRoot")
        .map(|root| format!(r"{root}\System32\imageres.dll"))
        .unwrap_or_else(|_| r"C:\Windows\System32\imageres.dll".into());
    let _com = ComGuard::init();
    for (label, top_folder, subpath, icon_index) in SHORTCUTS {
        let present = existing_top_folders.iter().any(|name| name.eq_ignore_ascii_case(top_folder));
        let link_path = root_path.join(format!("{label}.lnk"));
        if !present {
            continue;
        }
        let target = volume_local.join(subpath);
        if let Err(error) = create_shortcut(&link_path, &target, &imageres, icon_index) {
            log::debug!("Could not create shortcut {}: {error}", link_path.display());
        }
    }
}

fn create_shortcut(at: &Path, target: &Path, icon_dll: &str, icon_index: i32) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target))?;
        link.SetIconLocation(&HSTRING::from(icon_dll), icon_index)?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)?;
    }
    Ok(())
}

/// Collects Lumen-managed files before unregistering (since `CfUnregisterSyncRoot` strips placeholder tags from hydrated
/// files), unregisters the sync root so `cldflt.sys` allows deletion, then deletes only those files and empty dirs.
pub fn unregister_and_remove_placeholders(root: &Path) {
    let mut files = Vec::new();
    collect_managed_files(root, true, &mut files);
    let _ = unsafe { CfUnregisterSyncRoot(&HSTRING::from(root.as_os_str())) };
    for file in files {
        let _ = fs::remove_file(file);
    }
    remove_empty_dirs(root);
}

fn collect_managed_files(dir: &Path, is_root: bool, files: &mut Vec<PathBuf>) {
    let pattern = wide_str(&format!(r"{}\*", dir.display()));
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
    let wide = wide_str(&path.display().to_string());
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

fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
