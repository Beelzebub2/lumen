//! The phone's sound for viewers: 20 ms blocks of 48 kHz stereo from Java's SoundCapture, encoded to Opus
//! here and broadcast to every viewer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use jni::objects::{JByteBuffer, JClass};
use jni::JNIEnv;

use crate::core;
use crate::jvm;

pub const RATE: u32 = 48_000;
const CHANNELS: usize = 2;
const BLOCK_FRAMES: usize = RATE as usize / 50;
/// Stereo music at what the viewer page asks for.
const BITRATE: i32 = 128_000;

/// 20 ms of Opus and when it starts, in 48 kHz samples.
#[derive(Clone, Debug)]
pub struct Packet {
    pub data: Arc<[u8]>,
    pub time: u64,
}

struct Encoder {
    state: *mut unsafe_libopus::OpusEncoder,
    time: u64,
}

// The encoder is only ever used behind the mutex below.
unsafe impl Send for Encoder {}

impl Encoder {
    fn new() -> Option<Encoder> {
        let mut error = 0;
        let state = unsafe { unsafe_libopus::opus_encoder_create(RATE as i32, CHANNELS as i32, unsafe_libopus::OPUS_APPLICATION_AUDIO, &mut error) };
        if state.is_null() || error != 0 {
            log::warn!("No Opus encoder: {error}");
            return None;
        }
        unsafe { unsafe_libopus::opus_encoder_ctl!(state, unsafe_libopus::OPUS_SET_BITRATE_REQUEST, BITRATE) };
        Some(Encoder { state, time: 0 })
    }

    fn encode(&mut self, pcm: &[i16]) -> Option<Packet> {
        let mut out = [0u8; 1500];
        let size = unsafe { unsafe_libopus::opus_encode(self.state, pcm.as_ptr(), BLOCK_FRAMES as i32, out.as_mut_ptr(), out.len() as i32) };
        let time = self.time;
        self.time += BLOCK_FRAMES as u64;
        (size > 0).then(|| Packet { data: out[..size as usize].into(), time })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { unsafe_libopus::opus_encoder_destroy(self.state) };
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
