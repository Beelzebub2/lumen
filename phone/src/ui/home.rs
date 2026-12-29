//! The home screen: the PC this phone is linked to, and a tile for each thing the two share. What needs an answer, such
//! as an update, comes before the tiles; what is left to set up comes after them. Until a PC is saved, it says how to
//! connect one instead.

use egui::{pos2, vec2, Color32, CornerRadius, Id, Mesh, Rect, Role, Sense, Stroke, Ui, UiBuilder, WidgetInfo};
use lumen_kit::ui::form::{Card, Page};
use lumen_kit::ui::icons;
use lumen_kit::ui::sky::Sky;
use lumen_kit::ui::widgets::{self, mix, Corner, Kind, Pressed, Tile, QUIET};
use lumen_kit::ui::{brand, theme};

use super::settings::{apps_summary, files_summary, texts_summary};
use super::{access, change, column, entry, light, pcs, scene, tall, update, Action, Control, Nav, Need, Screen, Speaking, View, GAP};
use crate::meter::HISTORY;

/// The row with Lumen's name.
const BAR: f32 = 60.0;

/// The widest the picture gets next to the tiles.
const PICTURE: f32 = 460.0;

/// How far the page scrolls until its sky is gone.
const DUSK: f32 = 180.0;

pub fn draw(ui: &mut Ui, area: Rect, sideways: bool, nav: &mut Nav, view: &View, now: f64) -> Option<Action> {
    let mut action = None;
    let page = column(area.min.x, area.width());
    let screen = ui.ctx().content_rect();
    let sky = view.look.as_ref().map_or_else(Sky::default, |look| Sky::of(&look.colors));
    let picture = nav.wallpaper(ui, view);
    let pc_picture = primary_pc(view).and_then(|id| nav.pc_wallpaper(ui, view, id));

    if sideways {
        // Held sideways there is room for the picture next to the tiles, not above them.
        let width = (area.width() - 56.0).min(PICTURE + 32.0 + super::COLUMN);
        let left = area.center().x - width / 2.0;
        let half = Rect::from_min_size(pos2(left, area.min.y), vec2((width * 0.44).min(PICTURE), area.height()));
        sky.paint(&light(ui, 0.0), Rect::from_min_max(pos2(area.min.x, screen.min.y), screen.max), 1.0);
        name(ui, half.min.x, area.min.y);
        let title = Page { left: half.min.x, width: half.width(), sizes: page.sizes };
        let words = headline(view).lay_out(ui, &title);
        let stage = Rect::from_min_max(pos2(half.min.x, half.min.y + BAR), pos2(half.max.x, half.max.y - 28.0 - words.height));
        scene::draw(ui, fit(stage), &light(ui, 0.0), view, picture, pc_picture);
        let at = pos2(half.min.x, half.max.y - 20.0 - words.height);
        words.paint(ui, at);
        let cards = Page { left: half.max.x + 32.0, width: (left + width - half.max.x - 32.0).min(super::COLUMN), sizes: page.sizes };
        let body = Rect::from_min_max(pos2(half.max.x + 16.0, area.min.y), pos2(area.max.x, screen.max.y));
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            egui::ScrollArea::vertical().id_salt("home").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(20.0);
                content(ui, &cards, nav, view, now, &mut action);
                ui.add_space(24.0 + screen.max.y - area.max.y);
            });
        });
        return action;
    }

    // The sky reaches up behind Android's bar, and goes as the page scrolls away from it.
    let id = Id::unique("home-offset");
    let offset: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
    let gone = (offset / DUSK).clamp(0.0, 1.0);
    let stage = (area.height() * 0.255).clamp(140.0, 250.0);
    let end = area.min.y + BAR + stage + 190.0;
    sky.paint(&light(ui, 0.0), Rect::from_min_max(pos2(screen.min.x, screen.min.y), pos2(screen.max.x, end)), 1.0 - gone);
    let body = Rect::from_min_max(pos2(area.min.x, area.min.y + BAR), area.max);
    ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
        let scrolled = egui::ScrollArea::vertical().id_salt("home").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), stage), Sense::hover());
            scene::draw(ui, Rect::from_min_size(pos2(page.left, space.min.y), vec2(page.width, stage)), &light(ui, space.min.y), view, picture, pc_picture);
            ui.add_space(20.0);
            let words = headline(view).lay_out(ui, &page);
            let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), words.height), Sense::hover());
            words.paint(ui, pos2(page.left + 2.0, space.min.y));
            ui.add_space(22.0);
            content(ui, &page, nav, view, now, &mut action);
            ui.add_space(24.0);
        });
        let scrolled = scrolled.state.clamped_offset().y;
        if scrolled != offset {
            ui.data_mut(|data| data.insert_temp(id, scrolled));
            ui.ctx().request_repaint();
        }
    });
    let above = Rect::from_min_size(body.min, vec2(body.width(), 22.0));
    widgets::gradient_v(ui.painter(), above, &[(0.0, theme::bg().gamma_multiply(gone)), (1.0, Color32::TRANSPARENT)]);
    name(ui, page.left, area.min.y);
    action
}

