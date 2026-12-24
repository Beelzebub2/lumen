//! The home screen: a picture of the phone and the PC it is linked to, the PCs that are saved, what a new PC needs
//! to connect, and one large button that shares the screen.

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Id, Mesh, Rect, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo};
use lumen_kit::ui::device::{Device, Seen};
use lumen_kit::ui::form::{Card, Page};
use lumen_kit::ui::icons;
use lumen_kit::ui::widgets::{self, mix, IconLook, Kind, Look};
use lumen_kit::ui::{brand, theme};

use lumen_link::message::{MediaAction, Player};

use super::{ago, change, column, entry, light, spaced_pin, update_card, Action, Nav, Screen, Speaker, Speaking, View, GAP, ROUND};
use crate::meter::HISTORY;

/// The button that starts and stops sharing.
const BUTTON: f32 = 60.0;

/// The widest the picture gets next to the cards.
const PICTURE: f32 = 460.0;

pub fn draw(ui: &mut Ui, area: Rect, shift: f32, nav: &mut Nav, view: &View, now: f64) -> Option<Action> {
    let mut action = None;
    let page = column(area.min.x + shift, area.width());
    let bar = Rect::from_min_size(area.min, vec2(area.width(), 68.0));
    // Held sideways there is room for the picture and the button next to the cards, not above them.
    let sideways = area.width() > area.height() && area.width() >= 600.0;
    let (left, right) = if sideways {
        // As wide as the picture and a full column of cards, in the middle of a tablet.
        let width = (area.width() - 48.0).min(PICTURE + 24.0 + super::COLUMN);
        let left = area.center().x + shift - width / 2.0;
        (left, left + width)
    } else {
        (page.left, page.left + page.width)
    };

    let mark = Rect::from_min_size(pos2(left, bar.center().y - 16.0), vec2(32.0, 32.0));
    brand::brand_mark(ui, mark);
    ui.painter().text(mark.right_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, "Lumen", theme::semibold(20.0), theme::TEXT);
    let gear = Rect::from_center_size(pos2(right - 24.0, bar.center().y), vec2(48.0, 48.0));
    if widgets::icon_button(ui, Id::unique("home-settings"), gear, &icons::SETTINGS, ROUND, "Settings").clicked() {
        nav.open(Screen::Settings, now);
    }

    let bottom = area.max.y - 20.0;
    if sideways {
        let half = Rect::from_min_max(pos2(left, bar.max.y), pos2(left + (area.width() * 0.42).min(PICTURE), bottom));
        let button = Rect::from_min_max(pos2(half.min.x, bottom - BUTTON), half.max);
        hero(ui, Rect::from_min_max(half.min, pos2(half.max.x, button.min.y - 16.0)), view);
        share_button(ui, button, view, &mut action);
        let body = Rect::from_min_max(pos2(half.max.x + 24.0, bar.max.y), pos2(right, area.max.y));
        let cards = Page { left: body.min.x, width: body.width().min(super::COLUMN), sizes: page.sizes };
        scroll(ui, body, |ui| body_cards(ui, &cards, nav, view, now, &mut action));
    } else {
        let button = Rect::from_min_size(pos2(page.left, bottom - BUTTON), vec2(page.width, BUTTON));
        // What there is to read and answer scrolls between the header and the button, which stay in reach.
        let body = Rect::from_min_max(pos2(area.min.x, bar.max.y), pos2(area.max.x, button.min.y));
        scroll(ui, body, |ui| {
            let height = (area.height() * 0.33).clamp(190.0, 320.0);
            let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            hero(ui, Rect::from_min_size(pos2(page.left, space.min.y), vec2(page.width, height)), view);
            ui.add_space(22.0);
            body_cards(ui, &page, nav, view, now, &mut action);
        });
        share_button(ui, button, view, &mut action);
    }
    action
}

