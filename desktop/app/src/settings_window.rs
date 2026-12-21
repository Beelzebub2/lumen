//! Lumen's settings, in one window: the sections on the left, their settings on the right. Every switch takes
//! effect at once; there is nothing to save.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Id, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::shared::Shared;
use crate::store::{self, Settings};
use crate::sync::link::{PhoneLink, State as LinkState};
use crate::system;
use crate::ui::form::{Card, Page};
use crate::ui::icons::{self, Icon};
use crate::ui::shell::{self, Shell, TitleAction, TitleBar};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, mix, Kind, Look};
use crate::update::UpdateState;

const TITLE: f32 = 42.0;
const NAV: f32 = 216.0;
const CONTENT_MAX: f32 = 600.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    General,
    Phones,
    Notifications,
    Clipboard,
    Screen,
    Privacy,
    About,
}

const SECTIONS: [(Section, &str, &Icon); 7] = [
    (Section::General, "General", &icons::SETTINGS),
    (Section::Phones, "Phones", &icons::PHONE),
    (Section::Notifications, "Notifications", &icons::BELL),
    (Section::Clipboard, "Clipboard", &icons::CLIPBOARD),
    (Section::Screen, "Screen and sound", &icons::SPEAKER),
    (Section::Privacy, "Privacy", &icons::SHIELD),
    (Section::About, "About", &icons::INFO),
];

/// What the settings ask the rest of the app to do.
pub enum Request {
    /// A setting changed: phones and notifications follow it.
    Changed,
    ClearNotifications,
    Ring(String),
    /// Make this phone the PC's speaker, or stop that.
    Speaker(String, bool),
    ForgetEverything,
    Close,
}

/// What the window shows that lives elsewhere.
pub struct View {
    /// Each saved phone's link, when it has one.
    pub links: BTreeMap<String, PhoneLink>,
    /// Apps that posted this session: package name and name.
    pub apps: BTreeMap<String, String>,
    /// How many notifications are listed this session.
    pub history: usize,
    pub update: UpdateState,
}

pub struct SettingsWindow {
    pub shell: Shell,
    state: State,
}

struct State {
    shared: Arc<Shared>,
    section: Section,
    /// When the section last changed, for its entrance.
    since: Instant,
    confirm_forget: bool,
    /// A setting Windows would not take, such as starting at sign-in.
    problem: Option<String>,
    remote: BTreeMap<String, RemoteForm>,
}

#[derive(Default)]
struct RemoteForm {
    url: String,
    token: String,
    result: Arc<std::sync::Mutex<Option<&'static str>>>,
}

/// The window's starting height. A debug build takes LUMEN_SETTINGS_HEIGHT, to see a long section whole.
fn start_height() -> f64 {
    #[cfg(debug_assertions)]
    if let Some(height) = std::env::var("LUMEN_SETTINGS_HEIGHT").ok().and_then(|value| value.parse().ok()) {
        return height;
    }
    600.0
}

impl SettingsWindow {
    pub fn new(event_loop: &ActiveEventLoop, shared: Arc<Shared>, section: Section) -> Result<SettingsWindow, String> {
        let attributes = Window::default_attributes()
            .with_title("Lumen Settings")
            .with_inner_size(winit::dpi::LogicalSize::new(800.0, start_height()))
            .with_min_inner_size(winit::dpi::LogicalSize::new(640.0, 460.0));
        let shell = Shell::new(event_loop, &shared.gpu, attributes, shared.proxy.clone())?;
        let state = State { shared, section, since: Instant::now(), confirm_forget: false, problem: None, remote: BTreeMap::new() };
        Ok(SettingsWindow { shell, state })
    }

    pub fn open_section(&mut self, section: Section) {
        if self.state.section != section {
            self.state.section = section;
            self.state.since = Instant::now();
        }
    }

