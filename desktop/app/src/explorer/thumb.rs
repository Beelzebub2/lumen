//! Out-of-process Cloud Files `IThumbnailProvider` hosted inside `Lumen.exe`.
//! Serves image and video thumbnails for dehydrated phone placeholders via the phone's
//! MediaStore `What::Thumbnail` API (never hydrating the placeholder file itself).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use image::imageops::FilterType;
use lumen_link::data::{Photo, What, Why};
use windows::core::{implement, Interface, Ref, Result as WinResult, GUID};
use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER};
use windows::Win32::Graphics::Gdi::{
    CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
    HGDIOBJ,
};
use windows::Win32::System::Com::{CoTaskMemFree, IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Shell::{
    IInitializeWithItem, IInitializeWithItem_Impl, IShellItem, IThumbnailProvider,
    IThumbnailProvider_Impl, SIGDN_FILESYSPATH, WTSAT_ARGB, WTSAT_RGB, WTSAT_UNKNOWN,
    WTS_ALPHATYPE,
};

use super::sync::{read_placeholder_identity, DataPool, PhoneContext};
use crate::sync::data::{Door, Trouble};

/// COM CLSID registered under `desktop3:ThumbnailProviderHandler` in `AppxManifest.xml`.
pub const THUMBNAIL_PROVIDER_CLSID: GUID = GUID::from_u128(0x7c9e4a21_8b3f_4d56_9e12_6a8f3c2d1e46);

const MAX_CACHE_ENTRIES: usize = 256;
const MAX_THUMB_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_FALLBACK_BYTES: u64 = 8 * 1024 * 1024;
const PHOTO_INDEX_MAX_PAGES: usize = 40;
const PHOTO_INDEX_PAGE_SIZE: u32 = 500;
const PHOTO_INDEX_STALE_AFTER: Duration = Duration::from_secs(5 * 60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
}

/// Returns the media kind for supported image/video placeholder extensions.
pub fn media_kind_for_path(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "heic" | "heif" | "avif" | "dng"
        | "tif" | "tiff" => Some(MediaKind::Image),
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "3gp" | "avi" | "wmv" | "ts" => {
            Some(MediaKind::Video)
        }
        _ => None,
    }
}

fn can_fallback_decode(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "gif"))
}

fn side_bucket(cx: u32) -> u32 {
    if cx <= 128 {
        128
    } else if cx <= 256 {
        256
    } else {
        512
    }
}

// ---------------------------------------------------------------------- MediaStore PhotoIndex

#[derive(Default)]
struct PhotoIndexData {
    loaded_at: Option<Instant>,
    /// `(lowercase_name, size) -> Vec<(id, time_ms)>`
    by_name_size: HashMap<(String, u64), Vec<(String, u64)>>,
    /// `lowercase_name -> Some(id)` if unique, `None` if ambiguous across multiple entries.
    unique_by_name: HashMap<String, Option<String>>,
}

impl PhotoIndexData {
    fn from_photos(photos: Vec<Photo>) -> Self {
        let mut by_name_size: HashMap<(String, u64), Vec<(String, u64)>> = HashMap::new();
        let mut unique_by_name: HashMap<String, Option<String>> = HashMap::new();
        for p in photos {
            if p.id.is_empty() || p.name.is_empty() {
                continue;
            }
            let lower = p.name.to_lowercase();
            by_name_size
                .entry((lower.clone(), p.size))
                .or_default()
                .push((p.id.clone(), p.time));
            unique_by_name
                .entry(lower)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(p.id));
        }
        Self { loaded_at: Some(Instant::now()), by_name_size, unique_by_name }
    }

    fn lookup(&self, name: &str, size: u64, modified_ms: u64) -> Option<String> {
        let lower = name.to_lowercase();
        if let Some(matches) = self.by_name_size.get(&(lower.clone(), size)) {
            return matches
                .iter()
                .min_by_key(|(_, time_ms)| time_ms.abs_diff(modified_ms))
                .map(|(id, _)| id.clone());
        }
        self.unique_by_name.get(&lower).and_then(|id| id.clone())
    }
}

