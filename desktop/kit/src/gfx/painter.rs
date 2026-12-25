//! Draws egui's triangles with Direct3D 11. egui gives premultiplied colours in gamma space; drawing them into
//! a non-sRGB target with premultiplied blending reproduces them exactly.
//!
//! A [`egui::PaintCallback`] holding a [`VideoSlot`] marks where the phone's picture goes; the window draws it
//! there with the video processor, in order with the rest of the user interface.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use egui::epaint::{ImageDelta, Primitive, Vertex};
use egui::{ClippedPrimitive, TextureId, TexturesDelta};
use windows::core::{s, Result, PCSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R32G32_FLOAT, DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};

use super::Gpu;

/// Marks the rectangle of a window's user interface where its video goes.
#[derive(Clone, Copy, Debug)]
pub struct VideoSlot;

const SHADER: &str = r#"
cbuffer Screen : register(b0) { float2 size; float2 unused; };
struct In { float2 pos : POSITION; float2 uv : TEXCOORD; float4 color : COLOR; };
struct Out { float4 pos : SV_POSITION; float2 uv : TEXCOORD; float4 color : COLOR; };
Out vs(In i) {
    Out o;
    o.pos = float4(2.0 * i.pos.x / size.x - 1.0, 1.0 - 2.0 * i.pos.y / size.y, 0.0, 1.0);
    o.uv = i.uv;
    o.color = i.color;
    return o;
}
Texture2D image : register(t0);
SamplerState sampler0 : register(s0);
float4 ps(Out i) : SV_Target { return i.color * image.Sample(sampler0, i.uv); }
"#;

struct Texture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    sampler: ID3D11SamplerState,
    size: [usize; 2],
}

pub struct Painter {
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    constants: ID3D11Buffer,
    blend: ID3D11BlendState,
    rasterizer: ID3D11RasterizerState,
    vertices: Option<(ID3D11Buffer, usize)>,
    indices: Option<(ID3D11Buffer, usize)>,
    textures: HashMap<TextureId, Texture>,
    gpu: Arc<Gpu>,
}

impl Painter {
    pub fn new(gpu: Arc<Gpu>) -> Result<Painter> {
        let device = &gpu.device;
        let (vs, ps) = shaders()?;
        unsafe {
            let mut vertex_shader = None;
            device.CreateVertexShader(vs, None, Some(&mut vertex_shader))?;
            let mut pixel_shader = None;
            device.CreatePixelShader(ps, None, Some(&mut pixel_shader))?;

            let elements = [
                element(s!("POSITION"), DXGI_FORMAT_R32G32_FLOAT, 0),
                element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 8),
                element(s!("COLOR"), DXGI_FORMAT_R8G8B8A8_UNORM, 16),
            ];
            let mut layout = None;
            device.CreateInputLayout(&elements, vs, Some(&mut layout))?;

            let constants_desc = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut constants = None;
            device.CreateBuffer(&constants_desc, None, Some(&mut constants))?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_INV_DEST_ALPHA,
                DestBlendAlpha: D3D11_BLEND_ONE,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            device.CreateBlendState(&blend_desc, Some(&mut blend))?;

            let rasterizer_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                ScissorEnable: true.into(),
                DepthClipEnable: false.into(),
                ..Default::default()
            };
            let mut rasterizer = None;
            device.CreateRasterizerState(&rasterizer_desc, Some(&mut rasterizer))?;

