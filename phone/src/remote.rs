//! One outbound client for each enabled pairing. A LAN session suppresses remote traffic.
use crate::{
    core::{self, Core, Out},
    jvm, link,
    ui::Remote,
};
use jni::{
    objects::{JClass, JString, JValue},
    JNIEnv,
};
use lumen_link::{
    relay::Role,
    remote::{Device, OUR_SERVER},
    Message,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{task::AbortHandle, time::sleep};

/// Sign-ins under way, by the saved PC's ID, so that the person can cancel one.
static SETUPS: Mutex<Option<HashMap<String, AbortHandle>>> = Mutex::new(None);

fn say(core: &Core, pc: &str, state: Option<Remote>) {
    if core.state().remote.get(pc) == state.as_ref() {
        return;
    }
    core.change(|all| match state {
        Some(state) => {
            all.remote.insert(pc.to_owned(), state);
        }
        None => {
            all.remote.remove(pc);
        }
    });
}

/// What Remote Link's notification says.
fn notice(core: &Core) -> &'static str {
    let state = core.state();
    if state.linked.iter().any(|pc| pc.remote) {
        "Linked over the internet"
    } else if !state.linked.is_empty() {
        "Linked on this network"
    } else if state.remote.values().any(|state| matches!(state, Remote::Trouble(_))) {
        "Can't link away from home right now"
    } else {
        "Waiting for your PC"
    }
}

fn active(core: &Core) -> bool {
    let settings = core.store.get();
    settings.link && settings.relays.values().any(|d| d.enabled)
}

pub async fn supervise(core: &'static Core) {
    let mut changes = core.watch_settings();
    let mut running = HashSet::new();
    let (done, mut completed) = tokio::sync::mpsc::unbounded_channel();
    let mut service = false;
    let (changed, mut state) = tokio::sync::watch::channel(());
    core.on_change(move || {
        let _ = changed.send(());
    });
    let mut said = "";
    loop {
        let settings = core.store.get();
        let enabled = active(core);
        if enabled != service {
            jvm::call("remoteService", "(Z)V", &[JValue::Bool(enabled as u8)]);
            service = enabled;
            said = "";
        }
        let text = notice(core);
        if enabled && said != text {
            jvm::call_texts("remoteNotice", &[text]);
            said = text;
        }
        if enabled {
            for (pc, device) in settings.relays {
                if device.enabled && running.insert(pc.clone()) {
                    let done = done.clone();
                    tokio::spawn(async move {
                        run_remote(core, &pc, device).await;
                        if matches!(core.state().remote.get(&pc), Some(Remote::Trouble(_))) {
                            say(core, &pc, None);
                        }
                        let _ = done.send(pc);
                    });
                }
            }
        }
        tokio::select! {
            _=changes.changed()=>{},
            _=state.changed()=>{},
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
        let mut least = Duration::ZERO;
        match result {
            Ok(remote) => {
                delay = 1;
                say(core, pc, None);
                link::exchange(remote.socket, core, pc.to_owned(), key, remote.transport, remote.door).await;
            }
            Err(trouble) => {
                say(core, pc, Some(Remote::Trouble(trouble.text())));
                match trouble.wait() {
                    Some(wait) => least = wait,
                    // Nothing gets better by itself: only a change on this phone helps.
                    None => {
                        let _ = changes.changed().await;
                        continue;
                    }
                }
            }
        }
        // A full server is left alone for a while even when the phone changes networks.
        tokio::select! {
            _=network.changed(),if least.is_zero()=>{delay=1;},
            _=lan.changed()=>{delay=1;},
            _=changes.changed()=>{},
            _=sleep(least.max(Duration::from_secs(delay)))=>{delay=(delay*2).min(60);},
        }
    }
}

fn key_of(core: &Core, pc: &str) -> Option<[u8; 32]> {
    core.store.get().pcs.iter().find(|saved| saved.id == pc)?.link_key()
}

/// Keeps `device` for `pc`, unless the PC was forgotten or saved again in the meantime.
fn keep(core: &Core, pc: &str, key: [u8; 32], device: Device) -> bool {
    if key_of(core, pc) != Some(key) {
        return false;
    }
    core.change_settings(|settings| {
        let old = settings.relays.insert(pc.to_owned(), device);
        let server = &settings.relays[pc].server;
        // On the same server the new enrollment replaced the old one.
        settings.pending_forget.extend(old.filter(|old| &old.server != server));
    });
    true
}

/// Turns on Remote Link for `pc`: with a GitHub account, or with a code from the server's owner.
pub fn turn_on(core: &'static Core, pc: String, server: String, code: String) {
    let Some(key) = key_of(core, &pc) else { return };
    cancel(core, &pc);
    say(core, &pc, Some(Remote::Starting));
    let id = pc.clone();
    let task = core.runtime.spawn(async move {
        let result = if code.trim().is_empty() {
            let show = |code, _| say(core, &pc, Some(Remote::Code(code)));
            Device::sign_in(&server, Role::Phone, &key, show).await.map(|(device, code)| (device, Some(code)))
        } else {
            Device::enroll(&server, &code, Role::Phone, &key).await.map(|device| (device, None))
        };
        match result {
            Ok((device, code)) => {
                let server = device.server.clone();
                say(core, &pc, None);
                if let (true, Some(code)) = (keep(core, &pc, key, device), code) {
                    let partner = Partner { server, code, made: Instant::now() };
                    PARTNERS.lock().unwrap().get_or_insert_default().insert(pc.clone(), partner);
                    hand_over(core, &pc);
                }
            }
            Err(why) => say(core, &pc, Some(Remote::Failed(why))),
        }
    });
    SETUPS.lock().unwrap().get_or_insert_default().insert(id, task.abort_handle());
}

pub fn turn_on_ours(core: &'static Core, pc: String) {
    turn_on(core, pc, OUR_SERVER.into(), String::new());
}

pub fn cancel(core: &Core, pc: &str) {
    if let Some(task) = SETUPS.lock().unwrap().get_or_insert_default().remove(pc) {
        task.abort();
    }
    if !matches!(core.state().remote.get(pc), Some(Remote::Trouble(_))) {
        say(core, pc, None);
    }
}

/// Codes that enroll a PC on the server this phone signed in to, by the saved PC's ID.
static PARTNERS: Mutex<Option<HashMap<String, Partner>>> = Mutex::new(None);

struct Partner {
    server: String,
    code: String,
    made: Instant,
}

/// Gives the PC its code, once it is linked on this network. Never through a server.
pub fn hand_over(core: &Core, pc: &str) {
    if !core.state().linked.iter().any(|linked| linked.pc == pc && !linked.remote && linked.joins) {
        return;
    }
    let Some(partner) = PARTNERS.lock().unwrap().get_or_insert_default().remove(pc) else { return };
    // The server takes the code for ten minutes.
    if partner.made.elapsed() < Duration::from_secs(9 * 60) {
        let message = Message::Remote { server: partner.server, code: partner.code };
        let _ = core.link_out.send(Out { to: Some(pc.to_owned()), ..Out::new(message) });
    }
}

/// Enrolls this phone with the code of a PC that signed in.
pub fn join(core: &'static Core, pc: String, server: String, code: String) {
    let Some(key) = key_of(core, &pc) else { return };
    core.runtime.spawn(async move {
        match Device::enroll(&server, &code, Role::Phone, &key).await {
            Ok(device) => {
                say(core, &pc, None);
                keep(core, &pc, key, device);
            }
            Err(why) => log::info!("Could not follow the PC to its server: {why}"),
        }
    });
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
    turn_on(core, read(&pc), read(&url).trim().to_owned(), read(&token));
}
