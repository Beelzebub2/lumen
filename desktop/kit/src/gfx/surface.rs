//! A window's swap chain: two buffers in flip mode, so Windows composes the window without copying it. A window that
//! lets through what is behind it goes to the screen by DirectComposition, which reads how much of each pixel is there.

use windows::core::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDevice, IDCompositionTarget, IDCompositionVisual};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGISwapChain1, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

use super::Gpu;

pub struct Surface {
    swap_chain: IDXGISwapChain1,
    flags: DXGI_SWAP_CHAIN_FLAG,
    target: Option<Target>,
    width: u32,
    height: u32,
    tearing: bool,
    /// Holds the swap chain on a see-through window; it leaves the screen with these.
    composition: Option<(IDCompositionTarget, IDCompositionVisual)>,
}

/// The current back buffer and its view. With flip mode, buffer 0 is always the one to draw next.
pub struct Target {
    pub texture: ID3D11Texture2D,
    pub view: ID3D11RenderTargetView,
}

/// What every window's buffers have in common.
fn description(width: u32, height: u32) -> DXGI_SWAP_CHAIN_DESC1 {
    DXGI_SWAP_CHAIN_DESC1 {
        Width: width.max(1),
        Height: height.max(1),
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        ..Default::default()
    }
}

impl Surface {
    pub fn new(gpu: &Gpu, hwnd: HWND, width: u32, height: u32) -> Result<Surface> {
        let flags = if gpu.tearing { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING } else { DXGI_SWAP_CHAIN_FLAG(0) };
        let desc = DXGI_SWAP_CHAIN_DESC1 { AlphaMode: DXGI_ALPHA_MODE_IGNORE, Flags: flags.0 as u32, ..description(width, height) };
        let swap_chain = unsafe { gpu.factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)? };
        unsafe {
            let _ = gpu.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
        }
        Ok(Surface { swap_chain, flags, target: None, width: width.max(1), height: height.max(1), tearing: gpu.tearing, composition: None })
    }

    /// A surface whose empty parts show what is behind the window.
    pub fn see_through(gpu: &Gpu, compositor: &IDCompositionDevice, hwnd: HWND, width: u32, height: u32) -> Result<Surface> {
        let desc = DXGI_SWAP_CHAIN_DESC1 { AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED, ..description(width, height) };
        unsafe {
            let swap_chain = gpu.factory.CreateSwapChainForComposition(&gpu.device, &desc, None)?;
            let target = compositor.CreateTargetForHwnd(hwnd, true)?;
            let visual = compositor.CreateVisual()?;
            visual.SetContent(&swap_chain)?;
            target.SetRoot(&visual)?;
            compositor.Commit()?;
            let (width, height) = (width.max(1), height.max(1));
            Ok(Surface { swap_chain, flags: DXGI_SWAP_CHAIN_FLAG(0), target: None, width, height, tearing: false, composition: Some((target, visual)) })
        }
    }

    /// Whether what is behind the window shows where nothing is drawn.
    pub fn is_see_through(&self) -> bool {
        self.composition.is_some()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == (self.width, self.height) {
            return Ok(());
        }
        // Every reference to the old buffers must be gone first.
        self.target = None;
        unsafe { self.swap_chain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, self.flags)? };
        self.width = width;
        self.height = height;
        Ok(())
    }

    pub fn target(&mut self, gpu: &Gpu) -> Result<&Target> {
        if self.target.is_none() {
            let texture: ID3D11Texture2D = unsafe { self.swap_chain.GetBuffer(0)? };
            let mut view = None;
            unsafe { gpu.device.CreateRenderTargetView(&texture, None, Some(&mut view))? };
            self.target = Some(Target { texture, view: view.unwrap() });
        }
        Ok(self.target.as_ref().unwrap())
    }

    /// Shows the drawn frame at the display's next refresh. `immediate` skips that wait where the display
    /// allows it, for a window that has to catch up.
    pub fn present(&mut self, immediate: bool) -> Result<()> {
        let (interval, flags) =
            if immediate && self.tearing { (0, DXGI_PRESENT_ALLOW_TEARING) } else { (1, DXGI_PRESENT(0)) };
        unsafe { self.swap_chain.Present(interval, flags) }.ok()
    }
}
