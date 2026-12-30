//! Native Windows 11 File Explorer address-bar status UI (`IStorageProviderStatusUISource`).
//! Active only when PhoneDeskSync runs with MSIX Package Identity (full Store package or signed sparse package).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;

use jiff::tz::TimeZone;
use jiff::Timestamp;
use windows::core::{
    implement, Array, IInspectable, IUnknown, Interface, Ref, Result as WinResult, GUID, HSTRING,
};
use windows::Foundation::{
    DateTime, IPropertyValue, IPropertyValue_Impl, IReference, Point,
    PropertyType, Rect, Size, TimeSpan, TypedEventHandler, Uri,
};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Storage::Provider::{
    IStorageProviderStatusUISource, IStorageProviderStatusUISourceFactory,
    IStorageProviderStatusUISourceFactory_Impl, IStorageProviderStatusUISource_Impl,
    IStorageProviderUICommand, IStorageProviderUICommand_Impl, StorageProviderHardlinkPolicy,
    StorageProviderHydrationPolicy, StorageProviderHydrationPolicyModifier,
    StorageProviderInSyncPolicy, StorageProviderMoreInfoUI, StorageProviderPopulationPolicy,
    StorageProviderProtectionMode, StorageProviderQuotaUI, StorageProviderState,
    StorageProviderStatusUI, StorageProviderSyncRootInfo, StorageProviderSyncRootManager,
    StorageProviderUICommandState,
};
use windows::Storage::StorageFolder;
use windows::UI::Color;
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, CLASS_E_NOAGGREGATION, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS,
    E_NOTIMPL, E_POINTER, HANDLE, HLOCAL, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::System::Com::{
    CoRegisterClassObject, CoRevokeClassObject, IClassFactory, IClassFactory_Impl,
    CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcessToken, SetEvent, WaitForSingleObject, INFINITE,
};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
use windows_collections::{
    IIterable, IIterable_Impl, IIterator, IIterator_Impl, IVector, IVectorView, IVectorView_Impl,
    IVector_Impl,
};
use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

use super::icon::StatusSvgs;
use super::thumb::{ThumbRegistry, ThumbnailClassFactory, THUMBNAIL_PROVIDER_CLSID};
use super::{format_quota_label, parse_phone_id_from_sync_root_id, ExplorerAction, PhoneSpec};

const E_BOUNDS: windows::core::HRESULT = windows::core::HRESULT(0x8000_000Bu32 as i32);

/// COM CLSID registered under `windows.cloudFiles/StorageProviderStatusUISourceFactory` in `AppxManifest.xml`.
pub const STATUS_UI_FACTORY_CLSID: GUID = GUID::from_u128(0x7c9e4a21_8b3f_4d56_9e12_6a8f3c2d1e45);

const SYNC_ROOT_MANAGER_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";

/// True when the current process runs with an MSIX Package Identity (full or sparse package).
pub fn has_package_identity() -> bool {
    let mut len = 0u32;
    let err = unsafe { GetCurrentPackageFullName(&mut len, None) };
    err == ERROR_INSUFFICIENT_BUFFER || err == ERROR_SUCCESS
}

/// Returns the current Windows user's SID string (e.g. `S-1-5-21-...-1001`).
pub fn current_user_sid() -> Result<String, String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(|e| format!("OpenProcessToken: {e}"))?;
    let result = (|| {
        let mut needed = 0u32;
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
        if needed == 0 {
            return Err("GetTokenInformation returned empty size".to_string());
        }
        let mut buf = vec![0u8; needed as usize];
        unsafe {
            GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), needed, &mut needed)
        }
        .map_err(|e| format!("GetTokenInformation: {e}"))?;
        let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
        let mut sid_ptr = windows::core::PWSTR::null();
        unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_ptr) }
            .map_err(|e| format!("ConvertSidToStringSidW: {e}"))?;
        let sid = unsafe { sid_ptr.to_string() }.map_err(|e| format!("SID UTF-16 decode: {e}"));
        unsafe {
            let _ = LocalFree(Some(HLOCAL(sid_ptr.0.cast())));
        }
        sid
    })();
    unsafe {
        let _ = CloseHandle(token);
    }
    result
}

/// Registers a phone sync root through `StorageProviderSyncRootManager` (requires Package Identity).
pub fn register_packaged_sync_root(
    phone: &PhoneSpec,
    root: &Path,
    display_name: &str,
    icon_location: &str,
) -> Result<String, String> {
    let sid = current_user_sid()?;
    let id = super::sync_root_id(&sid, &phone.id);
    let folder = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(root.as_os_str()))
        .map_err(|e| format!("GetFolderFromPathAsync: {e}"))?
        .join()
        .map_err(|e| format!("GetFolderFromPathAsync join: {e}"))?;
    let info = StorageProviderSyncRootInfo::new().map_err(|e| format!("StorageProviderSyncRootInfo: {e}"))?;
    info.SetId(&HSTRING::from(&id)).map_err(|e| e.to_string())?;
    info.SetPath(&folder).map_err(|e| e.to_string())?;
    info.SetDisplayNameResource(&HSTRING::from(display_name)).map_err(|e| e.to_string())?;
    info.SetIconResource(&HSTRING::from(icon_location)).map_err(|e| e.to_string())?;
    info.SetHydrationPolicy(StorageProviderHydrationPolicy::Full).map_err(|e| e.to_string())?;
    info.SetHydrationPolicyModifier(StorageProviderHydrationPolicyModifier::AutoDehydrationAllowed)
        .map_err(|e| e.to_string())?;
    info.SetPopulationPolicy(StorageProviderPopulationPolicy::AlwaysFull).map_err(|e| e.to_string())?;
    info.SetInSyncPolicy(
        StorageProviderInSyncPolicy::FileCreationTime | StorageProviderInSyncPolicy::FileLastWriteTime,
    )
    .map_err(|e| e.to_string())?;
    info.SetHardlinkPolicy(StorageProviderHardlinkPolicy::None).map_err(|e| e.to_string())?;
    info.SetShowSiblingsAsGroup(false).map_err(|e| e.to_string())?;
    info.SetVersion(&HSTRING::from(env!("CARGO_PKG_VERSION"))).map_err(|e| e.to_string())?;
    info.SetAllowPinning(true).map_err(|e| e.to_string())?;
    info.SetProtectionMode(StorageProviderProtectionMode::Personal).map_err(|e| e.to_string())?;
    let context = CryptographicBuffer::CreateFromByteArray(phone.id.as_bytes()).map_err(|e| e.to_string())?;
    info.SetContext(&context).map_err(|e| e.to_string())?;
    StorageProviderSyncRootManager::Register(&info).map_err(|e| format!("StorageProviderSyncRootManager::Register: {e}"))?;
    Ok(id)
}

