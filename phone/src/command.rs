//! What a PC watching the phone asks it to do: JSON text messages on the "control" data channel, which only viewers
//! past the PIN (or saved ones) have.
//!
//! - viewer to phone: `touch {action: down|move|up|cancel, x, y}`, `scroll {x, y, dx, dy}`, `key {key, shift, ctrl}`,
//!   `text {text}`
//! - phone to viewer: `control {state: on|off|setup}` when the channel opens and on every change,
//!   `notice {code: no_field|password}` when typing has nowhere to go
//!
//! Places are 0 to 1 across and down the picture.

use serde_json::Value;

/// Longer messages are ignored.
const MAX_MESSAGE_CHARS: usize = 16_384;
const MAX_TEXT_CHARS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    Down = 0,
    Move = 1,
    Up = 2,
    Cancel = 3,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Touch { action: Touch, x: f64, y: f64 },
    /// `dx` and `dy` are how far the content should move, as parts of the picture's width and height.
    Scroll { x: f64, y: f64, dx: f64, dy: f64 },
    /// A key, and whether Shift (which selects) and Ctrl (which goes by words) are held with it.
    Key { key: &'static str, shift: bool, ctrl: bool },
    Text(String),
}

/// The keys a viewer may press; ControlService.java knows the names.
const KEYS: [&str; 22] = [
    "back", "home", "recents", "notifications", "quick_settings", "lock", "volume_up", "volume_down", "volume_mute", "backspace", "enter",
    // The rest of a keyboard, for the text box that has focus.
    "left", "right", "up", "down", "line_start", "line_end", "delete", "tab", "select_all", "copy", "cut",
];

/// Reads a viewer's message; None for anything the phone does not do.
pub fn parse(text: &str) -> Option<Command> {
    if text.len() > MAX_MESSAGE_CHARS {
        return None;
    }
    let message: Value = serde_json::from_str(text).ok()?;
    let number = |name: &str| message[name].as_f64().filter(|value| value.is_finite());
    match message["type"].as_str()? {
        "touch" => {
            let action = match message["action"].as_str()? {
                "down" => Touch::Down,
                "move" => Touch::Move,
                "up" => Touch::Up,
                "cancel" => Touch::Cancel,
                _ => return None,
            };
            // A finger can be lifted without saying where: it lifts where it is.
            let lift = matches!(action, Touch::Up | Touch::Cancel);
            let place = |name: &str| number(name).or(lift.then_some(f64::NAN));
            Some(Command::Touch { action, x: place("x")?, y: place("y")? })
        }
        "scroll" => Some(Command::Scroll { x: number("x")?, y: number("y")?, dx: number("dx").unwrap_or(0.0), dy: number("dy").unwrap_or(0.0) }),
        "key" => {
            let name = message["key"].as_str()?;
            let held = |name: &str| message[name].as_bool().unwrap_or(false);
            KEYS.into_iter().find(|key| *key == name).map(|key| Command::Key { key, shift: held("shift"), ctrl: held("ctrl") })
        }
        "text" => Some(typeable(message["text"].as_str()?, MAX_TEXT_CHARS)).filter(|text| !text.is_empty()).map(Command::Text),
        _ => None,
    }
}

/// Keeps what a person can type, at most `limit` characters: no control characters except new lines and tabs. A
/// pasted Windows line end becomes a plain new line.
fn typeable(text: &str, limit: usize) -> String {
    text.chars().filter(|char| matches!(char, '\n' | '\t') || !char.is_control()).take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_touches_and_scrolls() {
        assert_eq!(parse(r#"{"type":"touch","action":"down","x":0.5,"y":0.25}"#), Some(Command::Touch { action: Touch::Down, x: 0.5, y: 0.25 }));
        assert_eq!(parse(r#"{"type":"scroll","x":0.5,"y":0.5,"dy":0.1}"#), Some(Command::Scroll { x: 0.5, y: 0.5, dx: 0.0, dy: 0.1 }));
        // A press needs a place; a lift does not.
        assert_eq!(parse(r#"{"type":"touch","action":"down","x":0.5}"#), None);
        assert!(matches!(parse(r#"{"type":"touch","action":"cancel"}"#), Some(Command::Touch { action: Touch::Cancel, .. })));
        assert_eq!(parse(r#"{"type":"touch","action":"hover","x":0,"y":0}"#), None);
    }

    #[test]
    fn reads_keys_and_text() {
        assert_eq!(parse(r#"{"type":"key","key":"home"}"#), Some(Command::Key { key: "home", shift: false, ctrl: false }));
        assert_eq!(parse(r#"{"type":"key","key":"left","shift":true,"ctrl":true}"#), Some(Command::Key { key: "left", shift: true, ctrl: true }));
        assert_eq!(parse(r#"{"type":"key","key":"power_off"}"#), None);
        assert_eq!(parse(r#"{"type":"text","text":"line one\r\nline two\tend\u0007"}"#), Some(Command::Text("line one\nline two\tend".into())));
        assert_eq!(parse(r#"{"type":"text","text":"\u0007"}"#), None);
        assert_eq!(typeable("ab😀c", 3), "ab😀");
    }

    #[test]
    fn ignores_what_it_does_not_know() {
        for text in ["", "hello", "[]", "{}", r#"{"type":"shell","run":"rm"}"#, r#"{"type":7}"#] {
            assert_eq!(parse(text), None, "{text}");
        }
        let long = format!(r#"{{"type":"text","text":"{}"}}"#, "a".repeat(MAX_MESSAGE_CHARS));
        assert_eq!(parse(&long), None);
    }
}
