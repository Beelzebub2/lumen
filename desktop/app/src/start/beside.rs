//! Lumen's phone panel in a window of its own, next to a Start that takes no panels: the one of Smooth ([`super::smooth`]).
//! It shows and does the same as the panel in the Start of Windows. It comes and goes with Start and never takes the
//! keyboard: Start would close then.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::text::{LayoutJob, TextWrapping};
use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, FontId, Galley, Id, Rect, Role, Sense, Stroke, Ui, WidgetInfo};
use lumen_kit::system::Area;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::message::{Act, Phone, Recent, Screen, Speaker, State};
use crate::notes::art::Art;
use crate::notes::cards::{panel, EDGE, MARGIN};
use crate::notes::place;
use crate::scene::{self, looks, WALLPAPER};
use crate::shared::Shared;
use crate::store::Settings;
use crate::sync::link::State as LinkState;
use crate::ui::icons::{self, Icon};
use crate::ui::shell::Shell;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, mix, IconLook, Kind, Look};
use crate::window::parts::{line, Textures};

const WIDTH: f32 = 292.0;
/// It is as tall as Start, but never shorter than this.
const SHORTEST: f32 = 540.0;
/// Between Start and the panel. The window is this much wider than the panel, for its shadow, and takes the clicks there.
const APART: f32 = MARGIN;
/// At the panel's sides.
const SIDE: f32 = 14.0;
/// The room for the phone's picture.
const PICTURE: f32 = 150.0;
const ROW: f32 = 42.0;
const FOOTER: f32 = 56.0;
/// How long it takes to come and to go, in seconds, and how far it moves then.
const COME: f32 = 0.18;
const LEAVE: f32 = 0.12;
const SLIDE: f32 = 10.0;

/// The side of Start that the panel is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// Where a panel of this size goes: on the right of Start or on its left, where it has room within `area`, and first of
/// all on the side it is on already. Like Start, it keeps to the edge of the screen that Start opens from.
fn spot(area: Area, start: Area, size: PhysicalSize<u32>, apart: i32, now: Option<Side>) -> Option<(PhysicalPosition<i32>, Side)> {
    let (width, height) = (size.width as i32, size.height as i32);
    let at = |side| match side {
        Side::Right => start.right + apart,
        Side::Left => start.left - apart - width,
    };
    let fits = |side: &Side| at(*side) >= area.left && at(*side) + width <= area.right;
    let side = now.into_iter().chain([Side::Right, Side::Left]).find(fits)?;
    let low = start.top + start.bottom > area.top + area.bottom;
    let y = if low { start.bottom - height } else { start.top };
    Some((PhysicalPosition::new(at(side), y.min(area.bottom - height).max(area.top)), side))
}

pub struct Beside {
    shared: Arc<Shared>,
    shell: Option<Shell>,
    wallpapers: Textures,
    /// The icons of apps, by their files.
    icons: HashMap<String, Option<Art>>,
    state: State,
    /// The phone the person switched to.
    chosen: Option<String>,
    /// Where Start is while it is open, and how tall it was when it opened: it changes while something is looked for.
    start: Option<Area>,
    tall: i32,
    side: Option<Side>,
    came: Instant,
    leaving: Option<Instant>,
}

impl Beside {
    pub fn new(shared: Arc<Shared>) -> Beside {
        let wallpapers = Textures::new(Arc::clone(&shared));
        Beside {
            shared,
            shell: None,
            wallpapers,
            icons: HashMap::new(),
            state: State::default(),
            chosen: None,
            start: None,
            tall: 0,
            side: None,
            came: Instant::now(),
            leaving: None,
        }
    }

    /// Whether Start is open, and the panel with it if there is room.
    pub fn is_wanted(&self) -> bool {
        self.start.is_some()
    }

    /// Whether the panel is there.
    pub fn is_shown(&self) -> bool {
        self.leaving.is_none() && self.shell.as_ref().is_some_and(|shell| !shell.hidden)
    }

    pub fn owns(&self, id: WindowId) -> bool {
        self.shell.as_ref().is_some_and(|shell| shell.window.id() == id)
    }

    pub fn shell(&mut self) -> Option<&mut Shell> {
        self.shell.as_mut()
    }

