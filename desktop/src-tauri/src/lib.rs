//! Lumen for the desktop: lists the phones that share their screen on this network and opens each one in its
//! own window. The windows show the same viewer page the phone serves, bundled here so that it runs as a
//! secure page and may capture this PC's screen for the phone.

mod discovery;
mod update;

use std::sync::Arc;

use discovery::{window_label, Discovery, Phone, Snapshot};
use update::{UpdateState, Updater};
use tauri::window::Color;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// Must match `additionalBrowserArgs` in tauri.conf.json: every window shares one WebView2 environment.
/// The first part keeps Tauri's defaults; the second lets the phone's sound start without a click.
const BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required";
const BACKGROUND: Color = Color(14, 13, 11, 255);

#[tauri::command]
fn phones(discovery: State<'_, Arc<Discovery>>) -> Snapshot {
    discovery.snapshot()
}

#[tauri::command]
fn searching(discovery: State<'_, Arc<Discovery>>) -> bool {
    discovery.is_searching()
}

#[tauri::command]
async fn search(discovery: State<'_, Arc<Discovery>>) -> Result<usize, String> {
    let discovery = Arc::clone(&discovery);
    Ok(discovery.search().await)
}

#[tauri::command]
async fn add_phone(discovery: State<'_, Arc<Discovery>>, address: String) -> Result<Phone, String> {
    let discovery = Arc::clone(&discovery);
    discovery.add(&address).await
}

/// Opens the phone's window, or brings it to the front. Async: creating windows from a synchronous command
/// deadlocks on Windows.
#[tauri::command]
async fn open_phone(app: AppHandle, discovery: State<'_, Arc<Discovery>>, id: String) -> Result<(), String> {
    let phone = discovery.phone(&id).ok_or("This phone is no longer on the network.")?;
    let label = window_label(&phone.id);
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }

    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("host", &phone.address)
        .append_pair("id", &phone.id)
        .append_pair("name", &phone.name)
        .append_pair("desktop", "1");
    // The phone lists this PC by this name once it is saved there.
    if let Some(name) = computer_name() {
        query.append_pair("pc", &name);
    }
    let query = query.finish();
    let (width, height) = first_size(&app);
    WebviewWindowBuilder::new(&app, label, WebviewUrl::App(format!("viewer/index.html?{query}").into()))
        .title(format!("{} · Lumen", phone.name))
        .inner_size(width, height)
        .min_inner_size(240.0, 240.0)
        .decorations(false)
        .shadow(true)
        .resizable(true)
        .center()
        .background_color(BACKGROUND)
        .additional_browser_args(BROWSER_ARGS)
        .build()
        .map_err(|error| format!("Could not open a window: {error}"))?;
    discovery.publish();
    Ok(())
}

/// The computer's name as Windows shows it under Settings > System > About.
#[cfg(windows)]
fn computer_name() -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};

    let mut size = 0u32;
    // The first call fails on purpose and reports the size needed, ending null included.
    let _ = unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, None, &mut size) };
    let mut buffer = vec![0u16; size as usize];
    unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(buffer.as_mut_ptr())), &mut size) }.ok()?;
    buffer.truncate(size as usize);
    String::from_utf16(&buffer).ok().filter(|name| !name.trim().is_empty())
}

#[cfg(not(windows))]
fn computer_name() -> Option<String> {
    std::env::var("HOSTNAME").ok().filter(|name| !name.trim().is_empty())
}

/// Room around the picture in a phone window, as the viewer page lays it out: the title bar above it (--title
/// in desktop.css) and the strip of controls on its right (--strip in app.css).
const TITLE_BAR: f64 = 40.0;
const CONTROL_STRIP: f64 = 52.0;

/// A phone-shaped window that fits the screen; the page refits it once the first frame shows the real shape.
fn first_size(app: &AppHandle) -> (f64, f64) {
    let available = app
        .get_webview_window("main")
        .and_then(|main| main.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())
        .map(|monitor| {
            let area = monitor.work_area().size;
            let scale = monitor.scale_factor();
            (area.width as f64 / scale, area.height as f64 / scale)
        })
        .unwrap_or((1280.0, 800.0));
    let height = (available.1 * 0.82).min(860.0).max(320.0);
    let width = ((height - TITLE_BAR) * 9.0 / 19.5 + CONTROL_STRIP).min(available.0 * 0.9);
    (width.round(), height.round())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Whether a newer Lumen is downloaded and waiting for a restart.
#[tauri::command]
fn update_state(updater: State<'_, Updater>) -> UpdateState {
    updater.state()
}

/// Hands over to the downloaded setup, which replaces Lumen and opens it again.
#[tauri::command]
fn install_update(app: AppHandle, updater: State<'_, Updater>) -> Result<(), String> {
    updater.install()?;
    app.exit(0);
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .manage(Updater::new())
        .setup(|app| {
            let discovery = Discovery::start(app.handle());
            app.manage(discovery);
            Updater::start(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            // The list shows which phones have a window. The closed window leaves the app's window list just
            // after this event, so tell the list a moment later.
            if matches!(event, WindowEvent::Destroyed) && window.label().starts_with("phone-") {
                if let Some(discovery) = window.app_handle().try_state::<Arc<Discovery>>() {
                    let discovery = Arc::clone(&discovery);
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                        discovery.publish();
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            phones,
            searching,
            search,
            add_phone,
            open_phone,
            update_state,
            install_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running Lumen");
}
