//! The phone list: phones sharing on this network, saved phones that are away, and the way to add one by
//! address. Saved phones open by themselves when they go live, unless that is turned off.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, CornerRadius, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::discovery::{Phone, Via};
use crate::shared::Shared;
use crate::ui::icons;
use crate::ui::shell::{self, Shell, TitleAction, TitleBar};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look};
use crate::update::UpdateState;
use crate::UserEvent;

const TITLE: f32 = 42.0;

/// What the phone list asks the app to do.
pub enum Request {
    Open(Phone),
    /// The window's close button: quit, or keep running in the notification area.
    Close,
    Settings,
    InstallUpdate,
    /// Make this phone the PC's speaker, or stop that.
    Speaker(String, bool),
}

/// A row of the list: a phone on the network, or a saved one that is away.
struct Row {
    id: String,
    name: String,
    phone: Option<Phone>,
    saved: bool,
}

pub struct MainWindow {
    pub shell: Shell,
    state: State,
}

struct State {
    window_id: winit::window::WindowId,
    shared: Arc<Shared>,
    /// Phones listed the last time, to tell which ones just arrived.
    previous: HashSet<String>,
    first_list: bool,
    /// Phones opened by themselves while they stay on the network; one that leaves and comes back opens again.
    auto_opened: HashSet<String>,
    /// When each row first showed, for its arrival.
    arrived: HashMap<String, Instant>,
    add_open: bool,
    add_text: String,
    add_message: Option<(String, bool, Option<Instant>)>,
    add_pending: bool,
    add_results: (Sender<Result<Phone, String>>, Receiver<Result<Phone, String>>),
    restarting: bool,
    focus_add: bool,
}

impl MainWindow {
    pub fn new(event_loop: &ActiveEventLoop, shared: Arc<Shared>) -> Result<MainWindow, String> {
        let attributes = Window::default_attributes()
            .with_title("Lumen")
            .with_inner_size(winit::dpi::LogicalSize::new(440.0, 600.0))
            .with_min_inner_size(winit::dpi::LogicalSize::new(360.0, 460.0));
        let shell = Shell::new(event_loop, &shared.gpu, attributes, shared.proxy.clone())?;
        let state = State {
            window_id: shell.window.id(),
            shared,
            previous: HashSet::new(),
            first_list: true,
            auto_opened: HashSet::new(),
            arrived: HashMap::new(),
            add_open: false,
            add_text: String::new(),
            add_message: None,
            add_pending: false,
            add_results: channel(),
            restarting: false,
            focus_add: false,
        };
        Ok(MainWindow { shell, state })
    }

    /// Opens saved phones that just went live, when that is on. Called whenever the list changes.
    pub fn auto_open(&mut self, open: &HashSet<String>) -> Vec<Phone> {
        self.state.auto_open(open)
    }

    pub fn draw(&mut self, open: &HashSet<String>) -> Vec<Request> {
        let window = Arc::clone(&self.shell.window);
        let state = &mut self.state;
        let mut requests = Vec::new();
        let before = state.prepare();
        self.shell.draw(None, |ui| state.ui(ui, &window, open, &before, &mut requests));
        requests
    }
}

/// What one frame of the list shows.
struct Frame {
    phones: Vec<Phone>,
    rows: Vec<Row>,
    searching: bool,
    open_saved: bool,
    update: UpdateState,
}

impl State {
    /// Opens saved phones that just went live, when that is on. Called whenever the list changes.
    pub fn auto_open(&mut self, open: &HashSet<String>) -> Vec<Phone> {
        let phones: Vec<Phone> = self.shared.discovery.phones().into_iter().filter(|phone| phone.live).collect();
        let present: HashSet<String> = phones.iter().map(|phone| phone.id.clone()).collect();
        self.auto_opened.retain(|id| present.contains(id));
        let settings = self.shared.store.get();
        let mut opening = Vec::new();
        if settings.open_saved {
            for phone in &phones {
                let is_new = self.first_list || !self.previous.contains(&phone.id);
                if is_new && settings.phones.contains_key(&phone.id) && !open.contains(&phone.id) && self.auto_opened.insert(phone.id.clone()) {
                    opening.push(phone.clone());
                }
            }
        }
        if !phones.is_empty() || self.first_list {
            self.first_list = false;
        }
        self.previous = present;
        opening
    }

