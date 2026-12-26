//! The handshake (see `secure::handshake`) on a WebSocket, and JSON in encrypted frames after it.

use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio_tungstenite::tungstenite::{Error, Message as Frame};

use crate::secure::codes;
use crate::{Channel, Hand, LinkError, PcHandshake, PhoneHandshake, Saved, Session, Who};

/// How long a PC may take over its answer.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
/// A phone says who it is at once. One from before 1.12 waits for the PC instead when its screen is asked for.
const SAYS_NOTHING: Duration = Duration::from_secs(4);

/// The WebSocket under a connection.
pub trait Socket: Stream<Item = Result<Frame, Error>> + Sink<Frame, Error = Error> + Unpin + Send {}
impl<S: Stream<Item = Result<Frame, Error>> + Sink<Frame, Error = Error> + Unpin + Send> Socket for S {}

/// A phone, to a PC it doesn't know yet.
pub struct Welcomer<'a> {
    pub phone_id: &'a str,
    pub saved: &'a [Saved],
    /// Where a PC that isn't saved may come in with the PIN.
    pub pin: Option<&'a str>,
}

/// The phone's side: finds out who the PC is. `judge` hears whether a PIN was right and has the last word on it. A PC
/// that can't prove itself was told so; the error says why.
pub async fn welcome(
    ws: &mut impl Socket,
    channel: Channel,
    phone: Welcomer<'_>,
    judge: impl FnOnce(bool) -> Result<(), Hand>,
) -> Result<(Who, Session), String> {
    let (handshake, challenge) = PhoneHandshake::start(channel, phone.phone_id, phone.pin);
    send_hand(ws, &challenge).await?;
    let answer = tokio::time::timeout(ANSWERS_WITHIN, ws.next()).await.map_err(|_| "it said nothing")?;
    let Some(Ok(Frame::Text(text))) = answer else { return Err("it left".into()) };
    // Older viewers say other things here, with the PIN or the key for all to read.
    let proven = match serde_json::from_str(text.as_str()) {
        Ok(answer) => handshake.finish(&answer, phone.saved, judge),
        Err(_) => Err(Hand::refusal(codes::VERSION)),
    };
    match proven {
        Ok(proven) => send_hand(ws, &proven.reply).await.map(|()| (proven.who, proven.session)),
        Err(refusal) => {
            send_hand(ws, &refusal).await?;
            Err(if let Hand::Error { code, .. } = refusal { code } else { "refused".into() })
        }
    }
}

/// What a PC proves itself with.
#[derive(Clone, Debug)]
pub enum Proof {
    /// What it keeps of the pair.
    Saved(Saved),
    /// The PIN on the phone's screen.
    Pin(String),
}

/// Why a PC got nowhere.
#[derive(Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The connection broke.
    Broken(String),
    /// The phone was reached, and it went no further.
    Turned(LinkError),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Broken(error) => write!(f, "{error}"),
            Trouble::Turned(error) => write!(f, "{error}"),
        }
    }
}

impl From<LinkError> for Trouble {
    fn from(error: LinkError) -> Trouble {
        Trouble::Turned(error)
    }
}

/// The PC's side: proves this PC to the phone `phone_id`, and that phone to this PC. Neither the key nor the PIN is ever
/// sent.
pub async fn introduce(ws: &mut impl Socket, channel: Channel, phone_id: &str, proof: &Proof) -> Result<Session, Trouble> {
    let first = tokio::time::timeout(SAYS_NOTHING, ws.next()).await;
    let challenge = read_hand(first.map_err(|_| match channel {
        Channel::Screen => Trouble::Turned(LinkError::Outdated),
        Channel::Link | Channel::Data => Trouble::Broken("the phone said nothing".into()),
    })?)?;
    let (handshake, answer) = match proof {
        Proof::Saved(saved) => PcHandshake::answer(channel, &challenge, phone_id, saved)?,
        Proof::Pin(pin) => PcHandshake::answer_pin(channel, &challenge, Some(phone_id), pin)?,
    };
    send_hand(ws, &answer).await.map_err(Trouble::Broken)?;
    Ok(handshake.finish(&read_hand(ws.next().await)?)?)
}

pub async fn send_hand(ws: &mut impl Socket, hand: &Hand) -> Result<(), String> {
    let text = serde_json::to_string(hand).expect("hands always serialise");
    ws.send(Frame::text(text)).await.map_err(|error| error.to_string())
}