/// Lumen's mark and name.
fn name(ui: &Ui, left: f32, top: f32) {
    let mark = Rect::from_min_size(pos2(left + 2.0, top + BAR / 2.0 - 14.0), vec2(28.0, 28.0));
    brand::brand_mark(ui, mark);
    let text = theme::headline(ui.painter(), "PhoneDeskSync", 19.0, theme::TEXT, 200.0);
    ui.painter().galley(pos2(mark.max.x + 10.0, mark.center().y - text.size().y / 2.0), text, theme::TEXT);
}

/// Which PC's wallpaper the monitor in the home scene shows.
fn primary_pc(view: &View) -> Option<&str> {
    if view.sharing {
        for viewer in &view.viewers {
            if let Some(pc) = view.linked.iter().find(|pc| pc.name == *viewer) {
                return Some(&pc.id);
            }
            if let Some(pc) = view.settings.pcs.iter().find(|pc| pc.name == *viewer) {
                return Some(&pc.id);
            }
        }
    }
    view.linked
        .iter()
        .find(|pc| view.pc_wallpapers.contains_key(&pc.id))
        .or_else(|| view.linked.first())
        .map(|pc| pc.id.as_str())
        .or_else(|| view.settings.pcs.iter().max_by_key(|pc| pc.last_seen_at.max(pc.added_at)).map(|pc| pc.id.as_str()))
}

/// The middle of `stage`, no taller than the picture looks good.
fn fit(stage: Rect) -> Rect {
    Rect::from_center_size(stage.center(), vec2(stage.width(), stage.height().min(270.0)))
}

/// What is going on, in a few words and a sentence.
#[derive(Debug, PartialEq, Eq)]
struct Headline {
    live: bool,
    title: String,
    detail: String,
}

/// A headline laid out for a page.
struct Words {
    live: bool,
    title: std::sync::Arc<egui::Galley>,
    detail: std::sync::Arc<egui::Galley>,
    height: f32,
}

impl Headline {
    fn lay_out(&self, ui: &Ui, page: &Page) -> Words {
        let room = page.width - 4.0 - if self.live { 24.0 } else { 0.0 };
        // A long name of a PC gets smaller before it is cut.
        let mut size = 40.0;
        let mut title = theme::headline(ui.painter(), &self.title, size, theme::TEXT, room);
        while title.elided && size > 28.0 {
            size -= 3.0;
            title = theme::headline(ui.painter(), &self.title, size, theme::TEXT, room);
        }
        let detail = ui.painter().layout(self.detail.clone(), theme::regular(16.0), theme::TEXT.gamma_multiply(QUIET), page.width - 4.0);
        let height = title.size().y + 4.0 + detail.size().y;
        Words { live: self.live, title, detail, height }
    }
}

impl Words {
    fn paint(self, ui: &Ui, at: egui::Pos2) {
        let live = ui.ctx().animate_bool_with_time(Id::unique("home-live-dot"), self.live, theme::motion(0.3));
        let (tall, color) = (self.title.size().y, theme::TEXT.gamma_multiply(QUIET));
        ui.painter().circle_filled(at + vec2(7.0, tall / 2.0 + 1.0), 6.5 * live, theme::LIVE);
        ui.painter().galley(at + vec2(24.0 * live, 0.0), self.title, theme::TEXT);
        ui.painter().galley(at + vec2(0.0, tall + 4.0), self.detail, color);
    }
}

