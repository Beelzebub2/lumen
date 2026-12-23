//! The settings: a list of pages, and the pages.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{pos2, vec2, Align2, ColorImage, Id, Rect, Sense, TextureId, TextureOptions, Ui, UiBuilder};
use lumen_kit::ui::form::{Card, Page};
use lumen_kit::ui::icons;
use lumen_kit::ui::widgets::{self, Kind};
use lumen_kit::ui::{brand, theme};

use super::{
    ago, change, check_card, column, entry, light, spaced_pin, update_card, Action, Control, Nav, Remote, Screen, Update, View, GAP, ROUND,
};
use crate::store::{self, Resolution, Settings, BITRATES_MBPS, FRAME_RATES};

/// Between groups of cards.
const APART: f32 = 28.0;
/// Between the cards of a group.
const BETWEEN: f32 = 12.0;

pub fn draw(ui: &mut Ui, area: Rect, shift: f32, nav: &mut Nav, view: &View, now: f64, screen: Screen) -> Option<Action> {
    let mut action = None;
    let page = column(area.min.x + shift, area.width());
    let bar = Rect::from_min_size(area.min, vec2(area.width(), 68.0));
    let back = Rect::from_center_size(pos2(page.left + 24.0, bar.center().y), vec2(48.0, 48.0));
    if widgets::icon_button(ui, Id::unique("back"), back, &icons::ARROW_BACK, ROUND, "Back").clicked() {
        nav.back(now);
        return None;
    }
    // The cards go on under Android's navigation bar, and end above it.
    let end = ui.ctx().content_rect().max.y;
    let body = Rect::from_min_max(pos2(area.min.x, bar.max.y), pos2(area.max.x, end));
    let mut offset: f32 = 0.0;
    ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
        let scrolled = egui::ScrollArea::vertical().id_salt(("screen", screen as u8)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            title(ui, &page, screen);
            match screen {
                Screen::Settings => root(ui, &page, nav, view, now),
                Screen::Sharing => sharing(ui, &page, view, &mut action),
                Screen::Control => control(ui, &page, view, &mut action),
                Screen::Pcs => pcs(ui, &page, nav, view, &mut action),
                Screen::Link => link(ui, &page, nav, view, now, &mut action),
                Screen::Notifications => notifications(ui, &page, nav, view, now, &mut action),
                Screen::Apps => apps(ui, &page, nav, view, &mut action),
                Screen::Clipboard => clipboard(ui, &page, view, &mut action),
                Screen::About => about(ui, &page, view, &mut action),
                Screen::Home => {}
            }
            ui.add_space(36.0 + end - area.max.y);
        });
        offset = scrolled.state.clamped_offset().y;
    });
    // The large title scrolls away under the bar, where a small one takes its place.
    let shown = ((offset - 20.0) / 24.0).clamp(0.0, 1.0);
    if shown > 0.0 {
        let at = pos2(back.max.x + 14.0, bar.center().y);
        ui.painter().text(at, Align2::LEFT_CENTER, screen.title(), theme::semibold(19.0), theme::TEXT.gamma_multiply(shown));
        ui.painter().hline(area.x_range(), bar.max.y, egui::Stroke::new(1.0, theme::HAIRLINE.gamma_multiply(shown)));
    }
    action
}

/// The page's name, large, and what the page is for.
fn title(ui: &mut Ui, page: &Page, screen: Screen) {
    let lede = match screen {
        Screen::Home | Screen::Settings | Screen::About => "",
        Screen::Sharing => "How this phone's picture and sound go to your PC.",
        Screen::Control => "Use this phone from the Lumen window on your PC.",
        Screen::Pcs => "PCs that connect without the PIN.",
        Screen::Link => "Keeps this phone and your PCs in touch, even when you aren't sharing.",
        Screen::Notifications => "Read and answer them on your PC.",
        Screen::Apps => "Whose notifications show on your PC.",
        Screen::Clipboard => "Copy on one, paste on the other.",
    };
    if screen == Screen::About {
        return;
    }
    let top = ui.cursor().min.y + 6.0;
    let mut height = 6.0 + widgets::paragraph(ui, pos2(page.left + 2.0, top), screen.title(), theme::semibold(32.0), theme::TEXT, page.width);
    if !lede.is_empty() {
        height += 6.0 + widgets::paragraph(ui, pos2(page.left + 2.0, top + height), lede, theme::regular(15.0), theme::MUTED, page.width - 4.0);
    }
    ui.add_space(height + 22.0);
}

