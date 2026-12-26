//! Who may connect: a saved PC by its key, anyone else by the PIN, with guessing slowed down.
//!
//! Saving a PC gives it a random 256-bit key. The phone keeps only the key's SHA-256 hash, which is what the handshake
//! proves (see lumen-link): neither the key nor the PIN crosses the network when a PC connects. Someone guessing PINs
//! can't keep saved PCs out, and a wrong key isn't counted as a wrong PIN: keys are far too long to guess.

use std::collections::HashMap;
use std::sync::Mutex;

use lumen_link::secure::codes;
use lumen_link::{Hand, Saved};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_SAVED: usize = 20;
const MAX_NAME: usize = 48;
const MAX_TRACKED_CLIENTS: usize = 256;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPc {
    /// The PC's own lasting ID when it sent one, else a random one.
    pub id: String,
    pub name: String,
    /// SHA-256 of the key, as hex.
    pub key_hash: String,
    /// Milliseconds since the epoch.
    pub added_at: u64,
    pub last_seen_at: u64,
    /// It has agreed on new keys for a connection before: the old way, which can't, is refused from then on.
    #[serde(default)]
    pub fresh: bool,
}

impl SavedPc {
    /// What the handshake proves: the PC's key itself is not kept, so it is the key's hash, which only this phone and
    /// that PC can work out.
    pub fn link_key(&self) -> Option<[u8; 32]> {
        lumen_link::from_hex(&self.key_hash)
    }
}

pub fn random(bytes: &mut [u8]) {
    getrandom::fill(bytes).expect("the system's random numbers");
}

pub fn hash_key(key: &str) -> String {
    lumen_link::to_hex(&Sha256::digest(key.as_bytes()))
}

/// Saves a PC called `name`. Returns it with its key, which exists only here and on that PC.
///
/// `pc_id` is the PC's own lasting ID, if it sent one: saving the same PC again replaces its old entry and key
/// instead of listing it twice. Past [`MAX_SAVED`], the PCs not seen for the longest are forgotten.
pub fn add(pcs: &mut Vec<SavedPc>, name: &str, pc_id: Option<&str>, now: u64) -> (SavedPc, String) {
    let mut bytes = [0u8; 32];
    random(&mut bytes);
    let key = lumen_link::to_hex(&bytes);
    let id = match pc_id.filter(|id| is_pc_id(id)) {
        Some(id) => id.to_string(),
        None => {
            let mut bytes = [0u8; 16];
            random(&mut bytes);
            lumen_link::to_hex(&bytes)
        }
    };
    let pc = SavedPc { id: id.clone(), name: clean_name(name), key_hash: hash_key(&key), added_at: now, last_seen_at: now, fresh: true };
    pcs.retain(|saved| saved.id != id);
    pcs.insert(0, pc.clone());
    pcs.truncate(MAX_SAVED);
    (pc, key)
}

/// The saved PCs, for the handshake.
pub fn pairs(pcs: &[SavedPc]) -> Vec<Saved> {
    pcs.iter().filter_map(|pc| Some(Saved { pc: pc.id.clone(), key: pc.link_key()?, fresh: pc.fresh })).collect()
}

/// The PC with this ID, moved to the front as seen `now`.
pub fn seen(pcs: &mut Vec<SavedPc>, id: &str, now: u64) -> Option<SavedPc> {
    let index = pcs.iter().position(|pc| pc.id == id)?;
    let mut pc = pcs.remove(index);
    pc.last_seen_at = now;
    pcs.insert(0, pc.clone());
    Some(pc)
}

/// The PC with this ID agreed on new keys: see `SavedPc::fresh`.
pub fn updated(pcs: &mut [SavedPc], id: &str) {
    pcs.iter_mut().filter(|pc| pc.id == id).for_each(|pc| pc.fresh = true);
}

