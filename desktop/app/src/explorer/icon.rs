//! Pure-Rust multi-size `.ico` renderer matching Lumen's phone silhouette and wallpaper.

use std::fs;
use std::path::{Path, PathBuf};

use egui::Color32;
use image::imageops::{crop_imm, resize, FilterType};
use image::{ImageReader, RgbaImage};
use lumen_link::message::Look;
use sha2::{Digest, Sha256};

use crate::ui::device::{Device, Outline, Seen};

const SIZES: [u32; 7] = [16, 20, 24, 32, 48, 64, 256];
const MAX_WALLPAPER_DIM: u32 = 16_384;
const MAX_WALLPAPER_ALLOC: u64 = 128 * 1024 * 1024;

/// Returns the phone's upright outline at full brightness and whether it is a tablet.
pub fn phone_outline(look: Option<&Look>, model: &str, name: &str) -> (Outline, bool) {
    let seen = look.map(|look| Seen {
        width: look.width,
        height: look.height,
        corner: look.corner,
        cutouts: &look.cutouts,
        colors: &look.colors,
    });
    let outline = Device::new(seen, model, name).outline(1.0);
    let is_tablet = outline.height < 1.7 && outline.cameras.is_empty();
    (outline, is_tablet)
}

/// Stable 12-hex-char filename prefix derived from `phone_id`.
pub fn safe_id_prefix(phone_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"lumen-icon-id:");
    hasher.update(phone_id.as_bytes());
    hex_prefix(&hasher.finalize(), 6)
}

/// Stable 8-hex-char hash of the phone's shape, cameras, colors, and tablet flag.
pub fn look_hash(outline: &Outline, is_tablet: bool) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"v2");
    for value in [outline.height, outline.corner, outline.round, outline.side, outline.ends] {
        hasher.update(value.to_bits().to_le_bytes());
    }
    hasher.update((outline.cameras.len() as u32).to_le_bytes());
    for cam in &outline.cameras {
        for value in [cam.min.x, cam.min.y, cam.max.x, cam.max.y] {
            hasher.update(value.to_bits().to_le_bytes());
        }
    }
    for color in outline.colors {
        hasher.update([color.r(), color.g(), color.b()]);
    }
    hasher.update([u8::from(is_tablet)]);
    hex_prefix(&hasher.finalize(), 4)
}

/// Path for a phone's cached `.ico`, versioned by look hash and optional wallpaper ID.
pub fn icon_path(dir: &Path, phone_id: &str, look_hash: &str, wallpaper_id: Option<u32>) -> PathBuf {
    let tag = match wallpaper_id {
        Some(id) => format!("w{id}"),
        None => "g".into(),
    };
    dir.join(format!("{}-{look_hash}-{tag}.ico", safe_id_prefix(phone_id)))
}

/// Renders a multi-size Windows `.ico` showing the phone silhouette with its wallpaper or color gradient.
pub fn render_phone_ico(outline: &Outline, is_tablet: bool, wallpaper_bytes: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let cropped = wallpaper_bytes
        .and_then(decode_wallpaper)
        .map(|img| crop_to_aspect(&img, 1.0 / outline.height.max(0.1)));

    let mut frames = Vec::with_capacity(SIZES.len());
    for size in SIZES {
        frames.push((size, render_size(size, outline, is_tablet, cropped.as_ref())));
    }
    encode_ico(&frames)
}

/// Renders and atomically writes the phone's `.ico`, removing older versions for the same phone.
pub fn write_phone_icon(
    dir: &Path,
    phone_id: &str,
    look_hash: &str,
    wallpaper_id: Option<u32>,
    outline: &Outline,
    is_tablet: bool,
    wallpaper_bytes: Option<&[u8]>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create icon dir {}: {e}", dir.display()))?;
    let bytes = render_phone_ico(outline, is_tablet, wallpaper_bytes)?;
    let target = icon_path(dir, phone_id, look_hash, wallpaper_id);
    let tmp = target.with_extension("ico.tmp");
    fs::write(&tmp, &bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("rename {} -> {}: {err}", tmp.display(), target.display()));
    }
    remove_other_phone_icons(dir, phone_id, Some(&target));
    Ok(target)
}

