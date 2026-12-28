//! The phones' notifications as Lumen's window lists them: what the privacy settings let each one say, with a button
//! that dismisses it.

use std::path::Path;
use std::time::Duration;

use egui::{pos2, vec2, Color32, CornerRadius, FontId, Id, Rect, Role, Sense, Stroke, TextureId, Ui, WidgetInfo};

use super::Request;
use crate::sync::Item;
use crate::ui::ago;
use crate::ui::form::{Card, Page};
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look};
use crate::update::now_ms;

/// The app's icon, and the room around what a row holds.
const ICON: f32 = 40.0;
const SIDE: f32 = 16.0;
/// An app's icon is no larger than this; a picture that claims to be is left alone.
const LARGEST_ICON: u32 = 512;

/// A subheading with a small button at the end of its line, when there is something to press.
pub fn heading(ui: &mut Ui, page: &Page, title: &str, button: Option<&str>) -> bool {
    let top = ui.cursor().min.y;
    page.subheading(ui, title);
    let Some(label) = button else { return false };
    let look = Look { height: 30.0, radius: 10, font: theme::medium(12.5), padding: 12.0, min_width: 0.0, ..Look::small(Kind::Ghost) };
    let width = widgets::button_width(ui, label, &look);
    let rect = Rect::from_min_size(pos2(page.left + page.width - width, top - 9.0), vec2(width, look.height));
    ui.push_id(title, |ui| widgets::button_in(ui, rect, label, &look, true)).inner.clicked()
}

/// What stands in the list's place while it is empty.
pub fn nothing(ui: &mut Ui, page: &Page, title: &str, detail: &str) {
    let mut card = Card::begin(ui, page);
    card.icon(&icons::BELL, false).text(ui, title, detail);
    card.end(ui);
}

/// A group of notifications. `from` says which phone one is from, where that needs saying.
pub fn list<'a>(ui: &mut Ui, page: &Page, items: impl Iterator<Item = &'a Item>, from: impl Fn(&str) -> Option<String>, requests: &mut Vec<Request>) {
    let now = now_ms();
    let mut card = Card::begin(ui, page);
    for item in items {
        if one(ui, page, &mut card, item, from(&item.phone), now) {
            requests.push(Request::Dismiss(item.phone.clone(), item.key.clone()));
        }
    }
    card.end(ui);
    // Keeps "5 minutes ago" true while the page stays open.
    ui.ctx().request_repaint_after(Duration::from_secs(30));
}

