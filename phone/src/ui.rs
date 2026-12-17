//! The phone's screens, drawn with egui in Lumen's look (the theme, controls and settings cards the Windows app uses
//! too). They draw from a plain description of the state and return what the person asked for, so they don't depend
//! on Android and build anywhere.

use egui::{pos2, vec2, Align2, CornerRadius, Id, Rect, Stroke, StrokeKind, Ui, UiBuilder};
use lumen_kit::ui::form::{Card, Page};
use lumen_kit::ui::icons;
use lumen_kit::ui::widgets::{self, IconLook, Kind, Look};
use lumen_kit::ui::{brand, theme};
use lumen_link::Status;

use crate::store::{self, Resolution, Settings, BITRATES_MBPS, FRAME_RATES};

/// Space the system bars take at each edge, in points: the UI keeps its controls out of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Home,
    Settings,
    Sharing,
    Pcs,
    Link,
    Notifications,
    Clipboard,
    About,
}

impl Screen {
    fn title(self) -> &'static str {
        match self {
            Screen::Home => "Lumen",
            Screen::Settings => "Settings",
            Screen::Sharing => "Screen sharing",
            Screen::Pcs => "Saved PCs",
            Screen::Link => "Link",
            Screen::Notifications => "Notifications",
            Screen::Clipboard => "Clipboard",
            Screen::About => "About",
        }
    }
}

/// Where the person is: the screens they opened, latest last, and how the latest one came in.
pub struct Nav {
    stack: Vec<Screen>,
    /// When the latest screen opened, in egui's seconds.
    since: f64,
    /// Opened forward (slides in from the right), or came back to (from the left).
    forward: bool,
    /// Saved PCs is asking whether to forget every PC.
    confirm_forget_all: bool,
}

impl Default for Nav {
    fn default() -> Nav {
        Nav { stack: vec![Screen::Home], since: f64::NEG_INFINITY, forward: true, confirm_forget_all: false }
    }
}

impl Nav {
    pub fn screen(&self) -> Screen {
        *self.stack.last().unwrap_or(&Screen::Home)
    }

    fn open(&mut self, screen: Screen, now: f64) {
        if self.screen() != screen {
            self.stack.push(screen);
            self.since = now;
            self.forward = true;
            self.confirm_forget_all = false;
        }
    }

    /// Goes back one screen. False on the home screen, where Back leaves the app.
    pub fn back(&mut self, now: f64) -> bool {
        if self.stack.len() <= 1 {
            return false;
        }
        self.stack.pop();
        self.since = now;
        self.forward = false;
        self.confirm_forget_all = false;
        true
    }
}

/// What the screens show.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub sharing: bool,
    /// Where a browser on the PC opens the phone.
    pub url: Option<String>,
    /// Who watches: a saved PC's name, or an address.
    pub viewers: Vec<String>,
    pub problem: Option<String>,
    pub settings: Settings,
    /// PCs linked now: the saved PC's ID and name.
    pub linked: Vec<(String, String)>,
    pub status: Option<Status>,
    /// Whether Android lets Lumen read notifications.
    pub notification_access: bool,
    /// The screen's highest refresh rate, 0 when unknown.
    pub max_fps: u32,
    /// Milliseconds since the epoch.
    pub now_ms: u64,
}

pub type Change = Box<dyn FnOnce(&mut Settings) + Send>;

pub enum Action {
    Share,
    Stop,
    /// A change the person made to the settings.
    Change(Change),
    /// Open Android's page that lets Lumen read notifications.
    NotificationAccess,
}

fn change(action: &mut Option<Action>, change: impl FnOnce(&mut Settings) + Send + 'static) {
    *action = Some(Action::Change(Box::new(change)));
}

