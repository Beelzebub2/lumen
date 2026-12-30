//! Encodes this PC's screen to H.264 for the phone with Windows' own encoder (Media Foundation), on the
//! graphics card when it has one. Captured pictures are converted to NV12 by the card's video processor and
//! handed to the encoder as textures, so the picture never leaves the graphics card before it is encoded.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::core::{implement, Interface, Ref, Result, GUID};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, RECT};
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
    eAVEncCommonRateControlMode_LowDelayVBR, eAVEncH264VProfile_ConstrainedBase, eAVEncH264VProfile_High,
    eAVEncH264VProfile_Main, ICodecAPI, IMFActivate, IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult,
    IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFShutdown,
    IMFTransform, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Video, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, METransformHaveOutput, METransformNeedInput, CODECAPI_AVEncCommonMaxBitRate,
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncH264CABACEnable,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame,
    CODECAPI_AVLowLatencyMode, MFSampleExtension_CleanPoint, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_ADAPTER_LUID,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER,
    MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MF_EVENT_FLAG_NO_WAIT,
    MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};

use super::limits::Quality;
use crate::gfx::Gpu;

/// Converted pictures waiting for the encoder; keep the original qualified ring capacity.
pub const RING: usize = 6;
const MAX_MFT_EVENTS: usize = 64;

/// Single-slot latest-frame mailbox sharing the converter's ring textures safely between capture and encoder.
#[derive(Clone)]
pub struct Mailbox(Arc<(Mutex<Slot>, Condvar)>);

struct Slot {
    free: VecDeque<usize>,
    latest: Option<Input>,
    keyframe: bool,
    stop: bool,
    mft_events: VecDeque<u32>,
    mft_error: bool,
}

impl Mailbox {
    pub fn new(count: usize) -> Mailbox {
        Mailbox(Arc::new((
            Mutex::new(Slot {
                free: (0..count).collect(),
                latest: None,
                keyframe: true,
                stop: false,
                mft_events: VecDeque::new(),
                mft_error: false,
            }),
            Condvar::new(),
        )))
    }

    /// Takes a free ring texture index (or steals the unencoded `latest` frame if all others are in flight).
    pub fn take_free(&self) -> Option<usize> {
        let mut slot = self.0 .0.lock().unwrap();
        if slot.stop || slot.mft_error {
            return None;
        }
        slot.free.pop_front().or_else(|| slot.latest.take().map(|input| input.index))
    }

    /// Publishes a newly converted frame, recycling any superseded unencoded frame and waking the encoder.
    pub fn publish(&self, input: Input) {
        let mut slot = self.0 .0.lock().unwrap();
        if slot.stop || slot.mft_error {
            slot.free.push_back(input.index);
            return;
        }
        if let Some(old) = slot.latest.replace(input) {
            slot.free.push_back(old.index);
        }
        self.0 .1.notify_one();
    }

    /// Returns a texture index once the encoder (or a failed convert) no longer needs it.
    pub fn recycle(&self, index: usize) {
        let mut slot = self.0 .0.lock().unwrap();
        slot.free.push_back(index);
    }

    pub fn request_keyframe(&self) {
        let mut slot = self.0 .0.lock().unwrap();
        slot.keyframe = true;
        self.0 .1.notify_one();
    }

    pub fn push_mft_event(&self, kind: u32) {
        let mut slot = self.0 .0.lock().unwrap();
        if slot.stop || slot.mft_error {
            return;
        }
        if slot.mft_events.len() >= MAX_MFT_EVENTS {
            // Losing an input/output event would corrupt the transform credits.
            // Stop the stream instead of dropping a notification or growing unboundedly.
            slot.mft_error = true;
        } else {
            slot.mft_events.push_back(kind);
        }
        self.0 .1.notify_one();
    }

    pub fn mark_mft_error(&self) {
        let mut slot = self.0 .0.lock().unwrap();
        if !slot.stop {
            slot.mft_error = true;
            self.0 .1.notify_one();
        }
    }

    pub fn is_stopped(&self) -> bool {
        let slot = self.0 .0.lock().unwrap();
        slot.stop || slot.mft_error
    }

