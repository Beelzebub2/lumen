//! The settings: a list of pages, and the pages. The PCs page has its rows in [`super::pcs`].

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{pos2, vec2, Align2, ColorImage, Id, Rect, TextureId, TextureOptions, Ui, UiBuilder};
use lumen_kit::ui::form::{Card, Page};
use lumen_kit::ui::icons;
use lumen_kit::ui::widgets::{self, Kind};
use lumen_kit::ui::theme;

use super::{access, change, column, entry, pcs, update, Action, Control, Nav, Need, Screen, Shortcut, Update, View, GAP, ROUND};
use crate::store::{Resolution, Settings, BITRATES_MBPS, FRAME_RATES};

/// Between groups of cards.
const APART: f32 = 30.0;

pub fn draw(ui: &mut Ui, area: Rect, shift: f32, nav: &mut Nav, view: &View, now: f64, screen: Screen) -> Option<Action> {
    let mut action = None;
    let page = column(area.min.x + shift, area.width());
    // A page in the bar has no way back above it, only its name.
    let tab = screen.is_tab();
    let bar = Rect::from_min_size(area.min, vec2(area.width(), if tab { 20.0 } else { 68.0 }));
    let back = Rect::from_center_size(pos2(page.left + 24.0, bar.center().y), vec2(48.0, 48.0));
    if !tab && widgets::icon_button(ui, Id::unique("back"), back, &icons::ARROW_BACK, ROUND, "Back").clicked() {
        nav.back(now);
        return None;
    }
    // The rows go on under Android's navigation bar and end above it, or end at Lumen's own bar.
    let end = if tab && area.max.x - area.min.x <= area.height() { area.max.y } else { ui.ctx().content_rect().max.y };
    let top = if tab { area.min.y } else { bar.max.y };
    let body = Rect::from_min_max(pos2(area.min.x, top), pos2(area.max.x, end));
    let mut offset: f32 = 0.0;
    ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
        let scrolled = egui::ScrollArea::vertical().id_salt(("screen", screen as u8)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.add_space(bar.max.y - top);
            title(ui, &page, screen);
            match screen {
                Screen::Settings => root(ui, &page, nav, view, now, &mut action),
                Screen::Sharing => sharing(ui, &page, view, &mut action),
                Screen::Control => control(ui, &page, nav, view, now, &mut action),
                Screen::Access => access::page(ui, &page, nav, view, now, &mut action),
                Screen::KeepAccess => access::keep(ui, &page, view, &mut action),
                Screen::Pcs => pcs::page(ui, &page, nav, view, &mut action),
                Screen::Link => link(ui, &page, nav, view, now, &mut action),
                Screen::Notifications => notifications(ui, &page, nav, view, now, &mut action),
                Screen::Apps => apps(ui, &page, nav, view, &mut action),
                Screen::Clipboard => clipboard(ui, &page, nav, view, now, &mut action),
                Screen::Files => files(ui, &page, view, &mut action),
                Screen::Texts => texts(ui, &page, view, &mut action),
                Screen::Shortcuts => shortcuts(ui, &page, view, &mut action),
                Screen::About => about(ui, &page, nav, view, &mut action),
                Screen::Home => {}
            }
            ui.add_space(36.0 + end - area.max.y);
        });
        offset = scrolled.state.clamped_offset().y;
    });
    if tab {
        // What scrolls away fades out below Android's bar.
        let above = Rect::from_min_size(body.min, vec2(body.width(), 24.0));
        let shade = theme::bg().gamma_multiply((offset / 24.0).clamp(0.0, 1.0));
        widgets::gradient_v(ui.painter(), above, &[(0.0, shade), (1.0, egui::Color32::TRANSPARENT)]);
        return action;
    }
    // The large title scrolls away under the bar, where a small one takes its place.
    let shown = ((offset - 20.0) / 24.0).clamp(0.0, 1.0);
    if shown > 0.0 {
        let at = pos2(back.max.x + 14.0, bar.center().y);
        ui.painter().text(at, Align2::LEFT_CENTER, screen.title(), theme::semibold(19.0), theme::TEXT.gamma_multiply(shown));
        ui.painter().hline(area.x_range(), bar.max.y, egui::Stroke::new(1.0, theme::hairline().gamma_multiply(shown)));
    }
    action
}

