//! Controlling the phone from the PC, as in the browser viewer (app.js): the left button touches the picture,
//! right is Back, middle is Home, the mouse's own back button is Back too, the wheel scrolls what is under
//! the pointer, and while typing is on, what the keyboard produces goes to the phone's focused text box.

use std::time::{Duration, Instant};

use egui::{Event, ImeEvent, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};
use serde_json::{json, Value};

/// Wheel turns are gathered this long and sent as one scroll.
const WHEEL_EVERY: Duration = Duration::from_millis(50);
/// What a browser on Windows scrolls for one wheel notch, in pixels.
const NOTCH: f32 = 100.0;
/// The most typed text sent at once.
const LONGEST_TEXT: usize = 2000;

/// A message for the phone's control channel; `droppable` ones may be skipped when the link is slow.
#[derive(Debug, PartialEq)]
pub struct Outgoing {
    pub message: Value,
    pub droppable: bool,
}

impl Outgoing {
    fn keep(message: Value) -> Outgoing {
        Outgoing { message, droppable: false }
    }

    fn drop_if_slow(message: Value) -> Outgoing {
        Outgoing { message, droppable: true }
    }
}

pub fn key(key: &str) -> Outgoing {
    Outgoing::keep(json!({ "type": "key", "key": key }))
}

/// A key as it is pressed on a keyboard: with Shift it selects, with Ctrl it goes by words.
fn key_with(key: &str, modifiers: Modifiers) -> Outgoing {
    let mut message = json!({ "type": "key", "key": key });
    if modifiers.shift {
        message["shift"] = json!(true);
    }
    if modifiers.command {
        message["ctrl"] = json!(true);
    }
    Outgoing::keep(message)
}

#[derive(Default)]
pub struct Pointer {
    /// A touch is down on the phone.
    down: bool,
    /// Where the pointer last was on the picture, from 0 to 1 each way.
    last: Option<Pos2>,
    /// The pointer moved since the last frame's message.
    moved: bool,
    wheel: Wheel,
}

#[derive(Default)]
struct Wheel {
    dx: f32,
    dy: f32,
    at: Pos2,
    /// When the first turn of this batch came.
    since: Option<Instant>,
}