/// Scrolls `content` in `body`, and lets it fade out where it goes on.
fn scroll(ui: &mut Ui, body: Rect, content: impl FnOnce(&mut Ui)) {
    let mut offset = 0.0;
    ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
        let scrolled = egui::ScrollArea::vertical().id_salt("home").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            content(ui);
            ui.add_space(20.0);
        });
        offset = scrolled.state.clamped_offset().y;
    });
    let (above, below) = (body.split_top_bottom_at_y(body.min.y + 20.0).0, body.split_top_bottom_at_y(body.max.y - 24.0).1);
    let hidden = theme::BG.gamma_multiply((offset / 20.0).clamp(0.0, 1.0));
    widgets::gradient_v(ui.painter(), above, &[(0.0, hidden), (1.0, Color32::TRANSPARENT)]);
    widgets::gradient_v(ui.painter(), below, &[(0.0, Color32::TRANSPARENT), (1.0, theme::BG)]);
}

fn share_button(ui: &mut Ui, rect: Rect, view: &View, action: &mut Option<Action>) {
    let (icon, label, kind) = if view.sharing { (&icons::STOP, "Stop sharing", Kind::Danger) } else { (&icons::PRESENT, "Go live", Kind::Primary) };
    let look = Look { height: BUTTON, radius: 22, font: theme::semibold(17.0), ..Look::large(kind) };
    if widgets::button_with(ui, rect, Some(icon), label, &look, true).clicked() {
        *action = Some(if view.sharing { Action::Stop } else { Action::Share });
    }
}

/// The picture, with what is going on in words under it.
fn hero(ui: &mut Ui, rect: Rect, view: &View) {
    let (title, detail) = headline(view);
    let painter = ui.painter();
    let title = painter.layout_no_wrap(title.to_string(), theme::semibold(30.0), theme::TEXT);
    let mut job = egui::text::LayoutJob::simple(detail, theme::regular(15.5), theme::MUTED, rect.width());
    job.halign = egui::Align::Center;
    let detail = painter.layout_job(job);
    let text = title.size().y + 6.0 + detail.size().y;
    let stage = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - text - 18.0));
    picture(ui, stage, view);

    let live = ui.ctx().animate_bool_with_time(Id::unique("home-live-dot"), view.sharing, theme::motion(0.3));
    let painter = ui.painter();
    let top = rect.max.y - text;
    let middle = rect.center().x + 10.0 * live;
    let left = middle - title.size().x / 2.0;
    painter.circle_filled(pos2(left - 16.0, top + title.size().y / 2.0 + 1.0), 5.0 * live, theme::LIVE);
    let height = title.size().y;
    painter.galley(pos2(left, top), title, theme::TEXT);
    painter.galley(pos2(rect.center().x, top + height + 6.0), detail, theme::MUTED);
}

/// What is going on, in a few words and a sentence.
fn headline(view: &View) -> (&'static str, String) {
    if view.sharing {
        let detail = match view.viewers.as_slice() {
            _ if view.url.is_none() => "Connect to Wi-Fi so your PC can reach this phone.".to_string(),
            [] if view.settings.pcs.is_empty() => "Now open Lumen on your PC.".to_string(),
            [] => "Waiting for a PC to watch.".to_string(),
            [name] => format!("{name} is watching."),
            viewers => format!("{} PCs are watching.", viewers.len()),
        };
        return ("You're live", detail);
    }
    if view.url.is_none() {
        return ("No Wi-Fi", "Join the network your PC is on to share.".to_string());
    }
    let detail = match view.linked.as_slice() {
        [] => "Show this phone on your PC.".to_string(),
        [pc] => format!("Linked with {}.", pc.name),
        pcs => format!("Linked with {} PCs.", pcs.len()),
    };
    ("Ready to share", detail)
}