            Ok(Painter {
                vertex_shader: vertex_shader.unwrap(),
                pixel_shader: pixel_shader.unwrap(),
                layout: layout.unwrap(),
                constants: constants.unwrap(),
                blend: blend.unwrap(),
                rasterizer: rasterizer.unwrap(),
                vertices: None,
                indices: None,
                textures: HashMap::new(),
                gpu,
            })
        }
    }

    /// Uploads the new and changed textures, emptying `delta.set`. Every one is tried even when one fails.
    pub fn update_textures(&mut self, delta: &mut TexturesDelta) -> Result<()> {
        let mut result = Ok(());
        for (id, images) in delta.set.drain() {
            for image in &images {
                if let Err(error) = self.set_texture(id, image) {
                    result = Err(error);
                }
            }
        }
        result
    }

    /// Frees the textures egui no longer uses, emptying `delta.free`.
    pub fn free_textures(&mut self, delta: &mut TexturesDelta) {
        for id in delta.free.drain() {
            self.textures.remove(&id);
        }
    }

    fn set_texture(&mut self, id: TextureId, delta: &ImageDelta) -> Result<()> {
        let egui::ImageData::Color(image) = &delta.image;
        let size = image.size();
        let pixels: &[u8] = bytemuck_pixels(image.pixels());
        let device = &self.gpu.device;
        match delta.pos {
            Some([x, y]) => {
                let Some(texture) = self.textures.get(&id) else { return Ok(()) };
                let region = D3D11_BOX {
                    left: x as u32,
                    top: y as u32,
                    front: 0,
                    right: (x + size[0]) as u32,
                    bottom: (y + size[1]) as u32,
                    back: 1,
                };
                unsafe {
                    self.gpu.context.UpdateSubresource(
                        &texture.texture,
                        0,
                        Some(&region),
                        pixels.as_ptr() as *const _,
                        (size[0] * 4) as u32,
                        0,
                    );
                }
            }
            None => {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: size[0] as u32,
                    Height: size[1] as u32,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let data = D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.as_ptr() as *const _,
                    SysMemPitch: (size[0] * 4) as u32,
                    SysMemSlicePitch: 0,
                };
                unsafe {
                    let mut texture = None;
                    device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
                    let texture = texture.unwrap();
                    let mut view = None;
                    device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
                    let sampler = self.sampler(delta.options)?;
                    self.textures.insert(id, Texture { texture, view: view.unwrap(), sampler, size });
                }
            }
        }
        Ok(())
    }

    fn sampler(&self, options: egui::TextureOptions) -> Result<ID3D11SamplerState> {
        let linear = options.magnification == egui::TextureFilter::Linear;
        let address = match options.wrap_mode {
            egui::TextureWrapMode::Repeat => D3D11_TEXTURE_ADDRESS_WRAP,
            egui::TextureWrapMode::MirroredRepeat => D3D11_TEXTURE_ADDRESS_MIRROR,
            egui::TextureWrapMode::ClampToEdge => D3D11_TEXTURE_ADDRESS_CLAMP,
        };
        let desc = D3D11_SAMPLER_DESC {
            Filter: if linear { D3D11_FILTER_MIN_MAG_MIP_LINEAR } else { D3D11_FILTER_MIN_MAG_MIP_POINT },
            AddressU: address,
            AddressV: address,
            AddressW: address,
            ComparisonFunc: D3D11_COMPARISON_ALWAYS,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let mut sampler = None;
        unsafe { self.gpu.device.CreateSamplerState(&desc, Some(&mut sampler))? };
        Ok(sampler.unwrap())
    }

    /// Draws the frame's shapes over what the target already holds. `video` draws the picture into a rectangle
    /// of the target, in pixels, when the user interface reaches a [`VideoSlot`].
    pub fn paint(
        &mut self,
        target: &ID3D11RenderTargetView,
        size: (u32, u32),
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
        mut video: impl FnMut(RECT),
    ) -> Result<()> {
        let (vertex_count, index_count) = primitives.iter().fold((0, 0), |(v, i), primitive| match &primitive.primitive {
            Primitive::Mesh(mesh) => (v + mesh.vertices.len(), i + mesh.indices.len()),
            Primitive::Callback(_) | Primitive::Clear(_) => (v, i),
        });
        if vertex_count > 0 {
            self.fill_buffers(primitives, vertex_count, index_count)?;
        }
        let context = &self.gpu.context;
        self.bind(target, size)?;

        let mut vertex_base = 0u32;
        let mut index_base = 0u32;
        for primitive in primitives {
            let clip = scissor(primitive.clip_rect, pixels_per_point, size);
            match &primitive.primitive {
                Primitive::Mesh(mesh) => {
                    let count = mesh.indices.len() as u32;
                    if let (Some(clip), Some(texture)) = (clip, self.textures.get(&mesh.texture_id)) {
                        unsafe {
                            context.RSSetScissorRects(Some(&[clip]));
                            context.PSSetShaderResources(0, Some(&[Some(texture.view.clone())]));
                            context.PSSetSamplers(0, Some(&[Some(texture.sampler.clone())]));
                            context.DrawIndexed(count, index_base, vertex_base as i32);
                        }
                    }
                    vertex_base += mesh.vertices.len() as u32;
                    index_base += count;
                }
                // Nothing in Lumen's interface asks to clear part of a frame.
                Primitive::Clear(_) => {}
                Primitive::Callback(callback) => {
                    if callback.callback.downcast_ref::<VideoSlot>().is_some() {
                        if let Some(clip) = clip {
                            let rect = scissor(callback.rect, pixels_per_point, size).unwrap_or(clip);
                            video(rect);
                            // The video processor may change the pipeline's state.
                            self.bind(target, size)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn bind(&self, target: &ID3D11RenderTargetView, size: (u32, u32)) -> Result<()> {
        let context = &self.gpu.context;
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&self.constants, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            let values = [size.0 as f32, size.1 as f32, 0.0, 0.0];
            std::ptr::copy_nonoverlapping(values.as_ptr(), mapped.pData as *mut f32, 4);
            context.Unmap(&self.constants, 0);

            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: size.0 as f32,
                Height: size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            context.RSSetState(&self.rasterizer);
            context.OMSetBlendState(&self.blend, Some(&[0.0; 4]), 0xffff_ffff);
            context.OMSetDepthStencilState(None, 0);
            context.IASetInputLayout(&self.layout);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            if let (Some((vertices, _)), Some((indices, _))) = (&self.vertices, &self.indices) {
                let stride = std::mem::size_of::<Vertex>() as u32;
                let offset = 0u32;
                context.IASetVertexBuffers(0, 1, Some(&Some(vertices.clone())), Some(&stride), Some(&offset));
                context.IASetIndexBuffer(indices, DXGI_FORMAT_R32_UINT, 0);
            }
            context.VSSetShader(&self.vertex_shader, None);
            context.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetShader(&self.pixel_shader, None);
        }
        Ok(())
    }

    fn fill_buffers(&mut self, primitives: &[ClippedPrimitive], vertex_count: usize, index_count: usize) -> Result<()> {
        let device = &self.gpu.device;
        let context = &self.gpu.context;
        if self.vertices.as_ref().is_none_or(|(_, capacity)| *capacity < vertex_count) {
            let capacity = vertex_count.next_power_of_two().max(4096);
            self.vertices = Some((dynamic_buffer(device, capacity * std::mem::size_of::<Vertex>(), D3D11_BIND_VERTEX_BUFFER)?, capacity));
        }
        if self.indices.as_ref().is_none_or(|(_, capacity)| *capacity < index_count) {
            let capacity = index_count.next_power_of_two().max(8192);
            self.indices = Some((dynamic_buffer(device, capacity * 4, D3D11_BIND_INDEX_BUFFER)?, capacity));
        }
        let (vertices, _) = self.vertices.as_ref().unwrap();
        let (indices, _) = self.indices.as_ref().unwrap();
        unsafe {
            let mut vertex_map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(vertices, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut vertex_map))?;
            let mut index_map = D3D11_MAPPED_SUBRESOURCE::default();
            if let Err(error) = context.Map(indices, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut index_map)) {
                context.Unmap(vertices, 0);
                return Err(error);
            }
            let mut vertex_out = vertex_map.pData as *mut Vertex;
            let mut index_out = index_map.pData as *mut u32;
            for primitive in primitives {
                if let Primitive::Mesh(mesh) = &primitive.primitive {
                    std::ptr::copy_nonoverlapping(mesh.vertices.as_ptr(), vertex_out, mesh.vertices.len());
                    std::ptr::copy_nonoverlapping(mesh.indices.as_ptr(), index_out, mesh.indices.len());
                    vertex_out = vertex_out.add(mesh.vertices.len());
                    index_out = index_out.add(mesh.indices.len());
                }
            }
            context.Unmap(vertices, 0);
            context.Unmap(indices, 0);
        }
        Ok(())
    }

    /// The size of an egui texture, for images drawn from it.
    #[allow(dead_code)]
    pub fn texture_size(&self, id: TextureId) -> Option<[usize; 2]> {
        self.textures.get(&id).map(|texture| texture.size)
    }
}

fn scissor(rect: egui::Rect, pixels_per_point: f32, size: (u32, u32)) -> Option<RECT> {
    let left = (rect.min.x * pixels_per_point).round().clamp(0.0, size.0 as f32) as i32;
    let top = (rect.min.y * pixels_per_point).round().clamp(0.0, size.1 as f32) as i32;
    let right = (rect.max.x * pixels_per_point).round().clamp(0.0, size.0 as f32) as i32;
    let bottom = (rect.max.y * pixels_per_point).round().clamp(0.0, size.1 as f32) as i32;
    (right > left && bottom > top).then_some(RECT { left, top, right, bottom })
}

fn dynamic_buffer(device: &ID3D11Device, bytes: usize, bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: bytes as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut buffer = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer))? };
    Ok(buffer.unwrap())
}

