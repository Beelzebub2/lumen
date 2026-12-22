//! The phone's audio output: one AAudio stream, played the way music is. AAudio is called directly because the ndk
//! crate can't say where the channels of surround sound belong, and Android leaves out channels it can't place.

use std::ffi::{c_void, CStr};
use std::sync::OnceLock;

use ndk_sys as ffi;

type Fill = Box<dyn FnMut(&mut [f32]) + Send>;
type Failed = Box<dyn Fn(&str) + Send + Sync>;

/// What to play, and how much of it Android takes at a time.
pub struct Wanted {
    /// 2, 6 (5.1) or 8 (7.1), in the order of `lumen_kit::sound::Frame`.
    pub channels: usize,
    pub rate: u32,
    /// Frames for each call of `fill`.
    pub block: usize,
    /// Frames that wait in Android's own buffer.
    pub buffer: usize,
}

struct Callbacks {
    channels: usize,
    /// Only called by AAudio's audio thread.
    fill: Fill,
    /// Called by a thread of its own when the stream breaks.
    failed: Failed,
}

/// Dropping it closes the stream.
pub struct AudioOut {
    stream: *mut ffi::AAudioStream,
    callbacks: *mut Callbacks,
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
            let placed = place_channels(builder, wanted.channels);
            ffi::AAudioStreamBuilder_setDirection(builder, ffi::AAUDIO_DIRECTION_OUTPUT as i32);
            ffi::AAudioStreamBuilder_setFormat(builder, ffi::AAUDIO_FORMAT_PCM_FLOAT as i32);
            ffi::AAudioStreamBuilder_setSampleRate(builder, wanted.rate as i32);
            ffi::AAudioStreamBuilder_setSharingMode(builder, ffi::AAUDIO_SHARING_MODE_SHARED as i32);
            // The way music plays, so the phone's own sound effects apply, such as its equalizer and spatial audio.
            // Low latency goes around them; it would save about 0.2 s of delay (measured on a Galaxy A7).
            ffi::AAudioStreamBuilder_setPerformanceMode(builder, ffi::AAUDIO_PERFORMANCE_MODE_NONE as i32);
            ffi::AAudioStreamBuilder_setUsage(builder, ffi::AAUDIO_USAGE_MEDIA as i32);
            ffi::AAudioStreamBuilder_setContentType(builder, ffi::AAUDIO_CONTENT_TYPE_MUSIC as i32);
            // Sharing the phone's screen sends its sound too: the PC must not hear itself back.
            ffi::AAudioStreamBuilder_setAllowedCapturePolicy(builder, ffi::AAUDIO_ALLOW_CAPTURE_BY_NONE as i32);
            // Left to itself, Android takes up to 80 ms at once.
            ffi::AAudioStreamBuilder_setFramesPerDataCallback(builder, wanted.block as i32);
            let callbacks = Box::into_raw(Box::new(Callbacks { channels: wanted.channels, fill, failed }));
            ffi::AAudioStreamBuilder_setDataCallback(builder, Some(fill_buffer), callbacks.cast());
            ffi::AAudioStreamBuilder_setErrorCallback(builder, Some(stream_failed), callbacks.cast());
            let mut stream = std::ptr::null_mut();
            let opened = placed.and_then(|()| check(ffi::AAudioStreamBuilder_openStream(builder, &mut stream)));
            ffi::AAudioStreamBuilder_delete(builder);
            if let Err(error) = opened {
                drop(Box::from_raw(callbacks));
                return Err(error);
            }
            let out = AudioOut { stream, callbacks };
            ffi::AAudioStream_setBufferSizeInFrames(stream, wanted.buffer as i32);
            out.resume()?;
            let (rate, buffered) = (ffi::AAudioStream_getSampleRate(stream), ffi::AAudioStream_getBufferSizeInFrames(stream));
            log::info!("Playing {} channels at {rate} Hz, {buffered} frames buffered", wanted.channels);
            Ok(out)
        }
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
            drop(Box::from_raw(self.callbacks));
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
    if result >= 0 { Ok(()) } else { Err(describe(result)) }
}

fn describe(result: ffi::aaudio_result_t) -> String {
    // SAFETY: AAudio returns a constant text for any number.
    let text = unsafe { ffi::AAudio_convertResultToText(result) };
    if text.is_null() { result.to_string() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() }
}

unsafe extern "C" fn fill_buffer(_: *mut ffi::AAudioStream, user: *mut c_void, data: *mut c_void, frames: i32) -> i32 {
    let callbacks = user.cast::<Callbacks>();
    // SAFETY: AAudio hands over a buffer of `frames` frames in the format asked for.
    let out = std::slice::from_raw_parts_mut(data.cast::<f32>(), frames.max(0) as usize * (*callbacks).channels);
    let fill = &mut (*callbacks).fill;
    fill(out);
    ffi::AAUDIO_CALLBACK_RESULT_CONTINUE as i32
}

unsafe extern "C" fn stream_failed(_: *mut ffi::AAudioStream, user: *mut c_void, error: ffi::aaudio_result_t) {
    let failed = &(*user.cast::<Callbacks>()).failed;
    failed(&describe(error));
}
