//! This PC's side of a phone's data connection: asks for files, photos, folders and texts, and brings files. A
//! connection is opened when it is needed and closed when it is dropped.

use std::time::Duration;

use futures_util::{FutureExt, SinkExt, StreamExt};
use lumen_link::data::{Answer, Ask, Part, Place, What, Why, CHUNK, PATH};
use lumen_link::{Channel, Hand, PcHandshake, Session};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::link::read_hand;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// How long the phone may take over an answer: a full photo library takes a while the first time.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// A phone that takes or sends nothing of a file for this long is gone.
const STUCK: Duration = Duration::from_secs(20);

/// Where a phone answers, and what proves this PC to it.
#[derive(Clone, Debug)]
pub struct Door {
    pub phone: String,
    pub address: String,
    pub key: [u8; 32],
    pub pc: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The phone said no.
    Refused(Why, String),
    /// The connection could not be made, or broke.
    Broken(String),
    /// A file on this PC could not be read or written.
    Here(String),
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Refused(Why::Off, _) => write!(f, "This is turned off in Lumen on the phone."),
            Trouble::Refused(Why::NotAllowed, _) => write!(f, "Lumen on the phone needs Android's permission for this."),
            Trouble::Refused(Why::Gone, _) => write!(f, "It is no longer on the phone."),
            Trouble::Refused(Why::Full, _) => write!(f, "The phone has no room for it."),
            Trouble::Refused(Why::Failed, detail) if detail.is_empty() => write!(f, "The phone could not do that."),
            Trouble::Refused(Why::Failed, detail) => write!(f, "The phone could not do that: {detail}."),
            Trouble::Broken(_) => write!(f, "The connection to the phone was lost."),
            Trouble::Here(error) => write!(f, "{error}"),
        }
    }
}

pub type Result<T> = std::result::Result<T, Trouble>;

fn broken(error: impl std::fmt::Display) -> Trouble {
    Trouble::Broken(error.to_string())
}

/// What an answer that does not fit the question ends the connection with.
fn odd() -> Trouble {
    broken("the phone answered something else")
}

/// A file that arrives.
pub struct Arriving {
    pub name: String,
    pub size: Option<u64>,
    pub modified: Option<u64>,
}

pub struct Data {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    session: Session,
}

