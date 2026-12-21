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
        from_hex::<32>(&self.token).is_some()
            && self.mailbox.len() == 22
            && URL_SAFE_NO_PAD
                .decode(&self.mailbox)
                .is_ok_and(|v| v.len() == 16)
            && from_hex(&self.public)
                .and_then(|b| VerifyingKey::from_bytes(&b).ok())
                .is_some_and(|k| !k.is_weak() && to_hex(k.as_bytes()) == self.public)
    }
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
