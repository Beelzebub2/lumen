//! One outbound client for each enabled pairing. A LAN session suppresses remote traffic.
use crate::{
    core::{self, Core},
    jvm, link,
};
use jni::{
    objects::{JClass, JString, JValue},
    JNIEnv,
};
use lumen_link::{relay::Role, remote::Device};
use std::{collections::HashSet, time::Duration};
use tokio::time::sleep;

fn active(core: &Core) -> bool {
    let settings = core.store.get();
    settings.link && settings.relays.values().any(|d| d.enabled)
}

pub async fn supervise(core: &'static Core) {
    let mut changes = core.watch_settings();
    let mut running = HashSet::new();
    let (done, mut completed) = tokio::sync::mpsc::unbounded_channel();
    let mut service = false;
    loop {
        let settings = core.store.get();
        let enabled = active(core);
        if enabled != service {
            jvm::call("remoteService", "(Z)V", &[JValue::Bool(enabled as u8)]);
            service = enabled;
        }
        if enabled {
            for (pc, device) in settings.relays {
                if device.enabled && running.insert(pc.clone()) {
                    let done = done.clone();
                    tokio::spawn(async move {
                        run_remote(core, &pc, device).await;
                        let _ = done.send(pc);
                    });
                }
            }
        }
        tokio::select! {
            _=changes.changed()=>{},
            Some(pc)=completed.recv()=>{running.remove(&pc);},
        }
    }
}

async fn run_remote(core: &'static Core, pc: &str, device: Device) {
    let mut changes = core.watch_settings();
    let mut network = core.network.subscribe();
    let mut lan = core.lan_changed.subscribe();
    let mut delay = 1;
    loop {
        let settings = core.store.get();
        if !settings.link || settings.relays.get(pc) != Some(&device) {
            return;
        }
        let Some(key) = settings
            .pcs
            .iter()
            .find(|p| p.id == pc)
            .and_then(|p| p.link_key())
        else {
            return;
        };
        if core.state().linked.iter().any(|p| p.pc == pc && !p.remote) {
            tokio::select! {_=lan.changed()=>{},_=changes.changed()=>{}}
            continue;
        }
        let connect = device.connect(Role::Phone, &key);
        tokio::pin!(connect);
        let result = loop {
            tokio::select! {
                result=&mut connect=>break Some(result),
                _=network.changed()=>break None,
                _=lan.changed()=>{
                    if core.state().linked.iter().any(|p|p.pc==pc && !p.remote) {break None}
                }
                _=changes.changed()=>{
                    let current=core.store.get();
                    if !current.link || current.relays.get(pc)!=Some(&device) {return}
                }
            }
        };
        let Some(result) = result else { continue };
        if let Ok((ws, session)) = result {
            delay = 1;
            link::exchange(ws, core, pc.to_owned(), key, session).await;
        }
        tokio::select! {
            _=network.changed()=>{delay=1;},
            _=lan.changed()=>{delay=1;},
            _=changes.changed()=>{},
            _=sleep(Duration::from_secs(delay))=>{delay=(delay*2).min(60);},
        }
    }
}

pub async fn revocations(core: &'static Core) {
    let mut changes = core.watch_settings();
    let mut network = core.network.subscribe();
    loop {
        let pending = core.store.get().pending_forget;
        for device in pending {
            if device.forget().await {
                core.store
                    .update(|s| s.pending_forget.retain(|d| d != &device));
                core.notify();
            }
        }
        tokio::select! {
            _=changes.changed()=>{},
            _=network.changed()=>{},
            _=sleep(Duration::from_secs(60)),if !core.store.get().pending_forget.is_empty()=>{},
        }
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_networkChanged(_: JNIEnv, _: JClass) {
    if let Some(core) = core::get() {
        core.network.send_modify(|n| *n += 1);
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_remoteEnabled(
    _: JNIEnv,
    _: JClass,
) -> jni::sys::jboolean {
    core::get().is_some_and(active) as u8
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_enroll(
    mut env: JNIEnv,
    _: JClass,
    pc: JString,
    url: JString,
    token: JString,
) {
    let Some(core) = core::get() else { return };
    let mut read = |s: &JString| env.get_string(s).ok().map(String::from).unwrap_or_default();
    let (pc, url, token) = (read(&pc), read(&url), read(&token));
    let Some(key) = core
        .store
        .get()
        .pcs
        .iter()
        .find(|p| p.id == pc)
        .and_then(|p| p.link_key())
    else {
        return;
    };
    core.runtime.spawn(async move {
        let result = Device::enroll(&url, &token, Role::Phone, &key).await;
        let message = match result {
            Ok(device) => {
                core.change_settings(|settings| {
                    settings.relays.insert(pc, device);
                });
                "Remote Link enabled"
            }
            Err(e) => e,
        };
        jvm::with_env(|env| {
            let class = jvm::bridge(env)?;
            let text = env.new_string(message)?;
            env.call_static_method(
                class,
                "remoteResult",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&text)],
            )?;
            Ok(())
        });
    });
}
