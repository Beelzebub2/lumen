//! A phone's notifications as Lumen itself shows them: on cards in a corner of the screen ([`cards`]) and in the menu at
//! Lumen's icon ([`menu`]). Both draw a notification the same way ([`face`]). A [`Note`] is what they get: what the
//! notification says once the privacy settings have been applied, with its pictures read and ready.

pub mod art;
pub mod cards;
mod face;
pub mod menu;
pub mod place;

use lumen_link::message::{Kind, Progress, Role};

use crate::events::{Shown, ToastEvent};
use crate::ui::icons::{self, Icon};
use art::Art;

/// A notification, ready to be shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub phone: String,
    pub key: String,
    /// The app's package name, and what it is called.
    pub app: String,
    pub app_name: String,
    /// Which phone it is on; empty when there is only one it could be.
    pub phone_name: String,
    pub title: String,
    pub body: String,
    /// What the app writes next to its name.
    pub about: String,
    /// When it was posted, in milliseconds since 1970.
    pub time: u64,
    pub kind: Kind,
    /// The app's icon.
    pub icon: Option<Art>,
    pub avatar: Option<Art>,
    pub picture: Option<Art>,
    pub progress: Option<Progress>,
    /// Stands for it where there is no picture.
    pub sign: Option<Sign>,
    pub buttons: Vec<Button>,
    /// The settings keep what it says to themselves.
    pub hidden: bool,
    pub sound: bool,
}

/// One of the phone's buttons, by its place in the phone's list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Button {
    pub index: usize,
    pub title: String,
    /// It takes typed text.
    pub reply: bool,
    pub role: Role,
    /// A round button with this on it, and its title only to be read out.
    pub sign: Option<Sign>,
}

/// Signs for what Lumen itself tells of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Call,
    File,
    Music,
    Previous,
    Play,
    Pause,
    Next,
}

impl Sign {
    fn icon(self) -> &'static Icon {
        match self {
            Sign::Call => &icons::CALL,
            Sign::File => &icons::FILE,
            Sign::Music => &icons::MUSIC,
            Sign::Previous => &icons::PREVIOUS,
            Sign::Play => &icons::PLAY,
            Sign::Pause => &icons::PAUSE,
            Sign::Next => &icons::NEXT,
        }
    }
}

/// What the person did with a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deed {
    Open,
    Press { index: usize, reply: Option<String> },
    Dismiss,
}

impl Note {
    pub fn is(&self, phone: &str, key: &str) -> bool {
        self.phone == phone && self.key == key
    }

    /// Whether both say the same, whenever it was.
    fn says_the_same(&self, other: &Note) -> bool {
        (&self.title, &self.body, &self.picture) == (&other.title, &other.body, &other.picture)
    }

    /// What of it the system's own notifications can show too.
    pub fn shown<'a>(&'a self, icon: Option<&'a std::path::Path>, phone_name: &'a str) -> Shown<'a> {
        let (title, body) = if self.hidden { (&self.app_name, &self.title) } else { (&self.title, &self.body) };
        Shown {
            phone: &self.phone,
            phone_name,
            key: &self.key,
            app_name: &self.app_name,
            title,
            body,
            icon,
            actions: self.buttons.iter().map(|button| (button.index, button.title.as_str(), button.reply)).collect(),
            sound: self.sound,
            stays: self.kind == Kind::Ringing,
        }
    }

    pub fn event(&self, deed: Deed) -> ToastEvent {
        let (phone, key) = (self.phone.clone(), self.key.clone());
        match deed {
            Deed::Open => ToastEvent::Open { phone, key },
            Deed::Press { index, reply } => ToastEvent::Act { phone, key, index, reply },
            Deed::Dismiss => ToastEvent::Dismissed { phone, key },
        }
    }
}

/// How long ago that was, as short as a list has room for.
fn short_ago(now_ms: u64, then_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(then_ms) / 60_000;
    match (then_ms, minutes) {
        (0, _) | (_, 0) => "now".into(),
        (_, 1..60) => format!("{minutes} min"),
        (_, 60..1440) => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_time_reads_naturally() {
        let now = 100 * 86_400_000;
        let ago = |minutes: u64| short_ago(now, now - minutes * 60_000);
        assert_eq!([ago(0), ago(5), ago(59), ago(60), ago(23 * 60), ago(49 * 60)], ["now", "5 min", "59 min", "1 h", "23 h", "2 d"]);
        assert_eq!((short_ago(now, 0), short_ago(now, now + 9_000_000)), ("now".into(), "now".into()));
    }

    #[test]
    fn a_pressed_button_is_the_phones_own() {
        let button = |index, title: &str| Button { index, title: title.into(), ..Default::default() };
        let note = Note { phone: "p".into(), key: "k".into(), buttons: vec![button(0, "Archive"), button(2, "Reply")], ..Default::default() };
        let ToastEvent::Act { phone, key, index, reply } = note.event(Deed::Press { index: 2, reply: Some("Hi".into()) }) else { panic!("not a button") };
        assert_eq!((phone.as_str(), key.as_str(), index, reply.as_deref()), ("p", "k", 2, Some("Hi")));
    }
}
