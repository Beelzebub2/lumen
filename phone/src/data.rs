//! A PC's data connection (`/data`): files both ways, photos, folders and text messages. This is the talking; what is
//! on the phone and what may be seen of it is behind [`Phone`], so the tests run on the PC against folders there.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use lumen_link::data::{Answer, Ask, Conversation, Entry, Part, Person, Photo, Place, Text, What, Why, CHUNK, IDLE};
use lumen_link::{Channel, Hand, PhoneHandshake, Session};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Error, Message as Frame};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// A PC that takes no more of a file for this long is gone.
const STUCK: Duration = Duration::from_secs(30);
/// How often the phone says how far a file is.
const TELL_EVERY: Duration = Duration::from_millis(400);

/// Why the phone cannot do what a PC asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub why: Why,
    pub detail: String,
}

impl Failure {
    pub fn new(why: Why) -> Failure {
        Failure { why, detail: String::new() }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Failure {
        use std::io::ErrorKind::{NotFound, PermissionDenied, QuotaExceeded, StorageFull};
        let why = match error.kind() {
            NotFound => Why::Gone,
            PermissionDenied => Why::NotAllowed,
            StorageFull | QuotaExceeded => Why::Full,
            _ => Why::Failed,
        };
        Failure { why, detail: error.to_string() }
    }
}

pub type Result<T> = std::result::Result<T, Failure>;

/// A file that goes to a PC.
pub struct Opened {
    pub name: String,
    pub size: Option<u64>,
    pub modified: Option<u64>,
    pub file: Box<dyn Read + Send>,
    /// Say on the phone how it goes; not for small pictures.
    pub shown: bool,
}

/// A file that comes from a PC. One that is dropped without `keep` leaves nothing behind.
pub trait Incoming: Write + Send {
    /// All of it is there. Returns the name it got.
    fn keep(self: Box<Self>) -> Result<String>;
}

/// How a file goes, for the phone to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Going {
    /// So many bytes of it, of all it has.
    On(u64, Option<u64>),
    Done,
    Failed(Why),
}

/// What a PC can ask of a phone. All of it may take a while, and runs on a thread that may wait. Each checks what the
/// person allows, every time.
pub trait Phone: Send + Sync + 'static {
    fn photos(&self, before: Option<&str>, count: u32) -> Result<(Vec<Photo>, bool)>;
    fn folder(&self, path: &str) -> Result<(Vec<Entry>, bool)>;
    fn open(&self, what: &What) -> Result<Opened>;
    fn create(&self, name: &str, size: u64, to: &Place, modified: Option<u64>) -> Result<Box<dyn Incoming>>;
    fn conversations(&self, count: u32) -> Result<Vec<Conversation>>;
    fn texts(&self, conversation: &str, before: Option<u64>, count: u32) -> Result<(Vec<Text>, bool)>;
    fn send_text(&self, to: &str, text: &str) -> Result<()>;
    fn people(&self, search: &str) -> Result<Vec<Person>>;
    /// A file called `name` goes to the PC (or comes from it), this far. `number` stays the same for one file.
    fn tell(&self, _number: u64, _pc: &str, _name: &str, _incoming: bool, _going: Going) {}
}

/// What a connection ends with that is no fault.
const CLOSED: &str = "closed";

/// The WebSocket under a connection.
pub trait Socket: Stream<Item = std::result::Result<Frame, Error>> + Sink<Frame, Error = Error> + Unpin + Send {}
impl<S: Stream<Item = std::result::Result<Frame, Error>> + Sink<Frame, Error = Error> + Unpin + Send> Socket for S {}

struct Connection<'a, S> {
    ws: &'a mut S,
    session: Session,
    phone: Arc<dyn Phone>,
    /// The PC's name.
    pc: &'a str,
}

/// Finds out which saved PC this is. `None` when it can't prove it is one, and was told so.
pub async fn admit(ws: &mut impl Socket, phone_id: &str, key_for: impl FnOnce(&str) -> Option<[u8; 32]>) -> Option<(String, Session)> {
    let (handshake, challenge) = PhoneHandshake::start_on(Channel::Data, phone_id);
    hand(ws, &challenge).await?;
    let hello = match tokio::time::timeout(HANDSHAKE_TIMEOUT, ws.next()).await {
        Ok(Some(Ok(Frame::Text(text)))) => serde_json::from_str::<Hand>(text.as_str()).ok()?,
        _ => return None,
    };
    match handshake.finish(&hello, key_for) {
        Ok((pc, ok, session)) => hand(ws, &ok).await.map(|()| (pc, session)),
        Err(refusal) => {
            hand(ws, &refusal).await;
            None
        }
    }
}

