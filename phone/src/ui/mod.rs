//! The phone's screens, drawn with egui in Lumen's look (the theme, controls and settings cards the Windows app uses
//! too). They draw from a plain description of the state and return what the person asked for, so they don't depend
//! on Android and build anywhere.

mod home;
mod settings;

use std::collections::HashMap;
use std::sync::Arc;

use egui::{pos2, vec2, ColorImage, CornerRadius, Rect, TextureHandle, Ui, UiBuilder};
use lumen_kit::ui::ago;
use lumen_kit::ui::form::{Card, Page, Sizes};
use lumen_kit::ui::icons::{self, Icon};
use lumen_kit::ui::theme;
use lumen_kit::ui::widgets::{self, IconLook, Kind, Look};
use lumen_link::message::{Look as Shape, MediaAction, Player};
use lumen_link::Status;

use crate::meter::Meter;
use crate::store::Settings;

/// Space the system bars take at each edge, in points: the UI keeps its controls out of them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Home,
    Settings,
    Sharing,
    Control,
    Pcs,
    Link,
    Notifications,
    Apps,
    Clipboard,
    Files,
    Texts,
    About,
}

impl Screen {
    fn title(self) -> &'static str {
        match self {
            Screen::Home => "Lumen",
            Screen::Settings => "Settings",
            Screen::Sharing => "Screen sharing",
            Screen::Control => "Control from your PC",
            Screen::Pcs => "Saved PCs",
            Screen::Link => "Link",
            Screen::Notifications => "Notifications",
            Screen::Apps => "Choose apps",
            Screen::Clipboard => "Clipboard",
            Screen::Files => "Files and photos",
            Screen::Texts => "Texts and calls",
            Screen::About => "About",
        }
    }
}

/// Where the person is: the screens they opened, latest last, and how the latest one came in.
pub struct Nav {
    stack: Vec<Screen>,
    /// When the latest screen opened, in egui's seconds.
    since: f64,
    /// Opened forward (slides in from the right), or came back to (from the left).
    forward: bool,
    /// Saved PCs is asking whether to forget every PC.
    confirm_forget_all: bool,
    /// The app icons drawn so far on the page that lists apps, by package name.
    icons: HashMap<String, TextureHandle>,
}

impl Default for Nav {
    fn default() -> Nav {
        Nav { stack: vec![Screen::Home], since: f64::NEG_INFINITY, forward: true, confirm_forget_all: false, icons: HashMap::new() }
    }
}

impl Nav {
    pub fn screen(&self) -> Screen {
        *self.stack.last().unwrap_or(&Screen::Home)
    }

    pub fn open(&mut self, screen: Screen, now: f64) {
        if self.screen() != screen {
            self.stack.push(screen);
            self.since = now;
            self.forward = true;
            self.confirm_forget_all = false;
        }
    }

    /// Goes back one screen. False on the home screen, where Back leaves the app.
    pub fn back(&mut self, now: f64) -> bool {
        if self.stack.len() <= 1 {
            return false;
        }
        self.stack.pop();
        self.since = now;
        self.forward = false;
        self.confirm_forget_all = false;
        self.icons.clear();
        true
    }
}

/// How playing a PC's sound on this phone goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaking {
    Playing,
    /// Android wants a tap before Lumen may play in the background.
    NeedsTap,
    /// Muted while something else plays, such as a call.
    Held,
    /// The link dropped; the PC may come back.
    Waiting,
}

impl Speaking {
    pub fn describe(self, pc: &str) -> String {
        match self {
            Speaking::Playing => "This phone is its speaker.".to_string(),
            Speaking::NeedsTap => "Android needs a tap before this phone may play.".to_string(),
            Speaking::Held => "Muted while this phone plays something else.".to_string(),
            Speaking::Waiting => format!("Waiting for {pc} to come back."),
        }
    }
}

/// Whether PCs watching this phone may control it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Control {
    /// Lumen's accessibility service is off in Android's settings.
    #[default]
    Setup,
    /// The service is on, but the person turned control off in Lumen.
    Off,
    On,
}

/// The PC whose sound plays here.
#[derive(Clone, Debug)]
pub struct Speaker {
    /// The saved PC's ID.
    pub id: String,
    pub name: String,
    pub speaking: Speaking,
}

