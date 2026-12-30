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
    CreateFileW, FindClose, FindFirstFileW, FindNextFileW, SetFileAttributesW,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Search::{CSearchManager, ISearchManager, FF_INDEXCOMPLEXURLS};
use windows::Win32::UI::Shell::{
    IShellLinkW, SHChangeNotify, SHParseDisplayName, ShellExecuteW, ShellLink, SHCNE_ASSOCCHANGED,
    SHCNE_UPDATEDIR, SHCNE_UPDATEITEM, SHCNF_IDLIST, SHCNF_PATHW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_registry::CURRENT_USER;

const TRACK_KEY: &str = r"Software\Lumen\Explorer";
const NAMESPACE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Desktop\NameSpace";
const HIDE_DESKTOP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\NewStartPanel";
const DELEGATE_CLSID: &str = "{0E5AAE11-A475-4c5b-AB00-C66DE400274E}";
const SHELL_FOLDER_ATTRIBUTES: u32 = 0xF080_004D;
const FOLDER_VALUE_FLAGS: u32 = 0x228;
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

pub fn notify_dir_updated(path: &Path) {
    let wide = wide_str(&path.display().to_string());
    unsafe {
        SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, Some(wide.as_ptr().cast()), None);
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

/// Scope the provider's default rule to one phone. User exclusions take precedence.
/// Keep it while offline, and remove only the default rule when the phone is forgotten.
pub fn set_search_scope(root: &Path, enabled: bool) -> windows::core::Result<()> {
    let _com = ComGuard::init();
    let url = HSTRING::from(format!(r"file:///{}\", root.display()));
    unsafe {
        let manager: ISearchManager = CoCreateInstance(&CSearchManager, None, CLSCTX_LOCAL_SERVER)?;
        let scope = manager.GetCatalog(w!("SystemIndex"))?.GetCrawlScopeManager()?;
        if enabled {
            scope.AddDefaultScopeRule(&url, true, FF_INDEXCOMPLEXURLS.0 as u32)?;
        } else {
            scope.RemoveDefaultScopeRule(&url)?;
        }
        scope.SaveAll()
    }
}

const SEARCHES_DIR: &str = "Saved Searches";
const SEARCH_SCOPE_ATTRS: &str = "1887437183";

struct SearchDef {
    name: &'static str,
    icon_index: i32,
    kinds: &'static [&'static str],
    subpath: Option<&'static str>,
    non_recursive: bool,
    exclude_android_private: bool,
}

const SEARCH_DEFS: [SearchDef; 6] = [
    SearchDef {
        name: "Camera",
        icon_index: 52,
        kinds: &["picture", "video"],
        subpath: Some("DCIM"),
        non_recursive: false,
        exclude_android_private: false,
    },
    SearchDef {
        name: "Documents",
        icon_index: 107,
        kinds: &["document"],
        subpath: None,
        non_recursive: false,
        exclude_android_private: true,
    },
    SearchDef {
        name: "Downloads",
        icon_index: 175,
        kinds: &["item"],
        subpath: Some("Download"),
        non_recursive: true,
        exclude_android_private: false,
    },
    SearchDef {
        name: "Images",
        icon_index: 108,
        kinds: &["picture"],
        subpath: None,
        non_recursive: false,
        exclude_android_private: true,
    },
    SearchDef {
        name: "Music",
        icon_index: 103,
        kinds: &["music"],
        subpath: None,
        non_recursive: false,
        exclude_android_private: true,
    },
    SearchDef {
        name: "Videos",
        icon_index: 178,
        kinds: &["video"],
        subpath: None,
        non_recursive: false,
        exclude_android_private: true,
    },
];

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn build_search_ms(def: &SearchDef, base_scope: &str, vol_name: &str) -> String {
    let include_path = match def.subpath {
        Some(sub) => format!("{base_scope}\\{sub}"),
        None => base_scope.to_string(),
    };
    let display_name = match def.subpath {
        Some(sub) => format!("Search Results in {vol_name}\\{sub}"),
        None => format!("Search Results in {vol_name}"),
    };
    let kinds_xml: String = def
        .kinds
        .iter()
        .map(|k| format!("      <kind name=\"{k}\" />\n"))
        .collect();
    let excludes_xml = if def.exclude_android_private {
        let data = xml_escape(&format!("{base_scope}\\Android\\data"));
        let obb = xml_escape(&format!("{base_scope}\\Android\\obb"));
        format!(
            "      <exclude path=\"{data}\" attributes=\"{SEARCH_SCOPE_ATTRS}\" />\n      <exclude path=\"{obb}\" attributes=\"{SEARCH_SCOPE_ATTRS}\" />\n"
        )
    } else {
        String::new()
    };
    let non_recursive = if def.non_recursive { "true" } else { "false" };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>\n\
<persistedQuery version=\"1.0\">\n\
  <viewInfo viewMode=\"icons\" iconSize=\"256\" stackIconSize=\"0\" displayName=\"{}\" autoListFlags=\"0\">\n\
    <sortList>\n\
      <sort viewField=\"System.DateModified\" direction=\"descending\" />\n\
    </sortList>\n\
  </viewInfo>\n\
  <query>\n\
    <kindList>\n\
{kinds_xml}\
    </kindList>\n\
    <scope>\n\
      <include path=\"{}\" attributes=\"{SEARCH_SCOPE_ATTRS}\" nonRecursive=\"{non_recursive}\" />\n\
{excludes_xml}\
    </scope>\n\
  </query>\n\
  <properties>\n\
    <author Type=\"string\">PhoneDeskSync</author>\n\
  </properties>\n\
</persistedQuery>\n",
        xml_escape(&display_name),
        xml_escape(&include_path),
    )
}

/// Creates hidden `Saved Searches\*.search-ms` queries and root `.lnk` shortcuts pointing at them
/// via namespace PIDLs so Back navigation returns cleanly to the phone root.
/// Packaged sync roots scope queries via `::{clsid}\<volume>`; unpackaged delegate roots use the
/// filesystem path so Windows Search queries `SystemIndex` instead of skipping reparse-point folders.
pub fn sync_shortcuts(root_path: &Path, volume_local: &Path, namespace_clsid: &str, packaged_namespace: bool) {
    let imageres = std::env::var("SystemRoot")
        .map(|root| format!(r"{root}\System32\imageres.dll"))
        .unwrap_or_else(|_| r"C:\Windows\System32\imageres.dll".into());
    // Remove legacy shortcut name that duplicates Images.lnk.
    let _ = fs::remove_file(root_path.join("Pictures.lnk"));

    let Some(vol_name) = volume_local.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()) else {
        return;
    };
    let base_scope = if packaged_namespace {
        format!("::{namespace_clsid}\\{vol_name}")
    } else {
        volume_local.display().to_string()
    };
    let searches_dir = root_path.join(SEARCHES_DIR);
    if fs::create_dir_all(&searches_dir).is_ok() {
        let wide = wide_str(&searches_dir.display().to_string());
        let _ = unsafe { SetFileAttributesW(PCWSTR(wide.as_ptr()), FILE_ATTRIBUTE_HIDDEN) };
    }

    let _com = ComGuard::init();
    for def in &SEARCH_DEFS {
        let search_path = searches_dir.join(format!("{}.search-ms", def.name));
        let link_path = root_path.join(format!("{}.lnk", def.name));
        let required_ok = match def.subpath {
            Some(sub) => volume_local.join(sub).is_dir(),
            None => volume_local.is_dir(),
        };
        if !required_ok {
            let _ = fs::remove_file(&search_path);
            let _ = fs::remove_file(&link_path);
            continue;
        }
        let xml = build_search_ms(def, &base_scope, vol_name);
        let unchanged = fs::read_to_string(&search_path).is_ok_and(|existing| existing == xml);
        if !unchanged {
            if let Err(error) = fs::write(&search_path, xml.as_bytes()) {
                log::debug!("Could not write search query {}: {error}", search_path.display());
                continue;
            }
        }
        let parsing = format!("shell:::{namespace_clsid}\\{SEARCHES_DIR}\\{}.search-ms", def.name);
        if let Err(error) = create_search_shortcut(&link_path, &parsing, &search_path, &imageres, def.icon_index) {
            log::debug!("Could not create shortcut {}: {error}", link_path.display());
        }
    }
}

fn create_search_shortcut(
    at: &Path,
    parsing_name: &str,
    fallback_path: &Path,
    icon_dll: &str,
    icon_index: i32,
) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let wide_parse = wide_str(parsing_name);
        let mut pidl = std::ptr::null_mut();
        if SHParseDisplayName(PCWSTR(wide_parse.as_ptr()), None, &mut pidl, 0, None).is_ok() && !pidl.is_null() {
            let set_res = link.SetIDList(pidl);
            CoTaskMemFree(Some(pidl.cast()));
            if set_res.is_err() {
                link.SetPath(&HSTRING::from(fallback_path))?;
            }
        } else {
            link.SetPath(&HSTRING::from(fallback_path))?;
        }
        link.SetIconLocation(&HSTRING::from(icon_dll), icon_index)?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)?;
    }
    Ok(())
}

