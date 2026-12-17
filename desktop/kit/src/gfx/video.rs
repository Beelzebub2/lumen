//! Draws decoded frames into a window with the graphics card's video processor: it converts the decoder's NV12
//! picture to the window's colours and scales it in one pass, straight from the decoder's own texture.

use std::mem::ManuallyDrop;

use windows::core::{Interface, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
    DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_RATIONAL,
};
use windows::Win32::Media::MediaFoundation::IMFSample;

use super::surface::Target;
use super::Gpu;

/// A decoded picture, still in the decoder's texture. Holding the sample keeps that texture slice from being
/// reused for a later frame while a window still shows this one.
#[derive(Clone)]
pub struct Frame {
    pub sample: Option<IMFSample>,
    pub texture: ID3D11Texture2D,
    pub slice: u32,
    /// The size of the texture, padding included.
    pub coded_width: u32,
    pub coded_height: u32,
    /// The part of the texture that is the picture.
    pub visible: RECT,
    pub color: Color,
}

// SAFETY: Media Foundation samples and Direct3D 11 textures are free-threaded objects.
unsafe impl Send for Frame {}

impl Frame {
    pub fn width(&self) -> u32 {
        (self.visible.right - self.visible.left).max(0) as u32
    }

    pub fn height(&self) -> u32 {
        (self.visible.bottom - self.visible.top).max(0) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub bt709: bool,
    pub full_range: bool,
}

#[derive(Default)]
pub struct VideoBlit {
    processor: Option<Processor>,
    inputs: Vec<(usize, u32, ID3D11VideoProcessorInputView)>,
    output: Option<(usize, ID3D11VideoProcessorOutputView)>,
}

struct Processor {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: (u32, u32),
    output: (u32, u32),
}

impl VideoBlit {
    /// Forgets views of the window's buffers; call before the swap chain resizes them.
    pub fn release_output(&mut self) {
        self.output = None;
    }

    /// Draws `frame` into `dest` of the window's back buffer, which is `output` pixels in size.
    pub fn draw(&mut self, gpu: &Gpu, target: &Target, output: (u32, u32), frame: &Frame, dest: RECT) -> Result<()> {
        if dest.right <= dest.left || dest.bottom <= dest.top {
            return Ok(());
        }
        let input = (frame.coded_width, frame.coded_height);
        let fresh = match &self.processor {
            Some(current) => current.input != input || current.output != output,
            None => true,
        };
        if fresh {
            self.inputs.clear();
            self.output = None;
            self.processor = Some(Processor::new(gpu, input, output)?);
        }
        let processor = self.processor.as_ref().unwrap();

        let texture_key = frame.texture.as_raw() as usize;
        let input_view =
            match self.inputs.iter().find(|(texture, slice, _)| *texture == texture_key && *slice == frame.slice) {
                Some((_, _, view)) => view.clone(),
                None => {
                    let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                        FourCC: 0,
                        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                            Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: frame.slice },
                        },
                    };
                    let mut view = None;
                    unsafe {
                        gpu.video_device.CreateVideoProcessorInputView(
                            &frame.texture,
                            &processor.enumerator,
                            &desc,
                            Some(&mut view),
                        )?
                    };
                    let view = view.unwrap();
                    // The decoder cycles through a small pool; a longer list means the pool was replaced.
                    if self.inputs.len() >= 32 {
                        self.inputs.remove(0);
                    }
                    self.inputs.push((texture_key, frame.slice, view.clone()));
                    view
                }
            };

        let target_key = target.texture.as_raw() as usize;
        if self.output.as_ref().map(|(key, _)| *key) != Some(target_key) {
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
            };
            let mut view = None;
            unsafe {
                gpu.video_device.CreateVideoProcessorOutputView(
                    &target.texture,
                    &processor.enumerator,
                    &desc,
                    Some(&mut view),
                )?
            };
            self.output = Some((target_key, view.unwrap()));
        }
        let output_view = &self.output.as_ref().unwrap().1;

        let context = &gpu.video_context;
        let video = &processor.processor;
        unsafe {
            context.VideoProcessorSetStreamFrameFormat(video, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            context.VideoProcessorSetStreamAutoProcessingMode(video, 0, false);
            context.VideoProcessorSetStreamSourceRect(video, 0, true, Some(&frame.visible));
            context.VideoProcessorSetStreamDestRect(video, 0, true, Some(&dest));
            context.VideoProcessorSetOutputTargetRect(video, true, Some(&dest));
            set_colors(gpu, video, frame.color);

            let stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: ManuallyDrop::new(Some(input_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            };
            let mut streams = [stream];
            let result = context.VideoProcessorBlt(video, output_view, 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            result
        }
    }
}

impl Processor {
    fn new(gpu: &Gpu, input: (u32, u32), output: (u32, u32)) -> Result<Processor> {
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.0,
            InputHeight: input.1,
            OutputFrameRate: rate,
            OutputWidth: output.0,
            OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        unsafe {
            let enumerator = gpu.video_device.CreateVideoProcessorEnumerator(&desc)?;
            let processor = gpu.video_device.CreateVideoProcessor(&enumerator, 0)?;
            Ok(Processor { enumerator, processor, input, output })
        }
    }
}

unsafe fn set_colors(gpu: &Gpu, video: &ID3D11VideoProcessor, color: Color) {
    if let Ok(context) = gpu.video_context.cast::<ID3D11VideoContext1>() {
        let input = match (color.bt709, color.full_range) {
            (true, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            (true, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
            (false, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
            (false, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
        };
        context.VideoProcessorSetStreamColorSpace1(video, 0, input);
        context.VideoProcessorSetOutputColorSpace1(video, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
        return;
    }
    // Older drivers: the bit field is Usage, RGB_Range, YCbCr_Matrix, YCbCr_xvYCC, then two bits of
    // Nominal_Range (1 = 16-235, 2 = 0-255).
    let matrix = if color.bt709 { 1 << 2 } else { 0 };
    let nominal = if color.full_range { 2 << 4 } else { 1 << 4 };
    let input = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: matrix | nominal };
    let output = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 };
    gpu.video_context.VideoProcessorSetStreamColorSpace(video, 0, &input);
    gpu.video_context.VideoProcessorSetOutputColorSpace(video, &output);
}
