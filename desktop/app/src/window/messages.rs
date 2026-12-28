//! The phone's text messages: the conversations on the left, the open one on the right. In a narrow window one at a
//! time. The phone sends and keeps every message; this PC forgets them when Lumen quits.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Id, Key, KeyboardShortcut, Modifiers, Rect, Role, Sense, Stroke, Ui, WidgetInfo};
use lumen_link::data::{Conversation, Person, Sending, Text};
use lumen_link::message::features;

use super::parts::{self, line, Clock, Who};
use super::Request;
use crate::shared::Shared;
use crate::ui::form::{Page, Sizes};
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, mix, IconLook};

const LIST: f32 = 264.0;
/// Below this there is only room for the list or a conversation.
const BOTH: f32 = 600.0;
const HEAD: f32 = 60.0;
/// Texts closer together than this share one time.
const TOGETHER: u64 = 5 * 60 * 1000;

/// What is on the right.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Open {
    Conversation(String),
    /// A text to someone else: they are looked for by name or number.
    New,
}

pub struct Messages {
    shared: Arc<Shared>,
    phone: String,
    open: Option<Open>,
    /// What is being written, by conversation; the empty name is for a new one.
    drafts: HashMap<String, String>,
    /// Who a new text goes to, as typed or picked.
    to: String,
    picked: Option<Person>,
    /// On its way to the phone: to which number, what, and where it was written.
    sending: Option<(String, String, String)>,
    /// Why the last one did not go.
    trouble: Option<String>,
    /// Conversations that were open here, up to when.
    seen: HashMap<String, u64>,
    focus: bool,
}

impl Messages {
    pub fn new(shared: Arc<Shared>) -> Messages {
        Messages {
            shared,
            phone: String::new(),
            open: None,
            drafts: HashMap::new(),
            to: String::new(),
            picked: None,
            sending: None,
            trouble: None,
            seen: HashMap::new(),
            focus: false,
        }
    }

