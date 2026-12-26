//! The phone's second connection: files both ways, photos, folders and text messages. It is apart from the link, so
//! a large file never holds up a notification or the sound, and it is only open while it is used.
//!
//! The PC connects to `PATH` and proves who it is as on the link, with proofs and keys that count only here
//! (`Channel::Data`). Then it asks and the phone answers, one thing at a time; for two files at once the PC connects
//! twice. Every frame is sealed like the link's. Inside, the first byte tells an `Ask` or `Answer` in JSON from a piece
//! of a file.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::secure::{LinkError, Session};

/// The WebSocket path on the phone.
pub const PATH: &str = "/data";

/// How much of a file goes in one frame, at most.
pub const CHUNK: usize = 256 * 1024;

/// The phone closes a connection the PC asked nothing on for this long.
pub const IDLE: std::time::Duration = std::time::Duration::from_secs(120);

/// From the PC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Ask {
    /// The newest photos and videos, or the ones just older than the one named. Answered with `Photos`.
    Photos {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
        count: u32,
    },
    /// What is in a folder; the phone's storage itself for an empty path. Answered with `Folder`.
    Folder { path: String },
    /// Send me this. Answered with `File`, its bytes, and `End`.
    Get { what: What },
    /// Keep this file. Answered with `Ready`; then its bytes and `End`, answered with `Saved`.
    Put {
        name: String,
        size: u64,
        to: Place,
        /// When it was last changed, in milliseconds since 1970.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified: Option<u64>,
    },
    /// The end of the file being put.
    End,
    /// The conversations with the latest texts. Answered with `Conversations`.
    Conversations { count: u32 },
    /// The latest texts in a conversation, or the ones just older than the time given. Answered with `Texts`.
    Texts {
        conversation: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
        count: u32,
    },
    /// Send a text. Answered with `Sent` once it is on its way.
    Text { to: String, text: String },
    /// People in the phone's contacts whose name or number has this in it. Answered with `People`.
    People { search: String },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "of", rename_all = "kebab-case")]
pub enum What {
    /// A file the person sent from the phone (`crate::message::Offered`).
    Offered { id: String },
    Photo { id: String },
    /// A smaller picture of a photo or video: a JPEG that fits in a square of `side` pixels, 2048 at most.
    Thumbnail { id: String, side: u32 },
    /// The wallpaper with this number (`crate::message::Look`): a JPEG in the shape of the screen held upright that fits
    /// in a square of `side` pixels, 2048 at most.
    Wallpaper { id: u32, side: u32 },
    /// A file in the phone's storage.
    Path { path: String },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "in", rename_all = "kebab-case")]
pub enum Place {
    /// Lumen's own folder in the phone's downloads, or a folder in it when a whole folder is sent: "Trip/Day 1".
    Downloads {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        folder: String,
    },
    /// A folder in the phone's storage.
    Path { path: String },
    #[serde(other)]
    Unknown,
}

