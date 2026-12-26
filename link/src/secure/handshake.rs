//! The handshake on the local network, the same for the link, for files and for watching the screen.
//!
//! The phone speaks first and sends its part of the new keys along. The PC answers with its own part, says what it
//! proves itself with, and proves it; the phone answers with its proof. What both must know is the key the phone gave the
//! PC when it saved it, or a secret that only the same PIN gives (`pin`). The keys come from that and from one-time
//! X25519 keys (`v2`), so a key that leaks later opens nothing that was said before.
//!
//! A PC or phone from before 1.12 still links with its saved key alone (`v1`), until both have used the new way once.
//! From then on neither accepts less, whoever asks.

use hmac::{KeyInit, Mac};

use super::pin::Half;
use super::v1::Known;
use super::{codes, v2, By, Fresh, Hand, HmacSha256, LinkError, Session};
use crate::relay::{random, Role};
use crate::{from_hex, to_hex, VERSION};

/// The version of the handshake that agrees on new keys.
const FRESH: u32 = 2;
/// Keeps what this handshake makes of a saved key apart from everything else made of it.
const LABEL: &[u8] = b"lumen-lan-2";
/// How long a phone that says no more than "locked" keeps PCs waiting.
const LOCKED_FOR: u64 = 60_000;

/// Which of a phone's connections a handshake is for. Each has proofs and keys of its own, so nobody in between can
/// pass what was said on one off on another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// The link itself (`crate::PATH`).
    Link,
    /// Files and other large things (`crate::data::PATH`).
    Data,
    /// Watching the phone's screen (`crate::SCREEN_PATH`).
    Screen,
}

/// A pair of a phone and a PC, as each keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// The PC's ID.
    pub pc: String,
    /// See `crate::link_key`.
    pub key: [u8; 32],
    /// The other side has agreed on new keys before: nothing less is accepted from it.
    pub fresh: bool,
}

/// Who a PC proved to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    /// The saved PC with this ID.
    Saved(String),
    /// Someone who knows the PIN.
    Guest,
}

/// A PC that the phone lets in. Send it `reply`, and go on in private.
pub struct Proven {
    pub who: Who,
    pub reply: Hand,
    pub session: Session,
}

/// What both sides must mean the same by, or their proofs don't match.
fn context(channel: Channel, by: &By, nonce: &[u8; 32], phone: &str) -> Vec<u8> {
    let what: &[u8] = match (channel, by) {
        (Channel::Link, By::Key(_)) => b" link key ",
        (Channel::Link, By::Pin(_)) => b" link pin ",
        (Channel::Data, By::Key(_)) => b" data key ",
        (Channel::Data, By::Pin(_)) => b" data pin ",
        (Channel::Screen, By::Key(_)) => b" screen key ",
        (Channel::Screen, By::Pin(_)) => b" screen pin ",
    };
    [LABEL, what, nonce, phone.as_bytes()].concat()
}

/// What tells the phone which saved key the PC holds, and tells anyone else nothing: the nonce is another each time.
fn hint(key: &[u8; 32], nonce: &[u8; 32]) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(LABEL);
    mac.update(b" who ");
    mac.update(nonce);
    mac
}

/// The phone's half of the handshake.
pub struct PhoneHandshake {
    channel: Channel,
    phone: String,
    nonce: [u8; 32],
    keys: v2::Hello,
    pin: Option<Half>,
}

impl PhoneHandshake {
    /// Starts it for one of the phone's connections: send the returned challenge first. With `pin`, a PC that isn't
    /// saved may prove itself with it.
    pub fn start(channel: Channel, phone_id: &str, pin: Option<&str>) -> (PhoneHandshake, Hand) {
        let nonce = random();
        let (keys, share) = v2::Hello::start(Role::Phone);
        let (pin, message) = pin.map(Half::phone).unzip();
        let fresh = Fresh { share: to_hex(&share), pin: message.map(|message| to_hex(&message)) };
        let challenge = Hand::Challenge { v: VERSION, phone: phone_id.to_string(), nonce: to_hex(&nonce), fresh: Some(fresh) };
        (PhoneHandshake { channel, phone: phone_id.to_string(), nonce, keys, pin }, challenge)
    }

