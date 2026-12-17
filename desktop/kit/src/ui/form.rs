//! Settings pages: a column of headings, notes and rounded cards of rows (switches, buttons, choices, links to
//! other pages). The Windows settings window and the phone's settings both use them, so they look alike.

use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Id, Rect, Role, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo};

use super::icons;
use super::theme::{self, *};
use super::widgets::{self, mix, Kind, Look};

/// Where the section's content goes.
pub struct Page {
    pub left: f32,
    pub width: f32,
}

impl Page {
    pub fn heading(&self, ui: &mut Ui, title: &str, lede: &str) {
        let painter = ui.painter();
        let top = ui.cursor().min.y;
        let title_galley = painter.layout_no_wrap(title.to_string(), theme::semibold(26.0), TEXT);
        let lede_galley = painter.layout(lede.to_string(), theme::regular(13.5), MUTED, self.width);
        let height = title_galley.size().y + 6.0 + lede_galley.size().y;
        let title_height = title_galley.size().y;
        painter.galley(pos2(self.left, top), title_galley, TEXT);
        painter.galley(pos2(self.left, top + title_height + 6.0), lede_galley, MUTED);
        ui.allocate_exact_size(vec2(ui.available_width(), height + 22.0), Sense::hover());
    }

    pub fn subheading(&self, ui: &mut Ui, text: &str) {
        let top = ui.cursor().min.y;
        ui.painter().text(pos2(self.left + 4.0, top), Align2::LEFT_TOP, text, theme::semibold(13.0), FAINT);
        ui.allocate_exact_size(vec2(ui.available_width(), 18.0 + 10.0), Sense::hover());
    }

    pub fn note(&self, ui: &mut Ui, text: &str, color: Color32) {
        ui.add_space(10.0);
        let galley = ui.painter().layout(text.to_string(), theme::regular(12.5), color, self.width - 8.0);
        let height = galley.size().y;
        ui.painter().galley(pos2(self.left + 4.0, ui.cursor().min.y), galley, color);
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    }

    pub fn space(&self, ui: &mut Ui, height: f32) {
        ui.add_space(height);
    }
}

/// A rounded card of rows, drawn behind the rows once they are laid out.
pub struct Card {
    background: egui::layers::ShapeIdx,
    left: f32,
    width: f32,
    top: f32,
    rows: usize,
}

impl Card {
    pub fn begin(ui: &mut Ui, page: &Page) -> Card {
        let background = ui.painter().add(Shape::Noop);
        Card { background, left: page.left, width: page.width, top: ui.cursor().min.y, rows: 0 }
    }

