//! Lumen's controls: amber primary buttons, quiet buttons a tone lighter than what they stand on, icon buttons, a
//! switch, a tick box and the tiles that stand for what a phone and a PC share. Each shows a visible amber ring while
//! it has keyboard focus.

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, EventFilter, FontId, Id, Key, Mesh, Painter, Pos2, Rect,
    Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
};

use super::icons::{self, Icon};
use super::pulse;
use super::theme::{self, *};

/// How strong text that matters less is on a coloured ground, where [`MUTED`] would look dirty.
pub const QUIET: f32 = 0.82;

/// What stands on a coloured ground, such as a phone's [sky](super::sky), lets it through.
pub fn glass(strength: f32) -> Color32 {
    Color32::from_white_alpha((strength * 255.0).round() as u8)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    /// A quiet button.
    Ghost,
    /// A quiet button on a coloured ground.
    Glass,
    /// A primary button for something that removes, such as Uninstall.
    Danger,
}

/// Size and shape of a text button.
#[derive(Clone)]
pub struct Look {
    pub kind: Kind,
    pub height: f32,
    pub radius: u8,
    pub font: FontId,
    pub padding: f32,
    pub min_width: f32,
}

impl Look {
    /// The full-width buttons of the PIN and status cards.
    pub fn large(kind: Kind) -> Look {
        let quiet = matches!(kind, Kind::Ghost | Kind::Glass);
        let font = if quiet { theme::medium(14.5) } else { theme::semibold(15.0) };
        Look { kind, height: if quiet { 46.0 } else { 50.0 }, radius: 14, font, padding: 18.0, min_width: 0.0 }
    }

    /// The buttons in the phone list and footer.
    pub fn small(kind: Kind) -> Look {
        let quiet = matches!(kind, Kind::Ghost | Kind::Glass);
        let font = if quiet { theme::medium(13.5) } else { theme::semibold(13.5) };
        Look { kind, height: 36.0, radius: 11, font, padding: 16.0, min_width: 72.0 }
    }
}

/// How wide a button with this label wants to be.
pub fn button_width(ui: &Ui, label: &str, look: &Look) -> f32 {
    let galley = ui.painter().layout_no_wrap(label.to_string(), look.font.clone(), TEXT);
    (galley.size().x + look.padding * 2.0).max(look.min_width).ceil()
}

/// A text button that sizes itself, placed by the current layout.
pub fn button(ui: &mut Ui, label: &str, look: &Look, enabled: bool) -> Response {
    let width = button_width(ui, label, look);
    let (rect, _) = ui.allocate_exact_size(vec2(width, look.height), Sense::hover());
    button_in(ui, rect, label, look, enabled)
}

/// A text button filling `rect`.
pub fn button_in(ui: &mut Ui, rect: Rect, label: &str, look: &Look, enabled: bool) -> Response {
    button_with(ui, rect, None, label, look, enabled)
}

/// A button filling `rect`, with an icon before its label.
pub fn button_with(ui: &mut Ui, rect: Rect, icon: Option<&Icon>, label: &str, look: &Look, enabled: bool) -> Response {
    let id = ui.next_auto_id().with(label);
    button_named(ui, id, rect, icon, label, look, enabled)
}