/// This phone as it looks, in soft light. A PC stands next to it while one is linked, and shows the phone's screen
/// while it watches.
fn picture(ui: &Ui, stage: Rect, view: &View) {
    let ctx = ui.ctx();
    let slide = |id: &str, on: bool, seconds: f32| theme::ease(ctx.animate_bool_with_time(Id::unique(("picture", id)), on, theme::motion(seconds)));
    let live = slide("live", view.sharing, 0.7);
    let watching = view.sharing && !view.viewers.is_empty();
    let paired = slide("paired", watching || !view.linked.is_empty(), 0.5);
    let watched = slide("watched", watching, 0.5);

    let seen = view.look.as_ref().map(|look| Seen { width: look.width, height: look.height, corner: look.corner, cutouts: &look.cutouts, colors: &look.colors });
    let device = Device::new(seen, "", "");
    let tall = (stage.height() - 18.0).min(stage.width() * 0.65).clamp(60.0, 280.0);
    let unit = tall / 200.0;
    let wide = (tall / device.aspect()).min(160.0 * unit);
    let center = stage.center() + vec2(-84.0 * unit * paired, 4.0);

    // The light the phone gives off, in rings that open while it is live. The rings fade
    // out before they reach the words.
    let light = light(ui, stage.min.y);
    widgets::glow(&light, center, tall * (0.95 + 0.25 * live), theme::AMBER.gamma_multiply(0.10 + 0.12 * live));
    for ring in 0..4 {
        let radius = tall * (0.46 + 0.17 * ring as f32 * (0.8 + 0.2 * live));
        let color = mix(theme::HAIRLINE, theme::AMBER, 0.25 + 0.75 * live).gamma_multiply((0.55 - 0.12 * ring as f32) * (0.5 + 0.35 * live));
        let reach = tall * 0.56;
        widgets::ring(&light, center, radius, |at| color.gamma_multiply((1.0 - ((at.y - center.y) / reach).powi(2)).clamp(0.0, 1.0)));
    }
    let painter = ui.painter();
    let slot = Rect::from_center_size(center, vec2(wide, tall));
    device.shine(&light, slot, 0.25 + 0.75 * live);
    device.draw(painter, slot, 0.6 + 0.4 * live);

    if paired > 0.0 {
        let mut painter = painter.clone();
        painter.multiply_opacity(paired);
        let foot = center.y + tall / 2.0;
        let screen = Rect::from_min_size(pos2(stage.center().x - 22.0 * unit, foot - 128.0 * unit), vec2(164.0, 104.0) * unit);
        monitor(&painter, screen, unit, watched);
        if watched > 0.0 {
            painter.multiply_opacity(watched);
            device.draw(&painter, screen.shrink(10.0 * unit), 1.0);
        }
    }
}

/// A PC's screen on its stand; `lit` while it shows something.
fn monitor(painter: &egui::Painter, screen: Rect, unit: f32, lit: f32) {
    let metal = mix(Color32::from_rgb(0x4b, 0x47, 0x3f), Color32::from_rgb(0x7d, 0x74, 0x66), 0.4 + 0.6 * lit);
    let neck = Rect::from_min_max(pos2(screen.center().x - 11.0 * unit, screen.max.y), pos2(screen.center().x + 11.0 * unit, screen.max.y + 21.0 * unit));
    let base = Rect::from_center_size(pos2(screen.center().x, neck.max.y), vec2(66.0, 5.0) * unit);
    painter.rect_filled(neck, CornerRadius::ZERO, mix(metal, theme::BG, 0.55));
    painter.rect_filled(base, CornerRadius::same((2.5 * unit) as u8), metal);
    let round = 9.0 * unit;
    let top = mix(Color32::from_rgb(0x26, 0x23, 0x1e), mix(theme::WELL, theme::AMBER, 0.20), lit);
    widgets::gradient_rounded(painter, screen, round, |_, down| mix(top, theme::WELL, down));
    painter.rect_stroke(screen, CornerRadius::same(round as u8), Stroke::new(1.5, metal), StrokeKind::Middle);
}

