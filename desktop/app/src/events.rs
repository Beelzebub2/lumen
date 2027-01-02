//! What the desktop tells Lumen, and what Lumen gives it to show: the same on every system, though each has its own way
//! to do it (`tray` and `sync::toast` for Windows, their namesakes in `linux` for Linux).

use crate::notes::menu::Pick;

#[derive(Debug)]
pub enum TrayEvent {
    Open,
    /// Open Lumen's own menu, for the icon at this place on the screen.
    Menu { x: i32, y: i32 },
    /// Something in the desktop's menu, which has the same things in it as Lumen's own. On Windows, only the setup's
    /// wish that Lumen quits.
    Pick(Pick),
    /// The clipboard's content changed.
    Clipboard,
    /// The PC was locked (true) or unlocked (false).
    Locked(bool),
    /// The PC resumed from sleep or hibernation.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Resumed,
}

/// What the person did with one of Lumen's notifications.
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// Buttons: (which of the phone's it is, title, takes typed text). Some of the phone's may be left out.
    pub actions: Vec<(usize, &'a str, bool)>,
    pub sound: bool,
    /// It stays until the person does something with it, or Lumen takes it away.
    pub stays: bool,
}