/// Paths for a phone's cached dynamic address-bar status SVGs (linked, warning, offline).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusSvgs {
    pub linked: PathBuf,
    pub warning: PathBuf,
    pub offline: PathBuf,
}

impl StatusSvgs {
    pub fn exists(&self) -> bool {
        self.linked.is_file() && self.warning.is_file() && self.offline.is_file()
    }
}

/// Paths for a phone's cached dynamic address-bar SVGs, versioned by look hash and optional wallpaper ID.
pub fn status_svg_paths(dir: &Path, phone_id: &str, look_hash: &str, wallpaper_id: Option<u32>) -> StatusSvgs {
    let prefix = safe_id_prefix(phone_id);
    let tag = match wallpaper_id {
        Some(id) => format!("w{id}"),
        None => "g".into(),
    };
    StatusSvgs {
        linked: dir.join(format!("{prefix}-{look_hash}-{tag}-linked.svg")),
        warning: dir.join(format!("{prefix}-{look_hash}-{tag}-warning.svg")),
        offline: dir.join(format!("{prefix}-{look_hash}-{tag}-offline.svg")),
    }
}

/// Renders and atomically writes the 3 dynamic 16×16 phone-wallpaper status SVGs for Explorer's address-bar pill.
pub fn write_phone_status_svgs(
    dir: &Path,
    phone_id: &str,
    look_hash: &str,
    wallpaper_id: Option<u32>,
    outline: &Outline,
    wallpaper_bytes: Option<&[u8]>,
) -> Result<StatusSvgs, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create icon dir {}: {e}", dir.display()))?;
    let cropped = wallpaper_bytes
        .and_then(decode_wallpaper)
        .map(|img| crop_to_aspect(&img, 8.0 / 14.0));
    let wp_grid = cropped.as_ref().map(|img| resize(img, 8, 14, FilterType::CatmullRom));
    let luma_lift = wp_grid.as_ref().map_or((0.0, 1.0), |img| {
        let count = (img.width() * img.height()).max(1) as f32;
        let avg: f32 = img
            .pixels()
            .map(|p| (0.299 * p.0[0] as f32 + 0.587 * p.0[1] as f32 + 0.114 * p.0[2] as f32) / 255.0)
            .sum::<f32>()
            / count;
        if avg < 0.30 {
            (((0.30 - avg) * 0.45).clamp(0.0, 0.11) * 255.0, 1.08)
        } else {
            (0.0, 1.0)
        }
    });
    let [c_top, c_mid, c_bot] = outline.colors.map(|c: Color32| [c.r(), c.g(), c.b()]);

    let mut base = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">"##,
    );
    for row in 0..14u32 {
        for col in 0..8u32 {
            let rgb = match &wp_grid {
                Some(img) => {
                    let raw = img.get_pixel(col, row).0;
                    if luma_lift.0 > 0.0 {
                        [
                            ((raw[0] as f32 - 128.0) * luma_lift.1 + 128.0 + luma_lift.0).clamp(0.0, 255.0) as u8,
                            ((raw[1] as f32 - 128.0) * luma_lift.1 + 128.0 + luma_lift.0).clamp(0.0, 255.0) as u8,
                            ((raw[2] as f32 - 128.0) * luma_lift.1 + 128.0 + luma_lift.0).clamp(0.0, 255.0) as u8,
                        ]
                    } else {
                        [raw[0], raw[1], raw[2]]
                    }
                }
                None => {
                    let u = (col as f32 + 0.5) / 8.0;
                    let v = (row as f32 + 0.5) / 14.0;
                    let at = (v * 0.8 + u * 0.2).clamp(0.0, 1.0) * 2.0;
                    let f = if at < 1.0 {
                        lerp_rgb(c_top, c_mid, smoothstep(at))
                    } else {
                        lerp_rgb(c_mid, c_bot, smoothstep(at - 1.0))
                    };
                    [f[0].round() as u8, f[1].round() as u8, f[2].round() as u8]
                }
            };
            base.push_str(&format!(
                r##"<rect x="{}" y="{}" width="1" height="1" fill="#{:02X}{:02X}{:02X}"/>"##,
                col + 4,
                row + 1,
                rgb[0],
                rgb[1],
                rgb[2]
            ));
        }
    }
    base.push_str(
        r##"<rect x="3.5" y="0.5" width="9" height="15" rx="1.6" stroke="#1F2329" stroke-width="1"/>"##,
    );
    base.push_str(
        r##"<rect x="6.8" y="1.4" width="2.4" height="0.7" rx="0.35" fill="#0F1115"/>"##,
    );

    let targets = status_svg_paths(dir, phone_id, look_hash, wallpaper_id);
    let badges = [
        (
            &targets.linked,
            r##"<circle cx="11.5" cy="11.5" r="4.2" fill="#FFFFFF"/><circle cx="11.5" cy="11.5" r="3.4" fill="#16A34A"/><path d="M9.9 11.5L11.0 12.6L13.2 10.3" stroke="#FFFFFF" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##,
        ),
        (
            &targets.warning,
            r##"<circle cx="11.5" cy="11.5" r="4.2" fill="#FFFFFF"/><circle cx="11.5" cy="11.5" r="3.4" fill="#D97706"/><path d="M11.5 9.6V11.8" stroke="#FFFFFF" stroke-width="1.2" stroke-linecap="round"/><circle cx="11.5" cy="13.2" r="0.65" fill="#FFFFFF"/></svg>"##,
        ),
        (
            &targets.offline,
            r##"<circle cx="11.5" cy="11.5" r="4.2" fill="#FFFFFF"/><circle cx="11.5" cy="11.5" r="3.4" fill="#C42B1C"/><path d="M10.2 10.2L12.8 12.8M12.8 10.2L10.2 12.8" stroke="#FFFFFF" stroke-width="1.2" stroke-linecap="round"/></svg>"##,
        ),
    ];

    for (target, badge) in badges {
        let mut svg = String::with_capacity(base.len() + badge.len());
        svg.push_str(&base);
        svg.push_str(badge);
        let tmp = target.with_extension("svg.tmp");
        fs::write(&tmp, svg.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
        if let Err(err) = fs::rename(&tmp, target) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("rename {} -> {}: {err}", tmp.display(), target.display()));
        }
    }
    remove_other_phone_svgs(dir, phone_id, &[&targets.linked, &targets.warning, &targets.offline]);
    Ok(targets)
}

