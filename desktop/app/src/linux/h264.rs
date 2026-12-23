//! H.264 decoding through GStreamer: on the graphics card when one of its decoders works, or else on the processor.
//! Pictures come out in the order they go in, one for one, as the phone's encoder never reorders them.

#[path = "sps.rs"]
mod sps;

use std::collections::VecDeque;
use std::sync::{Arc, Once};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::{AppSink, AppSrc};
use gstreamer_video::{self as video, VideoFrameExt};

use crate::gfx::video::{Color, Frame, Planes};
use crate::gfx::Gpu;

/// What does the decoding, for the statistics.
pub const NAME: &str = "GStreamer";

/// The decoders Lumen knows, best first.
const DECODERS: [&str; 6] = ["vah264dec", "nvh264dec", "v4l2slh264dec", "vulkanh264dec", "avdec_h264", "openh264dec"];

/// How long a picture may take: the first one, while the decoder gets ready, and the others.
const FIRST: gst::ClockTime = gst::ClockTime::from_seconds(2);
const NEXT: gst::ClockTime = gst::ClockTime::from_mseconds(100);
/// A decoder that keeps pictures back is asked this often whether it still does, and for this long.
const ASK_EVERY: u32 = 90;
const ASK_FOR: gst::ClockTime = gst::ClockTime::from_mseconds(25);

pub fn startup() {
    static START: Once = Once::new();
    START.call_once(|| {
        if let Err(error) = gst::init() {
            log::error!("GStreamer did not start: {error}");
        }
    });
}

/// Decoded pixels in the memory the decoder put them in.
struct Mapped(video::VideoFrame<video::video_frame::Readable>);

impl Planes for Mapped {
    fn plane(&self, index: usize) -> (&[u8], usize) {
        (self.0.plane_data(index as u32).unwrap_or_default(), self.0.plane_stride()[index] as usize)
    }
}

pub struct Decoder {
    pipeline: Pipeline,
    /// Which of [`DECODERS`] to try when this one fails.
    next: usize,
}

struct Pipeline {
    pipeline: gst::Pipeline,
    input: AppSrc,
    output: AppSink,
    on_gpu: bool,
    /// The times of pictures that went in and did not come out yet.
    inside: VecDeque<gst::ClockTime>,
    /// How many pictures the decoder keeps back.
    kept: usize,
    decoded: u32,
}

impl Decoder {
    pub fn new(_gpu: Arc<Gpu>) -> Result<Decoder, String> {
        startup();
        let (pipeline, next) = Decoder::open(0)?;
        Ok(Decoder { pipeline, next })
    }

    /// The first decoder that works, from `first` on, and where the ones after it start.
    fn open(first: usize) -> Result<(Pipeline, usize), String> {
        // For testing a debug build: LUMEN_DECODER=avdec_h264 uses that one.
        let only = if cfg!(debug_assertions) { std::env::var("LUMEN_DECODER").ok() } else { None };
        let mut problem = "none is installed; GStreamer's \"libav\" or \"bad\" plugins have one".to_string();
        for (index, name) in DECODERS.iter().enumerate().skip(first) {
            if only.as_ref().is_some_and(|only| only != name) || gst::ElementFactory::find(name).is_none() {
                continue;
            }
            match Pipeline::open(name) {
                Ok(pipeline) => {
                    log::info!("Decoding with {name}");
                    return Ok((pipeline, index + 1));
                }
                Err(error) => {
                    log::debug!("{name} does not work here: {error}");
                    problem = error;
                }
            }
        }
        Err(problem)
    }

    /// Whether the graphics card decodes.
    pub fn on_gpu(&self) -> bool {
        self.pipeline.on_gpu
    }

    /// Decodes one picture's worth of H.264 (with start codes) and returns what came out.
    pub fn decode(&mut self, data: &[u8], time_100ns: i64) -> Result<Vec<Frame>, String> {
        self.pipeline.decode(data, time_100ns).inspect_err(|_| {
            // One that never gave a picture is no use here; one that did gets a fresh start.
            let first = if self.pipeline.decoded == 0 { self.next } else { self.next - 1 };
            match Decoder::open(first).or_else(|_| Decoder::open(0)) {
                Ok((pipeline, next)) => (self.pipeline, self.next) = (pipeline, next),
                Err(error) => log::error!("No H.264 decoder: {error}"),
            }
        })
    }
}

