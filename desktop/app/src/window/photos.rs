//! The phone's photos and videos, the newest first. They stay on the phone: this PC only gets small pictures of them,
//! and the ones the person saves, opens or copies.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Id, Key, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo};
use lumen_link::data::{safe_name, Photo, What};
use lumen_link::message::features;

use super::parts::{self, fill, Clock, Textures, Who};
use super::Request;
use crate::shared::Shared;
use crate::sync::files::{bytes, State};
use crate::system;
use crate::ui::form::Page;
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look};

const GAP: f32 = 6.0;
/// The smallest a photo gets in the grid.
const CELL: f32 = 128.0;
/// How large the picture of an open photo is asked for, at most.
const OPEN_SIDE: u32 = 1600;

pub struct Photos {
    shared: Arc<Shared>,
    textures: Textures,
    /// The phone whose photos show.
    phone: String,
    /// The photo that is open over the page.
    open: Option<Photo>,
    selected: BTreeSet<String>,
}

impl Photos {
    pub fn new(shared: Arc<Shared>) -> Photos {
        Photos { textures: Textures::new(Arc::clone(&shared)), shared, phone: String::new(), open: None, selected: BTreeSet::new() }
    }

    /// The page opens: there may be new photos.
    pub fn enter(&mut self) {
        self.shared.shelf.renew_photos(&self.phone);
    }

    pub fn leave(&mut self) {
        self.open = None;
        self.selected.clear();
        self.textures.clear();
    }

    pub fn page(&mut self, ui: &mut Ui, page: &Page, who: Vec<Who>, chosen: &mut Option<String>, requests: &mut Vec<Request>) {
        self.textures.begin(ui);
        let top = ui.cursor().min.y;
        page.heading(ui, "Photos", "The photos and videos on your phone. Nothing is copied here until you save it.");
        let Some(phone) = parts::choose(ui, page, who, chosen) else { return };
        if self.phone != phone.id {
            self.phone = phone.id.clone();
            self.leave();
            self.shared.shelf.renew_photos(&self.phone);
        }
        if parts::far(ui, page, &icons::PICTURE, &phone) {
            return;
        }
        if !phone.can(features::PHOTOS) {
            let text = format!("On {}, open PhoneDeskSync's settings, then Files and photos, and turn on Photos and videos.", phone.name);
            parts::notice(ui, page, &icons::PICTURE, "The phone does not show its photos", &text, None);
            return;
        }
        let list = self.shared.shelf.photos(&phone.id);
        self.selected.retain(|id| list.items.iter().any(|photo| photo.id == *id));

        let refresh = Rect::from_min_size(pos2(page.left + page.width - 36.0, top), vec2(36.0, 36.0));
        let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: list.loading, dim: false };
        if widgets::icon_button(ui, Id::unique("photos-refresh"), refresh, &icons::REFRESH, look, "Look for new photos").clicked() {
            self.shared.shelf.renew_photos(&phone.id);
            ui.ctx().request_repaint();
        }
        if !self.selected.is_empty() {
            self.selection(ui, page, top, &list.items);
        }

        if let Some(trouble) = &list.trouble {
            if parts::notice(ui, page, &icons::PICTURE, "The photos did not come", trouble, Some("Try again")) {
                self.shared.shelf.renew_photos(&phone.id);
            }
            if list.items.is_empty() {
                return;
            }
        } else if list.items.is_empty() {
            let (title, text) = if list.known { ("No photos yet", "Photos and videos you take on the phone show up here.") } else { ("Looking…", "The phone tells which photos it has.") };
            parts::notice(ui, page, &icons::PICTURE, title, text, None);
            return;
        }