/// Removes all cached `.ico` and `.svg` (and `.tmp`) files for `phone_id`, and removes `dir` if empty.
pub fn remove_phone_icons(dir: &Path, phone_id: &str) {
    remove_other_phone_icons(dir, phone_id, None);
    remove_other_phone_svgs(dir, phone_id, &[]);
    let _ = fs::remove_dir(dir);
}

fn remove_other_phone_icons(dir: &Path, phone_id: &str, keep: Option<&Path>) {
    let prefix = format!("{}-", safe_id_prefix(phone_id));
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if keep.is_some_and(|k| k == path) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with(&prefix) && (name.ends_with(".ico") || name.ends_with(".ico.tmp")) {
            let _ = fs::remove_file(&path);
        }
    }
}

fn remove_other_phone_svgs(dir: &Path, phone_id: &str, keep: &[&Path]) {
    let prefix = format!("{}-", safe_id_prefix(phone_id));
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if keep.iter().any(|k| *k == path.as_path()) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with(&prefix) && (name.ends_with(".svg") || name.ends_with(".svg.tmp")) {
            let _ = fs::remove_file(&path);
        }
    }
}

fn hex_prefix(bytes: &[u8], count: usize) -> String {
    bytes.iter().take(count).map(|b| format!("{b:02x}")).collect()
}

