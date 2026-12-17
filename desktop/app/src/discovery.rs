//! Finds Lumen phones on the local network.
//!
//! Phones announce themselves over mDNS while they share (`_lumen._tcp`). Some networks and firewalls drop
//! mDNS, so a sweep of this PC's own /24 networks backs it up, and an address can also be typed by hand. Every
//! phone is confirmed through its `/info` page before it is listed, and checked again every few seconds so
//! phones that stop sharing drop off the list.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

const SERVICE_TYPE: &str = "_lumen._tcp.local.";
/// The phone serves on the first free port of this range, almost always the first.
const FIRST_PORT: u16 = 8080;
const LAST_PORT: u16 = 8090;
const CHECK_EVERY: Duration = Duration::from_secs(3);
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
    /// For a phone added by address: where mDNS or the search last saw it, used if that address stops answering.
    fallback: Option<(SocketAddr, Via)>,
    live: bool,
    link: bool,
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
        Self { name, address, via, misses: 0, mdns_name, fallback: None, live: true, link: false }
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
    notify: Arc<dyn Fn() + Send + Sync>,
    client: reqwest::Client,
    phones: Mutex<HashMap<String, Entry>>,
    revision: AtomicU64,
    searching: AtomicBool,
}

impl Discovery {
    pub fn start(notify: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        let client = reqwest::Client::builder()
            // Phones are on the local network: never go through a proxy, never keep sockets open.
            .no_proxy()
            .pool_max_idle_per_host(0)
            .connect_timeout(Duration::from_millis(700))
            .timeout(Duration::from_millis(1800))
            .build()
            .expect("HTTP client without TLS always builds");
        let discovery = Arc::new(Self {
            notify,
            client,
            phones: Mutex::new(HashMap::new()),
            revision: AtomicU64::new(0),
            searching: AtomicBool::new(false),
        });
        tokio::spawn(discovery.clone().browse());
        tokio::spawn(discovery.clone().keep_checking());
        // If mDNS stays silent (blocked by a firewall or the router), look around once by address.
        let first_search = discovery.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            if first_search.is_empty() {
                first_search.search().await;
            }
        });
        discovery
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
            })
            .collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        list
    }

    pub fn phone(&self, id: &str) -> Option<Phone> {
        self.phones().into_iter().find(|phone| phone.id == id)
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

    fn is_empty(&self) -> bool {
        self.phones.lock().unwrap().is_empty()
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
        let (live, link) = (info.live, info.link >= 1);
        let changed = {
            let mut phones = self.phones.lock().unwrap();
            let entry = phones.entry(info.id);
            let (entry, changed) = match entry {
                std::collections::hash_map::Entry::Occupied(entry) => {
                    let entry = entry.into_mut();
                    let changed = entry.update(name, address, via, mdns_name);
                    (entry, changed)
                }
                std::collections::hash_map::Entry::Vacant(entry) => (entry.insert(Entry::new(name, address, via, mdns_name)), true),
            };
            let flags_changed = (entry.live, entry.link) != (live, link);
            entry.live = live;
            entry.link = link;
            changed || flags_changed
        };
        if changed {
            self.publish();
        }
    }

    // ------------------------------------------------------------------ mDNS

    async fn browse(self: Arc<Self>) {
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
                return;
            }
        };
        while let Ok(event) = events.recv_async().await {
            match event {
                ServiceEvent::ServiceResolved(service) => {
                    let port = service.port;
                    let addresses: Vec<Ipv4Addr> = service.get_addresses_v4().into_iter().collect();
                    let instance = service.fullname.clone();
                    let this = self.clone();
                    tokio::spawn(async move {
                        for ip in addresses {
                            let address = SocketAddr::new(IpAddr::V4(ip), port);
                            if let Some(info) = this.probe(address).await {
                                this.remember(info, address, Via::Nearby, Some(instance));
                                break;
                            }
                        }
                    });
                }
                ServiceEvent::ServiceRemoved(_, instance) => {
                    // Android withdraws and repeats announcements when the network changes; trust the phone.
                    let known = {
                        let phones = self.phones.lock().unwrap();
                        phones
                            .iter()
                            .find(|(_, entry)| entry.mdns_name.as_deref() == Some(instance.as_str()))
                            .map(|(id, entry)| (id.clone(), entry.address))
                    };
                    if let Some((id, address)) = known {
                        if self.probe(address).await.is_none() {
                            self.forget(&id);
                        }
                    }
                }
                _ => {}
            }
        }
        // Keep the daemon alive for as long as events arrive.
        drop(daemon);
    }

    fn forget(&self, id: &str) {
        let removed = self.phones.lock().unwrap().remove(id).is_some();
        if removed {
            self.publish();
        }
    }

    // ------------------------------------------------------------------ checks

    async fn keep_checking(self: Arc<Self>) {
        loop {
            tokio::time::sleep(CHECK_EVERY).await;
            let known: Vec<(String, SocketAddr)> = {
                let phones = self.phones.lock().unwrap();
                phones.iter().map(|(id, entry)| (id.clone(), entry.address)).collect()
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
        for port in ports {
            for ip in hosts {
                let address = SocketAddr::new(IpAddr::V4(*ip), port);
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
        Err("No Lumen phone answered at that address. Check that it is live and on the same Wi-Fi.".into())
    }
}

/// Window label for a phone; labels allow only a few characters.
pub fn window_label(id: &str) -> String {
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
    format!("phone-{safe}")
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
    Err("Type the address shown in the Lumen app, for example 192.168.1.20:8080.".into())
}

/// Every other address of this PC's private IPv4 networks, one /24 per network adapter. Virtual adapters
/// (WSL, Hyper-V, VPNs) are skipped: phones are not there.
fn sweep_hosts() -> Vec<Ipv4Addr> {
    const VIRTUAL: [&str; 7] = ["vethernet", "virtual", "vmware", "hyper-v", "wsl", "loopback", "tailscale"];
    let mut own = HashSet::new();
    let mut networks = BTreeSet::new();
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
            own.insert(v4.ip);
            let [a, b, c, _] = v4.ip.octets();
            networks.insert([a, b, c]);
        }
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

    #[test]
    fn names_are_trimmed() {
        assert_eq!(clean_name("  Galaxy\u{7} A7 "), "Galaxy A7");
        assert_eq!(clean_name(""), "Phone");
    }
}