/// Lazily loaded MediaStore photo/video index for mapping Explorer file names to `What::Thumbnail` IDs.
pub struct PhotoIndex {
    load_lock: tokio::sync::Mutex<()>,
    data: Mutex<PhotoIndexData>,
}

impl PhotoIndex {
    pub fn new() -> Self {
        Self { load_lock: tokio::sync::Mutex::new(()), data: Mutex::new(PhotoIndexData::default()) }
    }

    pub fn is_loaded(&self) -> bool {
        self.data.lock().unwrap().loaded_at.is_some()
    }

    pub async fn prewarm(&self, pool: &DataPool, door: &Door) {
        if self.is_loaded() {
            return;
        }
        let _ = self.reload_if_needed(pool, door, false).await;
    }

    pub async fn resolve(
        &self,
        pool: &DataPool,
        door: &Door,
        name: &str,
        size: u64,
        modified_ms: u64,
    ) -> Option<String> {
        if let Some(id) = self.data.lock().unwrap().lookup(name, size, modified_ms) {
            return Some(id);
        }
        if self.reload_if_needed(pool, door, true).await {
            return self.data.lock().unwrap().lookup(name, size, modified_ms);
        }
        None
    }

    async fn reload_if_needed(&self, pool: &DataPool, door: &Door, allow_stale_refresh: bool) -> bool {
        let _guard = self.load_lock.lock().await;
        let should_load = {
            let data = self.data.lock().unwrap();
            match data.loaded_at {
                None => true,
                Some(at) => allow_stale_refresh && at.elapsed() >= PHOTO_INDEX_STALE_AFTER,
            }
        };
        if !should_load {
            return false;
        }
        let mut all = Vec::new();
        let mut before: Option<String> = None;
        for _ in 0..PHOTO_INDEX_MAX_PAGES {
            match pool.ask_photos(door, before.as_deref(), PHOTO_INDEX_PAGE_SIZE).await {
                Ok((page, more)) => {
                    if page.is_empty() {
                        break;
                    }
                    let last_id = page.last().map(|p| p.id.clone());
                    all.extend(page);
                    if !more || last_id.is_none() || last_id == before {
                        break;
                    }
                    before = last_id;
                }
                Err(Trouble::Refused(Why::Off | Why::NotAllowed, detail)) => {
                    log::debug!("Explorer thumbnail PhotoIndex unavailable: {detail}");
                    // Avoid hammering a phone that has Photos access off.
                    self.data.lock().unwrap().loaded_at = Some(Instant::now());
                    return false;
                }
                Err(err) => {
                    log::debug!("Explorer thumbnail PhotoIndex load failed: {err}");
                    if all.is_empty() {
                        return false;
                    }
                    break;
                }
            }
        }
        let count = all.len();
        *self.data.lock().unwrap() = PhotoIndexData::from_photos(all);
        log::info!("Explorer thumbnail PhotoIndex loaded {count} media items");
        true
    }
}

// ---------------------------------------------------------------------- Registry & Cache

#[derive(Clone, Hash, PartialEq, Eq)]
struct CacheKey {
    phone_id: String,
    android_path: String,
    size: u64,
    modified_ms: u64,
    side: u32,
}

struct ByteCache {
    map: HashMap<CacheKey, Arc<Vec<u8>>>,
    order: VecDeque<CacheKey>,
}

impl ByteCache {
    fn new() -> Self {
        Self { map: HashMap::new(), order: VecDeque::new() }
    }

    fn get(&mut self, key: &CacheKey) -> Option<Arc<Vec<u8>>> {
        let value = self.map.get(key).cloned()?;
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
        Some(value)
    }

    fn insert(&mut self, key: CacheKey, bytes: Arc<Vec<u8>>) {
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        } else if self.order.len() >= MAX_CACHE_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, bytes);
    }

    fn remove_phone(&mut self, phone_id: &str) {
        self.map.retain(|k, _| k.phone_id != phone_id);
        self.order.retain(|k| k.phone_id != phone_id);
    }
}

