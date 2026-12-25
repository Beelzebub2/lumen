//! The way through the relay for the video of a pair, over UDP. Each side knocks on the relay's port with a key it got
//! over TLS. The relay answers with the address the knock came from, which the two sides use to reach each other
//! directly, and forwards packets between the two addresses that knocked, for when they can't. It passes the packets on
//! as they are: WebRTC encrypts them between the phone and the PC.
//!
//! A knock is 42 bytes and an answer 40, so the relay never sends more than it got. The first answer carries a token
//! that only someone who receives packets at that address can know, and nothing is forwarded before it came back. So
//! nobody can point the relay at a stranger.
use crate::{from_hex, relay::random, to_hex};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::net::UdpSocket;

/// The first byte of a knock and an answer. No STUN, DTLS or RTP packet starts with it.
pub const MARK: u8 = 0xFE;
const KNOCK: u8 = 1;
const ANSWER: u8 = 2;
const TAG: usize = 16;
pub const KNOCK_SIZE: usize = 2 + 8 + 8 + 8 + TAG;
pub const ANSWER_SIZE: usize = 2 + 8 + 4 + 2 + 8 + TAG;
/// A side knocks this often, which also keeps the way open in its router.
const KNOCK_EVERY: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_millis(400);
/// How long the two sides try to reach each other directly before they use the relay.
const DIRECT_FIRST: Duration = Duration::from_millis(1500);
/// The relay forgets an address that hasn't knocked for this long.
pub const LASTS: Duration = Duration::from_secs(35);

pub type Id = [u8; 8];
pub type Token = [u8; 8];

/// One side's key to the relay's UDP port. It works as long as the connection it came over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Door {
    pub port: u16,
    id: String,
    key: String,
}

fn tag(key: &[u8], data: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any length works");
    mac.update(data);
    mac
}
fn sealed<const N: usize>(key: &[u8], mut packet: [u8; N]) -> [u8; N] {
    let (body, end) = packet.split_at_mut(N - TAG);
    end.copy_from_slice(&tag(key, body).finalize().into_bytes()[..TAG]);
    packet
}
fn genuine(key: &[u8], packet: &[u8]) -> bool {
    let (body, end) = packet.split_at(packet.len() - TAG);
    tag(key, body).verify_truncated_left(end).is_ok()
}
fn part<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    data[at..at + N].try_into().expect("inside the packet")
}

impl Door {
    pub fn new(port: u16) -> Self {
        Self { port, id: to_hex(&random()[..8]), key: to_hex(&random()) }
    }
    /// The number the relay knows this side by, and its key.
    pub fn parts(&self) -> Option<(Id, [u8; 32])> {
        Some((from_hex(&self.id)?, from_hex(&self.key)?))
    }
}

pub struct Knock {
    pub counter: u64,
    pub token: Token,
}
impl Knock {
    fn packet(&self, id: &Id, key: &[u8; 32]) -> [u8; KNOCK_SIZE] {
        let mut packet = [0; KNOCK_SIZE];
        packet[..2].copy_from_slice(&[MARK, KNOCK]);
        packet[2..10].copy_from_slice(id);
        packet[10..18].copy_from_slice(&self.counter.to_be_bytes());
        packet[18..26].copy_from_slice(&self.token);
        sealed(key, packet)
    }
    /// Who a packet claims to come from, if it has the shape of a knock.
    pub fn sender(data: &[u8]) -> Option<Id> {
        (data.len() == KNOCK_SIZE && data[..2] == [MARK, KNOCK]).then(|| part(data, 2))
    }
    /// The knock, if `key` made it.
    pub fn read(data: &[u8], key: &[u8; 32]) -> Option<Self> {
        Self::sender(data)?;
        genuine(key, data).then(|| Self { counter: u64::from_be_bytes(part(data, 10)), token: part(data, 18) })
    }
    pub fn answer(&self, from: SocketAddrV4, token: Token, key: &[u8; 32]) -> [u8; ANSWER_SIZE] {
        let mut packet = [0; ANSWER_SIZE];
        packet[..2].copy_from_slice(&[MARK, ANSWER]);
        packet[2..10].copy_from_slice(&self.counter.to_be_bytes());
        packet[10..14].copy_from_slice(&from.ip().octets());
        packet[14..16].copy_from_slice(&from.port().to_be_bytes());
        packet[16..24].copy_from_slice(&token);
        sealed(key, packet)
    }
}

/// Counters only go up, over all of a device's connections, so an old knock can't be played back.
fn counter() -> u64 {
    static LAST: Mutex<u64> = Mutex::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_micros() as u64);
    let mut last = LAST.lock().unwrap();
    *last = now.max(*last + 1);
    *last
}

/// What a packet from the relay was.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    /// Not for the door: the other side's packet, passed on.
    Media,
    /// The way through the relay is open. `address` is where the world sees this side, when that is new.
    Open { address: Option<SocketAddr> },
    Nothing,
}

