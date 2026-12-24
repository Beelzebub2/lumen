//! Adding a phone: the ones Lumen finds on this network, the PIN that links one, and a way to add one by its address.
//! A phone that forgot this PC asks for its PIN again on its own page, with the same digits.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Id, Margin, Rect, Sense, Stroke, Ui, UiBuilder};

use super::phones::{looks, standing, List, HERO};
use super::{Request, View, APART};
use crate::discovery::Phone;
use crate::shared::Shared;
use crate::sync::link::PairError;
use crate::ui::form::{self, Card, Page};
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look, QUIET};
use crate::UserEvent;

/// How many digits a PIN has.
const DIGITS: usize = 6;

/// How linking a phone went: its ID, name and address, and the key it gave.
struct Paired {
    id: String,
    name: String,
    address: String,
    result: Result<String, PairError>,
}

pub struct Add {
    window_id: winit::window::WindowId,
    shared: Arc<Shared>,
    address: String,
    /// What came of the address: a sentence, whether it is a problem, and when it goes away.
    message: Option<(String, bool, Option<Instant>)>,
    checking: bool,
    found: (Sender<Result<Phone, String>>, Receiver<Result<Phone, String>>),
    focus_address: bool,
    /// The phone whose PIN is asked for.
    pairing: Option<String>,
    pin: String,
    linking: bool,
    problem: Option<String>,
    focus_pin: bool,
    paired: (Sender<Paired>, Receiver<Paired>),
}

impl Add {
    pub fn new(shared: Arc<Shared>, window_id: winit::window::WindowId) -> Add {
        Add {
            window_id,
            shared,
            address: String::new(),
            message: None,
            checking: false,
            found: channel(),
            focus_address: false,
            pairing: None,
            pin: String::new(),
            linking: false,
            problem: None,
            focus_pin: false,
            paired: channel(),
        }
    }

    /// Lumen's window was opened again, under this id.
    #[cfg(target_os = "linux")]
    pub fn moved(&mut self, window_id: winit::window::WindowId) {
        self.window_id = window_id;
    }

    /// Another page opens: a PIN half typed is gone.
    pub fn leave(&mut self) {
        self.ask(None);
        self.message = None;
    }

    /// Asks for this phone's PIN, or stops asking.
    fn ask(&mut self, phone: Option<&str>) {
        self.pairing = phone.map(str::to_string);
        self.pin.clear();
        self.problem = None;
        self.focus_pin = phone.is_some();
    }

    /// Takes in what was found and linked since the last frame. Returns the phone that is saved now.
    pub fn prepare(&mut self) -> Option<String> {
        let mut saved = None;
        while let Ok(result) = self.found.1.try_recv() {
            self.checking = false;
            match result {
                Ok(phone) => {
                    self.shared.store.add_address(&phone.address);
                    self.address.clear();
                    self.message = None;
                    if self.shared.store.get().phones.contains_key(&phone.id) {
                        self.shared.store.remember_address(&phone.id, &phone.address);
                        self.shared.links.wake();
                        saved = Some(phone.id);
                    } else {
                        self.message = Some((format!("Found {}.", phone.name), false, Some(Instant::now() + Duration::from_secs(3))));
                        if phone.link && phone.pair {
                            self.ask(Some(&phone.id));
                        }
                    }
                }
                Err(error) => self.message = Some((error, true, None)),
            }
        }
        if self.message.as_ref().is_some_and(|(_, _, until)| until.is_some_and(|until| Instant::now() >= until)) {
            self.message = None;
        }
        while let Ok(Paired { id, name, address, result }) = self.paired.1.try_recv() {
            self.linking = false;
            let asked = self.pairing.as_deref() == Some(id.as_str());
            match result {
                Ok(key) => {
                    self.shared.store.save_phone(&id, Some(&key), &name);
                    self.shared.store.remember_address(&id, &address);
                    self.shared.links.wake();
                    if asked {
                        self.ask(None);
                    }
                    saved = Some(id);
                }
                Err(error) if asked => {
                    if matches!(error, PairError::BadPin) {
                        self.pin.clear();
                    }
                    self.problem = Some(error.to_string());
                    self.focus_pin = true;
                }
                Err(_) => {}
            }
        }
        saved
    }