    pub fn draw(&mut self, view: &View) -> Vec<Request> {
        let window = Arc::clone(&self.shell.window);
        let state = &mut self.state;
        let mut requests = Vec::new();
        self.shell.draw(None, |ui| state.ui(ui, &window, view, &mut requests));
        requests
    }
}

impl State {
    fn ui(&mut self, ui: &mut Ui, window: &Window, view: &View, requests: &mut Vec<Request>) {
        let full = ui.max_rect();
        ui.painter().rect_filled(full, CornerRadius::ZERO, BG);
        ui.painter().rect_stroke(full, CornerRadius::ZERO, Stroke::new(1.0, HAIRLINE), StrokeKind::Inside);

        let title = Rect::from_min_size(full.min, vec2(full.width(), TITLE));
        let bar = TitleBar { title: "Settings", height: TITLE, pin: None, maximize: true, brand: true };
        match shell::title_bar(ui, window, title, &bar) {
            Some(TitleAction::Minimize) => window.set_minimized(true),
            Some(TitleAction::Maximize) => window.set_maximized(!window.is_maximized()),
            Some(TitleAction::Close) => requests.push(Request::Close),
            _ => {}
        }

        let nav = Rect::from_min_max(pos2(full.min.x + 1.0, title.max.y), pos2(full.min.x + NAV, full.max.y - 1.0));
        self.nav(ui, nav);

        let area = Rect::from_min_max(pos2(nav.max.x + 1.0, title.max.y), pos2(full.max.x - 1.0, full.max.y - 1.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::ScrollArea::vertical().id_salt(("settings", self.section as u8)).auto_shrink([false, false]).show(ui, |ui| {
                let width = ui.available_width();
                let column = width.min(CONTENT_MAX + 64.0);
                let left = ui.cursor().min.x + 32.0;
                let inner = (column - 64.0).max(240.0);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                // The section rises in as it opens.
                let t = theme::ease((self.since.elapsed().as_secs_f32() / theme::motion(0.3).max(0.001)).min(1.0));
                if t < 1.0 {
                    ui.ctx().request_repaint();
                }
                ui.add_space(26.0 + 6.0 * (1.0 - t));
                ui.scope(|ui| {
                    ui.set_opacity(t);
                    let mut page = Page { left, width: inner };
                    match self.section {
                        Section::General => self.general(ui, &mut page, view, requests),
                        Section::Phones => self.phones(ui, &mut page, view, requests),
                        Section::Notifications => self.notifications(ui, &mut page, view, requests),
                        Section::Clipboard => self.clipboard(ui, &mut page, requests),
                        Section::Screen => self.screen(ui, &mut page, requests),
                        Section::Privacy => self.privacy(ui, &mut page, requests),
                        Section::About => self.about(ui, &mut page, view),
                    }
                });
                ui.add_space(32.0);
            });
        });
        shell::resize_edges(ui, window, full);
    }

