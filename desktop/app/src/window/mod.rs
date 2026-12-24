//! Lumen's window. Everything but the phones' own screens is in it: the pages are listed on the left and the open
//! one fills the rest. In a narrow window the list shrinks to its icons.

mod files;
mod messages;
mod parts;
mod phones;
mod photos;
mod playing;
mod settings;

pub use parts::length;
pub use phones::looks;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Id, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo};
use lumen_link::message::{features, CallAction, MediaAction};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::discovery::Phone;
use crate::shared::Shared;
use crate::start::Status;
use crate::sync::link::PhoneLink;
use crate::sync::Doing;
use crate::ui::form::{Page, Sizes};
use crate::ui::icons::{self, Icon};
use crate::ui::shell::{self, Shell, TitleAction, TitleBar};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, mix, IconLook, Kind, Look};
use crate::update::{UpdateState, WORDS};

const TITLE: f32 = 42.0;
/// The list of pages, with names and with icons only.
const SIDEBAR: f32 = 208.0;
const RAIL: f32 = 50.0;
/// Windows narrower than this show the icons only.
const RAIL_BELOW: f32 = 760.0;
/// The widest a page's cards get.
const COLUMN: f32 = 640.0;
/// The widest the photos get.
const WIDE: f32 = 1240.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Phones,
    Messages,
    Photos,
    Files,
    Notifications,
    Clipboard,
    Screen,
    Settings,
}

const TABS: [(Tab, &str, &Icon); 8] = [
    (Tab::Phones, "Phones", &icons::PHONE),
    (Tab::Messages, "Messages", &icons::CHAT),
    (Tab::Photos, "Photos", &icons::PICTURE),
    (Tab::Files, "Files", &icons::FOLDER),
    (Tab::Notifications, "Notifications", &icons::BELL),
    (Tab::Clipboard, "Clipboard", &icons::CLIPBOARD),
    (Tab::Screen, "Screen and sound", &icons::SPEAKER),
    (Tab::Settings, "Settings", &icons::SETTINGS),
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
    Ring(String),
    /// A setting changed: phones and notifications follow it.
    Changed,
    ClearNotifications,
    ForgetEverything,
    /// Asks which files to send to this phone, into this folder of it.
    ChooseFiles(String, Option<String>),
    /// Opens a web page on this phone.
    OpenPage(String, String),
    /// Puts a photo of this phone on the clipboard.
    CopyPhoto(String, String),
    /// Does something with a player on this phone, at a place in what it plays.
    Media(String, String, MediaAction, Option<u64>),
    Call(String, CallAction),
    Dial(String, String),
    /// The phone may move the pointer and type here from now on, or no more.
    Remote(bool),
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
    /// How many notifications are listed this session.
    pub history: usize,
    pub update: UpdateState,
    /// How the panel in the Start menu is doing. `None` where there is no place for it.
    pub start: Option<Status>,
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
    messages: messages::Messages,
    photos: photos::Photos,
    files: files::Pages,
    settings: settings::Pages,
    /// The phone that Messages, Photos and Files are about, when there are several.
    chosen: Option<String>,
    /// Files are held over the window.
    held: bool,
    /// The update was asked for: Lumen may be about to close.
    getting: bool,
}

/// The window's starting size. A debug build takes LUMEN_WINDOW, such as "560x900", to see a page in that size.
fn start_size() -> (f64, f64) {
    #[cfg(debug_assertions)]
    if let Ok(size) = std::env::var("LUMEN_WINDOW") {
        if let Some((width, height)) = size.split_once('x').and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?))) {
            return (width, height);
        }
    }
    (920.0, 640.0)
}

