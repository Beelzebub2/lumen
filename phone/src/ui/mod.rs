//! The phone's screens, drawn with egui in Lumen's look (the theme, controls and settings cards the Windows app uses
//! too). They draw from a plain description of the state and return what the person asked for, so they don't depend
//! on Android and build anywhere.

mod access;
mod home;
mod pcs;
mod scene;
mod settings;

use std::collections::HashMap;
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, ColorImage, CornerRadius, Id, Rect, Role, Sense, TextureHandle, Ui, UiBuilder, WidgetInfo};
use lumen_kit::ui::ago;
use lumen_kit::ui::form::{Card, Page, Sizes};
use lumen_kit::ui::icons::{self, Icon};
use lumen_kit::ui::theme;
use lumen_kit::ui::widgets::{self, mix, IconLook, Kind, Look};
use lumen_link::message::{Look as Shape, MediaAction, Player};
use lumen_link::Status;

use crate::meter::Meter;
use crate::store::Settings;

pub use access::KEEP_COMMAND;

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
    /// Turning on Lumen's accessibility service.
    Access,
    /// Keeping it on after updates.
    KeepAccess,
    Pcs,
    Link,
    Notifications,
    Apps,
    Clipboard,
    Files,
    Texts,
    Shortcuts,
    About,
}

impl Screen {
    fn title(self) -> &'static str {
        match self {
            Screen::Home => "Lumen",
            Screen::Settings => "Settings",
            Screen::Sharing => "Screen sharing",
            Screen::Control => "Control from your PC",
            Screen::Access => "Accessibility access",
            Screen::KeepAccess => "Stay on after updates",
            Screen::Pcs => "PCs",
            Screen::Link => "Link",
            Screen::Notifications => "Notifications",
            Screen::Apps => "Choose apps",
            Screen::Clipboard => "Clipboard",
            Screen::Files => "Files and photos",
            Screen::Texts => "Texts and calls",
            Screen::Shortcuts => "Shortcuts",
            Screen::About => "About",
        }
    }

    /// Whether it is one of the pages in the bar, which are always one tap away.
    fn is_tab(self) -> bool {
        TABS.iter().any(|(screen, ..)| *screen == self)
    }
}

/// The pages in the bar.
const TABS: [(Screen, &str, &Icon); 3] =
    [(Screen::Home, "Home", &icons::HOUSE), (Screen::Pcs, "PCs", &icons::DESKTOP), (Screen::Settings, "Settings", &icons::SETTINGS)];

/// How the latest screen came in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entrance {
    /// Opened: it slides in from the right.
    Forward,
    /// Came back to: from the left.
    Back,
    /// Picked in the bar: it fades in where it is.
    Tab,
}

/// Where the person is: the screens they opened, latest last, and how the latest one came in.
pub struct Nav {
    stack: Vec<Screen>,
    /// When the latest screen opened, in egui's seconds.
    since: f64,
    entrance: Entrance,
    /// The PC on the PCs page whose options are open, by its ID.
    opened_pc: Option<String>,
    /// The PCs page is asking whether to forget every PC.
    confirm_forget_all: bool,
    /// The app icons drawn so far on the page that lists apps, by package name.
    icons: HashMap<String, TextureHandle>,
}

impl Default for Nav {
    fn default() -> Nav {
        Nav {
            stack: vec![Screen::Home],
            since: f64::NEG_INFINITY,
            entrance: Entrance::Tab,
            opened_pc: None,
            confirm_forget_all: false,
            icons: HashMap::new(),
        }
    }
}

impl Nav {
    pub fn screen(&self) -> Screen {
        *self.stack.last().unwrap_or(&Screen::Home)
    }

    pub fn open(&mut self, screen: Screen, now: f64) {
        if self.screen() == screen {
            return;
        }
        if screen.is_tab() {
            // Back goes from any of them to the home screen, and leaves from there.
            self.stack = if screen == Screen::Home { vec![screen] } else { vec![Screen::Home, screen] };
            self.enter(Entrance::Tab, now);
        } else {
            self.stack.push(screen);
            self.enter(Entrance::Forward, now);
        }
    }

    /// Goes to a page from outside Lumen, such as a notification. Back then leads to the home screen.
    pub fn show(&mut self, screen: Screen, now: f64) {
        if self.screen() != screen {
            self.stack = vec![Screen::Home, screen];
            self.enter(Entrance::Forward, now);
        }
    }

    /// Goes back one screen. False on the home screen, where Back leaves the app.
    pub fn back(&mut self, now: f64) -> bool {
        if self.stack.len() <= 1 {
            return false;
        }
        let from_tab = self.stack.pop().is_some_and(Screen::is_tab);
        self.enter(if from_tab { Entrance::Tab } else { Entrance::Back }, now);
        true
    }