    fn prepare(&mut self) -> Frame {
        while let Ok(result) = self.add_results.1.try_recv() {
            self.add_pending = false;
            match result {
                Ok(phone) => {
                    self.shared.store.add_address(&phone.address);
                    self.add_text.clear();
                    self.add_message = Some((format!("Added {}.", phone.name), false, Some(Instant::now() + Duration::from_secs(3))));
                }
                Err(error) => self.add_message = Some((error, true, None)),
            }
        }
        if let Some((_, _, Some(until))) = &self.add_message {
            if Instant::now() >= *until {
                self.add_message = None;
            }
        }
        // Phones with Link on stay on the network when they do not share; only sharing ones can be opened.
        let phones: Vec<Phone> = self.shared.discovery.phones().into_iter().filter(|phone| phone.live).collect();
        let searching = self.shared.discovery.is_searching();
        let settings = self.shared.store.get();
        let update = self.shared.updater.state();
        let mut rows: Vec<Row> = phones
            .iter()
            .map(|phone| Row { id: phone.id.clone(), name: phone.name.clone(), phone: Some(phone.clone()), saved: settings.phones.contains_key(&phone.id) })
            .collect();
        let present: HashSet<&str> = phones.iter().map(|phone| phone.id.as_str()).collect();
        for (id, saved) in &settings.phones {
            if !present.contains(id.as_str()) {
                let name = if saved.name.is_empty() { "Saved phone".to_string() } else { saved.name.clone() };
                rows.push(Row { id: id.clone(), name, phone: None, saved: true });
            }
        }
        let now = Instant::now();
        let shown: HashSet<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        self.arrived.retain(|id, _| shown.contains(id.as_str()));
        for row in &rows {
            self.arrived.entry(row.id.clone()).or_insert(now);
        }
        Frame { phones, rows, searching, open_saved: settings.open_saved, update }
    }

    fn ui(&mut self, ui: &mut Ui, window: &Window, open: &HashSet<String>, frame: &Frame, requests: &mut Vec<Request>) {
        let Frame { phones, rows, searching, open_saved, update } = frame;
        let frame_open_saved = open_saved;
        let searching = *searching;
        let mut open_saved = *open_saved;
        let shared = Arc::clone(&self.shared);
        let full = ui.max_rect();
        ui.painter().rect_stroke(full, CornerRadius::ZERO, Stroke::new(1.0, HAIRLINE), StrokeKind::Inside);

        // ---------------------------------------------------------------- title bar
        let title = Rect::from_min_size(full.min, vec2(full.width(), TITLE));
        let bar = TitleBar { title: "Lumen", height: TITLE, pin: None, maximize: false, brand: true };
        match shell::title_bar(ui, window, title, &bar) {
            Some(TitleAction::Minimize) => window.set_minimized(true),
            Some(TitleAction::Close) => requests.push(Request::Close),
            _ => {}
        }
        if searching {
            widgets::scan(ui, Rect::from_min_max(pos2(full.min.x, title.max.y - 2.0), pos2(full.max.x, title.max.y)), 1.3, 0.35);
        }

        // ---------------------------------------------------------------- footer
        let footer_height = footer_height(self.add_open, self.add_message.is_some());
        let footer = Rect::from_min_max(pos2(full.min.x, full.max.y - footer_height), full.max);
        ui.painter().rect_filled(footer.shrink(1.0), CornerRadius::ZERO, WELL);
        ui.painter().hline(footer.x_range().shrink(1.0), footer.min.y, Stroke::new(1.0, HAIRLINE));
        let inner = Rect::from_min_max(footer.min + vec2(24.0, 14.0), footer.max - vec2(24.0, 18.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 12.0);
            if widgets::toggle(ui, &mut open_saved, "Open saved phones when they go live").changed() {
                let on = open_saved;
                shared.store.update(|settings| settings.open_saved = on);
                if on {
                    // Turned on: open the saved phones that are live now.
                    self.first_list = true;
                }
            }
            self.add_form(ui);
        });