/// The same with an id of its own, for a button that stays the same one while its label changes.
pub fn button_named(ui: &mut Ui, id: Id, rect: Rect, icon: Option<&Icon>, label: &str, look: &Look, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else if ui.memory(|memory| memory.has_focus(id)) {
        // Pressed with the keyboard and resting now: the focus stays here until it can be pressed again.
        Sense::focusable_noninteractive()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), enabled && response.hovered(), theme::motion(0.2));
    let pressed = enabled && response.is_pointer_button_down_on();
    let rect = if pressed { shrink(rect, if look.kind == Kind::Primary { 0.98 } else { 0.97 }) } else { rect };
    let radius = CornerRadius::same(look.radius);
    let painter = ui.painter();
    let color = match look.kind {
        Kind::Primary => {
            let fill = mix(AMBER, AMBER_HOVER, hover);
            let fill = if enabled { fill } else { fill.gamma_multiply(0.38) };
            painter.rect_filled(rect, radius, fill);
            if enabled { ON_AMBER } else { ON_AMBER.gamma_multiply(0.6) }
        }
        Kind::Danger => {
            let fill = mix(DANGER, DANGER_HOVER, hover);
            let fill = if enabled { fill } else { fill.gamma_multiply(0.45) };
            painter.rect_filled(rect, radius, fill);
            if enabled { ON_DANGER } else { ON_DANGER.gamma_multiply(0.6) }
        }
        Kind::Ghost => {
            painter.rect_filled(rect, radius, mix(raised(), high(), hover.max(if pressed { 1.0 } else { 0.0 })).gamma_multiply(if enabled { 1.0 } else { 0.6 }));
            if enabled { TEXT } else { TEXT.gamma_multiply(0.45) }
        }
        Kind::Glass => {
            painter.rect_filled(rect, radius, glass(0.13 + 0.07 * hover));
            if enabled { TEXT } else { TEXT.gamma_multiply(0.5) }
        }
    };
    let galley = painter.layout_no_wrap(label.to_string(), look.font.clone(), color);
    let side = (look.font.size * 1.35).round();
    let lead = if icon.is_some() { side + 9.0 } else { 0.0 };
    let left = rect.center().x - (lead + galley.size().x) / 2.0;
    if let Some(icon) = icon {
        let mark = Rect::from_center_size(pos2(left + side / 2.0, rect.center().y), vec2(side, side));
        icons::paint(painter, mark, icon, color, 1.8 * side / icon.view());
    }
    painter.galley(pos2(left + lead, rect.center().y - galley.size().y / 2.0), galley, color);
    focus_ring(ui, &response, rect, look.radius);
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Size and colours of an icon button.
#[derive(Clone, Copy)]
pub struct IconLook {
    pub size: f32,
    pub icon: f32,
    pub radius: u8,
    pub stroke: f32,
    /// A ground of its own while it rests, as on the search button above the phones.
    pub border: bool,
    pub danger: bool,
    /// Lit, for a button that toggles something on.
    pub on: bool,
    /// Faint until hovered, for something switched off (muted sound).
    pub dim: bool,
}

impl IconLook {
    pub fn toolbar(size: f32) -> IconLook {
        IconLook { size, icon: if size < 36.0 { 18.0 } else { 20.0 }, radius: 10, stroke: 1.8, border: false, danger: false, on: false, dim: false }
    }

    pub fn title(width: f32) -> IconLook {
        IconLook { size: width, icon: 16.0, radius: 8, stroke: 1.5, border: false, danger: false, on: false, dim: false }
    }
}

pub fn icon_button(ui: &mut Ui, id: Id, rect: Rect, icon: &Icon, look: IconLook, label: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    let pressed = response.is_pointer_button_down_on();
    let shape = if pressed { shrink(rect, 0.92) } else { rect };
    let radius = CornerRadius::same(look.radius);
    let painter = ui.painter();
    let (fill, color) = if look.danger {
        (Color32::from_rgba_unmultiplied(240, 124, 112, 36), mix(MUTED, DANGER, hover))
    } else if look.on {
        (high(), AMBER)
    } else if look.dim {
        (raised(), mix(FAINT, TEXT, hover))
    } else {
        (raised(), mix(MUTED, TEXT, hover))
    };
    let fill = match (look.on, look.border) {
        (true, _) => fill,
        (_, true) => mix(raised(), high(), hover),
        _ => fill.gamma_multiply(hover),
    };
    painter.rect_filled(shape, radius, fill);
    let icon_rect = Rect::from_center_size(shape.center(), vec2(look.icon, look.icon));
    icons::paint(painter, icon_rect, icon, color, look.stroke * look.icon / icon.view());
    focus_ring(ui, &response, rect, look.radius);
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label)
}

/// How wide an [`action_button`] with this label wants to be.
pub fn action_width(ui: &Ui, label: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(label.to_string(), theme::medium(13.5), TEXT);
    (13.0 + 18.0 + 8.0 + galley.size().x + 15.0).ceil()
}

/// A quiet button with an icon before its label, for a coloured ground; amber while `on`.
pub fn action_button(ui: &mut Ui, id: Id, rect: Rect, icon: &Icon, label: &str, on: bool, hint: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    let lit = ui.ctx().animate_bool_with_time(id.with("on"), on, theme::motion(0.2));
    let shape = if response.is_pointer_button_down_on() { shrink(rect, 0.97) } else { rect };
    let painter = ui.painter();
    painter.rect_filled(shape, CornerRadius::same(11), mix(glass(0.13 + 0.07 * hover), mix(AMBER, AMBER_HOVER, hover), lit));
    let color = mix(TEXT, ON_AMBER, lit);
    let mark = Rect::from_center_size(pos2(shape.min.x + 13.0 + 9.0, shape.center().y), vec2(18.0, 18.0));
    icons::paint(painter, mark, icon, color, 1.8 * 18.0 / icon.view());
    painter.text(pos2(mark.max.x + 8.0, shape.center().y), Align2::LEFT_CENTER, label, theme::medium(13.5), color);
    focus_ring(ui, &response, rect, 11);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if hint.is_empty() {
        response
    } else {
        response.on_hover_text(hint)
    }
}

