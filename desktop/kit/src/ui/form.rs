//! Settings pages: a column of headings, notes and groups of rows (switches, buttons, choices, links to other pages).
//! Each row is a surface of its own, a hair apart from the next, and the group is round where it starts and ends.
//! Lumen's window on the PC and the phone's pages both use them, so they look alike.

use std::sync::Arc;

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Rect, Role, Sense, Shape, TextureId, Ui, WidgetInfo,
};

use super::icons;
use super::theme::{self, *};
use super::widgets::{self, mix, Kind, Look};

/// How large the rows and their controls are.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    heading: f32,
    lede: f32,
    subheading: f32,
    note: f32,
    title: f32,
    detail: f32,
    /// Between a card's edge and what is in it, at the sides, and above and below a row's text together.
    pub side: f32,
    pub above_below: f32,
    pub radius: u8,
    /// Between two rows of a group.
    gap: f32,
    /// The square behind a row's icon, and the icon in it.
    pub tile: f32,
    icon: f32,
    /// A switch's width and height.
    switch: (f32, f32),
    button: f32,
    segments: f32,
    segment: f32,
}

impl Sizes {
    /// For a mouse, on a PC.
    pub const MOUSE: Sizes = Sizes {
        heading: 30.0,
        lede: 14.0,
        subheading: 13.0,
        note: 12.5,
        title: 14.5,
        detail: 12.5,
        side: 16.0,
        above_below: 28.0,
        radius: 16,
        gap: 2.0,
        tile: 32.0,
        icon: 18.0,
        switch: (36.0, 20.0),
        button: 36.0,
        segments: 40.0,
        segment: 13.5,
    };

    /// For a thumb, on a phone.
    pub const TOUCH: Sizes = Sizes {
        heading: 36.0,
        lede: 15.5,
        subheading: 14.5,
        note: 13.0,
        title: 16.0,
        detail: 13.5,
        side: 18.0,
        above_below: 34.0,
        radius: 26,
        gap: 3.0,
        tile: 42.0,
        icon: 22.0,
        switch: (50.0, 30.0),
        button: 42.0,
        segments: 48.0,
        segment: 14.5,
    };

    /// A small button as tall as these rows want it.
    pub fn small(&self, kind: Kind) -> Look {
        let look = Look::small(kind);
        if self.button <= look.height {
            return look;
        }
        Look { height: self.button, radius: 14, font: FontId { size: 14.5, ..look.font }, ..look }
    }
}

/// Where the section's content goes.
pub struct Page {
    pub left: f32,
    pub width: f32,
    pub sizes: Sizes,
}

impl Page {
    pub fn heading(&self, ui: &mut Ui, title: &str, lede: &str) {
        let painter = ui.painter();
        let top = ui.cursor().min.y;
        let title_galley = theme::headlines(painter, title, self.sizes.heading, TEXT, self.width);
        let lede_galley = painter.layout(lede.to_string(), theme::regular(self.sizes.lede), MUTED, self.width);
        let height = title_galley.size().y + if lede.is_empty() { 0.0 } else { 6.0 + lede_galley.size().y };
        let title_height = title_galley.size().y;
        painter.galley(pos2(self.left, top), title_galley, TEXT);
        painter.galley(pos2(self.left, top + title_height + 6.0), lede_galley, MUTED);
        ui.allocate_exact_size(vec2(ui.available_width(), height + 22.0), Sense::hover());
    }

    pub fn subheading(&self, ui: &mut Ui, text: &str) {
        let top = ui.cursor().min.y;
        ui.painter().text(pos2(self.left + 4.0, top), Align2::LEFT_TOP, text, theme::semibold(self.sizes.subheading), MUTED);
        ui.allocate_exact_size(vec2(ui.available_width(), 18.0 + 10.0), Sense::hover());
    }

    pub fn note(&self, ui: &mut Ui, text: &str, color: Color32) {
        ui.add_space(10.0);
        let galley = ui.painter().layout(text.to_string(), theme::regular(self.sizes.note), color, self.width - 8.0);
        let height = galley.size().y;
        ui.painter().galley(pos2(self.left + 4.0, ui.cursor().min.y), galley, color);
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    }

    pub fn space(&self, ui: &mut Ui, height: f32) {
        ui.add_space(height);
    }
}

