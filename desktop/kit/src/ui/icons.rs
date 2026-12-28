//! The viewer's line icons, drawn from the same 24 × 24 SVG paths as the web page. Only what those paths use is
//! supported: M, L, H, V, A and Z, absolute or relative, plus rectangles and circles.

use egui::epaint::{CornerRadius, PathShape, PathStroke};
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

pub enum Part {
    Path(&'static str),
    Round { x: f32, y: f32, w: f32, h: f32, r: f32 },
    FilledRound { x: f32, y: f32, w: f32, h: f32, r: f32 },
    Circle { x: f32, y: f32, r: f32 },
}

/// An icon's parts, and the size of the square they are drawn in (the SVG's viewBox).
pub struct Icon(pub &'static [Part], pub f32);

impl Icon {
    pub fn view(&self) -> f32 {
        self.1
    }
}

use Part::*;

pub const SPEAKER: Icon = Icon(&[Path("M4 9.5h3.5L12 5.5v13l-4.5-4H4z"), Path("M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11")], 24.0);
pub const MUTED: Icon = Icon(&[Path("M4 9.5h3.5L12 5.5v13l-4.5-4H4z"), Path("M16 9.5l5 5M21 9.5l-5 5")], 24.0);
pub const POINTER: Icon = Icon(&[Path("M6 3.8l12.2 7.1-5.6 1.5 3.3 5.8-2.3 1.3-3.3-5.8L6.2 17.6z")], 24.0);
pub const PRESENT: Icon = Icon(&[
    Round { x: 2.5, y: 4.0, w: 12.0, h: 8.5, r: 1.5 },
    Path("M6 16h5"),
    Round { x: 16.0, y: 8.0, w: 5.5, h: 12.0, r: 1.5 },
    Path("M17.8 17.5h1.9"),
], 24.0);
pub const STATS: Icon = Icon(&[Path("M5 20v-8M12 20V4M19 20v-12")], 24.0);
pub const CAMERA: Icon = Icon(&[Path("M4 8.5h3.2L9 6h6l1.8 2.5H20V19H4z"), Circle { x: 12.0, y: 13.2, r: 3.3 }], 24.0);
pub const ON_TOP: Icon =
    Icon(&[Round { x: 3.0, y: 5.0, w: 18.0, h: 14.0, r: 2.0 }, FilledRound { x: 12.0, y: 12.0, w: 6.5, h: 4.5, r: 1.0 }], 24.0);
pub const FULLSCREEN: Icon = Icon(&[Path("M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5")], 24.0);
pub const EXIT_FULLSCREEN: Icon = Icon(&[Path("M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5")], 24.0);
pub const CLOSE: Icon = Icon(&[Path("M6 6l12 12M18 6L6 18")], 24.0);
pub const VOLUME_UP: Icon = Icon(&[Path("M3.5 9.5H7l4.5-4v13L7 14.5H3.5z"), Path("M15.5 12h5M18 9.5v5")], 24.0);
pub const VOLUME_DOWN: Icon = Icon(&[Path("M3.5 9.5H7l4.5-4v13L7 14.5H3.5z"), Path("M15.5 12h5")], 24.0);
pub const BACK: Icon = Icon(&[Path("M16 5.5v13L6.5 12z")], 24.0);
pub const HOME: Icon = Icon(&[Circle { x: 12.0, y: 12.0, r: 6.5 }], 24.0);
pub const RECENTS: Icon = Icon(&[Round { x: 6.0, y: 6.0, w: 12.0, h: 12.0, r: 2.5 }], 24.0);
pub const KEYBOARD: Icon = Icon(&[
    Round { x: 2.5, y: 6.0, w: 19.0, h: 12.0, r: 2.5 },
    Path("M6.5 10h.01M9.5 10h.01M12.5 10h.01M15.5 10h.01M18 10h.01M8 14h8"),
], 24.0);
pub const REFRESH: Icon = Icon(&[Path("M19.5 12a7.5 7.5 0 1 1-2.2-5.3"), Path("M19.5 4.5v4h-4")], 24.0);
pub const PHONE: Icon = Icon(&[Round { x: 7.0, y: 2.8, w: 10.0, h: 18.4, r: 2.4 }, Path("M10.8 18h2.4")], 24.0);
pub const DOWNLOAD: Icon = Icon(&[Path("M12 4.5v10M7.5 10.5l4.5 4.5 4.5-4.5"), Path("M5 19.5h14")], 24.0);
pub const PAUSE: Icon = Icon(&[Path("M8.5 5.5v13M15.5 5.5v13")], 24.0);
pub const NEXT: Icon = Icon(&[Path("M6 5.8v12.4l9-6.2z"), Path("M18.5 5.8v12.4")], 24.0);
pub const PREVIOUS: Icon = Icon(&[Path("M18 5.8v12.4l-9-6.2z"), Path("M5.5 5.8v12.4")], 24.0);
pub const FOLDER: Icon = Icon(&[Path("M3.5 18.5v-13h6l2 2.5h9v10.5z")], 24.0);
pub const FILE: Icon = Icon(&[Path("M6 3.5h8l4.5 4.5v12.5H6z"), Path("M13.5 3.8v4.7h4.7")], 24.0);
pub const PICTURE: Icon = Icon(&[
    Round { x: 3.0, y: 4.5, w: 18.0, h: 15.0, r: 2.4 },
    Circle { x: 8.5, y: 9.8, r: 1.6 },
    Path("M4 17.5l5-4.5 3.2 2.8 4.3-4.6 4 3.8"),
], 24.0);
pub const CHAT: Icon = Icon(&[Path("M4 5h16v11.5h-9L7 20v-3.5H4z"), Path("M8 9.3h8M8 12.4h5")], 24.0);
pub const CALL: Icon = Icon(&[Path("M8.6 4.2l2 4.2-2 2a11 11 0 0 0 5 5l2-2 4.2 2v3.4a1.6 1.6 0 0 1-1.7 1.6A15.6 15.6 0 0 1 3.6 5.9a1.6 1.6 0 0 1 1.6-1.7z")], 24.0);
pub const HANG_UP: Icon = Icon(&[Path("M3.2 14.6l.6-2.8a13.4 13.4 0 0 1 16.4 0l.6 2.8-3.9 1-1.6-2.6a10.6 10.6 0 0 0-6.6 0l-1.6 2.6z")], 24.0);
pub const MUSIC: Icon = Icon(&[Circle { x: 7.0, y: 17.5, r: 2.5 }, Circle { x: 17.0, y: 15.5, r: 2.5 }, Path("M9.5 17.5V6.5l10-2v11")], 24.0);
pub const SEND: Icon = Icon(&[Path("M4 11.6l16-7.1-6.2 15.5-2.8-6.2z"), Path("M11 13.8l4.2-4.4")], 24.0);
pub const RECORD: Icon = Icon(&[Circle { x: 12.0, y: 12.0, r: 8.5 }, FilledRound { x: 8.5, y: 8.5, w: 7.0, h: 7.0, r: 3.5 }], 24.0);
// The title bar's buttons, drawn in 16 units.
pub const WINDOW_MINIMIZE: Icon = Icon(&[Path("M3.5 8h9")], 16.0);
pub const WINDOW_MAXIMIZE: Icon = Icon(&[Round { x: 3.5, y: 3.5, w: 9.0, h: 9.0, r: 1.5 }], 16.0);
pub const WINDOW_RESTORE: Icon =
    Icon(&[Round { x: 3.5, y: 5.5, w: 7.0, h: 7.0, r: 1.3 }, Path("M5.5 3.5h5.5a1.5 1.5 0 0 1 1.5 1.5v5.5")], 16.0);
pub const WINDOW_CLOSE: Icon = Icon(&[Path("M4 4l8 8M12 4l-8 8")], 16.0);
pub const WINDOW_PIN: Icon = Icon(&[Path("M6 2.5h4l-.6 3.8 2.1 2.2H4.5l2.1-2.2z"), Path("M8 8.5v5")], 16.0);
pub const CHEVRON: Icon = Icon(&[Path("M9.5 6l6 6-6 6")], 24.0);
pub const CHEVRON_LEFT: Icon = Icon(&[Path("M14.5 6l-6 6 6 6")], 24.0);
pub const COPY: Icon = Icon(&[Round { x: 8.5, y: 8.5, w: 11.5, h: 11.5, r: 2.4 }, Path("M15.5 5.5v-.5a1.5 1.5 0 0 0-1.5-1.5H5.5A2 2 0 0 0 3.5 5.5V14a1.5 1.5 0 0 0 1.5 1.5h.5")], 24.0);
pub const SHARE: Icon = Icon(&[Path("M12 14.5V3.8M8 7.5l4-4 4 4"), Path("M7 11H5.5v9h13v-9H17")], 24.0);
pub const STOP: Icon = Icon(&[FilledRound { x: 6.5, y: 6.5, w: 11.0, h: 11.0, r: 2.4 }], 24.0);
pub const PLUS: Icon = Icon(&[Path("M12 5.5v13M5.5 12h13")], 24.0);
pub const ARROW_UP: Icon = Icon(&[Path("M12 19V5M6 11l6-6 6 6")], 24.0);
/// An exclamation mark.
pub const ALERT: Icon = Icon(&[Path("M12 5.5v8M12 18.4h.01")], 24.0);
pub const ARROW_BACK: Icon = Icon(&[Path("M19.5 12h-15M10.5 6l-6 6 6 6")], 24.0);
pub const CHECK: Icon = Icon(&[Path("M5.4 12.6l4.35 4.35 8.85-9.6")], 24.0);
pub const SETTINGS: Icon = Icon(&[Path("M4 7.5h9M19 7.5h1M4 16.5h3M13 16.5h7"), Circle { x: 16.0, y: 7.5, r: 2.5 }, Circle { x: 10.0, y: 16.5, r: 2.5 }], 24.0);
pub const BELL: Icon = Icon(&[Path("M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 2h-15z"), Path("M10 21h4")], 24.0);
pub const BELL_OFF: Icon = Icon(&[Path("M8 6.6a6 6 0 0 1 10 4.4v4M15.5 18.5h-11l1.5-2V11"), Path("M10 21h4"), Path("M4 4l16 16")], 24.0);
pub const APPS: Icon = Icon(&[
    Round { x: 4.5, y: 4.5, w: 6.0, h: 6.0, r: 1.8 },
    Round { x: 13.5, y: 4.5, w: 6.0, h: 6.0, r: 1.8 },
    Round { x: 4.5, y: 13.5, w: 6.0, h: 6.0, r: 1.8 },
    Round { x: 13.5, y: 13.5, w: 6.0, h: 6.0, r: 1.8 },
], 24.0);
pub const CLIPBOARD: Icon = Icon(&[Round { x: 5.5, y: 4.5, w: 13.0, h: 16.5, r: 2.2 }, Round { x: 9.0, y: 3.0, w: 6.0, h: 3.5, r: 1.2 }, Path("M9 12h6M9 15.5h4")], 24.0);
pub const SHIELD: Icon = Icon(&[Path("M12 3.5l7 2.8V12l-7 8.5L5 12V6.3z"), Path("M9.2 11.8l2 2 3.8-4")], 24.0);
pub const INFO: Icon = Icon(&[Circle { x: 12.0, y: 12.0, r: 8.5 }, Path("M12 11v5.2M12 7.9h.01")], 24.0);
pub const BATTERY: Icon = Icon(&[Round { x: 2.5, y: 7.0, w: 17.0, h: 10.0, r: 2.6 }, Path("M22 10.5v3M6.2 10.3v3.4M9.6 10.3v3.4M13 10.3v3.4")], 24.0);
pub const DESKTOP: Icon = Icon(&[Round { x: 3.0, y: 4.0, w: 18.0, h: 12.5, r: 2.2 }, Path("M8.5 20h7M12 16.5V20")], 24.0);
pub const RING: Icon = Icon(&[Round { x: 8.0, y: 3.5, w: 8.0, h: 15.0, r: 2.0 }, Path("M4.5 8.5v5M19.5 8.5v5M11 15.5h2")], 24.0);

pub const HOUSE: Icon = Icon(&[Path("M4.5 11.2L12 4.6l7.5 6.6V19.5h-5v-5.2h-5v5.2h-5z")], 24.0);
pub const PLAY: Icon = Icon(&[Path("M8.5 5.8l9.5 6.2-9.5 6.2z")], 24.0);
/// A circle, half of it full: dark and light.
pub const THEME: Icon = Icon(&[Circle { x: 12.0, y: 12.0, r: 8.0 }, Path("M12 4v16M13.4 4.2v15.6M14.8 4.6v14.8M16.2 5.4v13.2M17.6 6.6v10.8M19 8.4v7.2")], 24.0);
pub const MOON: Icon = Icon(&[Path("M19.2 14.4A7.6 7.6 0 1 1 9.6 4.8a6 6 0 0 0 9.6 9.6z")], 24.0);
pub const LINK: Icon = Icon(&[
    Path("M9.6 14.4l4.8-4.8"),
    Path("M11.2 7.4l1.7-1.7a3.8 3.8 0 0 1 5.4 5.4l-1.7 1.7"),
    Path("M12.8 16.6l-1.7 1.7a3.8 3.8 0 0 1-5.4-5.4l1.7-1.7"),
], 24.0);
pub const GLOBE: Icon = Icon(&[Circle { x: 12.0, y: 12.0, r: 8.5 }, Path("M3.5 12h17M12 3.5a13 13 0 0 1 0 17a13 13 0 0 1 0-17z")], 24.0);
pub const PHOTO: Icon = Icon(&[
    Round { x: 3.5, y: 4.5, w: 17.0, h: 15.0, r: 2.6 },
    Circle { x: 8.8, y: 9.6, r: 1.5 },
    Path("M4.2 17l4.6-4 3.2 2.6 3.6-3.4 4.3 4"),
], 24.0);
pub const TEXT: Icon = Icon(&[
    Path("M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M4 16v2.5A1.5 1.5 0 0 0 5.5 20H8M16 20h2.5a1.5 1.5 0 0 0 1.5-1.5V16"),
    Path("M7.5 9.5h9M7.5 12.5h9M7.5 15.5h5.5"),
], 24.0);

/// Draws `icon` into `rect` (a square) with lines `width` pixels thick.
pub fn paint(painter: &Painter, rect: Rect, icon: &Icon, color: Color32, width: f32) {
    let view = icon.view();
    let scale = rect.width().min(rect.height()) / view;
    let origin = rect.center() - vec2(view, view) * (scale / 2.0);
    let at = |x: f32, y: f32| origin + vec2(x, y) * scale;
    let stroke = Stroke::new(width, color);
    for part in icon.0 {
        match *part {
            Path(data) => {
                for (points, closed) in parse(data) {
                    let points: Vec<Pos2> = points.iter().map(|p| at(p.x, p.y)).collect();
                    stroke_path(painter, points, closed, stroke);
                }
            }
            Round { x, y, w, h, r } => {
                painter.rect_stroke(
                    Rect::from_min_size(at(x, y), vec2(w, h) * scale),
                    CornerRadius::same((r * scale).round() as u8),
                    stroke,
                    StrokeKind::Middle,
                );
            }
            FilledRound { x, y, w, h, r } => {
                painter.rect_filled(
                    Rect::from_min_size(at(x, y), vec2(w, h) * scale),
                    CornerRadius::same((r * scale).round() as u8),
                    color,
                );
            }
            Circle { x, y, r } => {
                painter.circle_stroke(at(x, y), r * scale, stroke);
            }
        }
    }
}

/// A polyline with round ends and joins, like `stroke-linecap: round`.
fn stroke_path(painter: &Painter, points: Vec<Pos2>, closed: bool, stroke: Stroke) {
    if points.is_empty() {
        return;
    }
    let radius = stroke.width / 2.0;
    for point in &points {
        painter.circle_filled(*point, radius, stroke.color);
    }
    if points.len() < 2 {
        return;
    }
    let shape = if closed {
        PathShape::closed_line(points, PathStroke::from(stroke))
    } else {
        PathShape::line(points, PathStroke::from(stroke))
    };
    painter.add(Shape::Path(shape));
}

/// Splits path data into subpaths of points, each with whether it closes.
fn parse(data: &str) -> Vec<(Vec<Pos2>, bool)> {
    let tokens = tokenize(data);
    let mut paths = Vec::new();
    let mut current: Vec<Pos2> = Vec::new();
    let mut position = pos2(0.0, 0.0);
    let mut start = position;
    let mut command = 'M';
    let mut index = 0;
    let number = |index: &mut usize| -> f32 {
        let value = match tokens.get(*index) {
            Some(Token::Number(value)) => *value,
            _ => 0.0,
        };
        *index += 1;
        value
    };
    while index < tokens.len() {
        if let Token::Command(letter) = tokens[index] {
            command = letter;
            index += 1;
            if letter == 'Z' || letter == 'z' {
                if !current.is_empty() {
                    paths.push((std::mem::take(&mut current), true));
                }
                position = start;
                continue;
            }
        }
        let relative = command.is_ascii_lowercase();
        let base = if relative { position } else { pos2(0.0, 0.0) };
        match command.to_ascii_uppercase() {
            'M' => {
                if current.len() > 1 {
                    paths.push((std::mem::take(&mut current), false));
                } else {
                    current.clear();
                }
                let (x, y) = (number(&mut index), number(&mut index));
                position = pos2(base.x + x, base.y + y);
                start = position;
                current.push(position);
                // Further pairs after a moveto are linetos.
                command = if relative { 'l' } else { 'L' };
            }
            'L' => {
                let (x, y) = (number(&mut index), number(&mut index));
                position = pos2(base.x + x, base.y + y);
                current.push(position);
            }
            'H' => {
                let x = number(&mut index);
                position = pos2(if relative { position.x + x } else { x }, position.y);
                current.push(position);
            }
            'V' => {
                let y = number(&mut index);
                position = pos2(position.x, if relative { position.y + y } else { y });
                current.push(position);
            }
            'A' => {
                let (rx, ry, rotation) = (number(&mut index), number(&mut index), number(&mut index));
                let (large, sweep) = (number(&mut index) != 0.0, number(&mut index) != 0.0);
                let (x, y) = (number(&mut index), number(&mut index));
                let end = pos2(base.x + x, base.y + y);
                arc(&mut current, position, end, rx, ry, rotation, large, sweep);
                position = end;
            }
            _ => index += 1,
        }
    }
    if current.len() > 1 || (current.len() == 1 && !paths.iter().any(|(p, _): &(Vec<Pos2>, bool)| p.is_empty())) {
        paths.push((current, false));
    }
    paths
}

enum Token {
    Command(char),
    Number(f32),
}

fn tokenize(data: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = data.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_alphabetic() {
            tokens.push(Token::Command(c));
            chars.next();
        } else if c == '-' || c == '.' || c.is_ascii_digit() {
            let mut text = String::new();
            let mut seen_dot = false;
            if c == '-' {
                text.push(c);
                chars.next();
            }
            while let Some(&d) = chars.peek() {
                if d.is_ascii_digit() {
                    text.push(d);
                } else if d == '.' && !seen_dot {
                    seen_dot = true;
                    text.push(d);
                } else {
                    break;
                }
                chars.next();
            }
            tokens.push(Token::Number(text.parse().unwrap_or(0.0)));
        } else {
            chars.next();
        }
    }
    tokens
}

/// Appends an elliptical arc as short segments (SVG's endpoint form, converted to a centre and angles).
#[allow(clippy::too_many_arguments)]
fn arc(points: &mut Vec<Pos2>, from: Pos2, to: Pos2, rx: f32, ry: f32, rotation: f32, large: bool, sweep: bool) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || from == to {
        points.push(to);
        return;
    }
    let phi = rotation.to_radians();
    let (sin, cos) = phi.sin_cos();
    let dx = (from.x - to.x) / 2.0;
    let dy = (from.y - to.y) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        rx *= lambda.sqrt();
        ry *= lambda.sqrt();
    }
    let numerator = (rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1).max(0.0);
    let denominator = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut factor = (numerator / denominator).sqrt();
    if large == sweep {
        factor = -factor;
    }
    let cx1 = factor * rx * y1 / ry;
    let cy1 = -factor * ry * x1 / rx;
    let cx = cos * cx1 - sin * cy1 + (from.x + to.x) / 2.0;
    let cy = sin * cx1 + cos * cy1 + (from.y + to.y) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let dot = ux * vx + uy * vy;
        let length = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let mut a = (dot / length).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let theta = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut delta = angle((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }
    let steps = ((delta.abs() / (std::f32::consts::PI / 18.0)).ceil() as usize).max(2);
    for step in 1..=steps {
        let t = theta + delta * step as f32 / steps as f32;
        let (s, c) = t.sin_cos();
        points.push(pos2(cx + cos * rx * c - sin * ry * s, cy + sin * rx * c + cos * ry * s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relative_lines_and_closes() {
        let paths = parse("M4 9.5h3.5L12 5.5v13l-4.5-4H4z");
        assert_eq!(paths.len(), 1);
        let (points, closed) = &paths[0];
        assert!(closed);
        assert_eq!(points[1], pos2(7.5, 9.5));
        assert_eq!(points[3], pos2(12.0, 18.5));
        assert_eq!(points[4], pos2(7.5, 14.5));
    }

    #[test]
    fn implicit_linetos_and_negative_numbers() {
        let paths = parse("M6 3.8l12.2 7.1-5.6 1.5");
        let (points, _) = &paths[0];
        assert_eq!(points.len(), 3);
        assert!((points[2].x - 12.6).abs() < 1e-4 && (points[2].y - 12.4).abs() < 1e-4);
    }

    #[test]
    fn arcs_end_where_asked() {
        let paths = parse("M15.5 9a4 4 0 0 1 0 6");
        let (points, _) = &paths[0];
        let last = *points.last().unwrap();
        assert!((last.x - 15.5).abs() < 1e-3 && (last.y - 15.0).abs() < 1e-3);
        // The radius-4 arc through both ends has its centre at x = 15.5 - √7 and bulges right to about 16.85.
        let right = points.iter().map(|p| p.x).fold(f32::MIN, f32::max);
        assert!((right - 16.85).abs() < 0.05, "{right}");
    }

    #[test]
    fn dots_survive() {
        let paths = parse("M6.5 10h.01M9.5 10h.01");
        assert_eq!(paths.len(), 2);
    }
}