/// A switch filling `track`. `t` is how far on it is, `fade` how strong it is drawn.
pub fn switch(painter: &Painter, track: Rect, t: f32, fade: f32) {
    let (wide, tall) = (track.width(), track.height());
    painter.rect_filled(track, CornerRadius::same((tall / 2.0) as u8), mix(high(), AMBER, t).gamma_multiply(fade));
    // The knob grows as it goes over.
    let knob = pos2(track.min.x + tall / 2.0 + (wide - tall) * t, track.center().y);
    painter.circle_filled(knob, tall * (0.3 + 0.07 * t), mix(MUTED, ON_AMBER, t).gamma_multiply(fade));
}

/// What a [`tile`] has in its upper corner.
#[derive(Clone, Copy)]
pub enum Corner {
    Nothing,
    /// A switch, and whether it is on.
    Switch(bool),
    /// What pressing the tile does.
    Mark(&'static Icon),
}

/// What was pressed on a [`tile`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    /// The tile itself.
    Tile,
    /// The switch in its corner.
    Switch,
}

/// One thing a phone and a PC share: what it is, how it is doing, and a switch or what pressing it does.
pub struct Tile<'a> {
    pub icon: &'static Icon,
    pub title: &'a str,
    pub state: &'a str,
    pub corner: Corner,
    /// It is on: the tile is warm, and its icon amber.
    pub on: bool,
    /// The one thing to do now: the whole tile is amber.
    pub primary: bool,
    pub enabled: bool,
    /// Drawn for a thumb rather than a mouse.
    pub touch: bool,
}

/// How tall a tile is.
pub fn tile_height(touch: bool) -> f32 {
    if touch { 136.0 } else { 118.0 }
}

pub fn tile(ui: &mut Ui, id: Id, rect: Rect, tile: &Tile) -> Option<Pressed> {
    let (pad, badge, icon, radius, title, state) = if tile.touch { (16.0, 44.0, 23.0, 26, 16.5, 13.5) } else { (15.0, 36.0, 19.0, 18, 14.5, 12.5) };
    let sense = if tile.enabled { Sense::click() } else { Sense::hover() };
    let response = ui.interact(rect, id, sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, tile.enabled, format!("{}: {}", tile.title, tile.state)));
    let ctx = ui.ctx().clone();
    let on = theme::ease(ctx.animate_bool_with_time(id.with("on"), tile.on, theme::motion(0.3)));
    let first = theme::ease(ctx.animate_bool_with_time(id.with("primary"), tile.primary, theme::motion(0.3)));
    let hover = ctx.animate_bool_with_time(id.with("hover"), tile.enabled && response.hovered(), theme::motion(0.15));
    let pressed = tile.enabled && response.is_pointer_button_down_on();
    let fade = if tile.enabled { 1.0 } else { 0.5 };
    let shape = if pressed { shrink(rect, 0.98) } else { rect };
    let painter = ui.painter();
    let ground = mix(mix(surface(), warm(), on), mix(raised(), mix(warm(), AMBER, 0.12), on), hover);
    painter.rect_filled(shape, CornerRadius::same(radius), mix(ground, mix(AMBER, AMBER_HOVER, hover), first));

    let mark = Rect::from_min_size(shape.min + vec2(pad, pad), vec2(badge, badge));
    painter.circle_filled(mark.center(), badge / 2.0, mix(mix(high(), AMBER, on), ON_AMBER, first).gamma_multiply(fade));
    let color = mix(mix(TEXT, ON_AMBER, on), AMBER, first);
    icons::paint(painter, Rect::from_center_size(mark.center(), vec2(icon, icon)), tile.icon, color.gamma_multiply(fade), 1.7 * icon / 24.0);

    let width = shape.width() - 2.0 * pad;
    let short = |text: &str, font: FontId, color: Color32, rows: usize| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width);
        job.wrap.max_rows = rows;
        painter.layout_job(job)
    };
    // What a resting tile says stays readable: it tells why it rests.
    let said = mix(mix(MUTED, TEXT, 0.35 * on), mix(ON_AMBER, AMBER, 0.2), first).gamma_multiply(fade.max(0.85));
    let said = short(tile.state, theme::regular(state), said, 2);
    let name = short(tile.title, theme::semibold(title), mix(TEXT, ON_AMBER, first).gamma_multiply(fade), 1);
    let bottom = shape.max.y - pad + 1.0;
    let top = bottom - said.size().y;
    let name_at = pos2(shape.min.x + pad, top - 2.0 - name.size().y);
    painter.galley(pos2(shape.min.x + pad, top), said, MUTED);
    painter.galley(name_at, name, TEXT);
    focus_ring(ui, &response, rect, radius);

    let mut result = None;
    match tile.corner {
        Corner::Nothing => {}
        Corner::Mark(icon) => {
            let at = Rect::from_center_size(pos2(shape.max.x - pad - badge * 0.3, mark.center().y), vec2(badge, badge) * 0.5);
            icons::paint(ui.painter(), at, icon, mix(mix(MUTED, AMBER, on), ON_AMBER, first).gamma_multiply(fade), 1.7 * at.width() / icon.view());
        }
        Corner::Switch(value) => {
            let size = if tile.touch { vec2(50.0, 30.0) } else { vec2(36.0, 20.0) };
            let track = Rect::from_center_size(pos2(shape.max.x - pad - size.x / 2.0, mark.center().y), size);
            let id = id.with("switch");
            // Larger than it looks, so a thumb finds it.
            let reach = if tile.touch { track.expand2(vec2(10.0, 12.0)) } else { track.expand(8.0) };
            let response = ui.interact(reach, id, sense);
            response.widget_info(|| WidgetInfo::selected(Role::Switch, tile.enabled, value, tile.title));
            let t = theme::ease(ctx.animate_bool_with_time(id.with("on"), value, theme::motion(0.25)));
            switch(ui.painter(), track, t, if tile.enabled { 1.0 } else { 0.4 });
            focus_ring(ui, &response, track, (size.y / 2.0) as u8);
            if tile.enabled && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                result = Some(Pressed::Switch);
            }
        }
    }
    if tile.enabled && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        result = result.or(Some(Pressed::Tile));
    }
    result
}

