//! Lumen's look, the same tokens as the phone's viewer page and the website: warm near-black surfaces told apart by
//! their tone rather than by lines, amber for the one thing to do and for what is on, Geist for text.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align, Color32, FontData, FontDefinitions, FontFamily, FontId, Galley, Painter, Stroke, Style, Visuals};

pub const BG: Color32 = Color32::from_rgb(0x0e, 0x0d, 0x0b);
pub const WELL: Color32 = Color32::from_rgb(0x09, 0x08, 0x07);
pub const SURFACE: Color32 = Color32::from_rgb(0x1a, 0x18, 0x15);
pub const RAISED: Color32 = Color32::from_rgb(0x26, 0x23, 0x1e);
pub const HIGH: Color32 = Color32::from_rgb(0x34, 0x30, 0x29);
pub const HAIRLINE: Color32 = Color32::from_rgb(0x2e, 0x2b, 0x26);
pub const TEXT: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xea);
pub const MUTED: Color32 = Color32::from_rgb(0xab, 0xa6, 0x9c);
pub const FAINT: Color32 = Color32::from_rgb(0x93, 0x8d, 0x83);
/// What is on: a surface with amber's warmth in it.
pub const WARM: Color32 = Color32::from_rgb(0x36, 0x2a, 0x1a);
pub const AMBER: Color32 = Color32::from_rgb(0xed, 0xb8, 0x6f);
pub const AMBER_HOVER: Color32 = Color32::from_rgb(0xf2, 0xc5, 0x82);
pub const ON_AMBER: Color32 = Color32::from_rgb(0x2b, 0x1c, 0x08);
pub const LIVE: Color32 = Color32::from_rgb(0xeb, 0x6e, 0x63);
pub const DANGER: Color32 = Color32::from_rgb(0xf0, 0x7c, 0x70);
pub const DANGER_HOVER: Color32 = Color32::from_rgb(0xf4, 0x93, 0x88);
pub const ON_DANGER: Color32 = Color32::from_rgb(0x2c, 0x0c, 0x08);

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

/// Installs Geist at the three weights the design uses: 400 for text, 500 for labels, 600 for headings.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, weight) in [("geist", 400.0), ("geist-medium", 500.0), ("geist-semibold", 600.0)] {
        let mut tweak = egui::epaint::text::FontTweak::default();
        tweak.coords.push("wght", weight);
        fonts.font_data.insert(name.into(), std::sync::Arc::new(FontData::from_static(GEIST).tweak(tweak)));
    }
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.entry(family).or_default().insert(0, "geist".into());
    }
    // Each weight falls back to egui's own fonts for symbols Geist lacks.
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (family, face) in [(MEDIUM, "geist-medium"), (SEMIBOLD, "geist-semibold")] {
        let mut chain = vec![face.to_string()];
        chain.extend(fallback.iter().skip(1).cloned());
        fonts.families.insert(FontFamily::Name(family.into()), chain);
    }
    ctx.set_fonts(fonts);

    let mut style = Style::default();
    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = WELL;
    visuals.faint_bg_color = SURFACE;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = AMBER;
    visuals.selection.bg_fill = AMBER.linear_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, AMBER);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, HAIRLINE);
    visuals.widgets.inactive.bg_fill = WELL;
    visuals.widgets.inactive.weak_bg_fill = WELL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, HAIRLINE);
    visuals.widgets.hovered.bg_fill = RAISED;
    visuals.widgets.hovered.weak_bg_fill = RAISED;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, HAIRLINE);
    visuals.widgets.active.bg_fill = HIGH;
    visuals.widgets.active.weak_bg_fill = HIGH;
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

/// The ease-out curve of the CSS (`cubic-bezier(0.2, 0, 0, 1)`): a quick start that settles slowly.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}
