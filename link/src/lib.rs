//! How a Lumen phone and a Lumen PC keep in touch once the phone has saved the PC: what they say to each other
//! (`message`), what goes over a connection of its own because it is large or asked for (`data`), how they prove who
//! they are and keep it private (`secure`), and when they ask whether the other is still there (`pulse`). Both apps use
//! this crate, so the two sides cannot drift apart. The design is in `docs/link.md`.

pub mod data;
pub mod door;
pub mod greet;
pub mod message;
pub mod pulse;
pub mod rate;
pub mod secure;
pub mod relay;
pub mod remote;
pub mod udp;

pub use message::{Action, Hello, Message, Notification, Status};
pub use secure::{Channel, Hand, LinkError, PcHandshake, PhoneHandshake, Saved, Session, Who};

/// The protocol version both sides send in the handshake.
pub const VERSION: u32 = 1;

/// The WebSocket path of the link on the phone.
pub const PATH: &str = "/link";
/// The WebSocket path on the phone for watching its screen.
pub const SCREEN_PATH: &str = "/signal";

/// UDP port phones answer single-packet LAN discovery probes on.
pub const DISCOVERY_PORT: u16 = 45871;
/// Payload sent to `DISCOVERY_PORT` to ask phones for their `/info` JSON immediately.
pub const DISCOVERY_QUERY: &[u8] = b"LUMEN_DISCOVER_V1";

/// Either side sends `ping` after this long without sending anything…
pub const PING_AFTER: std::time::Duration = std::time::Duration::from_secs(25);
/// …expects a `pong` (or any frame) within this long after sending `ping`…
pub const PONG_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// …and drops the link after this long without hearing anything.
pub const SILENT_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// How long a link may be silent before the PC asks, when both sides can be calm (see `pulse`) and the PC hears the phone
/// come back to the network…
pub const CALM_FOR: std::time::Duration = std::time::Duration::from_secs(600);
/// …how long when it can't hear that, because the network keeps announcements from it…
pub const CALM_UNHEARD_FOR: std::time::Duration = std::time::Duration::from_secs(60);
/// …and how long before the phone asks. Its clock for this stands still while it sleeps, so this wakes no phone. It is
/// how a phone in use learns that its PC left without a word.
pub const PHONE_CALM_FOR: std::time::Duration = std::time::Duration::from_secs(300);

/// The largest message either side accepts, after decryption.
pub const MAX_MESSAGE: usize = 1 << 20;

/// The largest file of a copied picture: in base64 it still fits in a message. A larger one is shrunk first.
pub const MAX_PICTURE: usize = 700 * 1024;

/// The largest file of a picture in a notification.
pub const MAX_SHOWN: usize = 300 * 1024;

/// Lower-case hex of `bytes`.
pub fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(DIGITS[(byte >> 4) as usize] as char);
        text.push(DIGITS[(byte & 15) as usize] as char);
    }
    text
}

/// The secret a saved PC proves: SHA-256 of the key the phone gave it when it saved it (its 64 hex digits, as text), or
/// `None` when `saved_key` isn't such a key. The phone keeps only this hash.
pub fn link_key(saved_key: &str) -> Option<[u8; 32]> {
    use sha2::Digest;
    let valid = saved_key.len() == 64 && saved_key.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    valid.then(|| sha2::Sha256::digest(saved_key.as_bytes()).into())
}

/// The bytes of `text`, which must be exactly `N` bytes of hex.
pub fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let mut bytes = [0u8; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = digit(text[index * 2])? << 4 | digit(text[index * 2 + 1])?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_link_key_is_the_hash_the_phone_keeps() {
        let key = "0123456789abcdef".repeat(4);
        let hash = super::link_key(&key).unwrap();
        use sha2::Digest;
        assert_eq!(hash, <[u8; 32]>::from(sha2::Sha256::digest(key.as_bytes())));
        assert_eq!(super::link_key("ABC"), None);
        assert_eq!(super::link_key(&"G".repeat(64)), None);
    }

    use super::*;

    #[test]
    fn hex_goes_there_and_back() {
        let bytes = [0u8, 1, 0x7f, 0x80, 0xfe, 0xff];
        assert_eq!(to_hex(&bytes), "00017f80feff");
        assert_eq!(from_hex::<6>("00017F80FEFF"), Some(bytes));
        assert_eq!(from_hex::<6>("00017f80fef"), None);
        assert_eq!(from_hex::<1>("zz"), None);
    }
}
