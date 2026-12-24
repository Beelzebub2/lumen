//! Pictures that come with notifications: who one is from, what it shows, the app's icon, a player's buttons. They come
//! from a phone, so their size is checked before anything is made of them, and they are only ever kept in memory. Each is
//! read once, away from the window thread, and every window that shows it makes its own texture of it.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::sync::{Arc, Mutex, Weak};

use egui::epaint::RectShape;
use egui::{pos2, vec2, Color32, ColorImage, Context, CornerRadius, Id, Painter, Rect, TextureHandle, TextureId, TextureOptions, Vec2};
use image::{ImageReader, Limits, RgbaImage};
use lumen_link::message::{shown_file, Notification};

/// The largest side of a picture that is read at all, and of one that is kept.
const MAX_READ: u32 = 4096;
const MAX_KEPT: u32 = 1280;
/// Textures not drawn for this many frames make room for new ones.
const FORGOTTEN: u64 = 120;

/// A picture, cheap to copy.
#[derive(Clone)]
pub struct Art(Arc<Inner>);

struct Inner {
    /// The same for the same file, so a picture that is sent again is known.
    id: u64,
    /// With its colours multiplied by how much of them is there.
    image: RgbaImage,
}

impl PartialEq for Art {
    fn eq(&self, other: &Art) -> bool {
        self.0.id == other.0.id
    }
}

impl std::fmt::Debug for Art {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Art({}x{})", self.0.image.width(), self.0.image.height())
    }
}

/// Pictures that are still shown somewhere, by the hash of their file: a chat sends the same face with every message.
static KNOWN: Mutex<Vec<(u64, Weak<Inner>)>> = Mutex::new(Vec::new());

impl Art {
    /// Reads a PNG or JPEG file.
    pub fn read(file: &[u8]) -> Option<Art> {
        let mut hasher = DefaultHasher::new();
        file.hash(&mut hasher);
        let id = hasher.finish();
        let known = KNOWN.lock().unwrap().iter().find(|(known, _)| *known == id).and_then(|(_, art)| art.upgrade());
        if let Some(art) = known {
            return Some(Art(art));
        }
        let mut reader = ImageReader::new(Cursor::new(file)).with_guessed_format().ok()?;
        let mut limits = Limits::default();
        (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(MAX_READ), Some(MAX_READ), Some(96 << 20));
        reader.limits(limits);
        let mut image = reader.decode().ok()?.into_rgba8();
        for pixel in image.pixels_mut() {
            let [r, g, b, a] = pixel.0;
            pixel.0 = Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
        }
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let longest = width.max(height);
        if longest > MAX_KEPT {
            let part = |side: u32| (side * MAX_KEPT / longest).max(1);
            image = image::imageops::thumbnail(&image, part(width), part(height));
        }
        let art = Arc::new(Inner { id, image });
        let mut known = KNOWN.lock().unwrap();
        known.retain(|(_, art)| art.strong_count() > 0);
        known.push((id, Arc::downgrade(&art)));
        Some(Art(art))
    }

    pub fn size(&self) -> Vec2 {
        vec2(self.0.image.width() as f32, self.0.image.height() as f32)
    }

    /// Fills `rect` with the picture, cut to its shape and rounded.
    pub fn paint(&self, painter: &Painter, rect: Rect, radius: f32, tint: Color32) {
        let size = self.size();
        let scale = (rect.width() / size.x).max(rect.height() / size.y);
        let pixels = scale * painter.ctx().pixels_per_point();
        let texture = self.texture(painter.ctx(), pixels);
        let seen = rect.size() / (size * scale);
        let uv = Rect::from_center_size(pos2(0.5, 0.5), seen);
        painter.add(RectShape::filled(rect, CornerRadius::same(radius.round() as u8), tint).with_texture(texture, uv));
    }

