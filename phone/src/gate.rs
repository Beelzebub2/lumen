//! Who may watch: a saved PC by its key, anyone else by the PIN, with guessing slowed down.
//!
//! Saving a PC gives it a random 256-bit key. The phone keeps only the key's SHA-256 hash, so the stored list
//! alone can't be used to connect. A saved PC's key is checked before the PIN lockout, so someone guessing PINs
//! on the network can't keep saved PCs out, and a wrong key isn't counted as a wrong PIN: keys are far too long
//! to guess.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_SAVED: usize = 20;
const MAX_NAME: usize = 48;
const MAX_TRACKED_CLIENTS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPc {
    /// The PC's own lasting ID when it sent one, else a random one.
    pub id: String,
    pub name: String,
    /// SHA-256 of the key, as hex.
    pub key_hash: String,
    /// Milliseconds since the epoch.
    pub added_at: u64,
    pub last_seen_at: u64,
}

impl SavedPc {
    /// The key the link handshake proves: the PC's key itself is not kept, so the link uses its hash, which only
    /// this phone and that PC can work out.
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
    let pc = SavedPc { id: id.clone(), name: clean_name(name), key_hash: hash_key(&key), added_at: now, last_seen_at: now };
    pcs.retain(|saved| saved.id != id);
    pcs.insert(0, pc.clone());
    pcs.truncate(MAX_SAVED);
    (pc, key)
}

