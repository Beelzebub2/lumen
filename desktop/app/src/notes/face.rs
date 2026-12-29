//! How a notification looks, on a card and in the menu alike: who it is from, what it says, its picture, how far along
//! it is, and the phone's buttons with a box for a reply.

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Id, Key, Pos2, Rect, Role as Part, Sense, Stroke, Ui, WidgetInfo};
use lumen_link::message::{Kind as Sort, Progress, Role};

use super::{short_ago, Button, Deed, Note, Sign};
use crate::ui::icons;
use crate::ui::pulse;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look};
use crate::update::now_ms;

/// The gap between two buttons.
const GAP: f32 = 8.0;
/// A round button with a sign on it.
const ROUND: f32 = 34.0;

/// How large everything is.
pub struct Sizes {
    /// Around it: above and below, and at its sides.
    pad: f32,
    side: f32,
    portrait: f32,
    from: f32,
    title: f32,
    body: f32,
    /// How many lines of the text show, and how many once the person unfolds it.
    lines: (usize, usize),
    picture: f32,
    button: f32,
    /// In a list: with its time, and buttons only once it is unfolded.
    row: bool,
}

pub const CARD: Sizes = Sizes { pad: 16.0, side: 16.0, portrait: 42.0, from: 12.0, title: 14.5, body: 13.5, lines: (4, 4), picture: 190.0, button: 34.0, row: false };
pub const ROW: Sizes = Sizes { pad: 12.0, side: 16.0, portrait: 36.0, from: 11.5, title: 13.5, body: 12.5, lines: (2, 10), picture: 150.0, button: 32.0, row: true };

/// A reply being written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// Which of the phone's buttons takes it.
    pub index: usize,
    pub text: String,
    /// The box has yet to take the keyboard.
    pub fresh: bool,
}

/// What the person did.
#[derive(Clone, Debug, PartialEq)]
pub enum Touch {
    Did(Deed),
    /// Wants to see all of it, or less again.
    Unfold,
}

/// A notification laid out to a width, which decides how tall it is.
pub struct Face<'a> {
    note: &'a Note,
    sizes: &'a Sizes,
    width: f32,
    open: bool,
    from: Arc<Galley>,
    title: Arc<Galley>,
    body: Option<Arc<Galley>>,
    picture: Option<f32>,
    /// The phone's buttons that show, and how wide each is.
    buttons: Vec<(&'a Button, f32)>,
    /// There is more to see than a row shows.
    folds: bool,
    /// Down to the end of its texts, and down to its end.
    texts: f32,
    pub height: f32,
}

impl<'a> Face<'a> {
    pub fn new(ui: &Ui, note: &'a Note, sizes: &'a Sizes, width: f32, open: bool) -> Face<'a> {
        let left = sizes.side + sizes.portrait + 12.0;
        let room = width - left - sizes.side;
        let from = [note.app_name.as_str(), &note.about, &note.phone_name].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
        // The time, or the button that closes it, is at the end of this line.
        let from = lines(ui, &from, theme::medium(sizes.from), FAINT, room - if sizes.row { 52.0 } else { 26.0 }, 1);
        let title = if note.title.is_empty() { &note.app_name } else { &note.title };
        let title = lines(ui, title, theme::semibold(sizes.title), TEXT, room, 1);
        let shown = if open { sizes.lines.1 } else { sizes.lines.0 };
        let body = (!note.body.is_empty()).then(|| lines(ui, &note.body, theme::regular(sizes.body), MUTED, room, shown));
        let picture = note.picture.as_ref().map(|picture| {
            let size = picture.size();
            (room * size.y / size.x).clamp(48.0, sizes.picture)
        });

        let lasts = note.kind != Sort::Plain;
        let folds = sizes.row && !lasts && (!note.buttons.is_empty() || body.as_ref().is_some_and(|body| body.elided) || open);
        let shown: Vec<&Button> = if sizes.row && !lasts && !open { Vec::new() } else { note.buttons.iter().take(5).collect() };
        let wanted: Vec<f32> = shown.iter().map(|button| if button.sign.is_some() { ROUND } else { widgets::button_width(ui, &button.title, &look(sizes, Kind::Ghost)) }).collect();
        let (across, wanted) = match note.kind {
            Sort::Ringing => (width - 2.0 * sizes.side, vec![width; shown.len()]),
            _ => (room, wanted),
        };
        let given = share(&wanted, across - GAP * shown.len().saturating_sub(1) as f32);
        let buttons: Vec<_> = shown.into_iter().zip(given).collect();

