//! Windows Cloud Files API (`cldapi.dll`) engine for exposing linked phones inside File Explorer.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lumen_link::data::{Answer, Ask, Entry, Photo, Place, What, Why};
use windows::core::{w, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_MORE_FILES, HANDLE, NTSTATUS, WAIT_OBJECT_0,
};
use windows::Win32::Storage::CloudFilters::{
    CfConnectSyncRoot, CfConvertToPlaceholder, CfCreatePlaceholders, CfDisconnectSyncRoot, CfExecute,
    CfGetPlaceholderInfo, CfGetPlaceholderStateFromAttributeTag, CfGetSyncRootInfoByPath,
    CfRegisterSyncRoot, CfReportProviderProgress2, CfUnregisterSyncRoot, CfUpdatePlaceholder,
    CF_CALLBACK_INFO, CF_CALLBACK_PARAMETERS, CF_CALLBACK_REGISTRATION,
    CF_CALLBACK_TYPE_CANCEL_FETCH_DATA, CF_CALLBACK_TYPE_FETCH_DATA,
    CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS, CF_CALLBACK_TYPE_NONE, CF_CALLBACK_TYPE_NOTIFY_DELETE,
    CF_CALLBACK_TYPE_NOTIFY_RENAME, CF_CONNECTION_KEY, CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION,
    CF_CONNECT_FLAG_REQUIRE_FULL_FILE_PATH, CF_CONNECT_FLAG_REQUIRE_PROCESS_INFO,
    CF_CONVERT_FLAG_ENABLE_ON_DEMAND_POPULATION, CF_CONVERT_FLAG_MARK_IN_SYNC, CF_CREATE_FLAG_NONE, CF_FS_METADATA, CF_HARDLINK_POLICY_NONE,
    CF_HYDRATION_POLICY, CF_HYDRATION_POLICY_FULL, CF_HYDRATION_POLICY_MODIFIER_AUTO_DEHYDRATION_ALLOWED,
    CF_INSYNC_POLICY_NONE, CF_OPERATION_ACK_DELETE_FLAG_NONE, CF_OPERATION_ACK_RENAME_FLAG_NONE,
    CF_OPERATION_INFO, CF_OPERATION_PARAMETERS, CF_OPERATION_PARAMETERS_0_0,
    CF_OPERATION_PARAMETERS_0_4, CF_OPERATION_PARAMETERS_0_6, CF_OPERATION_PARAMETERS_0_7,
    CF_OPERATION_TRANSFER_DATA_FLAG_NONE,
    CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_DISABLE_ON_DEMAND_POPULATION,
    CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_NONE,
    CF_OPERATION_TYPE_ACK_DELETE, CF_OPERATION_TYPE_ACK_RENAME, CF_OPERATION_TYPE_TRANSFER_DATA,
    CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS, CF_PLACEHOLDER_BASIC_INFO,
    CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION, CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
    CF_PLACEHOLDER_CREATE_INFO, CF_PLACEHOLDER_INFO_BASIC, CF_PLACEHOLDER_INFO_STANDARD,
    CF_PLACEHOLDER_MANAGEMENT_POLICY_DEFAULT, CF_PLACEHOLDER_STANDARD_INFO,
    CF_PLACEHOLDER_STATE_PARTIAL, CF_PLACEHOLDER_STATE_PLACEHOLDER, CF_POPULATION_POLICY,
    CF_POPULATION_POLICY_FULL, CF_POPULATION_POLICY_MODIFIER_NONE,
    CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT, CF_REGISTER_FLAG_UPDATE, CF_SYNC_POLICIES,
    CF_PROVIDER_STATUS_CONNECTIVITY_LOST, CF_PROVIDER_STATUS_IDLE,
    CF_SYNC_REGISTRATION, CF_SYNC_ROOT_BASIC_INFO, CF_SYNC_ROOT_INFO_BASIC,
    CF_UPDATE_FLAG_DEHYDRATE, CF_UPDATE_FLAG_DISABLE_ON_DEMAND_POPULATION,
    CF_UPDATE_FLAG_MARK_IN_SYNC, CfUpdateSyncProviderStatus,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindFirstFileW, FindNextFileW, ReadDirectoryChangesW,
    FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, OPEN_EXISTING, WIN32_FIND_DATAW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};

use super::{
    align_down_4k, align_up_4k, dedup_windows_names, icon, ignored_upload_name, join_android_path,
    phone_clsid, safe_windows_name, shell, status_ui, thumb, unix_ms_to_filetime, ExplorerAction,
    PhoneSpec,
};
use crate::store;
use crate::sync::data::{Data, Door, Trouble};

const MAX_WALLPAPER_BYTES: usize = 4 * 1024 * 1024;
const WALLPAPER_ICON_SIDE: u32 = 256;

const STATUS_SUCCESS: NTSTATUS = NTSTATUS(0);
const STATUS_ACCESS_DENIED: NTSTATUS = NTSTATUS(0xC000_0022u32 as i32);
const STATUS_OBJECT_NAME_NOT_FOUND: NTSTATUS = NTSTATUS(0xC000_0034u32 as i32);
const STATUS_CLOUD_FILE_REQUEST_CANCELED: NTSTATUS = NTSTATUS(0xC000_CF04u32 as i32);
const STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE: NTSTATUS = NTSTATUS(0xC000_CF0Cu32 as i32);
const STATUS_CLOUD_FILE_ACCESS_DENIED: NTSTATUS = NTSTATUS(0xC000_CF0Fu32 as i32);
const STATUS_CLOUD_FILE_UNSUCCESSFUL: NTSTATUS = NTSTATUS(0xC000_CF12u32 as i32);

/// Exact `CF_SIZE_OF_OP_PARAM` equivalent: passing the full union size fails with `E_INVALIDARG`.
const fn op_param_size<T>() -> u32 {
    (std::mem::offset_of!(CF_OPERATION_PARAMETERS, Anonymous) + std::mem::size_of::<T>()) as u32
}

/// Chunk size for `TransferData` (aligned to 4 KiB).
const TRANSFER_CHUNK: usize = 256 * 1024;
const UPLOAD_DEBOUNCE: Duration = Duration::from_millis(450);

type Doors = Arc<dyn Fn(&str) -> Option<Door> + Send + Sync>;

/// Cloud Files API ships with Windows 10 1709 (build 16299) and later.
pub fn available() -> bool {
    crate::system::windows_build().is_some_and(|build| build >= 16299)
}

/// True when this process runs with an MSIX Package Identity (Microsoft Store or sparse dev package).
pub fn is_packaged() -> bool {
    status_ui::has_package_identity()
}

pub struct Explorer {
    runtime: tokio::runtime::Handle,
    doors: Doors,
    changed: Arc<dyn Fn() + Send + Sync>,
    base_dir: PathBuf,
    icons_dir: PathBuf,
    register_shell: bool,
    packaged: bool,
    status_registry: Arc<status_ui::StatusRegistry>,
    thumb_registry: Arc<thumb::ThumbRegistry>,
    status_server: Mutex<Option<status_ui::StatusUiServer>>,
    state: Mutex<ExplorerState>,
}

struct PhotoJob {
    phone_id: String,
    look_key: String,
    wp_id: u32,
    look: Option<lumen_link::message::Look>,
    model: String,
    name: String,
}

struct ExplorerState {
    enabled: bool,
    mounted: HashMap<String, MountedPhone>,
    /// Last known `online` state per phone so we can refresh when a phone reconnects.
    online: HashMap<String, bool>,
}

struct MountedPhone {
    clsid: String,
    sync_root_id: Option<String>,
    root: PathBuf,
    display_name: String,
    icon_location: String,
    status_svgs: Option<icon::StatusSvgs>,
    look_key: String,
    photo_done: Option<u32>,
    photo_fetching: Option<u32>,
    connection_key: CF_CONNECTION_KEY,
    context_ptr: *mut Arc<PhoneContext>,
    stop_event: HANDLE,
    watcher: Option<JoinHandle<()>>,
    /// Kept alive for callbacks while mounted.
    _context: Arc<PhoneContext>,
}

// `MountedPhone` owns its raw pointer and `HANDLE` exclusively and cleans them up in `Drop`.
unsafe impl Send for MountedPhone {}

impl Drop for MountedPhone {
    fn drop(&mut self) {
        self._context.mounted.store(false, Ordering::Release);
        if !self.stop_event.is_invalid() {
            unsafe {
                let _ = SetEvent(self.stop_event);
            }
        }
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
        if !self.stop_event.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.stop_event);
            }
            self.stop_event = HANDLE::default();
        }
        if !self.connection_key.is_invalid() {
            let _ = unsafe { CfDisconnectSyncRoot(self.connection_key) };
            self.connection_key = CF_CONNECTION_KEY::default();
        }
        if !self.context_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.context_ptr));
            }
            self.context_ptr = ptr::null_mut();
        }
    }
}

pub(crate) struct PhoneContext {
    pub(crate) phone_id: String,
    root: PathBuf,
    pub(crate) runtime: tokio::runtime::Handle,
    pub(crate) doors: Doors,
    pub(crate) pool: DataPool,
    pub(crate) photo_index: thumb::PhotoIndex,
    namespace_clsid: Mutex<String>,
    packaged_namespace: AtomicBool,
    spec: Mutex<PhoneSpec>,
    cancels: Mutex<HashMap<(i64, i64), Arc<AtomicBool>>>,
    uploads_pending: Mutex<HashSet<PathBuf>>,
    reconciling: AtomicBool,
    populated: AtomicBool,
    mounted: AtomicBool,
    last_sync: Mutex<Option<SystemTime>>,
    status_registry: Arc<status_ui::StatusRegistry>,
}

impl PhoneContext {
    fn ready_to_populate(&self) -> bool {
        let spec = self.spec.lock().unwrap();
        self.mounted.load(Ordering::Acquire) && spec.online && spec.storage
    }

