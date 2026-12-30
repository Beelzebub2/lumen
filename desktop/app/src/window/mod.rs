//! Lumen's window. Everything but the phones' own screens is in it. The saved phones and the pages are listed on the
//! left, and the open one fills the rest. In a narrow window the list shrinks to its pictures.

mod add;
mod away;
mod feed;
mod files;
mod messages;
pub mod parts;
mod phones;
mod photos;
mod playing;
mod settings;

pub use parts::length;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo};
use lumen_link::message::{features, CallAction, MediaAction};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::discovery::Phone;
use crate::scene::looks;
use crate::shared::Shared;
use crate::start::Status;
use crate::sync::link::PhoneLink;
use crate::sync::{Doing, Item};
use crate::ui::form::{Page, Sizes};
use crate::ui::icons::{self, Icon};
use crate::ui::shell::{self, Shell, TitleAction, TitleBar};
use crate::ui::sky::Sky;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, mix, IconLook, Kind, Look};
use crate::ui::update::Flow;
use crate::update::{UpdateState, WORDS};

const TITLE: f32 = 42.0;
/// The list of phones and pages, with names and with pictures only.
const SIDEBAR: f32 = 240.0;
const RAIL: f32 = 68.0;
/// Windows narrower than this show the pictures only.
const RAIL_BELOW: f32 = 780.0;
/// The widest a page's cards get.
const COLUMN: f32 = 680.0;
/// The widest the photos get.
const WIDE: f32 = 1240.0;
/// Between the groups of a page that belong together.
const GAP: f32 = 12.0;
/// Between groups that have little to do with each other.
const APART: f32 = 26.0;
/// How far a page scrolls until its sky is gone.
const DUSK: f32 = 150.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    /// The chosen phone's page.
    Phones,
    Add,
    Messages,
    Photos,
    Files,
    Notifications,
    Clipboard,
    Screen,
    Settings,
}

/// The pages under the phones.
const TABS: [(Tab, &str, &Icon); 6] = [
    (Tab::Messages, "Messages", &icons::CHAT),
    (Tab::Photos, "Photos", &icons::PICTURE),
    (Tab::Files, "Files", &icons::FOLDER),
    (Tab::Notifications, "Notifications", &icons::BELL),
    (Tab::Clipboard, "Clipboard", &icons::CLIPBOARD),
    (Tab::Screen, "Screen and sound", &icons::SPEAKER),
];

/// What the window asks the rest of the app to do.
pub enum Request {
    Open(Phone),
    /// The window's close button: quit, or keep running in the notification area.
    Close,
    CheckForUpdates,
    InstallUpdate,
    /// Make this phone the PC's speaker, or stop that.
    Speaker(String, bool),
    /// Ring this phone at full volume, or stop ringing.
    Ring(String, bool),
    /// A setting changed: phones and notifications follow it.
    Changed,
    /// Take a phone's notification, by its key, off the list.
    Dismiss(String, String),
    ClearNotifications,
    ForgetEverything,
    /// Asks which files to send to this phone, into this folder of it.
    ChooseFiles(String, Option<String>),
    /// Opens this phone's mounted folder (and optional subfolder path) in File Explorer.
    OpenExplorer(String, Vec<String>),
    /// Opens a web page on this phone.
    OpenPage(String, String),
    /// Puts a photo of this phone on the clipboard.
    CopyPhoto(String, String),
    /// Keeps a one-time Google code on this PC only.
    #[cfg(windows)]
    CopyGoogleCode(String),
    /// Does something with a player on this phone, at a place in what it plays.
    Media(String, String, MediaAction, Option<u64>),
    Call(String, CallAction),
    Dial(String, String),
    /// The phone may move the pointer and type here from now on, or no more.
    Remote(bool),
    /// Phones may see this PC's screen too, or no more.
    RemoteScreen(bool),
    /// The phone that sees this PC's screen shall not any more.
    StopDesk,
}

