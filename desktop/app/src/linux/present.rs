//! Shows this PC on the phone: a screen or window the person picks in the desktop's own picker (the ScreenCast portal),
//! or the screen the phone asked for (`screens`), arrives through PipeWire or from the X server, is encoded to H.264 by
//! GStreamer, on the graphics card when it can, and is sent on the video slot the phone offered for it.

#[path = "../present/limits.rs"]
pub mod limits;
#[path = "screens.rs"]
pub mod screens;

use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::{AppSink, AppSinkCallbacks};

use crate::gfx::Gpu;
use limits::Quality;

/// Why showing this PC did not start: words for the user, and the details for the log.
pub struct Failure {
    pub message: &'static str,
    pub detail: String,
}

/// An encoder and how it is asked for a steady stream without delay. What a version does not know is left out.
struct Codec {
    name: &'static str,
    /// Its unit of bitrate, in bits.
    unit: u32,
    settings: &'static [(&'static str, &'static str)],
}

/// The encoders Lumen knows, best first. Key frames come when the phone asks, so none come by themselves for long.
const ENCODERS: [Codec; 6] = [
    Codec { name: "vah264enc", unit: 1000, settings: &[("rate-control", "cbr"), ("b-frames", "0"), ("ref-frames", "1"), ("key-int-max", "1024"), ("target-usage", "6")] },
    Codec { name: "vah264lpenc", unit: 1000, settings: &[("rate-control", "cbr"), ("b-frames", "0"), ("ref-frames", "1"), ("key-int-max", "1024"), ("target-usage", "6")] },
    Codec { name: "nvcudah264enc", unit: 1000, settings: &[("preset", "p2"), ("tune", "ultra-low-latency"), ("rate-control", "cbr"), ("b-frames", "0"), ("gop-size", "3600"), ("zero-reorder-delay", "true")] },
    // For drivers from before 2020.
    Codec { name: "nvh264enc", unit: 1000, settings: &[("preset", "low-latency-hq"), ("zerolatency", "true"), ("rc-mode", "cbr"), ("bframes", "0"), ("gop-size", "3600")] },
    Codec { name: "x264enc", unit: 1000, settings: &[("tune", "zerolatency"), ("speed-preset", "superfast"), ("key-int-max", "3600")] },
    Codec { name: "openh264enc", unit: 1, settings: &[("complexity", "low"), ("rate-control", "bitrate"), ("gop-size", "3600"), ("multi-thread", "0")] },
];

fn has(name: &str) -> bool {
    gst::ElementFactory::find(name).is_some()
}

pub mod capture {
    use std::os::fd::OwnedFd;
    use std::sync::OnceLock;

    use ashpd::desktop::screencast::{CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType, StartCastOptions};
    use ashpd::desktop::{CreateSessionOptions, PersistMode, Session};
    use winit::window::Window;

    use super::{has, ENCODERS};

    /// A screen or window to show.
    pub struct Item {
        pub(super) source: Source,
        pub(super) screen: bool,
        /// The desktop's permission, for what the person picked. Capture ends when either side closes it.
        pub(super) session: Option<Session<Screencast>>,
    }

    /// Where its pictures come from.
    pub enum Source {
        /// A stream the desktop gives, by its number.
        PipeWire { remote: OwnedFd, node: u32 },
        /// This part of the X server's screen: left, top, and the last points to the right and at the bottom.
        X11 { from: (u32, u32), to: (u32, u32) },
    }

    impl Item {
        /// One of this PC's screens, which the person let phones see.
        pub fn screen(source: Source) -> Item {
            Item { source, screen: true, session: None }
        }
    }

    /// Whether this PC can be shown at all: the desktop has a picker, and there is something to encode with.
    pub fn supported() -> bool {
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        static ASKING: std::sync::Once = std::sync::Once::new();
        // The desktop may take a moment to answer, and the window asks before every picture.
        ASKING.call_once(|| {
            std::thread::spawn(|| {
                let missing = if !has("pipewiresrc") {
                    Some("GStreamer's PipeWire plugin is not installed".to_string())
                } else if !ENCODERS.iter().any(|encoder| has(encoder.name)) {
                    Some("GStreamer has no H.264 encoder".to_string())
                } else {
                    zbus::block_on(async { Screencast::new().await?.available_source_types().await }).err().map(|error| error.to_string())
                };
                if let Some(missing) = &missing {
                    log::warn!("This PC can't be shown on a phone: {missing}");
                }
                let _ = SUPPORTED.set(missing.is_none());
            });
        });
        SUPPORTED.get().copied().unwrap_or(false)
    }

