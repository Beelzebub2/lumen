//! Local on-device text extraction using Windows' built-in `Windows.Media.Ocr.OcrEngine`.

use std::io::Cursor;
use std::sync::OnceLock;

use windows::Graphics::Imaging::{BitmapDecoder, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

#[derive(Clone, Debug, PartialEq)]
pub struct OcrResult {
    pub text: String,
    pub lines: Vec<OcrLine>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OcrLine {
    pub text: String,
    /// Union bounding box normalized to `[0.0..=1.0]` (`[x, y, w, h]`).
    pub rect: [f32; 4],
    pub words: Vec<OcrWord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OcrWord {
    pub text: String,
    /// Word bounding box normalized to `[0.0..=1.0]` (`[x, y, w, h]`).
    pub rect: [f32; 4],
}

struct ComGuard(bool);

impl ComGuard {
    fn init_mta() -> ComGuard {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        ComGuard(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Whether Windows OCR has at least one recognizer language installed on this PC.
pub fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let _com = ComGuard::init_mta();
        OcrEngine::AvailableRecognizerLanguages()
            .and_then(|langs| langs.Size())
            .is_ok_and(|count| count > 0)
    })
}

/// Recognizes text inside an encoded image (JPEG/PNG/etc.) completely locally via WinRT OCR.
pub fn extract_text(image_bytes: &[u8]) -> Result<OcrResult, String> {
    if image_bytes.is_empty() {
        return Err("Empty image data.".into());
    }
    let _com = ComGuard::init_mta();
    let engine = create_engine()?;
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600);
    let bitmap = decode_bitmap(image_bytes, max_dim)?;
    let bw = bitmap.PixelWidth().map_err(|e| e.to_string())?.max(1) as f32;
    let bh = bitmap.PixelHeight().map_err(|e| e.to_string())?.max(1) as f32;

    let recognized = engine
        .RecognizeAsync(&bitmap)
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|e| e.to_string())?;

    let mut lines = Vec::new();
    let mut text_lines = Vec::new();
    for line in recognized.Lines().map_err(|e| e.to_string())? {
        let line_text = line.Text().map_err(|e| e.to_string())?.to_string();
        let mut words = Vec::new();
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        if let Ok(raw_words) = line.Words() {
            for word in raw_words {
                let word_text = word.Text().map(|s| s.to_string()).unwrap_or_default();
                let Ok(r) = word.BoundingRect() else { continue };
                let x = (r.X / bw).clamp(0.0, 1.0);
                let y = (r.Y / bh).clamp(0.0, 1.0);
                let w = (r.Width / bw).clamp(0.0, 1.0 - x);
                let h = (r.Height / bh).clamp(0.0, 1.0 - y);
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + w);
                max_y = max_y.max(y + h);
                words.push(OcrWord { text: word_text, rect: [x, y, w, h] });
            }
        }
        let rect = if min_x.is_finite() {
            [min_x, min_y, (max_x - min_x).max(0.0), (max_y - min_y).max(0.0)]
        } else {
            [0.0, 0.0, 0.0, 0.0]
        };
        if !line_text.trim().is_empty() {
            text_lines.push(line_text.clone());
            lines.push(OcrLine { text: line_text, rect, words });
        }
    }

    Ok(OcrResult { text: text_lines.join("\n"), lines })
}

fn create_engine() -> Result<OcrEngine, String> {
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }
    let langs = OcrEngine::AvailableRecognizerLanguages().map_err(|e| e.to_string())?;
    for lang in langs {
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
            return Ok(engine);
        }
    }
    Err("Windows OCR has no language pack installed.".into())
}

