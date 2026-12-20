//! What Lumen's windows share, in the app and in its setup: drawing with Direct3D 11 ([`gfx`]), the window
//! frame, theme and controls ([`ui`]), and the few things asked of Windows about a window ([`system`]). On other
//! systems (the Android app) only the theme, controls, icons and brand mark are built.

#[cfg(windows)]
pub mod gfx;
#[cfg(feature = "sound")]
pub mod sound;
#[cfg(windows)]
pub mod system;
pub mod ui;
