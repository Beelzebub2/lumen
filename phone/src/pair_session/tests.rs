use super::*;
use crate::data::{Incoming, Result};
use crate::store::Store;
use crate::transfer_guard::Guarded;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::oneshot;

fn pc(id: &str, generation: char) -> SavedPc {
    SavedPc { id: id.into(), name: id.into(), key_hash: generation.to_string().repeat(64), ..Default::default() }
}

struct TestStore(Store, std::path::PathBuf);

impl TestStore {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("pds-lease-{}", crate::store::new_device_id()));
        std::fs::create_dir(&path).unwrap();
        Self(Store::open(&path), path)
    }

    fn set(&self, pcs: &[SavedPc]) {
        self.0.update(|settings| settings.pcs = pcs.to_vec());
    }
}

impl Drop for TestStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.1.join("settings.json"));
        let _ = std::fs::remove_dir(&self.1);
    }
}

#[test]
fn same_id_rotation_invalidates_only_old_grants_and_rejects_delayed_handshake() {
    let store = TestStore::new();
    let (a, b, replacement) = (pc("alpha", 'a'), pc("beta", 'b'), pc("alpha", 'c'));
    store.set(&[a.clone(), b.clone()]);
    let viewers = [&a, &b].map(|p| store.0.lease(p, Purpose::Screen).unwrap());
    let data = [&a, &b].map(|p| store.0.lease(p, Purpose::Data).unwrap());
    store.set(&[replacement.clone(), b]);
    assert!(!viewers[0].active() && !data[0].active());
    assert!(viewers[1].active() && data[1].active());
    assert!(store.0.lease(&a, Purpose::Screen).is_none());
    assert!(store.0.lease(&a, Purpose::Data).is_none());
    assert!(store.0.lease(&replacement, Purpose::Screen).unwrap().active());
    assert!(store.0.lease(&replacement, Purpose::Data).unwrap().active());
}

#[test]
fn queued_input_for_forgotten_or_departed_viewer_is_not_dispatched() {
    let store = TestStore::new();
    let (a, b) = (pc("alpha", 'a'), pc("beta", 'b'));
    store.set(&[a.clone(), b.clone()]);
    let mut inputs = Inputs::default();
    inputs.attach(1, store.0.lease(&a, Purpose::Screen).unwrap());
    inputs.attach(2, store.0.lease(&b, Purpose::Screen).unwrap());
    inputs.attach(3, Lease::default()); // unsaved PIN viewer
    store.set(&[b]);
    assert!(!inputs.allows(1));
    assert!(inputs.allows(2) && inputs.allows(3));
    store.set(&[]);
    assert!(!inputs.allows(2));
    assert!(inputs.allows(3));
    inputs.detach(3);
    assert!(!inputs.allows(3));
}

#[tokio::test]
async fn forget_wakes_blocked_viewer_and_beats_already_queued_work() {
    let store = TestStore::new();
    let a = pc("alpha", 'a');
    store.set(std::slice::from_ref(&a));
    let idle = store.0.lease(&a, Purpose::Screen).unwrap();
    let queued = idle.clone();
    let (polled, waiting) = oneshot::channel();
    let session = tokio::spawn(async move {
        idle.during(async {
            let _ = polled.send(());
            std::future::pending::<()>().await;
        }).await
    });
    waiting.await.unwrap();
    store.set(&[]);
    assert!(session.await.unwrap().is_none());
    assert!(queued.during(async { panic!("revoked media/input work ran") }).await.is_none());
}

#[test]
fn disabling_link_stops_only_data_and_old_grant_stays_closed_after_reenable() {
    let store = TestStore::new();
    let a = pc("alpha", 'a');
    store.set(std::slice::from_ref(&a));
    let data = store.0.lease(&a, Purpose::Data).unwrap();
    let screen = store.0.lease(&a, Purpose::Screen).unwrap();
    store.0.update(|settings| settings.pcs[0].last_seen_at += 1);
    assert!(data.active() && screen.active());
    store.0.update(|settings| settings.link = false);
    assert!(!data.active() && screen.active());
    assert!(store.0.lease(&a, Purpose::Data).is_none());
    store.0.update(|settings| settings.link = true);
    assert!(!data.active() && store.0.lease(&a, Purpose::Data).unwrap().active());
}

struct Destination(Arc<AtomicUsize>);

impl Write for Destination {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.fetch_add(data.len(), Ordering::SeqCst);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

impl Incoming for Destination {
    fn keep(self: Box<Self>) -> Result<String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok("synthetic".into())
    }
}

#[tokio::test]
async fn delayed_file_worker_cannot_read_write_or_publish_after_rotation() {
    let store = TestStore::new();
    let a = pc("alpha", 'a');
    store.set(std::slice::from_ref(&a));
    let lease = store.0.lease(&a, Purpose::Data).unwrap();
    let before = Arc::new(AtomicUsize::new(0));
    let input: Box<dyn Incoming> = Box::new(Destination(before.clone()));
    let mut write = Box::new(Guarded(lease.clone(), input));
    let mut read = Guarded(lease, io::Cursor::new([1u8, 2]));
    write.write_all(&[1, 2]).unwrap();
    assert_eq!(read.read(&mut [0]).unwrap(), 1);
    let (go, wait) = oneshot::channel();
    let job = tokio::task::spawn_blocking(move || {
        wait.blocking_recv().unwrap();
        assert_eq!(read.read(&mut [0]).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(write.write_all(&[3]).is_err());
        assert!(write.flush().is_err());
        assert!(write.keep().is_err());
    });
    store.set(&[pc("alpha", 'b')]);
    go.send(()).unwrap();
    job.await.unwrap();
    assert_eq!(before.load(Ordering::SeqCst), 2);
}

#[test]
fn revoked_final_publication_drops_the_real_staged_file() {
    let store = TestStore::new();
    let a = pc("alpha", 'a');
    store.set(std::slice::from_ref(&a));
    let lease = store.0.lease(&a, Purpose::Data).unwrap();
    let mut file = crate::folders::NewFile::create(&store.1, "", "synthetic.txt", None).unwrap();
    file.write_all(b"fixture").unwrap();
    let kept = Box::new(file).keep_if(&|| {
        // This is the last check, after flushing the staged bytes.
        store.set(&[]);
        lease.active()
    });
    assert!(kept.is_err());
    assert!(!store.1.join("synthetic.txt").exists());
    assert!(std::fs::read_dir(&store.1).unwrap().all(|p| p.unwrap().file_name() == "settings.json"));
}