fn decode_bitmap(image_bytes: &[u8], max_dim: u32) -> Result<SoftwareBitmap, String> {
    let stream = stream_from_bytes(image_bytes)?;
    let decoder = BitmapDecoder::CreateAsync(&stream)
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|e| e.to_string())?;
    let width = decoder.PixelWidth().map_err(|e| e.to_string())?;
    let height = decoder.PixelHeight().map_err(|e| e.to_string())?;

    let bitmap = if width > max_dim || height > max_dim {
        let mut reader = image::ImageReader::new(Cursor::new(image_bytes))
            .with_guessed_format()
            .map_err(|e| e.to_string())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16_384);
        limits.max_image_height = Some(16_384);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let scaled = reader.decode().map_err(|e| e.to_string())?.thumbnail(max_dim, max_dim);
        let mut png = Vec::new();
        scaled.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        let scaled_stream = stream_from_bytes(&png)?;
        let scaled_decoder = BitmapDecoder::CreateAsync(&scaled_stream)
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|e| e.to_string())?;
        scaled_decoder.GetSoftwareBitmapAsync().map_err(|e| e.to_string())?.join().map_err(|e| e.to_string())?
    } else {
        decoder.GetSoftwareBitmapAsync().map_err(|e| e.to_string())?.join().map_err(|e| e.to_string())?
    };

    let format = bitmap.BitmapPixelFormat().map_err(|e| e.to_string())?;
    if format != BitmapPixelFormat::Bgra8 && format != BitmapPixelFormat::Gray8 {
        SoftwareBitmap::Convert(&bitmap, BitmapPixelFormat::Bgra8).map_err(|e| e.to_string())
    } else {
        Ok(bitmap)
    }
}

fn stream_from_bytes(bytes: &[u8]) -> Result<InMemoryRandomAccessStream, String> {
    let stream = InMemoryRandomAccessStream::new().map_err(|e| e.to_string())?;
    let writer = DataWriter::CreateDataWriter(&stream).map_err(|e| e.to_string())?;
    writer.WriteBytes(bytes).map_err(|e| e.to_string())?;
    writer.StoreAsync().map_err(|e| e.to_string())?.join().map_err(|e| e.to_string())?;
    writer.FlushAsync().map_err(|e| e.to_string())?.join().map_err(|e| e.to_string())?;
    let _ = writer.DetachStream();
    stream.Seek(0).map_err(|e| e.to_string())?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render_banner_png(text: &str) -> Vec<u8> {
        use windows::core::w;
        use windows::Win32::Foundation::{COLORREF, RECT};
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
            FillRect, GetStockObject, SelectObject, SetBkColor, SetTextColor, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE,
            DT_VCENTER, FONT_CHARSET, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION, FW_SEMIBOLD,
            HBRUSH, WHITE_BRUSH,
        };

        let (width, height) = (640i32, 200i32);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bgra = unsafe {
            let dc = CreateCompatibleDC(None);
            let bmp = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).expect("dib");
            let old_bmp = SelectObject(dc, bmp.into());
            let font = CreateFontW(
                72, 0, 0, 0, FW_SEMIBOLD.0 as i32, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), CLEARTYPE_QUALITY, 0, w!("Segoe UI"),
            );
            let old_font = SelectObject(dc, font.into());
            let mut rect = RECT { left: 0, top: 0, right: width, bottom: height };
            let white = HBRUSH(GetStockObject(WHITE_BRUSH).0);
            FillRect(dc, &rect, white);
            SetBkColor(dc, COLORREF(0x00FF_FFFF));
            SetTextColor(dc, COLORREF(0x0000_0000));
            let mut units: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(dc, &mut units, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            let slice = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
            let out = slice.to_vec();
            SelectObject(dc, old_font);
            SelectObject(dc, old_bmp);
            let _ = DeleteObject(font.into());
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
            out
        };
        let mut img = image::RgbImage::new(width as u32, height as u32);
        for y in 0..height as u32 {
            for x in 0..width as u32 {
                let i = ((y * width as u32 + x) * 4) as usize;
                img.put_pixel(x, y, image::Rgb([bgra[i + 2], bgra[i + 1], bgra[i]]));
            }
        }
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png).unwrap();
        buf
    }

    #[test]
    fn rejects_invalid_image_bytes() {
        assert!(extract_text(b"not an image").is_err());
        assert!(extract_text(b"").is_err());
    }

    #[test]
    fn extracts_rendered_text_locally() {
        if !available() {
            eprintln!("No Windows OCR language pack installed; skipping.");
            return;
        }
        let png = render_banner_png("LUMEN 2026");
        let result = extract_text(&png).expect("OCR should succeed");
        let upper = result.text.to_uppercase();
        assert!(upper.contains("LUMEN") && upper.contains("2026"), "unexpected OCR text: {:?}", result.text);
        assert!(!result.lines.is_empty());
        for line in &result.lines {
            for v in line.rect {
                assert!((0.0..=1.0).contains(&v), "line rect out of bounds: {:?}", line.rect);
            }
            for word in &line.words {
                for v in word.rect {
                    assert!((0.0..=1.0).contains(&v), "word rect out of bounds: {:?}", word.rect);
                }
            }
        }
    }
}
