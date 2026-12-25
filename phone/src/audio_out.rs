//! The phone's audio output: one AAudio stream, played the way music is. AAudio is called directly because the ndk
//! crate can't say where the channels of surround sound belong, and Android leaves out channels it can't place.

use std::ffi::{c_void, CStr};
use std::sync::OnceLock;
use std::time::Duration;

use lumen_kit::sound::{Player, BLOCK_FRAMES, CHANNELS, RATE};
use ndk_sys as ffi;

use crate::shape::{to_int16, Samples, Shape};

type Fill = Box<dyn FnMut(&mut [f32]) + Send>;
type Failed = Box<dyn Fn(&str) + Send + Sync>;

/// What to play, and how much of it Android takes at a time.
pub struct Wanted {
    /// 2, 6 (5.1) or 8 (7.1) channels, in the order of `lumen_kit::sound::Frame`.
    pub shape: Shape,
    pub rate: u32,
    /// Frames for each call of `fill`.
    pub block: usize,
    /// Frames that wait in Android's own buffer.
    pub buffer: usize,
    /// Try feeding stereo directly from the link when the route and network allow it.
    pub direct: bool,
}

struct Callbacks {
    shape: Shape,
    /// What `fill` provided, for an output that does not take floats.
    floats: Vec<f32>,
    /// Only called by AAudio's audio thread.
    fill: Fill,
    /// Called by a thread of its own when the stream breaks.
    failed: Failed,
}

/// Dropping it closes the stream.
pub struct AudioOut {
    stream: *mut ffi::AAudioStream,
    callbacks: *mut Callbacks,
    direct: Option<Direct>,
}

/// Keep any short write for the next packet. Never block the thread reading the link.
struct Direct {
    samples: Vec<f32>,
    pending: usize,
    ramp: f32,
    underruns: i32,
    extra_ms: usize,
    steady: usize,
    recent_gaps: usize,
    covered_deficit: bool,
}

impl Direct {
    fn new() -> Self {
        Self {
            samples: vec![0.0; 3 * BLOCK_FRAMES * CHANNELS],
            pending: 0,
            ramp: 0.0,
            underruns: 0,
            extra_ms: 0,
            steady: 0,
            recent_gaps: 0,
            covered_deficit: false,
        }
    }

    fn prepare(&mut self, player: &Player, underruns: i32, ahead: i64, late_ms: usize) {
        const PER_MS: usize = RATE as usize / 1000;
        // AAudio can report a deficit on this write or the next. Place the lost
        // frames and the new headroom together, before the first late packet.
        let reported = underruns > self.underruns;
        let deficit = self.steady > 0 && ahead < 0 && late_ms > 0 && self.pending == 0;
        if deficit {
            let lost = ahead.unsigned_abs().min(BLOCK_FRAMES as u64) as usize;
            self.pending = (lost + 8 * PER_MS) * CHANNELS;
            self.samples[..self.pending].fill(0.0);
        }
        if reported {
            // Count affected writes, not individual hardware bursts. Continuous
            // starvation must trigger fallback even without a good write between gaps.
            self.recent_gaps += 1;
            if self.steady > 0 {
                // The delayed packet is often followed immediately by the next one.
                // Keep that reserve instead of trimming it away before the next burst.
                self.extra_ms = (self.extra_ms + 8).max(late_ms).min(40);
            }
            self.steady = 0;
            if self.pending == 0 && !self.covered_deficit {
                // The gap has already delayed playback. Add only the missing headroom.
                self.pending = (8 + self.extra_ms).saturating_sub(late_ms).min(8) * PER_MS * CHANNELS;
                self.samples[..self.pending].fill(0.0);
            }
        } else {
            self.steady += 1;
            if self.steady >= RATE as usize / BLOCK_FRAMES {
                self.recent_gaps = 0;
            }
            // AAudio can report the underrun a write later. Keep the next burst
            // as headroom as soon as the late packet nearly empties the stream.
            if self.steady > 2 && ahead < (4 * PER_MS) as i64 {
                self.extra_ms = self.extra_ms.max(late_ms.clamp(6, 40));
            }
            if self.steady >= 30 * RATE as usize / BLOCK_FRAMES {
                self.extra_ms = self.extra_ms.saturating_sub(4);
                self.steady = 0;
            }
        }
        self.covered_deficit = deficit && !reported;
        self.underruns = underruns;
        // A short write during startup or clock drift can otherwise cost a packet forever.
        let buffered = ahead + (self.pending / CHANNELS) as i64;
        let catch_up = buffered > ((12 + self.extra_ms) * PER_MS) as i64;
        self.pending += player.drain_stereo(&mut self.samples[self.pending..], &mut self.ramp, catch_up);
    }

