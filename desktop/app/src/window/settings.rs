//! The pages that hold Lumen's settings. Every switch takes effect at once; there is nothing to save.

use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, Rect, Ui};

use super::{Request, View};
use crate::shared::Shared;
use crate::start::Status;
use crate::store::{self, Settings};
use crate::system;
use crate::ui::form::{Card, Page};
use crate::ui::shell;
use crate::ui::theme::{self, *};
use crate::update::UpdateState;

pub struct Pages {
    shared: Arc<Shared>,
    confirm_forget: bool,
    /// A setting Windows would not take, such as starting at sign-in.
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

    pub fn clipboard(&mut self, ui: &mut Ui, page: &Page, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Clipboard", "Copy on one, paste on the other.");
        self.link_off(ui, page, &settings, "The clipboard is shared with linked phones.", requests);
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
        version(ui, &mut card, &view.update);
        card.text(ui, "Licence", "GPL-3.0. The Geist font is licensed under the SIL Open Font License 1.1.");
        card.end(ui);

        page.space(ui, 22.0);
        page.subheading(ui, "Privacy");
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

/// Lumen's icon and version, and whether an update waits; the button that installs it is in the side bar.
fn version(ui: &mut Ui, card: &mut Card, update: &UpdateState) {
    let rect = card.row(ui, 76.0);
    let mark = Rect::from_min_size(pos2(rect.min.x + 16.0, rect.center().y - 22.0), vec2(44.0, 44.0));
    shell::brand_mark(ui, mark);
    let text = pos2(mark.max.x + 14.0, rect.min.y + 19.0);
    ui.painter().text(text, Align2::LEFT_TOP, format!("Lumen {}", env!("CARGO_PKG_VERSION")), theme::semibold(15.0), TEXT);
    let below = text + vec2(0.0, 21.0);
    let (state, color) = match update {
        UpdateState::Ready { version } => (format!("Lumen {version} is ready to install"), AMBER),
        _ => ("Up to date. New versions are found by themselves.".to_string(), FAINT),
    };
    ui.painter().text(below, Align2::LEFT_TOP, state, theme::regular(12.5), color);
}