fn headline(view: &View) -> Headline {
    let say = |title: &str, detail: String| Headline { live: view.sharing, title: title.to_string(), detail };
    let saved = &view.settings.pcs;
    if view.sharing {
        let detail = match view.viewers.as_slice() {
            _ if view.url.is_none() && !view.linked.iter().any(|pc| pc.away) => "Connect to Wi-Fi so your PC can reach this phone.".to_string(),
            [] if saved.is_empty() => "Now open PhoneDeskSync on your PC.".to_string(),
            [] => "Waiting for a PC to watch.".to_string(),
            [name] => format!("{name} is watching."),
            viewers => format!("{} PCs are watching.", viewers.len()),
        };
        return say("You're live", detail);
    }
    if view.url.is_none() && view.linked.is_empty() {
        return say("No Wi-Fi", "Join the network your PC is on.".to_string());
    }
    match view.linked.as_slice() {
        [pc] if pc.away => say(&pc.name, "Linked over the internet.".to_string()),
        [pc] => say(&pc.name, "Linked with this phone.".to_string()),
        [first, second] => say("2 PCs linked", format!("{} and {}.", first.name, second.name)),
        linked @ [_, _, ..] => {
            let place = match linked.iter().filter(|pc| pc.away).count() {
                0 => "All of them are on this Wi-Fi.".to_string(),
                1 => "One of them over the internet.".to_string(),
                away => format!("{away} of them over the internet."),
            };
            say(&format!("{} PCs linked", linked.len()), place)
        }
        [] if saved.is_empty() => say("Connect your PC", "Open PhoneDeskSync on your PC, click Add phone and enter this PIN.".to_string()),
        [] if !view.settings.link => say("Link is off", "Your PCs get nothing from this phone until you turn it on.".to_string()),
        [] => {
            let last = saved.iter().max_by_key(|pc| pc.last_seen_at.max(pc.added_at)).map_or("your PC", |pc| pc.name.as_str());
            say("No PC nearby", format!("Open PhoneDeskSync on {last} and it links by itself."))
        }
    }
}

/// Everything under the headline.
fn content(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    if let Some(problem) = &view.problem {
        let mut card = Card::begin(ui, page);
        entry(ui, &mut card, "problem", (&icons::INFO, true), "Something went wrong", problem, &[]);
        card.end(ui);
        ui.add_space(GAP);
    }
    if let Some(name) = &view.presenting {
        let mut card = Card::begin(ui, page);
        let buttons = [(Some(&icons::DESKTOP), "See its screen", Kind::Primary)];
        if entry(ui, &mut card, "presenting", (&icons::DESKTOP, true), name, "Wants to show its screen here.", &buttons).1.is_some() {
            *action = Some(Action::Present);
        }
        card.end(ui);
        ui.add_space(GAP);
    }
    update::card(ui, page, &nav.update, view.now_ms, action);
    if let Some((title, detail, label)) = access::trouble(view.access).filter(|_| view.lost_control() && !settings.hide_control_tip) {
        let mut card = Card::begin(ui, page);
        let buttons = [(None, "Not now", Kind::Ghost), (None, label, Kind::Primary)];
        match entry(ui, &mut card, "control-lost", (&icons::POINTER, true), title, detail, &buttons).1 {
            Some(0) => change(action, |settings| settings.hide_control_tip = true),
            Some(_) => access::turn_on(nav, view, now, action),
            None => {}
        }
        card.end(ui);
        ui.add_space(GAP);
    }
    if settings.pcs.is_empty() {
        pcs::connect(ui, page, view, action);
        ui.add_space(GAP);
        share(ui, page, view, action);
        return;
    }
    if !settings.link {
        let mut card = Card::begin(ui, page);
        let detail = "For notifications, the clipboard and sound between this phone and your PCs.";
        if entry(ui, &mut card, "link", (&icons::LINK, false), "Link this phone", detail, &[(None, "Turn on", Kind::Primary)]).1.is_some() {
            change(action, |settings| settings.link = true);
        }
        card.end(ui);
        ui.add_space(GAP);
    }
    share(ui, page, view, action);
    ui.add_space(GAP);
    there(ui, page, view, action);
    tiles(ui, page, nav, view, now, action);
    tip(ui, page, nav, view, now, action);
}