    fn cancel_flag(&self, transfer_key: i64, request_key: i64) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        self.cancels.lock().unwrap().insert((transfer_key, request_key), Arc::clone(&flag));
        flag
    }

    fn take_cancel(&self, transfer_key: i64, request_key: i64) {
        self.cancels.lock().unwrap().remove(&(transfer_key, request_key));
    }

    fn mark_canceled(&self, transfer_key: i64, request_key: i64) {
        if let Some(flag) = self.cancels.lock().unwrap().get(&(transfer_key, request_key)) {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl Explorer {
    pub fn new(
        runtime: tokio::runtime::Handle,
        doors: Doors,
        changed: Arc<dyn Fn() + Send + Sync>,
        action: Arc<dyn Fn(ExplorerAction) + Send + Sync>,
    ) -> Arc<Explorer> {
        let base_dir = default_base_dir();
        let packaged = status_ui::has_package_identity();
        // Store MSIX virtualizes %LOCALAPPDATA%, so keep Explorer-readable .ico/.svg assets in an unvirtualized hidden folder.
        let icons_dir = if packaged && store::configured_data_dir().is_none() {
            let dir = base_dir.join(".icons");
            if fs::create_dir_all(&dir).is_ok() {
                use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};
                let _ = unsafe { SetFileAttributesW(&HSTRING::from(dir.as_os_str()), FILE_ATTRIBUTE_HIDDEN) };
            }
            dir
        } else {
            store::data_dir().unwrap_or_else(|| base_dir.clone()).join("explorer-icons")
        };
        let assets_dir = status_ui::write_static_assets(&icons_dir).ok().map(|()| icons_dir.clone());
        let status_registry = status_ui::StatusRegistry::new(action, assets_dir);
        let thumb_registry = thumb::ThumbRegistry::new();
        let status_server = if packaged {
            match status_ui::StatusUiServer::start(Arc::clone(&status_registry), Arc::clone(&thumb_registry)) {
                Ok(server) => Some(server),
                Err(error) => {
                    log::warn!("Could not start Explorer Status UI COM server: {error}");
                    None
                }
            }
        } else {
            None
        };
        Arc::new(Explorer {
            runtime,
            doors,
            changed,
            base_dir,
            icons_dir,
            register_shell: true,
            packaged,
            status_registry,
            thumb_registry,
            status_server: Mutex::new(status_server),
            state: Mutex::new(ExplorerState {
                enabled: false,
                mounted: HashMap::new(),
                online: HashMap::new(),
            }),
        })
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(runtime: tokio::runtime::Handle, doors: Doors, base_dir: PathBuf) -> Arc<Explorer> {
        let icons_dir = base_dir.join("icons");
        Arc::new(Explorer {
            runtime,
            doors,
            changed: Arc::new(|| {}),
            base_dir,
            icons_dir,
            register_shell: false,
            packaged: false,
            status_registry: status_ui::StatusRegistry::new(Arc::new(|_| {}), None),
            thumb_registry: thumb::ThumbRegistry::new(),
            status_server: Mutex::new(None),
            state: Mutex::new(ExplorerState {
                enabled: false,
                mounted: HashMap::new(),
                online: HashMap::new(),
            }),
        })
    }

    pub fn path(&self, phone_id: &str) -> Option<PathBuf> {
        self.state.lock().unwrap().mounted.get(phone_id).map(|m| m.root.clone())
    }

    pub fn open(&self, phone_id: &str, subpath: &[String]) -> Result<(), String> {
        let (clsid, root) = {
            let state = self.state.lock().unwrap();
            let mounted = state.mounted.get(phone_id).ok_or_else(|| "phone is not mounted in File Explorer".to_string())?;
            let clsid = self.register_shell.then(|| {
                mounted
                    .sync_root_id
                    .as_deref()
                    .and_then(status_ui::namespace_clsid_for)
                    .unwrap_or_else(|| mounted.clsid.clone())
            });
            (clsid, mounted.root.clone())
        };
        if let Some(clsid) = clsid {
            if shell::open_sidebar(&clsid, subpath).is_ok() {
                return Ok(());
            }
        }
        let mut full = root;
        for segment in subpath {
            let trimmed = segment.trim();
            if !trimmed.is_empty() {
                full.push(safe_windows_name(trimmed));
            }
        }
        crate::system::open_file(&full)
    }

    pub fn sync(self: &Arc<Self>, enabled: bool, phones: Vec<PhoneSpec>) {
        if !available() {
            return;
        }
        let mut to_refresh = Vec::new();
        let mut photo_jobs = Vec::new();
        let mut icon_updates = Vec::new();
        let mut changed = false;
        {
            let mut state = self.state.lock().unwrap();
            if !enabled {
                let was_enabled = state.enabled;
                state.enabled = false;
                state.online.clear();
                let removed: Vec<(String, MountedPhone)> = state.mounted.drain().collect();
                changed = !removed.is_empty() || was_enabled;
                drop(state);
                for (phone_id, mounted) in removed {
                    let clsid = mounted.clsid.clone();
                    let sync_root_id = mounted.sync_root_id.clone();
                    let root = mounted.root.clone();
                    drop(mounted);
                    self.unregister_and_clean(&phone_id, &clsid, sync_root_id.as_deref(), &root);
                }
                if self.register_shell {
                    for (phone_id, clsid, path) in shell::tracked_roots() {
                        self.unregister_and_clean(&phone_id, &clsid, None, &path);
                    }
                }
                if changed {
                    (self.changed)();
                }
                return;
            }
            state.enabled = true;
            let wanted_ids: HashSet<String> = phones.iter().map(|p| p.id.clone()).collect();
            let stale: Vec<String> = state.mounted.keys().filter(|id| !wanted_ids.contains(*id)).cloned().collect();
            let mut removed = Vec::new();
            for id in stale {
                state.online.remove(&id);
                if let Some(m) = state.mounted.remove(&id) {
                    removed.push((id, m));
                    changed = true;
                }
            }
            drop(removed.into_iter().map(|(id, mounted)| {
                let clsid = mounted.clsid.clone();
                let sync_root_id = mounted.sync_root_id.clone();
                let root = mounted.root.clone();
                drop(mounted);
                self.unregister_and_clean(&id, &clsid, sync_root_id.as_deref(), &root);
            }).collect::<Vec<_>>());

            // Clean up any orphaned tracked roots from previously forgotten phones.
            if self.register_shell {
                for (phone_id, clsid, path) in shell::tracked_roots() {
                    if !wanted_ids.contains(&phone_id) {
                        self.unregister_and_clean(&phone_id, &clsid, None, &path);
                    }
                }
            }

            // Pick unique per-phone folder names.
            let mut used_names = HashSet::new();
            let mut folder_names = HashMap::new();
            for phone in &phones {
                let raw = if phone.name.trim().is_empty() { "Phone" } else { phone.name.trim() };
                let base = safe_windows_name(raw);
                let chosen = if used_names.insert(base.to_lowercase()) {
                    base
                } else {
                    let short: String = phone.id.chars().take(6).collect();
                    let disamb = format!("{base} ({short})");
                    used_names.insert(disamb.to_lowercase());
                    disamb
                };
                folder_names.insert(phone.id.clone(), chosen);
            }

            for phone in phones {
                let was_online = state.online.insert(phone.id.clone(), phone.online).unwrap_or(false);
                if let Some(mounted) = state.mounted.get_mut(&phone.id) {
                    let prev_ready = {
                        let mut spec = mounted._context.spec.lock().unwrap();
                        let prev = spec.online && spec.storage;
                        *spec = phone.clone();
                        prev
                    };
                    let ready = phone.online && phone.storage;
                    if ready != prev_ready && !mounted.connection_key.is_invalid() {
                        let status = if ready { CF_PROVIDER_STATUS_IDLE } else { CF_PROVIDER_STATUS_CONNECTIVITY_LOST };
                        let _ = unsafe { CfUpdateSyncProviderStatus(mounted.connection_key, status) };
                    }
                    let (outline, is_tablet) = icon::phone_outline(phone.look.as_ref(), &phone.model, &phone.name);
                    let look_key = icon::look_hash(&outline, is_tablet);
                    let wp_id = phone.look.as_ref().and_then(|l| l.wallpaper);
                    if phone.online && !was_online {
                        if let Some(id) = mounted.photo_done {
                            let ico_ok = icon::icon_path(&self.icons_dir, &phone.id, &mounted.look_key, Some(id)).is_file();
                            let svg_ok = icon::status_svg_paths(&self.icons_dir, &phone.id, &mounted.look_key, Some(id)).exists();
                            if !ico_ok || !svg_ok {
                                mounted.photo_done = None;
                            }
                        }
                    }
                    if mounted.look_key != look_key || wp_id != mounted.photo_done {
                        if let Some(id) = wp_id {
                            let photo_path = icon::icon_path(&self.icons_dir, &phone.id, &look_key, Some(id));
                            let svg_paths = icon::status_svg_paths(&self.icons_dir, &phone.id, &look_key, Some(id));
                            if photo_path.is_file() && svg_paths.exists() {
                                mounted.look_key = look_key;
                                mounted.photo_done = Some(id);
                                mounted.photo_fetching = None;
                                mounted.status_svgs = Some(svg_paths);
                                let loc = photo_path.display().to_string();
                                if mounted.icon_location != loc {
                                    mounted.icon_location = loc.clone();
                                    if self.register_shell {
                                        icon_updates.push((
                                            phone.clone(),
                                            mounted.clsid.clone(),
                                            mounted.sync_root_id.clone(),
                                            mounted.display_name.clone(),
                                            loc,
                                            mounted.root.clone(),
                                        ));
                                    }
                                }
                            } else {
                                if mounted.look_key != look_key || mounted.status_svgs.is_none() {
                                    mounted.look_key = look_key.clone();
                                    mounted.photo_done = None;
                                    mounted.photo_fetching = None;
                                    let (grad, svgs) = self.ensure_gradient_assets(&phone.id, &look_key, &outline, is_tablet);
                                    mounted.status_svgs = svgs;
                                    if mounted.icon_location != grad {
                                        mounted.icon_location = grad.clone();
                                        if self.register_shell {
                                            icon_updates.push((
                                                phone.clone(),
                                                mounted.clsid.clone(),
                                                mounted.sync_root_id.clone(),
                                                mounted.display_name.clone(),
                                                grad,
                                                mounted.root.clone(),
                                            ));
                                        }
                                    }
                                }
                                if phone.online && mounted.photo_done != Some(id) && mounted.photo_fetching != Some(id) {
                                    mounted.photo_fetching = Some(id);
                                    photo_jobs.push(PhotoJob {
                                        phone_id: phone.id.clone(),
                                        look_key,
                                        wp_id: id,
                                        look: phone.look.clone(),
                                        model: phone.model.clone(),
                                        name: phone.name.clone(),
                                    });
                                }
                            }
                        } else {
                            mounted.look_key = look_key.clone();
                            mounted.photo_done = None;
                            mounted.photo_fetching = None;
                            let (grad, svgs) = self.ensure_gradient_assets(&phone.id, &look_key, &outline, is_tablet);
                            mounted.status_svgs = svgs;
                            if mounted.icon_location != grad {
                                mounted.icon_location = grad.clone();
                                if self.register_shell {
                                    icon_updates.push((
                                        phone.clone(),
                                        mounted.clsid.clone(),
                                        mounted.sync_root_id.clone(),
                                        mounted.display_name.clone(),
                                        grad,
                                        mounted.root.clone(),
                                    ));
                                }
                            }
                        }
                    }
                    let last_sync = *mounted._context.last_sync.lock().unwrap();
                    self.status_registry.update(
                        &phone.id,
                        status_ui::StatusSnapshot::from_spec(&phone, last_sync, mounted.status_svgs.clone()),
                    );
                    if self.register_shell && mounted.display_name != phone.name && !phone.name.trim().is_empty() {
                        mounted.display_name = phone.name.clone();
                        if mounted.sync_root_id.is_some() {
                            let _ = status_ui::register_packaged_sync_root(
                                &phone,
                                &mounted.root,
                                &phone.name,
                                &mounted.icon_location,
                            );
                            shell::notify_shell_item(&mounted.root);
                        } else {
                            let _ = shell::pin_sidebar(&phone.id, &mounted.clsid, &phone.name, &mounted.root, &mounted.icon_location);
                        }
                    }
                    if !ready {
                        mounted._context.populated.store(false, Ordering::Relaxed);
                    }
                    if ready
                        && (!prev_ready || !mounted._context.populated.load(Ordering::Relaxed))
                        && !mounted._context.reconciling.load(Ordering::Relaxed)
                    {
                        to_refresh.push(phone.id.clone());
                    }
                    continue;
                }
                let folder_name = folder_names.get(&phone.id).cloned().unwrap_or_else(|| "Phone".into());
                let root = self.base_dir.join(folder_name);
                match self.mount_phone(&phone, root) {
                    Ok((mounted, job)) => {
                        let last_sync = *mounted._context.last_sync.lock().unwrap();
                        self.status_registry.update(
                            &phone.id,
                            status_ui::StatusSnapshot::from_spec(&phone, last_sync, mounted.status_svgs.clone()),
                        );
                        state.mounted.insert(phone.id.clone(), mounted);
                        changed = true;
                        if let Some(job) = job {
                            photo_jobs.push(job);
                        }
                        if phone.online && phone.storage {
                            to_refresh.push(phone.id.clone());
                        }
                    }
                    Err(error) => {
                        log::warn!("Could not mount {} in File Explorer: {error}", phone.name);
                    }
                }
            }
        }
        for (phone, clsid, sync_root_id, display_name, icon_loc, root) in icon_updates {
            if sync_root_id.is_some() {
                if let Err(error) = status_ui::register_packaged_sync_root(&phone, &root, &display_name, &icon_loc) {
                    log::debug!("Could not refresh packaged Explorer icon for {clsid}: {error}");
                }
                shell::notify_shell_item(&root);
            } else if let Err(error) = shell::set_sidebar_icon(&clsid, &icon_loc, &root) {
                log::debug!("Could not update Explorer icon for {clsid}: {error}");
            }
        }
        for job in photo_jobs {
            let explorer = Arc::clone(self);
            self.runtime.spawn(explorer.fetch_and_apply_wallpaper_icon(job));
        }
        for phone_id in to_refresh {
            self.refresh(&phone_id);
        }
        if changed {
            (self.changed)();
        }
    }

    pub fn refresh(&self, phone_id: &str) {
        let context = {
            let state = self.state.lock().unwrap();
            state.mounted.get(phone_id).map(|m| Arc::clone(&m._context))
        };
        let Some(context) = context else { return };
        self.runtime.spawn(async move {
            reconcile_tree(&context).await;
        });
    }

    /// Disconnects active sync roots without unregistering them so Explorer keeps entries offline until PhoneDeskSync runs again.
    pub fn shutdown(&self) {
        self.thumb_registry.clear();
        let mut state = self.state.lock().unwrap();
        state.mounted.clear();
        state.online.clear();
        drop(state);
        if let Some(mut server) = self.status_server.lock().unwrap().take() {
            server.stop();
        }
    }

    fn unregister_and_clean(&self, phone_id: &str, clsid: &str, sync_root_id: Option<&str>, root: &Path) {
        self.status_registry.remove(phone_id);
        self.thumb_registry.remove(phone_id);
        let packaged_id = sync_root_id.map(str::to_string).or_else(|| {
            (self.register_shell && self.packaged)
                .then(|| status_ui::current_user_sid().ok().map(|sid| super::sync_root_id(&sid, phone_id)))
                .flatten()
        });
        if let Some(id) = packaged_id {
            status_ui::unregister_packaged_sync_root(&id);
        }
        if self.register_shell && self.packaged {
            if let Ok(sid) = status_ui::current_user_sid() {
                status_ui::unregister_packaged_sync_root(&super::legacy_sync_root_id(&sid, phone_id));
            }
        }
        shell::unregister_and_remove_placeholders(root);
        if self.register_shell {
            if let Err(error) = shell::set_search_scope(root, false) {
                log::debug!("Could not remove Explorer search scope: {error}");
            }
            shell::unpin_sidebar(phone_id, clsid);
        }
        icon::remove_phone_icons(&self.icons_dir, phone_id);
        let _ = fs::remove_dir(&self.base_dir);
    }

    fn ensure_gradient_assets(
        &self,
        phone_id: &str,
        look_key: &str,
        outline: &crate::ui::device::Outline,
        is_tablet: bool,
    ) -> (String, Option<icon::StatusSvgs>) {
        let path = icon::icon_path(&self.icons_dir, phone_id, look_key, None);
        let ico = if path.is_file() {
            path.display().to_string()
        } else {
            match icon::write_phone_icon(&self.icons_dir, phone_id, look_key, None, outline, is_tablet, None) {
                Ok(written) => written.display().to_string(),
                Err(error) => {
                    log::debug!("Could not write Explorer phone icon for {phone_id}: {error}");
                    exe_icon_location()
                }
            }
        };
        let svgs_path = icon::status_svg_paths(&self.icons_dir, phone_id, look_key, None);
        let svgs = if svgs_path.exists() {
            Some(svgs_path)
        } else {
            icon::write_phone_status_svgs(&self.icons_dir, phone_id, look_key, None, outline, None).ok()
        };
        (ico, svgs)
    }

    fn prepare_phone_icon(&self, phone: &PhoneSpec) -> (String, Option<icon::StatusSvgs>, String, Option<u32>, Option<PhotoJob>) {
        let (outline, is_tablet) = icon::phone_outline(phone.look.as_ref(), &phone.model, &phone.name);
        let look_key = icon::look_hash(&outline, is_tablet);
        let wp_id = phone.look.as_ref().and_then(|l| l.wallpaper);
        if let Some(id) = wp_id {
            let photo_path = icon::icon_path(&self.icons_dir, &phone.id, &look_key, Some(id));
            let svg_paths = icon::status_svg_paths(&self.icons_dir, &phone.id, &look_key, Some(id));
            if photo_path.is_file() && svg_paths.exists() {
                return (photo_path.display().to_string(), Some(svg_paths), look_key, Some(id), None);
            }
        }
        let (grad, grad_svgs) = self.ensure_gradient_assets(&phone.id, &look_key, &outline, is_tablet);
        let job = wp_id.filter(|_| phone.online).map(|id| PhotoJob {
            phone_id: phone.id.clone(),
            look_key: look_key.clone(),
            wp_id: id,
            look: phone.look.clone(),
            model: phone.model.clone(),
            name: phone.name.clone(),
        });
        (grad, grad_svgs, look_key, None, job)
    }

    async fn fetch_and_apply_wallpaper_icon(self: Arc<Self>, job: PhotoJob) {
        let Some(door) = (self.doors)(&job.phone_id) else {
            self.clear_photo_fetching(&job);
            return;
        };
        let mut data = match Data::open(&door).await {
            Ok(data) => data,
            Err(_) => {
                self.clear_photo_fetching(&job);
                return;
            }
        };
        let result = data.whole(What::Wallpaper { id: job.wp_id, side: WALLPAPER_ICON_SIDE }, MAX_WALLPAPER_BYTES).await;
        data.close().await;
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(Trouble::Refused(..)) => {
                let mut state = self.state.lock().unwrap();
                if let Some(mounted) = state.mounted.get_mut(&job.phone_id) {
                    if mounted.look_key == job.look_key && mounted.photo_fetching == Some(job.wp_id) {
                        mounted.photo_fetching = None;
                        mounted.photo_done = Some(job.wp_id);
                    }
                }
                return;
            }
            Err(_) => {
                self.clear_photo_fetching(&job);
                return;
            }
        };

        let icons_dir = self.icons_dir.clone();
        let phone_id = job.phone_id.clone();
        let look_key = job.look_key.clone();
        let wp_id = job.wp_id;
        let look = job.look.clone();
        let model = job.model.clone();
        let name = job.name.clone();
        let written = tokio::task::spawn_blocking(move || {
            let (outline, is_tablet) = icon::phone_outline(look.as_ref(), &model, &name);
            let ico = icon::write_phone_icon(&icons_dir, &phone_id, &look_key, Some(wp_id), &outline, is_tablet, Some(&bytes))?;
            let svgs = icon::write_phone_status_svgs(&icons_dir, &phone_id, &look_key, Some(wp_id), &outline, Some(&bytes))?;
            Ok::<_, String>((ico, svgs))
        })
        .await;
        let Ok(Ok((path, svgs))) = written else {
            self.clear_photo_fetching(&job);
            return;
        };

        let update = {
            let mut state = self.state.lock().unwrap();
            if !state.enabled {
                drop(state);
                let _ = fs::remove_file(&path);
                let _ = fs::remove_file(&svgs.linked);
                let _ = fs::remove_file(&svgs.warning);
                let _ = fs::remove_file(&svgs.offline);
                return;
            }
            let Some(mounted) = state.mounted.get_mut(&job.phone_id) else {
                drop(state);
                let _ = fs::remove_file(&path);
                let _ = fs::remove_file(&svgs.linked);
                let _ = fs::remove_file(&svgs.warning);
                let _ = fs::remove_file(&svgs.offline);
                return;
            };
            if mounted.look_key != job.look_key || mounted.photo_fetching != Some(job.wp_id) {
                drop(state);
                let _ = fs::remove_file(&path);
                let _ = fs::remove_file(&svgs.linked);
                let _ = fs::remove_file(&svgs.warning);
                let _ = fs::remove_file(&svgs.offline);
                return;
            }
            let loc = path.display().to_string();
            mounted.photo_fetching = None;
            mounted.photo_done = Some(job.wp_id);
            mounted.icon_location = loc.clone();
            mounted.status_svgs = Some(svgs.clone());
            let spec = mounted._context.spec.lock().unwrap().clone();
            let last_sync = *mounted._context.last_sync.lock().unwrap();
            self.status_registry.update(
                &job.phone_id,
                status_ui::StatusSnapshot::from_spec(&spec, last_sync, Some(svgs)),
            );
            self.register_shell.then(|| (spec, mounted.clsid.clone(), mounted.sync_root_id.clone(), mounted.display_name.clone(), loc, mounted.root.clone()))
        };
        if let Some((spec, clsid, sync_root_id, display_name, loc, root)) = update {
            if sync_root_id.is_some() {
                if let Err(error) = status_ui::register_packaged_sync_root(&spec, &root, &display_name, &loc) {
                    log::debug!("Could not refresh packaged Explorer wallpaper icon for {clsid}: {error}");
                }
                shell::notify_shell_item(&root);
            } else if let Err(error) = shell::set_sidebar_icon(&clsid, &loc, &root) {
                log::debug!("Could not update Explorer wallpaper icon for {clsid}: {error}");
            }
        }
    }

    fn clear_photo_fetching(&self, job: &PhotoJob) {
        let mut state = self.state.lock().unwrap();
        if let Some(mounted) = state.mounted.get_mut(&job.phone_id) {
            if mounted.look_key == job.look_key && mounted.photo_fetching == Some(job.wp_id) {
                mounted.photo_fetching = None;
            }
        }
    }

    fn mount_phone(&self, phone: &PhoneSpec, root: PathBuf) -> Result<(MountedPhone, Option<PhotoJob>), String> {
        fs::create_dir_all(&root).map_err(|e| format!("create dir {}: {e}", root.display()))?;
        let (clsid_bytes, clsid) = phone_clsid(&phone.id);
        let provider_id = guid_from_bytes(clsid_bytes);
        let (icon_location, status_svgs, look_key, photo_done, photo_job) = self.prepare_phone_icon(phone);
        let photo_fetching = photo_job.as_ref().map(|job| job.wp_id);
        let display = if phone.name.trim().is_empty() { "Phone" } else { phone.name.trim() };
        let root_h = HSTRING::from(root.as_os_str());
        let mut sync_root_id = None;

        if self.register_shell && self.packaged {
            shell::unpin_sidebar(&phone.id, &clsid);
            if let Ok(sid) = status_ui::current_user_sid() {
                // Clean up any pre-rebrand Lumen sync root so upgrades never leave a duplicate sidebar item.
                status_ui::unregister_packaged_sync_root(&super::legacy_sync_root_id(&sid, &phone.id));
                let candidate_id = super::sync_root_id(&sid, &phone.id);
                if is_registered(&root_h) && status_ui::namespace_clsid_for(&candidate_id).is_none() {
                    let _ = unsafe { CfUnregisterSyncRoot(&root_h) };
                }
            }
            match status_ui::register_packaged_sync_root(phone, &root, display, &icon_location) {
                Ok(id) => {
                    log::info!("Registered packaged Explorer sync root {id} for {}", phone.name);
                    sync_root_id = Some(id);
                }
                Err(error) => {
                    log::warn!("Packaged sync root registration failed for {}: {error}; falling back to unpackaged", phone.name);
                }
            }
        } else if self.register_shell && !self.packaged {
            // Reuse an existing packaged sync root instead of overwriting its ProviderId and corrupting placeholders.
            if let Some(id) = status_ui::current_user_sid()
                .ok()
                .map(|sid| super::sync_root_id(&sid, &phone.id))
                .filter(|id| status_ui::namespace_clsid_for(id).is_some())
            {
                if is_registered(&root_h) {
                    log::info!("Reusing existing packaged Explorer sync root {id} for {}", phone.name);
                    sync_root_id = Some(id);
                }
            }
        }

        if sync_root_id.is_none() {
            let version = HSTRING::from(env!("CARGO_PKG_VERSION"));
            let registration = CF_SYNC_REGISTRATION {
                StructSize: std::mem::size_of::<CF_SYNC_REGISTRATION>() as u32,
                ProviderName: w!("PhoneDeskSync"),
                ProviderVersion: PCWSTR(version.as_ptr()),
                SyncRootIdentity: phone.id.as_ptr().cast(),
                SyncRootIdentityLength: phone.id.len() as u32,
                FileIdentity: ptr::null(),
                FileIdentityLength: 0,
                ProviderId: provider_id,
            };
            let policies = CF_SYNC_POLICIES {
                StructSize: std::mem::size_of::<CF_SYNC_POLICIES>() as u32,
                Hydration: CF_HYDRATION_POLICY {
                    Primary: CF_HYDRATION_POLICY_FULL,
                    Modifier: CF_HYDRATION_POLICY_MODIFIER_AUTO_DEHYDRATION_ALLOWED,
                },
                Population: CF_POPULATION_POLICY {
                    Primary: CF_POPULATION_POLICY_FULL,
                    Modifier: CF_POPULATION_POLICY_MODIFIER_NONE,
                },
                InSync: CF_INSYNC_POLICY_NONE,
                HardLink: CF_HARDLINK_POLICY_NONE,
                PlaceholderManagement: CF_PLACEHOLDER_MANAGEMENT_POLICY_DEFAULT,
            };
            let already = is_registered(&root_h);
            let reg_flags = if already {
                CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT | CF_REGISTER_FLAG_UPDATE
            } else {
                CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT
            };
            let reg = unsafe { CfRegisterSyncRoot(&root_h, &registration, &policies, reg_flags) };
            if let Err(err) = reg {
                if already {
                    unsafe { CfRegisterSyncRoot(&root_h, &registration, &policies, CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT) }
                        .map_err(|e| format!("CfRegisterSyncRoot: {e}"))?;
                } else {
                    return Err(format!("CfRegisterSyncRoot: {err}"));
                }
            }
        }

        clean_stale_non_placeholder_dirs(&root, true);

        let packaged_ns = sync_root_id.as_deref().and_then(status_ui::namespace_clsid_for);
        let has_packaged_ns = packaged_ns.is_some();
        let ns_clsid = packaged_ns.unwrap_or_else(|| clsid.clone());
        let context = Arc::new(PhoneContext {
            phone_id: phone.id.clone(),
            root: root.clone(),
            runtime: self.runtime.clone(),
            doors: Arc::clone(&self.doors),
            pool: DataPool::new(4),
            photo_index: thumb::PhotoIndex::new(),
            namespace_clsid: Mutex::new(ns_clsid),
            packaged_namespace: AtomicBool::new(has_packaged_ns),
            spec: Mutex::new(phone.clone()),
            cancels: Mutex::new(HashMap::new()),
            uploads_pending: Mutex::new(HashSet::new()),
            reconciling: AtomicBool::new(false),
            populated: AtomicBool::new(false),
            mounted: AtomicBool::new(true),
            last_sync: Mutex::new(Some(SystemTime::now())),
            status_registry: Arc::clone(&self.status_registry),
        });
        self.thumb_registry.register(&root, Arc::clone(&context));
        let context_ptr = Box::into_raw(Box::new(Arc::clone(&context)));
        let table = [
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_FETCH_PLACEHOLDERS, Callback: Some(on_fetch_placeholders) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_FETCH_DATA, Callback: Some(on_fetch_data) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_CANCEL_FETCH_DATA, Callback: Some(on_cancel_fetch_data) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NOTIFY_DELETE, Callback: Some(on_delete) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NOTIFY_RENAME, Callback: Some(on_rename) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NONE, Callback: None },
        ];
        let connection_key = unsafe {
            CfConnectSyncRoot(
                &root_h,
                table.as_ptr(),
                Some(context_ptr.cast()),
                CF_CONNECT_FLAG_REQUIRE_PROCESS_INFO
                    | CF_CONNECT_FLAG_REQUIRE_FULL_FILE_PATH
                    | CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION,
            )
        }
        .map_err(|e| {
            unsafe { drop(Box::from_raw(context_ptr)) };
            format!("CfConnectSyncRoot: {e}")
        })?;
        let status = if phone.online && phone.storage { CF_PROVIDER_STATUS_IDLE } else { CF_PROVIDER_STATUS_CONNECTIVITY_LOST };
        let _ = unsafe { CfUpdateSyncProviderStatus(connection_key, status) };

        if self.register_shell {
            if let Err(error) = shell::set_search_scope(&root, true) {
                log::warn!("Could not register Explorer search scope: {error}");
            }
        }
        if self.register_shell && sync_root_id.is_none() {
            if let Err(error) = shell::pin_sidebar(&phone.id, &clsid, display, &root, &icon_location) {
                log::warn!("Could not pin {display} in File Explorer sidebar: {error}");
            }
        }

        let stop_event = unsafe { CreateEventW(None, true, false, None) }.unwrap_or_default();
        let watcher = if !stop_event.is_invalid() {
            let watch_ctx = Arc::clone(&context);
            let stop_raw = stop_event.0 as usize;
            thread::Builder::new()
                .name("lumen-explorer-watch".into())
                .spawn(move || watch_uploads(watch_ctx, HANDLE(stop_raw as *mut _)))
                .ok()
        } else {
            None
        };

        Ok((
            MountedPhone {
                clsid,
                sync_root_id,
                root,
                display_name: phone.name.clone(),
                icon_location,
                status_svgs,
                look_key,
                photo_done,
                photo_fetching,
                connection_key,
                context_ptr,
                stop_event,
                watcher,
                _context: context,
            },
            photo_job,
        ))
    }
}