fn root(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    if card.link(ui, "sharing", &icons::PRESENT, "Screen sharing", &sharing_summary(settings)) {
        nav.open(Screen::Sharing, now);
    }
    if card.link(ui, "control", &icons::POINTER, "Control from your PC", control_summary(view.control)) {
        nav.open(Screen::Control, now);
    }
    if card.link(ui, "pcs", &icons::DESKTOP, "Saved PCs", &pcs_summary(view)) {
        nav.open(Screen::Pcs, now);
    }
    card.end(ui);
    page.space(ui, APART);
    page.subheading(ui, "Phone link");
    let mut card = Card::begin(ui, page);
    if card.link(ui, "link", &icons::PHONE, "Link", &link_summary(view)) {
        nav.open(Screen::Link, now);
    }
    if card.link(ui, "notifications", &icons::BELL, "Notifications", &notifications_summary(view)) {
        nav.open(Screen::Notifications, now);
    }
    if card.link(ui, "clipboard", &icons::CLIPBOARD, "Clipboard", clipboard_summary(view)) {
        nav.open(Screen::Clipboard, now);
    }
    card.end(ui);
    page.space(ui, APART);
    let mut card = Card::begin(ui, page);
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
    let detail = "The most megabits a second Lumen sends. It sends less on its own when Wi-Fi is busy.";
    if let Some(index) = card.choice(ui, "bitrate", "Top quality", detail, &labels, current, true) {
        let mbps = BITRATES_MBPS[index];
        change(action, move |settings| settings.bitrate_mbps = mbps);
    }
    let detail = "Send what the phone plays, such as videos and games. Never the microphone.";
    if let Some(on) = card.icon(&icons::SPEAKER, false).switch(ui, "sound", "Phone sound", detail, settings.sound, true) {
        change(action, move |settings| settings.sound = on);
    }
    card.end(ui);
    if view.sharing {
        page.note(ui, "Changes apply the next time you share.", theme::AMBER);
    }
    page.space(ui, APART);
    let mut card = Card::begin(ui, page);
    let title = format!("PIN {}", spaced_pin(&settings.pin));
    if card.icon(&icons::SHIELD, false).button(ui, "pin", &title, "A PC that isn't saved types it once to watch.", "New PIN", true) {
        change(action, |settings| settings.pin = store::new_pin());
    }
    card.end(ui);
}

fn control(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let mut card = Card::begin(ui, page);
    if view.control == Control::Setup {
        let detail = "Click, scroll, type and change the volume from the Lumen window on your PC. Turn on Lumen in Android's Accessibility settings first.";
        if entry(ui, &mut card, "setup", (&icons::POINTER, true), "Let your PC control this phone", detail, &[(None, "Set up", Kind::Primary)]).1.is_some() {
            *action = Some(Action::Accessibility);
        }
        restricted(ui, &mut card, view, action);
    } else {
        let detail = "PCs that watch this phone can click, scroll, type and change the volume.";
        if let Some(on) = card.icon(&icons::POINTER, view.control == Control::On).switch(ui, "control", "Allow control", detail, view.settings.control, true) {
            change(action, move |settings| settings.control = on);
        }
        if card.icon(&icons::SHIELD, false).button(ui, "accessibility", "Accessibility access", "Lumen is on in Android's Accessibility settings.", "Manage", true) {
            *action = Some(Action::Accessibility);
        }
    }
    card.end(ui);
    page.note(ui, "Works only while you share your screen. To type, Lumen reads the text box you type into, and no other.", theme::FAINT);
}