impl Pointer {
    /// Turns this frame's mouse events into messages; `picture` is where the phone's picture is drawn, and
    /// `over` says the pointer is on it rather than on a control drawn over it.
    pub fn events(&mut self, events: &[Event], hover: Option<Pos2>, over: bool, picture: Rect, now: Instant, out: &mut Vec<Outgoing>) {
        for event in events {
            match event {
                Event::PointerButton { pressed: true, .. } | Event::MouseWheel { .. } if !over => {}
                Event::PointerButton { pos, button, pressed: true, .. } if *button != PointerButton::Primary => {
                    if picture.contains(*pos) {
                        match button {
                            PointerButton::Middle => out.push(key("home")),
                            PointerButton::Secondary | PointerButton::Extra1 => out.push(key("back")),
                            _ => {}
                        }
                    }
                }
                Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, .. } => {
                    if self.down {
                        continue;
                    }
                    let Some(place) = place_of(*pos, picture, false) else { continue };
                    self.down = true;
                    self.last = Some(place);
                    self.moved = false;
                    out.push(Outgoing::keep(json!({ "type": "touch", "action": "down", "x": fine(place.x), "y": fine(place.y) })));
                }
                Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, .. } => {
                    if self.down {
                        let place = place_of(*pos, picture, true).or(self.last);
                        self.finish("up", place, out);
                    }
                }
                Event::PointerMoved(pos) if self.down => {
                    self.last = place_of(*pos, picture, true);
                    self.moved = true;
                }
                Event::WindowFocused(false) => self.release(out),
                Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.ctrl && !modifiers.command => {
                    let Some(place) = hover.and_then(|at| place_of(at, picture, false)) else { continue };
                    let scale = match unit {
                        MouseWheelUnit::Point => 1.0,
                        MouseWheelUnit::Line => NOTCH,
                        MouseWheelUnit::Page => picture.height(),
                    };
                    // egui moves content the way the wheel turns; the phone wants the way a browser scrolls.
                    let (mut dx, mut dy) = (-delta.x * scale, -delta.y * scale);
                    if modifiers.shift && dx == 0.0 {
                        (dx, dy) = (dy, 0.0);
                    }
                    let wheel = &mut self.wheel;
                    wheel.dx += dx / picture.width().max(1.0);
                    wheel.dy += dy / picture.height().max(1.0);
                    wheel.at = place;
                    wheel.since.get_or_insert(now);
                }
                _ => {}
            }
        }
        // One move per frame is all the phone can show.
        if self.down && self.moved {
            self.moved = false;
            if let Some(place) = self.last {
                out.push(Outgoing::drop_if_slow(json!({ "type": "touch", "action": "move", "x": fine(place.x), "y": fine(place.y) })));
            }
        }
        self.flush_wheel(now, out);
    }

    /// Sends the gathered wheel turns once they have waited long enough.
    pub fn flush_wheel(&mut self, now: Instant, out: &mut Vec<Outgoing>) {
        let wheel = &mut self.wheel;
        let Some(since) = wheel.since else { return };
        if now < since + WHEEL_EVERY {
            return;
        }
        if wheel.dx != 0.0 || wheel.dy != 0.0 {
            let limit = |value: f32| fine(value.clamp(-4.0, 4.0));
            out.push(Outgoing::drop_if_slow(json!({
                "type": "scroll",
                "x": fine(wheel.at.x),
                "y": fine(wheel.at.y),
                "dx": limit(wheel.dx),
                "dy": limit(wheel.dy),
            })));
        }
        *wheel = Wheel::default();
    }

    /// When the window should wake to send gathered wheel turns.
    pub fn deadline(&self) -> Option<Instant> {
        self.wheel.since.map(|since| since + WHEEL_EVERY)
    }

    /// Lifts a touch that is down, as when control stops or the window loses focus.
    pub fn release(&mut self, out: &mut Vec<Outgoing>) {
        if self.down {
            let last = self.last;
            self.finish("cancel", last, out);
        }
        self.wheel = Wheel::default();
    }

    pub fn is_down(&self) -> bool {
        self.down
    }

    fn finish(&mut self, action: &str, place: Option<Pos2>, out: &mut Vec<Outgoing>) {
        self.down = false;
        self.last = None;
        self.moved = false;
        let mut message = json!({ "type": "touch", "action": action });
        if let Some(place) = place {
            message["x"] = json!(fine(place.x));
            message["y"] = json!(fine(place.y));
        }
        out.push(Outgoing::keep(message));
    }
}

/// Turns what the keyboard produced this frame into text and keys for the phone. Returns `true` when Escape
/// asked to stop typing.
pub fn typing(events: &[Event], out: &mut Vec<Outgoing>) -> bool {
    let mut text = String::new();
    let flush = |text: &mut String, out: &mut Vec<Outgoing>| {
        if !text.is_empty() {
            let chunk: String = text.chars().take(LONGEST_TEXT).collect();
            out.push(Outgoing::keep(json!({ "type": "text", "text": chunk })));
            text.clear();
        }
    };
    for event in events {
        match event {
            Event::Text(typed) | Event::Paste(typed) | Event::Ime(ImeEvent::Commit(typed)) => text.push_str(typed),
            Event::Key { key: Key::Escape, pressed: true, .. } => {
                flush(&mut text, out);
                return true;
            }
            Event::Key { key: Key::Enter, pressed: true, modifiers, .. } => {
                if modifiers.shift {
                    text.push('\n');
                } else {
                    flush(&mut text, out);
                    out.push(key("enter"));
                }
            }
            Event::Copy => {
                flush(&mut text, out);
                out.push(key("copy"));
            }
            Event::Cut => {
                flush(&mut text, out);
                out.push(key("cut"));
            }
            Event::Key { key: Key::A, pressed: true, modifiers, .. } if modifiers.command && !modifiers.alt => {
                flush(&mut text, out);
                out.push(key("select_all"));
            }
            Event::Key { key: pressed_key, pressed: true, modifiers, .. } if !modifiers.alt => {
                let name = match pressed_key {
                    Key::Backspace => "backspace",
                    Key::Delete => "delete",
                    Key::ArrowLeft => "left",
                    Key::ArrowRight => "right",
                    Key::ArrowUp => "up",
                    Key::ArrowDown => "down",
                    Key::Home => "line_start",
                    Key::End => "line_end",
                    Key::Tab => "tab",
                    _ => continue,
                };
                flush(&mut text, out);
                out.push(key_with(name, *modifiers));
            }
            _ => {}
        }
    }
    flush(&mut text, out);
    false
}