/// The PC holding `key`, moved to the front as seen `now`.
pub fn find(pcs: &mut Vec<SavedPc>, key: &str, now: u64) -> Option<SavedPc> {
    if key.len() != 64 || !key.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let hash = hash_key(key);
    let index = pcs.iter().position(|pc| same(pc.key_hash.as_bytes(), hash.as_bytes()))?;
    let mut pc = pcs.remove(index);
    pc.last_seen_at = now;
    pcs.insert(0, pc.clone());
    Some(pc)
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

/// Compares without stopping at the first difference, so timing says nothing about how much matched.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Default)]
struct Entry {
    failures: u32,
    last_failure_at: u64,
    locked_until: Option<u64>,
}

impl Entry {
    fn record_failure(&mut self, now: u64, limit: u32, lockout: u64) {
        if self.failures > 0 && now.saturating_sub(self.last_failure_at) > lockout {
            self.failures = 0;
        }
        self.failures += 1;
        self.last_failure_at = now;
        if self.failures >= limit {
            self.failures = 0;
            self.locked_until = Some(now + lockout);
        }
    }

    fn remaining(&self, now: u64) -> u64 {
        self.locked_until.map_or(0, |until| until.saturating_sub(now))
    }
}

/// Rate-limits PIN attempts: a client is locked out after `per_client` wrong PINs, and everyone is locked out
/// after `global` wrong PINs in total, which stops guessing from many addresses. Failure counts reset once no wrong
/// PIN has been seen for the lockout time.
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

    /// Milliseconds until `client` may try again, or 0 when it may try now.
    pub fn lockout_remaining(&self, client: &str) -> u64 {
        let now = (self.clock)();
        let state = self.state.lock().unwrap();
        state.0.get(client).map_or(0, |entry| entry.remaining(now)).max(state.1.remaining(now))
    }

    /// Checks `attempt` against `expected` and records the outcome. True when the PIN is right.
    pub fn verify(&self, client: &str, attempt: &str, expected: &str) -> bool {
        if self.lockout_remaining(client) > 0 {
            return false;
        }
        let now = (self.clock)();
        let mut state = self.state.lock().unwrap();
        if same(attempt.as_bytes(), expected.as_bytes()) {
            state.0.remove(client);
            return true;
        }
        let (per_client, global_limit, lockout) = (self.per_client, self.global_limit, self.lockout);
        state.0.entry(client.to_string()).or_default().record_failure(now, per_client, lockout);
        state.1.record_failure(now, global_limit, lockout);
        if state.0.len() > MAX_TRACKED_CLIENTS {
            state.0.retain(|_, entry| entry.remaining(now) > 0 || now.saturating_sub(entry.last_failure_at) <= lockout);
        }
        false
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Let in. `saved` is set when a saved PC used its key; `save` when the PC asked to be saved.
    Admitted { saved: Option<SavedPc>, save: bool },
    Refused { code: &'static str, retry_after_ms: u64 },
}

pub const UNKNOWN_KEY: &str = "unknown_key";
pub const LOCKED: &str = "locked";
pub const BAD_PIN: &str = "bad_pin";

/// Decides who may watch. `find` looks a key up among the saved PCs (and marks it seen).
pub fn admit(
    guard: &PinGuard,
    expected_pin: &str,
    client: &str,
    pin: &str,
    key: &str,
    remember: bool,
    find: impl FnOnce(&str) -> Option<SavedPc>,
) -> Outcome {
    if !key.is_empty() {
        return match find(key) {
            Some(pc) => Outcome::Admitted { saved: Some(pc), save: false },
            None => Outcome::Refused { code: UNKNOWN_KEY, retry_after_ms: 0 },
        };
    }
    let wait = guard.lockout_remaining(client);
    if wait > 0 {
        return Outcome::Refused { code: LOCKED, retry_after_ms: wait };
    }
    if !guard.verify(client, pin, expected_pin) {
        let locked_for = guard.lockout_remaining(client);
        return if locked_for > 0 {
            Outcome::Refused { code: LOCKED, retry_after_ms: locked_for }
        } else {
            Outcome::Refused { code: BAD_PIN, retry_after_ms: 0 }
        };
    }
    Outcome::Admitted { saved: None, save: remember }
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

    #[test]
    fn the_right_pin_is_accepted() {
        assert!(guard().0.verify("a", "123456", "123456"));
    }

    #[test]
    fn a_client_is_locked_after_repeated_failures() {
        let (guard, now) = guard();
        for _ in 0..3 {
            assert!(!guard.verify("a", "000000", "123456"));
        }
        assert_eq!(guard.lockout_remaining("a"), 60_000);
        // Even the right PIN is refused while locked, but other clients are not.
        assert!(!guard.verify("a", "123456", "123456"));
        assert!(guard.verify("b", "123456", "123456"));
        now.fetch_add(60_001, Ordering::Relaxed);
        assert_eq!(guard.lockout_remaining("a"), 0);
        assert!(guard.verify("a", "123456", "123456"));
    }

    #[test]
    fn a_global_lock_stops_guessing_from_many_addresses() {
        let (guard, _) = guard();
        for client in ["a", "b", "c", "d", "e"] {
            assert!(!guard.verify(client, "1", "123456"));
        }
        assert!(guard.lockout_remaining("fresh") > 0);
    }

    #[test]
    fn failures_expire_and_success_resets() {
        let (guard, now) = guard();
        for _ in 0..2 {
            guard.verify("a", "000000", "123456");
        }
        now.fetch_add(61_000, Ordering::Relaxed);
        for _ in 0..2 {
            guard.verify("a", "000000", "123456");
        }
        assert_eq!(guard.lockout_remaining("a"), 0);
        assert!(guard.verify("a", "123456", "123456"));
        for _ in 0..2 {
            guard.verify("a", "000000", "123456");
        }
        assert_eq!(guard.lockout_remaining("a"), 0);
    }

    #[test]
    fn a_saved_pc_is_found_by_its_key_and_resaving_replaces_it() {
        let mut pcs = Vec::new();
        let (pc, key) = add(&mut pcs, "  Desk\ttop\nB  ", Some("0123456789abcdef0123"), 10);
        assert_eq!(pc.name, "Desk top B");
        assert_eq!(pc.key_hash, hash_key(&key));
        assert_eq!(find(&mut pcs, &key, 20).map(|pc| pc.last_seen_at), Some(20));
        assert_eq!(find(&mut pcs, &"0".repeat(64), 30), None);
        assert_eq!(find(&mut pcs, "not hex", 30), None);
        let (_, new_key) = add(&mut pcs, "Desktop-B", Some("0123456789abcdef0123"), 40);
        assert_eq!(pcs.len(), 1);
        assert_eq!(find(&mut pcs, &key, 50), None);
        assert!(find(&mut pcs, &new_key, 50).is_some());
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
    fn admission_follows_key_then_pin() {
        let (guard, _) = guard();
        let mut pcs = Vec::new();
        let (_, key) = add(&mut pcs, "PC", None, 1);
        let outcome = admit(&guard, "123456", "x", "", &key, false, |key| find(&mut pcs, key, 2));
        assert!(matches!(outcome, Outcome::Admitted { saved: Some(_), save: false }));
        let outcome = admit(&guard, "123456", "x", "", &"a".repeat(64), false, |_| None);
        assert_eq!(outcome, Outcome::Refused { code: UNKNOWN_KEY, retry_after_ms: 0 });
        let outcome = admit(&guard, "123456", "x", "111111", "", false, |_| None);
        assert_eq!(outcome, Outcome::Refused { code: BAD_PIN, retry_after_ms: 0 });
        let outcome = admit(&guard, "123456", "x", "123456", "", true, |_| None);
        assert_eq!(outcome, Outcome::Admitted { saved: None, save: true });
    }

    #[test]
    fn the_kotlin_list_is_read() {
        let text = format!("abc\t{}\t5\t9\tDesktop-B\nbroken line\nxyz\t{}\t1\t20\tOther", "a".repeat(64), "b".repeat(64));
        let pcs = decode_legacy(&text);
        assert_eq!(pcs.iter().map(|pc| pc.name.as_str()).collect::<Vec<_>>(), ["Other", "Desktop-B"]);
    }
}