    pub fn end(self, ui: &mut Ui) {
        let rect = Rect::from_min_max(pos2(self.left, self.top), pos2(self.left + self.width, ui.cursor().min.y));
        ui.painter().set(
            self.background,
            Shape::Vec(vec![
                Shape::rect_filled(rect, CornerRadius::same(16), SURFACE),
                Shape::rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, HAIRLINE), StrokeKind::Inside),
            ]),
        );
    }

    /// Lays out a row of `height` and draws the line between it and the row above.
    pub fn row(&mut self, ui: &mut Ui, height: f32) -> Rect {
        let top = ui.cursor().min.y;
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let rect = Rect::from_min_size(pos2(self.left, top), vec2(self.width, height));
        if self.rows > 0 {
            ui.painter().hline(pos2(rect.min.x + 16.0, 0.0).x..=rect.max.x - 16.0, rect.min.y, Stroke::new(1.0, HAIRLINE));
        }
        self.rows += 1;
        rect
    }

    /// Lays out a title and detail to the left of `room` pixels kept for a control. Returns the galleys' height.
    pub fn texts(&self, ui: &Ui, title: &str, detail: &str, room: f32, enabled: bool) -> (Arc<egui::Galley>, Arc<egui::Galley>, f32) {
        let width = (self.width - 32.0 - room).max(120.0);
        let fade = if enabled { 1.0 } else { 0.45 };
        let title = ui.painter().layout(title.to_string(), theme::semibold(14.5), TEXT.gamma_multiply(fade), width);
        let detail = ui.painter().layout(detail.to_string(), theme::regular(12.5), FAINT.gamma_multiply(fade), width);
        let height = title.size().y + if detail.text().is_empty() { 0.0 } else { 3.0 + detail.size().y };
        (title, detail, height)
    }

    pub fn paint_texts(ui: &Ui, rect: Rect, title: Arc<egui::Galley>, detail: Arc<egui::Galley>, height: f32) {
        let top = rect.center().y - height / 2.0;
        let title_height = title.size().y;
        ui.painter().galley(pos2(rect.min.x + 16.0, top), title, TEXT);
        if !detail.text().is_empty() {
            ui.painter().galley(pos2(rect.min.x + 16.0, top + title_height + 3.0), detail, FAINT);
        }
    }

    /// A row with a switch on the right; the whole row toggles it. Returns the new value when it changed.
    pub fn switch(&mut self, ui: &mut Ui, id: &str, title: &str, detail: &str, on: bool, enabled: bool) -> Option<bool> {
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, 36.0 + 24.0, enabled);
        let rect = self.row(ui, (height + 28.0).max(58.0));
        let id = Id::unique(("setting", id));
        let response = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
        response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, on, title));
        let hover = ui.ctx().animate_bool_with_time(id.with("hover"), enabled && response.hovered(), theme::motion(0.15));
        if hover > 0.0 {
            ui.painter().rect_filled(rect.shrink(1.0), CornerRadius::same(15), mix(SURFACE, RAISED, 0.55 * hover));
        }
        Card::paint_texts(ui, rect, title_galley, detail_galley, height);
        let t = theme::ease(ui.ctx().animate_bool_with_time(id.with("on"), on, theme::motion(0.25)));
        let track = Rect::from_min_size(pos2(rect.max.x - 16.0 - 36.0, rect.center().y - 10.0), vec2(36.0, 20.0));
        let fade = if enabled { 1.0 } else { 0.4 };
        let painter = ui.painter();
        painter.rect_filled(track, CornerRadius::same(10), mix(HIGH, AMBER, t).gamma_multiply(fade));
        painter.circle_filled(pos2(track.min.x + 10.0 + 16.0 * t, track.center().y), 7.0, mix(MUTED, ON_AMBER, t).gamma_multiply(fade));
        widgets::focus_ring(ui, &response, track, 10);
        let clicked = enabled && response.clicked();
        if enabled {
            response.on_hover_cursor(CursorIcon::PointingHand);
        }
        clicked.then_some(!on)
    }

    /// A row of plain text.
    pub fn text(&mut self, ui: &mut Ui, title: &str, detail: &str) {
        let (title, detail, height) = self.texts(ui, title, detail, 0.0, true);
        let rect = self.row(ui, height + 28.0);
        Card::paint_texts(ui, rect, title, detail, height);
    }

    /// A row with a small button on the right. Returns true when it was pressed.
    pub fn button(&mut self, ui: &mut Ui, id: &str, title: &str, detail: &str, label: &str, enabled: bool) -> bool {
        let look = Look::small(Kind::Ghost);
        let width = widgets::button_width(ui, label, &look);
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, width + 24.0, true);
        let rect = self.row(ui, (height + 28.0).max(62.0));
        Card::paint_texts(ui, rect, title_galley, detail_galley, height);
        let button = Rect::from_min_size(pos2(rect.max.x - 14.0 - width, rect.center().y - 18.0), vec2(width, 36.0));
        ui.push_id(id, |ui| widgets::button_in(ui, button, label, &look, enabled)).inner.clicked()
    }

    /// A question with Cancel and a red button labelled `yes`. Some(true) when confirmed, Some(false) when cancelled.
    pub fn confirm(&mut self, ui: &mut Ui, title: &str, detail: &str, yes: &str) -> Option<bool> {
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, 0.0, true);
        let rect = self.row(ui, height + 28.0 + 50.0);
        let text = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + height + 28.0));
        Card::paint_texts(ui, text, title_galley, detail_galley, height);
        let danger = Look::small(Kind::Danger);
        let ghost = Look::small(Kind::Ghost);
        let no = "Cancel";
        let yes_width = widgets::button_width(ui, yes, &danger);
        let no_width = widgets::button_width(ui, no, &ghost);
        let y = rect.max.y - 16.0 - 36.0;
        let yes_rect = Rect::from_min_size(pos2(rect.max.x - 16.0 - yes_width, y), vec2(yes_width, 36.0));
        let no_rect = Rect::from_min_size(pos2(yes_rect.min.x - 8.0 - no_width, y), vec2(no_width, 36.0));
        if widgets::button_in(ui, no_rect, no, &ghost, true).clicked() {
            return Some(false);
        }
        widgets::button_in(ui, yes_rect, yes, &danger, true).clicked().then_some(true)
    }

    /// A row with a volume slider.
    pub fn slider(&mut self, ui: &mut Ui, id: &str, title: &str, value: &mut f32, enabled: bool) -> bool {
        let rect = self.row(ui, 58.0);
        let fade = if enabled { 1.0 } else { 0.45 };
        ui.painter().text(pos2(rect.min.x + 16.0, rect.center().y), Align2::LEFT_CENTER, title, theme::semibold(14.5), TEXT.gamma_multiply(fade));
        ui.painter().text(
            pos2(rect.max.x - 16.0, rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{}%", (*value * 100.0).round()),
            theme::medium(13.0),
            MUTED.gamma_multiply(fade),
        );
        let track = Rect::from_min_max(pos2(rect.min.x + 120.0, rect.center().y - 12.0), pos2(rect.max.x - 64.0, rect.center().y + 12.0));
        if !enabled {
            ui.painter().rect_filled(Rect::from_center_size(track.center(), vec2(track.width() - 14.0, 4.0)), CornerRadius::same(2), HIGH);
            return false;
        }
        let before = *value;
        widgets::slider(ui, Id::unique(("setting", id)), track, value, title);
        (*value - before).abs() > f32::EPSILON
    }
}