        // ---------------------------------------------------------------- content
        let content = Rect::from_min_max(pos2(full.min.x + 1.0, title.max.y), pos2(full.max.x - 1.0, footer.min.y));
        ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let width = ui.available_width();
                let (_, top) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
                let _ = top;
                let inset = |ui: &mut Ui, height: f32| {
                    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                    Rect::from_min_max(pos2(rect.min.x + 16.0, rect.min.y), pos2(rect.max.x - 16.0, rect.max.y))
                };
                if let UpdateState::Ready { version } = update {
                    let rect = inset(ui, 62.0);
                    if self.update_card(ui, rect, version) {
                        self.restarting = true;
                        requests.push(Request::InstallUpdate);
                    }
                    ui.add_space(16.0);
                }
                // Heading
                let rect = inset(ui, 58.0);
                let head = rect.shrink2(vec2(8.0, 0.0));
                ui.painter().text(head.min, Align2::LEFT_TOP, "Phones", theme::semibold(28.0), TEXT);
                let subtitle = if !phones.is_empty() {
                    let count = phones.len();
                    format!("{count} {} sharing on this network", if count == 1 { "phone is" } else { "phones are" })
                } else if searching {
                    "Looking on your Wi-Fi…".to_string()
                } else {
                    "Watching your Wi-Fi for phones".to_string()
                };
                ui.painter().text(pos2(head.min.x, head.min.y + 37.0), Align2::LEFT_TOP, subtitle, theme::regular(13.5), MUTED);
                let search = Rect::from_min_size(pos2(head.max.x - 38.0, head.min.y + 2.0), vec2(38.0, 38.0));
                let gear = search.translate(vec2(-38.0 - 8.0, 0.0));
                let look = IconLook { size: 38.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: false, dim: false };
                if widgets::icon_button(ui, Id::unique("settings"), gear, &icons::SETTINGS, look, "Settings").clicked() {
                    requests.push(Request::Settings);
                }
                let look = IconLook { size: 38.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: searching, dim: false };
                let response = widgets::icon_button(ui, Id::unique("search"), search, &icons::REFRESH, look, "Search the network again");
                if response.clicked() && !searching {
                    let discovery = Arc::clone(&shared.discovery);
                    shared.runtime.spawn(async move {
                        discovery.search().await;
                    });
                }
                ui.add_space(18.0);

                if rows.is_empty() {
                    let rect = inset(ui, 230.0);
                    empty_state(ui, rect);
                }
                for row in rows {
                    let rect = inset(ui, 68.0);
                    let since = self.arrived.get(&row.id).map(|at| at.elapsed().as_secs_f32()).unwrap_or(1.0);
                    if let Some(request) = phone_row(ui, rect, row, open, *frame_open_saved, since, &shared) {
                        requests.push(request);
                    }
                    ui.add_space(8.0);
                }
                ui.add_space(8.0);
            });
        });
        shell::resize_edges(ui, window, full);
    }

    fn add_form(&mut self, ui: &mut Ui) {
        let link = ui.painter().layout_no_wrap("Add by address".into(), theme::medium(13.5), FAINT);
        let (rect, response) = ui.allocate_exact_size(link.size(), Sense::click());
        let hover = ui.ctx().animate_bool_with_time(response.id, response.hovered(), theme::motion(0.15));
        ui.painter().galley(rect.min, link, widgets::mix(FAINT, TEXT, hover));
        widgets::focus_ring(ui, &response, rect, 4);
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.add_open = !self.add_open;
            self.focus_add = self.add_open;
            if !self.add_open {
                self.add_message = None;
            }
        }
        if self.add_open {
            let width = ui.available_width();
            let (row, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
            let button_width = 72.0;
            let field = Rect::from_min_max(row.min, pos2(row.max.x - button_width - 8.0, row.max.y));
            let edit = egui::TextEdit::singleline(&mut self.add_text)
                .hint_text("192.168.1.20:8080")
                .font(theme::regular(14.0))
                .margin(vec2(12.0, 9.0))
                .char_limit(80)
                .frame(egui::Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, HAIRLINE)).corner_radius(CornerRadius::same(11)))
                .desired_width(field.width());
            let response = ui.put(field, edit);
            if self.focus_add {
                response.request_focus();
                self.focus_add = false;
            }
            if response.has_focus() {
                widgets::focus_ring(ui, &response, field, 11);
            }
            let submit_by_key = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let button = Rect::from_min_max(pos2(row.max.x - button_width, row.min.y), row.max);
            let clicked = widgets::button_in(ui, button, "Add", &Look::small(Kind::Primary), !self.add_pending).clicked();
            if (clicked || submit_by_key) && !self.add_pending {
                self.submit_address(ui);
            }
        }
        if let Some((message, error, _)) = &self.add_message {
            let color = if *error { DANGER } else { MUTED };
            let width = ui.available_width();
            let height = widgets::text_height(ui, message, theme::regular(13.0), width);
            let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            widgets::paragraph(ui, rect.min, message, theme::regular(13.0), color, width);
        }
    }

    fn submit_address(&mut self, ui: &Ui) {
        let address = self.add_text.trim().to_string();
        if address.is_empty() {
            self.focus_add = true;
            return;
        }
        self.add_pending = true;
        self.add_message = Some(("Checking…".into(), false, None));
        let discovery = Arc::clone(&self.shared.discovery);
        let sender = self.add_results.0.clone();
        let proxy = self.shared.proxy.clone();
        let id = self.window_id;
        self.shared.runtime.spawn(async move {
            let result = discovery.add(&address).await;
            let _ = sender.send(result);
            let _ = proxy.send_event(UserEvent::Wake(id));
        });
        ui.ctx().request_repaint();
    }

    fn update_card(&self, ui: &mut Ui, rect: Rect, version: &str) -> bool {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(16), SURFACE);
        painter.rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, AMBER.gamma_multiply(0.35)), StrokeKind::Inside);
        let mark = Rect::from_min_size(pos2(rect.min.x + 14.0, rect.center().y - 18.0), vec2(36.0, 36.0));
        painter.rect_filled(mark, CornerRadius::same(11), RAISED);
        icons::paint(painter, Rect::from_center_size(mark.center(), vec2(20.0, 20.0)), &icons::DOWNLOAD, AMBER, 1.5);
        let label = if self.restarting { "Restarting…" } else { "Restart" };
        let look = Look::small(Kind::Primary);
        let width = widgets::button_width(ui, label, &look);
        let button = Rect::from_min_size(pos2(rect.max.x - 12.0 - width, rect.center().y - 18.0), vec2(width, 36.0));
        let text_x = mark.max.x + 12.0;
        let text_width = (button.min.x - 12.0 - text_x).max(40.0);
        let title = format!("Lumen {version} is ready");
        let painter = ui.painter().clone();
        painter.text(pos2(text_x, rect.min.y + 12.0), Align2::LEFT_TOP, title, theme::semibold(14.0), TEXT);
        widgets::paragraph(ui, pos2(text_x, rect.min.y + 31.0), "Restart to install it.", theme::regular(12.5), MUTED, text_width);
        widgets::button_in(ui, button, label, &look, !self.restarting).clicked()
    }
}

