//! Link v2: one-time X25519 keys tied to a secret both sides have. Only a verified peer proof can produce a session.
//! Through a relay it is the whole handshake; on the local network `handshake` uses the same with labels of its own.
use super::{HmacSha256, LinkError, Session};
use crate::{
    message::{JSON, OPUS},
    relay::{mailbox, random, Role, MAX_FRAME},
    Message,
};
use chacha20poly1305::{
    aead::{Aead, Payload},
    ChaCha20Poly1305, KeyInit,
};
use hkdf::Hkdf;
use hmac::Mac;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use x25519_dalek::{EphemeralSecret, PublicKey};

const LIMIT: u64 = 1 << 24;
pub const LIFETIME: Duration = Duration::from_secs(86400);
pub struct Hello {
    role: Role,
    private: EphemeralSecret,
    public: [u8; 64],
}
pub struct Proof {
    role: Role,
    transcript: Vec<u8>,
    psk: [u8; 32],
    shared: x25519_dalek::SharedSecret,
}

impl Hello {
    pub fn start(role: Role) -> (Self, [u8; 64]) {
        let private = EphemeralSecret::random();
        let mut public = [0; 64];
        public[..32].copy_from_slice(PublicKey::from(&private).as_bytes());
        public[32..].copy_from_slice(&random());
        (
            Self {
                role,
                private,
                public,
            },
            public,
        )
    }
    pub fn exchange(self, secret: &[u8; 32], peer: &[u8]) -> Result<(Proof, [u8; 32]), LinkError> {
        let context = [b"lumen-link-2".as_slice(), mailbox(secret).as_bytes()].concat();
        self.exchange_for(&context, b"lumen-e2ee-v2", secret, peer)
    }
    /// The same for another purpose. `context` says what the two talk about: both must mean the same thing, and nothing
    /// said in one context counts in another. `label` keeps what is derived from `secret` apart.
    pub(super) fn exchange_for(
        self,
        context: &[u8],
        label: &[u8],
        secret: &[u8; 32],
        peer: &[u8],
    ) -> Result<(Proof, [u8; 32]), LinkError> {
        if peer.len() != 64 || peer == self.public {
            return Err(LinkError::Impostor);
        }
        let peer_key: [u8; 32] = peer[..32].try_into().unwrap();
        let shared = self.private.diffie_hellman(&PublicKey::from(peer_key));
        if !shared.was_contributory() {
            return Err(LinkError::Impostor);
        }
        let (phone, pc) = if self.role == Role::Phone {
            (&self.public[..], peer)
        } else {
            (peer, &self.public[..])
        };
        let transcript = [
            context,
            &phone[..32],
            &pc[..32],
            &phone[32..],
            &pc[32..],
        ]
        .concat();
        let mut psk = [0; 32];
        Hkdf::<Sha256>::new(None, secret)
            .expand(label, &mut psk)
            .unwrap();
        let proof = Proof {
            role: self.role,
            transcript,
            psk,
            shared,
        };
        let tag = proof.mac(self.role).finalize().into_bytes().into();
        Ok((proof, tag))
    }
}
impl Proof {
    fn mac(&self, role: Role) -> HmacSha256 {
        let mut mac = HmacSha256::new_from_slice(&self.psk).unwrap();
        mac.update(role.name().as_bytes());
        mac.update(&self.transcript);
        mac
    }
    /// The keys for what this side sends and what it receives, once the peer's proof is right.
    fn keys(self, peer: &[u8]) -> Result<[[u8; 32]; 2], LinkError> {
        self.mac(self.role.peer())
            .verify_slice(peer)
            .map_err(|_| LinkError::Impostor)?;
        let mut ikm = [0; 64];
        ikm[..32].copy_from_slice(self.shared.as_bytes());
        ikm[32..].copy_from_slice(&self.psk);
        let hkdf = Hkdf::<Sha256>::new(Some(&Sha256::digest(&self.transcript)), &ikm);
        let from = |sender| {
            let name: &[u8] = if sender == Role::Pc {
                b"pc>phone"
            } else {
                b"phone>pc"
            };
            let mut key = [0; 32];
            hkdf.expand(name, &mut key).unwrap();
            key
        };
        Ok([from(self.role), from(self.role.peer())])
    }
    pub fn finish(self, peer: &[u8]) -> Result<Channel, LinkError> {
        let role = self.role;
        let [send, receive] = self.keys(peer)?;
        let direction = |sender, key: [u8; 32]| Direction {
            cipher: ChaCha20Poly1305::new_from_slice(&key).unwrap(),
            id: if sender == Role::Pc { 1 } else { 2 },
            counter: 0,
        };
        Ok(Channel {
            send: direction(role, send),
            receive: direction(role.peer(), receive),
            start: Instant::now(),
            failed: false,
        })
    }
    /// The same for the local network, where frames look the way they always did.
    pub(super) fn session(self, peer: &[u8]) -> Result<Session, LinkError> {
        let [send, receive] = self.keys(peer)?;
        Ok(Session::new(send, receive, true))
    }
}
struct Direction {
    cipher: ChaCha20Poly1305,
    id: u8,
    counter: u64,
}
pub struct Channel {
    send: Direction,
    receive: Direction,
    start: Instant,
    failed: bool,
}