/// The wide tile that shares the screen. While it is shared, how that goes, with the button that ends it.
fn share(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    if view.sharing {
        return live(ui, page, view, action);
    }
    let detail = match view.linked.as_slice() {
        [pc] => format!("Show this screen on {}", pc.name),
        _ => "Show this screen on a PC".to_string(),
    };
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), 80.0), Sense::hover());
    let rect = Rect::from_min_size(pos2(page.left, space.min.y), vec2(page.width, space.height()));
    let id = Id::unique("go-live");
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Go live"));
    let press = ui.ctx().animate_bool_with_time(id.with("press"), response.is_pointer_button_down_on(), theme::motion(0.12));
    let shape = Rect::from_center_size(rect.center(), rect.size() * (1.0 - 0.02 * press));
    let painter = ui.painter();
    painter.rect_filled(shape, CornerRadius::same(26), mix(theme::AMBER, theme::AMBER_HOVER, press));
    let badge = pos2(shape.min.x + 38.0, shape.center().y);
    painter.circle_filled(badge, 22.0, theme::ON_AMBER);
    icons::paint(painter, Rect::from_center_size(badge, vec2(23.0, 23.0)), &icons::PRESENT, theme::AMBER, 1.7);
    let left = badge.x + 36.0;
    let width = shape.max.x - 20.0 - left;
    let title = theme::headline(painter, "Go live", 19.0, theme::ON_AMBER, width);
    let mut job = egui::text::LayoutJob::simple_singleline(detail, theme::medium(14.0), theme::ON_AMBER.gamma_multiply(0.8));
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let detail = painter.layout_job(job);
    let top = shape.center().y - (title.size().y + 1.0 + detail.size().y) / 2.0;
    let under = top + title.size().y + 1.0;
    painter.galley(pos2(left, top), title, theme::ON_AMBER);
    painter.galley(pos2(left, under), detail, theme::ON_AMBER);
    widgets::focus_ring(ui, &response, rect, 26);
    if response.clicked() {
        *action = Some(Action::Share);
    }
}

/// What this phone can do on the linked PCs now: pause and skip what plays, open the screen, and be the mouse and keyboard.
fn there(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    if !view.linked.iter().any(|pc| pc.remote || pc.screen || pc.player.is_some()) {
        return;
    }
    let mut card = Card::begin(ui, page);
    for pc in &view.linked {
        if let Some(player) = &pc.player {
            pcs::playing(ui, &mut card, "home", &pc.id, player, action);
        }
        if pc.screen && card.link(ui, &format!("desk-{}", pc.id), &icons::DESKTOP, "PC screen", &format!("See and touch what is on {}", pc.name)) {
            *action = Some(Action::Desk(pc.id.clone()));
        }
        if pc.remote && card.link(ui, &format!("remote-{}", pc.id), &icons::KEYBOARD, "Remote", &format!("Mouse and keyboard for {}", pc.name)) {
            *action = Some(Action::Remote(pc.id.clone()));
        }
    }
    card.end(ui);
    ui.add_space(GAP);
}