    pub fn stop(&self) {
        let mut slot = self.0 .0.lock().unwrap();
        slot.stop = true;
        self.0 .1.notify_all();
    }

    fn take_work(&self, wait: Option<Duration>, allow_input: bool) -> (Option<Input>, bool, bool, Vec<u32>, bool) {
        let mut slot = self.0 .0.lock().unwrap();
        let ready = |slot: &Slot| {
            slot.stop || slot.mft_error || !slot.mft_events.is_empty() || slot.keyframe || (allow_input && slot.latest.is_some())
        };
        if !ready(&slot) {
            match wait {
                None => slot = self.0 .1.wait(slot).unwrap(),
                Some(duration) if !duration.is_zero() => slot = self.0 .1.wait_timeout(slot, duration).unwrap().0,
                Some(_) => {}
            }
        }
        let input = if allow_input { slot.latest.take() } else { None };
        let keyframe = std::mem::take(&mut slot.keyframe);
        let events: Vec<u32> = slot.mft_events.drain(..).collect();
        (input, keyframe, slot.stop, events, slot.mft_error)
    }

}

/// Even an empty mailbox must wake at the pacing deadline: a capture may publish
/// after this decision but before the mailbox lock is acquired.
fn async_pacing_wait(can_feed: bool, pacing_wait: Duration) -> Option<Duration> {
    (can_feed && !pacing_wait.is_zero()).then_some(pacing_wait)
}

/// Bridges async Media Foundation `BeginGetEvent` callbacks onto the encoder's `Mailbox` with zero polling.
#[implement(IMFAsyncCallback)]
struct EventWake {
    events: IMFMediaEventGenerator,
    mailbox: Mailbox,
    self_weak: Mutex<windows::core::Weak<IMFAsyncCallback>>,
}

unsafe impl Send for EventWake {}
unsafe impl Sync for EventWake {}

impl IMFAsyncCallback_Impl for EventWake_Impl {
    fn GetParameters(&self, _pdwflags: *mut u32, _pdwqueue: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, pasyncresult: Ref<IMFAsyncResult>) -> Result<()> {
        let Ok(result) = pasyncresult.ok() else {
            self.mailbox.mark_mft_error();
            return Ok(());
        };
        let event = match unsafe { self.events.EndGetEvent(result) } {
            Ok(event) => event,
            Err(error) => {
                if !self.mailbox.is_stopped() {
                    log::warn!("Encoder EndGetEvent stopped: {error}");
                    self.mailbox.mark_mft_error();
                }
                return Ok(());
            }
        };
        if self.mailbox.is_stopped() {
            return Ok(());
        }
        if !matches!(unsafe { event.GetStatus() }, Ok(status) if status.is_ok()) {
            self.mailbox.mark_mft_error();
            return Ok(());
        }
        let Ok(kind) = (unsafe { event.GetType() }) else {
            self.mailbox.mark_mft_error();
            return Ok(());
        };
        self.mailbox.push_mft_event(kind);
        if self.mailbox.is_stopped() {
            return Ok(());
        }

        // Do not hold the weak-reference mutex across the COM call.
        let callback = self.self_weak.lock().unwrap().upgrade();
        let Some(callback) = callback else {
            self.mailbox.mark_mft_error();
            return Ok(());
        };
        if let Err(error) = unsafe { self.events.BeginGetEvent(&callback, None) } {
            if !self.mailbox.is_stopped() {
                log::warn!("Encoder BeginGetEvent stopped: {error}");
                self.mailbox.mark_mft_error();
            }
        }
        Ok(())
    }
}

fn arm_async_events(events: &IMFMediaEventGenerator, mailbox: &Mailbox) -> Result<()> {
    let cb: IMFAsyncCallback = EventWake {
        events: events.clone(),
        mailbox: mailbox.clone(),
        self_weak: Mutex::new(windows::core::Weak::new()),
    }
    .into();
    // If the implementation cannot rearm itself, do not start an async request.
    let weak = cb.downgrade()?;
    let impl_ref = unsafe { windows::core::AsImpl::as_impl(&cb) };
    *impl_ref.self_weak.lock().unwrap() = weak;
    unsafe { events.BeginGetEvent(&cb, None) }
}