async fn hand(ws: &mut impl Socket, hand: &Hand) -> Option<()> {
    ws.send(Frame::text(serde_json::to_string(hand).ok()?)).await.ok()
}

/// Answers what the PC called `pc` asks, until it closes the connection or asks nothing for a while.
pub async fn serve(ws: &mut impl Socket, session: Session, phone: Arc<dyn Phone>, pc: &str) -> std::result::Result<(), String> {
    let mut connection = Connection { ws, session, phone, pc };
    loop {
        let part = match tokio::time::timeout(IDLE, connection.next()).await {
            Ok(Ok(part)) => part,
            Ok(Err(error)) if error == CLOSED => return Ok(()),
            Ok(Err(error)) => return Err(error),
            Err(_) => return Ok(()),
        };
        match part {
            Part::Said(ask) => connection.answer(ask).await?,
            // What is left of a file the phone did not want.
            Part::Bytes(_) => {}
        }
    }
}

fn number() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Runs what may take a while without holding up anything else.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|error| Err(Failure { why: Why::Failed, detail: error.to_string() }))
}

impl<S: Socket> Connection<'_, S> {
    async fn next(&mut self) -> std::result::Result<Part<Ask>, String> {
        loop {
            return match self.ws.next().await {
                Some(Ok(Frame::Binary(bytes))) => self.session.read(&bytes).map_err(|error| error.to_string()),
                Some(Ok(Frame::Close(_))) | None => Err(CLOSED.into()),
                Some(Ok(_)) => continue,
                Some(Err(error)) => Err(error.to_string()),
            };
        }
    }

    async fn send(&mut self, frame: Vec<u8>) -> std::result::Result<(), String> {
        match tokio::time::timeout(STUCK, self.ws.send(Frame::binary(frame))).await {
            Ok(sent) => sent.map_err(|error| error.to_string()),
            Err(_) => Err("the PC takes no more data".into()),
        }
    }

    async fn say(&mut self, answer: &Answer) -> std::result::Result<(), String> {
        let frame = self.session.say(answer);
        self.send(frame).await
    }

    async fn answer(&mut self, ask: Ask) -> std::result::Result<(), String> {
        let phone = Arc::clone(&self.phone);
        let answer = match ask {
            Ask::Get { what } => return self.get(what).await,
            Ask::Put { name, size, to, modified } => return self.put(name, size, to, modified).await,
            Ask::Photos { before, count } => aside(move || phone.photos(before.as_deref(), count.min(500))).await.map(|(photos, more)| Answer::Photos { photos, more }),
            Ask::Folder { path } => aside(move || phone.folder(&path)).await.map(|(entries, more)| Answer::Folder { entries, more }),
            Ask::Conversations { count } => aside(move || phone.conversations(count.min(500))).await.map(|conversations| Answer::Conversations { conversations }),
            Ask::Texts { conversation, before, count } => {
                aside(move || phone.texts(&conversation, before, count.min(500))).await.map(|(texts, more)| Answer::Texts { texts, more })
            }
            Ask::Text { to, text } => aside(move || phone.send_text(&to, &text)).await.map(|()| Answer::Sent),
            Ask::People { search } => aside(move || phone.people(&search)).await.map(|people| Answer::People { people }),
            // The end of a file the phone did not want: it was told already.
            Ask::End => return Ok(()),
            Ask::Unknown => Err(Failure { why: Why::Failed, detail: "this Lumen does not know how".into() }),
        };
        let answer = answer.unwrap_or_else(|Failure { why, detail }| Answer::Failed { why, detail });
        self.say(&answer).await
    }

    /// Sends a file: what it is, its bytes, and its end.
    async fn get(&mut self, what: What) -> std::result::Result<(), String> {
        let phone = Arc::clone(&self.phone);
        let opened = match aside(move || phone.open(&what)).await {
            Ok(opened) => opened,
            Err(Failure { why, detail }) => return self.say(&Answer::Failed { why, detail }).await,
        };
        let Opened { name, size, modified, mut file, shown } = opened;
        self.say(&Answer::File { name: name.clone(), size, modified }).await?;
        // Read ahead on a thread of its own, a few pieces at most.
        let (pieces, mut read) = mpsc::channel::<std::io::Result<Vec<u8>>>(4);
        tokio::task::spawn_blocking(move || loop {
            let mut piece = Vec::with_capacity(CHUNK);
            let part = file.by_ref().take(CHUNK as u64).read_to_end(&mut piece);
            let last = matches!(part, Ok(0));
            if last || pieces.blocking_send(part.map(|_| piece)).is_err() {
                return;
            }
        });
        let mut teller = Teller::new(self.phone.clone(), self.pc, &name, false, size, shown);
        let mut sent = 0;
        while let Some(piece) = read.recv().await {
            match piece {
                Ok(piece) => {
                    let frame = self.session.piece(&piece);
                    self.send(frame).await?;
                    sent += piece.len() as u64;
                    teller.so_far(sent);
                }
                Err(error) => {
                    let Failure { why, detail } = error.into();
                    teller.failed(why);
                    return self.say(&Answer::Failed { why, detail }).await;
                }
            }
        }
        self.say(&Answer::End).await?;
        teller.done();
        Ok(())
    }

    /// Takes a file.
    async fn put(&mut self, name: String, size: u64, to: Place, modified: Option<u64>) -> std::result::Result<(), String> {
        let phone = Arc::clone(&self.phone);
        let called = name.clone();
        let mut file = match aside(move || phone.create(&called, size, &to, modified)).await {
            Ok(file) => file,
            Err(Failure { why, detail }) => return self.say(&Answer::Failed { why, detail }).await,
        };
        self.say(&Answer::Ready).await?;
        let mut teller = Teller::new(self.phone.clone(), self.pc, &name, true, Some(size), true);
        let mut kept = 0;
        loop {
            // A file that stops coming is dropped by `?`, and with it what there was of it.
            let part = tokio::time::timeout(STUCK, self.next()).await.map_err(|_| "the PC sends no more of the file".to_string())??;
            match part {
                Part::Bytes(piece) => {
                    kept += piece.len() as u64;
                    let written = aside(move || {
                        if kept > size {
                            return Err(Failure { why: Why::Failed, detail: "more came than was announced".into() });
                        }
                        file.write_all(&piece)?;
                        Ok(file)
                    });
                    match written.await {
                        Ok(back) => file = back,
                        Err(Failure { why, detail }) => {
                            teller.failed(why);
                            // The PC reads this between two pieces. Those on their way are dropped by `serve`.
                            return self.say(&Answer::Failed { why, detail }).await;
                        }
                    }
                    teller.so_far(kept);
                }
                Part::Said(Ask::End) if kept == size => {
                    let answer = match aside(move || file.keep()).await {
                        Ok(name) => {
                            teller.done_as(&name);
                            Answer::Saved { name }
                        }
                        Err(Failure { why, detail }) => {
                            teller.failed(why);
                            Answer::Failed { why, detail }
                        }
                    };
                    return self.say(&answer).await;
                }
                Part::Said(Ask::End) => {
                    teller.failed(Why::Failed);
                    return self.say(&Answer::Failed { why: Why::Failed, detail: "some of the file is missing".into() }).await;
                }
                Part::Said(_) => return Err("the PC asked for something in the middle of a file".into()),
            }
        }
    }
}

