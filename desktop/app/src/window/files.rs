//! Files both ways: sending to the phone, what is on its way or came, and the folders of the phone.

use std::sync::Arc;

use egui::{pos2, vec2, Align2, CornerRadius, CursorIcon, Id, Rect, Role, Sense, Stroke, Ui, WidgetInfo};
use lumen_link::data::{Entry, What};
use lumen_link::message::{features, page as web_page};

use super::parts::{self, line, Clock, Who};
use super::{Request, APART};
use crate::shared::Shared;
use crate::sync::files::{bytes, State, Transfer};
use crate::system;
use crate::ui::form::{Card, Page};
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, mix, IconLook, Kind, Look};

/// How many transfers show before the rest is asked for.
const SHOWN: usize = 5;

pub struct Pages {
    shared: Arc<Shared>,
    phone: String,
    /// The way to the folder that is open: each one's name and path. Empty is where the phone's folders start.
    way: Vec<(String, String)>,
    /// All transfers show, not only the latest.
    all: bool,
    address: String,
    /// What became of the web page.
    said: Option<(String, bool)>,
}

impl Pages {
    pub fn new(shared: Arc<Shared>) -> Pages {
        Pages { shared, phone: String::new(), way: Vec::new(), all: false, address: String::new(), said: None }
    }

    /// The page opens: folders may hold something new.
    pub fn enter(&mut self) {
        self.renew();
    }

    pub fn leave(&mut self) {
        self.said = None;
    }

    fn renew(&self) {
        self.shared.shelf.renew_folder(&self.phone, self.path());
    }

    fn path(&self) -> &str {
        self.way.last().map_or("", |(_, path)| path)
    }

    pub fn page(&mut self, ui: &mut Ui, page: &Page, who: Vec<Who>, chosen: &mut Option<String>, requests: &mut Vec<Request>) {
        page.heading(ui, "Files", "Send files to your phone, get files from it, and look through its folders.");
        let settings = self.shared.store.get();
        if let Some(phone) = parts::choose(ui, page, who, chosen) {
            if self.phone != phone.id {
                self.phone = phone.id.clone();
                self.way.clear();
                self.renew();
            }
            self.send(ui, page, &phone, requests);
            self.transfers(ui, page);
            self.folders(ui, page, &phone, requests);
        } else {
            self.transfers(ui, page);
        }

        page.space(ui, APART);
        page.subheading(ui, "From your phones");
        let mut card = Card::begin(ui, page);
        let into = format!("What you share with Send to PC on the phone is saved in {}.", system::downloads_dir().display());
        if let Some(on) = card.icon(&icons::DOWNLOAD, false).switch(ui, "take-files", "Take files", &into, settings.files, settings.link) {
            self.shared.store.update(|settings| settings.files = on);
            requests.push(Request::Changed);
        }
        let detail = "A web address you share with Send to PC opens in this PC's browser.";
        if let Some(on) = card.icon(&icons::LINK, false).switch(ui, "take-links", "Open web pages", detail, settings.open_links, settings.link) {
            self.shared.store.update(|settings| settings.open_links = on);
            requests.push(Request::Changed);
        }
        card.end(ui);
    }

    /// Sending: files, and a web page.
    fn send(&mut self, ui: &mut Ui, page: &Page, phone: &Who, requests: &mut Vec<Request>) {
        let mut card = Card::begin(ui, page);
        if phone.can(features::FILES) {
            let detail = if system::drops_files() {
                "They go to a folder of their own in Download on the phone. You can also drop files and folders on this window or on the phone's screen."
            } else {
                "They go to a folder of their own in Download on the phone."
            };
            card.icon(&icons::SHARE, false);
            if card.button(ui, "send-files", &format!("Send files to {}", phone.name), detail, "Choose…", true) {
                requests.push(Request::ChooseFiles(phone.id.clone(), None));
            }
        } else if phone.link.remote {
            let detail = format!("{} is linked over the internet. Files go both ways once it is on the same network as this PC.", phone.name);
            card.icon(&icons::SHARE, false).text(ui, "Files only go on the same network", &detail);
        } else {
            card.icon(&icons::SHARE, false);
            card.text(ui, "This phone takes no files", &format!("On {}, open PhoneDeskSync's settings, then Files and photos, and turn on Take files from your PCs.", phone.name));
        }
        if phone.can(features::LINKS) {
            self.web_page(ui, &mut card, page, phone, requests);
        }
        card.end(ui);
        page.space(ui, APART);
    }

