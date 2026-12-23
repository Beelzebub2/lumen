//! The Phones page: phones sharing on this network and saved phones, each with everything it can do, and the way to
//! add one by address. Saved phones open by themselves when they go live, unless that is turned off.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Id, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo};

use lumen_link::message::features;

use super::{Request, View};
use crate::discovery::{Phone, Via};
use crate::shared::Shared;
use crate::store::{SavedPhone, Settings};
use crate::sync::link::{PairError, PhoneLink, State as LinkState};
use crate::ui::device::{Device, Seen};
use crate::ui::form::{self, Card, Page};
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look};
use crate::UserEvent;

/// The height of a phone's card while its options are closed.
const HERO: f32 = 148.0;

/// A phone in the list: one on the network, or a saved one that is away.
struct Row {
    id: String,
    name: String,
    /// The phone as it shares now.
    live: Option<Phone>,
    /// Where the phone answers, sharing or not.
    address: Option<(String, Via)>,
    /// Address of an unsaved phone that supports screen-free pairing over `/link`.
    pair_address: Option<String>,
    saved: bool,
}

/// What one frame of the page shows.
pub struct List {
    rows: Vec<Row>,
    /// How many phones share now.
    pub live: usize,
    pub searching: bool,
    settings: Settings,
}

pub struct Phones {
    window_id: winit::window::WindowId,
    shared: Arc<Shared>,
    /// Phones listed the last time, to tell which ones just arrived.
    previous: HashSet<String>,
    first_list: bool,
    /// Phones opened by themselves while they stay on the network; one that leaves and comes back opens again.
    auto_opened: HashSet<String>,
    /// When each phone first showed, for its arrival.
    arrived: HashMap<String, Instant>,
    /// The phone whose options are open.
    expanded: Option<String>,
    /// The phone Lumen asks about before forgetting it.
    forgetting: Option<String>,
    add_open: bool,
    add_text: String,
    add_message: Option<(String, bool, Option<Instant>)>,
    add_pending: bool,
    add_results: (Sender<Result<Phone, String>>, Receiver<Result<Phone, String>>),
    focus_add: bool,
    pairing: Option<String>,
    pin_text: String,
    pin_pending: bool,
    pin_error: Option<String>,
    focus_pin: bool,
    pair_results: (
        Sender<(String, String, String, Result<String, PairError>)>,
        Receiver<(String, String, String, Result<String, PairError>)>,
    ),
    paired_changed: bool,
}

impl Phones {
    pub fn new(shared: Arc<Shared>, window_id: winit::window::WindowId) -> Phones {
        Phones {
            window_id,
            shared,
            previous: HashSet::new(),
            first_list: true,
            auto_opened: HashSet::new(),
            arrived: HashMap::new(),
            expanded: None,
            forgetting: None,
            add_open: false,
            add_text: String::new(),
            add_message: None,
            add_pending: false,
            add_results: channel(),
            focus_add: false,
            pairing: None,
            pin_text: String::new(),
            pin_pending: false,
            pin_error: None,
            focus_pin: false,
            pair_results: channel(),
            paired_changed: false,
        }
    }

    /// Another page opens: a question left unanswered here is taken back.
    pub fn leave(&mut self) {
        self.forgetting = None;
    }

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

