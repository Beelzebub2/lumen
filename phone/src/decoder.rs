//! Android's H.264 decoder drawing a PC's screen on a surface, for `present` and `desk`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ndk::media::media_codec::{DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;

const MIME: &str = "video/avc";
/// Room for one encoded picture: a key frame of a 4K screen stays well below this.
const MAX_INPUT: i32 = 4 * 1024 * 1024;

/// Decodes on a thread of its own; dropping it waits until that thread is done with the surface.
pub struct Decoder {
    pictures: mpsc::SyncSender<Arc<[u8]>>,
    stop: Arc<AtomicBool>,
    /// It has to start, or start over, from a key frame.
    wants: Arc<AtomicBool>,
    /// Drop corrupted delta frames until the next keyframe arrives.
    drop_until_keyframe: AtomicBool,
    thread: Option<JoinHandle<()>>,
}

/// The window belongs to one thread at a time; the crate leaves it unmarked.
struct Window(NativeWindow);
unsafe impl Send for Window {}

impl Decoder {
    /// Draws on `window`. `sized` hears how large the pictures are, once and whenever that changes, and `failed` that this
    /// phone can't show them; both on the decoder's own thread.
    pub fn start(window: NativeWindow, sized: impl Fn(i32, i32) + Send + 'static, failed: impl FnOnce() + Send + 'static) -> Option<Decoder> {
        let (pictures, incoming) = mpsc::sync_channel(4);
        let stop = Arc::new(AtomicBool::new(false));
        let window = Window(window);
        let wants = Arc::new(AtomicBool::new(false));
        let (stopping, wanting) = (Arc::clone(&stop), Arc::clone(&wants));
        let thread = std::thread::Builder::new().name("lumen-decoder".into()).spawn(move || {
            let window = window;
            if let Err(error) = decode(&window.0, &incoming, &stopping, &wanting, &sized) {
                log::warn!("The PC's screen can't be shown: {error}");
                failed();
            }
        });
        Some(Decoder { pictures, stop, wants, drop_until_keyframe: AtomicBool::new(true), thread: Some(thread.ok()?) })
    }

    /// One encoded picture. `whole` is false when pictures before it were lost.
    pub fn picture(&self, data: Arc<[u8]>, whole: bool) {
        let keyframe = is_keyframe(&data);
        if !whole && !keyframe {
            self.drop_until_keyframe.store(true, Ordering::Relaxed);
            self.wants.store(true, Ordering::Relaxed);
            return;
        }
        if self.drop_until_keyframe.load(Ordering::Relaxed) {
            if !keyframe {
                self.wants.store(true, Ordering::Relaxed);
                return;
            }
            self.drop_until_keyframe.store(false, Ordering::Relaxed);
        }
        // A decoder that is far behind goes on from the next key frame.
        if self.pictures.try_send(data).is_err() {
            self.drop_until_keyframe.store(true, Ordering::Relaxed);
            self.wants.store(true, Ordering::Relaxed);
        }
    }

