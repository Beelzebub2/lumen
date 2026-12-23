//! How fast a device may send, and how much an account and the whole server may send in a month.
use crate::{calendar, db::{Account, Store}};
use std::{
    collections::HashMap,
    sync::{atomic::{AtomicI64, AtomicU64, Ordering::Relaxed}, Arc, Mutex},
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
    month: AtomicI64,
    used: AtomicU64,
    unsaved: AtomicU64,
}
impl Meter {
    fn new(allowance: u64, month: i64, used: u64) -> Self {
        Self { allowance, month: month.into(), used: used.into(), unsaved: 0.into() }
    }
    pub fn add(&self, bytes: u64) {
        self.used.fetch_add(bytes, Relaxed);
        self.unsaved.fetch_add(bytes, Relaxed);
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
        Ok(Self {
            server: Arc::new(Meter::new(server, month, store.used(&SERVER, month)?)),
            accounts: Mutex::default(),
            allowance: account,
        })
    }
    pub fn account(&self, store: &Store, account: &Account, now: u64) -> rusqlite::Result<Arc<Meter>> {
        let mut accounts = self.accounts.lock().unwrap();
        if let Some(meter) = accounts.get(account) {
            return Ok(meter.clone());
        }
        let month = calendar::month(now);
        let meter = Arc::new(Meter::new(self.allowance, month, store.used(account, month)?));
        accounts.insert(*account, meter.clone());
        Ok(meter)
    }
    /// Writes down what was used since the last time, starts new months, and forgets accounts that left.
    pub fn save(&self, store: &Store, now: u64) -> rusqlite::Result<()> {
        let month = calendar::month(now);
        let save = |account: &Account, meter: &Meter| {
            let bytes = meter.unsaved.swap(0, Relaxed);
            let of = meter.month.load(Relaxed);
            if bytes > 0 {
                if let Err(error) = store.add_used(account, of, bytes) {
                    meter.unsaved.fetch_add(bytes, Relaxed);
                    return Err(error);
                }
            }
            if of != month {
                meter.month.store(month, Relaxed);
                meter.used.store(0, Relaxed);
            }
            Ok(())
        };
        save(&SERVER, &self.server)?;
        let mut accounts = self.accounts.lock().unwrap();
        for (account, meter) in accounts.iter() {
            save(account, meter)?;
        }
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
