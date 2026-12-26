//! One connection to a phone: the signaling WebSocket and the WebRTC session behind it, driven by str0m.
//!
//! Signaling is JSON in encrypted frames, after both proved that they know the saved key or the PIN (`lumen_link::greet`). What
//! each says is in `signal.rs` on the phone.
//!
//! A phone on another network says the same inside the remote link (`ScreenLine`), which has proven who this PC is.
//!
//! The phone makes the offer: video and sound it sends, a video slot it receives this PC's screen on, and the
//! "control" data channel.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_link::door::{Heard, Way};
use lumen_link::greet::{introduce, Private, Proof, Trouble};
use lumen_link::secure::codes;
use lumen_link::{Channel, LinkError};
use serde_json::{json, Value};
use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Direction, KeyframeRequestKind, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event as RtcEvent, IceConnectionState, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

use crate::sync::link::ScreenLine;

/// How long a phone that is off the network may take to answer before we give up and try again.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Larger control messages are never needed; anything bigger is not from Lumen.
const MAX_CONTROL_BYTES: usize = 16 * 1024;
/// A path that stops answering for this long is given up and the connection starts over.
const DISCONNECT_GRACE: Duration = Duration::from_secs(4);

/// How the phone is reached.
pub enum Route {
    /// At this address on the local network.
    Here(String),
    /// On another network, over the remote link.
    Away(ScreenLine),
}

/// Who this PC is to the phone.
pub struct Visit {
    /// The phone it means to reach.
    pub phone_id: String,
    pub proof: Proof,
    /// Ask the phone to save this PC, by its name and its ID.
    pub remember: Option<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct Welcome {
    pub device: String,
    pub id: String,
    pub codec: String,
    pub sound: bool,
    /// Whether the phone already knows this PC; `None` from phones too old to save PCs.
    pub saved: Option<bool>,
    /// A new key from the phone, for a PC that came with the PIN and asked to be saved.
    pub key: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub bytes: u64,
    pub packets: u64,
    pub loss: Option<f32>,
    pub rtt: Option<Duration>,
    pub nacks: u64,
    pub plis: u64,
    pub path: Path,
}

/// The way the picture takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Path {
    #[default]
    Local,
    /// Over the internet, straight from the phone.
    Direct,
    /// Over the internet, through the server.
    Relayed,
}

pub enum Event {
    Welcome(Welcome),
    /// The phone turned the PC away, or can't connect safely.
    Refused(Refusal),
    /// The picture and sound path is up.
    Connected,
    /// The path stopped answering; it may come back by itself.
    Disconnected,
    /// The phone sends sound.
    Sound,
    /// Whether the phone may be controlled: `on`, `off` or `setup`; `None` once the channel closes.
    Control(Option<String>),
    /// The phone could not use typed text: `no_field` or `password`.
    Notice(String),
    /// The phone stopped showing this PC's screen.
    PresentStopped,
    /// This PC's screen can be sent to the phone.
    PresentReady,
    /// The phone lost part of this PC's picture and needs a key frame.
    PresentKeyframe,
    Stats(Stats),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    BadPin,
    /// Too many wrong PINs: none is taken for this long.
    Locked(Duration),
    /// The phone does not know this PC, or forgot it.
    Unknown,
    /// The phone's Lumen is from before viewers were encrypted.
    PhoneOutdated,
    /// This Lumen is too old for the phone's.
    PcOutdated,
    /// Someone else answers at the phone's address.
    Impostor,
    /// As many watch as can.
    Busy,
    /// Nothing is shared now, or something passing.
    NotNow,
}

/// Why a session ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// Closed by us.
    Closed,
    /// The phone stopped sharing.
    Stopped,
    /// The phone refused the PC (see [`Event::Refused`]).
    Refused,
    /// Someone watches on the phone's own network, which comes first.
    InUse,
    /// The connection could not be made, or broke.
    Lost { welcomed: bool },
}