    /// Whether to ask for a key frame now.
    pub fn wants_keyframe(&self) -> bool {
        self.wants.swap(false, Ordering::Relaxed)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn decode(window: &NativeWindow, incoming: &mpsc::Receiver<Arc<[u8]>>, stop: &AtomicBool, wants: &AtomicBool, sized: &impl Fn(i32, i32)) -> Result<(), String> {
    // Some decoders, such as the Galaxy A7's, refuse to start when asked for low latency.
    let codec = match configured(window, true) {
        Ok(codec) => codec,
        Err(_) => configured(window, false)?,
    };
    codec.start().map_err(|error| error.to_string())?;
    wants.store(true, Ordering::Relaxed);
    let result = run(&codec, incoming, stop, wants, sized);
    let _ = codec.stop();
    result
}

fn configured(window: &NativeWindow, low_latency: bool) -> Result<MediaCodec, String> {
    let codec = MediaCodec::from_decoder_type(MIME).ok_or("this phone has no H.264 decoder")?;
    let mut format = MediaFormat::new();
    format.set_str("mime", MIME);
    // Only a first guess: the stream says its real size, and the decoder follows it.
    format.set_i32("width", 1920);
    format.set_i32("height", 1080);
    format.set_i32("max-input-size", MAX_INPUT);
    format.set_i32("priority", 0);
    if low_latency {
        format.set_i32("low-latency", 1);
        format.set_i32("operating-rate", 120);
    }
    codec.configure(&format, Some(window), MediaCodecDirection::Decoder).map_err(|error| error.to_string())?;
    Ok(codec)
}

fn run(codec: &MediaCodec, incoming: &mpsc::Receiver<Arc<[u8]>>, stop: &AtomicBool, wants: &AtomicBool, sized: &impl Fn(i32, i32)) -> Result<(), String> {
    let mut started = false;
    let start = Instant::now();
    let mut in_flight = 0usize;
    let mut idle_polls = 0u32;
    let mut waiting: Option<Arc<[u8]>> = None;
    while !stop.load(Ordering::Relaxed) {
        let mut queued = false;
        if waiting.is_none() {
            waiting = if in_flight == 0 {
                match incoming.recv_timeout(Duration::from_millis(50)) {
                    Ok(data) => Some(data),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
            } else {
                match incoming.try_recv() {
                    Ok(data) => Some(data),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            };
        }
        if let Some(data) = waiting.take() {
            started = started || has_parameters(&data);
            if started {
                match codec.dequeue_input_buffer(Duration::from_millis(if in_flight > 0 { 1 } else { 4 })).map_err(|error| error.to_string())? {
                    DequeuedInputBufferResult::Buffer(mut buffer) => {
                        let room = buffer.buffer_mut();
                        if data.len() > room.len() {
                            // Never queue an empty buffer; release it back by requesting a fresh keyframe.
                            let _ = codec.queue_input_buffer(buffer, 0, 0, start.elapsed().as_micros() as u64, 0);
                            wants.store(true, Ordering::Relaxed);
                        } else {
                            let size = data.len();
                            // SAFETY: `size <= data.len()` and `size <= room.len()`, non-overlapping buffers.
                            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), room.as_mut_ptr() as *mut u8, size) };
                            let time_us = start.elapsed().as_micros() as u64;
                            codec.queue_input_buffer(buffer, 0, size, time_us, 0).map_err(|error| error.to_string())?;
                            in_flight += 1;
                            idle_polls = 0;
                            queued = true;
                        }
                    }
                    DequeuedInputBufferResult::TryAgainLater => waiting = Some(data),
                }
            }
        }
        let mut wait_out = if in_flight > 0 { Duration::from_millis(1) } else { Duration::ZERO };
        let mut got_output = false;
        loop {
            match codec.dequeue_output_buffer(wait_out).map_err(|error| error.to_string())? {
                DequeuedOutputBufferInfoResult::Buffer(buffer) => {
                    in_flight = in_flight.saturating_sub(1);
                    idle_polls = 0;
                    got_output = true;
                    codec.release_output_buffer(buffer, true).map_err(|error| error.to_string())?;
                    wait_out = Duration::ZERO;
                }
                DequeuedOutputBufferInfoResult::OutputFormatChanged => {
                    let (width, height) = size(&codec.output_format());
                    log::info!("The PC's screen is {width}x{height}");
                    sized(width, height);
                    wait_out = Duration::ZERO;
                }
                DequeuedOutputBufferInfoResult::OutputBuffersChanged => {
                    wait_out = Duration::ZERO;
                }
                DequeuedOutputBufferInfoResult::TryAgainLater => break,
            }
        }
        // Reset stuck in_flight after ~15 ms idle so the decoder returns to blocking waits instead of spinning.
        if in_flight > 0 && !queued && !got_output {
            idle_polls += 1;
            if idle_polls >= 15 {
                in_flight = 0;
                idle_polls = 0;
            }
        }
    }
    Ok(())
}

/// The visible part's size: decoders pad pictures to a multiple of 16.
fn size(format: &MediaFormat) -> (i32, i32) {
    // The NDK gives it as one rectangle, under a name of its own.
    if let Some((left, top, right, bottom)) = format.rect("crop") {
        return (right - left + 1, bottom - top + 1);
    }
    let side = |low: &str, high: &str, full: &str| match (format.i32(low), format.i32(high)) {
        (Some(low), Some(high)) if high > low => high - low + 1,
        _ => format.i32(full).unwrap_or(0),
    };
    (side("crop-left", "crop-right", "width"), side("crop-top", "crop-bottom", "height"))
}

/// Whether the picture carries a sequence parameter set, which a decoder needs first.
fn has_parameters(data: &[u8]) -> bool {
    data.windows(4).any(|bytes| bytes[..3] == [0, 0, 1] && bytes[3] & 0x1f == 7)
}

/// Whether the picture is a keyframe (IDR slice or SPS).
fn is_keyframe(data: &[u8]) -> bool {
    data.windows(4).any(|bytes| bytes[..3] == [0, 0, 1] && matches!(bytes[3] & 0x1f, 5 | 7))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_keyframes_and_parameters() {
        let sps_idr = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x65, 2];
        let idr_only = [0, 0, 1, 0x65, 9];
        let p_frame = [0, 0, 0, 1, 0x41, 9];
        assert!(has_parameters(&sps_idr) && is_keyframe(&sps_idr));
        assert!(!has_parameters(&idr_only) && is_keyframe(&idr_only));
        assert!(!has_parameters(&p_frame) && !is_keyframe(&p_frame));
    }
}
