//! Sound that travels between the phone and the PC, either way: Opus in 20 ms packets at 48 kHz, stereo or
//! surround, and the queue that plays it on the other side.
//!
//! The queue holds a little sound so uneven Wi-Fi does not crackle, and drops what piles up beyond that, so the
//! sound stays with the picture.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod codec;
mod layout;

use codec::Decoder;
pub use codec::Encoder;
use layout::{place, Limiter, WIDEST};
pub use layout::{Frame, Layout, SILENCE};

pub const RATE: u32 = 48_000;
/// The channels of the phone's own sound.
pub const CHANNELS: usize = 2;
/// Samples per channel in one packet: 20 ms.
pub const BLOCK_FRAMES: usize = RATE as usize / 50;
/// Samples per channel in one millisecond.
const PER_MS: usize = RATE as usize / 1000;
/// Sound kept back before playing starts, and again after the queue ran dry.
const START_MS: usize = 40;
/// A phone playing a PC already has a buffer in Android. Start with one packet.
const SPEAKER_START_MS: usize = BLOCK_FRAMES / PER_MS;
/// Above the start by this much, the queue is played a little faster (one sample in 64 skipped, too little to
/// hear) until it is back down, so a sender whose clock runs ahead never builds up delay.
const CATCH_UP_MS: usize = 50;
/// Above the start by this much means a burst arrived after a stall: the oldest is dropped at once.
const MOST_MS: usize = 210;
/// Above the start by this much is where dropping stops.
const TRIM_TO_MS: usize = 20;
/// While catching up, one frame in this many is skipped; while falling behind, one is played twice.
const SKIP_EVERY: usize = 64;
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
    /// How many channels the newest packet had.
    channels: AtomicU32,
    /// The volume as `f32` bits, already zero when muted.
    gain: AtomicU32,
    /// Set when the output device went away; whoever opened it opens the new default device.
    broken: AtomicBool,
}

struct Queue {
    frames: VecDeque<Frame>,
    limiter: Limiter,
    /// Waiting for `start_ms` of sound before playing.
    priming: bool,
    /// Frames played since the last skipped or repeated one.
    since_skip: usize,
    start_ms: usize,
    /// The least that is kept back, however evenly packets come.
    least_ms: usize,
    /// Learns from late packets how much sound to keep back.
    patient: bool,
    /// When the queue ran dry.
    dry: Option<Instant>,
    /// When the start was last changed.
    changed: Instant,
}