pub struct ThumbRegistry {
    roots: Mutex<Vec<(String, Arc<PhoneContext>)>>,
    cache: Mutex<ByteCache>,
}

impl ThumbRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self { roots: Mutex::new(Vec::new()), cache: Mutex::new(ByteCache::new()) })
    }

    pub(crate) fn register(&self, root: &Path, context: Arc<PhoneContext>) {
        let prefix = normalize_prefix(root);
        let mut roots = self.roots.lock().unwrap();
        roots.retain(|(existing, ctx)| existing != &prefix && ctx.phone_id != context.phone_id);
        roots.push((prefix, context));
    }

    pub fn remove(&self, phone_id: &str) {
        self.roots.lock().unwrap().retain(|(_, ctx)| ctx.phone_id != phone_id);
        self.cache.lock().unwrap().remove_phone(phone_id);
    }

    pub fn clear(&self) {
        self.roots.lock().unwrap().clear();
    }

    fn find_context(&self, path: &Path) -> Option<Arc<PhoneContext>> {
        let lower = path.display().to_string().replace('/', "\\").to_lowercase();
        let roots = self.roots.lock().unwrap();
        roots
            .iter()
            .filter(|(prefix, _)| lower.starts_with(prefix))
            .max_by_key(|(prefix, _)| prefix.len())
            .map(|(_, ctx)| Arc::clone(ctx))
    }

    fn get_cached(&self, key: &CacheKey) -> Option<Arc<Vec<u8>>> {
        self.cache.lock().unwrap().get(key)
    }

    fn put_cached(&self, key: CacheKey, bytes: Arc<Vec<u8>>) {
        self.cache.lock().unwrap().insert(key, bytes);
    }
}