/// Draws the current screen. Returns what the person asked for, if anything.
pub fn draw(ui: &mut Ui, insets: Insets, nav: &mut Nav, view: &View) -> Option<Action> {
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0, theme::BG);
    let now = ui.input(|input| input.time);
    // A screen slides a little and fades in as it opens; with animations off it is just there.
    let duration = theme::motion(0.26);
    let t = if duration <= 0.0 { 1.0 } else { ((now - nav.since) as f32 / duration).clamp(0.0, 1.0) };
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    let eased = theme::ease(t);
    let shift = (1.0 - eased) * 24.0 * if nav.forward { 1.0 } else { -1.0 };
    let area = Rect::from_min_max(full.min + vec2(insets.left, insets.top), full.max - vec2(insets.right, insets.bottom));
    let mut action = None;
    let screen = nav.screen();
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.set_opacity(0.2 + 0.8 * eased);
        action = match screen {
            Screen::Home => home(ui, area, shift, nav, view, now),
            screen => settings_screen(ui, area, shift, nav, view, now, screen),
        };
    });
    action
}

fn home(ui: &mut Ui, area: Rect, shift: f32, nav: &mut Nav, view: &View, now: f64) -> Option<Action> {
    let mut action = None;
    let inner = Rect::from_min_max(area.min + vec2(24.0, 16.0), area.max - vec2(24.0, 24.0)).translate(vec2(shift, 0.0));
    let painter = ui.painter().clone();
    let mark = Rect::from_min_size(pos2(inner.min.x, inner.min.y + 8.0), vec2(28.0, 28.0));
    brand::brand_mark(ui, mark);
    painter.text(mark.right_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, "Lumen", theme::semibold(18.0), theme::TEXT);
    let gear = Rect::from_min_size(pos2(inner.max.x - 44.0 + 8.0, inner.min.y), vec2(44.0, 44.0));
    if widgets::icon_button(ui, Id::unique("home-settings"), gear, &icons::SETTINGS, IconLook::toolbar(44.0), "Settings").clicked() {
        nav.open(Screen::Settings, now);
    }

    let title = if view.sharing { "Sharing your screen" } else { "Ready to share" };
    let mut y = inner.min.y + 72.0;
    painter.text(pos2(inner.min.x, y), Align2::LEFT_TOP, title, theme::semibold(30.0), theme::TEXT);
    y += 52.0;
    let line = |y: &mut f32, label: &str, value: &str| {
        painter.text(pos2(inner.min.x, *y), Align2::LEFT_TOP, label, theme::regular(13.5), theme::MUTED);
        let shown = painter.text(pos2(inner.min.x, *y + 20.0), Align2::LEFT_TOP, value, theme::semibold(20.0), theme::TEXT);
        *y += 62.0;
        shown
    };
    match &view.url {
        Some(url) => line(&mut y, "Open on your PC", url),
        None => line(&mut y, "Open on your PC", "Connect to Wi-Fi first"),
    };
    line(&mut y, "PIN", &spaced_pin(&view.settings.pin));
    let watching = match view.viewers.len() {
        0 => "Nobody yet".to_string(),
        1 => view.viewers[0].clone(),
        count => format!("{count} viewers"),
    };
    line(&mut y, "Watching", &watching);
    let linked = if !view.settings.link {
        "Link is off".to_string()
    } else if view.linked.is_empty() {
        if view.settings.pcs.is_empty() { "No saved PCs yet".to_string() } else { "Waiting for your PCs".to_string() }
    } else {
        view.linked.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>().join(", ")
    };
    let shown = line(&mut y, "Linked PCs", &linked);
    if !view.linked.is_empty() {
        widgets::live_dot(ui, pos2(shown.max.x + 12.0, shown.center().y), 4.0);
    }
    if let Some(problem) = &view.problem {
        widgets::paragraph(ui, pos2(inner.min.x, y), problem, theme::regular(14.0), theme::DANGER, inner.width());
    }

    let look = Look::large(if view.sharing { Kind::Danger } else { Kind::Primary });
    let button = Rect::from_min_size(inner.left_bottom() - vec2(0.0, look.height), vec2(inner.width(), look.height));
    let label = if view.sharing { "Stop sharing" } else { "Share screen" };
    if widgets::button_in(ui, button, label, &look, true).clicked() {
        action = Some(if view.sharing { Action::Stop } else { Action::Share });
    }

    let settings = &view.settings;
    let tip = settings.link && settings.notifications && !view.notification_access && !settings.hide_notification_tip && !settings.pcs.is_empty();
    if tip {
        let card = Rect::from_min_max(pos2(inner.min.x, button.min.y - 16.0 - 132.0), pos2(inner.max.x, button.min.y - 16.0));
        if card.min.y > y + 24.0 {
            if let Some(picked) = notification_tip(ui, card) {
                action = Some(picked);
            }
        }
    }
    action
}

