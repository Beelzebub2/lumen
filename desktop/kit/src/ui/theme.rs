//! Lumen's look, the same tokens as the phone's viewer page and the website: warm near-black surfaces told apart by
//! their tone rather than by lines, amber for the one thing to do and for what is on, Geist for text.
//!
//! The surfaces come in two themes, [`wear`] says which: the usual dark one, and one for AMOLED screens, whose grounds
//! are black, so that most of the screen is off.

use std::cell::Cell;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align, Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Galley, Id, Painter, Stroke, Style, Ui, Visuals};

use super::widgets::mix;

pub const TEXT: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xea);
pub const MUTED: Color32 = Color32::from_rgb(0xab, 0xa6, 0x9c);
pub const FAINT: Color32 = Color32::from_rgb(0x93, 0x8d, 0x83);
pub const AMBER: Color32 = Color32::from_rgb(0xed, 0xb8, 0x6f);
pub const AMBER_HOVER: Color32 = Color32::from_rgb(0xf2, 0xc5, 0x82);
pub const ON_AMBER: Color32 = Color32::from_rgb(0x2b, 0x1c, 0x08);
pub const LIVE: Color32 = Color32::from_rgb(0xeb, 0x6e, 0x63);
pub const DANGER: Color32 = Color32::from_rgb(0xf0, 0x7c, 0x70);
pub const DANGER_HOVER: Color32 = Color32::from_rgb(0xf4, 0x93, 0x88);
pub const ON_DANGER: Color32 = Color32::from_rgb(0x2c, 0x0c, 0x08);

/// What everything stands on, from the back to the front.
struct Grounds {
    bg: Color32,
    /// Sunk into what is around it: the list on the left, and fields to type in.
    well: Color32,
    /// The bar at the bottom of the phone's screen.
    bar: Color32,
    surface: Color32,
    raised: Color32,
    high: Color32,
    hairline: Color32,
    /// What is on: a surface with amber's warmth in it.
    warm: Color32,
}

const DARK: Grounds = Grounds {
    bg: Color32::from_rgb(0x0e, 0x0d, 0x0b),
    well: Color32::from_rgb(0x09, 0x08, 0x07),
    bar: Color32::from_rgb(0x15, 0x14, 0x11),
    surface: Color32::from_rgb(0x1a, 0x18, 0x15),
    raised: Color32::from_rgb(0x26, 0x23, 0x1e),
    high: Color32::from_rgb(0x34, 0x30, 0x29),
    hairline: Color32::from_rgb(0x2e, 0x2b, 0x26),
    warm: Color32::from_rgb(0x36, 0x2a, 0x1a),
};

const AMOLED: Grounds = Grounds {
    bg: Color32::BLACK,
    well: Color32::BLACK,
    bar: Color32::BLACK,
    surface: Color32::from_rgb(0x13, 0x12, 0x10),
    raised: Color32::from_rgb(0x20, 0x1e, 0x1a),
    high: Color32::from_rgb(0x2f, 0x2c, 0x26),
    hairline: Color32::from_rgb(0x2a, 0x27, 0x22),
    warm: Color32::from_rgb(0x2e, 0x23, 0x15),
};

thread_local! {
    /// How far what this thread draws has gone over to the AMOLED theme, from 0 to 1.
    static BLACK: Cell<f32> = const { Cell::new(0.0) };
}

fn ground(which: fn(&Grounds) -> Color32) -> Color32 {
    mix(which(&DARK), which(&AMOLED), BLACK.get())
}

pub fn bg() -> Color32 {
    ground(|grounds| grounds.bg)
}

pub fn well() -> Color32 {
    ground(|grounds| grounds.well)
}

pub fn bar() -> Color32 {
    ground(|grounds| grounds.bar)
}

pub fn surface() -> Color32 {
    ground(|grounds| grounds.surface)
}

pub fn raised() -> Color32 {
    ground(|grounds| grounds.raised)
}

pub fn high() -> Color32 {
    ground(|grounds| grounds.high)
}

