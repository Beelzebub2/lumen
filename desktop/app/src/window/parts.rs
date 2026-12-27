//! What the pages about a phone's own things share: which phone they are about, when something was, and a few pieces.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{pos2, vec2, Align2, Color32, CornerRadius, Id, Rect, Response, Sense, Stroke, TextureHandle, TextureOptions, Ui};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::Timestamp;
use lumen_link::data::What;

use super::View;
use crate::shared::Shared;
use crate::store::{SavedPhone, Settings};
use crate::sync::link::{PhoneLink, State};
use crate::sync::shelf::Picture;
use crate::ui::device;
use crate::ui::form::Page;
use crate::ui::icons::{self, Icon};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, Kind, Look};

/// A phone that is linked now.
#[derive(Clone)]
pub struct Who {
    pub id: String,
    pub name: String,
    pub link: PhoneLink,
}

impl Who {
    pub fn can(&self, feature: &str) -> bool {
        self.link.can(feature)
    }
}

pub fn linked(view: &View, settings: &Settings) -> Vec<Who> {
    let linked = view.links.iter().filter(|(_, link)| link.state == State::Linked);
    linked
        .map(|(id, link)| {
            let saved = settings.phones.get(id).map(|saved| saved.name.clone()).filter(|name| !name.is_empty());
            let name = saved.or_else(|| link.hello.as_ref().map(|hello| hello.name.clone())).unwrap_or_else(|| "Your phone".into());
            Who { id: id.clone(), name, link: link.clone() }
        })
        .collect()
}

/// The phone a page is about: the only one, or the one picked at its top. Says so when none is linked.
pub fn choose(ui: &mut Ui, page: &Page, phones: Vec<Who>, chosen: &mut Option<String>) -> Option<Who> {
    if phones.is_empty() {
        notice(ui, page, &icons::PHONE, "No phone is linked", "Once a phone you saved is on this network, what is on it shows up here.", None);
        return None;
    }
    let at = phones.iter().position(|phone| Some(&phone.id) == chosen.as_ref()).unwrap_or(0);
    let mut picked = at;
    if phones.len() > 1 {
        let top = ui.cursor().min.y;
        let (mut x, mut y) = (page.left, top);
        for (index, phone) in phones.iter().enumerate() {
            let width = widgets::action_width(ui, &phone.name).min(page.width);
            if x + width > page.left + page.width && x > page.left {
                (x, y) = (page.left, y + 44.0);
            }
            let rect = Rect::from_min_size(pos2(x, y), vec2(width, 36.0));
            if widgets::action_button(ui, Id::unique(("which", &phone.id)), rect, &icons::PHONE, &phone.name, index == at, "").clicked() {
                picked = index;
            }
            x += width + 8.0;
        }
        ui.allocate_exact_size(vec2(ui.available_width(), y - top + 36.0 + 16.0), Sense::hover());
    }
    let phone = phones.into_iter().nth(picked)?;
    if picked != at {
        *chosen = Some(phone.id.clone());
    }
    Some(phone)
}

/// An icon with words below it, where there is nothing else to show. Returns true when its button was pressed.
pub fn notice(ui: &mut Ui, page: &Page, icon: &Icon, title: &str, text: &str, button: Option<&str>) -> bool {
    let middle = page.left + page.width / 2.0;
    let mut y = ui.cursor().min.y + 44.0;
    ui.painter().circle_filled(pos2(middle, y + 28.0), 28.0, raised());
    icons::paint(ui.painter(), Rect::from_center_size(pos2(middle, y + 28.0), vec2(26.0, 26.0)), icon, AMBER, 1.6);
    y += 56.0 + 18.0;
    let title = ui.painter().text(pos2(middle, y), Align2::CENTER_TOP, title, theme::semibold(17.0), TEXT);
    y = title.max.y + 8.0;
    let mut job = egui::text::LayoutJob::simple(text.to_string(), theme::regular(13.5), MUTED, page.width.min(400.0));
    job.halign = egui::Align::Center;
    let galley = ui.painter().layout_job(job);
    let height = galley.size().y;
    ui.painter().galley(pos2(middle, y), galley, MUTED);
    y += height + 20.0;
    let mut pressed = false;
    if let Some(label) = button {
        let look = Look::small(Kind::Primary);
        let width = widgets::button_width(ui, label, &look);
        pressed = widgets::button_in(ui, Rect::from_min_size(pos2(middle - width / 2.0, y), vec2(width, look.height)), label, &look, true).clicked();
        y += look.height + 20.0;
    }
    let top = ui.cursor().min.y;
    ui.allocate_exact_size(vec2(ui.available_width(), y - top), Sense::hover());
    pressed
}

