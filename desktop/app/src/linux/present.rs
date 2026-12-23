//! Shows this PC on the phone: a screen or window the person picks in the desktop's own picker (the ScreenCast portal)
//! arrives through PipeWire, is encoded to H.264 by GStreamer, on the graphics card when it can, and is sent on the
//! video slot the phone offered for it.

#[path = "../present/limits.rs"]
mod limits;

use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::{AppSink, AppSinkCallbacks};
use tokio::sync::mpsc::UnboundedSender;

use crate::gfx::Gpu;
use crate::net::session::Command;
use limits::{encode_size, BITRATE, FPS};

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

    /// A screen or window the person picked.
    pub struct Item {
        pub(super) remote: OwnedFd,
        pub(super) node: u32,
        pub(super) screen: bool,
        /// The desktop's permission. Capture ends when either side closes it.
        pub(super) session: Session<Screencast>,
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
        Ok(Item { remote, node, screen, session })
    }

    /// For testing without the picker. Desktops here only show what the person picks.
    #[cfg(debug_assertions)]
    pub fn window_titled(_title: &str) -> Option<Item> {
        None
    }
}

use capture::Item;

pub struct Presenter {
    pipeline: gst::Pipeline,
    output: AppSink,
    closed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    _finish: tokio::sync::oneshot::Sender<()>,
    /// A whole screen is being shown, which includes Lumen's own window.
    pub covering: bool,
    pub name: String,
    pub started: Instant,
}

impl Presenter {
    /// Starts sending `item` to the phone through `commands`. `wake` runs when the captured window closes.
    pub fn start(_gpu: &Arc<Gpu>, item: Item, commands: UnboundedSender<Command>, wake: impl Fn() + Send + Sync + 'static) -> Result<Presenter, Failure> {
        let Item { remote, node, screen, session } = item;
        let source = format!("pipewiresrc name=source fd={} path={node} do-timestamp=true always-copy=true keepalive-time=250", remote.as_raw_fd());
        let mut problem = "no H.264 encoder is installed".to_string();
        let opened = ENCODERS.iter().filter(|encoder| has(encoder.name)).find_map(|encoder| {
            encoder.ready().and_then(|()| open(&source, encoder)).inspect_err(|error| problem = format!("{}: {error}", encoder.name)).ok()
        });
        let (pipeline, output) = opened.ok_or(Failure { message: "Could not send this PC to the phone", detail: problem })?;

        output.set_callbacks(
            AppSinkCallbacks::builder()
                .new_sample(move |output| {
                    let sample = output.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let Some((buffer, time)) = sample.buffer().and_then(|buffer| Some((buffer, buffer.pts()?))) else { return Ok(gst::FlowSuccess::Ok) };
                    let data = buffer.map_readable().map_err(|_| gst::FlowError::Error)?.to_vec();
                    let rtp_time = (time.nseconds() as f64 / 1e9 * 90_000.0) as u64;
                    commands.send(Command::PresentFrame { data: data.into(), rtp_time }).map(|()| gst::FlowSuccess::Ok).map_err(|_| gst::FlowError::Eos)
                })
                .build(),
        );
        if let Err(error) = pipeline.set_state(gst::State::Playing) {
            let detail = problem_of(&pipeline, Duration::ZERO).unwrap_or(error.to_string());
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
                let _remote = remote;
                zbus::block_on(async {
                    use futures_util::StreamExt;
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
                    if let Some(problem) = problem_of(&pipeline, Duration::from_millis(250)) {
                        return gone(&problem);
                    }
                }
            });
        }
        log::info!("Showing {} on the phone", if screen { "a screen" } else { "a window" });
        Ok(Presenter { pipeline, output, closed, stop, _finish: finish, covering: screen, name: String::new(), started: Instant::now() })
    }

    /// The phone lost a picture and asked for a key frame.
    pub fn request_keyframe(&self) {
        let event = gstreamer_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build();
        self.output.send_event(event);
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

impl Codec {
    /// Whether it works here. Graphics cards and drivers differ in what they can encode, and some only say so at the
    /// first picture.
    fn ready(&self) -> Result<(), String> {
        let (pipeline, output) = open("videotestsrc num-buffers=1 ! video/x-raw,format=BGRx,width=1280,height=720,framerate=60/1 ! identity name=source", self)?;
        let started = pipeline.set_state(gst::State::Playing).map_err(|error| error.to_string());
        let picture = started.and_then(|_| output.try_pull_sample(gst::ClockTime::from_seconds(3)).ok_or("it gave no picture".into()));
        let result = picture.map(drop).map_err(|error| problem_of(&pipeline, Duration::ZERO).unwrap_or(error));
        let _ = pipeline.set_state(gst::State::Null);
        result
    }

    /// The element with its settings, as a pipeline's text wants it.
    fn text(&self) -> String {
        let bitrate = (BITRATE / self.unit).to_string();
        let known = gst::ElementFactory::make(self.name).build().ok();
        let settings = self.settings.iter().copied().chain([("bitrate", bitrate.as_str())]);
        let settings = settings.filter(|(name, _)| known.as_ref().is_some_and(|element| element.has_property(name)));
        settings.fold(self.name.to_string(), |text, (name, value)| format!("{text} {name}={value}"))
    }
}

/// Everything between the captured pictures and the phone.
fn open(source: &str, encoder: &Codec) -> Result<(gst::Pipeline, AppSink), String> {
    // A window that changes its shape is fitted into the size it began with.
    let text = format!(
        "{source} ! videorate skip-to-first=true drop-only=true max-rate={FPS} ! queue max-size-buffers=2 max-size-bytes=0 max-size-time=0 leaky=downstream \
         ! videoconvertscale add-borders=true n-threads=4 ! capsfilter name=size caps=video/x-raw \
         ! {} ! video/x-h264,profile=constrained-baseline ! h264parse config-interval=-1 \
         ! appsink name=out sync=false max-buffers={FPS} caps=video/x-h264,stream-format=byte-stream,alignment=au",
        encoder.text()
    );
    let pipeline = gst::parse::launch(&text).map_err(|error| error.to_string())?.downcast::<gst::Pipeline>().map_err(|_| "not a pipeline")?;
    let output = pipeline.by_name("out").and_then(|out| out.downcast::<AppSink>().ok()).ok_or("no output")?;
    let size = pipeline.by_name("size").ok_or("no size")?;
    let first = pipeline.by_name("source").and_then(|source| source.static_pad("src")).ok_or("no source")?;
    let known = Mutex::new(false);
    first.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
        if let Some(gst::EventView::Caps(caps)) = info.event().map(|event| event.view()) {
            let shape = caps.caps().structure(0).and_then(|shape| Some((shape.get::<i32>("width").ok()?, shape.get::<i32>("height").ok()?)));
            let mut known = known.lock().unwrap();
            if let (Some((width, height)), false) = (shape, *known) {
                let (width, height) = encode_size(width.max(2) as u32, height.max(2) as u32);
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
    Ok((pipeline, output))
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
            let (pipeline, output) = open(&source, encoder).unwrap();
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
}