pub fn hairline() -> Color32 {
    ground(|grounds| grounds.hairline)
}

pub fn warm() -> Color32 {
    ground(|grounds| grounds.warm)
}

/// The line between two grounds that only their tone tells apart in the dark theme, and that are both black in the
/// AMOLED one. Clear where it isn't needed.
pub fn edge() -> Color32 {
    hairline().gamma_multiply(BLACK.get())
}

/// Has this interface, and all that the thread draws until the next call, wear the AMOLED theme or the usual one. Called
/// at the start of every frame; one turns into the other within a moment.
pub fn wear(ui: &mut Ui, amoled: bool) {
    let ctx = ui.ctx().clone();
    let black = ctx.animate_bool_with_time(Id::unique("amoled"), amoled, motion(0.35));
    BLACK.set(black);
    // egui's own parts, such as hints and the text cursor, have their colours in its style.
    let worn = ctx.data_mut(|data| std::mem::replace(data.get_temp_mut_or(Id::unique("amoled-worn"), None), Some(black)));
    if worn != Some(black) {
        dress(&ctx);
        ui.set_style(ctx.global_style());
    }
}

const MEDIUM: &str = "medium";
const SEMIBOLD: &str = "semibold";

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// A heading, laid out on one line and cut short with "…" where it would leave `width`. Large Geist wants its letters
/// closer together.
pub fn headline(painter: &Painter, text: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = heading(text, size, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    painter.layout_job(job)
}

/// A heading that goes on to as many lines as it takes. One that is `Align::Center` goes around the place it is drawn at.
pub fn headlines(painter: &Painter, text: &str, size: f32, color: Color32, width: f32, align: Align) -> Arc<Galley> {
    let mut job = heading(text, size, color);
    job.halign = align;
    job.wrap.max_width = width;
    painter.layout_job(job)
}

fn heading(text: &str, size: f32, color: Color32) -> LayoutJob {
    let format = TextFormat {
        extra_letter_spacing: -(size * 0.028),
        line_height: Some((size * 1.12).round()),
        ..TextFormat::simple(semibold(size), color)
    };
    LayoutJob::single_section(text.to_string(), format)
}

/// Geist, as shipped with the phone app (SIL Open Font License).
const GEIST: &[u8] = include_bytes!("../../assets/geist.ttf");

/// System fallback fonts for emoji and symbols Geist lacks, read once per process so every window shares them.
fn fallback_fonts() -> &'static [(String, Arc<FontData>)] {
    static LOADED: std::sync::OnceLock<Vec<(String, Arc<FontData>)>> = std::sync::OnceLock::new();
    LOADED.get_or_init(load_fallback_fonts)
}

#[cfg(windows)]
fn load_fallback_fonts() -> Vec<(String, Arc<FontData>)> {
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let dir = root.join("Fonts");
    // Emoji comes before symbols so emoji-capable codepoints like U+26A0 render in colour.
    [("system-emoji", "seguiemj.ttf"), ("system-symbols", "seguisym.ttf"), ("system-ui", "segoeui.ttf")]
        .into_iter()
        .filter_map(|(name, file)| Some((name.to_string(), Arc::new(FontData::from_owned(std::fs::read(dir.join(file)).ok()?)))))
        .collect()
}

