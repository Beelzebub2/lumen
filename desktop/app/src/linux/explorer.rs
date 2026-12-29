//! Linux stub for the Windows File Explorer Cloud Files integration.

use std::path::PathBuf;
use std::sync::Arc;

use super::{ExplorerAction, PhoneSpec};
use crate::sync::data::Door;

type Doors = Arc<dyn Fn(&str) -> Option<Door> + Send + Sync>;

pub fn available() -> bool {
    false
}

pub fn is_packaged() -> bool {
    false
}

pub struct Explorer;

impl Explorer {
    pub fn new(
        _runtime: tokio::runtime::Handle,
        _doors: Doors,
        _changed: Arc<dyn Fn() + Send + Sync>,
        _action: Arc<dyn Fn(ExplorerAction) + Send + Sync>,
    ) -> Arc<Explorer> {
        Arc::new(Explorer)
    }

    pub fn sync(self: &Arc<Self>, _enabled: bool, _phones: Vec<PhoneSpec>) {}

    pub fn path(&self, _phone_id: &str) -> Option<PathBuf> {
        None
    }

    pub fn open(&self, _phone_id: &str, _subpath: &[String]) -> Result<(), String> {
        Err("File Explorer integration is Windows-only".into())
    }

    pub fn refresh(&self, _phone_id: &str) {}

    pub fn shutdown(&self) {}
}
