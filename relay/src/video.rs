//! Forwards the video of a pair that can't reach each other directly. See `lumen_link::door` for the packets.
use crate::{budget::{Bucket, Meter}, limits::Limits};
use hmac::{Hmac, KeyInit, Mac};
use lumen_link::{
    door::{Door, Id, Knock, Token, ANSWER_SIZE, LASTS, MARK},
    relay::{random, Role},
};
use sha2::Sha256;
use std::{
    collections::HashMap,
    net::{SocketAddr, SocketAddrV4},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, time::sleep};

struct Side {
    key: [u8; 32],
    counter: u64,
    /// Where this side proved to be, and when it last did.
    address: Option<(SocketAddrV4, Instant)>,
    pair: (String, Role),
    meter: Option<Arc<Meter>>,
}
struct Sides {
    by_id: HashMap<Id, Side>,
    by_address: HashMap<SocketAddrV4, Id>,
    /// The newest connection of each half of a pair, and what the pair may send.
    pairs: HashMap<String, (HashMap<Role, Id>, Bucket)>,
    server: Bucket,
}
pub struct Video {
    port: u16,
    rate: u64,
    /// Makes the tokens. Nobody else ever has it.
    secret: [u8; 32],
    month: Arc<Meter>,
    sides: Mutex<Sides>,
}

/// Pictures leave a phone in bursts: a whole one goes through at once.
const BURST: u64 = 256 * 1024;

/// What to do with a packet.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Answer([u8; ANSWER_SIZE]),
    Forward(SocketAddrV4),
    Drop,
}

/// Ends a side's way when its connection ends.
pub struct Pass {
    video: Arc<Video>,
    id: Id,
}
impl Drop for Pass {
    fn drop(&mut self) {
        let mut sides = self.video.sides.lock().unwrap();
        let Some(side) = sides.by_id.remove(&self.id) else { return };
        if let Some((address, _)) = side.address {
            if sides.by_address.get(&address) == Some(&self.id) {
                sides.by_address.remove(&address);
            }
        }
        let (mailbox, role) = side.pair;
        if let Some((halves, _)) = sides.pairs.get_mut(&mailbox) {
            if halves.get(&role) == Some(&self.id) {
                halves.remove(&role);
            }
            if halves.is_empty() {
                sides.pairs.remove(&mailbox);
            }
        }
    }
}

impl Video {
    pub fn new(port: u16, limits: &Limits, month: Arc<Meter>) -> Arc<Self> {
        Arc::new(Self {
            port,
            rate: limits.video_rate,
            secret: random(),
            month,
            sides: Mutex::new(Sides {
                by_id: HashMap::new(),
                by_address: HashMap::new(),
                pairs: HashMap::new(),
                server: Bucket::new(limits.server_video_rate, limits.server_video_rate.max(BURST), Instant::now()),
            }),
        })
    }

    /// Lets one half of a pair in, as long as the returned pass exists.
    pub fn admit(self: &Arc<Self>, mailbox: &str, role: Role, meter: Option<Arc<Meter>>) -> Option<(Door, Pass)> {
        if meter.as_ref().is_some_and(|meter| !meter.active()) { return None; }
        let door = Door::new(self.port);
        let (id, key) = door.parts()?;
        let mut sides = self.sides.lock().unwrap();
        let bucket = || Bucket::new(self.rate, BURST, Instant::now());
        sides.pairs.entry(mailbox.into()).or_insert_with(|| (HashMap::new(), bucket())).0.insert(role, id);
        sides.by_id.insert(id, Side { key, counter: 0, address: None, pair: (mailbox.into(), role), meter });
        Some((door, Pass { video: self.clone(), id }))
    }