pub enum Command {
    Keyframe,
    /// A JSON message for the phone's control channel. `droppable` messages may be skipped when the link is slow.
    Control { text: String, droppable: bool },
    Present { on: bool, source: Option<String> },
    /// One encoded picture of this PC (H.264, Annex B) and its time on a 90 kHz clock.
    PresentFrame { data: Arc<[u8]>, rtp_time: u64 },
    Close,
}

#[derive(Clone)]
pub struct VideoFrame {
    pub data: Arc<[u8]>,
    pub time_100ns: i64,
    pub keyframe: bool,
    pub contiguous: bool,
    pub arrived: Instant,
}

#[derive(Clone)]
pub struct AudioPacket {
    pub data: Arc<[u8]>,
    pub time_100ns: i64,
}

pub trait Media: Send + Sync {
    fn video(&self, frame: VideoFrame);
    fn audio(&self, packet: AudioPacket);
}

pub async fn run(
    route: Route,
    visit: Visit,
    media: Arc<dyn Media>,
    events: impl Fn(Event) + Send + 'static,
    mut commands: mpsc::UnboundedReceiver<Command>,
) -> End {
    let mut welcomed = false;
    let place = match &route {
        Route::Here(address) => address.clone(),
        Route::Away(_) => "the phone away from here".into(),
    };
    match session(route, visit, media, &events, &mut commands, &mut welcomed).await {
        Ok(end) => end,
        Err(error) => {
            log::info!("Connection to {place} ended: {error}");
            End::Lost { welcomed }
        }
    }
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// What the phone says and hears.
enum Line {
    /// On this network, encrypted.
    Socket(Box<Private<Socket>>),
    Link(ScreenLine),
}

impl Line {
    /// What the phone said: `Ok(None)` for nothing to act on, an error once it is gone.
    async fn next(&mut self) -> Result<Option<Value>, String> {
        match self {
            Line::Socket(line) => line.hear().await,
            Line::Link(line) => line.next().await.map(Some).ok_or_else(|| "the remote link ended".into()),
        }
    }

    async fn send(&mut self, message: Value) -> Result<(), String> {
        match self {
            Line::Socket(line) => line.say(&message).await,
            Line::Link(line) => line.send(message).then_some(()).ok_or_else(|| "the remote link ended".into()),
        }
    }

    async fn close(&mut self) {
        if let Line::Socket(line) = self {
            line.close().await;
        }
    }
}

async fn session(
    route: Route,
    visit: Visit,
    media: Arc<dyn Media>,
    events: &(impl Fn(Event) + Send),
    commands: &mut mpsc::UnboundedReceiver<Command>,
    welcomed: &mut bool,
) -> Result<End, String> {
    let (mut line, hello, phone_ip) = match route {
        Route::Here(address) => {
            let url = format!("ws://{address}{}", lumen_link::SCREEN_PATH);
            let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(&url))
                .await
                .map_err(|_| "the phone did not answer".to_string())?
                .map_err(|error| error.to_string())?;
            let phone_ip = ws_peer_ip(&ws);
            let greeting = tokio::time::timeout(CONNECT_TIMEOUT, introduce(&mut ws, Channel::Screen, &visit.phone_id, &visit.proof)).await;
            let session = match greeting.map_err(|_| "the phone did not finish the handshake".to_string())? {
                Ok(session) => session,
                Err(Trouble::Broken(error)) => return Err(error),
                Err(Trouble::Turned(error)) => {
                    events(Event::Refused(refusal(&error)));
                    return Ok(End::Refused);
                }
            };
            let hello = match visit.remember {
                Some((name, pc)) => json!({ "type": "hello", "remember": true, "name": name, "pc": pc }),
                None => json!({ "type": "hello" }),
            };
            (Line::Socket(Box::new(Private::new(ws, session))), hello, phone_ip)
        }
        // The link has proven who this PC is.
        Route::Away(line) => (Line::Link(line), json!({ "type": "hello" }), None),
    };
    line.send(hello).await?;

    // Only the welcome or an error comes first.
    let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
    loop {
        let message = tokio::time::timeout_at(deadline, line.next())
            .await
            .map_err(|_| "no welcome from the phone".to_string())?;
        let Some(message) = message? else { continue };
        match message["type"].as_str() {
            Some("welcome") => {
                *welcomed = true;
                events(Event::Welcome(Welcome {
                    device: text(&message["device"]),
                    id: text(&message["id"]),
                    codec: text(&message["codec"]),
                    sound: message["sound"].as_bool().unwrap_or(false),
                    saved: message["saved"].as_bool(),
                    key: message["key"].as_str().map(str::to_string),
                }));
                break;
            }
            Some("error") if message["code"] == "in_use" => return Ok(End::InUse),
            Some("error") => {
                events(Event::Refused(turned_away(&message)));
                return Ok(End::Refused);
            }
            Some("bye") => return Ok(bye_end(&message)),
            _ => {}
        }
    }

    let mut peer = match &line {
        Line::Socket(_) => Peer::new(Place::Here(phone_ip)).await?,
        Line::Link(line) => Peer::new(Place::Away(&line.door)).await?,
    };
    let mut stop_reason: Option<End> = None;
    loop {
        // Drain str0m completely before waiting on anything (its single-mutation rule).
        let timeout = peer.drive(events, &media)?;
        for news in peer.news() {
            line.send(news).await?;
        }
        if let Some(end) = peer.ended.take() {
            let _ = line.send(json!({ "type": "bye" })).await;
            return Ok(end);
        }
        let wait = timeout.saturating_duration_since(Instant::now());
        tokio::select! {
            packet = peer.packets.recv() => {
                let Some(packet) = packet else { return Err("network closed".into()) };
                peer.receive(packet);
            }
            message = line.next() => {
                let message = match message {
                    Ok(Some(message)) => message,
                    Ok(None) => continue,
                    // The socket closed: the phone left, or stopped sharing.
                    Err(_) => return Ok(stop_reason.unwrap_or(End::Lost { welcomed: true })),
                };
                match message["type"].as_str() {
                    Some("offer") => peer.accept_offer(&mut line, &message).await?,
                    Some("ice") => peer.add_candidate(&message),
                    Some("present") if message["on"].as_bool() == Some(false) => events(Event::PresentStopped),
                    // The remote link stays when the phone ends the screen. A socket closes next.
                    Some("bye") if matches!(line, Line::Link(_)) => return Ok(bye_end(&message)),
                    Some("bye") => stop_reason = Some(bye_end(&message)),
                    Some("error") => {
                        events(Event::Refused(turned_away(&message)));
                        return Ok(End::Refused);
                    }
                    _ => {}
                }
            }
            command = commands.recv() => match command {
                None | Some(Command::Close) => {
                    let _ = line.send(json!({ "type": "bye" })).await;
                    line.close().await;
                    return Ok(End::Closed);
                }
                Some(Command::Keyframe) => peer.request_keyframe(),
                Some(Command::Control { text, droppable }) => peer.send_control(&text, droppable),
                Some(Command::Present { on, source }) => {
                    let mut message = json!({ "type": "present", "on": on });
                    if let Some(source) = source {
                        message["source"] = Value::String(source);
                    }
                    line.send(message).await?;
                }
                Some(Command::PresentFrame { data, rtp_time }) => peer.send_present(data, rtp_time),
            },
            _ = tokio::time::sleep(wait) => {
                if let Err(error) = peer.rtc.handle_input(Input::Timeout(Instant::now())) {
                    return Err(format!("WebRTC stopped: {error}"));
                }
            }
        }
    }
}

