//! Turning on Lumen's accessibility service, step by step, with pictures of what to tap in Android's settings; and
//! keeping it on after updates.

#[cfg(not(feature = "play-distribution"))]
use std::time::Duration;

#[cfg(not(feature = "play-distribution"))]
use egui::FontId;
use egui::{pos2, vec2, Align2, CornerRadius, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui};
use lumen_kit::ui::form::{Card, Page};
use lumen_kit::ui::icons::{self, Icon};
use lumen_kit::ui::widgets::{self, Kind};
use lumen_kit::ui::{brand, theme};

use super::{entry, tall, Access, Action, Control, Nav, Screen, View, GAP};

/// Lets Lumen turn its accessibility service on by itself. A test build is an app of its own.
#[cfg(not(feature = "play-distribution"))]
pub const KEEP_COMMAND: &str = if cfg!(debug_assertions) {
    "adb shell pm grant dev.lumen.screencast.debug android.permission.WRITE_SECURE_SETTINGS"
} else {
    "adb shell pm grant dev.lumen.screencast android.permission.WRITE_SECURE_SETTINGS"
};

#[cfg(feature = "play-distribution")]
pub const KEEP_COMMAND: &str = "";

/// Between groups of cards.
const APART: f32 = 30.0;

/// Turns the service on, by way of the page that shows how where the person has to do it.
pub fn turn_on(nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    if !cfg!(feature = "play-distribution") && view.turns_itself_on {
        *action = Some(Action::TurnOnControl);
    } else {
        nav.open(Screen::Access, now);
    }
}

/// What happened to control, in a title and a sentence, and what the button that helps is called.
pub fn trouble(access: Access) -> Option<(&'static str, &'static str, &'static str)> {
    match access {
        Access::Off => None,
        Access::Lost => Some(("Control was turned off", "Android can do this when PhoneDeskSync updates. Turn it back on to use this phone from your PC.", "Turn on")),
        Access::Stuck => Some(("Control didn't start again", "Android's settings say it is on, but it doesn't run. Turning it off and on helps.", "Fix")),
    }
}

/// The page that leads to the switch.
pub fn page(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    if view.control != Control::Setup {
        done(ui, page, nav, view, now);
        return;
    }
    if !cfg!(feature = "play-distribution") && view.turns_itself_on {
        let mut card = Card::begin(ui, page);
        let detail = "PhoneDeskSync may turn it on by itself, without a trip to Android's settings.";
        if entry(ui, &mut card, "turn-on", (&icons::POINTER, true), "Turn on control", detail, &[(None, "Turn on", Kind::Primary)]).1.is_some() {
            *action = Some(Action::TurnOnControl);
        }
        card.end(ui);
        return;
    }
    // Back from Android's settings with nothing changed: the likely reason comes first.
    let refused = !cfg!(feature = "play-distribution") && view.access_tried && view.restricted_settings && view.access != Access::Stuck;
    if refused {
        restricted(ui, page, "Still off?", action);
        page.space(ui, APART);
        page.subheading(ui, "Then try again");
    }
    steps(ui, page, view, action);
    if !cfg!(feature = "play-distribution") && view.restricted_settings && !refused && view.access != Access::Stuck {
        page.space(ui, APART);
        restricted(ui, page, "If Android says “Restricted setting”", action);
    }
    let note = if cfg!(feature = "play-distribution") {
        "Android warns that PhoneDeskSync could see and control everything on the screen. PhoneDeskSync uses this access to tap and type for your paired PC only while you share the screen and allow control. It does not monitor the background clipboard."
    } else {
        "Android warns that PhoneDeskSync could see and control everything on the screen. PhoneDeskSync uses that to tap and type for your PC while you share the screen, and to notice copies while clipboard sync is on."
    };
    page.note(ui, note, theme::FAINT);
}

/// It is on.
fn done(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64) {
    let mut card = Card::begin(ui, page);
    let detail = if view.control == Control::On { "PCs that watch this phone can control it." } else { "Allow control is off in PhoneDeskSync, so PCs can only watch." };
    if entry(ui, &mut card, "done", (&icons::CHECK, true), "PhoneDeskSync is on", detail, &[(None, "Done", Kind::Primary)]).1.is_some() {
        nav.back(now);
    }
    keeps(ui, &mut card, nav, view, now);
    card.end(ui);
}