/// The page's name, large, and what the page is for.
fn title(ui: &mut Ui, page: &Page, screen: Screen) {
    let lede = match screen {
        Screen::Home | Screen::Settings | Screen::About => "",
        Screen::Sharing => "How this phone's picture and sound go to your PC.",
        Screen::Control => "Use this phone from the PhoneDeskSync window on your PC.",
        Screen::Access if cfg!(feature = "play-distribution") => "Android's switch that lets your paired PC control this phone.",
        Screen::Access => "Android's switch that lets your PC control this phone, and sends copies right away.",
        Screen::KeepAccess if cfg!(feature = "play-distribution") => "Only you can restore access in Android's settings.",
        Screen::KeepAccess => "One command from a PC lets PhoneDeskSync turn its access back on by itself.",
        Screen::Pcs => "Saved PCs connect without the PIN.",
        Screen::Link => "Keeps this phone and your PCs in touch, even when you aren't sharing.",
        Screen::Notifications => "Read and answer them on your PC.",
        Screen::Apps => "Whose notifications show on your PC.",
        Screen::Clipboard => "Copy on one, paste on the other.",
        Screen::Files => "Send files both ways, and open what is on this phone on your PC.",
        Screen::Texts => "Text and answer calls from your PC, with this phone and its number.",
        Screen::Shortcuts => "Use PhoneDeskSync without opening it.",
    };
    if screen == Screen::About {
        return;
    }
    ui.add_space(6.0);
    let page = Page { left: page.left + 2.0, width: page.width - 4.0, sizes: page.sizes };
    page.heading(ui, screen.title(), lede);
}

fn root(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let mut card = Card::begin(ui, page);
    if card.link(ui, "link", &icons::LINK, "Link", &link_summary(view)) {
        nav.open(Screen::Link, now);
    }
    if card.link(ui, "notifications", &icons::BELL, "Notifications", &notifications_summary(view)) {
        nav.open(Screen::Notifications, now);
    }
    if card.link(ui, "clipboard", &icons::CLIPBOARD, "Clipboard", clipboard_summary(view)) {
        nav.open(Screen::Clipboard, now);
    }
    if card.link(ui, "files", &icons::FOLDER, "Files and photos", &files_summary(view)) {
        nav.open(Screen::Files, now);
    }
    if card.link(ui, "texts", &icons::CHAT, "Texts and calls", &texts_summary(view)) {
        nav.open(Screen::Texts, now);
    }
    card.end(ui);
    page.space(ui, GAP);
    let mut card = Card::begin(ui, page);
    if card.link(ui, "sharing", &icons::PRESENT, "Screen sharing", &sharing_summary(&view.settings)) {
        nav.open(Screen::Sharing, now);
    }
    if card.link(ui, "control", &icons::POINTER, "Control from your PC", control_summary(view)) {
        nav.open(Screen::Control, now);
    }
    card.end(ui);
    page.space(ui, GAP);
    let mut card = Card::begin(ui, page);
    let detail = "AMOLED turns PhoneDeskSync black, which saves battery on an OLED screen.";
    let amoled = view.settings.amoled;
    if let Some(index) = card.icon(&icons::THEME, amoled).choice(ui, "theme", "Theme", detail, &["Dark", "AMOLED"], amoled as usize, true) {
        change(action, move |settings| settings.amoled = index == 1);
    }
    if card.link(ui, "shortcuts", &icons::APPS, "Shortcuts", "Widgets and a Quick Settings button") {
        nav.open(Screen::Shortcuts, now);
    }
    if card.link(ui, "about", &icons::INFO, "About", &about_summary(view)) {
        nav.open(Screen::About, now);
    }
    card.end(ui);
}

fn sharing(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let labels: Vec<&str> = Resolution::ALL.iter().map(|resolution| resolution.label()).collect();
    let current = Resolution::ALL.iter().position(|resolution| *resolution == settings.resolution).unwrap_or(0);
    let detail = "Lower is softer, and lighter on Wi-Fi and battery.";
    if let Some(index) = card.choice(ui, "resolution", "Resolution", detail, &labels, current, true) {
        let resolution = Resolution::ALL[index];
        change(action, move |settings| settings.resolution = resolution);
    }
    let rates: Vec<u32> = FRAME_RATES.iter().copied().filter(|rate| view.max_fps == 0 || *rate <= view.max_fps.max(60)).collect();
    let labels: Vec<String> = rates.iter().map(|rate| rate.to_string()).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current = rates.iter().position(|rate| *rate == settings.fps).unwrap_or(0);
    let detail = if view.max_fps > 0 { format!("Pictures a second. This screen shows up to {}.", view.max_fps) } else { "Pictures a second.".to_string() };
    if let Some(index) = card.choice(ui, "fps", "Frame rate", &detail, &labels, current, true) {
        let fps = rates[index];
        change(action, move |settings| settings.fps = fps);
    }
    let labels: Vec<String> = BITRATES_MBPS.iter().map(|mbps| mbps.to_string()).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current = BITRATES_MBPS.iter().position(|mbps| *mbps == settings.bitrate_mbps).unwrap_or(0);
    let detail = "The most megabits a second PhoneDeskSync sends. It sends less on its own when Wi-Fi is busy.";
    if let Some(index) = card.choice(ui, "bitrate", "Top quality", detail, &labels, current, true) {
        let mbps = BITRATES_MBPS[index];
        change(action, move |settings| settings.bitrate_mbps = mbps);
    }
    let detail = "Send what the phone plays, such as videos and games, from every app even while you share one. Never the microphone.";
    if let Some(on) = card.icon(&icons::SPEAKER, false).switch(ui, "sound", "Phone sound", detail, settings.sound, true) {
        change(action, move |settings| settings.sound = on);
    }
    card.end(ui);
    if view.sharing {
        page.note(ui, "Changes apply the next time you share.", theme::AMBER);
    }
}