fn default_base_dir() -> PathBuf {
    if let Some(dir) = store::configured_data_dir() {
        return dir.join("explorer");
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(store::data_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("PhoneDeskSync")
}

fn exe_icon_location() -> String {
    std::env::current_exe()
        .map(|exe| format!("{},0", exe.display()))
        .unwrap_or_else(|_| r"C:\Windows\System32\imageres.dll,-109".into())
}

fn guid_from_bytes(bytes: [u8; 16]) -> GUID {
    GUID::from_values(
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        u16::from_le_bytes([bytes[4], bytes[5]]),
        u16::from_le_bytes([bytes[6], bytes[7]]),
        [bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]],
    )
}

fn is_registered(root: &HSTRING) -> bool {
    let mut info = CF_SYNC_ROOT_BASIC_INFO::default();
    unsafe {
        CfGetSyncRootInfoByPath(
            root,
            CF_SYNC_ROOT_INFO_BASIC,
            (&mut info as *mut CF_SYNC_ROOT_BASIC_INFO).cast(),
            std::mem::size_of::<CF_SYNC_ROOT_BASIC_INFO>() as u32,
            None,
        )
        .is_ok()
    }
}

fn context_from_info(info: &CF_CALLBACK_INFO) -> Option<Arc<PhoneContext>> {
    if info.CallbackContext.is_null() {
        return None;
    }
    // SAFETY: `context_ptr` remains valid until after `CfDisconnectSyncRoot` returns in `MountedPhone::drop`.
    let arc_ref = unsafe { &*(info.CallbackContext as *const Arc<PhoneContext>) };
    Some(Arc::clone(arc_ref))
}

fn identity_string(ptr: *const core::ffi::c_void, len: u32) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len as usize) };
    String::from_utf8_lossy(slice).into_owned()
}