/// What to do when Android keeps the Accessibility setting shut, under the row that opens it.
fn restricted(ui: &mut Ui, card: &mut Card, view: &View, action: &mut Option<Action>) {
    if !view.restricted_settings {
        return;
    }
    let detail = "Open App info, tap the menu at the top and choose Allow restricted settings. Then set up again.";
    if entry(ui, card, "app-info", (&icons::SHIELD, false), "Is the setting restricted?", detail, &[(None, "App info", Kind::Ghost)]).1.is_some() {
        *action = Some(Action::AppInfo);
    }
}

fn pcs(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, action: &mut Option<Action>) {
    let saved = &view.settings.pcs;
    if saved.is_empty() {
        let detail = "When a PC types the PIN with “Remember this PC” on, it shows here.";
        let mut card = Card::begin(ui, page);
        card.icon(&icons::DESKTOP, false).text(ui, "No saved PCs", detail);
        card.end(ui);
    }
    for (index, pc) in saved.iter().enumerate() {
        if index > 0 {
            page.space(ui, BETWEEN);
        }
        let mut card = Card::begin(ui, page);
        let linked = view.linked.iter().any(|linked| linked.id == pc.id);
        let watching = view.viewers.contains(&pc.name);
        let detail = match (linked, watching) {
            (true, _) if view.linked.iter().any(|p| p.id == pc.id && p.remote) => "Linked remotely".to_string(),
            (true, _) => "Linked now".to_string(),
            (_, true) => "Watching now".to_string(),
            _ => format!("Seen {}", ago(view.now_ms, pc.last_seen_at.max(pc.added_at))),
        };
        if card.icon(&icons::DESKTOP, linked || watching).button(ui, &pc.id, &pc.name, &detail, "Forget", true) {
            let id = pc.id.clone();
            change(action, move |settings| settings.pcs.retain(|saved| saved.id != id));
        }
        remote(ui, &mut card, view, &pc.id, action);
        card.end(ui);
    }
    if !view.settings.pending_forget.is_empty() {
        page.note(ui, "A forgotten PC still has a place on its server. Lumen frees it once the server can be reached.", theme::MUTED);
    }
    if saved.is_empty() {
        return;
    }
    page.note(ui, "A forgotten PC has to type the PIN again to watch, and stops linking.", theme::FAINT);
    page.space(ui, APART);
    let mut card = Card::begin(ui, page);
    if nav.confirm_forget_all {
        match card.confirm(ui, "Forget every PC?", "Each one has to type the PIN again to watch, and links end now.", "Forget all") {
            Some(true) => {
                nav.confirm_forget_all = false;
                change(action, |settings| settings.pcs.clear());
            }
            Some(false) => nav.confirm_forget_all = false,
            None => {}
        }
    } else if card.button(ui, "forget-all", "Forget all PCs", "", "Forget all", true) {
        nav.confirm_forget_all = true;
    }
    card.end(ui);
}

/// Remote Link's rows for one saved PC.
fn remote(ui: &mut Ui, card: &mut Card, view: &View, pc: &str, action: &mut Option<Action>) {
    let id = format!("remote-{pc}");
    let state = view.remote.get(pc);
    if let Some(Remote::Code(code)) = state {
        let detail = "Sign in there and type this code. Lumen gets no access to your account.";
        if card.button(ui, &id, &format!("GitHub code: {code}"), detail, "Copy and open", true) {
            *action = Some(Action::RemoteCode(code.clone()));
        }
        if card.button(ui, &format!("{id}-cancel"), "Waiting for GitHub", "This goes on by itself once you are done there.", "Cancel", true) {
            *action = Some(Action::RemoteCancel(pc.into()));
        }
        return;
    }
    let link = view.settings.link;
    if let Some(device) = view.settings.relays.get(pc) {
        let detail = match state {
            Some(Remote::Trouble(why)) if device.enabled => why.to_string(),
            _ => format!("Away from home, this PC links through {}.", device.place()),
        };
        if let Some(enabled) = card.switch(ui, &id, "Remote Link", &detail, device.enabled, link) {
            let pc = pc.to_string();
            change(action, move |settings| {
                if let Some(device) = settings.relays.get_mut(&pc) {
                    device.enabled = enabled;
                }
            });
        }
        if card.button(ui, &format!("{id}-change"), "Server", "Sign in again, or pick another server.", "Change", link) {
            let pc = pc.to_string();
            change(action, move |settings| {
                let old = settings.relays.remove(&pc);
                settings.pending_forget.extend(old);
            });
        }
        return;
    }
    let starting = state == Some(&Remote::Starting);
    let detail = match state {
        Some(Remote::Starting) => "One moment…",
        Some(Remote::Failed(why)) => why,
        _ => "Reach this PC away from home. Needs a GitHub account.",
    };
    if card.button(ui, &id, "Remote Link", detail, "Turn on", link && !starting) {
        *action = Some(Action::RemoteOn(pc.into()));
    }
    if card.button(ui, &format!("{id}-own"), "Another server", "Your own, or one a friend runs.", "Choose", link && !starting) {
        *action = Some(Action::RemoteElsewhere(pc.into()));
    }
}

