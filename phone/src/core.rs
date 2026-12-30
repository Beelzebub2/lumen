//! What lives as long as Lumen's process: the settings, the PIN guard, the async runtime, and the web server that
//! viewers and linked PCs connect to. Started once, by `Bridge.start` from the Application, before any activity or
//! service; the UI and the services read it and change it.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use lumen_link::message::{Call, Command, Media, Offered};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, oneshot, watch};

use crate::peer::Frame;
use crate::gate::PinGuard;
use crate::meter::Meter;
use crate::store::Store;
use crate::ui::{Check, Control, Remote, Speaking, Update};

/// At most this many viewers watch at once.
pub const MAX_VIEWERS: usize = 4;

static CORE: OnceLock<Core> = OnceLock::new();

pub struct Core {
    pub store: Store,
    pub files_dir: PathBuf,
    pub guard: PinGuard,
    pub runtime: Runtime,
    /// How this phone calls itself: its Android device name.
    pub name: String,
    state: Mutex<State>,
    /// True while the screen is shared; viewers end when it turns false.
    sharing: watch::Sender<bool>,
    /// The encoder's pictures, for every viewer.
    pub frames: broadcast::Sender<Frame>,
    /// The phone's sound, for every viewer.
    pub sound: broadcast::Sender<crate::sound::Packet>,
    /// Whether viewers may control the phone.
    pub control: watch::Sender<Control>,
    /// Something for one viewer, by its number.
    pub to_viewer: broadcast::Sender<(u64, ToViewer)>,
    /// What goes to linked PCs.
    pub link_out: broadcast::Sender<Out>,
    /// Process-local authority and actual Android find-phone playback state.
    pub(crate) ring: crate::ring::RingState,
    pub link_cancels: Mutex<HashMap<String, (u64, oneshot::Sender<()>)>>,
    link_state: Mutex<LinkState>,
    /// Counts changes the person made to the settings, so running links and viewers can react.
    settings_changed: watch::Sender<u64>,
    /// Counts changes of the network the phone reaches the internet over: links through a server start again.
    pub network: watch::Sender<u64>,
    /// Counts links on the local network that came or went.
    pub lan_changed: watch::Sender<u64>,
    /// Counts changes of the local network reported by Android, so active links probe immediately.
    network_epoch: watch::Sender<u64>,
    /// Counts when this phone may look different: another wallpaper, or one that PCs may now see.
    look_epoch: watch::Sender<u64>,
    /// Counts when the person opens Lumen, so links whose PC left without a word don't look alive.
    looked_at_epoch: watch::Sender<u64>,
    /// Cached desktop wallpaper bytes for each saved PC: `pc_id -> (sequence, jpeg/png bytes)`.
    pc_wallpapers: Mutex<HashMap<String, (u64, Arc<Vec<u8>>)>>,
    pc_wallpaper_seq: AtomicU64,
    pc_wallpapers_epoch: watch::Sender<u64>,
    listeners: Mutex<Vec<Box<dyn Fn() + Send + Sync>>>,
    addresses: Mutex<(Option<Instant>, Vec<Ipv4Addr>)>,
}

/// What the UI shows about the core.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// The port the web server listens on, once it does.
    pub port: Option<u16>,
    pub viewers: Vec<Viewer>,
    /// Why the server or sharing could not start.
    pub problem: Option<String>,
    /// PCs linked now.
    pub linked: Vec<LinkedPc>,
    /// The PC whose sound plays here.
    pub speaker: Option<SpeakerPc>,
    /// The PC that shows its screen here, by name.
    pub presenting: Option<String>,
    /// A newer Lumen, once one is found.
    pub update: Option<Update>,
    pub check: Check,
    pub meter: Meter,
    /// Where Remote Link stands, by the saved PC's ID; nothing for a PC where there is nothing to say.
    pub remote: std::collections::HashMap<String, Remote>,
    pub google_sign_in: lumen_link::remote::GoogleAvailability,
}

#[derive(Clone, Debug)]
pub enum ToViewer {
    /// On its signaling WebSocket.
    Signal(serde_json::Value),
    /// On its control channel.
    Control(serde_json::Value),
    /// It has to go: its PC came back from another network.
    Leave,
}

#[derive(Clone, Debug)]
pub struct SpeakerPc {
    /// The saved PC's ID.
    pub pc: String,
    pub name: String,
    pub speaking: Speaking,
}