fn read_hand(frame: Option<Result<Frame, Error>>) -> Result<Hand, Trouble> {
    let broken = |error: &str| Err(Trouble::Broken(error.into()));
    match frame {
        Some(Ok(Frame::Text(text))) => serde_json::from_str(text.as_str()).or_else(|_| broken("the phone sent an unreadable handshake")),
        Some(Ok(_)) => broken("the phone sent an unexpected handshake frame"),
        Some(Err(error)) => broken(&error.to_string()),
        None => broken("the phone closed the connection"),
    }
}

/// A WebSocket after the handshake, for connections that talk in JSON.
pub struct Private<S> {
    ws: S,
    session: Session,
}

impl<S: Socket> Private<S> {
    pub fn new(ws: S, session: Session) -> Private<S> {
        Private { ws, session }
    }

    pub async fn say(&mut self, value: &impl Serialize) -> Result<(), String> {
        self.ws.send(Frame::binary(self.session.seal_json(value))).await.map_err(|error| error.to_string())
    }

    /// What the other side said: `Ok(None)` for nothing to act on, an error once it is gone or someone tampered with it.
    pub async fn hear<T: DeserializeOwned>(&mut self) -> Result<Option<T>, String> {
        match self.ws.next().await {
            Some(Ok(Frame::Binary(frame))) => match self.session.open_json(&frame) {
                Ok(value) => Ok(Some(value)),
                Err(LinkError::Malformed) => Ok(None),
                Err(error) => Err(error.to_string()),
            },
            Some(Ok(Frame::Close(_))) | None => Err("the other side closed the connection".into()),
            Some(Err(error)) => Err(error.to_string()),
            Some(Ok(_)) => Ok(None),
        }
    }

    /// Asks for a sign of life. False when that already fails.
    pub async fn ping(&mut self) -> bool {
        self.ws.send(Frame::Ping(Vec::new().into())).await.is_ok()
    }

    pub async fn close(&mut self) {
        let _ = self.ws.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::WebSocketStream;

    async fn two() -> (WebSocketStream<TcpStream>, WebSocketStream<TcpStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let connect = async { tokio_tungstenite::client_async(url, TcpStream::connect(listener.local_addr().unwrap()).await.unwrap()).await.unwrap().0 };
        let accept = async { tokio_tungstenite::accept_async(listener.accept().await.unwrap().0).await.unwrap() };
        tokio::join!(accept, connect)
    }

    #[tokio::test]
    async fn a_viewer_with_the_pin_talks_in_private() {
        let (mut phone, mut pc) = two().await;
        let phone_side = async {
            let me = Welcomer { phone_id: "phone-1", saved: &[], pin: Some("123456") };
            let (who, session) = welcome(&mut phone, Channel::Screen, me, |right| right.then_some(()).ok_or_else(|| Hand::refusal(codes::BAD_PIN))).await.unwrap();
            assert_eq!(who, Who::Guest);
            let mut line = Private::new(phone, session);
            assert_eq!(line.hear::<String>().await, Ok(Some("hello".into())));
            assert_eq!(line.hear::<u32>().await, Ok(None), "not what was expected, and no reason to leave");
            line.say(&"welcome").await.unwrap();
            assert!(line.hear::<String>().await.is_err(), "it left");
        };
        let pc_side = async {
            let session = introduce(&mut pc, Channel::Screen, "phone-1", &Proof::Pin("123456".into())).await.unwrap();
            let mut line = Private::new(pc, session);
            line.say(&"hello").await.unwrap();
            line.say(&"hello?").await.unwrap();
            assert_eq!(line.hear::<String>().await, Ok(Some("welcome".into())));
            line.close().await;
        };
        tokio::join!(phone_side, pc_side);
    }

    #[tokio::test]
    async fn an_older_viewer_is_told_that_it_is_too_old() {
        let (mut phone, mut pc) = two().await;
        pc.send(Frame::text(r#"{"type":"hello","pin":"123456"}"#)).await.unwrap();
        let me = Welcomer { phone_id: "phone-1", saved: &[], pin: Some("123456") };
        let result = welcome(&mut phone, Channel::Screen, me, |_| panic!("its PIN isn't looked at")).await;
        assert_eq!(result.err(), Some(codes::VERSION.to_string()));
        let _challenge = pc.next().await;
        assert_eq!(pc.next().await.unwrap().unwrap().to_text().unwrap(), r#"{"type":"error","code":"version"}"#);
    }

    #[tokio::test(start_paused = true)]
    async fn an_older_phone_that_shares_its_screen_is_found_out() {
        let (_phone, mut pc) = two().await;
        let result = introduce(&mut pc, Channel::Screen, "phone-1", &Proof::Pin("123456".into())).await;
        assert_eq!(result.err(), Some(Trouble::Turned(LinkError::Outdated)));
    }
}
