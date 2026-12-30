//! The menu at Lumen's icon: each phone with what can be done with it, what goes on there now, such as music or a
//! download, and its notifications. It opens where the icon is and closes once the person does something else.
//!
//! Where what is behind a window shows through, the window is as tall as the menu may get and the menu grows and shrinks
//! inside it. A window that changes its size upwards would be seen jumping.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Id, Key, Pos2, Rect, Role, Sense, Stroke, Ui, WidgetInfo};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::cards::{panel, EDGE, MARGIN};
use super::face::{Draft, Face, Touch, ROW};
use super::{place, Note};
use crate::events::ToastEvent;
use crate::scene::{looks, SMALL_WALLPAPER};
use crate::shared::Shared;
use crate::start::message::{Phone, Ring, Screen, Speaker};
use crate::store::Settings;
use crate::sync::link::State as LinkState;
use crate::ui::icons::{self, Icon};
use crate::ui::shell::{brand_mark, Shell};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, mix, IconLook, Kind, Look};
use crate::window::parts::Textures;

const WIDTH: f32 = 356.0;
/// The tallest it gets, however large the screen is.
const TALLEST: f32 = 720.0;
const HEADER: f32 = 52.0;
const FOOTER: f32 = 56.0;
const TILE: f32 = 56.0;
/// How long it takes to open, in seconds.
const OPEN: f32 = 0.18;

/// What the menu shows.
#[derive(Default)]
pub struct Contents {
    /// Saved phones, those that can be reached first.
    pub phones: Vec<Phone>,
    /// What goes on on them now.
    pub live: Vec<Note>,
    pub notes: Vec<Note>,
    /// Phone notifications are on in the settings.
    pub notifications: bool,
    /// Notifications are listed but do not pop up.
    pub quiet: bool,
}

/// What the person picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Screen(String),
    Speaker(String, bool),
    Ring(String, bool),
    Note(ToastEvent),
    Clear,
    Quiet(bool),
    Settings,
    Lumen,
    Quit,
}

impl Pick {
    /// Whether the menu has done its work with this. Otherwise it stays, to show what changed.
    pub fn closes(&self) -> bool {
        matches!(self, Pick::Screen(_) | Pick::Settings | Pick::Lumen | Pick::Quit | Pick::Note(ToastEvent::Open { .. }))
    }
}

pub struct Menu {
    shared: Arc<Shared>,
    shell: Option<Shell>,
    wallpapers: Textures,
    contents: Contents,
    /// The notification that shows all of itself.
    unfolded: Option<(String, String)>,
    /// A reply being written, and to which notification.
    draft: Option<(String, String, Draft)>,
    opened: Instant,
    /// Where the icon is.
    icon: PhysicalPosition<i32>,
    /// It hangs below the icon.
    below: bool,
    /// How tall what is in it is, and how tall it may be.
    height: f32,
    room: f32,
}

impl Menu {
    pub fn new(shared: Arc<Shared>) -> Menu {
        let wallpapers = Textures::new(Arc::clone(&shared));
        Menu {
            shared,
            shell: None,
            wallpapers,
            contents: Contents::default(),
            unfolded: None,
            draft: None,
            opened: Instant::now(),
            icon: PhysicalPosition::default(),
            below: false,
            height: 0.0,
            room: TALLEST,
        }
    }

    pub fn is_open(&self) -> bool {
        self.shell.as_ref().is_some_and(|shell| !shell.hidden)
    }

    pub fn shell(&mut self) -> Option<&mut Shell> {
        self.shell.as_mut()
    }

    pub fn shells(&self) -> impl Iterator<Item = &Shell> {
        self.shell.iter()
    }

    pub fn owns(&self, id: WindowId) -> bool {
        self.shell.as_ref().is_some_and(|shell| shell.window.id() == id)
    }

