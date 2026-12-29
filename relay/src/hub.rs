//! Who is connected right now, and who gets a place.
use crate::{db::Account, limits::Limits};
use axum::extract::ws::Message;
use lumen_link::relay::{closed, Auth, Role, MAX_FRAME};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};

pub type Packet = (Message, OwnedSemaphorePermit, OwnedSemaphorePermit);

struct Room {
    account: Option<Account>,
    peers: HashMap<Role, Peer>,
    since: Instant,
    bytes: Arc<Semaphore>,
    frames: Arc<Semaphore>,
    /// 0 while the room is open, then why it closed.
    stop: watch::Sender<u16>,
}
struct Peer {
    sender: mpsc::Sender<Packet>,
    paired: watch::Sender<bool>,
}
impl Room {
    fn close(self, why: u16) {
        self.stop.send_replace(why);
    }
}

pub struct Hub {
    rooms: Mutex<HashMap<String, Room>>,
    phones: usize,
    pcs: usize,
    live_pairs: usize,
}

/// One device's place. Leaving gives it back and lets the other half of the pair go.
pub struct Seat {
    hub: Arc<Hub>,
    mailbox: String,
    role: Role,
    stop: watch::Sender<u16>,
    pub queue: mpsc::Receiver<Packet>,
    pub paired: watch::Receiver<bool>,
    pub bytes: Arc<Semaphore>,
    pub frames: Arc<Semaphore>,
}
impl Drop for Seat {
    fn drop(&mut self) {
        let mut rooms = self.hub.rooms.lock().unwrap();
        if rooms.get(&self.mailbox).is_some_and(|room| room.stop.same_channel(&self.stop)) {
            if let Some(room) = rooms.remove(&self.mailbox) {
                room.close(closed::PARTNER_LEFT);
            }
        }
    }
}
impl Seat {
    /// Resolves with the reason once the relay ends this connection.
    pub fn stopped(&self) -> watch::Receiver<u16> {
        self.stop.subscribe()
    }
    /// The way to the other half of the pair, while both are in the same room.
    pub fn partner(&self) -> Option<mpsc::Sender<Packet>> {
        let rooms = self.hub.rooms.lock().unwrap();
        let room = rooms.get(&self.mailbox).filter(|room| room.stop.same_channel(&self.stop))?;
        Some(room.peers.get(&self.role.peer())?.sender.clone())
    }
}

impl Hub {
    pub fn new(limits: &Limits) -> Arc<Self> {
        Arc::new(Self {
            rooms: Mutex::default(),
            phones: limits.phones,
            pcs: limits.pcs,
            live_pairs: limits.live_pairs,
        })
    }
    /// Phones and PCs connected now.
    pub fn count(&self) -> (usize, usize) {
        let rooms = self.rooms.lock().unwrap();
        let count = |role| rooms.values().filter(|room| room.peers.contains_key(&role)).count();
        (count(Role::Phone), count(Role::Pc))
    }

    /// Revoke this owner's current rooms and release their capacity; unrelated
    /// rooms keep running. Call only under the relay store's admission lock.
    pub fn close_owner(&self, owner: Account) {
        let mut rooms = self.rooms.lock().unwrap();
        let owned: Vec<_> = rooms.iter().filter(|(_, room)| room.account == Some(owner))
            .map(|(mailbox, _)| mailbox.clone()).collect();
        for mailbox in owned {
            if let Some(room) = rooms.remove(&mailbox) { room.close(closed::REVOKED); }
        }
    }

