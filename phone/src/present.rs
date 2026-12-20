//! A PC's screen on this phone. The viewer sends it as H.264 on the video slot the phone's offer keeps for it;
//! Android's decoder draws it on PresentActivity's surface. One PC at a time.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use jni::objects::{JClass, JObject, JValue};
use jni::JNIEnv;
use ndk::media::media_codec::{DequeuedInputBufferResult, DequeuedOutputBufferInfoResult, MediaCodec, MediaCodecDirection};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;
use serde_json::json;

use crate::core::{self, Core, ToViewer};
use crate::jvm;

const MIME: &str = "video/avc";
/// How a PC that gave no name is called.
const UNNAMED: &str = "your PC";
const MAX_NAME: usize = 40;
/// Room for one encoded picture: a key frame of a 4K screen stays well below this.
const MAX_INPUT: i32 = 4 * 1024 * 1024;

struct Presenting {
    viewer: u64,
    decoder: Option<Decoder>,
}

static PRESENTING: Mutex<Option<Presenting>> = Mutex::new(None);
/// The decoder has to start, or start over, from a key frame.
static WANTS_KEYFRAME: AtomicBool = AtomicBool::new(false);

/// A viewer starts showing its screen. False when another one already does.
pub fn start(core: &Core, viewer: u64, source: &str) -> bool {
    {
        let mut presenting = PRESENTING.lock().unwrap();
        if presenting.as_ref().is_some_and(|presenting| presenting.viewer != viewer) {
            return false;
        }
        if presenting.is_none() {
            *presenting = Some(Presenting { viewer, decoder: None });
        }
    }
    let name: String = source.trim().chars().filter(|char| !char.is_control()).take(MAX_NAME).collect();
    let name = if name.is_empty() { UNNAMED.to_string() } else { name };
    log::info!("{name} shows its screen here");
    core.change(|state| state.presenting = Some(name.clone()));
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let name = env.new_string(&name)?;
        env.call_static_method(class, "presentStarted", "(Ljava/lang/String;)V", &[JValue::Object(&name)])?;
        Ok(())
    });
    true
}

/// The viewer stopped showing its screen, or left.
pub fn stop(core: &Core, viewer: u64) {
    let ended = {
        let mut presenting = PRESENTING.lock().unwrap();
        match presenting.as_ref() {
            Some(current) if current.viewer == viewer => presenting.take(),
            _ => return,
        }
    };
    // Waits for the decoder to let go of the surface before the screen showing it closes.
    drop(ended);
    core.change(|state| state.presenting = None);
    jvm::call("presentEnded", "()V", &[]);
}

/// Ends it from this side, and tells the PC.
fn dismiss(core: &Core) {
    let Some(viewer) = PRESENTING.lock().unwrap().as_ref().map(|presenting| presenting.viewer) else { return };
    let _ = core.to_viewer.send((viewer, ToViewer::Signal(json!({ "type": "present", "on": false }))));
    stop(core, viewer);
}

/// One encoded picture from the viewer. `whole` is false when pictures before it were lost.
pub fn picture(viewer: u64, data: Arc<[u8]>, whole: bool) {
    let presenting = PRESENTING.lock().unwrap();
    let Some(decoder) = presenting.as_ref().filter(|presenting| presenting.viewer == viewer).and_then(|presenting| presenting.decoder.as_ref()) else {
        return;
    };
    if !whole {
        WANTS_KEYFRAME.store(true, Ordering::Relaxed);
    }
    if decoder.pictures.try_send(data).is_err() {
        // The decoder is far behind: it goes on from the next key frame.
        WANTS_KEYFRAME.store(true, Ordering::Relaxed);
    }
}

/// Whether the viewer should be asked for a key frame now.
pub fn wants_keyframe(viewer: u64) -> bool {
    WANTS_KEYFRAME.load(Ordering::Relaxed)
        && PRESENTING.lock().unwrap().as_ref().is_some_and(|presenting| presenting.viewer == viewer)
        && WANTS_KEYFRAME.swap(false, Ordering::Relaxed)
}

