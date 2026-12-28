//! What every window of the app shares.

use std::sync::Arc;

use winit::event_loop::EventLoopProxy;

use crate::desk::Desk;
use crate::discovery::Discovery;
use crate::explorer::Explorer;
use crate::gfx::Gpu;
use crate::store::Store;
use crate::sync::files::Files;
use crate::sync::link::Links;
use crate::sync::remote::Remote;
use crate::sync::shelf::Shelf;
use crate::update::Updater;
use crate::UserEvent;

pub struct Shared {
    pub gpu: Arc<Gpu>,
    pub store: Arc<Store>,
    pub discovery: Arc<Discovery>,
    pub updater: Arc<Updater>,
    pub links: Arc<Links>,
    pub files: Arc<Files>,
    pub shelf: Arc<Shelf>,
    pub explorer: Arc<Explorer>,
    pub remote: Arc<Remote>,
    pub desk: Arc<Desk>,
    pub runtime: tokio::runtime::Handle,
    pub proxy: EventLoopProxy<UserEvent>,
    /// How phones list this PC once it is saved there.
    pub pc_name: String,
}
