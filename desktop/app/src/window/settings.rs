//! The pages that hold Lumen's settings. Every switch takes effect at once; there is nothing to save.

use std::sync::Arc;
use std::time::Duration;

use egui::{pos2, vec2, Color32, Rect, Ui};

use super::{Request, View};
use crate::shared::Shared;
use crate::start::Status;
use crate::store::{self, Corner, Settings};
use crate::system;
use crate::ui::ago;
use crate::ui::form::{Card, Page};
use crate::ui::shell;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, Kind, Look};
use crate::update::{self, UpdateState};

pub struct Pages {
    shared: Arc<Shared>,
    confirm_forget: bool,
    /// A setting the system would not take, such as starting at sign-in.
    problem: Option<String>,
}

impl Pages {
    pub fn new(shared: Arc<Shared>) -> Pages {
        Pages { shared, confirm_forget: false, problem: None }
    }

    /// Another page opens: a question left unanswered here is taken back.
    pub fn leave(&mut self) {
        self.confirm_forget = false;
    }

    fn change(&self, requests: &mut Vec<Request>, change: impl FnOnce(&mut Settings)) {
        self.shared.store.update(change);
        requests.push(Request::Changed);
    }

    /// Says that a page's switches rest while Link is off, with the button that turns it on.
    fn link_off(&self, ui: &mut Ui, page: &Page, settings: &Settings, why: &str, requests: &mut Vec<Request>) {
        if settings.link {
            return;
        }
        let mut card = Card::begin(ui, page);
        if card.button(ui, "link-on", "Link is off", why, "Turn on", true) {
            self.change(requests, |settings| settings.link = true);
        }
        card.end(ui);
        page.space(ui, 14.0);
    }

