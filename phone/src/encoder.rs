//! The screen's H.264 encoder: Android's MediaCodec, fed by a surface the screen is mirrored into, and drained on
//! a thread of its own into a broadcast every viewer listens to.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ndk::media::media_codec::{DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;
use tokio::sync::broadcast;

use crate::peer::Frame;

const MIME: &str = "video/avc";
/// MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface.
const COLOR_FORMAT_SURFACE: i32 = 0x7F00_0789;
const BITRATE_MODE_CBR: i32 = 2;
const PROFILE_HIGH: i32 = 8;
const LEVEL_4_2: i32 = 0x2000;
const FLAG_KEY_FRAME: u32 = 1;
const FLAG_CODEC_CONFIG: u32 = 2;
const FLAG_END_OF_STREAM: u32 = 4;

/// MediaCodec's NDK object may be used from several threads at once (one drains output while another changes
/// parameters); the crate leaves it neither Send nor Sync only because it can't know that.
struct Codec(MediaCodec);
unsafe impl Send for Codec {}
unsafe impl Sync for Codec {}

pub struct Encoder {
    codec: Arc<Codec>,
    surface: NativeWindow,
    stop: Arc<AtomicBool>,
    /// When the last picture came out.
    last: Arc<Mutex<Instant>>,
    drain: Option<JoinHandle<()>>,
    pub width: u32,
    pub height: u32,
}

impl Encoder {
    pub fn new(width: u32, height: u32, fps: u32, bitrate: u32, frames: broadcast::Sender<Frame>) -> Result<Encoder, String> {
        // Constant bitrate in High profile first, as WebRTC's own encoder asks; then plainer settings for
        // encoders that refuse those.
        let attempts = [(true, true), (true, false), (false, false)];
        let mut last = String::new();
        for (cbr, high) in attempts {
            let codec = MediaCodec::from_encoder_type(MIME).ok_or("this phone has no H.264 encoder")?;
            let format = format(width, height, fps, bitrate, cbr, high);
            match codec.configure(&format, None, MediaCodecDirection::Encoder) {
                Ok(()) => {
                    let surface = codec.create_input_surface().map_err(|error| format!("no input surface: {error}"))?;
                    codec.start().map_err(|error| format!("the encoder did not start: {error}"))?;
                    let name = codec.name().unwrap_or_default();
                    log::info!("Encoding {width}x{height} at {fps} fps, {} kbps with {name} (cbr {cbr}, high {high})", bitrate / 1000);
                    let codec = Arc::new(Codec(codec));
                    let stop = Arc::new(AtomicBool::new(false));
                    let last = Arc::new(Mutex::new(Instant::now()));
                    let drain = {
                        let (codec, stop, last) = (Arc::clone(&codec), Arc::clone(&stop), Arc::clone(&last));
                        std::thread::Builder::new()
                            .name("lumen-encoder".into())
                            .spawn(move || drain(&codec.0, &stop, &last, &frames))
                            .map_err(|error| error.to_string())?
                    };
                    return Ok(Encoder { codec, surface, stop, last, drain: Some(drain), width, height });
                }
                Err(error) => last = error.to_string(),
            }
        }
        Err(format!("the encoder refused {width}x{height}: {last}"))
    }

    /// The surface the screen is mirrored into.
    pub fn surface(&self) -> &NativeWindow {
        &self.surface
    }

    /// How long no picture has come out: the screen stands still.
    pub fn idle(&self) -> Duration {
        self.last.lock().unwrap().elapsed()
    }

    /// Makes the next picture a key frame, which a viewer can start from.
    pub fn request_keyframe(&self) {
        let mut params = MediaFormat::new();
        params.set_i32("request-sync", 0);
        if let Err(error) = self.codec.0.set_parameters(params) {
            log::debug!("Key frame request failed: {error}");
        }
    }

