//! Where this PC's sound is captured, always as 7.1 at 48 kHz, through PipeWire: Lumen has a listener of its own there
//! and connects every program's sound to it, channel by channel, except its own. PipeWire mixes what arrives and
//! brings it to one rate. The programs keep playing where they play.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use lumen_kit::sound::{Frame, RATE};
use pipewire as pw;
use pw::keys;
use pw::spa;
use pw::spa::param::audio::{AudioFormat, AudioInfoRaw, MAX_CHANNELS};
use pw::types::ObjectType;

const LISTENER: &str = "lumen-pc-sound";
/// Sound waiting to be read, at most: a second.
const MOST: usize = RATE as usize;

/// The channels of a [`Frame`], in its order, as PipeWire names them and as it numbers them.
const CHANNELS: [(&str, u32); 8] = [
    ("FL", spa::sys::SPA_AUDIO_CHANNEL_FL),
    ("FR", spa::sys::SPA_AUDIO_CHANNEL_FR),
    ("FC", spa::sys::SPA_AUDIO_CHANNEL_FC),
    ("LFE", spa::sys::SPA_AUDIO_CHANNEL_LFE),
    ("RL", spa::sys::SPA_AUDIO_CHANNEL_RL),
    ("RR", spa::sys::SPA_AUDIO_CHANNEL_RR),
    ("SL", spa::sys::SPA_AUDIO_CHANNEL_SL),
    ("SR", spa::sys::SPA_AUDIO_CHANNEL_SR),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Every program but Lumen.
    Programs,
}

/// Decides where to listen. PipeWire hands over every channel of every program, so it is always the same place.
pub struct Watch;

impl Watch {
    pub fn new() -> Result<Watch, String> {
        Ok(Watch)
    }

    pub fn look(&mut self) -> &Source {
        &Source::Programs
    }

    /// By how much to raise what is heard there. The PC's own volume comes later, so there is nothing to make up for.
    pub fn gain(&self) -> f32 {
        1.0
    }

    pub fn give_up(&mut self) {}
}

/// What a capture thread needs before it starts. Nothing on Linux.
pub struct Ready;

impl Ready {
    pub fn new() -> Ready {
        Ready
    }
}

/// Captured sound.
pub enum Frames<'a> {
    Sound(&'a [Frame]),
    #[allow(dead_code)]
    Silence(usize),
}

#[derive(Default)]
struct Heard {
    frames: Vec<Frame>,
    ended: Option<String>,
}

type Queue = Arc<(Mutex<Heard>, Condvar)>;

