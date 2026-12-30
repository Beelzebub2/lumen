//! Watches this PC's desktop wallpaper and sends a small JPEG to linked phones when it changes.
//! Supports live wallpaper engines (Wallpaper Engine, Lively, Sucrose) via `PrintWindow` cropped
//! to the primary monitor, Wallpaper Engine's `config.json` preview fallback, standard Windows
//! wallpapers / Spotlight / slideshow via `IDesktopWallpaper`, and solid-color backgrounds.

#[cfg(any(windows, test))]
mod live_surface;

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, Rgb, RgbImage};
use lumen_link::message::base64;

/// Longest side of the JPEG sent to phones.
const MAX_SIDE: u32 = 640;
/// JPEG quality for wallpaper previews.
const JPEG_QUALITY: u8 = 82;
/// How often to check for wallpaper changes while a phone wants it.
const POLL_EVERY: Duration = Duration::from_secs(15);
/// How often to refresh the Wallpaper Engine process/config path, including a cached one.
const WE_RESCAN: Duration = Duration::from_secs(60);

#[cfg(any(windows, test))]
fn we_scan_due(last_scan: Option<Instant>, now: Instant, force: bool, cache_lost: bool) -> bool {
    force || cache_lost || last_scan.is_none_or(|at| now.saturating_duration_since(at) >= WE_RESCAN)
}
/// Wait briefly after Wallpaper Engine config changes so transitions finish before capture.
const SETTLE_LIVE: Duration = Duration::from_millis(1500);
/// Minimum overlap (in pixels) for a window to count as a wallpaper on the primary monitor.
const MIN_OVERLAP: i32 = 200;

/// Hears the PC's wallpaper as a base64 JPEG (or `None` when none), whenever it changes.
pub type Events = Arc<dyn Fn(Option<String>) + Send + Sync>;

enum Job {
    Listen(bool),
    Look,
}

pub struct Watcher {
    jobs: Sender<Job>,
}

impl Watcher {
    pub fn new(events: Events) -> Watcher {
        let (jobs, queue) = channel();
        let _ = std::thread::Builder::new().name("lumen-pc-wallpaper".into()).spawn(move || {
            #[cfg(windows)]
            win::run(queue, events);
            #[cfg(not(windows))]
            {
                let _ = (queue, events);
            }
        });
        Watcher { jobs }
    }

    /// Starts watching this PC's wallpaper, or stops.
    pub fn listen(&self, on: bool) {
        let _ = self.jobs.send(Job::Listen(on));
    }