    fn needs_reserve(&self) -> bool {
        // Reopening stops playback. Reserve this for sustained trouble.
        self.recent_gaps >= 4
    }

    fn consume(&mut self, frames: usize) {
        let done = frames * CHANNELS;
        self.samples.copy_within(done..self.pending, 0);
        self.pending -= done;
    }
}

// AAudio streams may be used from any thread, and the callbacks are Send.
unsafe impl Send for AudioOut {}

impl AudioOut {
    /// Opens the output and starts it. `fill` provides the samples; `failed` hears when the output is gone, for
    /// example because headphones were unplugged.
    pub fn open(wanted: &Wanted, fill: Fill, failed: Failed) -> Result<AudioOut, String> {
        // SAFETY: the builder lives until it is deleted below, and the callbacks until the stream is closed.
        unsafe {
            let mut builder = std::ptr::null_mut();
            check(ffi::AAudio_createStreamBuilder(&mut builder))?;
            let Shape { channels, samples } = wanted.shape;
            let placed = place_channels(builder, channels);
            ffi::AAudioStreamBuilder_setDirection(builder, ffi::AAUDIO_DIRECTION_OUTPUT as i32);
            let format = match samples {
                Samples::Float => ffi::AAUDIO_FORMAT_PCM_FLOAT,
                Samples::Int16 => ffi::AAUDIO_FORMAT_PCM_I16,
            };
            ffi::AAudioStreamBuilder_setFormat(builder, format as i32);
            ffi::AAudioStreamBuilder_setSampleRate(builder, wanted.rate as i32);
            ffi::AAudioStreamBuilder_setSharingMode(builder, ffi::AAUDIO_SHARING_MODE_SHARED as i32);
            let stereo = channels == CHANNELS;
            if stereo && wanted.direct {
                ffi::AAudioStreamBuilder_setPerformanceMode(builder, ffi::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY as i32);
            }
            ffi::AAudioStreamBuilder_setUsage(builder, ffi::AAUDIO_USAGE_MEDIA as i32);
            ffi::AAudioStreamBuilder_setContentType(builder, ffi::AAUDIO_CONTENT_TYPE_MUSIC as i32);
            // Sharing the phone's screen sends its sound too: the PC must not hear itself back.
            ffi::AAudioStreamBuilder_setAllowedCapturePolicy(builder, ffi::AAUDIO_ALLOW_CAPTURE_BY_NONE as i32);
            if stereo && wanted.direct {
                if let Some(out) = Self::try_direct(builder) {
                    ffi::AAudioStreamBuilder_delete(builder);
                    return Ok(out);
                }
                ffi::AAudioStreamBuilder_setBufferCapacityInFrames(builder, 0);
            }
            // Left to itself, Android takes up to 80 ms at once.
            ffi::AAudioStreamBuilder_setFramesPerDataCallback(builder, wanted.block as i32);
            // Room for a whole block, so the audio thread never has to ask for memory.
            let floats = if samples == Samples::Float { Vec::new() } else { vec![0.0; wanted.block * channels] };
            let callbacks = Box::into_raw(Box::new(Callbacks { shape: wanted.shape, floats, fill, failed }));
            ffi::AAudioStreamBuilder_setDataCallback(builder, Some(fill_buffer), callbacks.cast());
            ffi::AAudioStreamBuilder_setErrorCallback(builder, Some(stream_failed), callbacks.cast());
            let mut stream = std::ptr::null_mut();
            let opened = placed.and_then(|()| {
                let result = ffi::AAudioStreamBuilder_openStream(builder, &mut stream);
                if result < 0 && stereo && wanted.direct {
                    ffi::AAudioStreamBuilder_setPerformanceMode(builder, ffi::AAUDIO_PERFORMANCE_MODE_NONE as i32);
                    return check(ffi::AAudioStreamBuilder_openStream(builder, &mut stream));
                }
                check(result)
            });
            ffi::AAudioStreamBuilder_delete(builder);
            if let Err(error) = opened {
                drop(Box::from_raw(callbacks));
                return Err(error);
            }
            let out = AudioOut { stream, callbacks, direct: None };
            ffi::AAudioStream_setBufferSizeInFrames(stream, wanted.buffer as i32);
            out.resume()?;
            let (rate, buffered) = (ffi::AAudioStream_getSampleRate(stream), ffi::AAudioStream_getBufferSizeInFrames(stream));
            log::info!("Playing {channels} channels ({samples:?}) at {rate} Hz, {buffered} frames buffered");
            Ok(out)
        }
    }