/// Unregisters a packaged sync root ID from Windows.
pub fn unregister_packaged_sync_root(sync_root_id: &str) {
    if let Err(err) = StorageProviderSyncRootManager::Unregister(&HSTRING::from(sync_root_id)) {
        log::debug!("StorageProviderSyncRootManager::Unregister({sync_root_id}) failed: {err}");
    }
}

/// Looks up the Shell `NamespaceCLSID` created by Windows for a registered packaged sync root.
pub fn namespace_clsid_for(sync_root_id: &str) -> Option<String> {
    let key = LOCAL_MACHINE.open(format!(r"{SYNC_ROOT_MANAGER_KEY}\{sync_root_id}")).ok()?;
    key.get_string("NamespaceCLSID").ok().filter(|s| !s.is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub name: String,
    pub online: bool,
    pub storage: bool,
    pub battery: Option<u8>,
    pub storage_used: Option<u64>,
    pub storage_total: Option<u64>,
    pub ringing: bool,
    pub last_sync: Option<SystemTime>,
    pub status_svgs: Option<StatusSvgs>,
}

impl StatusSnapshot {
    pub fn from_spec(spec: &PhoneSpec, last_sync: Option<SystemTime>, status_svgs: Option<StatusSvgs>) -> Self {
        Self {
            name: if spec.name.trim().is_empty() { "Phone".into() } else { spec.name.clone() },
            online: spec.online,
            storage: spec.storage,
            battery: spec.battery,
            storage_used: spec.storage_used,
            storage_total: spec.storage_total,
            ringing: spec.ringing,
            last_sync,
            status_svgs,
        }
    }
}

#[derive(Clone)]
struct SendHandler(TypedEventHandler<IStorageProviderStatusUISource, IInspectable>);

// SAFETY: `StatusUiServer` registers in MTA and WinRT event handlers from Explorer are agile/free-threaded;
// callbacks are only invoked outside locks.
unsafe impl Send for SendHandler {}
unsafe impl Sync for SendHandler {}

struct ListenerSet {
    next_token: AtomicI64,
    handlers: Mutex<HashMap<i64, SendHandler>>,
}

struct StatusSourceState {
    phone_id: String,
    registry: Arc<StatusRegistry>,
    listeners: Arc<ListenerSet>,
    /// Strong handle back to the live COM object only while Explorer holds a ref.
    com_source: Mutex<windows::core::Weak<IStorageProviderStatusUISource>>,
}

const STATIC_SVGS: [(&str, &str); 11] = [
    (
        "status-linked.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="7" fill="#16A34A"/><path d="M4.8 8.2L7 10.4L11.4 5.8" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"##,
    ),
    (
        "status-warning.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="7" fill="#D97706"/><path d="M8 4.4V8.6" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round"/><circle cx="8" cy="11.4" r="1" fill="#FFFFFF"/></svg>"##,
    ),
    (
        "status-offline.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="7" fill="#DC2626"/><path d="M5.5 5.5L10.5 10.5M10.5 5.5L5.5 10.5" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round"/></svg>"##,
    ),
    (
        "icon-open.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="4" y="1.5" width="8" height="13" rx="1.8" stroke="#F59E0B" stroke-width="1.5"/><circle cx="8" cy="12" r="0.8" fill="#F59E0B"/></svg>"##,
    ),
    (
        "icon-photos-dark.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="#F3F4F6" stroke-width="1.3"/><circle cx="5.5" cy="6" r="1.2" fill="#F3F4F6"/><path d="M2.5 11.5L6.2 8.2L9.1 10.7L11.1 9L13.5 11.5" stroke="#F3F4F6" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"##,
    ),
    (
        "icon-photos-light.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="#1F2937" stroke-width="1.3"/><circle cx="5.5" cy="6" r="1.2" fill="#1F2937"/><path d="M2.5 11.5L6.2 8.2L9.1 10.7L11.1 9L13.5 11.5" stroke="#1F2937" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>"##,
    ),
    (
        "icon-ring-dark.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2C5.8 2 4.2 3.7 4.2 5.9V8.8L2.8 10.8H13.2L11.8 8.8V5.9C11.8 3.7 10.2 2 8 2Z" stroke="#F3F4F6" stroke-width="1.3" stroke-linejoin="round"/><path d="M6.5 12.2C6.8 13.1 7.3 13.6 8 13.6C8.7 13.6 9.2 13.1 9.5 12.2" stroke="#F3F4F6" stroke-width="1.3" stroke-linecap="round"/></svg>"##,
    ),
    (
        "icon-ring-light.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2C5.8 2 4.2 3.7 4.2 5.9V8.8L2.8 10.8H13.2L11.8 8.8V5.9C11.8 3.7 10.2 2 8 2Z" stroke="#1F2937" stroke-width="1.3" stroke-linejoin="round"/><path d="M6.5 12.2C6.8 13.1 7.3 13.6 8 13.6C8.7 13.6 9.2 13.1 9.5 12.2" stroke="#1F2937" stroke-width="1.3" stroke-linecap="round"/></svg>"##,
    ),
    (
        "icon-ringing.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><path d="M8 2.4C6 2.4 4.6 3.9 4.6 5.9V8.6L3.4 10.4H12.6L11.4 8.6V5.9C11.4 3.9 10 2.4 8 2.4Z" fill="#F59E0B" stroke="#F59E0B" stroke-width="1.2" stroke-linejoin="round"/><path d="M6.7 11.9C6.9 12.7 7.4 13.2 8 13.2C8.6 13.2 9.1 12.7 9.3 11.9" stroke="#F59E0B" stroke-width="1.3" stroke-linecap="round"/><path d="M2.2 4.3C1.4 5.4 1.4 7 2.2 8.1M13.8 4.3C14.6 5.4 14.6 7 13.8 8.1" stroke="#F59E0B" stroke-width="1.3" stroke-linecap="round"/></svg>"##,
    ),
    (
        "icon-settings-dark.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="2.2" stroke="#F3F4F6" stroke-width="1.3"/><path d="M8 2.2V3.6M8 12.4V13.8M2.2 8H3.6M12.4 8H13.8M3.9 3.9L4.9 4.9M11.1 11.1L12.1 12.1M12.1 3.9L11.1 4.9M4.9 11.1L3.9 12.1" stroke="#F3F4F6" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="8" r="4.6" stroke="#F3F4F6" stroke-width="1.1"/></svg>"##,
    ),
    (
        "icon-settings-light.svg",
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none"><circle cx="8" cy="8" r="2.2" stroke="#1F2937" stroke-width="1.3"/><path d="M8 2.2V3.6M8 12.4V13.8M2.2 8H3.6M12.4 8H13.8M3.9 3.9L4.9 4.9M11.1 11.1L12.1 12.1M12.1 3.9L11.1 4.9M4.9 11.1L3.9 12.1" stroke="#1F2937" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="8" r="4.6" stroke="#1F2937" stroke-width="1.1"/></svg>"##,
    ),
];

/// Writes the small static Explorer status/command SVGs into `dir` when missing or stale.
pub fn write_static_assets(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create static asset dir {}: {e}", dir.display()))?;
    for (name, body) in STATIC_SVGS {
        let target = dir.join(name);
        let current = std::fs::read_to_string(&target).ok();
        if current.as_deref() == Some(body) {
            continue;
        }
        let tmp = dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, body.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        if let Err(err) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("rename {} -> {}: {err}", tmp.display(), target.display()));
        }
    }
    Ok(())
}