fn footer_height(add_open: bool, message: bool) -> f32 {
    let mut height = 14.0 + 22.0 + 12.0 + 18.0 + 18.0;
    if add_open {
        height += 12.0 + 36.0;
    }
    if message {
        height += 12.0 + 18.0;
    }
    height
}

fn phone_row(ui: &mut Ui, rect: Rect, row: &Row, open: &HashSet<String>, open_saved: bool, since: f32, shared: &Shared) -> Option<Request> {
    // Rows rise into place as they arrive.
    let t = theme::ease((since / theme::motion(0.55).max(0.001)).min(1.0));
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    let rect = rect.translate(vec2(0.0, 10.0 * (1.0 - t)));
    let fade = t;
    let is_open = open.contains(&row.id);
    let away = row.phone.is_none();
    let painter = ui.painter();
    if !away {
        painter.rect_filled(rect, CornerRadius::same(16), SURFACE.gamma_multiply(fade));
    }
    let border = if is_open { AMBER.gamma_multiply(0.35) } else { HAIRLINE };
    painter.rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, border.gamma_multiply(fade)), StrokeKind::Inside);

    let glyph = Rect::from_min_size(pos2(rect.min.x + 14.0, rect.center().y - 21.0), vec2(42.0, 42.0));
    painter.rect_filled(glyph, CornerRadius::same(12), if away { SURFACE } else { RAISED }.gamma_multiply(fade));
    let color = if away { FAINT } else { AMBER };
    icons::paint(painter, Rect::from_center_size(glyph.center(), vec2(22.0, 22.0)), &icons::PHONE, color.gamma_multiply(fade), 1.56);
    if !away {
        let dot = pos2(glyph.max.x - 11.0, glyph.min.y + 11.0);
        painter.circle_filled(dot, 6.0, RAISED);
        widgets::live_dot(ui, dot, 4.0);
    }

    let (label, look, request) = match &row.phone {
        None => ("Forget", Look::small(Kind::Ghost), None),
        Some(phone) if is_open => ("Show", Look::small(Kind::Ghost), Some(phone)),
        Some(phone) => ("Open", Look::small(Kind::Primary), Some(phone)),
    };
    let width = widgets::button_width(ui, label, &look);
    let button = Rect::from_min_size(pos2(rect.max.x - 12.0 - width, rect.center().y - 18.0), vec2(width, 36.0));
    let text_x = glyph.max.x + 14.0;
    let link = shared.links.get(&row.id);
    let speaker = link.as_ref().is_some_and(|link| link.speaker);
    let plays = link.as_ref().is_some_and(|link| link.can(lumen_link::message::features::SPEAKER));
    // Where the speaker button goes, for a phone that can be this PC's speaker.
    let sound = (speaker || plays).then(|| Rect::from_min_size(pos2(button.min.x - 6.0 - 36.0, button.min.y), vec2(36.0, 36.0)));
    let text_width = (sound.unwrap_or(button).min.x - 14.0 - text_x).max(20.0);
    let link = link.filter(|link| link.state == crate::sync::link::State::Linked);
    let meta = match &row.phone {
        _ if speaker && link.is_some() => "Playing this PC's sound".to_string(),
        None if link.is_some() => {
            let mut parts = vec!["Linked".to_string()];
            if let Some(battery) = link.as_ref().and_then(|link| link.status).and_then(|status| status.battery) {
                parts.push(format!("{battery}%"));
            }
            parts.push(if open_saved { "opens when it goes live".into() } else { "not sharing".into() });
            parts.join(" · ")
        }
        None if open_saved => "Saved · opens when it goes live".to_string(),
        None => "Saved · not sharing".to_string(),
        Some(phone) => {
            let via = match phone.via {
                Via::Nearby => "nearby",
                Via::Search => "found by search",
                Via::Added => "added by address",
            };
            let mut parts = vec![phone.address.clone(), via.to_string()];
            if row.saved {
                parts.push("saved".into());
            }
            parts.join(" · ")
        }
    };
    let name_color = if away { MUTED } else { TEXT };
    let name = single_line(ui, &row.name, theme::semibold(15.0), name_color.gamma_multiply(fade), text_width);
    let meta = single_line(ui, &meta, theme::regular(12.5), FAINT.gamma_multiply(fade), text_width);
    let total = name.size().y + 3.0 + meta.size().y;
    let top = rect.center().y - total / 2.0;
    let name_height = name.size().y;
    ui.painter().galley(pos2(text_x, top), name, TEXT);
    ui.painter().galley(pos2(text_x, top + name_height + 3.0), meta, FAINT);

    if let Some(rect) = sound {
        let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: !speaker, danger: false, on: speaker, dim: false };
        let label = if speaker { "Stop playing this PC's sound on the phone" } else { "Play this PC's sound on the phone" };
        if widgets::icon_button(ui, Id::unique(("speaker", &row.id)), rect, &icons::SPEAKER, look, label).clicked() {
            return Some(Request::Speaker(row.id.clone(), !speaker));
        }
    }
    let response = ui.push_id(&row.id, |ui| widgets::button_in(ui, button, label, &look, true)).inner;
    if response.clicked() {
        return match request {
            Some(phone) => Some(Request::Open(phone.clone())),
            None => {
                shared.store.forget_phone(&row.id);
                None
            }
        };
    }
    None
}