    fn web_page(&mut self, ui: &mut Ui, card: &mut Card, page: &Page, phone: &Who, requests: &mut Vec<Request>) {
        let (words, color) = match &self.said {
            Some((said, bad)) => (said.clone(), if *bad { DANGER } else { MUTED }),
            None => (format!("Opens this web page on {}.", phone.name), FAINT),
        };
        let height = widgets::text_height(ui, &words, theme::regular(12.5), page.width - 32.0);
        let row = card.row(ui, 14.0 + 38.0 + 10.0 + height + 14.0);
        widgets::paragraph(ui, pos2(row.min.x + 16.0, row.min.y + 62.0), &words, theme::regular(12.5), color, page.width - 32.0);
        let look = Look::small(Kind::Ghost);
        let width = widgets::button_width(ui, "Open there", &look);
        let button = Rect::from_min_size(pos2(row.max.x - 14.0 - width, row.min.y + 14.0), vec2(width, 38.0));
        let field = Rect::from_min_max(row.min + vec2(14.0, 14.0), pos2(button.min.x - 8.0, button.max.y));
        let response = parts::field(ui, field, Id::unique("web-page"), &mut self.address, "https://");
        if response.changed() {
            self.said = None;
        }
        let entered = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let ready = !self.address.trim().is_empty();
        if (ui.push_id("web-page", |ui| widgets::button_in(ui, button, "Open there", &look, ready)).inner.clicked() || entered) && ready {
            match address(&self.address) {
                Some(address) => {
                    self.said = Some((format!("Sent to {}. If it is locked, it shows as a notification there.", phone.name), false));
                    self.address.clear();
                    requests.push(Request::OpenPage(phone.id.clone(), address));
                }
                None => self.said = Some(("That is not a web address. One looks like https://example.com.".into(), true)),
            }
        }
    }

    fn transfers(&mut self, ui: &mut Ui, page: &Page) {
        let list = self.shared.files.list();
        if list.is_empty() {
            return;
        }
        let top = ui.cursor().min.y;
        page.subheading(ui, "On their way, and lately");
        if list.iter().any(|transfer| transfer.state.is_over()) && text_button(ui, "transfers-clear", pos2(page.left + page.width - 4.0, top), "Clear") {
            self.shared.files.clear();
        }
        let mut card = Card::begin(ui, page);
        // What moves comes first, then the latest.
        let (moving, over): (Vec<&Transfer>, Vec<&Transfer>) = list.iter().partition(|transfer| !transfer.state.is_over());
        let going = moving.iter().filter(|transfer| transfer.state == State::Going);
        let waiting = moving.iter().rev().filter(|transfer| transfer.state == State::Waiting);
        let rows: Vec<&Transfer> = going.chain(waiting).copied().chain(over).collect();
        let most = if self.all { rows.len() } else { SHOWN };
        for transfer in rows.iter().take(most) {
            self.transfer(ui, &mut card, page, transfer);
        }
        if rows.len() > SHOWN {
            let label = if self.all { "Fewer" } else { "All" };
            let text = if self.all { format!("{} files", rows.len()) } else { format!("{} more", rows.len() - SHOWN) };
            if card.button(ui, "transfers-all", &text, "", label, true) {
                self.all = !self.all;
            }
        }
        card.end(ui);
        page.space(ui, APART);
    }