pub struct StatusRegistry {
    on_action: Arc<dyn Fn(ExplorerAction) + Send + Sync>,
    assets_dir: Option<std::path::PathBuf>,
    snapshots: Mutex<HashMap<String, StatusSnapshot>>,
    sources: Mutex<HashMap<String, Vec<Weak<StatusSourceState>>>>,
}

impl StatusRegistry {
    pub fn new(on_action: Arc<dyn Fn(ExplorerAction) + Send + Sync>, assets_dir: Option<std::path::PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            on_action,
            assets_dir,
            snapshots: Mutex::new(HashMap::new()),
            sources: Mutex::new(HashMap::new()),
        })
    }

    fn asset_uri(&self, file_name: &str) -> String {
        if let Some(dir) = &self.assets_dir {
            let path = dir.join(file_name);
            if path.is_file() {
                return path_to_file_uri(&path);
            }
        }
        asset_uri(file_name)
    }

    pub fn update(&self, phone_id: &str, snapshot: StatusSnapshot) {
        let changed = {
            let mut map = self.snapshots.lock().unwrap();
            match map.get(phone_id) {
                Some(prev) if prev == &snapshot => false,
                _ => {
                    map.insert(phone_id.to_string(), snapshot);
                    true
                }
            }
        };
        if !changed {
            return;
        }
        self.notify_phone(phone_id);
    }

    pub fn set_last_sync(&self, phone_id: &str, at: SystemTime) {
        let updated = {
            let mut map = self.snapshots.lock().unwrap();
            let Some(entry) = map.get_mut(phone_id) else { return };
            entry.last_sync = Some(at);
            true
        };
        if updated {
            self.notify_phone(phone_id);
        }
    }

    pub fn remove(&self, phone_id: &str) {
        self.snapshots.lock().unwrap().remove(phone_id);
        self.sources.lock().unwrap().remove(phone_id);
    }

    fn snapshot(&self, phone_id: &str) -> StatusSnapshot {
        self.snapshots
            .lock()
            .unwrap()
            .get(phone_id)
            .cloned()
            .unwrap_or_else(|| StatusSnapshot {
                name: "Phone".into(),
                online: false,
                storage: false,
                battery: None,
                storage_used: None,
                storage_total: None,
                ringing: false,
                last_sync: None,
                status_svgs: None,
            })
    }

    fn notify_phone(&self, phone_id: &str) {
        let targets: Vec<(IStorageProviderStatusUISource, Vec<SendHandler>)> = {
            let mut sources = self.sources.lock().unwrap();
            let Some(list) = sources.get_mut(phone_id) else { return };
            list.retain(|weak| weak.strong_count() > 0);
            list.iter()
                .filter_map(|weak| {
                    let state = weak.upgrade()?;
                    let source = state.com_source.lock().unwrap().upgrade()?;
                    let handlers: Vec<_> = state.listeners.handlers.lock().unwrap().values().cloned().collect();
                    (!handlers.is_empty()).then_some((source, handlers))
                })
                .collect()
        };
        for (source, handlers) in targets {
            for handler in handlers {
                let _ = handler.0.Invoke(&source, None);
            }
        }
    }

    fn register_source(self: &Arc<Self>, phone_id: String) -> IStorageProviderStatusUISource {
        let state = Arc::new(StatusSourceState {
            phone_id: phone_id.clone(),
            registry: Arc::clone(self),
            listeners: Arc::new(ListenerSet {
                next_token: AtomicI64::new(1),
                handlers: Mutex::new(HashMap::new()),
            }),
            com_source: Mutex::new(windows::core::Weak::new()),
        });
        let iface: IStorageProviderStatusUISource = StatusUISource { state: Arc::clone(&state) }.into();
        if let Ok(weak) = iface.downgrade() {
            *state.com_source.lock().unwrap() = weak;
        }
        self.sources.lock().unwrap().entry(phone_id).or_default().push(Arc::downgrade(&state));
        iface
    }
}

fn path_to_file_uri(path: &Path) -> String {
    let raw = path.display().to_string();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let mut uri = String::from("file:///");
    for ch in stripped.chars() {
        match ch {
            '\\' => uri.push('/'),
            ' ' => uri.push_str("%20"),
            '%' => uri.push_str("%25"),
            '#' => uri.push_str("%23"),
            '?' => uri.push_str("%3F"),
            _ => uri.push(ch),
        }
    }
    uri
}

fn asset_uri(file_name: &str) -> String {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("Assets")))
        .unwrap_or_else(|| std::path::PathBuf::from("Assets"));
    path_to_file_uri(&dir.join(file_name))
}

fn is_light_theme() -> bool {
    CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_u32("AppsUseLightTheme"))
        .is_ok_and(|v| v == 1)
}

// WinRT Metadata-Based Marshaling expects the closed generic name `IReference`1<Windows.UI.Color>`,
// whereas `windows 0.62` sets `IReference<T>::NAME` to the unparameterized `"Windows.Foundation.IReference"`.
#[repr(transparent)]
#[derive(Clone, Debug, Eq, PartialEq)]
struct IColorReference(IUnknown);

unsafe impl Interface for IColorReference {
    type Vtable = IColorReference_Vtbl;
    const IID: GUID = <IReference<Color> as Interface>::IID;
}

impl windows::core::RuntimeName for IColorReference {
    const NAME: &'static str = "Windows.Foundation.IReference`1<Windows.UI.Color>";
}