    pub fn prepare(&mut self) -> List {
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
        while let Ok((id, name, address, result)) = self.pair_results.1.try_recv() {
            self.pin_pending = false;
            match result {
                Ok(key) => {
                    self.shared.store.save_phone(&id, Some(&key), &name);
                    self.shared.store.remember_address(&id, &address);
                    self.shared.links.wake();
                    if self.pairing.as_deref() == Some(id.as_str()) {
                        self.pairing = None;
                        self.pin_text.clear();
                        self.pin_error = None;
                    }
                    self.paired_changed = true;
                }
                Err(error) => {
                    if self.pairing.as_deref() == Some(id.as_str()) {
                        self.pin_error = Some(error.to_string());
                    }
                }
            }
        }
        let found = self.shared.discovery.phones();
        let settings = self.shared.store.get();
        // Show phones that are sharing, plus unsaved phones that support screen-free Link pairing.
        let mut rows: Vec<Row> = found
            .iter()
            .filter(|phone| phone.live || (phone.link && phone.pair && !settings.phones.contains_key(&phone.id)))
            .map(|phone| {
                let saved = settings.phones.contains_key(&phone.id);
                Row {
                    id: phone.id.clone(),
                    name: phone.name.clone(),
                    live: phone.live.then_some(phone.clone()),
                    address: Some((phone.address.clone(), phone.via)),
                    pair_address: (!saved && phone.link && phone.pair).then(|| phone.address.clone()),
                    saved,
                }
            })
            .collect();
        let live = rows.iter().filter(|row| row.live.is_some()).count();
        for (id, saved) in &settings.phones {
            if !rows.iter().any(|row| row.id == *id) {
                let name = if saved.name.is_empty() { "Saved phone".to_string() } else { saved.name.clone() };
                let address = found.iter().find(|phone| phone.id == *id).map(|phone| (phone.address.clone(), phone.via));
                rows.push(Row { id: id.clone(), name, live: None, address, pair_address: None, saved: true });
            }
        }
        let now = Instant::now();
        self.arrived.retain(|id, _| rows.iter().any(|row| row.id == *id));
        for row in &rows {
            self.arrived.entry(row.id.clone()).or_insert(now);
        }
        List { rows, live, searching: self.shared.discovery.is_searching(), settings }
    }

    /// Draws the page. `height` is how much of it the window shows.
    pub fn page(&mut self, ui: &mut Ui, page: &Page, height: f32, view: &View, list: &List, requests: &mut Vec<Request>) {
        if std::mem::take(&mut self.paired_changed) {
            requests.push(Request::Changed);
        }
        let top = ui.cursor().min.y;
        self.header(ui, page, list, view);
        form::reveal(ui, Id::unique("add-by-address"), self.add_open, |ui| self.add_form(ui, page));
        if list.rows.is_empty() {
            let room = (height - (ui.cursor().min.y - top) - 72.0).max(EMPTY);
            empty_state(ui, page, room);
            return;
        }
        for row in &list.rows {
            self.phone(ui, page, view, list, row, requests);
            page.space(ui, 14.0);
        }
        if list.settings.phones.is_empty() {
            return;
        }
        page.space(ui, 12.0);
        page.subheading(ui, "All saved phones");
        let mut card = Card::begin(ui, page);
        let title = "Open saved phones when they go live";
        if let Some(on) = card.switch(ui, "open-saved", title, "A phone's screen opens by itself as soon as it starts sharing.", list.settings.open_saved, true) {
            self.shared.store.update(|settings| settings.open_saved = on);
            // Turned on: open the saved phones that are live now.
            self.first_list |= on;
            requests.push(Request::Changed);
        }
        let detail = "Keeps notifications, the clipboard and battery in step, even when nothing is shared. Encrypted, and only on your network.";
        if let Some(on) = card.switch(ui, "link", "Link saved phones", detail, list.settings.link, true) {
            self.shared.store.update(|settings| settings.link = on);
            requests.push(Request::Changed);
        }
        card.end(ui);
    }

