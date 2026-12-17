//! Screenshots: the decoded picture converted to RGB by the video processor, read back and saved as PNG.

use windows::core::Result;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

use super::surface::Target;
use super::video::{Frame, VideoBlit};
use super::Gpu;

/// The picture's visible part as RGBA pixels, `width` × `height`.
pub fn read(gpu: &Gpu, frame: &Frame) -> Result<(u32, u32, Vec<u8>)> {
    let (width, height) = (frame.width(), frame.height());
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    unsafe {
        let mut texture = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        let texture = texture.unwrap();
        let mut view = None;
        gpu.device.CreateRenderTargetView(&texture, None, Some(&mut view))?;
        let target = Target { texture: texture.clone(), view: view.unwrap() };
        let mut blit = VideoBlit::default();
        blit.draw(gpu, &target, (width, height), frame, RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 })?;

        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut staging = None;
        gpu.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let staging = staging.unwrap();
        gpu.context.CopyResource(&staging, &texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let line = std::slice::from_raw_parts((mapped.pData as *const u8).add((row * mapped.RowPitch) as usize), (width * 4) as usize);
            for pixel in line.chunks_exact(4) {
                pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
            }
        }
        gpu.context.Unmap(&staging, 0);
        Ok((width, height, pixels))
    }
}

/// Writes RGBA pixels as a PNG file.
pub fn save_png(path: &std::path::Path, width: u32, height: u32, pixels: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer.write_image_data(pixels).map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}