fn link(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = "Stay in touch with saved PCs while Lumen runs, even when screen sharing is off.";
    if let Some(on) = card.icon(&icons::PHONE, settings.link).switch(ui, "link", "Stay linked", detail, settings.link, true) {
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
            let detail = "Android may pause Lumen while the screen is off. Unrestricted battery keeps your PC linked at all times.";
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
    page.note(ui, "Reach a PC when you are away from home, through Lumen's server or your own. Everything stays encrypted between your devices. Turn it on for each PC under Saved PCs.", theme::MUTED);
    page.space(ui, APART);
    page.subheading(ui, "What linked PCs get");
    let mut card = Card::begin(ui, page);
    if card.link(ui, "notifications", &icons::BELL, "Notifications", &notifications_summary(view)) {
        nav.open(Screen::Notifications, now);
    }
    if card.link(ui, "clipboard", &icons::CLIPBOARD, "Clipboard", clipboard_summary(view)) {
        nav.open(Screen::Clipboard, now);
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
    card.end(ui);
    page.note(ui, "Link always uses your own network when both devices are on it.", theme::FAINT);
}

fn notifications(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let asked = if view.notification_access {
        card.icon(&icons::CHECK, true).button(ui, "access", "Allowed by Android", "Lumen reads them only to send them to your PCs.", "Manage", true)
    } else {
        let detail = "Android hasn't let Lumen read notifications yet. Lumen reads them only to send them to your linked PCs.";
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
    card.end(ui);
    if !settings.link {
        page.note(ui, "Link is off, so nothing is sent.", theme::AMBER);
    }
    page.note(ui, "Ongoing notifications, such as a music player's, and Lumen's own are never sent.", theme::FAINT);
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

fn clipboard(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = "What you copy here goes to your linked PCs, and what you copy on them comes here: text and pictures.";
    if let Some(on) = card.icon(&icons::CLIPBOARD, settings.clipboard).switch(ui, "clipboard", "Sync the clipboard", detail, settings.clipboard, settings.link) {
        change(action, move |settings| settings.clipboard = on);
    }
    let enabled = settings.link && settings.clipboard;
    let setup = enabled && view.control == Control::Setup;
    if setup {
        let detail = "Android hides the clipboard from apps in the background. Turn on Lumen in its Accessibility settings to send copies as you make them.";
        if entry(ui, &mut card, "copies", (&icons::CLIPBOARD, true), "Send copies right away", detail, &[(None, "Set up", Kind::Primary)]).1.is_some() {
            *action = Some(Action::Accessibility);
        }
        restricted(ui, &mut card, view, action);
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
        if card.icon(&icons::PRESENT, false).button(ui, "screenshots", "Copy screenshots", detail, "Choose", enabled) {
            *action = Some(Action::ChooseScreenshots);
        }
    }
    if enabled && view.screenshot_access && !view.notification_access {
        let detail = "Lumen uses the screenshot notification to tell when a new file is saved.";
        if card.icon(&icons::BELL, false).button(ui, "capture-access", "Notification access", detail, "Allow", true) {
            *action = Some(Action::NotificationAccess);
        }
    }
    card.end(ui);
    if !settings.link {
        page.note(ui, "Link is off, so nothing is sent.", theme::AMBER);
    }
    let note = if setup {
        "Until then, copies go out when you open Lumen. The same access lets a PC control this phone while you share its screen; you can turn that off under Control from your PC."
    } else {
        "Lumen notices a copy by the button you tap or a message such as “Copied”. If an app shows neither, the copy goes out when you open Lumen."
    };
    page.note(ui, note, theme::FAINT);
}

fn about(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), 214.0), Sense::hover());
    let middle = page.left + page.width / 2.0;
    let mark = Rect::from_center_size(pos2(middle, space.min.y + 62.0), vec2(88.0, 88.0));
    widgets::glow(&light(ui, space.min.y), mark.center(), 170.0, theme::AMBER.gamma_multiply(0.16));
    brand::brand_mark(ui, mark);
    ui.painter().text(pos2(middle, mark.max.y + 18.0), Align2::CENTER_TOP, "Lumen", theme::semibold(28.0), theme::TEXT);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    ui.painter().text(pos2(middle, mark.max.y + 56.0), Align2::CENTER_TOP, version, theme::regular(15.0), theme::MUTED);
    match &view.update {
        Some(update) => update_card(ui, page, update, action),
        None => check_card(ui, page, view.check, view.now_ms, action),
    }
    let mut card = Card::begin(ui, page);
    let detail = "Share this phone's screen with a PC on the same Wi-Fi, and keep it in touch with your PCs.";
    card.icon(&icons::PRESENT, false).text(ui, "Your phone on your PC", detail);
    let detail = "No account required. Link works directly over Wi-Fi and supports an optional relay with end-to-end encryption.";
    card.icon(&icons::SHIELD, false).text(ui, "Private by design", detail);
    card.icon(&icons::CHECK, false).text(ui, "Open source", "Free software under the GPL-3.0 license.");
    card.end(ui);
}

fn about_summary(view: &View) -> String {
    match &view.update {
        Some(Update::Available { version }) => format!("Lumen {version} is ready"),
        _ => format!("Lumen {} · check for updates", env!("CARGO_PKG_VERSION")),
    }
}

fn sharing_summary(settings: &Settings) -> String {
    let sound = if settings.sound { " · sound" } else { "" };
    format!("{} · {} fps · up to {} Mbps{sound}", settings.resolution.label(), settings.fps, settings.bitrate_mbps)
}

fn control_summary(control: Control) -> &'static str {
    match control {
        Control::Setup => "Not set up",
        Control::Off => "Off",
        Control::On => "On",
    }
}

