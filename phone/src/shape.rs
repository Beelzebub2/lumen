//! How the phone's audio output is opened for the sound that arrives: with how many channels, and how a sample is
//! written.

use lumen_kit::sound::{Layout, CHANNELS};

/// How a sample is written. Android takes floats for every output but those that only have 16 bits, which includes
/// some HDMI and USB outputs with surround sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Samples {
    Float,
    Int16,
}

impl Samples {
    /// From Android's AudioFormat.ENCODING_PCM_FLOAT and ENCODING_PCM_16BIT. None for any other, such as
    /// ENCODING_INVALID.
    pub fn from_encoding(encoding: i32) -> Option<Samples> {
        match encoding {
            4 => Some(Samples::Float),
            2 => Some(Samples::Int16),
            _ => None,
        }
    }
}

/// Writes `from` as 16-bit samples. What is beyond full scale is cut off.
pub fn to_int16(from: &[f32], to: &mut [i16]) {
    for (sample, out) in from.iter().zip(to) {
        // `as` keeps what is too large at the largest value.
        *out = (sample * f32::from(i16::MAX)).round() as i16;
    }
}

/// What the output is opened with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub channels: usize,
    pub samples: Samples,
}

impl Shape {
    pub const STEREO: Shape = Shape { channels: CHANNELS, samples: Samples::Float };

    /// The output for sound that arrives with this many channels. `takes` says how Android takes 6 or 8 channels on
    /// what the phone plays on now, if it can place them around the listener. An output with only 5.1 gets 7.1 with
    /// both pairs joined, and one with only 7.1 gets 5.1 with a pair silent. Otherwise Android gets stereo, mixed by
    /// the Player, because its own mixing differs from phone to phone.
    pub fn choose(arriving: usize, takes: impl Fn(usize) -> Option<Samples>) -> Shape {
        let tries = match Layout::from_channels(arriving) {
            Some(Layout::SevenOne) => [Layout::SevenOne, Layout::FiveOne],
            Some(Layout::FiveOne) => [Layout::FiveOne, Layout::SevenOne],
            _ => return Shape::STEREO,
        };
        let shape = |channels| takes(channels).map(|samples| Shape { channels, samples });
        tries.map(Layout::channels).into_iter().find_map(shape).unwrap_or(Shape::STEREO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loud_sound_is_cut_off_and_not_wrapped_around() {
        let mut whole = [9; 7];
        to_int16(&[0.0, 0.5, -0.5, 1.0, -1.0, 3.0, -3.0], &mut whole);
        assert_eq!(whole, [0, 16384, -16384, 32767, -32767, 32767, -32768]);
    }

    #[test]
    fn an_output_with_16_bits_still_gets_surround_sound() {
        let receiver = |_| Samples::from_encoding(2);
        assert_eq!(Shape::choose(6, receiver), Shape { channels: 6, samples: Samples::Int16 });
        assert_eq!(Shape::choose(8, receiver), Shape { channels: 8, samples: Samples::Int16 });
        assert_eq!(Shape::choose(2, receiver), Shape::STEREO, "stereo stays as it is");
    }

    #[test]
    fn the_nearest_layout_the_output_has_is_used() {
        let only = |has: usize| move |channels: usize| (channels == has).then_some(Samples::Float);
        assert_eq!(Shape::choose(8, only(6)).channels, 6);
        assert_eq!(Shape::choose(6, only(8)).channels, 8, "a USB output may have two or eight channels, but not six");
        assert_eq!(Shape::choose(8, |_| Samples::from_encoding(0)), Shape::STEREO);
        assert_eq!(Shape::choose(6, |_| None), Shape::STEREO);
    }
}
