//! One connection to a phone that shares its screen: the signaling WebSocket and the WebRTC session behind it (`peer`).
//!
//! Signaling is JSON in encrypted frames, after both proved that they know the saved key or the PIN (`lumen_link::greet`). What
//! each says is in `signal.rs` on the phone.
//!
//! A phone on another network says the same inside the remote link (`ScreenLine`), which has proven who this PC is.
//!
//! The phone makes the offer: video and sound it sends, a video slot it receives this PC's screen on, and the
//! "control" data channel.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_link::greet::{introduce, Private, Proof, Trouble};
use lumen_link::secure::codes;
use lumen_link::{Channel, LinkError};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::peer::Peer;
pub use super::peer::{AudioPacket, Media, Path, Place, Stats, VideoFrame};
use crate::sync::link::ScreenLine;

/// How long a phone that is off the network may take to answer before we give up and try again.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);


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
    /// How fast to encode this PC's picture, in bits per second.
    PresentRate(u32),
    /// What a finger does on this PC's screen.
    Remote(lumen_link::message::Remote),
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
        if peer.ended {
            let _ = line.send(json!({ "type": "bye" })).await;
            return Ok(End::Lost { welcomed: true });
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
                    Some("offer") => {
                        for news in peer.accept_offer(&message)? {
                            line.send(news).await?;
                        }
                    }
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
            _ = tokio::time::sleep(wait) => peer.tick()?,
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

fn bye_end(message: &Value) -> End {
    match message["reason"].as_str() {
        Some("stopped") => End::Stopped,
        Some("in_use") => End::InUse,
        _ => End::Lost { welcomed: true },
    }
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