fn normalize_prefix(root: &Path) -> String {
    let mut s = root.display().to_string().replace('/', "\\").to_lowercase();
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

// ---------------------------------------------------------------------- COM objects

#[implement(IInitializeWithItem, IThumbnailProvider)]
struct ThumbnailProvider {
    registry: Arc<ThumbRegistry>,
    path: Mutex<Option<PathBuf>>,
}

impl IInitializeWithItem_Impl for ThumbnailProvider_Impl {
    fn Initialize(&self, psi: Ref<IShellItem>, _grfmode: u32) -> WinResult<()> {
        let item = psi.ok()?;
        let display = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
        let path_str = unsafe { display.to_string() };
        unsafe { CoTaskMemFree(Some(display.0.cast())) };
        let path = PathBuf::from(path_str.map_err(|_| windows::core::Error::from(E_FAIL))?);
        *self.path.lock().unwrap() = Some(path);
        Ok(())
    }
}

impl IThumbnailProvider_Impl for ThumbnailProvider_Impl {
    fn GetThumbnail(
        &self,
        cx: u32,
        phbmp: *mut HBITMAP,
        pdwalpha: *mut WTS_ALPHATYPE,
    ) -> WinResult<()> {
        if phbmp.is_null() || pdwalpha.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *phbmp = HBITMAP::default();
            *pdwalpha = WTSAT_UNKNOWN;
        }
        let path = self.path.lock().unwrap().clone().ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        let media_kind = media_kind_for_path(&path).ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        let context = self.registry.find_context(&path).ok_or_else(|| windows::core::Error::from(E_FAIL))?;

        // Use metadata + placeholder identity only; never open the file body (would hydrate on-demand).
        let meta = std::fs::metadata(&path).map_err(|_| windows::core::Error::from(E_FAIL))?;
        if !meta.is_file() {
            return Err(E_FAIL.into());
        }
        let size = meta.len();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        let android_path = read_placeholder_identity(&path).filter(|s| !s.is_empty()).ok_or_else(|| windows::core::Error::from(E_FAIL))?;
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let side = side_bucket(cx);

        let cache_key = CacheKey {
            phone_id: context.phone_id.clone(),
            android_path: android_path.clone(),
            size,
            modified_ms,
            side,
        };
        let bytes = if let Some(hit) = self.registry.get_cached(&cache_key) {
            hit
        } else {
            let fetched = context.runtime.block_on(async {
                tokio::time::timeout(
                    FETCH_TIMEOUT,
                    fetch_thumbnail_bytes(&context, &file_name, &android_path, size, modified_ms, side, media_kind, &path),
                )
                .await
            });
            let Ok(Some(data)) = fetched else {
                return Err(E_FAIL.into());
            };
            let arc = Arc::new(data);
            self.registry.put_cached(cache_key, Arc::clone(&arc));
            arc
        };

        let (hbmp, alpha) = bytes_to_hbitmap(&bytes, cx.clamp(16, 1024)).map_err(|_| windows::core::Error::from(E_FAIL))?;
        unsafe {
            *phbmp = hbmp;
            *pdwalpha = alpha;
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_thumbnail_bytes(
    context: &PhoneContext,
    file_name: &str,
    android_path: &str,
    size: u64,
    modified_ms: u64,
    side: u32,
    media_kind: MediaKind,
    local_path: &Path,
) -> Option<Vec<u8>> {
    let door = (context.doors)(&context.phone_id)?;
    if let Some(photo_id) = context.photo_index.resolve(&context.pool, &door, file_name, size, modified_ms).await {
        match context.pool.whole(&door, What::Thumbnail { id: photo_id, side }, MAX_THUMB_BYTES).await {
            Ok(bytes) if !bytes.is_empty() => return Some(bytes),
            Ok(_) => {}
            Err(err) => log::debug!("Explorer thumbnail fetch failed for {file_name}: {err}"),
        }
    }
    if media_kind == MediaKind::Image && size > 0 && size <= MAX_IMAGE_FALLBACK_BYTES && can_fallback_decode(local_path) {
        match context
            .pool
            .whole(&door, What::Path { path: android_path.to_string() }, MAX_IMAGE_FALLBACK_BYTES as usize)
            .await
        {
            Ok(bytes) if !bytes.is_empty() => return Some(bytes),
            Ok(_) => {}
            Err(err) => log::debug!("Explorer fallback image fetch failed for {file_name}: {err}"),
        }
    }
    None
}

/// Decodes image bytes, fits them inside `max_side`, and builds a top-down 32-bit BGRA `HBITMAP`.
pub fn bytes_to_hbitmap(bytes: &[u8], max_side: u32) -> Result<(HBITMAP, WTS_ALPHATYPE), String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("decode thumbnail: {e}"))?;
    let (src_w, src_h) = (img.width().max(1), img.height().max(1));
    let target = if src_w > max_side || src_h > max_side {
        img.resize(max_side, max_side, FilterType::Triangle)
    } else {
        img
    };
    let rgba = target.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    if w == 0 || h == 0 {
        return Err("empty thumbnail".into());
    }
    let has_alpha = rgba.pixels().any(|p| p[3] < 255);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits_ptr: *mut core::ffi::c_void = core::ptr::null_mut();
    let hbmp = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }
        .map_err(|e| format!("CreateDIBSection: {e}"))?;
    if bits_ptr.is_null() {
        let _ = unsafe { DeleteObject(HGDIOBJ(hbmp.0)) };
        return Err("CreateDIBSection returned null bits".into());
    }
    let pixel_count = (w as usize) * (h as usize);
    let dst = unsafe { std::slice::from_raw_parts_mut(bits_ptr.cast::<u8>(), pixel_count * 4) };
    let src = rgba.as_raw();
    for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut()) {
        let a = s[3] as u16;
        d[0] = ((s[2] as u16 * a + 127) / 255) as u8; // B (premultiplied)
        d[1] = ((s[1] as u16 * a + 127) / 255) as u8; // G
        d[2] = ((s[0] as u16 * a + 127) / 255) as u8; // R
        d[3] = s[3]; // A
    }
    Ok((hbmp, if has_alpha { WTSAT_ARGB } else { WTSAT_RGB }))
}