    /// Only small hardware bursts can be fed by the incoming packets themselves. Bluetooth
    /// often ignores the requested mode and needs the callback and adaptive queue instead.
    unsafe fn try_direct(builder: *mut ffi::AAudioStreamBuilder) -> Option<Self> {
        let block = BLOCK_FRAMES as i32;
        // Space for a burst is a ceiling. Normal writes still hand over one packet.
        ffi::AAudioStreamBuilder_setBufferCapacityInFrames(builder, 4 * block);
        let mut stream = std::ptr::null_mut();
        if ffi::AAudioStreamBuilder_openStream(builder, &mut stream) < 0 {
            return None;
        }
        let mut out = AudioOut { stream, callbacks: std::ptr::null_mut(), direct: None };
        if ffi::AAudioStream_getPerformanceMode(stream) != ffi::AAUDIO_PERFORMANCE_MODE_LOW_LATENCY as i32
            || ffi::AAudioStream_getFramesPerBurst(stream) > block / 2
            || ffi::AAudioStream_setBufferSizeInFrames(stream, block * 4) < block * 2
        {
            return None;
        }
        out.direct = Some(Direct::new());
        out.resume().ok()?;
        Some(out)
    }

    pub fn needs_reserve(&self) -> bool {
        self.direct.as_ref().is_some_and(Direct::needs_reserve)
    }

    pub fn disconnected(&self) -> bool {
        // Direct streams have no callback to report a route change during silence.
        unsafe { self.direct.is_some() && ffi::AAudioStream_getState(self.stream) == ffi::AAUDIO_STREAM_STATE_DISCONNECTED as i32 }
    }

    pub fn reset(&mut self) {
        if let Some(direct) = &mut self.direct {
            direct.pending = 0;
            direct.ramp = 0.0;
            direct.steady = 0;
            direct.extra_ms = 0;
            direct.recent_gaps = 0;
            direct.covered_deficit = false;
        }
    }

    pub fn write_ready(&mut self, player: &Player, gap: Duration) -> Result<(), String> {
        let late_ms = if gap >= Duration::from_millis(600) {
            // The PC stopped sending during silence. Discard stale partial writes.
            self.reset();
            0
        } else {
            (gap.as_millis() as usize).saturating_sub(BLOCK_FRAMES * 1000 / RATE as usize)
        };
        let Some(direct) = &mut self.direct else { return Ok(()) };
        // SAFETY: this stream is open, stereo float, and has no competing data callback.
        unsafe {
            let underruns = ffi::AAudioStream_getXRunCount(self.stream);
            let ahead = ffi::AAudioStream_getFramesWritten(self.stream) - ffi::AAudioStream_getFramesRead(self.stream);
            direct.prepare(player, underruns, ahead, late_ms);
            let frames = (direct.pending / CHANNELS) as i32;
            let written = ffi::AAudioStream_write(self.stream, direct.samples.as_ptr().cast(), frames, 0);
            check(written)?;
            direct.consume(written as usize);
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        // SAFETY: the stream is open until this is dropped.
        check(unsafe { ffi::AAudioStream_requestPause(self.stream) })
    }

    pub fn resume(&self) -> Result<(), String> {
        // SAFETY: as above.
        check(unsafe { ffi::AAudioStream_requestStart(self.stream) })
    }
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        // SAFETY: once the stream is closed, AAudio no longer calls back.
        unsafe {
            ffi::AAudioStream_requestStop(self.stream);
            ffi::AAudioStream_close(self.stream);
            if !self.callbacks.is_null() {
                drop(Box::from_raw(self.callbacks));
            }
        }
    }
}