/// Shows `content` while `open`, unrolling it downwards as it opens and rolling it up as it closes.
pub fn reveal(ui: &mut Ui, id: Id, open: bool, content: impl FnOnce(&mut Ui)) {
    let t = theme::ease(ui.ctx().animate_bool_with_time(id, open, theme::motion(0.24)));
    if t <= 0.0 {
        return;
    }
    let height_id = id.with("height");
    let known: Option<f32> = ui.data(|data| data.get_temp(height_id));
    let area = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), f32::INFINITY));
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(area));
    if t < 1.0 || known.is_none() {
        let shown = Rect::from_min_size(area.min, vec2(area.width(), known.unwrap_or(0.0) * t));
        inner.set_clip_rect(shown.intersect(ui.clip_rect()));
        inner.multiply_opacity(t);
    }
    content(&mut inner);
    let height = inner.min_rect().height();
    if known != Some(height) {
        ui.data_mut(|data| data.insert_temp(height_id, height));
        ui.ctx().request_repaint();
    }
    ui.allocate_exact_size(vec2(area.width(), height * t), Sense::hover());
}

/// A group of rows. Their surfaces are drawn once it ends, when it is known which row is the last.
pub struct Card {
    left: f32,
    width: f32,
    top: f32,
    rows: Vec<Row>,
    sizes: Sizes,
    /// What the next row starts with.
    lead: Option<Lead>,
}

/// A row's place in what is drawn, where it is, and its colour.
struct Row {
    painter: egui::Painter,
    shape: egui::layers::ShapeIdx,
    rect: Rect,
    fill: Color32,
}

/// What a row starts with, before its text.
enum Lead {
    /// An icon on a square, and whether it is lit.
    Icon(&'static icons::Icon, bool),
    /// A picture, such as an app's icon; until there is one, the letter it is known by.
    Picture(Option<TextureId>, char),
}

impl Card {
    pub fn begin(ui: &mut Ui, page: &Page) -> Card {
        Card { left: page.left, width: page.width, top: ui.cursor().min.y, rows: Vec::new(), sizes: page.sizes, lead: None }
    }

    /// Draws the rows' surfaces behind them. Returns where the group is.
    pub fn end(self, ui: &mut Ui) -> Rect {
        const INNER: u8 = 5;
        let last = self.rows.len().saturating_sub(1);
        for (index, row) in self.rows.iter().enumerate() {
            let above = if index == 0 { self.sizes.radius } else { INNER };
            let below = if index == last { self.sizes.radius } else { INNER };
            row.painter.set(row.shape, Shape::rect_filled(row.rect, CornerRadius { nw: above, ne: above, sw: below, se: below }, row.fill));
        }
        Rect::from_min_max(pos2(self.left, self.top), pos2(self.left + self.width, ui.cursor().min.y))
    }

    /// Changes the colour of the row laid out last.
    pub fn fill(&mut self, fill: Color32) {
        if let Some(row) = self.rows.last_mut() {
            row.fill = fill;
        }
    }

    /// Starts the next row with an icon on a square; `lit` when something is going on there.
    pub fn icon(&mut self, icon: &'static icons::Icon, lit: bool) -> &mut Card {
        self.lead = Some(Lead::Icon(icon, lit));
        self
    }

    /// Starts the next row with a square picture, or with `letter` in its place while there is none.
    pub fn picture(&mut self, picture: Option<TextureId>, letter: char) -> &mut Card {
        self.lead = Some(Lead::Picture(picture, letter));
        self
    }

    /// The room the next row's icon takes before its text.
    fn lead(&self) -> f32 {
        if self.lead.is_some() { self.sizes.tile + 12.0 } else { 0.0 }
    }

    /// Lays out a row of `height`, a hair below the row above.
    pub fn row(&mut self, ui: &mut Ui, height: f32) -> Rect {
        if !self.rows.is_empty() {
            ui.add_space(self.sizes.gap);
        }
        let top = ui.cursor().min.y;
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let rect = Rect::from_min_size(pos2(self.left, top), vec2(self.width, height));
        let painter = ui.painter().clone();
        let shape = painter.add(Shape::Noop);
        self.rows.push(Row { painter, shape, rect, fill: SURFACE });
        rect
    }

    /// Lays out a title and detail to the left of `room` pixels kept for a control. Returns the galleys' height.
    pub fn texts(&self, ui: &Ui, title: &str, detail: &str, room: f32, enabled: bool) -> (Arc<egui::Galley>, Arc<egui::Galley>, f32) {
        let width = (self.width - 2.0 * self.sizes.side - self.lead() - room).max(110.0);
        let fade = if enabled { 1.0 } else { 0.45 };
        let title = ui.painter().layout(title.to_string(), theme::semibold(self.sizes.title), TEXT.gamma_multiply(fade), width);
        let detail = ui.painter().layout(detail.to_string(), theme::regular(self.sizes.detail), FAINT.gamma_multiply(fade), width);
        let height = title.size().y + if detail.text().is_empty() { 0.0 } else { 3.0 + detail.size().y };
        (title, detail, height)
    }

