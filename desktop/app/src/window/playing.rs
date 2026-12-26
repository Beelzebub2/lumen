//! On a phone's page: who calls, and what plays there.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use egui::{pos2, vec2, Color32, CornerRadius, CursorIcon, Id, Rect, Role, Sense, TextureHandle, TextureOptions, Ui, WidgetInfo};
use lumen_link::message::{base64, Call, CallAction, CallState, MediaAction, Player};

use super::parts::{fill, length, line};
use super::Request;
use crate::sync::players::Heard;
use crate::ui::form::Card;
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look};

/// How many players a phone's card shows.
const MOST: usize = 3;

/// The covers that show, by phone and player.
#[derive(Default)]
pub struct Covers(HashMap<(String, String), (u64, Option<TextureHandle>)>);

impl Covers {
    fn get(&mut self, ui: &Ui, phone: &str, player: &Player) -> Option<TextureHandle> {
        let mut hasher = DefaultHasher::new();
        player.cover.hash(&mut hasher);
        let which = hasher.finish();
        let held = self.0.entry((phone.to_string(), player.id.clone())).or_default();
        if held.0 != which {
            let picture = player.cover.as_deref().and_then(base64::decode).and_then(|file| crate::sync::shelf::unpack(&file, 256));
            *held = (which, picture.map(|picture| ui.ctx().load_texture("cover", picture, TextureOptions::LINEAR)));
        }
        held.1.clone()
    }
}

pub fn call(ui: &mut Ui, card: &mut Card, phone: &str, call: &Call, requests: &mut Vec<Request>) {
    let who = call.name.clone().or_else(|| call.number.clone());
    let ringing = call.state == CallState::Ringing;
    let title = match (&who, ringing) {
        (Some(who), true) => format!("{who} calls"),
        (Some(who), false) => format!("On a call with {who}"),
        (None, true) => "Someone calls".into(),
        (None, false) => "On a call".into(),
    };
    let detail = match (&call.name, &call.number) {
        (Some(_), Some(number)) => format!("{number} · you talk on the phone"),
        _ => "You talk on the phone".into(),
    };
    let buttons: &[(&str, Kind, CallAction)] = if ringing {
        &[("Decline", Kind::Danger, CallAction::End), ("Silence", Kind::Ghost, CallAction::Silence), ("Answer", Kind::Primary, CallAction::Answer)]
    } else {
        &[("Hang up", Kind::Danger, CallAction::End)]
    };
    let widths: Vec<f32> = buttons.iter().map(|(label, kind, _)| widgets::button_width(ui, label, &Look::small(*kind))).collect();
    let all = widths.iter().sum::<f32>() + 8.0 * (widths.len() - 1) as f32;
    card.icon(&icons::CALL, true);
    // The buttons go below where there is no room beside.
    let below = ui.available_width() < 560.0 && ringing;
    let (title, detail, height) = card.texts(ui, &title, &detail, if below { 0.0 } else { all + 20.0 }, true);
    let rect = card.row(ui, (height + 28.0).max(64.0) + if below { 44.0 } else { 0.0 });
    let text = if below { Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - 44.0)) } else { rect };
    card.paint_texts(ui, text, title, detail, height);
    let y = if below { rect.max.y - 50.0 } else { rect.center().y - 18.0 };
    let mut x = if below { rect.min.x + 16.0 } else { rect.max.x - 16.0 - all };
    for ((label, kind, action), width) in buttons.iter().zip(widths) {
        let button = Rect::from_min_size(pos2(x, y), vec2(width, 36.0));
        if ui.push_id(("call", phone, label), |ui| widgets::button_in(ui, button, label, &Look::small(*kind), true)).inner.clicked() {
            requests.push(Request::Call(phone.to_string(), *action));
        }
        x += width + 8.0;
    }
}

pub fn players(ui: &mut Ui, card: &mut Card, phone: &str, heard: &Heard, covers: &mut Covers, requests: &mut Vec<Request>) {
    for player in heard.media.players.iter().take(MOST) {
        row(ui, card, phone, player, heard.position(player), covers, requests);
    }
}

