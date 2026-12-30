//! One viewer's WebRTC connection, made with str0m. The phone offers: the screen (H.264, send only), the
//! phone's sound (Opus, send only) when it is shared, a video slot it receives the viewer's screen on (present),
//! and the "control" data channel. On the local network only host candidates are needed. Away from it, the relay tells
//! both sides their outside addresses, and passes the packets on when they can't reach each other (lumen_link::door).
//!
//! The same connection the other way round shows a PC's screen that was opened from here (`desk`): then the phone offers
//! only the slot for that screen, and the channel, over which its touches go.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_link::door::{Door, Heard, Way};
use serde_json::{json, Value};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{Direction, KeyframeRequestKind, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

pub use lumen_link::rate::Rates;
use lumen_link::rate::{Pacer, RateControl};

/// How long a viewer may stay unreachable before it is let go.
const DISCONNECT_GRACE: Duration = Duration::from_secs(10);
/// How long a viewer waits for a whole picture before the encoder is asked again. Longer than `share` takes between two
/// requests, and than a picture that is on its way.
const ASK_AGAIN: Duration = Duration::from_millis(350);
/// Control messages bigger than this are ignored.
pub(crate) const MAX_CONTROL_BYTES: usize = 16 * 1024;
/// Keep the ordered desk control stream bounded; do not silently drop input at this limit.
const MAX_ORDERED_BUFFER: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlSend {
    Accepted,
    Backpressured,
    Failed,
}

/// One encoded picture: an H.264 access unit with start codes (Annex B).
#[derive(Clone, Debug)]
pub struct Frame {
    pub data: Arc<[u8]>,
    pub keyframe: bool,
    /// When the screen showed it, in microseconds of the system's monotonic clock.
    pub time_us: u64,
}

pub type Packet = (Vec<u8>, SocketAddr, SocketAddr);

/// Where the viewer is.
pub enum Place<'a> {
    /// On one of this phone's networks, at these addresses of the phone.
    Here(&'a [IpAddr]),
    /// Somewhere else, with the relay's name and this side's key to its way for video.
    Away(&'a str, &'a Door),
}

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
    /// This phone's screen; none when it only looks at a PC's.
    video: Option<Mid>,
    sound: Option<Mid>,
    present: Mid,
    control: ChannelId,
    pending: Option<SdpPendingOffer>,
    video_pt: Option<Pt>,
    sound_pt: Option<Pt>,
    connected: bool,
    /// Pictures before the next key frame are useless to the viewer and are not sent.
    needs_keyframe: bool,
    /// When to ask for that key frame again.
    ask_again: Option<Instant>,
    disconnected_since: Option<Instant>,
    pub ended: bool,
    rate: RateControl,
    way: Option<Way>,
    /// Ways to reach this phone that the viewer hasn't been told yet, as ICE candidates.
    news: Vec<Candidate>,
    /// The packets go through the relay.
    pub relayed: bool,
    /// Packets waiting to leave: (from, to, bytes).
    pacer: Pacer<(SocketAddr, SocketAddr, Vec<u8>)>,
}

impl Peer {
    /// Makes the connection and its offer, ready to send to the viewer.
    pub async fn new(place: Place<'_>, sound: bool, rates: Rates) -> Result<(Peer, Value), String> {
        Peer::open(place, Some(sound), rates).await
    }

    /// The same to see a PC's screen, showing nothing of this phone.
    pub async fn looking(place: Place<'_>) -> Result<(Peer, Value), String> {
        // Only touches go out: no rate is too much for them.
        Peer::open(place, None, Rates { min: 1_000_000, start: 1_000_000, max: 1_000_000 }).await
    }