/// What the window shows that lives elsewhere.
pub struct View {
    /// Phones whose screen is open in a window of its own.
    pub open: HashSet<String>,
    /// Each saved phone's link, when it has one.
    pub links: BTreeMap<String, PhoneLink>,
    /// What plays on linked phones, and who calls.
    pub doing: HashMap<String, Doing>,
    /// Apps that posted this session: package name and name.
    pub apps: BTreeMap<String, String>,
    /// The phones' notifications, newest first, saying what the settings let them.
    pub feed: Vec<Item>,
    /// How many notifications are kept, also those that must not show now.
    pub history: usize,
    pub update: UpdateState,
    /// How the panel in the Start menu is doing. `None` where there is no place for it.
    pub start: Option<Status>,
    /// Lumen can show cards here.
    pub floats: bool,
}

pub struct MainWindow {
    pub shell: Shell,
    #[cfg(target_os = "linux")]
    shared: Arc<Shared>,
    state: State,
}

struct State {
    shared: Arc<Shared>,
    tab: Tab,
    /// When the page last changed, for its entrance.
    since: Instant,
    phones: phones::Phones,
    add: add::Add,
    messages: messages::Messages,
    photos: photos::Photos,
    files: files::Pages,
    settings: settings::Pages,
    evening: Evening,
    /// The phone that Messages, Photos and Files are about, when there are several.
    chosen: Option<String>,
    /// Files are held over the window.
    held: bool,
    /// What shows of looking for updates.
    update: Flow<UpdateState>,
    /// The update was asked for: Lumen may be about to close.
    getting: bool,
}

/// The sky behind the page, on its way from the last page's to this one's: its colours, and how strong it is.
struct Evening {
    from: (Sky, f32),
    to: (Sky, f32),
    since: Instant,
}

impl Evening {
    fn new() -> Evening {
        let none = (Sky::default(), 0.0);
        Evening { from: none, to: none, since: Instant::now() }
    }

    fn now(&self) -> (Sky, f32) {
        let t = progress(self.since, 0.5);
        (self.from.0.towards(&self.to.0, t), self.from.1 + (self.to.1 - self.from.1) * t)
    }

    /// Turns to a sky, as strong as it says, or lets the one there is go out.
    fn turn(&mut self, sky: Option<(Sky, f32)>) {
        let to = sky.unwrap_or((self.to.0, 0.0));
        if to != self.to {
            self.from = self.now();
            self.to = to;
            self.since = Instant::now();
        }
    }
}

/// How far along something is that started at `since` and takes `seconds`, easing out.
fn progress(since: Instant, seconds: f32) -> f32 {
    theme::ease((since.elapsed().as_secs_f32() / theme::motion(seconds).max(0.001)).min(1.0))
}

/// The window's starting size. A debug build takes LUMEN_WINDOW, such as "560x900", to see a page in that size.
fn start_size() -> (f64, f64) {
    #[cfg(debug_assertions)]
    if let Ok(size) = std::env::var("LUMEN_WINDOW") {
        if let Some((width, height)) = size.split_once('x').and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?))) {
            return (width, height);
        }
    }
    (980.0, 700.0)
}

/// Opens the window itself, out of sight.
fn open(event_loop: &ActiveEventLoop, shared: &Shared, size: impl Into<winit::dpi::Size>) -> Result<Shell, String> {
    let attributes = Window::default_attributes()
        .with_title("PhoneDeskSync")
        .with_inner_size(size)
        .with_min_inner_size(winit::dpi::LogicalSize::new(460.0, 480.0));
    Shell::new(event_loop, &shared.gpu, attributes, shared.proxy.clone())
}

impl MainWindow {
    pub fn new(event_loop: &ActiveEventLoop, shared: Arc<Shared>) -> Result<MainWindow, String> {
        let (width, height) = start_size();
        let shell = open(event_loop, &shared, winit::dpi::LogicalSize::new(width, height))?;
        let state = State {
            tab: Tab::Phones,
            since: Instant::now(),
            phones: phones::Phones::new(Arc::clone(&shared)),
            add: add::Add::new(Arc::clone(&shared), shell.window.id()),
            messages: messages::Messages::new(Arc::clone(&shared)),
            photos: photos::Photos::new(Arc::clone(&shared)),
            files: files::Pages::new(Arc::clone(&shared)),
            settings: settings::Pages::new(Arc::clone(&shared)),
            evening: Evening::new(),
            chosen: None,
            held: false,
            shared: Arc::clone(&shared),
            update: Flow::default(),
            getting: false,
        };
        Ok(MainWindow {
            shell,
            #[cfg(target_os = "linux")]
            shared,
            state,
        })
    }