fn trouble_to_status(trouble: &Trouble) -> NTSTATUS {
    match trouble {
        Trouble::Refused(Why::Off | Why::NotAllowed, _) => STATUS_CLOUD_FILE_ACCESS_DENIED,
        Trouble::Refused(Why::Gone, _) => STATUS_OBJECT_NAME_NOT_FOUND,
        Trouble::Refused(_, _) => STATUS_CLOUD_FILE_UNSUCCESSFUL,
        Trouble::Broken(_) => STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE,
        Trouble::Here(_) => STATUS_CLOUD_FILE_UNSUCCESSFUL,
    }
}

// ---------------------------------------------------------------------- Cloud Filter callbacks

struct PlaceholdersGuard {
    connection_key: CF_CONNECTION_KEY,
    transfer_key: i64,
    request_key: i64,
    done: bool,
}

impl PlaceholdersGuard {
    fn complete(mut self, status: NTSTATUS) {
        self.done = true;
        let _ = transfer_placeholders_empty(self.connection_key, self.transfer_key, self.request_key, status);
    }

    fn finish(mut self) {
        self.done = true;
    }
}

impl Drop for PlaceholdersGuard {
    fn drop(&mut self) {
        if !self.done {
            let _ = transfer_placeholders_empty(self.connection_key, self.transfer_key, self.request_key, STATUS_CLOUD_FILE_UNSUCCESSFUL);
        }
    }
}

fn transfer_placeholders_empty(connection_key: CF_CONNECTION_KEY, transfer_key: i64, request_key: i64, status: NTSTATUS) -> windows::core::Result<()> {
    let op_info = CF_OPERATION_INFO {
        StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
        Type: CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS,
        ConnectionKey: connection_key,
        TransferKey: transfer_key,
        CorrelationVector: ptr::null(),
        SyncStatus: ptr::null(),
        RequestKey: request_key,
    };
    let mut op_params = CF_OPERATION_PARAMETERS {
        ParamSize: op_param_size::<CF_OPERATION_PARAMETERS_0_4>(),
        ..Default::default()
    };
    op_params.Anonymous.TransferPlaceholders.Flags = if status == STATUS_SUCCESS {
        CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_DISABLE_ON_DEMAND_POPULATION
    } else {
        CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_NONE
    };
    op_params.Anonymous.TransferPlaceholders.CompletionStatus = status;
    op_params.Anonymous.TransferPlaceholders.PlaceholderTotalCount = 0;
    op_params.Anonymous.TransferPlaceholders.PlaceholderArray = ptr::null_mut();
    op_params.Anonymous.TransferPlaceholders.PlaceholderCount = 0;
    unsafe { CfExecute(&op_info, &mut op_params) }
}

// A directory, even with size zero, may have uncrawled children. Keep its lazy fetch enabled.
fn is_empty_file(entry: &Entry) -> bool {
    !entry.folder && entry.size == 0
}

fn ferp_compressed(folder: bool, identity_len: usize) -> bool {
    let header = if folder { 0x6C } else { 0x78 };
    header + ((identity_len + 3) & !3) >= 0x100
}

unsafe extern "system" fn on_fetch_placeholders(info_ptr: *const CF_CALLBACK_INFO, _params_ptr: *const CF_CALLBACK_PARAMETERS) {
    let info = unsafe { &*info_ptr };
    let Some(context) = context_from_info(info) else {
        let _ = transfer_placeholders_empty(info.ConnectionKey, info.TransferKey, info.RequestKey, STATUS_CLOUD_FILE_UNSUCCESSFUL);
        return;
    };
    let connection_key = info.ConnectionKey;
    let transfer_key = info.TransferKey;
    let request_key = info.RequestKey;
    let android_path = identity_string(info.FileIdentity, info.FileIdentityLength);
    let runtime = context.runtime.clone();
    runtime.spawn(async move {
        let guard = PlaceholdersGuard { connection_key, transfer_key, request_key, done: false };
        let Some(door) = (context.doors)(&context.phone_id) else {
            guard.complete(STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE);
            return;
        };
        if !context.spec.lock().unwrap().storage {
            guard.complete(STATUS_CLOUD_FILE_ACCESS_DENIED);
            return;
        }
        let entries = match context.pool.ask_folder(&door, &android_path).await {
            Ok(entries) => entries,
            Err(trouble) => {
                log::debug!("Explorer folder {android_path:?} failed: {trouble}");
                guard.complete(trouble_to_status(&trouble));
                return;
            }
        };
        if !context.ready_to_populate() {
            guard.complete(STATUS_CLOUD_FILE_ACCESS_DENIED);
            return;
        }
        let mut deduped = dedup_windows_names(&entries);
        // Keep uncompressed (< 256-byte FeRp) entries ahead of compressed ones to avoid cldflt.sys batch corruption.
        deduped.sort_by_key(|(_, entry)| ferp_compressed(entry.folder, entry.path.len()));
        let wide_names: Vec<Vec<u16>> = deduped.iter().map(|(name, _)| wide_os(OsStr::new(name))).collect();
        let identities: Vec<Vec<u8>> = deduped.iter().map(|(_, entry)| entry.path.as_bytes().to_vec()).collect();
        let mut placeholders: Vec<CF_PLACEHOLDER_CREATE_INFO> = deduped
            .iter()
            .enumerate()
            .map(|(idx, (_, entry))| {
                let ft = unix_ms_to_filetime(entry.modified);
                let flags = if is_empty_file(entry) {
                    CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC | CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION
                } else {
                    CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC
                };
                CF_PLACEHOLDER_CREATE_INFO {
                    RelativeFileName: PCWSTR(wide_names[idx].as_ptr()),
                    FsMetadata: CF_FS_METADATA {
                        BasicInfo: FILE_BASIC_INFO {
                            CreationTime: ft,
                            LastAccessTime: ft,
                            LastWriteTime: ft,
                            ChangeTime: ft,
                            FileAttributes: if entry.folder { FILE_ATTRIBUTE_DIRECTORY.0 } else { FILE_ATTRIBUTE_NORMAL.0 },
                        },
                        FileSize: if entry.folder { 0 } else { entry.size as i64 },
                    },
                    FileIdentity: identities[idx].as_ptr().cast(),
                    FileIdentityLength: identities[idx].len() as u32,
                    Flags: flags,
                    Result: windows::core::HRESULT(0),
                    CreateUsn: 0,
                }
            })
            .collect();

        let op_info = CF_OPERATION_INFO {
            StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
            Type: CF_OPERATION_TYPE_TRANSFER_PLACEHOLDERS,
            ConnectionKey: connection_key,
            TransferKey: transfer_key,
            CorrelationVector: ptr::null(),
            SyncStatus: ptr::null(),
            RequestKey: request_key,
        };
        let mut op_params = CF_OPERATION_PARAMETERS {
            ParamSize: op_param_size::<CF_OPERATION_PARAMETERS_0_4>(),
            ..Default::default()
        };
        op_params.Anonymous.TransferPlaceholders.Flags = CF_OPERATION_TRANSFER_PLACEHOLDERS_FLAG_DISABLE_ON_DEMAND_POPULATION;
        op_params.Anonymous.TransferPlaceholders.CompletionStatus = STATUS_SUCCESS;
        op_params.Anonymous.TransferPlaceholders.PlaceholderTotalCount = placeholders.len() as i64;
        op_params.Anonymous.TransferPlaceholders.PlaceholderCount = placeholders.len() as u32;
        op_params.Anonymous.TransferPlaceholders.PlaceholderArray = if placeholders.is_empty() { ptr::null_mut() } else { placeholders.as_mut_ptr() };
        if let Err(err) = unsafe { CfExecute(&op_info, &mut op_params) } {
            log::warn!("CfExecute(TransferPlaceholders) failed for {android_path:?}: {err}");
            return;
        }
        guard.finish();
        let at = SystemTime::now();
        *context.last_sync.lock().unwrap() = Some(at);
        context.status_registry.set_last_sync(&context.phone_id, at);
    });
}

struct DataGuard {
    connection_key: CF_CONNECTION_KEY,
    transfer_key: i64,
    request_key: i64,
    offset: i64,
    length: i64,
    done: bool,
}

impl DataGuard {
    fn fail(mut self, status: NTSTATUS) {
        self.done = true;
        let _ = transfer_data(self.connection_key, self.transfer_key, self.request_key, self.offset, self.length, ptr::null(), status);
    }

    fn finish(mut self) {
        self.done = true;
    }
}

impl Drop for DataGuard {
    fn drop(&mut self) {
        if !self.done {
            let _ = transfer_data(self.connection_key, self.transfer_key, self.request_key, self.offset, self.length, ptr::null(), STATUS_CLOUD_FILE_UNSUCCESSFUL);
        }
    }
}