    /// Paints what [`Card::texts`] laid out in the middle of `rect`, after the row's icon.
    pub fn paint_texts(&mut self, ui: &Ui, rect: Rect, title: Arc<egui::Galley>, detail: Arc<egui::Galley>, height: f32) {
        let top = rect.center().y - height / 2.0;
        let title_height = title.size().y;
        let left = rect.min.x + self.sizes.side + self.lead();
        let side = self.sizes.tile;
        let tile = Rect::from_min_size(pos2(rect.min.x + self.sizes.side - 2.0, rect.center().y - side / 2.0), vec2(side, side));
        let round = CornerRadius::same((side * 0.36) as u8);
        match self.lead.take() {
            Some(Lead::Icon(icon, lit)) => {
                let (fill, color) = if lit { (AMBER, ON_AMBER) } else { (HIGH, TEXT) };
                ui.painter().rect_filled(tile, round, fill);
                icons::paint(ui.painter(), Rect::from_center_size(tile.center(), vec2(self.sizes.icon, self.sizes.icon)), icon, color, 1.6);
            }
            Some(Lead::Picture(Some(picture), _)) => {
                let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(picture, tile, whole, Color32::WHITE);
            }
            Some(Lead::Picture(None, letter)) => {
                ui.painter().rect_filled(tile, round, HIGH);
                ui.painter().text(tile.center(), Align2::CENTER_CENTER, letter, theme::semibold(self.sizes.title), MUTED);
            }
            None => {}
        }
        ui.painter().galley(pos2(left, top), title, TEXT);
        if !detail.text().is_empty() {
            ui.painter().galley(pos2(left, top + title_height + 3.0), detail, FAINT);
        }
    }

