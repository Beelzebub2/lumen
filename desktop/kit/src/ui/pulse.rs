//! Small animations that go on while nothing else in a window changes: a dot that breathes, a light that sweeps along
//! a line. Running a window's whole interface again for each of their steps costs far more than the step itself. So
//! each leaves word here of how its triangles look at any time, and the window ([`super::shell::Shell`]) moves only
//! those on in what it last drew. In a window that does not do that, the interface runs again for each step.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::epaint::Primitive;
use egui::{vec2, ClippedPrimitive, Color32, Context, Id, Mesh, Painter, Pos2, Rect, Shape, Ui};

/// How often a slow, small movement is drawn.
pub const SLOW: Duration = Duration::from_millis(33);
/// How often a movement across the window is drawn: with every picture of a 60 Hz display, which leaves some time to
/// draw it, and not with every one of a faster display.
pub const SMOOTH: Duration = Duration::from_millis(12);

/// One animation in a drawn interface.
#[derive(Clone)]
pub struct Pulse {
    /// The clip its triangles are drawn with. No other part of the interface has the same one, which keeps them in a
    /// mesh of their own and finds that mesh again.
    clip: Rect,
    /// How long until its next step.
    every: Duration,
    /// Changes its mesh to how it looks at a time on egui's clock; false when that is not the mesh it left there.
    step: Arc<dyn Fn(f64, &mut Mesh) -> bool + Send + Sync>,
}

/// The animations met while the interface runs, for a window that moves them on by itself.
#[derive(Clone, Default)]
struct Met(Arc<Mutex<Vec<Pulse>>>);

/// Says that the window with this context moves animations on by itself: it asks for them with [`take`].
pub fn accept(ctx: &Context) {
    ctx.data_mut(|data| data.insert_temp(Id::NULL, Met::default()));
}

/// The animations met since the last call.
pub fn take(ctx: &Context) -> Vec<Pulse> {
    ctx.data(|data| data.get_temp::<Met>(Id::NULL)).map(|met| std::mem::take(&mut *met.0.lock().unwrap())).unwrap_or_default()
}

/// Moves `pulses` on to `time` in a drawn interface. False when one has no triangles there to change, as when it was
/// out of sight just then: the interface has to run again.
pub fn step(pulses: &[Pulse], drawn: &mut [ClippedPrimitive], time: f64) -> bool {
    pulses.iter().all(|pulse| {
        let mesh = drawn.iter_mut().find_map(|part| match &mut part.primitive {
            Primitive::Mesh(mesh) if part.clip_rect == pulse.clip => Some(mesh),
            _ => None,
        });
        mesh.is_some_and(|mesh| (pulse.step)(time, mesh))
    })
}

/// How long until one of `pulses` takes its next step.
pub fn next(pulses: &[Pulse]) -> Option<Duration> {
    pulses.iter().map(|pulse| pulse.every).min()
}

fn add(ui: &Ui, clip: Rect, every: Duration, step: impl Fn(f64, &mut Mesh) -> bool + Send + Sync + 'static) {
    if !clip.is_positive() || ui.opacity() == 0.0 {
        return;
    }
    match ui.data(|data| data.get_temp::<Met>(Id::NULL)) {
        Some(met) => met.0.lock().unwrap().push(Pulse { clip, every, step: Arc::new(step) }),
        None => ui.ctx().request_repaint_after(every),
    }
}

/// As a painter does with everything drawn in a faded part of the interface.
fn fade(color: Color32, opacity: f32) -> Color32 {
    if opacity < 1.0 { color.gamma_multiply(opacity) } else { color }
}

/// A filled circle whose strength changes with the time.
pub fn circle(ui: &Ui, center: Pos2, radius: f32, color: Color32, strength: impl Fn(f64) -> f32 + Send + Sync + 'static) {
    // Room for the circle's smoothed edge.
    let around = Rect::from_center_size(center, vec2(2.0, 2.0) * (radius + 2.0));
    let painter = ui.painter().with_clip_rect(around);
    painter.circle_filled(center, radius, color.gamma_multiply(strength(ui.input(|input| input.time))));
    let opacity = ui.opacity();
    add(ui, painter.clip_rect(), SLOW, move |time, mesh| {
        let now = fade(color.gamma_multiply(strength(time)), opacity);
        // The outside of a smoothed edge stays clear.
        for vertex in mesh.vertices.iter_mut().filter(|vertex| vertex.color != Color32::TRANSPARENT) {
            vertex.color = now;
        }
        true
    });
}

/// Triangles that `build` gives for each time, always as many, drawn inside `rect`. Nothing else may be drawn with
/// just that clip.
pub fn mesh(ui: &Ui, rect: Rect, every: Duration, build: impl Fn(f64) -> Mesh + Send + Sync + 'static) {
    mesh_in(ui, &ui.painter_at(rect), every, build);
}

