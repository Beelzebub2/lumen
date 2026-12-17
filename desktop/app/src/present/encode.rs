//! Encodes this PC's screen to H.264 for the phone with Windows' own encoder (Media Foundation), on the
//! graphics card when it has one. Captured pictures are converted to NV12 by the card's video processor and
//! handed to the encoder as textures, so the picture never leaves the graphics card before it is encoded.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use windows::core::{Interface, Result, GUID};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, D3D11_TEX2D_VPIV,
    D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
    D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_FORMAT_NV12,
    DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Media::MediaFoundation::{
    eAVEncCommonRateControlMode_LowDelayVBR, eAVEncH264VProfile_ConstrainedBase, ICodecAPI, IMFActivate,
    IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFTransform, MFCreateDXGIDeviceManager,
    MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video,
    MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive, METransformHaveOutput,
    METransformNeedInput, CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode,
    MFSampleExtension_CleanPoint, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG_HARDWARE,
    MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER,
    MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MF_EVENT_FLAG_NO_WAIT,
    MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};

use crate::gfx::Gpu;

/// The phone gets at most this much: what the browser viewer asked of its own encoder.
pub const BITRATE: u32 = 12_000_000;
pub const FPS: u32 = 60;
/// The largest picture sent, as the browser viewer captured.
const MOST: (u32, u32) = (2560, 1440);
/// Converted pictures waiting for the encoder; the converter writes round this ring.
const RING: usize = 6;

/// The size pictures are encoded at: the captured size made to fit [`MOST`], with even sides.
pub fn encode_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (MOST.0 as f64 / width.max(1) as f64).min(MOST.1 as f64 / height.max(1) as f64).min(1.0);
    let even = |value: f64| ((value.round() as u32) & !1).max(2);
    (even(width as f64 * scale), even(height as f64 * scale))
}

/// Converts captured BGRA pictures into a ring of NV12 textures for the encoder, scaled to fit.
pub struct Converter {
    gpu: Arc<Gpu>,
    size: (u32, u32),
    textures: Vec<ID3D11Texture2D>,
    outputs: Vec<ID3D11VideoProcessorOutputView>,
    processor: Option<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, (u32, u32))>,
    next: usize,
}

impl Converter {
    pub fn new(gpu: Arc<Gpu>, size: (u32, u32)) -> Result<Converter> {
        let mut textures = Vec::new();
        for _ in 0..RING {
            textures.push(nv12_texture(&gpu, size)?);
        }
        Ok(Converter { gpu, size, textures, outputs: Vec::new(), processor: None, next: 0 })
    }

    /// Converts `input` (BGRA, `input_size`) into the next ring texture; returns its index.
    pub fn convert(&mut self, input: &ID3D11Texture2D, input_size: (u32, u32)) -> Result<usize> {
        if self.processor.as_ref().map(|(_, _, size)| *size) != Some(input_size) {
            self.processor = None;
            self.outputs.clear();
            let rate = DXGI_RATIONAL { Numerator: FPS, Denominator: 1 };
            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: input_size.0,
                InputHeight: input_size.1,
                OutputFrameRate: rate,
                OutputWidth: self.size.0,
                OutputHeight: self.size.1,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };
            unsafe {
                let enumerator = self.gpu.video_device.CreateVideoProcessorEnumerator(&desc)?;
                let processor = self.gpu.video_device.CreateVideoProcessor(&enumerator, 0)?;
                self.processor = Some((enumerator, processor, input_size));
            }
        }
        let (enumerator, processor, _) = self.processor.as_ref().unwrap();
        if self.outputs.is_empty() {
            for texture in &self.textures {
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
                };
                let mut view = None;
                unsafe { self.gpu.video_device.CreateVideoProcessorOutputView(texture, enumerator, &desc, Some(&mut view))? };
                self.outputs.push(view.unwrap());
            }
        }
        let index = self.next;
        self.next = (self.next + 1) % RING;

        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
        };
        let mut input_view = None;
        unsafe { self.gpu.video_device.CreateVideoProcessorInputView(input, enumerator, &desc, Some(&mut input_view))? };

        // The picture keeps its shape: a window that changes size is letterboxed in black.
        let (iw, ih) = (input_size.0 as f64, input_size.1 as f64);
        let (ow, oh) = (self.size.0 as f64, self.size.1 as f64);
        let scale = (ow / iw).min(oh / ih);
        let (w, h) = ((iw * scale).round() as i32 & !1, (ih * scale).round() as i32 & !1);
        let left = ((ow as i32 - w) / 2) & !1;
        let top = ((oh as i32 - h) / 2) & !1;
        let dest = RECT { left, top, right: left + w, bottom: top + h };
        let source = RECT { left: 0, top: 0, right: input_size.0 as i32, bottom: input_size.1 as i32 };
        let context = &self.gpu.video_context;
        unsafe {
            context.VideoProcessorSetStreamFrameFormat(processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            context.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
            context.VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&source));
            context.VideoProcessorSetStreamDestRect(processor, 0, true, Some(&dest));
            let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
            context.VideoProcessorSetOutputBackgroundColor(processor, false, &black);
            if let Ok(context) = context.cast::<ID3D11VideoContext1>() {
                context.VideoProcessorSetStreamColorSpace1(processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                context.VideoProcessorSetOutputColorSpace1(processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            }
            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: ManuallyDrop::new(input_view),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let mut streams = [stream];
            let result = context.VideoProcessorBlt(processor, &self.outputs[index], 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            result?;
            self.gpu.context.Flush();
        }
        Ok(index)
    }

    /// The ring of converted pictures, for the encoder.
    pub fn textures(&self) -> Vec<ID3D11Texture2D> {
        self.textures.clone()
    }
}