/// From the phone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Answer {
    Photos { photos: Vec<Photo>, more: bool },
    Folder {
        entries: Vec<Entry>,
        /// There is more in it than the phone lists.
        #[serde(default)]
        more: bool,
    },
    /// The file asked for: its bytes follow.
    File {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modified: Option<u64>,
    },
    /// All of the file was sent.
    End,
    /// The file may come.
    Ready,
    /// The file was kept, under this name.
    Saved { name: String },
    Conversations { conversations: Vec<Conversation> },
    Texts { texts: Vec<Text>, more: bool },
    Sent,
    People { people: Vec<Person> },
    /// It did not work. In the middle of a file, no more of it comes.
    Failed {
        why: Why,
        /// What the system said, when there is more to say than `why`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Why {
    /// The person turned this off in Lumen on the phone.
    Off,
    /// Android has not been told to allow it.
    NotAllowed,
    /// It is not there, or no more.
    Gone,
    /// There is no room for it.
    Full,
    /// Anything else, and what a newer phone adds.
    #[serde(other)]
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Photo {
    pub id: String,
    pub name: String,
    /// When it was taken, or else came to the phone, in milliseconds since 1970.
    pub time: u64,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    /// How long a video is, in milliseconds. `None` for a photo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<u64>,
}

/// A file or folder in the phone's storage.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub folder: bool,
    pub size: u64,
    pub modified: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub people: Vec<Person>,
    /// The start of the latest text.
    pub latest: String,
    pub time: u64,
    pub unread: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Person {
    /// As in the phone's contacts; empty for someone who is not there.
    pub name: String,
    pub number: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Text {
    pub id: String,
    /// It was sent from this phone.
    pub mine: bool,
    /// Who sent it, in a group.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
    pub text: String,
    pub time: u64,
    pub state: Sending,
    /// How many pictures and other files came with it. They are only seen on the phone.
    #[serde(skip_serializing_if = "is_none")]
    pub attached: u32,
}

fn is_none(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sending {
    OnItsWay,
    Failed,
    /// It arrived here, or left.
    #[default]
    #[serde(other)]
    Done,
}

/// What a frame holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Part<T> {
    Said(T),
    Bytes(Vec<u8>),
}

const SAID: u8 = 0;
const BYTES: u8 = 1;

impl Session {
    /// The binary frame for an `Ask` or an `Answer`.
    pub fn say(&mut self, what: &impl Serialize) -> Vec<u8> {
        let mut plain = vec![SAID];
        serde_json::to_writer(&mut plain, what).expect("what is said always serialises");
        self.seal_bytes(&plain)
    }

    /// The binary frame for a piece of a file, of at most `CHUNK` bytes.
    pub fn piece(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut plain = Vec::with_capacity(bytes.len() + 1);
        plain.push(BYTES);
        plain.extend_from_slice(bytes);
        self.seal_bytes(&plain)
    }

    /// What is in a binary frame. Any error ends the connection.
    pub fn read<T: DeserializeOwned>(&mut self, frame: &[u8]) -> Result<Part<T>, LinkError> {
        let mut plain = self.open_bytes(frame)?;
        match plain.first() {
            Some(&SAID) => serde_json::from_slice(&plain[1..]).map(Part::Said).map_err(|_| LinkError::Malformed),
            Some(&BYTES) => {
                plain.remove(0);
                Ok(Part::Bytes(plain))
            }
            _ => Err(LinkError::Malformed),
        }
    }
}

/// The longest name a file gets, in bytes: file systems stop at 255, and a number may be added.
const LONGEST_NAME: usize = 200;

/// `name` as a file can be called on any system: only the name, without folders, and nothing a system reads as more
/// than a name. What the other side calls a file never decides where it goes.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let mut safe: String = last
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || hidden(c) { '_' } else { c })
        .collect();
    // Windows drops dots and spaces at the end by itself; a leading dot hides the file elsewhere.
    safe = safe.trim().trim_end_matches(['.', ' ']).trim_start_matches('.').trim_start().to_string();
    if safe.is_empty() {
        return "file".into();
    }
    let (stem, _) = split_name(&safe);
    let reserved = ["CON", "PRN", "AUX", "NUL"].iter().any(|word| stem.eq_ignore_ascii_case(word))
        || (stem.len() == 4 && ["COM", "LPT"].iter().any(|port| stem.get(..3).is_some_and(|head| head.eq_ignore_ascii_case(port))) && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        safe = format!("_{safe}");
    }
    if safe.len() > LONGEST_NAME {
        let (stem, ending) = split_name(&safe);
        let ending = if ending.len() <= 20 { ending } else { "" };
        let mut end = LONGEST_NAME - ending.len();
        while !stem.is_char_boundary(end.min(stem.len())) {
            end -= 1;
        }
        safe = format!("{}{ending}", &stem[..end.min(stem.len())]);
    }
    safe
}

