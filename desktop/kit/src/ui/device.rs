//! Draws a phone as it looks: its own proportions, corners and camera, and its wallpaper, or else the colours of it. The
//! phone knows what those are, and tells the PC when it links. For one that has not, its model or name tells the shape.

use egui::epaint::RectShape;
use egui::{pos2, vec2, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, TextureId, Vec2};

use super::sky::{self, Sky};
use super::theme::*;
use super::widgets::{self, mix};

/// What a phone says it looks like. Lengths are in pixels, of the screen held upright.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen<'a> {
    pub width: u32,
    pub height: u32,
    /// How round the screen's corners are, when the phone knows.
    pub corner: Option<u32>,
    /// Where cameras cut into the screen: left, top, right and bottom.
    pub cutouts: &'a [[u32; 4]],
    /// The wallpaper's main colours as 0xRRGGBB, the strongest first.
    pub colors: &'a [u32],
}

/// A phone's wallpaper itself.
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub texture: TextureId,
    pub size: Vec2,
    /// How far it has come in over the colours, from 0 to 1.
    pub there: f32,
}

/// What the drawing needs to know about a phone. Lengths are in widths of its screen.
pub struct Device {
    /// How tall the screen is.
    height: f32,
    /// How round the screen's corners are.
    corner: f32,
    /// The black edges beside the screen, and those above and below it.
    side: f32,
    ends: f32,
    /// Where cameras cut into the screen.
    cameras: Vec<Rect>,
    /// The wallpaper's colours from top to bottom, when the phone said.
    wallpaper: Option<[Color32; 3]>,
    /// The wallpaper itself, when the phone shows it.
    picture: Option<Picture>,
}

/// What it takes to draw a phone elsewhere, such as in the Start menu. Lengths are in widths of its screen.
pub struct Outline {
    pub height: f32,
    /// How round the screen's corners are, and the phone's own.
    pub corner: f32,
    pub round: f32,
    pub side: f32,
    pub ends: f32,
    /// The holes cameras make in the screen.
    pub cameras: Vec<Rect>,
    /// The screen's colours from top to bottom.
    pub colors: [Color32; 3],
}

impl Device {
    /// The phone as it described itself, or as its model and name suggest.
    pub fn new(seen: Option<Seen>, model: &str, name: &str) -> Device {
        let guess = Device::guess(model, name);
        seen.and_then(|look| Device::seen(look, guess.corner)).unwrap_or(guess)
    }

    /// The phone as it described itself; `None` when that makes no sense. `corner` is for phones that do not know theirs.
    fn seen(look: Seen, corner: f32) -> Option<Device> {
        let (width, height) = (look.width as f32, look.height as f32);
        // Tablets are upright on their long side; here they stand like the phones next to them.
        let lying = width > height;
        let (across, tall) = if lying { (height, width) } else { (width, height) };
        if across < 100.0 || tall > across * 4.0 {
            return None;
        }
        let camera = |[left, top, right, bottom]: [u32; 4]| {
            let (min, max) = (pos2(left as f32, top as f32), pos2(right as f32, bottom as f32));
            let rect = if lying { Rect::from_two_pos(pos2(min.y, width - min.x), pos2(max.y, width - max.x)) } else { Rect::from_min_max(min, max) };
            let rect = Rect::from_min_max((rect.min.to_vec2() / across).to_pos2(), (rect.max.to_vec2() / across).to_pos2());
            let on_screen = Rect::from_min_max(Pos2::ZERO, pos2(1.0, tall / across));
            (rect.is_positive() && on_screen.contains_rect(rect) && rect.area() < 0.25).then_some(rect)
        };
        let wallpaper = sky::wallpaper(look.colors);
        let corner = look.corner.map_or(corner, |radius| (radius as f32 / across).min(0.25));
        let cameras = look.cutouts.iter().copied().filter_map(camera).collect();
        Some(Device { wallpaper, ..Device::shaped(tall / across, corner, cameras) })
    }