/// Tells Android how many channels there are and, for more than two, where each belongs.
///
/// # Safety
/// `builder` must be a live stream builder.
unsafe fn place_channels(builder: *mut ffi::AAudioStreamBuilder, channels: usize) -> Result<(), String> {
    /// AAUDIO_CHANNEL_5POINT1 and AAUDIO_CHANNEL_7POINT1.
    const FIVE_ONE: u32 = 0x3F;
    const SEVEN_ONE: u32 = 0x63F;
    let mask = match channels {
        6 => FIVE_ONE,
        8 => SEVEN_ONE,
        _ => {
            ffi::AAudioStreamBuilder_setChannelCount(builder, channels as i32);
            return Ok(());
        }
    };
    let set = set_channel_mask().ok_or("this Android version can't place surround sound")?;
    set(builder, mask);
    Ok(())
}

type SetChannelMask = unsafe extern "C" fn(*mut ffi::AAudioStreamBuilder, u32);

/// AAudioStreamBuilder_setChannelMask, new in Android 12L: linking to it would keep Lumen from starting on older
/// versions.
fn set_channel_mask() -> Option<SetChannelMask> {
    static FOUND: OnceLock<Option<SetChannelMask>> = OnceLock::new();
    *FOUND.get_or_init(|| unsafe {
        let library = libc::dlopen(c"libaaudio.so".as_ptr(), libc::RTLD_NOW);
        if library.is_null() {
            return None;
        }
        let symbol = libc::dlsym(library, c"AAudioStreamBuilder_setChannelMask".as_ptr());
        // SAFETY: that is the function's type in AAudio.h.
        (!symbol.is_null()).then(|| std::mem::transmute::<*mut c_void, SetChannelMask>(symbol))
    })
}

fn check(result: ffi::aaudio_result_t) -> Result<(), String> {
    if result >= 0 {
        Ok(())
    } else {
        Err(describe(result))
    }
}

fn describe(result: ffi::aaudio_result_t) -> String {
    // SAFETY: AAudio returns a constant text for any number.
    let text = unsafe { ffi::AAudio_convertResultToText(result) };
    if text.is_null() {
        result.to_string()
    } else {
        unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
    }
}

unsafe extern "C" fn fill_buffer(_: *mut ffi::AAudioStream, user: *mut c_void, data: *mut c_void, frames: i32) -> i32 {
    // SAFETY: AAudio hands over a buffer of `frames` frames in the format asked for. Only this thread uses `floats`
    // and `fill`.
    let floats = &mut *(&raw mut (*user.cast::<Callbacks>()).floats);
    let fill = &mut *(&raw mut (*user.cast::<Callbacks>()).fill);
    let Shape { channels, samples } = (*user.cast::<Callbacks>()).shape;
    let count = frames.max(0) as usize * channels;
    match samples {
        Samples::Float => fill(std::slice::from_raw_parts_mut(data.cast::<f32>(), count)),
        Samples::Int16 => {
            floats.resize(count, 0.0);
            fill(floats);
            to_int16(floats, std::slice::from_raw_parts_mut(data.cast::<i16>(), count));
        }
    }
    ffi::AAUDIO_CALLBACK_RESULT_CONTINUE as i32
}