    fn header(&mut self, ui: &mut Ui, page: &Page, list: &List, view: &View) {
        let top = ui.cursor().min.y;
        let linked = view.links.values().filter(|link| link.state == LinkState::Linked).count();
        let subtitle = match (list.live, linked) {
            (1, _) => "1 phone is sharing its screen".to_string(),
            (2.., _) => format!("{} phones are sharing their screens", list.live),
            (0, 1) => "1 phone linked".to_string(),
            (0, 2..) => format!("{linked} phones linked"),
            (0, 0) if list.searching => "Looking on your Wi-Fi…".to_string(),
            (0, 0) => "Watching your Wi-Fi for phones".to_string(),
        };
        page.heading(ui, "Phones", &subtitle);

        let search = Rect::from_min_size(pos2(page.left + page.width - 36.0, top), vec2(36.0, 36.0));
        let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: list.searching, dim: false };
        let response = widgets::icon_button(ui, Id::unique("search"), search, &icons::REFRESH, look, "Search the network again");
        if response.clicked() && !list.searching {
            self.shared.discovery.nudge();
            self.shared.links.verify_and_wake();
            let discovery = Arc::clone(&self.shared.discovery);
            self.shared.runtime.spawn(async move {
                discovery.search().await;
            });
        }
        let label = "Add by address";
        let width = widgets::action_width(ui, label);
        let add = Rect::from_min_size(pos2(search.min.x - 8.0 - width, top), vec2(width, 36.0));
        let hint = if self.add_open { "" } else { "For a phone that does not show up by itself" };
        if widgets::action_button(ui, Id::unique("add"), add, &icons::PLUS, label, self.add_open, hint).clicked() {
            self.add_open = !self.add_open;
            self.focus_add = self.add_open;
            if !self.add_open {
                self.add_message = None;
            }
        }
    }

    fn add_form(&mut self, ui: &mut Ui, page: &Page) {
        let mut card = Card::begin(ui, page);
        let note = "Lumen on the phone shows its address on its home screen.";
        let (message, color) = match &self.add_message {
            Some((message, true, _)) => (message.as_str(), DANGER),
            Some((message, false, _)) => (message.as_str(), MUTED),
            None => (note, FAINT),
        };
        let message_height = widgets::text_height(ui, message, theme::regular(12.5), page.width - 32.0);
        let row = card.row(ui, 14.0 + 38.0 + 10.0 + message_height + 14.0);
        widgets::paragraph(ui, pos2(row.min.x + 16.0, row.min.y + 62.0), message, theme::regular(12.5), color, page.width - 32.0);

        let button = Rect::from_min_size(pos2(row.max.x - 14.0 - 72.0, row.min.y + 14.0), vec2(72.0, 38.0));
        let field = Rect::from_min_max(row.min + vec2(14.0, 14.0), pos2(button.min.x - 8.0, button.max.y));
        let edit = egui::TextEdit::singleline(&mut self.add_text)
            .hint_text("192.168.1.20:8080")
            .font(theme::regular(14.0))
            .char_limit(80)
            .desired_width(field.width())
            .frame(
                egui::Frame::new()
                    .fill(WELL)
                    .stroke(Stroke::new(1.0, HAIRLINE))
                    .corner_radius(CornerRadius::same(11))
                    .inner_margin(egui::Margin::symmetric(12, 9)),
            );
        // In a Ui of its own, so the card's rows stay where they are.
        let response = ui.new_child(egui::UiBuilder::new().max_rect(field)).put(field, edit);
        if self.focus_add {
            response.request_focus();
            self.focus_add = false;
        }
        widgets::focus_ring(ui, &response, field, 11);
        let submit_by_key = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let clicked = widgets::button_in(ui, button, "Add", &Look::small(Kind::Primary), !self.add_pending).clicked();
        if (clicked || submit_by_key) && !self.add_pending {
            self.submit_address(ui);
        }
        card.end(ui);
        page.space(ui, 14.0);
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

    /// A phone's card: how it is doing, what it can do now, and its options when they are open.
    fn phone(&mut self, ui: &mut Ui, page: &Page, view: &View, list: &List, row: &Row, requests: &mut Vec<Request>) {
        let since = self.arrived.get(&row.id).map_or(1.0, |at| at.elapsed().as_secs_f32());
        let t = theme::ease((since / theme::motion(0.5).max(0.001)).min(1.0));
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        ui.scope(|ui| {
            // It rises into place as it arrives.
            ui.multiply_opacity(t);
            ui.add_space(8.0 * (1.0 - t));
            let link = view.links.get(&row.id);
            let expanded = self.expanded.as_deref() == Some(row.id.as_str());
            let pairing = row.pair_address.is_some() && self.pairing.as_deref() == Some(row.id.as_str());
            let mut card = Card::begin(ui, page);
            let rect = card.row(ui, HERO);
            let (toggle_more, toggle_pair) = hero(ui, rect, row, link, list, view.open.contains(&row.id), expanded, pairing, requests);
            if toggle_more {
                self.expanded = if expanded { None } else { Some(row.id.clone()) };
                self.forgetting = None;
            }
            if toggle_pair {
                if pairing {
                    self.pairing = None;
                    self.pin_error = None;
                } else {
                    self.pairing = Some(row.id.clone());
                    self.pin_text.clear();
                    self.pin_error = None;
                    self.focus_pin = true;
                }
            }
            form::reveal(ui, Id::unique(("pair", &row.id)), pairing, |ui| self.pair_form(ui, &mut card, page, row));
            form::reveal(ui, Id::unique(("options", &row.id)), expanded, |ui| self.options(ui, &mut card, row, link, list, requests));
            let rect = card.end(ui);
            if row.live.is_some() {
                ui.painter().rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, AMBER.gamma_multiply(0.32)), StrokeKind::Inside);
            }
        });
    }

    fn pair_form(&mut self, ui: &mut Ui, card: &mut Card, page: &Page, row: &Row) {
        let Some(address) = row.pair_address.clone() else { return };
        let (message, color) = if self.pin_pending {
            ("Linking…", MUTED)
        } else if let Some(error) = &self.pin_error {
            (error.as_str(), DANGER)
        } else {
            ("Enter the 6-digit PIN shown in Lumen on your phone.", FAINT)
        };
        let message_height = widgets::text_height(ui, message, theme::regular(12.5), page.width - 32.0);
        let rect = card.row(ui, 14.0 + 38.0 + 10.0 + message_height + 14.0);
        widgets::paragraph(ui, pos2(rect.min.x + 16.0, rect.min.y + 62.0), message, theme::regular(12.5), color, page.width - 32.0);

        let button = Rect::from_min_size(pos2(rect.max.x - 14.0 - 76.0, rect.min.y + 14.0), vec2(76.0, 38.0));
        let field = Rect::from_min_max(rect.min + vec2(14.0, 14.0), pos2(button.min.x - 8.0, button.max.y));
        let edit = egui::TextEdit::singleline(&mut self.pin_text)
            .hint_text("123456")
            .font(theme::regular(14.0))
            .char_limit(12)
            .desired_width(field.width())
            .frame(
                egui::Frame::new()
                    .fill(WELL)
                    .stroke(Stroke::new(1.0, HAIRLINE))
                    .corner_radius(CornerRadius::same(11))
                    .inner_margin(egui::Margin::symmetric(12, 9)),
            );
        let response = ui.new_child(egui::UiBuilder::new().max_rect(field)).put(field, edit);
        if self.focus_pin {
            response.request_focus();
            self.focus_pin = false;
        }
        widgets::focus_ring(ui, &response, field, 11);
        let submit_by_key = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let clicked = widgets::button_in(ui, button, "Link", &Look::small(Kind::Primary), !self.pin_pending).clicked();
        if (clicked || submit_by_key) && !self.pin_pending {
            self.submit_pin(ui, &row.id, &row.name, &address);
        }
    }

    fn submit_pin(&mut self, ui: &Ui, phone_id: &str, name: &str, address: &str) {
        let pin: String = self.pin_text.chars().filter(|c| c.is_ascii_digit()).collect();
        if pin.len() != 6 {
            self.pin_error = Some("Enter the 6 digits shown on your phone.".into());
            self.focus_pin = true;
            return;
        }
        self.pin_pending = true;
        self.pin_error = None;
        let links = Arc::clone(&self.shared.links);
        let sender = self.pair_results.0.clone();
        let proxy = self.shared.proxy.clone();
        let window_id = self.window_id;
        let (phone_id, name, address) = (phone_id.to_string(), name.to_string(), address.to_string());
        self.shared.runtime.spawn(async move {
            let result = links.pair(&phone_id, &address, &pin).await;
            let _ = sender.send((phone_id, name, address, result));
            let _ = proxy.send_event(UserEvent::Wake(window_id));
        });
        ui.ctx().request_repaint();
    }

    fn options(&mut self, ui: &mut Ui, card: &mut Card, row: &Row, link: Option<&PhoneLink>, list: &List, requests: &mut Vec<Request>) {
        if let Some(saved) = list.settings.phones.get(&row.id) {
            let detail = if list.settings.link {
                "Notifications, clipboard, battery and sound. Off keeps the phone saved for its screen only."
            } else {
                "Turn on Link saved phones below first."
            };
            if let Some(on) = card.switch(ui, &format!("link-{}", row.id), "Link this phone", detail, saved.link, list.settings.link) {
                self.shared.store.update(|settings| {
                    if let Some(saved) = settings.phones.get_mut(&row.id) {
                        saved.link = on;
                    }
                });
                requests.push(Request::Changed);
            }
        } else {
            let detail = if row.pair_address.is_some() {
                "Click Link and enter the 6-digit PIN shown in Lumen on your phone. It stays linked even when you are not sharing."
            } else {
                "Open its screen and enter the PIN with Remember this PC ticked. It then stays here, opens by itself and can link to this PC."
            };
            card.text(ui, "Not saved yet", detail);
        }
        if link.is_some_and(|link| link.state == LinkState::Linked && !link.can(features::SPEAKER)) {
            let detail = "To play this PC's sound, the phone needs Lumen 1.4 or later, with Play a PC's sound turned on in its Link settings.";
            card.text(ui, "Not ready as a speaker", detail);
        }
        if let Some((address, via)) = &row.address {
            let via = match via {
                Via::Nearby => "announced by the phone",
                Via::Search => "found by search",
                Via::Added => "added by you",
            };
            card.text(ui, "Address", &format!("{address} · {via}"));
        }
        if !row.saved {
            return;
        }
        if self.forgetting.as_deref() == Some(row.id.as_str()) {
            match card.confirm(ui, &format!("Forget {}?", row.name), "It unlinks from this PC, and asks for its PIN the next time you open it.", "Forget") {
                Some(true) => {
                    self.shared.store.forget_phone(&row.id);
                    self.forgetting = None;
                    self.expanded = None;
                    requests.push(Request::Changed);
                }
                Some(false) => self.forgetting = None,
                None => {}
            }
        } else if card.button(ui, &format!("forget-{}", row.id), "Forget this phone", "Removes it, and the key that opens it without a PIN.", "Forget…", true) {
            self.forgetting = Some(row.id.clone());
        }
    }
}