/// Says so when the phone is on another network, where it can't show what this page is about.
pub fn far(ui: &mut Ui, page: &Page, icon: &'static Icon, phone: &Who) -> bool {
    if phone.link.remote {
        let text = format!("{} is linked over the internet. This works once it is on the same network as this PC.", phone.name);
        notice(ui, page, icon, "Only on the same network", &text, None);
    }
    phone.link.remote
}

/// A field to type a line in, as the other fields look.
pub fn field(ui: &mut Ui, rect: Rect, id: Id, text: &mut String, hint: &str) -> Response {
    let edit = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(hint)
        .font(theme::regular(14.0))
        .char_limit(400)
        .desired_width(rect.width())
        .frame(frame());
    let response = ui.new_child(egui::UiBuilder::new().max_rect(rect)).put(rect, edit);
    widgets::focus_ring(ui, &response, rect, 11);
    response
}

pub fn frame() -> egui::Frame {
    egui::Frame::new().fill(well()).stroke(Stroke::new(1.0, hairline())).corner_radius(CornerRadius::same(11)).inner_margin(egui::Margin::symmetric(12, 9))
}

/// One line of text that ends in an ellipsis where the room does.
pub fn line(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.replace(['\n', '\r'], " "), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(10.0));
    ui.painter().layout_job(job)
}

/// The small pictures that are on the screen.
pub struct Textures {
    shared: Arc<Shared>,
    /// The window they are for: they show in no other, and it is a new one each time it opens on some desktops.
    window: Option<egui::Context>,
    held: HashMap<(String, What), (Option<TextureHandle>, u64)>,
    frame: u64,
}

/// More than fit on a screen, so scrolling back a little shows them at once.
const TEXTURES: usize = 200;

impl Textures {
    pub fn new(shared: Arc<Shared>) -> Textures {
        Textures { shared, window: None, held: HashMap::new(), frame: 0 }
    }

    /// Call it before a page shows any.
    pub fn begin(&mut self, ui: &Ui) {
        if self.window.as_ref() != Some(ui.ctx()) {
            self.held.clear();
            self.window = Some(ui.ctx().clone());
        }
        self.shared.shelf.frame();
        self.frame += 1;
        if self.held.len() > TEXTURES {
            let frame = self.frame;
            self.held.retain(|_, (_, shown)| *shown + 2 > frame);
        }
    }

    /// A picture of a photo or video on the phone, or of its wallpaper. The outer `None` says it is on its way, the inner
    /// that there is none.
    pub fn get(&mut self, ui: &Ui, phone: &str, what: What) -> Option<Option<TextureHandle>> {
        let key = (phone.to_string(), what);
        if let Some((texture, shown)) = self.held.get_mut(&key) {
            *shown = self.frame;
            return Some(texture.clone());
        }
        let texture = match self.shared.shelf.picture(phone, &key.1) {
            Picture::Waiting => return None,
            Picture::Ready(picture) => Some(ui.ctx().load_texture("photo", picture, TextureOptions::LINEAR)),
            Picture::None => None,
        };
        self.held.insert(key, (texture.clone(), self.frame));
        Some(texture)
    }

    /// One that is here already, without asking the phone for it.
    pub fn held(&self, phone: &str, what: What) -> Option<TextureHandle> {
        self.held.get(&(phone.to_string(), what))?.0.clone()
    }

    /// The wallpaper of a phone that shows it, at most `side` pixels tall. A phone that is away has the one that came
    /// while it was `here`, linked on this network. One that the phone no longer shows is dropped, and one that did not
    /// come is asked for again when the phone is back here.
    pub fn wallpaper(&mut self, ui: &Ui, phone: &str, saved: &SavedPhone, here: bool, side: u32) -> Option<device::Picture> {
        let shown = saved.look.as_ref().and_then(|look| look.wallpaper);
        let before = self.held.len();
        self.held.retain(|(of, what), (texture, _)| match what {
            What::Wallpaper { id, .. } if of == phone => Some(*id) == shown && (here || texture.is_some()),
            _ => true,
        });
        if self.held.len() != before {
            self.shared.shelf.renew_wallpaper(phone);
        }
        let id = shown?;
        let what = What::Wallpaper { id, side };
        let texture = if here { self.get(ui, phone, what).flatten() } else { self.held(phone, what) };
        let shows = Id::unique(("wallpaper", phone, id, side));
        let there = theme::ease(ui.ctx().animate_bool_with_time(shows, texture.is_some(), theme::motion(0.5)));
        texture.map(|texture| device::Picture { texture: texture.id(), size: texture.resolution_vec2(), there })
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }
}

