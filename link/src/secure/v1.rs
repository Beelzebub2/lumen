//! The proofs and keys of PCs and phones from before 1.12: both come from the saved key and two nonces, with nothing
//! that is thrown away afterwards. They stay only for a pair where one of the two wasn't updated yet.

use hkdf::Hkdf;
use hmac::{KeyInit, Mac};
use sha2::Sha256;

use super::{Channel, HmacSha256, Session};
use crate::relay::Role;
use crate::{from_hex, to_hex};

/// What both sides know once the PC said hello.
pub struct Known {
    /// What the connection is for, in the labels.
    what: &'static str,
    pub key: [u8; 32],
    pub phone_nonce: [u8; 32],
    pub pc_nonce: [u8; 32],
}

impl Known {
    /// `None` for what these versions never had.
    pub fn new(channel: Channel, key: [u8; 32], phone_nonce: [u8; 32], pc_nonce: [u8; 32]) -> Option<Known> {
        let what = match channel {
            Channel::Link => "link",
            Channel::Data => "data",
            Channel::Screen => return None,
        };
        Some(Known { what, key, phone_nonce, pc_nonce })
    }

    fn mac(&self, role: Role) -> HmacSha256 {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("HMAC takes any key length");
        mac.update(format!("lumen {} 1 {}", self.what, role.name()).as_bytes());
        mac.update(&self.phone_nonce);
        mac.update(&self.pc_nonce);
        mac
    }

    pub fn proof(&self, role: Role) -> String {
        to_hex(&self.mac(role).finalize().into_bytes())
    }

    /// Checks a proof in constant time.
    pub fn proven(&self, role: Role, proof: &str) -> bool {
        from_hex::<32>(proof).is_some_and(|bytes| self.mac(role).verify_slice(&bytes).is_ok())
    }

    pub fn session(&self, role: Role) -> Session {
        let salt = [self.phone_nonce, self.pc_nonce].concat();
        let hkdf = Hkdf::<Sha256>::new(Some(&salt), &self.key);
        let key = |from: Role| {
            let mut key = [0u8; 32];
            let label = format!("lumen {} 1 {}>{}", self.what, from.name(), from.peer().name());
            hkdf.expand(label.as_bytes(), &mut key).expect("32 bytes is a valid HKDF length");
            key
        };
        Session::new(key(role), key(role.peer()), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Worked out with the 1.11 code, so a phone or PC that stayed there still links.
    #[test]
    fn proofs_and_frames_are_those_of_earlier_versions() {
        let known = Known::new(Channel::Link, [7; 32], [1; 32], [2; 32]).unwrap();
        assert_eq!(known.proof(Role::Pc), PROOF_PC);
        assert_eq!(known.proof(Role::Phone), PROOF_PHONE);
        assert_eq!(to_hex(&known.session(Role::Pc).seal(&crate::Message::Ping)), FRAME);
        let data = Known::new(Channel::Data, [7; 32], [1; 32], [2; 32]).unwrap();
        assert_eq!(data.proof(Role::Pc), PROOF_DATA);
        assert!(Known::new(Channel::Screen, [7; 32], [1; 32], [2; 32]).is_none());
    }

    const PROOF_PC: &str = "318e3cdbb7788feff7d865f8150d4364e61da9bde04a87962c312df3df75d177";
    const PROOF_PHONE: &str = "7aac160a1e23fade0595f48e47a060de99aaa7b51054719d3db58b20b0566781";
    const FRAME: &str = "c5289112e431254b464798f0c617c3a6e2ef418b8976b9e4021bf58f82400a";
    const PROOF_DATA: &str = "d96f67a8d021055650ecd205cd7047d8ae920b8aac0b8eca075d537f1f5ca3e3";
}