    /// Checks the PC's answer against the saved PCs. `judge` hears whether a PIN was right, counts wrong ones, and has
    /// the last word: it may refuse a right one after too many wrong ones. On failure, send the returned `Error` and
    /// close.
    pub fn finish(self, answer: &Hand, saved: &[Saved], judge: impl FnOnce(bool) -> Result<(), Hand>) -> Result<Proven, Hand> {
        match answer {
            Hand::Open { v: FRESH, share, by, proof } => self.fresh(share, by, proof, saved, judge),
            Hand::Hello { v: VERSION, pc, nonce, proof } => self.old(pc, nonce, proof, saved),
            _ => Err(Hand::refusal(codes::VERSION)),
        }
    }

    fn fresh(self, share: &str, by: &By, proof: &str, saved: &[Saved], judge: impl FnOnce(bool) -> Result<(), Hand>) -> Result<Proven, Hand> {
        let bad = || Hand::refusal(codes::BAD_PROOF);
        let (share, proof) = (from_hex::<64>(share).ok_or_else(bad)?, from_hex::<32>(proof).ok_or_else(bad)?);
        let (secret, who) = match by {
            By::Key(sent) => {
                let sent = from_hex::<32>(sent).ok_or_else(bad)?;
                let pc = saved.iter().find(|saved| hint(&saved.key, &self.nonce).verify_slice(&sent).is_ok());
                let pc = pc.ok_or_else(|| Hand::refusal(codes::UNKNOWN_PC))?;
                (pc.key, Who::Saved(pc.pc.clone()))
            }
            By::Pin(message) => {
                let message = from_hex::<33>(message).ok_or_else(bad)?;
                let half = self.pin.ok_or_else(|| Hand::refusal(codes::UNKNOWN_PC))?;
                (half.finish(&message).ok_or_else(bad)?, Who::Guest)
            }
        };
        let context = context(self.channel, by, &self.nonce, &self.phone);
        let (keys, own) = self.keys.exchange_for(&context, LABEL, &secret, &share).map_err(|_| bad())?;
        let session = keys.session(&proof);
        if who == Who::Guest {
            judge(session.is_ok())?;
        }
        let session = session.map_err(|_| bad())?;
        Ok(Proven { who, reply: Hand::Ok { proof: to_hex(&own) }, session })
    }

    fn old(self, pc: &str, nonce: &str, proof: &str, saved: &[Saved]) -> Result<Proven, Hand> {
        let bad = || Hand::refusal(codes::BAD_PROOF);
        let nonce = from_hex::<32>(nonce).ok_or_else(bad)?;
        let saved = saved.iter().find(|saved| saved.pc == pc).ok_or_else(|| Hand::refusal(codes::UNKNOWN_PC))?;
        let known = Known::new(self.channel, saved.key, self.nonce, nonce).filter(|_| !saved.fresh);
        let known = known.ok_or_else(|| Hand::refusal(codes::VERSION))?;
        if !known.proven(Role::Pc, proof) {
            return Err(bad());
        }
        let reply = Hand::Ok { proof: known.proof(Role::Phone) };
        Ok(Proven { who: Who::Saved(pc.to_string()), reply, session: known.session(Role::Phone) })
    }
}

/// The PC's half of the handshake.
pub struct PcHandshake(Waits);

/// What the PC checks the phone's reply with.
enum Waits {
    Fresh(v2::Proof),
    Old(Known),
}