/// What the handshake ended with.
fn refusal(error: &LinkError) -> Refusal {
    match error {
        LinkError::Locked(wait) => Refusal::Locked(Duration::from_millis(*wait)),
        LinkError::Outdated => Refusal::PhoneOutdated,
        LinkError::Impostor => Refusal::Impostor,
        LinkError::Refused(code) => match code.as_str() {
            codes::BAD_PIN => Refusal::BadPin,
            codes::UNKNOWN_PC | codes::BAD_PROOF => Refusal::Unknown,
            codes::VERSION => Refusal::PcOutdated,
            _ => Refusal::NotNow,
        },
        _ => Refusal::NotNow,
    }
}

/// What the phone said in private, once it knew who this PC is.
fn turned_away(message: &Value) -> Refusal {
    if message["code"] == "busy" { Refusal::Busy } else { Refusal::NotNow }
}

/// Where the phone is.
enum Place<'a> {
    /// On this network, at this address.
    Here(Option<IpAddr>),
    Away(&'a (String, lumen_link::door::Door)),
}

/// Asks for a whole picture until one comes. Nothing can be shown without one, and the first one, a request or its
/// answer may get lost.
#[derive(Default)]
struct Whole {
    /// When to ask again, and how long the wait before it is.
    ask: Option<(Instant, Duration)>,
}