    /// Draws the page. `within` is all its light may reach.
    pub fn page(&mut self, ui: &mut Ui, page: &Page, within: Rect, view: &View, list: &List, requests: &mut Vec<Request>) {
        let first = list.settings.phones.is_empty();
        hero(ui, page, within, if first { "Connect your phone" } else { "Add a phone" }, list.searching);

        let top = ui.cursor().min.y;
        page.subheading(ui, "On this Wi-Fi");
        let look = IconLook { size: 30.0, icon: 16.0, radius: 10, stroke: 1.8, border: true, danger: false, on: list.searching, dim: false };
        let search = Rect::from_min_size(pos2(page.left + page.width - 30.0, top - 9.0), vec2(30.0, 30.0));
        if widgets::icon_button(ui, Id::unique("search"), search, &icons::REFRESH, look, "Search the network again").clicked() && !list.searching {
            self.shared.discovery.nudge();
            self.shared.links.verify_and_wake();
            let discovery = Arc::clone(&self.shared.discovery);
            self.shared.runtime.spawn(async move {
                discovery.search().await;
            });
        }
        let mut card = Card::begin(ui, page);
        if list.nearby.is_empty() {
            let title = if list.searching { "Looking for phones…" } else { "No new phones yet" };
            card.icon(&icons::PHONE, false).text(ui, title, "One shows up here by itself once Lumen is open on it. Both need to be on the same Wi-Fi.");
        }
        for phone in &list.nearby {
            self.nearby(ui, &mut card, page, phone, view.open.contains(&phone.id), requests);
        }
        card.end(ui);

        page.space(ui, APART);
        page.subheading(ui, "By its address");
        self.by_address(ui, page);
    }

    /// A phone on this network that is not saved: its screen can be opened while it shares, and its PIN links it.
    fn nearby(&mut self, ui: &mut Ui, card: &mut Card, page: &Page, phone: &Phone, is_open: bool, requests: &mut Vec<Request>) {
        const TALL: f32 = 36.0;
        let can_pair = phone.link && phone.pair;
        let pairing = can_pair && self.pairing.as_deref() == Some(phone.id.as_str());
        // From the right: the button that matters most is last.
        let mut buttons = Vec::new();
        if can_pair {
            buttons.push((if pairing { "Cancel" } else { "Link" }, if pairing { Kind::Ghost } else { Kind::Primary }));
        }
        if phone.live {
            buttons.push((if is_open { "Show screen" } else { "Open screen" }, if can_pair || is_open { Kind::Ghost } else { Kind::Primary }));
        }
        let widths: Vec<f32> = buttons.iter().map(|(label, kind)| widgets::button_width(ui, label, &Look::small(*kind))).collect();
        let room = widths.iter().map(|width| width + 8.0).sum::<f32>() + 8.0;
        let state = if phone.live { "Sharing its screen" } else { "Ready to link" };
        card.icon(&icons::PHONE, true);
        let (title, detail, height) = card.texts(ui, &phone.name, &format!("{state} · {}", phone.address), room, true);
        let rect = card.row(ui, (height + page.sizes.above_below).max(64.0));
        card.paint_texts(ui, rect, title, detail, height);
        let mut right = rect.max.x - page.sizes.side + 2.0;
        for (index, ((label, kind), width)) in buttons.into_iter().zip(widths).enumerate() {
            let button = Rect::from_min_size(pos2(right - width, rect.center().y - TALL / 2.0), vec2(width, TALL));
            right -= width + 8.0;
            let links = can_pair && index == 0;
            if ui.push_id(("nearby", &phone.id, links), |ui| widgets::button_in(ui, button, label, &Look::small(kind), true)).inner.clicked() {
                if links {
                    self.ask((!pairing).then_some(phone.id.as_str()));
                } else {
                    requests.push(Request::Open(phone.clone()));
                }
            }
        }
        form::reveal(ui, Id::unique(("nearby-pair", &phone.id)), pairing, |ui| {
            self.pin(ui, card, page, &phone.id, &format!("Enter {}'s PIN", phone.name), &phone.name, &phone.address);
        });
    }

