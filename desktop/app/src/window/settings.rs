//! The pages that hold Lumen's settings. Every switch takes effect at once; there is nothing to save.

use std::sync::Arc;
use std::time::Duration;

use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Color32, Id, Rect, Sense, Ui};

use super::{feed, parts, Request, View, APART, GAP};
use crate::present::screens;
use crate::shared::Shared;
use crate::start::Status;
use crate::store::{self, Corner, SavedCommand, Settings};
use crate::sync::remote::MOST_COMMANDS;
use crate::system;
use crate::ui::ago;
use crate::ui::form::{Card, Page};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{self, *};
use crate::ui::update::{percentage, Flow};
use crate::ui::widgets::{self, Kind, Look};
use crate::update::{self, UpdateState};

pub struct Pages {
    shared: Arc<Shared>,
    confirm_forget: bool,
    /// The notifications page shows its options rather than the notifications.
    options: bool,
    /// A setting the system would not take, such as starting at sign-in.
    problem: Option<String>,
    /// A command that is being added: its name, and what it runs.
    command: Option<(String, String)>,
    /// This PC can show phones its screen, once that was looked up.
    shows: Option<bool>,
}

impl Pages {
    pub fn new(shared: Arc<Shared>) -> Pages {
        Pages { shared, confirm_forget: false, options: false, problem: None, command: None, shows: None }
    }

    /// Another page opens: a question left unanswered here is taken back.
    pub fn leave(&mut self) {
        self.confirm_forget = false;
        self.command = None;
    }

    #[cfg(debug_assertions)]
    pub fn show_options(&mut self) {
        self.options = true;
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
        if card.icon(&icons::LINK, false).button(ui, "link-on", "Link is off", why, "Turn on", true) {
            self.change(requests, |settings| settings.link = true);
        }
        card.end(ui);
        page.space(ui, GAP);
    }