/// The same with a painter of its own, for what shines past the clip of `ui` or fades apart from it.
pub fn mesh_in(ui: &Ui, painter: &Painter, every: Duration, build: impl Fn(f64) -> Mesh + Send + Sync + 'static) {
    let rect = painter.clip_rect();
    let build = move |time| {
        // egui drops triangles that are out of sight. One without any area keeps the mesh there for when they return.
        let mut mesh = Mesh::default();
        for corner in [rect.min, rect.max, rect.max] {
            mesh.colored_vertex(corner, Color32::TRANSPARENT);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.append(build(time));
        mesh
    };
    painter.add(Shape::mesh(build(ui.input(|input| input.time))));
    let opacity = painter.opacity();
    add(ui, rect, every, move |time, mesh| {
        let mut now = build(time);
        if now.vertices.len() != mesh.vertices.len() {
            return false;
        }
        for vertex in &mut now.vertices {
            vertex.color = fade(vertex.color, opacity);
        }
        *mesh = now;
        true
    });
}

/// A wave between 0 and 1 and back, `period` seconds long.
pub fn wave(time: f64, period: f64) -> f32 {
    let phase = ((time % period) / period) as f32;
    0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()
}

#[cfg(test)]
mod tests {
    use egui::{pos2, RawInput, Vec2};

    use super::*;

    /// What a window shows at `time`, and its animations.
    fn run(ctx: &Context, time: f64, ui: impl Fn(&mut Ui)) -> (Vec<ClippedPrimitive>, Vec<Pulse>, Duration) {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let mut output = None;
        // The first run also makes the font's texture, which moves the places in it.
        for _ in 0..3 {
            let input = RawInput { screen_rect: Some(screen), time: Some(time), ..Default::default() };
            let _ = take(ctx);
            let mut ran = ctx.run_ui(input, |root| ui(root));
            ran.textures_delta.clear();
            output = Some(ran);
        }
        let output = output.unwrap();
        let wait = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        (ctx.tessellate(output.shapes, output.pixels_per_point), take(ctx), wait)
    }

    fn meshes(drawn: &[ClippedPrimitive]) -> Vec<(Rect, Mesh)> {
        drawn
            .iter()
            .filter_map(|part| match &part.primitive {
                Primitive::Mesh(mesh) => Some((part.clip_rect, mesh.clone())),
                _ => None,
            })
            .collect()
    }

    // Like the live dot and the sweeping light, which stand still where the system's animations are off, as on the
    // computers that run these tests for GitHub.
    fn dot(ui: &Ui, center: Pos2, radius: f32) {
        circle(ui, center, radius, Color32::RED, |time| 1.0 - 0.65 * wave(time, 1.6));
    }

    /// Out of sight for part of its way.
    fn light(ui: &Ui, line: Rect) {
        mesh(ui, line, SMOOTH, move |time| {
            let left = line.min.x - 120.0 + ((time % 1.2) / 1.2) as f32 * (line.width() + 240.0);
            let mut light = Mesh::default();
            light.add_colored_rect(Rect::from_min_size(pos2(left, line.min.y), vec2(120.0, line.height())), Color32::GOLD);
            light
        });
    }

    fn page(ui: &mut Ui) {
        ui.painter().rect_filled(ui.max_rect(), 0, Color32::from_gray(20));
        ui.label("Before");
        dot(ui, pos2(30.0, 40.0), 3.5);
        ui.label("Between");
        ui.scope(|ui| {
            ui.set_opacity(0.6);
            dot(ui, pos2(60.0, 40.0), 14.0);
            light(ui, Rect::from_min_size(pos2(20.0, 90.0), vec2(300.0, 2.0)));
        });
        // Faded apart from what is around it, and past its clip.
        ui.scope(|ui| {
            let mut painter = ui.painter_at(Rect::from_min_size(pos2(0.0, 120.0), vec2(200.0, 60.0)));
            painter.multiply_opacity(0.5);
            ui.set_clip_rect(Rect::from_min_size(pos2(0.0, 150.0), vec2(400.0, 100.0)));
            mesh_in(ui, &painter, SLOW, |time| {
                let mut rings = Mesh::default();
                rings.add_colored_rect(Rect::from_center_size(pos2(60.0, 140.0), Vec2::splat(20.0 + 10.0 * wave(time, 1.6))), Color32::GOLD);
                rings
            });
        });
        ui.label("After");
    }

    #[test]
    fn a_step_looks_like_running_the_interface_again() {
        let ctx = Context::default();
        accept(&ctx);
        let (mut drawn, pulses, wait) = run(&ctx, 10.3, page);
        assert_eq!(pulses.len(), 4);
        assert!(wait > Duration::from_secs(3600), "nothing asks for the interface itself: {wait:?}");
        for time in [10.31, 10.5, 10.79, 10.81, 10.9, 11.2] {
            assert!(step(&pulses, &mut drawn, time));
            let (again, _, _) = run(&ctx, time, page);
            assert_eq!(meshes(&drawn), meshes(&again), "at {time}");
        }
        assert_ne!(meshes(&drawn), meshes(&run(&ctx, 10.3, page).0), "they do move");
    }

    #[test]
    fn without_a_window_that_steps_them_the_interface_runs_again() {
        let ctx = Context::default();
        let (_, pulses, wait) = run(&ctx, 10.3, page);
        assert!(pulses.is_empty());
        assert!(wait <= SLOW, "{wait:?}");
    }

    #[test]
    fn what_is_out_of_sight_does_not_keep_the_window_busy() {
        let ctx = Context::default();
        accept(&ctx);
        let (drawn, pulses, wait) = run(&ctx, 10.3, |ui| dot(ui, pos2(900.0, 40.0), 3.5));
        assert!(meshes(&drawn).is_empty() && pulses.is_empty());
        assert!(wait > Duration::from_secs(3600), "{wait:?}");
    }

    #[test]
    fn one_that_was_not_drawn_needs_the_interface() {
        let ctx = Context::default();
        accept(&ctx);
        let (_, pulses, _) = run(&ctx, 10.3, page);
        assert!(!step(&pulses, &mut [], 10.4));
        assert!(step(&[], &mut [], 10.4));
        assert_eq!((next(&pulses), next(&[])), (Some(SMOOTH), None));
    }
}