/// Everything under the picture: what needs an answer first, then the PCs, then how a new one connects.
fn body_cards(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    if let Some(problem) = &view.problem {
        let mut card = Card::begin(ui, page);
        entry(ui, &mut card, "problem", (&icons::INFO, true), "Something went wrong", problem, &[]);
        card.end(ui);
        ui.add_space(GAP);
    }
    if let Some(update) = &view.update {
        update_card(ui, page, update, action);
    }
    if view.sharing && view.meter.now().is_some() {
        meter(ui, page, view);
    }
    if !settings.link && !settings.pcs.is_empty() {
        let mut card = Card::begin(ui, page);
        let detail = "Turn it on to get this phone's notifications, clipboard and sound on your PCs.";
        if entry(ui, &mut card, "link", (&icons::PHONE, false), "Link is off", detail, &[(None, "Turn on", Kind::Ghost)]).1.is_some() {
            change(action, |settings| settings.link = true);
        }
        card.end(ui);
        ui.add_space(GAP);
    }
    if settings.link && settings.clipboard && view.notification_access && !view.screenshot_access
        && !settings.hide_screenshot_tip && !settings.pcs.is_empty()
    {
        let mut card = Card::begin(ui, page);
        let detail = "Allow the Screenshots folder once. Then take a screenshot and paste it on your PC.";
        let buttons = [(None, "Not now", Kind::Ghost), (None, "Set up", Kind::Primary)];
        match entry(ui, &mut card, "screenshot-tip", (&icons::CLIPBOARD, true), "Copy screenshots to PC", detail, &buttons).1 {
            Some(0) => change(action, |settings| settings.hide_screenshot_tip = true),
            Some(_) => *action = Some(Action::ChooseScreenshots),
            None => {}
        }
        card.end(ui);
        ui.add_space(GAP);
    }
    pcs(ui, page, nav, view, now, action);
    let tip = settings.link && settings.notifications && !view.notification_access && !settings.hide_notification_tip && !settings.pcs.is_empty();
    if tip {
        let mut card = Card::begin(ui, page);
        let detail = "Let Lumen read them, and you can answer from your linked PCs.";
        let buttons = [(None, "Not now", Kind::Ghost), (None, "Allow", Kind::Primary)];
        match entry(ui, &mut card, "tip", (&icons::BELL, false), "Get notifications on your PC", detail, &buttons).1 {
            Some(0) => change(action, |settings| settings.hide_notification_tip = true),
            Some(_) => *action = Some(Action::NotificationAccess),
            None => {}
        }
        card.end(ui);
        ui.add_space(GAP);
    }
    if let Some(url) = &view.url {
        connect(ui, page, view, url, action);
    }
}

/// A PC on the home screen.
struct Pc<'a> {
    id: &'a str,
    name: &'a str,
    status: String,
    /// Something is going on with it.
    active: bool,
    presenting: bool,
    speaking: Option<Speaking>,
    /// It can play its sound here.
    plays: bool,
    /// It lets this phone be its mouse and keyboard.
    remote: bool,
    player: Option<&'a Player>,
}

/// The notification's sentence as a status, without its full stop.
fn speaker_status(speaking: Speaking, name: &str) -> String {
    speaking.describe(name).trim_end_matches('.').to_string()
}

/// How many PCs that are away the home screen names.
const AWAY: usize = 2;