    pub fn shells(&self) -> impl Iterator<Item = &Shell> {
        self.shell.iter()
    }

    /// Start opened or is somewhere else now, or it has closed.
    pub fn follow(&mut self, event_loop: &ActiveEventLoop, start: Option<Area>) {
        let Some(at) = start else {
            self.start = None;
            return self.leave();
        };
        if self.start.replace(at).is_none() {
            (self.tall, self.side) = (at.bottom - at.top, None);
        }
        self.settle(event_loop);
    }

    /// What it shows has changed.
    pub fn set(&mut self, state: State) {
        if self.state != state {
            self.state = state;
            self.redraw();
        }
    }

    pub fn redraw(&self) {
        if let Some(shell) = self.shell.as_ref().filter(|shell| !shell.hidden) {
            shell.redraw();
        }
    }

    /// Gives the window its place next to Start, and shows it if it is not there yet. Without room there, it goes.
    fn settle(&mut self, event_loop: &ActiveEventLoop) {
        let Some(start) = self.start else { return };
        let middle = PhysicalPosition::new((start.left + start.right) / 2, (start.top + start.bottom) / 2);
        let Some((area, scale)) = place::display_at(event_loop, middle) else { return };
        let pixels = |points: f32| (points * scale).round() as i32;
        let edge = pixels(EDGE);
        let inside = Area { left: area.left + edge, top: area.top + edge, right: area.right - edge, bottom: area.bottom };
        let height = self.tall.max(pixels(SHORTEST)).min(inside.bottom - inside.top);
        let size = PhysicalSize::new(pixels(WIDTH) as u32, height.max(1) as u32);
        let Some((at, side)) = spot(inside, start, size, pixels(APART), self.side) else { return self.leave() };
        self.side = Some(side);

        let asked = Instant::now();
        if self.shell.is_none() {
            match Shell::floating(event_loop, &self.shared.gpu, "PhoneDeskSync phone panel", self.shared.proxy.clone()) {
                Ok(shell) => self.shell = Some(shell),
                Err(error) => return log::warn!("No panel beside Start: {error}"),
            }
        }
        let Some(shell) = &mut self.shell else { return };
        let margin = if shell.is_see_through() { pixels(MARGIN) } else { 0 };
        let comes = shell.hidden || !shell.is_shown() || self.leaving.is_some();
        // One that was still going comes back from where it was.
        let there = self.leaving.take().map_or(0.0, |since| 1.0 - share(since, LEAVE));
        if comes {
            shell.show();
        }
        shell.place(PhysicalPosition::new(at.x - margin, at.y - margin), PhysicalSize::new(size.width + 2 * margin as u32, size.height + 2 * margin as u32));
        if comes {
            self.came = asked.checked_sub(Duration::from_secs_f32(there * theme::motion(COME))).unwrap_or(asked);
            // A window out of sight gets no paint messages: drawing it here shows it.
            self.run();
            log::debug!("The panel beside Start took {:.1} ms", asked.elapsed().as_secs_f32() * 1000.0);
        }
    }

    fn leave(&mut self) {
        let Some(shell) = self.shell.as_ref().filter(|shell| !shell.hidden) else { return };
        if theme::motion(LEAVE) == 0.0 || !shell.is_see_through() {
            self.hide();
        } else if self.leaving.is_none() {
            self.leaving = Some(Instant::now());
            shell.redraw();
        }
    }

    fn hide(&mut self) {
        self.leaving = None;
        if let Some(shell) = &mut self.shell {
            shell.hide();
        }
        if self.start.is_none() {
            // What phones say is only kept while it can be seen.
            self.state = State::default();
            self.icons.clear();
        }
    }

    /// Handles what happened to its window. Returns what the person did, if anything.
    pub fn on_event(&mut self, event_loop: &ActiveEventLoop, event: &WindowEvent) -> Option<Act> {
        let shell = self.shell.as_mut()?;
        match event {
            WindowEvent::RedrawRequested => {
                if shell.hidden || (self.leaving.is_none() && shell.draw_again(None)) {
                    return None;
                }
                let act = self.run();
                if self.leaving.is_some_and(|since| share(since, LEAVE) >= 1.0) {
                    self.hide();
                }
                return act;
            }
            event => {
                if shell.on_event(event) && !shell.hidden {
                    shell.window.request_redraw();
                }
                if matches!(event, WindowEvent::ScaleFactorChanged { .. }) && self.leaving.is_none() {
                    self.settle(event_loop);
                }
            }
        }
        None
    }