    /// The usual looks, by model code or name. Rough, but nearer than one drawing for every phone.
    fn guess(model: &str, name: &str) -> Device {
        const KNOWN: [(&[&str], f32, f32, bool); 7] = [
            // Unfolded, and tablets.
            (&["sm-f9", "fold"], 1.11, 0.04, true),
            (&["sm-t", "sm-x", "galaxy tab", "tablet"], 1.6, 0.03, false),
            (&["sm-f7", "flip"], 2.44, 0.1, true),
            (&["sm-s938", "sm-s948", "s25 ultra", "s26 ultra"], 2.167, 0.075, true),
            // Nearly square corners: Galaxy Note 10 and 20, S22 to S24 Ultra.
            (&["sm-n97", "sm-n98", "note10", "note20", "sm-s908", "sm-s918", "sm-s928", "s22 ultra", "s23 ultra", "s24 ultra"], 2.144, 0.03, true),
            // Before cameras moved into the screen: Galaxy S8, S9, Note 8 and 9, A6 to A8 of 2018.
            (&["sm-g95", "sm-g96", "sm-n95", "sm-n96", "sm-a530", "sm-a60", "sm-a730", "sm-a750"], 2.056, 0.06, false),
            (&["pixel"], 2.22, 0.12, true),
        ];
        let text = format!("{model} {name}").to_lowercase();
        let known = KNOWN.iter().find(|(names, ..)| names.iter().any(|name| text.contains(name)));
        let (height, corner, camera) = known.map_or((2.17, 0.1, true), |(_, height, corner, camera)| (*height, *corner, *camera));
        let cameras = if camera { vec![Rect::from_center_size(pos2(0.5, 0.055), vec2(0.06, 0.06))] } else { Vec::new() };
        Device::shaped(height, corner, cameras)
    }

    fn shaped(height: f32, corner: f32, cameras: Vec<Rect>) -> Device {
        let (side, ends) = if !cameras.is_empty() || height > 2.15 {
            (0.035, 0.035)
        } else if height < 1.7 {
            (0.05, 0.05)
        } else {
            // The camera sits above the screen: the older the shape, the more room there is.
            (0.035, (0.155 + (2.056 - height) * 0.27).clamp(0.13, 0.25))
        };
        Device { height, corner, side, ends, cameras, wallpaper: None, picture: None }
    }

    /// The phone with its wallpaper on its screen.
    pub fn with_picture(self, picture: Option<Picture>) -> Device {
        Device { picture, ..self }
    }

    /// The light its wallpaper gives.
    pub fn sky(&self) -> Sky {
        Sky::new(self.wallpaper)
    }

    fn is_tablet(&self) -> bool {
        self.height < 1.7 && self.cameras.is_empty()
    }

    /// How tall the whole phone is for its width.
    pub fn aspect(&self) -> f32 {
        (self.height + 2.0 * self.ends) / (1.0 + 2.0 * self.side)
    }

    /// The light the phone throws on what is around it when drawn in `slot`; `strength` runs from 0 to 1. Goes under it.
    pub fn shine(&self, painter: &Painter, slot: Rect, strength: f32) {
        if strength > 0.0 {
            let (body, unit) = self.body(slot);
            let light = egui::Shadow { offset: [0, 0], blur: 34, spread: 0, color: AMBER.gamma_multiply(0.32 * strength) };
            painter.add(light.as_shape(body, self.round(unit)));
        }
    }

    /// The phone's lines and colours; `lit` is how bright its screen is, as in [`Device::draw`].
    pub fn outline(&self, lit: f32) -> Outline {
        let hole = |camera: &Rect| {
            if camera.width() > 0.3 {
                return *camera;
            }
            let lens = camera.width().min(camera.height());
            let area = Rect::from_min_max(pos2(camera.min.x, camera.max.y - lens), camera.max);
            Rect::from_center_size(area.center(), area.size() - Vec2::splat(lens * 0.25))
        };
        let cameras = self.cameras.iter().map(hole).collect();
        let (corner, round) = (self.corner, self.roundness());
        Outline { height: self.height, corner, round, side: self.side, ends: self.ends, cameras, colors: self.light(lit) }
    }

    /// Where the whole phone goes in `slot`, and how long a width of its screen is there.
    fn body(&self, slot: Rect) -> (Rect, f32) {
        let size = vec2(1.0 + 2.0 * self.side, self.height + 2.0 * self.ends);
        let unit = (slot.width() / size.x).min(slot.height() / size.y);
        (Rect::from_center_size(slot.center(), size * unit), unit)
    }

    /// How round the phone's own corners are. A phone with black above and below its screen is round itself.
    fn round(&self, unit: f32) -> CornerRadius {
        CornerRadius::same((self.roundness() * unit).round() as u8)
    }

    fn roundness(&self) -> f32 {
        let least = if self.ends > self.side { 0.13 } else { 0.0 };
        (self.corner + self.side).max(least)
    }

