//! Lumen's icon, drawn into any window.

use egui::{pos2, Id, Rect, Ui};

use super::theme::AMBER;

/// Lumen's icon, 128 pixels square, as a PNG.
pub const BRAND_PNG: &[u8] = include_bytes!("../../assets/128x128.png");

/// Loads Lumen's icon as a texture every window can draw; once per egui context.
pub fn install(ctx: &egui::Context) {
    if let Some((width, height, rgba)) = decode_png(BRAND_PNG) {
        let image = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &rgba);
        let texture = ctx.load_texture("lumen-brand", image, egui::TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(Id::unique("lumen-brand"), texture));
    }
}

/// Draws the app icon into `rect`.
pub fn brand_mark(ui: &Ui, rect: Rect) {
    brand_mark_tinted(ui, rect, egui::Color32::WHITE);
}

/// Draws the app icon into `rect`, its colours multiplied by `tint`.
pub fn brand_mark_tinted(ui: &Ui, rect: Rect, tint: egui::Color32) {
    let texture: Option<egui::TextureHandle> = ui.ctx().data(|data| data.get_temp(Id::unique("lumen-brand")));
    if let Some(texture) = texture {
        ui.painter().image(texture.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
    } else {
        ui.painter().rect_filled(rect, egui::CornerRadius::same(5), AMBER);
    }
}

pub fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    buffer.truncate(info.buffer_size());
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    Some((info.width, info.height, buffer))
}
