//! Sharing the screen, or one app on it: asking Android for it, the encoder at the right size, and keeping both in step
//! with the screen turning or the app changing size. Java's ShareService holds the MediaProjection and reports here
//! through Bridge's natives.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use jni::objects::{JClass, JObject, JString, JValue};
use jni::sys::jboolean;
use jni::JNIEnv;

use crate::core::{self, Core};
use crate::encoder::Encoder;
use crate::jvm;
use crate::rate::Rates;
use crate::sizing;

/// What the encoder was set up with, kept to adapt the bitrate later.
pub struct Plan {
    pub min_bitrate: u32,
    pub max_bitrate: u32,
    pub start_bitrate: u32,
}

struct Capture {
    encoder: Encoder,
    plan: Plan,
    /// The bitrate the encoder was last given.
    bitrate: u32,
    last_keyframe: Option<Instant>,
    /// The size of what is shared, before it is scaled for the encoder.
    shared: (u32, u32),
    /// Made for viewers away from this network.
    away: bool,
}

static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);
/// The rate each viewer can take, in bits per second: the encoder follows the slowest.
static ESTIMATES: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

/// Floor for the bitrate so the picture never collapses to a blurry trickle.
const MIN_FLOOR: u32 = 1_500_000;
/// A software encoder can't keep up with a phone's native resolution or high frame rates.
const SOFTWARE_SHORT_SIDE: u32 = 720;

/// The encoder repeats a picture every 100 ms at first, so after this long the screen stands still.
const STILL: Duration = Duration::from_millis(150);

/// Everyone who watches is away from this network, so the picture is small enough for the internet.
static AWAY: AtomicBool = AtomicBool::new(false);
const AWAY_SHORT_SIDE: u32 = 720;
const AWAY_FPS: u32 = 30;
const AWAY_RATES: Rates = Rates { min: 400_000, start: 2_000_000, max: 8_000_000 };
/// A little less than the relay lets through, which leaves room for sound and for packets sent again.
const RELAYED_MAX: u32 = 3_400_000;

/// The rates for a viewer away from this network, whose packets go through the relay or directly.
pub fn away_rates(relayed: bool) -> Rates {
    Rates { max: if relayed { RELAYED_MAX } else { AWAY_RATES.max }, ..AWAY_RATES }
}

/// Sets the encoder up for who watches now: small and slow only while nobody watches on this network.
pub fn viewers_changed(core: &Core) {
    let viewers = core.state().viewers;
    let away = !viewers.is_empty() && viewers.iter().all(|viewer| viewer.remote);
    if AWAY.swap(away, Ordering::Relaxed) != away && core.sharing() {
        // On Java's main thread, where the screen turning changes the encoder too.
        jvm::call("refreshCapture", "()V", &[]);
    }
}

/// Asks Android to share the screen (the person confirms, and may pick one app). False when Lumen isn't on screen to ask.
pub fn request() -> bool {
    jvm::call_bool("requestCapture", "()Z", &[]).unwrap_or(false)
}

/// Ends sharing; ShareService then reports `captureStopped`.
pub fn stop() {
    jvm::call("stopCapture", "()V", &[]);
}

/// Makes the next picture a key frame, at most a few times a second however many viewers ask.
pub fn request_keyframe() {
    let still = {
        let mut capture = CAPTURE.lock().unwrap();
        let Some(capture) = capture.as_mut() else { return };
        if capture.last_keyframe.is_some_and(|at| at.elapsed() < Duration::from_millis(300)) {
            return;
        }
        capture.last_keyframe = Some(Instant::now());
        capture.encoder.request_keyframe();
        capture.encoder.idle() > STILL
    };
    if still {
        // There would be no next picture until something on the screen moves.
        jvm::call("redrawCapture", "()V", &[]);
    }
}

/// The bitrate range the stream may use, while sharing.
pub fn plan() -> Option<Rates> {
    let capture = CAPTURE.lock().unwrap();
    let plan = &capture.as_ref()?.plan;
    Some(Rates { min: plan.min_bitrate, start: plan.start_bitrate, max: plan.max_bitrate })
}