    /// Opens it at the icon, with the keyboard.
    pub fn open(&mut self, event_loop: &ActiveEventLoop, icon: PhysicalPosition<i32>, contents: Contents) -> Result<(), String> {
        let asked = Instant::now();
        if self.shell.is_none() {
            self.shell = Some(Shell::floating(event_loop, &self.shared.gpu, "PhoneDeskSync menu", self.shared.proxy.clone())?);
        }
        let (area, scale) = place::display_at(event_loop, icon).ok_or("no display")?;
        self.room = ((area.bottom - area.top) as f32 / scale - 2.0 * EDGE).min(TALLEST);
        (self.contents, self.icon, self.unfolded, self.draft) = (contents, icon, None, None);
        if let Some(shell) = &mut self.shell {
            shell.hide();
            shell.show();
        }
        // Once to see how tall it is, and then where it goes. A window out of sight gets no paint messages.
        self.run();
        self.settle(event_loop);
        self.opened = Instant::now();
        if let Some(shell) = &mut self.shell {
            shell.take_keyboard();
        }
        self.run();
        log::debug!("The menu took {:.1} ms", asked.elapsed().as_secs_f32() * 1000.0);
        Ok(())
    }

    pub fn close(&mut self) {
        if let Some(shell) = self.shell.as_mut().filter(|shell| !shell.hidden) {
            shell.hide();
        }
        // Pictures are only kept while they can be seen.
        self.contents = Contents::default();
        self.draft = None;
    }

    /// Something it shows has changed.
    pub fn set(&mut self, contents: Contents) {
        self.contents = contents;
        self.redraw();
    }

    pub fn redraw(&self) {
        if let Some(shell) = self.shell.as_ref().filter(|shell| !shell.hidden) {
            shell.redraw();
        }
    }

    /// Gives the window its place and size.
    fn settle(&mut self, event_loop: &ActiveEventLoop) {
        let Some((area, scale)) = place::display_at(event_loop, self.icon) else { return };
        let Some(shell) = &mut self.shell else { return };
        let clear = shell.is_see_through();
        let pixels = |points: f32| (points * scale).round() as i32;
        let margin = if clear { pixels(MARGIN) } else { 0 };
        let height = if clear { self.room } else { self.height.min(self.room) };
        let size = PhysicalSize::new(pixels(WIDTH) as u32, pixels(height) as u32);
        let (at, below) = place::by_icon(area, self.icon, pixels(EDGE), size);
        self.below = below;
        shell.place(PhysicalPosition::new(at.x - margin, at.y - margin), PhysicalSize::new(size.width + 2 * margin as u32, size.height + 2 * margin as u32));
    }

    /// Handles what happened to its window. Returns what the person picked, if anything.
    pub fn on_event(&mut self, event_loop: &ActiveEventLoop, event: &WindowEvent) -> Option<Pick> {
        let shell = self.shell.as_mut()?;
        match event {
            WindowEvent::RedrawRequested => {
                if shell.hidden || shell.draw_again(None) {
                    return None;
                }
                let before = self.height;
                let (pick, done) = self.run();
                if done || pick.as_ref().is_some_and(Pick::closes) {
                    if pick.is_none() {
                        self.close();
                    }
                    return pick;
                }
                if self.height != before {
                    self.settle(event_loop);
                }
                return pick;
            }
            // Something else has the keyboard now. That may also be its own hiding, just before it was opened again.
            WindowEvent::Focused(false) if self.opened.elapsed() > Duration::from_millis(150) => self.close(),
            event => {
                if shell.on_event(event) && !shell.hidden {
                    shell.window.request_redraw();
                }
                if matches!(event, WindowEvent::ScaleFactorChanged { .. }) {
                    self.settle(event_loop);
                }
            }
        }
        None
    }

