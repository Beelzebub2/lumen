//! One viewer's WebRTC connection, made with str0m. The phone offers: the screen (H.264, send only), the
//! phone's sound (Opus, send only) when it is shared, a video slot it receives the viewer's screen on (present),
//! and the "control" data channel. Only host candidates on the local network: viewers are on the same Wi-Fi.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Direction, KeyframeRequestKind, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

pub use crate::rate::Rates;
use crate::rate::{Pacer, RateControl};

/// How long a viewer may stay unreachable before it is let go.
const DISCONNECT_GRACE: Duration = Duration::from_secs(10);
/// Control messages bigger than this are ignored.
const MAX_CONTROL_BYTES: usize = 16 * 1024;

/// One encoded picture: an H.264 access unit with start codes (Annex B).
#[derive(Clone, Debug)]
pub struct Frame {
    pub data: Arc<[u8]>,
    pub keyframe: bool,
    /// When the screen showed it, in microseconds of the system's monotonic clock.
    pub time_us: u64,
}

pub type Packet = (Vec<u8>, SocketAddr, SocketAddr);

/// What the connection tells the viewer's session.
pub enum Happening {
    /// Media flows: the viewer needs a key frame to start from.
    Connected,
    /// The viewer lost pictures and asks for a key frame.
    Keyframe,
    /// How fast to encode for this viewer, in bits per second.
    Estimate(u64),
    /// The control channel is open.
    ControlOpen,
    Control(String),
    /// A picture of the viewer's own screen, and whether none before it were lost.
    Picture(Arc<[u8]>, bool),
}

pub struct Peer {
    rtc: Rtc,
    sockets: Vec<(SocketAddr, Arc<UdpSocket>)>,
    pub packets: mpsc::Receiver<Packet>,
    video: Mid,
    sound: Option<Mid>,
    present: Mid,
    control: ChannelId,
    pending: Option<SdpPendingOffer>,
    video_pt: Option<Pt>,
    sound_pt: Option<Pt>,
    connected: bool,
    /// Pictures before the next key frame are useless to the viewer and are not sent.
    needs_keyframe: bool,
    disconnected_since: Option<Instant>,
    pub ended: bool,
    rate: RateControl,
    /// Packets waiting to leave: (from, to, bytes).
    pacer: Pacer<(SocketAddr, SocketAddr, Vec<u8>)>,
}

