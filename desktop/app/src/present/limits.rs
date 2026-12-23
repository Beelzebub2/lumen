//! How this PC's picture is sent, whatever encodes it.

/// The phone gets at most this much: what the browser viewer asked of its own encoder.
pub const BITRATE: u32 = 12_000_000;
pub const FPS: u32 = 60;
/// The largest picture sent, as the browser viewer captured.
const MOST: (u32, u32) = (2560, 1440);

/// The size pictures are encoded at: the captured size made to fit [`MOST`], with even sides.
pub fn encode_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (MOST.0 as f64 / width.max(1) as f64).min(MOST.1 as f64 / height.max(1) as f64).min(1.0);
    let even = |value: f64| ((value.round() as u32) & !1).max(2);
    (even(width as f64 * scale), even(height as f64 * scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_screens_shrink_to_fit_with_even_sides() {
        assert_eq!(encode_size(1920, 1080), (1920, 1080));
        assert_eq!(encode_size(3840, 2160), (2560, 1440));
        assert_eq!(encode_size(3440, 1440), (2560, 1072));
        assert_eq!(encode_size(1001, 777), (1000, 776));
    }
}
