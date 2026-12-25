//! One Direct3D 11 device for the whole app. The video decoder writes the phone's frames into textures on this
//! device, and every window draws them from there, so a frame never leaves the graphics card.

pub mod canvas;
pub mod capture;
pub mod painter;
pub mod surface;
pub mod video;

pub use canvas::Canvas;
pub use painter::VideoSlot;

use std::sync::{Arc, OnceLock};

use windows::core::{Interface, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11VideoContext, ID3D11VideoDevice,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{DCompositionCreateDevice, IDCompositionDevice};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGIFactory5, DXGI_CREATE_FACTORY_FLAGS, DXGI_FEATURE_PRESENT_ALLOW_TEARING,
};

/// The shared device. Direct3D 11 devices may be used from any thread; the immediate context is guarded by the
/// device's own lock, turned on below, because the decoder threads use it too.
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub video_device: ID3D11VideoDevice,
    pub video_context: ID3D11VideoContext,
    pub factory: IDXGIFactory2,
    /// Whether windows may present without waiting for the display (variable refresh rate displays).
    pub tearing: bool,
    /// False when Windows offered only its software renderer.
    pub hardware: bool,
    /// What puts windows that let through what is behind them on the screen; made for the first such window.
    compositor: OnceLock<Option<IDCompositionDevice>>,
}

// SAFETY: Direct3D 11 devices are free-threaded, and multithread protection is on for the immediate context.
unsafe impl Send for Gpu {}
unsafe impl Sync for Gpu {}

impl Gpu {
    pub fn new() -> Result<Arc<Gpu>> {
        let (device, context, hardware) = match create(D3D_DRIVER_TYPE_HARDWARE) {
            Ok((device, context)) => (device, context, true),
            Err(error) => {
                log::warn!("No hardware Direct3D device ({error}); using WARP");
                let (device, context) = create(D3D_DRIVER_TYPE_WARP)?;
                (device, context, false)
            }
        };
        unsafe {
            let multithread: ID3D11Multithread = context.cast()?;
            let _ = multithread.SetMultithreadProtected(true);
        }
        let video_device: ID3D11VideoDevice = device.cast()?;
        let video_context: ID3D11VideoContext = context.cast()?;
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))? };
        let tearing = factory
            .cast::<IDXGIFactory5>()
            .map(|factory5| {
                let mut allowed = windows::core::BOOL(0);
                unsafe {
                    factory5.CheckFeatureSupport(
                        DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                        &mut allowed as *mut _ as *mut _,
                        std::mem::size_of_val(&allowed) as u32,
                    )
                }
                .is_ok()
                    && allowed.as_bool()
            })
            .unwrap_or(false);
        Ok(Arc::new(Gpu { device, context, video_device, video_context, factory, tearing, hardware, compositor: OnceLock::new() }))
    }

    /// DirectComposition, or `None` where Windows does not offer it.
    pub(crate) fn compositor(&self) -> Option<&IDCompositionDevice> {
        let create = || {
            // For testing a debug build: LUMEN_OPAQUE=1 does without.
            if cfg!(debug_assertions) && std::env::var_os("LUMEN_OPAQUE").is_some() {
                return None;
            }
            let device = self.device.cast::<IDXGIDevice>().and_then(|device| unsafe { DCompositionCreateDevice(&device) });
            device.inspect_err(|error| log::warn!("No see-through windows: {error}")).ok()
        };
        self.compositor.get_or_init(create).as_ref()
    }
}

fn create(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    const LEVELS: [D3D_FEATURE_LEVEL; 4] =
        [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
    let flags = D3D11_CREATE_DEVICE_FLAG(D3D11_CREATE_DEVICE_BGRA_SUPPORT.0 | D3D11_CREATE_DEVICE_VIDEO_SUPPORT.0);
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            flags,
            Some(&LEVELS),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    Ok((device.unwrap(), context.unwrap()))
}
