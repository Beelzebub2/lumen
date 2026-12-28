//! How looking for a newer PhoneDeskSync goes, shown the same way on the PC and on the phone: PhoneDeskSync's icon makes room for a
//! ring, a light goes around it while PhoneDeskSync looks, the ring fills as the download does, and it closes on how that
//! ended, which stays as a small badge.
//!
//! [`Flow`] keeps what is shown apart from what is: a check that GitHub answers at once still takes its light all the
//! way around, and a download reads 100% before it is ready. Everything that moves follows from the time since a stage
//! began and from how things looked just then, so a stage may start in the middle of the one before.

use std::f32::consts::TAU;
use std::sync::Arc;

use egui::accesskit::Live;
use egui::text::{LayoutJob, TextFormat};
use egui::{vec2, Color32, Context, Galley, Id, Mesh, Painter, Pos2, Rect, Role, Sense, Stroke, Ui, WidgetInfo};

use super::theme::{self, *};
use super::widgets::{glass, glow_mesh, mix};
use super::{brand, icons, pulse, widgets};

/// Seconds the light takes to go around once.
const LAP: f64 = 1.1;
/// Looking is shown at least this long. An answer that comes at once would only flash by.
const LOOK_FOR: f64 = 1.0;
/// Seconds until the ring has closed on a result. Its badge comes a little before that.
const CLOSE: f32 = 0.5;
const BADGE_AT: f32 = 0.36;
/// When the closed ring goes, and PhoneDeskSync's icon grows back over its place.
const OPEN_AT: f32 = 1.05;
/// Seconds until a result has come to rest.
const RESULT: f32 = 1.8;
/// The icon's size while the ring is around it.
const INSIDE: f32 = 0.6;

/// What goes on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Stage {
    /// Nothing to tell.
    #[default]
    Rest,
    Looking,
    /// The newer version comes, this much of it so far, from 0 to 1.
    Getting(f32),
    /// The system installs it, which doesn't say how far it is.
    Installing,
    /// There is nothing newer.
    Current,
    /// There is a newer version to install.
    Ready,
    Failed,
}

impl Stage {
    fn is_busy(self) -> bool {
        matches!(self, Stage::Looking | Stage::Getting(_) | Stage::Installing)
    }

    fn is_result(self) -> bool {
        matches!(self, Stage::Current | Stage::Ready | Stage::Failed)
    }

    fn is_like(self, other: Stage) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

/// What an app knows about updates, in its own words.
pub trait State: Clone + Default {
    fn stage(&self) -> Stage;
}

/// How everything looks at one time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Pose {
    /// Where the light is, in turns clockwise from the top. It never goes back.
    head: f32,
    /// How much of the ring is lit behind it.
    length: f32,
    /// How strong the lit part is at its far end: 0 for a tail that fades away.
    tail: f32,
    /// How much brighter the ring is at the light.
    tip: f32,
    /// How strong the ring is as a whole.
    ring: f32,
    /// How far the icon has made room for the ring.
    room: f32,
    /// How large the badge is.
    badge: f32,
    /// How red the ring is.
    red: f32,
    /// How strong the button beside it is.
    button: f32,
}

/// The stage that is shown, since when, and how things looked as it began.
#[derive(Clone, Copy, Debug, Default)]
struct Motion {
    stage: Stage,
    before: Stage,
    since: f64,
    from: Pose,
    /// How much of the download the ring shows; it follows the real one smoothly.
    got: f32,
    /// The system wants no animations.
    still: bool,
}

/// From 0 at `start` to 1 after `length` seconds more.
fn over(time: f32, start: f32, length: f32) -> f32 {
    ((time - start) / length).clamp(0.0, 1.0)
}