/// A few choices side by side in `bar`, one of them picked. Returns the one picked now, when it changed.
pub fn segments(ui: &mut Ui, id: Id, bar: Rect, options: &[&str], current: usize, size: f32, enabled: bool) -> Option<usize> {
    const INSET: f32 = 3.0;
    let fade = if enabled { 1.0 } else { 0.45 };
    let round = (bar.height() * 0.3) as u8;
    ui.painter().rect(bar, CornerRadius::same(round), well(), Stroke::new(1.0, edge()), StrokeKind::Inside);
    let cell = vec2((bar.width() - 2.0 * INSET) / options.len().max(1) as f32, bar.height() - 2.0 * INSET);
    let place = |at: f32| Rect::from_min_size(bar.min + vec2(INSET + cell.x * at, INSET), cell);
    // The highlight slides to the picked option.
    let at = ui.ctx().animate_value_with_time(id.with("at"), current as f32, theme::motion(0.22));
    ui.painter().rect_filled(place(at), CornerRadius::same(round - INSET as u8), AMBER.gamma_multiply(fade));
    let mut picked = None;
    for (index, option) in options.iter().enumerate() {
        let cell = place(index as f32);
        let response = ui.interact(cell, id.with(index), if enabled { Sense::click() } else { Sense::hover() });
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, index == current, *option));
        // Dark on the highlight while it is there, also as it slides past.
        let color = mix(MUTED, ON_AMBER, 1.0 - (at - index as f32).abs());
        let font = if index == current { theme::semibold(size) } else { theme::medium(size) };
        ui.painter().text(cell.center(), Align2::CENTER_CENTER, *option, font, color.gamma_multiply(fade));
        focus_ring(ui, &response, cell, 9);
        if enabled && response.on_hover_cursor(CursorIcon::PointingHand).clicked() && index != current {
            picked = Some(index);
        }
    }
    picked
}

/// A painter for the light around what starts at `top`. It shines past the edge of what scrolls, as far as `within`,
/// and goes out as its source scrolls away.
pub fn light(ui: &Ui, top: f32, within: Rect) -> Painter {
    let mut painter = ui.painter().clone();
    let hidden = ui.clip_rect().min.y - top;
    painter.multiply_opacity(1.0 - (hidden / 70.0).clamp(0.0, 1.0));
    painter.set_clip_rect(within);
    painter
}