        let texts = from.size().y + 2.0 + title.size().y + body.as_ref().map_or(0.0, |body| 2.0 + body.size().y);
        let top = sizes.pad - 2.0;
        let texts = top + texts.max(sizes.portrait);
        let mut height = texts;
        height += picture.map_or(0.0, |picture| 10.0 + picture);
        height += if note.progress.is_some() { 14.0 } else { 0.0 };
        height += if buttons.is_empty() { 0.0 } else { 12.0 + sizes.button };
        Face { note, sizes, width, open, from, title, body, picture, buttons, folds, texts, height: height + sizes.pad - 2.0 }
    }

    /// Draws it with its corner at `at` and takes what the person does. `draft` is the reply being written, if any.
    pub fn show(&self, ui: &mut Ui, at: Pos2, draft: &mut Option<Draft>) -> Option<Touch> {
        let (note, sizes) = (self.note, self.sizes);
        let id = Id::unique(("note", &note.phone, &note.key));
        let area = Rect::from_min_size(at, vec2(self.width, self.height));
        let whole = ui.interact(area, id, Sense::click());
        whole.widget_info(|| WidgetInfo::labeled(Part::Button, true, format!("{}. {}. {}", note.app_name, note.title, note.body)));
        let hovered = ui.rect_contains_pointer(area);
        if sizes.row {
            let hover = ui.ctx().animate_bool_with_time(id.with("hover"), hovered, theme::motion(0.15));
            ui.painter().rect_filled(area.shrink2(vec2(4.0, 1.0)), CornerRadius::same(12), raised().gamma_multiply(hover.max(if self.open { 0.7 } else { 0.0 })));
        }
        let mut touch = whole.clicked().then_some(Touch::Did(Deed::Open));
        widgets::focus_ring(ui, &whole, area.shrink(6.0), 10);
        whole.on_hover_cursor(CursorIcon::PointingHand);

        let top = at.y + sizes.pad - 2.0;
        let portrait = Rect::from_min_size(pos2(at.x + sizes.side, top + 1.0), vec2(sizes.portrait, sizes.portrait));
        self.portrait(ui, portrait);

        let left = portrait.max.x + 12.0;
        let right = area.max.x - sizes.side;
        let mut y = top;
        for (galley, gap) in [(Some(&self.from), 2.0), (Some(&self.title), 2.0), (self.body.as_ref(), 0.0)] {
            if let Some(galley) = galley {
                ui.painter().galley(pos2(left, y), Arc::clone(galley), TEXT);
                y += galley.size().y + gap;
            }
        }
        if let Some(found) = self.corner(ui, id, pos2(right, top + self.from.size().y / 2.0), hovered) {
            touch = Some(found);
        }

        let mut y = at.y + self.texts;
        if let (Some(picture), Some(height)) = (&note.picture, self.picture) {
            let place = Rect::from_min_size(pos2(left, y + 10.0), vec2(right - left, height));
            picture.paint(ui.painter(), place, 10.0, Color32::WHITE);
            ui.painter().rect_stroke(place, CornerRadius::same(10), Stroke::new(1.0, Color32::from_white_alpha(14)), egui::StrokeKind::Inside);
            y = place.max.y;
        }
        if let Some(progress) = note.progress {
            bar(ui, Rect::from_min_max(pos2(left, y + 10.0), pos2(right, y + 14.0)), progress);
            y += 14.0;
        }
        if !self.buttons.is_empty() {
            let start = if note.kind == Sort::Ringing { at.x + sizes.side } else { left };
            let row = Rect::from_min_max(pos2(start, y + 12.0), pos2(right, y + 12.0 + sizes.button));
            let pressed = ui.push_id(id, |ui| match draft {
                Some(_) => self.reply(ui, row, draft),
                None => self.buttons(ui, row, draft),
            });
            touch = pressed.inner.map(Touch::Did).or(touch);
        }
        touch
    }

    /// What is at the end of the first line: the time, or once the pointer is there, the buttons that unfold and close.
    fn corner(&self, ui: &mut Ui, id: Id, end: Pos2, hovered: bool) -> Option<Touch> {
        let (note, sizes) = (self.note, self.sizes);
        // Something that goes on is not there to be closed. A card that rings can be put away.
        let closes = note.kind == Sort::Plain || !sizes.row;
        let near = hovered || ui.memory(|memory| memory.has_focus(id) || memory.has_focus(id.with("close")) || memory.has_focus(id.with("unfold")));
        let shown = ui.ctx().animate_bool_with_time(id.with("near"), near, theme::motion(0.12));
        if sizes.row && note.kind == Sort::Plain {
            let color = FAINT.gamma_multiply(1.0 - shown);
            ui.painter().text(end, Align2::RIGHT_CENTER, short_ago(now_ms(), note.time), theme::regular(sizes.from), color);
        }
        let mut touch = None;
        {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
            let ui = &mut ui;
            ui.multiply_opacity(shown);
            let look = IconLook { icon: 14.0, radius: 8, stroke: 1.7, ..IconLook::toolbar(24.0) };
            let place = |index: f32| Rect::from_center_size(pos2(end.x - 8.0 - 26.0 * index, end.y), vec2(24.0, 24.0));
            if closes && widgets::icon_button(ui, id.with("close"), place(0.0), &icons::CLOSE, look, "Dismiss").clicked() {
                touch = Some(Touch::Did(Deed::Dismiss));
            }
            if self.folds && widgets::disclosure(ui, id.with("unfold"), place(1.0), self.open, Kind::Ghost, if self.open { "Show less" } else { "Show more" }).clicked() {
                touch = Some(Touch::Unfold);
            }
        }
        touch
    }

    /// Who it is from with the app's icon in the corner, or only the icon.
    fn portrait(&self, ui: &Ui, place: Rect) {
        let (note, painter) = (self.note, ui.painter());
        if note.kind == Sort::Ringing && theme::motion(1.0) > 0.0 {
            pulse::circle(ui, place.center(), place.width() / 2.0 + 7.0, AMBER, |time| 0.08 + 0.26 * pulse::wave(time, 1.4));
        }
        let person = note.kind == Sort::Ringing || note.buttons.iter().any(|button| button.reply);
        match (&note.avatar, &note.icon) {
            (Some(avatar), icon) => {
                avatar.paint(painter, place, if person { place.width() / 2.0 } else { 10.0 }, Color32::WHITE);
                if let Some(icon) = icon {
                    let side = (place.width() * 0.44).round();
                    let badge = Rect::from_min_size(place.max - vec2(side - 3.0, side - 3.0), vec2(side, side));
                    painter.circle_filled(badge.center(), side / 2.0 + 2.0, surface());
                    icon.paint(painter, badge, 0.0, Color32::WHITE);
                }
            }
            (None, Some(icon)) => icon.paint(painter, place.shrink(1.0), 0.0, Color32::WHITE),
            (None, None) if note.sign.is_some() => {
                painter.rect_filled(place, CornerRadius::same(12), raised());
                if let Some(sign) = note.sign {
                    let sign = sign.icon();
                    let side = (place.width() * 0.5).round();
                    icons::paint(painter, Rect::from_center_size(place.center(), vec2(side, side)), sign, AMBER, 1.7 * side / sign.view());
                }
            }
            (None, None) => {
                painter.rect_filled(place, CornerRadius::same(12), raised());
                let letter = note.app_name.chars().next().unwrap_or('•').to_uppercase().to_string();
                painter.text(place.center(), Align2::CENTER_CENTER, letter, theme::semibold(place.width() * 0.42), MUTED);
            }
        }
    }

    fn buttons(&self, ui: &mut Ui, row: Rect, draft: &mut Option<Draft>) -> Option<Deed> {
        let mut deed = None;
        let mut x = row.min.x;
        for (button, width) in &self.buttons {
            let place = Rect::from_min_size(pos2(x, row.min.y), vec2(*width, row.height()));
            x += width + GAP;
            let pressed = match button.sign {
                Some(sign) => sign_button(ui, place, button, sign),
                None => self.text_button(ui, place, button),
            };
            if !pressed {
                continue;
            }
            if button.reply {
                *draft = Some(Draft { index: button.index, text: String::new(), fresh: true });
                ui.ctx().request_repaint();
            } else {
                deed = Some(Deed::Press { index: button.index, reply: None });
            }
        }
        deed
    }

    fn text_button(&self, ui: &mut Ui, place: Rect, button: &Button) -> bool {
        let kind = match button.role {
            Role::Answer => Kind::Primary,
            Role::End => Kind::Danger,
            Role::Usual => Kind::Ghost,
        };
        let look = look(self.sizes, kind);
        let label = lines(ui, &button.title, look.font.clone(), TEXT, place.width() - 12.0, 1);
        // What is left of a long label, as it is drawn.
        let label = if label.elided { elided(&label) } else { button.title.clone() };
        widgets::button_in(ui, place, &label, &look, true).clicked()
    }

    /// The box for a reply, and its button.
    fn reply(&self, ui: &mut Ui, row: Rect, draft: &mut Option<Draft>) -> Option<Deed> {
        let writing = draft.as_mut()?;
        let look = look(self.sizes, Kind::Primary);
        let width = widgets::button_width(ui, "Send", &look);
        let send = Rect::from_min_max(pos2(row.max.x - width, row.min.y), row.max);
        let field = Rect::from_min_max(row.min, pos2(send.min.x - GAP, row.max.y));
        let above_below = ((row.height() - 18.0) / 2.0) as i8;
        let edit = egui::TextEdit::singleline(&mut writing.text)
            .hint_text("Reply")
            .font(theme::regular(13.5))
            .char_limit(4000)
            .desired_width(field.width())
            .frame(
                egui::Frame::new()
                    .fill(well())
                    .stroke(Stroke::new(1.0, hairline()))
                    .corner_radius(CornerRadius::same(look.radius))
                    .inner_margin(egui::Margin::symmetric(11, above_below)),
            );
        let response = ui.new_child(egui::UiBuilder::new().max_rect(field)).put(field, edit);
        if std::mem::take(&mut writing.fresh) {
            response.request_focus();
        }
        let ready = !writing.text.trim().is_empty();
        let by_key = response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        let clicked = widgets::button_in(ui, send, "Send", &look, ready).clicked();
        if ready && (clicked || by_key) {
            let sent = draft.take()?;
            return Some(Deed::Press { index: sent.index, reply: Some(sent.text) });
        }
        if by_key {
            response.request_focus();
        }
        if ui.input(|input| input.key_pressed(Key::Escape)) {
            *draft = None;
        }
        None
    }
}

