//! Only Windows has a Start menu, so there is never a panel to bring there.

use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use super::message::State;
use super::{StartEvent, Status};

#[allow(dead_code)]
pub struct Report {
    pub status: Arc<Mutex<Status>>,
    pub events: Arc<dyn Fn(StartEvent) + Send + Sync>,
}

pub fn available() -> bool {
    false
}

pub async fn run(_states: watch::Receiver<Option<State>>, _report: Report) {}