    /// Checks immediately on the next wake (for example after unlocking the PC).
    pub fn look(&self) {
        let _ = self.jobs.send(Job::Look);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileSig {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
}

impl FileSig {
    fn of(path: &Path) -> Option<FileSig> {
        let meta = std::fs::metadata(path).ok()?;
        Some(FileSig { path: path.to_path_buf(), len: meta.len(), modified: meta.modified().ok() })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum SourceKey {
    LiveWindow { hwnd: isize, pid: u32, crop: [i32; 4], config_sig: Option<FileSig> },
    File(FileSig),
    Solid(u32),
    None,
}

/// Encodes an `RgbImage` scaled down to at most `MAX_SIDE` on its longest edge as base64 JPEG
/// guaranteed to fit within `lumen_link::MAX_SHOWN`.
pub fn encode_rgb_image(rgb: &RgbImage) -> Option<String> {
    if rgb.width() == 0 || rgb.height() == 0 {
        return None;
    }
    let scaled = if rgb.width() > MAX_SIDE || rgb.height() > MAX_SIDE {
        DynamicImage::ImageRgb8(rgb.clone()).thumbnail(MAX_SIDE, MAX_SIDE).into_rgb8()
    } else {
        rgb.clone()
    };
    let mut out = Vec::with_capacity(32 * 1024);
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY).encode_image(&scaled).ok()?;
    if out.len() > lumen_link::MAX_SHOWN {
        out.clear();
        let smaller = DynamicImage::ImageRgb8(scaled).thumbnail(480, 480).into_rgb8();
        JpegEncoder::new_with_quality(&mut out, 70).encode_image(&smaller).ok()?;
    }
    (out.len() <= lumen_link::MAX_SHOWN).then(|| base64::encode(&out))
}

/// Decodes raw image bytes (JPEG, PNG, GIF frame 0, BMP, etc.) and encodes them for phones.
pub fn encode_image_bytes(bytes: &[u8]) -> Option<String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(16_384), Some(16_384), Some(256 * 1024 * 1024));
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let rgb = img.thumbnail(MAX_SIDE, MAX_SIDE).into_rgb8();
    encode_rgb_image(&rgb)
}

/// Samples a 16x16 grid across the cropped BGRA region and returns true when every pixel is black.
fn is_blank_bgra(bgra: &[u8], (width, height): (usize, usize), stride_px: usize, [x0, y0, crop_w, crop_h]: [usize; 4]) -> bool {
    if crop_w == 0 || crop_h == 0 || x0 + crop_w > width || y0 + crop_h > height || stride_px < width {
        return true;
    }
    let cols = crop_w.min(16);
    let rows = crop_h.min(16);
    for ry in 0..rows {
        let y = y0 + (ry * (crop_h - 1)) / rows.saturating_sub(1).max(1);
        for rx in 0..cols {
            let x = x0 + (rx * (crop_w - 1)) / cols.saturating_sub(1).max(1);
            let idx = (y * stride_px + x) * 4;
            if idx + 2 >= bgra.len() {
                continue;
            }
            if bgra[idx] != 0 || bgra[idx + 1] != 0 || bgra[idx + 2] != 0 {
                return false;
            }
        }
    }
    true
}

/// Locates the active wallpaper file path inside Wallpaper Engine's `config.json`.
fn wallpaper_engine_selected_file(config_json: &str, primary_monitor_id: Option<&str>) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(config_json).ok()?;
    let selected = find_selected_wallpapers(&value)?;
    let extract_file = |entry: &serde_json::Value| -> Option<PathBuf> {
        let file = entry.get("file")?.as_str()?.trim();
        (!file.is_empty()).then(|| PathBuf::from(file))
    };
    if let Some(monitor_id) = primary_monitor_id {
        let wanted = monitor_id.to_lowercase();
        for (key, entry) in selected {
            if key.to_lowercase() == wanted {
                if let Some(path) = extract_file(entry) {
                    return Some(path);
                }
            }
        }
    }
    if let Some(entry) = selected.get("Monitor0") {
        if let Some(path) = extract_file(entry) {
            return Some(path);
        }
    }
    selected.values().find_map(extract_file)
}

fn find_selected_wallpapers(value: &serde_json::Value) -> Option<&serde_json::Map<String, serde_json::Value>> {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::Object(selected)) = map.get("selectedwallpapers") {
                return Some(selected);
            }
            map.values().find_map(find_selected_wallpapers)
        }
        serde_json::Value::Array(items) => items.iter().find_map(find_selected_wallpapers),
        _ => None,
    }
}