/// Converts captured BGRA pictures into a ring of NV12 textures for the encoder, scaled to fit.
pub struct Converter {
    gpu: Arc<Gpu>,
    size: (u32, u32),
    textures: Vec<ID3D11Texture2D>,
    outputs: Vec<ID3D11VideoProcessorOutputView>,
    processor: Option<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, (u32, u32))>,
}

impl Converter {
    pub fn new(gpu: Arc<Gpu>, size: (u32, u32)) -> Result<Converter> {
        let mut textures = Vec::new();
        for _ in 0..RING {
            textures.push(nv12_texture(&gpu, size)?);
        }
        Ok(Converter { gpu, size, textures, outputs: Vec::new(), processor: None })
    }

    /// Converts `input` (BGRA, `input_size`) into ring texture `index`.
    pub fn convert(&mut self, input: &ID3D11Texture2D, input_size: (u32, u32), index: usize) -> Result<()> {
        if self.processor.as_ref().map(|(_, _, size)| *size) != Some(input_size) {
            self.processor = None;
            self.outputs.clear();
            let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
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
                // Configure static rects, background, and colour spaces once per input size change.
                let (iw, ih) = (input_size.0 as f64, input_size.1 as f64);
                let (ow, oh) = (self.size.0 as f64, self.size.1 as f64);
                let scale = (ow / iw).min(oh / ih);
                let (w, h) = ((iw * scale).round() as i32 & !1, (ih * scale).round() as i32 & !1);
                let left = ((ow as i32 - w) / 2) & !1;
                let top = ((oh as i32 - h) / 2) & !1;
                let dest = RECT { left, top, right: left + w, bottom: top + h };
                let source = RECT { left: 0, top: 0, right: input_size.0 as i32, bottom: input_size.1 as i32 };
                let context = &self.gpu.video_context;
                context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
                context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
                context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&source));
                context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dest));
                let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
                context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black);
                if let Ok(context) = context.cast::<ID3D11VideoContext1>() {
                    context.VideoProcessorSetStreamColorSpace1(&processor, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                    context.VideoProcessorSetOutputColorSpace1(&processor, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
                }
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

        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
        };
        let mut input_view = None;
        unsafe { self.gpu.video_device.CreateVideoProcessorInputView(input, enumerator, &desc, Some(&mut input_view))? };

        let context = &self.gpu.video_context;
        unsafe {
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
        Ok(())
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
    pub data: Arc<[u8]>,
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
    fps: u32,
    /// What it was told to encode at last.
    bitrate: u32,
    pub hardware: bool,
    pub name: String,
}

// SAFETY: the encoder is made on one thread and used only on the encoding thread after that.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(gpu: &Gpu, size: (u32, u32), quality: &Quality) -> Result<Encoder> {
        crate::media::h264::startup();
        let mut errors = Vec::new();
        for hardware in [true, false] {
            for (activate, name) in encoders(gpu, hardware)? {
                match unsafe { Encoder::open(gpu, &activate, size, quality, hardware, &name) } {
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

    unsafe fn open(gpu: &Gpu, activate: &IMFActivate, size: (u32, u32), quality: &Quality, hardware: bool, name: &str) -> Result<Encoder> {
        let Quality { fps, bitrate, .. } = *quality;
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
            let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &variant_u32(bitrate));
            let _ = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &variant_u32(bitrate.saturating_mul(3) / 2));
            let _ = codec.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &variant_u32(0));
            let _ = codec.SetValue(&CODECAPI_AVEncH264CABACEnable, &variant_u32_bool(true));
            // Long GOP: rely on WebRTC PLI for recovery instead of periodic large keyframes on a still desktop.
            let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &variant_u32(fps * 60));
        }

        let output: IMFMediaType = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        output.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(size.0) << 32) | u64::from(size.1))?;
        output.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
        output.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        // Prefer High profile (CABAC, 0 B-frames) for sharper text at lower bitrate; fall back for older decoders/drivers.
        let mut accepted = false;
        for profile in [eAVEncH264VProfile_High, eAVEncH264VProfile_Main, eAVEncH264VProfile_ConstrainedBase] {
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile.0 as u32)?;
            if transform.SetOutputType(0, &output, 0).is_ok() {
                accepted = true;
                break;
            }
        }
        if !accepted {
            transform.SetOutputType(0, &output, 0)?;
        }

        let input: IMFMediaType = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(size.0) << 32) | u64::from(size.1))?;
        input.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(fps) << 32) | 1)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        transform.SetInputType(0, &input, 0)?;

        let header = transform.GetOutputCurrentType(0).ok().and_then(|current| blob(&current, &MF_MT_MPEG_SEQUENCE_HEADER)).unwrap_or_default();
        let info = transform.GetOutputStreamInfo(0)?;
        let provides_samples = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let events = if asynchronous { Some(transform.cast::<IMFMediaEventGenerator>()?) } else { None };
        let output_size = info.cbSize.max(1 << 20);
        Ok(Encoder {
            transform,
            codec,
            events,
            _manager: manager,
            provides_samples,
            output_size,
            header,
            fps,
            bitrate,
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

    /// Follows how fast the network takes the pictures.
    fn follow(&mut self, bitrate: u32) {
        if let Some(codec) = self.codec.as_ref().filter(|_| bitrate != self.bitrate) {
            unsafe {
                let _ = codec.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &variant_u32(bitrate));
                let _ = codec.SetValue(&CODECAPI_AVEncCommonMaxBitRate, &variant_u32(bitrate.saturating_mul(3) / 2));
            }
            self.bitrate = bitrate;
        }
    }

    /// Encodes latest pictures from `mailbox` until stopped, passing each result to `output`. Blocks cleanly when idle
    /// and never drops the final frame of a burst.
    pub fn run(
        mut self,
        textures: Vec<ID3D11Texture2D>,
        mailbox: Mailbox,
        every: Duration,
        stop: &AtomicBool,
        bitrate: impl Fn() -> u32,
        mut output: impl FnMut(Output),
    ) {
        // A pending event callback holds the generator. An async MFT must
        // implement IMFShutdown so the event queue can be cancelled on exit.
        let shutdown = self.events.as_ref().and_then(|_| self.transform.cast::<IMFShutdown>().ok());
        let async_armed = !stop.load(Ordering::Relaxed) && shutdown.is_some()
            && self.events.as_ref().is_some_and(|events| arm_async_events(events, &mailbox).is_ok());
        let mut wanted = 0usize;
        let mut in_flight: VecDeque<usize> = VecDeque::new();
        let mut last_kept: Option<usize> = None;
        let mut last_encoded: Option<Instant> = None;
        let mut pending_keyframe = false;
        let start = Instant::now();
        'encoding: while !stop.load(Ordering::Relaxed) {
            if !async_armed {
                // Fallback polling path only if an exotic driver refused BeginGetEvent.
                if let Some(events) = self.events.clone() {
                    for _ in 0..MAX_MFT_EVENTS {
                        match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                            Ok(event) => match unsafe { event.GetType() } {
                                Ok(kind) if kind == METransformNeedInput.0 as u32 => wanted = wanted.saturating_add(1),
                                Ok(kind) if kind == METransformHaveOutput.0 as u32 => {
                                    if let Some(encoded) = self.take_output() {
                                        if let Some(done) = in_flight.pop_front() {
                                            if let Some(prev) = last_kept.replace(done) {
                                                mailbox.recycle(prev);
                                            }
                                        }
                                        output(encoded);
                                    }
                                }
                                _ => {}
                            },
                            Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                            Err(error) => {
                                log::warn!("The encoder stopped: {error}");
                                break 'encoding;
                            }
                        }
                    }
                }
            }
            let can_feed = self.events.is_none() || wanted > 0;
            let now = Instant::now();
            let pacing_wait = last_encoded.map_or(Duration::ZERO, |at| (at + every).saturating_duration_since(now));
            let wait = if async_armed {
                async_pacing_wait(can_feed, pacing_wait)
            } else if !can_feed || !in_flight.is_empty() {
                Some(Duration::from_millis(2))
            } else if !pacing_wait.is_zero() {
                Some(pacing_wait)
            } else {
                Some(Duration::from_millis(200))
            };
            let allow_input = can_feed && pacing_wait.is_zero();
            let (input, want_kf, stopped, mft_events, mft_error) = mailbox.take_work(wait, allow_input);
            if stopped || stop.load(Ordering::Relaxed) {
                break;
            }
            if mft_error {
                log::warn!("The encoder event stream stopped");
                break;
            }
            for kind in mft_events {
                if kind == METransformNeedInput.0 as u32 {
                    wanted = wanted.saturating_add(1);
                } else if kind == METransformHaveOutput.0 as u32 {
                    if let Some(encoded) = self.take_output() {
                        if let Some(done) = in_flight.pop_front() {
                            if let Some(prev) = last_kept.replace(done) {
                                mailbox.recycle(prev);
                            }
                        }
                        output(encoded);
                    }
                }
            }
            if want_kf {
                pending_keyframe = true;
            }
            let can_feed = self.events.is_none() || wanted > 0;
            let input = match input {
                Some(input) if can_feed => input,
                Some(input) => {
                    // An MFT event woke us before pacing expired; put the frame back without dropping it.
                    mailbox.publish(input);
                    continue;
                }
                None if pending_keyframe && can_feed && in_flight.is_empty() => {
                    if let Some(kept) = last_kept {
                        // Repeat the last held frame as an IDR without stealing it from `last_kept`.
                        self.force_keyframe();
                        pending_keyframe = false;
                        self.follow(bitrate());
                        let sample = match sample(&textures[kept], start.elapsed(), self.fps) {
                            Ok(sample) => sample,
                            Err(error) => {
                                log::warn!("Could not repeat a key frame: {error}");
                                continue;
                            }
                        };
                        if let Err(error) = unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                            log::debug!("The encoder skipped a key frame: {error}");
                            continue;
                        }
                        last_encoded = Some(Instant::now());
                        if self.events.is_some() {
                            wanted -= 1;
                        } else {
                            while let Some(encoded) = self.take_output() {
                                output(encoded);
                            }
                        }
                    }
                    continue;
                }
                None => continue,
            };
            if pending_keyframe {
                self.force_keyframe();
                pending_keyframe = false;
            }
            self.follow(bitrate());
            let sample = match sample(&textures[input.index], input.time, self.fps) {
                Ok(sample) => sample,
                Err(error) => {
                    mailbox.recycle(input.index);
                    log::warn!("Could not hand a picture to the encoder: {error}");
                    continue;
                }
            };
            if let Err(error) = unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                mailbox.recycle(input.index);
                log::debug!("The encoder skipped a picture: {error}");
                continue;
            }
            last_encoded = Some(Instant::now());
            if self.events.is_some() {
                wanted -= 1;
                in_flight.push_back(input.index);
            } else {
                if let Some(prev) = last_kept.replace(input.index) {
                    mailbox.recycle(prev);
                }
                while let Some(encoded) = self.take_output() {
                    output(encoded);
                }
            }
        }
        // Wake any parked wait and stop callback rearming before cancelling
        // the MFT's event queue. Do this for every normal/error exit.
        mailbox.stop();
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            if let Some(shutdown) = shutdown {
                let _ = shutdown.Shutdown();
            }
        }
    }

    fn take_output(&mut self) -> Option<Output> {
        unsafe {
            let sample = if self.provides_samples {
                None
            } else {
                // Caller-owned samples include per-frame attributes such as
                // CleanPoint. Do not retain stale metadata across ProcessOutput.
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
            let raw = std::slice::from_raw_parts(pointer, length as usize);
            let keyframe = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0 || has_nal(raw, 5);
            let data: Arc<[u8]> = if keyframe && !has_nal(raw, 7) && !self.header.is_empty() {
                let mut whole = Vec::with_capacity(self.header.len() + raw.len());
                whole.extend_from_slice(&self.header);
                whole.extend_from_slice(raw);
                Arc::from(whole)
            } else {
                Arc::from(raw)
            };
            let _ = buffer.Unlock();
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

fn sample(texture: &ID3D11Texture2D, time: Duration, fps: u32) -> Result<IMFSample> {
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
        sample.SetSampleDuration(10_000_000 / i64::from(fps))?;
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
    fn finds_nal_units_after_start_codes() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 4];
        assert!(has_nal(&data, 7) && has_nal(&data, 8) && has_nal(&data, 5));
        assert!(!has_nal(&data, 1));
    }

    #[test]
    fn mailbox_keeps_latest_and_recycles_without_leaks() {
        let mb = Mailbox::new(2);
        let a = mb.take_free().unwrap();
        let b = mb.take_free().unwrap();
        assert_eq!(mb.take_free(), None);
        mb.publish(Input { index: a, time: Duration::from_millis(1) });
        mb.publish(Input { index: b, time: Duration::from_millis(2) });
        // `a` was recycled when `b` superseded it.
        assert_eq!(mb.take_free(), Some(a));
        let (input, kf, stopped, _, _) = mb.take_work(Some(Duration::ZERO), true);
        assert_eq!(input.unwrap().index, b);
        assert!(kf && !stopped);
        mb.recycle(a);
        mb.recycle(b);
        mb.request_keyframe();
        let (_, kf, _, _, _) = mb.take_work(Some(Duration::ZERO), true);
        assert!(kf);
        mb.stop();
        assert!(mb.take_work(Some(Duration::ZERO), true).2);
    }

    #[test]
    fn async_deadline_preserves_frame_published_after_wait_decision() {
        let mb = Mailbox::new(2);
        let _ = mb.take_work(Some(Duration::ZERO), true); // initial keyframe
        let wait = async_pacing_wait(true, Duration::from_millis(1));
        assert_eq!(wait, Some(Duration::from_millis(1)));
        assert_eq!(async_pacing_wait(false, Duration::from_millis(1)), None);
        assert_eq!(async_pacing_wait(true, Duration::ZERO), None);
        // No frame existed when the wait was chosen; the producer publishes
        // just before take_work acquires its lock, with no later notification.
        let index = mb.take_free().unwrap();
        mb.publish(Input { index, time: Duration::from_millis(1) });
        let (input, _, _, _, _) = mb.take_work(wait, false);
        assert!(input.is_none());
        let (input, _, stopped, _, err) = mb.take_work(Some(Duration::ZERO), true);
        assert!(!stopped && !err);
        assert_eq!(input.unwrap().index, index);
    }

    #[test]
    fn excessive_mft_events_stop_without_unbounded_queue_or_capture() {
        let mb = Mailbox::new(2);
        for kind in 0..=MAX_MFT_EVENTS {
            mb.push_mft_event(kind as u32);
        }
        assert!(mb.is_stopped());
        assert_eq!(mb.take_free(), None);
        let (_, _, _, events, err) = mb.take_work(Some(Duration::ZERO), true);
        assert!(err);
        assert_eq!(events.len(), MAX_MFT_EVENTS);
    }

    #[test]
    fn parked_mailbox_stops_and_rejects_late_capture() {
        let mb = Mailbox::new(2);
        let _ = mb.take_work(Some(Duration::ZERO), true);
        let index = mb.take_free().unwrap();
        let sender = mb.clone();
        let t = std::thread::spawn(move || {
            sender.stop();
            sender.publish(Input { index, time: Duration::ZERO });
        });
        let (_, _, stopped, _, _) = mb.take_work(None, true);
        t.join().unwrap();
        assert!(stopped);
        assert_eq!(mb.take_free(), None);
    }

    #[test]
    fn mailbox_wakes_on_mft_event_and_error() {
        let mb = Mailbox::new(2);
        // Drain the initial keyframe request so take_work blocks until an event arrives.
        let (_, kf, _, _, _) = mb.take_work(Some(Duration::ZERO), true);
        assert!(kf);
        let sender = mb.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            sender.push_mft_event(42);
        });
        let (_, _, stopped, events, err) = mb.take_work(None, true);
        t.join().unwrap();
        assert!(!stopped && !err && events == [42]);

        let sender = mb.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            sender.mark_mft_error();
        });
        let (_, _, stopped, events, err) = mb.take_work(None, true);
        t.join().unwrap();
        assert!(!stopped && err && events.is_empty());
    }
}
