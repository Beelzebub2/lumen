//! Plays the phone's sound: Opus packets are decoded as they arrive and queued for the speakers.
//!
//! The queue holds a little sound so uneven Wi-Fi does not crackle, and drops what piles up beyond that, so
//! the sound stays with the picture.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
/// Samples per channel in one millisecond.
const PER_MS: usize = RATE as usize / 1000;
/// Sound kept back before playing starts, and again after the queue ran dry.
const START_MS: usize = 40;
/// Above this the queue is played a little faster (one sample in 64 skipped, too little to hear) until it is
/// back down, so a phone whose clock runs ahead never builds up delay.
const CATCH_UP_MS: usize = 90;
/// More than this queued means a burst arrived after a stall: the oldest is dropped at once.
const MOST_MS: usize = 250;
/// Where dropping stops.
const TRIM_TO_MS: usize = 60;
/// While catching up, one frame in this many is skipped.
const SKIP_EVERY: usize = 64;
/// The longest Opus packet is 120 ms.
const LONGEST_PACKET: usize = 120 * PER_MS;

/// What the network side and the speaker side share.
pub struct Sound {
    decoder: Mutex<Decoder>,
    queue: Mutex<Queue>,
    /// The volume as `f32` bits, already zero when muted.
    gain: AtomicU32,
    /// Set when the output device went away; the window opens the new default device.
    broken: AtomicBool,
}

struct Queue {
    samples: VecDeque<f32>,
    /// Waiting for [`START_MS`] of sound before playing.
    priming: bool,
    /// Frames played since the last skipped one.
    since_skip: usize,
}

impl Sound {
    pub fn new() -> Arc<Sound> {
        Arc::new(Sound {
            decoder: Mutex::new(Decoder::new()),
            queue: Mutex::new(Queue { samples: VecDeque::with_capacity(MOST_MS * PER_MS * CHANNELS * 2), priming: true, since_skip: 0 }),
            gain: AtomicU32::new(1.0f32.to_bits()),
            broken: AtomicBool::new(false),
        })
    }

    /// Decodes one Opus packet from the phone and queues its sound.
    pub fn push(&self, packet: &[u8]) {
        let mut pcm = [0f32; LONGEST_PACKET * CHANNELS];
        let Some(count) = self.decoder.lock().unwrap().decode(packet, &mut pcm) else { return };
        let mut queue = self.queue.lock().unwrap();
        queue.samples.extend(&pcm[..count * CHANNELS]);
        let most = MOST_MS * PER_MS * CHANNELS;
        if queue.samples.len() > most {
            let extra = queue.samples.len() - TRIM_TO_MS * PER_MS * CHANNELS;
            queue.samples.drain(..extra);
        }
    }

    /// Sets the playing volume, 0 to 1.
    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Empties the queue, for a new connection.
    pub fn clear(&self) {
        let mut queue = self.queue.lock().unwrap();
        queue.samples.clear();
        queue.priming = true;
        *self.decoder.lock().unwrap() = Decoder::new();
    }

    /// How much sound waits to be played, in milliseconds.
    pub fn queued_ms(&self) -> usize {
        self.queue.lock().unwrap().samples.len() / CHANNELS / PER_MS
    }

    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    /// Fills the speakers' buffer: `out` holds `channels` interleaved channels.
    fn fill(&self, out: &mut [f32], channels: usize, ramp: &mut f32) {
        let target = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let frames = out.len() / channels.max(1);
        let mut queue = self.queue.lock().unwrap();
        if queue.priming && queue.samples.len() >= START_MS * PER_MS * CHANNELS {
            queue.priming = false;
        }
        for frame in 0..frames {
            // The volume glides over a few milliseconds so changing it never clicks.
            *ramp += (target - *ramp) * 0.002;
            let (left, right) = if queue.priming || queue.samples.len() < CHANNELS {
                (0.0, 0.0)
            } else {
                queue.since_skip += 1;
                if queue.since_skip >= SKIP_EVERY && queue.samples.len() > CATCH_UP_MS * PER_MS * CHANNELS {
                    queue.since_skip = 0;
                    queue.samples.drain(..CHANNELS);
                }
                (queue.samples.pop_front().unwrap_or(0.0), queue.samples.pop_front().unwrap_or(0.0))
            };
            let slot = &mut out[frame * channels..frame * channels + channels];
            match channels {
                1 => slot[0] = (left + right) * 0.5 * *ramp,
                _ => {
                    slot[0] = left * *ramp;
                    slot[1] = right * *ramp;
                    for extra in &mut slot[2..] {
                        *extra = 0.0;
                    }
                }
            }
        }
        if queue.samples.len() < CHANNELS {
            // Ran dry: wait for a little sound again rather than stutter packet by packet.
            queue.priming = true;
        }
    }
}

/// The speaker side; dropping it stops the sound. It lives on the window's thread.
pub struct Output {
    _stream: cpal::Stream,
}