/// Records the rate a viewer can take (None when it leaves) and sets the encoder to the slowest viewer's.
pub fn estimate(viewer: u64, bps: Option<u64>) {
    let slowest = {
        let mut estimates = ESTIMATES.lock().unwrap();
        match bps {
            Some(bps) => estimates.insert(viewer, bps),
            None => estimates.remove(&viewer),
        };
        estimates.values().min().copied()
    };
    let Some(slowest) = slowest else { return };
    let mut capture = CAPTURE.lock().unwrap();
    let Some(capture) = capture.as_mut() else { return };
    let target = slowest.clamp(capture.plan.min_bitrate as u64, capture.plan.max_bitrate as u64) as u32;
    // Small changes aren't worth disturbing the encoder for.
    if target.abs_diff(capture.bitrate) * 10 > capture.bitrate {
        capture.bitrate = target;
        capture.encoder.set_bitrate(target);
        log::info!("Encoding at {} kbps", target / 1000);
    }
}

/// The size of what is shared and the screen's density.
fn captured() -> Option<(u32, u32, u32)> {
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let array = env.call_static_method(class, "captured", "()[I", &[])?.l()?;
        let mut values = [0i32; 3];
        env.get_int_array_region(jni::objects::JIntArray::from(array), 0, &mut values)?;
        Ok((values[0].max(1) as u32, values[1].max(1) as u32, values[2].max(1) as u32))
    })
}

/// Picks the size, frame rate and bitrate, and starts an encoder for what is shared as it is now.
fn open_encoder(core: &Core, away: bool) -> Result<(Encoder, Plan, (u32, u32, u32)), String> {
    let (width, height, dpi) = captured().ok_or("the screen's size is unknown")?;
    let settings = core.store.get();
    let description = jvm::call_string("encoder", "()Ljava/lang/String;", &[]).ok_or("this phone has no H.264 encoder")?;
    let fields: Vec<&str> = description.split('|').collect();
    let hardware = fields.get(1) == Some(&"true");
    let align = (fields.get(2).and_then(|v| v.parse().ok()).unwrap_or(2), fields.get(3).and_then(|v| v.parse().ok()).unwrap_or(2));
    let encoder_max = fields.get(4).and_then(|v| v.parse::<u32>().ok()).filter(|max| *max >= MIN_FLOOR);
    let screen_fps = jvm::call_int("maxFps", "()I", &[]).unwrap_or(60).max(30) as u32;
    let mut fps = settings.fps.min(screen_fps);
    let mut cap = settings.resolution.short_side_cap();
    if !hardware {
        fps = fps.min(60);
        cap = Some(cap.unwrap_or(SOFTWARE_SHORT_SIDE).min(SOFTWARE_SHORT_SIDE));
    }
    let mut requested = settings.bitrate_mbps * 1_000_000;
    if away {
        fps = fps.min(AWAY_FPS);
        cap = Some(cap.unwrap_or(AWAY_SHORT_SIDE).min(AWAY_SHORT_SIDE));
        requested = requested.min(AWAY_RATES.max);
    }
    let max_bitrate = encoder_max.map_or(requested, |max| requested.min(max));
    let min_bitrate = max_bitrate.min(if away { AWAY_RATES.min } else { MIN_FLOOR.max(max_bitrate / 10) });
    let start_bitrate = min_bitrate.max(if away { AWAY_RATES.start.min(max_bitrate) } else { max_bitrate / 2 });
    // Above 60 fps the size shrinks until the encoder keeps up; up to 60 only the size is checked.
    let check_fps = if fps > 60 { fps as i32 } else { 0 };
    let (capture_width, capture_height) = sizing::target(width, height, cap, align, |w, h| {
        jvm::call_bool("encoderTakes", "(III)Z", &[JValue::Int(w as i32), JValue::Int(h as i32), JValue::Int(check_fps)]).unwrap_or(true)
    });
    let encoder = Encoder::new(capture_width, capture_height, fps, start_bitrate, core.frames.clone())?;
    Ok((encoder, Plan { min_bitrate, max_bitrate, start_bitrate }, (width, height, dpi)))
}