#[cfg(target_os = "linux")]
fn load_fallback_fonts() -> Vec<(String, Arc<FontData>)> {
    let slots = [
        (
            "system-emoji",
            &[
                "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf",
                "/usr/share/fonts/noto/NotoColorEmoji.ttf",
                "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf",
            ][..],
        ),
        (
            "system-symbols",
            &[
                "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
                "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
                "/usr/share/fonts/truetype/noto/NotoSansSymbols-Regular.ttf",
                "/usr/share/fonts/noto/NotoSansSymbols-Regular.ttf",
            ][..],
        ),
        (
            "system-ui",
            &["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/noto/NotoSans-Regular.ttf"][..],
        ),
    ];
    slots
        .into_iter()
        .filter_map(|(name, paths)| {
            let bytes = paths.iter().find_map(|path| std::fs::read(path).ok())?;
            Some((name.to_string(), Arc::new(FontData::from_owned(bytes))))
        })
        .collect()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn load_fallback_fonts() -> Vec<(String, Arc<FontData>)> {
    Vec::new()
}

/// Installs Geist at the three weights the design uses: 400 for text, 500 for labels, 600 for headings.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, weight) in [("geist", 400.0), ("geist-medium", 500.0), ("geist-semibold", 600.0)] {
        let mut tweak = egui::epaint::text::FontTweak::default();
        tweak.coords.push("wght", weight);
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(GEIST).tweak(tweak)));
    }
    let fallbacks = fallback_fonts();
    for (name, data) in fallbacks {
        fonts.font_data.insert(name.clone(), Arc::clone(data));
    }
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let chain = fonts.families.entry(family).or_default();
        chain.insert(0, "geist".into());
        chain.extend(fallbacks.iter().map(|(name, _)| name.clone()));
    }
    // Each weight falls back to system emoji and symbol fonts for characters Geist lacks.
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, face) in [(MEDIUM, "geist-medium"), (SEMIBOLD, "geist-semibold")] {
        let mut chain = vec![face.to_string()];
        chain.extend(fallback.iter().skip(1).cloned());
        fonts.families.insert(FontFamily::Name(family.into()), chain);
    }
    ctx.set_fonts(fonts);
    dress(ctx);
}

/// Gives egui's own parts the colours of the theme this thread wears.
fn dress(ctx: &Context) {
    let mut style = Style::default();
    let mut visuals = Visuals::dark();
    visuals.panel_fill = bg();
    visuals.window_fill = surface();
    visuals.extreme_bg_color = well();
    visuals.faint_bg_color = surface();
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = AMBER;
    visuals.selection.bg_fill = AMBER.linear_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, AMBER);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, hairline());
    visuals.widgets.inactive.bg_fill = well();
    visuals.widgets.inactive.weak_bg_fill = well();
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, hairline());
    visuals.widgets.hovered.bg_fill = raised();
    visuals.widgets.hovered.weak_bg_fill = raised();
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, hairline());
    visuals.widgets.active.bg_fill = high();
    visuals.widgets.active.weak_bg_fill = high();
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, AMBER);
    visuals.text_cursor.stroke = Stroke::new(2.0, AMBER);
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.text_styles = [
        (egui::TextStyle::Heading, FontId::proportional(28.0)),
        (egui::TextStyle::Body, FontId::proportional(14.5)),
        (egui::TextStyle::Button, FontId::proportional(15.0)),
        (egui::TextStyle::Small, FontId::proportional(12.5)),
        (egui::TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    ctx.set_global_style(style);
}

static ANIMATIONS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Tells the theme whether the system wants animations, for systems where it is learned another way (Android's
/// animator duration scale). Call before the first draw; later calls change nothing.
pub fn set_animations_on(on: bool) {
    let _ = ANIMATIONS.set(on);
}

/// Whether the system wants animations; elsewhere than Windows, what [`set_animations_on`] said (on by default).
#[cfg(not(windows))]
pub fn animations_on() -> bool {
    true
}

/// Whether Windows' "Animation effects" setting is on; when off, transitions finish at once.
#[cfg(windows)]
pub fn animations_on() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut on = windows::core::BOOL(1);
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as *mut _), Default::default())
    };
    ok.is_err() || on.as_bool()
}

/// Seconds for a transition: `normal` when animations are on, none otherwise.
pub fn motion(normal: f32) -> f32 {
    if *ANIMATIONS.get_or_init(animations_on) {
        normal
    } else {
        0.0
    }
}

/// The ease-in curve of the CSS (`cubic-bezier(0.05, 0.7, 0.1, 1)`), close enough for short UI moves.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(4)
}