/// A newer Lumen, and how installing it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Available { version: String },
    Downloading { version: String, percent: u8 },
    /// Handed to Android, which may ask the person before it replaces the app.
    Installing { version: String },
    Failed { version: String, message: String },
}

/// How looking for a newer Lumen goes. One that is found is an [`Update`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Check {
    #[default]
    NotYet,
    Checking,
    /// There was nothing newer, at this time in milliseconds since the epoch.
    Current(u64),
    Failed,
    /// This copy doesn't update itself.
    Never,
}

/// A PC linked now.
#[derive(Clone, Debug)]
pub struct Linked {
    /// The saved PC's ID.
    pub id: String,
    pub name: String,
    /// It can play its sound here.
    pub plays: bool,
    /// It lets this phone be its mouse and keyboard.
    pub remote: bool,
    /// What plays on it, and can be controlled from here.
    pub player: Option<Player>,
}

/// What Android has to allow before a PC may see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Photos,
    Storage,
    Texts,
    Calls,
}

impl Need {
    pub const ALL: [Need; 4] = [Need::Photos, Need::Storage, Need::Texts, Need::Calls];

    /// Its name on the Java side.
    pub fn id(self) -> &'static str {
        match self {
            Need::Photos => "photos",
            Need::Storage => "storage",
            Need::Texts => "texts",
            Need::Calls => "calls",
        }
    }
}

/// An app on this phone.
#[derive(Clone, Debug)]
pub struct App {
    /// Its package name.
    pub app: String,
    pub label: String,
    /// Read after the names, one by one.
    pub icon: Option<Arc<ColorImage>>,
}

/// What the screens show.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub sharing: bool,
    /// Where a browser on the PC opens the phone.
    pub url: Option<String>,
    /// Who watches: a saved PC's name, or an address.
    pub viewers: Vec<String>,
    pub problem: Option<String>,
    pub settings: Settings,
    pub linked: Vec<Linked>,
    pub speaker: Option<Speaker>,
    /// The PC that shows its screen here, by name.
    pub presenting: Option<String>,
    pub update: Option<Update>,
    pub check: Check,
    pub control: Control,
    /// Android keeps accessibility off for apps from a file until the person allows restricted settings.
    pub restricted_settings: bool,
    pub meter: Meter,
    pub status: Option<Status>,
    /// What this phone looks like, for the picture of it.
    pub look: Option<Shape>,
    /// Whether Android lets Lumen read notifications.
    pub notification_access: bool,
    /// Read access to the chosen Screenshots folder.
    pub screenshot_access: bool,
    /// Whether Android allows each of `Need::ALL`.
    pub allowed: [bool; Need::ALL.len()],
    /// Whether Android's battery optimization may pause Lumen in the background.
    pub battery_restricted: bool,
    /// The apps on this phone, once they are read; only while the page that lists them is open.
    pub apps: Option<Arc<Vec<App>>>,
    /// The screen's highest refresh rate, 0 when unknown.
    pub max_fps: u32,
    /// Milliseconds since the epoch.
    pub now_ms: u64,
}

impl View {
    pub fn allows(&self, need: Need) -> bool {
        self.allowed[need as usize]
    }
}

pub type Change = Box<dyn FnOnce(&mut Settings) + Send>;

pub enum Action {
    Share,
    Stop,
    /// A change the person made to the settings.
    Change(Change),
    /// Open Android's page that lets Lumen read notifications.
    NotificationAccess,
    ChooseScreenshots,
    ForgetScreenshots,
    /// Copy the address for the PC's browser, or send it with another app.
    CopyLink,
    SendLink,
    /// Ask a linked PC, by its ID, to play its sound here.
    Play(String),
    /// Start playing now that the person tapped.
    PlayNow,
    StopPlaying,
    /// View the PC's screen.
    Present,
    CheckForUpdates,
    Update,
    /// Ask Android to allow this.
    Allow(Need),
    /// Be the mouse and keyboard of this PC, by its ID.
    Remote(String),
    /// Do this to a PC's player.
    Media { pc: String, player: String, action: MediaAction },
    /// Open Android's Accessibility settings, or its page about Lumen.
    Accessibility,
    AppInfo,
    /// Ask Android to let Lumen run unrestricted in the background.
    BatteryOptimization,
}