    fn run(&mut self) -> Option<Act> {
        let Beside { shared, shell: Some(shell), wallpapers, icons, state, chosen, side, came, leaving, .. } = self else { return None };
        let settings = shared.store.get();
        let clear = shell.is_see_through();
        let margin = if clear { MARGIN } else { 0.0 };
        let come = if clear { theme::ease_out(share(*came, COME)) } else { 1.0 };
        let left = leaving.map_or(0.0, |since| share(since, LEAVE));
        let away = if *side == Some(Side::Left) { 1.0 } else { -1.0 };
        let mut act = None;
        shell.draw(None, |ui| {
            wallpapers.begin(ui);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let rect = ui.max_rect().shrink(margin).translate(vec2(away * SLIDE * ((1.0 - come) + 0.6 * left), 0.0));
            ui.set_opacity(come * (1.0 - left));
            panel(ui, rect, clear);
            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            inner.set_clip_rect(rect.shrink(1.0));
            if leaving.is_some() {
                inner.disable();
            }
            let mut drawing = Drawing { shared, settings: &settings, wallpapers, icons, state, chosen, act: None };
            drawing.all(&mut inner, rect);
            act = drawing.act.or(act.take());
            if come < 1.0 || leaving.is_some() {
                ui.ctx().request_repaint();
            }
        });
        act
    }
}

/// How far something that takes `seconds` is by now, from 0 to 1.
fn share(since: Instant, seconds: f32) -> f32 {
    let seconds = theme::motion(seconds);
    if seconds == 0.0 { 1.0 } else { (since.elapsed().as_secs_f32() / seconds).min(1.0) }
}

/// The phone to show: the one the person switched to, or else the first.
fn shown(state: &State, chosen: Option<&str>) -> usize {
    chosen.and_then(|id| state.phones.iter().position(|phone| phone.id == id)).unwrap_or(0)
}

/// A row of the panel that does something with the phone.
struct Deed<'a> {
    icon: &'a Icon,
    label: &'a str,
    hint: &'a str,
    /// What it does is going on.
    on: bool,
    enabled: bool,
    act: Act,
}

fn deeds(phone: &Phone) -> [Deed<'static>; 3] {
    let id = || phone.id.clone();
    let (ringing, playing) = (phone.ringing, phone.speaker == Speaker::Playing);
    [
        Deed {
            icon: &icons::PHONE,
            label: if phone.screen == Screen::Open { "Show screen" } else { "Open screen" },
            hint: if phone.screen == Screen::Off && phone.here { "Go live on the phone first" } else { "" },
            on: false,
            enabled: phone.screen != Screen::Off,
            act: Act::Screen(id()),
        },
        Deed {
            icon: &icons::RING,
            label: if ringing { "Stop ringing" } else { "Ring" },
            hint: if ringing { "Ringing at full volume" } else { "" },
            on: ringing,
            enabled: phone.ring || ringing,
            act: Act::SetRing(id(), !ringing),
        },
        Deed {
            icon: &icons::SPEAKER,
            label: if playing { "Stop speaker" } else { "Use as speaker" },
            hint: "",
            on: playing,
            enabled: phone.speaker != Speaker::Unable,
            act: Act::Speaker(id(), !playing),
        },
    ]
}

/// The panel while it is drawn.
struct Drawing<'a> {
    shared: &'a Shared,
    settings: &'a Settings,
    wallpapers: &'a mut Textures,
    icons: &'a mut HashMap<String, Option<Art>>,
    state: &'a State,
    chosen: &'a mut Option<String>,
    act: Option<Act>,
}

