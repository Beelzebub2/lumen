//! The handshake and the encrypted frames.
//!
//! Only a PC the phone saved can link: it holds the 256-bit key the phone gave it then. Each side proves it
//! holds the key with an HMAC over two fresh nonces, and both derive one ChaCha20-Poly1305 key per direction
//! from it with HKDF. Each frame's nonce is a counter, so a frame replayed, dropped or reordered fails to open.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::message::Message;
use crate::{from_hex, to_hex, MAX_MESSAGE, VERSION};

pub mod v2;

type HmacSha256 = Hmac<Sha256>;

/// Why a phone refused a PC, sent in `Hand::Error`.
pub mod codes {
    /// The phone does not know this PC, or forgot it.
    pub const UNKNOWN_PC: &str = "unknown-pc";
    /// The PC's proof did not match the key: it holds an old key.
    pub const BAD_PROOF: &str = "bad-proof";
    /// The PIN sent during screen-free pairing was wrong.
    pub const BAD_PIN: &str = "bad-pin";
    /// Too many wrong PINs were tried; retry after `retry_after` milliseconds.
    pub const LOCKED: &str = "locked";
    /// The PC speaks a protocol version the phone does not.
    pub const VERSION: &str = "version";
    /// The person turned Link off on the phone.
    pub const OFF: &str = "off";
}