    /// The picture as a texture, drawn at `scale` display pixels for each of its own. The graphics card only looks at
    /// four pixels for each it draws, so a much larger picture is first made smaller.
    fn texture(&self, ctx: &Context, scale: f32) -> TextureId {
        let shrink = if scale < 0.67 { scale } else { 1.0 };
        let part = |side: u32| ((side as f32 * shrink).round() as u32).max(1);
        let (width, height) = (part(self.0.image.width()), part(self.0.image.height()));
        let pass = ctx.cumulative_pass_nr();
        let textures: Textures = ctx.data_mut(|data| data.get_temp_mut_or_default::<Textures>(Id::unique("lumen-art")).clone());
        let mut textures = textures.0.lock().unwrap();
        if let Some((texture, last)) = textures.get_mut(&(self.0.id, width)) {
            *last = pass;
            return texture.id();
        }
        textures.retain(|_, (_, last)| *last + FORGOTTEN > pass);
        let pixels = |image: &RgbaImage| ColorImage::from_rgba_premultiplied([image.width() as usize, image.height() as usize], image.as_raw());
        let image = if shrink < 1.0 { pixels(&image::imageops::thumbnail(&self.0.image, width, height)) } else { pixels(&self.0.image) };
        let texture = ctx.load_texture("art", image, TextureOptions::LINEAR);
        let id = texture.id();
        textures.insert((self.0.id, width), (texture, pass));
        id
    }
}

/// What a window made of the pictures it shows, each with the frame it was last drawn in.
#[derive(Clone, Default)]
struct Textures(Arc<Mutex<HashMap<(u64, u32), (TextureHandle, u64)>>>);

/// The pictures of a notification, read.
#[derive(Clone, Debug, Default)]
pub struct Arts {
    pub avatar: Option<Art>,
    pub picture: Option<Art>,
    /// One for each of its buttons.
    pub actions: Vec<Option<Art>>,
}

impl Arts {
    /// Takes the pictures out of a notification.
    pub fn take(notification: &mut Notification) -> Arts {
        let read = |text: Option<String>| Art::read(&shown_file(&text?)?);
        Arts {
            avatar: read(notification.avatar.take()),
            picture: read(notification.picture.take()),
            actions: notification.actions.iter_mut().map(|action| read(action.icon.take())).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::message::{base64, Action};

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        RgbaImage::from_pixel(width, height, image::Rgba(color)).write_to(&mut file, image::ImageFormat::Png).unwrap();
        file.into_inner()
    }

    #[test]
    fn a_large_picture_is_kept_smaller_and_in_shape() {
        let art = Art::read(&png(2000, 1000, [9, 9, 9, 255])).unwrap();
        assert_eq!(art.size(), vec2(1280.0, 640.0));
        assert_eq!(Art::read(b"\x89PNG\r\n\x1a\nnothing"), None);
    }

    #[test]
    fn a_picture_sent_again_is_the_same_one() {
        let file = png(4, 4, [255, 0, 0, 128]);
        let (first, again) = (Art::read(&file).unwrap(), Art::read(&file).unwrap());
        assert!(Arc::ptr_eq(&first.0, &again.0));
        // Half of it is there, so half of its red is.
        assert!((126..=130).contains(&first.0.image.get_pixel(0, 0).0[0]));
    }

    #[test]
    fn pictures_leave_the_notification_they_came_with() {
        let text = base64::encode(&png(2, 2, [1, 2, 3, 255]));
        let action = |icon| Action { icon, ..Default::default() };
        let mut notification = Notification { avatar: Some(text.clone()), picture: Some("%%".into()), actions: vec![action(None), action(Some(text))], ..Default::default() };
        let arts = Arts::take(&mut notification);
        assert!(arts.avatar.is_some() && arts.picture.is_none() && arts.actions[0].is_none() && arts.actions[1].is_some());
        assert!(notification.avatar.is_none() && notification.picture.is_none() && notification.actions[1].icon.is_none());
    }
}
