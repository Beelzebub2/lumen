//! The phone, drawn as it looks. The numbers come from Lumen, which draws the same phone in its own window.

use windows_core::{Error, Interface, Result};

use crate::bindings::{BitmapImage, BitmapSource, CreateRandomAccessStreamOverStream, IRandomAccessStream, SHCreateMemStream};
use crate::message::Picture;

const SPACE: &str = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
const X_SPACE: &str = "http://schemas.microsoft.com/winfx/2006/xaml";
const BLACK: &str = "#080807";
const METAL: &str = "#7D7466";

impl Picture {
    /// Any phone, for when there is none.
    pub fn blank() -> Picture {
        Picture {
            height: 2.1,
            corner: 0.07,
            round: 0.09,
            side: 0.02,
            ends: 0.02,
            cameras: Vec::new(),
            colors: [0x4a4844, 0x33312e, 0x1f1e1c],
            lit: false,
            wallpaper: None,
        }
    }
}

/// The markup of `picture`, as large as it fits in `width` by `height`.
pub fn markup(picture: &Picture, width: f32, height: f32) -> String {
    let within = |value: f32, least: f32, most: f32| if value.is_finite() { value.clamp(least, most) } else { least };
    let tall = within(picture.height, 1.0, 4.0);
    let (side, ends) = (within(picture.side, 0.0, 0.2), within(picture.ends, 0.0, 0.5));
    let unit = (width / (1.0 + 2.0 * side)).min(height / (tall + 2.0 * ends));
    let body = ((1.0 + 2.0 * side) * unit, (tall + 2.0 * ends) * unit);
    let round = |value: f32| within(value, 0.0, 0.5) * unit;
    let [top, middle, bottom] = picture.colors.map(|color| format!("#{:06X}", color & 0xff_ffff));
    let cameras: String = picture
        .cameras
        .iter()
        .take(4)
        .map(|&[left, top, wide, high]| {
            let (left, top) = (within(left, 0.0, 1.0) * unit, within(top, 0.0, tall) * unit);
            let (wide, high) = (within(wide, 0.0, 1.0) * unit, within(high, 0.0, 1.0) * unit);
            format!(
                r#"<Border Background="Black" Width="{wide:.2}" Height="{high:.2}" CornerRadius="{:.2}" Margin="{left:.2},{top:.2},0,0" HorizontalAlignment="Left" VerticalAlignment="Top"/>"#,
                wide.min(high) / 2.0
            )
        })
        .collect();
    let wallpaper = if picture.wallpaper.is_some() {
        let opacity = if picture.lit { "1" } else { "0.58" };
        format!(
            r#"<Border x:Name="Wallpaper" CornerRadius="{:.2}"><Border.Background><ImageBrush Stretch="UniformToFill" AlignmentX="Center" AlignmentY="Center" Opacity="{opacity}"/></Border.Background></Border>"#,
            round(picture.corner),
        )
    } else {
        String::new()
    };
    format!(
        r#"<Border xmlns="{SPACE}" xmlns:x="{X_SPACE}" Width="{:.2}" Height="{:.2}" CornerRadius="{:.2}" Background="{BLACK}" BorderBrush="{METAL}" BorderThickness="1" Padding="{:.2},{:.2}">
<Grid CornerRadius="{:.2}">
<Grid.Background><LinearGradientBrush StartPoint="0.4,0" EndPoint="0.6,1"><GradientStop Color="{top}" Offset="0"/><GradientStop Color="{middle}" Offset="0.5"/><GradientStop Color="{bottom}" Offset="1"/></LinearGradientBrush></Grid.Background>
{wallpaper}{cameras}</Grid></Border>"#,
        body.0 + 2.0,
        body.1 + 2.0,
        round(picture.round),
        side * unit,
        ends * unit,
        round(picture.corner),
    )
}

/// The picture in a file. The file is read at once and let go, since several notifications may share one icon.
pub fn load(path: &str) -> Result<BitmapImage> {
    load_bytes(&std::fs::read(path)?)
}

/// The picture in `bytes`, loaded straight from memory.
pub fn load_bytes(bytes: &[u8]) -> Result<BitmapImage> {
    if bytes.is_empty() {
        return Err(Error::empty());
    }
    const DEFAULT: i32 = 0;
    let memory = unsafe { SHCreateMemStream(bytes.as_ptr(), bytes.len() as u32) }.ok_or_else(Error::empty)?;
    let mut stream = std::ptr::null_mut();
    unsafe { CreateRandomAccessStreamOverStream(memory.as_raw(), DEFAULT, &IRandomAccessStream::IID, &mut stream) }.ok()?;
    let stream = unsafe { IRandomAccessStream::from_raw(stream) };
    let image = BitmapImage::new()?;
    image.cast::<BitmapSource>()?.SetSourceAsync(&stream)?;
    Ok(image)
}