impl Output {
    /// Plays `sound` on the default output device.
    pub fn open(sound: &Arc<Sound>) -> Result<Output, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no speakers or headphones")?;
        let channels = device.default_output_config().map(|config| config.channels()).unwrap_or(2).clamp(1, 8);
        let config = cpal::StreamConfig {
            channels,
            sample_rate: RATE,
            buffer_size: cpal::BufferSize::Default,
        };
        sound.broken.store(false, Ordering::Relaxed);
        let playing = Arc::clone(sound);
        let failed = Arc::clone(sound);
        let mut ramp = 0f32;
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                move |out: &mut [f32], _| playing.fill(out, channels as usize, &mut ramp),
                move |error| {
                    log::warn!("Sound output stopped: {error}");
                    failed.broken.store(true, Ordering::Relaxed);
                },
                None,
            )
            .map_err(|error| error.to_string())?;
        stream.play().map_err(|error| error.to_string())?;
        log::info!("Playing the phone's sound ({channels} speaker channels)");
        Ok(Output { _stream: stream })
    }
}

struct Decoder(*mut unsafe_libopus::OpusDecoder);

// The decoder is only used behind the mutex in `Sound`.
unsafe impl Send for Decoder {}

impl Decoder {
    fn new() -> Decoder {
        let mut error = 0;
        let decoder = unsafe { unsafe_libopus::opus_decoder_create(RATE as i32, CHANNELS as i32, &mut error) };
        if error != 0 || decoder.is_null() {
            log::warn!("Opus decoder could not start ({error})");
        }
        Decoder(decoder)
    }

    /// Decodes into `pcm`; returns the samples per channel.
    fn decode(&mut self, packet: &[u8], pcm: &mut [f32]) -> Option<usize> {
        if self.0.is_null() || packet.is_empty() {
            return None;
        }
        let frames = (pcm.len() / CHANNELS) as i32;
        let count = unsafe {
            unsafe_libopus::opus_decode_float(self.0, packet.as_ptr(), packet.len() as i32, pcm.as_mut_ptr(), frames, 0)
        };
        (count > 0).then_some(count as usize)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { unsafe_libopus::opus_decoder_destroy(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued(sound: &Sound) -> usize {
        sound.queue.lock().unwrap().samples.len() / CHANNELS / PER_MS
    }

    #[test]
    fn waits_for_a_little_sound_then_plays() {
        let sound = Sound::new();
        sound.queue.lock().unwrap().samples.extend(std::iter::repeat_n(0.5, 20 * PER_MS * CHANNELS));
        let mut out = vec![1.0f32; 10 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        sound.fill(&mut out, CHANNELS, &mut ramp);
        assert!(out.iter().all(|sample| *sample == 0.0), "plays before 40 ms are queued");
        assert_eq!(queued(&sound), 20);

        sound.queue.lock().unwrap().samples.extend(std::iter::repeat_n(0.5, 30 * PER_MS * CHANNELS));
        sound.fill(&mut out, CHANNELS, &mut ramp);
        assert!(out.iter().all(|sample| (*sample - 0.5).abs() < 0.01));
        assert_eq!(queued(&sound), 40);
    }

    #[test]
    fn a_long_queue_shrinks_gently() {
        let sound = Sound::new();
        sound.queue.lock().unwrap().samples.extend(std::iter::repeat_n(0.1, 200 * PER_MS * CHANNELS));
        let mut out = vec![0f32; 64 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        sound.fill(&mut out, CHANNELS, &mut ramp);
        // 64 ms played, and one frame in 64 skipped on top: 1 ms more gone.
        assert_eq!(sound.queue.lock().unwrap().samples.len(), (200 - 64 - 1) * PER_MS * CHANNELS);
    }

    #[test]
    fn a_short_queue_plays_every_sample() {
        let sound = Sound::new();
        sound.queue.lock().unwrap().samples.extend(std::iter::repeat_n(0.1, 80 * PER_MS * CHANNELS));
        let mut out = vec![0f32; 64 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        sound.fill(&mut out, CHANNELS, &mut ramp);
        assert_eq!(sound.queue.lock().unwrap().samples.len(), 16 * PER_MS * CHANNELS);
    }

    #[test]
    fn mono_speakers_get_both_channels() {
        let sound = Sound::new();
        {
            let mut queue = sound.queue.lock().unwrap();
            queue.priming = false;
            queue.samples.extend([0.2, 0.6, 0.2, 0.6]);
        }
        let mut out = [0f32; 2];
        let mut ramp = 1.0;
        sound.fill(&mut out, 1, &mut ramp);
        assert!((out[0] - 0.4).abs() < 1e-6 && (out[1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn decodes_silence_packets() {
        let sound = Sound::new();
        // An Opus packet of 20 ms CELT silence: TOC 0xF8 (fullband, 20 ms, one frame) and no payload.
        for _ in 0..3 {
            sound.push(&[0xF8, 0xFF, 0xFE]);
        }
        assert_eq!(queued(&sound), 60);
    }
}
