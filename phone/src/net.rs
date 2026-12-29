//! The phone's addresses on the local network: which a PC can reach, best first.

use std::net::{IpAddr, Ipv4Addr};

/// The IPv4 addresses a PC on the same Wi-Fi (or the phone's hotspot) can reach, best first: Wi-Fi, then
/// hotspot or tethering, then Ethernet, then the rest. Mobile data is left out.
pub fn lan_addresses() -> Vec<Ipv4Addr> {
    let mut found: Vec<(u8, String, Ipv4Addr)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(ip) if is_lan(ip) && priority(&interface.name) < EXCLUDED => {
                Some((priority(&interface.name), interface.name.clone(), ip))
            }
            _ => None,
        })
        .collect();
    found.sort();
    let mut addresses: Vec<Ipv4Addr> = Vec::new();
    for (_, _, ip) in found {
        if !addresses.contains(&ip) {
            addresses.push(ip);
        }
    }
    addresses
}

const EXCLUDED: u8 = 100;

pub fn priority(interface: &str) -> u8 {
    let name = interface.to_ascii_lowercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    if starts(&["rmnet", "ccmni", "v4-", "clat", "dummy", "p2p", "lo"]) {
        EXCLUDED
    } else if starts(&["wlan"]) {
        0
    } else if starts(&["swlan", "ap", "softap"]) {
        1
    } else if starts(&["eth", "rndis", "usb", "ncm"]) {
        2
    } else if starts(&["tun", "wg", "ppp"]) {
        4
    } else {
        3
    }
}

/// Private ranges, plus 100.64.0.0/10 (carrier-grade NAT, also used by mesh VPNs such as Tailscale).
pub fn is_lan(ip: Ipv4Addr) -> bool {
    if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
        return false;
    }
    let [first, second, ..] = ip.octets();
    ip.is_private() || (first == 100 && (64..=127).contains(&second))
}

pub fn is_discovery_query(packet: &[u8]) -> bool {
    packet == lumen_link::DISCOVERY_QUERY
}

pub fn allows_discovery_peer(remote: IpAddr) -> bool {
    matches!(remote, IpAddr::V4(ip) if is_lan(ip))
}

#[cfg(any(target_os = "android", test))]
#[derive(Clone, Copy)]
pub(crate) enum Discovery { Http, Udp }

#[cfg(any(target_os = "android", test))]
impl Discovery {
    pub(crate) fn permits(self, peer: IpAddr) -> bool {
        allows_discovery_peer(peer) || matches!((self, peer), (Self::Http, IpAddr::V4(ip)) if ip.is_loopback())
    }
}

/// Build only the public discovery fields, and only while a feature is visible.
#[cfg(any(target_os = "android", test))]
pub(crate) fn discovery_payload(name: &str, id: &str, live: bool, link: bool, port: Option<u16>) -> Option<String> {
    if !live && !link { return None; }
    let mut info = serde_json::json!({
        "app": "lumen", "version": 1, "name": name, "id": id, "live": live,
        "link": if link { 1 } else { 0 }, "pair": link
    });
    if let Some(port) = port { info["port"] = serde_json::json!(port); }
    Some(info.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_comes_first_and_mobile_data_is_left_out() {
        assert!(priority("wlan0") < priority("swlan0"));
        assert!(priority("swlan0") < priority("eth0"));
        assert!(priority("eth0") < priority("tun0"));
        assert_eq!(priority("rmnet_data0"), EXCLUDED);
        assert_eq!(priority("lo"), EXCLUDED);
    }

    #[test]
    fn http_keeps_explicit_usb_forwarding_but_both_exclude_public_sources() {
        let local = "127.0.0.1".parse().unwrap();
        assert!(Discovery::Http.permits(local));
        assert!(!Discovery::Udp.permits(local));
        for mode in [Discovery::Http, Discovery::Udp] {
            assert!(mode.permits("192.168.1.3".parse().unwrap()));
            assert!(mode.permits("100.64.0.8".parse().unwrap()));
            assert!(!mode.permits("8.8.8.8".parse().unwrap()));
            assert!(!mode.permits("0.0.0.0".parse().unwrap()));
        }
    }

    #[test]
    fn off_means_no_metadata_and_each_enabled_mode_keeps_the_wire_contract() {
        let payload = |live, link| discovery_payload("fixture", "fixture-id", live, link, Some(8081));
        assert!(payload(false, false).is_none());
        for (live, link) in [(true, false), (false, true), (true, true)] {
            let info: serde_json::Value = serde_json::from_str(&payload(live, link).unwrap()).unwrap();
            assert_eq!(info, serde_json::json!({
                "app":"lumen","version":1,"name":"fixture","id":"fixture-id",
                "live":live,"link":if link {1} else {0},"pair":link,"port":8081
            }));
        }
        let no_port = discovery_payload("fixture", "id", true, false, None).unwrap();
        assert!(!no_port.contains("port"));
    }

    #[test]
    fn only_local_network_addresses_count() {
        assert!(is_lan("192.168.1.173".parse().unwrap()));
        assert!(is_lan("10.0.0.2".parse().unwrap()));
        assert!(is_lan("100.100.1.1".parse().unwrap()));
        assert!(!is_lan("100.128.0.1".parse().unwrap()));
        assert!(!is_lan("8.8.8.8".parse().unwrap()));
        assert!(!is_lan("169.254.1.1".parse().unwrap()));
    }

    #[test]
    fn discovery_probe_matches_exact_query_on_lan_ipv4() {
        assert!(is_discovery_query(lumen_link::DISCOVERY_QUERY));
        assert!(!is_discovery_query(b"LUMEN_DISCOVER_V0"));
        assert!(!is_discovery_query(b"LUMEN_DISCOVER_V1 "));
        assert!(allows_discovery_peer("192.168.1.5".parse().unwrap()));
        assert!(!allows_discovery_peer("127.0.0.1".parse().unwrap()));
        assert!(!allows_discovery_peer("8.8.8.8".parse().unwrap()));
        assert!(!allows_discovery_peer("::1".parse().unwrap()));
    }
}
