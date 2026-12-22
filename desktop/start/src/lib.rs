//! Lumen's phone panel in the Windows 11 Start menu.
//!
//! Start keeps a panel beside it that Windows gives to Phone Link only. Lumen's app loads this module into Start's
//! process with a window hook, and the module puts Lumen's own panel there, drawn with the controls Start itself is
//! made of. Nothing in Windows is changed: no file, no setting. When Lumen quits or the panel is turned off, the
//! module takes its panel out again and Start is as it was.
//!
//! This code runs inside Start, so a mistake here could close it. Every way in goes through [`guard`], nothing here
//! waits on the window thread, and all the work that can live in Lumen's app does.

#![cfg(windows)]

#[allow(warnings, clippy::all)]
#[rustfmt::skip]
mod bindings;
mod message;
mod panel;
mod picture;
mod pipe;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, Ordering};

use windows_core::{HSTRING, PCWSTR};

use bindings::{
    CallNextHookEx, CoIncrementMTAUsage, CoreDispatcher, CoreDispatcherPriority, DispatchedHandler, GetModuleHandleExW, RegisterWindowMessageW, Window,
    CWPSTRUCT,
};

/// Counts how often Lumen attached, so that a session that ends late does not take away its successor's panel.
static SESSION: AtomicU32 = AtomicU32::new(0);

/// Runs `work` so that a panic in it ends there instead of taking Start down.
fn guard(work: impl FnOnce()) {
    let _ = catch_unwind(AssertUnwindSafe(work));
}

/// Runs `work` on Start's window thread, soon.
fn on_window_thread(dispatcher: &CoreDispatcher, work: impl Fn() + Send + Sync + 'static) {
    let handler = DispatchedHandler::new(move || guard(&work));
    let _ = dispatcher.RunAsync(CoreDispatcherPriority::Normal, &handler);
}

/// The window hook Lumen sets on Start's window thread. Lumen then sends that window one message, with its process id.
///
/// # Safety
/// Only Windows calls this, as a WH_CALLWNDPROC hook.
#[no_mangle]
pub unsafe extern "system" fn lumen_start_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    if code >= 0 && lparam != 0 {
        let sent = unsafe { &*(lparam as *const CWPSTRUCT) };
        let attach = unsafe { RegisterWindowMessageW(PCWSTR(HSTRING::from(message::ATTACH).as_ptr())) };
        if sent.message == attach {
            let lumen = sent.wParam as u32;
            guard(|| {
                let _ = attach_to(lumen);
            });
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam as _, lparam as _) as isize }
}

/// Starts a session with the Lumen that runs as process `lumen`. Runs on Start's window thread.
fn attach_to(lumen: u32) -> windows_core::Result<()> {
    // Not the window of a XAML app: this is not Start.
    let dispatcher = Window::Current()?.Dispatcher()?;
    // The module stays loaded once it was here. Unloading it while Start may still hold a handler would crash Start.
    const PIN: u32 = 1;
    const FROM_ADDRESS: u32 = 4;
    let mut module = std::ptr::null_mut();
    let here = lumen_start_hook as *const () as *const u16;
    unsafe { GetModuleHandleExW(PIN | FROM_ADDRESS, PCWSTR(here), &mut module) }.ok()?;
    let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = std::thread::Builder::new().name("lumen-start".into()).spawn(move || {
        guard(|| {
            let mut cookie = unsafe { std::mem::zeroed() };
            let _ = unsafe { CoIncrementMTAUsage(&mut cookie) };
            pipe::run(lumen, session, &dispatcher);
        });
    });
    Ok(())
}
