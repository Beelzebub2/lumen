//! The PCs page: every saved PC with what it is doing and what it can do here, and what a new one needs to connect.

use egui::{pos2, vec2, Align2, CornerRadius, Id, Rect, Role, Sense, Ui, WidgetInfo};
use lumen_kit::ui::form::{Card, Page};
use lumen_kit::ui::icons;
use lumen_kit::ui::theme;
use lumen_kit::ui::widgets::{self, IconLook, Kind};
use lumen_link::message::{MediaAction, Player};

use super::{ago, change, entry_beside, scene, spaced_pin, Action, Nav, Remote, Speaker, Speaking, View, GAP};
use crate::store;

/// Between groups that have little to do with each other.
const APART: f32 = 30.0;

/// A PC on the page.
struct Pc<'a> {
    id: &'a str,
    name: &'a str,
    status: String,
    /// It is saved, and can be forgotten.
    saved: bool,
    /// Something is going on with it.
    active: bool,
    presenting: bool,
    speaking: Option<Speaking>,
    /// It can play its sound here.
    plays: bool,
    /// It lets this phone be its mouse and keyboard.
    remote: bool,
    /// It shows this phone its screen.
    screen: bool,
    /// What plays on it.
    player: Option<&'a Player>,
}

/// The notification's sentence as a status, without its full stop.
fn speaker_status(speaking: Speaking, name: &str) -> String {
    if speaking == Speaking::NeedsTap {
        return "Ready to play its sound here".to_string();
    }
    speaking.describe(name).trim_end_matches('.').to_string()
}

/// The PCs, the ones with something going on first.
fn listed(view: &View) -> Vec<Pc<'_>> {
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
            (_, _, _, true) if linked.is_some_and(|linked| linked.away) => "Linked remotely".to_string(),
            (_, _, _, true) => "Linked".to_string(),
            _ => format!("Seen {}", ago(view.now_ms, saved.last_seen_at.max(saved.added_at))),
        };
        let active = presenting || speaking.is_some() || watching || linked.is_some();
        let plays = view.settings.speaker && linked.is_some_and(|linked| linked.plays);
        let remote = linked.is_some_and(|linked| linked.remote);
        let screen = linked.is_some_and(|linked| linked.screen);
        let player = linked.and_then(|linked| linked.player.as_ref());
        pcs.push(Pc { id: &saved.id, name: &saved.name, status, saved: true, active, presenting, speaking, plays, remote, screen, player });
    }
    // A PC that was not saved can show its screen too.
    if let Some(name) = view.presenting.as_deref().filter(|name| !pcs.iter().any(|pc| pc.name == *name)) {
        let status = "Wants to show its screen here".to_string();
        pcs.push(Pc { id: "presenting", name, status, saved: false, active: true, presenting: true, speaking: None, plays: false, remote: false, screen: false, player: None });
    }
    // One that was forgotten may still be playing.
    if let Some(Speaker { id, name, speaking }) = view.speaker.as_ref().filter(|speaker| !pcs.iter().any(|pc| pc.id == speaker.id)) {
        let status = speaker_status(*speaking, name);
        pcs.push(Pc { id, name, status, saved: false, active: true, presenting: false, speaking: Some(*speaking), plays: false, remote: false, screen: false, player: None });
    }
    pcs.sort_by_key(|pc| (!pc.presenting, pc.speaking.is_none(), !pc.active));
    pcs
}