fn control(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let mut card = Card::begin(ui, page);
    if view.control == Control::Setup {
        let detail = "Click, scroll, type and change the volume from the PhoneDeskSync window on your PC. Android has to allow it first.";
        let (title, detail, label) = access::trouble(view.access).unwrap_or(("Let your PC control this phone", detail, "Set up"));
        if entry(ui, &mut card, "setup", (&icons::POINTER, true), title, detail, &[(None, label, Kind::Primary)]).1.is_some() {
            access::turn_on(nav, view, now, action);
        }
    } else {
        let detail = "PCs that watch this phone can click, scroll, type and change the volume.";
        if let Some(on) = card.icon(&icons::POINTER, view.control == Control::On).switch(ui, "control", "Allow control", detail, view.settings.control, true) {
            change(action, move |settings| settings.control = on);
        }
        if card.icon(&icons::SHIELD, false).button(ui, "accessibility", "Accessibility access", "PhoneDeskSync is on in Android's Accessibility settings.", "Manage", true) {
            *action = Some(Action::Accessibility);
        }
        access::keeps(ui, &mut card, nav, view, now);
    }
    card.end(ui);
    page.note(ui, "Works only while you share your screen. To type, PhoneDeskSync reads the text box you type into, and no other.", theme::FAINT);
}

/// What to do when Android keeps a permission shut, under the row that asks for it.
fn restricted(ui: &mut Ui, card: &mut Card, view: &View, action: &mut Option<Action>) {
    if cfg!(feature = "play-distribution") || !view.restricted_settings {
        return;
    }
    let detail = "Open App info, tap the menu at the top and choose Allow restricted settings. Then set up again.";
    if entry(ui, card, "app-info", (&icons::SHIELD, false), "Is the setting restricted?", detail, &[(None, "App info", Kind::Ghost)]).1.is_some() {
        *action = Some(Action::AppInfo);
    }
}

fn link(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = "Stay in touch with saved PCs while PhoneDeskSync runs, even when screen sharing is off.";
    if let Some(on) = card.icon(&icons::LINK, settings.link).switch(ui, "link", "Stay linked", detail, settings.link, true) {
        change(action, move |settings| settings.link = on);
    }
    card.end(ui);
    if settings.link {
        let linked = if view.linked.is_empty() {
            "No PC is linked right now.".to_string()
        } else {
            format!("Linked now: {}.", view.linked.iter().map(|linked| linked.name.as_str()).collect::<Vec<_>>().join(", "))
        };
        page.note(ui, &linked, theme::MUTED);
        if view.battery_restricted {
            page.space(ui, GAP);
            let mut card = Card::begin(ui, page);
            let detail = "Android may pause PhoneDeskSync while the screen is off. Unrestricted battery keeps your PC linked at all times.";
            if entry(ui, &mut card, "battery-bg", (&icons::BATTERY, true), "Keep running in the background", detail, &[(None, "Allow", Kind::Primary)])
                .1
                .is_some()
            {
                *action = Some(Action::BatteryOptimization);
            }
            card.end(ui);
        }
    }
    page.space(ui, APART);
    page.subheading(ui, "Remote Link");
    page.note(ui, "Reach a PC when you are away from home, through PhoneDeskSync's server or your own. Everything stays encrypted between your devices. Turn it on in the PC's options, on the PCs page.", theme::MUTED);
    page.space(ui, APART);
    page.subheading(ui, "What linked PCs get");
    let mut card = Card::begin(ui, page);
    if card.link(ui, "notifications", &icons::BELL, "Notifications", &notifications_summary(view)) {
        nav.open(Screen::Notifications, now);
    }
    if card.link(ui, "clipboard", &icons::CLIPBOARD, "Clipboard", clipboard_summary(view)) {
        nav.open(Screen::Clipboard, now);
    }
    if card.link(ui, "files", &icons::FOLDER, "Files and photos", &files_summary(view)) {
        nav.open(Screen::Files, now);
    }
    if card.link(ui, "texts", &icons::CHAT, "Texts and calls", &texts_summary(view)) {
        nav.open(Screen::Texts, now);
    }
    let detail = if view.notification_access || !settings.media {
        "Linked PCs show what plays on this phone, and can pause and skip it."
    } else {
        "Linked PCs can pause and skip what plays here, once PhoneDeskSync may read notifications."
    };
    if let Some(on) = card.icon(&icons::MUSIC, false).switch(ui, "media", "Music and videos", detail, settings.media, settings.link) {
        change(action, move |settings| settings.media = on);
    }
    let detail = "Linked PCs show the battery level and whether Do Not Disturb is on.";
    if let Some(on) = card.icon(&icons::BATTERY, false).switch(ui, "status", "Battery and Do Not Disturb", detail, settings.status, settings.link) {
        change(action, move |settings| settings.status = on);
    }
    let detail = "A linked PC can make this phone ring at full alarm volume for 30 seconds, even on silent.";
    if let Some(on) = card.icon(&icons::RING, false).switch(ui, "ring", "Ring to find this phone", detail, settings.ring, settings.link) {
        change(action, move |settings| settings.ring = on);
    }
    let detail = "A linked PC can use this phone as its speaker. A notification shows while it plays.";
    if let Some(on) = card.icon(&icons::SPEAKER, false).switch(ui, "speaker", "Play a PC's sound", detail, settings.speaker, settings.link) {
        change(action, move |settings| settings.speaker = on);
    }
    let detail = "Keep a PC's sound playing alongside music, videos and other apps on this phone.";
    if let Some(on) = card.icon(&icons::SPEAKER, false).switch(ui, "speaker-mix", "Play with other audio", detail, settings.speaker_mix, settings.link && settings.speaker) {
        change(action, move |settings| settings.speaker_mix = on);
    }
    card.end(ui);
    page.note(ui, "Link always uses your own network when both devices are on it.", theme::FAINT);
}