/// The home screen's offer to show notifications on the PC.
fn notification_tip(ui: &mut Ui, card: Rect) -> Option<Action> {
    let painter = ui.painter();
    painter.rect_filled(card, CornerRadius::same(16), theme::SURFACE);
    painter.rect_stroke(card, CornerRadius::same(16), Stroke::new(1.0, theme::HAIRLINE), StrokeKind::Inside);
    let glyph = Rect::from_min_size(card.min + vec2(16.0, 16.0), vec2(20.0, 20.0));
    icons::paint(painter, glyph, &icons::BELL, theme::AMBER, 1.5);
    painter.text(pos2(glyph.max.x + 10.0, glyph.center().y), Align2::LEFT_CENTER, "See notifications on your PC", theme::semibold(14.5), theme::TEXT);
    widgets::paragraph(
        ui,
        pos2(card.min.x + 16.0, glyph.max.y + 8.0),
        "Let Lumen read notifications, and they show up on your linked PCs, where you can answer them.",
        theme::regular(12.5),
        theme::FAINT,
        card.width() - 32.0,
    );
    let primary = Look::small(Kind::Primary);
    let ghost = Look::small(Kind::Ghost);
    let allow_width = widgets::button_width(ui, "Allow", &primary);
    let later_width = widgets::button_width(ui, "Not now", &ghost);
    let allow = Rect::from_min_size(pos2(card.max.x - 16.0 - allow_width, card.max.y - 14.0 - 36.0), vec2(allow_width, 36.0));
    let later = Rect::from_min_size(pos2(allow.min.x - 8.0 - later_width, allow.min.y), vec2(later_width, 36.0));
    let mut action = None;
    if widgets::button_in(ui, later, "Not now", &ghost, true).clicked() {
        change(&mut action, |settings| settings.hide_notification_tip = true);
    }
    if widgets::button_in(ui, allow, "Allow", &primary, true).clicked() {
        action = Some(Action::NotificationAccess);
    }
    action
}

fn settings_screen(ui: &mut Ui, area: Rect, shift: f32, nav: &mut Nav, view: &View, now: f64, screen: Screen) -> Option<Action> {
    let mut action = None;
    let bar = Rect::from_min_size(area.min, vec2(area.width(), 60.0));
    let back = Rect::from_min_size(pos2(bar.min.x + 8.0, bar.center().y - 22.0), vec2(44.0, 44.0));
    if widgets::icon_button(ui, Id::unique("back"), back, &icons::ARROW_BACK, IconLook::toolbar(44.0), "Back").clicked() {
        nav.back(now);
        return None;
    }
    ui.painter().text(pos2(back.max.x + 8.0 + shift, bar.center().y), Align2::LEFT_CENTER, screen.title(), theme::semibold(20.0), theme::TEXT);
    let body = Rect::from_min_max(pos2(area.min.x, bar.max.y), area.max);
    ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
        egui::ScrollArea::vertical().id_salt(("screen", screen as u8)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let width = ui.available_width();
            let page = Page { left: ui.cursor().min.x + 16.0 + shift, width: (width - 32.0).max(200.0) };
            ui.add_space(8.0);
            match screen {
                Screen::Settings => root(ui, &page, nav, view, now),
                Screen::Sharing => sharing(ui, &page, view, &mut action),
                Screen::Pcs => pcs(ui, &page, nav, view, &mut action),
                Screen::Link => link(ui, &page, nav, view, now, &mut action),
                Screen::Notifications => notifications(ui, &page, view, &mut action),
                Screen::Clipboard => clipboard(ui, &page, view, &mut action),
                Screen::About => about(ui, &page),
                Screen::Home => {}
            }
            ui.add_space(32.0);
        });
    });
    action
}

