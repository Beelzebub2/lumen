//! The phone as Lumen's windows picture it: standing in the light of its own wallpaper, calling out while Lumen looks
//! for it, and the digits of its PIN.

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Mesh, Painter, Rect, Stroke, StrokeKind, Ui, Vec2};

use crate::store::SavedPhone;
use crate::ui::device::{Device, Seen};
use crate::ui::pulse;
use crate::ui::theme::{self, *};
use crate::ui::widgets;

/// How tall the wallpaper is asked for, for large phone previews and small list/menu rows.
pub const WALLPAPER: u32 = 640;
pub const SMALL_WALLPAPER: u32 = 128;

/// The phone as it said it looks when it last linked, or as its name suggests.
pub fn looks(saved: Option<&SavedPhone>, name: &str) -> Device {
    let look = saved.and_then(|saved| saved.look.as_ref());
    let seen = look.map(|look| Seen { width: look.width, height: look.height, corner: look.corner, cutouts: &look.cutouts, colors: &look.colors });
    Device::new(seen, saved.map_or("", |saved| &saved.model), name)
}

/// A phone standing in `slot`, its screen as bright as `lit`. While it `shares`, light and rings go out from it as far
/// as `within`.
pub fn standing(ui: &Ui, within: Rect, slot: Rect, device: &Device, lit: f32, shares: f32) {
    let light = widgets::light(ui, slot.min.y, within);
    if shares > 0.0 {
        let (center, tall) = (slot.center(), slot.height());
        for ring in 0..4 {
            let radius = tall * (0.46 + 0.17 * ring as f32 * (0.7 + 0.3 * shares));
            let color = AMBER.gamma_multiply((0.46 - 0.1 * ring as f32) * shares);
            widgets::ring(&light, center, radius, |at| color.gamma_multiply((1.0 - ((at.y - center.y) / (tall * 0.62)).powi(2)).clamp(0.0, 1.0)));
        }
    }
    let tall = slot.height().min(slot.width() * device.aspect());
    let ground = Rect::from_center_size(pos2(slot.center().x, slot.center().y + tall / 2.0), vec2(tall / device.aspect() * 0.94, 5.0));
    let shadow = egui::Shadow { offset: [0, 3], blur: 18, spread: 1, color: Color32::from_black_alpha(150) };
    light.add(shadow.as_shape(ground, CornerRadius::same(3)));
    device.shine(&light, slot, 0.75 * shares);
    device.draw(ui.painter(), slot, lit);
}

/// Rings that go out from the phone in `slot`, brighter while Lumen searches. They rest without animations.
pub fn calls(ui: &Ui, within: Rect, slot: Rect, searching: bool) {
    let light = widgets::light(ui, slot.min.y, within);
    let (center, tall) = (slot.center(), slot.height());
    let ring = move |out: f32, strength: f32| {
        let color = AMBER.gamma_multiply(strength);
        widgets::ring_mesh(center, tall * (0.42 + 0.62 * out), |at| color.gamma_multiply((1.0 - ((at.y - center.y) / (tall * 0.7)).powi(2)).clamp(0.0, 1.0)))
    };
    if theme::motion(1.0) == 0.0 {
        light.add(ring(0.2, 0.3));
        light.add(ring(0.55, 0.15));
        return;
    }
    let strength = if searching { 0.6 } else { 0.4 };
    // As far as the rings get, and never just the clip of what is drawn before and after them.
    let around = Rect::from_center_size(center, Vec2::splat(2.0 * (tall * 1.04 + 2.0))).intersect(within.shrink(1.0));
    pulse::mesh_in(ui, &light.with_clip_rect(around), pulse::SLOW, move |time| {
        let mut mesh = Mesh::default();
        for index in 0..3 {
            let out = ((time / 4.2 + index as f64 / 3.0) % 1.0) as f32;
            mesh.append(ring(theme::ease_out(out), strength * (1.0 - out) * (out * 8.0).min(1.0)));
        }
        mesh
    });
}

/// One digit of a PIN in its box, `there` as far as it came in. `edge` is how strong the box's edge is: the next one to
/// fill has one.
pub fn digit(painter: &Painter, rect: Rect, digit: Option<(char, f32)>, edge: f32) {
    let corner = CornerRadius::same(14);
    let there = digit.map_or(0.0, |(_, there)| there);
    painter.rect_filled(rect, corner, widgets::mix(raised(), warm(), there));
    if edge > 0.0 {
        painter.rect_stroke(rect, corner, Stroke::new(2.0, AMBER.gamma_multiply(edge)), StrokeKind::Inside);
    }
    if let Some((digit, there)) = digit {
        let font = theme::semibold((rect.height() * 0.44).round());
        painter.text(rect.center() + vec2(0.0, 6.0 * (1.0 - there)), Align2::CENTER_CENTER, digit, font, AMBER.gamma_multiply(0.2 + 0.8 * there));
    }
}