#[derive(Clone, Debug, Default)]
pub struct LinkedPc {
    /// This link's own number.
    pub link: u64,
    /// The saved PC's ID.
    pub pc: String,
    pub name: String,
    /// It can send its sound.
    pub plays: bool,
    /// What it asks for, such as what is copied on this phone.
    pub wants: lumen_link::message::Wants,
    /// It takes copied pictures, not only text.
    pub pictures: bool,
    /// It can follow this phone to a server.
    pub joins: bool,
    /// Its link goes through a server: the two are on different networks.
    pub away: bool,
    /// It takes files sent from this phone.
    pub files: bool,
    /// It opens web pages sent from this phone.
    pub links: bool,
    /// It lets this phone be its mouse and keyboard.
    pub remote: bool,
    /// It shows this phone its screen.
    pub screen: bool,
    /// The way for video to it through the server, with the server's name.
    pub door: Option<(String, lumen_link::door::Door)>,
    /// What the person set up there for this phone to run.
    pub commands: Vec<Command>,
    /// What plays there.
    pub media: Media,
}

/// Something for linked PCs.
#[derive(Clone, Debug)]
pub struct Out {
    pub message: lumen_link::Message,
    /// The person sent it on purpose (the share sheet's "Send to PC"): it goes even with clipboard sync off.
    pub shared: bool,
    /// Only for this saved PC, by its ID.
    pub to: Option<String>,
}

impl Out {
    pub fn new(message: lumen_link::Message) -> Out {
        Out { message, shared: false, to: None }
    }
}

/// What links share: the phone's last status, app icons, and the clipboard's recent past.
#[derive(Clone, Debug, Default)]
pub struct LinkState {
    pub status: Option<lumen_link::Status>,
    /// App icons as base64 PNG, by package name.
    pub icons: std::collections::HashMap<String, String>,
    /// Hash of the last copy sent or received from a PC, to suppress echo loops for both text and pictures.
    pub last_clip_hash: Option<u64>,
    /// Most recent copy queued while no PC was linked, kept briefly in memory for the next reconnect.
    pub pending_clip: Option<(Instant, lumen_link::message::Clip, u64)>,
    /// Text the person sent on purpose while no PC was linked, and when: the next PC to link gets it, for a while.
    pub shared: Option<(Instant, lumen_link::message::Clip)>,
    /// Last notification sent to Android's LinkService, to avoid redundant JNI calls.
    pub service_notice: Option<(bool, String, String)>,
    /// Port currently announced over mDNS, or `None` when not announced.
    pub announced: Option<u16>,
    /// What plays on this phone, and when Android said so.
    pub media: Option<(Instant, Media)>,
    /// The call this phone is in, or that rings.
    pub call: Call,
    /// Files sent to "Send to PC" while no PC was linked, and when: the next PC to link gets them, for a while.
    pub shared_files: Option<(Instant, Vec<Offered>)>,
    /// What was on its way to a PC that turned out to be gone.
    pub unproven: Vec<crate::link::Unproven>,
}

#[derive(Clone, Debug)]
pub struct Viewer {
    pub id: u64,
    pub address: IpAddr,
    /// The saved PC's name, for a PC that used its key.
    pub pc: Option<String>,
    /// The saved PC's own ID.
    pub pc_id: Option<String>,
    /// Watches from another network.
    pub remote: bool,
    /// Gets the picture.
    pub live: bool,
}