    /// Draws it once. The second value says that it should close without anything having been picked.
    fn run(&mut self) -> (Option<Pick>, bool) {
        let Menu { shared, shell: Some(shell), wallpapers, contents, unfolded, draft, opened, below, height, room, .. } = self else { return (None, false) };
        let settings = shared.store.get();
        let clear = shell.is_see_through();
        let margin = if clear { MARGIN } else { 0.0 };
        let (below, room, known) = (*below, *room, *height);
        let come = match theme::motion(OPEN) {
            seconds if clear && seconds > 0.0 => theme::ease_out((opened.elapsed().as_secs_f32() / seconds).min(1.0)),
            _ => 1.0,
        };
        let (mut pick, mut close, mut tall) = (None, false, known);
        shell.draw(None, |ui| {
            wallpapers.begin(ui);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            // Follows its contents smoothly while it is open, and starts at the right height.
            let fresh = come < 1.0;
            let wanted = known.min(room);
            let shown = if clear { ui.ctx().animate_value_with_time(Id::unique("menu-height"), wanted, if fresh { 0.0 } else { theme::motion(0.18) }) } else { wanted };
            let rise = 10.0 * (1.0 - come) * if below { -1.0 } else { 1.0 };
            let top = if !clear || below { margin } else { margin + room - shown };
            let rect = Rect::from_min_size(pos2(margin, top + rise), vec2(WIDTH, shown));
            ui.set_opacity(come);
            panel(ui, rect, clear);
            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            inner.set_clip_rect(rect.shrink(1.0));
            let mut drawing = Drawing { shared, settings: &settings, wallpapers, contents, unfolded, draft, pick: None };
            tall = drawing.all(&mut inner, rect, room);
            pick = drawing.pick.or(pick.take());
            if fresh {
                ui.ctx().request_repaint();
            }
            let outside = ui.input(|input| input.pointer.any_pressed() && input.pointer.interact_pos().is_some_and(|at| !rect.contains(at)));
            close |= outside || (drawing.draft.is_none() && ui.input(|input| input.key_pressed(Key::Escape)));
        });
        *height = tall.ceil();
        (pick, close)
    }
}

/// The menu while it is drawn.
struct Drawing<'a> {
    shared: &'a Shared,
    settings: &'a Settings,
    wallpapers: &'a mut Textures,
    contents: &'a Contents,
    unfolded: &'a mut Option<(String, String)>,
    draft: &'a mut Option<(String, String, Draft)>,
    pick: Option<Pick>,
}