fn notifications(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let asked = if view.notification_access {
        card.icon(&icons::CHECK, true).button(ui, "access", "Allowed by Android", "PhoneDeskSync reads them only to send them to your PCs.", "Manage", true)
    } else {
        let detail = "Android hasn't let PhoneDeskSync read notifications yet. PhoneDeskSync reads them only to send them to your linked PCs.";
        entry(ui, &mut card, "access", (&icons::BELL, true), "Allow notification access", detail, &[(None, "Allow", Kind::Primary)]).1.is_some()
    };
    if asked {
        *action = Some(Action::NotificationAccess);
    }
    card.end(ui);
    page.space(ui, APART);
    let mut card = Card::begin(ui, page);
    let detail = "Show this phone's notifications on linked PCs, and answer or dismiss them there.";
    if let Some(on) = card.icon(&icons::BELL, settings.notifications).switch(ui, "send", "Send notifications", detail, settings.notifications, settings.link) {
        change(action, move |settings| settings.notifications = on);
    }
    if card.link(ui, "apps", &icons::APPS, "Choose apps", &apps_summary(settings)) {
        nav.open(Screen::Apps, now);
    }
    let detail = "When off, notifications an app marks private, and ones that look like sign-in codes, show as “Hidden” and can't be answered.";
    let enabled = settings.link && settings.notifications;
    if let Some(on) = card.icon(&icons::SHIELD, false).switch(ui, "sensitive", "Show private content", detail, settings.notification_sensitive, enabled) {
        change(action, move |settings| settings.notification_sensitive = on);
    }
    let detail = "Also send what goes on for a while: calls and alarms as they ring, downloads and timers, with their buttons.";
    if let Some(on) = card.icon(&icons::PHONE, false).switch(ui, "live", "Calls, alarms and downloads", detail, settings.notification_live, enabled) {
        change(action, move |settings| settings.notification_live = on);
    }
    card.end(ui);
    if !settings.link {
        page.note(ui, "Link is off, so nothing is sent.", theme::AMBER);
    }
    page.note(ui, "PhoneDeskSync's own notifications and those of apps that only say they are running are never sent.", theme::FAINT);
}

fn apps(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, action: &mut Option<Action>) {
    let settings = &view.settings;
    let enabled = settings.link && settings.notifications;
    let mut card = Card::begin(ui, page);
    let detail = if settings.only_picked_apps {
        "Only the apps you turn on below are sent. New apps stay off."
    } else {
        "New apps are sent too. Turn off the ones you don't want below."
    };
    if let Some(on) = card.icon(&icons::APPS, !settings.only_picked_apps).switch(ui, "all-apps", "All apps", detail, !settings.only_picked_apps, enabled) {
        change(action, move |settings| settings.only_picked_apps = !on);
    }
    card.end(ui);
    if !settings.link {
        page.note(ui, "Link is off, so nothing is sent.", theme::AMBER);
    } else if !settings.notifications {
        page.note(ui, "Send notifications is off, so nothing is sent.", theme::AMBER);
    }
    let (posted, others) = listed(view);
    for (title, apps) in [("Apps that sent notifications", posted), ("Other apps", others)] {
        if apps.is_empty() {
            continue;
        }
        page.space(ui, APART);
        page.subheading(ui, title);
        let mut card = Card::begin(ui, page);
        for app in apps {
            let icon = picture(ui, nav, app.app, app.icon);
            let letter = app.label.chars().find(|c| c.is_alphanumeric()).map_or('•', |c| c.to_uppercase().next().unwrap_or(c));
            let sent = settings.sends_app(app.app, app.label);
            if let Some(on) = card.picture(icon, letter).switch(ui, app.app, app.label, "", sent, enabled) {
                let (app, label) = (app.app.to_string(), app.label.to_string());
                change(action, move |settings| settings.choose_app(&app, &label, on));
            }
        }
        card.end(ui);
    }
    if view.apps.is_none() {
        page.note(ui, "Looking for this phone's apps…", theme::MUTED);
    } else if !settings.only_picked_apps {
        page.note(ui, "Banks, payment apps and password managers start turned off.", theme::FAINT);
    }
}

/// An app as the page that lists them shows it.
struct Listed<'a> {
    app: &'a str,
    label: &'a str,
    icon: Option<&'a Arc<ColorImage>>,
}

