//! The capture size: the screen's shape, its shorter side capped by the chosen resolution, shrunk in small steps
//! until the encoder says it can take it.

const MIN_SIDE: u32 = 160;
const SHRINK_STEP: f64 = 0.92;

pub fn target(width: u32, height: u32, short_side_cap: Option<u32>, align: (u32, u32), takes: impl Fn(u32, u32) -> bool) -> (u32, u32) {
    let (width_align, height_align) = (align.0.max(2), align.1.max(2));
    let short = width.min(height);
    let mut scale = match short_side_cap {
        Some(cap) if short > cap => cap as f64 / short as f64,
        _ => 1.0,
    };
    let scaled = |scale: f64| {
        (align_down((width as f64 * scale).round() as u32, width_align), align_down((height as f64 * scale).round() as u32, height_align))
    };
    let capped = scaled(scale);
    let mut candidate = capped;
    while candidate.0 >= MIN_SIDE && candidate.1 >= MIN_SIDE {
        if takes(candidate.0, candidate.1) {
            return candidate;
        }
        scale *= SHRINK_STEP;
        candidate = scaled(scale);
    }
    // Nothing was reported as taken: keep the capped size and let the encoder decide.
    capped
}

fn align_down(value: u32, alignment: u32) -> u32 {
    alignment.max(value - value % alignment)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_native_size_when_allowed() {
        assert_eq!(target(1080, 2220, None, (2, 2), |_, _| true), (1080, 2220));
    }

    #[test]
    fn caps_the_shorter_side_and_keeps_the_shape() {
        assert_eq!(target(1080, 2340, Some(720), (2, 2), |_, _| true), (720, 1560));
        assert_eq!(target(2340, 1080, Some(720), (16, 16), |_, _| true), (1552, 720));
    }

    #[test]
    fn shrinks_until_the_encoder_takes_it() {
        let (width, height) = target(1440, 3088, None, (2, 2), |w, h| w * h <= 1920 * 1088);
        assert!(width * height <= 1920 * 1088);
        assert!(width >= 900);
    }
}