fn nv12_texture(gpu: &Gpu, size: (u32, u32)) -> Result<ID3D11Texture2D> {
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe {
        if gpu.device.CreateTexture2D(&desc, None, Some(&mut texture)).is_err() {
            // Some drivers do not take the encoder flag on a render target; encoders read it all the same.
            desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
            gpu.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        }
    }
    Ok(texture.unwrap())
}

/// A picture for the encoder: which ring texture, and when it was captured.
pub struct Input {
    pub index: usize,
    pub time: Duration,
}

/// One encoded picture, as Annex B (start codes before each NAL unit).
pub struct Output {
    pub data: Vec<u8>,
    pub time: Duration,
    pub keyframe: bool,
}

pub struct Encoder {
    transform: IMFTransform,
    codec: Option<ICodecAPI>,
    /// Set for the graphics card's encoders, which work by events.
    events: Option<IMFMediaEventGenerator>,
    _manager: IMFDXGIDeviceManager,
    provides_samples: bool,
    output_size: u32,
    /// SPS and PPS, put before key frames that come without them.
    header: Vec<u8>,
    pub hardware: bool,
    pub name: String,
}

// SAFETY: the encoder is made on one thread and used only on the encoding thread after that.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Encoder> {
        crate::media::h264::startup();
        let mut errors = Vec::new();
        for hardware in [true, false] {
            for (activate, name) in encoders(gpu, hardware)? {
                match unsafe { Encoder::open(gpu, &activate, size, hardware, &name) } {
                    Ok(encoder) => {
                        log::info!("Encoding this PC with {name}{}", if hardware { " (graphics card)" } else { "" });
                        return Ok(encoder);
                    }
                    Err(error) => {
                        log::warn!("{name} did not start: {error}");
                        errors.push(error);
                    }
                }
            }
        }
        Err(errors.pop().unwrap_or_else(|| E_FAIL.into()))
    }

    unsafe fn open(gpu: &Gpu, activate: &IMFActivate, size: (u32, u32), hardware: bool, name: &str) -> Result<Encoder> {
        let transform: IMFTransform = activate.ActivateObject()?;
        let attributes = transform.GetAttributes()?;
        let asynchronous = attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
        if asynchronous {
            attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        }
        let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);

        let mut token = 0u32;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&gpu.device, token)?;
        if hardware {
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
        }

        let codec = transform.cast::<ICodecAPI>().ok();
        if let Some(codec) = &codec {
            // Before the types: some encoders only take these while not yet streaming.
            let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &variant_u32_bool(true));
            let _ = codec.SetValue(&CODECAPI_AVEncCommonRateControlMode, &variant_u32(eAVEncCommonRateControlMode_LowDelayVBR.0 as u32));
            let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &variant_u32(BITRATE));
            // A key frame every five seconds heals a lost one even when no request gets through.
            let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &variant_u32(FPS * 5));
        }

        let output: IMFMediaType = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, BITRATE)?;
        output.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(size.0) << 32) | u64::from(size.1))?;
        output.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(FPS) << 32) | 1)?;
        output.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        // Constrained baseline: what every phone's decoder takes, and no reordered frames to wait for.
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_ConstrainedBase.0 as u32)?;
        transform.SetOutputType(0, &output, 0)?;

        let input: IMFMediaType = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(size.0) << 32) | u64::from(size.1))?;
        input.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(FPS) << 32) | 1)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        transform.SetInputType(0, &input, 0)?;

        let header = transform.GetOutputCurrentType(0).ok().and_then(|current| blob(&current, &MF_MT_MPEG_SEQUENCE_HEADER)).unwrap_or_default();
        let info = transform.GetOutputStreamInfo(0)?;
        let provides_samples = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let events = if asynchronous { Some(transform.cast::<IMFMediaEventGenerator>()?) } else { None };
        Ok(Encoder {
            transform,
            codec,
            events,
            _manager: manager,
            provides_samples,
            output_size: info.cbSize.max(1 << 20),
            header,
            hardware,
            name: name.to_string(),
        })
    }

    /// Makes the next picture a key frame, for a phone that lost one.
    pub fn force_keyframe(&self) {
        if let Some(codec) = &self.codec {
            unsafe {
                let _ = codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variant_u32(1));
            }
        }
    }

    /// Encodes pictures from `inputs` until it closes, passing each result to `output`. `keyframe` is asked
    /// before each picture whether the phone wants a key frame.
    pub fn run(
        mut self,
        textures: Vec<ID3D11Texture2D>,
        inputs: Receiver<Input>,
        stop: &AtomicBool,
        mut keyframe: impl FnMut() -> bool,
        mut output: impl FnMut(Output),
    ) {
        let mut wanted = 0usize;
        let mut last: Option<usize> = None;
        let start = std::time::Instant::now();
        while !stop.load(Ordering::Relaxed) {
            // The graphics card's encoders say when they want a picture and when one is ready.
            if let Some(events) = self.events.clone() {
                loop {
                    match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                        Ok(event) => match unsafe { event.GetType() } {
                            Ok(kind) if kind == METransformNeedInput.0 as u32 => wanted += 1,
                            Ok(kind) if kind == METransformHaveOutput.0 as u32 => {
                                if let Some(encoded) = self.take_output() {
                                    output(encoded);
                                }
                            }
                            _ => {}
                        },
                        Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                        Err(error) => {
                            log::warn!("The encoder stopped: {error}");
                            return;
                        }
                    }
                }
                if wanted == 0 {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
            }
            let input = match inputs.recv_timeout(Duration::from_millis(if self.events.is_some() { 2 } else { 50 })) {
                Ok(mut input) => {
                    // Only the newest picture matters.
                    while let Ok(newer) = inputs.try_recv() {
                        input = newer;
                    }
                    input
                }
                Err(RecvTimeoutError::Timeout) => {
                    // A still screen sends nothing, but a phone that lost the picture needs a key frame now.
                    match last {
                        Some(index) if keyframe() => {
                            self.force_keyframe();
                            Input { index, time: start.elapsed() }
                        }
                        _ => continue,
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if keyframe() {
                self.force_keyframe();
            }
            last = Some(input.index);
            let sample = match sample(&textures[input.index], input.time) {
                Ok(sample) => sample,
                Err(error) => {
                    log::warn!("Could not hand a picture to the encoder: {error}");
                    continue;
                }
            };
            if let Err(error) = unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                log::debug!("The encoder skipped a picture: {error}");
                continue;
            }
            if self.events.is_some() {
                wanted -= 1;
            } else {
                while let Some(encoded) = self.take_output() {
                    output(encoded);
                }
            }
        }
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        }
    }

    fn take_output(&mut self) -> Option<Output> {
        unsafe {
            let sample = if self.provides_samples {
                None
            } else {
                let sample = MFCreateSample().ok()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(self.output_size).ok()?).ok()?;
                Some(sample)
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = self.transform.ProcessOutput(0, &mut buffers, &mut status);
            let sample = ManuallyDrop::take(&mut buffers[0].pSample);
            ManuallyDrop::drop(&mut buffers[0].pEvents);
            match result {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return None,
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    if let Ok(kind) = self.transform.GetOutputAvailableType(0, 0) {
                        let _ = self.transform.SetOutputType(0, &kind, 0);
                    }
                    return None;
                }
                Err(error) => {
                    log::debug!("No encoded picture: {error}");
                    return None;
                }
            }
            let sample = sample?;
            let time = Duration::from_nanos(sample.GetSampleTime().unwrap_or(0).max(0) as u64 * 100);
            let buffer = sample.ConvertToContiguousBuffer().ok()?;
            let mut pointer = std::ptr::null_mut();
            let mut length = 0u32;
            buffer.Lock(&mut pointer, None, Some(&mut length)).ok()?;
            let mut data = std::slice::from_raw_parts(pointer, length as usize).to_vec();
            let _ = buffer.Unlock();
            let keyframe = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0 || has_nal(&data, 5);
            if keyframe && !has_nal(&data, 7) && !self.header.is_empty() {
                let mut whole = self.header.clone();
                whole.extend_from_slice(&data);
                data = whole;
            }
            Some(Output { data, time, keyframe })
        }
    }
}