        self.grid(ui, page, &phone, &list.items);
        if list.more {
            let near = ui.cursor().min.y < ui.clip_rect().max.y + 900.0;
            if near && !list.loading && list.trouble.is_none() {
                self.shared.shelf.more_photos(&phone.id);
            }
            page.note(ui, "More…", FAINT);
        }
        let _ = requests;
    }

    /// The buttons for the photos that are picked, beside the page's name.
    fn selection(&mut self, ui: &mut Ui, page: &Page, top: f32, photos: &[Photo]) {
        let label = if self.selected.len() == 1 { "Save 1".to_string() } else { format!("Save {}", self.selected.len()) };
        let look = Look::small(Kind::Primary);
        let width = widgets::button_width(ui, &label, &look);
        let save = Rect::from_min_size(pos2(page.left + page.width - 44.0 - width, top), vec2(width, 36.0));
        if widgets::button_in(ui, save, &label, &look, true).clicked() {
            // In the order they were taken.
            let picked: Vec<&Photo> = photos.iter().rev().filter(|photo| self.selected.contains(&photo.id)).collect();
            save_all(&self.shared, &self.phone, &picked);
            self.selected.clear();
            return;
        }
        let clear = Rect::from_min_size(pos2(save.min.x - 44.0, top), vec2(36.0, 36.0));
        let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: false, dim: false };
        if widgets::icon_button(ui, Id::unique("photos-clear"), clear, &icons::CLOSE, look, "Pick none").clicked() {
            self.selected.clear();
        }
    }

    fn grid(&mut self, ui: &mut Ui, page: &Page, phone: &Who, photos: &[Photo]) {
        let clock = Clock::now();
        let columns = ((page.width + GAP) / (CELL + GAP)).floor().max(2.0);
        let cell = (page.width - GAP * (columns - 1.0)) / columns;
        let columns = columns as usize;
        let mut rest = photos;
        while let Some(first) = rest.first() {
            let count = rest.iter().take_while(|photo| clock.same_day(photo.time, first.time)).count();
            let (day, others) = rest.split_at(count);
            rest = others;
            page.subheading(ui, &clock.day(first.time));
            for row in day.chunks(columns) {
                let top = ui.cursor().min.y;
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), cell + GAP), Sense::hover());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                for (index, photo) in row.iter().enumerate() {
                    let place = Rect::from_min_size(pos2(page.left + (cell + GAP) * index as f32, top), vec2(cell, cell));
                    self.photo(ui, place, phone, photo, &clock);
                }
            }
            page.space(ui, 14.0);
        }
    }

    fn photo(&mut self, ui: &mut Ui, rect: Rect, phone: &Who, photo: &Photo, clock: &Clock) {
        let id = Id::unique(("photo", &phone.id, &photo.id));
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let picked = self.selected.contains(&photo.id);
        let kind = if photo.video.is_some() { "Video" } else { "Photo" };
        let name = format!("{kind} {}, {} {}", photo.name, clock.day(photo.time), clock.time(photo.time));
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, picked, &name));
        let mark = Rect::from_center_size(rect.right_top() + vec2(-17.0, 17.0), vec2(22.0, 22.0));
        let marked = ui.interact(mark.expand(4.0), id.with("pick"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        marked.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, picked, format!("Pick {}", photo.name)));
        let over = response.hovered() || marked.hovered();
        let hover = ui.ctx().animate_bool_with_time(id.with("hover"), over, theme::motion(0.15));

        ui.painter().rect_filled(rect, CornerRadius::same(10), raised());
        let side = if ui.pixels_per_point() * rect.width() > 200.0 { 448 } else { 256 };
        match self.textures.get(ui, &phone.id, What::Thumbnail { id: photo.id.clone(), side }) {
            Some(Some(texture)) => fill(ui, rect, &texture, 10, Color32::from_gray(if picked { 170 } else { 255 })),
            Some(None) => icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(26.0, 26.0)), &icons::PICTURE, FAINT, 1.6),
            None => {}
        }
        let painter = ui.painter();
        if hover > 0.0 {
            painter.rect_stroke(rect, CornerRadius::same(10), Stroke::new(2.0, TEXT.gamma_multiply(0.55 * hover)), StrokeKind::Inside);
        }
        if let Some(video) = photo.video {
            let text = painter.layout_no_wrap(parts::length(video), theme::medium(11.5), TEXT);
            let badge = Rect::from_min_size(pos2(rect.min.x + 6.0, rect.max.y - 26.0), vec2(text.size().x + 28.0, 20.0));
            painter.rect_filled(badge, CornerRadius::same(7), Color32::from_black_alpha(170));
            icons::paint(painter, Rect::from_center_size(pos2(badge.min.x + 12.0, badge.center().y), vec2(12.0, 12.0)), &icons::PLAY, TEXT, 1.6);
            painter.galley(pos2(badge.min.x + 21.0, badge.center().y - text.size().y / 2.0), text, TEXT);
        }
        if picked || over || !self.selected.is_empty() {
            let (fill, edge) = if picked { (AMBER, AMBER) } else { (Color32::from_black_alpha(110), TEXT.gamma_multiply(0.8)) };
            painter.circle(mark.center(), 10.0, fill, Stroke::new(1.5, edge));
            if picked {
                icons::paint(painter, mark.shrink(5.0), &icons::CHECK, ON_AMBER, 2.4);
            }
        }
        widgets::focus_ring(ui, &response, rect, 10);
        let several = ui.input(|input| input.modifiers.command);
        if marked.clicked() || response.clicked() && (several || !self.selected.is_empty()) {
            if !self.selected.remove(&photo.id) {
                self.selected.insert(photo.id.clone());
            }
        } else if response.clicked() {
            self.open = Some(photo.clone());
        }
    }

    /// The open photo, over the whole page.
    pub fn over(&mut self, ui: &mut Ui, area: Rect, requests: &mut Vec<Request>) {
        let Some(photo) = self.open.clone() else { return };
        let photos = self.shared.shelf.photos(&self.phone).items;
        let at = photos.iter().position(|other| other.id == photo.id);
        let (newer, older) = (at.and_then(|at| at.checked_sub(1)).and_then(|at| photos.get(at)), at.and_then(|at| photos.get(at + 1)));
        egui::Area::new(Id::unique("photo-open")).order(egui::Order::Foreground).fixed_pos(area.min).show(ui.ctx(), |ui| {
            let base = Id::unique("open-photo");
            ui.interact(area, base, Sense::click_and_drag());
            ui.painter().rect_filled(area, CornerRadius::ZERO, well());
            let clock = Clock::now();

            // The top line: what it is, and what can be done with it.
            let row = area.min.y + 12.0;
            let mut x = area.max.x - 12.0 - 36.0;
            let icon = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: false, dim: false };
            let mut close = widgets::icon_button(ui, base.with("close"), Rect::from_min_size(pos2(x, row), vec2(36.0, 36.0)), &icons::CLOSE, icon, "Close").clicked();
            let video = photo.video.is_some();
            let name = safe_name(&photo.name);
            let transfer = self.shared.files.list().into_iter().find(|file| file.incoming && file.phone == self.phone && file.name == name);
            let save = match transfer.map(|file| file.state) {
                Some(State::Waiting | State::Going) => "Saving…",
                Some(State::Done) => "Saved",
                _ => "Save",
            };
            let play = if video { "Play" } else { "Open" };
            let acts = [
                (0, &icons::COPY, "Copy", "Copy the picture, to paste it elsewhere", !video),
                (1, if video { &icons::PLAY } else { &icons::SHARE }, play, "Save it and open it on this PC", true),
                (2, &icons::DOWNLOAD, save, "Save it in this PC's downloads", true),
            ];
            let labelled = area.width() > 620.0;
            for (index, icon_shape, label, hint, shown) in acts {
                if !shown {
                    continue;
                }
                let width = if labelled { widgets::action_width(ui, label) } else { 36.0 };
                x -= width + 8.0;
                let rect = Rect::from_min_size(pos2(x, row), vec2(width, 36.0));
                let id = base.with(("act", index));
                let response = if labelled { widgets::action_button(ui, id, rect, icon_shape, label, false, hint) } else { widgets::icon_button(ui, id, rect, icon_shape, icon, hint) };
                if response.clicked() {
                    match index {
                        0 => requests.push(Request::CopyPhoto(self.phone.clone(), photo.id.clone())),
                        1 => self.shared.files.fetch_to_open(&self.phone, (photo.name.clone(), Some(photo.size), What::Photo { id: photo.id.clone() }), &system::downloads_dir()),
                        _ => save_all(&self.shared, &self.phone, &[&photo]),
                    }
                }
            }
            let title = parts::line(ui, &photo.name, theme::semibold(14.0), TEXT, x - area.min.x - 40.0);
            ui.painter().galley(pos2(area.min.x + 20.0, row), title, TEXT);
            let mut about = format!("{}, {} · {} × {} · {}", clock.day(photo.time), clock.time(photo.time), photo.width, photo.height, bytes(photo.size));
            if let Some(video) = photo.video {
                about = format!("{about} · {}", parts::length(video));
            }
            let about = parts::line(ui, &about, theme::regular(12.0), MUTED, x - area.min.x - 40.0);
            ui.painter().galley(pos2(area.min.x + 20.0, row + 19.0), about, MUTED);

            // The picture, as large as fits: the small one until the large one is here.
            let room = Rect::from_min_max(area.min + vec2(16.0, 60.0), area.max - vec2(16.0, 16.0));
            let large = self.textures.get(ui, &self.phone, What::Thumbnail { id: photo.id.clone(), side: OPEN_SIDE });
            let small = [448, 256].into_iter().find_map(|side| self.textures.held(&self.phone, What::Thumbnail { id: photo.id.clone(), side }));
            let size = vec2(photo.width.max(1) as f32, photo.height.max(1) as f32);
            match large.clone().flatten().or(small) {
                Some(texture) => {
                    let size = if photo.width == 0 || photo.height == 0 { texture.resolution_vec2() } else { size };
                    let scale = (room.width() / size.x).min(room.height() / size.y).min(if photo.width == 0 { 4.0 } else { 1.0 });
                    fill(ui, Rect::from_center_size(room.center(), size * scale), &texture, 8, Color32::WHITE);
                }
                None if large.is_some() => {
                    ui.painter().text(room.center(), Align2::CENTER_CENTER, "The phone has no picture of this one.", theme::regular(13.5), MUTED);
                }
                None => {}
            }
            if large.is_none() {
                widgets::scan(ui, Rect::from_min_size(pos2(area.min.x, area.min.y), vec2(area.width(), 2.0)), 1.3, 0.35);
            }

            let mut go = None;
            for (index, (other, left)) in [(newer, true), (older, false)].into_iter().enumerate() {
                let Some(other) = other else { continue };
                let x = if left { area.min.x + 16.0 } else { area.max.x - 16.0 - 40.0 };
                let rect = Rect::from_min_size(pos2(x, room.center().y - 20.0), vec2(40.0, 40.0));
                ui.painter().circle_filled(rect.center(), 20.0, Color32::from_black_alpha(130));
                let look = IconLook { size: 40.0, icon: 20.0, radius: 20, stroke: 1.8, border: false, danger: false, on: false, dim: false };
                let (icon, label) = if left { (&icons::CHEVRON_LEFT, "The newer one") } else { (&icons::CHEVRON, "The older one") };
                let key = if left { Key::ArrowLeft } else { Key::ArrowRight };
                if widgets::icon_button(ui, base.with(("go", index)), rect, icon, look, label).clicked() || ui.input(|input| input.key_pressed(key)) {
                    go = Some(other.clone());
                }
            }
            close |= ui.input(|input| input.key_pressed(Key::Escape));
            if close {
                self.open = None;
            } else if let Some(other) = go {
                self.open = Some(other);
            }
        });
    }
}

fn save_all(shared: &Shared, phone: &str, photos: &[&Photo]) {
    let files = photos.iter().map(|photo| (photo.name.clone(), Some(photo.size), What::Photo { id: photo.id.clone() })).collect();
    shared.files.fetch(phone, files, &system::downloads_dir());
}