    pub fn set_bitrate(&self, bitrate: u32) {
        let mut params = MediaFormat::new();
        params.set_i32("video-bitrate", bitrate as i32);
        if let Err(error) = self.codec.0.set_parameters(params) {
            log::debug!("Bitrate change failed: {error}");
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(drain) = self.drain.take() {
            let _ = drain.join();
        }
        let _ = self.codec.0.stop();
    }
}

fn format(width: u32, height: u32, fps: u32, bitrate: u32, cbr: bool, high: bool) -> MediaFormat {
    let mut format = MediaFormat::new();
    format.set_str("mime", MIME);
    format.set_i32("width", width as i32);
    format.set_i32("height", height as i32);
    format.set_i32("color-format", COLOR_FORMAT_SURFACE);
    format.set_i32("bitrate", bitrate as i32);
    format.set_i32("frame-rate", fps as i32);
    // Viewers ask for key frames when they need one; a periodic one also mends what loss broke unnoticed.
    format.set_i32("i-frame-interval", 30);
    // A still screen produces no frames: repeat the last one, which also sharpens it. Android stops after a second or so.
    format.set_i64("repeat-previous-frame-after", 100_000);
    format.set_i32("max-bframes", 0);
    // Real time, and as little delay as the encoder can manage. Not prepend-sps-pps-to-idr-frames: Android's own
    // software encoder refuses to start with it, and drain() puts the parameter sets in front anyway.
    format.set_i32("priority", 0);
    format.set_i32("latency", 1);
    if cbr {
        format.set_i32("bitrate-mode", BITRATE_MODE_CBR);
    }
    if high {
        format.set_i32("profile", PROFILE_HIGH);
        format.set_i32("level", LEVEL_4_2);
    }
    format
}

fn drain(codec: &MediaCodec, stop: &AtomicBool, last: &Mutex<Instant>, frames: &broadcast::Sender<Frame>) {
    // Sequence and picture parameter sets, put in front of key frames that lack them.
    let mut config: Vec<u8> = Vec::new();
    let started = Instant::now();
    let mut first = true;
    while !stop.load(Ordering::Relaxed) {
        let buffer = match codec.dequeue_output_buffer(Duration::from_millis(100)) {
            Ok(DequeuedOutputBufferInfoResult::Buffer(buffer)) => buffer,
            Ok(_) => continue,
            Err(error) => {
                log::warn!("Encoder stopped: {error}");
                return;
            }
        };
        let info = *buffer.info();
        let flags = info.flags();
        // The whole buffer comes back; the picture is the part BufferInfo names.
        let whole = buffer.buffer();
        let start = (info.offset().max(0) as usize).min(whole.len());
        let end = (start + info.size().max(0) as usize).min(whole.len());
        let data = whole[start..end].to_vec();
        let _ = codec.release_output_buffer(buffer, false);
        if flags & FLAG_END_OF_STREAM != 0 {
            return;
        }
        if data.is_empty() {
            continue;
        }
        if flags & FLAG_CODEC_CONFIG != 0 {
            config = data;
            continue;
        }
        *last.lock().unwrap() = Instant::now();
        let keyframe = flags & FLAG_KEY_FRAME != 0;
        if first {
            first = false;
            log::info!("First picture after {} ms: {} bytes, key frame {keyframe}", started.elapsed().as_millis(), data.len());
        }
        let data: Arc<[u8]> = if keyframe && !starts_with_sps(&data) && !config.is_empty() {
            [config.as_slice(), data.as_slice()].concat().into()
        } else {
            data.into()
        };
        // No viewer listening is fine: the picture is just dropped.
        let _ = frames.send(Frame { data, keyframe, time_us: info.presentation_time_us().max(0) as u64 });
    }
}

/// Whether the first NAL unit is a sequence parameter set.
fn starts_with_sps(data: &[u8]) -> bool {
    let nal = if data.starts_with(&[0, 0, 0, 1]) {
        data.get(4)
    } else if data.starts_with(&[0, 0, 1]) {
        data.get(3)
    } else {
        None
    };
    nal.is_some_and(|byte| byte & 0x1f == 7)
}