    /// Opens the desktop's picker; `done` gets the screen or window chosen, or `None` when the picker was closed.
    pub fn pick(_window: &Window, done: impl FnOnce(Option<Item>) + Send + 'static) -> Result<(), String> {
        let ask = move || {
            let picked = zbus::block_on(ask());
            done(picked.inspect_err(|error| log::info!("Nothing was picked to show: {error}")).ok());
        };
        std::thread::Builder::new().name("lumen-picker".into()).spawn(ask).map(drop).map_err(|error| error.to_string())
    }

    async fn ask() -> ashpd::Result<Item> {
        let portal = Screencast::new().await?;
        let session = portal.create_session(CreateSessionOptions::default()).await?;
        // Not every desktop can draw the pointer into the picture.
        let cursor = match portal.available_cursor_modes().await {
            Ok(modes) if modes.contains(CursorMode::Embedded) => CursorMode::Embedded,
            _ => CursorMode::Hidden,
        };
        let sources = SelectSourcesOptions::default()
            .set_cursor_mode(cursor)
            .set_sources(SourceType::Monitor | SourceType::Window)
            .set_multiple(false)
            .set_persist_mode(PersistMode::DoNot);
        portal.select_sources(&session, sources).await?.response()?;
        let picked = portal.start(&session, None, StartCastOptions::default()).await?.response()?;
        let stream = picked.streams().first().ok_or(ashpd::Error::NoResponse)?;
        let (node, screen) = (stream.pipe_wire_node_id(), stream.source_type() != Some(SourceType::Window));
        let remote = portal.open_pipe_wire_remote(&session, OpenPipeWireRemoteOptions::default()).await?;
        Ok(Item { source: Source::PipeWire { remote, node }, screen, session: Some(session) })
    }

    /// For testing without the picker. Desktops here only show what the person picks.
    #[cfg(debug_assertions)]
    pub fn window_titled(_title: &str) -> Option<Item> {
        None
    }
}

use capture::{Item, Source};

pub struct Presenter {
    pipeline: gst::Pipeline,
    output: AppSink,
    /// Its encoder's name, and the unit that one counts bits in.
    encoder: (&'static str, u32),
    closed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    _finish: tokio::sync::oneshot::Sender<()>,
    /// A whole screen is being shown, which includes Lumen's own window.
    pub covering: bool,
    pub name: String,
    pub started: Instant,
}

impl Presenter {
    /// Starts sending `item`: `picture` gets each encoded one (H.264, Annex B) with its time on a 90 kHz clock, and is
    /// false once nobody takes them any more. `wake` runs when the captured window closes.
    pub fn start(
        _gpu: &Arc<Gpu>,
        item: Item,
        quality: Quality,
        picture: impl Fn(Arc<[u8]>, u64) -> bool + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<Presenter, Failure> {
        let Item { source: from, screen, session } = item;
        let source = match &from {
            Source::PipeWire { remote, node } => format!("pipewiresrc name=source fd={} path={node} do-timestamp=true always-copy=true", remote.as_raw_fd()),
            Source::X11 { from, to } => format!(
                "ximagesrc name=source show-pointer=true use-damage=false startx={} starty={} endx={} endy={} ! capsfilter caps=video/x-raw,framerate={}/1",
                from.0, from.1, to.0, to.1, quality.fps
            ),
        };
        let mut problem = "no H.264 encoder is installed".to_string();
        let opened = ENCODERS.iter().filter(|encoder| has(encoder.name)).find_map(|encoder| {
            encoder.ready().and_then(|()| open(&source, encoder, &quality)).map(|opened| (opened, (encoder.name, encoder.unit))).inspect_err(|error| problem = format!("{}: {error}", encoder.name)).ok()
        });
        let ((pipeline, output, pace), encoder) = opened.ok_or(Failure { message: "Could not send this PC to the phone", detail: problem })?;

        output.set_callbacks(
            AppSinkCallbacks::builder()
                .new_sample(move |output| {
                    let sample = output.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let Some((buffer, time)) = sample.buffer().and_then(|buffer| Some((buffer, buffer.pts()?))) else { return Ok(gst::FlowSuccess::Ok) };
                    let data = buffer.map_readable().map_err(|_| gst::FlowError::Error)?.to_vec();
                    let rtp_time = (time.nseconds() as f64 / 1e9 * 90_000.0) as u64;
                    picture(data.into(), rtp_time).then_some(gst::FlowSuccess::Ok).ok_or(gst::FlowError::Eos)
                })
                .build(),
        );
        if let Err(error) = pipeline.set_state(gst::State::Playing) {
            let detail = problem_of(&pipeline, Duration::from_millis(300)).unwrap_or(error.to_string());
            let _ = pipeline.set_state(gst::State::Null);
            return Err(Failure { message: "Could not capture this PC", detail });
        }

        let (closed, stop) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let gone = {
            let (closed, stop) = (Arc::clone(&closed), Arc::clone(&stop));
            Arc::new(move |why: &str| {
                if !stop.load(Ordering::Relaxed) && !closed.swap(true, Ordering::Relaxed) {
                    log::info!("Showing this PC ended: {why}");
                    wake();
                }
            })
        };
        // The desktop's own "stop sharing", or the window that was shown closing.
        let (finish, mut finished) = tokio::sync::oneshot::channel::<()>();
        {
            let gone = Arc::clone(&gone);
            std::thread::spawn(move || {
                // Everything the desktop gave for this lives until here.
                let _from = from;
                zbus::block_on(async {
                    use futures_util::StreamExt;
                    let Some(session) = session else { return drop(finished.await) };
                    if let Ok(mut ended) = session.receive_closed().await {
                        tokio::select! {
                            _ = ended.next() => gone("the desktop closed it"),
                            _ = &mut finished => {}
                        }
                    }
                    let _ = session.close().await;
                });
            });
        }
        {
            let (pipeline, stop) = (pipeline.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(problem) = problem_of(&pipeline, STILL / 4) {
                        return gone(&problem);
                    }
                    pace.repeat(&pipeline);
                }
            });
        }
        log::info!("Showing {} on the phone", if screen { "a screen" } else { "a window" });
        Ok(Presenter { pipeline, output, encoder, closed, stop, _finish: finish, covering: screen, name: String::new(), started: Instant::now() })
    }

