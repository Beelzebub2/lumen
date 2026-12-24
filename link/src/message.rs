//! What the phone and the PC say once the link is up. Every message is a JSON object tagged by `type`; a side
//! that meets a type it does not know reads it as `Unknown` and carries on, so either app can add a feature
//! before the other knows of it.

use serde::{Deserialize, Serialize};

/// What a side can do, listed in its `hello`.
pub mod features {
    /// The phone sends its notifications; the PC shows them and can act on them.
    pub const NOTIFICATIONS: &str = "notifications";
    /// Copied text goes both ways.
    pub const CLIPBOARD: &str = "clipboard";
    /// This side also takes copied pictures. One without it never gets them: it would read them as empty text.
    pub const PICTURES: &str = "pictures";
    /// The phone sends its battery and Do Not Disturb.
    pub const STATUS: &str = "status";
    /// The phone rings when asked, to be found.
    pub const RING: &str = "ring";
    /// The phone can play the PC's sound; the PC can send it.
    pub const SPEAKER: &str = "speaker";
    /// The phone takes the PC's sound with more than two channels. Phones without it get everything in stereo.
    pub const SURROUND: &str = "surround";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Message {
    /// The first message each way: who this is and what it can do.
    Hello(Hello),
    /// From the PC: what it wants sent, so the phone sends nothing the PC would drop. Sent after `hello` and
    /// again whenever the person changes a setting.
    Wants(Wants),
    /// From the phone: battery and Do Not Disturb, sent when they change.
    Status(Status),
    /// Copied text, or a copied picture, either way.
    Clip(Clip),
    /// From the phone: a notification was posted or updated (the same `key` again).
    Notification(Notification),
    /// From the phone: a notification is gone, dismissed there or by the app.
    NotificationRemoved { key: String },
    /// From the PC: dismiss this notification on the phone too.
    Dismiss { key: String },
    /// From the PC: press one of the notification's buttons, with the typed answer for a reply button.
    Act {
        key: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<String>,
    },
    /// From the PC: open what the notification is about, on the phone.
    Open { key: String },
    /// From the PC: ring the phone at full volume to find it, or stop.
    Ring { on: bool },
    /// The phone as the PC's speaker. From the PC: its sound follows (`on`), or has stopped. From the phone: it
    /// asks for the PC's sound, or wants no more of it. The phone answers an `on` it can't follow with an off.
    Speaker { on: bool },
    /// From the PC, after `speaker`: 20 ms of its sound, one Opus packet (48 kHz) in base64. Nothing is sent while
    /// the PC is silent. `channels` is 2, or 6 (5.1) or 8 (7.1) for a phone that can `surround`; left out, it is 2.
    Sound {
        data: String,
        #[serde(default = "stereo", skip_serializing_if = "is_stereo")]
        channels: u8,
    },
    Ping,
    Pong,
    /// A message this side does not know.
    #[serde(other)]
    Unknown,
}

fn stereo() -> u8 {
    2
}

fn is_stereo(channels: &u8) -> bool {
    *channels == stereo()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hello {
    /// The device's name, as the person named it.
    pub name: String,
    /// The maker and model, such as "Samsung Galaxy A7".
    pub model: String,
    /// The system, such as "Android 14" or "Windows 11".
    pub system: String,
    /// Lumen's version on that side.
    pub app: String,
    /// What this side can do: see `features`.
    pub features: Vec<String>,
    /// What the phone looks like; phones before Lumen 1.5 do not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
}

/// The phone's shape and colours, so the PC can draw that phone. Only what Android tells any app: no pictures.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Look {
    /// The screen held upright, in pixels.
    pub width: u32,
    pub height: u32,
    /// How round the screen's corners are, in pixels, when the phone knows it.
    pub corner: Option<u32>,
    /// Where cameras cut into the screen: left, top, right and bottom, in pixels.
    pub cutouts: Vec<[u32; 4]>,
    /// The wallpaper's main colours as 0xRRGGBB, the strongest first.
    pub colors: Vec<u32>,
}

impl Hello {
    pub fn can(&self, feature: &str) -> bool {
        self.features.iter().any(|item| item == feature)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Wants {
    pub notifications: bool,
    pub clipboard: bool,
    pub status: bool,
    /// Notifications may carry pictures: who one is from, and what it shows. A PC with an older Lumen does not ask for them.
    pub pictures: bool,
    /// Calls and alarms, while they ring.
    pub calls: bool,
    /// What goes on for a while, sent again whenever it changes: players, downloads, timers, directions.
    pub live: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    /// Percent, when the phone knows it.
    pub battery: Option<u8>,
    pub charging: bool,
    /// Do Not Disturb is on.
    pub dnd: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Clip {
    pub text: String,
    /// The text looks like a password or a code: keep it out of clipboard history.
    pub sensitive: bool,
    /// A copied picture instead of text: a PNG or JPEG of at most `MAX_PICTURE` bytes, in base64. Only for a side
    /// that takes `pictures`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

impl Clip {
    pub fn text(text: impl Into<String>, sensitive: bool) -> Clip {
        Clip { text: text.into(), sensitive, picture: None }
    }

    /// `None` when `file` is no picture that can be sent.
    pub fn picture(file: &[u8], sensitive: bool) -> Option<Clip> {
        is_picture(file).then(|| Clip { text: String::new(), sensitive, picture: Some(base64::encode(file)) })
    }

    /// The picture's file, when there is one and it is what it should be.
    pub fn picture_file(&self) -> Option<Vec<u8>> {
        base64::decode(self.picture.as_deref()?).filter(|file| is_picture(file))
    }
}

/// Whether `file` starts like a PNG or a JPEG and is small enough to send.
fn is_picture(file: &[u8]) -> bool {
    file.len() <= crate::MAX_PICTURE && (file.starts_with(b"\x89PNG\r\n\x1a\n") || file.starts_with(b"\xff\xd8\xff"))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Notification {
    /// The phone's key for this notification; the same key again replaces it.
    pub key: String,
    /// The app's package name, such as "com.whatsapp".
    pub app: String,
    /// The app's name, such as "WhatsApp".
    pub app_name: String,
    pub title: String,
    pub text: String,
    /// When it was posted, in milliseconds since 1970.
    pub time: u64,
    /// The app or the person marked it private, or it holds a one-time code: `title` and `text` are empty.
    pub sensitive: bool,
    /// The phone posted it without sound.
    pub silent: bool,
    /// The app's icon as a PNG in base64, sent the first time this app posts on this link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub actions: Vec<Action>,
    #[serde(skip_serializing_if = "is_plain")]
    pub kind: Kind,
    /// What the app writes next to its name, such as the account a mail came to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// Who it is from, or a record's cover: a small PNG or JPEG in base64.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    /// The picture it shows, such as a photo in a chat: a PNG or JPEG in base64, at most `MAX_SHOWN` bytes of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// How far along something is, when it has a bar for that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
}

/// What sort of notification it is, which decides where a PC shows it and for how long. The phone sends each kind but
/// `Plain` only to PCs that ask for it (see [`Wants`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A call or an alarm that rings now, and is there until someone does something about it.
    Ringing,
    /// Something that goes on for a while: a call, a download, a timer, directions.
    Live,
    /// Music or a video that plays, or is paused.
    Player,
    /// Anything else, and kinds this side does not know: it comes once, to be read.
    #[default]
    #[serde(other)]
    Plain,
}

fn is_plain(kind: &Kind) -> bool {
    *kind == Kind::Plain
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Progress {
    /// `None` while the app does not know how long it takes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub percent: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Action {
    /// The phone's id for the button.
    pub id: String,
    pub title: String,
    /// The button takes typed text, such as Reply.
    pub reply: bool,
    #[serde(skip_serializing_if = "is_usual")]
    pub role: Role,
    /// What a player's button shows, such as an arrow for the next song: a small PNG in base64, white on nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// What a button does, where a PC should make it plain to see.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    /// Takes a call.
    Answer,
    /// Turns a call down, or ends it.
    End,
    /// Anything else, and roles this side does not know.
    #[default]
    #[serde(other)]
    Usual,
}

fn is_usual(role: &Role) -> bool {
    *role == Role::Usual
}

/// The file in `text`, when it is a PNG or JPEG that a notification may show.
pub fn shown_file(text: &str) -> Option<Vec<u8>> {
    // Four letters hold three bytes: a file that is too large is not even read.
    (text.len() <= crate::MAX_SHOWN.div_ceil(3) * 4).then(|| base64::decode(text)).flatten().filter(|file| is_picture(file))
}

/// Standard base64, for icons, pictures and sound.
pub mod base64 {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(bytes: &[u8]) -> String {
        let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let value = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
            for index in 0..4 {
                if index <= chunk.len() {
                    text.push(ALPHABET[(value >> (18 - 6 * index) & 63) as usize] as char);
                } else {
                    text.push('=');
                }
            }
        }
        text
    }

    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let text = text.trim_end_matches('=').as_bytes();
        let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
        let mut value = 0u32;
        let mut bits = 0;
        for &c in text {
            let digit = ALPHABET.iter().position(|&letter| letter == c)? as u32;
            value = value << 6 | digit;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                bytes.push((value >> bits) as u8);
                value &= (1 << bits) - 1;
            }
        }
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_tagged_by_type() {
        let text = serde_json::to_string(&Message::Dismiss { key: "0|a|1".into() }).unwrap();
        assert_eq!(text, r#"{"type":"dismiss","key":"0|a|1"}"#);
        let text = serde_json::to_string(&Message::NotificationRemoved { key: "k".into() }).unwrap();
        assert_eq!(text, r#"{"type":"notification-removed","key":"k"}"#);
        let text = serde_json::to_string(&Message::Status(Status { battery: Some(80), charging: true, dnd: false })).unwrap();
        assert_eq!(text, r#"{"type":"status","battery":80,"charging":true,"dnd":false}"#);
    }

    #[test]
    fn the_speaker_messages_read_as_documented() {
        let text = serde_json::to_string(&Message::Speaker { on: true }).unwrap();
        assert_eq!(text, r#"{"type":"speaker","on":true}"#);
        let message: Message = serde_json::from_str(r#"{"type":"sound","data":"+P/+"}"#).unwrap();
        let Message::Sound { data, channels } = message else { panic!("not sound") };
        assert_eq!(base64::decode(&data).as_deref(), Some(&[0xf8, 0xff, 0xfe][..]));
        assert_eq!(channels, 2, "a PC that does not say sends stereo");
        // Stereo reads as it always did, so older phones play it.
        let text = |channels| serde_json::to_string(&Message::Sound { data: "+P/+".into(), channels }).unwrap();
        assert_eq!(text(2), r#"{"type":"sound","data":"+P/+"}"#);
        assert_eq!(text(6), r#"{"type":"sound","data":"+P/+","channels":6}"#);
    }

    #[test]
    fn a_copied_picture_goes_there_and_back() {
        let png = b"\x89PNG\r\n\x1a\nrest";
        let clip = Clip::picture(png, false).unwrap();
        let json = serde_json::to_string(&Message::Clip(clip.clone())).unwrap();
        assert_eq!(serde_json::from_str::<Message>(&json).unwrap(), Message::Clip(clip.clone()));
        assert_eq!(clip.picture_file().as_deref(), Some(&png[..]));
        assert!(Clip::picture(b"\xff\xd8\xff\xe0rest", false).is_some(), "a JPEG");
        assert_eq!(Clip::picture(b"GIF89a", false), None, "another format");
        assert_eq!(Clip { picture: Some("no picture".into()), ..Clip::default() }.picture_file(), None);
        // Text reads as it always did, for apps that know nothing of pictures.
        let json = serde_json::to_string(&Message::Clip(Clip::text("hi", true))).unwrap();
        assert_eq!(json, r#"{"type":"clip","text":"hi","sensitive":true}"#);
    }

    #[test]
    fn the_largest_picture_fits_in_a_message() {
        let mut file = b"\xff\xd8\xff".to_vec();
        file.resize(crate::MAX_PICTURE, 7);
        let clip = Clip::picture(&file, true).unwrap();
        assert!(serde_json::to_vec(&Message::Clip(clip)).unwrap().len() <= crate::MAX_MESSAGE);
        file.push(7);
        assert_eq!(Clip::picture(&file, true), None);
    }

    #[test]
    fn unknown_types_and_missing_fields_are_harmless() {
        let message: Message = serde_json::from_str(r#"{"type":"photos","count":3}"#).unwrap();
        assert_eq!(message, Message::Unknown);
        let message: Message = serde_json::from_str(r#"{"type":"notification","key":"k","title":"Hi","extra":1}"#).unwrap();
        let Message::Notification(notification) = message else { panic!("not a notification") };
        assert_eq!((notification.key.as_str(), notification.title.as_str(), notification.actions.len()), ("k", "Hi", 0));
    }

    #[test]
    fn an_ordinary_notification_reads_as_it_always_did() {
        let notification = Notification { key: "k".into(), actions: vec![Action { id: "0".into(), title: "Reply".into(), reply: true, ..Default::default() }], ..Default::default() };
        let text = serde_json::to_string(&Message::Notification(notification)).unwrap();
        let expected = concat!(
            r#"{"type":"notification","key":"k","app":"","appName":"","title":"","text":"","time":0,"sensitive":false,"silent":false,"#,
            r#""actions":[{"id":"0","title":"Reply","reply":true}]}"#
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn calls_players_and_progress_go_there_and_back() {
        let call = Notification {
            key: "k".into(),
            kind: Kind::Ringing,
            progress: Some(Progress { percent: Some(40) }),
            actions: vec![Action { id: "0".into(), title: "Decline".into(), role: Role::End, ..Default::default() }],
            ..Default::default()
        };
        let text = serde_json::to_string(&Message::Notification(call.clone())).unwrap();
        assert!(text.contains(r#""kind":"ringing""#) && text.contains(r#""progress":{"percent":40}"#) && text.contains(r#""role":"end""#), "{text}");
        assert_eq!(serde_json::from_str::<Message>(&text).unwrap(), Message::Notification(call));
        // What a later phone may add reads as something ordinary.
        let later = r#"{"type":"notification","key":"k","kind":"hologram","progress":{},"actions":[{"id":"1","title":"Wave","role":"wave"}]}"#;
        let Message::Notification(later) = serde_json::from_str(later).unwrap() else { panic!("not a notification") };
        assert_eq!((later.kind, later.actions[0].role, later.progress), (Kind::Plain, Role::Usual, Some(Progress { percent: None })));
    }

    #[test]
    fn a_pc_that_does_not_ask_gets_no_more_than_before() {
        let Message::Wants(wants) = serde_json::from_str(r#"{"type":"wants","notifications":true,"clipboard":true,"status":true}"#).unwrap() else { panic!() };
        assert!(wants.notifications && !wants.pictures && !wants.calls && !wants.live);
    }

    #[test]
    fn a_shown_picture_is_a_picture_and_not_too_large() {
        let png = b"\x89PNG\r\n\x1a\nrest";
        assert_eq!(shown_file(&base64::encode(png)).as_deref(), Some(&png[..]));
        assert_eq!(shown_file(&base64::encode(b"GIF89a")), None);
        let mut large = png.to_vec();
        large.resize(crate::MAX_SHOWN + 3, 0);
        assert_eq!(shown_file(&base64::encode(&large)), None);
    }

    #[test]
    fn base64_goes_there_and_back() {
        for bytes in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 7]] {
            let text = base64::encode(bytes);
            assert_eq!(base64::decode(&text).as_deref(), Some(bytes));
        }
        assert_eq!(base64::encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64::encode(b"fo"), "Zm8=");
        assert_eq!(base64::decode("not base64!"), None);
    }
}