/// The row that leads to keeping the service on after updates.
pub fn keeps(ui: &mut Ui, card: &mut Card, nav: &mut Nav, view: &View, now: f64) {
    if cfg!(feature = "play-distribution") { return; }
    let detail = if view.turns_itself_on { "PhoneDeskSync turns this back on by itself." } else { "Some phones turn this off when PhoneDeskSync updates." };
    if card.link(ui, "keep-access", &icons::REFRESH, "Stay on after updates", detail) {
        nav.open(Screen::KeepAccess, now);
    }
}

/// What to tap in Android's settings, and the button that opens them.
fn steps(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let mut card = Card::begin(ui, page);
    let detail = if view.samsung { "It is under Installed apps." } else { "It is under Downloaded apps. You may have to scroll." };
    let on = view.access == Access::Stuck;
    step(ui, &mut card, '1', "Tap PhoneDeskSync", detail, 96.0, |ui, rect| list(ui, rect, view.samsung, on));
    if on {
        let detail = "Tap the switch twice. Tap Allow if Android asks.";
        step(ui, &mut card, '2', "Turn it off, then on again", detail, 52.0, |ui, rect| switch(ui, rect, view.samsung, on));
    } else {
        step(ui, &mut card, '2', "Turn it on", "Tap the switch at the top.", 52.0, |ui, rect| switch(ui, rect, view.samsung, on));
        let detail = if cfg!(feature = "play-distribution") { "Return to PhoneDeskSync after enabling control." } else { "PhoneDeskSync then comes back by itself." };
        step(ui, &mut card, '3', "Tap Allow", detail, 104.0, question);
    }
    card.end(ui);
    if wide_button(ui, page, &icons::SETTINGS, "Open Android's settings", Kind::Primary) {
        *action = Some(Action::TurnOnControl);
    }
}

/// A button below a card, as wide as it.
fn wide_button(ui: &mut Ui, page: &Page, icon: &Icon, label: &str, kind: Kind) -> bool {
    page.space(ui, GAP);
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
    let button = Rect::from_min_size(pos2(page.left, space.min.y), vec2(page.width, space.height()));
    widgets::button_with(ui, button, Some(icon), label, &tall(kind, 56.0), true).clicked()
}

/// Android 13 and later refuse the switch to apps installed from a file. The menu that allows it is there only once
/// Android has refused.
fn restricted(ui: &mut Ui, page: &Page, title: &str, action: &mut Option<Action>) {
    page.subheading(ui, title);
    let mut card = Card::begin(ui, page);
    let detail = "Android asks this once of apps that aren't from a store. On PhoneDeskSync's App info page, tap the three dots at the top, then Allow restricted settings.";
    card.icon(&icons::SHIELD, true);
    pictured(ui, &mut card, "Allow restricted settings", detail, 92.0, menu);
    card.end(ui);
    if wide_button(ui, page, &icons::INFO, "Open App info", Kind::Ghost) {
        *action = Some(Action::AppInfo);
    }
    let note = "No three dots? They are there only after Android has refused to turn PhoneDeskSync on. Or open PhoneDeskSync from Apps in Android's settings. On some phones the choice is further down that page instead.";
    page.note(ui, note, theme::FAINT);
}

#[cfg(feature = "play-distribution")]
pub fn keep(ui: &mut Ui, page: &Page, _view: &View, action: &mut Option<Action>) {
    page.note(ui, "If an update turns remote control off, you can give permission again in Android's Accessibility settings.", theme::FAINT);
    if wide_button(ui, page, &icons::SETTINGS, "Open Android's settings", Kind::Primary) {
        *action = Some(Action::TurnOnControl);
    }
}

