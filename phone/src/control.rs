//! Control of this phone from the PCs watching it: command.rs reads what they ask, ControlService.java, Lumen's
//! accessibility service, does it. Nothing happens unless the person turned that service on in Android's settings
//! and left control allowed in Lumen. The same service looks out for copies while clipboard sync is on.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{LazyLock, Mutex};

use jni::objects::{JClass, JString, JValue};
use jni::sys::{jboolean, jint, jlong};
use jni::JNIEnv;
use serde_json::{json, Value};

use crate::command::{self, Command};
use crate::core::{self, Core, LinkedPc, ToViewer};
use crate::jvm;
use crate::pair_session::{Inputs, Lease};
use crate::store::Settings;
use crate::ui::{Access, Control};

/// Whether the accessibility service runs.
static SERVICE: AtomicBool = AtomicBool::new(false);
/// What that service was told last.
static WATCHES_FOR: Mutex<Option<Whom>> = Mutex::new(None);
/// Whether the one app that is shared left the phone's screen: its picture is black until it is back.
static HIDDEN: AtomicBool = AtomicBool::new(false);

/// Why it doesn't, as ControlAccess.java numbers it, and whether the person came back from its switch without turning
/// it on.
static ACCESS: AtomicI32 = AtomicI32::new(0);
static TRIED: AtomicBool = AtomicBool::new(false);

/// What is known about the service's switch in Android's settings, while the service doesn't run.
pub fn access() -> (Access, bool) {
    let access = match ACCESS.load(Ordering::Relaxed) {
        1 => Access::Lost,
        2 => Access::Stuck,
        _ => Access::Off,
    };
    (access, TRIED.load(Ordering::Relaxed))
}

/// For whom the service looks out for copies, as CopyWatch.java numbers it. Watching costs battery, so it does it only
/// when a copy has somewhere to go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whom {
    /// Clipboard sync is off, or there is no PC.
    Off = 0,
    /// No PC would get a copy now.
    Nobody = 1,
    Linked = 2,
}

fn whom(settings: &Settings, linked: &[LinkedPc]) -> Whom {
    if !(settings.link && settings.clipboard) || settings.pcs.is_empty() {
        Whom::Off
    } else if linked.iter().any(|pc| pc.wants.clipboard) {
        Whom::Linked
    } else {
        Whom::Nobody
    }
}

/// Tells the service for whom to look out for copies, if that changed.
pub fn watch_copies(core: &Core) {
    if cfg!(feature = "play-distribution") { return; }
    if !SERVICE.load(Ordering::Relaxed) {
        return;
    }
    // Held while telling it, so the last thing it hears is what holds.
    let mut told = WATCHES_FOR.lock().unwrap();
    let now = whom(&core.store.get(), &core.state().linked);
    if *told != Some(now) {
        *told = Some(now);
        jvm::call("watchCopies", "(I)V", &[JValue::Int(now as i32)]);
    }
}

/// Works out whether PCs may control the phone and tells the viewers if that changed.
pub fn refresh(core: &Core) {
    let now = match (SERVICE.load(Ordering::Relaxed), core.store.get().control) {
        (false, _) => Control::Setup,
        (true, true) => Control::On,
        (true, false) => Control::Off,
    };
    let changed = core.control.send_if_modified(|state| {
        let changed = *state != now;
        *state = now;
        changed
    });
    if changed {
        log::info!("Control from PCs: {now:?}");
        core.notify();
    }
    watch_copies(core);
}

/// What a viewer is told about control, when its channel opens and on every change.
pub fn state_message(state: Control) -> Value {
    let state = match state {
        Control::Setup => "setup",
        Control::Off => "off",
        Control::On => "on",
    };
    json!({ "type": "control", "state": state })
}

/// Something to tell the person at a viewer, by a code it has words for.
fn notice(code: &str) -> Value {
    json!({ "type": "notice", "code": code })
}

/// What a viewer that comes while the shared app is hidden is told about its black picture.
pub fn hidden_notice() -> Option<Value> {
    HIDDEN.load(Ordering::Relaxed).then(|| notice("hidden"))
}

/// Records whether the shared app is hidden, and tells everyone who watches once it is.
pub fn set_hidden(core: &Core, hidden: bool) {
    if HIDDEN.swap(hidden, Ordering::Relaxed) || !hidden {
        return;
    }
    log::info!("The shared app left the screen");
    for viewer in core.state().viewers {
        let _ = core.to_viewer.send((viewer.id, ToViewer::Control(notice("hidden"))));
    }
}

static INPUTS: LazyLock<Mutex<Inputs>> = LazyLock::new(Mutex::default);

pub fn attach(viewer: u64, lease: Lease) { INPUTS.lock().unwrap().attach(viewer, lease); }
pub fn detach(viewer: u64) { INPUTS.lock().unwrap().detach(viewer); }