fn decode_wallpaper(bytes: &[u8]) -> Option<RgbaImage> {
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_WALLPAPER_DIM);
    limits.max_image_height = Some(MAX_WALLPAPER_DIM);
    limits.max_alloc = Some(MAX_WALLPAPER_ALLOC);
    reader.limits(limits);
    reader.decode().ok().map(|img| img.into_rgba8())
}

/// Center-crops `img` to `target_aspect` (`width / height`), matching `device::covering`.
fn crop_to_aspect(img: &RgbaImage, target_aspect: f32) -> RgbaImage {
    let (iw, ih) = (img.width().max(1), img.height().max(1));
    let (fw, fh) = (iw as f32, ih as f32);
    let scale = (target_aspect / fw).max(1.0 / fh);
    let cw = (target_aspect / scale).round().clamp(1.0, fw) as u32;
    let ch = (1.0 / scale).round().clamp(1.0, fh) as u32;
    let cx = (iw.saturating_sub(cw)) / 2;
    let cy = (ih.saturating_sub(ch)) / 2;
    crop_imm(img, cx, cy, cw, ch).to_image()
}

fn render_size(size: u32, outline: &Outline, is_tablet: bool, cropped_wp: Option<&RgbaImage>) -> Vec<u8> {
    let s = size as f32;
    let small = size <= 32;
    let pad = if small { 0.0 } else { (s * 0.02).round() };
    let body_w_u = 1.0 + 2.0 * outline.side;
    let body_h_u = outline.height + 2.0 * outline.ends;
    let eff_h_u = if small && !is_tablet { body_h_u.min(body_w_u * 1.78) } else { body_h_u };
    let bh = (s - 2.0 * pad).floor();
    let bw_raw = (bh * (body_w_u / eff_h_u)).min(s - 2.0 * pad - if !is_tablet && size >= 48 { s * 0.03 } else { 0.0 });
    let mut bw = bw_raw.round().max(8.0);
    if size.is_multiple_of(2) && !(bw as u32).is_multiple_of(2) {
        bw += 1.0;
    }
    bw = bw.min(s);
    let body_left = ((s - bw) * 0.5).floor();
    let body_top = ((s - bh) * 0.5).floor();
    let body_right = body_left + bw;
    let cx = body_left + bw * 0.5;
    let cy = body_top + bh * 0.5;
    let (bezel_x, bezel_y, rim) = if size <= 24 {
        (1.0, 1.0, 0.75)
    } else if size <= 32 {
        (1.0, 1.0, 0.85)
    } else {
        let unit = bw / body_w_u;
        let rim = (s * 0.012).clamp(1.0, 2.8);
        ((outline.side * unit).max(rim + 0.8).round(), (outline.ends * unit).max(rim + 0.8).round(), rim)
    };
    let sw = (bw - 2.0 * bezel_x).max(4.0);
    let sh = (bh - 2.0 * bezel_y).max(6.0);
    let screen_left = cx - sw * 0.5;
    let screen_top = cy - sh * 0.5;
    let body_r = if size <= 24 {
        (s * 0.085).clamp(1.2, 2.2)
    } else {
        (outline.round * (bw / body_w_u)).clamp(2.0, bw * 0.28)
    };
    let screen_r = (body_r - bezel_x * 0.65).max(0.5);
    let bezels = outline.ends > outline.side;
    let draw_buttons = !is_tablet && size >= 48;
    let draw_cameras = size >= 48;
    let draw_speaker = bezels && size >= 64;
    let unit = bw / body_w_u;

    let wp_scaled = cropped_wp.map(|img| resize(img, sw.ceil().max(1.0) as u32, sh.ceil().max(1.0) as u32, FilterType::CatmullRom));
    let (luma_lift, contrast) = wp_scaled.as_ref().map_or((0.0, 1.0), |img| {
        let pixels = img.pixels();
        let count = (img.width() * img.height()).max(1) as f32;
        let sum: f32 = pixels
            .map(|p| (0.299 * p.0[0] as f32 + 0.587 * p.0[1] as f32 + 0.114 * p.0[2] as f32) / 255.0)
            .sum();
        let avg = sum / count;
        if avg < 0.30 {
            (((0.30 - avg) * 0.45).clamp(0.0, 0.11) * 255.0, 1.08)
        } else {
            (0.0, 1.0)
        }
    });

    let rim_hi = if size <= 24 { [0x38u8, 0x3b, 0x43] } else { [0x46u8, 0x49, 0x52] };
    let rim_lo = if size <= 24 { [0x1bu8, 0x1d, 0x22] } else { [0x24u8, 0x26, 0x2c] };
    let chassis = [0x0du8, 0x0e, 0x11];
    let speaker_col = [0x2cu8, 0x2f, 0x36];
    let [c_top, c_mid, c_bot] = outline.colors.map(|c: Color32| [c.r(), c.g(), c.b()]);

    let btn_w = (0.022 * unit).clamp(1.0, 2.8);
    let btn_r = btn_w * 0.5;
    let btn_ranges = [(0.21f32, 0.33f32), (0.375f32, 0.445f32)];
    let sub = if size <= 32 { 4usize } else { 2usize };
    let inv_sub = 1.0 / sub as f32;
    let inv_samples = 1.0 / (sub * sub) as f32;
    let outline_h = outline.height.max(0.001);

    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..sub {
                let py = y as f32 + (sy as f32 + 0.5) * inv_sub;
                for sx in 0..sub {
                    let px = x as f32 + (sx as f32 + 0.5) * inv_sub;

                    let mut sample: Option<[f32; 3]> = None;

                    if draw_buttons {
                        for (from, to) in btn_ranges {
                            let y0 = body_top + bh * from;
                            let y1 = body_top + bh * to;
                            let d = sd_rounded_box(px - (body_right + btn_w * 0.4), py - (y0 + y1) * 0.5, btn_w * 0.55, (y1 - y0) * 0.5, btn_r);
                            if d <= 0.0 {
                                let t = ((py - body_top) / bh).clamp(0.0, 1.0);
                                sample = Some(lerp_rgb(rim_hi, rim_lo, t));
                                break;
                            }
                        }
                    }

                    let d_body = sd_rounded_box(px - cx, py - cy, bw * 0.5, bh * 0.5, body_r);
                    if d_body <= 0.0 {
                        let d_screen = sd_rounded_box(px - cx, py - cy, sw * 0.5, sh * 0.5, screen_r);
                        if d_screen <= 0.0 {
                            let u = ((px - screen_left) / sw).clamp(0.0, 1.0);
                            let v = ((py - screen_top) / sh).clamp(0.0, 1.0);
                            let mut rgb = match &wp_scaled {
                                Some(img) => {
                                    let raw = sample_bilinear(img, u, v);
                                    if luma_lift > 0.0 {
                                        [
                                            ((raw[0] - 128.0) * contrast + 128.0 + luma_lift).clamp(0.0, 255.0),
                                            ((raw[1] - 128.0) * contrast + 128.0 + luma_lift).clamp(0.0, 255.0),
                                            ((raw[2] - 128.0) * contrast + 128.0 + luma_lift).clamp(0.0, 255.0),
                                        ]
                                    } else {
                                        raw
                                    }
                                }
                                None => {
                                    let at = (v * 0.8 + u * 0.2).clamp(0.0, 1.0) * 2.0;
                                    if at < 1.0 {
                                        lerp_rgb(c_top, c_mid, smoothstep(at))
                                    } else {
                                        lerp_rgb(c_mid, c_bot, smoothstep(at - 1.0))
                                    }
                                }
                            };
                            let sheen = (1.0 - v / 0.14).max(0.0).powi(2) * 14.0;
                            if sheen > 0.0 {
                                rgb[0] = (rgb[0] + sheen).min(255.0);
                                rgb[1] = (rgb[1] + sheen).min(255.0);
                                rgb[2] = (rgb[2] + sheen).min(255.0);
                            }

                            if draw_cameras {
                                for cam in &outline.cameras {
                                    let cl = screen_left + cam.min.x * sw;
                                    let ct = screen_top + (cam.min.y / outline_h) * sh;
                                    let cw = cam.width() * sw;
                                    let ch = (cam.height() / outline_h) * sh;
                                    if cam.width() > 0.3 {
                                        let nr = ch * 0.5;
                                        let d = sd_rounded_box(px - (cl + cw * 0.5), py - (ct + ch * 0.5 - nr * 0.5), cw * 0.5, ch * 0.5 + nr * 0.5, nr);
                                        if d <= 0.0 {
                                            rgb = [0.0, 0.0, 0.0];
                                            break;
                                        }
                                    } else {
                                        let lens = cw.min(ch);
                                        let rad = (lens * 0.5).max(0.9);
                                        let half_seg = ((cw - lens) * 0.5).max(0.0);
                                        let ccx = cl + cw * 0.5;
                                        let ccy = ct + ch * 0.5;
                                        let d = sd_capsule_h(px - ccx, py - ccy, half_seg, rad);
                                        if d <= 0.0 {
                                            rgb = [0.0, 0.0, 0.0];
                                            break;
                                        }
                                    }
                                }
                            }
                            sample = Some(rgb);
                        } else if d_body > -rim {
                            let t = (((px - body_left) / bw) * 0.35 + ((py - body_top) / bh) * 0.65).clamp(0.0, 1.0);
                            sample = Some(lerp_rgb(rim_hi, rim_lo, t));
                        } else {
                            let mut rgb = [chassis[0] as f32, chassis[1] as f32, chassis[2] as f32];
                            if draw_speaker {
                                let sp_y = (body_top + screen_top) * 0.5;
                                let sp_w = (0.16 * unit).max(4.0);
                                let sp_h = (1.6f32 * s / 128.0).max(1.2);
                                if sd_rounded_box(px - cx, py - sp_y, sp_w * 0.5, sp_h * 0.5, sp_h * 0.5) <= 0.0
                                    || (px - (cx + 0.2 * unit)).hypot(py - sp_y) <= (1.3f32 * s / 128.0).max(1.0)
                                {
                                    rgb = [speaker_col[0] as f32, speaker_col[1] as f32, speaker_col[2] as f32];
                                }
                            }
                            sample = Some(rgb);
                        }
                    }

                    if let Some(rgb) = sample {
                        acc_r += rgb[0];
                        acc_g += rgb[1];
                        acc_b += rgb[2];
                        acc_a += 1.0;
                    }
                }
            }

            let idx = ((y * size + x) * 4) as usize;
            if acc_a > 0.0 {
                let alpha = (acc_a * inv_samples).clamp(0.0, 1.0);
                out[idx] = (acc_r / acc_a).round().clamp(0.0, 255.0) as u8;
                out[idx + 1] = (acc_g / acc_a).round().clamp(0.0, 255.0) as u8;
                out[idx + 2] = (acc_b / acc_a).round().clamp(0.0, 255.0) as u8;
                out[idx + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn sd_rounded_box(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = px.abs() - hw + r;
    let qy = py.abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn sd_capsule_h(px: f32, py: f32, half_seg: f32, r: f32) -> f32 {
    let dx = px.abs().max(half_seg) - half_seg;
    dx.hypot(py) - r
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [f32; 3] {
    [
        a[0] as f32 + (b[0] as f32 - a[0] as f32) * t,
        a[1] as f32 + (b[1] as f32 - a[1] as f32) * t,
        a[2] as f32 + (b[2] as f32 - a[2] as f32) * t,
    ]
}

fn sample_bilinear(img: &RgbaImage, u: f32, v: f32) -> [f32; 3] {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let fx = (u * (w as f32 - 1.0)).clamp(0.0, (w - 1) as f32);
    let fy = (v * (h as f32 - 1.0)).clamp(0.0, (h - 1) as f32);
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;
    let mut rgb = [0.0f32; 3];
    for c in 0..3 {
        let top = p00[c] as f32 + (p10[c] as f32 - p00[c] as f32) * tx;
        let bot = p01[c] as f32 + (p11[c] as f32 - p01[c] as f32) * tx;
        rgb[c] = top + (bot - top) * ty;
    }
    rgb
}

/// Encodes `frames` as a Windows `.ico`: 32-bit BGRA DIB for `< 256`, PNG for `256`.
fn encode_ico(frames: &[(u32, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut payloads = Vec::with_capacity(frames.len());
    for &(size, ref rgba) in frames {
        let payload = if size >= 256 {
            encode_png(size, rgba)?
        } else {
            encode_dib(size, rgba)
        };
        payloads.push((size, payload));
    }

    let header_len = 6 + 16 * payloads.len();
    let total_len: usize = header_len + payloads.iter().map(|(_, p)| p.len()).sum::<usize>();
    let mut ico = Vec::with_capacity(total_len);
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(payloads.len() as u16).to_le_bytes());

    let mut offset = header_len as u32;
    for &(size, ref payload) in &payloads {
        let dim = if size >= 256 { 0u8 } else { size as u8 };
        ico.push(dim);
        ico.push(dim);
        ico.push(0); // color palette count
        ico.push(0); // reserved
        ico.extend_from_slice(&1u16.to_le_bytes()); // planes
        ico.extend_from_slice(&32u16.to_le_bytes()); // bpp
        ico.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += payload.len() as u32;
    }
    for (_, payload) in payloads {
        ico.extend_from_slice(&payload);
    }
    Ok(ico)
}

fn encode_png(size: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| format!("png header: {e}"))?;
        writer.write_image_data(rgba).map_err(|e| format!("png data: {e}"))?;
    }
    Ok(buf)
}

fn encode_dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let xor_len = (size * size * 4) as usize;
    let mask_stride = (size.div_ceil(32) * 4) as usize;
    let mask_len = mask_stride * size as usize;
    let mut out = Vec::with_capacity(40 + xor_len + mask_len);

    // BITMAPINFOHEADER
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(xor_len as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    // Bottom-up BGRA XOR bitmap
    for y in (0..size).rev() {
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            out.push(rgba[idx + 2]);
            out.push(rgba[idx + 1]);
            out.push(rgba[idx]);
            out.push(rgba[idx + 3]);
        }
    }

    // Bottom-up 1-bpp AND mask (1 = transparent)
    let mut row = vec![0u8; mask_stride];
    for y in (0..size).rev() {
        row.fill(0);
        for x in 0..size {
            let idx = ((y * size + x) * 4) as usize;
            if rgba[idx + 3] == 0 {
                row[(x / 8) as usize] |= 1 << (7 - (x % 8));
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_look() -> Look {
        Look {
            width: 1440,
            height: 3120,
            corner: Some(108),
            cutouts: vec![[672, 0, 768, 120]],
            colors: vec![0x3080c0],
            wallpaper: Some(7),
        }
    }

    fn png_solid(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut buf = Vec::new();
        let img = image::RgbImage::from_pixel(w, h, image::Rgb(rgb));
        img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).unwrap();
        buf
    }

    #[test]
    fn renders_valid_ico_with_gradient_and_with_wallpaper() {
        let look = test_look();
        let (outline, is_tablet) = phone_outline(Some(&look), "SM-S938B", "Test Ultra");
        assert!(!is_tablet);

        let grad_ico = render_phone_ico(&outline, is_tablet, None).unwrap();
        assert_eq!(&grad_ico[0..4], &[0, 0, 1, 0]);
        assert_eq!(u16::from_le_bytes([grad_ico[4], grad_ico[5]]), SIZES.len() as u16);

        // Verify DIB header for sizes < 256 and PNG signature for 256.
        for (idx, &size) in SIZES.iter().enumerate() {
            let entry = &grad_ico[6 + idx * 16..6 + (idx + 1) * 16];
            let expected_dim = if size >= 256 { 0 } else { size as u8 };
            assert_eq!((entry[0], entry[1]), (expected_dim, expected_dim));
            let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let off = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            let payload = &grad_ico[off..off + len];
            if size >= 256 {
                assert_eq!(&payload[0..8], b"\x89PNG\r\n\x1a\n");
            } else {
                assert_eq!(u32::from_le_bytes(payload[0..4].try_into().unwrap()), 40);
                assert_eq!(u32::from_le_bytes(payload[4..8].try_into().unwrap()), size);
                assert_eq!(u32::from_le_bytes(payload[8..12].try_into().unwrap()), size * 2);
            }
        }

        // Verify outer corner is transparent and center screen reflects cyan wallpaper.
        let wp = png_solid(120, 240, [20, 210, 230]);
        let rgba = render_size(64, &outline, is_tablet, Some(&crop_to_aspect(&decode_wallpaper(&wp).unwrap(), 1.0 / outline.height)));
        assert_eq!(rgba[3], 0, "top-left corner must be transparent");
        let mid = ((32 * 64 + 32) * 4) as usize;
        assert_eq!(rgba[mid + 3], 255, "center screen must be opaque");
        assert!(rgba[mid] < 40 && rgba[mid + 1] > 190 && rgba[mid + 2] > 210, "center pixel should match cyan wallpaper, got {:?}", &rgba[mid..mid + 4]);

        let wp_ico = render_phone_ico(&outline, is_tablet, Some(&wp)).unwrap();
        assert_eq!(&wp_ico[0..4], &[0, 0, 1, 0]);
        assert_eq!(u16::from_le_bytes([wp_ico[4], wp_ico[5]]), SIZES.len() as u16);
    }

    #[test]
    fn writes_versions_replaces_old_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("lumen-icon-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let look = test_look();
        let (outline, is_tablet) = phone_outline(Some(&look), "SM-S938B", "Phone");
        let hash = look_hash(&outline, is_tablet);

        let p_grad = write_phone_icon(&dir, "phone-1", &hash, None, &outline, is_tablet, None).unwrap();
        assert!(p_grad.is_file());

        let wp = png_solid(60, 120, [200, 120, 40]);
        let p_wp = write_phone_icon(&dir, "phone-1", &hash, Some(7), &outline, is_tablet, Some(&wp)).unwrap();
        assert!(p_wp.is_file());
        assert!(!p_grad.exists(), "older gradient icon should be replaced");

        let p_other = write_phone_icon(&dir, "phone-2", &hash, None, &outline, is_tablet, None).unwrap();
        assert!(p_other.is_file());

        remove_phone_icons(&dir, "phone-1");
        assert!(!p_wp.exists());
        assert!(p_other.is_file(), "other phone's icon must remain");

        remove_phone_icons(&dir, "phone-2");
        assert!(!dir.exists(), "empty icons directory should be removed");
    }

    #[test]
    fn writes_status_svgs_with_wallpaper_pixels_and_badges() {
        let dir = std::env::temp_dir().join(format!("lumen-svg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let look = test_look();
        let (outline, is_tablet) = phone_outline(Some(&look), "SM-S938B", "Phone");
        let hash = look_hash(&outline, is_tablet);

        let grad = write_phone_status_svgs(&dir, "phone-1", &hash, None, &outline, None).unwrap();
        assert!(grad.exists());

        let wp = png_solid(80, 140, [40, 160, 220]);
        let next = write_phone_status_svgs(&dir, "phone-1", &hash, Some(9), &outline, Some(&wp)).unwrap();
        assert!(next.exists());
        assert!(!grad.linked.exists(), "stale gradient svg should be cleaned up");

        let linked_svg = fs::read_to_string(&next.linked).unwrap();
        let warning_svg = fs::read_to_string(&next.warning).unwrap();
        let offline_svg = fs::read_to_string(&next.offline).unwrap();
        assert!(linked_svg.starts_with("<svg") && linked_svg.contains(r##"<rect x="4" y="1" width="1" height="1" fill="#28A0DC"/>"##));
        assert!(linked_svg.contains("#16A34A"));
        assert!(warning_svg.contains("#D97706"));
        assert!(offline_svg.contains("#C42B1C"));

        remove_phone_icons(&dir, "phone-1");
        assert!(!dir.exists());
    }
}