/// The encoders Windows offers for NV12 to H.264: the graphics card's own (on this device's adapter), or
/// Windows' software one.
fn encoders(gpu: &Gpu, hardware: bool) -> Result<Vec<(IMFActivate, String)>> {
    let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
    let flags = if hardware { MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER } else { MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER };
    let luid = adapter_luid(gpu);
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    let mut found = Vec::new();
    unsafe {
        MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, Some(&input), Some(&output), &mut list, &mut count)?;
        if list.is_null() {
            return Ok(found);
        }
        for activate in std::slice::from_raw_parts_mut(list, count as usize) {
            let Some(activate) = activate.take() else { continue };
            if hardware {
                // A card's encoder only reads textures made on that card.
                if let (Some(want), Some(have)) = (luid, blob(&activate, &MFT_ENUM_ADAPTER_LUID)) {
                    if have.len() >= 8 && have[..8] != want {
                        continue;
                    }
                }
            }
            let name = friendly_name(&activate).unwrap_or_else(|| "the H.264 encoder".to_string());
            found.push((activate, name));
        }
        CoTaskMemFree(Some(list as *const _));
    }
    Ok(found)
}

fn adapter_luid(gpu: &Gpu) -> Option<[u8; 8]> {
    unsafe {
        let device: IDXGIDevice = gpu.device.cast().ok()?;
        let desc = device.GetAdapter().ok()?.GetDesc().ok()?;
        let mut luid = [0u8; 8];
        luid[..4].copy_from_slice(&desc.AdapterLuid.LowPart.to_le_bytes());
        luid[4..].copy_from_slice(&desc.AdapterLuid.HighPart.to_le_bytes());
        Some(luid)
    }
}

