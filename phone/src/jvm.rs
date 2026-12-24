//! Calls between Rust and the Java side. Java loads the library and hands over the app's context once
//! (`Bridge.start`); Rust calls back through static methods of `dev.lumen.screencast.Bridge`.
//!
//! Threads Rust starts are attached to the VM on first use and stay attached. They can't look classes up by name
//! (their class loader is the system's, which doesn't know the app's classes), so the Bridge class is kept from
//! `start`, which runs on Java's main thread.

use std::ffi::c_void;
use std::sync::OnceLock;

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue, JValueOwned};
use jni::sys::{jint, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};

static VM: OnceLock<JavaVM> = OnceLock::new();
static BRIDGE: OnceLock<GlobalRef> = OnceLock::new();

#[no_mangle]
extern "system" fn JNI_OnLoad(vm: JavaVM, _reserved: *mut c_void) -> jint {
    let _ = VM.set(vm);
    JNI_VERSION_1_6
}

/// `Bridge.start(Context)`, from the Application's onCreate: starts the core.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_start(env: JNIEnv, class: JClass, _context: JObject) {
    crate::logging();
    if let Ok(bridge) = env.new_global_ref(&class) {
        let _ = BRIDGE.set(bridge);
    }
    let files = call_string("filesDir", "()Ljava/lang/String;", &[]).unwrap_or_default();
    let name = call_string("deviceName", "()Ljava/lang/String;", &[]).unwrap_or_else(|| "Android phone".into());
    crate::core::start(files.into(), name);
}

/// Runs `work` with a JNIEnv for this thread, attaching the thread to the VM if needed.
pub fn with_env<T>(work: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<T>) -> Option<T> {
    let vm = VM.get()?;
    let mut env = vm.attach_current_thread_permanently().ok()?;
    // Native threads stay attached, so local references made here would never be freed without a frame.
    match env.with_local_frame(32, |env| work(env)) {
        Ok(value) => Some(value),
        Err(error) => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
            }
            log::warn!("Java call failed: {error}");
            None
        }
    }
}

/// The Bridge class, for calls that pass objects.
pub fn bridge<'a>(_env: &mut JNIEnv) -> jni::errors::Result<&'a JClass<'static>> {
    Ok(<&JClass>::from(BRIDGE.get().ok_or(jni::errors::Error::NullPtr("Bridge"))?.as_obj()))
}

/// Calls a static method of Bridge that returns nothing.
pub fn call(method: &str, signature: &str, args: &[JValue]) -> bool {
    with_env(|env| {
        let class = <&JClass>::from(BRIDGE.get().ok_or(jni::errors::Error::NullPtr("Bridge"))?.as_obj());
        env.call_static_method(class, method, signature, args)?;
        Ok(())
    })
    .is_some()
}

/// Calls a method of Bridge that takes only texts, and returns nothing.
pub fn tell(method: &str, texts: &[&str]) -> bool {
    with_texts(method, texts, "V", |_, _| Ok(())).is_some()
}

/// Calls a method of Bridge that takes only texts, and returns one (None for null).
pub fn ask(method: &str, texts: &[&str]) -> Option<String> {
    with_texts(method, texts, "Ljava/lang/String;", |env, value| {
        let value = value.l()?;
        if value.is_null() {
            return Ok(None);
        }
        Ok(Some(env.get_string(&JString::from(value))?.into()))
    })
    .flatten()
}

fn with_texts<T>(method: &str, texts: &[&str], returns: &str, read: impl FnOnce(&mut JNIEnv, JValueOwned) -> jni::errors::Result<T>) -> Option<T> {
    with_env(|env| {
        let class = bridge(env)?;
        let texts = texts.iter().map(|text| env.new_string(text)).collect::<Result<Vec<_>, _>>()?;
        let args: Vec<_> = texts.iter().map(|text| JValue::Object(text)).collect();
        let value = env.call_static_method(class, method, format!("({}){returns}", "Ljava/lang/String;".repeat(args.len())), &args)?;
        read(env, value)
    })
}

/// Calls a static method of Bridge that returns a boolean.
pub fn call_bool(method: &str, signature: &str, args: &[JValue]) -> Option<bool> {
    with_env(|env| {
        let class = <&JClass>::from(BRIDGE.get().ok_or(jni::errors::Error::NullPtr("Bridge"))?.as_obj());
        env.call_static_method(class, method, signature, args)?.z()
    })
}

/// Calls a static method of Bridge that returns an int.
pub fn call_int(method: &str, signature: &str, args: &[JValue]) -> Option<i32> {
    with_env(|env| {
        let class = <&JClass>::from(BRIDGE.get().ok_or(jni::errors::Error::NullPtr("Bridge"))?.as_obj());
        env.call_static_method(class, method, signature, args)?.i()
    })
}

/// Calls a static method of Bridge that returns a String (None for null).
pub fn call_string(method: &str, signature: &str, args: &[JValue]) -> Option<String> {
    with_env(|env| {
        let class = <&JClass>::from(BRIDGE.get().ok_or(jni::errors::Error::NullPtr("Bridge"))?.as_obj());
        let value = env.call_static_method(class, method, signature, args)?.l()?;
        if value.is_null() {
            return Ok(None);
        }
        let text: String = env.get_string(&JString::from(value))?.into();
        Ok(Some(text))
    })
    .flatten()
}