impl Whole {
    fn wanted(&mut self, now: Instant) {
        let wait = Duration::from_secs(1);
        self.ask.get_or_insert((now + wait, wait));
    }

    fn came(&mut self) {
        self.ask = None;
    }

    /// Whether to ask now. The waits grow: on a slow network a whole picture takes a while, and more of them would only
    /// hold it up.
    fn due(&mut self, now: Instant) -> bool {
        let Some((at, wait)) = self.ask.as_mut().filter(|(at, _)| now >= *at) else { return false };
        *wait = (*wait * 2).min(Duration::from_secs(8));
        *at = now + *wait;
        true
    }
}

struct Peer {
    rtc: Rtc,
    sockets: Vec<(SocketAddr, Arc<UdpSocket>)>,
    packets: mpsc::Receiver<(Vec<u8>, SocketAddr, SocketAddr)>,
    video: Option<Mid>,
    sound: Option<Mid>,
    present: Option<Mid>,
    present_mid: Option<String>,
    /// The payload type the phone takes this PC's picture in.
    present_pt: Option<Pt>,
    control: Option<ChannelId>,
    candidates_sent: bool,
    ended: Option<End>,
    disconnected_since: Option<Instant>,
    connected: bool,
    whole: Whole,
    /// The way through the server, for a phone on another network.
    way: Option<Way>,
    /// Ways to reach this PC that the phone hasn't been told yet, as ICE candidates.
    news: Vec<Candidate>,
    path: Path,
}