fn between(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

impl Motion {
    /// Seconds since the stage began. Long ago without animations: everything is where it comes to rest.
    fn age(&self, time: f64) -> f32 {
        if self.still { 1000.0 } else { (time - self.since).max(0.0) as f32 }
    }

    fn pose(&self, time: f64) -> Pose {
        let (from, age) = (self.from, self.age(time));
        // The light's way: quick at the start of a lap and slow at its end. Its tail stretches as it hurries.
        let around = if self.still { 0.3 } else { (time - self.since).max(0.0) / LAP };
        let hurry = (around as f32 * TAU).sin();
        let lap = || {
            let taken = theme::ease_out(over(age, 0.0, 0.45));
            Pose {
                head: from.head + around as f32 + 0.07 * hurry,
                length: between(from.length, 0.36 + 0.12 * hurry, taken),
                tail: between(from.tail, 0.0, taken),
                tip: between(from.tip, 1.0, taken),
                ring: between(from.ring, 1.0, over(age, 0.0, 0.25)),
                room: between(from.room, 1.0, theme::ease_out(over(age, 0.0, 0.4))),
                badge: between(from.badge, 0.0, theme::ease_out(over(age, 0.0, 0.16))),
                red: between(from.red, 0.0, over(age, 0.0, 0.25)),
                button: between(from.button, 0.0, over(age, 0.0, 0.12)),
            }
        };
        match self.stage {
            Stage::Looking | Stage::Installing => lap(),
            Stage::Getting(_) => {
                // The light goes on to the top and fills the ring from there.
                let start = from.head.ceil();
                let way = theme::ease_out(over(age, 0.0, 0.5 + 0.4 * (start - from.head)));
                let head = between(from.head, start + self.got, way);
                let end = between(from.head - from.length, start, way);
                Pose { head, length: (head - end).clamp(0.0, 1.0), tail: between(from.tail, 1.0, way), ..lap() }
            }
            Stage::Current | Stage::Ready | Stage::Failed => {
                let closed = theme::ease_out(over(age, 0.0, CLOSE));
                let gone = over(age, OPEN_AT, 0.4);
                Pose {
                    head: from.head + (1.0 - from.length) * closed,
                    length: between(from.length, 1.0, closed),
                    tail: between(from.tail, 1.0, closed),
                    tip: between(from.tip, 0.0, closed),
                    ring: between(from.ring, 1.0, over(age, 0.0, 0.2)) * (1.0 - gone),
                    room: between(from.room, 1.0, theme::ease_out(over(age, 0.0, 0.4))) * (1.0 - theme::spring(over(age, OPEN_AT, 0.55))),
                    // What was there goes first.
                    badge: from.badge * (1.0 - over(age, 0.0, 0.16)) + theme::spring(over(age, BADGE_AT, 0.5)),
                    red: between(from.red, if self.stage == Stage::Failed { 1.0 } else { 0.0 }, over(age, 0.0, 0.35)),
                    button: between(from.button, 1.0, over(age, 0.25, 0.25)),
                }
            }
            Stage::Rest => {
                let gone = theme::ease_out(over(age, 0.0, 0.3));
                Pose { ring: from.ring * (1.0 - gone), room: from.room * (1.0 - gone), badge: from.badge * (1.0 - gone), button: between(from.button, 1.0, gone), ..from }
            }
        }
    }

    /// The badge at a time: the last stage's until this one's comes.
    fn badge(&self, time: f64) -> Stage {
        if self.stage.is_result() && self.age(time) >= BADGE_AT { self.stage } else { self.before }
    }

    /// Another stage begins.
    fn turn(&mut self, stage: Stage, time: f64) {
        let mut from = self.pose(time);
        if from.ring <= 0.0 {
            // Out of sight: the next light starts at the top.
            (from.head, from.length, from.tail) = (0.0, 0.0, 0.0);
        }
        from.head -= from.head.floor();
        // What it was stays, for the words about it that are on their way out.
        let got = if matches!(stage, Stage::Getting(_)) { 0.0 } else { self.got };
        *self = Motion { stage, before: self.badge(time), since: time, from, got, still: self.still };
    }

    /// Whether something still moves that needs the interface to run: all but a light that goes around.
    fn moves(&self, time: f64) -> bool {
        let end = if self.stage.is_result() { RESULT } else { 1.0 };
        !self.still && self.age(time) < end
    }

    /// The ring and the light on it, for a mark as wide as `size`: always as many triangles.
    fn light(&self, time: f64, center: Pos2, size: f32) -> Mesh {
        let pose = self.pose(time);
        let (radius, width) = ring(size);
        let color = mix(AMBER, DANGER, pose.red);
        let mut mesh = Mesh::default();
        // What it shines on.
        let breath = if self.still { 0.5 } else { pulse::wave(time, 2.2 * LAP) };
        glow_mesh(&mut mesh, center, size * 0.95, color.gamma_multiply((0.12 + 0.08 * breath) * pose.ring));
        arc_mesh(&mut mesh, center, radius, width, 0.0, 1.0, |_| glass(0.09 * pose.ring));
        // While the ring fills, a gleam runs along to where it goes on, so it lives also when nothing comes for a while.
        let gleam = (matches!(self.stage, Stage::Getting(_)) && !self.still).then(|| ((time - self.since) % 1.7 / 1.7) as f32 * 1.6 - 0.3);
        let warm = mix(AMBER, TEXT, 0.6);
        arc_mesh(&mut mesh, center, radius, width, pose.head - pose.length, pose.length, |along| {
            let strength = between(pose.tail, 1.0, along.powf(1.5)) * pose.ring;
            let near = (1.0 - (1.0 - along) * pose.length * TAU * radius / (4.0 * width)).clamp(0.0, 1.0) * pose.tip;
            let gleams = gleam.map_or(0.0, |at| (1.0 - ((along - at) / 0.22).abs()).max(0.0));
            mix(color, warm, near.max(0.5 * gleams)).gamma_multiply(strength)
        });
        let at = center + radius * turned(pose.head);
        glow_mesh(&mut mesh, at, width * 3.2, color.gamma_multiply(0.5 * pose.tip * pose.ring));
        mesh
    }

    /// PhoneDeskSync's icon in `rect` with the ring around it and the badge at its corner. `ground` is what it stands on.
    fn paint(&self, ui: &Ui, rect: Rect, ground: Color32, time: f64) {
        let pose = self.pose(time);
        let age = self.age(time);
        let size = rect.width();
        let mut center = rect.center();
        if self.stage == Stage::Failed {
            // It shakes its head.
            let t = over(age, BADGE_AT, 0.45);
            center.x += (t * TAU * 2.5).sin() * (1.0 - t) * (1.0 - t) * size * 0.07;
        }
        if pose.ring > 0.0 {
            let motion = *self;
            let around = Rect::from_center_size(center, vec2(2.0, 2.0) * size);
            if self.still {
                ui.painter().with_clip_rect(around).add(motion.light(time, center, size));
            } else {
                pulse::mesh(ui, around, pulse::SMOOTH, move |time| motion.light(time, center, size));
            }
        }
        brand::brand_mark(ui, Rect::from_center_size(center, vec2(size, size) * between(1.0, INSIDE, pose.room)));
        let (radius, width) = ring(size);
        if matches!(self.stage, Stage::Current | Stage::Ready) {
            // The closed ring sends out a wave.
            let t = over(age, CLOSE - 0.1, 0.75);
            if t > 0.0 && t < 1.0 {
                let wave = theme::ease_out(t);
                let mut mesh = Mesh::default();
                let color = AMBER.gamma_multiply(0.55 * (1.0 - t) * (1.0 - t));
                arc_mesh(&mut mesh, center, radius + size * 0.3 * wave, width * (1.0 - 0.7 * wave), 0.0, 1.0, |_| color);
                ui.painter().add(mesh);
            }
        }
        self.paint_badge(ui, center, size, pose.badge, ground, time);
    }

    fn paint_badge(&self, ui: &Ui, center: Pos2, size: f32, scale: f32, ground: Color32, time: f64) {
        let badge = self.badge(time);
        if scale <= 0.01 || !badge.is_result() {
            return;
        }
        let at = center + vec2(1.0, 1.0) * size * 0.39;
        let radius = (4.0 + 0.115 * size) * scale;
        let (fill, ink) = if badge == Stage::Failed { (DANGER, ON_DANGER) } else { (AMBER, ON_AMBER) };
        let painter = ui.painter();
        painter.circle_filled(at, radius + (1.0 + 0.03 * size) * scale.min(1.0), ground);
        painter.circle_filled(at, radius, fill);
        let icon = Rect::from_center_size(at, vec2(1.0, 1.0) * radius * 1.5);
        let line = radius * 0.21;
        match badge {
            Stage::Current => {
                let drawn = if self.stage == badge { over(self.age(time), BADGE_AT + 0.12, 0.3) } else { 1.0 };
                widgets::tick(painter, icon, theme::ease_out(drawn), Stroke::new(line, ink));
            }
            Stage::Ready => icons::paint(painter, icon, &icons::ARROW_UP, ink, line),
            _ => icons::paint(painter, icon, &icons::ALERT, ink, line * 1.1),
        }
    }
}

/// The radius and the width of the ring around a mark as wide as `size`.
fn ring(size: f32) -> (f32, f32) {
    let width = (0.055 * size).max(2.6);
    ((size - width) / 2.0, width)
}

/// Which way a place on a circle is, in turns clockwise from the top.
fn turned(turns: f32) -> egui::Vec2 {
    let (sin, cos) = (turns * TAU).sin_cos();
    vec2(sin, -cos)
}

/// Adds a part of a circle with round ends, `length` turns long from `start`, in the colours `color` gives along it
/// from 0 to 1. Always as many triangles.
fn arc_mesh(mesh: &mut Mesh, center: Pos2, radius: f32, width: f32, start: f32, length: f32, color: impl Fn(f32) -> Color32) {
    const STEPS: u32 = 96;
    const ROUND: u32 = 8;
    /// How far its edges are smoothed.
    const SOFT: f32 = 0.55;
    let half = (width / 2.0 - SOFT / 2.0).max(0.0);
    let first = mesh.vertices.len() as u32;
    for step in 0..=STEPS {
        let along = step as f32 / STEPS as f32;
        let out = turned(start + length * along);
        let shade = color(along);
        for (away, shade) in [(-half - SOFT, Color32::TRANSPARENT), (-half, shade), (half, shade), (half + SOFT, Color32::TRANSPARENT)] {
            mesh.colored_vertex(center + out * (radius + away), shade);
        }
        if step > 0 {
            let (last, here) = (first + (step - 1) * 4, first + step * 4);
            for side in 0..3 {
                mesh.add_triangle(last + side, last + side + 1, here + side);
                mesh.add_triangle(last + side + 1, here + side + 1, here + side);
            }
        }
    }
    // A closed circle has no ends.
    let ends = ((1.0 - length) * 40.0).clamp(0.0, 1.0);
    for (along, back) in [(0.0, -1.0), (1.0, 1.0)] {
        let out = turned(start + length * along);
        let ahead = vec2(-out.y, out.x) * back;
        let at = center + out * radius;
        let shade = color(along).gamma_multiply(ends);
        let middle = mesh.vertices.len() as u32;
        mesh.colored_vertex(at, shade);
        for step in 0..=ROUND {
            let (sin, cos) = (step as f32 / ROUND as f32 * TAU / 2.0).sin_cos();
            let way = out * cos + ahead * sin;
            mesh.colored_vertex(at + way * half, shade);
            mesh.colored_vertex(at + way * (half + SOFT), Color32::TRANSPARENT);
            if step > 0 {
                let here = middle + 1 + step * 2;
                mesh.add_triangle(middle, here - 2, here);
                mesh.add_triangle(here - 2, here - 1, here);
                mesh.add_triangle(here - 1, here + 1, here);
            }
        }
    }
}

/// Adds a percentage to `job` whose digits all take about as much room, so that what is beside it holds still while it
/// counts.
pub fn percentage(painter: &Painter, job: &mut LayoutJob, percent: u8, format: &TextFormat) {
    let width = |digit: char| painter.fonts_mut(|fonts| fonts.glyph_width(&format.font_id, digit));
    let widest = ('0'..='9').map(width).fold(0.0, f32::max);
    // A narrow digit stands in the middle of its room, but the first one starts where the text does.
    let mut after = 0.0;
    for (index, digit) in percent.to_string().chars().enumerate() {
        let spare = (widest - width(digit)) / 2.0;
        job.append(digit.encode_utf8(&mut [0; 4]), after + if index == 0 { 0.0 } else { spare }, format.clone());
        after = spare;
    }
    job.append("%", after, format.clone());
}

/// What a window shows of an app's updates, on its way from one state to the next.
#[derive(Default)]
pub struct Flow<S> {
    shown: S,
    before: S,
    /// The last one in which nothing was under way.
    rested: S,
    motion: Motion,
    /// When it was last followed, on egui's clock; `None` until it has a state at all.
    now: Option<f64>,
}

impl<S: State> Flow<S> {
    /// Takes in how things are. Called once in every frame, also while nothing of it is in sight.
    pub fn follow(&mut self, ctx: &Context, state: &S) {
        let time = ctx.input(|input| input.time);
        if let Some(wait) = self.step(time, state, theme::motion(1.0) == 0.0) {
            ctx.request_repaint_after_secs(wait);
        }
    }

    /// Moves on to `time`. Returns in how many seconds the next step should come, if one should.
    fn step(&mut self, time: f64, state: &S, still: bool) -> Option<f32> {
        self.motion.still = still;
        let Some(last) = self.now.replace(time) else {
            // What was so before the window opened is no news.
            (self.shown, self.motion.stage, self.motion.since) = (state.clone(), state.stage(), time - 3600.0);
            self.rested = state.clone();
            self.motion.from.button = 1.0;
            if let Stage::Getting(got) = state.stage() {
                self.motion.got = got;
            }
            return None;
        };
        let to = state.stage();
        let mut wait = 0.0;
        if to.is_like(self.motion.stage) {
            self.shown = state.clone();
            self.motion.stage = to;
        } else {
            wait = match self.motion.stage {
                _ if still => 0.0,
                Stage::Looking => self.motion.since + LOOK_FOR - time,
                Stage::Getting(_) if matches!(to, Stage::Ready | Stage::Installing) && self.motion.got < 1.0 => 0.001,
                _ => 0.0,
            };
            if wait <= 0.0 {
                self.before = std::mem::replace(&mut self.shown, state.clone());
                self.motion.turn(to, time);
            }
        }
        if !self.is_busy() {
            self.rested = self.shown.clone();
        }
        let mut moves = self.motion.moves(time);
        if let Stage::Getting(got) = self.motion.stage {
            let goal = if wait > 0.0 { 1.0 } else { got.clamp(0.0, 1.0) };
            let passed = (time - last).clamp(0.0, 0.1) as f32;
            let left = goal - self.motion.got;
            let step = left * (1.0 - (-passed * 7.0).exp()) + passed * 0.12;
            self.motion.got = if still || step >= left { goal } else { self.motion.got + step };
            moves |= self.motion.got < goal;
        }
        if moves { Some(0.0) } else { (wait > 0.0).then_some(wait as f32) }
    }

    fn time(&self) -> f64 {
        self.now.unwrap_or_default()
    }

    /// The state that is shown now: the real one, or for a moment still the one before it.
    pub fn shown(&self) -> &S {
        &self.shown
    }

    /// The last state in which nothing was under way: what the button says goes by it, also as it fades out.
    pub fn rested(&self) -> &S {
        &self.rested
    }

    /// How much of the download there is, from 0 to 100, in step with the ring.
    pub fn percent(&self) -> u8 {
        (self.motion.got * 100.0) as u8
    }

    /// Something is under way, and there is nothing to press.
    pub fn is_busy(&self) -> bool {
        self.motion.stage.is_busy()
    }

    /// Draws PhoneDeskSync's icon in `rect`, with how things stand around it. `ground` is the colour it stands on.
    pub fn mark(&self, ui: &Ui, rect: Rect, ground: Color32) {
        self.motion.paint(ui, rect, ground, self.time());
    }

    /// Something about the state that turns smoothly from what it was in the last one, such as how much room its words
    /// take.
    pub fn blend(&self, of: impl Fn(&S) -> f32) -> f32 {
        let t = theme::ease(over(self.motion.age(self.time()), 0.0, 0.3));
        let now = of(&self.shown);
        if t < 1.0 { between(of(&self.before), now, t) } else { now }
    }

    /// Draws words about the state at `at`, where there are any. Those about the last one rise and fade, and make place
    /// for the new ones.
    pub fn words(&self, ui: &Ui, at: Pos2, lay: impl Fn(&S) -> Option<Arc<Galley>>) {
        const RISE: f32 = 7.0;
        let age = self.motion.age(self.time());
        let (gone, come) = (over(age, 0.0, 0.12), theme::ease_out(over(age, 0.09, 0.3)));
        let paint = |state: &S, strength: f32, down: f32| {
            let mut painter = ui.painter().clone();
            painter.multiply_opacity(strength);
            if let Some(words) = lay(state) {
                painter.galley(at + vec2(0.0, down), words, TEXT);
            }
        };
        if gone < 1.0 {
            paint(&self.before, 1.0 - gone, -RISE * gone);
        }
        paint(&self.shown, come, RISE * (1.0 - come));
    }

    /// Has screen readers find `words` at `rect`, and say them when they change.
    pub fn tell(&self, ui: &mut Ui, id: Id, rect: Rect, words: &str) {
        let response = ui.interact(rect, id, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, words));
        ui.ctx().accesskit_node_builder(id, |node| node.set_live(Live::Polite));
    }

    /// The button beside it, gone while there is nothing to press. It keeps the keyboard's focus throughout.
    pub fn button(&self, ui: &mut Ui, id: Id, rect: Rect, label: &str, look: &widgets::Look, enabled: bool) -> bool {
        let strength = self.motion.pose(self.time()).button;
        ui.scope(|ui| {
            ui.multiply_opacity(strength);
            widgets::button_named(ui, id, rect, None, label, look, enabled && !self.is_busy()).clicked()
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::*;

    #[derive(Clone, Copy, Default, Debug, PartialEq)]
    struct Now(Stage);

    impl State for Now {
        fn stage(&self) -> Stage {
            self.0
        }
    }

    /// Follows `state` for `seconds` at 60 pictures a second, and says how each looks.
    fn run(flow: &mut Flow<Now>, time: &mut f64, seconds: f64, state: Stage) -> Vec<Pose> {
        let end = *time + seconds;
        let mut poses = Vec::new();
        while *time < end {
            *time += 1.0 / 60.0;
            flow.step(*time, &Now(state), false);
            poses.push(flow.motion.pose(*time));
        }
        poses
    }

    #[test]
    fn a_quick_answer_still_lets_the_light_go_around() {
        let (mut flow, mut time) = (Flow::default(), 100.0);
        run(&mut flow, &mut time, 0.1, Stage::Rest);
        run(&mut flow, &mut time, 0.05, Stage::Looking);
        run(&mut flow, &mut time, 0.5, Stage::Current);
        assert_eq!(flow.shown(), &Now(Stage::Looking));
        run(&mut flow, &mut time, 0.6, Stage::Current);
        assert_eq!(flow.shown(), &Now(Stage::Current));
        assert!(!flow.is_busy());
    }

    #[test]
    fn a_download_reads_100_before_it_is_ready() {
        let (mut flow, mut time) = (Flow::default(), 100.0);
        run(&mut flow, &mut time, 0.1, Stage::Rest);
        run(&mut flow, &mut time, 1.2, Stage::Looking);
        run(&mut flow, &mut time, 0.3, Stage::Getting(0.4));
        assert!((1..=40).contains(&flow.percent()), "{}", flow.percent());
        let mut most = 0;
        while flow.shown() != &Now(Stage::Ready) {
            most = flow.percent();
            run(&mut flow, &mut time, 0.01, Stage::Ready);
            assert!(time < 110.0);
        }
        assert!(most >= 98, "{most}");
        assert_eq!(flow.percent(), 100, "also in the words that leave");
        // What went wrong is told at once.
        run(&mut flow, &mut time, 0.5, Stage::Getting(0.2));
        run(&mut flow, &mut time, 0.02, Stage::Failed);
        assert_eq!(flow.shown(), &Now(Stage::Failed));
    }

    #[test]
    fn nothing_jumps_from_one_stage_to_the_next() {
        let (mut flow, mut time) = (Flow::default(), 100.0);
        let way = [
            (0.1, Stage::Rest),
            (1.37, Stage::Looking),
            (2.0, Stage::Getting(0.6)),
            (4.0, Stage::Ready),
            (0.7, Stage::Getting(0.1)),
            (0.3, Stage::Failed),
            (1.9, Stage::Looking),
            (0.9, Stage::Current),
            (1.6, Stage::Looking),
            (0.2, Stage::Rest),
            (0.4, Stage::Installing),
            (3.0, Stage::Failed),
        ];
        let poses: Vec<Pose> = way.iter().flat_map(|(seconds, stage)| run(&mut flow, &mut time, *seconds, *stage)).collect();
        for (index, pair) in poses.windows(2).enumerate() {
            let (last, now) = (pair[0], pair[1]);
            // The light starts anew only where it can't be seen.
            if last.ring > 0.08 && now.ring > 0.08 {
                let on = (now.head - last.head + 0.5).rem_euclid(1.0) - 0.5;
                assert!((-0.001..0.09).contains(&on), "the light moves on, at {index}: {last:?} {now:?}");
                assert!((now.length - last.length).abs() < 0.12, "at {index}: {last:?} {now:?}");
            }
            assert!((now.ring - last.ring).abs() < 0.2 && (now.room - last.room).abs() < 0.2, "at {index}: {last:?} {now:?}");
            assert!((now.badge - last.badge).abs() < 0.3 && (now.button - last.button).abs() < 0.2, "at {index}: {last:?} {now:?}");
            assert!((-0.2..=1.2).contains(&now.badge) && (0.0..=1.0).contains(&now.length));
        }
        let last = poses.last().unwrap();
        assert_eq!((last.ring, last.button), (0.0, 1.0));
        assert!(last.room.abs() < 1e-5 && (last.badge - 1.0).abs() < 1e-5);
    }

    #[test]
    fn without_animations_everything_is_in_its_place_at_once() {
        let mut flow = Flow::default();
        flow.step(1.0, &Now(Stage::Rest), true);
        assert!(flow.step(1.1, &Now(Stage::Looking), true).is_none());
        assert!(flow.step(1.2, &Now(Stage::Getting(0.5)), true).is_none());
        assert_eq!(flow.percent(), 50);
        assert!(flow.step(1.3, &Now(Stage::Ready), true).is_none());
        assert_eq!(flow.shown(), &Now(Stage::Ready));
        let pose = flow.motion.pose(1.3);
        assert_eq!((pose.ring, pose.badge, pose.button), (0.0, 1.0, 1.0));
    }

    #[test]
    fn what_was_so_before_is_no_news() {
        let mut flow = Flow::default();
        assert!(flow.step(5.0, &Now(Stage::Ready), false).is_none());
        let pose = flow.motion.pose(5.0);
        assert_eq!((pose.ring, pose.badge, pose.button), (0.0, 1.0, 1.0));
    }

    #[test]
    fn the_light_always_has_as_many_triangles() {
        let mut motion = Motion { stage: Stage::Looking, since: 10.0, ..Motion::default() };
        let count = motion.light(10.0, pos2(50.0, 50.0), 44.0).vertices.len();
        for (stage, time) in [(Stage::Looking, 13.3), (Stage::Getting(0.0), 14.0), (Stage::Current, 15.0), (Stage::Failed, 15.2)] {
            motion.turn(stage, time);
            for later in [0.0, 0.2, 0.9, 3.0] {
                assert_eq!(motion.light(time + later, pos2(50.0, 50.0), 44.0).vertices.len(), count);
            }
        }
    }
}