    /// Lets the next `draw` show the window, and brings it forward.
    pub fn show(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        if self.shell.shows_anew() {
            self.reopen(event_loop);
        }
        let _ = event_loop;
        self.shell.show();
    }

    /// Takes the window out of sight until `show`.
    pub fn hide(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        if self.shell.hides_by_closing() {
            self.reopen(event_loop);
        }
        let _ = event_loop;
        self.shell.hide();
    }

    /// Closes the window and opens it again as it was, not in sight yet: Wayland has no other way to hide a window,
    /// and none to bring one forward.
    #[cfg(target_os = "linux")]
    fn reopen(&mut self, event_loop: &ActiveEventLoop) {
        match open(event_loop, &self.shared, self.shell.window.inner_size()) {
            Ok(shell) => {
                self.state.add.moved(shell.window.id());
                self.shell = shell;
            }
            Err(error) => log::error!("Could not open PhoneDeskSync's window again: {error}"),
        }
    }

    /// Opens saved phones that just went live, when that is on. Called whenever the list changes.
    pub fn auto_open(&mut self, open: &HashSet<String>) -> Vec<Phone> {
        self.state.phones.auto_open(open)
    }

    pub fn open_tab(&mut self, tab: Tab) {
        self.state.open(tab);
    }

    /// The page of a saved phone is the one to show when the phones are opened.
    pub fn select(&mut self, phone: &str) {
        self.state.phones.select(phone);
    }

    /// Selects a phone for both the Phones page and the shared Files/Photos/Messages pages.
    pub fn choose(&mut self, phone: &str) {
        self.state.phones.select(phone);
        self.state.chosen = Some(phone.to_string());
    }

    /// For testing a debug build: the notifications' options.
    #[cfg(debug_assertions)]
    pub fn open_notification_options(&mut self) {
        self.state.open(Tab::Notifications);
        self.state.settings.show_options();
    }

    /// Files are held over the window, or no more.
    pub fn hold(&mut self, held: bool) {
        self.state.held = held;
        self.shell.redraw();
    }

    /// The phone that files dropped on the window go to.
    pub fn drop_to(&mut self, view: &View) -> Option<String> {
        self.state.held = false;
        self.state.open(Tab::Files);
        self.state.takes_files(view).map(|phone| phone.id)
    }

    /// The update could not start, or goes on elsewhere: its button can be pressed again.
    pub fn update_over(&mut self) {
        self.state.getting = false;
    }

    pub fn draw(&mut self, view: &View) -> Vec<Request> {
        let window = Arc::clone(&self.shell.window);
        let state = &mut self.state;
        let mut requests = Vec::new();
        if let Some(phone) = state.add.prepare() {
            // It was added just now: this is where it lives.
            state.phones.select(&phone);
            state.open(Tab::Phones);
            requests.push(Request::Changed);
        }
        let list = state.phones.prepare();
        self.shell.draw(None, |ui| state.ui(ui, &window, view, &list, &mut requests));
        requests
    }
}

