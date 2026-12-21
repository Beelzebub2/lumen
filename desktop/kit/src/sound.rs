//! Sound that travels between the phone and the PC, either way: Opus in 20 ms packets of 48 kHz stereo, and the
//! queue that plays it on the other side.
//!
//! The queue holds a little sound so uneven Wi-Fi does not crackle, and drops what piles up beyond that, so the
//! sound stays with the picture.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Samples per channel in one packet: 20 ms.
pub const BLOCK_FRAMES: usize = RATE as usize / 50;
/// Music in stereo, with nothing the ear misses.
const BITRATE: i32 = 128_000;
/// Samples per channel in one millisecond.
const PER_MS: usize = RATE as usize / 1000;
/// Sound kept back before playing starts, and again after the queue ran dry.
const START_MS: usize = 40;
/// Above the start by this much, the queue is played a little faster (one sample in 64 skipped, too little to
/// hear) until it is back down, so a sender whose clock runs ahead never builds up delay.
const CATCH_UP_MS: usize = 50;
/// Above the start by this much means a burst arrived after a stall: the oldest is dropped at once.
const MOST_MS: usize = 210;
/// Above the start by this much is where dropping stops.
const TRIM_TO_MS: usize = 20;
/// While catching up, one frame in this many is skipped; while falling behind, one is played twice.
const SKIP_EVERY: usize = 64;
/// The longest Opus packet is 120 ms.
const LONGEST_PACKET: usize = 120 * PER_MS;
/// A patient queue's start never grows past this.
const LONGEST_START_MS: usize = 200;
/// How much a patient queue adds to its start each time it runs dry.
const PATIENCE_MS: usize = 30;
/// Running dry less than this before the next packet means the packet was late; longer, that the sender paused.
const LATE: Duration = Duration::from_millis(600);
/// Without running dry for this long, a patient queue tries a shorter start again.
const CALM: Duration = Duration::from_secs(60);

/// Sound arriving from the other side: packets are decoded as they come and queued for the speakers, which take
/// them with [`Player::fill`].
pub struct Player {
    decoder: Mutex<Decoder>,
    queue: Mutex<Queue>,
    /// The volume as `f32` bits, already zero when muted.
    gain: AtomicU32,
    /// Set when the output device went away; whoever opened it opens the new default device.
    broken: AtomicBool,
}

struct Queue {
    samples: VecDeque<f32>,
    /// Waiting for `start_ms` of sound before playing.
    priming: bool,
    /// Frames played since the last skipped or repeated one.
    since_skip: usize,
    start_ms: usize,
    /// Learns from late packets how much sound to keep back.
    patient: bool,
    /// When the queue ran dry.
    dry: Option<Instant>,
    /// When the start was last changed.
    changed: Instant,
}

impl Queue {
    fn has_ms(&self, ms: usize) -> bool {
        self.samples.len() >= ms * PER_MS * CHANNELS
    }

    /// A packet arrived: if the queue ran dry waiting for it, a patient queue keeps more back from now on.
    fn learn(&mut self, now: Instant) {
        let dry = self.dry.take();
        if !self.patient {
            return;
        }
        if dry.is_some_and(|dry| now.duration_since(dry) < LATE) {
            self.start_ms = (self.start_ms + PATIENCE_MS).min(LONGEST_START_MS);
            self.changed = now;
        } else if self.start_ms > START_MS && now.duration_since(self.changed) > CALM {
            self.start_ms = self.start_ms.saturating_sub(PATIENCE_MS / 2).max(START_MS);
            self.changed = now;
        }
    }
}

impl Player {
    /// A queue that keeps the sound as close to the picture as it can.
    pub fn new() -> Arc<Player> {
        Player::with(false)
    }

    /// A queue for sound with no picture beside it: it keeps more back on Wi-Fi that delivers late, so the sound
    /// does not break up.
    pub fn patient() -> Arc<Player> {
        Player::with(true)
    }

    /// Give a remote speaker two additional packets before playback starts.
    pub fn remote_speaker() -> Arc<Player> {
        let player = Self::patient();
        player.queue.lock().unwrap().start_ms = START_MS + 40;
        player
    }

    fn with(patient: bool) -> Arc<Player> {
        let room = (LONGEST_START_MS + MOST_MS) * PER_MS * CHANNELS * 2;
        Arc::new(Player {
            decoder: Mutex::new(Decoder::new()),
            queue: Mutex::new(Queue {
                samples: VecDeque::with_capacity(room),
                priming: true,
                since_skip: 0,
                start_ms: START_MS,
                patient,
                dry: None,
                changed: Instant::now(),
            }),
            gain: AtomicU32::new(1.0f32.to_bits()),
            broken: AtomicBool::new(false),
        })
    }