/// Opens the window itself, out of sight.
fn open(event_loop: &ActiveEventLoop, shared: &Shared, size: impl Into<winit::dpi::Size>) -> Result<Shell, String> {
    let attributes = Window::default_attributes()
        .with_title("Lumen")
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
            phones: phones::Phones::new(Arc::clone(&shared), shell.window.id()),
            messages: messages::Messages::new(Arc::clone(&shared)),
            photos: photos::Photos::new(Arc::clone(&shared)),
            files: files::Pages::new(Arc::clone(&shared)),
            settings: settings::Pages::new(Arc::clone(&shared)),
            chosen: None,
            held: false,
            shared: Arc::clone(&shared),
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
                self.state.phones.moved(shell.window.id());
                self.shell = shell;
            }
            Err(error) => log::error!("Could not open Lumen's window again: {error}"),
        }
    }

    /// Opens saved phones that just went live, when that is on. Called whenever the list changes.
    pub fn auto_open(&mut self, open: &HashSet<String>) -> Vec<Phone> {
        self.state.phones.auto_open(open)
    }

    pub fn open_tab(&mut self, tab: Tab) {
        self.state.open(tab);
    }

    /// Files are held over the window, or no more.
    pub fn hold(&mut self, held: bool) {
        self.state.held = held;
        self.shell.window.request_redraw();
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
        let list = state.phones.prepare();
        self.shell.draw(None, |ui| state.ui(ui, &window, view, &list, &mut requests));
        requests
    }
}