/// What a phone's buttons do.
enum Act {
    Ring,
    Speaker(bool),
}

/// The top of a phone's card: the phone itself, its name and state, and what it can do now. Returns whether its
/// options and pairing rows should toggle.
#[allow(clippy::too_many_arguments)]
fn hero(
    ui: &mut Ui,
    rect: Rect,
    row: &Row,
    link: Option<&PhoneLink>,
    list: &List,
    is_open: bool,
    expanded: bool,
    pairing: bool,
    requests: &mut Vec<Request>,
) -> (bool, bool) {
    let base = Id::unique(("phone", &row.id));
    let live = row.live.is_some();
    let status = status(row, link, &list.settings, is_open);
    ui.interact(rect, base, Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{}: {status}", row.name)));

    // The phone. Its picture opens it too.
    let picture = Rect::from_min_size(rect.min + vec2(14.0, 16.0), vec2(72.0, 116.0));
    let hover = if live {
        let response = ui.interact(picture, base.with("picture"), Sense::CLICK).on_hover_cursor(CursorIcon::PointingHand);
        if let (true, Some(phone)) = (response.clicked(), &row.live) {
            requests.push(Request::Open(phone.clone()));
        }
        ui.ctx().animate_bool_with_time(base.with("hover"), response.hovered(), theme::motion(0.2))
    } else {
        0.0
    };
    let device = looks(list.settings.phones.get(&row.id), &row.name);
    let painter = ui.painter_at(rect.shrink(1.0));
    if live {
        device.shine(&painter, picture, 0.62 + 0.38 * hover);
    }
    device.draw(&painter, picture, if live { 1.0 + hover } else { 0.0 });

    let left = picture.max.x + 16.0;
    let right = rect.max.x - 16.0;

    // Battery, at the end of the name's line.
    let battery = link.filter(|link| link.state == LinkState::Linked).and_then(|link| link.status);
    let mut name_right = right;
    if let Some(percent) = battery.and_then(|status| status.battery) {
        let charging = battery.is_some_and(|status| status.charging);
        let galley = ui.painter().layout_no_wrap(format!("{percent}%"), theme::medium(12.5), MUTED);
        let glyph = Rect::from_center_size(pos2(right - 13.0, rect.min.y + 31.0), vec2(26.0, 12.0));
        widgets::battery(ui.painter(), glyph, percent, charging);
        let text = pos2(glyph.min.x - 7.0 - galley.size().x, glyph.center().y - galley.size().y / 2.0);
        ui.painter().galley(text, galley, MUTED);
        name_right = text.x - 14.0;
        let whole = Rect::from_min_max(pos2(text.x, glyph.min.y - 6.0), glyph.max + vec2(0.0, 6.0));
        let label = if charging { format!("Battery {percent}%, charging") } else { format!("Battery {percent}%") };
        let response = ui.interact(whole, base.with("battery"), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &label));
        response.on_hover_text(label);
    }

    let mut job = egui::text::LayoutJob::simple_singleline(row.name.clone(), theme::semibold(18.0), TEXT);
    job.wrap = egui::text::TextWrapping::truncate_at_width((name_right - left).max(40.0));
    let name = ui.painter().layout_job(job);
    ui.painter().galley(pos2(left, rect.min.y + 31.0 - name.size().y / 2.0), name, TEXT);

    let status_top = rect.min.y + 48.0;
    let indent = if live { 15.0 } else { 0.0 };
    if live {
        widgets::live_dot(ui, pos2(left + 4.0, status_top + 8.5), 4.0);
    }
    let color = if link.is_some_and(|link| link.state == LinkState::Refused) && !live { AMBER } else { MUTED };
    widgets::paragraph(ui, pos2(left + indent, status_top), &status, theme::regular(13.0), color, right - left - indent);

    // The buttons, along the bottom.
    let y = rect.max.y - 16.0 - 36.0;
    let more = Rect::from_min_size(pos2(right - 36.0, y), vec2(36.0, 36.0));
    let mut x = left;
    if let Some(phone) = &row.live {
        let (label, kind) = if is_open { ("Show screen", Kind::Ghost) } else { ("Open screen", Kind::Primary) };
        let look = Look::small(kind);
        let width = widgets::button_width(ui, label, &look);
        let button = Rect::from_min_size(pos2(x, y), vec2(width, 36.0));
        if ui.push_id(&row.id, |ui| widgets::button_in(ui, button, label, &look, true)).inner.clicked() {
            requests.push(Request::Open(phone.clone()));
        }
        x += width + 8.0;
    }
    let mut toggle_pair = false;
    if row.pair_address.is_some() {
        let kind = if live || pairing { Kind::Ghost } else { Kind::Primary };
        let look = Look::small(kind);
        let label = "Link";
        let width = widgets::button_width(ui, label, &look);
        let button = Rect::from_min_size(pos2(x, y), vec2(width, 36.0));
        if ui.push_id(("pair-btn", &row.id), |ui| widgets::button_in(ui, button, label, &look, true)).inner.clicked() {
            toggle_pair = true;
        }
        x += width + 8.0;
    }
    let speaker = link.is_some_and(|link| link.speaker);
    let mut acts: Vec<(Act, &Icon, &str, &str, bool)> = Vec::new();
    if speaker || link.is_some_and(|link| link.can(features::SPEAKER)) {
        let (label, hint) = if speaker {
            ("Stop speaker", "Stop playing this PC's sound on the phone")
        } else {
            ("Use as speaker", "Play this PC's sound on the phone too")
        };
        acts.push((Act::Speaker(!speaker), &icons::SPEAKER, label, hint, speaker));
    }
    if link.is_some_and(|link| link.can(features::RING)) {
        acts.push((Act::Ring, &icons::RING, "Ring", "Ring the phone at full volume, to find it", false));
    }
    // Labels, while they fit beside each other; icons alone otherwise.
    let widths: f32 = acts.iter().map(|(_, _, label, _, _)| widgets::action_width(ui, label) + 8.0).sum();
    let labelled = x + widths <= more.min.x;
    let nothing_to_do = acts.is_empty() && !live && row.pair_address.is_none();
    for (index, (act, icon, label, hint, on)) in acts.into_iter().enumerate() {
        let width = if labelled { widgets::action_width(ui, label) } else { 36.0 };
        let button = Rect::from_min_size(pos2(x, y), vec2(width, 36.0));
        let id = base.with(("act", index));
        let response = if labelled {
            widgets::action_button(ui, id, button, icon, label, on, hint)
        } else {
            let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: !on, danger: false, on, dim: false };
            widgets::icon_button(ui, id, button, icon, look, hint)
        };
        if response.clicked() {
            requests.push(match act {
                Act::Ring => Request::Ring(row.id.clone()),
                Act::Speaker(on) => Request::Speaker(row.id.clone(), on),
            });
        }
        x += width + 8.0;
    }
    if nothing_to_do {
        let hint = "To see it here, open Lumen on the phone and tap Go live.";
        let width = more.min.x - 12.0 - left;
        let height = widgets::text_height(ui, hint, theme::regular(12.5), width);
        widgets::paragraph(ui, pos2(left, more.center().y - height / 2.0), hint, theme::regular(12.5), FAINT, width);
    }
    let label = if expanded { "Hide this phone's options" } else { "This phone's options" };
    (widgets::disclosure(ui, base.with("more"), more, expanded, label).clicked(), toggle_pair)
}