fn transfer_data(
    connection_key: CF_CONNECTION_KEY,
    transfer_key: i64,
    request_key: i64,
    offset: i64,
    length: i64,
    buffer: *const core::ffi::c_void,
    status: NTSTATUS,
) -> windows::core::Result<()> {
    let op_info = CF_OPERATION_INFO {
        StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
        Type: CF_OPERATION_TYPE_TRANSFER_DATA,
        ConnectionKey: connection_key,
        TransferKey: transfer_key,
        CorrelationVector: ptr::null(),
        SyncStatus: ptr::null(),
        RequestKey: request_key,
    };
    let mut op_params = CF_OPERATION_PARAMETERS {
        ParamSize: op_param_size::<CF_OPERATION_PARAMETERS_0_0>(),
        ..Default::default()
    };
    op_params.Anonymous.TransferData.Flags = CF_OPERATION_TRANSFER_DATA_FLAG_NONE;
    op_params.Anonymous.TransferData.CompletionStatus = status;
    op_params.Anonymous.TransferData.Offset = offset;
    op_params.Anonymous.TransferData.Length = length;
    op_params.Anonymous.TransferData.Buffer = buffer;
    unsafe { CfExecute(&op_info, &mut op_params) }
}

unsafe extern "system" fn on_fetch_data(info_ptr: *const CF_CALLBACK_INFO, params_ptr: *const CF_CALLBACK_PARAMETERS) {
    let info = unsafe { &*info_ptr };
    let params = unsafe { &*params_ptr };
    let fetch = unsafe { &params.Anonymous.FetchData };
    let connection_key = info.ConnectionKey;
    let transfer_key = info.TransferKey;
    let request_key = info.RequestKey;
    let file_size = info.FileSize.max(0) as u64;
    let req_offset = fetch.RequiredFileOffset.max(0) as u64;
    let req_length = fetch.RequiredLength.max(0) as u64;
    let aligned_start = align_down_4k(req_offset);
    let aligned_end = align_up_4k(req_offset.saturating_add(req_length), file_size);
    let total_needed = aligned_end.saturating_sub(aligned_start);

    if file_size == 0 || total_needed == 0 {
        let _ = transfer_data(connection_key, transfer_key, request_key, 0, 0, ptr::null(), STATUS_SUCCESS);
        return;
    }

    if is_search_indexer_process(info) {
        let _ = transfer_data(connection_key, transfer_key, request_key, aligned_start as i64, total_needed as i64, ptr::null(), STATUS_CLOUD_FILE_ACCESS_DENIED);
        return;
    }

    let Some(context) = context_from_info(info) else {
        let _ = transfer_data(connection_key, transfer_key, request_key, aligned_start as i64, total_needed as i64, ptr::null(), STATUS_CLOUD_FILE_UNSUCCESSFUL);
        return;
    };
    let android_path = identity_string(info.FileIdentity, info.FileIdentityLength);
    let cancel = context.cancel_flag(transfer_key, request_key);
    let runtime = context.runtime.clone();

    runtime.spawn(async move {
        let mut guard = DataGuard {
            connection_key,
            transfer_key,
            request_key,
            offset: aligned_start as i64,
            length: total_needed as i64,
            done: false,
        };
        let result = stream_file_range(
            &context,
            &android_path,
            connection_key,
            transfer_key,
            request_key,
            aligned_start,
            aligned_end,
            &cancel,
            &mut guard,
        )
        .await;
        context.take_cancel(transfer_key, request_key);
        match result {
            Ok(()) => guard.finish(),
            Err(status) => guard.fail(status),
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn stream_file_range(
    context: &PhoneContext,
    android_path: &str,
    connection_key: CF_CONNECTION_KEY,
    transfer_key: i64,
    request_key: i64,
    aligned_start: u64,
    aligned_end: u64,
    cancel: &AtomicBool,
    guard: &mut DataGuard,
) -> Result<(), NTSTATUS> {
    if cancel.load(Ordering::Relaxed) {
        return Err(STATUS_CLOUD_FILE_REQUEST_CANCELED);
    }
    let door = (context.doors)(&context.phone_id).ok_or(STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE)?;
    if !context.spec.lock().unwrap().storage {
        return Err(STATUS_CLOUD_FILE_ACCESS_DENIED);
    }
    let mut data = Data::open(&door).await.map_err(|t| trouble_to_status(&t))?;
    let _arriving = data.get(What::Path { path: android_path.to_string() }).await.map_err(|t| trouble_to_status(&t))?;

    let mut pos = 0u64;
    let mut write_offset = aligned_start;
    let mut stage = Vec::with_capacity(TRANSFER_CHUNK);
    let total = aligned_end.saturating_sub(aligned_start);

    while let Some(piece) = data.piece().await.map_err(|t| trouble_to_status(&t))? {
        if cancel.load(Ordering::Relaxed) {
            return Err(STATUS_CLOUD_FILE_REQUEST_CANCELED);
        }
        let piece_end = pos.saturating_add(piece.len() as u64);
        if piece_end > aligned_start && pos < aligned_end {
            let take_from = aligned_start.saturating_sub(pos) as usize;
            let take_to = (aligned_end.min(piece_end) - pos) as usize;
            stage.extend_from_slice(&piece[take_from..take_to]);
        }
        pos = piece_end;

        while stage.len() >= TRANSFER_CHUNK {
            transfer_data(
                connection_key,
                transfer_key,
                request_key,
                write_offset as i64,
                TRANSFER_CHUNK as i64,
                stage.as_ptr().cast(),
                STATUS_SUCCESS,
            )
            .map_err(|_| STATUS_CLOUD_FILE_UNSUCCESSFUL)?;
            stage.drain(..TRANSFER_CHUNK);
            write_offset += TRANSFER_CHUNK as u64;
            guard.offset = write_offset as i64;
            guard.length = aligned_end.saturating_sub(write_offset) as i64;
            unsafe {
                let _ = CfReportProviderProgress2(connection_key, transfer_key, request_key, total as i64, (write_offset - aligned_start) as i64, 0);
            }
        }
        if pos >= aligned_end {
            break;
        }
    }

    if !stage.is_empty() {
        let final_offset = write_offset;
        let final_len = stage.len() as u64;
        // Flush any 4K-aligned portion plus final tail (valid because final_offset + final_len == aligned_end).
        if final_offset + final_len != aligned_end {
            return Err(STATUS_CLOUD_FILE_UNSUCCESSFUL);
        }
        transfer_data(
            connection_key,
            transfer_key,
            request_key,
            final_offset as i64,
            final_len as i64,
            stage.as_ptr().cast(),
            STATUS_SUCCESS,
        )
        .map_err(|_| STATUS_CLOUD_FILE_UNSUCCESSFUL)?;
        write_offset += final_len;
        unsafe {
            let _ = CfReportProviderProgress2(connection_key, transfer_key, request_key, total as i64, total as i64, 0);
        }
    }
    if write_offset < aligned_end {
        return Err(STATUS_CLOUD_FILE_UNSUCCESSFUL);
    }
    Ok(())
}

unsafe extern "system" fn on_cancel_fetch_data(info_ptr: *const CF_CALLBACK_INFO, _params_ptr: *const CF_CALLBACK_PARAMETERS) {
    let info = unsafe { &*info_ptr };
    if let Some(context) = context_from_info(info) {
        context.mark_canceled(info.TransferKey, info.RequestKey);
    }
}

fn is_self_process(info: &CF_CALLBACK_INFO) -> bool {
    !info.ProcessInfo.is_null() && unsafe { (*info.ProcessInfo).ProcessId } == std::process::id()
}

fn is_search_indexer_path(image_path: &str) -> bool {
    let name = image_path.rsplit(['\\', '/']).next().unwrap_or(image_path);
    matches!(
        name.to_ascii_lowercase().as_str(),
        "searchprotocolhost.exe" | "searchfilterhost.exe" | "searchindexer.exe"
    )
}

fn is_search_indexer_process(info: &CF_CALLBACK_INFO) -> bool {
    if info.ProcessInfo.is_null() {
        return false;
    }
    let image_path = unsafe { (*info.ProcessInfo).ImagePath };
    if image_path.is_null() {
        return false;
    }
    let path = String::from_utf16_lossy(unsafe { image_path.as_wide() });
    is_search_indexer_path(&path)
}

unsafe extern "system" fn on_delete(info_ptr: *const CF_CALLBACK_INFO, _params_ptr: *const CF_CALLBACK_PARAMETERS) {
    let info = unsafe { &*info_ptr };
    let status = if info.FileIdentityLength == 0 || is_self_process(info) { STATUS_SUCCESS } else { STATUS_ACCESS_DENIED };
    let op_info = CF_OPERATION_INFO {
        StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
        Type: CF_OPERATION_TYPE_ACK_DELETE,
        ConnectionKey: info.ConnectionKey,
        TransferKey: info.TransferKey,
        CorrelationVector: ptr::null(),
        SyncStatus: ptr::null(),
        RequestKey: info.RequestKey,
    };
    let mut op_params = CF_OPERATION_PARAMETERS {
        ParamSize: op_param_size::<CF_OPERATION_PARAMETERS_0_7>(),
        ..Default::default()
    };
    op_params.Anonymous.AckDelete.Flags = CF_OPERATION_ACK_DELETE_FLAG_NONE;
    op_params.Anonymous.AckDelete.CompletionStatus = status;
    let _ = unsafe { CfExecute(&op_info, &mut op_params) };
}

unsafe extern "system" fn on_rename(info_ptr: *const CF_CALLBACK_INFO, _params_ptr: *const CF_CALLBACK_PARAMETERS) {
    let info = unsafe { &*info_ptr };
    let status = if info.FileIdentityLength == 0 || is_self_process(info) { STATUS_SUCCESS } else { STATUS_ACCESS_DENIED };
    let op_info = CF_OPERATION_INFO {
        StructSize: std::mem::size_of::<CF_OPERATION_INFO>() as u32,
        Type: CF_OPERATION_TYPE_ACK_RENAME,
        ConnectionKey: info.ConnectionKey,
        TransferKey: info.TransferKey,
        CorrelationVector: ptr::null(),
        SyncStatus: ptr::null(),
        RequestKey: info.RequestKey,
    };
    let mut op_params = CF_OPERATION_PARAMETERS {
        ParamSize: op_param_size::<CF_OPERATION_PARAMETERS_0_6>(),
        ..Default::default()
    };
    op_params.Anonymous.AckRename.Flags = CF_OPERATION_ACK_RENAME_FLAG_NONE;
    op_params.Anonymous.AckRename.CompletionStatus = status;
    let _ = unsafe { CfExecute(&op_info, &mut op_params) };
}

// ---------------------------------------------------------------------- Data channel helpers

/// Small pool of reusable `/data` WebSocket/Noise connections so recursive `.search-ms` scans
/// and concurrent thumbnail requests avoid repeating handshakes for every folder or image.
pub(crate) struct DataPool {
    permits: Arc<tokio::sync::Semaphore>,
    idle: tokio::sync::Mutex<Vec<Data>>,
}

impl DataPool {
    fn new(max_conns: usize) -> Self {
        Self {
            permits: Arc::new(tokio::sync::Semaphore::new(max_conns.max(1))),
            idle: tokio::sync::Mutex::new(Vec::new()),
        }
    }

    async fn take(&self, door: &Door) -> Result<Data, Trouble> {
        if let Some(conn) = self.idle.lock().await.pop() {
            return Ok(conn);
        }
        Data::open(door).await
    }

    async fn put(&self, conn: Data) {
        self.idle.lock().await.push(conn);
    }

    pub(crate) async fn ask_folder(&self, door: &Door, path: &str) -> Result<Vec<Entry>, Trouble> {
        let _permit = self.permits.acquire().await.map_err(|_| Trouble::Broken("pool closed".into()))?;
        for attempt in 0..2 {
            let mut data = if attempt == 0 { self.take(door).await? } else { Data::open(door).await? };
            match data.ask(&Ask::Folder { path: path.to_string() }).await {
                Ok(Answer::Folder { entries, .. }) => {
                    self.put(data).await;
                    return Ok(entries);
                }
                Ok(_) => {
                    data.close().await;
                    return Err(Trouble::Broken("unexpected folder response".into()));
                }
                Err(Trouble::Broken(_)) if attempt == 0 => continue,
                Err(err @ Trouble::Refused(..)) => {
                    self.put(data).await;
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        }
        Err(Trouble::Broken("folder request failed".into()))
    }

    pub(crate) async fn ask_photos(&self, door: &Door, before: Option<&str>, count: u32) -> Result<(Vec<Photo>, bool), Trouble> {
        let _permit = self.permits.acquire().await.map_err(|_| Trouble::Broken("pool closed".into()))?;
        for attempt in 0..2 {
            let mut data = if attempt == 0 { self.take(door).await? } else { Data::open(door).await? };
            match data.ask(&Ask::Photos { before: before.map(str::to_string), count }).await {
                Ok(Answer::Photos { photos, more }) => {
                    self.put(data).await;
                    return Ok((photos, more));
                }
                Ok(_) => {
                    data.close().await;
                    return Err(Trouble::Broken("unexpected photos response".into()));
                }
                Err(Trouble::Broken(_)) if attempt == 0 => continue,
                Err(err @ Trouble::Refused(..)) => {
                    self.put(data).await;
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        }
        Err(Trouble::Broken("photos request failed".into()))
    }

    pub(crate) async fn whole(&self, door: &Door, what: What, max_bytes: usize) -> Result<Vec<u8>, Trouble> {
        let _permit = self.permits.acquire().await.map_err(|_| Trouble::Broken("pool closed".into()))?;
        for attempt in 0..2 {
            let mut data = if attempt == 0 { self.take(door).await? } else { Data::open(door).await? };
            match data.whole(what.clone(), max_bytes).await {
                Ok(bytes) => {
                    self.put(data).await;
                    return Ok(bytes);
                }
                Err(Trouble::Broken(_)) if attempt == 0 => continue,
                Err(err @ Trouble::Refused(..)) => {
                    self.put(data).await;
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        }
        Err(Trouble::Broken("file request failed".into()))
    }
}

// ---------------------------------------------------------------------- Upload watcher

fn watch_uploads(context: Arc<PhoneContext>, stop_event: HANDLE) {
    let root_wide = wide_os(context.root.as_os_str());
    let dir_handle = unsafe {
        CreateFileW(
            PCWSTR(root_wide.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    };
    let Ok(dir_handle) = dir_handle else { return };
    let io_event = match unsafe { CreateEventW(None, true, false, None) } {
        Ok(event) => event,
        Err(_) => {
            unsafe { let _ = CloseHandle(dir_handle); }
            return;
        }
    };
    let mut buffer = vec![0u32; 16 * 1024];
    let filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;

    loop {
        let mut overlapped = OVERLAPPED { hEvent: io_event, ..Default::default() };
        let mut returned = 0u32;
        let issued = unsafe {
            ReadDirectoryChangesW(
                dir_handle,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * std::mem::size_of::<u32>()) as u32,
                true,
                filter,
                Some(&mut returned),
                Some(&mut overlapped),
                None,
            )
        };
        if let Err(err) = issued {
            if err.code() != ERROR_IO_PENDING.to_hresult() {
                break;
            }
        }
        let handles = [io_event, stop_event];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            let mut bytes = 0u32;
            if unsafe { GetOverlappedResult(dir_handle, &overlapped, &mut bytes, false) }.is_ok() && bytes > 0 {
                let raw = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), bytes as usize) };
                for path in parse_notify_paths(raw, &context.root) {
                    schedule_upload(&context, path);
                }
            }
            unsafe { let _ = windows::Win32::System::Threading::ResetEvent(io_event); }
        } else {
            unsafe {
                let _ = CancelIoEx(dir_handle, Some(&overlapped));
            }
            break;
        }
    }
    unsafe {
        let _ = CloseHandle(io_event);
        let _ = CloseHandle(dir_handle);
    }
}

fn parse_notify_paths(raw: &[u8], root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset + 12 <= raw.len() {
        let next = u32::from_le_bytes(raw[offset..offset + 4].try_into().unwrap()) as usize;
        let action = u32::from_le_bytes(raw[offset + 4..offset + 8].try_into().unwrap());
        let name_len = u32::from_le_bytes(raw[offset + 8..offset + 12].try_into().unwrap()) as usize;
        let wanted = action == FILE_ACTION_ADDED.0 || action == FILE_ACTION_MODIFIED.0 || action == FILE_ACTION_RENAMED_NEW_NAME.0;
        if offset + 12 + name_len <= raw.len() && wanted {
            let units: Vec<u16> = raw[offset + 12..offset + 12 + name_len]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            let rel = String::from_utf16_lossy(&units);
            out.push(root.join(rel));
        }
        if next == 0 {
            break;
        }
        offset = offset.saturating_add(next);
    }
    out
}

fn schedule_upload(context: &Arc<PhoneContext>, path: PathBuf) {
    let name = match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => name,
        None => return,
    };
    if ignored_upload_name(name) {
        return;
    }
    let parent = match path.parent() {
        Some(parent) => parent,
        None => return,
    };
    let lower_name = name.to_lowercase();
    if lower_name.ends_with(".search-ms") {
        return;
    }
    if parent == context.root && (lower_name.ends_with(".lnk") || lower_name == "saved searches") {
        return;
    }
    if parent.parent() == Some(context.root.as_path())
        && parent.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("Saved Searches"))
    {
        return;
    }
    if !context.uploads_pending.lock().unwrap().insert(path.clone()) {
        return;
    }
    let ctx = Arc::clone(context);
    context.runtime.spawn(async move {
        tokio::time::sleep(UPLOAD_DEBOUNCE).await;
        ctx.uploads_pending.lock().unwrap().remove(&path);
        upload_one(&ctx, path).await;
    });
}

async fn upload_one(context: &PhoneContext, path: PathBuf) {
    let Ok(meta) = fs::metadata(&path) else { return };
    if meta.is_dir() || is_placeholder(&path) {
        return;
    }
    let Some(parent) = path.parent() else { return };
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
    let Some(door) = (context.doors)(&context.phone_id) else {
        log::debug!("Explorer upload skipped: phone data door unavailable");
        return;
    };
    if !context.spec.lock().unwrap().storage {
        log::debug!("Explorer upload skipped: storage permission off");
        return;
    }

    // Retry briefly while Explorer finishes writing/releasing the newly copied file.
    let mut std_file = None;
    for _ in 0..10 {
        // Deny write sharing so we wait until Explorer closes the file handle before uploading.
        match fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(&path) {
            Ok(file) => {
                std_file = Some(file);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(150)).await,
        }
    }
    let Some(std_file) = std_file else { return };
    if is_placeholder(&path) {
        return;
    }
    let size = std_file.metadata().map(|m| m.len()).unwrap_or(0);
    let modified = std_file
        .metadata()
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);

    let parent_android = read_placeholder_identity(parent);
    let (to, in_android_folder) = match parent_android {
        Some(ref dir) if !dir.is_empty() => (Place::Path { path: dir.clone() }, true),
        _ if parent == context.root => (Place::Downloads { folder: String::new() }, false),
        _ => return,
    };

    let mut data = match Data::open(&door).await {
        Ok(data) => data,
        Err(err) => {
            log::debug!("Explorer upload skipped for {}: {err}", path.display());
            return;
        }
    };
    let mut file = tokio::fs::File::from_std(std_file);
    match data.put(&mut file, &name, size, modified, to, |_| {}).await {
        Ok(saved_name) => {
            data.close().await;
            drop(file);
            if !super::names::valid_upload_name(&saved_name) {
                log::warn!("Phone returned an invalid Explorer upload name; local copy kept");
                return;
            }
            if in_android_folder {
                let Some(final_path) = super::names::uploaded_path(&path, &saved_name, super::names::rename_no_replace) else {
                    log::warn!("Could not rename Explorer upload without replacing another entry; local copy kept");
                    return;
                };
                if let Some(dir) = parent_android {
                    let android_id = join_android_path(&dir, &saved_name);
                    let _ = convert_to_placeholder(&final_path, &android_id, false);
                }
            } else {
                let _ = fs::remove_file(&path);
            }
        }
        Err(err) => {
            log::warn!("Explorer upload failed for {}: {err}", path.display());
        }
    }
}

// ---------------------------------------------------------------------- Reconciliation

const MAX_CRAWL_DEPTH: usize = 12;
const MAX_CRAWL_DIRS: usize = 5_000;
const CRAWL_CONCURRENCY: usize = 4;

struct ReconcileGuard<'a>(&'a AtomicBool);

impl<'a> ReconcileGuard<'a> {
    fn try_acquire(flag: &'a AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self(flag))
    }
}

impl Drop for ReconcileGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn should_skip_crawl(android_path: &str, name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let normalized = android_path.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split('/').filter(|s| !s.is_empty()).collect();
    segments.windows(2).any(|pair| pair[0] == "android" && (pair[1] == "data" || pair[1] == "obb"))
}

fn crawl_priority(name: &str) -> u8 {
    match name.to_ascii_lowercase().as_str() {
        "dcim" | "download" | "pictures" | "movies" | "music" | "documents" | "recordings" | "audiobooks" | "podcasts" | "notifications" | "ringtones" | "alarms" => 0,
        "android" => 1,
        _ => 2,
    }
}

async fn reconcile_tree(context: &Arc<PhoneContext>) {
    let Some(_guard) = ReconcileGuard::try_acquire(&context.reconciling) else { return };
    context.populated.store(false, Ordering::Relaxed);
    let Some(door) = (context.doors)(&context.phone_id) else { return };
    if !context.ready_to_populate() { return; }
    if !context.photo_index.is_loaded() {
        let ctx = Arc::clone(context);
        let warm_door = door.clone();
        context.runtime.spawn(async move {
            ctx.photo_index.prewarm(&ctx.pool, &warm_door).await;
        });
    }

    let root_entries = match context.pool.ask_folder(&door, "").await {
        Ok(entries) => entries,
        Err(trouble) => {
            log::debug!("Explorer root listing failed: {trouble}");
            return;
        }
    };
    if !context.ready_to_populate()
        || !reconcile_dir(&context.root, &root_entries, true)
        || !mark_dir_populated(&context.root)
    {
        return;
    }

    let mut shortcuts_synced = false;
    let mut complete = true;
    // The same names that reconcile_dir assigned, including collision suffixes.
    for (name, vol) in dedup_windows_names(&root_entries) {
        if !vol.folder { continue; }
        complete &= reconcile_volume(context, &context.root.join(name), vol, &mut shortcuts_synced).await;
    }

    if complete && context.ready_to_populate() {
        context.populated.store(true, Ordering::Relaxed);
        let at = SystemTime::now();
        *context.last_sync.lock().unwrap() = Some(at);
        context.status_registry.set_last_sync(&context.phone_id, at);
        shell::notify_dir_updated(&context.root);
    }
}

fn matches_folder_identity(local_dir: &Path, android_dir: &str) -> bool {
    local_dir.is_dir() && is_placeholder(local_dir)
        && read_placeholder_identity(local_dir).as_deref() == Some(android_dir)
}

async fn reconcile_volume(context: &Arc<PhoneContext>, vol_local: &Path, vol: &Entry, shortcuts_synced: &mut bool) -> bool {
    if !context.ready_to_populate() || !matches_folder_identity(vol_local, &vol.path) { return false; }
    let Some(door) = (context.doors)(&context.phone_id) else { return false };
    let Ok(entries) = context.pool.ask_folder(&door, &vol.path).await else { return false };
    if !context.ready_to_populate() || !matches_folder_identity(vol_local, &vol.path)
        || !reconcile_dir(vol_local, &entries, false) || !mark_dir_populated(vol_local)
    {
        return false;
    }
    if !*shortcuts_synced {
        let ns_clsid = context.namespace_clsid.lock().unwrap().clone();
        shell::sync_shortcuts(
            &context.root,
            vol_local,
            &ns_clsid,
            context.packaged_namespace.load(Ordering::Relaxed),
        );
        *shortcuts_synced = true;
    }
    shell::notify_dir_updated(vol_local);
    populate_volume(context, vol_local, &entries).await
}

type CrawlItem = (PathBuf, String, usize);

fn crawl_children(local_dir: &Path, entries: &[Entry], depth: usize) -> Vec<CrawlItem> {
    if depth > MAX_CRAWL_DEPTH { return Vec::new(); }
    // Deduplicate *before* filtering directories so a file that takes a name
    // also reserves it, exactly as reconcile_dir does.
    let mut folders: Vec<_> = dedup_windows_names(entries).into_iter()
        .filter(|(_, entry)| entry.folder && !should_skip_crawl(&entry.path, &entry.name))
        .map(|(name, entry)| (crawl_priority(&entry.name), local_dir.join(name), entry.path.clone()))
        .collect();
    folders.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    folders.into_iter().map(|(_, local, android)| (local, android, depth)).collect()
}

async fn populate_volume(context: &Arc<PhoneContext>, vol_local: &Path, vol_entries: &[Entry]) -> bool {
    let mut queue: VecDeque<_> = crawl_children(vol_local, vol_entries, 1).into();
    let mut crawled = 0usize;
    let mut complete = true;
    while !queue.is_empty() && crawled < MAX_CRAWL_DIRS {
        let Some(door) = (context.doors)(&context.phone_id) else { return false };
        if !context.ready_to_populate() { return false; }
        let mut batch = tokio::task::JoinSet::new();
        while batch.len() < CRAWL_CONCURRENCY && crawled < MAX_CRAWL_DIRS {
            let Some((local_dir, android_dir, depth)) = queue.pop_front() else { break };
            crawled += 1;
            if !matches_folder_identity(&local_dir, &android_dir) {
                complete = false;
                continue;
            }
            let ctx = Arc::clone(context);
            let door = door.clone();
            batch.spawn(async move {
                let res = ctx.pool.ask_folder(&door, &android_dir).await;
                (local_dir, android_dir, depth, res)
            });
        }
        while let Some(joined) = batch.join_next().await {
            if !context.ready_to_populate() { return false; }
            let Ok((local_dir, android_dir, depth, Ok(entries))) = joined else {
                complete = false;
                continue;
            };
            // Never apply a remote listing to a different placeholder, even
            // if a colliding name or a directory replacement happened in flight.
            if !matches_folder_identity(&local_dir, &android_dir)
                || !reconcile_dir(&local_dir, &entries, false)
                || !mark_dir_populated(&local_dir)
            {
                complete = false;
                continue;
            }
            if depth <= 2 {
                shell::notify_dir_updated(&local_dir);
            }
            queue.extend(crawl_children(&local_dir, &entries, depth + 1));
        }
    }
    // Skipped/capped directories remain lazy; failed attempted listings can
    // retry on the next ready sync. The crawl limit is not a storage limit.
    complete
}

fn reconcile_dir(local_dir: &Path, entries: &[Entry], is_root: bool) -> bool {
    let deduped = dedup_windows_names(entries);
    let mut remote_map: HashMap<String, (String, &Entry)> = HashMap::new();
    for (win_name, entry) in deduped {
        remote_map.insert(win_name.to_lowercase(), (win_name, entry));
    }

    let Some(existing) = list_dir_entries(local_dir) else { return false };
    let mut complete = true;
    let mut existing_lower = HashSet::new();
    for item in existing {
        let lower = item.name.to_lowercase();
        let item_path = local_dir.join(&item.name);
        if is_root && ((!item.is_dir && lower.ends_with(".lnk")) || (item.is_dir && lower == "saved searches")) {
            existing_lower.insert(lower);
            continue;
        }
        existing_lower.insert(lower.clone());
        if let Some((_, remote)) = remote_map.get(&lower) {
            if item.is_dir && remote.folder && !item.is_placeholder {
                if let Err(err) = convert_to_placeholder(&item_path, &remote.path, true) {
                    log::debug!("Could not restore Explorer directory placeholder: {err}");
                    complete = false;
                }
            } else if !item.is_placeholder || item.is_dir != remote.folder
                || read_placeholder_identity(&item_path).as_deref() != Some(remote.path.as_str())
            {
                // A local copy or a placeholder for a different Android name
                // is not safe to rebind or overwrite merely because names collide.
                complete = false;
            } else if !item.is_dir {
                let expected_size = remote.size as i64;
                let expected_ft = unix_ms_to_filetime(remote.modified);
                if item.size != expected_size || (expected_ft != 0 && item.write_time != expected_ft) {
                    complete &= update_placeholder(&item_path, expected_size, expected_ft, remote.path.as_bytes());
                }
            }
        } else if item.is_placeholder {
            if item.is_dir {
                let _ = fs::remove_dir(&item_path);
            } else if unhydrated_size(&item_path) == Some(0) {
                let _ = fs::remove_file(&item_path);
            }
        }
    }

    // Mixed batches can report success yet leave entries unreadable (ERROR_CLOUD_FILE_METADATA_CORRUPT).
    // Submit each identity separately. Never delete a subtree to repair unreadable metadata.
    let directory = HSTRING::from(local_dir.as_os_str());
    for (lower, (name, entry)) in remote_map {
        if existing_lower.contains(&lower) {
            continue;
        }
        let wide_name = wide_os(OsStr::new(&name));
        let ft = unix_ms_to_filetime(entry.modified);
        let flags = if is_empty_file(entry) {
            CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC | CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION
        } else {
            CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC
        };
        let mut info = CF_PLACEHOLDER_CREATE_INFO {
            RelativeFileName: PCWSTR(wide_name.as_ptr()),
            FsMetadata: CF_FS_METADATA {
                BasicInfo: FILE_BASIC_INFO {
                    CreationTime: ft,
                    LastAccessTime: ft,
                    LastWriteTime: ft,
                    ChangeTime: ft,
                    FileAttributes: if entry.folder { FILE_ATTRIBUTE_DIRECTORY.0 } else { FILE_ATTRIBUTE_NORMAL.0 },
                },
                FileSize: if entry.folder { 0 } else { entry.size as i64 },
            },
            FileIdentity: entry.path.as_ptr().cast(),
            FileIdentityLength: entry.path.len() as u32,
            Flags: flags,
            ..Default::default()
        };
        let result = unsafe { CfCreatePlaceholders(&directory, std::slice::from_mut(&mut info), CF_CREATE_FLAG_NONE, None) };
        if let Err(error) = result.and_then(|_| info.Result.ok()) {
            log::warn!("Could not create Explorer placeholder: {error}");
            complete = false;
        }
    }
    complete
}

fn clean_stale_non_placeholder_dirs(dir: &Path, is_root: bool) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if is_root && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("Saved Searches")) {
                continue;
            }
            clean_stale_non_placeholder_dirs(&path, false);
            let is_empty = fs::read_dir(&path).is_ok_and(|mut it| it.next().is_none());
            if is_empty && !is_placeholder(&path) {
                let _ = fs::remove_dir(&path);
            }
        }
    }
}

