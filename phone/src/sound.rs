//! The phone's sound for viewers: 20 ms blocks of 48 kHz stereo from Java's SoundCapture, encoded to Opus
//! here and broadcast to every viewer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use jni::objects::{JByteBuffer, JClass};
use jni::JNIEnv;
use lumen_kit::sound::{Layout, BLOCK_FRAMES, CHANNELS};

use crate::core;
use crate::jvm;

/// Bits per second, beside the picture.
const BITRATE: i32 = 128_000;

/// 20 ms of Opus and when it starts, in 48 kHz samples.
#[derive(Clone, Debug)]
pub struct Packet {
    pub data: Arc<[u8]>,
    pub time: u64,
}

struct Encoder {
    opus: lumen_kit::sound::Encoder,
    time: u64,
}

impl Encoder {
    fn new() -> Option<Encoder> {
        Some(Encoder { opus: lumen_kit::sound::Encoder::new(Layout::Stereo, BITRATE)?, time: 0 })
    }

    fn encode(&mut self, pcm: &[i16]) -> Option<Packet> {
        let data = self.opus.encode(pcm);
        let time = self.time;
        self.time += BLOCK_FRAMES as u64;
        data.map(|data| Packet { data: data.into(), time })
    }
}

static ENCODER: Mutex<Option<Encoder>> = Mutex::new(None);
static ON: AtomicBool = AtomicBool::new(false);

/// Whether the phone's sound is being shared.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Starts capturing the phone's sound, if sharing it is turned on and Android allows it.
pub fn start() {
    let Some(core) = core::get() else { return };
    if !core.store.get().sound {
        return;
    }
    let Some(encoder) = Encoder::new() else { return };
    *ENCODER.lock().unwrap() = Some(encoder);
    let started = jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        env.call_static_method(class, "startSound", "()Z", &[])?.z()
    })
    .unwrap_or(false);
    ON.store(started, Ordering::Relaxed);
    if !started {
        log::info!("The phone's sound can't be captured");
        ENCODER.lock().unwrap().take();
    }
}

pub fn stop() {
    ON.store(false, Ordering::Relaxed);
    jvm::call("stopSound", "()V", &[]);
    ENCODER.lock().unwrap().take();
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_soundBlock(env: JNIEnv, _class: JClass, block: JByteBuffer) {
    let Ok(address) = env.get_direct_buffer_address(&block) else { return };
    let Ok(capacity) = env.get_direct_buffer_capacity(&block) else { return };
    if capacity < BLOCK_FRAMES * CHANNELS * 2 || (address as usize) % 2 != 0 {
        return;
    }
    // SAFETY: Java's direct buffer holds a whole block of 16-bit samples and is not touched until this returns.
    let pcm = unsafe { std::slice::from_raw_parts(address as *const i16, BLOCK_FRAMES * CHANNELS) };
    let packet = ENCODER.lock().unwrap().as_mut().and_then(|encoder| encoder.encode(pcm));
    if let (Some(packet), Some(core)) = (packet, core::get()) {
        let _ = core.sound.send(packet);
    }
}
