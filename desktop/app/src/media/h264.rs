//! H.264 decoding with Windows' own decoder (Media Foundation), on the graphics card where it can. Low-latency
//! mode makes it hand out each picture as soon as it is decoded instead of holding a few back.

use std::mem::ManuallyDrop;
use std::sync::{Arc, Once};

use windows::core::{Interface, Result, GUID};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_WRITE, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, IMF2DBuffer, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType,
    IMFSample, IMFTransform, MFCreateDXGIDeviceManager, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFMediaType_Video, MFNominalRange_0_255, MFStartup, MFVideoArea, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoTransferMatrix_BT601, MFVideoTransferMatrix_BT709, MFSTARTUP_NOSOCKET, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER,
    MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY, MF_MT_FRAME_SIZE, MF_MT_GEOMETRIC_APERTURE, MF_MT_MAJOR_TYPE,
    MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_YUV_MATRIX, MF_SA_D3D11_AWARE,
    MF_VERSION,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use crate::gfx::video::{Color, Frame};
use crate::gfx::Gpu;

/// What does the decoding, for the statistics.
pub const NAME: &str = "Media Foundation";

/// Starts Media Foundation once for the whole process.
pub fn startup() {
    static START: Once = Once::new();
    START.call_once(|| unsafe {
        if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
            log::error!("Media Foundation did not start: {error}");
        }
    });
}

pub struct Decoder {
    transform: IMFTransform,
    _manager: IMFDXGIDeviceManager,
    /// The decoder hands out its own texture-backed samples; otherwise pictures come in memory and are copied up.
    provides_samples: bool,
    output_size: u32,
    format: Option<Format>,
    upload: Option<Upload>,
    gpu: Arc<Gpu>,
}

#[derive(Clone, Copy, Debug)]
struct Format {
    coded_width: u32,
    coded_height: u32,
    visible: RECT,
    color: Color,
}

/// For pictures decoded into memory: a staging texture to write them into, and copies on the graphics card.
struct Upload {
    staging: ID3D11Texture2D,
    textures: Vec<ID3D11Texture2D>,
    next: usize,
    size: (u32, u32),
}