    /// Draws the phone as large as it fits in the middle of `slot`. `lit` is how bright its screen is: 0 for dark glass,
    /// 1 for on, a little more to stand out.
    pub fn draw(&self, painter: &Painter, slot: Rect, lit: f32) {
        // On whole pixels, so the black edge is as wide on every side.
        let pixels = painter.ctx().pixels_per_point();
        let whole = |at: f32| (at * pixels).round() / pixels;
        let (body, unit) = self.body(slot);
        let body = Rect::from_min_max(pos2(whole(body.min.x), whole(body.min.y)), pos2(whole(body.max.x), whole(body.max.y)));
        let screen = body.shrink2(vec2(whole(self.side * unit), whole(self.ends * unit)));
        let bezels = self.ends > self.side;
        let corner = self.round(unit);
        let metal = mix(Color32::from_rgb(0x4b, 0x47, 0x3f), Color32::from_rgb(0x7d, 0x74, 0x66), lit.min(1.0));

        if !self.is_tablet() {
            for (from, to) in [(0.21, 0.33), (0.375, 0.445)] {
                let y = |at: f32| body.min.y + body.height() * at;
                painter.rect_filled(Rect::from_min_max(pos2(body.max.x, y(from)), pos2(body.max.x + 1.2 + 0.022 * unit, y(to))), CornerRadius::same(1), metal);
            }
        }
        painter.rect_filled(body, corner, Color32::from_rgb(0x08, 0x08, 0x07));

        let [top, middle, bottom] = self.light(lit);
        widgets::gradient_rounded(painter, screen, self.corner * unit, |u, v| {
            let at = (v * 0.8 + u * 0.2).clamp(0.0, 1.0) * 2.0;
            let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
            if at < 1.0 {
                mix(top, middle, smooth(at))
            } else {
                mix(middle, bottom, smooth(at - 1.0))
            }
        });
        let rounded = CornerRadius::same((self.corner * unit).round() as u8);
        if let Some(picture) = &self.picture {
            // As dark as the colours are while the phone is away.
            let bright = Color32::from_gray((255.0 * (0.58 + 0.42 * lit.clamp(0.0, 1.0))) as u8);
            painter.add(RectShape::filled(screen, rounded, bright.gamma_multiply(picture.there)).with_texture(picture.texture, covering(picture.size, screen.size())));
            painter.rect_filled(screen, rounded, Color32::WHITE.gamma_multiply(0.18 * (lit - 1.0).clamp(0.0, 1.0) * picture.there));
        }
        // Smooths the screen's edge.
        painter.rect_stroke(screen, rounded, Stroke::new(1.0, Color32::from_rgb(0x08, 0x08, 0x07)), StrokeKind::Middle);
        painter.rect_stroke(body, corner, Stroke::new(1.3, metal), StrokeKind::Outside);

        for camera in &self.cameras {
            let camera = Rect::from_min_size(screen.min + camera.min.to_vec2() * unit, camera.size() * unit);
            if camera.width() > screen.width() * 0.3 {
                let round = (camera.height() * 0.5).round() as u8;
                painter.rect_filled(camera, CornerRadius { nw: 0, ne: 0, sw: round, se: round }, Color32::BLACK);
            } else {
                // Android gives the whole area up to the screen's edge; the lens is at its far end.
                let lens = camera.width().min(camera.height());
                let area = Rect::from_min_max(pos2(camera.min.x, camera.max.y - lens), camera.max);
                let radius = (lens * 0.375).max(1.7);
                let reach = (area.size() / 2.0 - Vec2::splat(lens / 2.0)).max(Vec2::ZERO);
                let ends = [area.center() - reach, area.center() + reach];
                painter.circle_filled(ends[0], radius, Color32::BLACK);
                if reach != Vec2::ZERO {
                    // Two lenses side by side share one long hole.
                    painter.line_segment(ends, Stroke::new(radius * 2.0, Color32::BLACK));
                    painter.circle_filled(ends[1], radius, Color32::BLACK);
                }
            }
        }
        if bezels {
            let y = (body.min.y + screen.min.y) / 2.0;
            let glass = Color32::from_rgb(0x36, 0x34, 0x2f);
            painter.rect_filled(Rect::from_center_size(pos2(body.center().x, y), vec2(0.16 * unit, 1.6)), CornerRadius::same(1), glass);
            painter.circle_filled(pos2(body.center().x + 0.2 * unit, y), 1.3, glass);
        }
    }

