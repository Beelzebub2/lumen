//! The phone, drawn as it looks. The numbers come from Lumen, which draws the same phone in its own window.

use windows_core::{Error, Interface, Result};

use crate::bindings::{BitmapImage, BitmapSource, CreateRandomAccessStreamOverStream, IRandomAccessStream, SHCreateMemStream};
use crate::message::Picture;

const SPACE: &str = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
const BLACK: &str = "#080807";
const METAL: &str = "#7D7466";

impl Picture {
    /// Any phone, for when there is none.
    pub fn blank() -> Picture {
        Picture { height: 2.1, corner: 0.07, round: 0.09, side: 0.02, ends: 0.02, cameras: Vec::new(), colors: [0x4a4844, 0x33312e, 0x1f1e1c] }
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
    format!(
        r#"<Border xmlns="{SPACE}" Width="{:.2}" Height="{:.2}" CornerRadius="{:.2}" Background="{BLACK}" BorderBrush="{METAL}" BorderThickness="1" Padding="{:.2},{:.2}">
<Grid CornerRadius="{:.2}">
<Grid.Background><LinearGradientBrush StartPoint="0.4,0" EndPoint="0.6,1"><GradientStop Color="{top}" Offset="0"/><GradientStop Color="{middle}" Offset="0.5"/><GradientStop Color="{bottom}" Offset="1"/></LinearGradientBrush></Grid.Background>
{cameras}</Grid></Border>"#,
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
    const DEFAULT: i32 = 0;
    let bytes = std::fs::read(path)?;
    let memory = unsafe { SHCreateMemStream(bytes.as_ptr(), bytes.len() as u32) }.ok_or_else(Error::empty)?;
    let mut stream = std::ptr::null_mut();
    unsafe { CreateRandomAccessStreamOverStream(memory.as_raw(), DEFAULT, &IRandomAccessStream::IID, &mut stream) }.ok()?;
    let stream = unsafe { IRandomAccessStream::from_raw(stream) };
    let image = BitmapImage::new()?;
    image.cast::<BitmapSource>()?.SetSourceAsync(&stream)?;
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_fits_and_has_its_colours() {
        let picture = Picture { height: 2.0, side: 0.0, ends: 0.0, corner: 0.1, round: 0.1, cameras: vec![[0.47, 0.03, 0.06, 0.06]], colors: [0xff0000, 0xff00, 0xff] };
        let markup = markup(&picture, 100.0, 100.0);
        assert!(markup.contains(r#"Width="52.00" Height="102.00""#), "{markup}");
        assert!(markup.contains("#FF0000") && markup.contains("#0000FF"));
        assert_eq!(markup.matches(r#"Background="Black""#).count(), 1);
    }

    #[test]
    fn nonsense_still_draws() {
        let picture = Picture { height: f32::NAN, side: -1.0, ends: f32::INFINITY, cameras: vec![[f32::NAN; 4]; 9], colors: [u32::MAX; 3], ..Picture::default() };
        let markup = markup(&picture, 72.0, 120.0).replace(SPACE, "");
        assert!(!markup.contains("NaN") && !markup.contains("inf") && markup.contains("#FFFFFF"), "{markup}");
        assert_eq!(markup.matches(r#"Background="Black""#).count(), 4);
    }
}
