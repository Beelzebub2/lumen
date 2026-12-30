//! Find-phone is one local alarm, shared by authorized PCs. Tickets distinguish queued Android commands; the
//! reported state is actual playback, not the requested state. Nothing here is saved between processes.
use crate::store::Settings;
use std::sync::Mutex;

pub(crate) struct Owner {
    pub pc: String,
    pub key: [u8; 32],
    pub link: u64,
    pub remote: bool,
}
impl Owner {
    fn paired(&self, settings: &Settings) -> bool {
        settings.link
            && settings.pcs.iter().any(|saved| saved.id == self.pc && saved.link_key() == Some(self.key))
            && (!self.remote || settings.relays.get(&self.pc).is_some_and(|relay| relay.enabled))
    }
    fn may_start(&self, settings: &Settings) -> bool { settings.ring && self.paired(settings) }
    fn current_pair(&self, settings: &Settings, current: bool) -> bool { current && self.paired(settings) }
}

#[derive(Default)]
struct Authority {
    ticket: u64,
    owner: Option<Owner>,
}
impl Authority {
    fn next(&mut self, owner: Option<Owner>) -> u64 {
        self.ticket = self.ticket.wrapping_add(1).max(1);
        self.owner = owner;
        self.ticket
    }
    fn command(&mut self, owner: Owner, on: bool, settings: &Settings, current: bool) -> Option<u64> {
        if !owner.current_pair(settings, current) || (on && !settings.ring) { return None; }
        Some(self.next(on.then_some(owner)))
    }
    /// Stop on explicit permission/pairing changes, not a transient network disconnect.
    fn settings_changed(&mut self, settings: &Settings) -> Option<u64> {
        if self.owner.as_ref().is_some_and(|owner| !owner.may_start(settings)) {
            Some(self.next(None))
        } else {
            None
        }
    }
    /// 0 is an old command, 1 allowed, 2 the current command lost its authority before Android started it.
    fn permission(&self, ticket: u64, on: bool, settings: &Settings, current: impl FnOnce(&Owner) -> bool) -> i32 {
        if self.ticket != ticket || ticket == 0 { return 0; }
        if on {
            if self.owner.as_ref().is_some_and(|owner| owner.may_start(settings) && current(owner)) { 1 } else { 2 }
        } else if self.owner.is_none() { 1 } else { 0 }
    }
    fn reported(&mut self, ticket: u64, on: bool) {
        if self.ticket == ticket && !on { self.owner = None; }
    }
}