    /// The screen's colours from top to bottom: the wallpaper's, or evening light. Dark glass while the phone is away.
    fn light(&self, lit: f32) -> [Color32; 3] {
        let (dark, on) = match self.wallpaper {
            Some(colors) => (colors.map(|color| mix(color, well(), 0.42)), colors.map(|color| mix(color, Color32::WHITE, 0.06))),
            None => (
                [Color32::from_rgb(0x2b, 0x28, 0x22), Color32::from_rgb(0x1f, 0x1d, 0x19), Color32::from_rgb(0x14, 0x13, 0x10)],
                [AMBER, Color32::from_rgb(0xc4, 0x68, 0x4c), Color32::from_rgb(0x3a, 0x1d, 0x22)],
            ),
        };
        let more = (lit - 1.0).clamp(0.0, 1.0) * 0.25;
        std::array::from_fn(|index| mix(mix(dark[index], on[index], lit.clamp(0.0, 1.0)), Color32::WHITE, more))
    }
}

/// The part of a picture of `size` that fills `room`: the middle, without what does not fit.
pub fn covering(size: Vec2, room: Vec2) -> Rect {
    let scale = (room.x / size.x.max(1.0)).max(room.y / size.y.max(1.0));
    Rect::from_center_size(pos2(0.5, 0.5), vec2(room.x / (size.x * scale), room.y / (size.y * scale)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.005
    }

    #[test]
    fn a_phone_looks_as_it_says() {
        let seen = Seen { width: 1440, height: 3120, corner: Some(144), cutouts: &[[648, 0, 792, 144]], colors: &[0x102030] };
        let phone = Device::new(Some(seen), "", "Pixel");
        assert!(close(phone.height, 2.167) && close(phone.corner, 0.1));
        assert!(close(phone.cameras[0].center().x, 0.5) && close(phone.cameras[0].max.y, 0.1));
        assert_eq!(phone.wallpaper.unwrap()[0], Color32::from_rgb(0x10, 0x20, 0x30));
        assert_eq!(phone.side, phone.ends);
    }

    #[test]
    fn an_outline_has_the_lens_not_its_area() {
        let seen = Seen { width: 1440, height: 3120, corner: Some(144), cutouts: &[[648, 0, 792, 200]], colors: &[0x102030] };
        let outline = Device::new(Some(seen), "", "").outline(1.0);
        let lens = outline.cameras[0];
        assert!(close(lens.width(), 0.075) && close(lens.height(), 0.075) && close(lens.center().x, 0.5));
        assert!(outline.round > outline.corner && close(outline.height, 2.167));
    }

    #[test]
    fn a_wallpaper_fills_the_screen() {
        // One that is wider, for the home screens beside this one, loses its sides.
        let wide = covering(vec2(200.0, 200.0), vec2(50.0, 100.0));
        assert!(close(wide.width(), 0.5) && close(wide.height(), 1.0) && close(wide.center().x, 0.5));
        let tall = covering(vec2(100.0, 400.0), vec2(50.0, 100.0));
        assert!(close(tall.width(), 1.0) && close(tall.height(), 0.5));
    }

    #[test]
    fn a_tablet_stands_up() {
        let lying = Seen { width: 2560, height: 1600, ..Seen::default() };
        let tablet = Device::seen(Seen { cutouts: &[[1230, 0, 1330, 60]], ..lying }, 0.03).unwrap();
        assert!(close(tablet.height, 1.6) && close(tablet.cameras[0].min.x, 0.0) && close(tablet.cameras[0].center().y, 0.8));
        assert!(Device::seen(lying, 0.03).unwrap().is_tablet());
    }

    #[test]
    fn nonsense_is_left_out() {
        assert!(Device::seen(Seen::default(), 0.1).is_none());
        assert!(Device::seen(Seen { width: 100, height: 4000, ..Seen::default() }, 0.1).is_none());
        let cutouts = [[0, 0, 1080, 2400], [500, 80, 400, 0], [5000, 0, 5100, 90]];
        let odd = Seen { width: 1080, height: 2400, corner: Some(9000), cutouts: &cutouts, colors: &[] };
        let phone = Device::seen(odd, 0.1).unwrap();
        assert!(phone.cameras.is_empty() && phone.corner <= 0.25);
    }

    #[test]
    fn a_silent_phone_is_guessed() {
        let ultra = Device::guess("Samsung SM-S928B", "Work");
        let older = Device::guess("Samsung SM-A750F", "Old phone");
        let pixel = Device::guess("", "Rui's Pixel 9");
        assert!(ultra.corner < pixel.corner && !ultra.cameras.is_empty());
        assert!(older.cameras.is_empty() && older.ends > 3.0 * older.side);
        assert!(Device::guess("Samsung SM-X910", "").is_tablet());
        assert!(!Device::guess("", "").cameras.is_empty());
    }
}