fn root(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    if card.link(ui, "sharing", &icons::PRESENT, "Screen sharing", &sharing_summary(settings)) {
        nav.open(Screen::Sharing, now);
    }
    if card.link(ui, "pcs", &icons::DESKTOP, "Saved PCs", &pcs_summary(view)) {
        nav.open(Screen::Pcs, now);
    }
    card.end(ui);
    page.space(ui, 22.0);
    page.subheading(ui, "Phone link");
    let mut card = Card::begin(ui, page);
    if card.link(ui, "link", &icons::PHONE, "Link", &link_summary(view)) {
        nav.open(Screen::Link, now);
    }
    if card.link(ui, "notifications", &icons::BELL, "Notifications", &notifications_summary(view)) {
        nav.open(Screen::Notifications, now);
    }
    if card.link(ui, "clipboard", &icons::CLIPBOARD, "Clipboard", &clipboard_summary(settings)) {
        nav.open(Screen::Clipboard, now);
    }
    card.end(ui);
    page.space(ui, 22.0);
    let mut card = Card::begin(ui, page);
    if card.link(ui, "about", &icons::INFO, "About", &format!("Lumen {}", env!("CARGO_PKG_VERSION"))) {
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
    if let Some(on) = card.switch(ui, "sound", "Phone sound", detail, settings.sound, true) {
        change(action, move |settings| settings.sound = on);
    }
    card.end(ui);
    if view.sharing {
        page.note(ui, "Changes apply the next time you share.", theme::AMBER);
    }
    page.space(ui, 22.0);
    let mut card = Card::begin(ui, page);
    let title = format!("PIN {}", spaced_pin(&settings.pin));
    if card.button(ui, "pin", &title, "A PC that isn't saved types it once to watch.", "New PIN", true) {
        change(action, |settings| settings.pin = store::new_pin());
    }
    card.end(ui);
}

fn pcs(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, action: &mut Option<Action>) {
    let saved = &view.settings.pcs;
    let mut card = Card::begin(ui, page);
    if saved.is_empty() {
        card.text(
            ui,
            "No saved PCs",
            "When a PC types the PIN with “Remember this PC” on, it shows here. Saved PCs watch without the PIN and can link.",
        );
    }
    for pc in saved {
        let detail = if view.linked.iter().any(|(id, _)| *id == pc.id) {
            "Linked now".to_string()
        } else if view.viewers.iter().any(|viewer| *viewer == pc.name) {
            "Watching now".to_string()
        } else {
            format!("Seen {}", ago(view.now_ms, pc.last_seen_at.max(pc.added_at)))
        };
        if card.button(ui, &pc.id, &pc.name, &detail, "Forget", true) {
            let id = pc.id.clone();
            change(action, move |settings| settings.pcs.retain(|saved| saved.id != id));
        }
    }
    card.end(ui);
    if saved.is_empty() {
        return;
    }
    page.note(ui, "A forgotten PC has to type the PIN again to watch, and stops linking.", theme::FAINT);
    page.space(ui, 22.0);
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

fn link(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = "Saved PCs on this Wi-Fi stay in touch with this phone while Lumen runs, even when you aren't sharing.";
    if let Some(on) = card.switch(ui, "link", "Stay linked", detail, settings.link, true) {
        change(action, move |settings| settings.link = on);
    }
    card.end(ui);
    if settings.link {
        let linked = if view.linked.is_empty() {
            "No PC is linked right now.".to_string()
        } else {
            format!("Linked now: {}.", view.linked.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>().join(", "))
        };
        page.note(ui, &linked, theme::MUTED);
    }
    page.space(ui, 22.0);
    page.subheading(ui, "What linked PCs get");
    let mut card = Card::begin(ui, page);
    if card.link(ui, "notifications", &icons::BELL, "Notifications", &notifications_summary(view)) {
        nav.open(Screen::Notifications, now);
    }
    if card.link(ui, "clipboard", &icons::CLIPBOARD, "Clipboard", &clipboard_summary(settings)) {
        nav.open(Screen::Clipboard, now);
    }
    let detail = "Linked PCs show the battery level and whether Do Not Disturb is on.";
    if let Some(on) = card.switch(ui, "status", "Battery and Do Not Disturb", detail, settings.status, settings.link) {
        change(action, move |settings| settings.status = on);
    }
    let detail = "A linked PC can make this phone ring at full alarm volume for 30 seconds, even on silent.";
    if let Some(on) = card.switch(ui, "ring", "Ring to find this phone", detail, settings.ring, settings.link) {
        change(action, move |settings| settings.ring = on);
    }
    card.end(ui);
    page.note(ui, "Links go straight from this phone to your PCs over Wi-Fi, encrypted. Nothing goes through the internet.", theme::FAINT);
}

fn notifications(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let (detail, label) = if view.notification_access {
        ("Allowed. Lumen reads notifications only to send them to your linked PCs.", "Manage")
    } else {
        ("Android hasn't let Lumen read notifications yet. Lumen reads them only to send them to your linked PCs.", "Allow")
    };
    if card.button(ui, "access", "Notification access", detail, label, true) {
        *action = Some(Action::NotificationAccess);
    }
    card.end(ui);
    page.space(ui, 22.0);
    let mut card = Card::begin(ui, page);
    let detail = "Show this phone's notifications on linked PCs, and answer or dismiss them there.";
    if let Some(on) = card.switch(ui, "send", "Send notifications", detail, settings.notifications, settings.link) {
        change(action, move |settings| settings.notifications = on);
    }
    let detail = "When off, notifications an app marks private, and ones that look like sign-in codes, show as “Hidden” and can't be answered.";
    let enabled = settings.link && settings.notifications;
    if let Some(on) = card.switch(ui, "sensitive", "Show private content", detail, settings.notification_sensitive, enabled) {
        change(action, move |settings| settings.notification_sensitive = on);
    }
    card.end(ui);
    if !settings.link {
        page.note(ui, "Link is off, so nothing is sent.", theme::AMBER);
    }
    page.space(ui, 22.0);
    page.subheading(ui, "Apps");
    let mut apps: Vec<(&String, &String)> = settings.notification_apps.iter().collect();
    apps.sort_by_key(|(_, label)| label.to_lowercase());
    let mut card = Card::begin(ui, page);
    if apps.is_empty() {
        card.text(ui, "No apps yet", "Apps show up here after they post a notification.");
    }
    for (app, label) in apps {
        let muted = settings.muted_apps.contains_key(app);
        if let Some(on) = card.switch(ui, app, label, "", !muted, enabled) {
            let (app, label) = (app.clone(), label.clone());
            change(action, move |settings| {
                if on {
                    settings.muted_apps.remove(&app);
                } else {
                    settings.muted_apps.insert(app, label);
                }
            });
        }
    }
    card.end(ui);
    page.note(ui, "Ongoing notifications, such as a music player's, and Lumen's own are never sent.", theme::FAINT);
}

fn clipboard(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let settings = &view.settings;
    let mut card = Card::begin(ui, page);
    let detail = "Text you copy here goes to your linked PCs, and text copied on them comes here.";
    if let Some(on) = card.switch(ui, "clipboard", "Sync the clipboard", detail, settings.clipboard, settings.link) {
        change(action, move |settings| settings.clipboard = on);
    }
    let detail = "Passwords and codes that apps mark sensitive stay on this phone.";
    let enabled = settings.link && settings.clipboard;
    if let Some(on) = card.switch(ui, "sensitive", "Keep sensitive copies here", detail, settings.clipboard_skip_sensitive, enabled) {
        change(action, move |settings| settings.clipboard_skip_sensitive = on);
    }
    card.end(ui);
    if !settings.link {
        page.note(ui, "Link is off, so nothing is sent.", theme::AMBER);
    }
    page.note(
        ui,
        "Android lets apps read what you copy only while they are open, so text copied on this phone goes out when you open Lumen. Text copied on a PC arrives right away.",
        theme::FAINT,
    );
}

fn about(ui: &mut Ui, page: &Page) {
    let mut card = Card::begin(ui, page);
    let version = format!("Lumen {}", env!("CARGO_PKG_VERSION"));
    card.text(ui, &version, "Share this phone's screen with a PC on the same Wi-Fi, and keep it in touch with your PCs.");
    card.text(ui, "Private by design", "No account and no servers. Your PCs connect to this phone directly over Wi-Fi, and links are encrypted.");
    card.text(ui, "Open source", "Free software under the GPL-3.0 license.");
    card.end(ui);
}

fn sharing_summary(settings: &Settings) -> String {
    let sound = if settings.sound { " · sound" } else { "" };
    format!("{} · {} fps · up to {} Mbps{sound}", settings.resolution.label(), settings.fps, settings.bitrate_mbps)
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
    match settings.muted_apps.len() {
        0 => "Sending".to_string(),
        1 => "Sending · 1 app muted".to_string(),
        count => format!("Sending · {count} apps muted"),
    }
}

fn clipboard_summary(settings: &Settings) -> String {
    match (settings.link, settings.clipboard) {
        (false, _) => "Off while Link is off".to_string(),
        (true, true) => "Syncing".to_string(),
        (true, false) => "Off".to_string(),
    }
}

/// "123 456", easier to read out than "123456".
fn spaced_pin(pin: &str) -> String {
    if pin.len() == 6 && pin.is_ascii() {
        format!("{} {}", &pin[..3], &pin[3..])
    } else {
        pin.to_string()
    }
}

/// How long ago `then` was, in words: "just now", "5 minutes ago", "yesterday", "3 days ago".
pub fn ago(now_ms: u64, then_ms: u64) -> String {
    if then_ms == 0 || then_ms > now_ms {
        return "just now".to_string();
    }
    let minutes = (now_ms - then_ms) / 60_000;
    let hours = minutes / 60;
    let days = hours / 24;
    match (minutes, hours, days) {
        (0, _, _) => "just now".to_string(),
        (1, _, _) => "a minute ago".to_string(),
        (minutes, 0, _) => format!("{minutes} minutes ago"),
        (_, 1, _) => "an hour ago".to_string(),
        (_, hours, 0) => format!("{hours} hours ago"),
        (_, _, 1) => "yesterday".to_string(),
        (_, _, days) if days < 60 => format!("{days} days ago"),
        (_, _, days) => format!("{} months ago", days / 30),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_reads_naturally() {
        let now = 100 * 86_400_000;
        assert_eq!(ago(now, now - 10_000), "just now");
        assert_eq!(ago(now, now - 60_000), "a minute ago");
        assert_eq!(ago(now, now - 5 * 60_000), "5 minutes ago");
        assert_eq!(ago(now, now - 3_600_000), "an hour ago");
        assert_eq!(ago(now, now - 5 * 3_600_000), "5 hours ago");
        assert_eq!(ago(now, now - 86_400_000), "yesterday");
        assert_eq!(ago(now, now - 3 * 86_400_000), "3 days ago");
        assert_eq!(ago(now, now - 90 * 86_400_000), "3 months ago");
        assert_eq!(ago(now, 0), "just now");
    }

    #[test]
    fn back_walks_the_screens_and_stops_at_home() {
        let mut nav = Nav::default();
        nav.open(Screen::Settings, 1.0);
        nav.open(Screen::Link, 2.0);
        nav.open(Screen::Notifications, 3.0);
        assert_eq!(nav.screen(), Screen::Notifications);
        assert!(nav.back(4.0));
        assert_eq!(nav.screen(), Screen::Link);
        assert!(nav.back(5.0));
        assert!(nav.back(6.0));
        assert_eq!(nav.screen(), Screen::Home);
        assert!(!nav.back(7.0));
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
        assert_eq!(notifications_summary(&view), "Sending · 1 app muted");
        assert_eq!(spaced_pin("123456"), "123 456");
    }
}