/// One side of the way: knocks, and keeps it open.
pub struct Way {
    id: Id,
    key: [u8; 32],
    pub relay: SocketAddr,
    token: Token,
    /// The newest knock the relay answered.
    answered: u64,
    next: Instant,
    address: Option<SocketAddr>,
    /// Since when the way is open, until the relay was offered to the other side.
    unused: Option<Instant>,
}
impl Way {
    /// Finds the relay and opens a socket towards it, on the address this device uses to get there.
    pub async fn open(host: &str, door: &Door) -> std::io::Result<(Self, UdpSocket)> {
        let lost = || std::io::Error::other("the relay has no usable address");
        let relay = tokio::net::lookup_host((host, door.port)).await?.find(SocketAddr::is_ipv4).ok_or_else(lost)?;
        // Connecting a UDP socket sends nothing. It asks the system which way it would go.
        let probe = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
        probe.connect(relay).await?;
        let socket = crate::udp::bind((probe.local_addr()?.ip(), 0).into()).await?;
        // Until the system says so once, `try_send_to` refuses, and the first knock would be lost.
        socket.writable().await?;
        let (id, key) = door.parts().ok_or_else(lost)?;
        let way = Self { id, key, relay, token: [0; 8], answered: 0, next: Instant::now(), address: None, unused: None };
        Ok((way, socket))
    }
    /// The next knock, once it is due. Goes to `relay`.
    pub fn due(&mut self, now: Instant) -> Option<[u8; KNOCK_SIZE]> {
        if now < self.next {
            return None;
        }
        self.next = now + RETRY;
        let knock = Knock { counter: counter(), token: self.token };
        Some(knock.packet(&self.id, &self.key))
    }
    pub fn wake(&self) -> Instant {
        self.unused.map_or(self.next, |since| self.next.min(since + DIRECT_FIRST))
    }
    /// True once, when the two sides should meet at the relay because they haven't `met` directly in time.
    pub fn falls_back(&mut self, met: bool, now: Instant) -> bool {
        if met {
            self.unused = None;
        }
        self.unused.take_if(|since| now >= *since + DIRECT_FIRST).is_some()
    }
    /// Takes a packet that came from `relay`.
    pub fn take(&mut self, data: &[u8], now: Instant) -> Heard {
        if data.first() != Some(&MARK) {
            return Heard::Media;
        }
        if data.len() != ANSWER_SIZE || data[1] != ANSWER || !genuine(&self.key, data) {
            return Heard::Nothing;
        }
        // Any knock counts, not only the last: the answer may take longer than the time between two of them.
        let answered = u64::from_be_bytes(part(data, 2));
        if answered <= self.answered {
            return Heard::Nothing;
        }
        self.answered = answered;
        let token = part(data, 16);
        if self.token != token {
            // The relay hasn't seen this address prove itself. It does with the next knock.
            self.token = token;
            self.next = now;
            return Heard::Nothing;
        }
        self.next = now + KNOCK_EVERY;
        let address = SocketAddr::from((part::<4>(data, 10), u16::from_be_bytes(part(data, 14))));
        let first = self.address.is_none();
        let new = self.address.replace(address) != Some(address);
        if first {
            self.unused = Some(now);
        }
        Heard::Open { address: new.then_some(address) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_no_longer_than_knocks() {
        const { assert!(ANSWER_SIZE <= KNOCK_SIZE) };
    }
    #[test]
    fn counters_only_go_up() {
        let first = counter();
        assert!((0..1000).map(|_| counter()).try_fold(first, |last, next| (next > last).then_some(next)).is_some());
    }
    #[test]
    fn only_the_key_makes_a_knock() {
        let (key, id) = (random(), [7; 8]);
        let packet = Knock { counter: 9, token: [3; 8] }.packet(&id, &key);
        assert_eq!(Knock::sender(&packet), Some(id));
        let read = Knock::read(&packet, &key).unwrap();
        assert_eq!((read.counter, read.token), (9, [3; 8]));
        assert!(Knock::read(&packet, &random()).is_none());
        for at in 0..packet.len() {
            let mut bent = packet;
            bent[at] ^= 1;
            assert!(Knock::read(&bent, &key).is_none(), "byte {at}");
        }
        for size in 0..packet.len() {
            assert!(Knock::read(&packet[..size], &key).is_none());
        }
    }
    #[tokio::test]
    async fn the_way_opens_with_the_second_knock() {
        let door = Door::new(9);
        let (_, key) = door.parts().unwrap();
        let (mut way, _socket) = Way::open("127.0.0.1", &door).await.unwrap();
        let seen: SocketAddrV4 = "203.0.113.5:4000".parse().unwrap();
        let now = Instant::now();
        let first = Knock::read(&way.due(now).unwrap(), &key).unwrap();
        assert_eq!(first.token, [0; 8]);
        assert!(way.due(now).is_none(), "one knock at a time");
        let answer = first.answer(seen, [5; 8], &key);
        assert_eq!(way.take(&answer, now), Heard::Nothing);
        let second = Knock::read(&way.due(now).unwrap(), &key).unwrap();
        assert_eq!(second.token, [5; 8]);
        assert_eq!(way.take(&answer, now), Heard::Nothing, "an old answer");
        assert_eq!(way.take(&second.answer(seen, [5; 8], &random()), now), Heard::Nothing, "not the relay");
        assert!(way.due(now + RETRY).is_some(), "no answer yet: another knock");
        assert_eq!(way.take(&second.answer(seen, [5; 8], &key), now), Heard::Open { address: Some(seen.into()) });
        let third = Knock::read(&way.due(now + KNOCK_EVERY).unwrap(), &key).unwrap();
        assert_eq!(way.take(&third.answer(seen, [5; 8], &key), now), Heard::Open { address: None });
        assert_eq!(way.take(&[0x80, 0x60], now), Heard::Media);
    }
}