impl Drawing<'_> {
    /// Draws everything into `rect` and says how tall it would like to be, at most `room`.
    fn all(&mut self, ui: &mut Ui, rect: Rect, room: f32) -> f32 {
        self.header(ui, Rect::from_min_size(rect.min, vec2(rect.width(), HEADER)));
        self.footer(ui, Rect::from_min_max(pos2(rect.min.x, rect.max.y - FOOTER), rect.max));
        let middle = Rect::from_min_max(pos2(rect.min.x, rect.min.y + HEADER), pos2(rect.max.x, (rect.max.y - FOOTER).max(rect.min.y + HEADER)));
        let line = Stroke::new(1.0, hairline());
        ui.painter().hline(rect.min.x + 1.0..=rect.max.x - 1.0, middle.min.y, line);
        ui.painter().hline(rect.min.x + 1.0..=rect.max.x - 1.0, middle.max.y, line);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(middle));
        // Over the rows rather than next to them, and only while the pointer is there.
        inner.spacing_mut().scroll = egui::style::ScrollStyle::floating();
        let scrolled = egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(middle.height()).show(&mut inner, |ui| {
            ui.set_width(WIDTH);
            self.phones(ui);
            self.live(ui);
            self.notes(ui);
        });
        (HEADER + scrolled.content_size.y + FOOTER).min(room)
    }

    fn header(&mut self, ui: &mut Ui, rect: Rect) {
        let middle = rect.center().y;
        brand_mark(ui, Rect::from_center_size(pos2(rect.min.x + 27.0, middle), vec2(22.0, 22.0)));
        ui.painter().text(pos2(rect.min.x + 47.0, middle), Align2::LEFT_CENTER, "PhoneDeskSync", theme::semibold(15.0), TEXT);
        let place = |index: f32| Rect::from_center_size(pos2(rect.max.x - 27.0 - 36.0 * index, middle), vec2(32.0, 32.0));
        let look = IconLook::toolbar(32.0);
        if widgets::icon_button(ui, Id::unique("menu-settings"), place(0.0), &icons::SETTINGS, look, "Settings").clicked() {
            self.pick = Some(Pick::Settings);
        }
        if self.contents.notifications {
            let quiet = self.contents.quiet;
            let (icon, label) = if quiet { (&icons::BELL_OFF, "Let notifications pop up again") } else { (&icons::BELL, "Only list notifications here for now") };
            if widgets::icon_button(ui, Id::unique("menu-quiet"), place(1.0), icon, IconLook { on: quiet, ..look }, label).clicked() {
                self.pick = Some(Pick::Quiet(!quiet));
            }
        }
    }

    fn footer(&mut self, ui: &mut Ui, rect: Rect) {
        let look = Look { height: 34.0, radius: 10, min_width: 0.0, ..Look::small(Kind::Ghost) };
        let row = Rect::from_center_size(rect.center(), vec2(rect.width() - 24.0, look.height));
        let quit = Rect::from_min_max(pos2(row.max.x - widgets::button_width(ui, "Quit", &look), row.min.y), row.max);
        let open = Rect::from_min_max(row.min, pos2(quit.min.x - 8.0, row.max.y));
        if widgets::button_in(ui, open, "Open PhoneDeskSync", &look, true).clicked() {
            self.pick = Some(Pick::Lumen);
        }
        if widgets::button_in(ui, quit, "Quit", &look, true).clicked() {
            self.pick = Some(Pick::Quit);
        }
    }

    fn phones(&mut self, ui: &mut Ui) {
        let contents = self.contents;
        if contents.phones.is_empty() {
            let row = room(ui, 64.0);
            ui.painter().text(pos2(row.min.x + 16.0, row.min.y + 23.0), Align2::LEFT_CENTER, "No phone linked yet", theme::semibold(14.0), TEXT);
            ui.painter().text(pos2(row.min.x + 16.0, row.min.y + 42.0), Align2::LEFT_CENTER, "Open PhoneDeskSync to add one.", theme::regular(12.5), FAINT);
            return;
        }
        for (index, phone) in contents.phones.iter().enumerate() {
            if index > 0 {
                separator(ui);
            }
            self.phone(ui, phone);
        }
    }

    fn phone(&mut self, ui: &mut Ui, phone: &Phone) {
        let row = room(ui, if phone.here { 72.0 } else { 54.0 });
        let slot = Rect::from_min_size(row.min + vec2(16.0, 9.0), vec2(28.0, row.height() - 18.0));
        // Lit while it is there, as in Lumen's window.
        let saved = self.settings.phones.get(&phone.id);
        let here = self.shared.links.get(&phone.id).is_some_and(|link| link.state == LinkState::Linked && !link.remote);
        let wallpaper = saved.and_then(|saved| self.wallpapers.wallpaper(ui, &phone.id, saved, here, SMALL_WALLPAPER));
        let device = looks(saved, &phone.name).with_picture(wallpaper);
        device.draw(ui.painter(), slot, if phone.here || phone.screen != Screen::Off { 1.0 } else { 0.0 });
        let left = slot.max.x + 14.0;
        let mut right = row.max.x - 16.0;
        if let Some(percent) = phone.battery {
            let text = ui.painter().layout_no_wrap(format!("{percent}%"), theme::medium(12.5), MUTED);
            let glyph = Rect::from_center_size(pos2(right - 12.0, row.center().y), vec2(24.0, 11.0));
            widgets::battery(ui.painter(), glyph, percent, phone.charging);
            right = glyph.min.x - 7.0 - text.size().x;
            ui.painter().galley(pos2(right, row.center().y - text.size().y / 2.0), text, MUTED);
        }
        let color = if phone.here { TEXT } else { MUTED };
        for (text, font, color, y) in [(&phone.name, theme::semibold(14.5), color, -9.0), (&phone.status, theme::regular(12.5), FAINT, 10.0)] {
            let mut job = egui::text::LayoutJob::simple_singleline(text.clone(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width((right - left - 10.0).max(40.0));
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(pos2(left, row.center().y + y - galley.size().y / 2.0), galley, color);
        }
        if !phone.here {
            return;
        }
        let row = room(ui, TILE + 14.0);
        let tiles: [(&Icon, &str, bool, bool, &str, Pick); 3] = [
            (
                &icons::PHONE,
                "Screen",
                phone.screen == Screen::Open,
                phone.screen != Screen::Off,
                if phone.screen == Screen::Off { "Start sharing in PhoneDeskSync on the phone first" } else { "Show its screen" },
                Pick::Screen(phone.id.clone()),
            ),
            (
                &icons::SPEAKER,
                "Speaker",
                phone.speaker == Speaker::Playing,
                phone.speaker != Speaker::Unable,
                "Play this PC's sound on it",
                Pick::Speaker(phone.id.clone(), phone.speaker != Speaker::Playing),
            ),
            (
                &icons::RING,
                if phone.ring == Ring::Ringing { "Ringing" } else { "Ring" },
                phone.ring == Ring::Ringing,
                phone.ring != Ring::Unable,
                if phone.ring == Ring::Ringing { "Click to stop ringing" } else { "Make it ring, to find it" },
                Pick::Ring(phone.id.clone(), phone.ring != Ring::Ringing),
            ),
        ];
        let width = (row.width() - 32.0 - 2.0 * 8.0) / 3.0;
        for (index, (icon, label, on, enabled, hint, pick)) in tiles.into_iter().enumerate() {
            let place = Rect::from_min_size(pos2(row.min.x + 16.0 + (width + 8.0) * index as f32, row.min.y), vec2(width, TILE));
            if tile(ui, Id::unique(("tile", &phone.id, index)), place, icon, label, on, enabled, hint) {
                self.pick = Some(pick);
            }
        }
    }

    fn live(&mut self, ui: &mut Ui) {
        let contents = self.contents;
        if contents.live.is_empty() {
            return;
        }
        separator(ui);
        caption(ui, "Now on your phone");
        for note in &contents.live {
            self.note(ui, note);
        }
        room(ui, 6.0);
    }

    fn notes(&mut self, ui: &mut Ui) {
        let contents = self.contents;
        if !contents.notifications && contents.notes.is_empty() {
            return;
        }
        separator(ui);
        let row = caption(ui, "Notifications");
        if contents.notes.is_empty() {
            let row = room(ui, 36.0);
            ui.painter().text(pos2(row.min.x + 16.0, row.min.y + 10.0), Align2::LEFT_CENTER, "Nothing new", theme::regular(13.0), FAINT);
            return;
        }
        if text_button(ui, Id::unique("menu-clear"), pos2(row.max.x - 16.0, row.center().y + 2.0), "Clear all") {
            self.pick = Some(Pick::Clear);
        }
        for note in &contents.notes {
            self.note(ui, note);
        }
        room(ui, 6.0);
        // "5 min" does not stay true for long.
        ui.ctx().request_repaint_after(Duration::from_secs(30));
    }

    fn note(&mut self, ui: &mut Ui, note: &Note) {
        let open = self.unfolded.as_ref().is_some_and(|(phone, key)| note.is(phone, key));
        let at = ui.cursor().min;
        let face = Face::new(ui, note, &ROW, WIDTH, open);
        let place = room(ui, face.height);
        if !ui.is_rect_visible(place) {
            return;
        }
        let mut draft = self.draft.take_if(|(phone, key, _)| note.is(phone, key)).map(|(_, _, draft)| draft);
        let touch = face.show(ui, at, &mut draft);
        if let Some(draft) = draft {
            *self.draft = Some((note.phone.clone(), note.key.clone(), draft));
        }
        match touch {
            Some(Touch::Unfold) => {
                *self.unfolded = (!open).then(|| (note.phone.clone(), note.key.clone()));
                *self.draft = None;
            }
            Some(Touch::Did(deed)) => self.pick = Some(Pick::Note(note.event(deed))),
            None => {}
        }
    }
}

/// The next row, as wide as the menu.
fn room(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(WIDTH, height), Sense::hover()).0
}