impl Pipeline {
    fn open(decoder: &str) -> Result<Pipeline, String> {
        let text = format!(
            "appsrc name=in is-live=true format=time max-bytes=0 caps=video/x-h264,stream-format=byte-stream,alignment=au \
             ! h264parse ! {decoder} name=decoder ! videoconvert \
             ! appsink name=out sync=false max-buffers=8 caps=video/x-raw,format=(string){{NV12,I420}}"
        );
        let pipeline = gst::parse::launch(&text).map_err(|error| error.to_string())?.downcast::<gst::Pipeline>().map_err(|_| "not a pipeline")?;
        let part = |name: &str| pipeline.by_name(name).ok_or(format!("no {name}"));
        let input = part("in")?.downcast::<AppSrc>().map_err(|_| "not a source")?;
        let output = part("out")?.downcast::<AppSink>().map_err(|_| "not a sink")?;
        let decoder = part("decoder")?;
        // Decoding several pictures at once would hold each of them back.
        if decoder.has_property("thread-type") {
            decoder.set_property_from_str("thread-type", "slice");
        }
        let kind = decoder.factory().and_then(|factory| factory.metadata(gst::ELEMENT_METADATA_KLASS).map(str::to_string));
        let opened = Pipeline {
            on_gpu: kind.is_some_and(|kind| kind.contains("Hardware")),
            pipeline,
            input,
            output,
            inside: VecDeque::new(),
            kept: 0,
            decoded: 0,
        };
        opened.pipeline.set_state(gst::State::Playing).map_err(|_| opened.problem().unwrap_or("it does not start".into()))?;
        Ok(opened)
    }

    /// What went wrong, if something did.
    fn problem(&self) -> Option<String> {
        let message = self.pipeline.bus()?.pop_filtered(&[gst::MessageType::Error])?;
        match message.view() {
            gst::MessageView::Error(error) => Some(format!("{} ({})", error.error(), error.debug().unwrap_or_default())),
            _ => None,
        }
    }

