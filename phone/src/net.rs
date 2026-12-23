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