impl Peer {
    async fn new(place: Place<'_>) -> Result<Peer, String> {
        let mut rtc = Rtc::builder()
            .clear_codecs()
            .enable_h264(true)
            .enable_opus(true, false)
            .set_stats_interval(Some(Duration::from_secs(1)))
            .build(Instant::now());

        let (sender, packets) = mpsc::channel(4096);
        let mut sockets = Vec::new();
        let (mut way, mut open) = (None, Vec::new());
        match place {
            Place::Here(phone) => {
                for ip in local_addresses(phone) {
                    open.extend(lumen_link::udp::bind(SocketAddr::new(ip, 0)).await);
                }
            }
            Place::Away((server, door)) => {
                let (found, socket) = Way::open(server, door).await.map_err(|error| format!("no way to the server: {error}"))?;
                way = Some(found);
                open.push(socket);
            }
        }
        for socket in open {
            let Ok(local) = socket.local_addr() else { continue };
            let Ok(candidate) = Candidate::host(local, "udp") else { continue };
            if rtc.add_local_candidate(candidate).is_none() {
                continue;
            }
            let socket = Arc::new(socket);
            sockets.push((local, Arc::clone(&socket)));
            let sender = sender.clone();
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 2048];
                loop {
                    let received = tokio::select! {
                        received = socket.recv_from(&mut buffer) => received,
                        // The session is over: the socket goes too.
                        _ = sender.closed() => return,
                    };
                    match received {
                        Ok((size, source)) => {
                            let _ = sender.send((buffer[..size].to_vec(), source, local)).await;
                        }
                        // Windows reports packets that didn't arrive this way. The next ones may.
                        Err(error) => {
                            log::debug!("Receiving: {error}");
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    }
                }
            });
        }
        if sockets.is_empty() {
            return Err("this PC has no network address".into());
        }
        Ok(Peer {
            rtc,
            sockets,
            packets,
            video: None,
            sound: None,
            present: None,
            present_mid: None,
            present_pt: None,
            control: None,
            candidates_sent: false,
            ended: None,
            disconnected_since: None,
            connected: false,
            whole: Whole::default(),
            path: if way.is_some() { Path::Direct } else { Path::Local },
            way,
            news: Vec::new(),
        })
    }

    fn receive(&mut self, (data, source, destination): (Vec<u8>, SocketAddr, SocketAddr)) {
        if let Some(way) = self.way.as_mut().filter(|way| way.relay == source) {
            match way.take(&data, Instant::now()) {
                Heard::Media => {}
                Heard::Open { address: Some(address) } if address != destination => {
                    if let Ok(candidate) = Candidate::server_reflexive(address, destination, "udp") {
                        self.news.extend(self.rtc.add_local_candidate(candidate).cloned());
                    }
                    return;
                }
                Heard::Open { .. } | Heard::Nothing => return,
            }
        }
        // Connectivity checks go both ways; only pictures and sound say which one is used.
        if let (Some(way), Some(128..=191)) = (&self.way, data.first()) {
            self.path = if source == way.relay { Path::Relayed } else { Path::Direct };
        }
        let Ok(contents) = data.as_slice().try_into() else { return };
        let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination, contents });
        if let Err(error) = self.rtc.handle_input(input) {
            log::debug!("Packet ignored: {error}");
        }
    }

    /// What the phone should know by now: ICE candidates for its signaling.
    fn news(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.news).iter().map(|candidate| ice(candidate, "0")).collect()
    }

    async fn accept_offer(&mut self, line: &mut Line, message: &Value) -> Result<(), String> {
        let sdp = message["sdp"].as_str().ok_or("offer without sdp")?;
        self.present_mid = message["presentMid"].as_str().map(str::to_string);
        let offer = SdpOffer::from_sdp_string(sdp).map_err(|error| format!("bad offer: {error}"))?;
        let answer = self.rtc.sdp_api().accept_offer(offer).map_err(|error| format!("offer refused: {error}"))?;
        let sdp = with_stereo_sound(&answer.to_sdp_string());
        log::debug!("Answer:\n{sdp}");
        line.send(json!({ "type": "answer", "sdp": sdp })).await?;
        if !self.candidates_sent {
            self.candidates_sent = true;
            // The answer lists them too; also sent as trickle candidates.
            let mid = first_mid(&sdp).unwrap_or_else(|| "0".into());
            for (local, _) in &self.sockets {
                if let Ok(candidate) = Candidate::host(*local, "udp") {
                    line.send(ice(&candidate, &mid)).await?;
                }
            }
        }
        Ok(())
    }

    fn add_candidate(&mut self, message: &Value) {
        let Some(line) = message["candidate"].as_str() else { return };
        let line = line.strip_prefix("a=").unwrap_or(line);
        match Candidate::from_sdp_string(line) {
            Ok(candidate) if candidate.proto() == Protocol::Udp => self.rtc.add_remote_candidate(candidate),
            Ok(_) => {}
            Err(error) => log::debug!("Candidate ignored ({error}): {line}"),
        }
    }

    fn request_keyframe(&mut self) {
        self.whole.wanted(Instant::now());
        let Some(mid) = self.video else { return };
        if let Some(mut writer) = self.rtc.writer(mid) {
            if let Err(error) = writer.request_keyframe(None, KeyframeRequestKind::Pli) {
                log::debug!("Key frame request failed: {error}");
            }
        }
    }

    fn send_present(&mut self, data: Arc<[u8]>, rtp_time: u64) {
        let Some(mid) = self.present else { return };
        let Some(writer) = self.rtc.writer(mid) else { return };
        let pt = match self.present_pt {
            Some(pt) => pt,
            None => {
                // Packetization mode 1 splits big pictures over many packets; constrained baseline first.
                let mut choices: Vec<_> = writer
                    .payload_params()
                    .filter(|params| params.spec().codec == Codec::H264)
                    .map(|params| {
                        let format = params.spec().format;
                        let mode = format.packetization_mode == Some(1);
                        let profile = format.profile_level_id.map(|id| id >> 8);
                        let rank = match profile {
                            Some(0x42e0) => 0,
                            Some(0x4200) | Some(0x4d00) | Some(0x6400) => 1,
                            _ => 2,
                        };
                        (!mode, rank, params.pt())
                    })
                    .collect();
                choices.sort();
                let Some(&(_, _, pt)) = choices.first() else {
                    log::warn!("The phone takes no H.264 for this PC's picture");
                    return;
                };
                self.present_pt = Some(pt);
                pt
            }
        };
        if let Err(error) = writer.write(pt, Instant::now(), MediaTime::from_90khz(rtp_time), data) {
            log::debug!("Picture for the phone lost: {error}");
        }
    }

    fn send_control(&mut self, text: &str, droppable: bool) {
        let Some(id) = self.control else { return };
        if let Some(mut channel) = self.rtc.channel(id) {
            if droppable && channel.buffered_amount() > 64 * 1024 {
                return;
            }
            if let Err(error) = channel.write(false, text.as_bytes()) {
                log::debug!("Control message lost: {error}");
            }
        }
    }

    /// Runs str0m until it has nothing more to do and returns when it next wants the time.
    fn drive(&mut self, events: &(impl Fn(Event) + Send), media: &Arc<dyn Media>) -> Result<Instant, String> {
        if let (Some(way), Some((local, socket))) = (&mut self.way, self.sockets.first()) {
            let now = Instant::now();
            if let Some(knock) = way.due(now) {
                let _ = socket.try_send_to(&knock, way.relay);
            }
            if way.falls_back(self.connected, now) {
                self.news.extend(Candidate::relayed(way.relay, *local, "udp"));
            }
        }
        if self.whole.due(Instant::now()) {
            self.request_keyframe();
        }
        loop {
            match self.rtc.poll_output().map_err(|error| format!("WebRTC failed: {error}"))? {
                Output::Timeout(at) => {
                    if self.disconnected_since.is_some_and(|since| since.elapsed() > DISCONNECT_GRACE) {
                        self.ended = Some(End::Lost { welcomed: true });
                    }
                    let at = self.whole.ask.map_or(at, |(ask, _)| at.min(ask));
                    return Ok(self.way.as_ref().map_or(at, |way| at.min(way.wake())));
                }
                Output::Transmit(transmit) => {
                    if let Some((_, socket)) = self.sockets.iter().find(|(local, _)| *local == transmit.source) {
                        let _ = socket.try_send_to(&transmit.contents, transmit.destination);
                    }
                }
                Output::Event(event) => self.on_event(event, events, media),
            }
        }
    }

    fn on_event(&mut self, event: RtcEvent, events: &(impl Fn(Event) + Send), media: &Arc<dyn Media>) {
        match event {
            RtcEvent::Connected => {
                self.connected = true;
                self.whole.wanted(Instant::now());
                events(Event::Connected);
            }
            RtcEvent::IceConnectionStateChange(state) => match state {
                IceConnectionState::Disconnected => {
                    self.disconnected_since.get_or_insert_with(Instant::now);
                    events(Event::Disconnected);
                }
                IceConnectionState::Connected | IceConnectionState::Completed => {
                    if self.disconnected_since.take().is_some() {
                        events(Event::Connected);
                    }
                }
                _ => {}
            },
            RtcEvent::MediaAdded(added) => match (added.kind, added.direction) {
                (MediaKind::Video, Direction::RecvOnly | Direction::SendRecv) if self.video.is_none() => {
                    self.video = Some(added.mid)
                }
                (MediaKind::Audio, Direction::RecvOnly | Direction::SendRecv) if self.sound.is_none() => {
                    self.sound = Some(added.mid);
                    events(Event::Sound);
                }
                (MediaKind::Video, Direction::SendOnly) => {
                    let wanted = self.present_mid.as_deref().is_none_or(|mid| mid == added.mid.to_string());
                    if wanted {
                        self.present = Some(added.mid);
                        // This PC's screen costs far more than the phone's: only on the local network.
                        if self.way.is_none() {
                            events(Event::PresentReady);
                        }
                    }
                }
                _ => {}
            },
            RtcEvent::KeyframeRequest(request) if Some(request.mid) == self.present => events(Event::PresentKeyframe),
            RtcEvent::MediaData(data) => {
                let time_100ns = (data.time.as_seconds() * 10_000_000.0) as i64;
                if Some(data.mid) == self.video {
                    let keyframe = data.is_keyframe();
                    if keyframe {
                        self.whole.came();
                    }
                    media.video(VideoFrame {
                        data: data.data,
                        time_100ns,
                        keyframe,
                        contiguous: data.contiguous,
                        arrived: data.network_time,
                    });
                } else if Some(data.mid) == self.sound {
                    media.audio(AudioPacket { data: data.data, time_100ns });
                }
            }
            RtcEvent::ChannelOpen(id, label) => {
                if label == "control" {
                    self.control = Some(id);
                }
            }
            RtcEvent::ChannelData(data) => {
                if Some(data.id) != self.control || data.binary || data.data.len() > MAX_CONTROL_BYTES {
                    return;
                }
                let Ok(message) = serde_json::from_slice::<Value>(&data.data) else { return };
                match message["type"].as_str() {
                    Some("control") => {
                        if let Some(state @ ("on" | "off" | "setup")) = message["state"].as_str() {
                            events(Event::Control(Some(state.to_string())));
                        }
                    }
                    Some("notice") => events(Event::Notice(text(&message["code"]))),
                    _ => {}
                }
            }
            RtcEvent::ChannelClose(id) => {
                if Some(id) == self.control {
                    self.control = None;
                    events(Event::Control(None));
                }
            }
            RtcEvent::MediaIngressStats(stats) if Some(stats.mid) == self.video => {
                events(Event::Stats(Stats {
                    bytes: stats.bytes,
                    packets: stats.packets,
                    loss: stats.loss,
                    rtt: stats.rtt,
                    nacks: stats.nacks,
                    plis: stats.plis,
                    path: self.path,
                }));
            }
            _ => {}
        }
    }
}