    /// The phone lost a picture and asked for a key frame.
    pub fn request_keyframe(&self) {
        let event = gstreamer_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build();
        self.output.send_event(event);
    }

    /// Encodes at this many bits per second from now on.
    pub fn set_bitrate(&self, bitrate: u32) {
        if let Some(encoder) = self.pipeline.by_name("encoder") {
            encoder.set_property("bitrate", bitrate / self.encoder.1);
        }
    }

    /// The captured window or screen went away.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.pipeline.set_state(gst::State::Null);
        log::info!("Stopped encoding this PC");
    }
}

/// Why a pipeline stopped, if it did within `wait`.
fn problem_of(pipeline: &gst::Pipeline, wait: Duration) -> Option<String> {
    let wait = gst::ClockTime::from_mseconds(wait.as_millis() as u64);
    let message = pipeline.bus()?.timed_pop_filtered(wait, &[gst::MessageType::Error, gst::MessageType::Eos])?;
    Some(match message.view() {
        gst::MessageView::Error(error) => format!("{} ({})", error.error(), error.debug().unwrap_or_default()),
        _ => "it ended".into(),
    })
}

/// How long the captured picture may stay the same before it is sent again.
const STILL: Duration = Duration::from_millis(250);

/// Sets the pace of the captured pictures. The desktop sends one whenever something changes: more than the phone wants
/// while things move, and none while they don't, when the phone still needs some to get a sharp picture, or to start
/// from after it lost one. GStreamer's own ways can't be used: `videorate` ends the program when the desktop names no
/// fixed rate, and in PipeWire 1.0 the pictures `keepalive-time` repeats get a time hours ahead that nothing comes after.
struct Pace {
    pad: gst::Pad,
    last: Arc<Mutex<Option<Last>>>,
}

struct Last {
    picture: gst::Buffer,
    /// When a picture was sent last.
    sent: Instant,
    /// This one was not sent, as it came too soon after the one before.
    waiting: bool,
}

impl Pace {
    /// Whether a new picture may go on now.
    fn takes(last: &mut Option<Last>, picture: &gst::Buffer, every: Duration) -> bool {
        let sent = last.as_ref().map(|last| last.sent).filter(|sent| sent.elapsed() < every);
        *last = Some(Last { picture: picture.clone(), sent: sent.unwrap_or_else(Instant::now), waiting: sent.is_some() });
        sent.is_none()
    }