    /// Another screen shows: a question left unanswered on the last one is taken back.
    fn enter(&mut self, entrance: Entrance, now: f64) {
        self.since = now;
        self.entrance = entrance;
        self.opened_pc = None;
        self.confirm_forget_all = false;
        if entrance != Entrance::Forward {
            self.icons.clear();
        }
    }
}

/// Where Remote Link stands for one PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remote {
    /// Turning it on.
    Starting,
    /// Waits for the person to type this code on GitHub's page.
    Code(String),
    /// It could not be turned on.
    Failed(&'static str),
    /// It is on, but the server can't be used now.
    Trouble(&'static str),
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

/// Why Lumen's accessibility service doesn't run, while it doesn't.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    /// The person hasn't turned it on.
    #[default]
    Off,
    /// It ran until Android turned it off, as some phones do when Lumen updates.
    Lost,
    /// Android's settings say it is on, but Android didn't start it again.
    Stuck,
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
    /// It is on another network, and linked through a server.
    pub away: bool,
    /// It lets this phone be its mouse and keyboard.
    pub remote: bool,
    /// It shows this phone its screen, to touch.
    pub screen: bool,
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
    Wallpaper,
}

impl Need {
    pub const ALL: [Need; 5] = [Need::Photos, Need::Storage, Need::Texts, Need::Calls, Need::Wallpaper];

    /// Its name on the Java side.
    pub fn id(self) -> &'static str {
        match self {
            Need::Photos => "photos",
            Need::Storage => "storage",
            Need::Texts => "texts",
            Need::Calls => "calls",
            Need::Wallpaper => "wallpaper",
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
    /// While `control` is still to be set up: why, and whether the person came back from Android's settings without
    /// turning it on.
    pub access: Access,
    pub access_tried: bool,
    /// Lumen may turn its accessibility service on by itself.
    pub turns_itself_on: bool,
    /// The phone's settings are Samsung's.
    pub samsung: bool,
    /// Android keeps accessibility off for apps from a file until the person allows restricted settings.
    pub restricted_settings: bool,
    /// Android can add Lumen's Quick Settings tile when Lumen asks.
    pub adds_tile: bool,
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
    /// Where Remote Link stands, by the saved PC's ID.
    pub remote: std::collections::HashMap<String, Remote>,
    /// The screen's highest refresh rate, 0 when unknown.
    pub max_fps: u32,
    /// Milliseconds since the epoch.
    pub now_ms: u64,
}

impl View {
    pub fn allows(&self, need: Need) -> bool {
        self.allowed[need as usize]
    }

    /// Whether control, or sending copies right away, worked and then stopped without the person's doing.
    pub fn lost_control(&self) -> bool {
        self.control == Control::Setup && self.access != Access::Off && self.settings.uses_control()
    }
}

pub type Change = Box<dyn FnOnce(&mut Settings) + Send>;

/// What the person can put outside Lumen. Widgets.java knows the numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// The Quick Settings tile.
    Tile = 0,
    /// The widgets.
    Pc = 1,
    Share = 2,
    Sound = 3,
}

pub enum Action {
    Share,
    Stop,
    /// A change the person made to the settings.
    Change(Change),
    /// Open Android's page that lets Lumen read notifications.
    NotificationAccess,
    /// Turn on Remote Link for a saved PC, by its ID: on Lumen's server, or on another one the person names.
    RemoteOn(String),
    RemoteElsewhere(String),
    /// Copy the sign-in code and open GitHub's page for it.
    RemoteCode(String),
    RemoteCancel(String),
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
    /// Open this PC's screen here, by its ID, to see and touch it.
    Desk(String),
    /// Do this to a PC's player.
    Media { pc: String, player: String, action: MediaAction },
    /// Turn on Lumen's accessibility service, or lead the person to its switch in Android's settings.
    TurnOnControl,
    /// Copy the command that lets Lumen turn it on by itself, or send it with another app.
    CopyKeepCommand,
    SendKeepCommand,
    /// Open Android's Accessibility settings, or its page about Lumen.
    Accessibility,
    AppInfo,
    /// Ask Android to let Lumen run unrestricted in the background.
    BatteryOptimization,
    /// Ask Android to add the tile or a widget.
    Add(Shortcut),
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
    let shift = (1.0 - eased)
        * match nav.entrance {
            Entrance::Forward => 24.0,
            Entrance::Back => -24.0,
            Entrance::Tab => 0.0,
        };
    let mut area = Rect::from_min_max(full.min + vec2(insets.left, insets.top), full.max - vec2(insets.right, insets.bottom));
    let sideways = area.width() > area.height() && area.width() >= 600.0;
    let screen = nav.screen();
    // The bar stands below the page, or beside it on a phone held sideways.
    let bar = screen.is_tab().then(|| if sideways { area.split_left_right_at_x(area.min.x + RAIL).0 } else { area.split_top_bottom_at_y(area.max.y - BAR).1 });
    match bar {
        Some(bar) if sideways => area.min.x = bar.max.x,
        Some(bar) => area.max.y = bar.min.y,
        None => {}
    }
    let mut action = None;
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.set_opacity(0.15 + 0.85 * eased);
        action = match screen {
            Screen::Home => home::draw(ui, area, sideways, nav, view, now),
            screen => settings::draw(ui, area, shift, nav, view, now, screen),
        };
    });
    if let Some(bar) = bar {
        tabs(ui, bar, full, sideways, nav, view, now);
    }
    action
}