#[allow(non_camel_case_types, non_snake_case)]
trait IColorReference_Impl: IPropertyValue_Impl {
    fn Value(&self) -> WinResult<Color>;
}

#[repr(C)]
#[allow(non_camel_case_types, non_snake_case)]
struct IColorReference_Vtbl {
    base__: windows::core::IInspectable_Vtbl,
    Value: unsafe extern "system" fn(*mut core::ffi::c_void, *mut Color) -> windows::core::HRESULT,
}

impl IColorReference_Vtbl {
    const fn new<Identity: IColorReference_Impl, const OFFSET: isize>() -> Self {
        #[allow(non_snake_case)]
        unsafe extern "system" fn Value<Identity: IColorReference_Impl, const OFFSET: isize>(
            this: *mut core::ffi::c_void,
            result__: *mut Color,
        ) -> windows::core::HRESULT {
            unsafe {
                let this: &Identity = &*((this as *const *const ()).offset(OFFSET) as *const Identity);
                match IColorReference_Impl::Value(this) {
                    Ok(ok__) => {
                        result__.write(ok__);
                        windows::core::HRESULT(0)
                    }
                    Err(err) => err.into(),
                }
            }
        }
        Self {
            base__: windows::core::IInspectable_Vtbl::new::<Identity, IColorReference, OFFSET>(),
            Value: Value::<Identity, OFFSET>,
        }
    }

    fn matches(iid: &GUID) -> bool {
        iid == &<IColorReference as Interface>::IID
    }
}

#[implement(IColorReference, IPropertyValue)]
struct ColorRef(Color);

impl IColorReference_Impl for ColorRef_Impl {
    fn Value(&self) -> WinResult<Color> {
        Ok(self.0)
    }
}

fn box_color(color: Color) -> WinResult<IReference<Color>> {
    let iface: IColorReference = ColorRef(color).into();
    iface.cast()
}