    pub fn notifications(&mut self, ui: &mut Ui, page: &Page, view: &View, requests: &mut Vec<Request>) {
        const TALL: f32 = 38.0;
        let settings = self.shared.store.get();
        page.heading(ui, "Notifications", "Your phones' notifications, on this PC.");
        let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), TALL), Sense::hover());
        let bar = Rect::from_min_size(pos2(page.left, space.min.y), vec2(220.0, TALL));
        if let Some(picked) = widgets::segments(ui, Id::unique("notifications-part"), bar, &["Recent", "Options"], self.options as usize, 13.5, true) {
            self.options = picked == 1;
        }
        // Also those that must not show now are forgotten.
        if !self.options && view.history > 0 {
            let look = Look { height: TALL, ..Look::small(Kind::Ghost) };
            let width = widgets::button_width(ui, "Clear all", &look);
            let button = Rect::from_min_size(pos2(page.left + page.width - width, space.min.y), vec2(width, TALL));
            if widgets::button_in(ui, button, "Clear all", &look, true).clicked() {
                requests.push(Request::ClearNotifications);
            }
        }
        page.space(ui, 16.0);
        self.link_off(ui, page, &settings, "Notifications come from linked phones.", requests);
        if self.options {
            self.notification_options(ui, page, view, &settings, requests);
        } else {
            self.recent(ui, page, view, &settings, requests);
        }
    }

    /// The notifications themselves.
    fn recent(&self, ui: &mut Ui, page: &Page, view: &View, settings: &Settings, requests: &mut Vec<Request>) {
        if settings.link && !settings.notifications {
            let mut card = Card::begin(ui, page);
            if card.icon(&icons::BELL, false).button(ui, "notifications-on", "Notifications are off", "Your phones send none to this PC.", "Turn on", true) {
                self.change(requests, |settings| settings.notifications = true);
            }
            card.end(ui);
            return;
        }
        if view.feed.is_empty() {
            let detail = match (view.history, settings.phones.is_empty()) {
                (1.., _) => "The ones PhoneDeskSync has must not show now: you muted their apps, or this PC is shown on a phone.",
                (_, true) => "Add a phone, and its notifications show up here.",
                _ => "Your phones' notifications show up here.",
            };
            feed::nothing(ui, page, "Nothing new", detail);
        } else {
            let several = settings.phones.len() > 1;
            let name = |phone: &str| {
                let linked = view.links.get(phone).and_then(|link| link.hello.as_ref()).map(|hello| hello.name.clone());
                linked.or_else(|| settings.phones.get(phone).map(|saved| saved.name.clone())).filter(|name| several && !name.is_empty())
            };
            feed::list(ui, page, view.feed.iter(), name, requests);
        }
        page.note(ui, "Kept in memory only, and forgotten when PhoneDeskSync quits.", FAINT);
    }

    fn notification_options(&self, ui: &mut Ui, page: &Page, view: &View, settings: &Settings, requests: &mut Vec<Request>) {
        let mut card = Card::begin(ui, page);
        let detail = "The phone sends them only while this is on, and only for apps it allows in its own PhoneDeskSync settings.";
        if let Some(on) = card.icon(&icons::BELL, settings.notifications).switch(ui, "notifications", "Show phone notifications", detail, settings.notifications, settings.link) {
            self.change(requests, |settings| settings.notifications = on);
        }
        card.end(ui);
        let on = settings.link && settings.notifications;

        if view.floats {
            page.space(ui, APART);
            page.subheading(ui, "How they look");
            self.cards(ui, page, settings, on, requests);
        }

        page.space(ui, APART);
        page.subheading(ui, "What comes with them");
        let mut card = Card::begin(ui, page);
        let pictures = "Who a message is from, and photos sent to you.";
        let shown = settings.notification_pictures && settings.notification_text;
        if let Some(value) = card.icon(&icons::PICTURE, false).switch(ui, "pictures", "Pictures", pictures, shown, on && settings.notification_text) {
            self.change(requests, |settings| settings.notification_pictures = value);
        }
        let live = format!("Listed at PhoneDeskSync's icon in the {}, with their buttons and how far along they are.", system::TRAY);
        if let Some(value) = card.icon(&icons::DOWNLOAD, false).switch(ui, "live", "Downloads, timers and directions", &live, settings.notification_live, on) {
            self.change(requests, |settings| settings.notification_live = value);
        }
        card.end(ui);

        page.space(ui, APART);
        page.subheading(ui, "Calls and texts");
        let mut card = Card::begin(ui, page);
        let detail = "Shows who calls, with buttons to answer, decline and silence, and alarms too. You talk on the phone. Allow calls there, under Texts and calls.";
        if let Some(on) = card.icon(&icons::CALL, false).switch(ui, "calls", "Say when the phone rings", detail, settings.calls, settings.link) {
            self.change(requests, |settings| settings.calls = on);
        }
        let detail = "On the Messages page. They stay on the phone, and are forgotten here when PhoneDeskSync quits.";
        if let Some(on) = card.icon(&icons::CHAT, false).switch(ui, "texts", "Show text messages", detail, settings.texts, settings.link) {
            self.change(requests, |settings| settings.texts = on);
        }
        card.end(ui);

        page.space(ui, APART);
        page.subheading(ui, "Privacy");
        let mut card = Card::begin(ui, page);
        let rows: [(&'static Icon, &str, &str, &str, bool, fn(&mut Settings, bool)); 7] = [
            (&icons::KEYBOARD, "text", "Show what they say", "Off shows only which app a notification is from.", settings.notification_text, |s, v| s.notification_text = v),
            (
                &icons::SHIELD,
                "sensitive",
                "Show sensitive notifications",
                "Private messages and one-time codes, when the phone allows sending them.",
                settings.notification_sensitive,
                |s, v| s.notification_sensitive = v,
            ),
            (&icons::DESKTOP, "locked", "Hide what they say while this PC is locked", "The lock screen shows only the app's name.", settings.hide_when_locked, |s, v| s.hide_when_locked = v),
            (
                &icons::FULLSCREEN,
                "busy",
                "Stay quiet while presenting or in full screen",
                "Nothing pops up during a presentation, a game or a full-screen video.",
                settings.quiet_when_busy,
                |s, v| s.quiet_when_busy = v,
            ),
            (
                &icons::PRESENT,
                "presenting",
                "Stay quiet while this PC is shown on a phone",
                "So nothing private appears on the phone's screen.",
                settings.quiet_when_presenting,
                |s, v| s.quiet_when_presenting = v,
            ),
            (&icons::SPEAKER, "sound", "Play a sound", "Silent phone notifications stay silent.", settings.notification_sound, |s, v| s.notification_sound = v),
            (
                &icons::PHONE,
                "mirror",
                "Dismiss on the phone too",
                "Closing a notification here closes it on the phone.",
                settings.mirror_dismissals,
                |s, v| s.mirror_dismissals = v,
            ),
        ];
        for (icon, id, title, detail, value, set) in rows {
            if let Some(value) = card.icon(icon, false).switch(ui, id, title, detail, value, on) {
                self.change(requests, |settings| set(settings, value));
            }
        }
        card.end(ui);

        page.space(ui, APART);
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
    }

    /// Who draws notifications, and where and how long Lumen's own show.
    fn cards(&self, ui: &mut Ui, page: &Page, settings: &Settings, on: bool, requests: &mut Vec<Request>) {
        let mut card = Card::begin(ui, page);
        if let Some(value) = card.icon(&icons::BELL, settings.cards).switch(ui, "cards", "PhoneDeskSync's own notifications", system::CARDS, settings.cards, on) {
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
        if let Some(on) = card.icon(&icons::CLIPBOARD, settings.clipboard).switch(ui, "clipboard", "Share the clipboard", "Copied text and pictures go between this PC and linked phones.", settings.clipboard, settings.link) {
            self.change(requests, |settings| settings.clipboard = on);
        }
        card.end(ui);
        let on = settings.link && settings.clipboard;
        page.space(ui, APART);
        let mut card = Card::begin(ui, page);
        if let Some(value) = card.icon(&icons::DESKTOP, false).switch(ui, "send", "Send what you copy on this PC", "Text up to 256 KB, and pictures. Large pictures are shrunk.", settings.clipboard_send, on) {
            self.change(requests, |settings| settings.clipboard_send = value);
        }
        if let Some(value) = card.icon(&icons::PHONE, false).switch(
            ui,
            "receive",
            "Receive what you copy on a phone",
            system::RECEIVED_TEXT,
            settings.clipboard_receive,
            on,
        ) {
            self.change(requests, |settings| settings.clipboard_receive = value);
        }
        if let Some(value) = card.icon(&icons::SHIELD, false).switch(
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
            "To get what you copy on a phone right away, open PhoneDeskSync on the phone and set up Clipboard in its settings. Until then, copies arrive when you open PhoneDeskSync there.",
            FAINT,
        );
    }

    pub fn screen(&mut self, ui: &mut Ui, page: &Page, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        page.heading(ui, "Screen and sound", "How a phone's screen opens on this PC.");
        let mut card = Card::begin(ui, page);
        if let Some(on) = card.icon(&icons::POINTER, settings.control).switch(
            ui,
            "control",
            "Control phones from this PC",
            "Clicks, scrolling and keys go to phones that allow it.",
            settings.control,
            true,
        ) {
            self.change(requests, |settings| settings.control = on);
        }
        if let Some(on) = card.icon(&icons::STATS, false).switch(ui, "stats", "Show statistics", "Frame rate, bitrate and delay, over the picture.", settings.stats, true) {
            self.change(requests, |settings| settings.stats = on);
        }
        if let Some(on) = card.icon(&icons::SPEAKER, !settings.muted).switch(ui, "muted", "Play the phone's sound", "Its music, videos and games, on this PC.", !settings.muted, true) {
            self.change(requests, |settings| settings.muted = !on);
        }
        let mut volume = settings.volume as f32 / 100.0;
        if card.slider(ui, "volume", "Volume", &mut volume, !settings.muted) {
            let volume = (volume * 100.0).round() as u8;
            self.change(requests, |settings| settings.volume = volume);
        }
        card.end(ui);

        page.space(ui, APART);
        page.subheading(ui, "Music and videos");
        let mut card = Card::begin(ui, page);
        let detail = "Play, pause and skip what plays on a linked phone from here, and what plays on this PC from the phone.";
        if let Some(on) = card.icon(&icons::MUSIC, false).switch(ui, "media", "Control what plays on the other", detail, settings.media, settings.link) {
            self.change(requests, |settings| settings.media = on);
        }
        let detail = "It goes on after the call. The phone has to say when it rings, under Texts and calls.";
        if let Some(on) = card.icon(&icons::PAUSE, false).switch(ui, "pause-on-call", "Pause what plays here during a call", detail, settings.pause_on_call, settings.link) {
            self.change(requests, |settings| settings.pause_on_call = on);
        }
        card.end(ui);
    }

    /// Phones as this PC's mouse and keyboard, and the commands they may run.
    fn remote(&mut self, ui: &mut Ui, page: &Page, settings: &Settings, requests: &mut Vec<Request>) {
        page.subheading(ui, "Phone remote");
        let mut card = Card::begin(ui, page);
        let detail = "Linked phones can move the pointer, click, type, open this PC's screen and run the commands below. Turn it on only for phones you trust with this PC.";
        if let Some(on) = card.icon(&icons::POINTER, false).switch(ui, "remote", "Let your phones control this PC", detail, settings.remote, settings.link) {
            requests.push(Request::Remote(on));
        }
        let on = settings.link && settings.remote;
        if on {
            self.remote_reach(ui, &mut card, settings, requests);
            let mut gone = None;
            for command in &settings.commands {
                if card.button(ui, &format!("command-{}", command.id), &command.name, &command.run, "Remove", true) {
                    gone = Some(command.id.clone());
                }
            }
            if let Some(gone) = gone {
                self.change(requests, |settings| settings.commands.retain(|command| command.id != gone));
            }
            if self.command.is_some() {
                self.add_command(ui, &mut card, requests);
            } else if settings.commands.len() < MOST_COMMANDS {
                let detail = "The phone shows its name as a button. What it runs stays on this PC.";
                if card.button(ui, "command-add", "Commands", detail, "Add…", true) {
                    self.command = Some(Default::default());
                }
            }
        }
        card.end(ui);
        if let Some(trouble) = self.shared.remote.trouble().filter(|_| on) {
            page.note(ui, &trouble, DANGER);
        }
    }

    /// How far that goes: whether phones see the screen, and whether they can do it from elsewhere.
    fn remote_reach(&mut self, ui: &mut Ui, card: &mut Card, settings: &Settings, requests: &mut Vec<Request>) {
        let supported = *self.shows.get_or_insert_with(screens::supported);
        let detail = match (supported, system::asks_for_control()) {
            (false, _) => system::NO_SCREEN,
            (true, true) => "They open it from PhoneDeskSync on the phone and touch what is on it. Your desktop asks which screens; let it remember, or it asks each time.",
            (true, false) => "They open it from PhoneDeskSync on the phone and touch what is on it. This PC says when a phone looks.",
        };
        if let Some(on) = card.icon(&icons::PRESENT, false).switch(ui, "remote-screen", "Show them this PC's screen", detail, settings.remote_screen && supported, supported) {
            requests.push(Request::RemoteScreen(on));
        }
        let detail = "Through Remote Link, for phones that have it on. The server can't see or change anything, but whoever holds the unlocked phone can use this PC from anywhere.";
        if let Some(on) = card.icon(&icons::GLOBE, false).switch(ui, "remote-away", "Also when they are away from home", detail, settings.remote_away, true) {
            self.change(requests, |settings| settings.remote_away = on);
        }
    }

    fn add_command(&mut self, ui: &mut Ui, card: &mut Card, requests: &mut Vec<Request>) {
        let Some((name, run)) = &mut self.command else { return };
        let row = card.row(ui, 14.0 + 38.0 + 8.0 + 38.0 + 12.0 + 36.0 + 14.0);
        let line = |index: f32| Rect::from_min_size(row.min + vec2(14.0, 14.0 + 46.0 * index), vec2(row.width() - 28.0, 38.0));
        let named = parts::field(ui, line(0.0), Id::unique("command-name"), name, "Name, such as Lock this PC");
        let written = parts::field(ui, line(1.0), Id::unique("command-run"), run, system::COMMAND_HINT);
        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
        if enter && named.lost_focus() {
            written.request_focus();
        }
        let ready = !name.trim().is_empty() && !run.trim().is_empty();
        let (save, cancel) = (Look::small(Kind::Primary), Look::small(Kind::Ghost));
        let y = row.max.y - 14.0 - 36.0;
        let add = Rect::from_min_size(pos2(row.max.x - 14.0 - 72.0, y), vec2(72.0, 36.0));
        let back = Rect::from_min_size(pos2(add.min.x - 8.0 - 80.0, y), vec2(80.0, 36.0));
        if widgets::button_in(ui, back, "Cancel", &cancel, true).clicked() {
            self.command = None;
        } else if widgets::button_in(ui, add, "Add", &save, ready).clicked() || (ready && enter && written.lost_focus()) {
            let mut id = [0; 8];
            let _ = getrandom::fill(&mut id);
            let id = id.map(|byte| format!("{byte:02x}")).concat();
            let command = SavedCommand { id, name: name.trim().to_string(), run: run.trim().to_string() };
            self.command = None;
            self.change(requests, |settings| settings.commands.push(command));
        }
    }

    /// Lumen itself: how it starts, its version, what it keeps, and starting over.
    /// Returns true when the saved phones that share now are to open.
    pub fn general(&mut self, ui: &mut Ui, page: &Page, view: &View, update: (&Flow<UpdateState>, bool), requests: &mut Vec<Request>) -> bool {
        let settings = self.shared.store.get();
        let mut opens = false;
        page.heading(ui, "Settings", "Your phones, how PhoneDeskSync starts, and what it keeps.");
        page.subheading(ui, "Phones");
        let mut card = Card::begin(ui, page);
        let detail = "Keeps notifications, the clipboard and battery in step, even when nothing is shared. Encrypted, and only on your network.";
        if let Some(on) = card.icon(&icons::LINK, settings.link).switch(ui, "link", "Link saved phones", detail, settings.link, true) {
            self.change(requests, |settings| settings.link = on);
        }
        let detail = "A phone's screen opens by itself as soon as it starts sharing.";
        if let Some(on) = card.icon(&icons::PRESENT, false).switch(ui, "open-saved", "Open saved phones when they go live", detail, settings.open_saved, true) {
            self.change(requests, |settings| settings.open_saved = on);
            opens |= on;
        }
        card.end(ui);

        page.space(ui, APART);
        page.subheading(ui, "This PC");
        let mut card = Card::begin(ui, page);
        let starts = system::starts_at_sign_in();
        let waits = format!("It waits in the {}, so your phones stay linked.", system::TRAY);
        if let Some(on) = card.icon(&icons::PLAY, false).switch(ui, "sign-in", "Start PhoneDeskSync when you sign in", &waits, starts, true) {
            match system::set_start_at_sign_in(on) {
                Ok(()) => {
                    self.problem = None;
                    self.change(requests, |settings| settings.start_at_sign_in = on);
                }
                Err(error) => self.problem = Some(format!("{} did not take that change: {error}", system::NAME)),
            }
        }
        if let Some(on) = card.icon(&icons::MOON, false).switch(
            ui,
            "background",
            "Keep PhoneDeskSync running when its window is closed",
            &format!("PhoneDeskSync stays in the {}. Quit it from there.", system::TRAY),
            settings.background,
            true,
        ) {
            self.change(requests, |settings| settings.background = on);
        }
        if view.start.is_some() {
            let detail = "PhoneDeskSync's panel stands in for Phone Link's beside Start while PhoneDeskSync runs. Windows has no official way to do this, so a Windows update may stop it. With Smooth, the panel opens next to its Start.";
            if let Some(on) = card.icon(&icons::APPS, false).switch(ui, "start-panel", "Show your phone in the Start menu", detail, settings.start_panel, true) {
                self.change(requests, |settings| settings.start_panel = on);
            }
        }
        if crate::explorer::available() {
            let detail = "Adds linked phones to File Explorer's sidebar. Files stay on the phone until you open them, and files you copy in are sent to that folder.";
            if let Some(on) = card.icon(&icons::FOLDER, false).switch(ui, "explorer-folder", "Show your phones in File Explorer", detail, settings.explorer_folder, true) {
                self.change(requests, |settings| settings.explorer_folder = on);
            }
        }
        card.end(ui);
        if let Some(problem) = &self.problem {
            page.note(ui, problem, DANGER);
        }
        if let Some((note, color)) = view.start.as_ref().and_then(start_note) {
            page.note(ui, &note, color);
        }

        page.space(ui, APART);
        page.subheading(ui, "Look");
        let mut card = Card::begin(ui, page);
        let detail = "AMOLED turns the grounds black, which looks best and saves power on an OLED screen.";
        if let Some(index) = card.icon(&icons::THEME, settings.amoled).choice(ui, "theme", "Theme", detail, &["Dark", "AMOLED"], settings.amoled as usize, true) {
            self.change(requests, |settings| settings.amoled = index == 1);
        }
        card.end(ui);

        page.space(ui, APART);
        self.remote(ui, page, &settings, requests);

        page.space(ui, APART);
        page.subheading(ui, "Version");
        let mut card = Card::begin(ui, page);
        requests.extend(version(ui, page, &mut card, update));
        card.icon(&icons::INFO, false).text(ui, "Licence", "GPL-3.0. The Geist font is licensed under the SIL Open Font License 1.1.");
        card.end(ui);

        page.space(ui, APART);
        page.subheading(ui, "Privacy");
        let folder = store::data_dir().unwrap_or_else(|| "PhoneDeskSync's folder".into());
        let shown = |name: &str| folder.join(name).display().to_string();
        let mut card = Card::begin(ui, page);
        card.icon(&icons::SHIELD, false).text(ui, "No cloud at home", "On your own network your phone and this PC talk directly. Only Remote Link, which you turn on for each phone, uses a server away from home, and it can't read what passes.");
        card.icon(&icons::LINK, false).text(
            ui,
            "Encrypted between your devices",
            "Everything between linked phones and this PC travels encrypted, with new keys for every connection that only the two know. The PIN itself is never sent.",
        );
        card.icon(&icons::INFO, false).text(
            ui,
            "No analytics",
            "PhoneDeskSync counts nothing and reports nothing about you or this PC. By itself it only asks GitHub for new versions.",
        );
        card.icon(&icons::CLIPBOARD, false).text(
            ui,
            "Notifications, texts and copied text",
            "Never written to disk on this PC. What PhoneDeskSync shows of them is forgotten when it quits, and so are the small pictures of your photos.",
        );
        card.icon(&icons::PHONE, false).text(ui, "Saved phones and these settings", &shown("settings.json"));
        card.icon(&icons::APPS, false).text(ui, "App icons from notifications", &shown("icons"));
        card.end(ui);

        page.space(ui, APART);
        page.subheading(ui, "Start over");
        let mut card = Card::begin(ui, page);
        if self.confirm_forget {
            let detail = "This forgets every saved phone and all of PhoneDeskSync's settings. Phones ask for their PIN again, and must save this PC again to link.";
            match card.confirm(ui, "Forget everything on this PC?", detail, "Forget everything") {
                Some(true) => {
                    self.confirm_forget = false;
                    requests.push(Request::ForgetEverything);
                }
                Some(false) => self.confirm_forget = false,
                None => {}
            }
        } else if card.icon(&icons::CLOSE, false).button(ui, "forget", "Forget everything", "Saved phones, settings, and this PC's identity on your phones.", "Forget…", true) {
            self.confirm_forget = true;
        }
        card.end(ui);
        opens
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
        Status::Failed(error) => Some((format!("The panel in the Start menu did not work; PhoneDeskSync tries again soon. ({error})"), DANGER)),
        Status::GaveUp => Some(("The Start menu kept closing with PhoneDeskSync's panel in it, so PhoneDeskSync turned the panel off.".into(), DANGER)),
    }
}

/// What there is to say about updates, and in which colour. A download's percent comes after that.
fn news(state: &UpdateState) -> (String, Color32) {
    match state {
        UpdateState::NotYet => ("New versions are found by themselves.".to_string(), FAINT),
        UpdateState::Never => (update::WORDS.never.to_string(), FAINT),
        UpdateState::Store => ("Installed from Microsoft Store. Updates come through the Store.".to_string(), MUTED),
        UpdateState::Checking => ("Checking for updates…".to_string(), MUTED),
        UpdateState::Downloading { version, .. } => (format!("Downloading PhoneDeskSync {version}"), MUTED),
        UpdateState::Current { checked } => (format!("Up to date. Checked {}.", ago(update::now_ms(), *checked)), MUTED),
        UpdateState::Failed(message) => (message.clone(), DANGER),
        UpdateState::Ready { version } => (format!("PhoneDeskSync {version} {}", update::WORDS.ready.1), AMBER),
    }
}

/// Lumen's version, with how looking for a newer one goes: around Lumen's icon, in words, and with a button for what
/// can be done about it. `getting` says that the update was asked for already.
fn version(ui: &mut Ui, page: &Page, card: &mut Card, (update, getting): (&Flow<UpdateState>, bool)) -> Option<Request> {
    const MARK: f32 = 44.0;
    if matches!(update.shown(), UpdateState::Current { .. }) {
        // Keeps "a minute ago" true while the page stays open.
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    }
    let (label, kind) = match update.rested() {
        UpdateState::Never | UpdateState::Store => ("", Kind::Ghost),
        UpdateState::Current { .. } => ("Check again", Kind::Ghost),
        UpdateState::Failed(_) => ("Try again", Kind::Ghost),
        UpdateState::Ready { .. } if getting => (update::WORDS.get.1, Kind::Primary),
        UpdateState::Ready { .. } => (update::WORDS.get.0, Kind::Primary),
        _ => ("Check for updates", Kind::Ghost),
    };
    let look = Look::small(kind);
    let offered = !label.is_empty();
    let button = if offered { vec2(widgets::button_width(ui, label, &look), look.height) } else { vec2(0.0, 0.0) };
    // In a narrow window the button goes below the text.
    let below = offered && page.width < 440.0;
    let beside = if offered && !below { button.x + 16.0 } else { 0.0 };
    let left = 16.0 + MARK + 16.0;
    let width = page.width - left - 16.0 - beside;
    let title = ui.painter().layout(format!("PhoneDeskSync {}", env!("CARGO_PKG_VERSION")), theme::semibold(15.0), TEXT, width);
    let painter = ui.painter().clone();
    let lay = |state: &UpdateState| {
        let (words, color) = news(state);
        let format = TextFormat::simple(theme::regular(12.5), color);
        let mut job = LayoutJob::single_section(words, format.clone());
        job.wrap.max_width = width;
        if matches!(state, UpdateState::Downloading { .. }) {
            job.append(" · ", 0.0, format.clone());
            percentage(&painter, &mut job, update.percent(), &format);
        }
        painter.layout_job(job)
    };
    let texts = title.size().y + 3.0 + update.blend(|state| lay(state).size().y);
    let rect = card.row(ui, (texts + 36.0).max(76.0) + if below { button.y + 4.0 } else { 0.0 });
    let middle = if below { rect.center().y - (button.y + 4.0) / 2.0 } else { rect.center().y };
    update.mark(ui, Rect::from_min_size(pos2(rect.min.x + 16.0, middle - MARK / 2.0), vec2(MARK, MARK)), surface());
    let text = pos2(rect.min.x + left, middle - texts / 2.0);
    let under = text + vec2(0.0, title.size().y + 3.0);
    ui.painter().galley(text, title, TEXT);
    update.words(ui, under, |state| Some(lay(state)));
    update.tell(ui, Id::unique("update-news"), Rect::from_min_size(under, vec2(width, texts)), &news(update.shown()).0);
    if !offered {
        return None;
    }
    let at = if below { pos2(text.x, rect.max.y - 16.0 - button.y) } else { pos2(rect.max.x - 14.0 - button.x, middle - button.y / 2.0) };
    let clicked = update.button(ui, Id::unique("update-button"), Rect::from_min_size(at, button), label, &look, !getting);
    clicked.then(|| if kind == Kind::Primary { Request::InstallUpdate } else { Request::CheckForUpdates })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_update_status_uses_store_message() {
        let (text, color) = news(&UpdateState::Store);
        assert_eq!(text, "Installed from Microsoft Store. Updates come through the Store.");
        assert_eq!(color, MUTED);
    }
}