/// The tiles, two in a row.
fn tiles(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    let height = widgets::tile_height(true);
    let width = (page.width - GAP) / 2.0;
    let top = ui.cursor().min.y;
    ui.allocate_exact_size(vec2(ui.available_width(), 3.0 * height + 2.0 * GAP), Sense::hover());
    let place = |index: usize| {
        let at = vec2((width + GAP) * (index % 2) as f32, (height + GAP) * (index / 2) as f32);
        Rect::from_min_size(pos2(page.left, top) + at, vec2(width, height))
    };
    let put = |ui: &mut Ui, index: usize, icon, title: &str, state: &str, corner: Corner, on: bool, enabled: bool| {
        let tile = Tile { icon, title, state, corner, on, primary: false, enabled, touch: true };
        widgets::tile(ui, Id::unique(("home-tile", index)), place(index), &tile)
    };

    let on = settings.link && settings.notifications && view.notification_access;
    match put(ui, 0, &icons::BELL, "Notifications", &notifications_state(view), Corner::Switch(on), on, settings.link) {
        Some(Pressed::Switch) if on => change(action, |settings| settings.notifications = false),
        Some(Pressed::Switch) => {
            change(action, |settings| settings.notifications = true);
            if !view.notification_access {
                // Android has to agree first; that page says so and leads there.
                nav.open(Screen::Notifications, now);
            }
        }
        Some(Pressed::Tile) => nav.open(Screen::Notifications, now),
        None => {}
    }

    let on = settings.link && settings.clipboard;
    match put(ui, 1, &icons::CLIPBOARD, "Clipboard", clipboard_state(view), Corner::Switch(on), on, settings.link) {
        Some(Pressed::Switch) => change(action, move |settings| settings.clipboard = !on),
        Some(Pressed::Tile) => nav.open(Screen::Clipboard, now),
        None => {}
    }

    let sound = Sound::of(view);
    let corner = match sound {
        Sound::Playing(_) => Corner::Mark(&icons::STOP),
        Sound::NeedsTap(_) | Sound::Ready { .. } => Corner::Mark(&icons::PLAY),
        Sound::Choose | Sound::Off => Corner::Mark(&icons::CHEVRON),
        Sound::Unable(_) => Corner::Nothing,
    };
    let (playing, able) = (matches!(sound, Sound::Playing(_) | Sound::NeedsTap(_)), !matches!(sound, Sound::Unable(_)));
    if put(ui, 2, &icons::SPEAKER, "PC sound", &sound.state(), corner, playing, able).is_some() {
        match sound {
            Sound::Playing(_) => *action = Some(Action::StopPlaying),
            Sound::NeedsTap(_) => *action = Some(Action::PlayNow),
            Sound::Ready { id, .. } => *action = Some(Action::Play(id.to_string())),
            Sound::Choose => nav.open(Screen::Pcs, now),
            Sound::Off => nav.open(Screen::Link, now),
            Sound::Unable(_) => {}
        }
    }

    let on = view.control == Control::On;
    let state = match view.control {
        Control::On => "Mouse and keyboard",
        Control::Off => "Off",
        Control::Setup if view.lost_control() => "Needs your permission",
        Control::Setup => "Not set up",
    };
    match put(ui, 3, &icons::POINTER, "Control", state, Corner::Switch(on), on, true) {
        Some(Pressed::Switch) if view.control != Control::Setup => change(action, move |settings| settings.control = !on),
        Some(_) => nav.open(Screen::Control, now),
        None => {}
    }

    let open = Corner::Mark(&icons::CHEVRON);
    let shows = [(settings.photos, Need::Photos), (settings.storage, Need::Storage), (settings.wallpaper, Need::Wallpaper)];
    let on = settings.link && (settings.files || settings.open_links || shows.into_iter().any(|(on, need)| on && view.allows(need)));
    if put(ui, 4, &icons::FOLDER, "Files and photos", &files_summary(view), open, on, settings.link).is_some() {
        nav.open(Screen::Files, now);
    }
    let on = settings.link && ((settings.texts && view.allows(Need::Texts)) || (settings.calls && view.allows(Need::Calls)));
    if put(ui, 5, &icons::CHAT, "Texts and calls", &texts_summary(view), open, on, settings.link).is_some() {
        nav.open(Screen::Texts, now);
    }
}

fn notifications_state(view: &View) -> String {
    let settings = &view.settings;
    match (settings.link, settings.notifications, view.notification_access) {
        (true, true, true) => apps_summary(settings),
        (true, true, false) => "Needs your permission".to_string(),
        _ => "Off".to_string(),
    }
}

fn clipboard_state(view: &View) -> &'static str {
    match (view.settings.link && view.settings.clipboard, view.control) {
        (false, _) => "Off",
        (true, _) if cfg!(feature = "play-distribution") => "Goes when you open PhoneDeskSync",
        (true, Control::Setup) => "Goes when you open PhoneDeskSync",
        (true, _) => "Text and pictures",
    }
}

/// What the tile for a PC's sound offers.
#[derive(Debug, PartialEq, Eq)]
enum Sound<'a> {
    /// It plays, or holds for now: what it is doing.
    Playing(String),
    NeedsTap(&'a str),
    /// This PC can play here.
    Ready { id: &'a str, name: &'a str },
    /// More than one can.
    Choose,
    /// Turned off in the settings.
    Off,
    /// Why it can't.
    Unable(&'static str),
}

impl Sound<'_> {
    fn of(view: &View) -> Sound<'_> {
        if let Some(speaker) = &view.speaker {
            let name = &speaker.name;
            return match speaker.speaking {
                Speaking::Playing => Sound::Playing(format!("Playing {name}")),
                Speaking::NeedsTap => Sound::NeedsTap(name),
                Speaking::Held => Sound::Playing("Muted while something else plays".to_string()),
                Speaking::Waiting => Sound::Playing(format!("Waiting for {name}")),
            };
        }
        if !view.settings.link || !view.settings.speaker {
            return if view.settings.link { Sound::Off } else { Sound::Unable("Off") };
        }
        let mut able = view.linked.iter().filter(|pc| pc.plays);
        match (able.next(), able.next()) {
            (Some(pc), None) => Sound::Ready { id: &pc.id, name: &pc.name },
            (Some(_), Some(_)) => Sound::Choose,
            _ if view.linked.is_empty() => Sound::Unable("No PC linked"),
            _ => Sound::Unable("Your PC can't send it"),
        }
    }

    fn state(&self) -> String {
        match self {
            Sound::Playing(state) => state.clone(),
            Sound::NeedsTap(name) => format!("Tap to play {name}"),
            Sound::Ready { name, .. } => format!("Play {name} here"),
            Sound::Choose => "Choose a PC".to_string(),
            Sound::Off => "Off".to_string(),
            Sound::Unable(why) => why.to_string(),
        }
    }
}

