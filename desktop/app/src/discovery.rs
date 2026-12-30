//! Finds Lumen phones on the local network.
//!
//! Phones announce themselves over mDNS while they share (`_lumen._tcp`). Some networks and firewalls drop
//! mDNS, so a sweep of this PC's own /24 networks backs it up, and an address can also be typed by hand. Every
//! phone is confirmed through its `/info` page before it is listed, and checked again every few seconds so
//! phones that stop sharing drop off the list. A linked phone that says all this on its link is left alone: every
//! check wakes a phone that sleeps.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

use crate::store::Store;

const SERVICE_TYPE: &str = "_lumen._tcp.local.";
/// The phone serves on the first free port of this range, almost always the first.
const FIRST_PORT: u16 = 8080;
const LAST_PORT: u16 = 8090;
const ACTIVE_CHECK: Duration = Duration::from_secs(5);
const IDLE_CHECK: Duration = Duration::from_secs(15);
const NUDGE_BACKOFF_SECS: [u64; 5] = [3, 6, 12, 20, 30];
const FIRST_SWEEP_DELAY: Duration = Duration::from_millis(1200);
const UDP_WINDOW: Duration = Duration::from_millis(400);
/// A phone is dropped after this many failed checks in a row.
const MAX_MISSES: u8 = 2;
const SWEEP_PARALLEL: usize = 256;

/// How a phone was found. Shown in the list, and a typed address is kept even when mDNS also finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    Nearby,
    Search,
    Added,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Phone {
    pub id: String,
    pub name: String,
    /// `ip:port` of the phone's viewer.
    pub address: String,
    pub via: Via,
    /// The phone shares its screen now. A phone with Link on stays listed while it does not.
    pub live: bool,
    /// The phone takes links (`/link`).
    pub link: bool,
    /// The phone supports pairing over `/link` without screen sharing.
    pub pair: bool,
    /// Tells one mDNS announcement of this phone from the next: another one means that it came back to the network.
    /// `None` while mDNS doesn't reach this PC, or for a phone that doesn't say.
    #[serde(skip)]
    pub announced: Option<String>,
}

impl Phone {
    /// One on another network, whose screen comes through a server.
    pub fn away(id: &str, name: &str) -> Phone {
        Phone { id: id.into(), name: name.into(), address: String::new(), via: Via::Added, live: false, link: true, pair: false, announced: None }
    }
}

/// The list as the window shows it. The revision grows with every change, so the window can tell an answer
/// that was overtaken by a newer list on the way.
#[derive(Clone, Debug, Serialize)]
pub struct Snapshot {
    pub revision: u64,
    pub phones: Vec<Phone>,
}

/// The phone's `/info` page.
#[derive(Deserialize)]
struct Info {
    app: String,
    name: String,
    id: String,
    /// Phones from before Link only answer while they share.
    #[serde(default = "sharing")]
    live: bool,
    #[serde(default)]
    link: u32,
    #[serde(default)]
    pair: bool,
    #[serde(default)]
    port: Option<u16>,
}

fn sharing() -> bool {
    true
}

struct Entry {
    name: String,
    address: SocketAddr,
    via: Via,
    misses: u8,
    /// The mDNS instance this phone was announced as, to match its withdrawal.
    mdns_name: Option<String>,
    announced: Option<String>,
    /// For a phone added by address: where mDNS or the search last saw it, used if that address stops answering.
    fallback: Option<(SocketAddr, Via)>,
    live: bool,
    link: bool,
    pair: bool,
}

/// What a failed check means for a phone.
#[derive(Debug, PartialEq, Eq)]
enum Miss {
    /// Not yet enough failures in a row, or the phone has moved on to another address.
    Wait,
    /// The typed address stopped answering; the phone is now listed where it was last seen.
    Moved,
    Gone,
}

impl Entry {
    fn new(name: String, address: SocketAddr, via: Via, mdns_name: Option<String>) -> Self {
        Self { name, address, via, misses: 0, mdns_name, announced: None, fallback: None, live: true, link: false, pair: false }
    }