    pub fn page(&mut self, ui: &mut Ui, area: Rect, who: Vec<Who>, chosen: &mut Option<String>, requests: &mut Vec<Request>) {
        let settings = self.shared.store.get();
        let whole = Page { left: area.min.x + 24.0, width: (area.width() - 48.0).max(200.0), sizes: Sizes::MOUSE };
        let ready = |phone: &Who| settings.texts && phone.can(features::TEXTS);
        // Without texts to show, the page says why.
        let current = who.iter().find(|phone| Some(&phone.id) == chosen.as_ref()).or(who.first());
        if !current.is_some_and(ready) {
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                ui.add_space(24.0);
                whole.heading(ui, "Messages", "Read and answer the text messages on your phone.");
                let Some(phone) = parts::choose(ui, &whole, who, chosen) else { return };
                if !settings.texts {
                    if parts::notice(ui, &whole, &icons::CHAT, "Text messages are turned off", "PhoneDeskSync on this PC does not ask your phone for them.", Some("Turn on")) {
                        self.shared.store.update(|settings| settings.texts = true);
                        requests.push(Request::Changed);
                    }
                } else if !ready(&phone) && !parts::far(ui, &whole, &icons::CHAT, &phone) {
                    let text = format!("On {}, open PhoneDeskSync's settings, then Texts and calls, and turn on Text messages.", phone.name);
                    parts::notice(ui, &whole, &icons::CHAT, "The phone does not show its text messages", &text, None);
                }
            });
            return;
        }

        let both = area.width() >= BOTH;
        let list = Rect::from_min_size(area.min, vec2(if both { LIST } else { area.width() }, area.height()));
        let thread = if both { Rect::from_min_max(pos2(list.max.x, area.min.y), area.max) } else { area };
        if both || self.open.is_none() {
            let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| self.list(ui, list, who, chosen)).inner;
            let Some(phone) = shown else { return };
            if both {
                ui.painter().vline(list.max.x, area.y_range(), Stroke::new(1.0, hairline()));
                ui.scope_builder(egui::UiBuilder::new().max_rect(thread), |ui| self.thread(ui, thread, &phone, false, requests));
            }
        } else if let Some(phone) = current.cloned() {
            ui.scope_builder(egui::UiBuilder::new().max_rect(thread), |ui| self.thread(ui, thread, &phone, true, requests));
        }
    }

    fn of(&mut self, phone: &Who) {
        if self.phone != phone.id {
            self.phone = phone.id.clone();
            (self.open, self.sending, self.trouble, self.picked) = (None, None, None, None);
            self.drafts.clear();
            self.to.clear();
        }
        while let Some((_, sent)) = self.shared.shelf.sent(&phone.id) {
            let Some((_, text, draft)) = self.sending.take() else { continue };
            match sent {
                Ok(()) => self.trouble = None,
                Err(trouble) => {
                    // It stays to be sent again, unless something else was written since.
                    let now = self.drafts.entry(draft).or_default();
                    if now.is_empty() {
                        *now = text;
                    }
                    self.trouble = Some(trouble);
                }
            }
        }
    }

    fn list(&mut self, ui: &mut Ui, area: Rect, who: Vec<Who>, chosen: &mut Option<String>) -> Option<Who> {
        ui.painter().text(pos2(area.min.x + 18.0, area.min.y + HEAD / 2.0), Align2::LEFT_CENTER, "Messages", theme::semibold(18.0), TEXT);
        let new = Rect::from_center_size(pos2(area.max.x - 30.0, area.min.y + HEAD / 2.0), vec2(36.0, 36.0));
        let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: self.open == Some(Open::New), dim: false };
        if widgets::icon_button(ui, Id::unique("new-text"), new, &icons::PLUS, look, "New message").clicked() {
            self.open(Open::New);
        }
        ui.add_space(HEAD);
        let page = Page { left: area.min.x + 12.0, width: area.width() - 24.0, sizes: Sizes::MOUSE };
        let phone = parts::choose(ui, &page, who, chosen)?;
        self.of(&phone);
        let list = self.shared.shelf.conversations(&phone.id);
        let clock = Clock::now();
        egui::ScrollArea::vertical().id_salt(("conversations", &phone.id)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            if let Some(trouble) = &list.trouble {
                if parts::notice(ui, &page, &icons::CHAT, "The messages did not come", trouble, Some("Try again")) {
                    self.shared.shelf.renew_texts(&phone.id);
                }
            } else if list.items.is_empty() {
                let (title, text) = if list.known { ("No messages", "Texts to and from your phone show up here.") } else { ("Looking…", "The phone tells who wrote.") };
                parts::notice(ui, &page, &icons::CHAT, title, text, None);
            }
            for conversation in list.items.iter() {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
                if ui.is_rect_visible(rect) && self.conversation(ui, rect.shrink2(vec2(8.0, 1.0)), conversation, &clock) {
                    self.open(Open::Conversation(conversation.id.clone()));
                }
            }
            ui.add_space(12.0);
        });
        Some(phone)
    }

    fn open(&mut self, open: Open) {
        self.trouble = None;
        if open == Open::New && self.open != Some(Open::New) {
            self.to.clear();
            self.picked = None;
        }
        self.open = Some(open);
        self.focus = true;
    }

    /// One conversation in the list. Returns true when it was picked.
    fn conversation(&self, ui: &mut Ui, rect: Rect, conversation: &Conversation, clock: &Clock) -> bool {
        let id = Id::unique(("conversation", &conversation.id));
        let open = matches!(&self.open, Some(Open::Conversation(id)) if *id == conversation.id);
        let unread = conversation.unread && self.seen.get(&conversation.id).is_none_or(|seen| *seen < conversation.time);
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let name = names(&conversation.people);
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, open, if unread { format!("{name}, unread") } else { name.clone() }));
        let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
        ui.painter().rect_filled(rect, CornerRadius::same(12), if open { raised() } else { mix(bg(), surface(), hover) });
        let center = pos2(rect.min.x + 28.0, rect.center().y);
        face(ui, center, 18.0, &conversation.people);
        let left = rect.min.x + 56.0;
        let time = ui.painter().layout_no_wrap(clock.short(conversation.time), theme::regular(11.5), if unread { AMBER } else { FAINT });
        let right = rect.max.x - 12.0;
        let title = line(ui, &name, theme::semibold(13.5), TEXT, right - time.size().x - 8.0 - left);
        let latest = if conversation.latest.is_empty() { "Picture" } else { &conversation.latest };
        let (font, color) = if unread { (theme::medium(12.5), TEXT) } else { (theme::regular(12.5), MUTED) };
        let latest = line(ui, latest, font, color, right - left - if unread { 16.0 } else { 0.0 });
        let y = rect.center().y;
        ui.painter().galley(pos2(right - time.size().x, y - 17.0), time, FAINT);
        ui.painter().galley(pos2(left, y - 19.0), title, TEXT);
        ui.painter().galley(pos2(left, y + 2.0), latest, MUTED);
        if unread {
            ui.painter().circle_filled(pos2(right - 4.0, y + 10.0), 4.0, AMBER);
        }
        widgets::focus_ring(ui, &response, rect, 12);
        response.clicked()
    }

    fn thread(&mut self, ui: &mut Ui, area: Rect, phone: &Who, back: bool, requests: &mut Vec<Request>) {
        self.of(phone);
        let Some(open) = self.open.clone() else {
            let page = Page { left: area.min.x + 20.0, width: area.width() - 40.0, sizes: Sizes::MOUSE };
            ui.add_space((area.height() / 2.0 - 150.0).max(0.0));
            parts::notice(ui, &page, &icons::CHAT, "Pick a conversation", "Your phone sends what you write, with its own number.", None);
            return;
        };
        let conversations = self.shared.shelf.conversations(&phone.id);
        let mut conversation = match &open {
            Open::Conversation(id) => conversations.items.iter().find(|conversation| conversation.id == *id),
            Open::New => None,
        };
        // Whoever is written to anew may have a conversation already.
        if let (Open::New, Some(person)) = (&open, &self.picked) {
            conversation = conversations.items.iter().find(|conversation| matches!(conversation.people.as_slice(), [other] if same_number(&other.number, &person.number)));
        }

        let mut left = area.min.x + 20.0;
        let middle = area.min.y + HEAD / 2.0;
        if back {
            let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: false, danger: false, on: false, dim: false };
            let rect = Rect::from_center_size(pos2(area.min.x + 28.0, middle), vec2(36.0, 36.0));
            if widgets::icon_button(ui, Id::unique("texts-back"), rect, &icons::ARROW_BACK, look, "All conversations").clicked() {
                self.open = None;
                return;
            }
            left = rect.max.x + 8.0;
        }
        ui.painter().hline(area.x_range(), area.min.y + HEAD, Stroke::new(1.0, hairline()));

        let mut people: Vec<Person> = conversation.map(|conversation| conversation.people.clone()).unwrap_or_default();
        if open == Open::New {
            if people.is_empty() {
                people.extend(self.picked.clone());
            }
            self.to_field(ui, Rect::from_min_max(pos2(left, area.min.y + 10.0), pos2(area.max.x - 16.0, area.min.y + HEAD - 10.0)));
            if self.picked.is_none() {
                self.suggestions(ui, Rect::from_min_max(pos2(area.min.x, area.min.y + HEAD + 1.0), area.max), phone);
                return;
            }
        } else {
            let mut right = area.max.x - 16.0;
            if let ([person], true) = (people.as_slice(), phone.can(features::DIAL)) {
                let rect = Rect::from_min_size(pos2(right - 36.0, middle - 18.0), vec2(36.0, 36.0));
                let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: true, danger: false, on: false, dim: false };
                if widgets::icon_button(ui, Id::unique("dial"), rect, &icons::CALL, look, "Call. You talk on the phone").clicked() {
                    requests.push(Request::Dial(phone.id.clone(), person.number.clone()));
                }
                right = rect.min.x - 10.0;
            }
            face(ui, pos2(left + 16.0, middle), 16.0, &people);
            left += 42.0;
            let name = line(ui, &names(&people), theme::semibold(15.0), TEXT, right - left);
            let below = match people.as_slice() {
                [person] if !person.name.is_empty() => person.number.clone(),
                [_] => String::new(),
                people => format!("{} people", people.len()),
            };
            if below.is_empty() {
                ui.painter().galley(pos2(left, middle - name.size().y / 2.0), name, TEXT);
            } else {
                ui.painter().galley(pos2(left, middle - 18.0), name, TEXT);
                ui.painter().text(pos2(left, middle + 3.0), Align2::LEFT_TOP, below, theme::regular(12.0), FAINT);
            }
        }

        let draft = match conversation {
            Some(conversation) => conversation.id.clone(),
            None => String::new(),
        };
        let bottom = match people.as_slice() {
            [person] => self.composer(ui, area, phone, person, &draft),
            _ => {
                let note = "Groups are answered on the phone.";
                ui.painter().text(pos2(area.center().x, area.max.y - 26.0), Align2::CENTER_CENTER, note, theme::regular(12.5), FAINT);
                area.max.y - 52.0
            }
        };
        let room = Rect::from_min_max(pos2(area.min.x, area.min.y + HEAD + 1.0), pos2(area.max.x, bottom));
        if let Some(conversation) = conversation {
            self.seen.insert(conversation.id.clone(), conversation.time);
            let conversation = conversation.clone();
            ui.scope_builder(egui::UiBuilder::new().max_rect(room), |ui| self.texts(ui, room, phone, &conversation));
        }
    }

    fn to_field(&mut self, ui: &mut Ui, rect: Rect) {
        let id = Id::unique("text-to");
        let response = parts::field(ui, rect, id, &mut self.to, "Name or number");
        if response.changed() {
            self.picked = None;
        }
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            if let Some(number) = number_typed(&self.to) {
                self.pick(Person { name: String::new(), number });
            }
        }
    }

    fn pick(&mut self, person: Person) {
        self.to = if person.name.is_empty() { person.number.clone() } else { person.name.clone() };
        self.picked = Some(person);
        self.focus = true;
    }

    /// Who a new text can go to: the number as typed, and people from the phone's contacts.
    fn suggestions(&mut self, ui: &mut Ui, area: Rect, phone: &Who) {
        let search = self.to.trim().to_string();
        let page = Page { left: area.min.x + 20.0, width: area.width() - 40.0, sizes: Sizes::MOUSE };
        let mut people: Vec<Person> = number_typed(&search).map(|number| Person { name: String::new(), number }).into_iter().collect();
        let found = if search.is_empty() { None } else { Some(self.shared.shelf.people(&phone.id, &search)) };
        if let Some(found) = &found {
            people.extend(found.items.iter().cloned());
        }
        let mut picked = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::ScrollArea::vertical().id_salt("people").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.add_space(8.0);
                if people.is_empty() {
                    let (title, text) = match &found {
                        None => ("Who is it for?", "Type a number, or a name from the phone's contacts."),
                        Some(found) if found.loading => ("Looking…", "In the phone's contacts."),
                        Some(_) => ("No one found", "Type the whole number to text someone who is not in the phone's contacts."),
                    };
                    parts::notice(ui, &page, &icons::CHAT, title, text, None);
                }
                for (index, person) in people.iter().enumerate() {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::hover());
                    let rect = rect.shrink2(vec2(10.0, 1.0));
                    let id = Id::unique(("person", index));
                    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    let name = if person.name.is_empty() { format!("Text {}", person.number) } else { person.name.clone() };
                    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}, {}", person.number)));
                    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
                    ui.painter().rect_filled(rect, CornerRadius::same(12), mix(bg(), surface(), hover));
                    face(ui, pos2(rect.min.x + 28.0, rect.center().y), 16.0, std::slice::from_ref(person));
                    let left = rect.min.x + 56.0;
                    let title = line(ui, &name, theme::semibold(13.5), TEXT, rect.max.x - left - 12.0);
                    if person.name.is_empty() {
                        ui.painter().galley(pos2(left, rect.center().y - title.size().y / 2.0), title, TEXT);
                    } else {
                        ui.painter().galley(pos2(left, rect.center().y - 17.0), title, TEXT);
                        ui.painter().text(pos2(left, rect.center().y + 2.0), Align2::LEFT_TOP, &person.number, theme::regular(12.0), MUTED);
                    }
                    widgets::focus_ring(ui, &response, rect, 12);
                    if response.clicked() {
                        picked = Some(person.clone());
                    }
                }
            });
        });
        if let Some(person) = picked {
            self.pick(person);
        }
    }

    /// Where a text is written, along the bottom. Returns where it starts.
    fn composer(&mut self, ui: &mut Ui, area: Rect, phone: &Who, person: &Person, draft: &str) -> f32 {
        let id = Id::unique(("composer", &phone.id, draft));
        let width = area.width() - 20.0 - 16.0 - 44.0;
        let sending = self.sending.is_some();
        let text = self.drafts.entry(draft.to_string()).or_default();
        let shown = ui.painter().layout(if text.is_empty() { "A".into() } else { format!("{text}\u{200b}") }, theme::regular(14.0), TEXT, width - 24.0).size().y;
        let height = shown.min(6.0 * 18.0) + 20.0;
        let mut top = area.max.y - 14.0 - height;
        let field = Rect::from_min_size(pos2(area.min.x + 16.0, top), vec2(width, height));
        // Enter sends; Shift with it starts a new line.
        let enter = ui.memory(|memory| memory.has_focus(id)) && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        let edit = egui::TextEdit::multiline(text)
            .id(id)
            .hint_text("Write a text message")
            .font(theme::regular(14.0))
            .char_limit(1600)
            .desired_rows(1)
            .desired_width(field.width() - 24.0)
            .return_key(Some(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)))
            .frame(egui::Frame::NONE);
        ui.painter().rect(field, CornerRadius::same(12), well(), Stroke::new(1.0, hairline()), egui::StrokeKind::Inside);
        let inside = field.shrink2(vec2(12.0, 9.0));
        let response = ui
            .new_child(egui::UiBuilder::new().max_rect(inside))
            .push_id(id, |ui| egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(inside.height()).show(ui, |ui| ui.add(edit)).inner)
            .inner;
        widgets::focus_ring(ui, &response, field, 12);
        if std::mem::take(&mut self.focus) {
            response.request_focus();
        }
        let ready = !text.trim().is_empty() && !sending;
        let button = Rect::from_min_size(pos2(field.max.x + 8.0, field.max.y - 40.0), vec2(40.0, 40.0));
        let look = IconLook { size: 40.0, icon: 20.0, radius: 12, stroke: 1.8, border: !ready, danger: false, on: ready, dim: !ready };
        let pressed = widgets::icon_button(ui, Id::unique("send-text"), button, &icons::SEND, look, "Send").clicked();
        if (pressed || enter) && ready {
            let text = std::mem::take(text).trim().to_string();
            self.shared.shelf.send_text(&phone.id, &person.number, &text);
            self.sending = Some((person.number.clone(), text, draft.to_string()));
            self.trouble = None;
            response.request_focus();
        }
        if let Some(trouble) = &self.trouble {
            let words = format!("It was not sent. {trouble}");
            let height = widgets::text_height(ui, &words, theme::regular(12.5), width);
            top -= height + 10.0;
            widgets::paragraph(ui, pos2(area.min.x + 20.0, top), &words, theme::regular(12.5), DANGER, width);
        }
        top - 12.0
    }

    fn texts(&mut self, ui: &mut Ui, area: Rect, phone: &Who, conversation: &Conversation) {
        let list = self.shared.shelf.texts(&phone.id, &conversation.id);
        let group = conversation.people.len() > 1;
        let clock = Clock::now();
        let salt = Id::unique(("texts", &phone.id, &conversation.id));
        let mut scroll = egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).stick_to_bottom(true);
        if let Some(at) = ui.data_mut(|data| data.remove_temp::<f32>(salt.with("jump"))) {
            scroll = scroll.vertical_scroll_offset(at);
        }
        let out = scroll.show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let page = Page { left: area.min.x + 20.0, width: area.width() - 40.0, sizes: Sizes::MOUSE };
            if let Some(trouble) = &list.trouble {
                if parts::notice(ui, &page, &icons::CHAT, "The messages did not come", trouble, Some("Try again")) {
                    self.shared.shelf.renew_texts(&phone.id);
                }
            }
            // Few texts stand at the bottom, by where one writes.
            let known: Option<f32> = ui.data(|data| data.get_temp(salt.with("height")));
            ui.add_space((area.height() - known.unwrap_or(0.0) - 16.0).max(8.0));
            let top = ui.cursor().min.y;
            let mut before: Option<&Text> = None;
            for (index, text) in list.items.iter().enumerate() {
                let next = list.items.get(index + 1);
                if before.is_none_or(|before| !clock.same_day(before.time, text.time)) {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, clock.day(text.time), theme::medium(11.5), FAINT);
                }
                let last = next.is_none_or(|next| next.mine != text.mine || next.from != text.from || next.time > text.time + TOGETHER);
                let first = before.is_none_or(|before| before.mine != text.mine || before.from != text.from || text.time > before.time + TOGETHER);
                bubble(ui, area, text, group && first, last, &clock);
                before = Some(text);
            }
            if let Some((_, text, _)) = self.sending.as_ref().filter(|(_, _, draft)| *draft == conversation.id) {
                let text = Text { mine: true, text: text.clone(), state: Sending::OnItsWay, ..Text::default() };
                bubble(ui, area, &text, false, true, &clock);
            }
            let height = ui.cursor().min.y - top;
            if known != Some(height) {
                ui.data_mut(|data| data.insert_temp(salt.with("height"), height));
                ui.ctx().request_repaint();
            }
        });

        // Older ones come as one scrolls up. What was in view stays there when they arrive.
        let first = list.items.first().map(|text| text.id.clone());
        let mark: Option<(Option<String>, f32)> = ui.data(|data| data.get_temp(salt.with("first")));
        if let Some((known, height)) = &mark {
            if known.is_some() && *known != first && out.content_size.y > *height {
                ui.data_mut(|data| data.insert_temp(salt.with("jump"), out.state.clamped_offset().y + out.content_size.y - height));
                ui.ctx().request_discard("older texts came");
            }
        }
        ui.data_mut(|data| data.insert_temp(salt.with("first"), (first, out.content_size.y)));
        if list.more && !list.loading && list.trouble.is_none() && out.state.clamped_offset().y < 400.0 {
            self.shared.shelf.older_texts(&phone.id, &conversation.id);
        }
    }
}