fn single_line(ui: &Ui, text: &str, font: egui::FontId, color: egui::Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// Shown while no phone is listed: rings pulse out of a phone, like it calling out on the network.
fn empty_state(ui: &mut Ui, rect: Rect) {
    let center = pos2(rect.center().x, rect.min.y + 34.0 + 44.0);
    let painter = ui.painter();
    if theme::motion(1.0) > 0.0 {
        let time = ui.input(|input| input.time);
        for offset in [0.0, 1.4] {
            let phase = (((time + offset) % 2.8) / 2.8) as f32;
            let eased = theme::ease_out(phase);
            let radius = 44.0 * (0.45 + 0.7 * eased);
            let alpha = 0.9 * (1.0 - eased);
            painter.circle_stroke(center, radius, Stroke::new(1.0, AMBER.gamma_multiply(0.5 * alpha)));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    } else {
        painter.circle_stroke(center, 36.0, Stroke::new(1.0, AMBER.gamma_multiply(0.35)));
    }
    icons::paint(painter, Rect::from_center_size(center, vec2(34.0, 34.0)), &icons::PHONE, AMBER, 2.1);
    let mut y = center.y + 44.0 + 22.0;
    painter.text(pos2(rect.center().x, y), Align2::CENTER_TOP, "No phone is sharing yet", theme::semibold(16.0), TEXT);
    y += 28.0;
    let width = rect.width().min(270.0);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    job.halign = egui::Align::Center;
    let regular = egui::TextFormat { font_id: theme::regular(13.5), color: MUTED, line_height: Some(20.0), ..Default::default() };
    let strong = egui::TextFormat { font_id: theme::semibold(13.5), color: TEXT, line_height: Some(20.0), ..Default::default() };
    job.append("Open Lumen on your phone and tap ", 0.0, regular.clone());
    job.append("Share screen", 0.0, strong);
    job.append(". It shows up here by itself.", 0.0, regular);
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.center().x, y), galley, MUTED);
}