    fn transfer(&self, ui: &mut Ui, card: &mut Card, page: &Page, transfer: &Transfer) {
        const HEIGHT: f32 = 62.0;
        let row = card.row(ui, HEIGHT);
        let base = Id::unique(("transfer", transfer.id));
        let settings = self.shared.store.get();
        let phone = settings.phones.get(&transfer.phone).map(|saved| saved.name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| "your phone".into());
        let (mut right, middle) = (row.max.x - 12.0, row.center().y);
        let mut button = |ui: &mut Ui, index: u8, icon, label: &str| {
            right -= 36.0;
            let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: false, danger: false, on: false, dim: false };
            let pressed = widgets::icon_button(ui, base.with(index), Rect::from_min_size(pos2(right, middle - 18.0), vec2(36.0, 36.0)), icon, look, label).clicked();
            right -= 2.0;
            pressed
        };
        let mut problem = None;
        match &transfer.state {
            State::Waiting | State::Going => {
                if button(ui, 0, &icons::CLOSE, "Stop") {
                    self.shared.files.stop(transfer.id);
                }
            }
            State::Failed(_) | State::Stopped => {
                if button(ui, 1, &icons::REFRESH, "Try again") {
                    self.shared.files.again(transfer.id);
                }
            }
            State::Done => {
                if let Some(path) = transfer.path.as_ref().filter(|_| transfer.incoming) {
                    if button(ui, 2, &icons::FOLDER, "Show in its folder") {
                        problem = system::show_file(path).err();
                    }
                    if button(ui, 3, &icons::SHARE, "Open") {
                        problem = system::open_file(path).err();
                    }
                }
            }
        }
        if let Some(problem) = problem {
            log::warn!("{problem}");
        }
        let tile = Rect::from_center_size(pos2(row.min.x + 30.0, middle), vec2(32.0, 32.0));
        ui.painter().rect_filled(tile, CornerRadius::same(10), raised());
        icons::paint(ui.painter(), tile.shrink(7.0), if transfer.incoming { &icons::DOWNLOAD } else { &icons::SHARE }, AMBER, 1.6);
        let left = tile.max.x + 12.0;
        let width = right - left - 8.0;
        let name = line(ui, &transfer.name, theme::semibold(13.5), TEXT, width);
        ui.painter().galley(pos2(left, row.min.y + 13.0), name, TEXT);
        let (words, bad) = about(transfer, &phone);
        let words_line = line(ui, &words, theme::regular(12.0), if bad { DANGER } else { MUTED }, width);
        let cut = words_line.elided;
        ui.painter().galley(pos2(left, row.min.y + 32.0), words_line, MUTED);
        let response = ui.interact(Rect::from_min_max(pos2(left, row.min.y), pos2(right, row.max.y)), base, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{}: {words}", transfer.name)));
        if cut {
            response.on_hover_text(words);
        }
        if transfer.state == State::Going {
            let track = Rect::from_min_max(pos2(left, row.max.y - 9.0), pos2(page.left + page.width - 60.0, row.max.y - 6.0));
            ui.painter().rect_filled(track, CornerRadius::same(2), high());
            match transfer.size.filter(|size| *size > 0) {
                Some(size) => {
                    let part = (transfer.done as f64 / size as f64).min(1.0) as f32;
                    ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(track.width() * part, track.height())), CornerRadius::same(2), AMBER);
                }
                None => widgets::scan(ui, track, 1.3, 0.35),
            }
        }
    }

    /// The phone's folders.
    fn folders(&mut self, ui: &mut Ui, page: &Page, phone: &Who, requests: &mut Vec<Request>) {
        if phone.link.remote {
            // Said above, where files are sent.
            return;
        }
        page.subheading(ui, &format!("On {}", phone.name));
        if !phone.can(features::STORAGE) {
            let mut card = Card::begin(ui, page);
            card.icon(&icons::FOLDER, false);
            card.text(ui, "The phone does not show its folders", &format!("On {}, open PhoneDeskSync's settings, then Files and photos, and turn on All files.", phone.name));
            card.end(ui);
            return;
        }
        let list = self.shared.shelf.folder(&phone.id, self.path());
        // With one storage there is nothing to pick: its folders show at once.
        if let ([only], true) = (list.items.as_slice(), self.way.is_empty()) {
            if only.folder && list.known {
                self.way.push((only.name.clone(), only.path.clone()));
                ui.ctx().request_repaint();
                return;
            }
        }
        let mut card = Card::begin(ui, page);
        let head = card.row(ui, 54.0);
        let mut right = head.max.x - 10.0;
        let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: false, danger: false, on: false, dim: false };
        let mut button = |ui: &mut Ui, id: &str, icon, label: &str| {
            right -= 36.0;
            let pressed = widgets::icon_button(ui, Id::unique(("folder", id)), Rect::from_min_size(pos2(right, head.center().y - 18.0), vec2(36.0, 36.0)), icon, look, label).clicked();
            right -= 2.0;
            pressed
        };
        if button(ui, "again", &icons::REFRESH, "Look again") {
            self.renew();
            self.shared.explorer.refresh(&phone.id);
        }
        if self.shared.explorer.path(&phone.id).is_some() && button(ui, "explorer", &icons::FOLDER, "Open in File Explorer") {
            let subpath = self.way.iter().map(|(name, _)| name.clone()).collect();
            requests.push(Request::OpenExplorer(phone.id.clone(), subpath));
        }
        if !self.way.is_empty() && phone.can(features::FILES) && button(ui, "send", &icons::PLUS, "Send files to this folder") {
            requests.push(Request::ChooseFiles(phone.id.clone(), Some(self.path().to_string())));
        }
        self.trail(ui, Rect::from_min_max(pos2(head.min.x + 10.0, head.min.y), pos2(right - 8.0, head.max.y)));
        if list.loading {
            widgets::scan(ui, Rect::from_min_size(pos2(head.min.x, head.max.y - 2.0), vec2(head.width(), 2.0)), 1.3, 0.35);
        }

        if let Some(trouble) = &list.trouble {
            if card.button(ui, "folder-trouble", "This folder did not open", trouble, "Try again", true) {
                self.renew();
            }
        } else if list.items.is_empty() && list.known {
            card.text(ui, "This folder is empty", "");
        }
        let clock = Clock::now();
        let mut open = None;
        for entry in list.items.iter() {
            let rect = card.row(ui, 50.0);
            if ui.is_rect_visible(rect) {
                self.entry(ui, rect, phone, entry, &clock, &mut open);
            }
        }
        if list.more {
            card.text(ui, "There is more in this folder than PhoneDeskSync lists", "Look for the rest on the phone.");
        }
        card.end(ui);
        if let Some(entry) = open {
            self.way.push(entry);
            self.renew();
        }
    }

    /// Where one is, and the way back.
    fn trail(&mut self, ui: &mut Ui, rect: Rect) {
        let mut back = None;
        let galleys: Vec<_> = self
            .way
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                let last = index + 1 == self.way.len();
                line(ui, name, if last { theme::semibold(13.5) } else { theme::medium(13.5) }, if last { TEXT } else { MUTED }, 200.0)
            })
            .collect();
        // The last ones that fit; the first one with a way back always does.
        let mut from = self.way.len();
        let mut wide = 0.0;
        while from > 0 && (wide + galleys[from - 1].size().x + 34.0 <= rect.width() || from == self.way.len()) {
            from -= 1;
            wide += galleys[from].size().x + 34.0;
        }
        let mut x = rect.min.x;
        if from > 0 {
            let look = IconLook { size: 30.0, icon: 16.0, radius: 9, stroke: 1.8, border: false, danger: false, on: false, dim: false };
            let up = Rect::from_min_size(pos2(x, rect.center().y - 15.0), vec2(30.0, 30.0));
            if widgets::icon_button(ui, Id::unique("folder-up"), up, &icons::ARROW_BACK, look, "The folder this one is in").clicked() {
                back = Some(self.way.len() - 1);
            }
            x += 32.0;
        }
        for (index, galley) in galleys.into_iter().enumerate().skip(from) {
            let place = Rect::from_min_size(pos2(x, rect.center().y - 14.0), vec2(galley.size().x + 16.0, 28.0));
            let last = index + 1 == self.way.len();
            if !last {
                let response = ui.interact(place, Id::unique(("trail", index)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                response.widget_info(|| WidgetInfo::labeled(Role::Link, true, &self.way[index].0));
                if response.hovered() {
                    ui.painter().rect_filled(place, CornerRadius::same(8), raised());
                }
                widgets::focus_ring(ui, &response, place, 8);
                if response.clicked() {
                    back = Some(index + 1);
                }
                icons::paint(ui.painter(), Rect::from_center_size(pos2(place.max.x + 8.0, place.center().y), vec2(12.0, 12.0)), &icons::CHEVRON, FAINT, 1.6);
            }
            let height = galley.size().y;
            ui.painter().galley(pos2(place.min.x + 8.0, place.center().y - height / 2.0), galley, TEXT);
            x = place.max.x + 18.0;
        }
        if let Some(back) = back {
            self.way.truncate(back);
            self.renew();
        }
    }

    fn entry(&self, ui: &mut Ui, rect: Rect, phone: &Who, entry: &Entry, clock: &Clock, open: &mut Option<(String, String)>) {
        let id = Id::unique(("entry", &entry.path));
        let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let role = if entry.folder { Role::Link } else { Role::Button };
        response.widget_info(|| WidgetInfo::labeled(role, true, &entry.name));
        let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.12));
        if hover > 0.0 {
            ui.painter().rect_filled(rect.shrink2(vec2(4.0, 2.0)), CornerRadius::same(10), mix(surface(), raised(), 0.7 * hover));
        }
        let icon = Rect::from_center_size(pos2(rect.min.x + 28.0, rect.center().y), vec2(20.0, 20.0));
        icons::paint(ui.painter(), icon, if entry.folder { &icons::FOLDER } else { &icons::FILE }, if entry.folder { AMBER } else { MUTED }, 1.6);
        let mut right = rect.max.x - 12.0;
        if entry.folder {
            icons::paint(ui.painter(), Rect::from_center_size(pos2(right - 12.0, rect.center().y), vec2(14.0, 14.0)), &icons::CHEVRON, FAINT, 1.6);
            right -= 28.0;
        } else {
            let look = IconLook { size: 36.0, icon: 18.0, radius: 11, stroke: 1.8, border: false, danger: false, on: false, dim: false };
            let save = Rect::from_min_size(pos2(right - 36.0, rect.center().y - 18.0), vec2(36.0, 36.0));
            if widgets::icon_button(ui, id.with("save"), save, &icons::DOWNLOAD, look, "Save it in this PC's downloads").clicked() {
                self.shared.files.fetch(&phone.id, vec![(entry.name.clone(), Some(entry.size), What::Path { path: entry.path.clone() })], &system::downloads_dir());
            }
            right -= 44.0;
            let about = format!("{} · {}", bytes(entry.size), clock.short(entry.modified));
            let galley = ui.painter().layout_no_wrap(about, theme::regular(12.0), FAINT);
            right -= galley.size().x;
            ui.painter().galley(pos2(right, rect.center().y - galley.size().y / 2.0), galley, FAINT);
            right -= 12.0;
        }
        let left = icon.max.x + 14.0;
        let name = line(ui, &entry.name, theme::medium(13.5), TEXT, right - left);
        ui.painter().galley(pos2(left, rect.center().y - name.size().y / 2.0), name, TEXT);
        widgets::focus_ring(ui, &response, rect.shrink2(vec2(4.0, 2.0)), 10);
        if response.clicked() {
            if entry.folder {
                *open = Some((entry.name.clone(), entry.path.clone()));
            } else {
                let what = What::Path { path: entry.path.clone() };
                self.shared.files.fetch_to_open(&phone.id, (entry.name.clone(), Some(entry.size), what), &system::downloads_dir());
            }
        }
    }
}