/// One text, on the right when it is the person's own.
fn bubble(ui: &mut Ui, area: Rect, text: &Text, named: bool, last: bool, clock: &Clock) {
    let most = (area.width() * 0.74).min(460.0);
    if named && !text.mine && !text.from.is_empty() {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        ui.painter().text(pos2(area.min.x + 22.0, rect.max.y - 3.0), Align2::LEFT_BOTTOM, &text.from, theme::medium(11.5), MUTED);
    }
    let words = match (text.text.is_empty(), text.attached) {
        (false, 0) => text.text.clone(),
        (true, 0) => " ".into(),
        (empty, count) => {
            let note = if count == 1 { "1 attachment, on the phone".to_string() } else { format!("{count} attachments, on the phone") };
            if empty { note } else { format!("{}\n{note}", text.text) }
        }
    };
    let (fill, color) = if text.mine { (AMBER, ON_AMBER) } else { (raised(), TEXT) };
    let size = ui.painter().layout(words.clone(), theme::regular(14.0), color, most - 24.0).size();
    let full = size + vec2(24.0, 16.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), full.y + 3.0), Sense::hover());
    let left = if text.mine { area.max.x - 16.0 - full.x } else { area.min.x + 16.0 };
    let rect = Rect::from_min_size(pos2(left, row.min.y), full);
    let tail = if last { 4 } else { 14 };
    let round = if text.mine { CornerRadius { se: tail, ..CornerRadius::same(14) } } else { CornerRadius { sw: tail, ..CornerRadius::same(14) } };
    let faded = if text.state == Sending::OnItsWay { 0.6 } else { 1.0 };
    ui.painter().rect_filled(rect, round, fill.gamma_multiply(faded));
    let label = egui::Label::new(egui::RichText::new(words).font(theme::regular(14.0)).color(color)).wrap().selectable(true);
    ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(rect.min + vec2(12.0, 8.0), size + vec2(1.0, 0.0)))).add(label);
    let (below, color) = match text.state {
        Sending::OnItsWay => ("Sending…".to_string(), FAINT),
        Sending::Failed => ("Not sent. Try again on the phone.".to_string(), DANGER),
        Sending::Done if last => (clock.time(text.time), FAINT),
        Sending::Done => return,
    };
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let (x, align) = if text.mine { (area.max.x - 20.0, Align2::RIGHT_TOP) } else { (area.min.x + 20.0, Align2::LEFT_TOP) };
    ui.painter().text(pos2(x, row.min.y + 2.0), align, below, theme::regular(11.5), color);
}