    fn nav(&mut self, ui: &mut Ui, rect: Rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, WELL);
        painter.vline(rect.max.x + 0.5, rect.y_range(), Stroke::new(1.0, HAIRLINE));
        let mut y = rect.min.y + 18.0;
        for (section, label, icon) in SECTIONS {
            let item = Rect::from_min_size(pos2(rect.min.x + 12.0, y), vec2(rect.width() - 24.0, 38.0));
            let id = Id::unique(("section", section as u8));
            let response = ui.interact(item, id, Sense::click());
            response.widget_info(|| WidgetInfo::selected(Role::Tab, true, self.section == section, label));
            if response.clicked() {
                self.open(section);
            }
            let on = ui.ctx().animate_bool_with_time(id.with("on"), self.section == section, theme::motion(0.2));
            let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
            let painter = ui.painter();
            let fill = mix(mix(WELL, SURFACE, hover), RAISED, on);
            painter.rect_filled(item, CornerRadius::same(10), fill);
            if on > 0.0 {
                let marker = Rect::from_min_size(pos2(item.min.x, item.center().y - 8.0 * on), vec2(3.0, 16.0 * on));
                painter.rect_filled(marker, CornerRadius::same(2), AMBER);
            }
            let color = mix(MUTED, AMBER, on);
            icons::paint(painter, Rect::from_center_size(pos2(item.min.x + 22.0, item.center().y), vec2(18.0, 18.0)), icon, color, 1.6);
            let text = mix(mix(MUTED, TEXT, hover), TEXT, on);
            let font = if self.section == section { theme::semibold(13.5) } else { theme::medium(13.5) };
            painter.text(pos2(item.min.x + 42.0, item.center().y), Align2::LEFT_CENTER, label, font, text);
            widgets::focus_ring(ui, &response, item, 10);
            response.on_hover_cursor(CursorIcon::PointingHand);
            y += 42.0;
        }
        // Arrow keys move between sections while one has focus.
        let focused = SECTIONS.iter().position(|(section, _, _)| ui.memory(|memory| memory.has_focus(Id::unique(("section", *section as u8)))));
        if let Some(index) = focused {
            let (up, down) = ui.input(|input| (input.key_pressed(egui::Key::ArrowUp), input.key_pressed(egui::Key::ArrowDown)));
            let next = if up { index.checked_sub(1) } else if down { Some((index + 1).min(SECTIONS.len() - 1)) } else { None };
            if let Some(next) = next {
                let section = SECTIONS[next].0;
                self.open(section);
                ui.memory_mut(|memory| memory.request_focus(Id::unique(("section", section as u8))));
            }
        }
    }

    fn open(&mut self, section: Section) {
        if self.section != section {
            self.section = section;
            self.since = Instant::now();
            self.confirm_forget = false;
        }
    }

    fn change(&self, requests: &mut Vec<Request>, change: impl FnOnce(&mut Settings)) {
        self.shared.store.update(change);
        requests.push(Request::Changed);
    }

    // ------------------------------------------------------------------ sections

    fn general(&mut self, ui: &mut Ui, page: &mut Page, view: &View, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "General", "How Lumen starts and stays around.");
        let mut card = Card::begin(ui, page);
        let starts = system::starts_at_sign_in();
        if let Some(on) = card.switch(ui, "sign-in", "Start Lumen when you sign in", "It waits in the notification area, so your phones stay linked.", starts, true) {
            match system::set_start_at_sign_in(on) {
                Ok(()) => {
                    self.problem = None;
                    self.change(requests, |settings| settings.start_at_sign_in = on);
                }
                Err(error) => self.problem = Some(format!("Windows did not take that change: {error}")),
            }
        }
        if let Some(on) = card.switch(
            ui,
            "background",
            "Keep Lumen running when its window is closed",
            "Lumen stays in the notification area. Quit it from there.",
            settings.background,
            true,
        ) {
            self.change(requests, |settings| settings.background = on);
        }
        if let Some(on) = card.switch(
            ui,
            "open-saved",
            "Open saved phones when they go live",
            "A saved phone's screen opens by itself as soon as it starts sharing.",
            settings.open_saved,
            true,
        ) {
            self.change(requests, |settings| settings.open_saved = on);
        }
        card.end(ui);
        if let Some(problem) = &self.problem {
            page.note(ui, problem, DANGER);
        }
        page.space(ui, 22.0);
        page.subheading(ui, "Updates");
        let mut card = Card::begin(ui, page);
        let (title, detail) = match &view.update {
            UpdateState::Ready { version } => (format!("Lumen {version} is ready"), "Restart Lumen from its main window to install it.".to_string()),
            UpdateState::None => (
                format!("Lumen {} is up to date", env!("CARGO_PKG_VERSION")),
                "Lumen looks for new versions on GitHub by itself and asks before installing one.".to_string(),
            ),
        };
        card.text(ui, &title, &detail);
        card.end(ui);
    }

    fn phones(&mut self, ui: &mut Ui, page: &mut Page, view: &View, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Phones", "Lumen prefers Wi-Fi. Set up a private relay to stay linked away from home.");
        let mut card = Card::begin(ui, page);
        if let Some(on) = card.switch(
            ui,
            "link",
            "Link saved phones",
            "Their notifications, clipboard and battery reach this PC. Link messages are end-to-end encrypted.",
            settings.link,
            true,
        ) {
            self.change(requests, |settings| settings.link = on);
        }
        card.end(ui);
        page.space(ui, 22.0);
        page.subheading(ui, "Saved phones");
        if settings.phones.is_empty() {
            page.note(
                ui,
                "No phone is saved yet. Open a phone's screen, enter its PIN and tick Remember this PC; it then shows up here.",
                MUTED,
            );
            return;
        }
        for (id, saved) in &settings.phones {
            let link = view.links.get(id);
            let mut card = Card::begin(ui, page);
            let name = link
                .and_then(|link| link.hello.as_ref())
                .map(|hello| hello.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| if saved.name.is_empty() { "Saved phone".to_string() } else { saved.name.clone() });
            let linked = link.is_some_and(|link| link.state == LinkState::Linked);
            let status = phone_status(settings.link && saved.link, link);
            let can_ring = linked && link.and_then(|link| link.hello.as_ref()).is_some_and(|hello| hello.can(lumen_link::message::features::RING));
            match phone_row(&mut card, ui, id, &name, &status, linked, can_ring) {
                Some(PhoneAction::Ring) => requests.push(Request::Ring(id.clone())),
                Some(PhoneAction::Forget) => {
                    self.shared.store.forget_phone(id);
                    requests.push(Request::Changed);
                }
                None => {}
            }
            if let Some(on) = card.switch(
                ui,
                &format!("link-{id}"),
                "Link this phone",
                "Off keeps it saved for its screen, without notifications or clipboard.",
                saved.link,
                settings.link,
            ) {
                let id = id.clone();
                self.change(requests, move |settings| {
                    if let Some(saved) = settings.phones.get_mut(&id) {
                        saved.link = on;
                    }
                });
            }
            let speaker = link.is_some_and(|link| link.speaker);
            let can_play = link.is_some_and(|link| link.can(lumen_link::message::features::SPEAKER));
            let detail = speaker_detail(link, can_play);
            if let Some(on) = card.switch(ui, &format!("speaker-{id}"), "Play this PC's sound on it", detail, speaker, speaker || can_play) {
                requests.push(Request::Speaker(id.clone(), on));
            }
            card.end(ui);
            page.space(ui, 12.0);
            let mut card = Card::begin(ui, page);
            if let Some(device) = &saved.relay {
                if let Some(enabled) = card.switch(ui, &format!("remote-{id}"), "Remote Link", &device.server, device.enabled, settings.link && saved.link) {
                    self.change(requests, |settings| {
                        if let Some(device) = settings.phones.get_mut(id).and_then(|p| p.relay.as_mut()) {
                            device.enabled = enabled;
                        }
                    });
                }
                card.end(ui);
            } else {
                let form = self.remote.entry(id.clone()).or_default();
                let result = *form.result.lock().unwrap();
                let pending = result == Some("Enrolling…");
                let enroll = card.button(ui, &format!("enroll-{id}"), "Remote Link", "Optional. Use a separate token for each device.", "Enroll", !pending && !form.token.is_empty() && !form.url.is_empty());
                card.end(ui);
                ui.push_id(id, |ui| {
                    for (field, hint, secret) in [(&mut form.url, "Relay server URL (https://…)", false), (&mut form.token, "Single-use token", true)] {
                        ui.add_space(6.0);
                        let rect = Rect::from_min_size(pos2(page.left, ui.cursor().min.y), vec2(page.width, 32.0));
                        ui.put(rect, egui::TextEdit::singleline(field).id_salt(hint).hint_text(hint).password(secret).char_limit(512));
                    }
                });
                if let Some(message) = result { page.note(ui, message, MUTED); }
                if pending { ui.ctx().request_repaint_after(std::time::Duration::from_millis(250)); }
                if enroll {
                    let Some(key) = lumen_link::link_key(&saved.key) else { continue };
                    let (url, token) = (form.url.clone(), std::mem::take(&mut form.token));
                    let (target, result) = (id.clone(), form.result.clone());
                    let store = self.shared.store.clone();
                    *result.lock().unwrap() = Some("Enrolling…");
                    ui.ctx().request_repaint();
                    self.shared.runtime.spawn(async move {
                        let outcome = lumen_link::remote::Device::enroll(&url, &token, lumen_link::relay::Role::Pc, &key).await;
                        match outcome {
                            Ok(device) => {
                                store.update(|settings| {
                                    if let Some(phone) = settings.phones.get_mut(&target).filter(|p| lumen_link::link_key(&p.key) == Some(key)) {
                                        phone.relay = Some(device);
                                    }
                                });
                                *result.lock().unwrap() = None;
                            }
                            Err(e) => *result.lock().unwrap() = Some(e),
                        }
                    });
                }
            }
            page.space(ui, 12.0);
        }
    }

    fn notifications(&mut self, ui: &mut Ui, page: &mut Page, view: &View, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Notifications", "Your phone's notifications, on this PC. Reply, act on them or dismiss them from here.");
        let mut card = Card::begin(ui, page);
        if let Some(on) = card.switch(
            ui,
            "notifications",
            "Show phone notifications",
            "The phone sends them only while this is on, and only for apps it allows in its own Lumen settings.",
            settings.notifications,
            settings.link,
        ) {
            self.change(requests, |settings| settings.notifications = on);
        }
        card.end(ui);
        let on = settings.link && settings.notifications;

        page.space(ui, 22.0);
        page.subheading(ui, "Privacy");
        let mut card = Card::begin(ui, page);
        let rows: [(&str, &str, &str, bool, fn(&mut Settings, bool)); 7] = [
            ("text", "Show what they say", "Off shows only which app a notification is from.", settings.notification_text, |s, v| s.notification_text = v),
            (
                "sensitive",
                "Show sensitive notifications",
                "Private messages and one-time codes, when the phone allows sending them.",
                settings.notification_sensitive,
                |s, v| s.notification_sensitive = v,
            ),
            ("locked", "Hide what they say while this PC is locked", "The lock screen shows only the app's name.", settings.hide_when_locked, |s, v| s.hide_when_locked = v),
            (
                "busy",
                "Stay quiet while presenting or in full screen",
                "Nothing pops up during a presentation, a game or a full-screen video.",
                settings.quiet_when_busy,
                |s, v| s.quiet_when_busy = v,
            ),
            (
                "presenting",
                "Stay quiet while this PC is shown on a phone",
                "So nothing private appears on the phone's screen.",
                settings.quiet_when_presenting,
                |s, v| s.quiet_when_presenting = v,
            ),
            ("sound", "Play a sound", "Silent phone notifications stay silent.", settings.notification_sound, |s, v| s.notification_sound = v),
            (
                "mirror",
                "Dismiss on the phone too",
                "Closing a notification here closes it on the phone.",
                settings.mirror_dismissals,
                |s, v| s.mirror_dismissals = v,
            ),
        ];
        for (id, title, detail, value, set) in rows {
            if let Some(value) = card.switch(ui, id, title, detail, value, on) {
                self.change(requests, |settings| set(settings, value));
            }
        }
        card.end(ui);

        page.space(ui, 22.0);
        page.subheading(ui, "Apps");
        let mut apps = view.apps.clone();
        for (app, name) in &settings.muted_apps {
            apps.entry(app.clone()).or_insert_with(|| name.clone());
        }
        if apps.is_empty() {
            page.note(ui, "Apps show up here after they post a notification. Turn one off to stop seeing it on this PC.", MUTED);
        } else {
            let mut card = Card::begin(ui, page);
            for (app, name) in &apps {
                let shown = !settings.muted_apps.contains_key(app);
                let title = if name.is_empty() { app.as_str() } else { name.as_str() };
                if let Some(show) = card.switch(ui, &format!("app-{app}"), title, app, shown, on) {
                    let (app, name) = (app.clone(), name.clone());
                    self.change(requests, move |settings| {
                        if show {
                            settings.muted_apps.remove(&app);
                        } else {
                            settings.muted_apps.insert(app, name);
                        }
                    });
                }
            }
            card.end(ui);
        }

        page.space(ui, 22.0);
        page.subheading(ui, "This session");
        let mut card = Card::begin(ui, page);
        let count = match view.history {
            0 => "No notifications yet".to_string(),
            1 => "1 notification".to_string(),
            count => format!("{count} notifications"),
        };
        if card.button(ui, "clear", &count, "Kept in memory only, and forgotten when Lumen quits.", "Clear", view.history > 0) {
            requests.push(Request::ClearNotifications);
        }
        card.end(ui);
    }

    fn clipboard(&mut self, ui: &mut Ui, page: &mut Page, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Clipboard", "Copy on one, paste on the other.");
        let mut card = Card::begin(ui, page);
        if let Some(on) = card.switch(ui, "clipboard", "Share the clipboard", "Copied text goes between this PC and linked phones.", settings.clipboard, settings.link) {
            self.change(requests, |settings| settings.clipboard = on);
        }
        card.end(ui);
        let on = settings.link && settings.clipboard;
        page.space(ui, 22.0);
        let mut card = Card::begin(ui, page);
        if let Some(value) = card.switch(ui, "send", "Send what you copy on this PC", "Text only, up to 256 KB.", settings.clipboard_send, on) {
            self.change(requests, |settings| settings.clipboard_send = value);
        }
        if let Some(value) = card.switch(
            ui,
            "receive",
            "Receive what you copy on a phone",
            "It is kept out of Windows' cloud clipboard.",
            settings.clipboard_receive,
            on,
        ) {
            self.change(requests, |settings| settings.clipboard_receive = value);
        }
        if let Some(value) = card.switch(
            ui,
            "secret",
            "Never send copied passwords",
            "Text a password manager asks to keep out of clipboard history stays on this PC.",
            settings.clipboard_skip_secret,
            on,
        ) {
            self.change(requests, |settings| settings.clipboard_skip_secret = value);
        }
        card.end(ui);
        page.note(
            ui,
            "On Android 10 and later, a phone can only read its clipboard while Lumen is open there, or when you share text to Lumen.",
            FAINT,
        );
    }

    fn screen(&mut self, ui: &mut Ui, page: &mut Page, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Screen and sound", "How a phone's window starts.");
        let mut card = Card::begin(ui, page);
        if let Some(on) = card.switch(
            ui,
            "control",
            "Control phones from this PC",
            "Clicks, scrolling and keys go to phones that allow it.",
            settings.control,
            true,
        ) {
            self.change(requests, |settings| settings.control = on);
        }
        if let Some(on) = card.switch(ui, "stats", "Show statistics", "Frame rate, bitrate and delay, over the picture.", settings.stats, true) {
            self.change(requests, |settings| settings.stats = on);
        }
        if let Some(on) = card.switch(ui, "muted", "Play the phone's sound", "Its music, videos and calls, on this PC.", !settings.muted, true) {
            self.change(requests, |settings| settings.muted = !on);
        }
        let mut volume = settings.volume as f32 / 100.0;
        if card.slider(ui, "volume", "Volume", &mut volume, !settings.muted) {
            let volume = (volume * 100.0).round() as u8;
            self.change(requests, |settings| settings.volume = volume);
        }
        card.end(ui);
    }

    fn privacy(&mut self, ui: &mut Ui, page: &mut Page, requests: &mut Vec<Request>) {
        page.heading(ui, "Privacy", "What Lumen keeps, where, and who can see it.");
        let folder = store::data_dir().map(|dir| dir.display().to_string()).unwrap_or_else(|| "Lumen's folder".into());
        let mut card = Card::begin(ui, page);
        card.text(ui, "Private by default", "Link uses Wi-Fi first. If you enroll both devices, your relay can forward encrypted Link traffic over the internet.");
        card.text(
            ui,
            "Encrypted between your devices",
            "Notifications and copied text travel encrypted with a key only your phone and this PC hold (ChaCha20-Poly1305).",
        );
        card.text(ui, "Notifications and copied text", "Never written to disk on this PC. The notification list is forgotten when Lumen quits.");
        card.text(ui, "Saved phones and these settings", &format!("{folder}\\settings.json"));
        card.text(ui, "App icons from notifications", &format!("{folder}\\icons"));
        card.end(ui);

        page.space(ui, 22.0);
        page.subheading(ui, "Start over");
        let mut card = Card::begin(ui, page);
        if self.confirm_forget {
            let detail = "This forgets every saved phone and all of these settings. Phones ask for their PIN again, and must save this PC again to link.";
            match card.confirm(ui, "Forget everything on this PC?", detail, "Forget everything") {
                Some(true) => {
                    self.confirm_forget = false;
                    requests.push(Request::ForgetEverything);
                }
                Some(false) => self.confirm_forget = false,
                None => {}
            }
        } else if card.button(ui, "forget", "Forget everything", "Saved phones, settings, and this PC's identity on your phones.", "Forget…", true) {
            self.confirm_forget = true;
        }
        card.end(ui);
    }

    fn about(&mut self, ui: &mut Ui, page: &mut Page, view: &View) {
        let top = ui.cursor().min.y;
        let mark = Rect::from_min_size(pos2(page.left, top), vec2(56.0, 56.0));
        shell::brand_mark(ui, mark);
        let painter = ui.painter();
        painter.text(pos2(mark.max.x + 16.0, top + 6.0), Align2::LEFT_TOP, "Lumen", theme::semibold(24.0), TEXT);
        painter.text(pos2(mark.max.x + 16.0, top + 36.0), Align2::LEFT_TOP, format!("Version {}", env!("CARGO_PKG_VERSION")), theme::regular(13.5), MUTED);
        ui.add_space(56.0 + 22.0);
        let mut card = Card::begin(ui, page);
        card.text(ui, "Your phone, on this PC", "See and hear your phone, control it, show this PC on it, and keep its notifications and clipboard in step.");
        let update = match &view.update {
            UpdateState::Ready { version } => format!("Lumen {version} is downloaded. Restart Lumen to install it."),
            UpdateState::None => "Lumen checks for new versions by itself.".to_string(),
        };
        card.text(ui, "Updates", &update);
        card.text(ui, "Licence", "GPL-3.0. The Geist font is licensed under the SIL Open Font License 1.1.");
        card.end(ui);
    }
}