impl Card {
    /// A row that opens another page: an icon, a title and detail, and a chevron. Returns true when tapped.
    pub fn link(&mut self, ui: &mut Ui, id: &str, icon: &icons::Icon, title: &str, detail: &str) -> bool {
        let lead = 44.0;
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, lead + 28.0, true);
        let rect = self.row(ui, (height + 28.0).max(64.0));
        let id = Id::unique(("setting", id));
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Link, true, title));
        let pressed = ui.ctx().animate_bool_with_time(id.with("press"), response.is_pointer_button_down_on() || response.hovered(), theme::motion(0.12));
        if pressed > 0.0 {
            ui.painter().rect_filled(rect.shrink(1.0), CornerRadius::same(15), mix(SURFACE, RAISED, 0.7 * pressed));
        }
        let glyph = Rect::from_min_size(pos2(rect.min.x + 14.0, rect.center().y - 16.0), vec2(32.0, 32.0));
        ui.painter().rect_filled(glyph, CornerRadius::same(10), RAISED);
        icons::paint(ui.painter(), Rect::from_center_size(glyph.center(), vec2(18.0, 18.0)), icon, AMBER, 1.5);
        let shifted = Rect::from_min_max(pos2(rect.min.x + lead, rect.min.y), rect.max);
        Card::paint_texts(ui, shifted, title_galley, detail_galley, height);
        let chevron = Rect::from_center_size(pos2(rect.max.x - 22.0, rect.center().y), vec2(16.0, 16.0));
        icons::paint(ui.painter(), chevron, &icons::CHEVRON, FAINT, 1.5);
        widgets::focus_ring(ui, &response, rect.shrink(2.0), 14);
        response.clicked()
    }

    /// A row with a title and detail over a segmented choice. Returns the index picked, when it changed.
    pub fn choice(&mut self, ui: &mut Ui, id: &str, title: &str, detail: &str, options: &[&str], current: usize, enabled: bool) -> Option<usize> {
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, 0.0, enabled);
        let segments = 40.0;
        let rect = self.row(ui, height + 28.0 + segments + 14.0);
        let text = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + height + 28.0));
        Card::paint_texts(ui, text, title_galley, detail_galley, height);
        let bar = Rect::from_min_max(pos2(rect.min.x + 14.0, text.max.y - 6.0), pos2(rect.max.x - 14.0, text.max.y - 6.0 + segments));
        let fade = if enabled { 1.0 } else { 0.45 };
        ui.painter().rect_filled(bar, CornerRadius::same(12), WELL);
        ui.painter().rect_stroke(bar, CornerRadius::same(12), Stroke::new(1.0, HAIRLINE), StrokeKind::Inside);
        let count = options.len().max(1) as f32;
        let width = (bar.width() - 6.0) / count;
        let base = Id::unique(("choice", id));
        // The highlight slides to the picked option.
        let at = ui.ctx().animate_value_with_time(base.with("at"), current as f32, theme::motion(0.22));
        let pill = Rect::from_min_size(pos2(bar.min.x + 3.0 + width * at, bar.min.y + 3.0), vec2(width, segments - 6.0));
        ui.painter().rect_filled(pill, CornerRadius::same(9), HIGH.gamma_multiply(fade));
        let mut picked = None;
        for (index, option) in options.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(bar.min.x + 3.0 + width * index as f32, bar.min.y + 3.0), vec2(width, segments - 6.0));
            let response = ui.interact(cell, base.with(index), if enabled { Sense::click() } else { Sense::hover() });
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, index == current, *option));
            let color = if index == current { TEXT } else { MUTED };
            let font = if index == current { theme::semibold(13.5) } else { theme::medium(13.5) };
            ui.painter().text(cell.center(), Align2::CENTER_CENTER, *option, font, color.gamma_multiply(fade));
            widgets::focus_ring(ui, &response, cell, 9);
            if enabled && response.clicked() && index != current {
                picked = Some(index);
            }
        }
        picked
    }
}