pub struct Stream {
    queue: Queue,
    stop: pw::channel::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Stream {
    pub fn open(_source: &Source) -> Result<Stream, String> {
        let queue = Queue::default();
        let (stop, stopped) = pw::channel::channel();
        let heard = Arc::clone(&queue);
        let run = move || {
            let ended = listen(&heard, stopped).err().map(|error| error.to_string());
            heard.0.lock().unwrap().ended = Some(ended.unwrap_or_else(|| "it was stopped".into()));
            heard.1.notify_all();
        };
        let thread = std::thread::Builder::new().name("lumen-pipewire".into()).spawn(run).map_err(|error| error.to_string())?;
        Ok(Stream { queue, stop, thread: Some(thread) })
    }

    /// Waits until there is sound to read, or a moment has passed: nothing may play, and someone has to look
    /// whether anyone still listens.
    pub fn wait(&self) {
        let heard = self.queue.0.lock().unwrap();
        if heard.frames.is_empty() && heard.ended.is_none() {
            drop(self.queue.1.wait_timeout(heard, Duration::from_millis(50)));
        }
    }

    /// Hands what was captured to `take`. None when there is none left.
    pub fn read(&self, take: impl FnOnce(Frames)) -> Result<Option<()>, String> {
        let mut heard = self.queue.0.lock().unwrap();
        if let Some(ended) = &heard.ended {
            return Err(ended.clone());
        }
        let frames = std::mem::take(&mut heard.frames);
        drop(heard);
        if frames.is_empty() {
            return Ok(None);
        }
        take(Frames::Sound(&frames));
        Ok(Some(()))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A place where sound goes in or out of a program.
struct Port {
    node: u32,
    channel: String,
}

/// What PipeWire has now, as far as it matters here.
#[derive(Default)]
struct Graph {
    /// Programs that play.
    programs: Vec<u32>,
    outputs: HashMap<u32, Port>,
    /// Lumen's listener, and its inputs.
    listener: Option<u32>,
    inputs: HashMap<u32, Port>,
    /// Which output is connected to which input. A connection lives as long as this.
    links: HashMap<(u32, u32), pw::link::Link>,
}

impl Graph {
    /// The connections that are missing: output and input, each with whose it is.
    fn missing(&self) -> Vec<[u32; 4]> {
        let Some(listener) = self.listener else { return Vec::new() };
        let mut missing = Vec::new();
        for (output, port) in self.outputs.iter().filter(|(_, port)| self.programs.contains(&port.node)) {
            for (input, wanted) in self.inputs.iter().filter(|(_, wanted)| wanted.node == listener) {
                if goes_to(&port.channel, &wanted.channel) && !self.links.contains_key(&(*output, *input)) {
                    missing.push([port.node, *output, listener, *input]);
                }
            }
        }
        missing
    }

    fn remove(&mut self, id: u32) {
        self.programs.retain(|program| *program != id);
        self.outputs.remove(&id);
        self.inputs.remove(&id);
        self.links.retain(|(output, input), _| *output != id && *input != id);
        if self.listener == Some(id) {
            self.listener = None;
        }
    }
}

/// Whether a program's channel belongs in this one of the listener's. One channel alone is heard on both sides. What
/// 7.1 has no loudspeaker for, such as those above the listener in 7.1.4, goes to the one nearest to it.
fn goes_to(channel: &str, input: &str) -> bool {
    match channel {
        "MONO" | "" | "UNK" => matches!(input, "FL" | "FR"),
        "AUX0" | "FLC" | "FLW" | "FLH" | "TFL" | "TFLC" | "BLC" => input == "FL",
        "AUX1" | "FRC" | "FRW" | "FRH" | "TFR" | "TFRC" | "BRC" => input == "FR",
        "FCH" | "TFC" | "TC" | "BC" => input == "FC",
        "LFE2" | "LLFE" | "RLFE" => input == "LFE",
        "RLC" | "TRL" => input == "RL",
        "RRC" | "TRR" => input == "RR",
        "TSL" => input == "SL",
        "TSR" => input == "SR",
        // One loudspeaker behind the listener.
        "RC" | "TRC" => matches!(input, "RL" | "RR"),
        channel => channel == input,
    }
}

/// Whether a node is Lumen playing a phone's sound: cpal names its connection like this.
fn is_own(name: Option<&str>) -> bool {
    name.is_some_and(|name| name == format!("cpal-pulseaudio-{}", std::process::id()))
}

/// Captures until told to stop.
fn listen(queue: &Queue, stopped: pw::channel::Receiver<()>) -> Result<(), Box<dyn std::error::Error>> {
    pw::init();
    let main = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;
    let problem: Rc<RefCell<Option<String>>> = Rc::default();

    let _stop = {
        let end = main.clone();
        stopped.attach(main.loop_(), move |()| end.quit())
    };
    let _core = {
        let (main, problem) = (main.clone(), Rc::clone(&problem));
        core.add_listener_local()
            .error(move |id, _, code, message| {
                // Errors about one program that just went away do not matter; losing PipeWire does.
                if id == pw::core::PW_ID_CORE && code == -libc::EPIPE {
                    *problem.borrow_mut() = Some(format!("PipeWire: {message}"));
                    main.quit();
                }
            })
            .register()
    };

    let graph: Rc<RefCell<Graph>> = Rc::default();
    let _registry = {
        let (found, gone) = (Rc::clone(&graph), Rc::clone(&graph));
        let core = core.clone();
        registry
            .add_listener_local()
            .global(move |global| {
                let Some(props) = global.props else { return };
                let mut graph = found.borrow_mut();
                match global.type_ {
                    ObjectType::Node if props.get(&keys::NODE_NAME) == Some(LISTENER) => {
                        if props.get(&keys::APP_NAME).is_none_or(|name| name == own_name()) {
                            graph.listener = Some(global.id);
                        }
                    }
                    ObjectType::Node if props.get(&keys::MEDIA_CLASS) == Some("Stream/Output/Audio") && !is_own(props.get(&keys::APP_NAME)) => graph.programs.push(global.id),
                    ObjectType::Port => {
                        let Some(node) = props.get(&keys::NODE_ID).and_then(|id| id.parse().ok()) else { return };
                        let port = Port { node, channel: props.get(&keys::AUDIO_CHANNEL).unwrap_or_default().to_string() };
                        // Outputs that repeat what a listener hears are not a program's sound.
                        let monitor = props.get(&keys::PORT_MONITOR) == Some("true");
                        match props.get(&keys::PORT_DIRECTION) {
                            Some("out") if !monitor => drop(graph.outputs.insert(global.id, port)),
                            Some("in") => drop(graph.inputs.insert(global.id, port)),
                            _ => return,
                        }
                    }
                    _ => return,
                }
                for [node, output, listener, input] in graph.missing() {
                    let ids = [node, output, listener, input].map(|id| id.to_string());
                    let link = core.create_object::<pw::link::Link>(
                        "link-factory",
                        &pw::properties::properties! {
                            *keys::LINK_OUTPUT_NODE => ids[0].as_str(),
                            *keys::LINK_OUTPUT_PORT => ids[1].as_str(),
                            *keys::LINK_INPUT_NODE => ids[2].as_str(),
                            *keys::LINK_INPUT_PORT => ids[3].as_str(),
                            // The program may stop its output as if no one listened.
                            *keys::LINK_PASSIVE => "true",
                        },
                    );
                    match link {
                        Ok(link) => drop(graph.links.insert((output, input), link)),
                        Err(error) => log::warn!("A program's sound can't be heard: {error}"),
                    }
                }
            })
            .global_remove(move |id| gone.borrow_mut().remove(id))
            .register()
    };

    let stream = pw::stream::StreamBox::new(
        &core,
        LISTENER,
        pw::properties::properties! {
            *keys::MEDIA_TYPE => "Audio",
            *keys::MEDIA_CATEGORY => "Capture",
            *keys::MEDIA_ROLE => "Production",
            *keys::NODE_NAME => LISTENER,
            *keys::NODE_DESCRIPTION => "PhoneDeskSync (this PC's sound for your phone)",
            *keys::APP_NAME => own_name(),
            // Connected here, and to nothing else.
            *keys::NODE_AUTOCONNECT => "false",
            *keys::NODE_LATENCY => format!("960/{RATE}"),
        },
    )?;
    let _stream = {
        let (main, problem, queue) = (main.clone(), Rc::clone(&problem), Arc::clone(queue));
        stream
            .add_local_listener::<()>()
            .state_changed(move |_, _, _, state| {
                if let pw::stream::StreamState::Error(error) = state {
                    *problem.borrow_mut() = Some(error);
                    main.quit();
                }
            })
            .process(move |stream, ()| {
                let Some(mut buffer) = stream.dequeue_buffer() else { return };
                let Some(data) = buffer.datas_mut().first_mut() else { return };
                let (start, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
                let Some(bytes) = data.data().and_then(|bytes| bytes.get(start..start + size)) else { return };
                let mut heard = queue.0.lock().unwrap();
                heard.frames.extend(bytes.chunks_exact(size_of::<Frame>()).map(frame));
                // No one reads: what is old is worth nothing.
                let extra = heard.frames.len().saturating_sub(MOST);
                heard.frames.drain(..extra);
                drop(heard);
                queue.1.notify_all();
            })
            .register()?
    };

    let mut format = AudioInfoRaw::new();
    format.set_format(AudioFormat::F32LE);
    format.set_rate(RATE);
    format.set_channels(CHANNELS.len() as u32);
    let mut position = [0; MAX_CHANNELS];
    for (place, (_, channel)) in position.iter_mut().zip(CHANNELS) {
        *place = channel;
    }
    format.set_position(position);
    let format = spa::pod::Object { type_: spa::sys::SPA_TYPE_OBJECT_Format, id: spa::sys::SPA_PARAM_EnumFormat, properties: format.into() };
    let bytes = spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &spa::pod::Value::Object(format))?.0.into_inner();
    let mut formats = [spa::pod::Pod::from_bytes(&bytes).ok_or("no sound format")?];
    stream.connect(spa::utils::Direction::Input, None, pw::stream::StreamFlags::MAP_BUFFERS, &mut formats)?;

    main.run();
    // The connections go before what they connect.
    graph.borrow_mut().links.clear();
    let problem = problem.borrow_mut().take();
    problem.map_or(Ok(()), |problem| Err(problem.into()))
}

/// Tells this Lumen's listener from another's.
fn own_name() -> String {
    format!("Lumen {}", std::process::id())
}

fn frame(bytes: &[u8]) -> Frame {
    let mut frame = Frame::default();
    for (sample, bytes) in frame.iter_mut().zip(bytes.chunks_exact(4)) {
        *sample = f32::from_le_bytes(bytes.try_into().unwrap());
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    fn port(node: u32, channel: &str) -> Port {
        Port { node, channel: channel.into() }
    }

    #[test]
    fn programs_are_connected_channel_by_channel() {
        let mut graph = Graph { programs: vec![10, 20], ..Graph::default() };
        graph.outputs.extend([(11, port(10, "FL")), (12, port(10, "FR")), (21, port(20, "MONO")), (31, port(30, "FL"))]);
        assert!(graph.missing().is_empty(), "no one listens yet");
        graph.listener = Some(1);
        graph.inputs.extend([(2, port(1, "FL")), (3, port(1, "FR")), (4, port(1, "RL")), (41, port(40, "FL"))]);
        let mut missing = graph.missing();
        missing.sort();
        assert_eq!(missing, [[10, 11, 1, 2], [10, 12, 1, 3], [20, 21, 1, 2], [20, 21, 1, 3]]);
        graph.remove(20);
        assert_eq!(graph.missing().len(), 2);
        graph.remove(1);
        assert!(graph.missing().is_empty());
    }

    #[test]
    fn channels_beyond_seven_one_are_heard_next_to_where_they_belong() {
        let heard = |channel| CHANNELS.iter().map(|(input, _)| *input).filter(|input| goes_to(channel, input)).collect::<Vec<_>>();
        for (channel, _) in CHANNELS {
            assert_eq!(heard(channel), [channel]);
        }
        // 7.1.4, 6.1 and two subwoofers.
        for (channel, wanted) in [("TFL", "FL"), ("TFR", "FR"), ("TRL", "RL"), ("TRR", "RR"), ("TSL", "SL"), ("LFE2", "LFE")] {
            assert_eq!(heard(channel), [wanted]);
        }
        assert_eq!(heard("RC"), ["RL", "RR"]);
        assert_eq!(heard("AUX5"), [""; 0], "a studio output's channels have no known place");
    }

    #[test]
    fn samples_keep_their_places() {
        let bytes: Vec<u8> = (0..8).flat_map(|channel| (channel as f32 / 8.0).to_le_bytes()).collect();
        assert_eq!(frame(&bytes), [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875]);
    }
}
