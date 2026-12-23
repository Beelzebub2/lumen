//! Which channels a piece of sound has, and how it plays on fewer speakers than that.

/// The most channels Lumen carries: 7.1.
pub const WIDEST: usize = 8;

/// One sample of every channel, in the order Windows and Android both use: front left, front right, centre, low
/// frequencies, back left, back right, side left, side right. A channel the sound does not have is zero.
pub type Frame = [f32; WIDEST];

/// Below this a sample is silence (about -100 dB).
pub const SILENCE: f32 = 1e-5;
/// Minus 3 dB: a channel shared by two speakers sounds as loud as from its own.
const SHARED: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// The low frequencies are recorded for a subwoofer; two small speakers get half of them.
const LOW: f32 = 0.5;
/// How fast the limiter lets go, for each frame: about a tenth of a second.
const RELEASE: f32 = 1.0 / 4800.0;

/// The channels a packet carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layout {
    Stereo,
    /// Front, centre, low frequencies, and one pair behind or beside the listener, carried as the back pair.
    FiveOne,
    SevenOne,
}

impl Layout {
    pub fn channels(self) -> usize {
        match self {
            Layout::Stereo => 2,
            Layout::FiveOne => 6,
            Layout::SevenOne => 8,
        }
    }

    pub fn from_channels(channels: usize) -> Option<Layout> {
        [Layout::Stereo, Layout::FiveOne, Layout::SevenOne].into_iter().find(|layout| layout.channels() == channels)
    }

    /// The smallest layout that has every channel heard in `frames`.
    pub fn needed(frames: &[Frame]) -> Layout {
        let heard = |channel: usize| frames.iter().any(|frame| frame[channel].abs() >= SILENCE);
        let (back, side) = (heard(4) || heard(5), heard(6) || heard(7));
        if back && side {
            Layout::SevenOne
        } else if back || side || heard(2) || heard(3) {
            Layout::FiveOne
        } else {
            Layout::Stereo
        }
    }
}

pub(super) fn stereo(frame: &Frame) -> [f32; 2] {
    let [left, right, centre, low, back_left, back_right, side_left, side_right] = *frame;
    let front = |side: f32, around: f32| side + (centre + around) * SHARED + low * LOW;
    [front(left, back_left + side_left), front(right, back_right + side_right)]
}

/// Plays `frame` on as many speakers as `out` has. Channels without a speaker of their own go to the ones nearest
/// to them, so nothing goes missing, least of all the voices in the centre. The sum can be louder than full scale:
/// see [`Limiter`].
pub fn place(frame: &Frame, out: &mut [f32]) {
    let [left, right, centre, low, back_left, back_right, side_left, side_right] = *frame;
    let used = match out.len() {
        0 => 0,
        1 => {
            let [l, r] = stereo(frame);
            out[0] = (l + r) * 0.5;
            1
        }
        2..=5 => {
            out[..2].copy_from_slice(&stereo(frame));
            2
        }
        6 | 7 => {
            out[..6].copy_from_slice(&[left, right, centre, low, back_left + side_left, back_right + side_right]);
            6
        }
        _ => {
            out[..WIDEST].copy_from_slice(frame);
            WIDEST
        }
    };
    out[used..].fill(0.0);
}

/// Keeps mixed sound from clipping: turned down at once where it would, and back up gently. Sound that fits is left
/// exactly as it is.
pub struct Limiter {
    gain: f32,
}

impl Limiter {
    pub fn new() -> Limiter {
        Limiter { gain: 1.0 }
    }

    pub(super) fn scale(&mut self, peak: f32) -> f32 {
        self.gain += (1.0 - self.gain) * RELEASE;
        if peak * self.gain > 1.0 {
            self.gain = 1.0 / peak;
        }
        self.gain
    }

    /// Takes one frame, all its channels together so none of them moves.
    pub fn apply(&mut self, frame: &mut [f32]) {
        let gain = self.scale(frame.iter().fold(0f32, |most, sample| most.max(sample.abs())));
        for sample in frame {
            *sample *= gain;
        }
    }
}

impl Default for Limiter {
    fn default() -> Limiter {
        Limiter::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(channel: usize) -> Frame {
        let mut frame = [0.0; WIDEST];
        frame[channel] = 0.5;
        frame
    }

    #[test]
    fn every_channel_is_heard_on_two_speakers() {
        for channel in 0..WIDEST {
            let mut out = [9.0; 2];
            place(&only(channel), &mut out);
            let [left, right] = out;
            match channel {
                0 => assert_eq!([left, right], [0.5, 0.0]),
                1 => assert_eq!([left, right], [0.0, 0.5]),
                2 | 3 => assert!(left == right && left >= 0.25, "channel {channel} belongs in the middle: {out:?}"),
                4 | 6 => assert!(left > 0.3 && right == 0.0, "channel {channel} belongs on the left: {out:?}"),
                _ => assert!(right > 0.3 && left == 0.0, "channel {channel} belongs on the right: {out:?}"),
            }
        }
    }

    #[test]
    fn stereo_is_not_touched_by_any_number_of_speakers() {
        let frame = [0.3, -0.7, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        for speakers in 2..=10 {
            let mut out = vec![9.0; speakers];
            place(&frame, &mut out);
            assert_eq!(out[..2], [0.3, -0.7]);
            assert!(out[2..].iter().all(|sample| *sample == 0.0));
        }
        let mut out = [9.0];
        place(&frame, &mut out);
        assert!((out[0] + 0.2).abs() < 1e-6);
    }

    #[test]
    fn seven_one_keeps_both_pairs_and_five_one_joins_them() {
        let frame = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.07, 0.08];
        let mut eight = [0.0; 8];
        place(&frame, &mut eight);
        assert_eq!(eight, frame);
        let mut six = [0.0; 6];
        place(&frame, &mut six);
        assert_eq!(six, [0.1, 0.2, 0.3, 0.4, 0.57, 0.68]);
    }

    #[test]
    fn the_layout_follows_what_is_heard() {
        assert_eq!(Layout::needed(&[[0.0; WIDEST]]), Layout::Stereo);
        assert_eq!(Layout::needed(&[only(0), only(1)]), Layout::Stereo);
        for channel in 2..WIDEST {
            assert_eq!(Layout::needed(&[only(0), only(channel)]), Layout::FiveOne, "channel {channel}");
        }
        assert_eq!(Layout::needed(&[only(4), only(7)]), Layout::SevenOne);
        assert_eq!(Layout::from_channels(6), Some(Layout::FiveOne));
        assert_eq!(Layout::from_channels(3), None);
    }

    #[test]
    fn the_limiter_only_touches_what_would_clip() {
        let mut limiter = Limiter::new();
        let mut frame = [1.0, -0.4];
        limiter.apply(&mut frame);
        assert_eq!(frame, [1.0, -0.4]);
        let mut loud = [2.0, -1.0];
        limiter.apply(&mut loud);
        assert_eq!(loud, [1.0, -0.5], "both channels are turned down alike");
        let mut after = [0.5, 0.5];
        for _ in 0..48_000 {
            after = [0.5, 0.5];
            limiter.apply(&mut after);
        }
        assert!((after[0] - 0.5).abs() < 0.001, "back to full level after a second: {after:?}");
    }
}