/// A circle with the first letter of whoever it is.
fn face(ui: &Ui, center: egui::Pos2, radius: f32, people: &[Person]) {
    ui.painter().circle_filled(center, radius, high());
    let letter = match people {
        [person] => person.name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect::<String>()),
        people => Some(people.len().to_string()),
    };
    match letter {
        Some(letter) => {
            ui.painter().text(center, Align2::CENTER_CENTER, letter, theme::semibold(radius * 0.85), AMBER);
        }
        None => icons::paint(ui.painter(), Rect::from_center_size(center, vec2(radius, radius)), &icons::CHAT, AMBER, 1.6),
    }
}

fn names(people: &[Person]) -> String {
    let of = |person: &Person| if person.name.is_empty() { person.number.clone() } else { person.name.clone() };
    match people {
        [] => "Unknown".into(),
        [person] => of(person),
        // In a group first names do.
        people => people.iter().map(|person| of(person).split_whitespace().next().unwrap_or_default().to_string()).collect::<Vec<_>>().join(", "),
    }
}

/// What was typed, when it is a number one can text.
fn number_typed(text: &str) -> Option<String> {
    let text = text.trim();
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let number = text.chars().enumerate().all(|(at, c)| c.is_ascii_digit() || " -().".contains(c) || (at == 0 && c == '+'));
    (number && (3..=15).contains(&digits)).then(|| text.chars().filter(|c| c.is_ascii_digit() || *c == '+').collect())
}