/// The handshake, in plain JSON text frames before the encrypted ones.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Hand {
    /// Phone to PC, first.
    Challenge { v: u32, phone: String, nonce: String },
    /// PC to phone: who it is and its proof.
    Hello { v: u32, pc: String, nonce: String, proof: String },
    /// PC to phone: pair without screen sharing, using the phone's 6-digit PIN.
    Pair { v: u32, pin: String, pc: String, name: String },
    /// Phone to PC: pairing succeeded; `key` is the saved 64-lowercase-hex secret.
    Paired { key: String },
    /// Phone to PC: the PC is known, and the phone's own proof.
    Ok { proof: String },
    /// Phone to PC: refused; see `codes`.
    Error {
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after: Option<u64>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum PairError {
    /// The phone refused pairing with one of `codes`.
    Refused { code: String, retry_after: Option<u64> },
    /// The phone sent an unexpected or invalid pairing response.
    Protocol(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkError {
    /// The other side broke the protocol.
    Protocol(&'static str),
    /// The phone refused, with one of `codes`.
    Refused(String),
    /// The phone's proof was wrong: it is not the phone that saved this PC.
    Impostor,
    /// A frame did not open: tampered, replayed or out of order.
    Sealed,
    /// A frame larger than `MAX_MESSAGE`.
    TooBig,
    /// A frame opened but held no message this side can read.
    Malformed,
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::Protocol(what) => write!(f, "the other side broke the link protocol: {what}"),
            LinkError::Refused(code) => write!(f, "the phone refused the link ({code})"),
            LinkError::Impostor => write!(f, "the phone could not prove it is the saved phone"),
            LinkError::Sealed => write!(f, "a link frame did not open"),
            LinkError::TooBig => write!(f, "a link message was too large"),
            LinkError::Malformed => write!(f, "a link message could not be read"),
        }
    }
}

impl std::error::Error for LinkError {}

/// Which of a phone's two connections a handshake is for. Each has proofs and keys of its own, so nobody in between
/// can pass what was said on one off on the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// The link itself (`crate::PATH`).
    Link,
    /// Files and other large things (`crate::data::PATH`).
    Data,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Pc,
    Phone,
}

fn nonce() -> [u8; 32] {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    bytes
}

fn mac(channel: Channel, key: &[u8; 32], role: Role, phone_nonce: &[u8; 32], pc_nonce: &[u8; 32]) -> HmacSha256 {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(match (channel, role) {
        (Channel::Link, Role::Pc) => b"lumen link 1 pc",
        (Channel::Link, Role::Phone) => b"lumen link 1 phone",
        (Channel::Data, Role::Pc) => b"lumen data 1 pc",
        (Channel::Data, Role::Phone) => b"lumen data 1 phone",
    });
    mac.update(phone_nonce);
    mac.update(pc_nonce);
    mac
}

fn proof(channel: Channel, key: &[u8; 32], role: Role, phone_nonce: &[u8; 32], pc_nonce: &[u8; 32]) -> String {
    to_hex(&mac(channel, key, role, phone_nonce, pc_nonce).finalize().into_bytes())
}

/// Checks a proof in constant time.
fn proven(channel: Channel, key: &[u8; 32], role: Role, phone_nonce: &[u8; 32], pc_nonce: &[u8; 32], proof: &str) -> bool {
    match from_hex::<32>(proof) {
        Some(bytes) => mac(channel, key, role, phone_nonce, pc_nonce).verify_slice(&bytes).is_ok(),
        None => false,
    }
}

/// The phone's half of the handshake.
pub struct PhoneHandshake {
    channel: Channel,
    nonce: [u8; 32],
}

impl PhoneHandshake {
    /// Starts it for the link: send the returned challenge first.
    pub fn start(phone_id: &str) -> (PhoneHandshake, Hand) {
        PhoneHandshake::start_on(Channel::Link, phone_id)
    }

    /// Starts it for one of the phone's connections.
    pub fn start_on(channel: Channel, phone_id: &str) -> (PhoneHandshake, Hand) {
        let nonce = nonce();
        let challenge = Hand::Challenge { v: VERSION, phone: phone_id.to_string(), nonce: to_hex(&nonce) };
        (PhoneHandshake { channel, nonce }, challenge)
    }

    /// Checks the PC's hello. `key_for` gives the key saved for a PC id. On success, send the returned `Ok`
    /// and use the session; on failure, send the returned `Error` and close.
    pub fn finish(self, hello: &Hand, key_for: impl FnOnce(&str) -> Option<[u8; 32]>) -> Result<(String, Hand, Session), Hand> {
        let refuse = |code: &str| Hand::Error { code: code.to_string(), retry_after: None };
        let Hand::Hello { v, pc, nonce, proof: answer } = hello else { return Err(refuse(codes::VERSION)) };
        if *v != VERSION {
            return Err(refuse(codes::VERSION));
        }
        let Some(pc_nonce) = from_hex::<32>(nonce) else { return Err(refuse(codes::BAD_PROOF)) };
        let Some(key) = key_for(pc) else { return Err(refuse(codes::UNKNOWN_PC)) };
        if !proven(self.channel, &key, Role::Pc, &self.nonce, &pc_nonce, answer) {
            return Err(refuse(codes::BAD_PROOF));
        }
        let ok = Hand::Ok { proof: proof(self.channel, &key, Role::Phone, &self.nonce, &pc_nonce) };
        Ok((pc.clone(), ok, Session::new(self.channel, &key, Role::Phone, &self.nonce, &pc_nonce)))
    }
}

/// The PC's half of the handshake.
pub struct PcHandshake {
    channel: Channel,
    key: [u8; 32],
    phone_nonce: [u8; 32],
    nonce: [u8; 32],
}

impl PcHandshake {
    /// Answers the phone's challenge. `phone_id` is the phone the PC meant to reach: a different phone at that
    /// address is refused before anything is sent.
    pub fn answer(challenge: &Hand, phone_id: &str, pc_id: &str, key: [u8; 32]) -> Result<(PcHandshake, Hand), LinkError> {
        PcHandshake::answer_on(Channel::Link, challenge, phone_id, pc_id, key)
    }

    /// Answers the challenge on one of the phone's connections.
    pub fn answer_on(channel: Channel, challenge: &Hand, phone_id: &str, pc_id: &str, key: [u8; 32]) -> Result<(PcHandshake, Hand), LinkError> {
        let Hand::Challenge { v, phone, nonce: phone_nonce } = challenge else { return Err(LinkError::Protocol("no challenge")) };
        if *v != VERSION {
            return Err(LinkError::Refused(codes::VERSION.into()));
        }
        if phone != phone_id {
            return Err(LinkError::Protocol("another phone answered"));
        }
        let phone_nonce = from_hex::<32>(phone_nonce).ok_or(LinkError::Protocol("bad nonce"))?;
        let nonce = nonce();
        let hello = Hand::Hello { v: VERSION, pc: pc_id.to_string(), nonce: to_hex(&nonce), proof: proof(channel, &key, Role::Pc, &phone_nonce, &nonce) };
        Ok((PcHandshake { channel, key, phone_nonce, nonce }, hello))
    }

    /// Checks the phone's reply and starts the session.
    pub fn finish(self, reply: &Hand) -> Result<Session, LinkError> {
        match reply {
            Hand::Ok { proof } if proven(self.channel, &self.key, Role::Phone, &self.phone_nonce, &self.nonce, proof) => {
                Ok(Session::new(self.channel, &self.key, Role::Pc, &self.phone_nonce, &self.nonce))
            }
            Hand::Ok { .. } => Err(LinkError::Impostor),
            Hand::Error { code, .. } => Err(LinkError::Refused(code.clone())),
            _ => Err(LinkError::Protocol("no reply to hello")),
        }
    }

    /// Builds a screen-free pairing request after verifying the phone's challenge.
    pub fn pair_request(challenge: &Hand, phone_id: &str, pin: &str, pc_id: &str, pc_name: &str) -> Result<Hand, LinkError> {
        let Hand::Challenge { v, phone, .. } = challenge else { return Err(LinkError::Protocol("no challenge")) };
        if *v != VERSION {
            return Err(LinkError::Refused(codes::VERSION.into()));
        }
        if phone != phone_id {
            return Err(LinkError::Protocol("another phone answered"));
        }
        Ok(Hand::Pair { v: VERSION, pin: pin.to_string(), pc: pc_id.to_string(), name: pc_name.to_string() })
    }

    /// Validates the phone's response to [`PcHandshake::pair_request`] and returns the saved key.
    pub fn finish_pair(reply: &Hand) -> Result<String, PairError> {
        match reply {
            Hand::Paired { key } if crate::link_key(key).is_some() => Ok(key.clone()),
            Hand::Paired { .. } => Err(PairError::Protocol("invalid pairing key")),
            Hand::Error { code, retry_after } => Err(PairError::Refused { code: code.clone(), retry_after: *retry_after }),
            _ => Err(PairError::Protocol("no reply to pair request")),
        }
    }
}

/// One side of a link once the handshake is done: seals what it sends and opens what it receives.
pub struct Session {
    seal: ChaCha20Poly1305,
    open: ChaCha20Poly1305,
    sent: u64,
    received: u64,
}

impl Session {
    fn new(channel: Channel, key: &[u8; 32], role: Role, phone_nonce: &[u8; 32], pc_nonce: &[u8; 32]) -> Session {
        let mut salt = [0u8; 64];
        salt[..32].copy_from_slice(phone_nonce);
        salt[32..].copy_from_slice(pc_nonce);
        let hkdf = Hkdf::<Sha256>::new(Some(&salt), key);
        let cipher = |info: &[u8]| {
            let mut okm = [0u8; 32];
            hkdf.expand(info, &mut okm).expect("32 bytes is a valid HKDF length");
            ChaCha20Poly1305::new_from_slice(&okm).expect("a 32-byte key")
        };
        let (to_phone, to_pc): (&[u8], &[u8]) = match channel {
            Channel::Link => (b"lumen link 1 pc>phone", b"lumen link 1 phone>pc"),
            Channel::Data => (b"lumen data 1 pc>phone", b"lumen data 1 phone>pc"),
        };
        let (to_phone, to_pc) = (cipher(to_phone), cipher(to_pc));
        let (seal, open) = match role {
            Role::Pc => (to_phone, to_pc),
            Role::Phone => (to_pc, to_phone),
        };
        Session { seal, open, sent: 0, received: 0 }
    }

    fn nonce(counter: u64) -> Nonce {
        let mut bytes = [0u8; 12];
        bytes[4..].copy_from_slice(&counter.to_be_bytes());
        Nonce::from(bytes)
    }

    /// The binary frame for `message`.
    pub fn seal(&mut self, message: &Message) -> Vec<u8> {
        self.seal_bytes(&serde_json::to_vec(message).expect("messages always serialise"))
    }

    /// The binary frame for `bytes`, whatever they are.
    pub(crate) fn seal_bytes(&mut self, bytes: &[u8]) -> Vec<u8> {
        let frame = self.seal.encrypt(&Self::nonce(self.sent), bytes).expect("ChaCha20-Poly1305 seals any length used here");
        self.sent += 1;
        frame
    }

    /// The message in a binary frame. `Sealed` and `TooBig` end the link; `Malformed` skips one message.
    pub fn open(&mut self, frame: &[u8]) -> Result<Message, LinkError> {
        serde_json::from_slice(&self.open_bytes(frame)?).map_err(|_| LinkError::Malformed)
    }

    /// The bytes in a binary frame. Any error ends the connection.
    pub(crate) fn open_bytes(&mut self, frame: &[u8]) -> Result<Vec<u8>, LinkError> {
        if frame.len() > MAX_MESSAGE + 16 {
            return Err(LinkError::TooBig);
        }
        let bytes = self.open.decrypt(&Self::nonce(self.received), frame).map_err(|_| LinkError::Sealed)?;
        self.received += 1;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Clip, Status};

    const KEY: [u8; 32] = [7; 32];

    fn link(phone_key: [u8; 32], pc_key: [u8; 32]) -> Result<(Session, Session), LinkError> {
        let (phone, challenge) = PhoneHandshake::start("phone-1");
        let (pc, hello) = PcHandshake::answer(&challenge, "phone-1", "pc-1", pc_key)?;
        let (pc_id, ok, phone_session) = match phone.finish(&hello, |id| (id == "pc-1").then_some(phone_key)) {
            Ok(done) => done,
            Err(Hand::Error { code, .. }) => return Err(LinkError::Refused(code)),
            Err(_) => unreachable!(),
        };
        assert_eq!(pc_id, "pc-1");
        Ok((pc.finish(&ok)?, phone_session))
    }

    #[test]
    fn both_sides_read_each_other() {
        let (mut pc, mut phone) = link(KEY, KEY).unwrap();
        let clip = Message::Clip(Clip::text("hello from the PC", false));
        assert_eq!(phone.open(&pc.seal(&clip)).unwrap(), clip);
        let status = Message::Status(Status { battery: Some(64), charging: false, dnd: true });
        assert_eq!(pc.open(&phone.seal(&status)).unwrap(), status);
        assert_eq!(pc.open(&phone.seal(&Message::Ping)).unwrap(), Message::Ping);
    }

    #[test]
    fn a_proof_for_one_connection_is_none_for_the_other() {
        let (phone, challenge) = PhoneHandshake::start_on(Channel::Data, "phone-1");
        let (_, hello) = PcHandshake::answer(&challenge, "phone-1", "pc-1", KEY).unwrap();
        let refusal = phone.finish(&hello, |_| Some(KEY)).err().unwrap();
        assert_eq!(refusal, Hand::Error { code: codes::BAD_PROOF.into(), retry_after: None });
    }

    #[test]
    fn a_wrong_key_is_refused() {
        assert_eq!(link(KEY, [8; 32]).err(), Some(LinkError::Refused(codes::BAD_PROOF.into())));
    }

    #[test]
    fn an_unknown_pc_is_refused() {
        let (phone, challenge) = PhoneHandshake::start("phone-1");
        let (_, hello) = PcHandshake::answer(&challenge, "phone-1", "pc-9", KEY).unwrap();
        let refusal = phone.finish(&hello, |_| None).err().unwrap();
        assert_eq!(refusal, Hand::Error { code: codes::UNKNOWN_PC.into(), retry_after: None });
    }

    #[test]
    fn a_phone_without_the_key_is_found_out() {
        let (_, challenge) = PhoneHandshake::start("phone-1");
        let (pc, _) = PcHandshake::answer(&challenge, "phone-1", "pc-1", KEY).unwrap();
        assert_eq!(pc.finish(&Hand::Ok { proof: to_hex(&[0; 32]) }).err(), Some(LinkError::Impostor));
    }

    #[test]
    fn another_phone_at_the_address_is_refused() {
        let (_, challenge) = PhoneHandshake::start("phone-2");
        assert!(PcHandshake::answer(&challenge, "phone-1", "pc-1", KEY).is_err());
    }

    #[test]
    fn tampered_replayed_and_reflected_frames_do_not_open() {
        let (mut pc, mut phone) = link(KEY, KEY).unwrap();
        let mut frame = pc.seal(&Message::Ring { on: true });
        frame[3] ^= 1;
        assert_eq!(phone.open(&frame), Err(LinkError::Sealed));

        let (mut pc, mut phone) = link(KEY, KEY).unwrap();
        let frame = pc.seal(&Message::Ring { on: true });
        assert!(phone.open(&frame).is_ok());
        assert_eq!(phone.open(&frame), Err(LinkError::Sealed), "the same frame twice");

        let (mut pc, _) = link(KEY, KEY).unwrap();
        let frame = pc.seal(&Message::Ping);
        assert_eq!(pc.open(&frame), Err(LinkError::Sealed), "a frame sent back to its sender");
    }

    #[test]
    fn pair_handshake_round_trips_and_validates() {
        let (_, challenge) = PhoneHandshake::start("phone-1");
        let req = PcHandshake::pair_request(&challenge, "phone-1", "123456", "pc-1", "Desk").unwrap();
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(serde_json::from_str::<Hand>(&json).unwrap(), req);
        assert!(PcHandshake::pair_request(&challenge, "phone-2", "123456", "pc-1", "Desk").is_err());

        let key = "0123456789abcdef".repeat(4);
        let paired = Hand::Paired { key: key.clone() };
        let json = serde_json::to_string(&paired).unwrap();
        assert_eq!(PcHandshake::finish_pair(&serde_json::from_str::<Hand>(&json).unwrap()), Ok(key));
        assert_eq!(PcHandshake::finish_pair(&Hand::Paired { key: "bad".into() }), Err(PairError::Protocol("invalid pairing key")));
    }

    #[test]
    fn error_hand_deserializes_with_or_without_retry_after() {
        let old: Hand = serde_json::from_str(r#"{"type":"error","code":"unknown-pc"}"#).unwrap();
        assert_eq!(old, Hand::Error { code: codes::UNKNOWN_PC.into(), retry_after: None });
        let locked: Hand = serde_json::from_str(r#"{"type":"error","code":"locked","retry_after":60000}"#).unwrap();
        assert_eq!(locked, Hand::Error { code: codes::LOCKED.into(), retry_after: Some(60_000) });
        assert_eq!(
            PcHandshake::finish_pair(&locked),
            Err(PairError::Refused { code: codes::LOCKED.into(), retry_after: Some(60_000) })
        );
    }
}