/// The apps to choose from by name: the ones that posted a notification, then the others on this phone.
fn listed(view: &View) -> (Vec<Listed<'_>>, Vec<Listed<'_>>) {
    let settings = &view.settings;
    let mut apps: BTreeMap<&str, Listed> = BTreeMap::new();
    // Also those Android lists nowhere, such as its own parts, and what the person chose before removing an app.
    for (app, label) in settings.picked_apps.iter().chain(&settings.muted_apps).chain(&settings.notification_apps) {
        apps.insert(app, Listed { app, label, icon: None });
    }
    for app in view.apps.iter().flat_map(|apps| apps.iter()) {
        apps.insert(&app.app, Listed { app: &app.app, label: &app.label, icon: app.icon.as_ref() });
    }
    let mut apps: Vec<Listed> = apps.into_values().filter(|app| !crate::privacy::is_own(app.app)).collect();
    apps.sort_by_cached_key(|app| app.label.to_lowercase());
    apps.into_iter().partition(|app| settings.notification_apps.contains_key(app.app))
}

/// The icon of the app in the next row as a texture, made the first time the row is on screen.
fn picture(ui: &Ui, nav: &mut Nav, app: &str, icon: Option<&Arc<ColorImage>>) -> Option<TextureId> {
    if let Some(known) = nav.icons.get(app) {
        return Some(known.id());
    }
    if !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, vec2(1.0, 100.0))) {
        return None;
    }
    let texture = ui.ctx().load_texture(app, icon?.clone(), TextureOptions::LINEAR);
    let id = texture.id();
    nav.icons.insert(app.to_string(), texture);
    Some(id)
}

fn clipboard(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = if cfg!(feature = "play-distribution") {
        "Text and pictures from linked PCs come here. What you copy here goes to them when you open PhoneDeskSync or use the clipboard-sharing shortcut."
    } else {
        "What you copy here goes to your linked PCs, and what you copy on them comes here: text and pictures."
    };
    if let Some(on) = card.icon(&icons::CLIPBOARD, settings.clipboard).switch(ui, "clipboard", "Sync the clipboard", detail, settings.clipboard, settings.link) {
        change(action, move |settings| settings.clipboard = on);
    }
    let enabled = settings.link && settings.clipboard;
    let setup = !cfg!(feature = "play-distribution") && enabled && view.control == Control::Setup;
    if setup {
        let detail = "Android hides the clipboard from apps in the background. With accessibility access, PhoneDeskSync sends copies as you make them.";
        let label = access::trouble(view.access).map_or("Set up", |(_, _, label)| label);
        if entry(ui, &mut card, "copies", (&icons::CLIPBOARD, true), "Send copies right away", detail, &[(None, label, Kind::Primary)]).1.is_some() {
            access::turn_on(nav, view, now, action);
        }
    }
    let detail = "Passwords and codes that apps mark sensitive stay on this phone.";
    if let Some(on) = card.icon(&icons::SHIELD, false).switch(ui, "sensitive", "Keep sensitive copies here", detail, settings.clipboard_skip_sensitive, enabled) {
        change(action, move |settings| settings.clipboard_skip_sensitive = on);
    }
    if view.screenshot_access {
        let detail = "New screenshots go to your linked PCs while clipboard sync and notification access are on.";
        if card.icon(&icons::CHECK, true).button(ui, "screenshots", "Screenshots folder", detail, "Forget", true) {
            *action = Some(Action::ForgetScreenshots);
        }
    } else {
        let detail = "To copy new screenshots to your PCs, choose the Screenshots folder inside DCIM or Pictures.";
        if card.icon(&icons::PHOTO, false).button(ui, "screenshots", "Copy screenshots", detail, "Choose", enabled) {
            *action = Some(Action::ChooseScreenshots);
        }
    }
    if enabled && view.screenshot_access && !view.notification_access {
        let detail = "PhoneDeskSync uses the screenshot notification to tell when a new file is saved.";
        if card.icon(&icons::BELL, false).button(ui, "capture-access", "Notification access", detail, "Allow", true) {
            *action = Some(Action::NotificationAccess);
        }
    }
    card.end(ui);
    if !settings.link {
        page.note(ui, "Link is off, so nothing is sent.", theme::AMBER);
    }
    let note = if cfg!(feature = "play-distribution") {
        "Android hides clipboard contents from background apps. Open PhoneDeskSync to send copies, or use Android's share menu to share text and pictures directly."
    } else if setup {
        "Until then, copies go out when you open PhoneDeskSync. The same access lets a PC control this phone while you share its screen; you can turn that off under Control from your PC."
    } else {
        "PhoneDeskSync notices a copy by the button you tap or a message such as “Copied”. If an app shows neither, the copy goes out when you open PhoneDeskSync."
    };
    page.note(ui, note, theme::FAINT);
}