/// The page that says how Lumen can turn the service on by itself.
#[cfg(not(feature = "play-distribution"))]
pub fn keep(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let mut card = Card::begin(ui, page);
    if !cfg!(feature = "play-distribution") && view.turns_itself_on {
        let detail = "If an update turns control off, PhoneDeskSync turns it back on by itself.";
        entry(ui, &mut card, "kept", (&icons::CHECK, true), "All set", detail, &[]);
        card.end(ui);
        page.note(ui, "You can turn USB debugging off again. PhoneDeskSync keeps the permission until you remove PhoneDeskSync.", theme::FAINT);
        return;
    }
    // The command may run any moment, on the PC.
    ui.ctx().request_repaint_after(Duration::from_secs(2));
    let detail = "In Android's settings, open About phone and tap Build number seven times. On a Samsung it is under Software information. USB debugging is then in Developer options.";
    step(ui, &mut card, '1', "Turn on USB debugging", detail, 0.0, |_, _| {});
    step(ui, &mut card, '2', "Connect a PC with a cable", "Tap Allow when this phone asks about USB debugging.", 0.0, |_, _| {});
    let detail = "In a terminal, with adb from Google's Android platform tools:";
    let text = ui.painter().layout(KEEP_COMMAND.to_string(), FontId::monospace(13.0), theme::TEXT, page.width - 2.0 * page.sizes.side - 24.0);
    let height = text.size().y + 24.0;
    step(ui, &mut card, '3', "Run this command on the PC", detail, height, |ui, rect| {
        ui.painter().rect_filled(rect, CornerRadius::same(12), theme::well());
        ui.painter().galley(rect.min + vec2(12.0, 12.0), text, theme::TEXT);
    });
    let buttons = [(Some(&icons::COPY), "Copy", Kind::Ghost), (Some(&icons::SHARE), "Send", Kind::Primary)];
    match entry(ui, &mut card, "command", (&icons::DESKTOP, false), "Get it onto the PC", "Send puts it on a linked PC's clipboard.", &buttons).1 {
        Some(0) => *action = Some(Action::CopyKeepCommand),
        Some(_) => *action = Some(Action::SendKeepCommand),
        None => {}
    }
    card.end(ui);
    let note = "It lets PhoneDeskSync change Android's protected settings. PhoneDeskSync uses it only for its own switch: when an update turned it off, and when you tap Turn on. To take it back, run the command with revoke in place of grant.";
    page.note(ui, note, theme::FAINT);
}

/// A numbered step, with a picture as [`pictured`] has it.
fn step(ui: &mut Ui, card: &mut Card, number: char, title: &str, detail: &str, height: f32, picture: impl FnOnce(&mut Ui, Rect)) {
    card.picture(None, number);
    pictured(ui, card, title, detail, height, picture);
}

/// A row with a picture `height` points tall below its text, unless that is 0.
fn pictured(ui: &mut Ui, card: &mut Card, title: &str, detail: &str, height: f32, picture: impl FnOnce(&mut Ui, Rect)) {
    let (title, detail, tall) = card.texts(ui, title, detail, 0.0, true);
    let text = (tall + 28.0).max(70.0);
    let row = card.row(ui, if height > 0.0 { text + height + 14.0 } else { text });
    card.paint_texts(ui, Rect::from_min_size(row.min, vec2(row.width(), text)), title, detail, tall);
    if height > 0.0 {
        picture(ui, Rect::from_min_size(pos2(row.min.x + 18.0, row.min.y + text - 2.0), vec2(row.width() - 36.0, height)));
    }
}

/// The ground of a picture of Android's settings.
fn screen(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::same(14), theme::well());
}

/// Marks what to tap.
fn mark(painter: &Painter, rect: Rect) {
    painter.rect(rect, CornerRadius::same(12), theme::AMBER.gamma_multiply(0.12), Stroke::new(2.0, theme::AMBER), StrokeKind::Inside);
}

fn label(painter: &Painter, at: Pos2, align: Align2, text: &str, strong: bool) {
    let (font, color) = if strong { (theme::medium(14.0), theme::TEXT) } else { (theme::regular(13.0), theme::MUTED) };
    painter.text(at, align, text, font, color);
}

fn icon(painter: &Painter, center: Pos2, icon: &Icon) {
    icons::paint(painter, Rect::from_center_size(center, vec2(16.0, 16.0)), icon, theme::MUTED, 1.6);
}