    /// Decodes one Opus packet and queues its sound.
    pub fn push(&self, packet: &[u8]) {
        let mut pcm = [0f32; LONGEST_PACKET * CHANNELS];
        let Some(count) = self.decoder.lock().unwrap().decode(packet, &mut pcm) else { return };
        let mut queue = self.queue.lock().unwrap();
        queue.learn(Instant::now());
        queue.samples.extend(&pcm[..count * CHANNELS]);
        if queue.samples.len() > (queue.start_ms + MOST_MS) * PER_MS * CHANNELS {
            let extra = queue.samples.len() - (queue.start_ms + TRIM_TO_MS) * PER_MS * CHANNELS;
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
        queue.dry = None;
        *self.decoder.lock().unwrap() = Decoder::new();
    }

    /// How much sound waits to be played, in milliseconds.
    pub fn queued_ms(&self) -> usize {
        self.queue.lock().unwrap().samples.len() / CHANNELS / PER_MS
    }

    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    pub fn set_broken(&self, broken: bool) {
        self.broken.store(broken, Ordering::Relaxed);
    }

    /// Fills the speakers' buffer: `out` holds `channels` interleaved channels. `ramp` is the volume reached so
    /// far, kept by the caller between calls.
    pub fn fill(&self, out: &mut [f32], channels: usize, ramp: &mut f32) {
        let target = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let frames = out.len() / channels.max(1);
        let mut queue = self.queue.lock().unwrap();
        if queue.priming && queue.has_ms(queue.start_ms) {
            queue.priming = false;
        }
        let was_playing = !queue.priming;
        let (catch_up, fall_back) = ((queue.start_ms + CATCH_UP_MS) * PER_MS * CHANNELS, queue.start_ms / 2 * PER_MS * CHANNELS);
        for frame in 0..frames {
            // The volume glides over a few milliseconds so changing it never clicks.
            *ramp += (target - *ramp) * 0.002;
            let (left, right) = if queue.priming || queue.samples.len() < CHANNELS {
                (0.0, 0.0)
            } else {
                queue.since_skip += 1;
                let mut repeat = false;
                if queue.since_skip >= SKIP_EVERY {
                    if queue.samples.len() > catch_up {
                        queue.since_skip = 0;
                        queue.samples.drain(..CHANNELS);
                    } else if queue.patient && queue.samples.len() < fall_back {
                        // This side's clock runs ahead: play one frame twice now and then rather than run dry.
                        queue.since_skip = 0;
                        repeat = true;
                    }
                }
                if repeat {
                    (queue.samples[0], queue.samples[1])
                } else {
                    (queue.samples.pop_front().unwrap_or(0.0), queue.samples.pop_front().unwrap_or(0.0))
                }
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
            if was_playing {
                queue.dry = Some(Instant::now());
            }
        }
    }
}

struct Decoder(*mut unsafe_libopus::OpusDecoder);

// The decoder is only used behind the mutex in `Player`.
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

/// Turns blocks of [`BLOCK_FRAMES`] stereo frames into Opus packets.
pub struct Encoder(*mut unsafe_libopus::OpusEncoder);

// The encoder is only ever used through `&mut self`.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new() -> Option<Encoder> {
        let mut error = 0;
        let state = unsafe { unsafe_libopus::opus_encoder_create(RATE as i32, CHANNELS as i32, unsafe_libopus::OPUS_APPLICATION_AUDIO, &mut error) };
        if state.is_null() || error != 0 {
            log::warn!("No Opus encoder: {error}");
            return None;
        }
        unsafe { unsafe_libopus::opus_encoder_ctl!(state, unsafe_libopus::OPUS_SET_BITRATE_REQUEST, BITRATE) };
        Some(Encoder(state))
    }

    /// Encodes one block of 16-bit samples.
    pub fn encode(&mut self, pcm: &[i16]) -> Option<Vec<u8>> {
        if pcm.len() != BLOCK_FRAMES * CHANNELS {
            return None;
        }
        let mut out = [0u8; 1500];
        let size = unsafe { unsafe_libopus::opus_encode(self.0, pcm.as_ptr(), BLOCK_FRAMES as i32, out.as_mut_ptr(), out.len() as i32) };
        (size > 0).then(|| out[..size as usize].to_vec())
    }