impl Drawing<'_> {
    fn all(&mut self, ui: &mut Ui, rect: Rect) {
        let state = self.state;
        let index = shown(state, self.chosen.as_deref());
        let foot = Rect::from_min_max(pos2(rect.min.x, rect.max.y - FOOTER), rect.max);
        let top = match state.phones.get(index) {
            Some(phone) => self.phone(ui, rect, index, phone),
            None => {
                self.nobody(ui, rect);
                foot.min.y
            }
        };
        ui.painter().hline(rect.min.x + 1.0..=rect.max.x - 1.0, foot.min.y, Stroke::new(1.0, hairline()));
        self.footer(ui, foot);
        if let Some(phone) = state.phones.get(index) {
            self.recent(ui, Rect::from_min_max(pos2(rect.min.x, top), pos2(rect.max.x, foot.min.y)), phone);
        }
    }

    fn nobody(&self, ui: &Ui, rect: Rect) {
        let text = "Open PhoneDeskSync here and on the phone, and save this PC there. The phone then shows up here.";
        let middle = pos2(rect.center().x, rect.min.y + 84.0);
        let mark = Rect::from_center_size(middle - vec2(0.0, 32.0), vec2(34.0, 34.0));
        icons::paint(ui.painter(), mark, &icons::PHONE, FAINT, 1.6 * 34.0 / icons::PHONE.view());
        ui.painter().text(middle + vec2(0.0, 12.0), Align2::CENTER_CENTER, "No phone yet", theme::semibold(15.0), TEXT);
        let width = rect.width() - 4.0 * SIDE;
        widgets::paragraph(ui, pos2(rect.min.x + 2.0 * SIDE, middle.y + 32.0), text, theme::regular(12.5), MUTED, width);
    }

    /// The phone and what can be done with it. Returns where that ends.
    fn phone(&mut self, ui: &mut Ui, rect: Rect, index: usize, phone: &Phone) -> f32 {
        let slot = Rect::from_min_size(pos2(rect.min.x + SIDE, rect.min.y + 20.0), vec2(rect.width() - 2.0 * SIDE, PICTURE));
        self.picture(ui, rect, slot, phone);
        self.others(ui, slot, index);

        let middle = rect.center().x;
        let name = line(ui, &phone.name, theme::semibold(15.5), TEXT, slot.width() - 8.0);
        let mut y = slot.max.y + 14.0;
        ui.painter().galley(pos2(middle - name.size().x / 2.0, y), Arc::clone(&name), TEXT);
        y += name.size().y + 3.0;
        y += status(ui, middle, y, phone) + 12.0;

        for deed in deeds(phone) {
            let row = Rect::from_min_size(pos2(rect.min.x + SIDE - 6.0, y), vec2(rect.width() - 2.0 * SIDE + 12.0, ROW));
            if action(ui, Id::unique(("beside", &phone.id, deed.icon as *const Icon as usize)), row, &deed) {
                self.act = Some(deed.act);
            }
            y += ROW;
        }
        y + 4.0
    }

    /// The phone as it looks. A click opens its screen, as the button below does.
    fn picture(&mut self, ui: &mut Ui, within: Rect, slot: Rect, phone: &Phone) {
        let saved = self.settings.phones.get(&phone.id);
        let here = self.shared.links.get(&phone.id).is_some_and(|link| link.state == LinkState::Linked && !link.remote);
        let wallpaper = saved.and_then(|saved| self.wallpapers.wallpaper(ui, &phone.id, saved, here, WALLPAPER));
        let device = looks(saved, &phone.name).with_picture(wallpaper);
        scene::standing(ui, within, slot, &device, if phone.here { 1.0 } else { 0.0 }, 0.0);
        if phone.screen != Screen::Off {
            let place = Rect::from_center_size(slot.center(), vec2(slot.height() / device.aspect(), slot.height()));
            let response = ui.interact(place, Id::unique("beside-picture"), Sense::click());
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.act = Some(Act::Screen(phone.id.clone()));
            }
        }
    }

    /// Goes through the phones, when there is more than one.
    fn others(&mut self, ui: &mut Ui, slot: Rect, index: usize) {
        let count = self.state.phones.len();
        if count < 2 {
            return;
        }
        let place = |x: f32| Rect::from_center_size(pos2(x, slot.center().y), vec2(32.0, 32.0));
        let look = IconLook::toolbar(32.0);
        let before = widgets::icon_button(ui, Id::unique("beside-before"), place(slot.min.x + 16.0), &icons::CHEVRON_LEFT, look, "Previous phone").clicked();
        let after = widgets::icon_button(ui, Id::unique("beside-after"), place(slot.max.x - 16.0), &icons::CHEVRON, look, "Next phone").clicked();
        if before || after {
            let to = (index + if after { 1 } else { count - 1 }) % count;
            *self.chosen = Some(self.state.phones[to].id.clone());
            ui.ctx().request_repaint();
        }
    }

    fn recent(&mut self, ui: &mut Ui, rect: Rect, phone: &Phone) {
        if !phone.here && phone.recent.is_empty() {
            return;
        }
        let left = rect.min.x + SIDE + 6.0;
        ui.painter().hline(rect.min.x + SIDE..=rect.max.x - SIDE, rect.min.y, Stroke::new(1.0, hairline()));
        ui.painter().text(pos2(left, rect.min.y + 20.0), Align2::LEFT_CENTER, "Recent", theme::semibold(12.0), FAINT);
        let list = Rect::from_min_max(pos2(rect.min.x, rect.min.y + 34.0), rect.max);
        if phone.recent.is_empty() {
            ui.painter().text(pos2(left, list.min.y + 12.0), Align2::LEFT_CENTER, "No notifications from this phone", theme::regular(12.5), FAINT);
            return;
        }
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(list));
        inner.spacing_mut().scroll = egui::style::ScrollStyle::floating();
        egui::ScrollArea::vertical().id_salt(("beside-recent", &phone.id)).auto_shrink([false, false]).max_height(list.height()).show(&mut inner, |ui| {
            for entry in &phone.recent {
                if self.entry(ui, rect.width(), &phone.id, entry) {
                    self.act = Some(Act::Notification { phone: phone.id.clone(), key: entry.key.clone() });
                }
            }
            ui.allocate_exact_size(vec2(1.0, 6.0), Sense::hover());
        });
    }

    fn entry(&mut self, ui: &mut Ui, width: f32, phone: &str, entry: &Recent) -> bool {
        const MARK: f32 = 22.0;
        let inset = SIDE + 6.0;
        let room = width - 2.0 * inset - MARK - 12.0;
        let title = line(ui, &entry.title, theme::semibold(12.5), TEXT, room);
        let text = (!entry.text.is_empty()).then(|| lines(ui, &entry.text, theme::regular(12.0), room));
        let tall = title.size().y + text.as_ref().map_or(0.0, |text| 1.0 + text.size().y);
        let (place, _) = ui.allocate_exact_size(vec2(width, tall.max(MARK) + 14.0), Sense::hover());
        if !ui.is_rect_visible(place) {
            return false;
        }
        let ground = place.shrink2(vec2(SIDE - 6.0, 0.0));
        let id = Id::unique(("beside-recent", phone, &entry.key));
        let response = ui.interact(ground, id, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{}. {}. Opens on the phone", entry.title, entry.text)));
        let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
        ui.painter().rect_filled(ground, CornerRadius::same(10), raised().gamma_multiply(hover));

        let mark = Rect::from_min_size(pos2(place.min.x + inset, place.min.y + 8.0), vec2(MARK, MARK));
        let icon = entry.icon.as_ref().and_then(|file| self.icons.entry(file.clone()).or_insert_with(|| Art::read(&std::fs::read(file).ok()?)).as_ref());
        match icon {
            Some(icon) => icon.paint(ui.painter(), mark, 0.0, egui::Color32::WHITE),
            None => icons::paint(ui.painter(), mark.shrink(2.0), &icons::BELL, MUTED, 1.7 * (MARK - 4.0) / icons::BELL.view()),
        }
        let at = pos2(mark.max.x + 12.0, place.min.y + 7.0 + (tall.max(MARK) - tall) / 2.0);
        let below = at + vec2(0.0, title.size().y + 1.0);
        ui.painter().galley(at, title, TEXT);
        if let Some(text) = text {
            ui.painter().galley(below, text, MUTED);
        }
        widgets::focus_ring(ui, &response, ground, 10);
        response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Open on the phone").clicked()
    }

    fn footer(&mut self, ui: &mut Ui, rect: Rect) {
        let look = Look { height: 34.0, radius: 10, min_width: 0.0, ..Look::small(Kind::Ghost) };
        let row = Rect::from_center_size(rect.center(), vec2(rect.width() - 2.0 * SIDE, look.height));
        let gear = Rect::from_min_max(pos2(row.max.x - 34.0, row.min.y), row.max);
        let open = Rect::from_min_max(row.min, pos2(gear.min.x - 8.0, row.max.y));
        if widgets::button_in(ui, open, "Open PhoneDeskSync", &look, true).clicked() {
            self.act = Some(Act::Lumen);
        }
        if widgets::icon_button(ui, Id::unique("beside-settings"), gear, &icons::SETTINGS, IconLook::toolbar(34.0), "PhoneDeskSync settings").clicked() {
            self.act = Some(Act::Settings);
        }
    }
}