    /// Sends the last picture again if none came for a while, or if it had to wait.
    fn repeat(&self, pipeline: &gst::Pipeline) {
        // Held until it is sent, so a picture of another shape can't come in between.
        let mut last = self.last.lock().unwrap();
        let Some(last) = last.as_mut().filter(|last| last.waiting || last.sent.elapsed() >= STILL) else { return };
        let (Some(next), Some(now)) = (self.pad.peer(), pipeline.current_running_time()) else { return };
        let mut picture = last.picture.copy();
        picture.make_mut().set_pts(now);
        (last.sent, last.waiting) = (Instant::now(), false);
        let _ = next.chain(picture);
    }
}

impl Codec {
    /// Whether it works here. Graphics cards and drivers differ in what they can encode, and some only say so at the
    /// first picture.
    fn ready(&self) -> Result<(), String> {
        let (pipeline, output, _) = open("videotestsrc num-buffers=1 ! video/x-raw,format=BGRx,width=1280,height=720,framerate=60/1 ! identity name=source", self, &limits::HOME)?;
        let started = pipeline.set_state(gst::State::Playing).map_err(|error| error.to_string());
        let picture = started.and_then(|_| output.try_pull_sample(gst::ClockTime::from_seconds(3)).ok_or("it gave no picture".into()));
        let result = picture.map(drop).map_err(|error| problem_of(&pipeline, Duration::ZERO).unwrap_or(error));
        let _ = pipeline.set_state(gst::State::Null);
        result
    }

    /// The element with its settings, as a pipeline's text wants it.
    fn text(&self, quality: &Quality) -> String {
        let bitrate = (quality.bitrate / self.unit).to_string();
        let known = gst::ElementFactory::make(self.name).build().ok();
        let settings = self.settings.iter().copied().chain([("bitrate", bitrate.as_str())]);
        let settings = settings.filter(|(name, _)| known.as_ref().is_some_and(|element| element.has_property(name)));
        settings.fold(format!("{} name=encoder", self.name), |text, (name, value)| format!("{text} {name}={value}"))
    }
}