/// One notification. Returns true when it was dismissed.
fn one(ui: &mut Ui, page: &Page, card: &mut Card, item: &Item, phone: Option<String>, now: u64) -> bool {
    const BUTTON: f32 = 30.0;
    let (title, text) = said(item);
    let left = page.left + SIDE + ICON + 14.0;
    let width = page.left + page.width - SIDE - BUTTON - 8.0 - left;
    let lay = |ui: &Ui, text: &str, font: FontId, color: Color32, rows: usize| {
        let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width);
        job.wrap.max_rows = rows;
        ui.painter().layout_job(job)
    };
    let source = match phone {
        Some(phone) => format!("{} · {phone} · {}", item.app_name, ago(now, item.time)),
        None => format!("{} · {}", item.app_name, ago(now, item.time)),
    };
    let label = format!("{source}: {title}. {text}");
    let source = lay(ui, &source, theme::medium(12.0), FAINT, 1);
    let title = lay(ui, title, theme::semibold(14.5), TEXT, 1);
    let text = lay(ui, text, theme::regular(13.0), MUTED, 2);
    let words = source.size().y + 3.0 + title.size().y + if text.text().is_empty() { 0.0 } else { 2.0 + text.size().y };
    let picture_size = item.picture.as_ref().map(|picture| {
        let pic_w = width.clamp(48.0, 280.0);
        let size = picture.size();
        (pic_w, (pic_w * size.y / size.x).clamp(48.0, 180.0))
    });
    let content = words + picture_size.map_or(0.0, |(_, h)| 10.0 + h);
    let rect = card.row(ui, (content + 28.0).max(ICON + 28.0));
    let id = Id::unique(("notification", &item.phone, &item.key));
    ui.interact(rect, id, Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, &label));

    let tile = Rect::from_min_size(rect.min + vec2(SIDE - 2.0, 14.0), vec2(ICON, ICON));
    match (&item.avatar, icon(ui, item)) {
        (Some(avatar), app_icon) => {
            avatar.paint(ui.painter(), tile, tile.width() / 2.0, Color32::WHITE);
            if let Some(app_icon) = app_icon {
                let side = (ICON * 0.44).round();
                let badge = Rect::from_min_size(tile.max - vec2(side - 3.0, side - 3.0), vec2(side, side));
                ui.painter().circle_filled(badge.center(), side / 2.0 + 2.0, surface());
                ui.painter().image(app_icon, badge, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        }
        (None, Some(picture)) => {
            ui.painter().image(picture, tile, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        (None, None) => {
            ui.painter().rect_filled(tile, CornerRadius::same(14), high());
            let letter = item.app_name.chars().next().unwrap_or('?').to_uppercase().to_string();
            ui.painter().text(tile.center(), egui::Align2::CENTER_CENTER, letter, theme::semibold(16.0), MUTED);
        }
    }

    let mut y = if picture_size.is_some() { rect.min.y + 14.0 } else { rect.center().y - words / 2.0 };
    for (galley, after) in [(source, 3.0), (title, 2.0), (text, 0.0)] {
        let tall = galley.size().y;
        ui.painter().galley(pos2(left, y), galley, TEXT);
        y += tall + after;
    }
    if let (Some(picture), Some((pic_w, pic_h))) = (&item.picture, picture_size) {
        let place = Rect::from_min_size(pos2(left, y + 10.0), vec2(pic_w, pic_h));
        picture.paint(ui.painter(), place, 10.0, Color32::WHITE);
        ui.painter().rect_stroke(place, CornerRadius::same(10), Stroke::new(1.0, Color32::from_white_alpha(14)), egui::StrokeKind::Inside);
    }

    let button = Rect::from_min_size(pos2(rect.max.x - 10.0 - BUTTON, rect.min.y + 10.0), vec2(BUTTON, BUTTON));
    let look = IconLook { size: BUTTON, icon: 15.0, radius: 10, stroke: 1.7, border: false, danger: false, on: false, dim: false };
    widgets::icon_button(ui, id.with("dismiss"), button, &icons::CLOSE, look, "Dismiss").clicked()
}

/// A notification's title and text. The app's name stands above them already, so one that has no other title starts
/// with its text.
fn said(item: &Item) -> (&str, &str) {
    if item.title == item.app_name && !item.text.is_empty() { (&item.text, "") } else { (&item.title, &item.text) }
}

/// The app's icon as a texture, loaded once per window.
fn icon(ui: &Ui, item: &Item) -> Option<TextureId> {
    let path = item.icon.as_ref()?;
    let id = Id::unique(("app-icon", &item.app));
    if let Some(loaded) = ui.data(|data| data.get_temp::<Option<egui::TextureHandle>>(id)) {
        return loaded.map(|texture| texture.id());
    }
    let texture = read_icon(path).map(|image| ui.ctx().load_texture(format!("icon-{}", item.app), image, egui::TextureOptions::LINEAR));
    let shown = texture.as_ref().map(egui::TextureHandle::id);
    ui.data_mut(|data| data.insert_temp(id, texture));
    shown
}

fn read_icon(path: &Path) -> Option<egui::ColorImage> {
    let file = std::fs::read(path).ok()?;
    // A PNG names its size right after its signature. It came from a phone, so it is looked at before anything is
    // unpacked.
    let side = |at: usize| file.get(at..at + 4).map(|bytes| u32::from_be_bytes(bytes.try_into().expect("four bytes")));
    let size = (side(16)?, side(20)?);
    if !(1..=LARGEST_ICON).contains(&size.0) || !(1..=LARGEST_ICON).contains(&size.1) {
        return None;
    }
    let (width, height, pixels) = crate::ui::brand::decode_png(&file)?;
    Some(egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, text: &str) -> Item {
        Item {
            phone: "phone".into(),
            key: "key".into(),
            app: "com.chat".into(),
            app_name: "Chat".into(),
            title: title.into(),
            text: text.into(),
            time: 0,
            icon: None,
            avatar: None,
            picture: None,
        }
    }

    #[test]
    fn a_feed_row_with_picture_grows_to_fit_it() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(160, 90, image::Rgba([20, 130, 210, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let art = crate::notes::art::Art::read(&png.into_inner()).unwrap();
        let plain = item("Ana", "📷 Photo");
        let photo = Item { avatar: Some(art.clone()), picture: Some(art), ..plain.clone() };
        let row_height = |entry: &Item| {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut height = 0.0;
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let page = Page { left: 0.0, width: 520.0, sizes: crate::ui::form::Sizes::MOUSE };
                let mut card = Card::begin(ui, &page);
                let top = ui.cursor().min.y;
                one(ui, &page, &mut card, entry, None, 0);
                height = ui.cursor().min.y - top;
                card.end(ui);
            })
            .textures_delta
            .clear();
            height
        };
        let (h_plain, h_photo) = (row_height(&plain), row_height(&photo));
        assert!(h_photo > h_plain + 100.0, "{h_plain} vs {h_photo}");
    }

    #[test]
    fn the_app_is_not_named_twice() {
        assert_eq!(said(&item("Ana", "Lunch?")), ("Ana", "Lunch?"));
        assert_eq!(said(&item("Chat", "New notification")), ("New notification", ""));
        assert_eq!(said(&item("Chat", "")), ("Chat", ""));
    }

    #[test]
    fn a_huge_icon_is_left_alone() {
        let folder = std::env::temp_dir().join(format!("lumen-icon-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("icon.png");
        std::fs::write(&path, crate::ui::brand::BRAND_PNG).unwrap();
        assert_eq!(read_icon(&path).unwrap().resolution(), [128, 128]);
        let mut huge = crate::ui::brand::BRAND_PNG.to_vec();
        huge[16..20].copy_from_slice(&60_000u32.to_be_bytes());
        std::fs::write(&path, huge).unwrap();
        assert!(read_icon(&path).is_none());
        std::fs::write(&path, b"\x89PNG").unwrap();
        assert!(read_icon(&path).is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