#[implement(IClassFactory)]
pub struct ThumbnailClassFactory {
    registry: Arc<ThumbRegistry>,
}

impl ThumbnailClassFactory {
    pub fn new(registry: Arc<ThumbRegistry>) -> Self {
        Self { registry }
    }
}

impl IClassFactory_Impl for ThumbnailClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> WinResult<()> {
        if ppvobject.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *ppvobject = core::ptr::null_mut() };
        if punkouter.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let provider: IThumbnailProvider = ThumbnailProvider {
            registry: Arc::clone(&self.registry),
            path: Mutex::new(None),
        }
        .into();
        let hr = unsafe { provider.query(riid, ppvobject) };
        hr.ok()
    }

    fn LockServer(&self, _flock: windows::core::BOOL) -> WinResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{GetObjectW, BITMAP};

    #[test]
    fn recognizes_media_extensions_and_side_buckets() {
        assert_eq!(media_kind_for_path(Path::new("IMG_001.JPG")), Some(MediaKind::Image));
        assert_eq!(media_kind_for_path(Path::new("pic.heic")), Some(MediaKind::Image));
        assert_eq!(media_kind_for_path(Path::new("clip.MP4")), Some(MediaKind::Video));
        assert_eq!(media_kind_for_path(Path::new("movie.mov")), Some(MediaKind::Video));
        assert_eq!(media_kind_for_path(Path::new("notes.pdf")), None);
        assert_eq!(media_kind_for_path(Path::new("song.mp3")), None);
        assert_eq!(media_kind_for_path(Path::new("noext")), None);
        assert_eq!(side_bucket(96), 128);
        assert_eq!(side_bucket(256), 256);
        assert_eq!(side_bucket(512), 512);
    }

    #[test]
    fn photo_index_prefers_exact_name_size_and_closest_time() {
        let idx = PhotoIndexData::from_photos(vec![
            Photo { id: "1".into(), name: "IMG_1.jpg".into(), size: 100, time: 1_000, ..Default::default() },
            Photo { id: "2".into(), name: "IMG_1.jpg".into(), size: 100, time: 5_000, ..Default::default() },
            Photo { id: "3".into(), name: "VID_9.mp4".into(), size: 9_000, time: 2_000, video: Some(4_000), ..Default::default() },
        ]);
        assert_eq!(idx.lookup("img_1.jpg", 100, 4_800).as_deref(), Some("2"));
        assert_eq!(idx.lookup("img_1.jpg", 100, 1_100).as_deref(), Some("1"));
        assert_eq!(idx.lookup("img_1.jpg", 999, 1_100), None);
        assert_eq!(idx.lookup("vid_9.mp4", 9_000, 2_000).as_deref(), Some("3"));
        assert_eq!(idx.lookup("vid_9.mp4", 8_888, 2_000).as_deref(), Some("3"));
    }

    #[test]
    fn timeout_runs_inside_runtime_context_from_plain_thread() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let res = rt.handle().block_on(async {
            tokio::time::timeout(Duration::from_millis(50), async { 42 }).await
        });
        assert_eq!(res.unwrap(), 42);
    }

    #[test]
    fn bytes_to_hbitmap_produces_valid_scaled_dib() {
        let mut buf = Vec::new();
        let img = image::RgbaImage::from_pixel(400, 200, image::Rgba([240, 160, 20, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
            .unwrap();
        let (hbmp, alpha) = bytes_to_hbitmap(&buf, 200).expect("HBITMAP");
        assert!(!hbmp.is_invalid());
        assert_eq!(alpha, WTSAT_RGB);
        let mut bm = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ(hbmp.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            )
        };
        let _ = unsafe { DeleteObject(HGDIOBJ(hbmp.0)) };
        assert!(got > 0);
        assert_eq!(bm.bmWidth, 200);
        assert_eq!(bm.bmHeight, 100);
        assert_eq!(bm.bmBitsPixel, 32);
    }
}