/// One thing that is left to set up, with a way to be left alone about it.
fn tip(ui: &mut Ui, page: &Page, nav: &mut Nav, view: &View, now: f64, action: &mut Option<Action>) {
    let settings = &view.settings;
    if !settings.link {
        return;
    }
    let clipboard = clipboard_tip(view);
    let notifications = settings.notifications && !view.notification_access && !settings.hide_notification_tip;
    let screenshots = settings.clipboard && view.notification_access && !view.screenshot_access && !settings.hide_screenshot_tip;
    if clipboard.is_none() && !notifications && !screenshots {
        return;
    }
    ui.add_space(GAP);
    let mut card = Card::begin(ui, page);
    if let Some((title, detail, button)) = clipboard {
        let buttons = [(None, "Not now", Kind::Ghost), (None, button, Kind::Primary)];
        match entry(ui, &mut card, "clipboard-tip", (&icons::CLIPBOARD, false), title, detail, &buttons).1 {
            Some(0) => change(action, |settings| settings.hide_clipboard_tip = true),
            Some(_) if settings.clipboard => access::turn_on(nav, view, now, action),
            Some(_) => {
                change(action, |settings| settings.clipboard = true);
                if !cfg!(feature = "play-distribution") && view.control == Control::Setup {
                    nav.open(Screen::Access, now);
                }
            }
            None => {}
        }
    } else if notifications {
        let detail = "Let PhoneDeskSync read them, and you can answer from your linked PCs.";
        let buttons = [(None, "Not now", Kind::Ghost), (None, "Allow", Kind::Primary)];
        match entry(ui, &mut card, "tip", (&icons::BELL, false), "Get notifications on your PC", detail, &buttons).1 {
            Some(0) => change(action, |settings| settings.hide_notification_tip = true),
            Some(_) => *action = Some(Action::NotificationAccess),
            None => {}
        }
    } else {
        let detail = "Allow the Screenshots folder once. Then take a screenshot and paste it on your PC.";
        let buttons = [(None, "Not now", Kind::Ghost), (None, "Set up", Kind::Primary)];
        match entry(ui, &mut card, "screenshot-tip", (&icons::PHOTO, false), "Copy screenshots to PC", detail, &buttons).1 {
            Some(0) => change(action, |settings| settings.hide_screenshot_tip = true),
            Some(_) => *action = Some(Action::ChooseScreenshots),
            None => {}
        }
    }
    card.end(ui);
}

/// What is left to do before copies go both ways by themselves: a title, a sentence and a button.
fn clipboard_tip(view: &View) -> Option<(&'static str, &'static str, &'static str)> {
    let settings = &view.settings;
    // That the switch went off has a card of its own.
    if !settings.link || settings.pcs.is_empty() || settings.hide_clipboard_tip || view.lost_control() {
        return None;
    }
    match (settings.clipboard, view.control) {
        (false, _) if cfg!(feature = "play-distribution") => Some(("Copy here, paste on your PC", "Copies go to linked PCs when you open PhoneDeskSync, and what you copy on your PC comes here.", "Turn on")),
        (true, _) if cfg!(feature = "play-distribution") => None,
        (false, _) => Some(("Copy here, paste on your PC", "And the other way round. Text and pictures, with the keyboard you already use.", "Turn on")),
        (true, Control::Setup) => {
            let detail = "What you copy on your PC comes here now. To send what you copy here as well, turn on PhoneDeskSync in Android's Accessibility settings, once.";
            Some(("One switch left for your clipboard", detail, "Set up"))
        }
        _ => None,
    }
}