impl State {
    fn ui(&mut self, ui: &mut Ui, window: &Window, view: &View, list: &phones::List, requests: &mut Vec<Request>) {
        let full = ui.max_rect();
        let narrow = full.width() < RAIL_BELOW;
        let side = Rect::from_min_size(full.min, vec2(if narrow { RAIL } else { SIDEBAR }, full.height()));
        ui.painter().rect_filled(side, CornerRadius::ZERO, WELL);
        ui.painter().vline(side.max.x, side.y_range(), Stroke::new(1.0, HAIRLINE));
        ui.painter().rect_stroke(full, CornerRadius::ZERO, Stroke::new(1.0, HAIRLINE), StrokeKind::Inside);

        let title = Rect::from_min_size(full.min, vec2(full.width(), TITLE));
        let bar = TitleBar { title: if narrow { "" } else { "Lumen" }, height: TITLE, pin: None, maximize: true, brand: true };
        match shell::title_bar(ui, window, title, &bar) {
            Some(TitleAction::Minimize) => window.set_minimized(true),
            Some(TitleAction::Maximize) => window.set_maximized(!window.is_maximized()),
            Some(TitleAction::Close) => requests.push(Request::Close),
            _ => {}
        }
        self.sidebar(ui, Rect::from_min_max(pos2(side.min.x, title.max.y), side.max), narrow, view, list, requests);

        let area = Rect::from_min_max(pos2(side.max.x + 1.0, title.max.y), full.max - vec2(1.0, 1.0));
        if list.searching && self.tab == Tab::Phones {
            widgets::scan(ui, Rect::from_min_size(area.min, vec2(area.width(), 2.0)), 1.3, 0.35);
        }
        let who = parts::linked(view, &self.shared.store.get());
        if self.tab == Tab::Messages {
            // It scrolls in parts.
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.set_opacity(self.entrance(ui));
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                self.messages.page(ui, area, who, &mut self.chosen, requests);
            });
            return self.finish(ui, window, view, area, requests);
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::ScrollArea::vertical().id_salt(("page", self.tab as u8)).auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let width = ui.available_width();
                let margin = if width < 560.0 { 20.0 } else { 36.0 };
                let column = (width - 2.0 * margin).clamp(240.0, if self.tab == Tab::Photos { WIDE } else { COLUMN });
                let page = Page { left: ui.cursor().min.x + (width - column) / 2.0, width: column, sizes: Sizes::MOUSE };
                // The page rises in as it opens.
                let t = self.entrance(ui);
                ui.add_space(18.0 + 6.0 * (1.0 - t));
                ui.scope(|ui| {
                    ui.set_opacity(t);
                    match self.tab {
                        Tab::Phones => self.phones.page(ui, &page, area.height(), view, list, requests),
                        Tab::Photos => self.photos.page(ui, &page, who, &mut self.chosen, requests),
                        Tab::Files => self.files.page(ui, &page, who, &mut self.chosen, requests),
                        Tab::Messages => {}
                        Tab::Notifications => self.settings.notifications(ui, &page, view, requests),
                        Tab::Clipboard => self.settings.clipboard(ui, &page, requests),
                        Tab::Screen => self.settings.screen(ui, &page, requests),
                        Tab::Settings => self.settings.general(ui, &page, view, requests),
                    }
                });
                ui.add_space(32.0);
            });
        });
        self.finish(ui, window, view, area, requests);
    }

    /// How far the page is into view, as it opens.
    fn entrance(&self, ui: &Ui) -> f32 {
        let t = theme::ease((self.since.elapsed().as_secs_f32() / theme::motion(0.3).max(0.001)).min(1.0));
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        t
    }

    /// What is over every page.
    fn finish(&mut self, ui: &mut Ui, window: &Window, view: &View, area: Rect, requests: &mut Vec<Request>) {
        if self.tab == Tab::Photos {
            self.photos.over(ui, area, requests);
        }
        if self.held {
            files::drop_here(ui, area, self.takes_files(view).map(|phone| phone.name).as_deref());
        }
        shell::resize_edges(ui, window, ui.max_rect());
    }

    /// The phone files go to when nothing says which: the one the pages are about, or else the first that takes them.
    fn takes_files(&self, view: &View) -> Option<parts::Who> {
        let phones = parts::linked(view, &self.shared.store.get());
        let mut able: Vec<parts::Who> = phones.into_iter().filter(|phone| phone.can(features::FILES)).collect();
        let at = able.iter().position(|phone| Some(&phone.id) == self.chosen.as_ref()).unwrap_or(0);
        (!able.is_empty()).then(|| able.swap_remove(at))
    }

    fn open(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.since = Instant::now();
            self.phones.leave();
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

    /// The pages, with Settings at the bottom and a waiting update above it.
    fn sidebar(&mut self, ui: &mut Ui, rect: Rect, narrow: bool, view: &View, list: &phones::List, requests: &mut Vec<Request>) {
        const HEIGHT: f32 = 38.0;
        let side = if narrow { 6.0 } else { 12.0 };
        let place = |y: f32| Rect::from_min_size(pos2(rect.min.x + side, y), vec2(rect.width() - 2.0 * side, HEIGHT));
        let bottom = rect.max.y - side - HEIGHT;
        let mut y = rect.min.y + 10.0;
        for (tab, label, icon) in TABS {
            let item = place(if tab == Tab::Settings { bottom } else { y });
            y += HEIGHT + 4.0;
            // Seen from every page: a phone is sharing its screen, or files are on their way.
            let dot = match tab {
                Tab::Phones if list.live > 0 => Some(LIVE),
                Tab::Files if self.shared.files.busy() => Some(AMBER),
                _ => None,
            };
            if self.item(ui, item, tab, label, icon, narrow, dot) {
                self.open(tab);
            }
        }
        // Arrow keys move between pages while one has focus.
        let focused = TABS.iter().position(|(tab, _, _)| ui.memory(|memory| memory.has_focus(tab_id(*tab))));
        if let Some(index) = focused {
            let (up, down) = ui.input(|input| (input.key_pressed(egui::Key::ArrowUp), input.key_pressed(egui::Key::ArrowDown)));
            let next = if up { index.checked_sub(1) } else if down { Some((index + 1).min(TABS.len() - 1)) } else { None };
            if let Some(next) = next {
                let tab = TABS[next].0;
                self.open(tab);
                ui.memory_mut(|memory| memory.request_focus(tab_id(tab)));
            }
        }

        if let UpdateState::Ready { version } = &view.update {
            // A low window has no room for more than its button.
            let low = bottom - 12.0 - 98.0 < y;
            let clicked = if low && !narrow {
                let button = Rect::from_min_size(pos2(rect.min.x + side, bottom - 8.0 - HEIGHT), vec2(rect.width() - 2.0 * side, HEIGHT));
                let label = if self.getting { WORDS.get.1 } else { WORDS.get.0 };
                widgets::button_in(ui, button, label, &Look::small(Kind::Primary), !self.getting).clicked()
            } else if narrow {
                let button = Rect::from_min_size(pos2(rect.min.x + side, bottom - 8.0 - HEIGHT), vec2(HEIGHT, HEIGHT));
                let look = IconLook { size: HEIGHT, icon: 18.0, radius: 11, stroke: 1.8, border: false, danger: false, on: true, dim: false };
                let label = if self.getting { WORDS.get.1.to_string() } else { format!("{}: Lumen {version}", WORDS.get.0) };
                widgets::icon_button(ui, Id::unique("sidebar-update"), button, &icons::DOWNLOAD, look, &label).clicked()
            } else {
                let card = Rect::from_min_max(pos2(rect.min.x + side, bottom - 12.0 - 98.0), pos2(rect.max.x - side, bottom - 12.0));
                let painter = ui.painter();
                painter.rect_filled(card, CornerRadius::same(14), SURFACE);
                painter.rect_stroke(card, CornerRadius::same(14), Stroke::new(1.0, AMBER.gamma_multiply(0.35)), StrokeKind::Inside);
                painter.text(card.min + vec2(14.0, 12.0), Align2::LEFT_TOP, format!("Lumen {version} {}", WORDS.ready.0), theme::semibold(13.5), TEXT);
                let button = Rect::from_min_max(pos2(card.min.x + 10.0, card.max.y - 10.0 - 36.0), card.max - vec2(10.0, 10.0));
                let label = if self.getting { WORDS.get.1 } else { WORDS.get.0 };
                widgets::button_in(ui, button, label, &Look::small(Kind::Primary), !self.getting).clicked()
            };
            if clicked && !self.getting {
                self.getting = true;
                requests.push(Request::InstallUpdate);
            }
        }
    }

    /// One page in the list. Returns true when it was picked.
    fn item(&self, ui: &mut Ui, rect: Rect, tab: Tab, label: &str, icon: &Icon, narrow: bool, dot: Option<egui::Color32>) -> bool {
        let id = tab_id(tab);
        let selected = self.tab == tab;
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, label));
        let on = ui.ctx().animate_bool_with_time(id.with("on"), selected, theme::motion(0.2));
        let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(10), mix(mix(WELL, SURFACE, hover), RAISED, on));
        if on > 0.0 {
            let marker = Rect::from_min_size(pos2(rect.min.x, rect.center().y - 8.0 * on), vec2(3.0, 16.0 * on));
            painter.rect_filled(marker, CornerRadius::same(2), AMBER);
        }
        let center = if narrow { rect.center() } else { pos2(rect.min.x + 22.0, rect.center().y) };
        icons::paint(painter, Rect::from_center_size(center, vec2(18.0, 18.0)), icon, mix(mix(MUTED, TEXT, hover), AMBER, on), 1.6);
        if !narrow {
            let font = if selected { theme::semibold(13.5) } else { theme::medium(13.5) };
            let color = mix(MUTED, TEXT, hover.max(on));
            painter.text(pos2(rect.min.x + 42.0, rect.center().y), Align2::LEFT_CENTER, label, font, color);
        }
        if let Some(color) = dot {
            let dot = if narrow { pos2(rect.max.x - 9.0, rect.min.y + 9.0) } else { pos2(rect.max.x - 16.0, rect.center().y) };
            painter.circle_filled(dot, 3.5, color);
        }
        widgets::focus_ring(ui, &response, rect, 10);
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        let response = if narrow { response.on_hover_text(label) } else { response };
        response.clicked()
    }
}

fn tab_id(tab: Tab) -> Id {
    Id::unique(("tab", tab as u8))
}
