//! What Lumen and its panel in Start tell each other: one JSON object per line. Lumen's app compiles this same file.
//! Lumen sends the whole [`State`] each time something in it changes, and the panel answers with an [`Act`] when the
//! person presses something. Both sides normally come from the same build; preserve existing JSON shapes for a helper that is still loaded.

use serde::{Deserialize, Serialize};

/// How many notifications fit; more would only push the first ones out of sight.
pub const RECENT: usize = 8;

/// The message Lumen sends Start's window to have the panel's module start there. It carries Lumen's process id.
pub const ATTACH: &str = "LumenStartPanel";

/// The pipe Lumen writes its state to.
pub fn state_pipe(lumen: u32) -> String {
    format!(r"\\.\pipe\lumen-start-{lumen}-state")
}

/// The pipe the panel writes what was pressed to.
pub fn act_pipe(lumen: u32) -> String {
    format!(r"\\.\pipe\lumen-start-{lumen}-acts")
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Saved phones, the one to show first at the front.
    pub phones: Vec<Phone>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Phone {
    pub id: String,
    pub name: String,
    /// What it is doing, in a few words.
    pub status: String,
    /// It can be reached now: linked, or sharing its screen.
    pub here: bool,
    pub battery: Option<u8>,
    pub charging: bool,
    pub picture: Picture,
    pub screen: Screen,
    /// Whether it can be made to ring. Keep this bool compatible with older Start helpers.
    pub ring: bool,
    /// Optional state understood by newer helpers; absent on older PCs.
    #[serde(default)]
    pub ringing: bool,
    pub speaker: Speaker,
    /// Its notifications, newest first and at most [`RECENT`], with what the privacy settings let them say.
    pub recent: Vec<Recent>,
}

/// Whether the phone's screen can be shown on the PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Screen {
    /// The phone does not share it now.
    #[default]
    Off,
    Ready,
    /// It has a window of its own already.
    Open,
}

/// Whether the phone can play the PC's sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Speaker {
    #[default]
    Unable,
    Ready,
    Playing,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub key: String,
    pub title: String,
    pub text: String,
    /// The app's icon, as a file on this PC.
    pub icon: Option<String>,
}

/// How to draw the phone. Lengths are in widths of its screen, and colours are 0xRRGGBB.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    /// How tall the screen is.
    pub height: f32,
    /// How round the screen's corners are, and the phone's own.
    pub corner: f32,
    pub round: f32,
    /// The black edges beside the screen, and those above and below it.
    pub side: f32,
    pub ends: f32,
    /// The holes cameras make in the screen: left, top, width and height.
    pub cameras: Vec<[f32; 4]>,
    /// The screen's colours from top to bottom.
    pub colors: [u32; 3],
    /// Whether the phone can be reached now (dimmed while away).
    #[serde(default)]
    pub lit: bool,
    /// The phone's wallpaper as base64 JPEG, when it shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallpaper: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Act {
    /// Show the phone's screen.
    Screen(String),
    /// Legacy start action, retained for already-loaded older helpers.
    Ring(String),
    /// Ring the phone at full volume to find it, or stop.
    SetRing(String, bool),
    /// Play the PC's sound on the phone, or stop.
    Speaker(String, bool),
    /// Open what a notification is about, on the phone.
    Notification { phone: String, key: String },
    /// Open Lumen's window.
    Lumen,
    /// Open Lumen's settings.
    Settings,
    /// The panel is in Start now.
    Shown,
    /// Start shows no panel that Lumen could take the place of.
    NoRoom,
    /// Something went wrong in the panel, for Lumen's log.
    Problem(String),
}