/// Starts the core, once; later calls change nothing.
pub fn start(files: PathBuf, name: String) {
    if CORE.get().is_some() {
        return;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("lumen").enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            log::error!("No runtime: {error}");
            return;
        }
    };
    let store = Store::open(&files);
    store.import(|| crate::jvm::call_string("oldSettings", "()Ljava/lang/String;", &[]));
    let saved_ids: Vec<String> = store.get().pcs.iter().map(|pc| pc.id.clone()).collect();
    let (loaded_wallpapers, next_seq) = load_pc_wallpapers(&files, &saved_ids);
    let core = Core {
        store,
        files_dir: files,
        guard: PinGuard::default(),
        runtime,
        name,
        state: Mutex::new(State::default()),
        sharing: watch::channel(false).0,
        frames: broadcast::channel(16).0,
        sound: broadcast::channel(50).0,
        control: watch::channel(Control::Setup).0,
        to_viewer: broadcast::channel(32).0,
        link_out: broadcast::channel(256).0,
        ring: crate::ring::RingState::default(),
        link_cancels: Mutex::new(HashMap::new()),
        link_state: Mutex::new(LinkState::default()),
        settings_changed: watch::channel(0).0,
        network: watch::channel(0).0,
        lan_changed: watch::channel(0).0,
        network_epoch: watch::channel(0).0,
        look_epoch: watch::channel(0).0,
        looked_at_epoch: watch::channel(0).0,
        pc_wallpapers: Mutex::new(loaded_wallpapers),
        pc_wallpaper_seq: AtomicU64::new(next_seq),
        pc_wallpapers_epoch: watch::channel(0).0,
        listeners: Mutex::new(Vec::new()),
        addresses: Mutex::new((None, Vec::new())),
    };
    if CORE.set(core).is_err() {
        return;
    }
    let core = get().unwrap();
    core.runtime.spawn(crate::server::run(core));
    crate::shelf::watch(&core.store.get());
    core.runtime.spawn(crate::remote::supervise(core));
    core.runtime.spawn(crate::remote::revocations(core));
    crate::link::sync_service(core);
    core.on_change(move || crate::widgets::refresh(core));
    core.on_change(move || crate::control::watch_copies(core));
    crate::widgets::refresh(core);
    log::info!("Core started for {}", core.name);
}

/// The core, once started.
pub fn get() -> Option<&'static Core> {
    CORE.get()
}

