//! Small decisions about what goes between the phone and its PCs, apart from Android so that they are tested.

use std::time::Duration;

use lumen_link::message::{Media, Player};

/// How far a song may be from where it should be before it counts as moved.
const DRIFT_MS: u64 = 1500;

/// Whether PCs have to hear of `now`, when they heard `before` that long ago. Some players say where they are every
/// second; a PC works that out by itself.
pub fn media_changed(before: Option<&Media>, now: &Media, since: Duration) -> bool {
    let Some(before) = before else { return !now.players.is_empty() };
    if before.players.len() != now.players.len() {
        return true;
    }
    before.players.iter().zip(&now.players).any(|(old, new)| {
        let still = Player { position: None, ..old.clone() } == Player { position: None, ..new.clone() };
        let went_on = if old.playing { since.as_millis() as u64 } else { 0 };
        let moved = match (old.position, new.position) {
            (Some(old), Some(new)) => (old + went_on).abs_diff(new) > DRIFT_MS,
            (old, new) => old.is_some() != new.is_some(),
        };
        !still || moved
    })
}

/// `number` as it may be called: digits, with a plus in front of an international one. `None` for anything else, such
/// as the codes with stars and hashes that change how the phone or its network works.
pub fn callable(number: &str) -> Option<String> {
    let kept: String = number.trim().chars().filter(|c| !matches!(c, ' ' | '-' | '(' | ')' | '.' | '/' | '\u{a0}')).collect();
    let digits = kept.strip_prefix('+').unwrap_or(&kept);
    let good = (2..=20).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit());
    good.then_some(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_that_goes_on_is_no_news() {
        let song = |position, playing| Media { players: vec![Player { id: "a".into(), title: "Song".into(), position: Some(position), playing, ..Player::default() }] };
        let second = Duration::from_secs(1);
        assert!(!media_changed(Some(&song(5_000, true)), &song(6_100, true), second));
        assert!(media_changed(Some(&song(5_000, true)), &song(60_000, true), second), "skipped ahead");
        assert!(media_changed(Some(&song(5_000, true)), &song(6_000, false), second), "paused");
        assert!(!media_changed(Some(&song(5_000, false)), &song(5_000, false), second * 60));
        assert!(media_changed(Some(&song(5_000, true)), &Media::default(), second));
        assert!(!media_changed(None, &Media::default(), second));
        assert!(media_changed(None, &song(0, false), second));
    }

    #[test]
    fn only_numbers_are_called() {
        assert_eq!(callable(" +351 912 345-678 "), Some("+351912345678".into()));
        assert_eq!(callable("112"), Some("112".into()));
        for number in ["", "*#06#", "*21*123#", "PARCELS", "+", "1", "12;34", "tel:123", "9+1", "123456789012345678901"] {
            assert_eq!(callable(number), None, "{number}");
        }
    }
}