/// At most two lines of text.
fn lines(ui: &Ui, text: &str, font: FontId, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.trim().to_string(), font, MUTED, width);
    job.wrap = TextWrapping { max_width: width, max_rows: 2, break_anywhere: false, overflow_character: Some('…') };
    ui.painter().layout_job(job)
}

/// What the phone is doing, and its battery, around `middle`. Returns how tall that is.
fn status(ui: &Ui, middle: f32, y: f32, phone: &Phone) -> f32 {
    let painter = ui.painter();
    let doing = painter.layout_no_wrap(phone.status.clone(), theme::regular(12.5), MUTED);
    let percent = phone.battery.map(|percent| (percent, painter.layout_no_wrap(format!("{percent}%"), theme::medium(12.5), MUTED)));
    let battery = percent.as_ref().map_or(0.0, |(_, text)| 14.0 + 24.0 + 6.0 + text.size().x);
    let height = doing.size().y;
    let mut x = middle - (14.0 + doing.size().x + battery) / 2.0;
    let center = y + height / 2.0;
    painter.circle_filled(pos2(x + 3.5, center), 3.5, if phone.here { AMBER } else { FAINT });
    x += 14.0;
    let end = x + doing.size().x;
    painter.galley(pos2(x, y), doing, MUTED);
    if let Some((percent, text)) = percent {
        let glyph = Rect::from_center_size(pos2(end + 14.0 + 12.0, center), vec2(24.0, 11.0));
        widgets::battery(painter, glyph, percent, phone.charging);
        painter.galley(pos2(glyph.max.x + 6.0, center - text.size().y / 2.0), text, MUTED);
    }
    height
}