/// A round button with a sign on it, such as a player's.
fn sign_button(ui: &mut Ui, place: Rect, button: &Button, sign: Sign) -> bool {
    let id = ui.next_auto_id().with(("sign", button.index));
    let place = Rect::from_center_size(place.center(), vec2(ROUND, ROUND));
    let response = ui.interact(place, id, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Part::Button, true, &button.title));
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), response.hovered(), theme::motion(0.15));
    let shape = if response.is_pointer_button_down_on() { place.shrink(1.5) } else { place };
    ui.painter().rect_filled(shape, CornerRadius::same(17), high().gamma_multiply(0.55 + 0.45 * hover));
    let icon = sign.icon();
    icons::paint(ui.painter(), Rect::from_center_size(shape.center(), vec2(19.0, 19.0)), icon, widgets::mix(MUTED, TEXT, hover), 1.7 * 19.0 / icon.view());
    widgets::focus_ring(ui, &response, place, 17);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    response.on_hover_text(&button.title).clicked()
}

fn look(sizes: &Sizes, kind: Kind) -> Look {
    let font = if kind == Kind::Ghost { theme::medium(13.0) } else { theme::semibold(13.0) };
    Look { kind, height: sizes.button, radius: 10, font, padding: 14.0, min_width: 0.0 }
}