impl Data {
    pub async fn open(door: &Door) -> Result<Data> {
        let connect = async {
            let url = format!("ws://{}{PATH}", door.address);
            let config = WebSocketConfig::default().max_message_size(Some(lumen_link::MAX_MESSAGE + 1024)).max_frame_size(Some(lumen_link::MAX_MESSAGE + 1024));
            let (mut ws, _) = tokio_tungstenite::connect_async_with_config(&url, Some(config), true).await.map_err(broken)?;
            let challenge: Hand = read_hand(ws.next().await).map_err(broken)?;
            let (handshake, hello) = PcHandshake::answer_on(Channel::Data, &challenge, &door.phone, &door.pc, door.key).map_err(broken)?;
            ws.send(Frame::text(serde_json::to_string(&hello).expect("hands serialise"))).await.map_err(broken)?;
            let reply: Hand = read_hand(ws.next().await).map_err(broken)?;
            let session = handshake.finish(&reply).map_err(broken)?;
            Ok(Data { ws, session })
        };
        tokio::time::timeout(CONNECT_TIMEOUT, connect).await.map_err(|_| broken("the phone did not answer"))?
    }

    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        tokio::time::timeout(STUCK, self.ws.send(Frame::binary(frame))).await.map_err(|_| broken("the phone takes no more data"))?.map_err(broken)
    }

    async fn say(&mut self, ask: &Ask) -> Result<()> {
        let frame = self.session.say(ask);
        self.send(frame).await
    }

    async fn next(&mut self, within: Duration) -> Result<Part<Answer>> {
        let next = async {
            loop {
                return match self.ws.next().await {
                    Some(Ok(Frame::Binary(bytes))) => self.session.read(&bytes).map_err(broken),
                    Some(Ok(Frame::Close(_))) | None => Err(broken("the phone closed the connection")),
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => Err(broken(error)),
                };
            }
        };
        tokio::time::timeout(within, next).await.map_err(|_| broken("the phone stopped answering"))?
    }

    async fn answer(&mut self) -> Result<Answer> {
        match self.next(ANSWER_TIMEOUT).await? {
            Part::Said(Answer::Failed { why, detail }) => Err(Trouble::Refused(why, detail)),
            Part::Said(answer) => Ok(answer),
            Part::Bytes(_) => Err(odd()),
        }
    }

    /// Asks for anything but a file.
    pub async fn ask(&mut self, ask: &Ask) -> Result<Answer> {
        self.say(ask).await?;
        self.answer().await
    }

    /// Asks for a file. What it is comes back; then call `piece` until there is none.
    pub async fn get(&mut self, what: What) -> Result<Arriving> {
        match self.ask(&Ask::Get { what }).await? {
            Answer::File { name, size, modified } => Ok(Arriving { name, size, modified }),
            _ => Err(odd()),
        }
    }

    /// The next piece of the file asked for; `None` once all of it came.
    pub async fn piece(&mut self) -> Result<Option<Vec<u8>>> {
        match self.next(STUCK).await? {
            Part::Bytes(bytes) => Ok(Some(bytes)),
            Part::Said(Answer::End) => Ok(None),
            Part::Said(Answer::Failed { why, detail }) => Err(Trouble::Refused(why, detail)),
            Part::Said(_) => Err(odd()),
        }
    }

    /// Asks for a small file, whole. One of more than `most` bytes is refused.
    pub async fn whole(&mut self, what: What, most: usize) -> Result<Vec<u8>> {
        self.get(what).await?;
        let mut file = Vec::new();
        while let Some(piece) = self.piece().await? {
            if file.len() + piece.len() > most {
                return Err(broken("the phone sent too much"));
            }
            file.extend(piece);
        }
        Ok(file)
    }

    /// Brings a file to the phone. `so_far` hears how many bytes have gone. Returns the name it got there.
    pub async fn put(
        &mut self,
        file: &mut (impl AsyncRead + Unpin),
        name: &str,
        size: u64,
        modified: Option<u64>,
        to: Place,
        mut so_far: impl FnMut(u64),
    ) -> Result<String> {
        match self.ask(&Ask::Put { name: name.into(), size, to, modified }).await? {
            Answer::Ready => {}
            _ => return Err(odd()),
        }
        let mut buffer = vec![0; CHUNK];
        let mut sent = 0;
        while sent < size {
            let most = buffer.len().min((size - sent) as usize);
            let read = file.read(&mut buffer[..most]).await.map_err(|error| Trouble::Here(format!("The file could not be read: {error}.")))?;
            if read == 0 {
                return Err(Trouble::Here("The file became shorter while it was sent.".into()));
            }
            let frame = self.session.piece(&buffer[..read]);
            self.send(frame).await?;
            sent += read as u64;
            so_far(sent);
            // The phone only speaks up now when it can't keep the file.
            if let Some(answer) = self.answer().now_or_never() {
                answer?;
                return Err(odd());
            }
        }
        match self.ask(&Ask::End).await? {
            Answer::Saved { name } => Ok(name),
            _ => Err(odd()),
        }
    }

    pub async fn close(mut self) {
        let _ = tokio::time::timeout(Duration::from_secs(1), self.ws.close(None)).await;
    }
}

/// A pretend phone that answers on this PC, and the way to it. Its storage is the folder `root`.
#[cfg(test)]
pub async fn pretend_phone(root: &std::path::Path) -> (std::sync::Arc<lumen::pretend::Pretend>, Door) {
    use lumen::data::Phone;
    use std::sync::Arc;
    let phone = lumen::pretend::Pretend::new(root);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let door = Door { phone: "phone-1".into(), address: listener.local_addr().unwrap().to_string(), key: [7; 32], pc: "pc-1".into() };
    let serving = Arc::clone(&phone);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let phone: Arc<dyn Phone> = Arc::clone(&serving) as Arc<dyn Phone>;
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                let Some((pc, session)) = lumen::data::admit(&mut ws, "phone-1", |pc| (pc == "pc-1").then_some([7; 32])).await else { return };
                let _ = lumen::data::serve(&mut ws, session, phone, &pc).await;
            });
        }
    });
    (phone, door)
}
