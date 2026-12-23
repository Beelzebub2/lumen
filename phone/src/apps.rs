//! The apps on this phone, for the page where the person chooses whose notifications go to PCs. Android takes a while
//! to name them all and to draw their icons, so a thread reads them while the page is open: first the names, then
//! the icons, a few at a time. Nothing of it is kept once the page closes, and none of it leaves the phone.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::ColorImage;
use jni::objects::{JByteArray, JValue};

use crate::jvm;
use crate::ui::App;

/// How often the icons read so far are shown.
const SHOW_EVERY: Duration = Duration::from_millis(150);

#[derive(Default)]
struct Reading {
    /// Counts up as the page opens and closes: a thread that reads for an earlier opening stops.
    turn: u64,
    apps: Option<Arc<Vec<App>>>,
}

static READING: Mutex<Reading> = Mutex::new(Reading { turn: 0, apps: None });

/// What is read so far; None until the names are.
pub fn read() -> Option<Arc<Vec<App>>> {
    READING.lock().unwrap().apps.clone()
}

/// The page opened, or the person came back to it: reads the apps, with icons of `side` pixels. What an earlier
/// reading found stays until this one has the names.
pub fn open(side: u32) {
    let turn = {
        let mut reading = READING.lock().unwrap();
        reading.turn += 1;
        reading.turn
    };
    let thread = std::thread::Builder::new().name("lumen-apps".into()).spawn(move || run(turn, side));
    if let Err(error) = thread {
        log::warn!("Can't read the apps: {error}");
        show(turn, &[]);
    }
}

pub fn close() {
    let mut reading = READING.lock().unwrap();
    reading.turn += 1;
    reading.apps = None;
}

fn run(turn: u64, side: u32) {
    let names = jvm::call_string("apps", "()Ljava/lang/String;", &[]).unwrap_or_default();
    let mut names: Vec<(String, String)> = serde_json::from_str(&names).unwrap_or_default();
    // The launcher doesn't show some apps that post notifications, such as Android's own parts.
    let posted = crate::core::get().map(|core| core.store.get().notification_apps).unwrap_or_default();
    for (app, label) in &posted {
        if !names.iter().any(|(known, _)| known == app) {
            names.push((app.clone(), label.clone()));
        }
    }
    let mut apps: Vec<App> = names.into_iter().map(|(app, label)| App { app, label, icon: None }).collect();
    // In the page's order, so the icons on screen come first.
    apps.sort_by_cached_key(|app| (!posted.contains_key(&app.app), app.label.to_lowercase()));
    if !show(turn, &apps) {
        return;
    }
    let mut shown = Instant::now();
    for index in 0..apps.len() {
        apps[index].icon = icon(&apps[index].app, side).map(Arc::new);
        if shown.elapsed() >= SHOW_EVERY {
            if !show(turn, &apps) {
                return;
            }
            shown = Instant::now();
        }
    }
    show(turn, &apps);
}

/// Hands the page what is read so far. False when the page closed or opened again meanwhile.
fn show(turn: u64, apps: &[App]) -> bool {
    {
        let mut reading = READING.lock().unwrap();
        if reading.turn != turn {
            return false;
        }
        reading.apps = Some(Arc::new(apps.to_vec()));
    }
    crate::android::redraw();
    true
}

/// An app's icon as Android draws it.
fn icon(app: &str, side: u32) -> Option<ColorImage> {
    let pixels = jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let app = env.new_string(app)?;
        let args = [JValue::Object(&app), JValue::Int(side as i32)];
        let pixels = env.call_static_method(class, "appIcon", "(Ljava/lang/String;I)[B", &args)?.l()?;
        if pixels.is_null() {
            return Ok(None);
        }
        env.convert_byte_array(JByteArray::from(pixels)).map(Some)
    })??;
    let side = side as usize;
    (pixels.len() == side * side * 4).then(|| ColorImage::from_rgba_premultiplied([side, side], &pixels))
}
