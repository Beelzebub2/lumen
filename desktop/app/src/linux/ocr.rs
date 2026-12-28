//! Linux stub for local photo text extraction (Windows-only WinRT OCR).

#[derive(Clone, Debug, PartialEq)]
pub struct OcrResult {
    pub text: String,
    pub lines: Vec<OcrLine>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub rect: [f32; 4],
    pub words: Vec<OcrWord>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub rect: [f32; 4],
}

pub fn available() -> bool {
    false
}

pub fn extract_text(_image_bytes: &[u8]) -> Result<OcrResult, String> {
    Err("Photo text extraction is not available on Linux.".into())
}