fn is_pc_id(text: &str) -> bool {
    (16..=64).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// A name fit to show on the phone: one line, single spaces, not too long, never empty.
pub fn clean_name(name: &str) -> String {
    let spaced: String = name.chars().map(|c| if c.is_control() || c.is_whitespace() { ' ' } else { c }).collect();
    let single = spaced.split(' ').filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    let short: String = single.chars().take(MAX_NAME).collect();
    let short = short.trim().to_string();
    if short.is_empty() {
        "A PC".to_string()
    } else {
        short
    }
}

/// After this many lockouts in a row they get no longer: 16 minutes.
const LONGEST: u32 = 4;
/// Lockouts are short again after this long without a wrong PIN.
const FORGIVEN_AFTER: u64 = 24 * 60 * 60 * 1000;

#[derive(Default)]
struct Entry {
    failures: u32,
    last_failure_at: u64,
    locked_until: Option<u64>,
    /// How often it was locked. Each time lasts twice as long as the one before.
    lockouts: u32,
}

impl Entry {
    fn record_failure(&mut self, now: u64, limit: u32, lockout: u64) {
        let quiet_for = now.saturating_sub(self.last_failure_at);
        if self.failures > 0 && quiet_for > lockout {
            self.failures = 0;
        }
        if quiet_for > FORGIVEN_AFTER {
            self.lockouts = 0;
        }
        self.failures += 1;
        self.last_failure_at = now;
        if self.failures >= limit {
            self.failures = 0;
            self.locked_until = Some(now + (lockout << self.lockouts.min(LONGEST)));
            self.lockouts += 1;
        }
    }

    fn remaining(&self, now: u64) -> u64 {
        self.locked_until.map_or(0, |until| until.saturating_sub(now))
    }

    fn matters(&self, now: u64) -> bool {
        self.remaining(now) > 0 || now.saturating_sub(self.last_failure_at) <= FORGIVEN_AFTER
    }
}

/// Rate-limits PIN attempts: a client is locked out after `per_client` wrong PINs, and everyone is locked out
/// after `global` wrong PINs in total, which stops guessing from many addresses. Failure counts reset once no wrong
/// PIN has been seen for the lockout time. Each lockout lasts twice as long as the one before, up to a limit, so trying
/// all PINs would take years.
pub struct PinGuard {
    per_client: u32,
    global_limit: u32,
    lockout: u64,
    clock: Box<dyn Fn() -> u64 + Send + Sync>,
    state: Mutex<(HashMap<String, Entry>, Entry)>,
}

impl Default for PinGuard {
    fn default() -> PinGuard {
        let start = std::time::Instant::now();
        PinGuard::new(5, 20, 60_000, Box::new(move || start.elapsed().as_millis() as u64 + 1))
    }
}

impl PinGuard {
    pub fn new(per_client: u32, global_limit: u32, lockout: u64, clock: Box<dyn Fn() -> u64 + Send + Sync>) -> PinGuard {
        PinGuard { per_client, global_limit, lockout, clock, state: Mutex::new((HashMap::new(), Entry::default())) }
    }

    /// Records whether the PIN `client` tried is right. The refusal is for the client: a right PIN is refused too while
    /// it is locked out.
    pub fn judge(&self, client: &str, right: bool) -> Result<(), Hand> {
        let now = (self.clock)();
        let mut state = self.state.lock().unwrap();
        let (clients, everyone) = &mut *state;
        let locked = |clients: &HashMap<String, Entry>, everyone: &Entry| {
            let wait = clients.get(client).map_or(0, |entry| entry.remaining(now)).max(everyone.remaining(now));
            (wait > 0).then_some(Hand::Error { code: codes::LOCKED.into(), retry_after: Some(wait) })
        };
        if let Some(refusal) = locked(clients, everyone) {
            return Err(refusal);
        }
        if right {
            clients.remove(client);
            return Ok(());
        }
        clients.entry(client.to_string()).or_default().record_failure(now, self.per_client, self.lockout);
        everyone.record_failure(now, self.global_limit, self.lockout);
        if clients.len() > MAX_TRACKED_CLIENTS {
            clients.retain(|_, entry| entry.matters(now));
        }
        Err(locked(clients, everyone).unwrap_or_else(|| Hand::refusal(codes::BAD_PIN)))
    }

    /// Forgets the wrong PINs: there is a new one, so they gave nothing away.
    pub fn reset(&self) {
        *self.state.lock().unwrap() = Default::default();
    }
}

/// Reads the Kotlin app's saved PCs: one per line, tab-separated id, key hash, added, last seen, name. Lines that
/// aren't whole are skipped.
pub fn decode_legacy(text: &str) -> Vec<SavedPc> {
    let mut pcs: Vec<SavedPc> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(5, '\t');
            let (id, key_hash, added, seen, name) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?, fields.next()?);
            let hex = key_hash.len() == 64 && key_hash.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
            if id.trim().is_empty() || !hex {
                return None;
            }
            Some(SavedPc {
                id: id.to_string(),
                name: clean_name(name),
                key_hash: key_hash.to_string(),
                added_at: added.parse().ok()?,
                last_seen_at: seen.parse().ok()?,
                fresh: false,
            })
        })
        .collect();
    pcs.sort_by(|a, b| b.last_seen_at.cmp(&a.last_seen_at));
    pcs
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    fn guard() -> (PinGuard, Arc<AtomicU64>) {
        let now = Arc::new(AtomicU64::new(1_000));
        let clock = Arc::clone(&now);
        (PinGuard::new(3, 5, 60_000, Box::new(move || clock.load(Ordering::Relaxed))), now)
    }

    /// Tries a PIN: whether it opened, or how long to wait.
    fn try_pin(guard: &PinGuard, client: &str, right: bool) -> Result<(), u64> {
        guard.judge(client, right).map_err(|refusal| match refusal {
            Hand::Error { code, retry_after } => {
                assert_eq!(code, if retry_after.is_some() { codes::LOCKED } else { codes::BAD_PIN });
                retry_after.unwrap_or(0)
            }
            other => panic!("{other:?}"),
        })
    }

    #[test]
    fn a_client_is_locked_after_repeated_failures() {
        let (guard, now) = guard();
        assert_eq!(try_pin(&guard, "a", true), Ok(()));
        assert_eq!([(); 3].map(|()| try_pin(&guard, "a", false)), [Err(0), Err(0), Err(60_000)]);
        // Even the right PIN is refused while locked, but other clients are not.
        assert_eq!(try_pin(&guard, "a", true), Err(60_000));
        assert_eq!(try_pin(&guard, "b", true), Ok(()));
        now.fetch_add(60_001, Ordering::Relaxed);
        assert_eq!(try_pin(&guard, "a", true), Ok(()));
    }

    #[test]
    fn a_global_lock_stops_guessing_from_many_addresses() {
        let (guard, _) = guard();
        for client in ["a", "b", "c", "d", "e"] {
            assert!(try_pin(&guard, client, false).is_err());
        }
        assert_eq!(try_pin(&guard, "fresh", true), Err(60_000));
        guard.reset();
        assert_eq!(try_pin(&guard, "fresh", true), Ok(()));
    }

    #[test]
    fn failures_expire_and_success_resets() {
        let (guard, now) = guard();
        let two_wrong = || assert_eq!([(); 2].map(|()| try_pin(&guard, "a", false)), [Err(0), Err(0)]);
        two_wrong();
        now.fetch_add(61_000, Ordering::Relaxed);
        two_wrong();
        assert_eq!(try_pin(&guard, "a", true), Ok(()));
        now.fetch_add(61_000, Ordering::Relaxed);
        two_wrong();
    }

    #[test]
    fn someone_who_keeps_guessing_waits_longer_each_time() {
        let (guard, now) = guard();
        let mut waits = Vec::new();
        for _ in 0..7 {
            let last = [(); 3].map(|()| try_pin(&guard, "a", false))[2];
            waits.push(last.unwrap_err() / 60_000);
            now.fetch_add(last.unwrap_err() + 1, Ordering::Relaxed);
        }
        // From the fifth wrong PIN on, the limit for everyone holds it up too.
        assert!(waits.windows(2).all(|two| two[0] <= two[1]), "{waits:?}");
        assert_eq!(waits.last(), Some(&16));
        now.fetch_add(FORGIVEN_AFTER, Ordering::Relaxed);
        assert_eq!([(); 3].map(|()| try_pin(&guard, "a", false))[2], Err(60_000), "a day later");
    }

    #[test]
    fn a_saved_pc_is_known_by_its_key_and_resaving_replaces_it() {
        let mut pcs = Vec::new();
        let (pc, key) = add(&mut pcs, "  Desk\ttop\nB  ", Some("0123456789abcdef0123"), 10);
        assert_eq!(pc.name, "Desk top B");
        assert_eq!(pairs(&pcs), [Saved { pc: pc.id.clone(), key: lumen_link::link_key(&key).unwrap(), fresh: true }]);
        add(&mut pcs, "Other", None, 15);
        assert_eq!(seen(&mut pcs, &pc.id, 20).map(|pc| pc.last_seen_at), Some(20));
        assert_eq!(pcs[0].id, pc.id, "the last one seen comes first");
        assert_eq!(seen(&mut pcs, "nobody", 30), None);
        let (_, new_key) = add(&mut pcs, "Desktop-B", Some("0123456789abcdef0123"), 40);
        assert_eq!(pcs.len(), 2);
        assert_eq!(pcs[0].link_key(), lumen_link::link_key(&new_key));
    }

    #[test]
    fn a_pc_saved_by_an_older_lumen_may_connect_the_old_way_until_it_is_updated() {
        let old = format!(r#"[{{"id":"pc-1","name":"Desk","key_hash":"{}","added_at":1,"last_seen_at":2}}]"#, "a".repeat(64));
        let mut pcs: Vec<SavedPc> = serde_json::from_str(&old).unwrap();
        assert!(!pairs(&pcs)[0].fresh);
        updated(&mut pcs, "pc-1");
        assert!(pairs(&pcs)[0].fresh);
    }

    #[test]
    fn the_oldest_pcs_are_forgotten_past_the_limit() {
        let mut pcs = Vec::new();
        for n in 0..(MAX_SAVED + 2) {
            add(&mut pcs, &format!("PC {n}"), None, n as u64);
        }
        assert_eq!(pcs.len(), MAX_SAVED);
        assert_eq!(pcs[0].name, format!("PC {}", MAX_SAVED + 1));
        assert!(clean_name(" \n ").eq("A PC"));
    }

    #[test]
    fn the_kotlin_list_is_read() {
        let text = format!("abc\t{}\t5\t9\tDesktop-B\nbroken line\nxyz\t{}\t1\t20\tOther", "a".repeat(64), "b".repeat(64));
        let pcs = decode_legacy(&text);
        assert_eq!(pcs.iter().map(|pc| pc.name.as_str()).collect::<Vec<_>>(), ["Other", "Desktop-B"]);
    }
}
