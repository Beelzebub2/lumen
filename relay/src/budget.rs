//! How fast a device may send, and how much an account and the whole server may send in a month.
use crate::{calendar, db::{Account, Store}};
use std::{
    collections::HashMap,
    sync::{atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::{Relaxed, SeqCst}}, Arc, Mutex},
    time::{Duration, Instant},
};

/// Lets `rate` bytes a second through, and up to `burst` at once after a quiet spell.
pub struct Bucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    last: Instant,
}
impl Bucket {
    pub fn new(rate: u64, burst: u64, now: Instant) -> Self {
        Self { rate: rate as f64, burst: burst as f64, tokens: burst as f64, last: now }
    }
    pub fn set_rate(&mut self, rate: u64) {
        self.rate = rate as f64;
    }
    fn refill(&mut self, now: Instant) {
        let passed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + passed * self.rate).min(self.burst);
        self.last = now;
    }
    /// Whether `bytes` may go now.
    pub fn holds(&mut self, bytes: usize, now: Instant) -> bool {
        self.refill(now);
        self.tokens >= bytes as f64
    }
    /// Takes `bytes` and returns how long to wait before taking more.
    pub fn take(&mut self, bytes: usize, now: Instant) -> Duration {
        self.refill(now);
        self.tokens -= bytes as f64;
        Duration::from_secs_f64((-self.tokens / self.rate).max(0.0))
    }
}

/// What one account, or the whole server, has used this month.
pub struct Meter {
    allowance: u64,
    active: AtomicBool,
    gate: Mutex<()>,
    month: AtomicI64,
    used: AtomicU64,
    unsaved: AtomicU64,
}
impl Meter {
    fn new(allowance: u64, month: i64, used: u64) -> Self {
        Self { allowance, active: true.into(), gate: Mutex::default(), month: month.into(), used: used.into(), unsaved: 0.into() }
    }
    pub fn add(&self, bytes: u64) -> bool {
        let _gate = self.gate.lock().unwrap();
        if !self.active() { return false; }
        self.used.fetch_add(bytes, Relaxed);
        self.unsaved.fetch_add(bytes, Relaxed);
        true
    }
    /// Store and accounts locks (if any) are already held. Serialize pending
    /// traffic with rollover and deletion so a late frame cannot be lost or
    /// charged twice across an account erasure boundary.
    fn save(&self, store: &Store, account: &Account, month: i64) -> rusqlite::Result<()> {
        let of = self.month.load(Relaxed);
        if of == month {
            // Store lock excludes deletion while the write is pending. Do not
            // hold the hot-path gate across an ordinary disk write.
            let bytes = self.unsaved.swap(0, Relaxed);
            if bytes > 0 {
                if let Err(error) = store.add_used(account, of, bytes) {
                    self.unsaved.fetch_add(bytes, Relaxed);
                    return Err(error);
                }
            }
            return Ok(());
        }
        // Calendar rollover is rare. Serialize this change so traffic cannot
        // land between the old month's snapshot and the new month's baseline.
        let _gate = self.gate.lock().unwrap();
        let bytes = self.unsaved.load(Relaxed);
        if bytes > 0 {
            store.add_used(account, of, bytes)?;
            self.unsaved.store(0, Relaxed);
        }
        let baseline = if *account == SERVER { store.used(account, month)? } else { store.quota_used(account, month)? };
        self.used.store(baseline, Relaxed);
        self.month.store(month, Relaxed);
        Ok(())
    }
    pub fn active(&self) -> bool {
        self.active.load(SeqCst)
    }
    pub fn spent(&self) -> bool {
        self.used.load(Relaxed) >= self.allowance
    }
    pub fn used(&self) -> u64 {
        self.used.load(Relaxed)
    }
}

/// The whole server is stored under this account, which no person can have.
const SERVER: Account = [0; 32];