/// How a transfer goes, in words, and whether that is bad news.
fn about(transfer: &Transfer, phone: &str) -> (String, bool) {
    let whose = if transfer.incoming { format!("From {phone}") } else { format!("To {phone}") };
    let size = transfer.size.map(bytes);
    let words = match &transfer.state {
        State::Waiting => format!("{whose} · waiting"),
        State::Going => {
            let far = match &size {
                Some(size) => format!("{} of {size}", bytes(transfer.done)),
                None => bytes(transfer.done),
            };
            match transfer.speed {
                Some(speed) if speed >= 1.0 => format!("{whose} · {far} · {}/s", bytes(speed as u64)),
                _ => format!("{whose} · {far}"),
            }
        }
        State::Done => size.map_or(whose.clone(), |size| format!("{whose} · {size}")),
        State::Stopped => format!("{whose} · stopped"),
        State::Failed(why) => return (why.clone(), true),
    };
    (words, false)
}

/// What was typed as a whole web address: "example.com" is one too.
fn address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let whole = if typed.contains("://") { typed.to_string() } else { format!("https://{typed}") };
    let named = url::Url::parse(&whole).ok()?.host_str().is_some_and(|host| host.contains('.') || host.contains(':') || host == "localhost");
    web_page(&whole).filter(|_| named && !typed.contains(char::is_whitespace)).map(String::from)
}