/// Decodes on a thread of its own; dropping it waits until that thread is done with the surface.
struct Decoder {
    pictures: mpsc::SyncSender<Arc<[u8]>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// The window belongs to one thread at a time; the crate leaves it unmarked.
struct Window(NativeWindow);
unsafe impl Send for Window {}

impl Decoder {
    fn start(window: NativeWindow) -> Option<Decoder> {
        let (pictures, incoming) = mpsc::sync_channel(30);
        let stop = Arc::new(AtomicBool::new(false));
        let window = Window(window);
        let stopping = Arc::clone(&stop);
        let thread = std::thread::Builder::new().name("lumen-present".into()).spawn(move || {
            let window = window;
            if let Err(error) = decode(&window.0, &incoming, &stopping) {
                log::warn!("The PC's screen can't be shown: {error}");
                // Not from this thread: closing waits for it to end.
                if let Some(core) = core::get() {
                    core.runtime.spawn_blocking(move || dismiss(core));
                }
            }
        });
        Some(Decoder { pictures, stop, thread: Some(thread.ok()?) })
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

fn decode(window: &NativeWindow, incoming: &mpsc::Receiver<Arc<[u8]>>, stop: &AtomicBool) -> Result<(), String> {
    // Some decoders, such as the Galaxy A7's, refuse to start when asked for low latency.
    let codec = match configured(window, true) {
        Ok(codec) => codec,
        Err(_) => configured(window, false)?,
    };
    codec.start().map_err(|error| error.to_string())?;
    WANTS_KEYFRAME.store(true, Ordering::Relaxed);
    let result = run(&codec, incoming, stop);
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
    }
    codec.configure(&format, Some(window), MediaCodecDirection::Decoder).map_err(|error| error.to_string())?;
    Ok(codec)
}

fn run(codec: &MediaCodec, incoming: &mpsc::Receiver<Arc<[u8]>>, stop: &AtomicBool) -> Result<(), String> {
    let mut started = false;
    let mut time_us = 0u64;
    let mut waiting: Option<Arc<[u8]>> = None;
    while !stop.load(Ordering::Relaxed) {
        if waiting.is_none() {
            waiting = match incoming.recv_timeout(Duration::from_millis(4)) {
                Ok(data) => Some(data),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
        }
        if let Some(data) = waiting.take() {
            started = started || has_parameters(&data);
            if started {
                match codec.dequeue_input_buffer(Duration::from_millis(4)).map_err(|error| error.to_string())? {
                    DequeuedInputBufferResult::Buffer(mut buffer) => {
                        let room = buffer.buffer_mut();
                        let size = if data.len() <= room.len() { data.len() } else { 0 };
                        for (to, from) in room.iter_mut().zip(&data[..size]) {
                            to.write(*from);
                        }
                        // Shown as soon as they are decoded; the time only has to grow.
                        time_us += 1_000;
                        codec.queue_input_buffer(buffer, 0, size, time_us, 0).map_err(|error| error.to_string())?;
                    }
                    DequeuedInputBufferResult::TryAgainLater => waiting = Some(data),
                }
            }
        }
        loop {
            match codec.dequeue_output_buffer(Duration::ZERO).map_err(|error| error.to_string())? {
                DequeuedOutputBufferInfoResult::Buffer(buffer) => {
                    codec.release_output_buffer(buffer, true).map_err(|error| error.to_string())?;
                }
                DequeuedOutputBufferInfoResult::OutputFormatChanged => {
                    let (width, height) = size(&codec.output_format());
                    log::info!("The PC's screen is {width}x{height}");
                    jvm::call("presentSized", "(II)V", &[JValue::Int(width), JValue::Int(height)]);
                }
                DequeuedOutputBufferInfoResult::OutputBuffersChanged => {}
                DequeuedOutputBufferInfoResult::TryAgainLater => break,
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

/// PresentActivity's surface is there to draw on, or about to go: then this returns once nothing uses it.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_presentSurface(env: JNIEnv, _class: JClass, surface: JObject) {
    let window = if surface.is_null() {
        None
    } else {
        // SAFETY: env and surface are the valid ones Java passed to this call.
        unsafe { NativeWindow::from_surface(env.get_raw() as _, surface.as_raw() as _) }
    };
    let mut presenting = PRESENTING.lock().unwrap();
    let Some(presenting) = presenting.as_mut() else { return };
    presenting.decoder = None;
    presenting.decoder = window.and_then(Decoder::start);
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_presentStop(_env: JNIEnv, _class: JClass) {
    if let Some(core) = core::get() {
        dismiss(core);
    }
}
