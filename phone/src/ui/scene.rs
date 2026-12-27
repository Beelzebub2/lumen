//! The picture at the top of the home screen: this phone as it looks, in front of the PC it is linked to. What the
//! two do together shows on them: the phone's screen on the PC while it watches, a notification popping up there, and
//! sound coming out of the phone while it is the PC's speaker.

use egui::epaint::RectShape;
use egui::{pos2, vec2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui};
use lumen_kit::ui::device::{covering, Device, Picture, Seen};
use lumen_kit::ui::icons;
use lumen_kit::ui::sky::Sky;
use lumen_kit::ui::theme::{self, *};
use lumen_kit::ui::widgets::{self, glass, mix};

use super::{Speaking, View};

/// The picture's height in its own units, and its width with a PC in it.
const TALL: f32 = 188.0;
const WIDE: f32 = 296.0;
const PHONE: f32 = 176.0;

/// This phone, drawn as it looks.
pub fn device(view: &View, picture: Option<Picture>) -> Device {
    let seen = view.look.as_ref().map(|look| Seen { width: look.width, height: look.height, corner: look.corner, cutouts: &look.cutouts, colors: &look.colors });
    Device::new(seen, "", "").with_picture(picture)
}

/// Draws the picture into `stage`. `light` paints what may shine past the stage's edges.
pub fn draw(ui: &Ui, stage: Rect, light: &Painter, view: &View, picture: Option<Picture>, pc_picture: Option<Picture>) {
    let ctx = ui.ctx();
    let slide = |id: &str, on: bool, seconds: f32| theme::ease(ctx.animate_bool_with_time(egui::Id::unique(("scene", id)), on, theme::motion(seconds)));
    let watching = view.sharing && !view.viewers.is_empty();
    let linked = !view.linked.is_empty() || watching;
    let live = slide("live", view.sharing, 0.7);
    let paired = slide("paired", linked || !view.settings.pcs.is_empty(), 0.6);
    let lit = slide("lit", linked, 0.5);
    let watched = slide("watched", watching, 0.5);
    let notifies = slide("notifies", linked && !watching && view.settings.notifications && view.notification_access, 0.5);
    let plays = slide("plays", view.speaker.as_ref().is_some_and(|speaker| speaker.speaking == Speaking::Playing), 0.5);

    let device = device(view, picture);
    let unit = (stage.height() / TALL).min(stage.width() / WIDE);
    let tall = PHONE * unit;
    let wide = (tall / device.aspect()).min(120.0 * unit);
    let foot = stage.max.y - 8.0 * unit;
    // Alone the phone stands in the middle; with a PC, in front of its left side.
    let alone = stage.center().x;
    let beside = stage.center().x - WIDE * unit / 2.0 + wide / 2.0;
    let phone = Rect::from_center_size(pos2(alone + (beside - alone) * paired, foot - tall / 2.0), vec2(wide, tall));

    if live > 0.0 {
        for ring in 0..4 {
            let radius = tall * (0.5 + 0.19 * ring as f32 * (0.7 + 0.3 * live));
            let color = AMBER.gamma_multiply((0.5 - 0.11 * ring as f32) * live);
            widgets::ring(light, phone.center(), radius, |at| color.gamma_multiply((1.0 - ((at.y - phone.center().y) / (tall * 0.62)).powi(2)).clamp(0.0, 1.0)));
        }
    }

    if paired > 0.0 {
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(paired);
        let right = stage.center().x + WIDE * unit / 2.0 + 24.0 * unit * (1.0 - paired);
        let screen = Rect::from_min_max(pos2(right - 232.0 * unit, foot - 172.0 * unit), pos2(right, foot - 27.0 * unit));
        monitor(&painter, screen, unit, lit, foot, view, pc_picture);
        if watched > 0.0 {
            let mut painter = painter.clone();
            painter.multiply_opacity(watched);
            let slot = Rect::from_center_size(screen.center() + vec2(26.0 * unit, 0.0), vec2(80.0, 118.0) * unit);
            device.shine(&painter, slot, 0.5);
            device.draw(&painter, slot, 1.0);
        }
        if notifies > 0.0 {
            toast(&painter, pos2(screen.max.x - 10.0 * unit, screen.max.y - 11.0 * unit + 6.0 * unit * (1.0 - notifies)), unit, notifies);
        }
    }

    shadow(ui.painter(), phone, foot, unit);
    device.shine(light, phone, 0.75 * live);
    device.draw(ui.painter(), phone, 1.0);
    if plays > 0.0 {
        waves(ui.painter(), pos2(phone.min.x, phone.center().y), unit, plays);
    }
}

/// What something standing on the ground at `foot` keeps the light from.
fn shadow(painter: &Painter, body: Rect, foot: f32, unit: f32) {
    let ground = Rect::from_center_size(pos2(body.center().x, foot), vec2(body.width() * 0.96, 5.0 * unit));
    let shadow = egui::Shadow { offset: [0, 3], blur: (16.0 * unit) as u8, spread: 1, color: Color32::from_black_alpha(150) };
    painter.add(shadow.as_shape(ground, CornerRadius::same(3)));
}