/// The phone as it said it looks when it last linked, or as its name suggests.
pub fn looks(saved: Option<&SavedPhone>, name: &str) -> Device {
    let look = saved.and_then(|saved| saved.look.as_ref());
    let seen = look.map(|look| Seen { width: look.width, height: look.height, corner: look.corner, cutouts: &look.cutouts, colors: &look.colors });
    Device::new(seen, saved.map_or("", |saved| &saved.model), name)
}

/// The line under a phone's name: what it is doing, and what happens next.
fn status(row: &Row, link: Option<&PhoneLink>, settings: &Settings, is_open: bool) -> String {
    let plays = link.is_some_and(|link| link.speaker && link.state == LinkState::Linked);
    let mut parts: Vec<&str> = Vec::new();
    if row.live.is_some() {
        parts.push(if is_open { "Its screen is open on this PC" } else { "Sharing its screen" });
        if plays {
            parts.push("playing this PC's sound");
        }
        return parts.join(" · ");
    }
    if !row.saved && row.pair_address.is_some() {
        return "Ready to link".into();
    }
    let linking = settings.link && settings.phones.get(&row.id).is_some_and(|saved| saved.link);
    match link.map(|link| &link.state).filter(|_| linking) {
        Some(LinkState::Refused) => return "The phone forgot this PC. Open its screen here and enter the PIN again.".into(),
        Some(LinkState::Failed(_)) => return "Could not link; trying again".into(),
        Some(LinkState::Connecting) => return "Linking…".into(),
        Some(LinkState::Linked) => parts.push("Linked"),
        Some(LinkState::Waiting) | None if linking => parts.push("Not on this network"),
        _ => parts.push("Saved, not linked"),
    }
    if plays {
        parts.push("playing this PC's sound");
    } else if link.is_some_and(|link| link.state == LinkState::Linked && link.status.is_some_and(|status| status.dnd)) {
        parts.push("Do Not Disturb");
    }
    if settings.open_saved && !plays {
        parts.push("opens by itself when it shares");
    }
    parts.join(" · ")
}

