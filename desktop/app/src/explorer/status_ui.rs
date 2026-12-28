//! Native Windows 11 File Explorer address-bar status UI (`IStorageProviderStatusUISource`).
//! Active only when Lumen runs with MSIX Package Identity (for example via a signed sparse package).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;

use jiff::tz::TimeZone;
use jiff::Timestamp;
use windows::core::{
    implement, IInspectable, IUnknown, Interface, Ref, Result as WinResult, GUID, HSTRING,
};
use windows::Foundation::{TypedEventHandler, Uri};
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
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, CLASS_E_NOAGGREGATION, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS,
    E_POINTER, HANDLE, HLOCAL, WAIT_OBJECT_0,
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
use windows_registry::LOCAL_MACHINE;

use super::{format_quota_label, parse_phone_id_from_sync_root_id, ExplorerAction, PhoneSpec};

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
    provider_id: GUID,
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
    info.SetPopulationPolicy(StorageProviderPopulationPolicy::Full).map_err(|e| e.to_string())?;
    info.SetInSyncPolicy(StorageProviderInSyncPolicy::Default).map_err(|e| e.to_string())?;
    info.SetHardlinkPolicy(StorageProviderHardlinkPolicy::None).map_err(|e| e.to_string())?;
    info.SetShowSiblingsAsGroup(false).map_err(|e| e.to_string())?;
    info.SetVersion(&HSTRING::from(env!("CARGO_PKG_VERSION"))).map_err(|e| e.to_string())?;
    info.SetAllowPinning(true).map_err(|e| e.to_string())?;
    info.SetProtectionMode(StorageProviderProtectionMode::Personal).map_err(|e| e.to_string())?;
    info.SetProviderId(provider_id).map_err(|e| e.to_string())?;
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
    pub last_sync: Option<SystemTime>,
}

