//! Finds newer PhoneDeskSync releases on GitHub and installs them. releases.rs picks the release; Updates.java does the HTTPS
//! and hands the APK to Android.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use jni::objects::{JClass, JString, JValue};
use jni::sys::jint;
use jni::JNIEnv;

use crate::core::{self, Core};
use crate::jvm;
use crate::releases::{self, Release};
use crate::ui::{Check, Update};

const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

static LAST_CHECK: Mutex<Option<Instant>> = Mutex::new(None);
static FOUND: Mutex<Option<Release>> = Mutex::new(None);

/// Asks GitHub for a newer PhoneDeskSync, at most every six hours.
pub fn check(core: &'static Core) {
    let recent = LAST_CHECK.lock().unwrap().is_some_and(|at| at.elapsed() < CHECK_EVERY);
    if !recent {
        check_now(core);
    }
}

/// Asks GitHub for a newer PhoneDeskSync, unless it is being asked already or a newer one was found.
pub fn check_now(core: &'static Core) {
    let mut free = false;
    core.change(|state| {
        free = state.update.is_none() && state.check != Check::Checking;
        if free {
            state.check = Check::Checking;
        }
    });
    if !free {
        return;
    }
    *LAST_CHECK.lock().unwrap() = Some(Instant::now());
    core.runtime.spawn_blocking(move || {
        if !jvm::call_bool("updates", "()Z", &[]).unwrap_or(false) {
            core.change(|state| state.check = Check::Never);
            return;
        }
        let Some(release) = latest() else {
            // Offline, rate limited or GitHub down: tried again the next time PhoneDeskSync opens.
            *LAST_CHECK.lock().unwrap() = None;
            core.change(|state| state.check = Check::Failed);
            return;
        };
        if !releases::is_newer(&release.version, env!("CARGO_PKG_VERSION")) {
            core.change(|state| state.check = Check::Current(crate::signal::now_ms()));
            return;
        }
        log::info!("PhoneDeskSync {} is available", release.version);
        let version = release.version.clone();
        *FOUND.lock().unwrap() = Some(release);
        core.change(|state| {
            state.check = Check::NotYet;
            state.update = Some(Update::Available { version });
        });
    });
}

/// The latest release, or None when GitHub doesn't answer with one PhoneDeskSync can trust.
fn latest() -> Option<Release> {
    let answer = jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let url = env.new_string(releases::LATEST_URL)?;
        let answer = env.call_static_method(class, "fetch", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&url)])?.l()?;
        if answer.is_null() {
            return Ok(None);
        }
        Ok(Some(String::from(env.get_string(&JString::from(answer))?)))
    });
    releases::pick(&answer.flatten()?)
}

/// Downloads the release that was found and hands it to Android.
pub fn install(core: &Core) {
    let Some(release) = FOUND.lock().unwrap().clone() else { return };
    if matches!(core.state().update, Some(Update::Downloading { .. } | Update::Installing { .. })) {
        return;
    }
    set(core, |version| Update::Downloading { version, percent: 0 });
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let (version, url, sha256) = (env.new_string(&release.version)?, env.new_string(&release.url)?, env.new_string(&release.sha256)?);
        let args = [JValue::Object(&version), JValue::Object(&url), JValue::Long(release.size as i64), JValue::Object(&sha256)];
        env.call_static_method(class, "installUpdate", "(Ljava/lang/String;Ljava/lang/String;JLjava/lang/String;)V", &args)?;
        Ok(())
    });
}

fn set(core: &Core, update: impl FnOnce(String) -> Update) {
    let Some(version) = FOUND.lock().unwrap().as_ref().map(|release| release.version.clone()) else { return };
    core.change(|state| state.update = Some(update(version)));
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_updateProgress(_env: JNIEnv, _class: JClass, percent: jint) {
    if let Some(core) = core::get() {
        set(core, |version| Update::Downloading { version, percent: percent.clamp(0, 100) as u8 });
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_updateInstalling(_env: JNIEnv, _class: JClass) {
    if let Some(core) = core::get() {
        set(core, |version| Update::Installing { version });
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_updateFailed(mut env: JNIEnv, _class: JClass, message: JString) {
    let message: String = env.get_string(&message).map(Into::into).unwrap_or_default();
    log::warn!("Update failed: {message}");
    if let Some(core) = core::get() {
        set(core, |version| Update::Failed { version, message });
    }
}