/// A small label on a coloured ground: an icon and a few words. Returns how wide it is.
pub fn chip(painter: &Painter, at: Pos2, icon: Option<&Icon>, label: &str) -> f32 {
    const TALL: f32 = 28.0;
    let galley = painter.layout_no_wrap(label.to_string(), theme::medium(12.5), TEXT);
    let lead = if icon.is_some() { 20.0 } else { 0.0 };
    let rect = Rect::from_min_size(at, vec2(11.0 + lead + galley.size().x + 12.0, TALL));
    painter.rect_filled(rect, CornerRadius::same(14), glass(0.12));
    if let Some(icon) = icon {
        let mark = Rect::from_center_size(pos2(rect.min.x + 18.0, rect.center().y), vec2(15.0, 15.0));
        icons::paint(painter, mark, icon, TEXT, 1.2);
    }
    painter.galley(pos2(rect.min.x + 11.0 + lead, rect.center().y - galley.size().y / 2.0), galley, TEXT);
    rect.width()
}

/// A square button whose chevron points down, and turns up while what it opens is `open`. `kind` is what it stands on:
/// [`Kind::Glass`] for a coloured ground, or a card.
pub fn disclosure(ui: &mut Ui, id: Id, rect: Rect, open: bool, kind: Kind, label: &str) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, label));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    let turned = theme::ease(ui.ctx().animate_bool_with_time(id.with("open"), open, theme::motion(0.24)));
    let shape = if response.is_pointer_button_down_on() { shrink(rect, 0.92) } else { rect };
    let painter = ui.painter();
    let lit = hover.max(turned);
    let fill = if kind == Kind::Glass { glass(0.13 + 0.07 * lit) } else { mix(raised(), high(), lit) };
    painter.rect_filled(shape, CornerRadius::same((rect.height() * 0.31) as u8), fill);
    let center = shape.center();
    let dip = 2.25 * (1.0 - 2.0 * turned);
    let points = vec![center + vec2(-4.5, -dip), center + vec2(0.0, dip), center + vec2(4.5, -dip)];
    painter.line(points, Stroke::new(1.6, mix(MUTED, TEXT, lit)));
    focus_ring(ui, &response, rect, 11);
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label)
}

/// A battery as wide as `rect`, filled to `percent`: amber while it charges, red when it is nearly empty.
pub fn battery(painter: &Painter, rect: Rect, percent: u8, charging: bool) {
    let body = Rect::from_min_max(rect.min, pos2(rect.max.x - 3.0, rect.max.y));
    painter.rect_stroke(body, CornerRadius::same(4), Stroke::new(1.2, FAINT), StrokeKind::Inside);
    let nub = Rect::from_min_max(pos2(body.max.x + 1.0, body.center().y - 2.0), pos2(rect.max.x, body.center().y + 2.0));
    painter.rect_filled(nub, CornerRadius::same(1), FAINT);
    let room = body.shrink(2.4);
    let level = (percent.min(100) as f32 / 100.0 * room.width()).max(1.5);
    let color = if charging { AMBER } else if percent <= 15 { DANGER } else { MUTED };
    painter.rect_filled(Rect::from_min_size(room.min, vec2(level, room.height())), CornerRadius::same(2), color);
}

/// The window's own close button: red on hover, like Windows.
pub fn close_button(ui: &mut Ui, id: Id, rect: Rect, look: IconLook) -> Response {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Close"));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    let shape = if response.is_pointer_button_down_on() { shrink(rect, 0.92) } else { rect };
    let painter = ui.painter();
    painter.rect_filled(shape, CornerRadius::same(look.radius), Color32::from_rgb(0xc4, 0x39, 0x2b).gamma_multiply(hover));
    let color = mix(MUTED, Color32::WHITE, hover);
    let icon_rect = Rect::from_center_size(shape.center(), vec2(look.icon, look.icon));
    icons::paint(painter, icon_rect, &icons::WINDOW_CLOSE, color, look.stroke * look.icon / 16.0);
    focus_ring(ui, &response, rect, look.radius);
    response.on_hover_text("Close")
}

/// A switch with its label, the whole row clickable.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let font = theme::regular(13.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, MUTED);
    let size = vec2(36.0 + 12.0 + galley.size().x, 22.0f32.max(galley.size().y));
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::Switch, true, *on, label));
    let id = response.id;
    let t = theme::ease(ui.ctx().animate_bool_with_time(id.with("on"), *on, theme::motion(0.25)));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    let track = Rect::from_min_size(pos2(rect.min.x, rect.center().y - 10.0), vec2(36.0, 20.0));
    let painter = ui.painter();
    switch(painter, track, t, 1.0);
    painter.galley(pos2(track.max.x + 12.0, rect.center().y - galley.size().y / 2.0), galley, mix(MUTED, TEXT, hover));
    focus_ring(ui, &response, track, 10);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A tick in `rect`, drawn along its length as far as `t`, as stroke-dashoffset does on the web page.