/// A PC's screen on its stand; `lit` while it is linked. Shows the PC's wallpaper when known, else the phone's sky.
fn monitor(painter: &Painter, screen: Rect, unit: f32, lit: f32, foot: f32, view: &View, pc_picture: Option<Picture>) {
    let metal = mix(Color32::from_rgb(0x3a, 0x37, 0x31), Color32::from_rgb(0x8a, 0x84, 0x7b), 0.25 + 0.75 * lit);
    let middle = screen.center().x;
    let base = Rect::from_min_max(pos2(middle - 40.0 * unit, foot - 4.5 * unit), pos2(middle + 40.0 * unit, foot));
    shadow(painter, base, foot, unit);
    let neck = [pos2(middle - 13.0 * unit, screen.max.y), pos2(middle + 13.0 * unit, screen.max.y), pos2(middle + 16.0 * unit, base.min.y), pos2(middle - 16.0 * unit, base.min.y)];
    painter.add(Shape::convex_polygon(neck.to_vec(), mix(metal, bg(), 0.62), Stroke::NONE));
    painter.rect_filled(base, CornerRadius::same((2.0 * unit) as u8), mix(metal, bg(), 0.2));

    let round = 9.0 * unit;
    painter.rect_filled(screen, CornerRadius::same(round as u8), Color32::from_rgb(0x0a, 0x0a, 0x09));
    painter.rect_stroke(screen, CornerRadius::same(round as u8), Stroke::new(1.2, metal), StrokeKind::Outside);
    let glass = screen.shrink(4.0 * unit);
    let sky = view.look.as_ref().map_or_else(Sky::default, |look| Sky::of(&look.colors));
    let dark = Color32::from_rgb(0x15, 0x14, 0x12);
    widgets::gradient_rounded(painter, glass, 6.0 * unit, |u, v| mix(dark, mix(sky.at(u, v * 0.5), Color32::WHITE, 0.07), lit));
    if let Some(picture) = pc_picture {
        let bright = Color32::from_gray((255.0 * (0.45 + 0.55 * lit.clamp(0.0, 1.0))) as u8);
        let radius = CornerRadius::same((6.0 * unit).round() as u8);
        painter.add(RectShape::filled(glass, radius, bright.gamma_multiply(picture.there)).with_texture(picture.texture, covering(picture.size, glass.size())));
        painter.rect_stroke(glass, radius, Stroke::new(1.0, Color32::from_rgb(0x0a, 0x0a, 0x09)), StrokeKind::Middle);
    }
}

/// A compact monitor preview for the PCs list row, filled with the PC's wallpaper.
pub fn mini_monitor(painter: &Painter, tile: Rect, lit: bool, picture: Picture) {
    let bezel = if lit { Color32::from_rgb(0x8a, 0x84, 0x7b) } else { Color32::from_rgb(0x4b, 0x47, 0x3f) };
    let cx = tile.center().x;
    let screen = Rect::from_min_max(pos2(tile.min.x + 1.0, tile.min.y + 6.0), pos2(tile.max.x - 1.0, tile.max.y - 11.0));
    let foot = tile.max.y - 6.0;
    painter.rect_filled(Rect::from_center_size(pos2(cx, (screen.max.y + foot) / 2.0), vec2(7.0, (foot - screen.max.y).max(2.0))), CornerRadius::same(0), mix(bezel, bg(), 0.55));
    painter.rect_filled(Rect::from_center_size(pos2(cx, foot), vec2(18.0, 2.5)), CornerRadius::same(1), bezel);
    painter.rect_filled(screen, CornerRadius::same(4), Color32::from_rgb(0x0a, 0x0a, 0x09));
    let glass = screen.shrink(1.8);
    let bright = Color32::from_gray((255.0 * if lit { 1.0 } else { 0.55 }) as u8);
    painter.add(RectShape::filled(glass, CornerRadius::same(2), bright.gamma_multiply(picture.there)).with_texture(picture.texture, covering(picture.size, glass.size())));
    painter.rect_stroke(screen, CornerRadius::same(4), Stroke::new(1.0, bezel), StrokeKind::Outside);
}

/// A phone's notification as it pops up on the PC, its lower right corner at `corner`.
fn toast(painter: &Painter, corner: Pos2, unit: f32, shown: f32) {
    let mut painter = painter.clone();
    painter.multiply_opacity(shown);
    let rect = Rect::from_min_max(corner - vec2(92.0, 32.0) * unit, corner);
    painter.rect_filled(rect, CornerRadius::same((7.0 * unit) as u8), Color32::from_rgb(0x1c, 0x1a, 0x17));
    let badge = pos2(rect.min.x + 16.0 * unit, rect.center().y);
    painter.circle_filled(badge, 9.0 * unit, AMBER);
    icons::paint(&painter, Rect::from_center_size(badge, vec2(11.0, 11.0) * unit), &icons::BELL, ON_AMBER, 1.0 * unit);
    for (down, length, strength) in [(-4.5, 34.0, 0.75), (4.5, 50.0, 0.32)] {
        let line = Rect::from_min_size(pos2(rect.min.x + 31.0 * unit, rect.center().y + (down - 1.75) * unit), vec2(length, 3.5) * unit);
        painter.rect_filled(line, CornerRadius::same(2), glass(strength));
    }
}

/// Sound that leaves the phone's side at `from`, to the left.
fn waves(painter: &Painter, from: Pos2, unit: f32, strength: f32) {
    for wave in 0..3 {
        let radius = (13.0 + 10.0 * wave as f32) * unit;
        let points = (-6..=6).map(|step| {
            let (sin, cos) = (step as f32 / 6.0 * 0.85).sin_cos();
            from + vec2(4.0 * unit - cos * radius, sin * radius)
        });
        painter.add(Shape::line(points.collect(), Stroke::new(2.0, AMBER.gamma_multiply(strength * (0.95 - 0.27 * wave as f32)))));
    }
}