/// What playing this PC's sound on the phone does, or what it waits for.
fn speaker_detail(link: Option<&PhoneLink>, can_play: bool) -> &'static str {
    match link {
        Some(link) if link.speaker && !can_play => "It goes on once the phone is linked again.",
        _ if can_play => "Everything this PC plays comes out of the phone too. This PC's own speakers stay as they are.",
        Some(link) if link.state == LinkState::Linked => "The phone needs Lumen 1.4 or later, with Play a PC's sound turned on in its Link settings.",
        _ => "For when the phone is linked.",
    }
}

/// The phone's line under its name.
fn phone_status(on: bool, link: Option<&PhoneLink>) -> String {
    if !on {
        return "Not linked".into();
    }
    let Some(link) = link else { return "Waiting for it on the network".into() };
    match &link.state {
        LinkState::Linked => {
            let mut parts = vec![if link.remote { "Linked remotely" } else { "Linked" }.to_string()];
            if let Some(status) = &link.status {
                if let Some(battery) = status.battery {
                    parts.push(if status.charging { format!("{battery}%, charging") } else { format!("{battery}%") });
                }
                if status.dnd {
                    parts.push("Do Not Disturb".into());
                }
            }
            if link.speaker {
                parts.push("plays this PC's sound".into());
            }
            parts.join(" · ")
        }
        LinkState::Connecting => "Linking…".into(),
        LinkState::Waiting => "Not on this network, or Link is off on the phone".into(),
        LinkState::Refused => "The phone forgot this PC: open its screen here and enter the PIN again".into(),
        LinkState::Failed(_) => "Could not link; trying again".into(),
    }
}