/// Decodes standard RFC 4648 base64, ignoring ASCII whitespace. Returns `None` on invalid input.
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let val = |byte: u8| match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let clean: Vec<u8> = input.bytes().filter(|byte| !byte.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Some(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for (index, chunk) in clean.as_chunks::<4>().0.iter().enumerate() {
        let last = index + 1 == clean.len() / 4;
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        match (chunk[2], chunk[3]) {
            (b'=', b'=') if last => {
                if (b & 0x0f) != 0 {
                    return None;
                }
            }
            (c, b'=') if last => {
                let c = val(c)?;
                if (c & 0x03) != 0 {
                    return None;
                }
                out.push((b << 4) | (c >> 2));
            }
            (c, d) => {
                let (c, d) = (val(c)?, val(d)?);
                out.push((b << 4) | (c >> 2));
                out.push((c << 6) | d);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_fits_and_has_its_colours() {
        let picture = Picture {
            height: 2.0,
            side: 0.0,
            ends: 0.0,
            corner: 0.1,
            round: 0.1,
            cameras: vec![[0.47, 0.03, 0.06, 0.06]],
            colors: [0xff0000, 0xff00, 0xff],
            lit: true,
            wallpaper: None,
        };
        let markup = markup(&picture, 100.0, 100.0);
        assert!(markup.contains(r#"Width="52.00" Height="102.00""#), "{markup}");
        assert!(markup.contains("#FF0000") && markup.contains("#0000FF"));
        assert!(!markup.contains(r#"x:Name="Wallpaper""#));
        assert_eq!(markup.matches(r#"Background="Black""#).count(), 1);
    }

    #[test]
    fn a_wallpaper_sits_under_the_camera_and_dims_when_away() {
        let mut picture = Picture {
            height: 2.0,
            side: 0.0,
            ends: 0.0,
            corner: 0.1,
            round: 0.1,
            cameras: vec![[0.47, 0.03, 0.06, 0.06]],
            colors: [0x102030; 3],
            lit: true,
            wallpaper: Some("/9j/".into()),
        };
        let lit = markup(&picture, 76.0, 128.0);
        let wallpaper_at = lit.find(r#"x:Name="Wallpaper""#).expect("wallpaper layer");
        let camera_at = lit.find(r#"Background="Black""#).expect("camera layer");
        assert!(lit.contains("ImageBrush") && lit.contains(r#"Opacity="1""#) && wallpaper_at < camera_at, "{lit}");
        picture.lit = false;
        let away = markup(&picture, 76.0, 128.0);
        assert!(away.contains(r#"Opacity="0.58""#), "{away}");
    }

    #[test]
    fn decodes_valid_base64_and_rejects_bad_input() {
        assert_eq!(decode_base64(""), Some(Vec::new()));
        assert_eq!(decode_base64("Zg=="), Some(b"f".to_vec()));
        assert_eq!(decode_base64("Zm8="), Some(b"fo".to_vec()));
        assert_eq!(decode_base64("Zm9v\r\n"), Some(b"foo".to_vec()));
        assert_eq!(decode_base64("/9j/"), Some(vec![0xff, 0xd8, 0xff]));
        assert_eq!(decode_base64("abc"), None);
        assert_eq!(decode_base64("ab=c"), None);
        assert_eq!(decode_base64("Zh=="), None);
        assert_eq!(decode_base64("Zm9="), None);
        assert_eq!(decode_base64("****"), None);
    }

    #[test]
    fn nonsense_still_draws() {
        let picture = Picture { height: f32::NAN, side: -1.0, ends: f32::INFINITY, cameras: vec![[f32::NAN; 4]; 9], colors: [u32::MAX; 3], ..Picture::default() };
        let markup = markup(&picture, 72.0, 120.0).replace(SPACE, "").replace(X_SPACE, "");
        assert!(!markup.contains("NaN") && !markup.contains("inf") && markup.contains("#FFFFFF"), "{markup}");
        assert_eq!(markup.matches(r#"Background="Black""#).count(), 4);
    }
}