    /// A row that asks for a phone's PIN, digit by digit, and links the phone once it has all of them.
    #[allow(clippy::too_many_arguments)]
    pub fn pin(&mut self, ui: &mut Ui, card: &mut Card, page: &Page, phone: &str, title: &str, name: &str, address: &str) {
        const TALL: f32 = 54.0;
        const BETWEEN: f32 = 7.0;
        if self.pairing.as_deref() != Some(phone) {
            self.ask(Some(phone));
            self.focus_pin = false;
        }
        let (message, color) = if self.linking {
            ("Linking…", MUTED)
        } else if let Some(problem) = &self.problem {
            (problem.as_str(), DANGER)
        } else {
            ("The 6 digits Lumen shows on the phone.", MUTED)
        };
        let side = page.sizes.side;
        let width = page.width - 2.0 * side;
        let message = ui.painter().layout(message.to_string(), theme::regular(13.0), color, width);
        let rect = card.row(ui, 16.0 + 19.0 + 12.0 + TALL + 12.0 + message.size().y + 16.0);
        let left = rect.min.x + side;
        let mut job = egui::text::LayoutJob::simple_singleline(title.to_string(), theme::semibold(14.5), TEXT);
        job.wrap = egui::text::TextWrapping::truncate_at_width(width);
        ui.painter().galley(pos2(left, rect.min.y + 16.0), ui.painter().layout_job(job), TEXT);
        ui.painter().galley(pos2(left, rect.max.y - 16.0 - message.size().y), message, color);

        let look = Look { height: TALL, radius: 16, ..Look::small(Kind::Primary) };
        let button = widgets::button_width(ui, "Link", &look);
        // Six boxes with a gap in the middle, as on the phone.
        let middle = 12.0;
        let each = ((width - button - 16.0 - middle - 5.0 * BETWEEN) / DIGITS as f32).min(46.0);
        let top = rect.min.y + 16.0 + 19.0 + 12.0;
        let digit = |index: usize| {
            let x = left + (each + BETWEEN) * index as f32 + if index >= DIGITS / 2 { middle } else { 0.0 };
            Rect::from_min_size(pos2(x, top), vec2(each, TALL))
        };
        let field = digit(0).union(digit(DIGITS - 1));

        // One text box takes the typing for all of them; its own letters stay out of sight.
        let mut inside = ui.new_child(UiBuilder::new().id_salt(("pin", phone)).max_rect(field));
        inside.visuals_mut().text_cursor.stroke = Stroke::NONE;
        inside.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
        inside.visuals_mut().selection.stroke = Stroke::NONE;
        let edit = egui::TextEdit::singleline(&mut self.pin)
            .font(theme::semibold(24.0))
            .text_color(Color32::TRANSPARENT)
            .char_limit(12)
            .desired_width(field.width())
            .frame(egui::Frame::new().inner_margin(Margin::symmetric(4, 12)));
        let response = inside.put(field, edit);
        if std::mem::take(&mut self.focus_pin) {
            response.request_focus();
        }
        if response.changed() {
            self.pin = digits(&self.pin);
            self.problem = None;
        }
        let focused = response.has_focus();
        let typed: Vec<char> = self.pin.chars().collect();
        for index in 0..DIGITS {
            let place = digit(index);
            let next = focused && index == typed.len().min(DIGITS - 1);
            ui.painter().rect_filled(place, CornerRadius::same(14), if index < typed.len() { WARM } else { RAISED });
            if next {
                ui.painter().rect_stroke(place, CornerRadius::same(14), Stroke::new(2.0, AMBER), egui::StrokeKind::Inside);
            }
            if let Some(digit) = typed.get(index) {
                ui.painter().text(place.center(), Align2::CENTER_CENTER, digit, theme::semibold(24.0), AMBER);
            }
        }

        let link = Rect::from_min_size(pos2(field.max.x + 12.0, top), vec2(button, TALL));
        let enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let whole = response.changed() && self.pin.len() == DIGITS;
        let clicked = ui.push_id(("link", phone), |ui| widgets::button_in(ui, link, "Link", &look, !self.linking)).inner.clicked();
        if (clicked || enter || whole) && !self.linking {
            self.link(ui, phone, name, address);
        }
    }

    fn link(&mut self, ui: &Ui, phone: &str, name: &str, address: &str) {
        if self.pin.len() != DIGITS {
            self.problem = Some("Enter all 6 digits.".into());
            self.focus_pin = true;
            return;
        }
        self.linking = true;
        self.problem = None;
        let links = Arc::clone(&self.shared.links);
        let sender = self.paired.0.clone();
        let proxy = self.shared.proxy.clone();
        let window_id = self.window_id;
        let (id, name, address, pin) = (phone.to_string(), name.to_string(), address.to_string(), self.pin.clone());
        self.shared.runtime.spawn(async move {
            let result = links.pair(&id, &address, &pin).await;
            let _ = sender.send(Paired { id, name, address, result });
            let _ = proxy.send_event(UserEvent::Wake(window_id));
        });
        ui.ctx().request_repaint();
    }