    fn token(&self, id: &Id, from: SocketAddrV4) -> Token {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret).expect("any length works");
        mac.update(id);
        mac.update(&from.ip().octets());
        mac.update(&from.port().to_be_bytes());
        mac.finalize().into_bytes()[..8].try_into().expect("a digest is longer")
    }

    fn knock(&self, data: &[u8], from: SocketAddrV4, now: Instant) -> Option<[u8; ANSWER_SIZE]> {
        let id = Knock::sender(data)?;
        let mut sides = self.sides.lock().unwrap();
        let sides = &mut *sides;
        let side = sides.by_id.get_mut(&id)?;
        if side.meter.as_ref().is_some_and(|meter| !meter.active()) { return None; }
        let knock = Knock::read(data, &side.key)?;
        if knock.counter <= side.counter {
            return None;
        }
        side.counter = knock.counter;
        let token = self.token(&id, from);
        if knock.token == token {
            if let Some((old, _)) = side.address.replace((from, now)).filter(|(old, _)| *old != from) {
                if sides.by_address.get(&old) == Some(&id) {
                    sides.by_address.remove(&old);
                }
            }
            sides.by_address.insert(from, id);
        }
        Some(knock.answer(from, token, &side.key))
    }

    fn forward(&self, size: usize, from: SocketAddrV4, now: Instant) -> Option<SocketAddrV4> {
        let mut sides = self.sides.lock().unwrap();
        let sides = &mut *sides;
        let side = sides.by_id.get(sides.by_address.get(&from)?)?;
        let fresh = |side: &Side| {
            if side.meter.as_ref().is_some_and(|meter| !meter.active()) { return None; }
            side.address.filter(|(_, at)| now.saturating_duration_since(*at) < LASTS)
        };
        fresh(side).filter(|(address, _)| *address == from)?;
        let (mailbox, role) = &side.pair;
        let (halves, bucket) = sides.pairs.get_mut(mailbox)?;
        let (to, _) = fresh(sides.by_id.get(halves.get(&role.peer())?)?)?;
        if self.month.spent() || side.meter.as_ref().is_some_and(|meter| meter.spent()) {
            return None;
        }
        // Too much is dropped, not kept waiting: the phone notices the loss and sends less.
        if !bucket.holds(size, now) || !sides.server.holds(size, now) {
            return None;
        }
        bucket.take(size, now);
        sides.server.take(size, now);
        // In and out again.
        let carried = 2 * size as u64;
        if side.meter.as_ref().is_some_and(|meter| !meter.add(carried)) { return None; }
        self.month.add(carried);
        Some(to)
    }

    pub fn packet(&self, data: &[u8], from: SocketAddr, now: Instant) -> Next {
        let SocketAddr::V4(from) = from else { return Next::Drop };
        if data.first() == Some(&MARK) {
            return self.knock(data, from, now).map_or(Next::Drop, Next::Answer);
        }
        self.forward(data.len(), from, now).map_or(Next::Drop, Next::Forward)
    }

    pub async fn serve(&self, socket: UdpSocket) {
        // Nothing WebRTC sends is longer than an Ethernet frame.
        let mut buffer = [0; 1600];
        loop {
            let Ok((size, from)) = socket.recv_from(&mut buffer).await else {
                // An error that stays must not keep the server busy.
                sleep(Duration::from_millis(5)).await;
                continue;
            };
            let data = &buffer[..size];
            match self.packet(data, from, Instant::now()) {
                Next::Answer(answer) => drop(socket.try_send_to(&answer, from)),
                Next::Forward(to) => drop(socket.try_send_to(data, to.into())),
                Next::Drop => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::Usage;
    use crate::db::Store;
    use lumen_link::door::{Heard, Way};

    fn address(host: u8) -> SocketAddr {
        SocketAddr::from(([203, 0, 113, host], 4000))
    }
    fn video(limits: &Limits) -> (Arc<Video>, Usage) {
        let store = Store::open(":memory:").unwrap();
        let usage = Usage::open(&store, limits.account_month, limits.server_month, 0).unwrap();
        (Video::new(5000, limits, usage.server.clone()), usage)
    }
    async fn enter(video: &Video, door: &Door, from: SocketAddr, now: Instant) -> Way {
        let (mut way, _socket) = Way::open("127.0.0.1", door).await.unwrap();
        for opens in [false, true] {
            let knock = way.due(now + Duration::from_secs(1)).unwrap();
            let Next::Answer(answer) = video.packet(&knock, from, now) else { panic!("no answer") };
            assert_eq!(matches!(way.take(&answer, now), Heard::Open { address: Some(seen) } if seen == from), opens);
            // Not before the token came back.
            assert_eq!(video.sides.lock().unwrap().by_address.values().any(|id| *id == door.parts().unwrap().0), opens);
        }
        way
    }

    #[tokio::test]
    async fn deleted_account_cannot_use_an_existing_video_pass() {
        let limits = Limits::default();
        let mut store = Store::open(":memory:").unwrap();
        let usage = Usage::open(&store, limits.account_month, limits.server_month, 0).unwrap();
        let owner = store.account(1);
        let meter = usage.account(&store, &owner, 0).unwrap();
        let video = Video::new(5000, &limits, usage.server.clone());
        let now = Instant::now();
        let (phone, pc) = (address(1), address(2));
        let (phone_door, _phone_pass) = video.admit("a", Role::Phone, Some(meter.clone())).unwrap();
        let (pc_door, _pc_pass) = video.admit("a", Role::Pc, Some(meter.clone())).unwrap();
        enter(&video, &phone_door, phone, now).await;
        enter(&video, &pc_door, pc, now).await;
        assert!(matches!(video.packet(&[128; 1200], phone, now), Next::Forward(_)));
        usage.delete_account(&mut store, &owner, 0).unwrap();
        assert_eq!(video.packet(&[128; 1200], phone, now), Next::Drop);
        assert_eq!(video.packet(&[128; 1200], pc, now), Next::Drop);
        assert!(video.admit("a", Role::Phone, Some(meter)).is_none());
    }

    #[tokio::test]
    async fn only_the_two_halves_of_a_pair_reach_each_other() {
        let (video, _usage) = video(&Limits::default());
        let now = Instant::now();
        let (phone, pc, other) = (address(1), address(2), address(3));
        let SocketAddr::V4(pc4) = pc else { unreachable!() };
        let (phone_door, _phone_pass) = video.admit("a", Role::Phone, None).unwrap();
        let (pc_door, pc_pass) = video.admit("a", Role::Pc, None).unwrap();
        let (other_door, _other_pass) = video.admit("b", Role::Phone, None).unwrap();
        enter(&video, &phone_door, phone, now).await;
        assert_eq!(video.packet(&[128; 1200], phone, now), Next::Drop, "the PC isn't there yet");
        enter(&video, &pc_door, pc, now).await;
        enter(&video, &other_door, other, now).await;
        assert_eq!(video.packet(&[128; 1200], phone, now), Next::Forward(pc4));
        assert_eq!(video.packet(&[128; 1200], other, now), Next::Drop, "alone");
        assert_eq!(video.packet(&[128; 1200], address(4), now), Next::Drop, "a stranger");
        assert_eq!(video.packet(&[128; 1200], phone, now + LASTS), Next::Drop, "gone quiet");
        drop(pc_pass);
        assert_eq!(video.packet(&[128; 1200], phone, now), Next::Drop, "the PC left");
        assert_eq!(video.packet(&[128; 1200], pc, now), Next::Drop);
    }

    #[tokio::test]
    async fn knocks_work_once_and_only_from_where_they_were_answered() {
        let (video, _usage) = video(&Limits::default());
        let now = Instant::now();
        let (door, _pass) = video.admit("a", Role::Phone, None).unwrap();
        let mut way = enter(&video, &door, address(1), now).await;
        let knock = way.due(now + Duration::from_secs(60)).unwrap();
        // Someone who saw this knock can't take over the way from another address, before or after it arrived.
        assert!(matches!(video.packet(&knock, address(9), now), Next::Answer(_)));
        assert!(!video.sides.lock().unwrap().by_address.keys().any(|at| SocketAddr::V4(*at) == address(9)));
        assert_eq!(video.packet(&knock, address(1), now), Next::Drop);
        assert_eq!(video.packet(&[MARK; 42], address(1), now), Next::Drop);
        assert_eq!(video.packet(&[], address(1), now), Next::Drop);
    }

    #[tokio::test]
    async fn a_pair_gets_its_rate_and_nothing_after_the_month_is_used() {
        let limits = Limits { server_month: 1_520_000, ..Limits::default() };
        let (video, usage) = video(&limits);
        let start = Instant::now();
        let (phone_door, _a) = video.admit("a", Role::Phone, None).unwrap();
        let (pc_door, _b) = video.admit("a", Role::Pc, None).unwrap();
        enter(&video, &phone_door, address(1), start).await;
        enter(&video, &pc_door, address(2), start).await;
        let send = |ms| (0..1000).filter(|_| video.packet(&[128; 1000], address(1), start + Duration::from_millis(ms)) != Next::Drop).count();
        assert_eq!(send(0), 262);
        let second: usize = (1..=10).map(|step| send(step * 100)).sum();
        assert!((495..=500).contains(&second), "4 Mbps are 500 packets of 1000 bytes a second, not {second}");
        assert!(usage.server.spent());
        assert_eq!(send(2000), 0);
    }
}