impl Decoder {
    pub fn new(gpu: Arc<Gpu>) -> Result<Decoder> {
        startup();
        unsafe {
            let mut token = 0u32;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&gpu.device, token)?;

            let transform: IMFTransform = CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            let attributes = transform.GetAttributes()?;
            attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let aware = attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) != 0;
            if aware {
                if let Err(error) = transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) {
                    log::warn!("The decoder refused the graphics card ({error}); decoding in software");
                }
            }

            let input: IMFMediaType = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            transform.SetInputType(0, &input, 0)?;

            let mut decoder = Decoder {
                transform,
                _manager: manager,
                provides_samples: false,
                output_size: 0,
                format: None,
                upload: None,
                gpu,
            };
            decoder.choose_output()?;
            decoder.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            decoder.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(decoder)
        }
    }

    /// Drops everything queued in the decoder, for a jump to a new key frame.
    /// Whether pictures are decoded by the graphics card, straight into textures.
    pub fn on_gpu(&self) -> bool {
        self.provides_samples && self.gpu.hardware
    }

    pub fn flush(&mut self) {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        }
    }

    /// Decodes one access unit (Annex B) and returns the pictures it completed, usually one.
    pub fn decode(&mut self, data: &[u8], time_100ns: i64) -> Result<Vec<Frame>> {
        let sample = unsafe { memory_sample(data, time_100ns)? };
        let mut frames = Vec::with_capacity(1);
        loop {
            match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                Ok(()) => break,
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    // Full: take out what is ready, then try again.
                    let before = frames.len();
                    self.drain(&mut frames)?;
                    if frames.len() == before {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
        }
        self.drain(&mut frames)?;
        Ok(frames)
    }

    fn drain(&mut self, frames: &mut Vec<Frame>) -> Result<()> {
        loop {
            let given = if self.provides_samples { None } else { Some(unsafe { blank_sample(self.output_size)? }) };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(given),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
            let sample = unsafe { ManuallyDrop::take(&mut buffers[0].pSample) };
            drop(unsafe { ManuallyDrop::take(&mut buffers[0].pEvents) });
            match result {
                Ok(()) => {
                    if let Some(sample) = sample {
                        if let Some(frame) = self.frame(sample)? {
                            frames.push(frame);
                        }
                    }
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => self.choose_output()?,
                Err(error) => return Err(error),
            }
        }
    }

    fn choose_output(&mut self) -> Result<()> {
        unsafe {
            let mut index = 0;
            let output = loop {
                let candidate = self.transform.GetOutputAvailableType(0, index)?;
                if candidate.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12 {
                    break candidate;
                }
                index += 1;
            };
            self.transform.SetOutputType(0, &output, 0)?;
            let info = self.transform.GetOutputStreamInfo(0)?;
            self.provides_samples = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            self.output_size = info.cbSize;

            let packed = output.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let (width, height) = ((packed >> 32) as u32, packed as u32);
            if width == 0 || height == 0 {
                // Not known before the first key frame.
                self.format = None;
                return Ok(());
            }
            let visible = aperture(&output, &MF_MT_MINIMUM_DISPLAY_APERTURE)
                .or_else(|| aperture(&output, &MF_MT_GEOMETRIC_APERTURE))
                .unwrap_or(RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 });
            let matrix = output.GetUINT32(&MF_MT_YUV_MATRIX).unwrap_or(0);
            let bt709 = if matrix == MFVideoTransferMatrix_BT709.0 as u32 {
                true
            } else if matrix == MFVideoTransferMatrix_BT601.0 as u32 {
                false
            } else {
                // Unspecified: HD pictures are BT.709.
                (visible.bottom - visible.top).min(visible.right - visible.left) >= 720
            };
            let full_range =
                output.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).unwrap_or(0) == MFNominalRange_0_255.0 as u32;
            let format = Format { coded_width: width, coded_height: height, visible, color: Color { bt709, full_range } };
            log::info!("Decoding {width}x{height} (picture {visible:?}), {:?}", format.color);
            self.format = Some(format);
            Ok(())
        }
    }

    fn frame(&mut self, sample: IMFSample) -> Result<Option<Frame>> {
        let Some(format) = self.format else { return Ok(None) };
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            if let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() {
                let mut texture: *mut std::ffi::c_void = std::ptr::null_mut();
                dxgi.GetResource(&ID3D11Texture2D::IID, &mut texture)?;
                let texture = ID3D11Texture2D::from_raw(texture);
                let slice = dxgi.GetSubresourceIndex()?;
                return Ok(Some(Frame {
                    sample: Some(sample),
                    texture,
                    slice,
                    coded_width: format.coded_width,
                    coded_height: format.coded_height,
                    visible: format.visible,
                    color: format.color,
                }));
            }
            // Decoded in memory: copy it to a texture of our own.
            let texture = self.upload(&buffer, format)?;
            Ok(Some(Frame {
                sample: None,
                texture,
                slice: 0,
                coded_width: format.coded_width,
                coded_height: format.coded_height,
                visible: format.visible,
                color: format.color,
            }))
        }
    }

    unsafe fn upload(&mut self, buffer: &IMFMediaBuffer, format: Format) -> Result<ID3D11Texture2D> {
        let size = (format.coded_width, format.coded_height);
        if self.upload.as_ref().map(|upload| upload.size) != Some(size) {
            self.upload = Some(Upload::new(&self.gpu, size)?);
        }
        let upload = self.upload.as_mut().unwrap();
        let context = &self.gpu.context;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&upload.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))?;
        let (width, height) = (size.0 as usize, size.1 as usize);
        let destination = mapped.pData as *mut u8;
        let row_pitch = mapped.RowPitch as usize;
        // Luma rows, then the interleaved chroma rows (half as many).
        let copy = |source: *const u8, pitch: usize| {
            for row in 0..height + height / 2 {
                std::ptr::copy_nonoverlapping(source.add(row * pitch), destination.add(row * row_pitch), width);
            }
        };
        if let Ok(two_d) = buffer.cast::<IMF2DBuffer>() {
            let mut scanline = std::ptr::null_mut();
            let mut pitch = 0i32;
            two_d.Lock2D(&mut scanline, &mut pitch)?;
            copy(scanline, pitch as usize);
            let _ = two_d.Unlock2D();
        } else {
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            copy(data, width);
            let _ = buffer.Unlock();
        }
        context.Unmap(&upload.staging, 0);
        let texture = upload.textures[upload.next].clone();
        upload.next = (upload.next + 1) % upload.textures.len();
        context.CopyResource(&texture, &upload.staging);
        Ok(texture)
    }
}

impl Upload {
    fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Upload> {
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut staging))? };
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE.0 as u32;
        desc.CPUAccessFlags = 0;
        let mut textures = Vec::new();
        for _ in 0..3 {
            let mut texture = None;
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
            textures.push(texture.unwrap());
        }
        Ok(Upload { staging: staging.unwrap(), textures, next: 0, size })
    }
}

unsafe fn aperture(media_type: &IMFMediaType, key: &GUID) -> Option<RECT> {
    let mut area = MFVideoArea::default();
    let mut size = 0u32;
    let bytes = std::slice::from_raw_parts_mut(
        &mut area as *mut MFVideoArea as *mut u8,
        std::mem::size_of::<MFVideoArea>(),
    );
    media_type.GetBlob(key, bytes, Some(&mut size)).ok()?;
    if size as usize != std::mem::size_of::<MFVideoArea>() || area.Area.cx <= 0 || area.Area.cy <= 0 {
        return None;
    }
    let left = area.OffsetX.value as i32;
    let top = area.OffsetY.value as i32;
    Some(RECT { left, top, right: left + area.Area.cx, bottom: top + area.Area.cy })
}

unsafe fn memory_sample(data: &[u8], time_100ns: i64) -> Result<IMFSample> {
    let buffer = MFCreateMemoryBuffer(data.len() as u32)?;
    let mut pointer = std::ptr::null_mut();
    buffer.Lock(&mut pointer, None, None)?;
    std::ptr::copy_nonoverlapping(data.as_ptr(), pointer, data.len());
    buffer.Unlock()?;
    buffer.SetCurrentLength(data.len() as u32)?;
    let sample = MFCreateSample()?;
    sample.AddBuffer(&buffer)?;
    sample.SetSampleTime(time_100ns)?;
    Ok(sample)
}

unsafe fn blank_sample(size: u32) -> Result<IMFSample> {
    let buffer = MFCreateMemoryBuffer(size.max(1))?;
    let sample = MFCreateSample()?;
    sample.AddBuffer(&buffer)?;
    Ok(sample)
}