/// Tells the phone how one file goes. A connection that breaks fails it.
struct Teller {
    phone: Option<Arc<dyn Phone>>,
    number: u64,
    pc: String,
    name: String,
    incoming: bool,
    size: Option<u64>,
    told: Instant,
}

impl Teller {
    fn new(phone: Arc<dyn Phone>, pc: &str, name: &str, incoming: bool, size: Option<u64>, shown: bool) -> Teller {
        Teller { phone: shown.then_some(phone), number: number(), pc: pc.into(), name: name.into(), incoming, size, told: Instant::now() }
    }

    fn tell(&self, going: Going) {
        if let Some(phone) = &self.phone {
            phone.tell(self.number, &self.pc, &self.name, self.incoming, going);
        }
    }

    fn so_far(&mut self, bytes: u64) {
        if self.told.elapsed() >= TELL_EVERY {
            self.told = Instant::now();
            self.tell(Going::On(bytes, self.size));
        }
    }

    fn done(&mut self) {
        self.tell(Going::Done);
        self.phone = None;
    }

    fn done_as(&mut self, name: &str) {
        self.name = name.into();
        self.done();
    }

    fn failed(&mut self, why: Why) {
        self.tell(Going::Failed(why));
        self.phone = None;
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        if self.phone.is_some() {
            self.failed(Why::Failed);
        }
    }
}