impl State {
    fn ui(&mut self, ui: &mut Ui, window: &Window, view: &View, list: &phones::List, requests: &mut Vec<Request>) {
        self.phones.begin(ui);
        self.update.follow(ui.ctx(), &view.update);
        let full = ui.max_rect();
        let narrow = full.width() < RAIL_BELOW;
        let side = Rect::from_min_size(full.min, vec2(if narrow { RAIL } else { SIDEBAR }, full.height()));
        let title = Rect::from_min_size(full.min, vec2(full.width(), TITLE));
        ui.painter().rect_filled(side, CornerRadius::ZERO, well());
        self.sidebar(ui, Rect::from_min_max(pos2(side.min.x, title.max.y), side.max), narrow, view, list, requests);
        self.content(ui, Rect::from_min_max(pos2(side.max.x, full.min.y), full.max), view, list, requests);
        ui.painter().vline(side.max.x, side.y_range(), Stroke::new(1.0, theme::edge()));

        // Over the page, whose sky reaches up to the window's edge.
        let bar = TitleBar { title: if narrow { "" } else { "PhoneDeskSync" }, height: TITLE, pin: None, maximize: true, brand: true };
        match shell::title_bar(ui, window, title, &bar) {
            Some(TitleAction::Minimize) => window.set_minimized(true),
            Some(TitleAction::Maximize) => window.set_maximized(!window.is_maximized()),
            Some(TitleAction::Close) => requests.push(Request::Close),
            _ => {}
        }
        self.getting |= requests.iter().any(|request| matches!(request, Request::InstallUpdate));
        if self.held {
            files::drop_here(ui, full, self.takes_files(view).map(|phone| phone.name).as_deref());
        }
        ui.painter().rect_stroke(full, CornerRadius::ZERO, Stroke::new(1.0, hairline()), StrokeKind::Inside);
        shell::resize_edges(ui, window, full);
    }

    /// The page that shows: without a saved phone, the one that adds it stands in for its page.
    fn shown(&self, list: &phones::List) -> Tab {
        if self.tab == Tab::Phones && list.rows.is_empty() { Tab::Add } else { self.tab }
    }

    /// The phone files go to when nothing says which: the one the pages are about, or else the first that takes them.
    fn takes_files(&self, view: &View) -> Option<parts::Who> {
        let phones = parts::linked(view, &self.shared.store.get());
        let mut able: Vec<parts::Who> = phones.into_iter().filter(|phone| phone.can(features::FILES)).collect();
        let at = able.iter().position(|phone| Some(&phone.id) == self.chosen.as_ref()).unwrap_or(0);
        (!able.is_empty()).then(|| able.swap_remove(at))
    }