/// How sharing goes: what goes out now, over the frame rate of the last minute, and the button that ends it.
fn live(ui: &mut Ui, page: &Page, view: &View, action: &mut Option<Action>) {
    const STOP: f32 = 48.0;
    let now = view.meter.now();
    let note = if now.is_some() { "Frames a second, over the last minute. A still screen sends few." } else { "Nothing is sent until a PC watches." };
    let note = ui.painter().layout(note.to_string(), theme::regular(13.5), theme::MUTED, page.width - 40.0);
    let graph = if now.is_some() { 14.0 + 56.0 } else { 0.0 };
    let mut card = Card::begin(ui, page);
    let row = card.row(ui, 18.0 + STOP + graph + 12.0 + note.size().y + 18.0);
    let inner = row.shrink2(vec2(20.0, 18.0));

    let look = tall(Kind::Danger, STOP);
    // On a narrow phone the numbers need the room.
    let label = if page.width < 330.0 { "Stop" } else { "Stop sharing" };
    let width = widgets::button_width(ui, label, &look) + 26.0;
    let button = Rect::from_min_size(pos2(row.max.x - 16.0 - width, row.min.y + 16.0), vec2(width, STOP));
    if widgets::button_with(ui, button, Some(&icons::STOP), label, &look, true).clicked() {
        *action = Some(Action::Stop);
    }
    let middle = button.center().y;
    let painter = ui.painter();
    let Some(now) = now else {
        let title = theme::headline(painter, "Sharing", 24.0, theme::TEXT, button.min.x - inner.min.x - 8.0);
        painter.galley(pos2(inner.min.x, middle - title.size().y / 2.0), title, theme::TEXT);
        painter.galley(pos2(inner.min.x, inner.min.y + STOP + 12.0), note, theme::MUTED);
        card.end(ui);
        return;
    };
    let mbps = now.bps as f32 / 1_000_000.0;
    let speed = if mbps < 10.0 { format!("{mbps:.1}") } else { format!("{mbps:.0}") };
    let mut left = inner.min.x;
    for (value, unit) in [(format!("{:.0}", now.fps), "fps"), (speed, "Mbps")] {
        let value = theme::headline(painter, &value, 30.0, theme::TEXT, 120.0);
        let unit = painter.layout_no_wrap(unit.to_string(), theme::medium(13.5), theme::MUTED);
        let (wide, base) = (value.size().x, middle + value.size().y / 2.0);
        painter.galley(pos2(left, middle - value.size().y / 2.0), value, theme::TEXT);
        let next = left + wide + 4.0 + unit.size().x + 14.0;
        painter.galley(pos2(left + wide + 4.0, base - 6.0 - unit.size().y), unit, theme::MUTED);
        left = next;
    }

    let graph = Rect::from_min_size(pos2(inner.min.x, inner.min.y + STOP + 14.0), vec2(inner.width() - 4.0, 56.0));
    let ceiling = view.meter.history.iter().copied().fold(view.settings.fps as f32, f32::max).max(1.0);
    painter.hline(inner.x_range(), graph.max.y, Stroke::new(1.0, theme::high()));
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
    painter.galley(pos2(inner.min.x, graph.max.y + 12.0), note, theme::MUTED);
    card.end(ui);
}

#[cfg(test)]
mod tests {
    use super::super::{Access, Linked, Speaker};
    use super::*;
    use crate::gate::SavedPc;

    fn view(saved: &[&str], linked: &[&str]) -> View {
        let mut view = View { url: Some("http://192.168.1.2:8080".into()), now_ms: 1, ..View::default() };
        let pc = |name: &&str| SavedPc { id: name.to_lowercase(), name: name.to_string(), ..SavedPc::default() };
        view.settings.pcs = saved.iter().map(pc).collect();
        view.linked = linked.iter().map(|name| Linked { id: name.to_lowercase(), name: name.to_string(), plays: true, away: false, remote: false, screen: false, player: None }).collect();
        view
    }

    #[test]
    fn the_headline_says_what_comes_next() {
        let said = |view: &View| {
            let Headline { title, detail, .. } = headline(view);
            (title, detail)
        };
        assert_eq!(said(&view(&[], &[])).0, "Connect your PC");
        assert_eq!(said(&view(&["Desk"], &[])), ("No PC nearby".into(), "Open PhoneDeskSync on Desk and it links by itself.".into()));
        assert_eq!(said(&view(&["Desk", "Sofa"], &["Desk", "Sofa"])), ("2 PCs linked".into(), "Desk and Sofa.".into()));
        let mut view = view(&["Desk"], &["Desk"]);
        assert_eq!(said(&view), ("Desk".into(), "Linked with this phone.".into()));
        view.sharing = true;
        assert_eq!(said(&view).1, "Waiting for a PC to watch.");
        view.viewers = vec!["Desk".into()];
        assert_eq!(said(&view), ("You're live".into(), "Desk is watching.".into()));
        view.url = None;
        assert!(said(&view).1.contains("Wi-Fi"));
        view.sharing = false;
        // Linked through a server, it can be shared all the same.
        view.linked[0].away = true;
        view.sharing = true;
        view.viewers.clear();
        assert_eq!(said(&view).1, "Waiting for a PC to watch.");
        view.sharing = false;
        assert_eq!(said(&view), ("Desk".into(), "Linked over the internet.".into()));
        view.linked.clear();
        assert_eq!(said(&view).0, "No Wi-Fi");
        view.url = Some("http://192.168.1.2:8080".into());
        view.settings.link = false;
        assert_eq!(said(&view).0, "Link is off");
    }