    pub fn notifications(&mut self, ui: &mut Ui, page: &Page, view: &View, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Notifications", "Your phone's notifications, on this PC. Reply, act on them or dismiss them from here.");
        self.link_off(ui, page, &settings, "Notifications come from linked phones.", requests);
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

        if view.floats {
            page.space(ui, 22.0);
            page.subheading(ui, "How they look");
            self.cards(ui, page, &settings, on, requests);
        }

        page.space(ui, 22.0);
        page.subheading(ui, "What comes over");
        let mut card = Card::begin(ui, page);
        let pictures = "Who a message is from, and photos sent to you.";
        if let Some(value) = card.switch(ui, "pictures", "Pictures", pictures, settings.notification_pictures && settings.notification_text, on && settings.notification_text) {
            self.change(requests, |settings| settings.notification_pictures = value);
        }
        if let Some(value) = card.switch(ui, "calls", "Calls and alarms", "While they ring, to take or stop them from here.", settings.notification_calls, on) {
            self.change(requests, |settings| settings.notification_calls = value);
        }
        let live = format!("Listed at Lumen's icon in the {}, with their buttons and how far along they are.", system::TRAY);
        if let Some(value) = card.switch(ui, "live", "Music, downloads, timers and calls under way", &live, settings.notification_live, on) {
            self.change(requests, |settings| settings.notification_live = value);
        }
        card.end(ui);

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

    /// Who draws notifications, and where and how long Lumen's own show.
    fn cards(&self, ui: &mut Ui, page: &Page, settings: &Settings, on: bool, requests: &mut Vec<Request>) {
        let mut card = Card::begin(ui, page);
        if let Some(value) = card.switch(ui, "cards", "Lumen's own notifications", system::CARDS, settings.cards, on) {
            self.change(requests, |settings| settings.cards = value);
        }
        let on = on && settings.cards;
        let corners = ["Top left", "Top right", "Bottom left", "Bottom right"];
        let corner = Corner::ALL.iter().position(|corner| *corner == settings.card_corner).unwrap_or_default();
        if let Some(picked) = card.choice(ui, "corner", "Where they show", "", &corners, corner, on) {
            self.change(requests, |settings| settings.card_corner = Corner::ALL[picked]);
        }
        const STAY: [(u16, &str); 4] = [(4, "4 seconds"), (7, "7 seconds"), (15, "15 seconds"), (0, "Until closed")];
        let stay = STAY.iter().position(|(seconds, _)| *seconds == settings.card_seconds).unwrap_or(1);
        let detail = "They wait while the pointer is on them. Calls stay for as long as they ring.";
        if let Some(picked) = card.choice(ui, "stay", "How long they stay", detail, &STAY.map(|(_, label)| label), stay, on) {
            self.change(requests, |settings| settings.card_seconds = STAY[picked].0);
        }
        card.end(ui);
    }

    pub fn clipboard(&mut self, ui: &mut Ui, page: &Page, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Clipboard", "Copy on one, paste on the other.");
        self.link_off(ui, page, &settings, "The clipboard is shared with linked phones.", requests);
        let mut card = Card::begin(ui, page);
        if let Some(on) = card.switch(ui, "clipboard", "Share the clipboard", "Copied text and pictures go between this PC and linked phones.", settings.clipboard, settings.link) {
            self.change(requests, |settings| settings.clipboard = on);
        }
        card.end(ui);
        let on = settings.link && settings.clipboard;
        page.space(ui, 22.0);
        let mut card = Card::begin(ui, page);
        if let Some(value) = card.switch(ui, "send", "Send what you copy on this PC", "Text up to 256 KB, and pictures. Large pictures are shrunk.", settings.clipboard_send, on) {
            self.change(requests, |settings| settings.clipboard_send = value);
        }
        if let Some(value) = card.switch(
            ui,
            "receive",
            "Receive what you copy on a phone",
            system::RECEIVED_TEXT,
            settings.clipboard_receive,
            on,
        ) {
            self.change(requests, |settings| settings.clipboard_receive = value);
        }
        if let Some(value) = card.switch(
            ui,
            "secret",
            "Never send copied passwords",
            "What a password manager asks to keep out of clipboard history stays on this PC.",
            settings.clipboard_skip_secret,
            on,
        ) {
            self.change(requests, |settings| settings.clipboard_skip_secret = value);
        }
        card.end(ui);
        page.note(
            ui,
            "To get what you copy on a phone right away, open Lumen on the phone and set up Clipboard in its settings. Until then, copies arrive when you open Lumen there.",
            FAINT,
        );
    }

    pub fn screen(&mut self, ui: &mut Ui, page: &Page, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Screen and sound", "How a phone's screen opens on this PC.");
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
        if let Some(on) = card.switch(ui, "muted", "Play the phone's sound", "Its music, videos and games, on this PC.", !settings.muted, true) {
            self.change(requests, |settings| settings.muted = !on);
        }
        let mut volume = settings.volume as f32 / 100.0;
        if card.slider(ui, "volume", "Volume", &mut volume, !settings.muted) {
            let volume = (volume * 100.0).round() as u8;
            self.change(requests, |settings| settings.volume = volume);
        }
        card.end(ui);
    }

    /// Lumen itself: how it starts, its version, what it keeps, and starting over.
    pub fn general(&mut self, ui: &mut Ui, page: &Page, view: &View, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Settings", "How Lumen starts, what it keeps, and its version.");
        let mut card = Card::begin(ui, page);
        let starts = system::starts_at_sign_in();
        let waits = format!("It waits in the {}, so your phones stay linked.", system::TRAY);
        if let Some(on) = card.switch(ui, "sign-in", "Start Lumen when you sign in", &waits, starts, true) {
            match system::set_start_at_sign_in(on) {
                Ok(()) => {
                    self.problem = None;
                    self.change(requests, |settings| settings.start_at_sign_in = on);
                }
                Err(error) => self.problem = Some(format!("{} did not take that change: {error}", system::NAME)),
            }
        }
        if let Some(on) = card.switch(
            ui,
            "background",
            "Keep Lumen running when its window is closed",
            &format!("Lumen stays in the {}. Quit it from there.", system::TRAY),
            settings.background,
            true,
        ) {
            self.change(requests, |settings| settings.background = on);
        }
        if view.start.is_some() {
            let detail = "Lumen's panel stands in for Phone Link's beside Start while Lumen runs. Windows has no official way to do this, so a Windows update may stop it.";
            if let Some(on) = card.switch(ui, "start-panel", "Show your phone in the Start menu", detail, settings.start_panel, true) {
                self.change(requests, |settings| settings.start_panel = on);
            }
        }
        card.end(ui);
        if let Some(problem) = &self.problem {
            page.note(ui, problem, DANGER);
        }
        if let Some((note, color)) = view.start.as_ref().and_then(start_note) {
            page.note(ui, &note, color);
        }

        page.space(ui, 22.0);
        page.subheading(ui, "Version");
        let mut card = Card::begin(ui, page);
        if version(ui, page, &mut card, &view.update) {
            requests.push(Request::CheckForUpdates);
        }
        card.text(ui, "Licence", "GPL-3.0. The Geist font is licensed under the SIL Open Font License 1.1.");
        card.end(ui);

        page.space(ui, 22.0);
        page.subheading(ui, "Privacy");
        let folder = store::data_dir().unwrap_or_else(|| "Lumen's folder".into());
        let shown = |name: &str| folder.join(name).display().to_string();
        let mut card = Card::begin(ui, page);
        card.text(ui, "No account, no cloud", "Your phone and this PC talk directly, on your own network. Nothing goes through Lumen's servers; there are none.");
        card.text(
            ui,
            "Encrypted between your devices",
            "Notifications and copied text travel encrypted with a key only your phone and this PC hold (ChaCha20-Poly1305).",
        );
        card.text(ui, "Notifications and copied text", "Never written to disk on this PC. The notification list is forgotten when Lumen quits.");
        card.text(ui, "Saved phones and these settings", &shown("settings.json"));
        card.text(ui, "App icons from notifications", &shown("icons"));
        card.end(ui);

        page.space(ui, 22.0);
        page.subheading(ui, "Start over");
        let mut card = Card::begin(ui, page);
        if self.confirm_forget {
            let detail = "This forgets every saved phone and all of Lumen's settings. Phones ask for their PIN again, and must save this PC again to link.";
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
}

/// What there is to know about the panel in the Start menu, when it does not simply show.
fn start_note(status: &Status) -> Option<(String, Color32)> {
    match status {
        Status::Off | Status::Shown => None,
        Status::Waiting => Some(("Your phone shows up the next time you open Start.".into(), MUTED)),
        Status::NoRoom => {
            let note = "Start has its side panel turned off. In Windows Settings, open Personalization > Start and turn on Show mobile device in Start.";
            Some((note.into(), MUTED))
        }
        Status::Failed(error) => Some((format!("The panel in the Start menu did not work; Lumen tries again soon. ({error})"), DANGER)),
        Status::GaveUp => Some(("The Start menu kept closing with Lumen's panel in it, so Lumen turned the panel off.".into(), DANGER)),
    }
}

/// Lumen's icon and version, how looking for updates goes, and a button to look now; the one that installs an update
/// is in the side bar. Returns true when that button was pressed.
fn version(ui: &mut Ui, page: &Page, card: &mut Card, update: &UpdateState) -> bool {
    const LABEL: &str = "Check for updates";
    const MARK: f32 = 44.0;
    let (state, color) = match update {
        UpdateState::NotYet => ("New versions are found by themselves.".to_string(), FAINT),
        UpdateState::Never => (update::WORDS.never.to_string(), FAINT),
        UpdateState::Checking => ("Checking for updates…".to_string(), MUTED),
        UpdateState::Downloading { version } => (format!("Downloading Lumen {version}…"), MUTED),
        UpdateState::Current { checked } => {
            // Keeps "a minute ago" true while the page stays open.
            ui.ctx().request_repaint_after(Duration::from_secs(30));
            (format!("Up to date. Checked {}.", ago(update::now_ms(), *checked)), FAINT)
        }
        UpdateState::Failed(message) => (message.clone(), DANGER),
        UpdateState::Ready { version } => (format!("Lumen {version} {}", update::WORDS.ready.1), AMBER),
    };
    let look = Look::small(Kind::Ghost);
    let offered = !matches!(update, UpdateState::Never | UpdateState::Ready { .. });
    let button = if offered { vec2(widgets::button_width(ui, LABEL, &look), look.height) } else { vec2(0.0, 0.0) };
    // In a narrow window the button goes below the text.
    let below = offered && page.width < 440.0;
    let beside = if offered && !below { button.x + 16.0 } else { 0.0 };
    let left = 16.0 + MARK + 14.0;
    let width = page.width - left - 16.0 - beside;
    let title = ui.painter().layout(format!("Lumen {}", env!("CARGO_PKG_VERSION")), theme::semibold(15.0), TEXT, width);
    let state = ui.painter().layout(state, theme::regular(12.5), color, width);
    let texts = title.size().y + 3.0 + state.size().y;
    let rect = card.row(ui, (texts + 36.0).max(76.0) + if below { button.y + 4.0 } else { 0.0 });
    let middle = if below { rect.center().y - (button.y + 4.0) / 2.0 } else { rect.center().y };
    shell::brand_mark(ui, Rect::from_min_size(pos2(rect.min.x + 16.0, middle - MARK / 2.0), vec2(MARK, MARK)));
    let text = pos2(rect.min.x + left, middle - texts / 2.0);
    let under = text + vec2(0.0, title.size().y + 3.0);
    ui.painter().galley(text, title, TEXT);
    ui.painter().galley(under, state, color);
    if !offered {
        return false;
    }
    let at = if below { pos2(text.x, rect.max.y - 16.0 - button.y) } else { pos2(rect.max.x - 14.0 - button.x, middle - button.y / 2.0) };
    let busy = matches!(update, UpdateState::Checking | UpdateState::Downloading { .. });
    widgets::button_in(ui, Rect::from_min_size(at, button), LABEL, &look, !busy).clicked()
}