/// The saved PCs, the ones with something going on first, and how many more there are.
fn pcs_shown(view: &View) -> (Vec<Pc<'_>>, usize) {
    let presents = |name: &str| view.presenting.as_deref() == Some(name);
    let mut pcs: Vec<Pc> = Vec::new();
    for saved in &view.settings.pcs {
        let linked = view.linked.iter().find(|linked| linked.id == saved.id);
        let watching = view.viewers.contains(&saved.name);
        let speaking = view.speaker.as_ref().filter(|speaker| speaker.id == saved.id).map(|speaker| speaker.speaking);
        let presenting = presents(&saved.name);
        let status = match (presenting, speaking, watching, linked.is_some()) {
            (true, ..) => "Wants to show its screen here".to_string(),
            (_, Some(speaking), ..) => speaker_status(speaking, &saved.name),
            (_, _, true, true) => "Linked, and watching this phone".to_string(),
            (_, _, true, false) => "Watching this phone".to_string(),
            (_, _, _, true) => "Linked".to_string(),
            _ => format!("Seen {}", ago(view.now_ms, saved.last_seen_at.max(saved.added_at))),
        };
        let active = presenting || speaking.is_some() || watching || linked.is_some();
        let plays = view.settings.speaker && linked.is_some_and(|linked| linked.plays);
        let remote = linked.is_some_and(|linked| linked.remote);
        let player = linked.and_then(|linked| linked.player.as_ref());
        pcs.push(Pc { id: &saved.id, name: &saved.name, status, active, presenting, speaking, plays, remote, player });
    }
    // A PC that was not saved can show its screen too.
    if let Some(name) = view.presenting.as_deref().filter(|name| !pcs.iter().any(|pc| pc.name == *name)) {
        let status = "Wants to show its screen here".to_string();
        pcs.push(Pc { id: "presenting", name, status, active: true, presenting: true, speaking: None, plays: false, remote: false, player: None });
    }
    // One that was forgotten may still be playing.
    if let Some(Speaker { id, name, speaking }) = view.speaker.as_ref().filter(|speaker| !pcs.iter().any(|pc| pc.id == speaker.id)) {
        pcs.push(Pc { id, name, status: speaker_status(*speaking, name), active: true, presenting: false, speaking: Some(*speaking), plays: false, remote: false, player: None });
    }
    pcs.sort_by_key(|pc| (!pc.presenting, pc.speaking.is_none(), !pc.active));
    let active = pcs.iter().filter(|pc| pc.active).count();
    let more = pcs.len().saturating_sub(active + AWAY);
    pcs.truncate(active + AWAY);
    (pcs, more)
}

fn pcs(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let (pcs, more) = pcs_shown(view);
    if pcs.is_empty() {
        return;
    }
    page.subheading(ui, "Your PCs");
    let mut card = Card::begin(ui, page);
    for pc in &pcs {
        let mut buttons = Vec::new();
        let mut picked = Vec::new();
        if pc.presenting {
            buttons.push((Some(&icons::DESKTOP), "See its screen", Kind::Primary));
            picked.push(Action::Present);
        }
        match pc.speaking {
            Some(Speaking::NeedsTap) => {
                buttons.push((Some(&icons::SPEAKER), "Play its sound", Kind::Primary));
                picked.push(Action::PlayNow);
            }
            Some(_) => {
                buttons.push((Some(&icons::MUTED), "Stop its sound", Kind::Ghost));
                picked.push(Action::StopPlaying);
            }
            None if pc.plays && view.speaker.is_none() => {
                buttons.push((Some(&icons::SPEAKER), "Play its sound", Kind::Ghost));
                picked.push(Action::Play(pc.id.to_string()));
            }
            None => {}
        }
        if pc.remote {
            buttons.push((Some(&icons::POINTER), "Remote", Kind::Ghost));
            picked.push(Action::Remote(pc.id.to_string()));
        }
        if let (_, Some(index)) = entry(ui, &mut card, pc.id, (&icons::DESKTOP, pc.active), pc.name, &pc.status, &buttons) {
            *action = Some(picked.swap_remove(index));
        }
        if let Some(player) = pc.player {
            playing(ui, &mut card, pc.id, player, action);
        }
    }
    if more > 0 && card.link(ui, "more-pcs", &icons::DESKTOP, "All saved PCs", &format!("{more} more")) {
        nav.open(Screen::Pcs, now);
    }
    card.end(ui);
    ui.add_space(GAP + 6.0);
}