/// The part of the Accessibility settings with Lumen in it.
fn list(ui: &mut Ui, rect: Rect, samsung: bool, on: bool) {
    let painter = ui.painter();
    screen(painter, rect);
    let above = pos2(rect.min.x + 16.0, rect.min.y + 21.0);
    label(painter, above, Align2::LEFT_CENTER, if samsung { "Installed apps" } else { "Downloaded apps" }, samsung);
    if samsung {
        icon(painter, pos2(rect.max.x - 20.0, above.y), &icons::CHEVRON);
    }
    let row = Rect::from_min_max(pos2(rect.min.x + 6.0, rect.max.y - 58.0), rect.max - vec2(6.0, 6.0));
    mark(painter, row);
    let logo = Rect::from_center_size(pos2(row.min.x + 26.0, row.center().y), vec2(28.0, 28.0));
    brand::brand_mark(ui, logo);
    let left = logo.max.x + 12.0;
    let name = theme::headline(ui.painter(), "PhoneDeskSync", 14.0, theme::TEXT, row.max.x - left - 8.0);
    ui.painter().galley(pos2(left, row.center().y - 9.0 - name.size().y / 2.0), name, theme::TEXT);
    label(ui.painter(), pos2(left, row.center().y + 9.0), Align2::LEFT_CENTER, if on { "On" } else { "Off" }, false);
}

/// The switch on Lumen's page there.
fn switch(ui: &mut Ui, rect: Rect, samsung: bool, on: bool) {
    let painter = ui.painter();
    screen(painter, rect);
    mark(painter, rect);
    let text = match (samsung, on) {
        (false, _) => "Use PhoneDeskSync",
        (true, false) => "Off",
        (true, true) => "On",
    };
    let track = Rect::from_center_size(pos2(rect.max.x - 38.0, rect.center().y), vec2(44.0, 26.0));
    let left = rect.min.x + 12.0;
    let words = painter.layout(text.to_owned(), theme::medium(14.0), theme::TEXT, track.min.x - left - 5.0);
    painter.galley(pos2(left, rect.center().y - words.size().y / 2.0), words, theme::TEXT);
    widgets::switch(painter, track, if on { 1.0 } else { 0.0 }, 1.0);
}

/// What Android asks before it turns the service on.
fn question(ui: &mut Ui, rect: Rect) {
    let painter = ui.painter();
    screen(painter, rect);
    let title = theme::headlines(painter, "Allow PhoneDeskSync to have full control?", 13.0, theme::MUTED, rect.width() - 12.0, egui::Align::Center);
    painter.galley(pos2(rect.center().x, rect.min.y + 29.0 - title.size().y / 2.0), title, theme::MUTED);
    let half = (rect.width() - 18.0) / 2.0;
    let answer = |index: f32| Rect::from_min_size(pos2(rect.min.x + 6.0 + (half + 6.0) * index, rect.max.y - 46.0), vec2(half, 40.0));
    label(painter, answer(0.0).center(), Align2::CENTER_CENTER, "Deny", false);
    mark(painter, answer(1.0));
    label(painter, answer(1.0).center(), Align2::CENTER_CENTER, "Allow", true);
}

/// The menu at the top of Android's page about Lumen.
fn menu(ui: &mut Ui, rect: Rect) {
    let painter = ui.painter();
    screen(painter, rect);
    label(painter, pos2(rect.min.x + 16.0, rect.min.y + 22.0), Align2::LEFT_CENTER, "App info", true);
    let dots = Rect::from_center_size(pos2(rect.max.x - 24.0, rect.min.y + 22.0), vec2(32.0, 32.0));
    mark(painter, dots);
    for step in [-5.0, 0.0, 5.0] {
        painter.circle_filled(dots.center() + vec2(0.0, step), 1.7, theme::TEXT);
    }
    let choice = Rect::from_min_max(pos2((rect.max.x - 220.0).max(rect.min.x + 6.0), rect.max.y - 46.0), rect.max - vec2(6.0, 6.0));
    painter.rect_filled(choice, CornerRadius::same(12), theme::raised());
    mark(painter, choice);
    label(painter, choice.center(), Align2::CENTER_CENTER, "Allow restricted settings", true);
}