/// Paints a picture so that it fills `rect`; what does not fit is cut off at both sides.
pub fn fill(ui: &Ui, rect: Rect, texture: &TextureHandle, radius: u8, tint: Color32) {
    let size = texture.resolution_vec2();
    let uv = device::covering(size, rect.size());
    egui::Image::from_texture((texture.id(), size)).uv(uv).corner_radius(CornerRadius::same(radius)).tint(tint).paint_at(ui, rect);
}

/// Dates and times as this PC's clock shows them.
pub struct Clock {
    zone: TimeZone,
    today: Date,
}

const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

impl Clock {
    pub fn now() -> Clock {
        let zone = TimeZone::system();
        let today = Timestamp::now().to_zoned_datetime(zone.clone()).date();
        Clock { zone, today }
    }

    fn at(&self, time: u64) -> jiff::ZonedDateTime {
        Timestamp::from_millisecond(time.min(i64::MAX as u64) as i64).unwrap_or_default().to_zoned_datetime(self.zone.clone())
    }

    /// "14:05"
    pub fn time(&self, time: u64) -> String {
        let at = self.at(time);
        format!("{:02}:{:02}", at.hour(), at.minute())
    }

    /// "Today", "Yesterday", "Monday", "3 May", "3 May 2024"
    pub fn day(&self, time: u64) -> String {
        self.date(time, usize::MAX)
    }

    /// The time for something of today, and the day in a few letters for the rest.
    pub fn short(&self, time: u64) -> String {
        if self.at(time).date() == self.today { self.time(time) } else { self.date(time, 3) }
    }

    fn date(&self, time: u64, letters: usize) -> String {
        let date = self.at(time).date();
        let ago = date.until(self.today).map_or(0, |span| span.get_days());
        let cut = |name: &str| name.chars().take(letters).collect::<String>();
        match ago {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            2..=6 => cut(DAYS[date.weekday().to_monday_zero_offset() as usize]),
            _ => {
                let month = cut(MONTHS[date.month() as usize - 1]);
                if date.year() == self.today.year() { format!("{} {month}", date.day()) } else { format!("{} {month} {}", date.day(), date.year()) }
            }
        }
    }

    pub fn same_day(&self, one: u64, other: u64) -> bool {
        self.at(one).date() == self.at(other).date()
    }
}

/// "3:07", or "1:02:07" from an hour on.
pub fn length(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_read_as_one_says_them() {
        let clock = Clock { zone: TimeZone::fixed(jiff::tz::offset(1)), today: jiff::civil::date(2026, 12, 24) };
        let at = |year, month, day, hour, minute| {
            jiff::civil::date(year, month, day).at(hour, minute, 0, 0).to_zoned_datetime(clock.zone.clone()).unwrap().timestamp().as_millisecond() as u64
        };
        assert_eq!(clock.short(at(2026, 12, 24, 0, 5)), "00:05");
        assert_eq!((clock.day(at(2026, 12, 24, 23, 59)), clock.short(at(2026, 12, 23, 0, 0))), ("Today".into(), "Yesterday".into()));
        assert_eq!((clock.day(at(2026, 12, 21, 9, 0)), clock.short(at(2026, 12, 21, 9, 0))), ("Monday".into(), "Mon".into()));
        assert_eq!((clock.day(at(2026, 12, 17, 9, 0)), clock.short(at(2026, 5, 3, 9, 0))), ("17 December".into(), "3 May".into()));
        assert_eq!((clock.day(at(2024, 2, 29, 9, 0)), clock.short(at(2024, 2, 29, 9, 0))), ("29 February 2024".into(), "29 Feb 2024".into()));
        assert!(clock.same_day(at(2026, 5, 3, 0, 0), at(2026, 5, 3, 23, 59)) && !clock.same_day(at(2026, 5, 3, 23, 59), at(2026, 5, 4, 0, 0)));
    }

    #[test]
    fn lengths_read_like_on_a_player() {
        assert_eq!([0, 7_000, 187_900, 3_727_000].map(length), ["0:00", "0:07", "3:07", "1:02:07"]);
    }
}