    fn decode(&mut self, data: &[u8], time_100ns: i64) -> Result<Vec<Frame>, String> {
        let time = gst::ClockTime::from_nseconds(time_100ns.max(0) as u64 * 100);
        let mut buffer = gst::Buffer::from_slice(sps::in_order(data));
        buffer.get_mut().unwrap().set_pts(time);
        self.input.push_buffer(buffer).map_err(|error| self.problem().unwrap_or(error.to_string()))?;
        self.inside.push_back(time);

        let mut frames = Vec::with_capacity(1);
        let ask = self.kept > 0 && self.decoded % ASK_EVERY == 0;
        loop {
            let patience = match self.inside.len() {
                0 => gst::ClockTime::ZERO,
                waiting if waiting > self.kept => if self.decoded == 0 { FIRST } else { NEXT },
                _ if ask => ASK_FOR,
                _ => gst::ClockTime::ZERO,
            };
            let Some(sample) = self.output.try_pull_sample(patience) else {
                if let Some(problem) = self.problem() {
                    return Err(problem);
                }
                if self.decoded == 0 {
                    // Nothing to start from yet: what went in is lost, not kept.
                    self.inside.clear();
                } else {
                    // It keeps this many: waiting for them would only make every picture late.
                    self.kept = self.kept.max(self.inside.len());
                }
                break;
            };
            let (frame, time) = picture(&sample)?;
            self.inside.retain(|inside| Some(*inside) > time);
            self.kept = if ask { self.kept.min(self.inside.len()) } else { self.kept };
            self.decoded += 1;
            frames.push(frame);
        }
        Ok(frames)
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

fn picture(sample: &gst::Sample) -> Result<(Frame, Option<gst::ClockTime>), String> {
    let info = sample.caps().and_then(|caps| video::VideoInfo::from_caps(caps).ok()).ok_or("a picture without a format")?;
    let buffer = sample.buffer_owned().ok_or("a picture without pixels")?;
    let time = buffer.pts();
    let size = (info.width(), info.height());
    let colorimetry = info.colorimetry();
    let color = Color {
        bt709: match colorimetry.matrix() {
            video::VideoColorMatrix::Bt709 => true,
            video::VideoColorMatrix::Bt601 => false,
            // Not said: what is usual for the size.
            _ => size.0.max(size.1) >= 1280,
        },
        full_range: colorimetry.range() == video::VideoColorRange::Range0_255,
    };
    let together = info.format() == video::VideoFormat::Nv12;
    let mapped = video::VideoFrame::from_buffer_readable(buffer, &info).map_err(|_| "pixels out of reach")?;
    Ok((Frame { planes: Arc::new(Mapped(mapped)), size, together, color }, time))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few pictures of one colour, encoded here: in High profile, as phones do, or in Baseline.
    fn encoded(count: u32, high: bool) -> Option<Vec<Vec<u8>>> {
        startup();
        let encoder = if high { "x264enc tune=zerolatency ref=1" } else { "openh264enc" };
        gst::ElementFactory::find(encoder.split(' ').next().unwrap())?;
        let profile = if high { "high" } else { "constrained-baseline" };
        let text = format!(
            "videotestsrc num-buffers={count} pattern=red ! video/x-raw,format=I420,width=320,height=640,framerate=30/1 ! {encoder} \
             ! video/x-h264,profile={profile} ! h264parse ! appsink name=out sync=false caps=video/x-h264,stream-format=byte-stream,alignment=au"
        );
        let pipeline = gst::parse::launch(&text).unwrap().downcast::<gst::Pipeline>().unwrap();
        let output = pipeline.by_name("out").unwrap().downcast::<AppSink>().unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let mut pictures = Vec::new();
        while let Ok(sample) = output.pull_sample() {
            pictures.push(sample.buffer().unwrap().map_readable().unwrap().to_vec());
        }
        pipeline.set_state(gst::State::Null).unwrap();
        Some(pictures)
    }

    #[test]
    fn every_picture_comes_out_at_once_and_in_its_colour() {
        let gpu = Gpu::new().unwrap();
        let mut tried = 0;
        for high in [true, false] {
            let Some(pictures) = encoded(12, high) else { continue };
            assert_eq!(pictures.len(), 12);
            // OpenH264 waits for the next picture in every profile but Baseline, whatever the stream says.
            for name in DECODERS.into_iter().filter(|name| gst::ElementFactory::find(name).is_some() && !(high && *name == "openh264dec")) {
                let Ok(mut decoder) = Pipeline::open(name) else { continue };
                for (index, data) in pictures.iter().enumerate() {
                    let frames = match decoder.decode(data, index as i64 * 333_333) {
                        Err(error) if index == 0 => {
                            eprintln!("{name} does not work here: {error}");
                            break;
                        }
                        frames => frames.unwrap(),
                    };
                    assert_eq!(frames.len(), 1, "{name} kept picture {index} back");
                    let (width, height, pixels) = crate::gfx::capture::read(&gpu, &frames[0]).unwrap();
                    assert_eq!((width, height), (320, 640));
                    let middle = &pixels[(320 * 320 + 160) * 4..][..3];
                    assert!(middle[0] > 240 && middle[1] < 15 && middle[2] < 15, "{name}: not red: {middle:?}");
                    tried += 1;
                }
            }
        }
        eprintln!("{tried} pictures decoded");
    }

    #[test]
    fn garbage_does_not_stop_later_pictures() {
        let Some(pictures) = encoded(3, true).or_else(|| encoded(3, false)) else { return eprintln!("no H.264 encoder here: nothing tested") };
        let mut decoder = Decoder::new(Gpu::new().unwrap()).unwrap();
        let _ = decoder.decode(&[0, 0, 0, 1, 0x65, 1, 2, 3, 4, 5, 6, 7], 0);
        let shown: usize = pictures.iter().zip(1..).filter_map(|(data, time)| decoder.decode(data, time * 333_333).ok()).map(|frames| frames.len()).sum();
        assert!(shown > 0);
    }
}