    pub fn join(self: &Arc<Self>, auth: &Auth, account: Option<Account>) -> Result<Seat, u16> {
        let mut rooms = self.rooms.lock().unwrap();
        // A network change can leave a half-open TCP connection behind. Authentication
        // and the unique active binding per role have already been checked. Retire
        // both old endpoints so ciphertext from different sessions can never mix.
        if rooms.get(&auth.mailbox).is_some_and(|room| room.peers.contains_key(&auth.role)) {
            if let Some(old) = rooms.remove(&auth.mailbox) {
                old.close(closed::PARTNER_LEFT);
            }
        }
        let completes = rooms.contains_key(&auth.mailbox);
        if !completes && account.is_some() {
            let theirs = rooms.values().filter(|room| room.account == account).count();
            if theirs >= self.live_pairs {
                return Err(closed::TOO_MANY_PAIRS);
            }
        }
        let places = if auth.role == Role::Phone { self.phones } else { self.pcs };
        if rooms.values().filter(|room| room.peers.contains_key(&auth.role)).count() >= places {
            // A pair that can talk goes before a device waiting for a partner that isn't there.
            let waiting = rooms
                .iter()
                .filter(|(_, room)| completes && room.peers.len() == 1 && room.peers.contains_key(&auth.role))
                .min_by_key(|(_, room)| room.since)
                .map(|(mailbox, _)| mailbox.clone());
            let Some(room) = waiting.and_then(|mailbox| rooms.remove(&mailbox)) else {
                return Err(closed::FULL);
            };
            room.close(closed::FULL);
        }
        let (sender, queue) = mpsc::channel(64);
        let (paired, ready) = watch::channel(false);
        let room = rooms.entry(auth.mailbox.clone()).or_insert_with(|| Room {
            account,
            peers: HashMap::new(),
            since: Instant::now(),
            bytes: Arc::new(Semaphore::new(MAX_FRAME)),
            frames: Arc::new(Semaphore::new(64)),
            stop: watch::channel(0).0,
        });
        room.peers.insert(auth.role, Peer { sender, paired });
        if room.peers.len() == 2 {
            for peer in room.peers.values() {
                peer.paired.send_replace(true);
            }
        }
        Ok(Seat {
            hub: self.clone(),
            mailbox: auth.mailbox.clone(),
            role: auth.role,
            stop: room.stop.clone(),
            queue,
            paired: ready,
            bytes: room.bytes.clone(),
            frames: room.frames.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::relay::{mailbox, random};

    fn hub(phones: usize, pcs: usize, live_pairs: usize) -> Arc<Hub> {
        Hub::new(&Limits { phones, pcs, live_pairs, ..Limits::default() })
    }
    fn device(role: Role, room: &str) -> Auth {
        Auth::sign(&random(), &random(), role, room.into(), false)
    }
    fn rooms(count: usize) -> Vec<String> {
        (0..count).map(|_| mailbox(&random())).collect()
    }

    #[test]
    fn a_full_server_turns_newcomers_away() {
        let hub = hub(2, 2, 9);
        let room = rooms(3);
        let mut seats = Vec::new();
        for room in &room[..2] {
            for role in [Role::Phone, Role::Pc] {
                seats.push(hub.join(&device(role, room), None).unwrap());
            }
        }
        assert_eq!(hub.count(), (2, 2));
        assert_eq!(hub.join(&device(Role::Phone, &room[2]), None).err(), Some(closed::FULL));
        assert_eq!(hub.join(&device(Role::Pc, &room[2]), None).err(), Some(closed::FULL));
        // The same device coming back from another network is not a newcomer.
        let back = hub.join(&device(Role::Phone, &room[0]), None).unwrap();
        assert_eq!(*seats[1].stopped().borrow(), closed::PARTNER_LEFT);
        assert!(back.partner().is_none());
        drop(seats);
        assert_eq!(hub.count(), (1, 0), "old seats must not close the new room");
        drop(back);
        assert_eq!(hub.count(), (0, 0));
    }

    #[test]
    fn a_complete_pair_goes_before_the_longest_waiting_device() {
        let hub = hub(2, 2, 9);
        let room = rooms(4);
        let first = hub.join(&device(Role::Phone, &room[0]), None).unwrap();
        let second = hub.join(&device(Role::Phone, &room[1]), None).unwrap();
        let pc = hub.join(&device(Role::Pc, &room[2]), None).unwrap();
        // Still nobody at the other end for this one.
        assert_eq!(hub.join(&device(Role::Phone, &room[3]), None).err(), Some(closed::FULL));
        let phone = hub.join(&device(Role::Phone, &room[2]), None).unwrap();
        assert_eq!(*first.stopped().borrow(), closed::FULL);
        assert_eq!(*second.stopped().borrow(), 0);
        assert!(*pc.paired.borrow() && *phone.paired.borrow());
        assert!(pc.partner().is_some() && phone.partner().is_some());
        assert_eq!(hub.count(), (2, 1));
    }

    #[test]
    fn one_account_cannot_take_every_place() {
        let hub = hub(5, 5, 1);
        let room = rooms(3);
        let (me, you) = (Some([1; 32]), Some([2; 32]));
        let _phone = hub.join(&device(Role::Phone, &room[0]), me).unwrap();
        let _pc = hub.join(&device(Role::Pc, &room[0]), me).unwrap();
        assert_eq!(hub.join(&device(Role::Phone, &room[1]), me).err(), Some(closed::TOO_MANY_PAIRS));
        let _other = hub.join(&device(Role::Phone, &room[1]), you).unwrap();
        // Devices the operator enrolled only share the server's own limit.
        let _own = hub.join(&device(Role::Phone, &room[2]), None).unwrap();
    }
}