/// Points the virtual display at the encoder's surface.
fn show(encoder: &Encoder, dpi: u32) -> bool {
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        // SAFETY: env is this thread's valid JNIEnv.
        let surface = unsafe { JObject::from_raw(encoder.surface().to_surface(env.get_raw()) as _) };
        let args = [JValue::Object(&surface), JValue::Int(encoder.width as i32), JValue::Int(encoder.height as i32), JValue::Int(dpi as i32)];
        env.call_static_method(class, "showCapture", "(Landroid/view/Surface;III)Z", &args)?.z()
    })
    .unwrap_or(false)
}

/// Brings the notification up to date while sharing.
pub fn describe(core: &Core) {
    if !core.sharing() {
        return;
    }
    let pin = core.store.get().pin;
    let mut text = match core.url() {
        Some(url) => format!("Open {url} on your PC · PIN {pin}"),
        None => "Connect to Wi-Fi to watch on your PC".to_string(),
    };
    match core.state().viewers.len() {
        0 => {}
        1 => text.push_str(" · 1 viewer"),
        count => text.push_str(&format!(" · {count} viewers")),
    }
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let (title, text) = (env.new_string("Sharing your screen")?, env.new_string(text)?);
        env.call_static_method(class, "describeCapture", "(Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&title), JValue::Object(&text)])?;
        Ok(())
    });
}

/// Whether the phone's sound goes along, for which Android wants a permission.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_sharesSound(_env: JNIEnv, _class: JClass) -> jboolean {
    core::get().is_some_and(|core| core.store.get().sound) as jboolean
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_captureStarted(_env: JNIEnv, _class: JClass) {
    let Some(core) = core::get() else { return };
    let away = AWAY.load(Ordering::Relaxed);
    match open_encoder(core, away) {
        Ok((encoder, plan, (width, height, dpi))) => {
            if !show(&encoder, dpi) {
                log::warn!("No virtual display");
            }
            let bitrate = plan.start_bitrate;
            *CAPTURE.lock().unwrap() = Some(Capture { encoder, plan, bitrate, last_keyframe: None, shared: (width, height), away });
            core.change(|state| state.problem = None);
            crate::sound::start();
            core.set_sharing(true);
            describe(core);
        }
        Err(error) => {
            log::warn!("Sharing could not start: {error}");
            core.change(|state| state.problem = Some(format!("Could not start sharing: {error}")));
            stop();
        }
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_captureResized(_env: JNIEnv, _class: JClass) {
    let Some(core) = core::get() else { return };
    let Some((width, height, _)) = captured() else { return };
    let away = AWAY.load(Ordering::Relaxed);
    if CAPTURE.lock().unwrap().as_ref().is_none_or(|capture| capture.shared == (width, height) && capture.away == away) {
        return;
    }
    // A new encoder at the new size; the display moves to it before the old one goes.
    match open_encoder(core, away) {
        Ok((encoder, plan, (width, height, dpi))) => {
            show(&encoder, dpi);
            let bitrate = plan.start_bitrate;
            let old = CAPTURE.lock().unwrap().replace(Capture { encoder, plan, bitrate, last_keyframe: None, shared: (width, height), away });
            drop(old);
            log::info!("Sharing {width}x{height} now{}", if away { ", for a viewer away from here" } else { "" });
        }
        Err(error) => log::warn!("Could not set the encoder up again: {error}"),
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_captureStopped(_env: JNIEnv, _class: JClass) {
    crate::sound::stop();
    let old = CAPTURE.lock().unwrap().take();
    drop(old);
    ESTIMATES.lock().unwrap().clear();
    if let Some(core) = core::get() {
        crate::control::set_hidden(core, false);
        core.set_sharing(false);
    }
    log::info!("Sharing stopped");
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_captureFailed(mut env: JNIEnv, _class: JClass, reason: JString) {
    let reason: Option<String> = if reason.is_null() { None } else { env.get_string(&reason).ok().map(Into::into) };
    if let Some(core) = core::get() {
        core.change(|state| state.problem = reason);
        core.set_sharing(false);
    }
}
