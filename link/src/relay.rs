//! Public routing envelope. No pairing or traffic secrets cross this interface.
use crate::{from_hex, to_hex};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

pub const MAX_FRAME: usize = 256 * 1024;
pub fn random() -> [u8; 32] {
    let mut b = [0; 32];
    getrandom::fill(&mut b).expect("system entropy");
    b
}
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn mailbox(secret: &[u8; 32]) -> String {
    let mut h = Hmac::<Sha256>::new_from_slice(secret).unwrap();
    h.update(b"lumen-relay-mailbox-v1");
    URL_SAFE_NO_PAD.encode(&h.finalize().into_bytes()[..16])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Phone,
    Pc,
}
impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Phone => "phone",
            Self::Pc => "pc",
        }
    }
    pub fn peer(self) -> Self {
        match self {
            Self::Phone => Self::Pc,
            Self::Pc => Self::Phone,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Enrollment {
    pub token: String,
    pub public: String,
    pub role: Role,
    pub mailbox: String,
}
impl Enrollment {
    pub fn valid(&self) -> bool {
        from_hex::<32>(&self.token).is_some() && valid_identity(&self.public, &self.mailbox)
    }
}
fn valid_identity(public: &str, mailbox: &str) -> bool {
    mailbox.len() == 22
        && URL_SAFE_NO_PAD
            .decode(mailbox)
            .is_ok_and(|v| v.len() == 16)
        && from_hex(public)
            .and_then(|b| VerifyingKey::from_bytes(&b).ok())
            .is_some_and(|k| !k.is_weak() && to_hex(k.as_bytes()) == public)
}

/// Asks to enroll this device with a GitHub account instead of a code from the operator.
#[derive(Serialize, Deserialize)]
pub struct SignIn {
    pub public: String,
    pub role: Role,
    pub mailbox: String,
}
impl SignIn {
    pub fn valid(&self) -> bool {
        valid_identity(&self.public, &self.mailbox)
    }
}

/// What the relay answers while someone signs in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "kebab-case")]
pub enum SignInStep {
    /// Type `code` on GitHub's page within this many seconds.
    Code { code: String, seconds: u64 },
    /// This device is enrolled. `partner` enrolls the other half of the pair, once, within ten minutes.
    Done { partner: String },
    Failed { reason: SignInFailure },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignInFailure {
    /// This server only takes codes from its operator.
    CodesOnly,
    /// Too many people are signing in right now.
    Busy,
    /// Cancelled on GitHub's page.
    Denied,
    Expired,
    /// The GitHub account is too new.
    NewAccount,
    /// The account already has as many pairs as this server allows.
    TooManyPairs,
    /// The operator blocked the account.
    Blocked,
    GithubUnavailable,
    GoogleUnavailable,
    GoogleDenied,
    #[serde(other)]
    Unknown,
}
impl SignInFailure {
    /// What both apps show.
    pub fn text(self) -> &'static str {
        match self {
            Self::CodesOnly => "This server needs a code from its owner.",
            Self::Busy => "Too many people are signing in. Try again in a few minutes.",
            Self::Denied => "GitHub sign-in was cancelled.",
            Self::Expired => "The code expired. Try again.",
            Self::NewAccount => "This GitHub account is too new for this server.",
            Self::TooManyPairs => "This GitHub account has too many paired devices. Forget one first.",
            Self::Blocked => "This GitHub account can't use this server.",
            Self::GithubUnavailable => "GitHub didn't answer. Try again later.",
            Self::GoogleUnavailable => "Google sign-in is unavailable. Try again later.",
            Self::GoogleDenied => "Google sign-in was cancelled or refused.",
            Self::Unknown => "The server refused. Update PhoneDeskSync and try again.",
        }
    }
}
/// The only page a sign-in code may be typed on. The apps open this address and never one the relay sent.
pub const GOOGLE_SIGN_IN_PAGE: &str = "https://relay.lumen.rrmtools.uk/v1/google/start";
pub const SIGN_IN_PAGE: &str = "https://github.com/login/device";

/// Sent to both sides once the pair is complete.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    /// The month's allowance is used: messages pass, sound doesn't.
    #[serde(default)]
    pub limited: bool,
    /// The way for video, on a relay that forwards it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<crate::door::Door>,
}

/// Why the relay closed a connection, as WebSocket close codes.
pub mod closed {
    /// The device was revoked or never enrolled. Trying again is pointless.
    pub const REVOKED: u16 = 4001;
    /// Every place on the server is taken.
    pub const FULL: u16 = 4002;
    /// The account has as many pairs connected as the server allows.
    pub const TOO_MANY_PAIRS: u16 = 4003;
    /// The other half of the pair left or moved to another network.
    pub const PARTNER_LEFT: u16 = 4004;
}

#[derive(Serialize, Deserialize)]
pub struct Auth {
    pub public: String,
    pub role: Role,
    pub mailbox: String,
    pub timestamp: u64,
    pub forget: bool,
    pub signature: String,
}
impl Auth {
    fn bytes(&self, challenge: &[u8; 32]) -> Vec<u8> {
        let domain: &[u8] = if self.forget {
            b"lumen-relay-forget-v1"
        } else {
            b"lumen-relay-v1"
        };
        [
            domain,
            challenge,
            &self.timestamp.to_be_bytes(),
            self.role.name().as_bytes(),
            self.mailbox.as_bytes(),
        ]
        .concat()
    }
    pub fn sign(
        seed: &[u8; 32],
        nonce: &[u8; 32],
        role: Role,
        mailbox: String,
        forget: bool,
    ) -> Self {
        let key = SigningKey::from_bytes(seed);
        let mut a = Self {
            public: to_hex(key.verifying_key().as_bytes()),
            role,
            mailbox,
            timestamp: now(),
            forget,
            signature: String::new(),
        };
        a.signature = to_hex(&key.sign(&a.bytes(nonce)).to_bytes());
        a
    }
    pub fn valid(&self, nonce: &[u8; 32], time: u64) -> bool {
        let Some(key) = from_hex(&self.public).and_then(|b| VerifyingKey::from_bytes(&b).ok())
        else {
            return false;
        };
        let Some(sig) = from_hex(&self.signature) else {
            return false;
        };
        time.abs_diff(self.timestamp) <= 30
            && self.mailbox.len() == 22
            && key
                .verify_strict(&self.bytes(nonce), &Signature::from_bytes(&sig))
                .is_ok()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auth_binds_nonce_role_time_mailbox_and_intent() {
        let nonce = random();
        let mut a = Auth::sign(&random(), &nonce, Role::Phone, mailbox(&random()), false);
        assert!(a.valid(&nonce, a.timestamp + 30));
        assert!(!a.valid(&nonce, a.timestamp + 31));
        assert!(!a.valid(&random(), a.timestamp));
        a.forget = true;
        assert!(!a.valid(&nonce, a.timestamp));
        a.forget = false;
        a.role = Role::Pc;
        assert!(!a.valid(&nonce, a.timestamp));
        a.role = Role::Phone;
        a.mailbox = mailbox(&random());
        assert!(!a.valid(&nonce, a.timestamp));
    }
}
