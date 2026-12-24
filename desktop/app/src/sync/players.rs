//! What plays on the phones and on this PC, on both.

use std::io::Cursor;
use std::sync::Arc;
use std::time::Instant;

use image::codecs::jpeg::JpegEncoder;
use lumen_link::message::{base64, Media, Player};

/// How wide a cover is that goes to a phone.
const COVER: u32 = 160;

/// Hears what plays on this PC, whenever it changes.
pub type Events = Arc<dyn Fn(Media) + Send + Sync>;

/// What plays on a phone, and when it said so.
#[derive(Clone, Debug)]
pub struct Heard {
    pub media: Arc<Media>,
    pub at: Instant,
}

impl Heard {
    pub fn new(media: Media) -> Heard {
        Heard { media: Arc::new(media), at: Instant::now() }
    }

    /// Where `player` is now, in milliseconds.
    pub fn position(&self, player: &Player) -> Option<u64> {
        let gone = if player.playing { self.at.elapsed().as_millis() as u64 } else { 0 };
        let position = player.position?.saturating_add(gone);
        Some(player.length.map_or(position, |length| position.min(length)))
    }
}

/// A picture file as a cover that goes to a phone: small, in base64.
pub fn cover(file: &[u8]) -> Option<String> {
    let mut reader = image::ImageReader::new(Cursor::new(file)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(8192), Some(8192), Some(256 * 1024 * 1024));
    reader.limits(limits);
    let picture = reader.decode().ok()?.thumbnail(COVER, COVER).into_rgb8();
    let mut small = Vec::new();
    JpegEncoder::new_with_quality(&mut small, 82).encode_image(&picture).ok()?;
    Some(base64::encode(&small))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn time_goes_on_while_it_plays_and_stops_at_the_end() {
        let player = Player { playing: true, position: Some(1000), length: Some(5000), ..Player::default() };
        let mut heard = Heard::new(Media { players: vec![player.clone()] });
        heard.at = Instant::now() - Duration::from_secs(2);
        assert!((3000..3200).contains(&heard.position(&player).unwrap()));
        assert_eq!(heard.position(&Player { playing: false, ..player.clone() }), Some(1000));
        heard.at = Instant::now() - Duration::from_secs(60);
        assert_eq!(heard.position(&player), Some(5000));
    }

    #[test]
    fn covers_are_small_jpegs() {
        let mut file = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(900, 600, image::Rgba([200, 10, 10, 255])).write_to(&mut file, image::ImageFormat::Png).unwrap();
        let small = base64::decode(&cover(file.get_ref()).unwrap()).unwrap();
        let picture = image::load_from_memory(&small).unwrap();
        assert_eq!((picture.width(), picture.height()), (160, 107));
        assert_eq!(cover(b"nothing"), None);
    }
}