    /// A row with a switch on the right; the whole row toggles it. Returns the new value when it changed.
    pub fn switch(&mut self, ui: &mut Ui, id: &str, title: &str, detail: &str, on: bool, enabled: bool) -> Option<bool> {
        let (wide, tall) = self.sizes.switch;
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, wide + 20.0, enabled);
        let rect = self.row(ui, (height + self.sizes.above_below).max(self.sizes.tile + 26.0));
        let id = Id::unique(("setting", id));
        let response = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
        response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, on, title));
        let hover = ui.ctx().animate_bool_with_time(id.with("hover"), enabled && response.hovered(), theme::motion(0.15));
        self.fill(mix(SURFACE, RAISED, 0.6 * hover));
        self.paint_texts(ui, rect, title_galley, detail_galley, height);
        let t = theme::ease(ui.ctx().animate_bool_with_time(id.with("on"), on, theme::motion(0.25)));
        let track = Rect::from_min_size(pos2(rect.max.x - self.sizes.side - wide, rect.center().y - tall / 2.0), vec2(wide, tall));
        let fade = if enabled { 1.0 } else { 0.4 };
        widgets::switch(ui.painter(), track, t, fade);
        widgets::focus_ring(ui, &response, track, (tall / 2.0) as u8);
        let clicked = enabled && response.clicked();
        if enabled {
            response.on_hover_cursor(CursorIcon::PointingHand);
        }
        clicked.then_some(!on)
    }

    /// A row of plain text.
    pub fn text(&mut self, ui: &mut Ui, title: &str, detail: &str) {
        let (title, detail, height) = self.texts(ui, title, detail, 0.0, true);
        let rect = self.row(ui, height + self.sizes.above_below);
        self.paint_texts(ui, rect, title, detail, height);
    }

    /// A row with a small button on the right. Returns true when it was pressed.
    pub fn button(&mut self, ui: &mut Ui, id: &str, title: &str, detail: &str, label: &str, enabled: bool) -> bool {
        let look = self.sizes.small(Kind::Ghost);
        let width = widgets::button_width(ui, label, &look);
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, width + 20.0, true);
        let rect = self.row(ui, (height + self.sizes.above_below).max(look.height + 26.0));
        self.paint_texts(ui, rect, title_galley, detail_galley, height);
        let button = Rect::from_min_size(pos2(rect.max.x - self.sizes.side + 2.0 - width, rect.center().y - look.height / 2.0), vec2(width, look.height));
        ui.push_id(id, |ui| widgets::button_in(ui, button, label, &look, enabled)).inner.clicked()
    }

    /// A question with Cancel and a red button labelled `yes`. Some(true) when confirmed, Some(false) when cancelled.
    pub fn confirm(&mut self, ui: &mut Ui, title: &str, detail: &str, yes: &str) -> Option<bool> {
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, 0.0, true);
        let danger = self.sizes.small(Kind::Danger);
        let ghost = self.sizes.small(Kind::Ghost);
        let tall = danger.height;
        let rect = self.row(ui, height + self.sizes.above_below + tall + 14.0);
        let text = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + height + self.sizes.above_below));
        self.paint_texts(ui, text, title_galley, detail_galley, height);
        let no = "Cancel";
        let yes_width = widgets::button_width(ui, yes, &danger);
        let no_width = widgets::button_width(ui, no, &ghost);
        let y = rect.max.y - self.sizes.side - tall;
        let yes_rect = Rect::from_min_size(pos2(rect.max.x - self.sizes.side - yes_width, y), vec2(yes_width, tall));
        let no_rect = Rect::from_min_size(pos2(yes_rect.min.x - 8.0 - no_width, y), vec2(no_width, tall));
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
    pub fn link(&mut self, ui: &mut Ui, id: &str, icon: &'static icons::Icon, title: &str, detail: &str) -> bool {
        self.icon(icon, false);
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, 28.0, true);
        let rect = self.row(ui, (height + self.sizes.above_below).max(self.sizes.tile + 32.0));
        let id = Id::unique(("setting", id));
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Link, true, title));
        let pressed = ui.ctx().animate_bool_with_time(id.with("press"), response.is_pointer_button_down_on() || response.hovered(), theme::motion(0.12));
        self.fill(mix(SURFACE, RAISED, 0.8 * pressed));
        self.paint_texts(ui, rect, title_galley, detail_galley, height);
        let chevron = Rect::from_center_size(pos2(rect.max.x - 22.0, rect.center().y), vec2(16.0, 16.0));
        icons::paint(ui.painter(), chevron, &icons::CHEVRON, FAINT, 1.5);
        widgets::focus_ring(ui, &response, rect.shrink(2.0), self.sizes.radius - 2);
        response.clicked()
    }

    /// A row with a title and detail over a segmented choice. Returns the index picked, when it changed.
    pub fn choice(&mut self, ui: &mut Ui, id: &str, title: &str, detail: &str, options: &[&str], current: usize, enabled: bool) -> Option<usize> {
        let (title_galley, detail_galley, height) = self.texts(ui, title, detail, 0.0, enabled);
        let segments = self.sizes.segments;
        let rect = self.row(ui, height + self.sizes.above_below + segments + 14.0);
        let text = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + height + self.sizes.above_below));
        self.paint_texts(ui, text, title_galley, detail_galley, height);
        let bar = Rect::from_min_max(pos2(rect.min.x + self.sizes.side - 2.0, text.max.y - 6.0), pos2(rect.max.x - self.sizes.side + 2.0, text.max.y - 6.0 + segments));
        let fade = if enabled { 1.0 } else { 0.45 };
        let round = (segments * 0.3) as u8;
        ui.painter().rect_filled(bar, CornerRadius::same(round), WELL);
        let count = options.len().max(1) as f32;
        let width = (bar.width() - 6.0) / count;
        let base = Id::unique(("choice", id));
        // The highlight slides to the picked option.
        let at = ui.ctx().animate_value_with_time(base.with("at"), current as f32, theme::motion(0.22));
        let pill = Rect::from_min_size(pos2(bar.min.x + 3.0 + width * at, bar.min.y + 3.0), vec2(width, segments - 6.0));
        ui.painter().rect_filled(pill, CornerRadius::same(round - 3), AMBER.gamma_multiply(fade));
        let mut picked = None;
        for (index, option) in options.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(bar.min.x + 3.0 + width * index as f32, bar.min.y + 3.0), vec2(width, segments - 6.0));
            let response = ui.interact(cell, base.with(index), if enabled { Sense::click() } else { Sense::hover() });
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, index == current, *option));
            // Dark on the highlight while it is there, also as it slides past.
            let color = mix(MUTED, ON_AMBER, 1.0 - (at - index as f32).abs());
            let font = if index == current { theme::semibold(self.sizes.segment) } else { theme::medium(self.sizes.segment) };
            ui.painter().text(cell.center(), Align2::CENTER_CENTER, *option, font, color.gamma_multiply(fade));
            widgets::focus_ring(ui, &response, cell, 9);
            if enabled && response.clicked() && index != current {
                picked = Some(index);
            }
        }
        picked
    }
}