pub struct Usage {
    pub server: Arc<Meter>,
    accounts: Mutex<HashMap<Account, Arc<Meter>>>,
    allowance: u64,
}
impl Usage {
    pub fn open(store: &Store, account: u64, server: u64, now: u64) -> rusqlite::Result<Self> {
        let month = calendar::month(now);
        store.purge_quota(month)?;
        Ok(Self {
            server: Arc::new(Meter::new(server, month, store.used(&SERVER, month)?)),
            accounts: Mutex::default(),
            allowance: account,
        })
    }
    pub fn account(&self, store: &Store, account: &Account, now: u64) -> rusqlite::Result<Arc<Meter>> {
        let mut accounts = self.accounts.lock().unwrap();
        let month = calendar::month(now);
        if let Some(meter) = accounts.get(account) {
            if meter.month.load(Relaxed) != month { meter.save(store, account, month)?; }
            return Ok(meter.clone());
        }
        let meter = Arc::new(Meter::new(self.allowance, month, store.quota_used(account, month)?));
        accounts.insert(*account, meter.clone());
        Ok(meter)
    }
    /// Store lock is held by the relay. The pending-meter snapshot and its
    /// retirement share the same gate as increments. Failed storage leaves the
    /// meter live and unchanged; a committed deletion cannot lose traffic
    /// counted before the boundary or let stale references increase quota.
    pub(crate) fn delete_account(&self, store: &mut Store, owner: &Account, now: u64) -> rusqlite::Result<()> {
        let mut accounts = self.accounts.lock().unwrap();
        let old = accounts.get(owner).cloned();
        let gate = old.as_ref().map(|meter| meter.gate.lock().unwrap());
        let month = calendar::month(now);
        let pending = old.as_ref().filter(|meter| meter.month.load(Relaxed) == month)
            .map_or(0, |meter| meter.unsaved.load(Relaxed));
        store.delete_associated_data(owner, month, pending, self.allowance)?;
        if let Some(old) = &old { old.active.store(false, SeqCst); }
        accounts.remove(owner);
        drop(gate);
        Ok(())
    }