/// How far along something is.
fn bar(ui: &Ui, place: Rect, progress: Progress) {
    ui.painter().rect_filled(place, CornerRadius::same(2), high());
    match progress.percent {
        Some(percent) => {
            let done = place.width() * (percent.min(100) as f32 / 100.0);
            ui.painter().rect_filled(Rect::from_min_size(place.min, vec2(done.max(4.0), place.height())), CornerRadius::same(2), AMBER);
        }
        None => widgets::scan(ui, place, 1.6, 0.35),
    }
}

/// Text in at most `rows` lines, with an ellipsis where the rest is left out.
fn lines(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let text = if rows == 1 { text.split_whitespace().collect::<Vec<_>>().join(" ") } else { text.trim().to_string() };
    let mut job = LayoutJob::simple(text, font, color, width.max(20.0));
    job.wrap = TextWrapping { max_width: width.max(20.0), max_rows: rows, break_anywhere: rows == 1, overflow_character: Some('…') };
    ui.painter().layout_job(job)
}

fn elided(galley: &Galley) -> String {
    galley.rows.first().map(|row| row.glyphs.iter().map(|glyph| glyph.chr).collect()).unwrap_or_default()
}

/// Shares `room` out to things that want these widths: the narrow ones keep theirs, the others get the same part each.
fn share(wanted: &[f32], room: f32) -> Vec<f32> {
    let mut order: Vec<usize> = (0..wanted.len()).collect();
    order.sort_by(|a, b| wanted[*a].total_cmp(&wanted[*b]));
    let mut given = vec![0.0; wanted.len()];
    let mut left = room;
    for (done, index) in order.into_iter().enumerate() {
        let fair = left / (wanted.len() - done) as f32;
        given[index] = wanted[index].min(fair).floor();
        left -= given[index];
    }
    given
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_buttons_make_room_for_short_ones() {
        assert_eq!(share(&[60.0, 80.0], 300.0), [60.0, 80.0]);
        assert_eq!(share(&[300.0, 60.0, 300.0], 260.0), [100.0, 60.0, 100.0]);
        assert_eq!(share(&[500.0, 500.0], 301.0), [150.0, 151.0]);
        assert!(share(&[], 100.0).is_empty());
    }

    /// Runs `draw` once with Lumen's fonts, as a window does.
    fn in_ui<R>(draw: impl Fn(&mut Ui) -> R) -> R {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut result = None;
        // Nothing is painted, so nobody wants the letters it prepared.
        ctx.run_ui(egui::RawInput::default(), |ui| result = Some(draw(ui))).textures_delta.clear();
        result.unwrap()
    }

    fn chat() -> Note {
        let button = |index, title: &str, reply| Button { index, title: title.into(), reply, ..Default::default() };
        let buttons = vec![button(0, "Reply", true), button(1, "Mark as read", false)];
        Note { app_name: "Chat".into(), title: "Ana".into(), body: "Lunch? ".repeat(80), buttons, ..Default::default() }
    }

    #[test]
    fn a_row_keeps_its_buttons_until_it_is_unfolded() {
        let (closed, open, card) = in_ui(|ui| {
            let note = chat();
            let of = |sizes: &Sizes, open| {
                let face = Face::new(ui, &note, sizes, 340.0, open);
                (face.height, face.buttons.len(), face.folds)
            };
            (of(&ROW, false), of(&ROW, true), of(&CARD, false))
        });
        assert_eq!((closed.1, closed.2), (0, true));
        assert_eq!((open.1, open.2, card.1, card.2), (2, true, 2, false));
        assert!(closed.0 < 90.0 && open.0 > closed.0 + 100.0, "{closed:?} {open:?}");
    }

    #[test]
    fn a_long_text_does_not_make_a_tall_card() {
        let (short, long) = in_ui(|ui| {
            let height = |body: String| Face::new(ui, &Note { body, ..chat() }, &CARD, 372.0, false).height;
            (height("Lunch?".into()), height("Lunch?\n".repeat(400)))
        });
        assert!(long > short && long < 190.0, "{short} {long}");
    }

    #[test]
    fn what_goes_on_shows_its_buttons_at_once() {
        let count = in_ui(|ui| {
            let note = Note { kind: Sort::Live, ..chat() };
            let face = Face::new(ui, &note, &ROW, 340.0, false);
            (face.buttons.len(), face.folds)
        });
        assert_eq!(count, (2, false));
    }

    #[test]
    fn a_row_shows_its_picture_even_when_closed() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(160, 90, image::Rgba([40, 160, 90, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let picture = super::super::art::Art::read(&png.into_inner()).unwrap();
        let (without, with) = in_ui(|ui| {
            let plain = Note { body: "Photo".into(), buttons: Vec::new(), ..chat() };
            let photo = Note { picture: Some(picture.clone()), ..plain.clone() };
            let a = Face::new(ui, &plain, &ROW, 340.0, false);
            let b = Face::new(ui, &photo, &ROW, 340.0, false);
            (a.height, (b.height, b.picture))
        });
        assert!(with.1.is_some());
        assert!(with.0 > without + 48.0, "{without} vs {with:?}");
    }
}