/// Something a PC may see once the person turns it on here and Android allows it.
#[allow(clippy::too_many_arguments)]
fn guarded(
    ui: &mut Ui,
    card: &mut Card,
    view: &View,
    action: &mut Option<Action>,
    need: Need,
    icon: &'static icons::Icon,
    (title, detail): (&str, &str),
    on: bool,
    set: fn(&mut Settings, bool),
) {
    let link = view.settings.link;
    if let Some(on) = card.icon(icon, on && link && view.allows(need)).switch(ui, need.id(), title, detail, on, link) {
        change(action, move |settings| set(settings, on));
        return;
    }
    if on && link && !view.allows(need) {
        let detail = "Android asks you once whether PhoneDeskSync may.";
        let asked = entry(ui, card, &format!("{}-allow", need.id()), (&icons::SHIELD, true), "Needs Android's permission", detail, &[(None, "Allow", Kind::Primary)]);
        if asked.1.is_some() {
            *action = Some(Action::Allow(need));
        }
    }
}

fn files(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = format!("What a linked PC sends is saved in Download, in the folder {}.", crate::data::RECEIVED_FOLDER);
    if let Some(on) = card.icon(&icons::DOWNLOAD, settings.files && settings.link).switch(ui, "files", "Take files from your PCs", &detail, settings.files, settings.link) {
        change(action, move |settings| settings.files = on);
    }
    let detail = "A linked PC can open a web page here. Android may show it as a notification to tap.";
    if let Some(on) = card.icon(&icons::LINK, settings.open_links && settings.link).switch(ui, "links", "Open links from your PCs", detail, settings.open_links, settings.link) {
        change(action, move |settings| settings.open_links = on);
    }
    card.end(ui);
    page.note(ui, "To send a file or a link to a PC, share it from any app and choose Send to PC.", theme::MUTED);
    page.space(ui, APART);
    page.subheading(ui, "What your PCs can look through");
    let mut card = Card::begin(ui, page);
    let detail = "Linked PCs show the photos and videos Android lets PhoneDeskSync access, and can save a copy.";
    guarded(ui, &mut card, view, action, Need::Photos, &icons::PICTURE, ("Photos and videos", detail), settings.photos, |settings, on| settings.photos = on);
    let detail = "Linked PCs can browse accessible shared storage, copy files and add new ones. They can't delete or overwrite your existing files.";
    guarded(ui, &mut card, view, action, Need::Storage, &icons::FOLDER, ("All files", detail), settings.storage, |settings, on| settings.storage = on);
    if cfg!(feature = "play-distribution") && !view.allows(Need::Wallpaper) {
        card.icon(&icons::PHONE, false).text(ui, "Wallpaper unavailable", "Android limits access to the wallpaper. PhoneDeskSync won't ask for broad file access just to show it.");
    } else {
        let detail = "Show this phone’s wallpaper on your linked PCs. Turn this off to keep it on this phone.";
        guarded(ui, &mut card, view, action, Need::Wallpaper, &icons::PHONE, ("Wallpaper", detail), settings.wallpaper, |settings, on| settings.wallpaper = on);
    }
    card.end(ui);
    link_off(ui, page, view);
}

fn texts(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = "Linked PCs can read and send this phone’s SMS and look up matching names and phone numbers in your contacts. Your operator’s prices apply.";
    guarded(ui, &mut card, view, action, Need::Texts, &icons::CHAT, ("Text messages", detail), settings.texts, |settings, on| settings.texts = on);
    let detail = "Linked PCs can show the incoming caller’s number and contact name, and answer, decline, silence or start calls. Android uses its Call Log permission for caller ID; audio stays on this phone.";
    guarded(ui, &mut card, view, action, Need::Calls, &icons::CALL, ("Calls", detail), settings.calls, |settings, on| settings.calls = on);
    let refused = (settings.texts && !view.allows(Need::Texts)) || (settings.calls && !view.allows(Need::Calls));
    if settings.link && refused {
        restricted(ui, &mut card, view, action);
    }
    card.end(ui);
    link_off(ui, page, view);
    page.note(ui, "Pictures in messages stay on this phone. Groups can be read on your PC and answered here.", theme::FAINT);
}

fn link_off(ui: &mut Ui, page: &Page, view: &View) {
    if !view.settings.link {
        page.note(ui, "Link is off, so PCs reach none of this.", theme::AMBER);
    }
}

fn shortcuts(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    page.subheading(ui, "Quick Settings");
    let mut card = Card::begin(ui, page);
    if view.adds_tile {
        let detail = "Go live and stop from the panel you pull down from the top.";
        if card.icon(&icons::PRESENT, false).button(ui, "tile", "PhoneDeskSync button", detail, "Add", true) {
            *action = Some(Action::Add(Shortcut::Tile));
        }
    } else {
        let detail = "Go live and stop from the panel you pull down from the top. To add it, edit the panel there and drag PhoneDeskSync in.";
        card.icon(&icons::PRESENT, false).text(ui, "PhoneDeskSync button", detail);
    }
    card.end(ui);
    page.space(ui, APART);
    page.subheading(ui, "Home screen widgets");
    let mut card = Card::begin(ui, page);
    for (shortcut, id, icon, title, detail) in [
        (Shortcut::Pc, "pc", &icons::DESKTOP, "Your PC", "Whether it is linked, with buttons to go live, play its sound and copy to it."),
        (Shortcut::Share, "share", &icons::PRESENT, "Go live", "One button that starts and stops sharing."),
        (Shortcut::Sound, "sound", &icons::SPEAKER, "PC sound", "One button that plays a linked PC's sound here."),
    ] {
        if card.icon(icon, false).button(ui, id, title, detail, "Add", true) {
            *action = Some(Action::Add(shortcut));
        }
    }
    card.end(ui);
}

