//! What the phone sends while it shares its screen: frames and bits a second, now and over the last minute.

use std::collections::{BTreeMap, VecDeque};

/// Seconds the graph shows.
pub const HISTORY: usize = 60;

/// What went to one viewer during the last second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sent {
    pub fps: f32,
    pub bps: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meter {
    viewers: BTreeMap<u64, Sent>,
    /// Frames a second, oldest first.
    pub history: VecDeque<f32>,
}

impl Meter {
    /// A viewer's last second.
    pub fn record(&mut self, viewer: u64, sent: Sent) {
        self.viewers.insert(viewer, sent);
        // One entry a second, however many watch: the first viewer sets the pace.
        if self.viewers.keys().next() == Some(&viewer) {
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(self.now().map_or(0.0, |sent| sent.fps));
        }
    }

    pub fn forget(&mut self, viewer: u64) {
        self.viewers.remove(&viewer);
        if self.viewers.is_empty() {
            self.history.clear();
        }
    }

    /// The frame rate of the viewer that has it worst, and the bits of all of them. None while nobody watches.
    pub fn now(&self) -> Option<Sent> {
        let fps = self.viewers.values().map(|sent| sent.fps).reduce(f32::min)?;
        Some(Sent { fps, bps: self.viewers.values().map(|sent| sent.bps).sum() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_viewers_into_one_reading() {
        let mut meter = Meter::default();
        assert_eq!(meter.now(), None);
        meter.record(1, Sent { fps: 60.0, bps: 8_000_000 });
        meter.record(2, Sent { fps: 45.0, bps: 5_000_000 });
        assert_eq!(meter.now(), Some(Sent { fps: 45.0, bps: 13_000_000 }));
        // Two viewers, still one entry a second.
        assert_eq!(meter.history, [60.0]);
        meter.record(1, Sent { fps: 60.0, bps: 8_000_000 });
        assert_eq!(meter.history, [60.0, 45.0]);
        meter.forget(1);
        meter.forget(2);
        assert_eq!(meter, Meter::default());
    }

    #[test]
    fn keeps_a_minute() {
        let mut meter = Meter::default();
        for second in 0..HISTORY + 5 {
            meter.record(1, Sent { fps: second as f32, bps: 0 });
        }
        assert_eq!((meter.history.len(), meter.history[0]), (HISTORY, 5.0));
    }
}
