//! Copied pictures: from what is on the clipboard to a file small enough to send to a phone, and from a phone's file to
//! the pixels to put there. Both can take a moment: call these from a thread of their own.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{ImageFormat, ImageReader, Limits, Rgb, RgbImage, RgbaImage};
use lumen_link::MAX_PICTURE;

use super::clipboard;

/// A picture someone copied. The program it was copied in hands it over only when asked, and that takes it a moment, so
/// this only says that there is one.
#[derive(Hash)]
pub struct Copied(u64);

/// What a phone's picture is put on the clipboard as.
pub type Paste = RgbaImage;

const JPEG_QUALITY: u8 = 90;
/// No side of a picture from a phone may be longer: a small file could otherwise unpack to gigabytes.
const LONGEST_SIDE: u32 = 16_384;
const MOST_PIXELS: u64 = 100_000_000;

/// The picture last sent or received. Putting a phone's picture on the clipboard looks like any other copy, and it must
/// not go back to the phone.
static LAST: Mutex<Option<u64>> = Mutex::new(None);

impl Copied {
    pub fn now() -> Copied {
        static COPIES: AtomicU64 = AtomicU64::new(0);
        Copied(COPIES.fetch_add(1, Ordering::Relaxed))
    }
}

/// Keeps `picture` in mind as the one both sides have, and says whether it was not that already.
pub fn remember(picture: &RgbaImage) -> bool {
    let mut hasher = DefaultHasher::new();
    (picture.dimensions(), picture.as_raw()).hash(&mut hasher);
    let picture = hasher.finish();
    LAST.lock().unwrap().replace(picture) != Some(picture)
}

/// Something other than a picture was copied since.
pub fn forget() {
    *LAST.lock().unwrap() = None;
}

/// The picture on the clipboard as a file, unless a phone has it already.
pub fn to_send(_copied: &Copied) -> Option<Vec<u8>> {
    let picture = clipboard::picture()?;
    if !remember(&picture) {
        return None;
    }
    to_file(&picture).inspect_err(|error| log::warn!("Could not pack a copied picture: {error}")).ok()?
}

/// The picture as a PNG, or a JPEG when that would be too large to send, shrunk if even that is.
fn to_file(picture: &RgbaImage) -> image::ImageResult<Option<Vec<u8>>> {
    let mut png = Cursor::new(Vec::new());
    picture.write_to(&mut png, ImageFormat::Png)?;
    if png.get_ref().len() <= MAX_PICTURE {
        return Ok(Some(png.into_inner()));
    }
    let mut picture = on_white(picture);
    for _ in 0..8 {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY).encode_image(&picture)?;
        if jpeg.len() <= MAX_PICTURE {
            return Ok(Some(jpeg));
        }
        // A picture's file shrinks about as its area does.
        let scale = (MAX_PICTURE as f64 / jpeg.len() as f64).sqrt() * 0.95;
        let side = |side: u32| ((side as f64 * scale) as u32).max(1);
        picture = imageops::resize(&picture, side(picture.width()), side(picture.height()), FilterType::Triangle);
    }
    Ok(None)
}

/// The picture, solid: what shows through is white.
fn on_white(picture: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [red, green, blue, alpha] = picture.get_pixel(x, y).0;
        let solid = |value: u8| ((value as u32 * alpha as u32 + 255 * (255 - alpha as u32) + 127) / 255) as u8;
        Rgb([solid(red), solid(green), solid(blue)])
    })
}

/// A phone's picture, unpacked.
pub fn to_paste(file: &[u8]) -> Option<Paste> {
    let picture = (|| {
        let open = || ImageReader::new(Cursor::new(file)).with_guessed_format();
        let (width, height) = open()?.into_dimensions()?;
        if width as u64 * height as u64 > MOST_PIXELS {
            return Err(image::ImageError::Limits(image::error::LimitError::from_kind(image::error::LimitErrorKind::DimensionError)));
        }
        let mut limits = Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(LONGEST_SIDE), Some(LONGEST_SIDE));
        let mut reader = open()?;
        reader.limits(limits);
        Ok(reader.decode()?.into_rgba8())
    })();
    picture.inspect_err(|error| log::warn!("Could not read a phone's picture: {error}")).ok()
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn a_copied_picture_goes_out_as_png_and_comes_back_the_same() {
        let picture = RgbaImage::from_fn(21, 9, |x, y| Rgba([200, y as u8 * 20, x as u8 * 9, 255 - x as u8]));
        let sent = to_file(&picture).unwrap().unwrap();
        assert!(sent.starts_with(b"\x89PNG"));
        assert_eq!(to_paste(&sent).unwrap(), picture);
    }

    #[test]
    fn a_picture_too_large_as_png_is_sent_as_a_smaller_jpeg() {
        // Noise does not compress, so this is about 12 MB as PNG.
        let picture = RgbaImage::from_fn(2000, 2000, |x, y| {
            let value = (x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77)).wrapping_mul(0xC2B2_AE3D);
            let [a, b, c, _] = (value ^ value >> 15).to_le_bytes();
            Rgba([a, b, c, 255])
        });
        let sent = to_file(&picture).unwrap().unwrap();
        assert!(sent.starts_with(b"\xff\xd8\xff"));
        assert!(sent.len() <= MAX_PICTURE && sent.len() > MAX_PICTURE / 3, "{} bytes", sent.len());
        let back = to_paste(&sent).unwrap();
        assert_eq!(back.width(), back.height(), "it keeps its shape");
    }

    #[test]
    fn what_shows_through_is_white_in_a_jpeg() {
        let picture = RgbaImage::from_raw(2, 1, vec![0, 0, 0, 0, 10, 20, 30, 255]).unwrap();
        assert_eq!(on_white(&picture).into_raw(), [255, 255, 255, 10, 20, 30]);
    }

    #[test]
    fn broken_pictures_are_refused() {
        assert!(to_paste(b"\x89PNG\r\n\x1a\nbroken").is_none());
        assert!(to_paste(b"not a picture").is_none());
    }

    #[test]
    fn a_phones_picture_does_not_go_back_to_it() {
        let picture = RgbaImage::from_pixel(3, 3, Rgba([1, 2, 3, 255]));
        assert!(remember(&picture));
        assert!(!remember(&picture), "it is on the clipboard now, as if someone had copied it");
        forget();
        assert!(remember(&picture), "copied again after something else");
    }
}