/// An overshooting ease, like the web page's spring curve.
pub fn spring(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.70158 * 1.2;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

/// The ease-out curve of the CSS (`cubic-bezier(0.2, 0, 0, 1)`): a quick start that settles slowly.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spring_ends_where_it_should() {
        assert!((spring(1.0) - 1.0).abs() < 1e-6);
        assert!(spring(0.0).abs() < 1e-6);
        assert!(spring(0.6) > 1.0, "it overshoots on the way");
    }

    /// The contrast between two colours, as WCAG has it.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let light = |color: Color32| {
            let [r, g, b, _] = egui::Rgba::from(color).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        light(a).max(light(b)) / light(a).min(light(b))
    }

    #[test]
    fn text_reads_well_in_both_themes() {
        for grounds in [&DARK, &AMOLED] {
            let on = |ground: Color32, texts: &[Color32]| {
                for text in texts {
                    assert!(contrast(*text, ground) >= 4.5, "{text:?} on {ground:?}: {}", contrast(*text, ground));
                }
            };
            for ground in [grounds.bg, grounds.well, grounds.bar, grounds.surface] {
                on(ground, &[TEXT, MUTED, FAINT, AMBER, DANGER]);
            }
            on(grounds.warm, &[TEXT, MUTED, AMBER]);
            // Cards and what is on them stand apart by their tone alone.
            for (back, front) in [(grounds.bg, grounds.surface), (grounds.surface, grounds.raised), (grounds.raised, grounds.high)] {
                assert!(contrast(back, front) > 1.08, "{front:?} on {back:?}: {}", contrast(back, front));
            }
        }
    }

    #[test]
    fn the_amoled_theme_leaves_the_screen_off() {
        BLACK.set(1.0);
        assert_eq!((bg(), well(), bar()), (Color32::BLACK, Color32::BLACK, Color32::BLACK));
        assert_eq!(edge(), hairline());
        BLACK.set(0.0);
        assert_eq!((bg(), edge()), (DARK.bg, Color32::TRANSPARENT));
    }

    #[test]
    fn emoji_and_symbol_fallbacks_resolve_without_tofu() {
        let ctx = Context::default();
        install(&ctx);
        let sample = "Reply 👍 👎 ⚠️ ⚠ ❗ 📷 Photo";
        let mut glyphs_by_font: Vec<Vec<(char, bool, bool)>> = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for font in [regular(14.0), medium(13.0), semibold(14.5)] {
                let galley = ui.painter().layout_no_wrap(sample.to_string(), font, MUTED);
                let glyphs = galley.rows.iter().flat_map(|row| row.glyphs.iter()).map(|glyph| (glyph.chr, glyph.is_color, !glyph.uv_rect.is_nothing())).collect();
                glyphs_by_font.push(glyphs);
            }
        });
        assert!(!output.textures_delta.set.is_empty());
        output.textures_delta.clear();
        for glyphs in &glyphs_by_font {
            for &(chr, _is_color, has_pixels) in glyphs {
                assert_ne!(chr, '\u{FFFD}', "replacement char in {glyphs:?}");
                if !chr.is_whitespace() && chr != '\u{FE0F}' {
                    assert!(has_pixels, "missing glyph pixels for {chr:?} (U+{:04X})", chr as u32);
                }
            }
            for ascii in ['R', 'e', 'p', 'l', 'y'] {
                let found = glyphs.iter().find(|&&(chr, _, _)| chr == ascii).expect("ascii glyph");
                assert!(!found.1, "ASCII {ascii:?} should render from Geist, not colour font");
            }
            #[cfg(windows)]
            for emoji in ['👍', '👎', '⚠', '❗', '📷'] {
                let found = glyphs.iter().find(|&&(chr, _, _)| chr == emoji).unwrap_or_else(|| panic!("missing emoji {emoji:?}"));
                assert!(found.1 && found.2, "emoji {emoji:?} (U+{:04X}) should be a colour glyph with pixels, got {found:?}", emoji as u32);
            }
        }
    }
}