/// Letters that turn text around or cannot be seen: "exe.jpg" could be made of "gpj.exe" with them.
fn hidden(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// A name and its ending, such as "photo" and ".jpg".
fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// `name` with a number before its ending, for when the name is taken: "photo (2).jpg".
pub fn numbered(name: &str, number: u32) -> String {
    let (stem, ending) = split_name(name);
    format!("{stem} ({number}){ending}")
}

/// A folder inside another, each part of it safe. Empty when there is none.
pub fn safe_folder(folder: &str) -> String {
    let parts = folder.split(['/', '\\']).filter(|part| !part.is_empty() && *part != "." && *part != "..");
    parts.map(safe_name).take(16).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secure::{Channel, PcHandshake, PhoneHandshake, Saved};
    use crate::Hand;

    fn pc_1() -> Saved {
        Saved { pc: "pc-1".into(), key: [7; 32], fresh: true }
    }

    fn sessions() -> (Session, Session) {
        let (phone, challenge) = PhoneHandshake::start(Channel::Data, "phone-1", None);
        let (pc, hello) = PcHandshake::answer(Channel::Data, &challenge, "phone-1", &pc_1()).unwrap();
        let proven = phone.finish(&hello, &[pc_1()], |_| Ok(())).ok().unwrap();
        (pc.finish(&proven.reply).unwrap(), proven.session)
    }

    #[test]
    fn asks_answers_and_bytes_go_there_and_back() {
        let (mut pc, mut phone) = sessions();
        let ask = Ask::Get { what: What::Photo { id: "7".into() } };
        assert_eq!(phone.read(&pc.say(&ask)).unwrap(), Part::Said(ask));
        let answer = Answer::File { name: "a.jpg".into(), size: Some(3), modified: None };
        assert_eq!(pc.read(&phone.say(&answer)).unwrap(), Part::Said(answer));
        assert_eq!(pc.read::<Answer>(&phone.piece(b"abc")).unwrap(), Part::Bytes(b"abc".to_vec()));
        assert_eq!(pc.read::<Answer>(&phone.piece(&vec![1; CHUNK])).unwrap(), Part::Bytes(vec![1; CHUNK]));
        let frame = phone.piece(b"abc");
        assert!(pc.read::<Answer>(&frame).is_ok());
        assert_eq!(pc.read::<Answer>(&frame), Err(LinkError::Sealed), "the same piece twice");
    }

    #[test]
    fn asks_read_as_documented() {
        let there_and_back = |ask: Ask, json: &str| {
            assert_eq!(serde_json::to_string(&ask).unwrap(), json);
            assert_eq!(serde_json::from_str::<Ask>(json).unwrap(), ask);
        };
        there_and_back(Ask::Photos { before: None, count: 60 }, r#"{"type":"photos","count":60}"#);
        there_and_back(Ask::Get { what: What::Thumbnail { id: "3".into(), side: 256 } }, r#"{"type":"get","what":{"of":"thumbnail","id":"3","side":256}}"#);
        there_and_back(Ask::Get { what: What::Wallpaper { id: 3, side: 256 } }, r#"{"type":"get","what":{"of":"wallpaper","id":3,"side":256}}"#);
        there_and_back(
            Ask::Put { name: "a".into(), size: 1, to: Place::Downloads { folder: String::new() }, modified: None },
            r#"{"type":"put","name":"a","size":1,"to":{"in":"downloads"}}"#,
        );
        assert_eq!(serde_json::from_str::<Ask>(r#"{"type":"dance"}"#).unwrap(), Ask::Unknown);
        assert_eq!(serde_json::from_str::<Answer>(r#"{"type":"failed","why":"tired"}"#).unwrap(), Answer::Failed { why: Why::Failed, detail: String::new() });
    }

    #[test]
    fn a_handshake_for_the_link_opens_no_data_connection() {
        let (phone, challenge) = PhoneHandshake::start(Channel::Link, "phone-1", None);
        let (_, hello) = PcHandshake::answer(Channel::Data, &challenge, "phone-1", &pc_1()).unwrap();
        assert!(matches!(phone.finish(&hello, &[pc_1()], |_| Ok(())), Err(Hand::Error { .. })));
    }

    #[test]
    fn names_stay_names() {
        for (name, safe) in [
            ("photo.jpg", "photo.jpg"),
            ("../../etc/passwd", "passwd"),
            ("C:\\Windows\\system32\\evil.dll", "evil.dll"),
            ("..", "file"),
            ("", "file"),
            ("a:b?.txt", "a_b_.txt"),
            (".bashrc", "bashrc"),
            ("report. . ", "report"),
            ("nul.txt", "_nul.txt"),
            ("COM1", "_COM1"),
            ("COMET.txt", "COMET.txt"),
            ("gpj\u{202e}.exe", "gpj_.exe"),
            ("Olá mundo.pdf", "Olá mundo.pdf"),
        ] {
            assert_eq!(safe_name(name), safe, "{name:?}");
        }
        let long = safe_name(&format!("{}.jpeg", "é".repeat(300)));
        assert!(long.len() <= LONGEST_NAME && long.ends_with("é.jpeg"), "{long}");
        assert!(safe_name(&"x".repeat(999)).len() <= LONGEST_NAME);
        assert_eq!(numbered("photo.tar.gz", 2), "photo.tar (2).gz");
        assert_eq!(numbered("notes", 3), "notes (3)");
        assert_eq!(safe_folder("Trip/../Day 1\\x"), "Trip/Day 1/x");
        assert_eq!(safe_folder("/../"), "");
    }
}
