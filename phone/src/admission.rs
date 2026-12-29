//! Non-waiting admission for the phone's LAN listener. A slot covers the whole
//! connection, including HTTP, authentication and any subsequent transfer.
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

const MAX_TOTAL: usize = 48;
const MAX_PER_IP: usize = 12; // Control, data, screen, browser assets and reconnects share a source.

#[derive(Default)]
pub(crate) struct Admission {
    sources: Mutex<Counts>,
}

#[derive(Default)]
struct Counts {
    total: usize,
    by_ip: HashMap<IpAddr, usize>,
}

pub(crate) struct Slot {
    owner: Arc<Admission>,
    ip: IpAddr,
}

impl Admission {
    pub(crate) fn try_enter(self: &Arc<Self>, ip: IpAddr) -> Option<Slot> {
        let mut counts = self.sources.lock().unwrap();
        if counts.total >= MAX_TOTAL || counts.by_ip.get(&ip).copied().unwrap_or(0) >= MAX_PER_IP {
            return None;
        }
        *counts.by_ip.entry(ip).or_default() += 1;
        counts.total += 1;
        Some(Slot { owner: Arc::clone(self), ip })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = self.owner.sources.lock().unwrap();
        let count = counts.by_ip.get_mut(&self.ip).expect("live slot is counted");
        *count -= 1;
        if *count == 0 {
            counts.by_ip.remove(&self.ip);
        }
        counts.total -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn ip(n: u8) -> IpAddr {
        Ipv4Addr::new(192, 0, 2, n).into()
    }

    #[test]
    fn one_source_keeps_room_for_others_and_can_reconnect_after_drop() {
        let gate = Arc::new(Admission::default());
        let mut held: Vec<_> = (0..MAX_PER_IP).map(|_| gate.try_enter(ip(1)).unwrap()).collect();
        assert!(gate.try_enter(ip(1)).is_none());
        let other = gate.try_enter(ip(2)).unwrap();
        held.pop();
        assert!(gate.try_enter(ip(1)).is_some());
        drop((held, other));
        let counts = gate.sources.lock().unwrap();
        assert_eq!(counts.total, 0);
        assert!(counts.by_ip.is_empty());
    }

    #[test]
    fn rejected_sources_do_not_allocate_entries_or_queue_permits() {
        let gate = Arc::new(Admission::default());
        let mut held: Vec<_> = (0..MAX_TOTAL).map(|n| gate.try_enter(ip(n as u8)).unwrap()).collect();
        assert!(gate.try_enter(ip(254)).is_none());
        assert_eq!(gate.sources.lock().unwrap().by_ip.len(), MAX_TOTAL);
        held.pop();
        assert!(gate.try_enter(ip(254)).is_some());
        drop(held);
        assert!(gate.sources.lock().unwrap().by_ip.is_empty());
    }
}
