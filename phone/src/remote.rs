//! One outbound client for each enabled pairing. A LAN session suppresses remote traffic.
use crate::{
    core::{self, Core, Out},
    link,
    ui::Remote,
};
use jni::{
    objects::{JClass, JString},
    JNIEnv,
};
use lumen_link::{
    relay::Role,
    remote::{self, Device, GoogleAvailability, SignInProvider, OUR_SERVER},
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
    link::sync_service(core);
}

/// What the notification says while no PC is linked, if PCs can also link from other networks.
pub fn waits(core: &Core) -> Option<&'static str> {
    if !active(core) {
        return None;
    }
    let trouble = core.state().remote.values().any(|state| matches!(state, Remote::Trouble(_)));
    Some(if trouble { "Can't link away from home right now" } else { "Waiting for your PC" })
}

fn active(core: &Core) -> bool {
    let settings = core.store.get();
    settings.link && settings.relays.values().any(|d| d.enabled)
}

pub async fn supervise(core: &'static Core) {
    let mut changes = core.watch_settings();
    let mut running = HashSet::new();
    let (done, mut completed) = tokio::sync::mpsc::unbounded_channel();
    loop {
        let settings = core.store.get();
        if active(core) {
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
        if core.state().linked.iter().any(|p| p.pc == pc && !p.away) {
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
                    if core.state().linked.iter().any(|p|p.pc==pc && !p.away) {break None}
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

fn google_pair_current(core: &Core, pc: &str, key: &[u8; 32]) -> bool {
    let settings = core.store.get();
    let current = settings.pcs.iter().find(|saved| saved.id == pc).and_then(|saved| saved.link_key());
    let mailbox = lumen_link::relay::mailbox(key);
    remote::google_setup_current(key, current, settings.link, settings.relays.contains_key(pc))
        && !settings.pending_forget.iter().any(|old| old.mailbox == mailbox)
}

/// Cancel by dropping the pending WebSocket future when the saved pairing changes.
async fn google_for_current_pc(
    core: &Core,
    pc: &str,
    key: &[u8; 32],
    show: impl FnOnce(String, u64) -> bool,
) -> Result<(Device, String), &'static str> {
    const CANCELLED: &str = "Remote Link setup was cancelled because the pairing or link settings changed.";
    let mut settings = core.watch_settings();
    let signin = Device::sign_in_google(Role::Phone, key, show);
    tokio::pin!(signin);
    loop {
        if !google_pair_current(core, pc, key) { return Err(CANCELLED); }
        tokio::select! {
            biased;
            changed = settings.changed() => { if changed.is_err() { return Err(CANCELLED); } }
            signed = &mut signin => {
                return if google_pair_current(core, pc, key) { signed } else { Err(CANCELLED) };
            }
        }
    }
}

/// Keeps a new Google enrollment only if the saved local pairing did not change.
fn keep_google(core: &Core, pc: &str, key: [u8; 32], device: Device) -> bool {
    let mut kept = false;
    core.change_settings(|settings| {
        if settings.link && !settings.relays.contains_key(pc)
            && settings.pcs.iter().find(|saved| saved.id == pc).and_then(|saved| saved.link_key()) == Some(key)
            && !settings.pending_forget.iter().any(|old| old.server == device.server && old.mailbox == device.mailbox) {
            settings.relays.insert(pc.to_owned(), device);
            kept = true;
        }
    });
    kept
}

/// Only a user asking for Remote Link options triggers a capability check.
pub fn check_google(core: &'static Core) {
    if !core.store.get().link || core.state().google_sign_in == GoogleAvailability::Checking { return; }
    core.change(|state| state.google_sign_in = GoogleAvailability::Checking);
    core.runtime.spawn(async move {
        let available = remote::google_available().await;
        let enabled = core.store.get().link;
        core.change(|state| state.google_sign_in = if enabled { GoogleAvailability::checked(available) } else { GoogleAvailability::Unknown });
    });
}

/// Turns on Remote Link for `pc`: with a GitHub account, or with a code from the server's owner.
pub fn turn_on(core: &'static Core, pc: String, server: String, code: String) {
    turn_on_with(core, pc, server, code, SignInProvider::GitHub);
}

pub fn turn_on_google(core: &'static Core, pc: String) {
    let settings = core.store.get();
    let Some(key) = key_of(core, &pc) else { return };
    let mailbox = lumen_link::relay::mailbox(&key);
    if !core.state().google_sign_in.can_offer(true, !settings.relays.contains_key(&pc), settings.link)
        || settings.pending_forget.iter().any(|old| old.mailbox == mailbox) { return; }
    turn_on_with(core, pc, OUR_SERVER.into(), String::new(), SignInProvider::Google);
}

fn turn_on_with(core: &'static Core, pc: String, server: String, code: String, provider: SignInProvider) {
    let Some(key) = key_of(core, &pc) else { return };
    cancel(core, &pc);
    say(core, &pc, Some(Remote::Starting));
    let id = pc.clone();
    let task = core.runtime.spawn(async move {
        let result = if code.trim().is_empty() {
            let signed = match provider {
                SignInProvider::GitHub => Device::sign_in(&server, Role::Phone, &key,
                    |code, _| say(core, &pc, Some(Remote::Code(code)))).await,
                SignInProvider::Google => google_for_current_pc(core, &pc, &key, |code, _| {
                    // Do not display a code until its one-way private suppression history is durable.
                    if crate::jvm::ask("rememberGoogleSignIn", &[&code]).as_deref() != Some("ok") {
                        return false;
                    }
                    say(core, &pc, Some(Remote::GoogleCode(code)));
                    true
                }).await,
            };
            signed.map(|(device, code)| (device, Some(code)))
        } else {
            Device::enroll(&server, &code, Role::Phone, &key).await.map(|device| (device, None))
        };
        match result {
            Ok((device, code)) => {
                let server = device.server.clone();
                say(core, &pc, None);
                let kept = match provider {
                    SignInProvider::GitHub => keep(core, &pc, key, device),
                    SignInProvider::Google => keep_google(core, &pc, key, device),
                };
                if let (true, Some(code)) = (kept, code) {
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
    if !core.state().linked.iter().any(|linked| linked.pc == pc && !linked.away && linked.joins) {
        return;
    }
    let Some(partner) = PARTNERS.lock().unwrap().get_or_insert_default().remove(pc) else { return };
    // The server takes the code for ten minutes.
    if partner.made.elapsed() < Duration::from_secs(9 * 60) {
        let message = Message::Away { server: partner.server, code: partner.code };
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
extern "system" fn Java_dev_lumen_screencast_Bridge_defaultNetworkChanged(_: JNIEnv, _: JClass) {
    if let Some(core) = core::get() {
        core.network.send_modify(|n| *n += 1);
    }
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