impl Core {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap());
        self.notify();
    }

    /// Calls `listener` after every change the UI should show.
    pub fn on_change(&self, listener: impl Fn() + Send + Sync + 'static) {
        self.listeners.lock().unwrap().push(Box::new(listener));
    }

    pub fn notify(&self) {
        for listener in self.listeners.lock().unwrap().iter() {
            listener();
        }
    }

    /// Lists a viewer if fewer than `limit` are watching. False when all slots are taken.
    pub fn add_viewer(&self, viewer: Viewer, limit: usize) -> bool {
        let added = {
            let mut state = self.state.lock().unwrap();
            let room = state.viewers.len() < limit;
            if room {
                state.viewers.push(viewer);
            }
            room
        };
        self.notify();
        crate::share::viewers_changed(self);
        crate::share::describe(self);
        added
    }

    pub fn remove_viewer(&self, id: u64) {
        self.change(|state| {
            state.viewers.retain(|viewer| viewer.id != id);
            state.meter.forget(id);
        });
        crate::share::viewers_changed(self);
        crate::share::describe(self);
    }

    pub fn link_state(&self) -> LinkState {
        self.link_state.lock().unwrap().clone()
    }

    pub fn link_state_mut<T>(&self, change: impl FnOnce(&mut LinkState) -> T) -> T {
        change(&mut self.link_state.lock().unwrap())
    }

    /// Changes the settings for the person, then tells whoever watches them.
    pub fn change_settings(&self, change: impl FnOnce(&mut crate::store::Settings)) {
        let old_pin = self.store.get().pin;
        self.store.update(change);
        if self.store.get().pin != old_pin {
            self.guard.reset();
        }
        self.settings_updated();
    }

    /// The settings changed: running links, the notification and the announcement follow.
    pub fn settings_updated(&self) {
        crate::ring::settings_changed(self);
        let settings = self.store.get();
        self.link_state_mut(|state| {
            if state.pending_clip.as_ref().is_some_and(|(_, clip, _)| !settings.sends_copy(clip.sensitive) || settings.pcs.is_empty()) {
                state.pending_clip = None;
                state.last_clip_hash = None;
            }
            state.unproven.retain(|one| one.may_wait(&settings));
        });
        self.settings_changed.send_modify(|count| *count += 1);
        let removed = {
            // Pair membership, the map and its files must agree even if an old link is still draining.
            let mut map = self.pc_wallpapers.lock().unwrap();
            let saved_ids: Vec<String> = self.store.get().pcs.into_iter().map(|pc| pc.id).collect();
            let before = map.len();
            map.retain(|id, _| saved_ids.contains(id));
            prune_pc_wallpaper_files(&self.files_dir, &saved_ids) || map.len() != before
        };
        if removed {
            self.pc_wallpapers_epoch.send_modify(|count| *count += 1);
        }
        crate::control::refresh(self);
        crate::link::sync_service(self);
        crate::speaker::set_mix(settings.speaker_mix);
        crate::shelf::watch(&settings);
        self.sync_announcement(false);
        self.notify();
    }

    pub fn watch_settings(&self) -> watch::Receiver<u64> {
        self.settings_changed.subscribe()
    }

    pub fn watch_network(&self) -> watch::Receiver<u64> {
        self.network_epoch.subscribe()
    }

    pub fn network_changed(&self) {
        *self.addresses.lock().unwrap() = (None, Vec::new());
        self.network_epoch.send_modify(|count| *count += 1);
        crate::link::sync_service(self);
        self.notify();
    }

    pub fn watch_look(&self) -> watch::Receiver<u64> {
        self.look_epoch.subscribe()
    }

    pub fn look_changed(&self) {
        self.look_epoch.send_modify(|count| *count += 1);
        self.notify();
    }

    pub fn watch_looked_at(&self) -> watch::Receiver<u64> {
        self.looked_at_epoch.subscribe()
    }

    pub fn watch_pc_wallpapers(&self) -> watch::Receiver<u64> {
        self.pc_wallpapers_epoch.subscribe()
    }

    pub fn pc_wallpapers(&self) -> HashMap<String, (u64, Arc<Vec<u8>>)> {
        self.pc_wallpapers.lock().unwrap().clone()
    }

    /// Saves or clears a linked PC's desktop wallpaper in memory and on disk.
    pub fn set_pc_wallpaper(&self, pc_id: &str, bytes: Option<Vec<u8>>) {
        let changed = {
            let mut map = self.pc_wallpapers.lock().unwrap();
            let saved = self.store.get().pcs.iter().any(|pc| pc.id == pc_id);
            update_saved_wallpaper(&mut map, &self.pc_wallpaper_seq, &self.files_dir, pc_id, saved, bytes)
        };
        if changed {
            self.pc_wallpapers_epoch.send_modify(|count| *count += 1);
            self.notify();
        }
    }

    /// The person looks at Lumen now.
    pub fn looked_at(&self) {
        self.looked_at_epoch.send_modify(|count| *count += 1);
    }

    pub fn sharing(&self) -> bool {
        *self.sharing.borrow()
    }

    /// Follows whether the screen is shared.
    pub fn watch_sharing(&self) -> watch::Receiver<bool> {
        self.sharing.subscribe()
    }

    pub fn set_sharing(&self, on: bool) {
        self.sharing.send_replace(on);
        self.sync_announcement(true);
        self.notify();
    }

    pub(crate) fn sync_announcement(&self, force: bool) {
        let desired = (self.store.get().link || self.sharing()).then(|| self.state().port).flatten();
        let changed = self.link_state_mut(|state| {
            if !force && state.announced == desired {
                false
            } else {
                state.announced = desired;
                true
            }
        });
        if !changed {
            return;
        }
        match desired {
            Some(port) => crate::link::announce(self, port),
            None => crate::link::unannounce(),
        }
    }

    /// The phone's local network addresses, best first; looked up again at most every two seconds.
    pub fn addresses(&self) -> Vec<Ipv4Addr> {
        let mut cached = self.addresses.lock().unwrap();
        if cached.0.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
            *cached = (Some(Instant::now()), crate::net::lan_addresses());
        }
        cached.1.clone()
    }

    /// The address to type into a browser, when the phone has one.
    pub fn url(&self) -> Option<String> {
        let port = self.state().port?;
        let address = *self.addresses().first()?;
        Some(if port == 80 { format!("http://{address}") } else { format!("http://{address}:{port}") })
    }

    /// Identical HTTP and UDP discovery response, with the same off switch.
    pub(crate) fn discovery_info(&self, via: crate::net::Discovery, remote: std::net::IpAddr) -> Option<String> {
        if !via.permits(remote) { return None; }
        let live = self.sharing();
        let (id, link) = self.store.discovery_identity(live)?;
        let port = self.state.lock().unwrap().port;
        crate::net::discovery_payload(&self.name, &id, live, link, port)
    }
}

