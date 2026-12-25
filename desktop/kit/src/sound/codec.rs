//! Opus, for sound with two, six or eight channels. More than two travel as several Opus streams in one packet, in
//! the order RFC 7845 gives for surround sound (mapping family 1).

use unsafe_libopus::{
    opus_multistream_decode_float, opus_multistream_decoder_create, opus_multistream_decoder_destroy, opus_multistream_encode,
    opus_multistream_encode_float, opus_multistream_encoder_ctl, opus_multistream_encoder_destroy, opus_multistream_surround_encoder_create,
    OpusMSDecoder, OpusMSEncoder, OPUS_APPLICATION_AUDIO, OPUS_SET_BITRATE_REQUEST,
};

use super::layout::{place, Frame, Layout, Limiter};
use super::{BLOCK_FRAMES, CHANNELS, PER_MS, RATE};

/// The longest Opus packet is 120 ms.
pub(super) const LONGEST_PACKET: usize = 120 * PER_MS;
/// The most one stream takes for 20 ms, with its length in front.
const MOST_BYTES: usize = 1277;

/// How Opus packs a layout.
struct Packing {
    streams: usize,
    /// How many of the streams, the first ones, are stereo pairs.
    pairs: usize,
    /// For each of our channels, the coded channel it comes out of.
    decode: &'static [u8],
    /// For each channel the encoder takes, which of ours it is.
    encode: &'static [usize],
}

fn packing(layout: Layout) -> Packing {
    match layout {
        Layout::Stereo => Packing { streams: 1, pairs: 1, decode: &[0, 1], encode: &[0, 1] },
        Layout::FiveOne => Packing { streams: 4, pairs: 2, decode: &[0, 1, 4, 5, 2, 3], encode: &[0, 2, 1, 4, 5, 3] },
        Layout::SevenOne => {
            Packing { streams: 5, pairs: 3, decode: &[0, 1, 6, 7, 4, 5, 2, 3], encode: &[0, 2, 1, 6, 7, 4, 5, 3] }
        }
    }
}

pub(super) struct Decoder {
    state: *mut OpusMSDecoder,
    layout: Layout,
    pcm: Vec<f32>,
    pub(super) last_time_100ns: Option<i64>,
}

// The decoder is only used behind the mutex in `Player`.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new(layout: Layout) -> Decoder {
        let Packing { streams, pairs, decode, .. } = packing(layout);
        let mut error = 0;
        // SAFETY: `decode` has one entry for each channel.
        let state = unsafe {
            opus_multistream_decoder_create(RATE as i32, layout.channels() as i32, streams as i32, pairs as i32, decode.as_ptr(), &mut error)
        };
        if error != 0 || state.is_null() {
            log::warn!("Opus decoder could not start ({error})");
        }
        Decoder { state, layout, pcm: vec![0.0; LONGEST_PACKET * layout.channels()], last_time_100ns: None }
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// The frames in `packet`, or None when it can't be read.
    pub fn decode(&mut self, packet: &[u8]) -> Option<impl Iterator<Item = Frame> + '_> {
        if packet.is_empty() {
            return None;
        }
        self.decode_frames(packet, LONGEST_PACKET)
    }

    /// A zero-length input requests Opus loss concealment for exactly one missing packet.
    pub fn conceal(&mut self) -> Option<impl Iterator<Item = Frame> + '_> {
        self.decode_frames(&[], BLOCK_FRAMES)
    }

    fn decode_frames(&mut self, packet: &[u8], limit: usize) -> Option<impl Iterator<Item = Frame> + '_> {
        if self.state.is_null() {
            return None;
        }
        // SAFETY: both limits fit in pcm. A zero length enters the decoder's loss path.
        let count = unsafe {
            opus_multistream_decode_float(self.state, packet.as_ptr(), packet.len() as i32, self.pcm.as_mut_ptr(), limit as i32, 0)
        };
        let channels = self.layout.channels();
        // The one pair around the listener that 5.1 has belongs beside them, where 7.1 speakers have their side pair.
        let beside = self.layout == Layout::FiveOne;
        let count = usize::try_from(count).ok().filter(|count| *count > 0)?;
        Some(self.pcm[..count * channels].chunks_exact(channels).map(move |samples| {
            let mut frame = Frame::default();
            frame[..samples.len()].copy_from_slice(samples);
            if beside {
                frame.swap(4, 6);
                frame.swap(5, 7);
            }
            frame
        }))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if !self.state.is_null() {
            unsafe { opus_multistream_decoder_destroy(self.state) };
        }
    }
}

