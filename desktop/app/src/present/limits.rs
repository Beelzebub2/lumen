//! How this PC's picture is sent, whatever encodes it.

/// How large, smooth and sharp it is at most.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    /// The largest picture sent.
    pub most: (u32, u32),
    pub fps: u32,
    /// In bits per second, until the presenter hears of another.
    pub bitrate: u32,
}

/// On this network: what the browser viewer captured, and asked of its own encoder.
pub const HOME: Quality = Quality { most: (2560, 1440), fps: 60, bitrate: 14_000_000 };
/// Over the internet, where RateControl scales down if bandwidth is tight and up to 12 Mbps direct / 3.4 Mbps relayed.
pub const AWAY: Quality = Quality { most: (1920, 1080), fps: 60, bitrate: 3_500_000 };

impl Quality {
    /// The size pictures are encoded at: the captured size made to fit, with even sides.
    pub fn encode_size(&self, width: u32, height: u32) -> (u32, u32) {
        let scale = (self.most.0 as f64 / width.max(1) as f64).min(self.most.1 as f64 / height.max(1) as f64).min(1.0);
        let even = |value: f64| ((value.round() as u32) & !1).max(2);
        (even(width as f64 * scale), even(height as f64 * scale))
    }

    /// How long to wait after a picture before the next one is taken.
    pub fn every(&self) -> std::time::Duration {
        std::time::Duration::from_micros(1_000_000 / u64::from(self.fps)) - std::time::Duration::from_millis(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_screens_shrink_to_fit_with_even_sides() {
        assert_eq!(HOME.encode_size(1920, 1080), (1920, 1080));
        assert_eq!(HOME.encode_size(3840, 2160), (2560, 1440));
        assert_eq!(HOME.encode_size(3440, 1440), (2560, 1072));
        assert_eq!(HOME.encode_size(1001, 777), (1000, 776));
        assert_eq!(AWAY.encode_size(1920, 1080), (1920, 1080));
        assert_eq!(AWAY.encode_size(3840, 2160), (1920, 1080));
    }
}