    /// The open page in `within`, which starts at the window's upper edge.
    fn content(&mut self, ui: &mut Ui, within: Rect, view: &View, list: &phones::List, requests: &mut Vec<Request>) {
        let tab = self.shown(list);
        let area = Rect::from_min_max(pos2(within.min.x, within.min.y + TITLE), within.max - vec2(1.0, 1.0));
        ui.painter().rect_filled(within, CornerRadius::ZERO, bg());

        let phone = self.phones.current(list).filter(|_| tab == Tab::Phones);
        self.evening.turn(match tab {
            // It is late where a phone is away.
            Tab::Phones => phone.map(|row| (looks(list.settings.phones.get(&row.id), &row.name).sky(), if row.there(view) { 1.0 } else { 0.45 })),
            Tab::Add => Some((Sky::default(), 1.0)),
            _ => None,
        });
        let page_id = Id::unique(("page", tab, phone.map(|row| row.id.as_str())));
        let offset: f32 = ui.data(|data| data.get_temp(page_id)).unwrap_or(0.0);
        // The sky goes as the page scrolls away from it.
        let gone = (offset / DUSK).clamp(0.0, 1.0);
        let (sky, strength) = self.evening.now();
        let painter = ui.painter().with_clip_rect(within);
        sky.paint(&painter, Rect::from_min_max(within.min, pos2(within.max.x, area.min.y + phones::HERO + 130.0)), strength * (1.0 - gone));

        // The page rises in as it opens.
        let t = progress(self.since, 0.3);
        if t < 1.0 || self.evening.since.elapsed().as_secs_f32() < theme::motion(0.5) {
            ui.ctx().request_repaint();
        }
        let who = parts::linked(view, &self.shared.store.get());
        if tab == Tab::Messages {
            // It scrolls in parts.
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
                ui.set_opacity(t);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                self.messages.page(ui, area, who, &mut self.chosen, requests);
            });
            return;
        }
        let mut go = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            let scrolled = egui::ScrollArea::vertical().id_salt(page_id).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let width = ui.available_width();
                let margin = if width < 560.0 { 20.0 } else { 36.0 };
                let column = (width - 2.0 * margin).clamp(240.0, if tab == Tab::Photos { WIDE } else { COLUMN });
                let page = Page { left: ui.cursor().min.x + (width - column) / 2.0, width: column, sizes: Sizes::MOUSE };
                ui.add_space(8.0 * (1.0 - t));
                ui.scope(|ui| {
                    ui.set_opacity(t);
                    if !matches!(tab, Tab::Phones | Tab::Add) {
                        ui.add_space(18.0);
                    }
                    match tab {
                        Tab::Phones => go = self.phones.page(ui, &page, within, view, list, &mut self.add, requests),
                        Tab::Add => self.add.page(ui, &page, within, view, list, requests),
                        Tab::Photos => self.photos.page(ui, &page, who, &mut self.chosen, requests),
                        Tab::Files => self.files.page(ui, &page, who, &mut self.chosen, requests),
                        Tab::Messages => {}
                        Tab::Notifications => self.settings.notifications(ui, &page, view, requests),
                        Tab::Clipboard => self.settings.clipboard(ui, &page, requests),
                        Tab::Screen => self.settings.screen(ui, &page, requests),
                        Tab::Settings => {
                            if self.settings.general(ui, &page, view, (&self.update, self.getting), requests) {
                                self.phones.look_again();
                            }
                        }
                    }
                });
                ui.add_space(32.0);
            });
            let scrolled = scrolled.state.clamped_offset().y;
            if scrolled != offset {
                ui.data_mut(|data| data.insert_temp(page_id, scrolled));
                ui.ctx().request_repaint();
            }
        });
        // What scrolls under the title bar fades out there.
        let above = Rect::from_min_size(area.min, vec2(area.width() - 12.0, 18.0));
        widgets::gradient_v(ui.painter(), above, &[(0.0, bg().gamma_multiply((offset / 40.0).clamp(0.0, 1.0))), (1.0, Color32::TRANSPARENT)]);
        if tab == Tab::Photos {
            self.photos.over(ui, area, requests);
        }
        if let Some(tab) = go {
            self.open(tab);
        }
    }

    fn open(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.since = Instant::now();
            self.phones.leave();
            self.add.leave();
            self.photos.leave();
            self.files.leave();
            self.settings.leave();
            match tab {
                Tab::Photos => self.photos.enter(),
                Tab::Files => self.files.enter(),
                _ => {}
            }
        }
    }

    fn open_phone(&mut self, phone: &str) {
        // The pages about a phone's own things are about this one from here on.
        self.chosen = Some(phone.to_string());
        if self.phones.select(phone) {
            self.since = Instant::now();
            self.phones.leave();
        }
        self.open(Tab::Phones);
    }

    /// The saved phones and the pages, with Settings at the bottom and a waiting update above it.
    fn sidebar(&mut self, ui: &mut Ui, rect: Rect, narrow: bool, view: &View, list: &phones::List, requests: &mut Vec<Request>) {
        const HEIGHT: f32 = 40.0;
        const PHONE: f32 = 62.0;
        const BETWEEN: f32 = 2.0;
        let side = if narrow { 8.0 } else { 12.0 };
        let row = move |y: f32| Rect::from_min_size(pos2(rect.min.x + side, y), vec2(rect.width() - 2.0 * side, HEIGHT));
        let shown = self.shown(list);
        let current = self.phones.current(list).filter(|_| shown == Tab::Phones).map(|row| row.id.clone());
        let mut places: Vec<(Id, Place)> = Vec::new();
        let mut opened = None;

        let bottom = rect.max.y - side - HEIGHT;
        let top = rect.min.y + 6.0;
        let pages = 2.0 + HEIGHT + 20.0 + TABS.len() as f32 * (HEIGHT + BETWEEN);
        // A low window has no room for more of the update than its button.
        let low = bottom - top < PHONE + pages + 116.0;
        // The pages make room for it as it comes in.
        let ready = matches!(self.update.shown(), UpdateState::Ready { .. });
        let there = theme::ease(ui.ctx().animate_bool_with_time(Id::unique("sidebar-update-there"), ready, theme::motion(0.4)));
        let above = if narrow || low { 52.0 } else { 116.0 } * there;
        // The phones take the room the pages leave, and scroll when there are more. In a window too low for the pages
        // everything scrolls.
        let area = Rect::from_min_max(pos2(rect.min.x, top), pos2(rect.max.x, bottom - above - 8.0));
        let room = (list.rows.len() as f32 * (PHONE + BETWEEN)).min((area.height() - pages).max(PHONE));
        let mut entry = |ui: &mut Ui, places: &mut Vec<(Id, Place)>, rect: Rect, tab: Tab, label: &str, icon: &Icon, badge: Badge| {
            let id = Id::unique(("tab", tab));
            places.push((id, Place::Tab(tab)));
            if item(ui, id, rect, label, icon, shown == tab, narrow, badge) {
                opened = Some(Place::Tab(tab));
            }
        };
        let mut picked = None;
        ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
            egui::ScrollArea::vertical().id_salt("list").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), room + pages), Sense::hover());
                if !list.rows.is_empty() {
                    let phones = Rect::from_min_size(pos2(rect.min.x, space.min.y), vec2(rect.width(), room));
                    ui.scope_builder(UiBuilder::new().max_rect(phones), |ui| {
                        egui::ScrollArea::vertical().id_salt("phones").auto_shrink([false, false]).show(ui, |ui| {
                            for phone in &list.rows {
                                let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), PHONE + BETWEEN), Sense::hover());
                                let place = Rect::from_min_size(pos2(rect.min.x + side, space.min.y), vec2(rect.width() - 2.0 * side, PHONE));
                                let id = Id::unique(("sidebar-phone", &phone.id));
                                places.push((id, Place::Phone(phone.id.clone())));
                                let device = self.phones.small(ui, phone, view, list);
                                if phones::listed(ui, id, place, phone, &device, view, list, current.as_deref() == Some(phone.id.as_str()), narrow) {
                                    picked = Some(Place::Phone(phone.id.clone()));
                                }
                            }
                        });
                    });
                }
                let mut y = space.min.y + room + if list.rows.is_empty() { 0.0 } else { 2.0 };
                entry(ui, &mut places, row(y), Tab::Add, "Add phone", &icons::PLUS, Badge::None);
                y += HEIGHT + 20.0;
                for (tab, label, icon) in TABS {
                    let badge = match tab {
                        Tab::Notifications if !view.feed.is_empty() => Badge::Count(view.feed.len()),
                        // Seen from every page: files are on their way.
                        Tab::Files if self.shared.files.busy() => Badge::Busy,
                        _ => Badge::None,
                    };
                    entry(ui, &mut places, row(y), tab, label, icon, badge);
                    y += HEIGHT + BETWEEN;
                }
            });
        });
        entry(ui, &mut places, row(bottom), Tab::Settings, "Settings", &icons::SETTINGS, Badge::None);
        let mut opened = picked.or(opened);

        // Arrow keys move through the list while something in it has focus.
        let focused = places.iter().position(|(id, _)| ui.memory(|memory| memory.has_focus(*id)));
        if let Some(index) = focused {
            let (up, down) = ui.input(|input| (input.key_pressed(egui::Key::ArrowUp), input.key_pressed(egui::Key::ArrowDown)));
            let next = if up { index.checked_sub(1) } else if down { Some((index + 1).min(places.len() - 1)) } else { None };
            if let Some((id, place)) = next.map(|next| places.swap_remove(next)) {
                ui.memory_mut(|memory| memory.request_focus(id));
                opened = Some(place);
            }
        }
        match opened {
            Some(Place::Phone(phone)) => self.open_phone(&phone),
            Some(Place::Tab(tab)) => self.open(tab),
            None => {}
        }

        if let UpdateState::Ready { version } = self.update.shown() {
            let label = if self.getting { WORDS.get.1 } else { WORDS.get.0 };
            let clicked = ui.scope(|ui| {
                ui.set_opacity(there);
                let down = 14.0 * (1.0 - there);
                if narrow {
                    let button = Rect::from_center_size(pos2(rect.center().x, bottom - 8.0 - 20.0 + down), vec2(40.0, 40.0));
                    let look = IconLook { size: 40.0, icon: 19.0, radius: 12, stroke: 1.8, border: false, danger: false, on: true, dim: false };
                    let label = if self.getting { label.to_string() } else { format!("{label}: PhoneDeskSync {version}") };
                    return widgets::icon_button(ui, Id::unique("sidebar-update"), button, &icons::DOWNLOAD, look, &label).clicked();
                }
                let tall = if low { HEIGHT } else { 100.0 };
                let card = Rect::from_min_size(pos2(rect.min.x + side, bottom - if low { 8.0 } else { 12.0 } - tall + down), vec2(rect.width() - 2.0 * side, tall));
                let mut button = card;
                if !low {
                    ui.painter().rect_filled(card, CornerRadius::same(16), warm());
                    let mark = Rect::from_min_size(card.min + vec2(12.0, 10.0), vec2(28.0, 28.0));
                    self.update.mark(ui, mark, warm());
                    let text = theme::headline(ui.painter(), &format!("PhoneDeskSync {version} {}", WORDS.ready.0), 13.5, TEXT, card.max.x - mark.max.x - 22.0);
                    ui.painter().galley(pos2(mark.max.x + 12.0, mark.center().y - text.size().y / 2.0), text, TEXT);
                    button = Rect::from_min_max(pos2(card.min.x + 10.0, card.max.y - 10.0 - 38.0), card.max - vec2(10.0, 10.0));
                }
                widgets::button_named(ui, Id::unique("sidebar-update"), button, None, label, &Look::small(Kind::Primary), !self.getting).clicked()
            });
            if clicked.inner && !self.getting {
                requests.push(Request::InstallUpdate);
            }
        }
    }
}