/// What plays on a PC, with buttons to pause and skip it.
fn playing(ui: &mut Ui, card: &mut Card, pc: &str, player: &Player, action: &mut Option<Action>) {
    let title = if player.title.is_empty() { &player.app } else { &player.title };
    let detail = match (player.artist.is_empty(), player.playing) {
        (false, _) => player.artist.clone(),
        (true, true) => format!("Playing in {}", player.app),
        (true, false) => format!("Paused in {}", player.app),
    };
    let play = if player.playing { (&icons::PAUSE, "Pause", MediaAction::Pause) } else { (&icons::PLAY, "Play", MediaAction::Play) };
    let mut all = Vec::new();
    if player.previous {
        all.push((&icons::PREVIOUS, "Previous", MediaAction::Previous));
    }
    all.push(play);
    if player.next {
        all.push((&icons::NEXT, "Next", MediaAction::Next));
    }
    const ROUND: f32 = 44.0;
    card.icon(&icons::MUSIC, player.playing);
    let room = (ROUND + 4.0) * all.len() as f32;
    let (title, detail, height) = card.texts(ui, title, &detail, room, true);
    let row = card.row(ui, (height + 32.0).max(76.0));
    card.paint_texts(ui, row, title, detail, height);
    let look = IconLook { icon: 21.0, radius: 22, ..IconLook::toolbar(ROUND) };
    for (index, (icon, tip, what)) in all.iter().enumerate() {
        let middle = pos2(row.max.x - 12.0 - room + (ROUND + 4.0) * (index as f32 + 0.5), row.center().y);
        let button = Rect::from_center_size(middle, vec2(ROUND, ROUND));
        if widgets::icon_button(ui, Id::unique(("player", pc, *tip == "Next", *tip == "Previous")), button, icon, look, tip).clicked() {
            *action = Some(Action::Media { pc: pc.into(), player: player.id.clone(), action: *what });
        }
    }
}

/// What a PC that isn't saved needs: the phone's address, and the PIN.
fn connect(ui: &mut Ui, page: &Page, view: &View, url: &str, action: &mut Option<Action>) {
    let first = view.settings.pcs.is_empty();
    let mut card = Card::begin(ui, page);
    let title = if first { "Connect your PC" } else { "Connect another PC" };
    let detail = "Open Lumen on the PC and pick this phone, or type this address in its browser.";
    let (title, detail, height) = card.texts(ui, title, detail, 0.0, true);
    // On a narrow phone the buttons go under the address, which has to be read whole.
    let narrow = page.width < 320.0;
    let under = if narrow { 54.0 } else { 0.0 };
    let row = card.row(ui, 18.0 + height + 16.0 + 56.0 + under + 18.0 + 20.0 + 58.0 + 18.0);
    let inner = row.shrink(18.0);
    card.paint_texts(ui, Rect::from_min_size(row.min, vec2(row.width(), height + 36.0)), title, detail, height);

    let well = Rect::from_min_size(pos2(inner.min.x, inner.min.y + height + 16.0), vec2(inner.width(), 56.0));
    ui.painter().rect_filled(well, CornerRadius::same(17), theme::WELL);
    ui.painter().rect_stroke(well, CornerRadius::same(17), Stroke::new(1.0, theme::HAIRLINE), StrokeKind::Inside);
    let mut end = well.max.x - 16.0;
    if narrow {
        let look = Look { height: 46.0, radius: 15, ..page.sizes.small(Kind::Ghost) };
        let width = (well.width() - 8.0) / 2.0;
        let copy = Rect::from_min_size(pos2(well.min.x, well.max.y + 8.0), vec2(width, look.height));
        if widgets::button_with(ui, copy, Some(&icons::COPY), "Copy", &look, true).clicked() {
            *action = Some(Action::CopyLink);
        }
        if widgets::button_with(ui, copy.translate(vec2(width + 8.0, 0.0)), Some(&icons::SHARE), "Send", &look, true).clicked() {
            *action = Some(Action::SendLink);
        }
    } else {
        let look = IconLook { icon: 21.0, radius: 14, ..IconLook::toolbar(44.0) };
        let send = Rect::from_center_size(pos2(well.max.x - 28.0, well.center().y), vec2(44.0, 44.0));
        let copy = send.translate(vec2(-46.0, 0.0));
        if widgets::icon_button(ui, Id::unique("copy-link"), copy, &icons::COPY, look, "Copy the address").clicked() {
            *action = Some(Action::CopyLink);
        }
        if widgets::icon_button(ui, Id::unique("send-link"), send, &icons::SHARE, look, "Send the address").clicked() {
            *action = Some(Action::SendLink);
        }
        end = copy.min.x - 4.0;
    }
    address(ui, Rect::from_min_max(pos2(well.min.x + 16.0, well.min.y), pos2(end, well.max.y)), url);

    let top = well.max.y + under + 18.0;
    ui.painter().text(pos2(inner.min.x, top), Align2::LEFT_TOP, "PIN", theme::regular(13.5), theme::FAINT);
    pin(ui, Rect::from_min_size(pos2(inner.min.x, top + 20.0 + 4.0), vec2(inner.width(), 54.0)), &view.settings.pin);
    card.end(ui);
}

