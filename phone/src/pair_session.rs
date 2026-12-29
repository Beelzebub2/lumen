//! Runtime capabilities for local sessions. A lease contains no pairing secret and cannot be revived:
//! replacing a PC, even under the same ID, drops the old sender and wakes every holder.
use std::collections::BTreeMap;
use std::future::Future;
use tokio::sync::watch;

use crate::gate::SavedPc;
use crate::store::Settings;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Purpose {
    Screen,
    Data,
}

#[derive(Default)]
pub(crate) struct Sessions(BTreeMap<(String, Purpose), watch::Sender<()>>);

fn current<'a>(settings: &'a Settings, id: &str) -> Option<&'a SavedPc> {
    settings.pcs.iter().find(|pc| pc.id == id)
}

impl Sessions {
    pub fn bind(&mut self, settings: &Settings, authenticated: &SavedPc, purpose: Purpose) -> Option<Lease> {
        let saved = current(settings, &authenticated.id)?;
        if saved.key_hash != authenticated.key_hash || (purpose == Purpose::Data && !settings.link) {
            return None;
        }
        let tx = self.0.entry((saved.id.clone(), purpose)).or_insert_with(|| watch::channel(()).0);
        Some(Lease(Some(tx.subscribe())))
    }

    pub fn changed(&mut self, before: &Settings, after: &Settings) {
        self.0.retain(|(id, purpose), _| {
            let Some(old) = current(before, id) else { return false };
            (*purpose != Purpose::Data || after.link) && current(after, id).is_some_and(|new| new.key_hash == old.key_hash)
        });
    }
}

/// A PIN-only guest (and a remote session with its own lifetime) relies on the existing share controls.
#[derive(Clone, Default)]
pub(crate) struct Lease(Option<watch::Receiver<()>>);

impl Lease {
    pub fn active(&self) -> bool {
        self.0.as_ref().is_none_or(|rx| rx.has_changed().is_ok())
    }

    /// Drop even a blocked handshake write, WebRTC setup, or idle transfer when the saved grant ends.
    pub async fn during<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let Some(mut rx) = self.0.clone() else { return Some(work.await) };
        tokio::select! {
            biased;
            _ = rx.changed() => None,
            result = work => Some(result),
        }
    }
}

/// A queued Android accessibility command carries a viewer ID, never a PC ID. Re-check on the
/// accessibility worker before executing, even if the command was valid when enqueued.
#[derive(Default)]
pub(crate) struct Inputs(BTreeMap<u64, Lease>);

impl Inputs {
    pub fn attach(&mut self, viewer: u64, lease: Lease) { self.0.insert(viewer, lease); }
    pub fn detach(&mut self, viewer: u64) { self.0.remove(&viewer); }
    pub fn allows(&self, viewer: u64) -> bool { self.0.get(&viewer).is_some_and(Lease::active) }
}

#[cfg(test)]
mod tests;
