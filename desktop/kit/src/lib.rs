//! What Lumen's windows share, in the app and in its setup: drawing with the graphics card ([`gfx`]: Direct3D 11 on
//! Windows, OpenGL on Linux), the window frame, theme and controls ([`ui`]), and the few things asked of the system
//! about a window ([`system`]). For the Android app only the theme, controls, icons and brand mark are built.

#[cfg(windows)]
pub mod gfx;
#[cfg(target_os = "linux")]
#[path = "gl/mod.rs"]
pub mod gfx;
pub mod picture;
pub mod release_origin;
#[cfg(feature = "sound")]
pub mod sound;
#[cfg(windows)]
pub mod system;
#[cfg(target_os = "linux")]
#[path = "system_linux.rs"]
pub mod system;
pub mod ui;