/// The address on one line, as large as fits in `rect`, its scheme in the background.
fn address(ui: &Ui, rect: Rect, url: &str) {
    let (scheme, host) = url.split_once("://").map_or(("", url), |(scheme, _)| url.split_at(scheme.len() + 3));
    let mut size = 18.0;
    let galley = loop {
        let mut job = egui::text::LayoutJob::default();
        for (part, color) in [(scheme, theme::FAINT), (host, theme::TEXT)] {
            job.append(part, 0.0, egui::TextFormat::simple(theme::semibold(size), color));
        }
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
        let galley = ui.painter().layout_job(job);
        if !galley.elided || size <= 12.0 {
            break galley;
        }
        size -= 0.5;
    };
    ui.painter().galley(pos2(rect.min.x, rect.center().y - galley.size().y / 2.0), galley, theme::TEXT);
}

/// The PIN, each digit on a tile of its own, in two groups.
fn pin(ui: &Ui, rect: Rect, pin: &str) {
    let count = pin.chars().count().max(1);
    let (gap, middle) = (7.0, 9.0);
    let width = ((rect.width() - gap * (count - 1) as f32 - middle) / count as f32).min(64.0);
    for (index, digit) in pin.chars().enumerate() {
        let apart = if index >= count / 2 { middle } else { 0.0 };
        let tile = Rect::from_min_size(pos2(rect.min.x + (width + gap) * index as f32 + apart, rect.min.y), vec2(width, rect.height()));
        ui.painter().rect_filled(tile, CornerRadius::same(14), theme::RAISED);
        ui.painter().text(tile.center(), Align2::CENTER_CENTER, digit, theme::semibold(25.0), theme::TEXT);
    }
    let response = ui.interact(rect, Id::unique("home-pin"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("PIN {}", spaced_pin(pin))));
}

