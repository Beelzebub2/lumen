//! Control of this phone from the PCs watching it: command.rs reads what they ask, ControlService.java, Lumen's
//! accessibility service, does it. Nothing happens unless the person turned that service on in Android's settings
//! and left control allowed in Lumen. The same service looks out for copies while clipboard sync is on.

use std::sync::atomic::{AtomicBool, Ordering};

use jni::objects::{JClass, JString, JValue};
use jni::sys::{jboolean, jlong};
use jni::JNIEnv;
use serde_json::{json, Value};

use crate::command::{self, Command};
use crate::core::{self, Core, ToViewer};
use crate::jvm;
use crate::ui::Control;

/// Whether the accessibility service runs.
static SERVICE: AtomicBool = AtomicBool::new(false);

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
    if now != Control::Setup {
        let settings = core.store.get();
        jvm::call("watchCopies", "(Z)V", &[JValue::Bool((settings.link && settings.clipboard) as u8)]);
    }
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
            jvm::call("controlScroll", "(DDDD)V", &[JValue::Double(x), JValue::Double(y), JValue::Double(dx), JValue::Double(dy)]);
        }
        Some(Command::Key { key, shift, ctrl }) => jvm::with_env(|env| {
            let class = jvm::bridge(env)?;
            let key = env.new_string(key)?;
            let held = [JValue::Bool(shift as u8), JValue::Bool(ctrl as u8)];
            env.call_static_method(class, "controlKey", "(JLjava/lang/String;ZZ)V", &[viewer, JValue::Object(&key), held[0], held[1]])?;
            Ok(())
        }),
        Some(Command::Text(text)) => jvm::with_env(|env| {
            let class = jvm::bridge(env)?;
            let text = env.new_string(&text)?;
            env.call_static_method(class, "controlType", "(JLjava/lang/String;)V", &[viewer, JValue::Object(&text)])?;
            Ok(())
        }),
        None => {}
    }
}

/// Lifts the finger a viewer holds down, when it leaves or control stops.
pub fn release(viewer: u64) {
    if SERVICE.load(Ordering::Relaxed) {
        jvm::call("controlRelease", "(J)V", &[JValue::Long(viewer as i64)]);
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_controlReady(_env: JNIEnv, _class: JClass, on: jboolean) {
    SERVICE.store(on != 0, Ordering::Relaxed);
    if let Some(core) = core::get() {
        refresh(core);
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_controlNotice(mut env: JNIEnv, _class: JClass, viewer: jlong, code: JString) {
    let Ok(code) = env.get_string(&code).map(String::from) else { return };
    if let Some(core) = core::get() {
        let _ = core.to_viewer.send((viewer as u64, ToViewer::Control(json!({ "type": "notice", "code": code }))));
    }
}