/// A row with a sign and a label, ticked while what it does goes on.
fn action(ui: &mut Ui, id: Id, row: Rect, deed: &Deed) -> bool {
    let response = ui.interact(row, id, if deed.enabled { Sense::click() } else { Sense::hover() });
    let spoken = if deed.hint.is_empty() { deed.label.to_string() } else { format!("{}. {}", deed.label, deed.hint) };
    response.widget_info(|| WidgetInfo::selected(Role::Button, deed.enabled, deed.on, &spoken));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), deed.enabled && response.hovered(), theme::motion(0.15));
    let lit = ui.ctx().animate_bool_with_time(id.with("on"), deed.on, theme::motion(0.2));
    let shape = row.shrink2(vec2(0.0, 1.0)).shrink(if response.is_pointer_button_down_on() { 1.0 } else { 0.0 });
    let fade = if deed.enabled { 1.0 } else { 0.45 };
    let painter = ui.painter();
    painter.rect_filled(shape, CornerRadius::same(10), raised().gamma_multiply(hover));
    let sign = Rect::from_center_size(pos2(row.min.x + 21.0, row.center().y), vec2(19.0, 19.0));
    icons::paint(painter, sign, deed.icon, mix(mix(MUTED, TEXT, hover), AMBER, lit).gamma_multiply(fade), 1.8 * 19.0 / deed.icon.view());
    let left = sign.max.x + 13.0;
    let hinted = !deed.hint.is_empty();
    painter.text(pos2(left, row.center().y - if hinted { 8.0 } else { 0.0 }), Align2::LEFT_CENTER, deed.label, theme::medium(13.5), TEXT.gamma_multiply(fade));
    if hinted {
        painter.text(pos2(left, row.center().y + 9.0), Align2::LEFT_CENTER, deed.hint, theme::regular(11.5), MUTED.gamma_multiply(fade.max(0.8)));
    }
    if lit > 0.0 {
        let tick = Rect::from_center_size(pos2(row.max.x - 20.0, row.center().y), vec2(16.0, 16.0));
        icons::paint(painter, tick, &icons::CHECK, AMBER.gamma_multiply(lit), 2.0 * 16.0 / icons::CHECK.view());
    }
    widgets::focus_ring(ui, &response, row, 10);
    let response = if deed.enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response };
    deed.enabled && response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: i32, top: i32, right: i32, bottom: i32) -> Area {
        Area { left, top, right, bottom }
    }

    /// Where the panel's left upper corner goes, on a screen of 2560 by 1440 with a bar at its bottom.
    fn at(start: Area, now: Option<Side>) -> Option<(i32, i32, Side)> {
        let screen = area(12, 12, 2548, 1386);
        spot(screen, start, PhysicalSize::new(300, 600), 10, now).map(|(at, side)| (at.x, at.y, side))
    }

    #[test]
    fn stands_on_the_side_that_has_room() {
        // As Smooth 0.7.2 opens it at its button in the lower left corner.
        assert_eq!(at(area(8, 485, 648, 1370), None), Some((658, 770, Side::Right)));
        assert_eq!(at(area(1912, 485, 2552, 1370), None), Some((1602, 770, Side::Left)));
        // Nothing of Start may be covered.
        assert_eq!(at(area(200, 485, 2400, 1370), None), None);
    }

    #[test]
    fn stays_on_its_side_while_start_changes() {
        // Looking for something makes Start wider.
        let middle = area(960, 485, 1600, 1370);
        assert_eq!(at(middle, None), Some((1610, 770, Side::Right)));
        assert_eq!(at(middle, Some(Side::Left)), Some((650, 770, Side::Left)));
        assert_eq!(at(area(300, 485, 1600, 1370), Some(Side::Left)), Some((1610, 770, Side::Right)));
    }

    #[test]
    fn keeps_to_the_edge_that_start_opens_from() {
        assert_eq!(at(area(8, 62, 648, 500), None), Some((658, 62, Side::Right)));
        // A short Start at the bottom: the panel ends where it ends.
        assert_eq!(at(area(8, 1100, 648, 1370), None), Some((658, 770, Side::Right)));
        // Never past the screen.
        assert_eq!(at(area(8, 700, 648, 1100), None).map(|at| at.1), Some(500));
        assert_eq!(at(area(8, 0, 648, 300), None).map(|at| at.1), Some(12));
    }

    #[test]
    fn a_phone_offers_the_same_as_in_the_start_of_windows() {
        let phone = Phone { id: "a".into(), here: true, ring: true, speaker: Speaker::Playing, ..Phone::default() };
        let [screen, ring, speaker] = deeds(&phone);
        assert_eq!((screen.label, screen.hint, screen.enabled), ("Open screen", "Go live on the phone first", false));
        assert_eq!((ring.enabled, ring.on, ring.act), (true, false, Act::SetRing("a".into(), true)));
        assert_eq!((speaker.label, speaker.on, speaker.act), ("Stop speaker", true, Act::Speaker("a".into(), false)));
        let [screen, ring, speaker] = deeds(&Phone { ringing: true, screen: Screen::Open, ..Phone { id: "a".into(), ..Phone::default() } });
        assert_eq!((screen.label, screen.enabled), ("Show screen", true));
        assert_eq!((ring.label, ring.enabled, ring.act), ("Stop ringing", true, Act::SetRing("a".into(), false)));
        assert!(!speaker.enabled);
    }

    #[test]
    fn a_phone_that_is_gone_makes_way_for_the_first() {
        let state = State { phones: ["a", "b"].map(|id| Phone { id: id.into(), ..Phone::default() }).into() };
        assert_eq!((shown(&state, None), shown(&state, Some("b")), shown(&state, Some("c"))), (0, 1, 0));
    }
}