impl PcHandshake {
    /// Answers the phone's challenge with the saved key. `phone_id` is the phone the PC meant to reach: a different
    /// phone at that address is refused before anything is sent.
    pub fn answer(channel: Channel, challenge: &Hand, phone_id: &str, saved: &Saved) -> Result<(PcHandshake, Hand), LinkError> {
        let (nonce, fresh) = read(challenge, Some(phone_id))?;
        let Some(fresh) = fresh else {
            let own = random();
            let known = Known::new(channel, saved.key, nonce, own).filter(|_| !saved.fresh).ok_or(LinkError::Outdated)?;
            let hello = Hand::Hello { v: VERSION, pc: saved.pc.clone(), nonce: to_hex(&own), proof: known.proof(Role::Pc) };
            return Ok((PcHandshake(Waits::Old(known)), hello));
        };
        let by = By::Key(to_hex(&hint(&saved.key, &nonce).finalize().into_bytes()));
        open(channel, by, &saved.key, &nonce, phone_id, fresh)
    }

    /// Answers the phone's challenge with its PIN. `phone_id` is the phone the PC meant to reach, if it knows that.
    pub fn answer_pin(channel: Channel, challenge: &Hand, phone_id: Option<&str>, pin: &str) -> Result<(PcHandshake, Hand), LinkError> {
        let (nonce, fresh) = read(challenge, phone_id)?;
        let Hand::Challenge { phone, .. } = challenge else { return Err(LinkError::Protocol("no challenge")) };
        let fresh = fresh.ok_or(LinkError::Outdated)?;
        let message = fresh.pin.as_deref().and_then(from_hex::<33>).ok_or(LinkError::Protocol("no PIN is taken here"))?;
        let (half, own) = Half::pc(pin);
        let secret = half.finish(&message).ok_or(LinkError::Protocol("bad PIN exchange"))?;
        open(channel, By::Pin(to_hex(&own)), &secret, &nonce, phone, fresh)
    }

    /// Checks the phone's reply and starts the session.
    pub fn finish(self, reply: &Hand) -> Result<Session, LinkError> {
        match reply {
            Hand::Ok { proof } => match self.0 {
                Waits::Fresh(keys) => keys.session(&from_hex::<32>(proof).ok_or(LinkError::Impostor)?),
                Waits::Old(known) if known.proven(Role::Phone, proof) => Ok(known.session(Role::Pc)),
                Waits::Old(_) => Err(LinkError::Impostor),
            },
            reply => Err(refused(reply)),
        }
    }
}

/// Why the phone sent something else than was due.
pub fn refused(hand: &Hand) -> LinkError {
    match hand {
        Hand::Error { code, retry_after } if code == codes::LOCKED => LinkError::Locked(retry_after.unwrap_or(LOCKED_FOR)),
        Hand::Error { code, .. } => LinkError::Refused(code.clone()),
        _ => LinkError::Protocol("that was not next in the handshake"),
    }
}

/// The nonce in a challenge from the right phone, and its part of the new keys unless it is too old for that.
fn read<'a>(challenge: &'a Hand, phone_id: Option<&str>) -> Result<([u8; 32], Option<&'a Fresh>), LinkError> {
    let Hand::Challenge { v, phone, nonce, fresh } = challenge else { return Err(refused(challenge)) };
    if *v != VERSION {
        return Err(LinkError::Refused(codes::VERSION.into()));
    }
    if phone_id.is_some_and(|id| id != phone) {
        return Err(LinkError::Protocol("another phone answered"));
    }
    Ok((from_hex(nonce).ok_or(LinkError::Protocol("bad nonce"))?, fresh.as_ref()))
}

fn open(channel: Channel, by: By, secret: &[u8; 32], nonce: &[u8; 32], phone: &str, fresh: &Fresh) -> Result<(PcHandshake, Hand), LinkError> {
    let peer = from_hex::<64>(&fresh.share).ok_or(LinkError::Protocol("bad key"))?;
    let (keys, share) = v2::Hello::start(Role::Pc);
    let (keys, proof) = keys.exchange_for(&context(channel, &by, nonce, phone), LABEL, secret, &peer)?;
    Ok((PcHandshake(Waits::Fresh(keys)), Hand::Open { v: FRESH, share: to_hex(&share), by, proof: to_hex(&proof) }))
}

#[cfg(test)]
mod tests;