pub fn tick(painter: &Painter, rect: Rect, t: f32, stroke: Stroke) {
    let points = [pos2(3.6, 8.4), pos2(6.5, 11.3), pos2(12.4, 4.9)].map(|p| rect.min + p.to_vec2() * (rect.width() / 16.0));
    let first = points[0].distance(points[1]);
    let total = first + points[1].distance(points[2]);
    let drawn = total * t.clamp(0.0, 1.0);
    if drawn <= 0.0 {
        return;
    }
    // One line around the corner, with round ends.
    let mut line = vec![points[0], points[0].lerp(points[1], (drawn / first).min(1.0))];
    if drawn > first {
        line.push(points[1].lerp(points[2], (drawn - first) / (total - first)));
    }
    for end in [line[0], line[line.len() - 1]] {
        painter.circle_filled(end, stroke.width / 2.0, stroke.color);
    }
    painter.line(line, stroke);
}

/// The "Remember this PC" box: a tick that draws itself in, a label and a note under it.
pub fn remember(ui: &mut Ui, on: &mut bool, label: &str, note: &str, width: f32) -> Response {
    let text_width = width - 22.0 - 12.0;
    let title = ui.painter().layout(label.to_string(), theme::medium(14.0), TEXT, text_width);
    let detail = ui.painter().layout(note.to_string(), theme::regular(13.0), MUTED, text_width);
    let height = (title.size().y + 2.0 + detail.size().y).max(22.0);
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, *on, label));
    let t = theme::ease(ui.ctx().animate_bool_with_time(response.id.with("on"), *on, theme::motion(0.3)));
    let mark = Rect::from_min_size(rect.min + vec2(0.0, 1.0), vec2(20.0, 20.0));
    let painter = ui.painter();
    painter.rect_filled(mark, CornerRadius::same(6), mix(well(), AMBER, t));
    if t < 1.0 {
        painter.rect_stroke(mark, CornerRadius::same(6), Stroke::new(1.0, hairline().gamma_multiply(1.0 - t)), StrokeKind::Inside);
    }
    if t > 0.0 {
        tick(painter, mark.shrink(2.0), t, Stroke::new(2.2, ON_AMBER));
    }
    let x = mark.max.x + 12.0;
    let title_height = title.size().y;
    painter.galley(pos2(x, rect.min.y), title, TEXT);
    painter.galley(pos2(x, rect.min.y + title_height + 2.0), detail, MUTED);
    focus_ring(ui, &response, mark, 6);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A 2 px amber glow sweeping along `rect` while something runs. Without animations it rests as a faint line.
pub fn scan(ui: &Ui, rect: Rect, period: f64, width: f32) {
    if theme::motion(1.0) == 0.0 {
        ui.painter_at(rect).rect_filled(rect, CornerRadius::ZERO, AMBER.gamma_multiply(0.35));
        return;
    }
    pulse::mesh(ui, rect, pulse::SMOOTH, move |time| {
        let phase = ((time % period) / period) as f32;
        let travel = rect.width() * (1.0 + width) + rect.width() * width;
        let left = rect.min.x - rect.width() * width + theme::ease_out(phase) * travel;
        let glow = Rect::from_min_size(pos2(left, rect.min.y), vec2(rect.width() * width, rect.height()));
        gradient_h_mesh(glow, &[(0.0, Color32::TRANSPARENT), (0.5, AMBER), (1.0, Color32::TRANSPARENT)])
    });
}

/// Fills `rect` with a left-to-right gradient through `stops` (position 0..1, colour).
pub fn gradient_h(painter: &Painter, rect: Rect, stops: &[(f32, Color32)]) {
    painter.add(gradient_h_mesh(rect, stops));
}

