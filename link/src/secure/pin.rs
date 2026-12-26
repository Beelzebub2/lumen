//! Proving the PIN without showing it (SPAKE2, RFC 9382's method, on the Ed25519 group).
//!
//! Each side sends one message made of a random number and the PIN. Whoever reads both learns nothing about the PIN, and
//! whoever poses as one side finds out whether a single guess was right, and only by telling the other side about it. So
//! six digits are enough, as long as the phone counts wrong ones.

use spake2::{Ed25519Group, Identity, Password, Spake2};

const PC: &[u8] = b"lumen pc";
const PHONE: &[u8] = b"lumen phone";

/// One side's half, until the other side's message arrives.
pub struct Half(Spake2<Ed25519Group>);

impl Half {
    /// The PC's half, and what it sends.
    pub fn pc(pin: &str) -> (Half, Vec<u8>) {
        let (half, message) = Spake2::start_a(&Password::new(pin), &Identity::new(PC), &Identity::new(PHONE));
        (Half(half), message)
    }

    /// The phone's half, and what it sends.
    pub fn phone(pin: &str) -> (Half, Vec<u8>) {
        let (half, message) = Spake2::start_b(&Password::new(pin), &Identity::new(PC), &Identity::new(PHONE));
        (Half(half), message)
    }

    /// The secret both sides have when they used the same PIN; another one each time. `None` when `message` is none of
    /// the other side's.
    pub fn finish(self, message: &[u8]) -> Option<[u8; 32]> {
        self.0.finish(message).ok()?.try_into().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_pin_gives_the_same_secret_and_another_one_does_not() {
        let secrets = |pc_pin: &str, phone_pin: &str| {
            let ((pc, to_phone), (phone, to_pc)) = (Half::pc(pc_pin), Half::phone(phone_pin));
            (pc.finish(&to_pc).unwrap(), phone.finish(&to_phone).unwrap())
        };
        let (pc, phone) = secrets("123456", "123456");
        assert_eq!(pc, phone);
        assert_ne!(pc, secrets("123456", "123456").0, "a new secret each time");
        let (pc, phone) = secrets("123456", "123457");
        assert_ne!(pc, phone);
    }

    #[test]
    fn a_message_sent_back_or_cut_short_gives_no_secret() {
        let (pc, to_phone) = Half::pc("123456");
        assert_eq!(pc.finish(&to_phone), None, "its own message");
        let (_, to_pc) = Half::phone("123456");
        assert_eq!(Half::pc("123456").0.finish(&to_pc[..32]), None);
    }
}