fn separator(ui: &mut Ui) {
    let row = room(ui, 1.0);
    ui.painter().hline(row.min.x + 16.0..=row.max.x - 16.0, row.min.y, Stroke::new(1.0, hairline()));
}

fn caption(ui: &mut Ui, text: &str) -> Rect {
    let row = room(ui, 34.0);
    ui.painter().text(pos2(row.min.x + 16.0, row.center().y + 2.0), Align2::LEFT_CENTER, text, theme::semibold(12.0), FAINT);
    row
}

/// Words to click, ending at `end`.
fn text_button(ui: &mut Ui, id: Id, end: Pos2, label: &str) -> bool {
    let text = ui.painter().layout_no_wrap(label.to_string(), theme::medium(12.0), MUTED);
    let place = Rect::from_min_max(pos2(end.x - text.size().x, end.y - 11.0), pos2(end.x, end.y + 11.0)).expand2(vec2(8.0, 0.0));
    let response = ui.interact(place, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    ui.painter().rect_filled(place, CornerRadius::same(7), raised().gamma_multiply(hover));
    ui.painter().text(place.center(), Align2::CENTER_CENTER, label, theme::medium(12.0), mix(MUTED, TEXT, hover));
    widgets::focus_ring(ui, &response, place, 7);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// A square button with a sign above its name, lit while what it does is on.
#[allow(clippy::too_many_arguments)]
fn tile(ui: &mut Ui, id: Id, place: Rect, icon: &Icon, label: &str, on: bool, enabled: bool, hint: &str) -> bool {
    let response = ui.interact(place, id, if enabled { Sense::click() } else { Sense::hover() });
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, label));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), enabled && response.hovered(), theme::motion(0.15));
    let lit = ui.ctx().animate_bool_with_time(id.with("on"), on, theme::motion(0.2));
    let shape = if response.is_pointer_button_down_on() { place.shrink(1.0) } else { place };
    let fade = if enabled { 1.0 } else { 0.4 };
    let painter = ui.painter();
    painter.rect_filled(shape, CornerRadius::same(12), mix(mix(raised(), high(), hover), mix(AMBER, AMBER_HOVER, hover), lit).gamma_multiply(if enabled { 1.0 } else { 0.6 }));
    let sign = Rect::from_center_size(pos2(shape.center().x, shape.min.y + 20.0), vec2(19.0, 19.0));
    icons::paint(painter, sign, icon, mix(mix(MUTED, TEXT, hover), ON_AMBER, lit).gamma_multiply(fade), 1.8 * 19.0 / icon.view());
    painter.text(pos2(shape.center().x, shape.max.y - 14.0), Align2::CENTER_CENTER, label, theme::medium(12.0), mix(TEXT, ON_AMBER, lit).gamma_multiply(fade));
    widgets::focus_ring(ui, &response, place, 12);
    let clicked = enabled && response.clicked();
    let response = if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response };
    response.on_hover_text(hint);
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_stays_open_for_what_it_shows_itself() {
        let dismissed = ToastEvent::Dismissed { phone: "p".into(), key: "k".into() };
        let opened = ToastEvent::Open { phone: "p".into(), key: "k".into() };
        for stays in [Pick::Ring("p".into(), true), Pick::Ring("p".into(), false), Pick::Speaker("p".into(), true), Pick::Quiet(true), Pick::Clear, Pick::Note(dismissed)] {
            assert!(!stays.closes(), "{stays:?}");
        }
        for closes in [Pick::Screen("p".into()), Pick::Lumen, Pick::Quit, Pick::Note(opened)] {
            assert!(closes.closes(), "{closes:?}");
        }
    }
}