fn bye_end(message: &Value) -> End {
    match message["reason"].as_str() {
        Some("stopped") => End::Stopped,
        Some("in_use") => End::InUse,
        _ => End::Lost { welcomed: true },
    }
}

fn ice(candidate: &Candidate, mid: &str) -> Value {
    let line = candidate.to_sdp_string();
    let line = line.trim().strip_prefix("a=").unwrap_or(line.trim());
    json!({ "type": "ice", "candidate": line, "sdpMid": mid, "sdpMLineIndex": 0 })
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn ws_peer_ip(ws: &Socket) -> Option<IpAddr> {
    match ws.get_ref() {
        tokio_tungstenite::MaybeTlsStream::Plain(stream) => stream.peer_addr().ok().map(|address| address.ip()),
        _ => None,
    }
}

/// This PC's addresses to offer the phone: IPv4 ones that are up, loopback only when the phone is on this PC.
fn local_addresses(phone: Option<IpAddr>) -> Vec<IpAddr> {
    let loopback = phone.is_some_and(|ip| ip.is_loopback());
    let mut addresses: Vec<IpAddr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|interface| interface.ip())
        .filter(|ip| match ip {
            IpAddr::V4(v4) => !v4.is_link_local() && !v4.is_unspecified() && (loopback || !v4.is_loopback()),
            IpAddr::V6(_) => false,
        })
        .collect();
    addresses.sort();
    addresses.dedup();
    addresses
}