impl StatusSnapshot {
    pub fn from_spec(spec: &PhoneSpec, last_sync: Option<SystemTime>) -> Self {
        Self {
            name: if spec.name.trim().is_empty() { "Phone".into() } else { spec.name.clone() },
            online: spec.online,
            storage: spec.storage,
            battery: spec.battery,
            storage_used: spec.storage_used,
            storage_total: spec.storage_total,
            last_sync,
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

pub struct StatusRegistry {
    on_action: Arc<dyn Fn(ExplorerAction) + Send + Sync>,
    snapshots: Mutex<HashMap<String, StatusSnapshot>>,
    sources: Mutex<HashMap<String, Vec<Weak<StatusSourceState>>>>,
}

impl StatusRegistry {
    pub fn new(on_action: Arc<dyn Fn(ExplorerAction) + Send + Sync>) -> Arc<Self> {
        Arc::new(Self {
            on_action,
            snapshots: Mutex::new(HashMap::new()),
            sources: Mutex::new(HashMap::new()),
        })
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
                last_sync: None,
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
        action: ExplorerAction,
    ) -> IStorageProviderUICommand {
        UiCommand {
            label: label.into(),
            description: description.into(),
            icon_uri: icon_uri.to_string(),
            state: StorageProviderUICommandState::Enabled,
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

        let (state, label, icon_uri, status_cmd_label, status_cmd_desc, status_action) = if snap.online && snap.storage {
            (
                StorageProviderState::InSync,
                "Linked",
                "ms-appx:///Assets/status-linked.svg",
                format!("{} · Linked", snap.name),
                "Open Lumen to manage this phone",
                ExplorerAction::OpenLumen(phone_id.clone()),
            )
        } else if snap.online {
            (
                StorageProviderState::Warning,
                "Storage off",
                "ms-appx:///Assets/status-warning.svg",
                "Phone storage access is off".to_string(),
                "Allow storage access on your phone to browse files",
                ExplorerAction::OpenLumen(phone_id.clone()),
            )
        } else {
            (
                StorageProviderState::Offline,
                "Offline",
                "ms-appx:///Assets/status-offline.svg",
                format!("{} is offline", snap.name),
                "Look for your phone on the local network",
                ExplorerAction::Reconnect(phone_id.clone()),
            )
        };

        ui.SetProviderState(state)?;
        ui.SetProviderStateLabel(&HSTRING::from(label))?;
        ui.SetProviderStateIcon(&Uri::CreateUri(&HSTRING::from(icon_uri))?)?;
        // Mandatory so Windows 11 keeps the address-bar status pill visible.
        let status_cmd = self.make_command(status_cmd_label, status_cmd_desc, icon_uri, status_action);
        ui.SetSyncStatusCommand(&status_cmd)?;

        if let (Some(used), Some(total)) = (snap.storage_used, snap.storage_total) {
            if total > 0 {
                let quota = StorageProviderQuotaUI::new()?;
                quota.SetQuotaTotalInBytes(total)?;
                quota.SetQuotaUsedInBytes(used.min(total))?;
                quota.SetQuotaUsedLabel(&HSTRING::from(format_quota_label(used, total)))?;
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
                "ms-appx:///Assets/status-linked.svg",
                ExplorerAction::Refresh(phone_id.clone()),
            )
        } else {
            self.make_command(
                "Reconnect",
                "Search for your phone on the network",
                "ms-appx:///Assets/status-offline.svg",
                ExplorerAction::Reconnect(phone_id.clone()),
            )
        };
        more.SetCommand(&more_cmd)?;
        ui.SetMoreInfoUI(&more)?;

        let primary = self.make_command(
            "Open Lumen",
            "Open Lumen on the Files page",
            "ms-appx:///Assets/icon-open.svg",
            ExplorerAction::OpenLumen(phone_id.clone()),
        );
        ui.SetProviderPrimaryCommand(&primary)?;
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
        hr.ok()
    }

    fn LockServer(&self, _flock: windows::core::BOOL) -> WinResult<()> {
        Ok(())
    }
}

/// Hosts `STATUS_UI_FACTORY_CLSID` on a dedicated MTA thread while Lumen runs with Package Identity.
pub struct StatusUiServer {
    stop: HANDLE,
    thread: Option<JoinHandle<()>>,
}

unsafe impl Send for StatusUiServer {}

impl StatusUiServer {
    pub fn start(registry: Arc<StatusRegistry>) -> Result<Self, String> {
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
                    let class_factory: IClassFactory = StatusUIClassFactory { registry }.into();
                    let cookie = unsafe {
                        CoRegisterClassObject(
                            &STATUS_UI_FACTORY_CLSID,
                            &class_factory,
                            CLSCTX_LOCAL_SERVER,
                            REGCLS_MULTIPLEUSE,
                        )
                    };
                    match cookie {
                        Ok(cookie) => {
                            log::info!("Registered Explorer Status UI COM server");
                            loop {
                                let wait = unsafe { WaitForSingleObject(stop_event, INFINITE) };
                                if wait == WAIT_OBJECT_0 {
                                    break;
                                }
                            }
                            let _ = unsafe { CoRevokeClassObject(cookie) };
                        }
                        Err(err) => log::warn!("CoRegisterClassObject failed for Explorer status UI: {err}"),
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

    #[test]
    fn current_user_sid_has_expected_prefix() {
        let sid = current_user_sid().expect("current user SID");
        assert!(sid.starts_with("S-1-"), "unexpected SID: {sid}");
    }

    #[test]
    fn status_ui_source_populates_fields_and_invokes_commands() {
        let ro = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        {
            let recorded = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&recorded);
            let registry = StatusRegistry::new(Arc::new(move |action| sink.lock().unwrap().push(action)));
            registry.update(
                "phone-1",
                StatusSnapshot {
                    name: "Test Phone".into(),
                    online: true,
                    storage: true,
                    battery: Some(88),
                    storage_used: Some(128 * 1024 * 1024 * 1024),
                    storage_total: Some(512 * 1024 * 1024 * 1024),
                    last_sync: Some(SystemTime::now()),
                },
            );
            let factory: IStorageProviderStatusUISourceFactory =
                StatusUISourceFactory { registry: Arc::clone(&registry) }.into();
            let source = factory
                .GetStatusUISource(&HSTRING::from("Lumen!S-1-5-21-1001!phone-1"))
                .expect("status UI source");
            let ui = source.GetStatusUI().expect("status UI");
            assert_eq!(ui.ProviderState().unwrap(), StorageProviderState::InSync);
            assert_eq!(ui.ProviderStateLabel().unwrap().to_string_lossy(), "Linked");
            let quota = ui.QuotaUI().unwrap();
            assert_eq!(quota.QuotaUsedLabel().unwrap().to_string_lossy(), "128.0 GB used of 512.0 GB (25.0%)");
            ui.SyncStatusCommand().unwrap().Invoke().unwrap();
            ui.MoreInfoUI().unwrap().Command().unwrap().Invoke().unwrap();
            ui.ProviderPrimaryCommand().unwrap().Invoke().unwrap();
            let got = recorded.lock().unwrap().clone();
            assert_eq!(
                got,
                vec![
                    ExplorerAction::OpenLumen("phone-1".into()),
                    ExplorerAction::Refresh("phone-1".into()),
                    ExplorerAction::OpenLumen("phone-1".into()),
                ]
            );
        }
        if ro.is_ok() {
            unsafe { RoUninitialize() };
        }
    }
}
