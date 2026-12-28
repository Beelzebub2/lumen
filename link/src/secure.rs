//! What is said before a connection is private, and the encrypted frames after it.
//!
//! Every connection on the local network starts with a handshake (`handshake`): the PC proves it holds the key the
//! phone gave it when it saved it, or that it knows the phone's PIN, and the phone proves the same. Neither the key nor
//! the PIN crosses the network, and both sides agree on new keys for that connection alone. Each frame's nonce is a
//! counter, so a frame replayed, dropped or reordered fails to open.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hmac::Hmac;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::message::Message;
use crate::MAX_MESSAGE;

pub mod handshake;
mod pin;
mod v1;
pub mod v2;

pub use handshake::{Channel, PcHandshake, PhoneHandshake, Proven, Saved, Who};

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
    /// One of the two is too old to connect safely, and needs an update.
    pub const VERSION: &str = "version";
    /// The person turned Link off on the phone.
    pub const OFF: &str = "off";
}

/// The handshake, in plain JSON text frames before the encrypted ones. Anyone on the network may read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Hand {
    /// Phone to PC, first.
    Challenge {
        v: u32,
        phone: String,
        nonce: String,
        /// What a PC needs to agree on new keys. Phones before 1.12 have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fresh: Option<Fresh>,
    },
    /// PC to phone: how it proves itself, and the proof.
    Open { v: u32, share: String, by: By, proof: String },
    /// PC to phone, from PCs before 1.12: who it is and its proof. Its keys come from the saved key alone.
    Hello { v: u32, pc: String, nonce: String, proof: String },
    /// PC to phone, from PCs before 1.12, with the PIN for all to read. Refused.
    Pair { v: u32 },
    /// Phone to PC: the PC is known, and the phone's own proof.
    Ok { proof: String },
    /// Phone to PC: refused; see `codes`.
    Error {
        code: String,
        /// In milliseconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after: Option<u64>,
    },
}

impl Hand {
    pub fn refusal(code: &str) -> Hand {
        Hand::Error { code: code.to_string(), retry_after: None }
    }
}

/// The phone's part of the new keys: a one-time public key and random bytes, and the same mixed with its PIN for a PC
/// that isn't saved yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fresh {
    pub share: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

/// What a PC proves itself with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum By {
    /// The key the phone gave it: what only this key makes of the phone's nonce. It says nothing to anyone else, and
    /// is another one each time.
    Key(String),
    /// The phone's PIN: the PC's half of an exchange that shows nothing of it.
    Pin(String),
}

/// What a PC says first in private, after proving it knows the PIN: who to save.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairing {
    pub pc: String,
    pub name: String,
}

/// What the phone answers: the key that proves this PC from now on, 64 lowercase hex digits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    pub key: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkError {
    /// The other side broke the protocol.
    Protocol(&'static str),
    /// The phone refused, with one of `codes`.
    Refused(String),
    /// The other side's proof was wrong: it is not the one that has the key or the PIN.
    Impostor,
    /// The phone runs a Lumen from before connections agreed on new keys, and this needs one that does.
    Outdated,
    /// Too many wrong PINs: the phone takes none for this many milliseconds.
    Locked(u64),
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
            LinkError::Locked(_) => write!(f, "too many wrong PINs"),
            LinkError::Outdated => write!(f, "the phone needs a newer PhoneDeskSync"),
            LinkError::Sealed => write!(f, "a link frame did not open"),
            LinkError::TooBig => write!(f, "a link message was too large"),
            LinkError::Malformed => write!(f, "a link message could not be read"),
        }
    }
}

impl std::error::Error for LinkError {}

/// One side of a link once the handshake is done: seals what it sends and opens what it receives.
pub struct Session {
    seal: ChaCha20Poly1305,
    open: ChaCha20Poly1305,
    sent: u64,
    received: u64,
    fresh: bool,
}

impl Session {
    fn new(seal: [u8; 32], open: [u8; 32], fresh: bool) -> Session {
        let cipher = |key: [u8; 32]| ChaCha20Poly1305::new_from_slice(&key).expect("a 32-byte key");
        Session { seal: cipher(seal), open: cipher(open), sent: 0, received: 0, fresh }
    }

    /// Whether its keys were agreed on for it alone. The side that sees this for the first time should keep it with the
    /// pair (`Saved::fresh`).
    pub fn is_fresh(&self) -> bool {
        self.fresh
    }

    fn nonce(counter: u64) -> Nonce {
        let mut bytes = [0u8; 12];
        bytes[4..].copy_from_slice(&counter.to_be_bytes());
        Nonce::from(bytes)
    }

    /// The binary frame for `message`.
    pub fn seal(&mut self, message: &Message) -> Vec<u8> {
        self.seal_json(message)
    }

    /// The binary frame for `value` as JSON.
    pub fn seal_json(&mut self, value: &impl Serialize) -> Vec<u8> {
        self.seal_bytes(&serde_json::to_vec(value).expect("messages always serialise"))
    }

    /// The binary frame for `bytes`, whatever they are.
    pub(crate) fn seal_bytes(&mut self, bytes: &[u8]) -> Vec<u8> {
        let frame = self.seal.encrypt(&Self::nonce(self.sent), bytes).expect("ChaCha20-Poly1305 seals any length used here");
        self.sent += 1;
        frame
    }

    /// The message in a binary frame. `Sealed` and `TooBig` end the link; `Malformed` skips one message.
    pub fn open(&mut self, frame: &[u8]) -> Result<Message, LinkError> {
        self.open_json(frame)
    }

    /// The JSON in a binary frame. The same errors as `open`.
    pub fn open_json<T: DeserializeOwned>(&mut self, frame: &[u8]) -> Result<T, LinkError> {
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