    /// Takes in a new sighting of this phone. Returns true when what the list shows changed.
    fn update(&mut self, name: String, address: SocketAddr, via: Via, mdns_name: Option<String>) -> bool {
        let before = (self.name.clone(), self.address, self.via);
        self.name = name;
        if mdns_name.is_some() {
            self.mdns_name = mdns_name;
        }
        match (self.via, via) {
            (_, Via::Added) => {
                self.address = address;
                self.via = Via::Added;
            }
            // The address the user typed stays in use while it answers.
            (Via::Added, seen) => {
                if address != self.address {
                    self.fallback = Some((address, seen));
                }
            }
            // A search finds phones mDNS already knows; keep saying how it was found first.
            (_, Via::Search) => self.address = address,
            (_, seen) => {
                self.address = address;
                self.via = seen;
            }
        }
        if self.fallback.is_some_and(|(other, _)| other == self.address) {
            self.fallback = None;
        }
        if address == self.address {
            self.misses = 0;
        }
        before != (self.name.clone(), self.address, self.via)
    }

    /// Counts a failed check of `address`.
    fn miss(&mut self, address: SocketAddr) -> Miss {
        if address != self.address {
            return Miss::Wait;
        }
        self.misses += 1;
        if self.misses < MAX_MISSES {
            return Miss::Wait;
        }
        match self.fallback.take() {
            Some((other, via)) => {
                self.address = other;
                self.via = via;
                self.misses = 0;
                Miss::Moved
            }
            None => Miss::Gone,
        }
    }
}

pub struct Discovery {
    store: Arc<Store>,
    runtime: tokio::runtime::Handle,
    notify: Arc<dyn Fn() + Send + Sync>,
    on_network_change: Arc<dyn Fn() + Send + Sync>,
    client: reqwest::Client,
    phones: Mutex<HashMap<String, Entry>>,
    /// Phones whose link says whether they are there and share their screen.
    told_by_link: Mutex<HashSet<String>>,
    revision: AtomicU64,
    searching: AtomicBool,
    probing: AtomicBool,
    active: AtomicBool,
    mdns_restart: Arc<Notify>,
    check_wake: Arc<Notify>,
    nudge_failures: Mutex<u32>,
}

impl Discovery {
    pub fn start(
        store: Arc<Store>,
        runtime: tokio::runtime::Handle,
        notify: Arc<dyn Fn() + Send + Sync>,
        on_network_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let discovery = Arc::new(Self::resting(store, runtime, notify, on_network_change));
        discovery.runtime.spawn(discovery.clone().browse());
        discovery.runtime.spawn(discovery.clone().keep_checking());
        // Probe remembered addresses and send a single-packet UDP discovery query immediately.
        discovery.nudge();
        // If mDNS and UDP stay silent (blocked by a firewall or the router), look around once by address.
        let first_search = discovery.clone();
        discovery.runtime.spawn(async move {
            tokio::time::sleep(FIRST_SWEEP_DELAY).await;
            if first_search.is_empty() || first_search.missing_saved_link_phone() {
                first_search.search().await;
            }
        });
        discovery
    }

    /// One that doesn't look for phones yet.
    pub(crate) fn resting(
        store: Arc<Store>,
        runtime: tokio::runtime::Handle,
        notify: Arc<dyn Fn() + Send + Sync>,
        on_network_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let client = reqwest::Client::builder()
            // Phones are on the local network: never go through a proxy, never keep sockets open.
            .no_proxy()
            .pool_max_idle_per_host(0)
            .connect_timeout(Duration::from_millis(700))
            .timeout(Duration::from_millis(1800))
            .build()
            .expect("HTTP client without TLS always builds");
        Self {
            store,
            runtime,
            notify,
            on_network_change,
            client,
            phones: Mutex::new(HashMap::new()),
            told_by_link: Mutex::new(HashSet::new()),
            revision: AtomicU64::new(0),
            searching: AtomicBool::new(false),
            probing: AtomicBool::new(false),
            active: AtomicBool::new(true),
            mdns_restart: Arc::new(Notify::new()),
            check_wake: Arc::new(Notify::new()),
            nudge_failures: Mutex::new(0),
        }
    }

    pub fn phones(&self) -> Vec<Phone> {
        let phones = self.phones.lock().unwrap();
        let mut list: Vec<Phone> = phones
            .iter()
            .map(|(id, entry)| Phone {
                id: id.clone(),
                name: entry.name.clone(),
                address: entry.address.to_string(),
                via: entry.via,
                live: entry.live,
                link: entry.link,
                pair: entry.pair,
                announced: entry.announced.clone(),
            })
            .collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        list
    }