fn about(ui: &mut Ui, page: &Page, nav: &Nav, view: &View, action: &mut Option<Action>) {
    update::hero(ui, page, &nav.update, view.now_ms, action);
    let mut card = Card::begin(ui, page);
    let detail = "Share this phone's screen with a PC on the same Wi-Fi, and keep it in touch with your PCs.";
    card.icon(&icons::PRESENT, false).text(ui, "Your phone on your PC", detail);
    let detail = "Nearby pairing needs no account. Optional Remote Link uses GitHub sign-in and a relay. The relay keeps account and usage identifiers, but cannot read the encrypted content.";
    card.icon(&icons::SHIELD, false).text(ui, "Private by design", detail);
    if card.link(ui, "privacy-policy", &icons::SHIELD, "Privacy policy", "How nearby pairing, Remote Link and optional Android permissions handle your data.") {
        *action = Some(Action::PrivacyPolicy);
    }
    card.icon(&icons::CHECK, false).text(ui, "Open source", "Free software under the GPL-3.0 license.");
    // The GitHub APK must not expose the unready server-side deletion flow. Play release remains gated on its deployment.
    #[cfg(feature = "play-distribution")]
    if card.button(ui, "delete-remote-account", "Delete Remote Link account", "Delete your account and its pairs from the official relay. A limited consumed-quota marker remains until the UTC monthly reset to prevent abuse. Opens a request page in your browser.", "Open", true) {
        *action = Some(Action::DeleteRemoteAccount);
    }
    card.end(ui);
}

fn about_summary(view: &View) -> String {
    if cfg!(feature = "play-distribution") {
        return format!("PhoneDeskSync {} · Google Play", env!("CARGO_PKG_VERSION"));
    }
    match &view.update {
        Some(Update::Available { version }) => format!("PhoneDeskSync {version} is ready"),
        Some(Update::Downloading { version, .. }) => format!("Downloading PhoneDeskSync {version}"),
        Some(Update::Installing { version }) => format!("Installing PhoneDeskSync {version}"),
        _ => format!("PhoneDeskSync {} · check for updates", env!("CARGO_PKG_VERSION")),
    }
}

fn sharing_summary(settings: &Settings) -> String {
    let sound = if settings.sound { " · sound" } else { "" };
    format!("{} · {} fps · up to {} Mbps{sound}", settings.resolution.label(), settings.fps, settings.bitrate_mbps)
}

fn control_summary(view: &View) -> &'static str {
    match view.control {
        Control::Setup if view.lost_control() => "Needs your permission",
        Control::Setup => "Not set up",
        Control::Off => "Off",
        Control::On => "On",
    }
}

fn link_summary(view: &View) -> String {
    if !view.settings.link {
        return "Off".to_string();
    }
    match view.linked.len() {
        0 => "On".to_string(),
        1 => "On · 1 PC linked".to_string(),
        count => format!("On · {count} PCs linked"),
    }
}

fn notifications_summary(view: &View) -> String {
    let settings = &view.settings;
    if !settings.link {
        return "Off while Link is off".to_string();
    }
    if !settings.notifications {
        return "Off".to_string();
    }
    if !view.notification_access {
        return "Needs your permission".to_string();
    }
    format!("Sending · {}", apps_summary(settings).to_lowercase())
}

pub fn apps_summary(settings: &Settings) -> String {
    match (settings.only_picked_apps, settings.picked_apps.len(), settings.muted_apps.len()) {
        (true, 0, _) => "No apps".to_string(),
        (true, 1, _) => "Only 1 app".to_string(),
        (true, count, _) => format!("Only {count} apps"),
        (false, _, 0) => "All apps".to_string(),
        (false, _, count) => format!("All apps but {count}"),
    }
}

/// What is on, by name, or that Android has yet to allow it.
fn summary<const N: usize>(view: &View, parts: [(bool, Option<Need>, &str); N]) -> String {
    if !view.settings.link {
        return "Off while Link is off".into();
    }
    if parts.iter().any(|(on, need, _)| *on && need.is_some_and(|need| !view.allows(need))) {
        return "Needs your permission".into();
    }
    let on: Vec<&str> = parts.iter().filter(|(on, ..)| *on).map(|(.., name)| *name).collect();
    let mut text = on.join(", ");
    if text.is_empty() {
        return "Off".into();
    }
    text[..1].make_ascii_uppercase();
    text
}