/// Turns blocks of [`BLOCK_FRAMES`] into Opus packets.
pub struct Encoder {
    state: *mut OpusMSEncoder,
    layout: Layout,
    limiter: Limiter,
    input: Vec<f32>,
}

// The encoder is only ever used through `&mut self`.
unsafe impl Send for Encoder {}

impl Encoder {
    /// An encoder that averages `bitrate` bits per second for all channels together.
    pub fn new(layout: Layout, bitrate: i32) -> Option<Encoder> {
        let (mut streams, mut pairs, mut mapping, mut error) = (0, 0, [0u8; 8], 0);
        // SAFETY: `mapping` has room for the widest layout.
        let state = unsafe {
            opus_multistream_surround_encoder_create(
                RATE as i32,
                layout.channels() as i32,
                1,
                &mut streams,
                &mut pairs,
                mapping.as_mut_ptr(),
                OPUS_APPLICATION_AUDIO,
                &mut error,
            )
        };
        if state.is_null() || error != 0 {
            log::warn!("No Opus encoder: {error}");
            return None;
        }
        unsafe { opus_multistream_encoder_ctl!(state, OPUS_SET_BITRATE_REQUEST, bitrate) };
        Some(Encoder { state, layout, limiter: Limiter::new(), input: Vec::with_capacity(BLOCK_FRAMES * layout.channels()) })
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Encodes one block of 16-bit stereo samples; for a stereo encoder.
    pub fn encode(&mut self, pcm: &[i16]) -> Option<Vec<u8>> {
        if self.layout != Layout::Stereo || pcm.len() != BLOCK_FRAMES * CHANNELS {
            return None;
        }
        // SAFETY: `pcm` holds one block of stereo, which is what this encoder takes.
        self.packet(|state, out, room| unsafe { opus_multistream_encode(state, pcm.as_ptr(), BLOCK_FRAMES as i32, out, room) })
    }

    /// Encodes one block, mixed down to this encoder's layout if it has more channels.
    pub fn encode_frames(&mut self, frames: &[Frame]) -> Option<Vec<u8>> {
        if frames.len() != BLOCK_FRAMES {
            return None;
        }
        let order = packing(self.layout).encode;
        let mut input = std::mem::take(&mut self.input);
        input.clear();
        for frame in frames {
            let mut placed = Frame::default();
            let placed = &mut placed[..order.len()];
            place(frame, placed);
            self.limiter.apply(placed);
            input.extend(order.iter().map(|channel| placed[*channel]));
        }
        // SAFETY: `input` holds one block with this encoder's channels.
        let packet = self.packet(|state, out, room| unsafe { opus_multistream_encode_float(state, input.as_ptr(), BLOCK_FRAMES as i32, out, room) });
        self.input = input;
        packet
    }

    fn packet(&mut self, encode: impl FnOnce(*mut OpusMSEncoder, *mut u8, i32) -> i32) -> Option<Vec<u8>> {
        let mut out = vec![0u8; packing(self.layout).streams * MOST_BYTES];
        let size = encode(self.state, out.as_mut_ptr(), out.len() as i32);
        out.truncate(usize::try_from(size).ok().filter(|size| *size > 0)?);
        Some(out)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { opus_multistream_encoder_destroy(self.state) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How loud a tone of `hertz` is in `samples`.
    fn level(samples: impl Iterator<Item = f32>, hertz: f32) -> f32 {
        let (mut re, mut im, mut count) = (0f64, 0f64, 0f64);
        for (at, sample) in samples.enumerate() {
            let angle = std::f64::consts::TAU * f64::from(hertz) * at as f64 / f64::from(RATE);
            re += f64::from(sample) * angle.cos();
            im += f64::from(sample) * angle.sin();
            count += 1.0;
        }
        (2.0 * (re * re + im * im).sqrt() / count) as f32
    }

    /// Every channel plays its own tone; each must come out of the same channel, and only there. The pair that 5.1
    /// carries as its back pair comes out beside the listener.
    #[test]
    fn every_channel_comes_out_where_it_went_in() {
        // The low-frequency channel carries nothing above 120 Hz or so.
        const TONES: [f32; 8] = [400.0, 600.0, 900.0, 50.0, 1300.0, 1700.0, 2300.0, 2900.0];
        for (layout, bitrate) in [(Layout::Stereo, 256_000), (Layout::FiveOne, 512_000), (Layout::SevenOne, 640_000)] {
            let mut encoder = Encoder::new(layout, bitrate).unwrap();
            let mut decoder = Decoder::new(layout);
            let mut heard: Vec<Frame> = Vec::new();
            for block in 0..60 {
                let frames: Vec<Frame> = (0..BLOCK_FRAMES)
                    .map(|at| {
                        let time = (block * BLOCK_FRAMES + at) as f32 / RATE as f32;
                        std::array::from_fn(|channel| {
                            if channel < layout.channels() { (time * TONES[channel] * std::f32::consts::TAU).sin() * 0.1 } else { 0.0 }
                        })
                    })
                    .collect();
                let packet = encoder.encode_frames(&frames).unwrap();
                heard.extend(decoder.decode(&packet).unwrap());
            }
            let heard = &heard[heard.len() - 48_000..];
            for channel in 0..8 {
                for (from, tone) in TONES.iter().enumerate() {
                    let found = level(heard.iter().map(|frame| frame[channel]), *tone);
                    let place = if layout == Layout::FiveOne && from >= 4 { from + 2 } else { from };
                    let wanted = if channel == place && from < layout.channels() { 0.1 } else { 0.0 };
                    assert!((found - wanted).abs() < 0.01, "{layout:?}: channel {channel} has {found} of channel {from}");
                }
            }
        }
    }

    #[test]
    fn a_stereo_encoder_mixes_surround_down() {
        let mut encoder = Encoder::new(Layout::Stereo, 256_000).unwrap();
        let mut decoder = Decoder::new(Layout::Stereo);
        let mut centre = Frame::default();
        let mut heard: Vec<Frame> = Vec::new();
        for block in 0..20 {
            let frames: Vec<Frame> = (0..BLOCK_FRAMES)
                .map(|at| {
                    centre[2] = ((block * BLOCK_FRAMES + at) as f32 / 48.0 * std::f32::consts::TAU).sin() * 0.2;
                    centre
                })
                .collect();
            heard.extend(decoder.decode(&encoder.encode_frames(&frames).unwrap()).unwrap());
        }
        let heard = &heard[heard.len() - 9600..];
        for channel in 0..2 {
            let found = level(heard.iter().map(|frame| frame[channel]), 1000.0);
            assert!((found - 0.1414).abs() < 0.01, "voices reach speaker {channel}: {found}");
        }
    }

    #[test]
    fn half_a_block_is_refused() {
        let mut encoder = Encoder::new(Layout::FiveOne, 512_000).unwrap();
        assert!(encoder.encode_frames(&[Frame::default(); 10]).is_none());
        assert!(encoder.encode(&[0; BLOCK_FRAMES * CHANNELS]).is_none(), "16-bit blocks are stereo");
        assert!(Encoder::new(Layout::Stereo, 128_000).unwrap().encode(&[0; 10]).is_none());
        assert!(Decoder::new(Layout::SevenOne).decode(&[]).is_none());
    }
}