    /// Writes down what was used since the last time, starts new months, and
    /// purges expired deletion-quota markers even when there is no traffic.
    pub fn save(&self, store: &Store, now: u64) -> rusqlite::Result<()> {
        let month = calendar::month(now);
        store.purge_quota(month)?;
        self.server.save(store, &SERVER, month)?;
        let mut accounts = self.accounts.lock().unwrap();
        for (account, meter) in accounts.iter() { meter.save(store, account, month)?; }
        accounts.retain(|_, meter| Arc::strong_count(meter) > 1);
        Ok(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_bucket_allows_a_burst_then_its_rate() {
        let start = Instant::now();
        let mut bucket = Bucket::new(1000, 4000, start);
        assert_eq!(bucket.take(4000, start), Duration::ZERO);
        assert_eq!(bucket.take(500, start), Duration::from_millis(500));
        assert_eq!(bucket.take(0, start + Duration::from_millis(500)), Duration::ZERO);
        // A long pause never saves up more than one burst.
        let later = start + Duration::from_secs(3600);
        assert_eq!(bucket.take(5000, later), Duration::from_secs(1));
    }
    #[test]
    fn deletion_does_not_resurrect_usage_from_detached_meters() {
        let mut store = Store::open(":memory:").unwrap();
        let now = 1_798_761_599;
        let month = calendar::month(now);
        let owner = store.account(1);
        let other = store.account(2);
        let usage = Usage::open(&store, 1_000, 10_000, now).unwrap();
        let old = usage.account(&store, &owner, now).unwrap();
        let unrelated = usage.account(&store, &other, now).unwrap();
        old.add(50);
        unrelated.add(20);
        usage.server.add(70);
        usage.save(&store, now).unwrap();
        old.add(30);
        usage.delete_account(&mut store, &owner, now).unwrap();
        old.add(40); // in-flight connection reference after deletion
        usage.save(&store, now).unwrap();
        assert_eq!(store.used(&owner, month).unwrap(), 0);
        assert_eq!(store.used(&other, month).unwrap(), 20);
        // A new registration restores only the retained current quota, not linked data.
        let new = usage.account(&store, &owner, now).unwrap();
        assert_eq!(new.used(), 80);
        new.add(9);
        old.add(100);
        usage.save(&store, now).unwrap();
        assert_eq!(store.used(&owner, month).unwrap(), 9);
        assert_eq!(store.quota_used(&owner, month).unwrap(), 89);
        usage.delete_account(&mut store, &owner, now).unwrap();
        assert_eq!(store.used(&owner, month).unwrap(), 0);
        assert_eq!(usage.account(&store, &owner, now).unwrap().used(), 89);
        assert_eq!(store.used(&SERVER, month).unwrap(), 70);
    }

    #[test]
    fn deletion_keeps_only_the_consumed_monthly_allowance_until_reset() {
        let mut store = Store::open(":memory:").unwrap();
        let end = 1_798_761_599;
        let month = calendar::month(end);
        let owner = store.account(1);
        let other = store.account(2);
        let usage = Usage::open(&store, 100, 1_000, end).unwrap();
        let old = usage.account(&store, &owner, end).unwrap();
        old.add(150); // Only 100 is needed to prevent another full allowance.
        usage.delete_account(&mut store, &owner, end).unwrap();
        assert_eq!(store.used(&owner, month).unwrap(), 0);
        assert_eq!(store.quota_used(&owner, month).unwrap(), 100);
        let same_month = usage.account(&store, &owner, end).unwrap();
        assert!(same_month.spent());
        assert!(!usage.account(&store, &other, end).unwrap().spent());
        let new_month = usage.account(&store, &owner, end + 1).unwrap();
        assert_eq!(new_month.used(), 0);
        assert!(!new_month.spent());
        usage.save(&store, end + 1).unwrap();
        assert_eq!(store.quota_used(&owner, month).unwrap(), 0, "expired marker physically purged even without traffic");
    }

    #[test]
    fn startup_purges_expired_markers_even_without_any_account_admission() {
        let mut store = Store::open(":memory:").unwrap();
        let end = 1_798_761_599;
        let month = calendar::month(end);
        let owner = store.account(1);
        let usage = Usage::open(&store, 100, 1_000, end).unwrap();
        usage.account(&store, &owner, end).unwrap().add(40);
        usage.delete_account(&mut store, &owner, end).unwrap();
        assert_eq!(store.quota_used(&owner, month).unwrap(), 40);
        drop(usage);
        let restarted = Usage::open(&store, 100, 1_000, end + 1).unwrap();
        assert_eq!(store.quota_used(&owner, month).unwrap(), 0);
        assert_eq!(restarted.account(&store, &owner, end + 1).unwrap().used(), 0);
    }

    #[test]
    fn deletion_snapshot_serializes_with_in_flight_accounting() {
        let mut store = Store::open(":memory:").unwrap();
        let now = 1_798_761_599;
        let month = calendar::month(now);
        let owner = store.account(1);
        let usage = Usage::open(&store, 1_000_000, 10_000_000, now).unwrap();
        let old = usage.account(&store, &owner, now).unwrap();
        old.add(100);
        let ready = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| { ready.wait(); for _ in 0..10_000 { old.add(1); } });
            ready.wait();
            usage.delete_account(&mut store, &owner, now).unwrap();
        });
        let consumed = old.used();
        assert!(consumed >= 100 && consumed <= 10_100);
        assert_eq!(store.quota_used(&owner, month).unwrap(), consumed);
        assert_eq!(store.used(&owner, month).unwrap(), 0);
        assert!(!old.add(1_000));
        assert_eq!(old.used(), consumed);
        usage.save(&store, now).unwrap();
        assert_eq!(usage.account(&store, &owner, now).unwrap().used(), consumed);
    }

    #[test]
    fn allowances_survive_a_restart_and_end_with_the_month() {
        let store = Store::open(":memory:").unwrap();
        let december = 1_798_761_599;
        let someone = [7; 32];
        let usage = Usage::open(&store, 100, 1000, december).unwrap();
        let meter = usage.account(&store, &someone, december).unwrap();
        meter.add(100);
        usage.server.add(100);
        assert!(meter.spent() && !usage.server.spent());
        usage.save(&store, december).unwrap();

        let again = Usage::open(&store, 100, 1000, december).unwrap();
        assert_eq!(again.server.used(), 100);
        assert!(again.account(&store, &someone, december).unwrap().spent());

        meter.add(5);
        usage.save(&store, december + 1).unwrap();
        assert_eq!(meter.used(), 0);
        assert_eq!(store.used(&someone, calendar::month(december)).unwrap(), 105);
        assert_eq!(store.used(&someone, calendar::month(december + 1)).unwrap(), 0);
        drop(meter);
        usage.save(&store, december + 1).unwrap();
        assert!(usage.accounts.lock().unwrap().is_empty());
    }
}