/// Everything between the captured pictures and the phone.
fn open(source: &str, encoder: &Codec, quality: &Quality) -> Result<(gst::Pipeline, AppSink, Pace), String> {
    // A window that changes its shape is fitted into the size it began with.
    let (quality, fps) = (*quality, quality.fps);
    let text = format!(
        "{source} ! video/x-raw ! capssetter caps=video/x-raw,framerate={fps}/1 ! queue max-size-buffers=2 max-size-bytes=0 max-size-time=0 leaky=downstream \
         ! videoconvertscale add-borders=true n-threads=4 ! capsfilter name=size caps=video/x-raw \
         ! {} ! video/x-h264,profile=constrained-baseline ! h264parse config-interval=-1 \
         ! appsink name=out sync=false max-buffers={fps} caps=video/x-h264,stream-format=byte-stream,alignment=au",
        encoder.text(&quality)
    );
    let pipeline = gst::parse::launch(&text).map_err(|error| error.to_string())?.downcast::<gst::Pipeline>().map_err(|_| "not a pipeline")?;
    let output = pipeline.by_name("out").and_then(|out| out.downcast::<AppSink>().ok()).ok_or("no output")?;
    let size = pipeline.by_name("size").ok_or("no size")?;
    let first = pipeline.by_name("source").and_then(|source| source.static_pad("src")).ok_or("no source")?;
    let pace = Pace { pad: first.clone(), last: Arc::default() };
    let known = Mutex::new(false);
    let last = Arc::clone(&pace.last);
    first.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM | gst::PadProbeType::BUFFER, move |_, info| {
        if let Some(picture) = info.buffer() {
            return if Pace::takes(&mut last.lock().unwrap(), picture, quality.every()) { gst::PadProbeReturn::Ok } else { gst::PadProbeReturn::Drop };
        }
        if let Some(gst::EventView::Caps(caps)) = info.event().map(|event| event.view()) {
            *last.lock().unwrap() = None;
            let shape = caps.caps().structure(0).and_then(|shape| Some((shape.get::<i32>("width").ok()?, shape.get::<i32>("height").ok()?)));
            let mut known = known.lock().unwrap();
            if let (Some((width, height)), false) = (shape, *known) {
                let (width, height) = quality.encode_size(width.max(2) as u32, height.max(2) as u32);
                log::info!("Encoding this PC at {width}x{height}");
                let caps = gst::Caps::builder("video/x-raw")
                    .field("width", width as i32)
                    .field("height", height as i32)
                    .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                    .build();
                size.set_property("caps", caps);
                *known = true;
            }
        }
        gst::PadProbeReturn::Ok
    });
    Ok((pipeline, output, pace))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the data has an NAL unit of this kind.
    fn has_nal(data: &[u8], kind: u8) -> bool {
        data.windows(4).any(|bytes| bytes[..3] == [0, 0, 1] && bytes[3] & 0x1F == kind)
    }

    #[test]
    fn every_encoder_here_gives_pictures_the_phone_can_start_from() {
        crate::media::h264::startup();
        let mut tried = 0;
        for encoder in ENCODERS.iter().filter(|encoder| has(encoder.name)) {
            if let Err(error) = encoder.ready() {
                eprintln!("{} does not work here: {error}", encoder.name);
                continue;
            }
            tried += 1;
            let source = "videotestsrc name=source is-live=true num-buffers=30 ! video/x-raw,format=BGRx,width=1001,height=777,framerate=60/1";
            let source = source.replace("videotestsrc name=source", "videotestsrc").replace("framerate=60/1", "framerate=60/1 ! identity name=source");
            let (pipeline, output, _) = open(&source, encoder, &limits::HOME).unwrap();
            pipeline.set_state(gst::State::Playing).unwrap();
            let sample = output.try_pull_sample(gst::ClockTime::from_seconds(5));
            let sample = sample.unwrap_or_else(|| panic!("{}: {:?}", encoder.name, problem_of(&pipeline, Duration::ZERO)));
            let data = sample.buffer().unwrap().map_readable().unwrap().to_vec();
            assert!([7, 8, 5].iter().all(|kind| has_nal(&data, *kind)), "{}: no key frame first", encoder.name);
            let caps = sample.caps().unwrap().structure(0).unwrap();
            assert_eq!((caps.get::<i32>("width"), caps.get::<i32>("height")), (Ok(1000), Ok(776)), "{}", encoder.name);

            output.send_event(gstreamer_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build());
            let mut again = false;
            while let Some(sample) = output.try_pull_sample(gst::ClockTime::from_seconds(2)) {
                again |= has_nal(&sample.buffer().unwrap().map_readable().unwrap(), 5);
            }
            assert!(again, "{}: no key frame when asked", encoder.name);
            pipeline.set_state(gst::State::Null).unwrap();
        }
        eprintln!("{tried} encoders work here");
    }

    #[test]
    fn a_still_screen_keeps_coming() {
        crate::media::h264::startup();
        let Some(encoder) = ENCODERS.iter().find(|encoder| has(encoder.name) && encoder.ready().is_ok()) else { return };
        let source = "appsrc name=source is-live=true format=time do-timestamp=true caps=video/x-raw,format=BGRx,width=640,height=360,framerate=0/1";
        let (pipeline, output, pace) = open(source, encoder, &limits::HOME).unwrap();
        pipeline.set_state(gst::State::Playing).unwrap();
        let input = pipeline.by_name("source").unwrap().downcast::<gstreamer_app::AppSrc>().unwrap();
        input.push_buffer(gst::Buffer::from_slice(vec![90u8; 640 * 360 * 4])).unwrap();

        let mut times = Vec::new();
        let started = Instant::now();
        while times.len() < 4 && started.elapsed() < Duration::from_secs(10) {
            pace.repeat(&pipeline);
            if times.len() == 2 {
                output.send_event(gstreamer_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build());
            }
            if let Some(sample) = output.try_pull_sample(gst::ClockTime::from_mseconds(50)) {
                let picture = sample.buffer().unwrap();
                times.push((picture.pts().unwrap(), has_nal(&picture.map_readable().unwrap(), 5)));
            }
        }
        pipeline.set_state(gst::State::Null).unwrap();
        assert_eq!(times.len(), 4, "only {times:?}");
        assert!(times.windows(2).all(|pair| pair[1].0 >= pair[0].0 + gst::ClockTime::from_mseconds(200)), "{times:?}");
        assert!(times[0].1 && !times[1].1 && times[2..].iter().any(|(_, key)| *key), "{times:?}");
        assert!(times[3].0 < times[0].0 + gst::ClockTime::from_seconds(5), "{times:?}");
    }
}