impl Channel {
    fn check(&self) -> Result<(), LinkError> {
        if self.failed
            || self.send.counter >= LIMIT
            || self.receive.counter >= LIMIT
            || self.start.elapsed() >= LIFETIME
        {
            Err(LinkError::Sealed)
        } else {
            Ok(())
        }
    }
    pub fn seal(&mut self, message: &Message) -> Result<Vec<u8>, LinkError> {
        self.check()?;
        let mut data = Vec::new();
        if let Message::Opus { data: packet, channels } = message {
            if packet.is_empty() || !matches!(*channels, 2 | 6 | 8) {
                return Err(LinkError::Malformed);
            }
            data.extend([OPUS, *channels]);
            data.extend_from_slice(packet);
        } else {
            data.push(JSON);
            serde_json::to_writer(&mut data, message).map_err(|_| LinkError::Malformed)?;
        }
        if data.len() + 17 > MAX_FRAME {
            return Err(LinkError::TooBig);
        }
        let d = &mut self.send;
        let mut frame = vec![data[0]];
        frame.extend(
            d.cipher
                .encrypt(
                    &Session::nonce(d.counter),
                    Payload {
                        msg: &data,
                        aad: &[2, d.id, data[0]],
                    },
                )
                .map_err(|_| LinkError::Sealed)?,
        );
        d.counter += 1;
        Ok(frame)
    }
    pub fn open(&mut self, frame: &[u8]) -> Result<Message, LinkError> {
        self.check()?;
        self.failed = true;
        if !(18..=MAX_FRAME).contains(&frame.len()) {
            return Err(LinkError::Sealed);
        }
        let d = &mut self.receive;
        let data = d
            .cipher
            .decrypt(
                &Session::nonce(d.counter),
                Payload {
                    msg: &frame[1..],
                    aad: &[2, d.id, frame[0]],
                },
            )
            .map_err(|_| LinkError::Sealed)?;
        if data[0] != frame[0] {
            return Err(LinkError::Sealed);
        }
        let message = match data[0] {
            JSON => serde_json::from_slice(&data[1..]).map_err(|_| LinkError::Malformed)?,
            OPUS if data.len() > 2 && matches!(data[1], 2 | 6 | 8) => Message::Opus {
                channels: data[1],
                data: data[2..].to_vec(),
            },
            _ => return Err(LinkError::Malformed),
        };
        d.counter += 1;
        self.failed = false;
        Ok(message)
    }
}

/// Both transports use the existing application loops. Never negotiate v1 over a relay.
pub enum Transport {
    Lan(Session),
    Remote(Channel),
}
impl Transport {
    pub fn remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }
    pub fn seal(&mut self, m: &Message) -> Result<Vec<u8>, LinkError> {
        match self {
            Self::Lan(s) => Ok(match m {
                Message::Opus { data, channels } => s.seal(&Message::Sound {
                    channels: *channels,
                    data: crate::message::base64::encode(data),
                }),
                _ => s.seal(m),
            }),
            Self::Remote(s) => s.seal(m),
        }
    }
    pub fn open(&mut self, f: &[u8]) -> Result<Message, LinkError> {
        match self {
            Self::Lan(s) => s.open(f),
            Self::Remote(s) => s.open(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> (Channel, Channel) {
        let secret = random();
        let (p, a) = Hello::start(Role::Phone);
        let (c, b) = Hello::start(Role::Pc);
        let (p, x) = p.exchange(&secret, &b).unwrap();
        let (c, y) = c.exchange(&secret, &a).unwrap();
        (p.finish(&y).unwrap(), c.finish(&x).unwrap())
    }
    #[test]
    fn no_frame_after_replay_reorder_reflection_or_corruption() {
        for mode in 0..5 {
            let (mut phone, mut pc) = pair();
            let original = phone.seal(&Message::Ring { on: true }).unwrap();
            let mut bad = original.clone();
            match mode {
                0 => bad[4] ^= 1,
                1 => {
                    pc.open(&bad).unwrap();
                }
                2 => bad = phone.seal(&Message::Ping).unwrap(),
                3 => bad = pc.seal(&Message::Ping).unwrap(),
                _ => bad[0] = OPUS,
            }
            assert!(pc.open(&bad).is_err());
            assert!(pc.open(&original).is_err());
        }
    }
    #[test]
    fn raw_audio_and_rekey_limits() {
        let (mut p, mut c) = pair();
        let audio = |channels| Message::Opus { data: vec![128; 500], channels };
        assert!(c.seal(&audio(5)).is_err());
        for channels in [2, 6, 8, 2] {
            let frame = c.seal(&audio(channels)).unwrap();
            assert_eq!(frame.len(), 519);
            assert_eq!(p.open(&frame).unwrap(), audio(channels));
        }
        assert_eq!(
            c.open(&p.seal(&Message::Ping).unwrap()).unwrap(),
            Message::Ping
        );
        c.send.counter = LIMIT;
        assert!(c.seal(&audio(2)).is_err());
        p.start -= LIFETIME;
        assert!(p.seal(&audio(2)).is_err());
    }
    #[test]
    fn unverified_keys_and_low_order_points_fail() {
        let (p, a) = Hello::start(Role::Phone);
        let (c, b) = Hello::start(Role::Pc);
        let (p, _) = p.exchange(&random(), &b).unwrap();
        let (_, y) = c.exchange(&random(), &a).unwrap();
        assert!(p.finish(&y).is_err());
        assert!(Hello::start(Role::Pc)
            .0
            .exchange(&random(), &[0; 64])
            .is_err());
    }
}
