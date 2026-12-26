//! Shows this PC on the phone: a screen or window the user picks, or the screen the phone asked for, is captured, encoded
//! to H.264 on the graphics card, and sent on the video slot the phone offered for it.

pub mod capture;
pub mod encode;
pub mod limits;
pub mod screens;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::gfx::Gpu;
use capture::{Capture, Item};
use encode::{Converter, Encoder, Input};
use limits::Quality;

/// Why showing this PC did not start: words for the user, and the details for the log.
pub struct Failure {
    pub message: &'static str,
    pub detail: String,
}

fn capture_failed(error: impl ToString) -> Failure {
    Failure { message: "Could not capture this PC", detail: error.to_string() }
}

fn send_failed(error: impl ToString) -> Failure {
    Failure { message: "Could not send this PC to the phone", detail: error.to_string() }
}

pub struct Presenter {
    _capture: Capture,
    stop: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    bitrate: Arc<AtomicU32>,
    closed: Arc<AtomicBool>,
    /// A whole screen is being shown, which includes Lumen's own window.
    pub covering: bool,
    pub name: String,
    pub started: std::time::Instant,
}

impl Presenter {
    /// Starts sending `item`: `picture` gets each encoded one (H.264, Annex B) with its time on a 90 kHz clock, and is
    /// false once nobody takes them any more. `wake` runs when the captured window closes.
    pub fn start(
        gpu: &Arc<Gpu>,
        item: Item,
        quality: Quality,
        picture: impl Fn(Arc<[u8]>, u64) -> bool + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Presenter, Failure> {
        let size = item.Size().map_err(capture_failed)?;
        let picture_size = quality.encode_size(size.Width.max(2) as u32, size.Height.max(2) as u32);
        let converter = Converter::new(Arc::clone(gpu), picture_size).map_err(send_failed)?;
        let textures = converter.textures();
        let encoder = Encoder::new(gpu, picture_size, &quality).map_err(|error| send_failed(format!("no H.264 encoder: {error}")))?;
        let (inputs, queue) = sync_channel::<Input>(quality.fps as usize);
        let keyframe = Arc::new(AtomicBool::new(true));
        let bitrate = Arc::new(AtomicU32::new(quality.bitrate));
        let closed = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let (wanted, rate) = (Arc::clone(&keyframe), Arc::clone(&bitrate));
        let stopped = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("present encoder".into())
            .spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                }
                encoder.run(
                    textures,
                    queue,
                    &stopped,
                    || wanted.swap(false, Ordering::Relaxed),
                    || rate.load(Ordering::Relaxed),
                    |output| {
                        let rtp_time = (output.time.as_secs_f64() * 90_000.0) as u64;
                        let _ = picture(output.data.into(), rtp_time);
                    },
                );
                log::info!("Stopped encoding this PC");
            })
            .map_err(send_failed)?;

        // Pictures come as fast as the screen changes; the phone gets fewer.
        let converter = Mutex::new(converter);
        let mut last: Option<Duration> = None;
        let mut first: Option<Duration> = None;
        let every = quality.every();
        let gone = Arc::clone(&closed);
        let wake = Arc::new(wake);
        let covering = capture::is_screen(&item) || cfg!(debug_assertions) && std::env::var_os("LUMEN_PRESENT_COVER").is_some();
        let name = capture::name(&item);
        let capture = Capture::start(
            gpu,
            item,
            move |picture| {
                if last.is_some_and(|at| picture.time < at + every) {
                    return;
                }
                last = Some(picture.time);
                let start = *first.get_or_insert(picture.time);
                match converter.lock().unwrap().convert(picture.texture, picture.size) {
                    Ok(index) => {
                        let _ = inputs.try_send(Input { index, time: picture.time.saturating_sub(start) });
                    }
                    Err(error) => log::warn!("Could not convert a captured picture: {error}"),
                }
            },
            move || {
                gone.store(true, Ordering::Relaxed);
                wake();
            },
        );
        let capture = match capture {
            Ok(capture) => capture,
            Err(error) => {
                stop.store(true, Ordering::Relaxed);
                return Err(capture_failed(error));
            }
        };
        log::info!("Showing {} on the phone at {}x{}", if covering { "a screen" } else { "a window" }, picture_size.0, picture_size.1);
        Ok(Presenter { _capture: capture, stop, keyframe, bitrate, closed, covering, name, started: std::time::Instant::now() })
    }

    /// The phone lost a picture and asked for a key frame.
    pub fn request_keyframe(&self) {
        self.keyframe.store(true, Ordering::Relaxed);
    }

    /// Encodes at this many bits per second from now on.
    pub fn set_bitrate(&self, bitrate: u32) {
        self.bitrate.store(bitrate, Ordering::Relaxed);
    }

    /// The captured window or screen went away.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