/// Resolves a Wallpaper Engine selected entry (image, scene folder, or `project.json`) to a readable image path.
fn wallpaper_engine_preview_path(selected: &Path) -> Option<PathBuf> {
    let is_image = |path: &Path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "bmp" | "webp" | "gif"))
    };
    if is_image(selected) && selected.is_file() {
        return Some(selected.to_path_buf());
    }
    let dir = if selected.is_dir() {
        selected
    } else {
        selected.parent()?
    };
    // A project may name its own preview, not an image elsewhere on this PC.
    let project_dir = dir.canonicalize().ok()?;
    let preview_file = |name: &str| {
        let relative = Path::new(name);
        if name.contains(':') || !is_image(relative) || !relative.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            return None;
        }
        let file = project_dir.join(relative).canonicalize().ok()?;
        (file.starts_with(&project_dir) && file.is_file()).then_some(file)
    };
    let project = if selected.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case("project.json")) {
        selected.to_path_buf()
    } else {
        dir.join("project.json")
    };
    if let Ok(text) = std::fs::read_to_string(&project) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
            if let Some(preview) = json.get("preview").and_then(|value| value.as_str()).filter(|name| !name.trim().is_empty()) {
                if let Some(candidate) = preview_file(preview) {
                    return Some(candidate);
                }
            }
        }
    }
    for name in ["preview.jpg", "preview.png", "preview.gif"] {
        if let Some(candidate) = preview_file(name) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use windows::core::{w, BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, GetSysColor, MonitorFromPoint, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, COLOR_DESKTOP, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, FindWindowW, GetClassNameW, GetParent, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
        SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    struct State {
        on: bool,
        last_key: Option<SourceKey>,
        last_sent: Option<Option<String>>,
        pending_since: Option<Instant>,
        cached_we_config: Option<PathBuf>,
        last_we_scan: Option<Instant>,
        events: Events,
    }

    pub fn run(queue: std::sync::mpsc::Receiver<Job>, events: Events) {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let mut state = State {
            on: false,
            last_key: None,
            last_sent: None,
            pending_since: None,
            cached_we_config: None,
            last_we_scan: None,
            events,
        };
        let mut next_poll: Option<Instant> = None;
        loop {
            let wait = match (state.on, state.pending_since, next_poll) {
                (false, _, _) => Duration::from_secs(3600),
                (true, Some(at), _) => at.saturating_duration_since(Instant::now()),
                (true, None, Some(at)) => at.saturating_duration_since(Instant::now()),
                (true, None, None) => Duration::ZERO,
            };
            match queue.recv_timeout(wait) {
                Ok(Job::Listen(on)) => {
                    let turned_on = on && !state.on;
                    state.on = on;
                    if turned_on {
                        state.pending_since = None;
                        next_poll = Some(Instant::now());
                    } else if !on {
                        state.pending_since = None;
                        next_poll = None;
                    }
                }
                Ok(Job::Look) => {
                    if state.on {
                        state.last_key = None;
                        state.pending_since = None;
                        state.last_we_scan = None;
                        next_poll = Some(Instant::now());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if state.on {
                        let settled = state.pending_since.is_some();
                        state.pending_since = None;
                        if let Some(retry_in) = state.check(settled) {
                            state.pending_since = Some(Instant::now() + retry_in);
                        }
                        next_poll = Some(Instant::now() + POLL_EVERY);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    impl State {
        fn we_config(&mut self, force_scan: bool) -> Option<PathBuf> {
            let cache_lost = self.cached_we_config.as_ref().is_some_and(|path| !path.is_file());
            if cache_lost {
                self.cached_we_config = None;
            }
            if we_scan_due(self.last_we_scan, Instant::now(), force_scan, cache_lost) {
                self.cached_we_config = find_wallpaper_engine_config();
                self.last_we_scan = Some(Instant::now());
            }
            self.cached_we_config.clone()
        }

        /// Returns `Some(delay)` when a live wallpaper config change needs a settle pause before re-capture.
        fn check(&mut self, settled: bool) -> Option<Duration> {
            // Revalidate the primary-monitor candidate/owner every poll. A
            // visible cached HWND and unchanged file are not proof it is still
            // the wallpaper for the current monitor.
            let primary = primary_monitor_rect();
            let we_config = self.we_config(settled);
            let config_sig = we_config.as_deref().and_then(FileSig::of);

            // Layer 1: Live wallpaper child window under Progman / WorkerW.
            if let Some(candidate) = find_live_wallpaper(primary) {
                let crop = [
                    candidate.crop.left - candidate.win_rect.left,
                    candidate.crop.top - candidate.win_rect.top,
                    candidate.crop.right - candidate.win_rect.left,
                    candidate.crop.bottom - candidate.win_rect.top,
                ];
                let key = SourceKey::LiveWindow { hwnd: candidate.hwnd.0 as isize, pid: candidate.pid, crop, config_sig: config_sig.clone() };
                if self.last_key.as_ref() == Some(&key) {
                    return None;
                }
                if !settled {
                    if let Some(SourceKey::LiveWindow { config_sig: old_sig, .. }) = &self.last_key {
                        if old_sig != &config_sig {
                            return Some(SETTLE_LIVE);
                        }
                    }
                }
                if let Some(encoded) = capture_window_cropped(&candidate, primary) {
                    self.last_key = Some(key);
                    self.send(Some(encoded));
                    return None;
                }
                // Live capture failed or returned blank; fall through to Layer 2 / Layer 3.
                self.last_key = Some(key);
            }

            // Layer 2: Wallpaper Engine config.json preview fallback.
            if let Some(config_path) = &we_config {
                let primary_id = desktop_wallpaper_primary().map(|(id, _)| id);
                if let Ok(json) = std::fs::read_to_string(config_path) {
                    if let Some(selected) = wallpaper_engine_selected_file(&json, primary_id.as_deref()) {
                        if let Some(preview) = wallpaper_engine_preview_path(&selected) {
                            if let Some(sig) = FileSig::of(&preview) {
                                let key = SourceKey::File(sig);
                                if self.last_key.as_ref() == Some(&key) {
                                    return None;
                                }
                                if let Ok(bytes) = std::fs::read(&preview) {
                                    if let Some(encoded) = encode_image_bytes(&bytes) {
                                        self.last_key = Some(key);
                                        self.send(Some(encoded));
                                        return None;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Layer 3: Standard Windows wallpaper / Spotlight / TranscodedWallpaper / solid color.
            if let Some(path) = standard_wallpaper_path() {
                if let Some(sig) = FileSig::of(&path) {
                    let key = SourceKey::File(sig);
                    if self.last_key.as_ref() == Some(&key) {
                        return None;
                    }
                    if let Ok(bytes) = std::fs::read(&path) {
                        if let Some(encoded) = encode_image_bytes(&bytes) {
                            self.last_key = Some(key);
                            self.send(Some(encoded));
                            return None;
                        }
                    }
                }
            }

            let color = unsafe { GetSysColor(COLOR_DESKTOP) };
            let key = SourceKey::Solid(color);
            if self.last_key.as_ref() == Some(&key) {
                return None;
            }
            let r = (color & 0xff) as u8;
            let g = ((color >> 8) & 0xff) as u8;
            let b = ((color >> 16) & 0xff) as u8;
            let solid = RgbImage::from_pixel(16, 9, Rgb([r, g, b]));
            let encoded = encode_rgb_image(&solid);
            self.last_key = Some(key);
            self.send(encoded);
            None
        }

        fn send(&mut self, picture: Option<String>) {
            if self.last_sent.as_ref() != Some(&picture) {
                self.last_sent = Some(picture.clone());
                (self.events)(picture);
            }
        }
    }

    fn primary_monitor_rect() -> RECT {
        let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            info.rcMonitor
        } else {
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
        }
    }

    fn overlap(a: RECT, b: RECT) -> Option<RECT> {
        let left = a.left.max(b.left);
        let top = a.top.max(b.top);
        let right = a.right.min(b.right);
        let bottom = a.bottom.min(b.bottom);
        (right - left >= MIN_OVERLAP && bottom - top >= MIN_OVERLAP).then_some(RECT { left, top, right, bottom })
    }

    struct Candidate {
        hwnd: HWND,
        pid: u32,
        win_rect: RECT,
        crop: RECT,
        host: HWND,
        area: i64,
    }

    fn window_class(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len > 0 { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }

    fn process_exe_path(pid: u32) -> Option<PathBuf> {
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut size) }.is_ok();
        let _ = unsafe { CloseHandle(handle) };
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..size as usize])))
    }

    /// Recheck both the direct shell host and its child owner, including just before printing.
    fn live_surface_owner(hwnd: HWND, host: HWND) -> Option<u32> {
        if unsafe { GetParent(hwnd) }.ok()? != host || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return None;
        }
        let owner = |window| {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
            Some((pid, process_exe_path(pid)?))
        };
        let (pid, renderer) = owner(hwnd)?;
        let (_, shell) = owner(host)?;
        live_surface::recognized(&window_class(host), shell.file_name()?.to_str()?, renderer.file_name()?.to_str()?).then_some(pid)
    }

    fn find_live_wallpaper(primary: RECT) -> Option<Candidate> {
        let mut hosts = Vec::new();
        if let Ok(progman) = unsafe { FindWindowW(w!("Progman"), None) } {
            if !progman.0.is_null() {
                hosts.push(progman);
            }
        }
        struct TopCtx {
            primary: RECT,
            hosts: Vec<HWND>,
        }
        unsafe extern "system" fn top_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut TopCtx);
            if unsafe { IsWindowVisible(hwnd) }.as_bool() && window_class(hwnd) == "WorkerW" {
                let mut rect = RECT::default();
                if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() && overlap(rect, ctx.primary).is_some() {
                    ctx.hosts.push(hwnd);
                }
            }
            BOOL(1)
        }
        let mut top_ctx = TopCtx { primary, hosts };
        let _ = unsafe { EnumWindows(Some(top_proc), LPARAM(&mut top_ctx as *mut _ as isize)) };

        struct ChildCtx {
            host: HWND,
            primary: RECT,
            candidates: Vec<Candidate>,
        }
        unsafe extern "system" fn child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = &mut *(lparam.0 as *mut ChildCtx);
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return BOOL(1);
            }
            let cls = window_class(hwnd);
            if matches!(cls.as_str(), "Progman" | "WorkerW" | "SHELLDLL_DefView" | "SysListView32" | "SysHeader32") {
                return BOOL(1);
            }
            let Some(pid) = live_surface_owner(hwnd, ctx.host) else { return BOOL(1) };
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
                return BOOL(1);
            }
            if let Some(crop) = overlap(rect, ctx.primary) {
                let area = i64::from(crop.right - crop.left) * i64::from(crop.bottom - crop.top);
                ctx.candidates.push(Candidate { hwnd, pid, win_rect: rect, crop, host: ctx.host, area });
            }
            BOOL(1)
        }
        let mut child_ctx = ChildCtx { host: HWND::default(), primary, candidates: Vec::new() };
        for host in top_ctx.hosts {
            child_ctx.host = host;
            let _ = unsafe { EnumChildWindows(Some(host), Some(child_proc), LPARAM(&mut child_ctx as *mut _ as isize)) };
        }
        child_ctx.candidates.into_iter().max_by_key(|cand| cand.area)
    }

    fn capture_window_cropped(cand: &Candidate, _primary: RECT) -> Option<String> {
        let dib_w = (cand.crop.right - cand.win_rect.left).clamp(1, 16_384);
        let dib_h = (cand.crop.bottom - cand.win_rect.top).clamp(1, 8_192);
        let crop_x0 = (cand.crop.left - cand.win_rect.left).max(0) as usize;
        let crop_y0 = (cand.crop.top - cand.win_rect.top).max(0) as usize;
        let crop_w = (cand.crop.right - cand.crop.left).max(0) as usize;
        let crop_h = (cand.crop.bottom - cand.crop.top).max(0) as usize;
        if crop_w == 0 || crop_h == 0 || crop_x0 + crop_w > dib_w as usize || crop_y0 + crop_h > dib_h as usize {
            return None;
        }

        let screen_dc = unsafe { GetDC(None) };
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
        if mem_dc.is_invalid() {
            unsafe { ReleaseDC(None, screen_dc) };
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: dib_w,
                biHeight: -dib_h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) };
        let Ok(dib) = dib else {
            let _ = unsafe { DeleteDC(mem_dc) };
            unsafe { ReleaseDC(None, screen_dc) };
            return None;
        };
        let old = unsafe { SelectObject(mem_dc, dib.into()) };
        const PW_RENDERFULLCONTENT: u32 = 2;
        let printed = live_surface_owner(cand.hwnd, cand.host) == Some(cand.pid)
            && unsafe { PrintWindow(cand.hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) }.as_bool();

        let result = if printed && !bits.is_null() {
            let stride_px = dib_w as usize;
            let len = stride_px * dib_h as usize * 4;
            let bgra = unsafe { std::slice::from_raw_parts(bits as *const u8, len) };
            if is_blank_bgra(bgra, (dib_w as usize, dib_h as usize), stride_px, [crop_x0, crop_y0, crop_w, crop_h]) {
                None
            } else {
                let mut rgb = RgbImage::new(crop_w as u32, crop_h as u32);
                for y in 0..crop_h {
                    let row_start = (crop_y0 + y) * stride_px + crop_x0;
                    for x in 0..crop_w {
                        let idx = (row_start + x) * 4;
                        rgb.put_pixel(x as u32, y as u32, Rgb([bgra[idx + 2], bgra[idx + 1], bgra[idx]]));
                    }
                }
                encode_rgb_image(&rgb)
            }
        } else {
            None
        };

        unsafe {
            SelectObject(mem_dc, old);
            let _ = DeleteObject(dib.into());
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);
        }
        result
    }

    fn find_wallpaper_engine_config() -> Option<PathBuf> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
            loop {
                let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase();
                if matches!(name.as_str(), "wallpaper32.exe" | "wallpaper64.exe") {
                    if let Some(exe) = process_exe_path(entry.th32ProcessID) {
                        let config = exe.parent()?.join("config.json");
                        if config.is_file() {
                            found = Some(config);
                            break;
                        }
                    }
                }
                if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        let _ = unsafe { CloseHandle(snapshot) };
        found
    }

    fn take_pwstr(pwstr: PWSTR) -> Option<String> {
        if pwstr.is_null() {
            return None;
        }
        let text = unsafe { pwstr.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(pwstr.0 as *const c_void)) };
        text
    }

    fn desktop_wallpaper_primary() -> Option<(String, Option<PathBuf>)> {
        let wallpaper: IDesktopWallpaper = unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }.ok()?;
        let count = unsafe { wallpaper.GetMonitorDevicePathCount() }.ok()?;
        let mut fallback = None;
        for index in 0..count {
            let Ok(raw_id) = (unsafe { wallpaper.GetMonitorDevicePathAt(index) }) else { continue };
            let rect = unsafe { wallpaper.GetMonitorRECT(raw_id) }.ok();
            let path = unsafe { wallpaper.GetWallpaper(raw_id) }.ok().and_then(take_pwstr).filter(|p| !p.is_empty()).map(PathBuf::from);
            let Some(id) = take_pwstr(raw_id) else { continue };
            if rect.is_some_and(|r| r.left <= 0 && r.right > 0 && r.top <= 0 && r.bottom > 0) {
                return Some((id, path));
            }
            if fallback.is_none() {
                fallback = Some((id, path));
            }
        }
        fallback
    }

    fn standard_wallpaper_path() -> Option<PathBuf> {
        if let Some((_, Some(path))) = desktop_wallpaper_primary() {
            if path.is_file() {
                return Some(path);
            }
        }
        let mut buf = [0u16; 1024];
        let ok = unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as u32, Some(buf.as_mut_ptr() as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok();
        if ok {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            if end > 0 {
                let path = PathBuf::from(String::from_utf16_lossy(&buf[..end]));
                if path.is_file() {
                    return Some(path);
                }
            }
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let transcoded = PathBuf::from(appdata).join("Microsoft").join("Windows").join("Themes").join("TranscodedWallpaper");
            if transcoded.is_file() {
                return Some(transcoded);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_engine_cache_refreshes_even_while_path_is_valid() {
        let now = Instant::now();
        assert!(we_scan_due(None, now, false, false));
        assert!(!we_scan_due(Some(now), now, false, false));
        assert!(!we_scan_due(Some(now), now + WE_RESCAN - Duration::from_millis(1), false, false));
        assert!(we_scan_due(Some(now), now + WE_RESCAN, false, false));
        assert!(we_scan_due(Some(now), now, true, false));
        assert!(we_scan_due(Some(now), now, false, true));
    }

    #[test]
    fn live_wallpaper_crop_change_invalidates_cached_key() {
        let key = |crop| SourceKey::LiveWindow { hwnd: 1, pid: 2, crop, config_sig: None };
        assert_eq!(key([0, 0, 640, 360]), key([0, 0, 640, 360]));
        assert_ne!(key([0, 0, 640, 360]), key([0, 0, 800, 450]));
    }

    #[test]
    fn parses_wallpaper_engine_config_and_project_preview() {
        let dir = std::env::temp_dir().join(format!("lumen-we-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let scene_dir = dir.join("scene");
        let fallback_dir = dir.join("fallback");
        std::fs::create_dir_all(&scene_dir).unwrap();
        std::fs::create_dir_all(&fallback_dir).unwrap();
        std::fs::write(scene_dir.join("thumb.jpg"), b"x").unwrap();
        std::fs::write(scene_dir.join("project.json"), r#"{"preview":"thumb.jpg"}"#).unwrap();
        std::fs::write(fallback_dir.join("preview.png"), b"x").unwrap();
        let direct = dir.join("direct.webp");
        std::fs::write(&direct, b"x").unwrap();

        let json = serde_json::json!({
            "user": {
                "general": {
                    "wallpaperconfig": {
                        "selectedwallpapers": {
                            "Monitor0": { "file": scene_dir.join("project.json") },
                            "\\\\?\\DISPLAY#ABC": { "file": direct }
                        }
                    }
                }
            }
        })
        .to_string();

        assert_eq!(wallpaper_engine_selected_file(&json, Some("\\\\?\\display#abc")), Some(direct.clone()));
        assert_eq!(wallpaper_engine_selected_file(&json, Some("unknown")), Some(scene_dir.join("project.json")));
        assert_eq!(wallpaper_engine_preview_path(&direct), Some(direct));
        assert_eq!(wallpaper_engine_preview_path(&scene_dir.join("project.json")), Some(scene_dir.join("thumb.jpg").canonicalize().unwrap()));
        assert_eq!(wallpaper_engine_preview_path(&fallback_dir), Some(fallback_dir.join("preview.png").canonicalize().unwrap()));

        std::fs::write(scene_dir.join("project.json"), r#"{"preview":"../direct.webp"}"#).unwrap();
        assert_eq!(wallpaper_engine_preview_path(&scene_dir), None);
        std::fs::write(scene_dir.join("project.json"), serde_json::json!({"preview": dir.join("direct.webp")}).to_string()).unwrap();
        assert_eq!(wallpaper_engine_preview_path(&scene_dir), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_blank_bgra_capture() {
        let mut buf = vec![0u8; 4 * 4 * 4];
        assert!(is_blank_bgra(&buf, (4, 4), 4, [0, 0, 4, 4]));
        buf[(2 * 4 + 2) * 4 + 2] = 42;
        assert!(!is_blank_bgra(&buf, (4, 4), 4, [0, 0, 4, 4]));
        assert!(is_blank_bgra(&buf, (4, 4), 4, [0, 0, 2, 2]));
    }

    #[test]
    fn encodes_wallpaper_to_bounded_jpeg() {
        let img = RgbImage::from_fn(1920, 1080, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 120]));
        let encoded = encode_rgb_image(&img).expect("encoded jpeg");
        let bytes = base64::decode(&encoded).expect("valid base64");
        assert!(bytes.len() <= lumen_link::MAX_SHOWN);
        assert!(bytes.starts_with(&[0xff, 0xd8, 0xff]));
        let decoded = image::load_from_memory(&bytes).expect("valid jpeg");
        assert_eq!((decoded.width(), decoded.height()), (640, 360));
    }
}