/// Serialize a fresh permission snapshot with the ring ticket. Never accept settings or a
/// current-link decision captured before an unrelated PC acquired a newer ticket.
fn with_settings<T>(
    authority: &Mutex<Authority>,
    snapshot: impl FnOnce() -> Settings,
    act: impl FnOnce(&mut Authority, &Settings) -> T,
) -> T {
    let mut authority = authority.lock().unwrap();
    let settings = snapshot();
    act(&mut authority, &settings)
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use crate::{core::{self, Core}, jvm};
    use jni::{objects::{JClass, JValue}, sys::{jboolean, jint, jlong}, JNIEnv};
    use tokio::sync::watch;

    pub(crate) struct RingState {
        authority: Mutex<Authority>,
        actual: watch::Sender<bool>,
    }
    impl Default for RingState {
        fn default() -> Self {
            Self { authority: Mutex::new(Authority::default()), actual: watch::channel(false).0 }
        }
    }
    impl RingState {
        fn snapshot(&self) -> bool { *self.actual.borrow() }
        pub(crate) fn watch(&self) -> watch::Receiver<bool> { self.actual.subscribe() }
    }

    fn current(core: &Core, owner: &Owner) -> bool {
        core.link_cancels.lock().unwrap().get(&owner.pc).is_some_and(|(id, _)| *id == owner.link)
    }
    fn dispatch(ticket: u64, on: bool) -> bool {
        jvm::call("ring", "(ZJ)V", &[JValue::Bool(on as u8), JValue::Long(ticket as jlong)])
    }
    pub(crate) fn command(core: &Core, owner: Owner, on: bool) -> bool {
        // Lock order: ring authority, then a short store snapshot, then the active-link map.
        // Store and link mutations do not hold their locks while calling this module.
        let ticket = with_settings(&core.ring.authority, || core.store.get(), |authority, settings| {
            let is_current = current(core, &owner);
            authority.command(owner, on, settings, is_current)
        });
        // Android can synchronously call back into native code; never dispatch under the mutex.
        ticket.is_some_and(|ticket| dispatch(ticket, on))
    }
    /// A newly negotiated state report is also restricted to the currently authorized saved link.
    pub(crate) fn report_to(core: &Core, owner: &Owner) -> Option<bool> {
        with_settings(&core.ring.authority, || core.store.get(), |_, settings| {
            owner.current_pair(settings, current(core, owner)).then(|| core.ring.snapshot())
        })
    }

    pub(crate) fn settings_changed(core: &Core) {
        let ticket = with_settings(&core.ring.authority, || core.store.get(), |authority, settings| {
            authority.settings_changed(settings)
        });
        if let Some(ticket) = ticket { dispatch(ticket, false); }
    }

    #[no_mangle]
    extern "system" fn Java_dev_lumen_screencast_Bridge_ringPermission(_: JNIEnv, _: JClass, ticket: jlong, on: jboolean) -> jint {
        let Some(core) = core::get() else { return 0 };
        with_settings(&core.ring.authority, || core.store.get(), |authority, settings| {
            authority.permission(ticket as u64, on != 0, settings, |owner| current(core, owner))
        })
    }

    #[no_mangle]
    extern "system" fn Java_dev_lumen_screencast_Bridge_ringState(_: JNIEnv, _: JClass, ticket: jlong, on: jboolean) {
        let Some(core) = core::get() else { return };
        // Android reports physical transitions on its main thread; an older alarm stopping is
        // still a real state change, but must not clear a newer queued command's ownership.
        core.ring.authority.lock().unwrap().reported(ticket as u64, on != 0);
        core.ring.actual.send_replace(on != 0);
    }

    #[no_mangle]
    extern "system" fn Java_dev_lumen_screencast_Bridge_stopRing(_: JNIEnv, _: JClass) {
        if let Some(core) = core::get() {
            let ticket = core.ring.authority.lock().unwrap().next(None);
            dispatch(ticket, false);
        }
    }
}
#[cfg(target_os = "android")]
pub(crate) use android::{command, report_to, settings_changed, RingState};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::SavedPc;
    fn owner(id: &str, key: u8, link: u64) -> Owner {
        Owner { pc: id.into(), key: [key; 32], link, remote: false }
    }
    fn settings() -> Settings {
        let mut settings = Settings::default();
        settings.link = true;
        settings.ring = true;
        settings.pcs = [("a", 1u8), ("b", 2u8)].into_iter().map(|(id, key)| SavedPc {
            id: id.into(), key_hash: lumen_link::to_hex(&[key; 32]), ..SavedPc::default()
        }).collect();
        settings
    }
    #[test]
    fn current_pair_and_epoch_control_start_but_any_current_pc_can_stop() {
        let mut authority = Authority::default();
        let mut settings = settings();
        assert!(authority.command(owner("a", 1, 1), true, &settings, false).is_none());
        assert!(authority.command(owner("a", 9, 1), true, &settings, true).is_none());
        let a = authority.command(owner("a", 1, 1), true, &settings, true).unwrap();
        assert_eq!(authority.permission(a, true, &settings, |_| false), 2);
        let b = authority.command(owner("b", 2, 2), true, &settings, true).unwrap();
        assert_eq!(authority.permission(a, true, &settings, |_| true), 0);
        authority.reported(a, false);
        assert_eq!(authority.permission(b, true, &settings, |_| true), 1);
        // Transport-only loss doesn't revoke a still saved owner's already playing alarm.
        assert_eq!(authority.settings_changed(&settings), None);
        settings.ring = false;
        assert!(authority.command(owner("a", 1, 1), true, &settings, true).is_none());
        let stop = authority.command(owner("a", 1, 1), false, &settings, true).unwrap();
        assert_eq!(authority.permission(stop, false, &settings, |_| false), 1);
        assert_eq!(authority.permission(b, true, &settings, |_| true), 0);
    }
    #[test]
    fn fresh_snapshot_under_ticket_lock_refuses_revoked_a_after_b() {
        let authority = Mutex::new(Authority::default());
        let mut latest = settings();
        // An A request can have been queued before a rekey, but must read the new permission
        // only after obtaining the ticket mutex. B has since acquired the current ticket.
        let stale_a = owner("a", 1, 1);
        latest.pcs[0].key_hash = lumen_link::to_hex(&[9; 32]);
        let snapshot = || {
            assert!(authority.try_lock().is_err(), "snapshot must be inside the ticket lock");
            latest.clone()
        };
        let b = with_settings(&authority, snapshot, |held, settings| {
            assert!(authority.try_lock().is_err(), "active-link check must use the same ordering");
            held.command(owner("b", 2, 2), true, settings, true).unwrap()
        });
        for (candidate, on) in [(stale_a, true), (owner("a", 1, 1), false)] {
            assert!(with_settings(&authority, snapshot, |held, settings| {
                held.command(candidate, on, settings, true)
            }).is_none());
        }
        let mut obsolete_change = latest.clone();
        obsolete_change.pcs.retain(|pc| pc.id != "b");
        assert!(!owner("b", 2, 2).may_start(&obsolete_change)); // a stale snapshot would revoke B
        // A delayed settings notification must also read the current settings, not an older
        // snapshot in which B was disabled or absent.
        assert_eq!(with_settings(&authority, snapshot, |held, settings| held.settings_changed(settings)), None);
        assert_eq!(with_settings(&authority, snapshot, |held, settings| held.permission(b, true, settings, |_| true)), 1);
        assert!(authority.try_lock().is_ok(), "dispatch can run after releasing the authority lock");
        // Reporting is allowed for a still-paired PC with Ring disabled, not a revoked generation.
        let mut disabled = latest.clone();
        disabled.ring = false;
        assert!(owner("b", 2, 2).current_pair(&disabled, true));
        assert!(!owner("b", 2, 2).current_pair(&disabled, false));
        assert!(!owner("a", 1, 1).current_pair(&disabled, true));
    }

    #[test]
    fn forget_rekey_or_disable_closes_the_pending_or_playing_request() {
        for change in 0..3 {
            let mut authority = Authority::default();
            let mut settings = settings();
            let ticket = authority.command(owner("a", 1, 1), true, &settings, true).unwrap();
            match change {
                0 => settings.pcs.retain(|pc| pc.id != "a"),
                1 => settings.pcs[0].key_hash = lumen_link::to_hex(&[3; 32]),
                _ => settings.link = false,
            }
            let stop = authority.settings_changed(&settings).unwrap();
            assert_eq!(authority.permission(ticket, true, &settings, |_| true), 0);
            assert_eq!(authority.permission(stop, false, &settings, |_| false), 1);
        }
        let mut remote = owner("a", 1, 1);
        remote.remote = true;
        assert!(Authority::default().command(remote, true, &settings(), true).is_none());
        assert!(lumen_link::message::features::goes_far(lumen_link::message::features::RING_STATE));
    }
}