fn change(action: &mut Option<Action>, change: impl FnOnce(&mut Settings) + Send + 'static) {
    *action = Some(Action::Change(Box::new(change)));
}

/// Draws the current screen. Returns what the person asked for, if anything.
pub fn draw(ui: &mut Ui, insets: Insets, nav: &mut Nav, view: &View) -> Option<Action> {
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0, theme::BG);
    let now = ui.input(|input| input.time);
    // A screen slides a little and fades in as it opens; with animations off it is just there.
    let duration = theme::motion(0.26);
    let t = if duration <= 0.0 { 1.0 } else { ((now - nav.since) as f32 / duration).clamp(0.0, 1.0) };
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    let eased = theme::ease(t);
    let shift = (1.0 - eased) * 24.0 * if nav.forward { 1.0 } else { -1.0 };
    let area = Rect::from_min_max(full.min + vec2(insets.left, insets.top), full.max - vec2(insets.right, insets.bottom));
    let mut action = None;
    let screen = nav.screen();
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.set_opacity(0.2 + 0.8 * eased);
        action = match screen {
            Screen::Home => home::draw(ui, area, shift, nav, view, now),
            screen => settings::draw(ui, area, shift, nav, view, now, screen),
        };
    });
    action
}

/// The widest a column of cards gets, on tablets and phones held sideways.
const COLUMN: f32 = 560.0;

/// Where a screen's cards go: in the middle of `width` points from `left`.
fn column(left: f32, width: f32) -> Page {
    let inner = (width - 40.0).clamp(200.0, COLUMN);
    Page { left: left + (width - inner) / 2.0, width: inner, sizes: Sizes::TOUCH }
}

/// A painter for the light around what starts at `top`. It shines past the edge of what scrolls, and goes out as its
/// source scrolls away.
fn light(ui: &Ui, top: f32) -> egui::Painter {
    let mut painter = ui.painter().clone();
    let hidden = ui.clip_rect().min.y - top;
    painter.multiply_opacity(1.0 - (hidden / 70.0).clamp(0.0, 1.0));
    painter.set_clip_rect(ui.ctx().content_rect());
    painter
}

/// The round buttons at the top of a screen.
const ROUND: IconLook = IconLook { size: 48.0, icon: 22.0, radius: 24, stroke: 1.8, border: true, danger: false, on: false, dim: false };

/// A button in an [`entry`]: its icon, label and look.
type Choice<'a> = (Option<&'a Icon>, &'a str, Kind);