/// A word one can press, with its right end at `at`.
fn text_button(ui: &mut Ui, id: &str, at: egui::Pos2, label: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(label.to_string(), theme::semibold(13.0), MUTED);
    let rect = Align2::RIGHT_TOP.anchor_size(at, galley.size());
    let response = ui.interact(rect.expand2(vec2(8.0, 5.0)), Id::unique(id), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    ui.painter().galley_with_override_text_color(rect.min, galley, if response.hovered() { TEXT } else { MUTED });
    widgets::focus_ring(ui, &response, rect.expand2(vec2(8.0, 5.0)), 8);
    response.clicked()
}

/// Says where files go that are held over the window.
pub fn drop_here(ui: &Ui, area: Rect, to: Option<&str>) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("drop")));
    painter.rect_filled(area, CornerRadius::ZERO, bg().gamma_multiply(0.86));
    let frame = area.shrink(16.0);
    painter.rect_stroke(frame, CornerRadius::same(18), Stroke::new(2.0, if to.is_some() { AMBER } else { FAINT }), egui::StrokeKind::Inside);
    icons::paint(&painter, Rect::from_center_size(frame.center() - vec2(0.0, 26.0), vec2(34.0, 34.0)), &icons::SHARE, if to.is_some() { AMBER } else { MUTED }, 1.6);
    let words = match to {
        Some(phone) => format!("Drop to send to {phone}"),
        None => "No phone is linked that takes files".to_string(),
    };
    painter.text(frame.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, words, theme::semibold(16.0), TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses_are_told_from_other_words() {
        assert_eq!(address(" example.com/a?b=c ").as_deref(), Some("https://example.com/a?b=c"));
        assert_eq!(address("http://192.168.1.20:8080").as_deref(), Some("http://192.168.1.20:8080"));
        assert_eq!([address("hello"), address("two words.com"), address("javascript:alert(1)"), address("file:///etc/passwd")], [None, None, None, None]);
    }

    #[test]
    fn a_transfer_says_how_it_goes() {
        let mut transfer = Transfer {
            id: 1,
            phone: "a".into(),
            name: "a.pdf".into(),
            incoming: false,
            size: Some(10_000_000),
            done: 2_500_000,
            speed: Some(1_200_000.0),
            state: State::Going,
            path: None,
        };
        assert_eq!(about(&transfer, "A7").0, format!("To A7 · {} of {} · {}/s", bytes(2_500_000), bytes(10_000_000), bytes(1_200_000)));
        (transfer.incoming, transfer.state) = (true, State::Done);
        assert_eq!(about(&transfer, "A7").0, format!("From A7 · {}", bytes(10_000_000)));
        transfer.state = State::Failed("The phone has no room for it.".into());
        assert_eq!(about(&transfer, "A7"), ("The phone has no room for it.".into(), true));
    }
}