pub fn files_summary(view: &View) -> String {
    let settings = &view.settings;
    summary(
        view,
        [
            (settings.files, None, "files"),
            (settings.open_links, None, "links"),
            (settings.photos, Some(Need::Photos), "photos"),
            (settings.storage, Some(Need::Storage), "all files"),
            (settings.wallpaper, Some(Need::Wallpaper), "wallpaper"),
        ],
    )
}

pub fn texts_summary(view: &View) -> String {
    summary(view, [(view.settings.texts, Some(Need::Texts), "texts"), (view.settings.calls, Some(Need::Calls), "calls")])
}

fn clipboard_summary(view: &View) -> &'static str {
    match (view.settings.link, view.settings.clipboard, view.control) {
        (false, ..) => "Off while Link is off",
        (true, false, _) => "Off",
        (true, true, _) if cfg!(feature = "play-distribution") => "Sends copies when you open PhoneDeskSync",
        (true, true, Control::Setup) => "Sends copies when you open PhoneDeskSync",
        (true, true, _) => "Syncing",
    }
}

#[cfg(test)]
mod tests {
    use super::super::spaced_pin;
    use super::*;

    #[test]
    fn about_account_deletion_is_play_only() {
        // Inspect the actual painted About page, rather than a separate constant or a mock CTA.
        fn contains_text(shape: &egui::Shape, text: &str) -> bool {
            match shape {
                egui::Shape::Text(glyphs) => glyphs.galley.text().contains(text),
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, text)),
                _ => false,
            }
        }
        let ctx = egui::Context::default();
        theme::install(&ctx);
        lumen_kit::ui::brand::install(&ctx);
        let nav = Nav::default();
        let view = View::default();
        let mut action = None;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(520.0, 1150.0))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| {
            let page = Page { left: 10.0, width: 490.0, sizes: lumen_kit::ui::form::Sizes::TOUCH };
            about(ui, &page, &nav, &view, &mut action);
        });
        // This headless test inspects the painted text, not the GPU textures.
        output.textures_delta.clear();
        let says = |text| output.shapes.iter().any(|shape| contains_text(&shape.shape, text));
        assert!(says("Privacy policy"), "the About page was actually rendered");
        assert!(says("Open source"));
        assert_eq!(says("Delete Remote Link account"), cfg!(feature = "play-distribution"));
        assert_eq!(says("Delete your account and its pairs"), cfg!(feature = "play-distribution"));
        assert!(action.is_none());
    }

    #[test]
    fn summaries_say_what_is_on() {
        let mut view = View::default();
        view.settings.link = false;
        assert_eq!(notifications_summary(&view), "Off while Link is off");
        view.settings.link = true;
        view.settings.notifications = true;
        assert_eq!(notifications_summary(&view), "Needs your permission");
        view.notification_access = true;
        view.settings.muted_apps.insert("a".into(), "A".into());
        assert_eq!(notifications_summary(&view), "Sending · all apps but 1");
        view.settings.only_picked_apps = true;
        assert_eq!(notifications_summary(&view), "Sending · no apps");
        view.settings.choose_app("b", "B", true);
        assert_eq!(notifications_summary(&view), "Sending · only 1 app");
        assert_eq!(clipboard_summary(&view), "Off");
        view.settings.clipboard = true;
        assert_eq!(clipboard_summary(&view), "Sends copies when you open PhoneDeskSync");
        view.control = Control::Off;
        assert_eq!(clipboard_summary(&view), if cfg!(feature = "play-distribution") { "Sends copies when you open PhoneDeskSync" } else { "Syncing" });
        assert_eq!(files_summary(&view), "Files, links");
        assert_eq!(texts_summary(&view), "Off");
        view.settings.texts = true;
        assert_eq!(texts_summary(&view), "Needs your permission");
        view.allowed[Need::Texts as usize] = true;
        assert_eq!(texts_summary(&view), "Texts");
        assert_eq!(spaced_pin("123456"), "123 456");
    }

    #[test]
    fn apps_that_posted_come_first_and_each_app_once() {
        let app = |app: &str, label: &str| crate::ui::App { app: app.into(), label: label.into(), icon: None };
        let mut view = View::default();
        view.settings.notification_apps = [("os", "Android System"), ("chat", "Old name")].map(|(app, label)| (app.to_string(), label.to_string())).into();
        view.settings.muted_apps.insert("gone".into(), "Removed".into());
        let names = |apps: Vec<Listed>| apps.iter().map(|app| app.label.to_string()).collect::<Vec<_>>();
        // Before the phone's apps are read, what is known already shows.
        assert_eq!(names(listed(&view).0), ["Android System", "Old name"]);
        view.apps = Some(vec![
            app("chat", "chat"), app("zip", "Zip"), app("b", "browser"),
            app("dev.lumen.screencast", "PhoneDeskSync"),
            app("dev.lumen.screencast.debug", "PhoneDeskSync debug"),
            app("uk.rrmtools.phonedesksync", "PhoneDeskSync Play"),
        ].into());
        let (posted, others) = listed(&view);
        assert_eq!(names(posted), ["Android System", "chat"]);
        assert_eq!(names(others), ["browser", "Removed", "Zip"]);
    }
}