/// What the list on the left says about a page beside its name.
#[derive(Clone, Copy, PartialEq)]
enum Badge {
    None,
    /// How many things wait there.
    Count(usize),
    /// Something goes on there.
    Busy,
}

/// Where something in the list on the left leads.
enum Place {
    Phone(String),
    Tab(Tab),
}

/// A row in the list on the left: its ground, and how much it is chosen and hovered, from 0 to 1.
fn ground(ui: &mut Ui, id: Id, rect: Rect, label: &str, selected: bool) -> (Response, f32, f32) {
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, label));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let on = ui.ctx().animate_bool_with_time(id.with("on"), selected, theme::motion(0.2));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    ui.painter().rect_filled(rect, CornerRadius::same(12), mix(mix(well(), surface(), hover), raised(), on));
    widgets::focus_ring(ui, &response, rect.shrink(2.0), 10);
    (response.on_hover_cursor(CursorIcon::PointingHand), on, hover)
}

/// One page in the list. Returns true when it was picked.
#[allow(clippy::too_many_arguments)]
fn item(ui: &mut Ui, id: Id, rect: Rect, label: &str, icon: &Icon, selected: bool, narrow: bool, badge: Badge) -> bool {
    let (response, on, hover) = ground(ui, id, rect, label, selected);
    let painter = ui.painter();
    let center = if narrow { rect.center() } else { pos2(rect.min.x + 25.0, rect.center().y) };
    icons::paint(painter, Rect::from_center_size(center, vec2(19.0, 19.0)), icon, mix(mix(MUTED, TEXT, hover), AMBER, on), 1.6);
    if narrow {
        if badge != Badge::None {
            painter.circle_filled(center + vec2(10.0, -9.0), 4.0, AMBER);
        }
        return response.on_hover_text(label).clicked();
    }
    let font = if selected { theme::semibold(13.5) } else { theme::medium(13.5) };
    painter.text(pos2(rect.min.x + 50.0, rect.center().y), Align2::LEFT_CENTER, label, font, mix(MUTED, TEXT, hover.max(on)));
    match badge {
        Badge::None => {}
        Badge::Count(count) => {
            let number = if count > 99 { "99+".to_string() } else { count.to_string() };
            let galley = painter.layout_no_wrap(number, theme::semibold(11.5), AMBER);
            let wide = galley.size().x + 14.0;
            let ground = Rect::from_center_size(pos2(rect.max.x - 12.0 - wide / 2.0, rect.center().y), vec2(wide, 20.0));
            painter.rect_filled(ground, CornerRadius::same(10), warm());
            painter.galley(ground.center() - galley.size() / 2.0, galley, AMBER);
        }
        Badge::Busy => {
            painter.circle_filled(pos2(rect.max.x - 23.0, rect.center().y), 4.0, AMBER);
        }
    }
    response.clicked()
}