/// How tall the empty page's drawing and words are.
const EMPTY: f32 = 330.0;

/// Shown while no phone is listed: rings pulse out of a phone, like it calling out on the network.
fn empty_state(ui: &mut Ui, page: &Page, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let middle = page.left + page.width / 2.0;
    let center = pos2(middle, rect.center().y - EMPTY / 2.0 + 116.0);
    let painter = ui.painter_at(rect);
    if theme::motion(1.0) > 0.0 {
        let time = ui.input(|input| input.time);
        for offset in [0.0, 1.2, 2.4] {
            let phase = (((time + offset) % 3.6) / 3.6) as f32;
            let eased = theme::ease_out(phase);
            painter.circle_stroke(center, 60.0 + 70.0 * eased, Stroke::new(1.0, AMBER.gamma_multiply(0.42 * (1.0 - eased))));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    } else {
        for (radius, strength) in [(84.0, 0.25), (112.0, 0.12)] {
            painter.circle_stroke(center, radius, Stroke::new(1.0, AMBER.gamma_multiply(strength)));
        }
    }
    let slot = Rect::from_center_size(center, vec2(80.0, 132.0));
    let device = looks(None, "");
    device.shine(&painter, slot, 0.62);
    device.draw(&painter, slot, 1.0);
    let mut y = center.y + 116.0 + 22.0;
    painter.text(pos2(middle, y), Align2::CENTER_TOP, "No phone found yet", theme::semibold(18.0), TEXT);
    y += 32.0;
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = page.width.min(330.0);
    job.halign = egui::Align::Center;
    let regular = egui::TextFormat { font_id: theme::regular(13.5), color: MUTED, line_height: Some(20.0), ..Default::default() };
    let strong = egui::TextFormat { font_id: theme::semibold(13.5), color: TEXT, line_height: Some(20.0), ..Default::default() };
    job.append("Open ", 0.0, regular.clone());
    job.append("Lumen", 0.0, strong);
    job.append(" on your phone on the same Wi-Fi. It shows up here by itself.", 0.0, regular);
    let galley = painter.layout_job(job);
    painter.galley(pos2(middle, y), galley, MUTED);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::Status;

    fn row(live: bool) -> Row {
        let phone = Phone { id: "a".into(), name: "A phone".into(), address: "192.168.1.20:8080".into(), via: Via::Nearby, live, link: true, pair: true };
        let address = Some((phone.address.clone(), phone.via));
        Row { id: "a".into(), name: "A phone".into(), live: live.then_some(phone), address, pair_address: None, saved: true }
    }

    fn settings() -> Settings {
        let mut settings = Settings::default();
        settings.phones.insert("a".into(), SavedPhone::default());
        settings
    }

    fn link(state: LinkState) -> PhoneLink {
        PhoneLink { state, hello: None, status: None, speaker: false }
    }

    #[test]
    fn a_live_phone_says_it_shares() {
        assert_eq!(status(&row(true), None, &settings(), false), "Sharing its screen");
        assert_eq!(status(&row(true), None, &settings(), true), "Its screen is open on this PC");
        let playing = PhoneLink { speaker: true, ..link(LinkState::Linked) };
        assert_eq!(status(&row(true), Some(&playing), &settings(), false), "Sharing its screen · playing this PC's sound");
    }

    #[test]
    fn a_quiet_phone_says_what_happens_next() {
        let mut settings = settings();
        let mut linked = link(LinkState::Linked);
        assert_eq!(status(&row(false), Some(&linked), &settings, false), "Linked · opens by itself when it shares");
        linked.status = Some(Status { battery: Some(81), charging: true, dnd: true });
        assert_eq!(status(&row(false), Some(&linked), &settings, false), "Linked · Do Not Disturb · opens by itself when it shares");
        settings.open_saved = false;
        assert_eq!(status(&row(false), Some(&link(LinkState::Waiting)), &settings, false), "Not on this network");
        assert_eq!(status(&row(false), None, &settings, false), "Not on this network");
        assert!(status(&row(false), Some(&link(LinkState::Refused)), &settings, false).contains("PIN"));
    }

    #[test]
    fn a_phone_left_out_of_link_says_so() {
        let mut settings = settings();
        settings.open_saved = false;
        settings.phones.get_mut("a").unwrap().link = false;
        assert_eq!(status(&row(false), Some(&link(LinkState::Waiting)), &settings, false), "Saved, not linked");
    }

    #[test]
    fn an_unsaved_pairable_phone_is_ready_to_link() {
        let row = Row {
            id: "b".into(),
            name: "New phone".into(),
            live: None,
            address: Some(("192.168.1.21:8080".into(), Via::Nearby)),
            pair_address: Some("192.168.1.21:8080".into()),
            saved: false,
        };
        assert_eq!(status(&row, None, &Settings::default(), false), "Ready to link");
    }
}