/// A pointer's place on the picture, from 0 to 1 each way; off the picture it is `None`, unless `keep_on`
/// moves it to the nearest edge.
fn place_of(pos: Pos2, picture: Rect, keep_on: bool) -> Option<Pos2> {
    if picture.width() <= 0.0 || picture.height() <= 0.0 {
        return None;
    }
    let x = (pos.x - picture.min.x) / picture.width();
    let y = (pos.y - picture.min.y) / picture.height();
    if !keep_on && !(0.0..=1.0).contains(&x) || !keep_on && !(0.0..=1.0).contains(&y) {
        return None;
    }
    Some(Pos2::new(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
}

fn fine(value: f32) -> f64 {
    (f64::from(value) * 100_000.0).round() / 100_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Modifiers};

    fn picture() -> Rect {
        Rect::from_min_size(pos2(100.0, 50.0), vec2(400.0, 800.0))
    }

    fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
    }

    #[test]
    fn a_click_touches_where_it_lands() {
        let mut pointer = Pointer::default();
        let mut out = Vec::new();
        let now = Instant::now();
        pointer.events(&[button(pos2(300.0, 250.0), PointerButton::Primary, true)], None, true, picture(), now, &mut out);
        pointer.events(&[Event::PointerMoved(pos2(320.0, 260.0)), Event::PointerMoved(pos2(700.0, 260.0))], None, true, picture(), now, &mut out);
        pointer.events(&[button(pos2(700.0, 260.0), PointerButton::Primary, false)], None, true, picture(), now, &mut out);
        let messages: Vec<Value> = out.into_iter().map(|outgoing| outgoing.message).collect();
        assert_eq!(
            messages,
            vec![
                json!({ "type": "touch", "action": "down", "x": 0.5, "y": 0.25 }),
                // Off the right edge it stays on the edge, and only the frame's last move is sent.
                json!({ "type": "touch", "action": "move", "x": 1.0, "y": 0.2625 }),
                json!({ "type": "touch", "action": "up", "x": 1.0, "y": 0.2625 }),
            ]
        );
    }

    #[test]
    fn clicks_off_the_picture_do_nothing_but_other_buttons_are_keys() {
        let mut pointer = Pointer::default();
        let mut out = Vec::new();
        let now = Instant::now();
        pointer.events(&[button(pos2(50.0, 250.0), PointerButton::Primary, true)], None, true, picture(), now, &mut out);
        assert!(out.is_empty());
        pointer.events(
            &[
                button(pos2(300.0, 250.0), PointerButton::Secondary, true),
                button(pos2(300.0, 250.0), PointerButton::Middle, true),
                button(pos2(300.0, 250.0), PointerButton::Extra1, true),
            ],
            None,
            true,
            picture(),
            now,
            &mut out,
        );
        assert_eq!(out, vec![key("back"), key("home"), key("back")]);
    }

    #[test]
    fn presses_on_controls_over_the_picture_stay_there() {
        let mut pointer = Pointer::default();
        let mut out = Vec::new();
        pointer.events(&[button(pos2(300.0, 250.0), PointerButton::Primary, true)], None, false, picture(), Instant::now(), &mut out);
        assert!(out.is_empty() && !pointer.is_down());
    }

    #[test]
    fn losing_focus_cancels_a_touch() {
        let mut pointer = Pointer::default();
        let mut out = Vec::new();
        let now = Instant::now();
        pointer.events(&[button(pos2(300.0, 250.0), PointerButton::Primary, true), Event::WindowFocused(false)], None, true, picture(), now, &mut out);
        assert_eq!(out[1].message, json!({ "type": "touch", "action": "cancel", "x": 0.5, "y": 0.25 }));
        assert!(!pointer.is_down());
    }

    #[test]
    fn wheel_turns_are_gathered_and_scroll_the_way_a_browser_does() {
        let mut pointer = Pointer::default();
        let mut out = Vec::new();
        let now = Instant::now();
        let notch_down = Event::MouseWheel {
            unit: MouseWheelUnit::Line,
            delta: vec2(0.0, -1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        };
        pointer.events(&[notch_down.clone(), notch_down], Some(pos2(300.0, 450.0)), true, picture(), now, &mut out);
        assert!(out.is_empty());
        assert_eq!(pointer.deadline(), Some(now + WHEEL_EVERY));
        pointer.flush_wheel(now + WHEEL_EVERY, &mut out);
        assert_eq!(out[0].message, json!({ "type": "scroll", "x": 0.5, "y": 0.5, "dx": 0.0, "dy": 0.25 }));
        assert!(out[0].droppable);
        assert_eq!(pointer.deadline(), None);
    }

    #[test]
    fn editing_keys_go_with_what_is_held() {
        let press = |key: Key, modifiers: Modifiers| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        let mut out = Vec::new();
        let events = [
            Event::Text("ab".into()),
            press(Key::ArrowLeft, Modifiers::SHIFT),
            press(Key::ArrowLeft, ctrl | Modifiers::SHIFT),
            press(Key::Tab, Modifiers::NONE),
            press(Key::A, ctrl),
            Event::Copy,
            press(Key::A, Modifiers::NONE),
            press(Key::ArrowLeft, Modifiers::ALT),
        ];
        assert!(!typing(&events, &mut out));
        let messages: Vec<Value> = out.into_iter().map(|outgoing| outgoing.message).collect();
        assert_eq!(
            messages,
            vec![
                json!({ "type": "text", "text": "ab" }),
                json!({ "type": "key", "key": "left", "shift": true }),
                json!({ "type": "key", "key": "left", "shift": true, "ctrl": true }),
                json!({ "type": "key", "key": "tab" }),
                json!({ "type": "key", "key": "select_all" }),
                json!({ "type": "key", "key": "copy" }),
            ]
        );
    }

    #[test]
    fn typing_sends_text_and_keys_in_order() {
        let mut out = Vec::new();
        let enter = |shift| Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: if shift { Modifiers::SHIFT } else { Modifiers::NONE },
        };
        let backspace = Event::Key { key: Key::Backspace, physical_key: None, pressed: true, repeat: true, modifiers: Modifiers::NONE };
        let stop = typing(
            &[Event::Text("hé".into()), enter(true), Event::Text("x".into()), backspace, Event::Ime(ImeEvent::Commit("日本".into())), enter(false)],
            &mut out,
        );
        assert!(!stop);
        let messages: Vec<Value> = out.into_iter().map(|outgoing| outgoing.message).collect();
        assert_eq!(
            messages,
            vec![
                json!({ "type": "text", "text": "hé\nx" }),
                json!({ "type": "key", "key": "backspace" }),
                json!({ "type": "text", "text": "日本" }),
                json!({ "type": "key", "key": "enter" }),
            ]
        );
        let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        assert!(typing(&[escape], &mut Vec::new()));
    }
}
