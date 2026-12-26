//! A PC's screen on this phone. The viewer sends it as H.264 on the video slot the phone's offer keeps for it;
//! Android's decoder draws it on PresentActivity's surface. One PC at a time.

use std::sync::{Arc, Mutex};

use jni::objects::{JClass, JObject, JValue};
use jni::JNIEnv;
use ndk::native_window::NativeWindow;
use serde_json::json;

use crate::core::{self, Core, ToViewer};
use crate::decoder::Decoder;
use crate::jvm;

/// How a PC that gave no name is called.
const UNNAMED: &str = "your PC";
const MAX_NAME: usize = 40;

struct Presenting {
    viewer: u64,
    decoder: Option<Decoder>,
}

static PRESENTING: Mutex<Option<Presenting>> = Mutex::new(None);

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
    decoder.picture(data, whole);
}

/// Whether the viewer should be asked for a key frame now.
pub fn wants_keyframe(viewer: u64) -> bool {
    let presenting = PRESENTING.lock().unwrap();
    let decoder = presenting.as_ref().filter(|presenting| presenting.viewer == viewer).and_then(|presenting| presenting.decoder.as_ref());
    decoder.is_some_and(Decoder::wants_keyframe)
}

fn sized(width: i32, height: i32) {
    jvm::call("presentSized", "(II)V", &[JValue::Int(width), JValue::Int(height)]);
}

fn failed() {
    // Not from the decoder's thread: closing waits for it to end.
    if let Some(core) = core::get() {
        core.runtime.spawn_blocking(move || dismiss(core));
    }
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
    presenting.decoder = window.and_then(|window| Decoder::start(window, sized, failed));
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_presentStop(_env: JNIEnv, _class: JClass) {
    if let Some(core) = core::get() {
        dismiss(core);
    }
}