unsafe extern "C" fn stream_failed(_: *mut ffi::AAudioStream, user: *mut c_void, error: ffi::aaudio_result_t) {
    let failed = &(*user.cast::<Callbacks>()).failed;
    failed(&describe(error));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_writes_keep_complete_stereo_frames_in_order() {
        let mut direct = Direct::new();
        direct.samples[..6].copy_from_slice(&[1., 2., 3., 4., 5., 6.]);
        direct.pending = 6;
        direct.consume(0);
        assert_eq!(direct.pending, 6);
        direct.consume(1);
        assert_eq!(&direct.samples[..direct.pending], &[3., 4., 5., 6.]);
        direct.consume(2);
        assert_eq!(direct.pending, 0);
    }

    #[test]
    fn late_write_covers_the_deficit_before_the_packet() {
        let player = Player::patient();
        let mut direct = Direct::new();
        direct.steady = 50;
        player.push(lumen_kit::sound::Layout::Stereo, &[0xf8, 0xff, 0xfe]);
        direct.prepare(&player, 0, -480, 28);
        let padding = 480 + 8 * RATE as usize / 1000;
        assert_eq!(direct.pending, (padding + BLOCK_FRAMES) * CHANNELS);
        assert_eq!(direct.extra_ms, 28);
        direct.consume(padding);
        assert_eq!(direct.pending, BLOCK_FRAMES * CHANNELS);
    }

    #[test]
    fn an_underrun_reported_one_write_late_does_not_interrupt_the_next_packet() {
        let mut encoder = lumen_kit::sound::Encoder::new(lumen_kit::sound::Layout::Stereo, 128_000).unwrap();
        let packet = encoder.encode(&[7000; BLOCK_FRAMES * CHANNELS]).unwrap();
        for first_count in [0, 1] {
            let player = Player::patient();
            let mut direct = Direct::new();
            direct.steady = 50;
            player.push(lumen_kit::sound::Layout::Stereo, &packet);
            direct.prepare(&player, first_count, -480, 28);
            assert_eq!(direct.pending, (480 + 8 * RATE as usize / 1000 + BLOCK_FRAMES) * CHANNELS);
            direct.consume(direct.pending / CHANNELS);
            player.push(lumen_kit::sound::Layout::Stereo, &packet);
            direct.prepare(&player, 1, 960, 0);
            assert_eq!(direct.pending, BLOCK_FRAMES * CHANNELS, "extra silence in the next packet");
            assert!(direct.samples[..direct.pending].iter().any(|sample| sample.abs() > 0.001));
        }
    }

    #[test]
    fn continuous_underruns_trigger_buffered_playback() {
        let player = Player::patient();
        let mut direct = Direct::new();
        for count in 1..=10 {
            direct.prepare(&player, count, 0, 0);
            direct.consume(direct.pending / CHANNELS);
        }
        assert!(direct.needs_reserve());
    }

    #[test]
    fn isolated_late_packets_do_not_force_an_output_restart() {
        let player = Player::patient();
        let mut direct = Direct::new();
        for gap in 1..=5 {
            for _ in 0..60 {
                direct.prepare(&player, gap - 1, BLOCK_FRAMES as i64, 0);
            }
            direct.prepare(&player, gap, 0, 32);
            let frames = direct.pending / CHANNELS;
            direct.consume(frames);
            assert!(!direct.needs_reserve());
        }
        for gap in 6..=10 {
            direct.prepare(&player, gap - 1, BLOCK_FRAMES as i64, 0);
            direct.prepare(&player, gap, 0, 32);
        }
        assert!(direct.needs_reserve());
    }

    #[test]
    fn underruns_count_once_per_gap_and_headroom_recovers() {
        let player = Player::patient();
        let mut direct = Direct::new();
        direct.prepare(&player, 0, 0, 0);
        direct.prepare(&player, 12, 0, 0);
        assert_eq!(direct.extra_ms, 8);
        direct.prepare(&player, 16, 0, 0);
        assert_eq!(direct.extra_ms, 8);
        for _ in 0..30 * RATE as usize / BLOCK_FRAMES {
            direct.prepare(&player, 16, 480, 0);
        }
        assert_eq!(direct.extra_ms, 4);
    }
}