/// A row that tells what is going on, with what the person can do about it in buttons under the text. Returns the
/// row, and the button that was pressed.
fn entry(ui: &mut Ui, card: &mut Card, id: &str, icon: (&'static Icon, bool), title: &str, detail: &str, buttons: &[Choice]) -> (Rect, Option<usize>) {
    entry_when(ui, card, id, icon, title, detail, buttons, true)
}

/// An [`entry`] whose buttons rest unless `enabled`.
#[allow(clippy::too_many_arguments)]
fn entry_when(
    ui: &mut Ui,
    card: &mut Card,
    id: &str,
    (icon, lit): (&'static Icon, bool),
    title: &str,
    detail: &str,
    buttons: &[Choice],
    enabled: bool,
) -> (Rect, Option<usize>) {
    const TALL: f32 = 46.0;
    let sizes = Sizes::TOUCH;
    card.icon(icon, lit);
    let (title, detail, height) = card.texts(ui, title, detail, 0.0, true);
    let text = (height + sizes.above_below).max(76.0);
    let row = card.row(ui, if buttons.is_empty() { text } else { text + TALL + sizes.side - 4.0 });
    card.paint_texts(ui, Rect::from_min_size(row.min, vec2(row.width(), text)), title, detail, height);
    let mut pressed = None;
    let width = (row.width() - 2.0 * sizes.side + 8.0) / buttons.len().max(1) as f32 - 8.0;
    for (index, (icon, label, kind)) in buttons.iter().enumerate() {
        let left = row.min.x + sizes.side + (width + 8.0) * index as f32;
        let button = Rect::from_min_size(pos2(left, row.min.y + text - 4.0), vec2(width, TALL));
        let look = Look { height: TALL, radius: 15, font: egui::FontId { size: 15.0, ..Look::small(*kind).font }, ..Look::small(*kind) };
        if ui.push_id(("entry", id, index), |ui| widgets::button_with(ui, button, *icon, label, &look, enabled)).inner.clicked() {
            pressed = Some(index);
        }
    }
    (row, pressed)
}

/// A newer Lumen: a button to install it, or how that goes.
fn update_card(ui: &mut Ui, page: &Page, update: &Update, action: &mut Option<Action>) {
    let mut card = Card::begin(ui, page);
    let icon = (&icons::DOWNLOAD, true);
    let pressed = match update {
        Update::Available { version } => {
            let title = format!("Lumen {version} is ready");
            entry(ui, &mut card, "update", icon, &title, "It downloads from GitHub, then Android installs it.", &[(None, "Update", Kind::Primary)]).1
        }
        Update::Downloading { version, percent } => {
            let (row, _) = entry(ui, &mut card, "update", icon, &format!("Downloading Lumen {version}"), &format!("{percent}%"), &[]);
            let track = Rect::from_min_size(pos2(row.min.x + 18.0, row.max.y - 1.0), vec2(row.width() - 36.0, 5.0));
            ui.add_space(22.0);
            let done = track.width() * (*percent).min(100) as f32 / 100.0;
            ui.painter().rect_filled(track, CornerRadius::same(2), theme::HIGH);
            ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(done, track.height())), CornerRadius::same(2), theme::AMBER);
            None
        }
        Update::Installing { version } => {
            entry(ui, &mut card, "update", icon, &format!("Installing Lumen {version}"), "Android may ask you to confirm. Lumen closes when it is done.", &[]).1
        }
        Update::Failed { version, message } => {
            entry(ui, &mut card, "update", icon, &format!("Lumen {version} wasn't installed"), message, &[(None, "Try again", Kind::Ghost)]).1
        }
    };
    card.end(ui);
    ui.add_space(GAP);
    if pressed.is_some() {
        *action = Some(Action::Update);
    }
}

/// Whether this is the newest Lumen, and a button to look now. An [`update_card`] takes its place when there is a newer
/// one.
fn check_card(ui: &mut Ui, page: &Page, check: Check, now_ms: u64, action: &mut Option<Action>) {
    let checked;
    let (title, detail) = match check {
        Check::NotYet => ("Updates", "Lumen looks for a newer version when it opens."),
        Check::Checking => ("Checking for updates…", "Asking GitHub for the latest version."),
        Check::Current(at) => {
            checked = format!("Checked {}.", ago(now_ms, at));
            ("Lumen is up to date", checked.as_str())
        }
        Check::Failed => ("Couldn't check for updates", "Check the connection, or try again later."),
        Check::Never => ("Updates", "This is a test build. It doesn't update itself."),
    };
    let button = [(None, "Check for updates", Kind::Ghost)];
    let buttons: &[Choice] = if check == Check::Never { &[] } else { &button };
    let mut card = Card::begin(ui, page);
    if entry_when(ui, &mut card, "check", (&icons::DOWNLOAD, false), title, detail, buttons, check != Check::Checking).1.is_some() {
        *action = Some(Action::CheckForUpdates);
    }
    card.end(ui);
    ui.add_space(GAP);
}

/// Between cards.
const GAP: f32 = 16.0;

/// "123 456", easier to read out than "123456".
fn spaced_pin(pin: &str) -> String {
    if pin.len() == 6 && pin.is_ascii() {
        format!("{} {}", &pin[..3], &pin[3..])
    } else {
        pin.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_walks_the_screens_and_stops_at_home() {
        let mut nav = Nav::default();
        nav.open(Screen::Settings, 1.0);
        nav.open(Screen::Link, 2.0);
        nav.open(Screen::Notifications, 3.0);
        assert_eq!(nav.screen(), Screen::Notifications);
        assert!(nav.back(4.0));
        assert_eq!(nav.screen(), Screen::Link);
        assert!(nav.back(5.0));
        assert!(nav.back(6.0));
        assert_eq!(nav.screen(), Screen::Home);
        assert!(!nav.back(7.0));
    }
}
