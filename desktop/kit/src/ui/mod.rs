//! Lumen's look and its building blocks, drawn with egui.

pub mod brand;
pub mod device;
pub mod form;
pub mod icons;
pub mod pulse;
#[cfg(any(windows, target_os = "linux"))]
pub mod shell;
pub mod sky;
pub mod theme;
pub mod update;
pub mod widgets;

/// How long ago `then` was, in words: "just now", "5 minutes ago", "yesterday", "3 days ago".
pub fn ago(now_ms: u64, then_ms: u64) -> String {
    if then_ms == 0 || then_ms > now_ms {
        return "just now".to_string();
    }
    let minutes = (now_ms - then_ms) / 60_000;
    let hours = minutes / 60;
    let days = hours / 24;
    match (minutes, hours, days) {
        (0, _, _) => "just now".to_string(),
        (1, _, _) => "a minute ago".to_string(),
        (minutes, 0, _) => format!("{minutes} minutes ago"),
        (_, 1, _) => "an hour ago".to_string(),
        (_, hours, 0) => format!("{hours} hours ago"),
        (_, _, 1) => "yesterday".to_string(),
        (_, _, days) if days < 60 => format!("{days} days ago"),
        (_, _, days) => format!("{} months ago", days / 30),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_reads_naturally() {
        let now = 100 * 86_400_000;
        assert_eq!(ago(now, now - 10_000), "just now");
        assert_eq!(ago(now, now - 60_000), "a minute ago");
        assert_eq!(ago(now, now - 5 * 60_000), "5 minutes ago");
        assert_eq!(ago(now, now - 3_600_000), "an hour ago");
        assert_eq!(ago(now, now - 5 * 3_600_000), "5 hours ago");
        assert_eq!(ago(now, now - 86_400_000), "yesterday");
        assert_eq!(ago(now, now - 3 * 86_400_000), "3 days ago");
        assert_eq!(ago(now, now - 90 * 86_400_000), "3 months ago");
        assert_eq!(ago(now, 0), "just now");
    }
}