impl Queue {
    fn has_ms(&self, ms: usize) -> bool {
        self.frames.len() >= ms * PER_MS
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
        } else if self.start_ms > self.least_ms && now.duration_since(self.changed) > CALM {
            self.start_ms = self.start_ms.saturating_sub(PATIENCE_MS / 2).max(self.least_ms);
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

    /// Start learning again on a new speaker link. Packets from another network arrive less evenly: more sound is
    /// kept back for them, and never as little as on the local network.
    pub fn set_speaker_path(&self, remote: bool) {
        let mut queue = self.queue.lock().unwrap();
        (queue.least_ms, queue.start_ms) = if remote { (START_MS, START_MS + 40) } else { (SPEAKER_START_MS, SPEAKER_START_MS) };
        queue.changed = Instant::now();
    }

    fn with(patient: bool) -> Arc<Player> {
        // One more packet can arrive before push trims the queue.
        let room = (LONGEST_START_MS + MOST_MS) * PER_MS + codec::LONGEST_PACKET;
        Arc::new(Player {
            decoder: Mutex::new(Decoder::new(Layout::Stereo)),
            queue: Mutex::new(Queue {
                frames: VecDeque::with_capacity(room),
                limiter: Limiter::new(),
                priming: true,
                since_skip: 0,
                start_ms: if patient { SPEAKER_START_MS } else { START_MS },
                least_ms: if patient { SPEAKER_START_MS } else { START_MS },
                patient,
                dry: None,
                changed: Instant::now(),
            }),
            channels: AtomicU32::new(CHANNELS as u32),
            gain: AtomicU32::new(1.0f32.to_bits()),
            broken: AtomicBool::new(false),
        })
    }

    /// Decodes one Opus packet with the channels of `layout` and queues its sound.
    pub fn push(&self, layout: Layout, packet: &[u8]) {
        let mut decoder = self.decoder.lock().unwrap();
        if decoder.layout() != layout {
            // The other side starts a new encoder too. What is queued already plays on.
            *decoder = Decoder::new(layout);
            self.channels.store(layout.channels() as u32, Ordering::Relaxed);
        }
        let Some(frames) = decoder.decode(packet) else { return };
        let mut queue = self.queue.lock().unwrap();
        queue.learn(Instant::now());
        queue.frames.extend(frames);
        if queue.frames.len() > (queue.start_ms + MOST_MS) * PER_MS {
            let extra = queue.frames.len() - (queue.start_ms + TRIM_TO_MS) * PER_MS;
            queue.frames.drain(..extra);
        }
    }

    /// How many channels the arriving sound has.
    pub fn channels(&self) -> usize {
        self.channels.load(Ordering::Relaxed) as usize
    }

    /// Sets the playing volume, 0 to 1.
    pub fn set_gain(&self, gain: f32) {
        self.gain.store(gain.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Empties the queue, for a new connection.
    pub fn clear(&self) {
        let mut queue = self.queue.lock().unwrap();
        queue.frames.clear();
        queue.priming = true;
        queue.dry = None;
        drop(queue);
        let mut decoder = self.decoder.lock().unwrap();
        *decoder = Decoder::new(decoder.layout());
    }

    /// How much sound waits to be played, in milliseconds.
    pub fn queued_ms(&self) -> usize {
        self.queue.lock().unwrap().frames.len() / PER_MS
    }

    pub fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    pub fn set_broken(&self, broken: bool) {
        self.broken.store(broken, Ordering::Relaxed);
    }

    /// Takes up to `out.len()` stereo samples for an output that already buffers for jitter.
    /// Returns the number of samples ready, without waiting for another packet or padding with silence.
    pub fn drain_stereo(&self, out: &mut [f32], ramp: &mut f32, catch_up: bool) -> usize {
        let target = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let mut queue = self.queue.lock().unwrap();
        let Queue { frames, limiter, .. } = &mut *queue;
        let count = frames.len().min(out.len() / CHANNELS);
        let mut slots = out.chunks_exact_mut(CHANNELS);
        let mut written = 0;
        for (i, frame) in frames.drain(..count).enumerate() {
            if catch_up && i % SKIP_EVERY == SKIP_EVERY - 1 {
                continue;
            }
            render(&frame, slots.next().unwrap(), limiter, ramp, target);
            written += CHANNELS;
        }
        written
    }

    /// Fills the speakers' buffer: `out` holds `channels` interleaved channels, in the order of [`Frame`]. Sound
    /// with more channels than that is mixed down. `ramp` is the volume reached so far, kept by the caller between
    /// calls.
    pub fn fill(&self, out: &mut [f32], channels: usize, ramp: &mut f32) {
        let target = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let mut queue = self.queue.lock().unwrap();
        let queue = &mut *queue;
        if queue.priming && queue.has_ms(queue.start_ms) {
            queue.priming = false;
        }
        // Android asks for exactly one packet. Using the last frame is fine if it filled the request.
        let short = !queue.patient || queue.frames.len() < out.len() / channels.max(1);
        let (catch_up, fall_back) = ((queue.start_ms + CATCH_UP_MS) * PER_MS, queue.start_ms / 2 * PER_MS);
        for slot in out.chunks_exact_mut(channels.max(1)) {
            let frame = if queue.priming || queue.frames.is_empty() {
                [0.0; WIDEST]
            } else {
                queue.since_skip += 1;
                let mut repeat = false;
                if queue.since_skip >= SKIP_EVERY {
                    if queue.frames.len() > catch_up {
                        queue.since_skip = 0;
                        queue.frames.pop_front();
                    } else if queue.patient && queue.frames.len() < fall_back {
                        // This side's clock runs ahead: play one frame twice now and then rather than run dry.
                        queue.since_skip = 0;
                        repeat = true;
                    }
                }
                if repeat {
                    queue.frames[0]
                } else {
                    queue.frames.pop_front().unwrap_or_default()
                }
            };
            render(&frame, slot, &mut queue.limiter, ramp, target);
        }
        if !queue.priming && short && queue.frames.is_empty() {
            // Ran dry: wait for a little sound again rather than stutter packet by packet.
            queue.priming = true;
            queue.dry = Some(Instant::now());
        }
    }
}

fn render(frame: &Frame, slot: &mut [f32], limiter: &mut Limiter, ramp: &mut f32, target: f32) {
    // The volume glides over a few milliseconds so changing it never clicks.
    *ramp += (target - *ramp) * 0.002;
    if let [left, right] = slot {
        let [l, r] = layout::stereo(frame);
        let scale = limiter.scale(l.abs().max(r.abs()));
        *left = l * scale * *ramp;
        *right = r * scale * *ramp;
        return;
    }
    place(frame, slot);
    limiter.apply(slot);
    for sample in slot {
        *sample *= *ramp;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue_up(player: &Player, value: f32, ms: usize) {
        let frame = [value, value, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        player.queue.lock().unwrap().frames.extend(std::iter::repeat_n(frame, ms * PER_MS));
    }

    #[test]
    fn direct_speaker_takes_the_first_packet_and_only_the_space_available() {
        let player = Player::patient();
        let mut ramp = 1.0;
        queue_up(&player, 0.25, 20);
        let mut half = [0f32; BLOCK_FRAMES];
        assert_eq!(player.drain_stereo(&mut half, &mut ramp, false), half.len());
        assert!(half.iter().all(|v| *v == 0.25));
        assert_eq!(player.queued_ms(), 10);
        assert_eq!(player.drain_stereo(&mut half, &mut ramp, false), half.len());
        assert_eq!(player.drain_stereo(&mut half, &mut ramp, false), 0);
    }

    #[test]
    fn speaker_catches_up_without_losing_the_stereo_mix_or_mute() {
        let player = Player::patient();
        let mut ramp = 1.0;
        let mut out = [0.0; BLOCK_FRAMES * CHANNELS];
        player.queue.lock().unwrap().frames.extend([[0.5; 8]; BLOCK_FRAMES]);
        let n = player.drain_stereo(&mut out, &mut ramp, true);
        assert_eq!(n, (BLOCK_FRAMES - BLOCK_FRAMES / SKIP_EVERY) * CHANNELS);
        assert!(out[..n].iter().all(|v| *v > 0.9 && *v <= 1.0));
        player.set_gain(0.0);
        queue_up(&player, 0.5, 20);
        player.drain_stereo(&mut out, &mut ramp, false);
        assert!(out[0] > out[out.len() - 1] && out[out.len() - 1] < 0.1);
    }

    #[test]
    fn speaker_callback_plays_one_packet_and_learns_only_from_a_short_fill() {
        let player = Player::patient();
        let mut ramp = 1.0;
        let mut out = [0.0; BLOCK_FRAMES * CHANNELS];
        queue_up(&player, 0.25, 20);
        player.fill(&mut out, CHANNELS, &mut ramp);
        assert!(out.iter().all(|v| *v == 0.25));
        assert!(player.queue.lock().unwrap().dry.is_none());
        player.fill(&mut out, CHANNELS, &mut ramp);
        assert!(player.queue.lock().unwrap().dry.is_some());
        player.push(Layout::Stereo, &[0xf8, 0xff, 0xfe]);
        assert_eq!(player.queue.lock().unwrap().start_ms, SPEAKER_START_MS + PATIENCE_MS);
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
        assert_eq!(player.queue.lock().unwrap().frames.len(), (200 - 64 - 1) * PER_MS);
    }

    #[test]
    fn a_short_queue_plays_every_sample() {
        let player = Player::new();
        queue_up(&player, 0.1, 80);
        let mut out = vec![0f32; 64 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        assert_eq!(player.queue.lock().unwrap().frames.len(), 16 * PER_MS);
    }

    #[test]
    fn speaker_buffer_adapts_again_after_switching_paths() {
        let player = Player::patient();
        let start = || player.queue.lock().unwrap().start_ms;
        player.set_speaker_path(true);
        assert_eq!(start(), START_MS + 40);
        let now = Instant::now();
        player.queue.lock().unwrap().dry = Some(now - Duration::from_millis(80));
        player.queue.lock().unwrap().learn(now);
        assert_eq!(start(), START_MS + 40 + PATIENCE_MS);
        player.queue.lock().unwrap().changed = now - CALM * 2;
        for minutes in 1..60 {
            player.queue.lock().unwrap().learn(now + CALM * 2 * minutes);
        }
        assert_eq!(start(), START_MS, "a calm connection still keeps more back than the local network");
        player.clear();
        player.set_speaker_path(false);
        assert_eq!(start(), SPEAKER_START_MS);
    }

    #[test]
    fn a_patient_queue_that_runs_low_stretches() {
        let player = Player::patient();
        player.queue.lock().unwrap().priming = false;
        queue_up(&player, 0.1, 9);
        let mut out = vec![0f32; 8 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        // 8 ms played out of fewer samples: 384 frames, of which 6 are repeats.
        assert_eq!(player.queue.lock().unwrap().frames.len(), PER_MS + 6);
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
        assert_eq!(start(), SPEAKER_START_MS + PATIENCE_MS, "a late packet");
        ran_dry(Duration::from_secs(5), now);
        assert_eq!(start(), SPEAKER_START_MS + PATIENCE_MS, "the PC was silent");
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
            queue.frames.extend([[0.2, 0.6, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]; 2]);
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
            player.push(Layout::Stereo, &[0xF8, 0xFF, 0xFE]);
        }
        assert_eq!(player.queued_ms(), 60);
    }

    #[test]
    fn a_tone_survives_the_trip() {
        let mut encoder = Encoder::new(Layout::Stereo, 256_000).unwrap();
        let player = Player::new();
        for block in 0..10 {
            player.push(Layout::Stereo, &encoder.encode_frames(&tone(block, 0..2)).unwrap());
        }
        assert_eq!(player.queued_ms(), 200);
        let mut out = vec![0f32; 150 * PER_MS * CHANNELS];
        let mut ramp = 1.0;
        player.fill(&mut out, CHANNELS, &mut ramp);
        let rms = loudness(&out[100 * PER_MS * CHANNELS..]);
        assert!((rms - 0.354).abs() < 0.03, "rms {rms}");
    }

    #[test]
    fn sound_goes_on_when_the_channels_change() {
        let (mut stereo, mut surround) = (Encoder::new(Layout::Stereo, 256_000).unwrap(), Encoder::new(Layout::FiveOne, 512_000).unwrap());
        let player = Player::new();
        for block in 0..5 {
            player.push(Layout::Stereo, &stereo.encode_frames(&tone(block, 0..2)).unwrap());
        }
        assert_eq!(player.channels(), 2);
        // Only the centre from here on, as when a film's voices start.
        for block in 5..10 {
            player.push(Layout::FiveOne, &surround.encode_frames(&tone(block, 2..3)).unwrap());
        }
        assert_eq!((player.channels(), player.queued_ms()), (6, 200), "nothing queued is lost");

        let mut ramp = 1.0;
        let mut first = vec![0f32; 90 * PER_MS * 6];
        player.fill(&mut first, 6, &mut ramp);
        assert!(first.chunks_exact(6).all(|frame| frame[2..].iter().all(|sample| *sample == 0.0)), "stereo stays in front");
        let mut rest = vec![0f32; 60 * PER_MS * 2];
        player.fill(&mut rest, 2, &mut ramp);
        // A tone of 0.5 in the centre is 0.354 on each of two speakers, 0.25 rms.
        let rms = loudness(&rest[30 * PER_MS * 2..]);
        assert!((rms - 0.25).abs() < 0.03, "the centre is heard on two speakers: rms {rms}");
    }

    /// Block number `block` of a 440 Hz tone on some channels.
    fn tone(block: usize, channels: std::ops::Range<usize>) -> Vec<Frame> {
        let at = |frame: usize| (block * BLOCK_FRAMES + frame) as f32 / RATE as f32;
        let sample = |frame: usize| (at(frame) * 440.0 * std::f32::consts::TAU).sin() * 0.5;
        (0..BLOCK_FRAMES)
            .map(|frame| std::array::from_fn(|channel| if channels.contains(&channel) { sample(frame) } else { 0.0 }))
            .collect()
    }

    fn loudness(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }
}