/// Called on Android's handler thread, not just when Rust originally posted the command.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_controlAllowed(_env: JNIEnv, _class: JClass, viewer: jlong) -> jboolean {
    core::get().is_some_and(|core| core.sharing() && *core.control.borrow() == Control::On
        && INPUTS.lock().unwrap().allows(viewer as u64)) as jboolean
}

/// Does what a viewer asks, while control is on.
pub fn handle(core: &Core, viewer: u64, text: &str) {
    if *core.control.borrow() != Control::On {
        return;
    }
    let viewer = JValue::Long(viewer as i64);
    match command::parse(text) {
        Some(Command::Touch { action, x, y }) => {
            jvm::call("controlTouch", "(JIDD)V", &[viewer, JValue::Int(action as i32), JValue::Double(x), JValue::Double(y)]);
        }
        Some(Command::Scroll { x, y, dx, dy }) => {
            jvm::call("controlScroll", "(JDDDD)V", &[viewer, JValue::Double(x), JValue::Double(y), JValue::Double(dx), JValue::Double(dy)]);
        }
        Some(Command::Key { key, shift, ctrl }) => {
            let held = [JValue::Bool(shift as u8), JValue::Bool(ctrl as u8)];
            call_with_text("controlKey", "(JLjava/lang/String;ZZ)V", viewer, key, &held);
        }
        Some(Command::Text(text)) => call_with_text("controlType", "(JLjava/lang/String;)V", viewer, &text, &[]),
        None => {}
    }
}

/// Lifts the finger a viewer holds down, when it leaves or control stops.
pub fn release(viewer: u64) {
    if SERVICE.load(Ordering::Relaxed) {
        jvm::call("controlRelease", "(J)V", &[JValue::Long(viewer as i64)]);
    }
}

/// Calls a method of Bridge that takes the viewer, a text and then `rest`.
fn call_with_text(method: &str, signature: &str, viewer: JValue, text: &str, rest: &[JValue]) {
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let text = env.new_string(text)?;
        let mut arguments = vec![viewer, JValue::Object(&text)];
        arguments.extend_from_slice(rest);
        env.call_static_method(class, method, signature, &arguments)?;
        Ok(())
    });
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_controlReady(_env: JNIEnv, _class: JClass, on: jboolean) {
    SERVICE.store(on != 0, Ordering::Relaxed);
    // A new service knows nothing yet.
    *WATCHES_FOR.lock().unwrap() = None;
    if let Some(core) = core::get() {
        if on != 0 && core.store.get().hide_control_tip {
            // The next time it stops is news again.
            core.change_settings(|settings| settings.hide_control_tip = false);
        }
        refresh(core);
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_controlAccess(_env: JNIEnv, _class: JClass, state: jint, tried: jboolean) {
    ACCESS.store(state, Ordering::Relaxed);
    TRIED.store(tried != 0, Ordering::Relaxed);
    if let Some(core) = core::get() {
        core.notify();
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_amoled(_env: JNIEnv, _class: JClass) -> jboolean {
    core::get().is_some_and(|core| core.store.get().amoled) as jboolean
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_usesControl(_env: JNIEnv, _class: JClass) -> jboolean {
    core::get().is_some_and(|core| core.store.get().uses_control()) as jboolean
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_controlNotice(mut env: JNIEnv, _class: JClass, viewer: jlong, code: JString) {
    let Ok(code) = env.get_string(&code).map(String::from) else { return };
    if let Some(core) = core::get() {
        let _ = core.to_viewer.send((viewer as u64, ToViewer::Control(notice(&code))));
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_captureHidden(_env: JNIEnv, _class: JClass, hidden: jboolean) {
    if let Some(core) = core::get() {
        set_hidden(core, hidden != 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::message::Wants;

    #[test]
    fn copies_are_looked_out_for_only_while_a_pc_wants_them() {
        let mut settings = Settings { link: true, clipboard: true, ..Settings::default() };
        let pc = |clipboard| LinkedPc { wants: Wants { clipboard, ..Wants::default() }, ..LinkedPc::default() };
        assert_eq!(whom(&settings, &[]), Whom::Off);
        crate::gate::add(&mut settings.pcs, "Desk", None, 0);
        assert_eq!(whom(&settings, &[]), Whom::Nobody);
        assert_eq!(whom(&settings, &[pc(false)]), Whom::Nobody);
        assert_eq!(whom(&settings, &[pc(false), pc(true)]), Whom::Linked);
        settings.clipboard = false;
        assert_eq!(whom(&settings, &[pc(true)]), Whom::Off);
        settings.clipboard = true;
        settings.link = false;
        assert_eq!(whom(&settings, &[pc(true)]), Whom::Off);
    }
}