fn element(name: PCSTR, format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, offset: u32) -> D3D11_INPUT_ELEMENT_DESC {
    D3D11_INPUT_ELEMENT_DESC {
        SemanticName: name,
        SemanticIndex: 0,
        Format: format,
        InputSlot: 0,
        AlignedByteOffset: offset,
        InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
        InstanceDataStepRate: 0,
    }
}

/// The shaders, compiled for the first window and kept for the next: a notification should not wait for them.
fn shaders() -> Result<(&'static [u8], &'static [u8])> {
    static COMPILED: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    if COMPILED.get().is_none() {
        let vs = compile(SHADER, s!("vs"), s!("vs_4_0"))?;
        let ps = compile(SHADER, s!("ps"), s!("ps_4_0"))?;
        let _ = COMPILED.set((blob(&vs).to_vec(), blob(&ps).to_vec()));
    }
    let (vs, ps) = COMPILED.get().unwrap();
    Ok((vs, ps))
}

fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    let mut errors = None;
    let result = unsafe {
        D3DCompile(
            source.as_ptr() as *const _,
            source.len(),
            None,
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = result {
        if let Some(errors) = errors {
            log::error!("Shader: {}", String::from_utf8_lossy(blob(&errors)));
        }
        return Err(error);
    }
    Ok(code.unwrap())
}

fn blob(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()) }
}

fn bytemuck_pixels(pixels: &[egui::Color32]) -> &[u8] {
    // SAFETY: Color32 is four u8 in a row (repr(C)).
    unsafe { std::slice::from_raw_parts(pixels.as_ptr() as *const u8, std::mem::size_of_val(pixels)) }
}