/// The bar's height below a page, and its width beside one.
const BAR: f32 = 76.0;
const RAIL: f32 = 92.0;

/// The bar with the pages that are always one tap away.
fn tabs(ui: &mut Ui, rect: Rect, full: Rect, sideways: bool, nav: &mut Nav, view: &View, now: f64) {
    let ground = if sideways { Rect::from_min_max(full.min, pos2(rect.max.x, full.max.y)) } else { Rect::from_min_max(pos2(full.min.x, rect.min.y), full.max) };
    ui.painter().rect_filled(ground, 0, Color32::from_rgb(0x15, 0x14, 0x11));
    let count = TABS.len() as f32;
    // Close together in the middle of a wide screen, where a thumb reaches all of them.
    let each = if sideways { vec2(rect.width(), 84.0) } else { vec2((rect.width() / count).min(150.0), rect.height()) };
    let start = if sideways { pos2(rect.min.x, rect.center().y - each.y * count / 2.0) } else { pos2(rect.center().x - each.x * count / 2.0, rect.min.y) };
    for (index, (screen, label, icon)) in TABS.into_iter().enumerate() {
        let step = if sideways { vec2(0.0, each.y) } else { vec2(each.x, 0.0) };
        let cell = Rect::from_min_size(start + step * index as f32, each);
        let id = Id::unique(("tab", index));
        let response = ui.interact(cell, id, Sense::click());
        let selected = nav.screen() == screen;
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, label));
        let on = theme::ease(ui.ctx().animate_bool_with_time(id.with("on"), selected, theme::motion(0.25)));
        let press = ui.ctx().animate_bool_with_time(id.with("press"), response.is_pointer_button_down_on(), theme::motion(0.12));
        let painter = ui.painter();
        let center = pos2(cell.center().x, cell.center().y - 11.0);
        let pill = Rect::from_center_size(center, vec2(64.0 * (0.6 + 0.4 * on.max(press)), 34.0));
        painter.rect_filled(pill, CornerRadius::same(17), mix(theme::HIGH.gamma_multiply(press), theme::AMBER, on));
        icons::paint(painter, Rect::from_center_size(center, vec2(22.0, 22.0)), icon, mix(theme::MUTED, theme::ON_AMBER, on), 1.7);
        let font = if selected { theme::semibold(12.5) } else { theme::medium(12.5) };
        painter.text(pos2(center.x, center.y + 30.0), Align2::CENTER_CENTER, label, font, mix(theme::MUTED, theme::TEXT, on));
        // Something goes on there, seen from the other pages.
        let busy = match screen {
            Screen::Home => view.sharing.then_some(theme::LIVE),
            Screen::Pcs => view.presenting.is_some().then_some(theme::AMBER),
            _ => None,
        };
        if let Some(color) = busy.filter(|_| !selected) {
            painter.circle_filled(center + vec2(13.0, -10.0), 4.5, color);
        }
        widgets::focus_ring(ui, &response, pill, 17);
        if response.clicked() {
            nav.open(screen, now);
        }
    }
}

/// The widest a column of cards gets, on tablets and phones held sideways.
const COLUMN: f32 = 560.0;

/// Where a screen's cards go: in the middle of `width` points from `left`.
fn column(left: f32, width: f32) -> Page {
    let inner = (width - 40.0).clamp(200.0, COLUMN);
    Page { left: left + (width - inner) / 2.0, width: inner, sizes: Sizes::TOUCH }
}

/// A painter for the light around what starts at `top`, which may shine as far as the screen's edge.
fn light(ui: &Ui, top: f32) -> egui::Painter {
    widgets::light(ui, top, ui.ctx().content_rect())
}

/// The round buttons at the top of a screen.
const ROUND: IconLook = IconLook { size: 48.0, icon: 22.0, radius: 24, stroke: 1.8, border: true, danger: false, on: false, dim: false };

/// A button in an [`entry`]: its icon, label and look.
type Choice<'a> = (Option<&'a Icon>, &'a str, Kind);

