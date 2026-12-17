//! How fast to encode for one viewer, from what its receiver reports say about loss.
//!
//! str0m's own estimator paces at 1.1 times its estimate, and its estimate sinks while a still screen sends
//! almost nothing, so a key frame after a quiet spell took a quarter of a second to leave the phone. On the
//! local network a viewer's link is rarely the limit; loss is the signal that it is. So: climb while
//! reports are clean, back off when packets go missing.

#[derive(Clone, Copy, Debug)]
pub struct Rates {
    pub min: u32,
    pub start: u32,
    pub max: u32,
}

pub struct RateControl {
    rates: Rates,
    rate: f64,
    nacks: u64,
    packets: u64,
}

/// Fewer packets than this since the last report say too little about the link to back off for.
const FEW_PACKETS: u64 = 30;

impl RateControl {
    pub fn new(rates: Rates) -> RateControl {
        RateControl { rates, rate: rates.start as f64, nacks: 0, packets: 0 }
    }

    pub fn rate(&self) -> u32 {
        self.rate as u32
    }

    /// Takes a report: the fraction lost the viewer last reported, and the retransmission requests and
    /// packets counted so far. Returns the new rate in bits per second.
    pub fn report(&mut self, loss: Option<f32>, nacks: u64, packets: u64) -> u32 {
        let sent = packets.saturating_sub(self.packets);
        let asked = nacks.saturating_sub(self.nacks);
        (self.nacks, self.packets) = (nacks, packets);
        let loss = (loss.unwrap_or(0.0) as f64).max(asked as f64 / sent.max(1) as f64);
        let factor = if sent < FEW_PACKETS {
            1.05
        } else if loss > 0.10 {
            0.7
        } else if loss > 0.02 {
            0.9
        } else {
            1.08
        };
        self.rate = (self.rate * factor).clamp(self.rates.min as f64, self.rates.max as f64);
        self.rate()
    }
}

/// Spreads packets out so a big picture doesn't leave as one burst, which Wi-Fi and the PC's socket drop
/// pieces of: sends at a multiple of the stream's rate, a few packets at a time.
pub struct Pacer<T> {
    queue: std::collections::VecDeque<(usize, T)>,
    tokens: f64,
    last: std::time::Instant,
}

/// The pacer sends this many times faster than the stream's rate, as WebRTC's own pacer does.
const PACING_FACTOR: f64 = 2.5;
const LEAST_PACING_BPS: f64 = 10_000_000.0;
const BURST_BYTES: f64 = 16_000.0;

impl<T> Pacer<T> {
    pub fn new(now: std::time::Instant) -> Pacer<T> {
        Pacer { queue: std::collections::VecDeque::new(), tokens: BURST_BYTES, last: now }
    }

    pub fn push(&mut self, size: usize, item: T) {
        self.queue.push_back((size, item));
    }

    /// The packets that may leave now, given the stream's rate in bits per second.
    pub fn due(&mut self, now: std::time::Instant, rate_bps: u32) -> Vec<T> {
        let bytes_per_second = (rate_bps as f64 * PACING_FACTOR).max(LEAST_PACING_BPS) / 8.0;
        self.tokens = (self.tokens + now.saturating_duration_since(self.last).as_secs_f64() * bytes_per_second).min(BURST_BYTES);
        self.last = now;
        let mut due = Vec::new();
        while let Some(&(size, _)) = self.queue.front() {
            if (size as f64) > self.tokens && self.tokens < BURST_BYTES {
                break;
            }
            self.tokens -= size as f64;
            due.push(self.queue.pop_front().unwrap().1);
        }
        due
    }

    /// When the next packet may leave, if one waits.
    pub fn next(&self, rate_bps: u32) -> Option<std::time::Instant> {
        let &(size, _) = self.queue.front()?;
        let bytes_per_second = (rate_bps as f64 * PACING_FACTOR).max(LEAST_PACING_BPS) / 8.0;
        let missing = (size as f64 - self.tokens).max(0.0);
        Some(self.last + std::time::Duration::from_secs_f64(missing / bytes_per_second))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATES: Rates = Rates { min: 4_000_000, start: 20_000_000, max: 40_000_000 };

    #[test]
    fn climbs_to_the_most_while_nothing_is_lost() {
        let mut control = RateControl::new(RATES);
        let mut packets = 0;
        for _ in 0..30 {
            packets += 2000;
            control.report(Some(0.0), 0, packets);
        }
        assert_eq!(control.rate(), RATES.max);
    }

    #[test]
    fn backs_off_on_loss_and_never_below_the_least() {
        let mut control = RateControl::new(RATES);
        let (mut packets, mut nacks) = (0, 0);
        for _ in 0..20 {
            packets += 2000;
            nacks += 400;
            control.report(Some(0.2), nacks, packets);
        }
        assert_eq!(control.rate(), RATES.min);
    }

    #[test]
    fn the_pacer_lets_a_burst_out_then_spreads_the_rest() {
        let start = std::time::Instant::now();
        let mut pacer = Pacer::new(start);
        for packet in 0..100 {
            pacer.push(1200, packet);
        }
        let first = pacer.due(start, 8_000_000);
        assert_eq!(first.len(), 13);
        // 20 Mbps of pacing is 2.5 MB/s: 1 ms lets two more 1200-byte packets out.
        let later = pacer.due(start + std::time::Duration::from_millis(1), 8_000_000);
        assert_eq!(later, vec![13, 14]);
        let next = pacer.next(8_000_000).unwrap();
        assert!(next > start + std::time::Duration::from_millis(1));
    }

    #[test]
    fn a_quiet_screen_is_no_reason_to_back_off() {
        let mut control = RateControl::new(RATES);
        let rate = control.report(Some(0.5), 3, 5);
        assert!(rate > RATES.start);
    }
}