    /// Encodes one block of float samples.
    pub fn encode_float(&mut self, pcm: &[f32]) -> Option<Vec<u8>> {
        if pcm.len() != BLOCK_FRAMES * CHANNELS {
            return None;
        }
        let mut out = [0u8; 1500];
        let size = unsafe { unsafe_libopus::opus_encode_float(self.0, pcm.as_ptr(), BLOCK_FRAMES as i32, out.as_mut_ptr(), out.len() as i32) };
        (size > 0).then(|| out[..size as usize].to_vec())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { unsafe_libopus::opus_encoder_destroy(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue_up(player: &Player, value: f32, ms: usize) {
        player.queue.lock().unwrap().samples.extend(std::iter::repeat_n(value, ms * PER_MS * CHANNELS));
    }

    #[test]
    fn waits_for_a_little_sound_then_plays() {
        let player = Player::new();
        queue_up(&player, 0.5, 20);
        let mut out = vec![1.0f32; 10 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        assert!(out.iter().all(|sample| *sample == 0.0), "plays before 40 ms are queued");
        assert_eq!(player.queued_ms(), 20);

        queue_up(&player, 0.5, 30);
        player.fill(&mut out, CHANNELS, &mut ramp);
        assert!(out.iter().all(|sample| (*sample - 0.5).abs() < 0.01));
        assert_eq!(player.queued_ms(), 40);
    }

    #[test]
    fn a_long_queue_shrinks_gently() {
        let player = Player::new();
        queue_up(&player, 0.1, 200);
        let mut out = vec![0f32; 64 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        // 64 ms played, and one frame in 64 skipped on top: 1 ms more gone.
        assert_eq!(player.queue.lock().unwrap().samples.len(), (200 - 64 - 1) * PER_MS * CHANNELS);
    }

    #[test]
    fn a_short_queue_plays_every_sample() {
        let player = Player::new();
        queue_up(&player, 0.1, 80);
        let mut out = vec![0f32; 64 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        assert_eq!(player.queue.lock().unwrap().samples.len(), 16 * PER_MS * CHANNELS);
    }

    #[test]
    fn a_patient_queue_that_runs_low_stretches() {
        let player = Player::patient();
        player.queue.lock().unwrap().priming = false;
        queue_up(&player, 0.1, 19);
        let mut out = vec![0f32; 10 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        // 10 ms played out of fewer samples: 480 frames, of which 7 are repeats.
        assert_eq!(player.queue.lock().unwrap().samples.len(), (9 * PER_MS + 7) * CHANNELS);
    }

    #[test]
    fn a_patient_queue_learns_from_late_packets_only() {
        let player = Player::patient();
        let start = || player.queue.lock().unwrap().start_ms;
        let now = Instant::now();
        let ran_dry = |ago: Duration, at: Instant| {
            let mut queue = player.queue.lock().unwrap();
            queue.dry = Some(at - ago);
            queue.learn(at);
        };
        ran_dry(Duration::from_millis(80), now);
        assert_eq!(start(), START_MS + PATIENCE_MS, "a late packet");
        ran_dry(Duration::from_secs(5), now);
        assert_eq!(start(), START_MS + PATIENCE_MS, "the PC was silent");
        for _ in 0..20 {
            ran_dry(Duration::from_millis(80), now);
        }
        assert_eq!(start(), LONGEST_START_MS);
        player.queue.lock().unwrap().learn(now + CALM + Duration::from_secs(1));
        assert_eq!(start(), LONGEST_START_MS - PATIENCE_MS / 2, "a calm minute");
    }

    #[test]
    fn mono_speakers_get_both_channels() {
        let player = Player::new();
        {
            let mut queue = player.queue.lock().unwrap();
            queue.priming = false;
            queue.samples.extend([0.2, 0.6, 0.2, 0.6]);
        }
        let mut out = [0f32; 2];
        let mut ramp = 1.0;
        player.fill(&mut out, 1, &mut ramp);
        assert!((out[0] - 0.4).abs() < 1e-6 && (out[1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn decodes_silence_packets() {
        let player = Player::new();
        // An Opus packet of 20 ms CELT silence: TOC 0xF8 (fullband, 20 ms, one frame) and no payload.
        for _ in 0..3 {
            player.push(&[0xF8, 0xFF, 0xFE]);
        }
        assert_eq!(player.queued_ms(), 60);
    }

    #[test]
    fn a_tone_survives_the_trip() {
        let mut encoder = Encoder::new().unwrap();
        let player = Player::new();
        for block in 0..10 {
            let pcm: Vec<f32> = (0..BLOCK_FRAMES)
                .flat_map(|frame| {
                    let at = (block * BLOCK_FRAMES + frame) as f32 / RATE as f32;
                    let sample = (at * 440.0 * std::f32::consts::TAU).sin() * 0.5;
                    [sample, sample]
                })
                .collect();
            player.push(&encoder.encode_float(&pcm).unwrap());
        }
        assert_eq!(player.queued_ms(), 200);
        let mut out = vec![0f32; 150 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        let loud = &out[100 * PER_MS * CHANNELS..];
        let rms = (loud.iter().map(|sample| sample * sample).sum::<f32>() / loud.len() as f32).sqrt();
        assert!((rms - 0.354).abs() < 0.03, "rms {rms}");
        assert!(encoder.encode(&[0; 10]).is_none(), "half a block is refused");
    }
}