/// Called with the cache locked, after reading the current saved PCs under the same lock.
fn update_saved_wallpaper(
    map: &mut HashMap<String, (u64, Arc<Vec<u8>>)>, seq: &AtomicU64, files: &std::path::Path,
    pc_id: &str, saved: bool, bytes: Option<Vec<u8>>,
) -> bool {
    if !saved || !safe_pc_id(pc_id) {
        return false;
    }
    match bytes {
        Some(bytes) => {
            if map.get(pc_id).is_some_and(|(_, existing)| existing.as_slice() == bytes.as_slice()) {
                return false;
            }
            let _ = save_pc_wallpaper_file(files, pc_id, &bytes);
            map.insert(pc_id.to_owned(), (seq.fetch_add(1, Ordering::Relaxed) + 1, Arc::new(bytes)));
            true
        }
        None => {
            let _ = std::fs::remove_file(pc_wallpapers_dir(files).join(format!("{pc_id}.img")));
            map.remove(pc_id).is_some()
        }
    }
}

fn safe_pc_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn pc_wallpapers_dir(files_dir: &std::path::Path) -> PathBuf {
    files_dir.join("pc-wallpapers")
}

fn save_pc_wallpaper_file(files_dir: &std::path::Path, pc_id: &str, bytes: &[u8]) -> std::io::Result<()> {
    let dir = pc_wallpapers_dir(files_dir);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{pc_id}.img"));
    let tmp = dir.join(format!("{pc_id}.img.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &path)
}

fn load_pc_wallpapers(files_dir: &std::path::Path, saved_ids: &[String]) -> (HashMap<String, (u64, Arc<Vec<u8>>)>, u64) {
    let dir = pc_wallpapers_dir(files_dir);
    let mut map = HashMap::new();
    let mut seq = 0u64;
    for id in saved_ids {
        if !safe_pc_id(id) {
            continue;
        }
        let path = dir.join(format!("{id}.img"));
        if let Ok(bytes) = std::fs::read(&path) {
            if bytes.len() <= lumen_link::MAX_SHOWN && lumen_link::message::is_picture(&bytes) {
                seq += 1;
                map.insert(id.clone(), (seq, Arc::new(bytes)));
            }
        }
    }
    (map, seq)
}

fn prune_pc_wallpaper_files(files_dir: &std::path::Path, saved_ids: &[String]) -> bool {
    let Ok(entries) = std::fs::read_dir(pc_wallpapers_dir(files_dir)) else { return false };
    let mut pruned = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".img").or_else(|| s.strip_suffix(".img.tmp"))) else { continue };
        if !saved_ids.iter().any(|saved| saved == id) {
            pruned |= std::fs::remove_file(entry.path()).is_ok();
        }
    }
    pruned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_wallpaper_after_forget_cannot_recreate_cache() {
        let root = std::env::temp_dir().join(format!("lumen-forget-wallpaper-{}", std::process::id()));
        let mut map = HashMap::new();
        let seq = AtomicU64::new(0);
        assert!(update_saved_wallpaper(&mut map, &seq, &root, "pc", true, Some(vec![1])));
        let dir = pc_wallpapers_dir(&root);
        std::fs::write(dir.join("pc.img.tmp"), b"unfinished").unwrap();
        map.clear();
        assert!(prune_pc_wallpaper_files(&root, &[]));
        assert!(!update_saved_wallpaper(&mut map, &seq, &root, "pc", false, Some(vec![2])));
        assert!(map.is_empty());
        assert!(!dir.join("pc.img").exists() && !dir.join("pc.img.tmp").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn saves_loads_and_prunes_pc_wallpapers() {
        let root = std::env::temp_dir().join(format!("lumen-pc-wp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let jpeg = b"\xff\xd8\xff\xe0test-jpeg";
        save_pc_wallpaper_file(&root, "pc-one", jpeg).unwrap();
        save_pc_wallpaper_file(&root, "pc-two", jpeg).unwrap();
        let (loaded, seq) = load_pc_wallpapers(&root, &["pc-one".into(), "pc-two".into()]);
        assert_eq!(seq, 2);
        assert_eq!(loaded["pc-one"].1.as_slice(), jpeg);
        assert!(prune_pc_wallpaper_files(&root, &["pc-one".into()]));
        let (after, _) = load_pc_wallpapers(&root, &["pc-one".into(), "pc-two".into()]);
        assert!(after.contains_key("pc-one") && !after.contains_key("pc-two"));
        assert!(!safe_pc_id("../escape"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
