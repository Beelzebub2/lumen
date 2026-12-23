//! Copied pictures: from what programs put on the clipboard to a file small enough to send to a phone, and from a
//! phone's file to the bitmap every program can paste. Windows' own codecs (WIC) do the work, which can take a
//! moment: call these from a thread of their own.

use lumen_link::MAX_PICTURE;
use windows::core::{Interface, Result, GUID};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppBGRA,
    IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IStream, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;

/// What the clipboard held.
#[derive(Hash)]
pub enum Copied {
    /// A PNG file.
    Png(Vec<u8>),
    /// A JPEG file (`JFIF` or `image/jpeg`).
    Jpeg(Vec<u8>),
    /// A device-independent bitmap: its header, its colours, its pixels.
    Dib(Vec<u8>),
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
/// The size of the header a bitmap has in a file but not on the clipboard.
const FILE_HEADER: usize = 14;
const INFO_HEADER: usize = 40;
const BI_BITFIELDS: u32 = 3;
const JPEG_QUALITY: f32 = 0.9;
/// No side of a picture from a phone may be longer: a small file could otherwise unpack to gigabytes.
const LONGEST_SIDE: u32 = 16_384;
const MOST_PIXELS: u64 = 100_000_000;

const JPEG: &[u8] = b"\xff\xd8\xff";
/// Pixel count above which opaque bitmaps skip lossless PNG encoding and go straight to JPEG.
const DIRECT_JPEG_PIXELS: u64 = 500_000;

/// Reads `(width, height, bits_per_pixel)` from a clipboard DIB header.
fn dib_info(dib: &[u8]) -> Option<(u32, u32, u16)> {
    let long = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = long(0)? as usize;
    if header < INFO_HEADER {
        return None;
    }
    let width = long(4)?;
    let height = (long(8)? as i32).unsigned_abs();
    let bpp = (long(12)? >> 16) as u16;
    Some((width, height, bpp))
}

fn dib_has_transparency(dib: &[u8]) -> bool {
    let Some((width, height, bpp)) = dib_info(dib) else { return false };
    if bpp != 32 {
        return false;
    }
    let Some(header) = dib.get(0..4).and_then(|b| Some(u32::from_le_bytes(b.try_into().ok()?) as usize)) else { return false };
    let compression = dib.get(16..20).and_then(|b| Some(u32::from_le_bytes(b.try_into().ok()?))).unwrap_or(0);
    let masks = if header == INFO_HEADER && compression == BI_BITFIELDS { 12 } else { 0 };
    let start = header + masks;
    let total = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    let Some(pixels) = dib.get(start..start.saturating_add(total)) else { return false };
    let (mut any_nonzero, mut any_below_255) = (false, false);
    for px in pixels.chunks_exact(4) {
        let a = px[3];
        if a > 0 {
            any_nonzero = true;
        }
        if a < 255 {
            any_below_255 = true;
        }
        if any_nonzero && any_below_255 {
            return true;
        }
    }
    // Classic 32-bit BGRX screenshots leave every alpha byte 0: treat them as opaque.
    false
}

/// The picture as a PNG, or a JPEG when that would be too large to send, shrunk if even that is.
pub fn to_send(copied: Copied) -> Option<Vec<u8>> {
    let (file, skip_png) = match copied {
        Copied::Png(file) if !file.starts_with(PNG) => return None,
        Copied::Png(file) if file.len() <= MAX_PICTURE => return Some(file),
        Copied::Png(file) => (file, false),
        Copied::Jpeg(file) if !file.starts_with(JPEG) => return None,
        Copied::Jpeg(file) if file.len() <= MAX_PICTURE => return Some(file),
        Copied::Jpeg(file) => (file, true),
        Copied::Dib(dib) => {
            let (width, height, bpp) = dib_info(&dib)?;
            let skip_png = (width as u64).saturating_mul(height as u64) > DIRECT_JPEG_PIXELS
                && (bpp <= 24 || !dib_has_transparency(&dib));
            (bitmap_file(&dib)?, skip_png)
        }
    };
    let sent = (|| {
        let codecs = Codecs::new()?;
        let picture = codecs.decode(&file)?;
        if !skip_png {
            let png = codecs.encode(&picture, &GUID_ContainerFormatPng, &GUID_WICPixelFormat32bppBGRA)?;
            if png.len() <= MAX_PICTURE {
                return Ok(Some(png));
            }
        }
        let mut picture = if skip_png { picture } else { codecs.on_white(&picture)? };
        for _ in 0..8 {
            let jpeg = codecs.encode(&picture, &GUID_ContainerFormatJpeg, &GUID_WICPixelFormat24bppBGR)?;
            if jpeg.len() <= MAX_PICTURE {
                return Ok(Some(jpeg));
            }
            // A picture's file shrinks about as its area does.
            let scale = (MAX_PICTURE as f64 / jpeg.len() as f64).sqrt() * 0.95;
            picture = codecs.shrink(&picture, scale)?;
        }
        Ok(None)
    })();
    sent.unwrap_or_else(|error: windows::core::Error| {
        log::warn!("Could not read a copied picture: {error}");
        None
    })
}

/// A phone's picture as a device-independent bitmap, see-through parts on white, using a single output buffer.
pub fn to_paste(file: &[u8]) -> Option<Vec<u8>> {
    let dib = (|| {
        let codecs = Codecs::new()?;
        let picture = codecs.convert(&codecs.decode(file)?, &GUID_WICPixelFormat32bppBGRA)?;
        let (width, height) = size(&picture)?;
        let stride = width as usize * 4;
        let pixel_bytes = stride * height as usize;
        let mut dib = vec![0u8; INFO_HEADER + pixel_bytes];
        for (slot, value) in dib[..INFO_HEADER]
            .chunks_exact_mut(4)
            .zip([INFO_HEADER as u32, width, height, 1 | 32 << 16, 0, pixel_bytes as u32, 0, 0, 0, 0])
        {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        let pixels = &mut dib[INFO_HEADER..];
        unsafe { picture.CopyPixels(std::ptr::null(), stride as u32, pixels)? };
        if !file.starts_with(JPEG) {
            blend_on_white(pixels);
        }
        flip_rows(pixels, stride, height as usize);
        Ok(dib)
    })();
    dib.map_err(|error: windows::core::Error| log::warn!("Could not read a phone's picture: {error}")).ok()
}

fn blend_on_white(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = pixel[3] as u32;
        if alpha < 255 {
            for value in &mut pixel[..3] {
                *value = ((*value as u32 * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
}

fn flip_rows(pixels: &mut [u8], stride: usize, height: usize) {
    if stride == 0 || height <= 1 {
        return;
    }
    for row in 0..height / 2 {
        let top = row * stride;
        let bottom = (height - 1 - row) * stride;
        let (head, tail) = pixels.split_at_mut(bottom);
        head[top..top + stride].swap_with_slice(&mut tail[..stride]);
    }
}

/// A clipboard bitmap as a .bmp file.
fn bitmap_file(dib: &[u8]) -> Option<Vec<u8>> {
    let long = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let header = long(0)? as usize;
    if header < INFO_HEADER {
        return None;
    }
    let bits = long(14 - 2)? >> 16;
    let masks = if header == INFO_HEADER && long(16)? == BI_BITFIELDS { 12 } else { 0 };
    let colours = match (long(32)? as usize, bits) {
        (0, 1..=8) => 1 << bits,
        (used, _) => used.min(256),
    };
    let pixels = FILE_HEADER + header + masks + colours * 4;
    let length = FILE_HEADER + dib.len();
    if pixels >= length {
        return None;
    }
    let mut file = Vec::with_capacity(length);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&u32::try_from(length).ok()?.to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&(pixels as u32).to_le_bytes());
    file.extend_from_slice(dib);
    Some(file)
}

fn size(picture: &IWICBitmapSource) -> Result<(u32, u32)> {
    let (mut width, mut height) = (0, 0);
    unsafe { picture.GetSize(&mut width, &mut height)? };
    Ok((width, height))
}

struct Codecs(IWICImagingFactory);

impl Codecs {
    fn new() -> Result<Codecs> {
        unsafe {
            // The thread may have COM already, in either mode.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            Ok(Codecs(CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?))
        }
    }

    fn decode(&self, file: &[u8]) -> Result<IWICBitmapSource> {
        unsafe {
            let stream = SHCreateMemStream(Some(file)).ok_or_else(windows::core::Error::empty)?;
            let decoder = self.0.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let picture: IWICBitmapSource = decoder.GetFrame(0)?.cast()?;
            let (width, height) = size(&picture)?;
            if width == 0 || height == 0 || width.max(height) > LONGEST_SIDE || width as u64 * height as u64 > MOST_PIXELS {
                return Err(windows::core::Error::new(windows::Win32::Foundation::E_INVALIDARG, "the picture is too large"));
            }
            Ok(picture)
        }
    }

    fn convert(&self, picture: &IWICBitmapSource, format: &GUID) -> Result<IWICBitmapSource> {
        unsafe {
            let converter = self.0.CreateFormatConverter()?;
            converter.Initialize(picture, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            converter.cast()
        }
    }

    /// The picture, solid: what shows through is white.
    fn on_white(&self, picture: &IWICBitmapSource) -> Result<IWICBitmapSource> {
        let picture = self.convert(picture, &GUID_WICPixelFormat32bppBGRA)?;
        let (width, height) = size(&picture)?;
        let stride = width * 4;
        let mut pixels = vec![0u8; stride as usize * height as usize];
        unsafe { picture.CopyPixels(std::ptr::null(), stride, &mut pixels)? };
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = pixel[3] as u32;
            if alpha < 255 {
                for value in &mut pixel[..3] {
                    *value = ((*value as u32 * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
                }
                pixel[3] = 255;
            }
        }
        unsafe { self.0.CreateBitmapFromMemory(width, height, &GUID_WICPixelFormat32bppBGRA, stride, &pixels)?.cast() }
    }

    fn shrink(&self, picture: &IWICBitmapSource, scale: f64) -> Result<IWICBitmapSource> {
        let (width, height) = size(picture)?;
        let side = |side: u32| ((side as f64 * scale) as u32).max(1);
        unsafe {
            let scaler = self.0.CreateBitmapScaler()?;
            scaler.Initialize(picture, side(width), side(height), WICBitmapInterpolationModeFant)?;
            scaler.cast()
        }
    }

    fn encode(&self, picture: &IWICBitmapSource, container: &GUID, format: &GUID) -> Result<Vec<u8>> {
        let picture = self.convert(picture, format)?;
        let (width, height) = size(&picture)?;
        unsafe {
            let stream = SHCreateMemStream(None).ok_or_else(windows::core::Error::empty)?;
            let encoder = self.0.CreateEncoder(container, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            let mut options: Option<IPropertyBag2> = None;
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or_else(windows::core::Error::empty)?;
            if *container == GUID_ContainerFormatJpeg {
                if let Some(options) = &options {
                    let mut name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
                    let option = PROPBAG2 { pstrName: windows::core::PWSTR(name.as_mut_ptr()), ..Default::default() };
                    options.Write(1, &option, &JPEG_QUALITY.into())?;
                }
            }
            frame.Initialize(options.as_ref())?;
            frame.SetSize(width, height)?;
            let mut wanted = *format;
            frame.SetPixelFormat(&mut wanted)?;
            frame.WriteSource(&picture, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
            read(&stream)
        }
    }
}

/// Everything in `stream`.
fn read(stream: &IStream) -> Result<Vec<u8>> {
    unsafe {
        let mut about = STATSTG::default();
        stream.Stat(&mut about, STATFLAG_NONAME)?;
        let mut bytes = vec![0u8; about.cbSize as usize];
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut length = 0;
        stream.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut length)).ok()?;
        bytes.truncate(length as usize);
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bitmap as programs put it on the clipboard: 32 bits, bottom row first.
    fn dib(width: u32, height: u32, colour: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut dib = Vec::new();
        for value in [40, width, height, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            dib.extend_from_slice(&value.to_le_bytes());
        }
        for y in (0..height).rev() {
            for x in 0..width {
                dib.extend_from_slice(&colour(x, y));
            }
        }
        dib
    }

    #[test]
    fn a_copied_bitmap_goes_out_as_png_and_comes_back_the_same() {
        let colour = |x: u32, y: u32| [x as u8 * 9, y as u8 * 20, 200, 255];
        let sent = to_send(Copied::Dib(dib(21, 9, colour))).unwrap();
        assert!(sent.starts_with(PNG));
        let back = to_paste(&sent).unwrap();
        assert_eq!(back[..16], dib(21, 9, colour)[..16], "the size and depth");
        assert_eq!(back[40..], dib(21, 9, colour)[40..], "the pixels");
    }

    #[test]
    fn a_small_png_goes_out_as_it_is() {
        let png = to_send(Copied::Dib(dib(4, 4, |_, _| [1, 2, 3, 255]))).unwrap();
        assert_eq!(to_send(Copied::Png(png.clone())), Some(png));
        assert_eq!(to_send(Copied::Png(b"not a picture".to_vec())), None);
    }

    #[test]
    fn a_picture_too_large_as_png_is_sent_as_a_smaller_jpeg() {
        // Noise does not compress, so this is about 12 MB as PNG.
        let noise = |x: u32, y: u32| {
            let value = (x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77)).wrapping_mul(0xC2B2_AE3D);
            let [a, b, c, _] = (value ^ value >> 15).to_le_bytes();
            [a, b, c, 255]
        };
        let sent = to_send(Copied::Dib(dib(2000, 2000, noise))).unwrap();
        assert!(sent.starts_with(b"\xff\xd8\xff"));
        assert!(sent.len() <= MAX_PICTURE && sent.len() > MAX_PICTURE / 3, "{} bytes", sent.len());
        let back = to_paste(&sent).unwrap();
        let side = |at: usize| u32::from_le_bytes(back[at..at + 4].try_into().unwrap());
        assert_eq!(side(4), side(8), "it keeps its shape");
    }

    #[test]
    fn a_large_opaque_dib_skips_png_and_decodes_via_single_buffer() {
        let solid = |x: u32, y: u32| [(x / 4) as u8, (y / 4) as u8, 128, 255];
        let large = dib(800, 700, solid);
        assert!(!dib_has_transparency(&large));
        let sent = to_send(Copied::Dib(large)).unwrap();
        assert!(sent.starts_with(JPEG));
        let back = to_paste(&sent).unwrap();
        let side = |at: usize| u32::from_le_bytes(back[at..at + 4].try_into().unwrap());
        assert_eq!((side(4), side(8)), (800, 700));
    }

    #[test]
    fn bgrx_all_zero_alpha_dib_is_treated_as_opaque() {
        let bgrx = dib(800, 700, |x, y| [(x / 4) as u8, (y / 4) as u8, 128, 0]);
        assert!(!dib_has_transparency(&bgrx));
        let sent = to_send(Copied::Dib(bgrx)).unwrap();
        assert!(sent.starts_with(JPEG));
        // A mix of 0 and 255 alpha is genuine transparency.
        let mixed = dib(2, 1, |x, _| [10, 20, 30, if x == 0 { 0 } else { 255 }]);
        assert!(dib_has_transparency(&mixed));
    }

    #[test]
    fn jpeg_copied_fits_without_reencoding_and_rejects_bad_magic() {
        let solid = |x: u32, y: u32| [(x / 4) as u8, (y / 4) as u8, 128, 255];
        let jpeg = to_send(Copied::Dib(dib(800, 700, solid))).unwrap();
        assert!(jpeg.starts_with(JPEG));
        assert_eq!(to_send(Copied::Jpeg(jpeg.clone())), Some(jpeg));
        assert_eq!(to_send(Copied::Jpeg(b"not a jpeg".to_vec())), None);
    }

    #[test]
    fn see_through_parts_are_white() {
        // A 1 x 1 PNG, wholly transparent black.
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.write_header().unwrap().write_image_data(&[0, 0, 0, 0]).unwrap();
        assert_eq!(to_paste(&png).unwrap()[40..], [255, 255, 255, 255]);
    }

    #[test]
    fn broken_pictures_are_refused() {
        assert_eq!(to_paste(b"\x89PNG\r\n\x1a\nbroken"), None);
        assert_eq!(to_send(Copied::Dib(vec![40, 0, 0, 0])), None);
        assert_eq!(to_send(Copied::Dib(dib(4, 4, |_, _| [0; 4])[..40].to_vec())), None, "a header alone");
    }

    #[test]
    fn a_bitmap_file_says_where_its_pixels_start() {
        let start = |dib: &[u8]| u32::from_le_bytes(bitmap_file(dib).unwrap()[10..14].try_into().unwrap());
        let mut dib = dib(4, 4, |_, _| [0; 4]);
        assert_eq!(start(&dib), 54);
        dib[16] = BI_BITFIELDS as u8;
        assert_eq!(start(&dib), 66, "after three masks");
        dib[16] = 0;
        dib[14] = 1;
        assert_eq!(start(&dib), 62, "after two colours");
    }
}