    #[test]
    fn the_sound_tile_offers_what_can_play() {
        let mut view = view(&["Desk", "Sofa"], &["Desk"]);
        assert_eq!(Sound::of(&view), Sound::Ready { id: "desk", name: "Desk" });
        view.linked.push(Linked { id: "sofa".into(), name: "Sofa".into(), plays: true, away: false, remote: false, screen: false, player: None });
        assert_eq!(Sound::of(&view), Sound::Choose);
        view.linked[1].plays = false;
        assert_eq!(Sound::of(&view), Sound::Ready { id: "desk", name: "Desk" });
        view.settings.speaker = false;
        assert_eq!(Sound::of(&view), Sound::Off);
        // One that plays can be stopped, whatever else is true.
        view.speaker = Some(Speaker { id: "desk".into(), name: "Desk".into(), speaking: Speaking::Playing });
        view.settings.link = false;
        assert_eq!(Sound::of(&view).state(), "Playing Desk");
        view.speaker = None;
        assert_eq!(Sound::of(&view), Sound::Unable("Off"));
    }

    #[test]
    fn the_clipboard_is_offered_until_copies_go_both_ways() {
        let title = |view: &View| clipboard_tip(view).map(|(title, ..)| title);
        assert_eq!(title(&view(&[], &[])), None, "no PC to share it with");
        let mut view = view(&["Desk"], &[]);
        assert_eq!(title(&view), Some("Copy here, paste on your PC"));
        view.settings.clipboard = true;
        assert_eq!(title(&view), if cfg!(feature = "play-distribution") { None } else { Some("One switch left for your clipboard") });
        assert_eq!(title(&View { access: Access::Lost, ..view.clone() }), None, "another card says so");
        // The switch is on, whether or not PCs may control the phone.
        for control in [Control::On, Control::Off] {
            assert_eq!(title(&View { control, ..view.clone() }), None);
        }
        view.settings.hide_clipboard_tip = true;
        assert_eq!(title(&view), None, "closed");
    }

    #[test]
    fn a_tile_says_why_it_is_off() {
        let mut view = view(&["Desk"], &["Desk"]);
        view.settings.notifications = true;
        assert_eq!(notifications_state(&view), "Needs your permission");
        view.notification_access = true;
        assert_eq!(notifications_state(&view), "All apps");
        view.settings.clipboard = true;
        assert_eq!(clipboard_state(&view), "Goes when you open PhoneDeskSync");
        view.control = Control::On;
        assert_eq!(clipboard_state(&view), if cfg!(feature = "play-distribution") { "Goes when you open PhoneDeskSync" } else { "Text and pictures" });
        view.settings.link = false;
        assert_eq!((notifications_state(&view).as_str(), clipboard_state(&view)), ("Off", "Off"));
    }

    #[test]
    fn picks_primary_pc_for_monitor_wallpaper() {
        let mut view = view(&["Old", "New"], &["Old"]);
        view.settings.pcs[0].last_seen_at = 10;
        view.settings.pcs[1].last_seen_at = 20;
        assert_eq!(primary_pc(&view), Some("old"));
        view.linked.push(Linked { id: "new".into(), name: "New".into(), plays: true, away: false, remote: false, screen: false, player: None });
        let px = std::sync::Arc::new(egui::ColorImage::filled([1, 1], egui::Color32::WHITE));
        view.pc_wallpapers.insert("new".into(), (1, px));
        assert_eq!(primary_pc(&view), Some("new"));
        view.sharing = true;
        view.viewers = vec!["Old".into()];
        assert_eq!(primary_pc(&view), Some("old"));
        view.linked.clear();
        view.sharing = false;
        assert_eq!(primary_pc(&view), Some("new"));
    }
}
