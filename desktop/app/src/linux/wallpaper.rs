//! Linux stub for PC wallpaper watching.

use std::sync::Arc;

pub type Events = Arc<dyn Fn(Option<String>) + Send + Sync>;

pub struct Watcher;

impl Watcher {
    pub fn new(_events: Events) -> Watcher {
        Watcher
    }

    pub fn listen(&self, _on: bool) {}

    pub fn look(&self) {}
}