fn gradient_h_mesh(rect: Rect, stops: &[(f32, Color32)]) -> Mesh {
    let mut mesh = Mesh::default();
    for (index, (at, color)) in stops.iter().enumerate() {
        let x = rect.min.x + rect.width() * at;
        mesh.colored_vertex(pos2(x, rect.min.y), *color);
        mesh.colored_vertex(pos2(x, rect.max.y), *color);
        if index > 0 {
            let base = (index as u32 - 1) * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
    }
    mesh
}

/// Fills `rect` with a top-to-bottom gradient through `stops`.
pub fn gradient_v(painter: &Painter, rect: Rect, stops: &[(f32, Color32)]) {
    let mut mesh = Mesh::default();
    for (index, (at, color)) in stops.iter().enumerate() {
        let y = rect.min.y + rect.height() * at;
        mesh.colored_vertex(pos2(rect.min.x, y), *color);
        mesh.colored_vertex(pos2(rect.max.x, y), *color);
        if index > 0 {
            let base = (index as u32 - 1) * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
    }
    painter.add(mesh);
}

/// A round light that fades out towards `radius`.
pub fn glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let mut mesh = Mesh::default();
    glow_mesh(&mut mesh, center, radius, color);
    painter.add(mesh);
}

/// Adds the triangles that [`glow`] draws, always as many.
pub fn glow_mesh(mesh: &mut Mesh, center: Pos2, radius: f32, color: Color32) {
    const AROUND: u32 = 48;
    const RINGS: u32 = 8;
    let first = mesh.vertices.len() as u32;
    mesh.colored_vertex(center, color);
    for ring in 1..=RINGS {
        let out = ring as f32 / RINGS as f32;
        let shade = color.gamma_multiply((1.0 - out) * (1.0 - out));
        for step in 0..AROUND {
            let (sin, cos) = (step as f32 / AROUND as f32 * std::f32::consts::TAU).sin_cos();
            mesh.colored_vertex(center + vec2(cos, sin) * radius * out, shade);
            let start = first + 1 + (ring - 1) * AROUND;
            let (here, next) = (start + step, start + (step + 1) % AROUND);
            if ring == 1 {
                mesh.add_triangle(first, here, next);
            } else {
                mesh.add_triangle(here - AROUND, here, next);
                mesh.add_triangle(here - AROUND, next, next - AROUND);
            }
        }
    }
}

/// A thin circle in the colours `color` gives for each place on it.
pub fn ring(painter: &Painter, center: Pos2, radius: f32, color: impl Fn(Pos2) -> Color32) {
    painter.add(ring_mesh(center, radius, color));
}

/// The triangles that [`ring`] draws, always as many.
pub fn ring_mesh(center: Pos2, radius: f32, color: impl Fn(Pos2) -> Color32) -> Mesh {
    const AROUND: u32 = 96;
    let mut mesh = Mesh::default();
    for step in 0..AROUND {
        let (sin, cos) = (step as f32 / AROUND as f32 * std::f32::consts::TAU).sin_cos();
        let shade = color(center + vec2(cos, sin) * radius);
        // Smooth on both sides of the line.
        for (out, shade) in [(-1.1, Color32::TRANSPARENT), (0.0, shade), (1.1, Color32::TRANSPARENT)] {
            mesh.colored_vertex(center + vec2(cos, sin) * (radius + out), shade);
        }
        let (here, next) = (step * 3, (step + 1) % AROUND * 3);
        for side in 0..2 {
            mesh.add_triangle(here + side, here + side + 1, next + side);
            mesh.add_triangle(here + side + 1, next + side + 1, next + side);
        }
    }
    mesh
}

/// Fills a rounded rectangle with the colours `color` gives for each place in it, both from 0 to 1 (left to
/// right, top to bottom). Its edge is not smoothed: draw a line over it.
pub fn gradient_rounded(painter: &Painter, rect: Rect, radius: f32, color: impl Fn(f32, f32) -> Color32) {
    const CORNER: usize = 8;
    const MIDDLE: usize = 16;
    let radius = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    // Rows from top to bottom: how far down, and how far in from the sides.
    let mut rows = Vec::with_capacity(2 * CORNER + MIDDLE + 1);
    for step in 0..=CORNER {
        let (sin, cos) = (step as f32 / CORNER as f32 * std::f32::consts::FRAC_PI_2).sin_cos();
        rows.push((radius * (1.0 - cos), radius * (1.0 - sin)));
    }
    for step in 1..MIDDLE {
        rows.push((radius + (rect.height() - 2.0 * radius) * step as f32 / MIDDLE as f32, 0.0));
    }
    for step in (0..=CORNER).rev() {
        let (down, inset) = rows[step];
        rows.push((rect.height() - down, inset));
    }
    let mut mesh = Mesh::default();
    for (index, (down, inset)) in rows.iter().enumerate() {
        let v = down / rect.height();
        let u = inset / rect.width();
        mesh.colored_vertex(pos2(rect.min.x + inset, rect.min.y + down), color(u, v));
        mesh.colored_vertex(pos2(rect.max.x - inset, rect.min.y + down), color(1.0 - u, v));
        if index > 0 {
            let base = (index as u32 - 1) * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
    }
    painter.add(mesh);
}

/// A dot that breathes, like the live badge. Steady without animations.
pub fn live_dot(ui: &Ui, center: Pos2, radius: f32) {
    if theme::motion(1.0) == 0.0 {
        ui.painter().circle_filled(center, radius, LIVE);
        return;
    }
    // ease-in-out between 1 and 0.35 and back.
    pulse::circle(ui, center, radius, LIVE, |time| 1.0 - 0.65 * pulse::wave(time, 1.6));
}

/// A volume slider: a thin track, amber up to the value, and a round thumb that grows a little under the
/// mouse. Arrow keys, Home and End move it; screen readers can set it. `value` runs from 0 to 1.
pub fn slider(ui: &mut Ui, id: Id, rect: Rect, value: &mut f32, label: &str) -> Response {
    let mut response = ui.interact(rect, id, Sense::click_and_drag());
    let track = Rect::from_min_max(pos2(rect.min.x + 7.0, rect.center().y - 2.0), pos2(rect.max.x - 7.0, rect.center().y + 2.0));
    let before = *value;
    if response.is_pointer_button_down_on() || response.dragged() {
        if let Some(pointer) = response.interact_pointer_pos() {
            *value = ((pointer.x - track.min.x) / track.width().max(1.0)).clamp(0.0, 1.0);
        }
    }
    let mut steps = 0i32;
    if response.has_focus() {
        // The arrows move the slider rather than the focus.
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id, EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }));
        ui.input(|input| {
            steps += (input.num_presses(Key::ArrowRight) + input.num_presses(Key::ArrowUp)) as i32;
            steps -= (input.num_presses(Key::ArrowLeft) + input.num_presses(Key::ArrowDown)) as i32;
            if input.key_pressed(Key::Home) {
                *value = 0.0;
            }
            if input.key_pressed(Key::End) {
                *value = 1.0;
            }
        });
    }
    ui.input(|input| {
        use egui::accesskit::{Action, ActionData};
        steps += input.num_accesskit_action_requests(id, Action::Increment) as i32;
        steps -= input.num_accesskit_action_requests(id, Action::Decrement) as i32;
        if let Some(set) = input
            .accesskit_action_requests(id, Action::SetValue)
            .filter_map(|request| match request.data {
                Some(ActionData::NumericValue(set)) => Some(set),
                _ => None,
            })
            .last()
        {
            *value = (set as f32 / 100.0).clamp(0.0, 1.0);
        }
    });
    if steps != 0 {
        *value = ((*value * 20.0).round() + steps as f32).clamp(0.0, 20.0) / 20.0;
    }
    if *value != before {
        response.mark_changed();
    }
    let percent = (*value * 100.0).round() as f64;
    response.widget_info(|| WidgetInfo::slider(true, percent, label));
    ui.ctx().accesskit_node_builder(id, |node| {
        use egui::accesskit::Action;
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(100.0);
        node.set_numeric_value_step(5.0);
        node.add_action(Action::SetValue);
        node.add_action(Action::Increment);
        node.add_action(Action::Decrement);
    });

    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered() || response.dragged(), theme::motion(0.25));
    let painter = ui.painter();
    let split = track.min.x + track.width() * *value;
    painter.rect_filled(track, CornerRadius::same(2), high());
    painter.rect_filled(Rect::from_min_max(track.min, pos2(split, track.max.y)), CornerRadius::same(2), AMBER);
    let grow = if response.is_pointer_button_down_on() { 0.94 } else { 1.0 + 0.18 * hover };
    painter.circle_filled(pos2(split, track.center().y), 7.0 * grow, TEXT);
    if response.has_focus() {
        painter.rect_stroke(rect.shrink2(vec2(0.0, 4.0)), CornerRadius::same(4), Stroke::new(2.0, AMBER), StrokeKind::Outside);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// An amber ring 2 px outside `rect` while `response` has keyboard focus.
pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            CornerRadius::same(radius.saturating_add(2)),
            Stroke::new(2.0, AMBER),
            StrokeKind::Outside,
        );
    }
}

/// Text laid out to `width`, painted at `pos`; returns its height.
pub fn paragraph(ui: &Ui, pos: Pos2, text: &str, font: FontId, color: Color32, width: f32) -> f32 {
    let galley = ui.painter().layout(text.to_string(), font, color, width);
    let height = galley.size().y;
    ui.painter().galley(pos, galley, color);
    height
}

pub fn text_height(ui: &Ui, text: &str, font: FontId, width: f32) -> f32 {
    ui.painter().layout(text.to_string(), font, TEXT, width).size().y
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()), lerp(a.a(), b.a()))
}

fn shrink(rect: Rect, scale: f32) -> Rect {
    Rect::from_center_size(rect.center(), rect.size() * scale)
}