/// Collects Lumen-managed files before unregistering (since `CfUnregisterSyncRoot` strips placeholder tags from hydrated
/// files), unregisters the sync root so `cldflt.sys` allows deletion, then deletes only those files and empty dirs.
pub fn unregister_and_remove_placeholders(root: &Path) {
    let mut files = Vec::new();
    collect_managed_files(root, true, false, &mut files);
    let _ = unsafe { CfUnregisterSyncRoot(&HSTRING::from(root.as_os_str())) };
    for file in files {
        let _ = fs::remove_file(file);
    }
    remove_empty_dirs(root);
}

fn collect_managed_files(dir: &Path, is_root: bool, is_searches: bool, files: &mut Vec<PathBuf>) {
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
                let in_searches = is_root && name.eq_ignore_ascii_case(SEARCHES_DIR);
                collect_managed_files(&path, false, in_searches, files);
            } else {
                let state = unsafe { CfGetPlaceholderStateFromAttributeTag(data.dwFileAttributes, data.dwReserved0) };
                let placeholder = state.contains(CF_PLACEHOLDER_STATE_PLACEHOLDER)
                    || (data.dwFileAttributes & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0 | FILE_ATTRIBUTE_OFFLINE.0)) != 0
                    || has_placeholder_info(&path);
                let lower = name.to_lowercase();
                let root_lnk = is_root && lower.ends_with(".lnk");
                let search_file = is_searches && lower.ends_with(".search-ms");
                if placeholder || root_lnk || search_file {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_expected_search_ms_queries() {
        let clsid = "{BC6A83E2-73A1-4578-B584-BC6B78E5DA0A}";
        let packaged_base = format!("::{clsid}\\Internal storage");
        let videos = SEARCH_DEFS.iter().find(|d| d.name == "Videos").unwrap();
        let vxml = build_search_ms(videos, &packaged_base, "Internal storage");
        assert!(vxml.contains("viewMode=\"icons\" iconSize=\"256\""));
        assert!(vxml.contains("viewField=\"System.DateModified\" direction=\"descending\""));
        assert!(vxml.contains("<kind name=\"video\" />"));
        assert!(vxml.contains(&format!("::{clsid}\\Internal storage")));
        assert!(vxml.contains("nonRecursive=\"false\""));
        assert!(vxml.contains("Android\\data"));
        assert!(vxml.contains("Android\\obb"));
        assert!(!vxml.contains("Android\\media"));

        let camera = SEARCH_DEFS.iter().find(|d| d.name == "Camera").unwrap();
        let cxml = build_search_ms(camera, &packaged_base, "Internal storage");
        assert!(cxml.contains("<kind name=\"picture\" />"));
        assert!(cxml.contains("<kind name=\"video\" />"));
        assert!(cxml.contains(&format!("::{clsid}\\Internal storage\\DCIM")));

        let downloads = SEARCH_DEFS.iter().find(|d| d.name == "Downloads").unwrap();
        let dxml = build_search_ms(downloads, &packaged_base, "Internal storage");
        assert!(dxml.contains("<kind name=\"item\" />"));
        assert!(dxml.contains(&format!("::{clsid}\\Internal storage\\Download")));
        assert!(dxml.contains("nonRecursive=\"true\""));

        let fs_base = r"C:\Users\alice\PhoneDeskSync\Phone\Internal storage";
        let ucxml = build_search_ms(camera, fs_base, "Internal storage");
        assert!(ucxml.contains(r"C:\Users\alice\PhoneDeskSync\Phone\Internal storage\DCIM"));
        assert!(ucxml.contains("displayName=\"Search Results in Internal storage\\DCIM\""));
        let uvxml = build_search_ms(videos, fs_base, "Internal storage");
        assert!(uvxml.contains(r"C:\Users\alice\PhoneDeskSync\Phone\Internal storage\Android\data"));
        assert!(uvxml.contains(r"C:\Users\alice\PhoneDeskSync\Phone\Internal storage\Android\obb"));
    }
}
