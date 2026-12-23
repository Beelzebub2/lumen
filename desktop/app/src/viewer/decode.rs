//! Decodes one connection's video on a thread of its own and keeps only the newest picture for the window.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::gfx::video::Frame;
use crate::gfx::Gpu;
use crate::media::h264::Decoder;
use crate::net::session::{Command, VideoFrame};

/// The newest decoded picture, waiting for the window to draw it.
pub struct Picture {
    pub frame: Frame,
    pub arrived: Instant,
    pub generation: u64,
    /// Not drawn yet.
    pub fresh: bool,
}

#[derive(Default)]
pub struct Counters {
    pub decoded: AtomicU64,
    /// Decoded but replaced by a newer picture before the window drew it.
    pub replaced: AtomicU64,
    pub on_gpu: AtomicBool,
}

pub fn spawn(
    gpu: Arc<Gpu>,
    frames: Receiver<VideoFrame>,
    latest: Arc<Mutex<Option<Picture>>>,
    generation: u64,
    counters: Arc<Counters>,
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    wake: impl Fn() + Send + 'static,
) {
    let spawned = std::thread::Builder::new().name("lumen-decode".into()).spawn(move || {
        #[cfg(windows)]
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let mut decoder = match Decoder::new(gpu) {
            Ok(decoder) => decoder,
            Err(error) => {
                log::error!("No H.264 decoder: {error}");
                return;
            }
        };
        counters.on_gpu.store(decoder.on_gpu(), Ordering::Relaxed);
        let mut waiting = true;
        while let Ok(frame) = frames.recv() {
            if !frame.contiguous && !frame.keyframe {
                // A gap in the stream: the next pictures would be broken until a keyframe comes.
                waiting = true;
                let _ = commands.send(Command::Keyframe);
            }
            if waiting && !frame.keyframe {
                continue;
            }
            waiting = false;
            match decoder.decode(&frame.data, frame.time_100ns) {
                Ok(pictures) => {
                    for picture in pictures {
                        counters.decoded.fetch_add(1, Ordering::Relaxed);
                        let mut slot = latest.lock().unwrap();
                        if slot.as_ref().is_some_and(|old| old.fresh && old.generation == generation) {
                            counters.replaced.fetch_add(1, Ordering::Relaxed);
                        }
                        *slot = Some(Picture { frame: picture, arrived: frame.arrived, generation, fresh: true });
                        drop(slot);
                        wake();
                    }
                    counters.on_gpu.store(decoder.on_gpu(), Ordering::Relaxed);
                }
                Err(error) => {
                    log::warn!("Decoding failed: {error}");
                    waiting = true;
                    let _ = commands.send(Command::Keyframe);
                }
            }
        }
    });
    if let Err(error) = spawned {
        log::error!("No decoder thread: {error}");
    }
}
