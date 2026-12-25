//! What the desktop tells Lumen, and what Lumen gives it to show: the same on every system, though each has its own way
//! to do it (`tray` and `sync::toast` for Windows, their namesakes in `linux` for Linux).

#[derive(Debug)]
pub enum TrayEvent {
    Open,
    Settings,
    Ring(String),
    /// Play this PC's sound on that phone, or stop.
    Speaker(String, bool),
    Quit,
    /// The clipboard's content changed.
    Clipboard,
    /// The PC was locked (true) or unlocked (false).
    Locked(bool),
    /// The PC resumed from sleep or hibernation.
    Resumed,
}

/// A linked phone, and what the menu offers for it.
#[derive(Clone, Debug)]
pub struct TrayPhone {
    pub id: String,
    pub name: String,
    pub rings: bool,
    /// It can play this PC's sound.
    pub plays: bool,
    /// It plays this PC's sound now.
    pub speaker: bool,
}

/// What the person did with one of Lumen's notifications.
#[derive(Debug)]
pub enum ToastEvent {
    /// Clicked the notification itself.
    Open { phone: String, key: String },
    /// Pressed button `index` of the phone's buttons, with the typed reply for a reply button.
    Act { phone: String, key: String, index: usize, reply: Option<String> },
    /// Closed it on this PC.
    Dismissed { phone: String, key: String },
}

/// A notification as this PC shows it, once the privacy settings have been applied.
pub struct Shown<'a> {
    pub phone: &'a str,
    pub phone_name: &'a str,
    pub key: &'a str,
    pub app_name: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    /// A PNG of the app's icon on disk.
    pub icon: Option<&'a std::path::Path>,
    /// The phone's buttons: (title, takes typed text).
    pub actions: Vec<(&'a str, bool)>,
    pub sound: bool,
    /// It stays until the person does something with it, or Lumen takes it away.
    pub stays: bool,
}