    /// `shares` this phone's screen, and its sound if true.
    async fn open(place: Place<'_>, shares: Option<bool>, rates: Rates) -> Result<(Peer, Value), String> {
        let sound = shares == Some(true);
        let mut rtc = Rtc::builder()
            .clear_codecs()
            .enable_h264(true)
            .enable_opus(sound, false)
            // No str0m estimator: see rate.rs. Without it str0m sends at once, unpaced.
            .set_stats_interval(Some(Duration::from_secs(1)))
            .build(Instant::now());

        let (sender, packets) = mpsc::channel(4096);
        let mut sockets = Vec::new();
        let (mut way, mut open) = (None, Vec::new());
        match place {
            Place::Here(addresses) => {
                for ip in addresses {
                    open.extend(UdpSocket::bind(SocketAddr::new(*ip, 0)).await);
                }
            }
            Place::Away(relay, door) => {
                let (found, socket) = Way::open(relay, door).await.map_err(|error| format!("no way to the relay: {error}"))?;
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
                        // Networks report packets that didn't arrive this way. The next ones may.
                        Err(error) => {
                            log::debug!("Receiving: {error}");
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    }
                }
            });
        }
        if sockets.is_empty() {
            return Err("the phone has no local network address".into());
        }

        let mut api = rtc.sdp_api();
        let video = shares.map(|_| api.add_media(MediaKind::Video, Direction::SendOnly, Some("lumen".into()), None, None));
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
            ask_again: None,
            disconnected_since: None,
            ended: false,
            rate: RateControl::new(rates),
            way,
            news: Vec::new(),
            relayed: false,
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

    /// What the viewer should know by now: ICE candidates for its signaling.
    pub fn news(&mut self) -> Vec<Value> {
        let line = |candidate: Candidate| {
            let line = candidate.to_sdp_string();
            let line = line.trim().strip_prefix("a=").unwrap_or(line.trim()).to_string();
            json!({ "type": "ice", "candidate": line, "sdpMid": self.video.unwrap_or(self.present).to_string(), "sdpMLineIndex": 0 })
        };
        std::mem::take(&mut self.news).into_iter().map(line).collect()
    }

    pub fn set_rates(&mut self, rates: Rates) {
        self.rate.set(rates);
    }

    pub fn receive(&mut self, (data, source, destination): Packet) {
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
        let Some(writer) = self.video.and_then(|video| self.rtc.writer(video)) else { return true };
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

    /// The desk's pointer, wheel and button events share one reliable ordered data channel.
    /// A rejected frame must not be followed by a later click at an earlier pointer position.
    pub(crate) fn try_ordered_control(&mut self, payload: &str) -> ControlSend {
        if payload.len() > MAX_CONTROL_BYTES { return ControlSend::Failed; }
        let Some(mut channel) = self.rtc.channel(self.control) else { return ControlSend::Backpressured };
        if channel.buffered_amount().saturating_add(payload.len()) > MAX_ORDERED_BUFFER {
            return ControlSend::Backpressured;
        }
        match channel.write(false, payload.as_bytes()) {
            Ok(true) => ControlSend::Accepted,
            Ok(false) => ControlSend::Backpressured,
            Err(error) => {
                log::debug!("Ordered control stopped: {error}");
                ControlSend::Failed
            }
        }
    }

    /// Asks the viewer for a key frame of its own screen.
    pub fn ask_for_keyframe(&mut self) {
        let _ = self.try_ask_for_keyframe();
    }

    pub(crate) fn try_ask_for_keyframe(&mut self) -> bool {
        let Some(mut writer) = self.rtc.writer(self.present) else { return false };
        match writer.request_keyframe(None, KeyframeRequestKind::Pli) {
            Ok(()) => true,
            Err(error) => {
                // A negotiated writer's terminal error is not retried forever.
                log::debug!("No key frame asked: {error}");
                true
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
        if let (Some(way), Some((local, socket))) = (&mut self.way, self.sockets.first()) {
            let now = Instant::now();
            if let Some(knock) = way.due(now) {
                let _ = socket.try_send_to(&knock, way.relay);
            }
            if way.falls_back(self.connected, now) {
                self.news.extend(Candidate::relayed(way.relay, *local, "udp"));
            }
        }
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
                    // Connectivity checks still go both ways; only pictures and sound say which one is used.
                    if let (Some(way), Some(128..=191)) = (&self.way, contents.first()) {
                        self.relayed = transmit.destination == way.relay;
                    }
                    if self.video.is_some() && lumen_link::rate::should_pace(&contents) {
                        self.pacer.push(contents.len(), (transmit.source, transmit.destination, contents));
                    } else if let Some((_, socket)) = self.sockets.iter().find(|(local, _)| *local == transmit.source) {
                        let _ = socket.try_send_to(&contents, transmit.destination);
                    }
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
        let wake = self.way.as_ref().map_or(wake, |way| wake.min(way.wake()));
        let wake = self.missing(happen).map_or(wake, |ask| wake.min(ask));
        self.pacer.next(rate).map_or(wake, |next| next.min(wake))
    }

    /// Asks for a key frame again while the viewer has nothing to start from, and returns when to do so next. The encoder
    /// may have had no picture left to answer the first request with.
    fn missing(&mut self, happen: &mut impl FnMut(Happening)) -> Option<Instant> {
        if !self.connected || !self.needs_keyframe || self.video.is_none() {
            self.ask_again = None;
            return None;
        }
        let now = Instant::now();
        let at = *self.ask_again.get_or_insert(now + ASK_AGAIN);
        if now < at {
            return Some(at);
        }
        happen(Happening::Keyframe);
        self.ask_again = Some(now + ASK_AGAIN);
        self.ask_again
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
            Event::KeyframeRequest(request) if Some(request.mid) == self.video => {
                self.needs_keyframe = true;
                happen(Happening::Keyframe);
            }
            Event::MediaEgressStats(stats) if Some(stats.mid) == self.video => {
                self.rate.report(stats.loss, stats.nacks, stats.packets);
                if self.way.is_some() {
                    self.rate.delay(stats.rtt);
                }
                let rate = self.rate.rate();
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

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::door::Knock;
    use std::collections::HashMap;
    use str0m::media::MediaData;

    const RATES: Rates = Rates { min: 400_000, start: 2_000_000, max: 8_000_000 };

    /// The relay's side of `lumen_link::door`, without its limits.
    async fn relay() -> [Door; 2] {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let doors = [Door::new(port), Door::new(port)];
        let sides = doors.each_ref().map(|door| door.parts().unwrap());
        tokio::spawn(async move {
            let mut at: HashMap<usize, SocketAddr> = HashMap::new();
            let mut buffer = [0; 1600];
            loop {
                let Ok((size, from)) = socket.recv_from(&mut buffer).await else { continue };
                let data = &buffer[..size];
                if let Some(side) = sides.iter().position(|(id, _)| Knock::sender(data) == Some(*id)) {
                    let SocketAddr::V4(seen) = from else { continue };
                    let answer = Knock::read(data, &sides[side].1).unwrap().answer(seen, [7; 8], &sides[side].1);
                    at.insert(side, from);
                    let _ = socket.send_to(&answer, from).await;
                } else if let Some(side) = (0..2).find(|side| at.get(side) == Some(&from)) {
                    if let Some(to) = at.get(&(1 - side)) {
                        let _ = socket.send_to(data, to).await;
                    }
                }
            }
        });
        doors
    }

    /// A viewer with only what the test needs, set up like the PC's.
    struct Viewer {
        rtc: Rtc,
        way: Way,
        socket: UdpSocket,
        local: SocketAddr,
        pictures: usize,
    }

    impl Viewer {
        async fn new(door: &Door) -> Viewer {
            let (way, socket) = Way::open("127.0.0.1", door).await.unwrap();
            let local = socket.local_addr().unwrap();
            let mut rtc = Rtc::builder().clear_codecs().enable_h264(true).build(Instant::now());
            rtc.add_local_candidate(Candidate::host(local, "udp").unwrap());
            Viewer { rtc, way, socket, local, pictures: 0 }
        }

        /// Does what is due. True when the phone should be told of the relay.
        fn turn(&mut self) -> bool {
            let now = Instant::now();
            let mut buffer = [0; 2048];
            while let Ok((size, source)) = self.socket.try_recv_from(&mut buffer) {
                let data = &buffer[..size];
                if source == self.way.relay && self.way.take(data, now) != Heard::Media {
                    continue;
                }
                let receive = Receive { proto: Protocol::Udp, source, destination: self.local, contents: data.try_into().unwrap() };
                self.rtc.handle_input(Input::Receive(now, receive)).unwrap();
            }
            if let Some(knock) = self.way.due(now) {
                self.socket.try_send_to(&knock, self.way.relay).unwrap();
            }
            self.rtc.handle_input(Input::Timeout(now)).unwrap();
            loop {
                match self.rtc.poll_output().unwrap() {
                    Output::Timeout(_) => break,
                    Output::Transmit(sent) => drop(self.socket.try_send_to(&sent.contents, sent.destination)),
                    Output::Event(Event::MediaData(MediaData { .. })) => self.pictures += 1,
                    Output::Event(_) => {}
                }
            }
            self.way.falls_back(self.rtc.is_connected(), now)
        }
    }

    /// Shows pictures until `done`, and returns how many arrived meanwhile.
    async fn show(phone: &mut Peer, viewer: &mut Viewer, mut done: impl FnMut(&Peer, &Viewer) -> bool) -> usize {
        let before = viewer.pictures;
        for turn in 0u64..800 {
            if done(phone, viewer) {
                return viewer.pictures - before;
            }
            while let Ok(packet) = phone.packets.try_recv() {
                phone.receive(packet);
            }
            phone.tick();
            phone.drive(&mut |_| {});
            for news in phone.news() {
                // The network between them lets nothing through but what goes by the relay, until the test says so.
                if news["candidate"].as_str().unwrap().contains("typ relay") {
                    let line = news["candidate"].as_str().unwrap();
                    viewer.rtc.add_remote_candidate(Candidate::from_sdp_string(line).unwrap());
                }
            }
            if viewer.turn() {
                phone.rtc.add_remote_candidate(Candidate::relayed(viewer.way.relay, viewer.local, "udp").unwrap());
            }
            if turn % 3 == 0 {
                let data: Arc<[u8]> = [&[0, 0, 0, 1, 0x65][..], &[0x55; 3000]].concat().into();
                phone.send_frame(&Frame { data, keyframe: true, time_us: turn * 10_000 });
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("not in time: relayed {}, {} pictures", phone.relayed, viewer.pictures);
    }

    #[tokio::test]
    async fn asks_for_a_whole_picture_until_the_viewer_has_one() {
        let here = [std::net::IpAddr::from([127, 0, 0, 1])];
        let (mut phone, _) = Peer::new(Place::Here(&here), false, RATES).await.unwrap();
        let asked = |phone: &mut Peer| {
            let mut asked = 0;
            let wake = phone.drive(&mut |happening| asked += matches!(happening, Happening::Keyframe) as usize);
            (asked, wake)
        };
        tokio::time::sleep(ASK_AGAIN).await;
        assert_eq!(asked(&mut phone).0, 0, "nobody is connected");

        phone.connected = true;
        let (count, wake) = asked(&mut phone);
        assert!(count == 0 && wake <= Instant::now() + ASK_AGAIN, "the first picture gets some time");
        for _ in 0..2 {
            tokio::time::sleep(ASK_AGAIN).await;
            assert_eq!(asked(&mut phone).0, 1);
            assert_eq!(asked(&mut phone).0, 0, "once each time");
        }

        phone.needs_keyframe = false;
        tokio::time::sleep(ASK_AGAIN).await;
        assert_eq!(asked(&mut phone).0, 0, "it has one");
    }

    #[tokio::test]
    async fn a_viewer_away_gets_pictures_through_the_relay_and_directly_once_that_works() {
        let [phone_door, viewer_door] = relay().await;
        let (mut phone, offer) = Peer::new(Place::Away("127.0.0.1", &phone_door), false, RATES).await.unwrap();
        let mut viewer = Viewer::new(&viewer_door).await;
        let without = |sdp: &str| sdp.split_inclusive("\r\n").filter(|line| !line.starts_with("a=candidate")).collect::<String>();

        let offer = str0m::change::SdpOffer::from_sdp_string(&without(offer["sdp"].as_str().unwrap())).unwrap();
        let answer = viewer.rtc.sdp_api().accept_offer(offer).unwrap();
        phone.accept_answer(&json!({ "sdp": without(&answer.to_sdp_string()) })).unwrap();
        let started = Instant::now();
        show(&mut phone, &mut viewer, |_, viewer| viewer.pictures >= 5).await;
        assert!(phone.relayed);
        assert!(started.elapsed() >= Duration::from_millis(1400), "the direct way comes first");

        // Now they can reach each other.
        let phone_address = phone.sockets[0].0;
        viewer.rtc.add_remote_candidate(Candidate::host(phone_address, "udp").unwrap());
        phone.rtc.add_remote_candidate(Candidate::host(viewer.local, "udp").unwrap());
        show(&mut phone, &mut viewer, |phone, _| !phone.relayed).await;
        assert!(show(&mut phone, &mut viewer, { let mut turns = 0; move |_, _| { turns += 1; turns > 100 } }).await > 20);
        assert!(!phone.relayed && !phone.ended);
    }
}