fn row(ui: &mut Ui, card: &mut Card, phone: &str, player: &Player, position: Option<u64>, covers: &mut Covers, requests: &mut Vec<Request>) {
    let base = Id::unique(("player", phone, &player.id));
    let whole = player.length.filter(|length| *length > 0).zip(position);
    let rect = card.row(ui, if whole.is_some() { 86.0 } else { 68.0 });
    let top = Rect::from_min_size(rect.min, vec2(rect.width(), 68.0));
    let mut ask = |action, at| requests.push(Request::Media(phone.to_string(), player.id.clone(), action, at));

    let cover = Rect::from_min_size(pos2(rect.min.x + 16.0, top.center().y - 22.0), vec2(44.0, 44.0));
    match covers.get(ui, phone, player) {
        Some(texture) => fill(ui, cover, &texture, 9, Color32::WHITE),
        None => {
            ui.painter().rect_filled(cover, CornerRadius::same(9), raised());
            icons::paint(ui.painter(), cover.shrink(12.0), &icons::MUSIC, AMBER, 1.6);
        }
    }

    let play = if player.playing { (&icons::PAUSE, "Pause", MediaAction::Pause) } else { (&icons::PLAY, "Play", MediaAction::Play) };
    let buttons = [(&icons::NEXT, "Next", MediaAction::Next, player.next), (play.0, play.1, play.2, true), (&icons::PREVIOUS, "Previous", MediaAction::Previous, player.previous)];
    let mut right = rect.max.x - 12.0;
    for (index, (icon, label, action, shown)) in buttons.into_iter().enumerate() {
        if !shown {
            continue;
        }
        right -= 36.0;
        let look = IconLook { size: 36.0, icon: 20.0, radius: 11, stroke: 1.8, border: false, danger: false, on: false, dim: false };
        let hint = format!("{label}: {}", player.app);
        if widgets::icon_button(ui, base.with(index), Rect::from_min_size(pos2(right, top.center().y - 18.0), vec2(36.0, 36.0)), icon, look, &hint).clicked() {
            ask(action, None);
        }
        right -= 2.0;
    }

    let left = cover.max.x + 14.0;
    let title = if player.title.is_empty() { &player.app } else { &player.title };
    let below = match (player.artist.is_empty(), player.title.is_empty()) {
        (false, _) => format!("{} · {}", player.artist, player.app),
        (true, false) => player.app.clone(),
        (true, true) => String::new(),
    };
    let name = line(ui, title, theme::semibold(13.5), TEXT, right - 8.0 - left);
    let y = top.center().y - if below.is_empty() { name.size().y / 2.0 } else { 18.0 };
    ui.painter().galley(pos2(left, y), name, TEXT);
    let galley = line(ui, &below, theme::regular(12.5), MUTED, right - 8.0 - left);
    ui.painter().galley(pos2(left, top.center().y + 2.0), galley, MUTED);

    let Some((all, position)) = whole else { return };
    if player.playing {
        // The clock below goes on by itself.
        ui.ctx().request_repaint_after(Duration::from_millis(1000 - position % 1000));
    }
    let y = rect.max.y - 18.0;
    let text = |ui: &Ui, at: u64| ui.painter().layout_no_wrap(length(at), theme::regular(11.5), FAINT);
    let (now, end) = (text(ui, position), text(ui, all));
    let (start, stop) = (rect.min.x + 16.0 + now.size().x.max(26.0) + 10.0, rect.max.x - 18.0 - end.size().x - 10.0);
    let (now_at, end_at) = (pos2(rect.min.x + 16.0, y - now.size().y / 2.0), pos2(stop + 10.0, y - end.size().y / 2.0));
    ui.painter().galley(now_at, now, FAINT);
    ui.painter().galley(end_at, end, FAINT);
    let track = Rect::from_min_max(pos2(start, y - 2.0), pos2(stop, y + 2.0));
    let mut part = (position as f64 / all as f64).clamp(0.0, 1.0) as f32;
    if player.seek {
        let response = ui.interact(track.expand2(vec2(0.0, 7.0)), base.with("at"), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::labeled(Role::Slider, true, format!("{} of {}", length(position), length(all))));
        if let Some(pointer) = response.interact_pointer_pos().filter(|_| response.dragged() || response.is_pointer_button_down_on() || response.clicked() || response.drag_stopped()) {
            part = ((pointer.x - track.min.x) / track.width()).clamp(0.0, 1.0);
            ui.data_mut(|data| data.insert_temp(base.with("part"), part));
        }
        if response.clicked() || response.drag_stopped() {
            let part: f32 = ui.data(|data| data.get_temp(base.with("part"))).unwrap_or(part);
            ask(MediaAction::Seek, Some((f64::from(part) * all as f64) as u64));
        }
        if response.hovered() || response.dragged() {
            ui.painter().circle_filled(pos2(track.min.x + track.width() * part, y), 6.0, AMBER);
        }
    }
    ui.painter().rect_filled(track, CornerRadius::same(2), high());
    ui.painter().rect_filled(Rect::from_min_size(track.min, vec2(track.width() * part, track.height())), CornerRadius::same(2), AMBER);
}