fn pcs_summary(view: &View) -> String {
    match view.settings.pcs.len() {
        0 => "None yet".to_string(),
        count => {
            let saved = if count == 1 { "1 saved".to_string() } else { format!("{count} saved") };
            match view.linked.len() {
                0 => saved,
                linked => format!("{saved} · {linked} linked now"),
            }
        }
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

fn apps_summary(settings: &Settings) -> String {
    match (settings.only_picked_apps, settings.picked_apps.len(), settings.muted_apps.len()) {
        (true, 0, _) => "No apps".to_string(),
        (true, 1, _) => "Only 1 app".to_string(),
        (true, count, _) => format!("Only {count} apps"),
        (false, _, 0) => "All apps".to_string(),
        (false, _, count) => format!("All apps but {count}"),
    }
}

fn clipboard_summary(view: &View) -> &'static str {
    match (view.settings.link, view.settings.clipboard, view.control) {
        (false, ..) => "Off while Link is off",
        (true, false, _) => "Off",
        (true, true, Control::Setup) => "Sends copies when you open Lumen",
        (true, true, _) => "Syncing",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(clipboard_summary(&view), "Sends copies when you open Lumen");
        view.control = Control::Off;
        assert_eq!(clipboard_summary(&view), "Syncing");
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
        view.apps = Some(vec![app("chat", "chat"), app("zip", "Zip"), app("b", "browser"), app("dev.lumen.screencast", "Lumen")].into());
        let (posted, others) = listed(&view);
        assert_eq!(names(posted), ["Android System", "chat"]);
        assert_eq!(names(others), ["browser", "Removed", "Zip"]);
    }
}