enum PhoneAction {
    Ring,
    Forget,
}

/// A saved phone: its icon, name and state, with Ring and Forget.
fn phone_row(card: &mut Card, ui: &mut Ui, id: &str, name: &str, status: &str, linked: bool, can_ring: bool) -> Option<PhoneAction> {
    let rect = card.row(ui, 72.0);
    let glyph = Rect::from_min_size(pos2(rect.min.x + 14.0, rect.center().y - 21.0), vec2(42.0, 42.0));
    let painter = ui.painter();
    painter.rect_filled(glyph, CornerRadius::same(12), RAISED);
    icons::paint(painter, Rect::from_center_size(glyph.center(), vec2(22.0, 22.0)), &icons::PHONE, if linked { AMBER } else { FAINT }, 1.56);
    if linked {
        let dot = pos2(glyph.max.x - 11.0, glyph.min.y + 11.0);
        painter.circle_filled(dot, 6.0, RAISED);
        widgets::live_dot(ui, dot, 4.0);
    }
    let ghost = Look::small(Kind::Ghost);
    let forget_width = widgets::button_width(ui, "Forget", &ghost);
    let ring_width = widgets::button_width(ui, "Ring", &ghost);
    let forget = Rect::from_min_size(pos2(rect.max.x - 14.0 - forget_width, rect.center().y - 18.0), vec2(forget_width, 36.0));
    let ring = Rect::from_min_size(pos2(forget.min.x - 8.0 - ring_width, rect.center().y - 18.0), vec2(ring_width, 36.0));
    let text_x = glyph.max.x + 14.0;
    let text_width = (ring.min.x - 12.0 - text_x).max(40.0);
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), theme::semibold(15.0), TEXT);
    job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
    let name_galley = ui.painter().layout_job(job);
    let status_galley = ui.painter().layout(status.to_string(), theme::regular(12.5), FAINT, text_width);
    let total = name_galley.size().y + 3.0 + status_galley.size().y;
    let top = rect.center().y - total / 2.0;
    let name_height = name_galley.size().y;
    ui.painter().galley(pos2(text_x, top), name_galley, TEXT);
    ui.painter().galley(pos2(text_x, top + name_height + 3.0), status_galley, FAINT);
    let mut action = None;
    ui.push_id(("phone", id), |ui| {
        if widgets::button_in(ui, ring, "Ring", &ghost, can_ring).on_hover_text("Ring the phone at full volume, to find it").clicked() {
            action = Some(PhoneAction::Ring);
        }
        if widgets::button_in(ui, forget, "Forget", &ghost, true).clicked() {
            action = Some(PhoneAction::Forget);
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::Status;

    #[test]
    fn phone_status_says_what_is_going_on() {
        assert_eq!(phone_status(false, None), "Not linked");
        let mut link = PhoneLink { state: LinkState::Linked, remote: false, hello: None, status: Some(Status { battery: Some(81), charging: true, dnd: true }), speaker: false };
        assert_eq!(phone_status(true, Some(&link)), "Linked · 81%, charging · Do Not Disturb");
        link.speaker = true;
        assert!(phone_status(true, Some(&link)).ends_with("plays this PC's sound"));
        link.state = LinkState::Refused;
        assert!(phone_status(true, Some(&link)).contains("PIN"));
    }
}