    fn by_address(&mut self, ui: &mut Ui, page: &Page) {
        const TALL: f32 = 44.0;
        let mut card = Card::begin(ui, page);
        let (message, color) = match &self.message {
            Some((message, true, _)) => (message.as_str(), DANGER),
            Some((message, false, _)) => (message.as_str(), MUTED),
            None => ("Lumen on the phone shows its address under the PIN.", MUTED),
        };
        let side = page.sizes.side;
        let message = ui.painter().layout(message.to_string(), theme::regular(13.0), color, page.width - 2.0 * side);
        let rect = card.row(ui, 16.0 + TALL + 12.0 + message.size().y + 16.0);
        ui.painter().galley(pos2(rect.min.x + side, rect.max.y - 16.0 - message.size().y), message, color);

        let look = Look { height: TALL, radius: 14, ..Look::small(Kind::Ghost) };
        let width = widgets::button_width(ui, "Add", &look);
        let button = Rect::from_min_size(pos2(rect.max.x - side - width, rect.min.y + 16.0), vec2(width, TALL));
        let field = Rect::from_min_max(rect.min + vec2(side, 16.0), pos2(button.min.x - 8.0, button.max.y));
        let edit = egui::TextEdit::singleline(&mut self.address)
            .hint_text("192.168.1.20:8080")
            .font(theme::regular(15.0))
            .char_limit(80)
            .desired_width(field.width())
            .frame(egui::Frame::new().fill(WELL).corner_radius(CornerRadius::same(14)).inner_margin(Margin::symmetric(14, 12)));
        // In a Ui of its own, so the card's rows stay where they are.
        let response = ui.new_child(UiBuilder::new().max_rect(field)).put(field, edit);
        if std::mem::take(&mut self.focus_address) {
            response.request_focus();
        }
        widgets::focus_ring(ui, &response, field.shrink(2.0), 12);
        let enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let clicked = widgets::button_in(ui, button, "Add", &look, !self.checking).clicked();
        if (clicked || enter) && !self.checking {
            self.look_at_address(ui);
        }
        card.end(ui);
    }

    fn look_at_address(&mut self, ui: &Ui) {
        let address = self.address.trim().to_string();
        if address.is_empty() {
            self.focus_address = true;
            return;
        }
        self.checking = true;
        self.message = Some(("Checking…".into(), false, None));
        let discovery = Arc::clone(&self.shared.discovery);
        let sender = self.found.0.clone();
        let proxy = self.shared.proxy.clone();
        let id = self.window_id;
        self.shared.runtime.spawn(async move {
            let result = discovery.add(&address).await;
            let _ = sender.send(result);
            let _ = proxy.send_event(UserEvent::Wake(id));
        });
        ui.ctx().request_repaint();
    }
}

/// The digits of a PIN in what was typed or pasted, such as "123 456".
fn digits(typed: &str) -> String {
    typed.chars().filter(char::is_ascii_digit).take(DIGITS).collect()
}

/// The top of the page: what to do, and a phone calling out on the network.
fn hero(ui: &mut Ui, page: &Page, within: Rect, title: &str, searching: bool) {
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), HERO), Sense::hover());
    let hero = Rect::from_min_size(pos2(page.left, space.min.y), vec2(page.width, HERO - 24.0));
    let slot = Rect::from_min_max(pos2(hero.max.x - if page.width < 420.0 { 104.0 } else { 150.0 }, hero.min.y + 2.0), hero.max - vec2(6.0, 0.0));
    calls(ui, within, slot, searching);
    standing(ui, within, slot, &looks(None, ""), 1.0, 0.0);

    let width = slot.min.x - 24.0 - hero.min.x;
    let title = theme::headlines(ui.painter(), title, if width < 320.0 { 30.0 } else { 42.0 }, TEXT, width);
    let detail = "Open Lumen on it, on the same Wi-Fi as this PC.";
    let detail = ui.painter().layout(detail.to_string(), theme::regular(14.5), TEXT.gamma_multiply(QUIET), width);
    let top = hero.max.y - detail.size().y - 6.0 - title.size().y;
    let under = top + title.size().y + 6.0;
    ui.painter().galley(pos2(hero.min.x, top), title, TEXT);
    ui.painter().galley(pos2(hero.min.x, under), detail, TEXT);
}

/// Rings that go out from the phone in `slot`, brighter while Lumen searches. They rest without animations.
fn calls(ui: &Ui, within: Rect, slot: Rect, searching: bool) {
    let light = widgets::light(ui, slot.min.y, within);
    let ring = |out: f32, strength: f32| {
        let color = AMBER.gamma_multiply(strength);
        let (center, tall) = (slot.center(), slot.height());
        widgets::ring(&light, center, tall * (0.42 + 0.62 * out), |at| color.gamma_multiply((1.0 - ((at.y - center.y) / (tall * 0.7)).powi(2)).clamp(0.0, 1.0)));
    };
    if theme::motion(1.0) == 0.0 {
        ring(0.2, 0.3);
        ring(0.55, 0.15);
        return;
    }
    let strength = if searching { 0.6 } else { 0.4 };
    let time = ui.input(|input| input.time);
    for index in 0..3 {
        let out = ((time / 4.2 + index as f64 / 3.0) % 1.0) as f32;
        ring(theme::ease_out(out), strength * (1.0 - out) * (out * 8.0).min(1.0));
    }
    ui.ctx().request_repaint_after(Duration::from_millis(33));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_can_be_pasted_as_the_phone_shows_it() {
        assert_eq!(digits("482 913"), "482913");
        assert_eq!(digits("48-29-13-77"), "482913");
        assert_eq!(digits("4a8"), "48");
        assert_eq!(digits(""), "");
    }
}
