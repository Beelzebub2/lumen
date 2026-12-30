//! Captures a screen or a window the user picks, with Windows' own picker (Windows Graphics Capture). Each new
//! picture arrives on a capture thread as a texture on Lumen's graphics device.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::core::{IInspectable, Interface, Result, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCapturePicker, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::UI::Shell::IInitializeWithWindow;
use windows::Win32::Foundation::{LPARAM, RECT};

use winit::window::Window;

use crate::gfx::Gpu;

/// A screen or window the user picked.
pub type Item = GraphicsCaptureItem;

/// Whether this Windows can capture at all (Windows 10 1903 and later).
pub fn supported() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| GraphicsCaptureSession::IsSupported().unwrap_or(false))
}

/// Opens Windows' picker over `window`; `done` gets the screen or window chosen, or `None` when the picker
/// was closed. It is called on the window's thread.
pub fn pick(window: &Window, done: impl FnOnce(Option<GraphicsCaptureItem>) + Send + 'static) -> Result<()> {
    let window = crate::system::hwnd(window).ok_or_else(|| windows::core::Error::new(E_FAIL, "no window handle"))?;
    let picker = GraphicsCapturePicker::new()?;
    unsafe { picker.cast::<IInitializeWithWindow>()?.Initialize(window)? };
    picker.PickSingleItemAsync()?.when(move |result| done(result.ok()))
}

/// For testing without the picker: the top-level window with exactly this title. Debug builds only.
#[cfg(debug_assertions)]
pub fn window_titled(title: &str) -> Option<GraphicsCaptureItem> {
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let hwnd = unsafe { FindWindowW(None, &HSTRING::from(title)) }.ok()?;
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?;
    unsafe { interop.CreateForWindow(hwnd) }.ok()
}

/// A picture as captured: the texture is only valid during the call.
pub struct Picture<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub size: (u32, u32),
    /// The system's time for this picture.
    pub time: Duration,
}

pub struct Capture {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    item: GraphicsCaptureItem,
    frame_token: i64,
    closed_token: i64,
}

impl Capture {
    /// Starts capturing `item`; `picture` runs for each new picture on the capture thread, and `closed` once
    /// the window or screen goes away.
    pub fn start(
        gpu: &Arc<Gpu>,
        item: GraphicsCaptureItem,
        picture: impl FnMut(Picture) + Send + 'static,
        closed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Capture> {
        let device: IDXGIDevice = gpu.device.cast()?;
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device)? }.cast()?;
        let size = item.Size()?;
        const CAPTURE_BUFFERS: i32 = 2;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, CAPTURE_BUFFERS, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(true);
        // Windows 11 can leave out the yellow border; it is the user's choice on Windows 10.
        let _ = session.SetIsBorderRequired(false);

        let state = Mutex::new((picture, size, Agile(device)));
        let frame_token = pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
            let Some(pool) = pool.as_ref() else { return Ok(()) };
            // Serialize acquisition and conversion. Drain at most the pool
            // capacity so a continuously replenished queue cannot starve the
            // actual conversion on a high-refresh display.
            let mut state = state.lock().unwrap();
            let mut latest = None;
            for _ in 0..CAPTURE_BUFFERS {
                let Ok(next) = pool.TryGetNextFrame() else { break };
                if let Some(stale) = latest.replace(next) {
                    let _ = stale.Close();
                }
            }
            let Some(frame) = latest else { return Ok(()) };
            let content = frame.ContentSize()?;
            let (picture, size, device) = &mut *state;
            if content.Width != size.Width || content.Height != size.Height {
                // The window changed size: the next pictures come at the new size.
                *size = content;
                pool.Recreate(&device.0, DirectXPixelFormat::B8G8R8A8UIntNormalized, CAPTURE_BUFFERS, content)?;
            }
            let texture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
            let time = Duration::from_nanos(frame.SystemRelativeTime()?.Duration.max(0) as u64 * 100);
            let width = content.Width.max(1) as u32;
            let height = content.Height.max(1) as u32;
            picture(Picture { texture: &texture, size: (width, height), time });
            let _ = frame.Close();
            Ok(())
        }))?;
        let closed_token = item.Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
            closed();
            Ok(())
        }))?;
        session.StartCapture()?;
        Ok(Capture { session, pool, item, frame_token, closed_token })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.closed_token);
        // Lets go of the picture handler, and with it the way to the encoder, which then ends.
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// The WinRT wrapper of Lumen's graphics device. It is free-threaded, as the device under it is.
struct Agile(IDirect3DDevice);

// SAFETY: the Direct3D 11 device is multithread protected and its WinRT wrapper is agile.
unsafe impl Send for Agile {}

/// The item's name, as the picker showed it.
pub fn name(item: &GraphicsCaptureItem) -> String {
    item.DisplayName().map(|name: HSTRING| name.to_string_lossy()).unwrap_or_default()
}

/// Whether the item is a whole screen: its size is exactly one of the monitors'. A picture of a whole screen
/// includes Lumen's own window, so the phone's picture would repeat inside itself.
pub fn is_screen(item: &GraphicsCaptureItem) -> bool {
    let Ok(SizeInt32 { Width: width, Height: height }) = item.Size() else { return false };
    let mut sizes: Vec<(i32, i32)> = Vec::new();
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> windows::core::BOOL {
        let sizes = &mut *(data.0 as *mut Vec<(i32, i32)>);
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let r = info.rcMonitor;
            sizes.push((r.right - r.left, r.bottom - r.top));
        }
        true.into()
    }
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut sizes as *mut _ as isize));
    }
    sizes.contains(&(width, height))
}