/// The same number, however it is written: with the country in front or without.
fn same_number(one: &str, other: &str) -> bool {
    let digits = |number: &str| number.chars().filter(char::is_ascii_digit).collect::<String>();
    let (one, other) = (digits(one), digits(other));
    if one.len() < 7 || other.len() < 7 {
        return !one.is_empty() && one == other;
    }
    let tail = |number: &str| number[number.len() - number.len().min(9)..].to_string();
    let (one, other) = (tail(&one), tail(&other));
    one.ends_with(&other) || other.ends_with(&one)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_told_from_names() {
        assert_eq!(number_typed(" +351 912 345-678 ").as_deref(), Some("+351912345678"));
        assert_eq!(number_typed("(555) 123.4").as_deref(), Some("5551234"));
        assert_eq!((number_typed("Ana"), number_typed("12"), number_typed("555a"), number_typed("5+55")), (None, None, None, None));
    }

    #[test]
    fn one_number_is_written_in_several_ways() {
        assert!(same_number("+351 912 345 678", "912345678"));
        assert!(same_number("00351912345678", "+351912345678"));
        assert!(!same_number("912345678", "912345679"));
        assert!(same_number("12345", "12345") && !same_number("12345", "0912345") && !same_number("", ""));
    }

    #[test]
    fn a_group_goes_by_first_names() {
        let person = |name: &str, number: &str| Person { name: name.into(), number: number.into() };
        assert_eq!(names(&[person("Ana Pereira", "1")]), "Ana Pereira");
        assert_eq!(names(&[person("Ana Pereira", "1"), person("", "5551234")]), "Ana, 5551234");
    }
}
