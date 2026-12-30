//! Lumen for Android, in Rust. The activity and services are thin Java classes that Android needs by name; they
//! load this library and hand everything else to it: the window and its UI, the web server viewers connect to,
//! WebRTC, the screen and sound encoders, and the link with saved PCs.
//!
//! What runs only on the phone sits behind `cfg(target_os = "android")`; the rest is plain Rust and tested on the
//! PC with `cargo test -p lumen-phone`.

#[cfg(any(target_os = "android", test))]
mod admission;
#[cfg(any(target_os = "android", test))]
mod lan_socket;
pub mod command;
pub mod data;
pub mod desk;
pub mod folders;
pub mod gate;
pub mod glance;
pub mod meter;
pub mod net;
pub mod page;
#[cfg(any(target_os = "android", test))]
mod pair_session;
#[cfg(any(target_os = "android", test))]
mod transfer_guard;
#[cfg(any(target_os = "android", test))]
mod ring;
pub mod peer;
#[cfg(not(target_os = "android"))]
pub mod pretend;
pub mod privacy;
#[cfg(not(feature = "play-distribution"))]
pub mod releases;
pub mod shape;
pub mod sizing;
pub mod store;
pub mod touch;
pub mod ui;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod apps;
#[cfg(target_os = "android")]
mod audio_out;
#[cfg(target_os = "android")]
mod control;
#[cfg(target_os = "android")]
pub mod core;
#[cfg(target_os = "android")]
mod decoder;
#[cfg(target_os = "android")]
mod encoder;
#[cfg(target_os = "android")]
mod greet;
#[cfg(target_os = "android")]
mod jvm;
#[cfg(target_os = "android")]
mod link;
#[cfg(target_os = "android")]
mod remote;
#[cfg(target_os = "android")]
mod present;
#[cfg(target_os = "android")]
mod share;
#[cfg(target_os = "android")]
mod server;
#[cfg(target_os = "android")]
mod shelf;
#[cfg(target_os = "android")]
mod signal;
#[cfg(target_os = "android")]
mod sound;
#[cfg(target_os = "android")]
mod speaker;
#[cfg(all(target_os = "android", not(feature = "play-distribution")))]
mod updates;
#[cfg(target_os = "android")]
mod widgets;

/// Sends `log` to Android's log, tagged Lumen, and panics with it; once.
#[cfg(target_os = "android")]
pub fn logging() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("PhoneDeskSync"));
        // Panics would otherwise go to stderr, which Android throws away.
        std::panic::set_hook(Box::new(|info| log::error!("{info}")));
    });
}