    pub fn phone(&self, id: &str) -> Option<Phone> {
        let phones = self.phones.lock().unwrap();
        let entry = phones.get(id)?;
        Some(Phone {
            id: id.to_string(),
            name: entry.name.clone(),
            address: entry.address.to_string(),
            via: entry.via,
            live: entry.live,
            link: entry.link,
            pair: entry.pair,
            announced: entry.announced.clone(),
        })
    }

    pub fn is_searching(&self) -> bool {
        self.searching.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> Snapshot {
        // Read the revision first: a change made meanwhile is in the list, and its own publish follows.
        let revision = self.revision.load(Ordering::SeqCst);
        Snapshot { revision, phones: self.phones() }
    }

    /// Tells the window the current list.
    pub fn publish(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
        (self.notify)();
    }

    /// The link to this phone says whether it shares its screen (`live`), so there is no need to ask it.
    pub fn told(&self, id: &str, live: bool) {
        self.told_by_link.lock().unwrap().insert(id.to_string());
        let changed = self.phones.lock().unwrap().get_mut(id).is_some_and(|entry| {
            entry.misses = 0;
            std::mem::replace(&mut entry.live, live) != live
        });
        if changed {
            self.publish();
        }
    }

    /// The link to this phone ended: ask it again, starting now.
    pub fn not_told(&self, id: &str) {
        if self.told_by_link.lock().unwrap().remove(id) {
            self.check_wake.notify_one();
        }
    }

    pub(crate) fn is_told(&self, id: &str) -> bool {
        self.told_by_link.lock().unwrap().contains(id)
    }

    /// Where the phones are that need no asking, so that looking for another one leaves them alone too.
    fn told_addresses(&self) -> HashSet<SocketAddr> {
        let told = self.told_by_link.lock().unwrap().clone();
        let phones = self.phones.lock().unwrap();
        phones.iter().filter(|(id, _)| told.contains(*id)).map(|(_, entry)| entry.address).collect()
    }

    /// Notes a phone's mDNS announcement. True when there is no need to look at the phone for it.
    fn note_announcement(&self, id: &str, instance: &str, stamp: &str, addresses: &[SocketAddr]) -> bool {
        let told = self.is_told(id);
        let back = {
            let mut phones = self.phones.lock().unwrap();
            let Some(entry) = phones.get_mut(id) else { return false };
            entry.mdns_name = Some(instance.to_string());
            if !told || !addresses.contains(&entry.address) {
                entry.announced = Some(stamp.to_string());
                return false;
            }
            std::mem::replace(&mut entry.announced, Some(stamp.to_string())).as_deref() != Some(stamp)
        };
        if back {
            (self.notify)();
        }
        true
    }

    fn is_empty(&self) -> bool {
        self.phones.lock().unwrap().is_empty()
    }

    fn missing_saved_link_phone(&self) -> bool {
        let settings = self.store.get();
        if !settings.link {
            return false;
        }
        let phones = self.phones.lock().unwrap();
        settings.phones.iter().any(|(id, saved)| saved.link && !phones.contains_key(id))
    }

    fn missing_manual_address(&self) -> bool {
        let settings = self.store.get();
        if settings.addresses.is_empty() {
            return false;
        }
        let listed: HashSet<String> = self.phones.lock().unwrap().values().map(|entry| entry.address.to_string()).collect();
        settings.addresses.iter().any(|address| !listed.contains(address))
    }

    /// Switches between foreground (5 s, all phones) and tray (15 s, saved phones only) discovery checks. Neither asks
    /// phones whose link tells.
    pub fn set_active(&self, active: bool) {
        let was = self.active.swap(active, Ordering::SeqCst);
        if active && !was {
            *self.nudge_failures.lock().unwrap() = 0;
            self.check_wake.notify_one();
        }
    }

    /// Triggers an immediate probe of remembered addresses and a LAN UDP discovery broadcast.
    pub fn nudge(self: &Arc<Self>) {
        *self.nudge_failures.lock().unwrap() = 0;
        self.nudge_inner();
    }

    fn nudge_inner(self: &Arc<Self>) {
        if self.probing.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            this.probe_fast().await;
            this.probing.store(false, Ordering::SeqCst);
        });
    }

    async fn probe_fast(self: &Arc<Self>) {
        let known = Arc::clone(self);
        let udp = Arc::clone(self);
        let known_task = self.runtime.spawn(async move { known.probe_known().await });
        let udp_task = self.runtime.spawn(async move { udp.udp_probe().await });
        let _ = tokio::join!(known_task, udp_task);
    }

    async fn probe_known(self: &Arc<Self>) {
        let addresses = self.store.known_addresses();
        if addresses.is_empty() {
            return;
        }
        let told = self.told_addresses();
        let mut probes = JoinSet::new();
        for text in addresses {
            let Some(address) = text.parse::<SocketAddr>().ok().filter(|address| !told.contains(address)) else { continue };
            let this = Arc::clone(self);
            probes.spawn(async move {
                let info = this.probe(address).await?;
                this.remember(info, address, Via::Nearby, None);
                Some(())
            });
        }
        while probes.join_next().await.is_some() {}
    }

    async fn udp_probe(self: &Arc<Self>) {
        let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else { return };
        let _ = socket.set_broadcast(true);
        let mut targets = broadcast_targets();
        let told = self.told_addresses();
        for text in self.store.known_addresses() {
            if let Some(address) = text.parse::<SocketAddr>().ok().filter(|address| !told.contains(address)) {
                let target = SocketAddr::new(address.ip(), lumen_link::DISCOVERY_PORT);
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
        }
        for target in targets {
            let _ = socket.send_to(lumen_link::DISCOVERY_QUERY, target).await;
        }
        let deadline = tokio::time::Instant::now() + UDP_WINDOW;
        let mut seen = HashSet::new();
        let mut buf = [0u8; 1024];
        loop {
            let recv = tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await;
            let Ok(Ok((len, remote))) = recv else { break };
            let IpAddr::V4(ip) = remote.ip() else { continue };
            let Some((_, port)) = parse_udp_reply(&buf[..len]) else { continue };
            let address = SocketAddr::new(IpAddr::V4(ip), port);
            if told.contains(&address) || !seen.insert(address) {
                continue;
            }
            let this = Arc::clone(self);
            self.runtime.spawn(async move {
                if let Some(info) = this.probe(address).await {
                    this.remember(info, address, Via::Nearby, None);
                }
            });
        }
    }

    /// Asks `address` whether a Lumen phone serves there.
    async fn probe(&self, address: SocketAddr) -> Option<Info> {
        let response = self.client.get(format!("http://{address}/info")).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let info: Info = response.json().await.ok()?;
        let valid = info.app == "lumen" && !info.id.is_empty() && info.id.len() <= 64;
        valid.then_some(info)
    }

    fn remember(&self, info: Info, address: SocketAddr, via: Via, mdns_name: Option<String>) {
        let name = clean_name(&info.name);
        let id = info.id;
        let (live, link, pair) = (info.live, info.link >= 1, info.pair);
        let changed = {
            let mut phones = self.phones.lock().unwrap();
            let entry = phones.entry(id.clone());
            let (entry, changed) = match entry {
                std::collections::hash_map::Entry::Occupied(entry) => {
                    let entry = entry.into_mut();
                    let changed = entry.update(name, address, via, mdns_name);
                    (entry, changed)
                }
                std::collections::hash_map::Entry::Vacant(entry) => (entry.insert(Entry::new(name, address, via, mdns_name)), true),
            };
            let flags_changed = (entry.live, entry.link, entry.pair) != (live, link, pair);
            entry.live = live;
            entry.link = link;
            entry.pair = pair;
            changed || flags_changed
        };
        if self.store.saved_key(&id).is_some() {
            self.store.remember_address(&id, &address.to_string());
        }
        if changed {
            *self.nudge_failures.lock().unwrap() = 0;
            self.publish();
        }
    }

    // ------------------------------------------------------------------ mDNS

    async fn browse(self: Arc<Self>) {
        loop {
            let daemon = match ServiceDaemon::new() {
                Ok(daemon) => daemon,
                Err(error) => {
                    eprintln!("mDNS unavailable: {error}");
                    return;
                }
            };
            let events = match daemon.browse(SERVICE_TYPE) {
                Ok(events) => events,
                Err(error) => {
                    eprintln!("mDNS browse failed: {error}");
                    let _ = daemon.shutdown();
                    return;
                }
            };
            let mut restart = false;
            loop {
                tokio::select! {
                    _ = self.mdns_restart.notified() => {
                        restart = true;
                        break;
                    }
                    event = events.recv_async() => match event {
                        Ok(ServiceEvent::ServiceResolved(service)) => {
                            let port = service.port;
                            let addresses: Vec<Ipv4Addr> = service.get_addresses_v4().into_iter().collect();
                            let instance = service.fullname.clone();
                            let addresses: Vec<SocketAddr> = addresses.into_iter().map(|ip| SocketAddr::new(IpAddr::V4(ip), port)).collect();
                            let says = |key: &str| service.get_property_val_str(key).map(str::to_string);
                            let said = says("id").zip(says("n"));
                            if said.as_ref().is_some_and(|(id, stamp)| self.note_announcement(id, &instance, stamp, &addresses)) {
                                continue;
                            }
                            let this = self.clone();
                            self.runtime.spawn(async move {
                                for address in addresses {
                                    if let Some(info) = this.probe(address).await {
                                        let id = info.id.clone();
                                        this.remember(info, address, Via::Nearby, Some(instance));
                                        if let (Some((said, stamp)), Some(entry)) = (said, this.phones.lock().unwrap().get_mut(&id)) {
                                            entry.announced = Some(stamp).filter(|_| said == id);
                                        }
                                        break;
                                    }
                                }
                            });
                        }
                        Ok(ServiceEvent::ServiceRemoved(_, instance)) => {
                            // Android withdraws and repeats announcements when the network changes; trust the phone.
                            let known = {
                                let phones = self.phones.lock().unwrap();
                                phones
                                    .iter()
                                    .find(|(_, entry)| entry.mdns_name.as_deref() == Some(instance.as_str()))
                                    .map(|(id, entry)| (id.clone(), entry.address))
                            };
                            // One that sleeps answers no mDNS; its link knows whether it is there.
                            if let Some((id, address)) = known.filter(|(id, _)| !self.is_told(id)) {
                                if self.probe(address).await.is_none() {
                                    self.forget(&id);
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
            let _ = daemon.shutdown();
            if !restart {
                break;
            }
        }
    }

    fn forget(&self, id: &str) {
        let removed = self.phones.lock().unwrap().remove(id).is_some();
        if removed {
            self.publish();
        }
    }

    // ------------------------------------------------------------------ checks

    async fn keep_checking(self: Arc<Self>) {
        let mut last_sig = local_v4_signature();
        let mut next_nudge = tokio::time::Instant::now();
        loop {
            let interval = if self.active.load(Ordering::SeqCst) { ACTIVE_CHECK } else { IDLE_CHECK };
            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                _ = self.check_wake.notified() => {}
            }
            let active = self.active.load(Ordering::SeqCst);
            let sig = local_v4_signature();
            if sig != last_sig {
                last_sig = sig;
                self.mdns_restart.notify_one();
                (self.on_network_change)();
                next_nudge = tokio::time::Instant::now();
                self.nudge();
            } else if self.missing_saved_link_phone() || (active && self.missing_manual_address()) {
                let now = tokio::time::Instant::now();
                if now >= next_nudge {
                    let delay = {
                        let mut failures = self.nudge_failures.lock().unwrap();
                        let delay = nudge_backoff(*failures);
                        *failures = failures.saturating_add(1);
                        delay
                    };
                    next_nudge = now + delay;
                    self.nudge_inner();
                }
            } else {
                *self.nudge_failures.lock().unwrap() = 0;
                next_nudge = tokio::time::Instant::now();
            }
            let known: Vec<(String, SocketAddr)> = {
                let saved = self.store.get().phones;
                let told = self.told_by_link.lock().unwrap().clone();
                let phones = self.phones.lock().unwrap();
                phones
                    .iter()
                    .filter(|(id, _)| (active || saved.contains_key(*id)) && !told.contains(*id))
                    .map(|(id, entry)| (id.clone(), entry.address))
                    .collect()
            };
            let mut checks = JoinSet::new();
            for (id, address) in known {
                let this = self.clone();
                checks.spawn(async move { (id, address, this.probe(address).await) });
            }
            while let Some(Ok((id, address, info))) = checks.join_next().await {
                match info {
                    Some(info) if info.id == id => {
                        let via = self.phones.lock().unwrap().get(&id).map(|entry| entry.via);
                        if let Some(via) = via {
                            self.remember(info, address, via, None);
                        }
                    }
                    // Another phone took this address.
                    Some(info) => {
                        self.forget(&id);
                        self.remember(info, address, Via::Search, None);
                    }
                    None => {
                        let miss = self.phones.lock().unwrap().get_mut(&id).map(|entry| entry.miss(address));
                        match miss {
                            Some(Miss::Moved) => self.publish(),
                            Some(Miss::Gone) => self.forget(&id),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ search and typed addresses

    /// Looks for phones on every address of this PC's local networks. Returns how many phones are listed after.
    pub async fn search(self: &Arc<Self>) -> usize {
        if self.searching.swap(true, Ordering::SeqCst) {
            return self.phones.lock().unwrap().len();
        }
        (self.notify)();
        self.probe_fast().await;
        let hosts = sweep_hosts();
        // The usual port everywhere first, so most phones show up within a second.
        self.sweep(&hosts, FIRST_PORT..=FIRST_PORT).await;
        self.sweep(&hosts, FIRST_PORT + 1..=LAST_PORT).await;
        self.searching.store(false, Ordering::SeqCst);
        (self.notify)();
        self.phones.lock().unwrap().len()
    }

    async fn sweep(self: &Arc<Self>, hosts: &[Ipv4Addr], ports: std::ops::RangeInclusive<u16>) {
        let permits = Arc::new(Semaphore::new(SWEEP_PARALLEL));
        let mut probes = JoinSet::new();
        let told = self.told_addresses();
        for port in ports {
            for ip in hosts {
                let address = SocketAddr::new(IpAddr::V4(*ip), port);
                if told.contains(&address) {
                    continue;
                }
                let this = self.clone();
                let permits = permits.clone();
                probes.spawn(async move {
                    let _permit = permits.acquire_owned().await.ok()?;
                    let info = this.probe(address).await?;
                    this.remember(info, address, Via::Search, None);
                    Some(())
                });
            }
        }
        while probes.join_next().await.is_some() {}
    }

    /// Adds a phone by the address shown in the Lumen app, such as `192.168.1.20:8080`.
    pub async fn add(self: &Arc<Self>, text: &str) -> Result<Phone, String> {
        let candidates = parse_address(text)?;
        let mut probes = JoinSet::new();
        for address in candidates {
            let this = self.clone();
            probes.spawn(async move { this.probe(address).await.map(|info| (info, address)) });
        }
        while let Some(result) = probes.join_next().await {
            if let Ok(Some((info, address))) = result {
                let id = info.id.clone();
                self.remember(info, address, Via::Added, None);
                return self.phone(&id).ok_or_else(|| "The phone went away.".to_string());
            }
        }
        Err("No PhoneDeskSync phone answered at that address. Check that PhoneDeskSync is open and on the same Wi-Fi.".into())
    }
}

/// Window label for a phone; labels allow only a few characters.
pub fn window_label(id: &str) -> String {
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
    format!("phone-{safe}")
}

fn nudge_backoff(failures: u32) -> Duration {
    let index = (failures as usize).min(NUDGE_BACKOFF_SECS.len() - 1);
    Duration::from_secs(NUDGE_BACKOFF_SECS[index])
}

fn clean_name(name: &str) -> String {
    let trimmed: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
    let trimmed = trimmed.trim();
    if trimmed.is_empty() { "Phone".to_string() } else { trimmed.to_string() }
}

/// Accepts `ip`, `ip:port` or a pasted `http://ip:port/` link. Without a port, every port the phone may use.
fn parse_address(text: &str) -> Result<Vec<SocketAddr>, String> {
    let trimmed = text.trim();
    let bare = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    if let Ok(address) = bare.parse::<SocketAddr>() {
        return Ok(vec![address]);
    }
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return Ok((FIRST_PORT..=LAST_PORT).map(|port| SocketAddr::new(ip, port)).collect());
    }
    Err("Type the address shown in the PhoneDeskSync app, for example 192.168.1.20:8080.".into())
}

/// Active non-virtual private IPv4 interfaces as `(address, netmask)`.
fn usable_v4_interfaces() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    const VIRTUAL: [&str; 7] = ["vethernet", "virtual", "vmware", "hyper-v", "wsl", "loopback", "tailscale"];
    let mut found = Vec::new();
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        let if_addrs::IfAddr::V4(v4) = &interface.addr else { continue };
        let name = interface.name.to_lowercase();
        let usable = interface.oper_status == if_addrs::IfOperStatus::Up
            && !interface.is_p2p
            && !v4.is_loopback()
            && !v4.is_link_local()
            && v4.ip.is_private()
            && !VIRTUAL.iter().any(|word| name.contains(word));
        if usable {
            found.push((v4.ip, v4.netmask));
        }
    }
    found
}

fn local_v4_signature() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let mut sig = usable_v4_interfaces();
    sig.sort();
    sig.dedup();
    sig
}

fn subnet_broadcast(ip: Ipv4Addr, netmask: Ipv4Addr) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(ip) | !u32::from(netmask))
}

fn broadcast_targets() -> Vec<SocketAddr> {
    let mut targets = BTreeSet::new();
    for (ip, netmask) in usable_v4_interfaces() {
        targets.insert(subnet_broadcast(ip, netmask));
    }
    targets.insert(Ipv4Addr::BROADCAST);
    targets.into_iter().map(|ip| SocketAddr::new(IpAddr::V4(ip), lumen_link::DISCOVERY_PORT)).collect()
}

fn parse_udp_reply(bytes: &[u8]) -> Option<(Info, u16)> {
    let info: Info = serde_json::from_slice(bytes).ok()?;
    let valid = info.app == "lumen" && !info.id.is_empty() && info.id.len() <= 64;
    if !valid {
        return None;
    }
    let port = info.port.unwrap_or(FIRST_PORT);
    (port > 0).then_some((info, port))
}

/// Every other address of this PC's private IPv4 networks, one /24 per network adapter. Virtual adapters
/// (WSL, Hyper-V, VPNs) are skipped: phones are not there.
fn sweep_hosts() -> Vec<Ipv4Addr> {
    let mut own = HashSet::new();
    let mut networks = BTreeSet::new();
    for (ip, _) in usable_v4_interfaces() {
        own.insert(ip);
        let [a, b, c, _] = ip.octets();
        networks.insert([a, b, c]);
    }
    networks
        .into_iter()
        .flat_map(|[a, b, c]| (1..=254).map(move |d| Ipv4Addr::new(a, b, c, d)))
        .filter(|ip| !own.contains(ip))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typed_addresses() {
        assert_eq!(parse_address("192.168.1.20:8081").unwrap(), vec!["192.168.1.20:8081".parse().unwrap()]);
        assert_eq!(parse_address(" http://10.0.0.7:8080/ ").unwrap(), vec!["10.0.0.7:8080".parse().unwrap()]);
        assert_eq!(parse_address("10.0.0.7").unwrap().len(), 11);
        assert!(parse_address("phone.local").is_err());
        assert!(parse_address("").is_err());
    }

    #[test]
    fn labels_keep_only_safe_characters() {
        assert_eq!(window_label("3f2a-9c..//x"), "phone-3f2a-9cx");
    }

    fn at(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn typed_address_stays_while_it_answers() {
        let mut entry = Entry::new("A7".into(), at("127.0.0.1:28080"), Via::Added, None);
        assert!(!entry.update("A7".into(), at("192.168.1.173:8080"), Via::Nearby, Some("A7._lumen".into())));
        assert_eq!((entry.address, entry.via), (at("127.0.0.1:28080"), Via::Added));
        assert_eq!(entry.mdns_name.as_deref(), Some("A7._lumen"));

        assert_eq!(entry.miss(at("127.0.0.1:28080")), Miss::Wait);
        assert_eq!(entry.miss(at("127.0.0.1:28080")), Miss::Moved);
        assert_eq!((entry.address, entry.via), (at("192.168.1.173:8080"), Via::Nearby));
        assert_eq!(entry.miss(at("192.168.1.173:8080")), Miss::Wait);
        assert_eq!(entry.miss(at("192.168.1.173:8080")), Miss::Gone);
    }

    #[test]
    fn found_phones_follow_their_address() {
        let mut entry = Entry::new("A7".into(), at("192.168.1.173:8080"), Via::Nearby, None);
        assert!(entry.update("A7".into(), at("192.168.1.174:8080"), Via::Search, None));
        assert_eq!((entry.address, entry.via), (at("192.168.1.174:8080"), Via::Nearby));
        assert!(entry.update("A7".into(), at("10.0.0.5:8080"), Via::Added, None));
        assert_eq!((entry.address, entry.via), (at("10.0.0.5:8080"), Via::Added));
        assert!(entry.update("Galaxy A7".into(), at("10.0.0.5:8080"), Via::Added, None));
    }

    #[test]
    fn a_check_of_an_old_address_does_not_count() {
        let mut entry = Entry::new("A7".into(), at("192.168.1.173:8080"), Via::Nearby, None);
        assert_eq!(entry.miss(at("192.168.1.9:8080")), Miss::Wait);
        assert_eq!(entry.misses, 0);
    }

    #[tokio::test]
    async fn a_phone_whose_link_tells_is_not_asked() {
        let store = Arc::new(Store::open_memory_for_test());
        let changes = Arc::new(AtomicU64::new(0));
        let count = Arc::clone(&changes);
        let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        let discovery = Discovery::resting(store, tokio::runtime::Handle::current(), notify, Arc::new(|| {}));
        let home = [at("192.168.1.20:8080")];
        let info = Info { app: "lumen".into(), name: "A7".into(), id: "a7".into(), live: false, link: 1, pair: true, port: None };
        // Not known yet: look at it.
        assert!(!discovery.note_announcement("a7", "A7._lumen", "one", &home));
        discovery.remember(info, home[0], Via::Nearby, Some("A7._lumen".into()));
        assert!(!discovery.note_announcement("a7", "A7._lumen", "one", &home));
        assert_eq!(discovery.phones()[0].announced.as_deref(), Some("one"));

        discovery.told("a7", true);
        assert!(discovery.phones()[0].live);
        assert_eq!(discovery.told_addresses(), HashSet::from(home));
        // The same announcement again tells nothing, and a new one that the phone came back: the link asks it then.
        let before = changes.load(Ordering::SeqCst);
        assert!(discovery.note_announcement("a7", "A7._lumen", "one", &home));
        assert_eq!(changes.load(Ordering::SeqCst), before);
        assert!(discovery.note_announcement("a7", "A7._lumen", "two", &home));
        assert_eq!(changes.load(Ordering::SeqCst), before + 1);
        assert_eq!(discovery.phones()[0].announced.as_deref(), Some("two"));
        // It is somewhere else now: look at it.
        assert!(!discovery.note_announcement("a7", "A7._lumen", "three", &[at("192.168.1.99:8080")]));

        discovery.not_told("a7");
        assert!(discovery.told_addresses().is_empty());
        assert!(!discovery.note_announcement("a7", "A7._lumen", "four", &home));
    }

    #[test]
    fn names_are_trimmed() {
        assert_eq!(clean_name("  Galaxy\u{7} A7 "), "Galaxy A7");
        assert_eq!(clean_name(""), "Phone");
    }

    #[test]
    fn computes_subnet_broadcast_and_parses_udp_reply() {
        assert_eq!(subnet_broadcast("192.168.1.42".parse().unwrap(), "255.255.255.0".parse().unwrap()), Ipv4Addr::new(192, 168, 1, 255));
        assert_eq!(subnet_broadcast("10.0.12.5".parse().unwrap(), "255.255.0.0".parse().unwrap()), Ipv4Addr::new(10, 0, 255, 255));
        let (info, port) = parse_udp_reply(br#"{"app":"lumen","id":"p1","name":"Pixel","live":false,"link":1,"pair":true,"port":8082}"#).unwrap();
        assert_eq!((info.id.as_str(), info.pair, port), ("p1", true, 8082));
        let (_, fallback_port) = parse_udp_reply(br#"{"app":"lumen","id":"p1","name":"Pixel"}"#).unwrap();
        assert_eq!(fallback_port, FIRST_PORT);
        assert!(parse_udp_reply(br#"{"app":"other","id":"p1","name":"X"}"#).is_none());
        assert!(parse_udp_reply(br#"{"app":"lumen","id":"p1","name":"X","port":0}"#).is_none());
    }

    #[test]
    fn nudge_works_from_non_tokio_thread() {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let store = Arc::new(Store::open_memory_for_test());
        let discovery = Discovery::start(store, runtime.handle().clone(), Arc::new(|| {}), Arc::new(|| {}));
        let wait_idle = |d: &Arc<Discovery>| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while d.probing.load(Ordering::SeqCst) {
                assert!(std::time::Instant::now() < deadline, "probe did not finish in time");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_idle(&discovery);
        // Calling nudge from a thread without an entered Tokio runtime must not panic.
        discovery.nudge();
        wait_idle(&discovery);
        runtime.shutdown_background();
    }

    #[test]
    fn nudge_backoff_grows_and_caps() {
        assert_eq!(nudge_backoff(0), Duration::from_secs(3));
        assert_eq!(nudge_backoff(1), Duration::from_secs(6));
        assert_eq!(nudge_backoff(2), Duration::from_secs(12));
        assert_eq!(nudge_backoff(3), Duration::from_secs(20));
        assert_eq!(nudge_backoff(4), Duration::from_secs(30));
        assert_eq!(nudge_backoff(99), Duration::from_secs(30));
    }
}