impl IPropertyValue_Impl for ColorRef_Impl {
    fn Type(&self) -> WinResult<PropertyType> {
        Ok(PropertyType::OtherType)
    }
    fn IsNumericScalar(&self) -> WinResult<bool> {
        Ok(false)
    }
    fn GetUInt8(&self) -> WinResult<u8> { Err(E_NOTIMPL.into()) }
    fn GetInt16(&self) -> WinResult<i16> { Err(E_NOTIMPL.into()) }
    fn GetUInt16(&self) -> WinResult<u16> { Err(E_NOTIMPL.into()) }
    fn GetInt32(&self) -> WinResult<i32> { Err(E_NOTIMPL.into()) }
    fn GetUInt32(&self) -> WinResult<u32> { Err(E_NOTIMPL.into()) }
    fn GetInt64(&self) -> WinResult<i64> { Err(E_NOTIMPL.into()) }
    fn GetUInt64(&self) -> WinResult<u64> { Err(E_NOTIMPL.into()) }
    fn GetSingle(&self) -> WinResult<f32> { Err(E_NOTIMPL.into()) }
    fn GetDouble(&self) -> WinResult<f64> { Err(E_NOTIMPL.into()) }
    fn GetChar16(&self) -> WinResult<u16> { Err(E_NOTIMPL.into()) }
    fn GetBoolean(&self) -> WinResult<bool> { Err(E_NOTIMPL.into()) }
    fn GetString(&self) -> WinResult<HSTRING> { Err(E_NOTIMPL.into()) }
    fn GetGuid(&self) -> WinResult<GUID> { Err(E_NOTIMPL.into()) }
    fn GetDateTime(&self) -> WinResult<DateTime> { Err(E_NOTIMPL.into()) }
    fn GetTimeSpan(&self) -> WinResult<TimeSpan> { Err(E_NOTIMPL.into()) }
    fn GetPoint(&self) -> WinResult<Point> { Err(E_NOTIMPL.into()) }
    fn GetSize(&self) -> WinResult<Size> { Err(E_NOTIMPL.into()) }
    fn GetRect(&self) -> WinResult<Rect> { Err(E_NOTIMPL.into()) }
    fn GetUInt8Array(&self, _value: &mut Array<u8>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetInt16Array(&self, _value: &mut Array<i16>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetUInt16Array(&self, _value: &mut Array<u16>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetInt32Array(&self, _value: &mut Array<i32>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetUInt32Array(&self, _value: &mut Array<u32>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetInt64Array(&self, _value: &mut Array<i64>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetUInt64Array(&self, _value: &mut Array<u64>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetSingleArray(&self, _value: &mut Array<f32>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetDoubleArray(&self, _value: &mut Array<f64>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetChar16Array(&self, _value: &mut Array<u16>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetBooleanArray(&self, _value: &mut Array<bool>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetStringArray(&self, _value: &mut Array<HSTRING>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetInspectableArray(&self, _value: &mut Array<IInspectable>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetGuidArray(&self, _value: &mut Array<GUID>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetDateTimeArray(&self, _value: &mut Array<DateTime>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetTimeSpanArray(&self, _value: &mut Array<TimeSpan>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetPointArray(&self, _value: &mut Array<Point>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetSizeArray(&self, _value: &mut Array<Size>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
    fn GetRectArray(&self, _value: &mut Array<Rect>) -> WinResult<()> { Err(E_NOTIMPL.into()) }
}

#[implement(IIterator<IStorageProviderUICommand>)]
struct CommandIterator {
    items: Vec<IStorageProviderUICommand>,
    index: Mutex<usize>,
}

impl IIterator_Impl<IStorageProviderUICommand> for CommandIterator_Impl {
    fn Current(&self) -> WinResult<IStorageProviderUICommand> {
        let idx = *self.index.lock().unwrap();
        self.items.get(idx).cloned().ok_or_else(|| E_BOUNDS.into())
    }
    fn HasCurrent(&self) -> WinResult<bool> {
        Ok(*self.index.lock().unwrap() < self.items.len())
    }
    fn MoveNext(&self) -> WinResult<bool> {
        let mut idx = self.index.lock().unwrap();
        if *idx < self.items.len() {
            *idx += 1;
        }
        Ok(*idx < self.items.len())
    }
    fn GetMany(&self, items: &mut [Option<IStorageProviderUICommand>]) -> WinResult<u32> {
        let mut idx = self.index.lock().unwrap();
        let mut copied = 0usize;
        for slot in items.iter_mut() {
            let Some(item) = self.items.get(*idx) else { break };
            *slot = Some(item.clone());
            *idx += 1;
            copied += 1;
        }
        Ok(copied as u32)
    }
}

#[implement(IVectorView<IStorageProviderUICommand>, IIterable<IStorageProviderUICommand>)]
struct CommandVectorView(Vec<IStorageProviderUICommand>);

impl IIterable_Impl<IStorageProviderUICommand> for CommandVectorView_Impl {
    fn First(&self) -> WinResult<IIterator<IStorageProviderUICommand>> {
        Ok(CommandIterator { items: self.0.clone(), index: Mutex::new(0) }.into())
    }
}

impl IVectorView_Impl<IStorageProviderUICommand> for CommandVectorView_Impl {
    fn GetAt(&self, index: u32) -> WinResult<IStorageProviderUICommand> {
        self.0.get(index as usize).cloned().ok_or_else(|| E_BOUNDS.into())
    }
    fn Size(&self) -> WinResult<u32> {
        Ok(self.0.len() as u32)
    }
    fn IndexOf(&self, value: Ref<IStorageProviderUICommand>, index: &mut u32) -> WinResult<bool> {
        let Ok(target) = value.ok() else { return Ok(false) };
        if let Some(pos) = self.0.iter().position(|item| item == target) {
            *index = pos as u32;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn GetMany(&self, start: u32, items: &mut [Option<IStorageProviderUICommand>]) -> WinResult<u32> {
        let mut copied = 0usize;
        for (offset, slot) in items.iter_mut().enumerate() {
            let Some(item) = self.0.get(start as usize + offset) else { break };
            *slot = Some(item.clone());
            copied += 1;
        }
        Ok(copied as u32)
    }
}

#[implement(IVector<IStorageProviderUICommand>, IIterable<IStorageProviderUICommand>)]
struct CommandVector(Mutex<Vec<IStorageProviderUICommand>>);

impl IIterable_Impl<IStorageProviderUICommand> for CommandVector_Impl {
    fn First(&self) -> WinResult<IIterator<IStorageProviderUICommand>> {
        Ok(CommandIterator { items: self.0.lock().unwrap().clone(), index: Mutex::new(0) }.into())
    }
}

impl IVector_Impl<IStorageProviderUICommand> for CommandVector_Impl {
    fn GetAt(&self, index: u32) -> WinResult<IStorageProviderUICommand> {
        self.0.lock().unwrap().get(index as usize).cloned().ok_or_else(|| E_BOUNDS.into())
    }
    fn Size(&self) -> WinResult<u32> {
        Ok(self.0.lock().unwrap().len() as u32)
    }
    fn GetView(&self) -> WinResult<IVectorView<IStorageProviderUICommand>> {
        Ok(CommandVectorView(self.0.lock().unwrap().clone()).into())
    }
    fn IndexOf(&self, value: Ref<IStorageProviderUICommand>, index: &mut u32) -> WinResult<bool> {
        let Ok(target) = value.ok() else { return Ok(false) };
        if let Some(pos) = self.0.lock().unwrap().iter().position(|item| item == target) {
            *index = pos as u32;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn SetAt(&self, index: u32, value: Ref<IStorageProviderUICommand>) -> WinResult<()> {
        let item = value.ok()?.clone();
        let mut items = self.0.lock().unwrap();
        let slot = items.get_mut(index as usize).ok_or_else(|| windows::core::Error::from(E_BOUNDS))?;
        *slot = item;
        Ok(())
    }
    fn InsertAt(&self, index: u32, value: Ref<IStorageProviderUICommand>) -> WinResult<()> {
        let item = value.ok()?.clone();
        let mut items = self.0.lock().unwrap();
        if index as usize > items.len() {
            return Err(E_BOUNDS.into());
        }
        items.insert(index as usize, item);
        Ok(())
    }
    fn RemoveAt(&self, index: u32) -> WinResult<()> {
        let mut items = self.0.lock().unwrap();
        if index as usize >= items.len() {
            return Err(E_BOUNDS.into());
        }
        items.remove(index as usize);
        Ok(())
    }
    fn Append(&self, value: Ref<IStorageProviderUICommand>) -> WinResult<()> {
        let item = value.ok()?.clone();
        self.0.lock().unwrap().push(item);
        Ok(())
    }
    fn RemoveAtEnd(&self) -> WinResult<()> {
        self.0.lock().unwrap().pop().map(|_| ()).ok_or_else(|| E_BOUNDS.into())
    }
    fn Clear(&self) -> WinResult<()> {
        self.0.lock().unwrap().clear();
        Ok(())
    }
    fn GetMany(&self, start: u32, items: &mut [Option<IStorageProviderUICommand>]) -> WinResult<u32> {
        let list = self.0.lock().unwrap();
        let mut copied = 0usize;
        for (offset, slot) in items.iter_mut().enumerate() {
            let Some(item) = list.get(start as usize + offset) else { break };
            *slot = Some(item.clone());
            copied += 1;
        }
        Ok(copied as u32)
    }
    fn ReplaceAll(&self, items: &[Option<IStorageProviderUICommand>]) -> WinResult<()> {
        let mut list = self.0.lock().unwrap();
        list.clear();
        list.extend(items.iter().filter_map(Clone::clone));
        Ok(())
    }
}

#[implement(IStorageProviderUICommand)]
struct UiCommand {
    label: String,
    description: String,
    icon_uri: String,
    state: StorageProviderUICommandState,
    action: ExplorerAction,
    on_action: Arc<dyn Fn(ExplorerAction) + Send + Sync>,
}

impl IStorageProviderUICommand_Impl for UiCommand_Impl {
    fn Label(&self) -> WinResult<HSTRING> {
        Ok(HSTRING::from(&self.label))
    }

    fn Description(&self) -> WinResult<HSTRING> {
        Ok(HSTRING::from(&self.description))
    }

    fn Icon(&self) -> WinResult<Uri> {
        Uri::CreateUri(&HSTRING::from(&self.icon_uri))
    }

    fn State(&self) -> WinResult<StorageProviderUICommandState> {
        Ok(self.state)
    }

    fn Invoke(&self) -> WinResult<()> {
        log::info!("Explorer Status UI command invoked: label={:?} action={:?}", self.label, self.action);
        (self.on_action)(self.action.clone());
        Ok(())
    }
}

#[implement(IStorageProviderStatusUISource)]
struct StatusUISource {
    state: Arc<StatusSourceState>,
}

impl StatusUISource {
    fn make_command(
        &self,
        label: impl Into<String>,
        description: impl Into<String>,
        icon_uri: &str,
        state: StorageProviderUICommandState,
        action: ExplorerAction,
    ) -> IStorageProviderUICommand {
        UiCommand {
            label: label.into(),
            description: description.into(),
            icon_uri: icon_uri.to_string(),
            state,
            action,
            on_action: Arc::clone(&self.state.registry.on_action),
        }
        .into()
    }
}

impl IStorageProviderStatusUISource_Impl for StatusUISource_Impl {
    fn GetStatusUI(&self) -> WinResult<StorageProviderStatusUI> {
        let phone_id = &self.state.phone_id;
        let snap = self.state.registry.snapshot(phone_id);
        let ui = StorageProviderStatusUI::new()?;

        let linked_flyout = self.state.registry.asset_uri("status-linked.svg");
        let warning_flyout = self.state.registry.asset_uri("status-warning.svg");
        let offline_flyout = self.state.registry.asset_uri("status-offline.svg");
        let open_icon = self.state.registry.asset_uri("icon-open.svg");
        let theme = if is_light_theme() { "light" } else { "dark" };

        let (state, label, pill_icon, flyout_icon, status_cmd_label, status_cmd_desc, status_action) =
            if snap.online && snap.storage {
                let pill = snap
                    .status_svgs
                    .as_ref()
                    .filter(|s| s.linked.is_file())
                    .map(|s| path_to_file_uri(&s.linked))
                    .unwrap_or_else(|| linked_flyout.clone());
                (
                    StorageProviderState::InSync,
                    "Linked",
                    pill,
                    linked_flyout.as_str(),
                    format!("{} · Linked", snap.name),
                    "Open PhoneDeskSync to manage this phone",
                    ExplorerAction::OpenFiles(phone_id.clone()),
                )
            } else if snap.online {
                let pill = snap
                    .status_svgs
                    .as_ref()
                    .filter(|s| s.warning.is_file())
                    .map(|s| path_to_file_uri(&s.warning))
                    .unwrap_or_else(|| warning_flyout.clone());
                (
                    StorageProviderState::Warning,
                    "Storage off",
                    pill,
                    warning_flyout.as_str(),
                    "Phone storage access is off".to_string(),
                    "Allow storage access on your phone to browse files",
                    ExplorerAction::OpenFiles(phone_id.clone()),
                )
            } else {
                let pill = snap
                    .status_svgs
                    .as_ref()
                    .filter(|s| s.offline.is_file())
                    .map(|s| path_to_file_uri(&s.offline))
                    .unwrap_or_else(|| offline_flyout.clone());
                (
                    StorageProviderState::Offline,
                    "Offline",
                    pill,
                    offline_flyout.as_str(),
                    format!("{} is offline", snap.name),
                    "Look for your phone on the local network",
                    ExplorerAction::Reconnect(phone_id.clone()),
                )
            };

        log::info!("Explorer GetStatusUI: phone_id={phone_id} state={state:?} label={label} icon={pill_icon}");
        ui.SetProviderState(state)?;
        ui.SetProviderStateLabel(&HSTRING::from(label))?;
        ui.SetProviderStateIcon(&Uri::CreateUri(&HSTRING::from(&pill_icon))?)?;
        // Mandatory so Windows 11 keeps the address-bar status pill visible.
        let status_cmd = self.make_command(
            status_cmd_label,
            status_cmd_desc,
            flyout_icon,
            StorageProviderUICommandState::Enabled,
            status_action,
        );
        ui.SetSyncStatusCommand(&status_cmd)?;

        if let (Some(used), Some(total)) = (snap.storage_used, snap.storage_total) {
            if total > 0 {
                let clamped = used.min(total);
                let quota = StorageProviderQuotaUI::new()?;
                quota.SetQuotaTotalInBytes(total)?;
                quota.SetQuotaUsedInBytes(clamped)?;
                quota.SetQuotaUsedLabel(&HSTRING::from(format_quota_label(used, total)))?;
                let bar_color = if clamped as f64 / total as f64 >= 0.90 {
                    Color { A: 255, R: 220, G: 38, B: 38 }
                } else {
                    Color { A: 255, R: 245, G: 158, B: 11 }
                };
                quota.SetQuotaUsedColor(&box_color(bar_color)?)?;
                ui.SetQuotaUI(&quota)?;
            }
        }

        let more = StorageProviderMoreInfoUI::new()?;
        let mut details = Vec::new();
        if let Some(at) = snap.last_sync {
            if let Ok(ts) = Timestamp::try_from(at) {
                let local = ts.to_zoned_datetime(TimeZone::system());
                details.push(format!("Updated {:02}:{:02}", local.hour(), local.minute()));
            }
        }
        if snap.online {
            if let Some(battery) = snap.battery {
                details.push(format!("{battery}% battery"));
            }
        }
        if !details.is_empty() {
            more.SetMessage(&HSTRING::from(details.join(" · ")))?;
        }
        let more_cmd = if snap.online {
            self.make_command(
                "Refresh",
                "Refresh this phone's folder listing",
                &linked_flyout,
                StorageProviderUICommandState::Enabled,
                ExplorerAction::Refresh(phone_id.clone()),
            )
        } else {
            self.make_command(
                "Reconnect",
                "Search for your phone on the network",
                &offline_flyout,
                StorageProviderUICommandState::Enabled,
                ExplorerAction::Reconnect(phone_id.clone()),
            )
        };
        more.SetCommand(&more_cmd)?;
        ui.SetMoreInfoUI(&more)?;

        let primary = self.make_command(
            "Open PhoneDeskSync",
            "Open PhoneDeskSync on the Files page",
            &open_icon,
            StorageProviderUICommandState::Enabled,
            ExplorerAction::OpenFiles(phone_id.clone()),
        );
        ui.SetProviderPrimaryCommand(&primary)?;

        let online_state = if snap.online {
            StorageProviderUICommandState::Enabled
        } else {
            StorageProviderUICommandState::Disabled
        };
        let secondary: IVector<IStorageProviderUICommand> = CommandVector(Mutex::new(vec![
            self.make_command(
                "Photos",
                "Open phone photos in PhoneDeskSync",
                &self.state.registry.asset_uri(&format!("icon-photos-{theme}.svg")),
                online_state,
                ExplorerAction::OpenPhotos(phone_id.clone()),
            ),
            self.make_command(
                if snap.ringing { "Stop ringing" } else { "Ring phone" },
                if snap.ringing { "Phone is ringing · click to stop" } else { "Make your phone ring" },
                &if snap.ringing {
                    self.state.registry.asset_uri("icon-ringing.svg")
                } else {
                    self.state.registry.asset_uri(&format!("icon-ring-{theme}.svg"))
                },
                if snap.ringing { StorageProviderUICommandState::Enabled } else { online_state },
                ExplorerAction::Ring(phone_id.clone(), !snap.ringing),
            ),
            self.make_command(
                "Settings",
                "Open PhoneDeskSync settings",
                &self.state.registry.asset_uri(&format!("icon-settings-{theme}.svg")),
                StorageProviderUICommandState::Enabled,
                ExplorerAction::OpenSettings(phone_id.clone()),
            ),
        ]))
        .into();
        ui.SetProviderSecondaryCommands(&secondary)?;
        Ok(ui)
    }

    fn StatusUIChanged(
        &self,
        handler: Ref<TypedEventHandler<IStorageProviderStatusUISource, IInspectable>>,
    ) -> WinResult<i64> {
        let handler = handler.ok()?.clone();
        let token = self.state.listeners.next_token.fetch_add(1, Ordering::Relaxed);
        self.state.listeners.handlers.lock().unwrap().insert(token, SendHandler(handler));
        Ok(token)
    }

    fn RemoveStatusUIChanged(&self, token: i64) -> WinResult<()> {
        self.state.listeners.handlers.lock().unwrap().remove(&token);
        Ok(())
    }
}

#[implement(IStorageProviderStatusUISourceFactory)]
struct StatusUISourceFactory {
    registry: Arc<StatusRegistry>,
}

impl IStorageProviderStatusUISourceFactory_Impl for StatusUISourceFactory_Impl {
    fn GetStatusUISource(&self, sync_root_id: &HSTRING) -> WinResult<IStorageProviderStatusUISource> {
        let raw = sync_root_id.to_string_lossy();
        let phone_id = parse_phone_id_from_sync_root_id(&raw).unwrap_or(&raw).to_string();
        log::info!("Explorer GetStatusUISource: sync_root_id={raw} phone_id={phone_id}");
        Ok(self.registry.register_source(phone_id))
    }
}

#[implement(IClassFactory)]
struct StatusUIClassFactory {
    registry: Arc<StatusRegistry>,
}

impl IClassFactory_Impl for StatusUIClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> WinResult<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = core::ptr::null_mut() };
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let factory: IStorageProviderStatusUISourceFactory =
            StatusUISourceFactory { registry: Arc::clone(&self.registry) }.into();
        let hr = unsafe { factory.query(riid, ppvobject) };
        let iid = if riid.is_null() { GUID::zeroed() } else { unsafe { *riid } };
        log::info!("Explorer StatusUIClassFactory::CreateInstance: riid={iid:?} hr={hr:?}");
        hr.ok()
    }

    fn LockServer(&self, _flock: windows::core::BOOL) -> WinResult<()> {
        Ok(())
    }
}

/// Hosts `STATUS_UI_FACTORY_CLSID` and `THUMBNAIL_PROVIDER_CLSID` on a dedicated MTA thread while PhoneDeskSync runs with Package Identity.
pub struct StatusUiServer {
    stop: HANDLE,
    thread: Option<JoinHandle<()>>,
}

unsafe impl Send for StatusUiServer {}

impl StatusUiServer {
    pub fn start(registry: Arc<StatusRegistry>, thumb_registry: Arc<ThumbRegistry>) -> Result<Self, String> {
        let stop = unsafe { CreateEventW(None, true, false, None) }.map_err(|e| format!("CreateEventW: {e}"))?;
        let stop_raw = stop.0 as usize;
        let thread = thread::Builder::new()
            .name("lumen-status-ui-com".into())
            .spawn(move || {
                let stop_event = HANDLE(stop_raw as *mut _);
                let ro = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
                if ro.is_err() {
                    log::warn!("RoInitialize(MTA) failed for Explorer status UI: {:?}", ro.err());
                    return;
                }
                {
                    let status_factory: IClassFactory = StatusUIClassFactory { registry }.into();
                    let thumb_factory: IClassFactory = ThumbnailClassFactory::new(thumb_registry).into();
                    let status_cookie = unsafe {
                        CoRegisterClassObject(
                            &STATUS_UI_FACTORY_CLSID,
                            &status_factory,
                            CLSCTX_LOCAL_SERVER,
                            REGCLS_MULTIPLEUSE,
                        )
                    };
                    let thumb_cookie = unsafe {
                        CoRegisterClassObject(
                            &THUMBNAIL_PROVIDER_CLSID,
                            &thumb_factory,
                            CLSCTX_LOCAL_SERVER,
                            REGCLS_MULTIPLEUSE,
                        )
                    };
                    match (&status_cookie, &thumb_cookie) {
                        (Ok(_), _) | (_, Ok(_)) => {
                            if let Err(err) = &status_cookie {
                                log::warn!("CoRegisterClassObject failed for Explorer status UI: {err}");
                            } else {
                                log::info!("Registered Explorer Status UI COM server");
                            }
                            if let Err(err) = &thumb_cookie {
                                log::warn!("CoRegisterClassObject failed for Explorer thumbnail provider: {err}");
                            } else {
                                log::info!("Registered Explorer Thumbnail Provider COM server");
                            }
                            loop {
                                let wait = unsafe { WaitForSingleObject(stop_event, INFINITE) };
                                if wait == WAIT_OBJECT_0 {
                                    break;
                                }
                            }
                            if let Ok(cookie) = status_cookie {
                                let _ = unsafe { CoRevokeClassObject(cookie) };
                            }
                            if let Ok(cookie) = thumb_cookie {
                                let _ = unsafe { CoRevokeClassObject(cookie) };
                            }
                        }
                        (Err(s_err), Err(t_err)) => {
                            log::warn!("CoRegisterClassObject failed for Explorer COM servers: status={s_err}, thumb={t_err}");
                        }
                    }
                }
                unsafe { RoUninitialize() };
            })
            .map_err(|e| format!("spawn COM server thread: {e}"))?;
        Ok(Self { stop, thread: Some(thread) })
    }

    pub fn stop(&mut self) {
        if !self.stop.is_invalid() {
            unsafe {
                let _ = SetEvent(self.stop);
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if !self.stop.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.stop);
            }
            self.stop = HANDLE::default();
        }
    }
}

impl Drop for StatusUiServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ensure_test_mta() {
        use std::sync::OnceLock;
        use windows::Win32::System::Com::CoIncrementMTAUsage;
        static MTA: OnceLock<()> = OnceLock::new();
        let _ = MTA.get_or_init(|| {
            let _ = unsafe { CoIncrementMTAUsage() };
        });
    }

    #[test]
    fn current_user_sid_has_expected_prefix() {
        let sid = current_user_sid().expect("current user SID");
        assert!(sid.starts_with("S-1-"), "unexpected SID: {sid}");
    }

    #[test]
    fn status_ui_source_populates_fields_and_invokes_commands() {
        ensure_test_mta();
        {
            let tmp = std::env::temp_dir().join(format!("lumen-status-ui-test-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&tmp);
            std::fs::create_dir_all(&tmp).unwrap();
            let linked_svg = tmp.join("phone-linked.svg");
            std::fs::write(&linked_svg, "<svg/>").unwrap();
            let svgs = StatusSvgs {
                linked: linked_svg,
                warning: tmp.join("phone-warning.svg"),
                offline: tmp.join("phone-offline.svg"),
            };

            let recorded = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&recorded);
            let registry = StatusRegistry::new(Arc::new(move |action| sink.lock().unwrap().push(action)), Some(tmp.clone()));
            registry.update(
                "phone-1",
                StatusSnapshot {
                    name: "Test Phone".into(),
                    online: true,
                    storage: true,
                    battery: Some(88),
                    storage_used: Some(128 * 1024 * 1024 * 1024),
                    storage_total: Some(512 * 1024 * 1024 * 1024),
                    ringing: false,
                    last_sync: Some(SystemTime::now()),
                    status_svgs: Some(svgs.clone()),
                },
            );
            let factory: IStorageProviderStatusUISourceFactory =
                StatusUISourceFactory { registry: Arc::clone(&registry) }.into();
            let source = factory
                .GetStatusUISource(&HSTRING::from("PhoneDeskSync!S-1-5-21-1001!phone-1"))
                .expect("status UI source");
            let ui = source.GetStatusUI().expect("status UI");
            assert_eq!(ui.ProviderState().unwrap(), StorageProviderState::InSync);
            assert_eq!(ui.ProviderStateLabel().unwrap().to_string_lossy(), "Linked");
            assert!(ui
                .ProviderStateIcon()
                .unwrap()
                .AbsoluteUri()
                .unwrap()
                .to_string_lossy()
                .ends_with("phone-linked.svg"));
            let quota = ui.QuotaUI().unwrap();
            assert_eq!(quota.QuotaUsedLabel().unwrap().to_string_lossy(), "128.0 GB used of 512.0 GB (25.0%)");
            assert_eq!(
                quota.QuotaUsedColor().unwrap().Value().unwrap(),
                Color { A: 255, R: 245, G: 158, B: 11 }
            );
            let secondary = ui.ProviderSecondaryCommands().unwrap();
            assert_eq!(secondary.Size().unwrap(), 3);
            ui.SyncStatusCommand().unwrap().Invoke().unwrap();
            ui.MoreInfoUI().unwrap().Command().unwrap().Invoke().unwrap();
            ui.ProviderPrimaryCommand().unwrap().Invoke().unwrap();
            for i in 0..3 {
                secondary.GetAt(i).unwrap().Invoke().unwrap();
            }
            let got = recorded.lock().unwrap().clone();
            assert_eq!(
                got,
                vec![
                    ExplorerAction::OpenFiles("phone-1".into()),
                    ExplorerAction::Refresh("phone-1".into()),
                    ExplorerAction::OpenFiles("phone-1".into()),
                    ExplorerAction::OpenPhotos("phone-1".into()),
                    ExplorerAction::Ring("phone-1".into(), true),
                    ExplorerAction::OpenSettings("phone-1".into()),
                ]
            );

            // Near-full storage switches quota bar to red.
            registry.update(
                "phone-1",
                StatusSnapshot {
                    name: "Test Phone".into(),
                    online: true,
                    storage: true,
                    battery: Some(88),
                    storage_used: Some(490 * 1024 * 1024 * 1024),
                    storage_total: Some(512 * 1024 * 1024 * 1024),
                    ringing: true,
                    last_sync: Some(SystemTime::now()),
                    status_svgs: Some(svgs),
                },
            );
            let full_ui = source.GetStatusUI().expect("status UI full");
            assert_eq!(
                full_ui.QuotaUI().unwrap().QuotaUsedColor().unwrap().Value().unwrap(),
                Color { A: 255, R: 220, G: 38, B: 38 }
            );
            let ring_cmd = full_ui.ProviderSecondaryCommands().unwrap().GetAt(1).unwrap();
            assert_eq!(ring_cmd.Label().unwrap().to_string_lossy(), "Stop ringing");
            assert!(ring_cmd.Icon().unwrap().AbsoluteUri().unwrap().to_string_lossy().ends_with("icon-ringing.svg"));
            ring_cmd.Invoke().unwrap();
            assert_eq!(recorded.lock().unwrap().last(), Some(&ExplorerAction::Ring("phone-1".into(), false)));
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[test]
    fn color_ref_reports_closed_runtime_name_and_marshals() {
        use windows::Win32::System::Com::Marshal::{CoMarshalInterface, CoReleaseMarshalData};
        use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
        use windows::Win32::System::Com::{MSHCTX_LOCAL, MSHLFLAGS_NORMAL, STREAM_SEEK_SET};

        ensure_test_mta();
        {
            let color_ref = box_color(Color { A: 255, R: 245, G: 158, B: 11 }).expect("box color");
            let inspectable: IInspectable = color_ref.cast().expect("IInspectable");
            assert_eq!(
                inspectable.GetRuntimeClassName().expect("GetRuntimeClassName").to_string_lossy(),
                "Windows.Foundation.IReference`1<Windows.UI.Color>"
            );
            assert_eq!(color_ref.Value().expect("Value"), Color { A: 255, R: 245, G: 158, B: 11 });

            let stream = unsafe { CreateStreamOnHGlobal(Default::default(), true) }.expect("CreateStreamOnHGlobal");
            unsafe {
                CoMarshalInterface(
                    &stream,
                    &<IReference<Color> as Interface>::IID,
                    &color_ref,
                    MSHCTX_LOCAL.0 as u32,
                    None,
                    MSHLFLAGS_NORMAL.0 as u32,
                )
            }
            .expect("CoMarshalInterface(MSHCTX_LOCAL) for IReference<Color>");
            let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };
            let _ = unsafe { CoReleaseMarshalData(&stream) };
        }
    }

    #[test]
    fn path_to_file_uri_encodes_windows_paths() {
        assert_eq!(
            path_to_file_uri(Path::new(r"D:\AI\My Dir\Assets\status-linked.svg")),
            "file:///D:/AI/My%20Dir/Assets/status-linked.svg"
        );
        assert_eq!(
            path_to_file_uri(Path::new(r"\\?\C:\foo\a.svg")),
            "file:///C:/foo/a.svg"
        );
    }
}