/// A row that tells what is going on, with what the person can do about it in buttons under the text. Returns where
/// the text is, and the button that was pressed.
fn entry(ui: &mut Ui, card: &mut Card, id: &str, icon: (&'static Icon, bool), title: &str, detail: &str, buttons: &[Choice]) -> (Rect, Option<usize>) {
    entry_when(ui, card, id, icon, title, detail, buttons, true, 0.0)
}

/// An [`entry`] whose buttons rest unless `enabled`, with `room` kept free on the right of its text.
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
    room: f32,
) -> (Rect, Option<usize>) {
    const TALL: f32 = 48.0;
    let sizes = Sizes::TOUCH;
    card.icon(icon, lit);
    let (title, detail, height) = card.texts(ui, title, detail, room, true);
    let text = (height + sizes.above_below).max(76.0);
    let row = card.row(ui, if buttons.is_empty() { text } else { text + TALL + sizes.side - 4.0 });
    let said = Rect::from_min_size(row.min, vec2(row.width(), text));
    card.paint_texts(ui, said, title, detail, height);
    let mut pressed = None;
    let width = (row.width() - 2.0 * sizes.side + 8.0) / buttons.len().max(1) as f32 - 8.0;
    for (index, (icon, label, kind)) in buttons.iter().enumerate() {
        let left = row.min.x + sizes.side + (width + 8.0) * index as f32;
        let button = Rect::from_min_size(pos2(left, row.min.y + text - 4.0), vec2(width, TALL));
        let look = tall(*kind, TALL);
        if ui.push_id(("entry", id, index), |ui| widgets::button_with(ui, button, *icon, label, &look, enabled)).inner.clicked() {
            pressed = Some(index);
        }
    }
    (said, pressed)
}

/// A button as tall as `height`, for a thumb.
fn tall(kind: Kind, height: f32) -> Look {
    let look = Look::small(kind);
    Look { height, radius: 16, font: egui::FontId { size: 15.0, ..look.font }, ..look }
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
            card.icon(icon.0, icon.1);
            let (title, detail, height) = card.texts(ui, &format!("Downloading Lumen {version}"), &format!("{percent}%"), 0.0, true);
            let row = card.row(ui, 76.0 + 22.0);
            card.paint_texts(ui, Rect::from_min_size(row.min, vec2(row.width(), 76.0)), title, detail, height);
            let track = Rect::from_min_size(pos2(row.min.x + 18.0, row.max.y - 24.0), vec2(row.width() - 36.0, 6.0));
            let done = track.width() * (*percent).min(100) as f32 / 100.0;
            ui.painter().rect_filled(track, CornerRadius::same(3), theme::HIGH);
            ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(done, track.height())), CornerRadius::same(3), theme::AMBER);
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
    if entry_when(ui, &mut card, "check", (&icons::DOWNLOAD, false), title, detail, buttons, check != Check::Checking, 0.0).1.is_some() {
        *action = Some(Action::CheckForUpdates);
    }
    card.end(ui);
    ui.add_space(GAP);
}

/// Between groups that belong together.
const GAP: f32 = 12.0;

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
    fn back_goes_from_a_tab_to_home() {
        let mut nav = Nav::default();
        nav.open(Screen::Pcs, 1.0);
        nav.open(Screen::Settings, 2.0);
        nav.open(Screen::Settings, 2.5);
        assert!(nav.back(3.0));
        assert_eq!(nav.screen(), Screen::Home);
        assert!(!nav.back(4.0));
        // From a tile on the home screen, Back returns there.
        nav.open(Screen::Clipboard, 5.0);
        assert!(nav.back(6.0));
        assert_eq!(nav.screen(), Screen::Home);
        nav.open(Screen::Pcs, 7.0);
        nav.open(Screen::Home, 8.0);
        assert!(!nav.back(9.0));
    }

    #[test]
    fn a_notification_opens_its_page_over_home() {
        let mut nav = Nav::default();
        nav.open(Screen::Settings, 1.0);
        nav.open(Screen::Link, 2.0);
        nav.show(Screen::Access, 3.0);
        assert_eq!(nav.screen(), Screen::Access);
        assert!(nav.back(4.0));
        assert_eq!(nav.screen(), Screen::Home);
        // Coming back from Android's settings to the page that led there keeps the way back.
        nav.open(Screen::Control, 5.0);
        nav.open(Screen::Access, 6.0);
        nav.show(Screen::Access, 7.0);
        assert!(nav.back(8.0));
        assert_eq!(nav.screen(), Screen::Control);
    }

    #[test]
    fn control_is_lost_only_when_it_ran_and_is_used() {
        let mut view = View { access: Access::Lost, ..View::default() };
        assert!(view.lost_control());
        view.settings.control = false;
        assert!(!view.lost_control());
        view.settings.clipboard = true;
        assert!(view.lost_control(), "copies need it too");
        view.access = Access::Off;
        assert!(!view.lost_control(), "it was never on");
        view.access = Access::Stuck;
        assert!(view.lost_control());
        view.control = Control::On;
        assert!(!view.lost_control());
    }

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