fn mark_dir_populated(path: &Path) -> bool {
    let path_wide = wide_os(path.as_os_str());
    let Ok(handle) = (unsafe {
        CreateFileW(
            PCWSTR(path_wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }) else {
        return false;
    };
    let result = unsafe {
        CfUpdatePlaceholder(
            handle,
            None,
            None,
            0,
            None,
            CF_UPDATE_FLAG_MARK_IN_SYNC | CF_UPDATE_FLAG_DISABLE_ON_DEMAND_POPULATION,
            None,
            None,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    result.is_ok()
}

// ---------------------------------------------------------------------- Win32 placeholder helpers

struct LocalItem {
    name: String,
    is_dir: bool,
    is_placeholder: bool,
    size: i64,
    write_time: i64,
}

fn list_dir_entries(dir: &Path) -> Option<Vec<LocalItem>> {
    let mut out = Vec::new();
    let pattern = wide_os(OsStr::new(&format!(r"{}\*", dir.display())));
    let mut data = WIN32_FIND_DATAW::default();
    let handle = match unsafe { FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut data) } {
        Ok(handle) => handle,
        Err(error) if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() && dir.is_dir() => return Some(out),
        Err(_) => return None,
    };
    let complete = loop {
        let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
        let name = String::from_utf16_lossy(&data.cFileName[..len]);
        if name != "." && name != ".." {
            let state = unsafe { CfGetPlaceholderStateFromAttributeTag(data.dwFileAttributes, data.dwReserved0) };
            let size = ((data.nFileSizeHigh as i64) << 32) | (data.nFileSizeLow as i64);
            let write_time = ((data.ftLastWriteTime.dwHighDateTime as i64) << 32) | (data.ftLastWriteTime.dwLowDateTime as i64);
            out.push(LocalItem {
                name,
                is_dir: (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0,
                is_placeholder: state.contains(CF_PLACEHOLDER_STATE_PLACEHOLDER),
                size,
                write_time,
            });
        }
        if let Err(error) = unsafe { FindNextFileW(handle, &mut data) } {
            break error.code() == ERROR_NO_MORE_FILES.to_hresult();
        }
    };
    let _ = unsafe { FindClose(handle) };
    complete.then_some(out)
}

fn dir_placeholder_state(path: &Path) -> Option<(bool, bool)> {
    let pattern = wide_os(path.as_os_str());
    let mut data = WIN32_FIND_DATAW::default();
    let handle = unsafe { FindFirstFileW(PCWSTR(pattern.as_ptr()), &mut data) }.ok()?;
    let state = unsafe { CfGetPlaceholderStateFromAttributeTag(data.dwFileAttributes, data.dwReserved0) };
    let _ = unsafe { FindClose(handle) };
    Some((state.contains(CF_PLACEHOLDER_STATE_PLACEHOLDER), state.contains(CF_PLACEHOLDER_STATE_PARTIAL)))
}

fn is_placeholder(path: &Path) -> bool {
    dir_placeholder_state(path).is_some_and(|(placeholder, _)| placeholder)
}

pub(crate) fn read_placeholder_identity(path: &Path) -> Option<String> {
    let path_wide = wide_os(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path_wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()?;
    let mut buf = vec![0u8; std::mem::size_of::<CF_PLACEHOLDER_BASIC_INFO>() + 4096];
    let ok = unsafe { CfGetPlaceholderInfo(handle, CF_PLACEHOLDER_INFO_BASIC, buf.as_mut_ptr().cast(), buf.len() as u32, None) }.is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if !ok {
        return None;
    }
    let info = unsafe { &*(buf.as_ptr() as *const CF_PLACEHOLDER_BASIC_INFO) };
    let id_offset = std::mem::offset_of!(CF_PLACEHOLDER_BASIC_INFO, FileIdentity);
    let len = info.FileIdentityLength as usize;
    if id_offset + len > buf.len() {
        return None;
    }
    Some(String::from_utf8_lossy(&buf[id_offset..id_offset + len]).into_owned())
}

fn unhydrated_size(path: &Path) -> Option<i64> {
    let path_wide = wide_os(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path_wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()?;
    let mut buf = vec![0u8; std::mem::size_of::<CF_PLACEHOLDER_STANDARD_INFO>() + 4096];
    let ok = unsafe { CfGetPlaceholderInfo(handle, CF_PLACEHOLDER_INFO_STANDARD, buf.as_mut_ptr().cast(), buf.len() as u32, None) }.is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if !ok {
        return None;
    }
    let info = unsafe { &*(buf.as_ptr() as *const CF_PLACEHOLDER_STANDARD_INFO) };
    Some(info.OnDiskDataSize)
}

fn convert_to_placeholder(path: &Path, android_id: &str, directory: bool) -> windows::core::Result<()> {
    let path_wide = wide_os(path.as_os_str());
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path_wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }?;
    let flags = if directory {
        CF_CONVERT_FLAG_MARK_IN_SYNC | CF_CONVERT_FLAG_ENABLE_ON_DEMAND_POPULATION
    } else {
        CF_CONVERT_FLAG_MARK_IN_SYNC
    };
    let res = unsafe {
        CfConvertToPlaceholder(handle, Some(android_id.as_ptr().cast()), android_id.len() as u32, flags, None, None)
    };
    let _ = unsafe { CloseHandle(handle) };
    res
}

fn update_placeholder(path: &Path, size: i64, write_time: i64, identity: &[u8]) -> bool {
    let path_wide = wide_os(path.as_os_str());
    let Ok(handle) = (unsafe {
        CreateFileW(
            PCWSTR(path_wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }) else {
        return false;
    };
    let meta = CF_FS_METADATA {
        BasicInfo: FILE_BASIC_INFO {
            CreationTime: write_time,
            LastAccessTime: write_time,
            LastWriteTime: write_time,
            ChangeTime: write_time,
            FileAttributes: FILE_ATTRIBUTE_NORMAL.0,
        },
        FileSize: size,
    };
    let result = unsafe {
        CfUpdatePlaceholder(
            handle,
            Some(&meta),
            Some(identity.as_ptr().cast()),
            identity.len() as u32,
            None,
            CF_UPDATE_FLAG_MARK_IN_SYNC | CF_UPDATE_FLAG_DEHYDRATE,
            None,
            None,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    result.is_ok()
}

fn wide_os(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::data::pretend_phone;
    use lumen::data::Phone as _;

    #[test]
    fn cloud_files_mount_hydrate_protect_and_upload() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let scratch = std::env::temp_dir().join(format!("lumen-explorer-test-{}-{stamp}", std::process::id()));
        let phone_root = scratch.join("phone");
        let sync_base = scratch.join("explorer");
        fs::create_dir_all(&phone_root).unwrap();
        fs::create_dir_all(&sync_base).unwrap();

        let big_bytes: Vec<u8> = (0..(310 * 1024 + 123)).map(|i| (i % 251) as u8).collect();
        fs::write(phone_root.join("notes.txt"), b"hello explorer").unwrap();
        fs::write(phone_root.join("empty.txt"), b"").unwrap();
        fs::create_dir_all(phone_root.join("DCIM/Camera")).unwrap();
        fs::create_dir_all(phone_root.join(".hidden")).unwrap();
        fs::write(phone_root.join(".hidden/late.txt"), b"not advertised").unwrap();
        // Pretend serves this ordinary fixture directory; it is not Android system storage.
        // Its Android/data name is intentionally excluded only by the eager Explorer crawl.
        fs::create_dir_all(phone_root.join("Android/data")).unwrap();
        fs::write(phone_root.join("Android/data/late.txt"), b"lazy skipped").unwrap();
        let deep = (0..MAX_CRAWL_DEPTH + 1).fold(PathBuf::new(), |path, _| path.join("d"));
        fs::create_dir_all(phone_root.join(&deep)).unwrap();
        fs::write(phone_root.join(&deep).join("late.txt"), b"lazy deep").unwrap();
        let downloads = phone_root.join("Download");
        fs::create_dir_all(&downloads).unwrap();
        let mut mixed = Vec::new();
        let long_pad = 150usize.saturating_sub(downloads.to_string_lossy().len() + 12);
        for i in 0..96 {
            let pad = if i % 2 == 0 { 0 } else { long_pad };
            let name = format!("item-{i}-{}.pdf", "x".repeat(pad));
            if i % 13 == 0 {
                fs::create_dir(downloads.join(&name)).unwrap();
            } else {
                fs::write(downloads.join(&name), b"sample").unwrap();
            }
            mixed.push(name);
        }
        fs::write(phone_root.join("DCIM/Camera/big.bin"), &big_bytes).unwrap();
        image::RgbImage::from_pixel(90, 200, image::Rgb([20, 210, 230])).save(phone_root.join("wallpaper-7.jpg")).unwrap();

        let (pretend, door) = rt.block_on(pretend_phone(&phone_root));
        // Fail early if the fixture does not advertise an allowed lazy-discovery target.
        let (places, _) = pretend.folder("").unwrap();
        let (advertised, _) = pretend.folder(&places[0].path).unwrap();
        assert!(!advertised.iter().any(|entry| entry.name == ".hidden"));
        let android = advertised.iter().find(|entry| entry.name == "Android" && entry.folder).unwrap();
        let (android_entries, _) = pretend.folder(&android.path).unwrap();
        let skipped = android_entries.iter().find(|entry| entry.name == "data" && entry.folder).unwrap();
        assert!(should_skip_crawl(&skipped.path, &skipped.name));
        let skipped_identity = skipped.path.clone();
        let (skipped_entries, _) = pretend.folder(&skipped_identity).unwrap();
        assert!(skipped_entries.iter().any(|entry| entry.name == "late.txt" && !entry.folder));
        let doors: Doors = Arc::new(move |id| (id == "phone-1").then(|| door.clone()));
        let explorer = Explorer::new_for_test(rt.handle().clone(), doors, sync_base.clone());
        let spec = PhoneSpec {
            id: "phone-1".into(),
            name: "Test Phone".into(),
            online: true,
            storage: true,
            model: "SM-S938B".into(),
            look: Some(lumen_link::message::Look {
                width: 1440,
                height: 3120,
                corner: Some(108),
                cutouts: vec![[672, 0, 768, 120]],
                colors: vec![0x3080c0],
                wallpaper: Some(7),
            }),
            battery: Some(90),
            storage_used: Some(100),
            storage_total: Some(500),
            ringing: false,
        };
        explorer.sync(true, vec![PhoneSpec { storage: false, ..spec.clone() }]);
        explorer.sync(true, vec![spec]);

        let Some(root) = explorer.path("phone-1") else {
            let _ = fs::remove_dir_all(&scratch);
            eprintln!("Cloud Files sync root unsupported in this environment; skipping.");
            return;
        };

        // Use an external process so `CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION` behaves just like File Explorer.
        let ext_read = |file: &Path| -> Vec<u8> {
            let out = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &format!(
                    "$b=[IO.File]::ReadAllBytes('{}'); [Console]::OpenStandardOutput().Write($b,0,$b.Length)",
                    file.display().to_string().replace('\'', "''")
                )])
                .output()
                .expect("powershell read");
            assert!(out.status.success(), "read failed: {}", String::from_utf8_lossy(&out.stderr));
            out.stdout
        };

        // 1. Common root and subfolder placeholders populate automatically; lazy fallback remains enabled.
        let wait_for = |dir: &Path, expected: &str| {
            let mut last = Vec::new();
            for _ in 0..40 {
                if dir.is_dir() {
                    let out = std::process::Command::new("cmd")
                        .args(["/C", "dir", "/B"])
                        .arg(dir)
                        .output()
                        .expect("cmd dir");
                    if out.status.success() {
                        last = String::from_utf8_lossy(&out.stdout)
                            .lines()
                            .map(|l| l.trim().to_string())
                            .filter(|l| !l.is_empty())
                            .collect();
                        if last.iter().any(|n| n == expected) {
                            return last;
                        }
                    }
                }
                thread::sleep(Duration::from_millis(100));
            }
            panic!("timed out waiting for {expected} in {} (got {last:?})", dir.display());
        };
        let top = wait_for(&root, "Internal storage");
        assert!(top.iter().any(|n| n == "Internal storage"), "top={top:?}");

        // 2. Subfolder listing populates automatically (including nested DCIM/Camera).
        let vol = root.join("Internal storage");
        let inside = wait_for(&vol, "DCIM");
        for name in ["DCIM", "Download", "notes.txt", "empty.txt"] {
            assert!(inside.iter().any(|n| n == name), "missing {name} in {inside:?}");
        }
        wait_for(&vol.join("DCIM/Camera"), "big.bin");
        // The real phone protocol omits dot-prefixed entries, independent of lazy population.
        assert!(!inside.iter().any(|name| name == ".hidden"));
        assert!(!vol.join(".hidden").exists(), "unadvertised hidden directory must not become a placeholder");
        // An advertised directory skipped by the eager policy must remain browsable on demand.
        wait_for(&vol.join("Android"), "data");
        let lazy = vol.join("Android/data");
        assert_eq!(read_placeholder_identity(&lazy).as_deref(), Some(skipped_identity.as_str()));
        wait_for(&lazy, "late.txt");
        assert_eq!(ext_read(&lazy.join("late.txt")), b"lazy skipped");
        // Enumerate one level at a time as a user would navigate a lazy nested folder.
        let mut current = vol.clone();
        for part in deep.components() {
            let name = part.as_os_str().to_str().unwrap();
            wait_for(&current, name);
            current.push(part.as_os_str());
        }
        wait_for(&current, "late.txt");
        assert_eq!(ext_read(&current.join("late.txt")), b"lazy deep");
        // A directory listing can succeed even when individual Cloud Files identities are unreadable.
        let local_downloads = vol.join("Download");
        for _ in 0..80 {
            if list_dir_entries(&local_downloads).is_some_and(|items| items.len() == mixed.len()) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        for name in &mixed {
            let id = read_placeholder_identity(&local_downloads.join(name)).expect("read Download placeholder metadata");
            assert!(id.ends_with(name), "wrong identity for {name}");
        }

        // 3. Hydrate small, empty, and multi-chunk unaligned files.
        assert_eq!(ext_read(&vol.join("notes.txt")), b"hello explorer");
        assert_eq!(ext_read(&vol.join("empty.txt")), b"");
        assert_eq!(ext_read(&vol.join("DCIM/Camera/big.bin")), big_bytes);

        // 4. External delete and rename of placeholders are refused.
        let notes = vol.join("notes.txt");
        let del = std::process::Command::new("cmd").args(["/C", "del", "/F", "/Q"]).arg(&notes).status().expect("run del");
        assert!(notes.exists(), "external delete should be blocked (status={del})");
        let ren = std::process::Command::new("cmd").args(["/C", "ren"]).arg(&notes).arg("moved.txt").status().expect("run ren");
        assert!(notes.exists() && !vol.join("moved.txt").exists(), "external rename should be blocked (status={ren})");

        // 5. Upload by writing a new file into the phone folder.
        let upload_local = vol.join("Download/from_pc.txt");
        let upload_remote = phone_root.join("Download/from_pc.txt");
        fs::write(&upload_local, b"uploaded via explorer").expect("write upload");
        let mut uploaded = false;
        for _ in 0..40 {
            if upload_remote.is_file() && is_placeholder(&upload_local) {
                uploaded = true;
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
        assert!(uploaded, "upload did not land on pretend phone or convert to placeholder");
        assert_eq!(fs::read(&upload_remote).unwrap(), b"uploaded via explorer");

        // 5b. Wallpaper icon renders asynchronously into icons dir.
        let icons_dir = sync_base.join("icons");
        let mut got_wp_icon = false;
        for _ in 0..40 {
            let found = fs::read_dir(&icons_dir)
                .into_iter()
                .flatten()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with("-w7.ico"));
            if found {
                got_wp_icon = true;
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        assert!(got_wp_icon, "expected wallpaper icon (-w7.ico) in {}", icons_dir.display());

        // 6. Clean unmount & cleanup.
        explorer.sync(false, vec![]);
        assert!(explorer.path("phone-1").is_none());
        assert!(!root.exists(), "unmount should remove empty sync root");
        assert!(!icons_dir.exists(), "unmount should remove cached icons directory");
        let _ = fs::remove_dir_all(&scratch);
    }

    #[test]
    fn crawl_skips_hidden_and_android_private_dirs() {
        assert!(should_skip_crawl("Internal storage/DCIM/.thumbnails", ".thumbnails"));
        assert!(should_skip_crawl("Internal storage/.trash", ".trash"));
        assert!(should_skip_crawl("Internal storage/Android/data", "data"));
        assert!(should_skip_crawl("Internal storage/Android/obb/com.example.game", "com.example.game"));
        assert!(should_skip_crawl("Internal storage\\Android\\Data\\foo", "foo"));
        assert!(!should_skip_crawl("Internal storage/DCIM", "DCIM"));
        assert!(!should_skip_crawl("Internal storage/Download", "Download"));
        assert!(!should_skip_crawl("Internal storage/Android/media/com.whatsapp/WhatsApp/Media", "Media"));
    }

    #[test]
    fn directory_flags_keep_lazy_population_and_crawl_uses_exact_collision_names() {
        let entries = vec![
            Entry { name: "Foo".into(), path: "vol/Foo".into(), ..Default::default() },
            Entry { name: "foo".into(), path: "vol/foo".into(), folder: true, ..Default::default() },
            Entry { name: "FOO".into(), path: "vol/FOO".into(), folder: true, ..Default::default() },
            Entry { name: ".hidden".into(), path: "vol/.hidden".into(), folder: true, ..Default::default() },
        ];
        assert!(is_empty_file(&entries[0]));
        assert!(!is_empty_file(&entries[1]));
        assert!(!is_empty_file(&entries[3]));
        let parent = Path::new("root");
        let mapped = crawl_children(parent, &entries, 1);
        assert!(mapped.contains(&(parent.join("foo (2)"), "vol/foo".into(), 1)));
        assert!(mapped.contains(&(parent.join("FOO (3)"), "vol/FOO".into(), 1)));
        assert_eq!(mapped.len(), 2);
        assert!(crawl_children(parent, &entries, MAX_CRAWL_DEPTH + 1).is_empty());
    }

    #[test]
    fn crawl_prioritizes_saved_search_folders() {
        for name in [
            "DCIM", "Download", "Pictures", "Movies", "Music", "Documents",
            "Recordings", "Audiobooks", "Podcasts", "Notifications", "Ringtones", "Alarms",
        ] {
            assert_eq!(crawl_priority(name), 0, "expected priority 0 for {name}");
            assert_eq!(crawl_priority(&name.to_ascii_lowercase()), 0);
        }
        assert_eq!(crawl_priority("Android"), 1);
        assert_eq!(crawl_priority("android"), 1);
        assert_eq!(crawl_priority("RandomFolder"), 2);
    }

    #[test]
    fn search_indexer_paths_are_detected() {
        assert!(is_search_indexer_path(r"\Device\HarddiskVolume3\Windows\System32\SearchProtocolHost.exe"));
        assert!(is_search_indexer_path(r"C:\Windows\System32\SearchFilterHost.exe"));
        assert!(is_search_indexer_path("SearchIndexer.exe"));
        assert!(!is_search_indexer_path(r"C:\Windows\explorer.exe"));
        assert!(!is_search_indexer_path(r"C:\Windows\System32\DllHost.exe"));
        assert!(!is_search_indexer_path(r"C:\Program Files\WindowsApps\Photos.exe"));
    }

    #[test]
    fn reconcile_guard_prevents_overlap_and_releases_on_drop() {
        let flag = AtomicBool::new(false);
        let guard = ReconcileGuard::try_acquire(&flag).expect("first acquire should succeed");
        assert!(ReconcileGuard::try_acquire(&flag).is_none(), "second acquire should be blocked");
        drop(guard);
        assert!(ReconcileGuard::try_acquire(&flag).is_some(), "re-acquire after drop should succeed");
    }

    #[test]
    fn ferp_compression_threshold_matches_cldflt_boundary() {
        assert!(!ferp_compressed(false, 132));
        assert!(ferp_compressed(false, 133));
        assert!(!ferp_compressed(true, 144));
        assert!(ferp_compressed(true, 145));
    }
}