fn friendly_name(activate: &IMFActivate) -> Option<String> {
    use windows::Win32::Media::MediaFoundation::MFT_FRIENDLY_NAME_Attribute;
    unsafe {
        let length = activate.GetStringLength(&MFT_FRIENDLY_NAME_Attribute).ok()?;
        let mut text = vec![0u16; length as usize + 1];
        activate.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut text, None).ok()?;
        Some(String::from_utf16_lossy(&text[..length as usize]))
    }
}

/// A byte blob attribute.
fn blob<T: Interface>(attributes: &T, key: &GUID) -> Option<Vec<u8>> {
    use windows::Win32::Media::MediaFoundation::IMFAttributes;
    let attributes: IMFAttributes = attributes.cast().ok()?;
    unsafe {
        let size = attributes.GetBlobSize(key).ok()?;
        let mut data = vec![0u8; size as usize];
        attributes.GetBlob(key, &mut data, None).ok()?;
        Some(data)
    }
}

fn sample(texture: &ID3D11Texture2D, time: Duration) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
        // A texture buffer's length is unknown until set; encoders that read it as memory need it.
        if let Ok(buffer2d) = buffer.cast::<windows::Win32::Media::MediaFoundation::IMF2DBuffer>() {
            if let Ok(length) = buffer2d.GetContiguousLength() {
                let _ = buffer.SetCurrentLength(length);
            }
        }
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime((time.as_nanos() / 100) as i64)?;
        sample.SetSampleDuration(10_000_000 / i64::from(FPS))?;
        Ok(sample)
    }
}

/// Whether Annex B `data` holds a NAL unit of `kind` (5 = IDR slice, 7 = SPS).
pub fn has_nal(data: &[u8], kind: u8) -> bool {
    let mut index = 0;
    while index + 3 < data.len() {
        if data[index] == 0 && data[index + 1] == 0 && data[index + 2] == 1 {
            if data[index + 3] & 0x1f == kind {
                return true;
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    false
}

fn variant_u32(value: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { ulVal: value },
            }),
        },
    }
}

/// Codec settings that are on or off take a whole number, one or zero, on every encoder Lumen has met.
fn variant_u32_bool(on: bool) -> VARIANT {
    variant_u32(u32::from(on))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_screens_shrink_to_fit_with_even_sides() {
        assert_eq!(encode_size(1920, 1080), (1920, 1080));
        assert_eq!(encode_size(3840, 2160), (2560, 1440));
        assert_eq!(encode_size(3440, 1440), (2560, 1072));
        assert_eq!(encode_size(1001, 777), (1000, 776));
    }

    #[test]
    fn finds_nal_units_after_start_codes() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 4];
        assert!(has_nal(&data, 7) && has_nal(&data, 8) && has_nal(&data, 5));
        assert!(!has_nal(&data, 1));
    }
}