/// What goes out now, over the frame rate of the last minute.
fn meter(ui: &mut Ui, page: &Page, view: &View) {
    let Some(now) = view.meter.now() else { return };
    let mbps = now.bps as f32 / 1_000_000.0;
    let speed = if mbps < 10.0 { format!("{mbps:.1}") } else { format!("{mbps:.0}") };
    let note = "Frames a second over the last minute. A still screen sends few.";
    let note = ui.painter().layout(note.to_string(), theme::regular(13.0), theme::FAINT, page.width - 36.0);
    let mut card = Card::begin(ui, page);
    let row = card.row(ui, 18.0 + 34.0 + 14.0 + 52.0 + 12.0 + note.size().y + 18.0);
    let inner = row.shrink(18.0);
    let mut left = inner.min.x;
    for (value, unit) in [(format!("{:.0}", now.fps), "fps"), (speed, "Mbps")] {
        let shown = ui.painter().text(pos2(left, inner.min.y - 4.0), Align2::LEFT_TOP, value, theme::semibold(30.0), theme::TEXT);
        let unit = ui.painter().text(pos2(shown.max.x + 5.0, shown.max.y - 5.0), Align2::LEFT_BOTTOM, unit, theme::medium(14.0), theme::MUTED);
        left = unit.max.x + 24.0;
    }

    let graph = Rect::from_min_size(pos2(inner.min.x, inner.min.y + 48.0), vec2(inner.width() - 4.0, 52.0));
    let painter = ui.painter();
    let ceiling = view.meter.history.iter().copied().fold(view.settings.fps as f32, f32::max).max(1.0);
    painter.hline(inner.x_range(), graph.max.y, Stroke::new(1.0, theme::HAIRLINE));
    // The newest second sits at the right edge, so the line grows in from there.
    let step = graph.width() / (HISTORY - 1) as f32;
    let first = graph.max.x - step * view.meter.history.len().saturating_sub(1) as f32;
    let at = |(index, fps): (usize, &f32)| pos2(first + step * index as f32, graph.max.y - fps / ceiling * graph.height());
    let points: Vec<_> = view.meter.history.iter().enumerate().map(at).collect();
    let mut under = Mesh::default();
    for (index, point) in points.iter().enumerate() {
        let strength = 0.28 * (graph.max.y - point.y) / graph.height();
        under.colored_vertex(*point, theme::AMBER.gamma_multiply(strength));
        under.colored_vertex(pos2(point.x, graph.max.y), Color32::TRANSPARENT);
        if index > 0 {
            let base = (index as u32 - 1) * 2;
            under.add_triangle(base, base + 1, base + 2);
            under.add_triangle(base + 1, base + 3, base + 2);
        }
    }
    painter.add(under);
    if let Some(last) = points.last().copied() {
        painter.add(egui::Shape::line(points, Stroke::new(2.0, theme::AMBER)));
        painter.circle_filled(last, 4.0, theme::AMBER);
    }
    painter.galley(pos2(inner.min.x, graph.max.y + 12.0), note, theme::FAINT);
    card.end(ui);
    ui.add_space(GAP + 6.0);
}

#[cfg(test)]
mod tests {
    use super::super::Linked;
    use super::*;
    use crate::gate::SavedPc;

    fn view(saved: &[&str], linked: &[&str]) -> View {
        let mut view = View { url: Some("http://192.168.1.2:8080".into()), now_ms: 1, ..View::default() };
        let pc = |name: &&str| SavedPc { id: name.to_lowercase(), name: name.to_string(), key_hash: String::new(), added_at: 0, last_seen_at: 0 };
        view.settings.pcs = saved.iter().map(pc).collect();
        view.linked = linked.iter().map(|name| Linked { id: name.to_lowercase(), name: name.to_string(), plays: true, remote: false, player: None }).collect();
        view
    }

    #[test]
    fn the_headline_says_what_comes_next() {
        let mut view = view(&["Desk"], &["Desk"]);
        assert_eq!(headline(&view), ("Ready to share", "Linked with Desk.".into()));
        view.sharing = true;
        assert_eq!(headline(&view).1, "Waiting for a PC to watch.");
        view.viewers = vec!["Desk".into()];
        assert_eq!(headline(&view), ("You're live", "Desk is watching.".into()));
        view.url = None;
        assert!(headline(&view).1.contains("Wi-Fi"));
        view.sharing = false;
        assert_eq!(headline(&view).0, "No Wi-Fi");
    }

    #[test]
    fn busy_pcs_come_first_and_idle_ones_are_counted() {
        let mut view = view(&["A", "B", "C", "D", "E"], &["D"]);
        view.presenting = Some("Guest".into());
        view.speaker = Some(Speaker { id: "e".into(), name: "E".into(), speaking: Speaking::Waiting });
        let (pcs, more) = pcs_shown(&view);
        let names: Vec<&str> = pcs.iter().map(|pc| pc.name).collect();
        assert_eq!(names, ["Guest", "E", "D", "A", "B"]);
        assert_eq!(more, 1);
        assert!(pcs[2].plays && pcs[2].active && !pcs[3].active);
    }
}