fn first_mid(sdp: &str) -> Option<String> {
    sdp.lines().find_map(|line| line.strip_prefix("a=mid:")).map(|mid| mid.trim().to_string())
}

/// Asks the phone for stereo Opus at a bitrate fit for music: these parameters tell the sender what we can play.
fn with_stereo_sound(sdp: &str) -> String {
    let Some(payload) = sdp.lines().find_map(|line| {
        let rest = line.strip_prefix("a=rtpmap:")?;
        let (pt, codec) = rest.split_once(' ')?;
        codec.to_ascii_lowercase().starts_with("opus/48000/2").then(|| pt.to_string())
    }) else {
        return sdp.to_string();
    };
    const WANTED: [&str; 3] = ["stereo=1", "sprop-stereo=1", "maxaveragebitrate=128000"];
    let prefix = format!("a=fmtp:{payload} ");
    let mut replaced = false;
    let mut lines: Vec<String> = sdp
        .split("\r\n")
        .map(|line| match line.strip_prefix(&prefix) {
            Some(fmtp) => {
                replaced = true;
                let mut parts: Vec<&str> = fmtp
                    .split(';')
                    .map(str::trim)
                    .filter(|part| {
                        let key = part.split('=').next().unwrap_or("").to_ascii_lowercase();
                        !part.is_empty() && !matches!(key.as_str(), "stereo" | "sprop-stereo" | "maxaveragebitrate")
                    })
                    .collect();
                parts.extend(WANTED);
                format!("{prefix}{}", parts.join(";"))
            }
            None => line.to_string(),
        })
        .collect();
    if !replaced {
        let rtpmap = format!("a=rtpmap:{payload} ");
        if let Some(index) = lines.iter().position(|line| line.starts_with(&rtpmap)) {
            lines.insert(index + 1, format!("{prefix}{}", WANTED.join(";")));
        }
    }
    lines.join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_stereo_sound() {
        let sdp = "v=0\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10;useinbandfec=1;stereo=0\r\n";
        let out = with_stereo_sound(sdp);
        assert!(out.contains(
            "a=fmtp:111 minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=128000\r\n"
        ));
    }

    #[test]
    fn adds_missing_opus_parameters() {
        let sdp = "v=0\r\na=rtpmap:111 opus/48000/2\r\na=mid:1\r\n";
        let out = with_stereo_sound(sdp);
        assert!(out.contains(
            "a=rtpmap:111 opus/48000/2\r\na=fmtp:111 stereo=1;sprop-stereo=1;maxaveragebitrate=128000\r\n"
        ));
    }

    #[test]
    fn asks_for_a_whole_picture_until_one_comes() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut whole = Whole::default();
        assert!(!whole.due(at(9000)), "not before there is a connection");
        whole.wanted(start);
        let asked: Vec<u64> = (0..300).map(|step| step * 100).filter(|ms| whole.due(at(*ms))).collect();
        assert_eq!(asked, [1000, 3000, 7000, 15000, 23000]);
        whole.wanted(at(24_000));
        assert!(!whole.due(at(25_000)), "asking more often doesn't make it faster");
        whole.came();
        assert!(!whole.due(at(60_000)));
        whole.wanted(at(60_000));
        assert!(whole.due(at(61_000)));
    }
}