impl Peer {
    /// Makes the connection and its offer, ready to send to the viewer.
    pub async fn new(addresses: &[IpAddr], sound: bool, rates: Rates) -> Result<(Peer, Value), String> {
        let mut rtc = Rtc::builder()
            .clear_codecs()
            .enable_h264(true)
            .enable_opus(sound, false)
            // No str0m estimator: see rate.rs. Without it str0m sends at once, unpaced.
            .set_stats_interval(Some(Duration::from_secs(1)))
            .build(Instant::now());

        let (sender, packets) = mpsc::channel(4096);
        let mut sockets = Vec::new();
        for ip in addresses {
            let Ok(socket) = UdpSocket::bind(SocketAddr::new(*ip, 0)).await else { continue };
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
                while let Ok((size, source)) = socket.recv_from(&mut buffer).await {
                    if sender.send((buffer[..size].to_vec(), source, local)).await.is_err() {
                        return;
                    }
                }
            });
        }
        if sockets.is_empty() {
            return Err("the phone has no local network address".into());
        }

        let mut api = rtc.sdp_api();
        let video = api.add_media(MediaKind::Video, Direction::SendOnly, Some("lumen".into()), None, None);
        // A stream of its own: in the picture's stream, the browser would hold the picture back to match the
        // sound (300 ms measured on a Galaxy A7), and a mirror needs the picture as early as possible.
        let sound = sound.then(|| api.add_media(MediaKind::Audio, Direction::SendOnly, Some("lumen-sound".into()), None, None));
        let present = api.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
        let control = api.add_channel("control".into());
        let (offer, pending) = api.apply().ok_or("nothing to offer")?;
        let offer = json!({ "type": "offer", "sdp": offer.to_sdp_string(), "presentMid": present.to_string() });
        let peer = Peer {
            rtc,
            sockets,
            packets,
            video,
            sound,
            present,
            control,
            pending: Some(pending),
            video_pt: None,
            sound_pt: None,
            connected: false,
            needs_keyframe: true,
            disconnected_since: None,
            ended: false,
            rate: RateControl::new(rates),
            pacer: Pacer::new(Instant::now()),
        };
        Ok((peer, offer))
    }

    pub fn accept_answer(&mut self, message: &Value) -> Result<(), String> {
        let sdp = message["sdp"].as_str().ok_or("answer without sdp")?;
        let Some(pending) = self.pending.take() else { return Ok(()) };
        let answer = SdpAnswer::from_sdp_string(sdp).map_err(|error| format!("bad answer: {error}"))?;
        self.rtc.sdp_api().accept_answer(pending, answer).map_err(|error| format!("answer refused: {error}"))
    }

    pub fn add_candidate(&mut self, message: &Value) {
        let Some(line) = message["candidate"].as_str() else { return };
        let line = line.strip_prefix("a=").unwrap_or(line);
        // Browsers hide their addresses behind .local names, which str0m can't read: those viewers are learnt
        // from their first connectivity check instead.
        match Candidate::from_sdp_string(line) {
            Ok(candidate) if candidate.proto() == Protocol::Udp => self.rtc.add_remote_candidate(candidate),
            Ok(_) => {}
            Err(error) => log::debug!("Candidate ignored ({error}): {line}"),
        }
    }

    pub fn receive(&mut self, (data, source, destination): Packet) {
        let Ok(contents) = data.as_slice().try_into() else { return };
        let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination, contents });
        if let Err(error) = self.rtc.handle_input(input) {
            log::debug!("Packet ignored: {error}");
        }
    }

    pub fn tick(&mut self) {
        if let Err(error) = self.rtc.handle_input(Input::Timeout(Instant::now())) {
            log::warn!("WebRTC stopped: {error}");
            self.ended = true;
        }
    }

    /// Sends a picture. False when the viewer needs a key frame first.
    pub fn send_frame(&mut self, frame: &Frame) -> bool {
        if !self.connected {
            return true;
        }
        if self.needs_keyframe && !frame.keyframe {
            return false;
        }
        let Some(writer) = self.rtc.writer(self.video) else { return true };
        let pt = match self.video_pt {
            Some(pt) => pt,
            None => {
                // Packetization mode 1 splits big pictures over many packets; High profile is what the encoder
                // makes, other profiles still decode it in practice.
                let mut choices: Vec<_> = writer
                    .payload_params()
                    .filter(|params| params.spec().codec == Codec::H264)
                    .map(|params| {
                        let format = params.spec().format;
                        let mode = format.packetization_mode == Some(1);
                        let rank = match format.profile_level_id.map(|id| id >> 8) {
                            Some(0x6400) => 0,
                            Some(0x42e0) => 1,
                            _ => 2,
                        };
                        (!mode, rank, params.pt())
                    })
                    .collect();
                choices.sort();
                let Some(&(_, _, pt)) = choices.first() else {
                    log::warn!("The viewer takes no H.264");
                    self.ended = true;
                    return true;
                };
                self.video_pt = Some(pt);
                pt
            }
        };
        let rtp_time = MediaTime::from_90khz(frame.time_us * 9 / 100);
        match writer.write(pt, Instant::now(), rtp_time, Arc::clone(&frame.data)) {
            Ok(()) => {
                if frame.keyframe {
                    self.needs_keyframe = false;
                }
                true
            }
            Err(error) => {
                log::debug!("Picture lost: {error}");
                self.needs_keyframe = true;
                false
            }
        }
    }

    /// Sends 20 ms of Opus.
    pub fn send_sound(&mut self, packet: &[u8], time_48khz: u64) {
        let (Some(mid), true) = (self.sound, self.connected) else { return };
        let Some(writer) = self.rtc.writer(mid) else { return };
        let pt = match self.sound_pt {
            Some(pt) => pt,
            None => {
                let Some(pt) = writer.payload_params().find(|params| params.spec().codec == Codec::Opus).map(|params| params.pt()) else {
                    return;
                };
                self.sound_pt = Some(pt);
                pt
            }
        };
        let _ = writer.write(pt, Instant::now(), MediaTime::new(time_48khz, str0m::media::Frequency::FORTY_EIGHT_KHZ), packet.to_vec());
    }

    pub fn send_control(&mut self, message: &Value) {
        if let Some(mut channel) = self.rtc.channel(self.control) {
            if let Err(error) = channel.write(false, message.to_string().as_bytes()) {
                log::debug!("Control message lost: {error}");
            }
        }
    }

    /// Asks the viewer for a key frame of its own screen.
    pub fn ask_for_keyframe(&mut self) {
        if let Some(mut writer) = self.rtc.writer(self.present) {
            if let Err(error) = writer.request_keyframe(None, KeyframeRequestKind::Pli) {
                log::debug!("No key frame asked: {error}");
            }
        }
    }

    /// Asks again for a key frame before the next picture is sent.
    pub fn wait_for_keyframe(&mut self) {
        self.needs_keyframe = true;
    }

    /// Runs str0m until it has nothing more to do and sends what the pacer lets out; returns when either next
    /// wants the time.
    pub fn drive(&mut self, happen: &mut impl FnMut(Happening)) -> Instant {
        let wake = loop {
            let output = match self.rtc.poll_output() {
                Ok(output) => output,
                Err(error) => {
                    log::warn!("WebRTC failed: {error}");
                    self.ended = true;
                    return Instant::now() + Duration::from_secs(1);
                }
            };
            match output {
                Output::Timeout(at) => {
                    if self.disconnected_since.is_some_and(|since| since.elapsed() > DISCONNECT_GRACE) {
                        self.ended = true;
                    }
                    break at;
                }
                Output::Transmit(transmit) => {
                    let contents: Vec<u8> = transmit.contents.into();
                    self.pacer.push(contents.len(), (transmit.source, transmit.destination, contents));
                }
                Output::Event(event) => self.on_event(event, happen),
            }
        };
        let rate = self.rate.rate();
        for (source, destination, contents) in self.pacer.due(Instant::now(), rate) {
            if let Some((_, socket)) = self.sockets.iter().find(|(local, _)| *local == source) {
                let _ = socket.try_send_to(&contents, destination);
            }
        }
        self.pacer.next(rate).map_or(wake, |next| next.min(wake))
    }

    fn on_event(&mut self, event: Event, happen: &mut impl FnMut(Happening)) {
        match event {
            Event::Connected => {
                self.connected = true;
                self.needs_keyframe = true;
                happen(Happening::Connected);
            }
            Event::IceConnectionStateChange(state) => match state {
                IceConnectionState::Disconnected => {
                    self.disconnected_since.get_or_insert_with(Instant::now);
                }
                IceConnectionState::Connected | IceConnectionState::Completed => {
                    if self.disconnected_since.take().is_some() {
                        self.needs_keyframe = true;
                        happen(Happening::Keyframe);
                    }
                }
                _ => {}
            },
            Event::KeyframeRequest(request) if request.mid == self.video => {
                self.needs_keyframe = true;
                happen(Happening::Keyframe);
            }
            Event::MediaEgressStats(stats) if stats.mid == self.video => {
                let rate = self.rate.report(stats.loss, stats.nacks, stats.packets);
                log::debug!("Viewer: loss {:?}, nacks {}, rtt {:?}, rate {} kbps", stats.loss, stats.nacks, stats.rtt, rate / 1000);
                happen(Happening::Estimate(rate as u64));
            }
            Event::ChannelData(data) if data.id == self.control && !data.binary && data.data.len() <= MAX_CONTROL_BYTES => {
                if let Ok(text) = String::from_utf8(data.data) {
                    happen(Happening::Control(text));
                }
            }
            Event::ChannelOpen(id, _) if id == self.control => happen(Happening::ControlOpen),
            Event::MediaData(data) if data.mid == self.present => happen(Happening::Picture(data.data, data.contiguous)),
            _ => {}
        }
    }
}
