// Lumen Setup: installs the Lumen desktop app for the current user, and removes it again.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod payload;
mod setup;
mod system;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::window::Color;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use setup::{Failure, Mode, Plan, Progress};

struct Session {
    plan: Plan,
    /// Set while files are being changed, so the window can't be closed halfway.
    working: AtomicBool,
}

#[tauri::command]
fn overview(session: State<'_, Arc<Session>>) -> setup::Overview {
    setup::overview(&session.plan)
}

#[tauri::command]
async fn install(
    session: State<'_, Arc<Session>>,
    desktop_shortcut: bool,
    on_progress: Channel<Progress>,
) -> Result<(), Failure> {
    let session = Arc::clone(&session);
    work(session, move |plan| {
        setup::install(plan, desktop_shortcut, |progress| {
            let _ = on_progress.send(progress);
        })
    })
    .await
}

#[tauri::command]
async fn uninstall(
    session: State<'_, Arc<Session>>,
    remove_data: bool,
    on_progress: Channel<Progress>,
) -> Result<(), Failure> {
    let session = Arc::clone(&session);
    work(session, move |plan| {
        setup::uninstall(plan, remove_data, |progress| {
            let _ = on_progress.send(progress);
        })
    })
    .await
}

/// Starts the installed Lumen and closes the setup.
#[tauri::command]
fn open_lumen(app: AppHandle, session: State<'_, Arc<Session>>) -> Result<(), Failure> {
    setup::launch(&session.plan)?;
    app.exit(0);
    Ok(())
}

/// Runs a change off the window's thread, one at a time.
async fn work(
    session: Arc<Session>,
    job: impl FnOnce(&Plan) -> Result<(), Failure> + Send + 'static,
) -> Result<(), Failure> {
    if session.working.swap(true, Ordering::SeqCst) {
        return Err(Failure::failed("Setup is already working."));
    }
    let worker = Arc::clone(&session);
    let result = tauri::async_runtime::spawn_blocking(move || job(&worker.plan))
        .await
        .unwrap_or_else(|error| Err(Failure::failed(error.to_string())));
    session.working.store(false, Ordering::SeqCst);
    result
}

fn main() {
    if system::another_setup_is_open() {
        if !system::show_other_setup() {
            system::show_note("Lumen Setup is already open.");
        }
        return;
    }
    if !system::webview2_installed() {
        system::offer_webview2();
        return;
    }
    // Work from the temp folder, so neither this process nor its WebView2 helpers hold the install folder open.
    let _ = std::env::set_current_dir(std::env::temp_dir());

    let plan = Plan::from_args();
    let title = if plan.mode == Mode::Install { "Lumen Setup" } else { "Uninstall Lumen" };
    let session = Arc::new(Session { plan, working: AtomicBool::new(false) });

    let result = tauri::Builder::default()
        .manage(session)
        .invoke_handler(tauri::generate_handler![overview, install, uninstall, open_lumen])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<Arc<Session>>().working.load(Ordering::SeqCst) {
                    api.prevent_close();
                }
            }
        })
        .setup(move |app| {
            let window = WebviewWindowBuilder::new(app, "setup", WebviewUrl::App("index.html".into()))
                .title(title)
                .inner_size(540.0, 380.0)
                .resizable(false)
                .maximizable(false)
                .decorations(false)
                .shadow(true)
                .center()
                .background_color(Color(14, 13, 11, 255))
                // Its browser data is throwaway, so it goes to the temp folder instead of a folder of its own.
                .data_directory(std::env::temp_dir().join("Lumen Setup"))
                .build();
            if let Err(error) = window {
                system::show_error(&format!("Lumen Setup couldn't open its window.\n\n{error}"));
                app.handle().exit(1);
            }
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(error) = result {
        system::show_error(&format!("Lumen Setup couldn't start.\n\n{error}"));
    }
}
