//! The sky behind a phone: its wallpaper's colours as evening light that fades into the window's ground. Each phone
//! brings its own, so its page looks like that phone. The colours are toned until white text reads well on them,
//! whatever the wallpaper.

use egui::{pos2, Color32, Mesh, Painter, Rect};

use super::theme::bg;
use super::widgets::mix;

/// How light each part of the sky is (relative luminance, 0 to 1). Text on it needs these low.
const TONES: [f32; 3] = [0.105, 0.125, 0.075];

/// Lumen's own dusk, for a phone that has not said what it looks like.
const DUSK: [Color32; 3] = [Color32::from_rgb(0x5b, 0x63, 0xa8), Color32::from_rgb(0xc4, 0x74, 0x5c), Color32::from_rgb(0x4a, 0x2c, 0x4e)];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sky {
    /// At the top, in the light, and what the light turns into.
    colors: [Color32; 3],
}

impl Default for Sky {
    fn default() -> Sky {
        Sky::new(None)
    }
}

impl Sky {
    /// The sky of a phone with these wallpaper colours, the strongest first.
    pub fn new(wallpaper: Option<[Color32; 3]>) -> Sky {
        let from = wallpaper.unwrap_or(DUSK);
        Sky { colors: std::array::from_fn(|index| toned(from[index], DUSK[index], TONES[index])) }
    }

    /// The same, from colours as 0xRRGGBB.
    pub fn of(colors: &[u32]) -> Sky {
        Sky::new(wallpaper(colors))
    }

    /// The sky on the way from this one to `other`.
    pub fn towards(&self, other: &Sky, t: f32) -> Sky {
        Sky { colors: std::array::from_fn(|index| mix(self.colors[index], other.colors[index], t)) }
    }

    /// Fills `rect`, from its top edge to where the sky is gone at its bottom. `strength` runs from 0 to 1.
    pub fn paint(&self, painter: &Painter, rect: Rect, strength: f32) {
        if strength > 0.0 && rect.is_positive() {
            painter.add(self.mesh(rect, strength));
        }
    }

    /// The triangles that [`Self::paint`] draws, always as many.
    pub fn mesh(&self, rect: Rect, strength: f32) -> Mesh {
        const ACROSS: u32 = 20;
        const DOWN: u32 = 28;
        let mut mesh = Mesh::default();
        for row in 0..=DOWN {
            for column in 0..=ACROSS {
                let (u, v) = (column as f32 / ACROSS as f32, row as f32 / DOWN as f32);
                mesh.colored_vertex(pos2(rect.min.x + rect.width() * u, rect.min.y + rect.height() * v), mix(bg(), self.at(u, v), strength));
                if row > 0 && column > 0 {
                    let here = row * (ACROSS + 1) + column;
                    let above = here - ACROSS - 1;
                    mesh.add_triangle(above - 1, above, here - 1);
                    mesh.add_triangle(above, here, here - 1);
                }
            }
        }
        mesh
    }

    /// The colour at a place in the sky: `u` from left to right and `v` from top to bottom, both 0 to 1.
    pub fn at(&self, u: f32, v: f32) -> Color32 {
        let [high, light, low] = self.colors;
        // The light stands to the right, a little above the middle.
        let away = (((u - 0.78) * 0.9).powi(2) + ((v - 0.46) * 1.25).powi(2)).sqrt();
        let sky = mix(high, low, smooth((v - 0.1) * 1.1));
        let sky = mix(light, sky, smooth(away / 0.62));
        mix(sky, bg(), smooth((v - 0.34) / 0.66))
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A wallpaper's colours as Android gives them, one to three, made into three.
pub fn wallpaper(colors: &[u32]) -> Option<[Color32; 3]> {
    let color = |index: usize| colors.get(index).map(|rgb| Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, *rgb as u8));
    let first = color(0)?;
    let second = color(1).unwrap_or(mix(first, Color32::BLACK, 0.3));
    Some([first, second, color(2).unwrap_or(mix(second, Color32::BLACK, 0.4))])
}

/// `color` made as light as `tone`, keeping its hue. A grey one takes a little of `tint`.
fn toned(color: Color32, tint: Color32, tone: f32) -> Color32 {
    let [r, g, b] = [color.r(), color.g(), color.b()];
    let (most, least) = (r.max(g).max(b) as f32, r.min(g).min(b) as f32);
    let colourful = if most > 0.0 { (most - least) / most } else { 0.0 };
    // Black, white and grey have no hue to keep.
    let color = mix(color, tint, 0.45 * (1.0 - colourful / 0.25).clamp(0.0, 1.0));
    let linear = [color.r(), color.g(), color.b()].map(to_linear);
    let scale = tone / luminance(linear).max(0.002);
    let [r, g, b] = linear.map(|channel| from_linear((channel * scale).min(0.42)));
    Color32::from_rgb(r, g, b)
}

fn to_linear(channel: u8) -> f32 {
    (channel as f32 / 255.0).powf(2.2)
}

fn from_linear(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::super::theme::TEXT;
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |color: Color32| luminance([color.r(), color.g(), color.b()].map(to_linear)) + 0.05;
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn text_reads_on_every_wallpaper() {
        let wallpapers: [&[u32]; 9] = [
            &[],
            &[0xffffff],
            &[0x000000],
            &[0xffff00, 0x00ffff, 0xffffff],
            &[0x00ff00, 0xccff00],
            &[0x808080, 0xc0c0c0, 0x404040],
            &[0x6a7fb5, 0xc98a7a, 0x2b2440],
            &[0xff0000, 0x0000ff, 0xff00ff],
            &[0xfff4e0, 0xffd0a0],
        ];
        // What is said more quietly on the sky.
        for colors in wallpapers {
            let sky = Sky::of(colors);
            for step in 0..=20 {
                for down in 0..=20 {
                    let ground = sky.at(step as f32 / 20.0, down as f32 / 20.0);
                    let quiet = mix(ground, TEXT, super::super::widgets::QUIET);
                    assert!(contrast(TEXT, ground) >= 5.0, "{colors:x?}: {ground:?} {}", contrast(TEXT, ground));
                    assert!(contrast(quiet, ground) >= 4.0, "{colors:x?}: {ground:?} {}", contrast(quiet, ground));
                }
            }
        }
    }

    #[test]
    fn a_colour_keeps_its_hue() {
        let blue = toned(Color32::from_rgb(0x20, 0x40, 0xf0), DUSK[0], 0.1);
        assert!(blue.b() > blue.r() && blue.b() > blue.g());
        let pale = toned(Color32::from_rgb(0xff, 0xd0, 0xa0), DUSK[0], 0.1);
        assert!(pale.r() > pale.g() && pale.g() > pale.b());
    }

    #[test]
    fn the_sky_ends_in_the_ground() {
        assert_eq!(Sky::default().at(0.3, 1.0), bg());
    }
}