/// The page, under its title.
pub fn page(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, action: &mut Option<Action>) {
    let pcs = listed(view);
    for pc in &pcs {
        one(ui, page, nav, view, pc, action);
        ui.add_space(GAP);
    }
    if !view.settings.pending_forget.is_empty() {
        page.note(ui, "A forgotten PC still has a place on its server. PhoneDeskSync frees it once the server can be reached.", theme::MUTED);
        ui.add_space(GAP);
    }
    if !pcs.is_empty() {
        page.space(ui, APART - GAP);
        page.subheading(ui, "Connect another PC");
    }
    connect(ui, page, view, action);
    let first = "Open PhoneDeskSync on the PC, click Add phone and enter the PIN. In a browser, open the address instead.";
    page.note(ui, first, theme::MUTED);
    if view.settings.pcs.len() < 2 {
        return;
    }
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

/// A PC: what it is doing, what it can do now, and its options once they are open.
fn one(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, pc: &Pc, action: &mut Option<Action>) {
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
    // One that shows its screen already needs no second button for it.
    if pc.screen && !pc.presenting {
        buttons.push((Some(&icons::DESKTOP), "Open its screen", Kind::Ghost));
        picked.push(Action::Desk(pc.id.to_string()));
    }
    if pc.remote {
        buttons.push((Some(&icons::POINTER), "Remote", Kind::Ghost));
        picked.push(Action::Remote(pc.id.to_string()));
    }
    if buttons.len() > 2 {
        // There is no room for the long names of three, nor for their icons.
        for (icon, label, _) in &mut buttons {
            *icon = None;
            *label = match *label {
                "See its screen" | "Open its screen" => "Screen",
                "Play its sound" => "Play sound",
                "Stop its sound" => "Stop sound",
                same => same,
            };
        }
    }
    let mut card = Card::begin(ui, page);
    let room = if pc.saved { 52.0 } else { 0.0 };
    let pic = nav.pc_wallpaper(ui, view, pc.id);
    let (said, pressed) = entry_beside(ui, &mut card, pc.id, pic.is_none().then_some((&icons::DESKTOP, pc.active)), pc.name, &pc.status, &buttons, room);
    if let Some(pic) = pic {
        let side = page.sizes.tile;
        let tile = Rect::from_min_size(pos2(said.min.x + page.sizes.side - 2.0, said.center().y - side / 2.0), vec2(side, side));
        scene::mini_monitor(ui.painter(), tile, pc.active, pic);
    }
    if let Some(index) = pressed {
        *action = Some(picked.swap_remove(index));
    }
    if let Some(player) = pc.player {
        playing(ui, &mut card, "pcs", pc.id, player, action);
    }
    let waits = matches!(view.remote.get(pc.id), Some(Remote::Code(_) | Remote::GoogleCode(_)));
    if waits {
        // Never behind the options: it has to be typed somewhere else.
        far(ui, &mut card, view, pc.id, action);
    }
    if pc.saved {
        let open = nav.opened_pc.as_deref() == Some(pc.id);
        let more = Rect::from_center_size(pos2(said.max.x - 36.0, said.center().y), vec2(44.0, 44.0));
        let label = if open { format!("Hide {}'s options", pc.name) } else { format!("{}'s options", pc.name) };
        if widgets::disclosure(ui, Id::unique(("pc-more", pc.id)), more, open, Kind::Ghost, &label).clicked() {
            nav.opened_pc = (!open).then(|| pc.id.to_string());
        }
        lumen_kit::ui::form::reveal(ui, Id::unique(("pc-options", pc.id)), open, |ui| {
            if !waits {
                far(ui, &mut card, view, pc.id, action);
            }
            let detail = "It has to type the PIN again to watch, and stops linking.";
            if card.icon(&icons::CLOSE, false).button(ui, &format!("forget-{}", pc.id), "Forget this PC", detail, "Forget", true) {
                let id = pc.id.to_string();
                change(action, move |settings| settings.pcs.retain(|saved| saved.id != id));
            }
        });
    }
    card.end(ui);
}

/// Remote Link's rows for one saved PC.
fn far(ui: &mut Ui, card: &mut Card, view: &View, pc: &str, action: &mut Option<Action>) {
    let id = format!("remote-{pc}");
    let state = view.remote.get(pc);
    if let Some(Remote::Code(code)) = state {
        let detail = "Sign in there and type this code. PhoneDeskSync gets no access to your account.";
        if card.icon(&icons::GLOBE, true).button(ui, &id, &format!("GitHub code: {code}"), detail, "Copy and open", true) {
            *action = Some(Action::RemoteCode(code.clone()));
        }
        if card.icon(&icons::INFO, false).button(ui, &format!("{id}-cancel"), "Waiting for GitHub", "This goes on by itself once you are done there.", "Cancel", true) {
            *action = Some(Action::RemoteCancel(pc.into()));
        }
        return;
    }
    if let Some(Remote::GoogleCode(code)) = state {
        card.icon(&icons::GLOBE, true).labeled_text(ui, &format!("{id}-private-code"), "Google sign-in code", code);
        let detail = "At the official page, enter this private code, sign in, then confirm the pairing. It expires within five minutes. If private copying is unavailable, type it manually.";
        if card.button(ui, &id, "Google sign-in", detail, "Open sign-in", true) {
            *action = Some(Action::RemoteGoogleCode(code.clone()));
        }
        if card.icon(&icons::INFO, false).button(ui, &format!("{id}-cancel"), "Waiting for Google", "This goes on by itself once you confirm.", "Cancel", true) {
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
        if let Some(enabled) = card.icon(&icons::GLOBE, false).switch(ui, &id, "Remote Link", &detail, device.enabled, link) {
            let pc = pc.to_string();
            change(action, move |settings| {
                if let Some(device) = settings.relays.get_mut(&pc) {
                    device.enabled = enabled;
                }
            });
        }
        if card.icon(&icons::SHIELD, false).button(ui, &format!("{id}-change"), "Server", "Sign in again, or pick another server.", "Change", link) {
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
        _ => "Reach this PC away from home. GitHub sign-in is available.",
    };
    if card.icon(&icons::GLOBE, false).button(ui, &id, "Remote Link", detail, "Turn on", link && !starting) {
        *action = Some(Action::RemoteOn(pc.into()));
    }
    let availability = view.google_sign_in;
    if availability.can_offer(true, !view.settings.relays.contains_key(pc), link && !starting) {
        if card.button(ui, &format!("{id}-google"), "Google sign-in", "For a new Remote Link pairing. Accounts are not linked or switched.", "Sign in with Google", link && !starting) {
            *action = Some(Action::RemoteGoogle(pc.into()));
        }
    } else if card.button(ui, &format!("{id}-providers"), "Sign-in options", availability.detail(), "Check",
        link && !starting && availability != lumen_link::remote::GoogleAvailability::Checking) {
        *action = Some(Action::CheckRemoteProviders);
    }
    if card.icon(&icons::SHIELD, false).button(ui, &format!("{id}-own"), "Another server", "Your own, or one a friend runs.", "Choose", link && !starting) {
        *action = Some(Action::RemoteElsewhere(pc.into()));
    }
}

/// What plays on a PC, with buttons to pause and skip it. `place` tells apart the pages that show it.
pub fn playing(ui: &mut Ui, card: &mut Card, place: &str, pc: &str, player: &Player, action: &mut Option<Action>) {
    const SIDE: f32 = 44.0;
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
    card.icon(&icons::MUSIC, player.playing);
    let room = (SIDE + 4.0) * all.len() as f32;
    let (title, detail, height) = card.texts(ui, title, &detail, room, true);
    let row = card.row(ui, (height + 32.0).max(76.0));
    card.paint_texts(ui, row, title, detail, height);
    let look = IconLook { icon: 21.0, radius: 22, ..IconLook::toolbar(SIDE) };
    for (index, (icon, tip, what)) in all.iter().enumerate() {
        let middle = pos2(row.max.x - 12.0 - room + (SIDE + 4.0) * (index as f32 + 0.5), row.center().y);
        let button = Rect::from_center_size(middle, vec2(SIDE, SIDE));
        if widgets::icon_button(ui, Id::unique(("player", place, pc, *tip == "Next", *tip == "Previous")), button, icon, look, tip).clicked() {
            *action = Some(Action::Media { pc: pc.into(), player: player.id.clone(), action: *what });
        }
    }
}

/// What a PC that isn't saved needs: the PIN, and the phone's address.
pub fn connect(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    let mut card = Card::begin(ui, page);
    let side = page.sizes.side;

    let row = card.row(ui, 16.0 + 34.0 + 12.0 + 62.0 + 20.0);
    let look = super::tall(Kind::Ghost, 38.0);
    let look = widgets::Look { radius: 13, padding: 14.0, font: theme::medium(14.0), ..look };
    let width = widgets::button_width(ui, "New PIN", &look);
    let button = Rect::from_min_size(pos2(row.max.x - side - width + 2.0, row.min.y + 14.0), vec2(width, look.height));
    ui.painter().text(pos2(row.min.x + side, button.center().y), Align2::LEFT_CENTER, "PIN", theme::semibold(16.0), theme::TEXT);
    if widgets::button_in(ui, button, "New PIN", &look, true).clicked() {
        change(action, |settings| settings.pin = store::new_pin());
    }
    pin(ui, Rect::from_min_size(pos2(row.min.x + side, row.min.y + 62.0), vec2(row.width() - 2.0 * side, 62.0)), &view.settings.pin);

    match &view.url {
        Some(url) => {
            // On a narrow phone the buttons go under the address, which has to be read whole.
            let narrow = page.width < 320.0;
            let row = card.row(ui, if narrow { 122.0 } else { 74.0 });
            let line = Rect::from_min_size(row.min, vec2(row.width(), 74.0));
            let look = IconLook { icon: 21.0, radius: 15, border: true, ..IconLook::toolbar(46.0) };
            let end = row.max.x - 14.0;
            let y = if narrow { row.max.y - 14.0 - 23.0 } else { line.center().y };
            let send = Rect::from_center_size(pos2(end - 23.0, y), vec2(46.0, 46.0));
            let copy = send.translate(vec2(-52.0, 0.0));
            if widgets::icon_button(ui, Id::unique("copy-link"), copy, &icons::COPY, look, "Copy the address").clicked() {
                *action = Some(Action::CopyLink);
            }
            if widgets::icon_button(ui, Id::unique("send-link"), send, &icons::SHARE, look, "Send the address").clicked() {
                *action = Some(Action::SendLink);
            }
            let right = if narrow { row.max.x - side } else { copy.min.x - 10.0 };
            address(ui, Rect::from_min_max(pos2(row.min.x + side, line.min.y), pos2(right, line.max.y)), url);
        }
        None => card.icon(&icons::INFO, false).text(ui, "Not on Wi-Fi", "Join the network your PC is on, so it can reach this phone."),
    }
    card.end(ui);
}

/// The address on one line, as large as fits in `rect`, with what it is above it.
fn address(ui: &Ui, rect: Rect, url: &str) {
    let shown = url.strip_prefix("http://").unwrap_or(url);
    let mut size = 18.0;
    let galley = loop {
        let mut job = egui::text::LayoutJob::simple_singleline(shown.to_string(), theme::semibold(size), theme::TEXT);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
        let galley = ui.painter().layout_job(job);
        if !galley.elided || size <= 12.0 {
            break galley;
        }
        size -= 0.5;
    };
    let label = ui.painter().layout_no_wrap("Address".to_string(), theme::regular(13.5), theme::MUTED);
    let top = rect.center().y - (label.size().y + 2.0 + galley.size().y) / 2.0;
    let under = top + label.size().y + 2.0;
    ui.painter().galley(pos2(rect.min.x, top), label, theme::MUTED);
    ui.painter().galley(pos2(rect.min.x, under), galley, theme::TEXT);
}

/// The PIN, each digit on a tile of its own, in two groups.
fn pin(ui: &Ui, rect: Rect, pin: &str) {
    let count = pin.chars().count().max(1);
    let (gap, middle) = (6.0, 10.0);
    let width = ((rect.width() - gap * (count - 1) as f32 - middle) / count as f32).min(72.0);
    for (index, digit) in pin.chars().enumerate() {
        let apart = if index >= count / 2 { middle } else { 0.0 };
        let tile = Rect::from_min_size(pos2(rect.min.x + (width + gap) * index as f32 + apart, rect.min.y), vec2(width, rect.height()));
        ui.painter().rect_filled(tile, CornerRadius::same(16), theme::warm());
        ui.painter().text(tile.center(), Align2::CENTER_CENTER, digit, theme::semibold(30.0), theme::AMBER_HOVER);
    }
    let response = ui.interact(rect, Id::unique("pin"), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("PIN {}", spaced_pin(pin))));
}

#[cfg(test)]
mod tests {
    use super::super::Linked;
    use super::*;
    use crate::gate::SavedPc;

    #[test]
    fn busy_pcs_come_first() {
        let mut view = View { now_ms: 1, ..View::default() };
        let pc = |name: &str| SavedPc { id: name.to_lowercase(), name: name.into(), ..SavedPc::default() };
        view.settings.pcs = ["A", "B", "C", "D", "E"].map(pc).into();
        view.linked = vec![Linked { id: "d".into(), name: "D".into(), plays: true, away: false, remote: true, screen: true, player: None }];
        view.presenting = Some("Guest".into());
        view.speaker = Some(Speaker { id: "e".into(), name: "E".into(), speaking: Speaking::Waiting });
        let pcs = listed(&view);
        let names: Vec<&str> = pcs.iter().map(|pc| pc.name).collect();
        assert_eq!(names, ["Guest", "E", "D", "A", "B", "C"]);
        assert!(!pcs[0].saved && !pcs[1].remote && pcs[2].remote && pcs[2].screen && pcs[2].plays && pcs[2].active && !pcs[3].active);
        assert_eq!(pcs[2].status, "Linked");
        view.linked[0].away = true;
        assert_eq!(listed(&view)[2].status, "Linked remotely");
    }
}
