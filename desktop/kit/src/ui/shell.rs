//! One window: its canvas, its egui context and the frame loop that draws the user interface, with the
//! phone's picture where the interface leaves a [`VideoSlot`]. Windows have no system frame; [`title_bar`] and
//! [`resize_edges`] give them the title bar, buttons and borders the system would.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, ClippedPrimitive, CursorIcon, Id, Rect, Sense, TexturesDelta, Ui, ViewportId};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use egui_winit::accesskit_winit;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::window::{ResizeDirection, Window, WindowAttributes};

use crate::gfx::video::Frame;
use crate::gfx::{Canvas, Gpu, VideoSlot};
use crate::system;
use crate::ui::icons;
use crate::ui::pulse::{self, Pulse};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook};

/// A drawn interface stands in for a new one this long at most, so what it says about the time ("5 minutes ago")
/// stays right in a window that keeps drawing.
const STANDS_FOR: Duration = Duration::from_secs(1);
/// How soon a floating window draws its next frame on a system where nothing else holds it back.
const PACE: Duration = Duration::from_millis(if cfg!(windows) { 0 } else { 8 });

/// Every window of this program wears the AMOLED theme.
static AMOLED: AtomicBool = AtomicBool::new(false);

/// Has every window wear the AMOLED theme, or the usual one, from its next frame on. Returns whether that changed.
pub fn set_amoled(on: bool) -> bool {
    AMOLED.swap(on, Ordering::Relaxed) != on
}

pub struct Shell {
    pub window: Arc<Window>,
    pub ctx: egui::Context,
    state: egui_winit::State,
    canvas: Canvas,
    /// When the interface wants to run again, if it asked to.
    pub repaint_at: Option<Instant>,
    /// When the next step of an animation in the drawn interface is due.
    pulse_at: Option<Instant>,
    /// The interface as it was last drawn.
    drawn: Option<Drawn>,
    /// The pointer's last move in the window.
    moved: Option<WindowEvent>,
    /// Something happened that the drawn interface does not show yet.
    stale: Cell<bool>,
    /// Kept out of sight: drawing does not show it.
    pub hidden: bool,
    /// The person asked for the window, so it comes forward as soon as drawing shows it.
    forward: bool,
    /// For a window that floats.
    float: Option<Float>,
}

/// Where a floating window is, in physical pixels.
#[derive(Default)]
struct Float {
    place: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>,
    /// It is on the screen, or on its way there.
    shown: bool,
}

/// A drawn interface, to show again while only the phone's picture or a small animation moves.
struct Drawn {
    primitives: Vec<ClippedPrimitive>,
    pulses: Vec<Pulse>,
    pixels_per_point: f32,
    size: PhysicalSize<u32>,
    /// egui's clock as it ran, and when that was.
    time: f64,
    at: Instant,
}

impl Shell {
    pub fn new(
        event_loop: &ActiveEventLoop,
        gpu: &Arc<Gpu>,
        attributes: WindowAttributes,
        proxy: EventLoopProxy<impl From<accesskit_winit::Event> + Send + 'static>,
    ) -> Result<Shell, String> {
        let attributes = attributes.with_decorations(false).with_visible(false).with_window_icon(window_icon());
        let (window, canvas) = Canvas::open(event_loop, gpu, attributes)?;
        Ok(Shell::with(event_loop, window, canvas, proxy, None))
    }

    /// A window that floats above all others without taking the keyboard: a notification, or what opens at Lumen's icon.
    /// It is in sight once it has a place ([`Self::place`]) and is drawn.
    pub fn floating(
        event_loop: &ActiveEventLoop,
        gpu: &Arc<Gpu>,
        title: &str,
        proxy: EventLoopProxy<impl From<accesskit_winit::Event> + Send + 'static>,
    ) -> Result<Shell, String> {
        let attributes = Window::default_attributes().with_title(title).with_decorations(false).with_visible(false).with_resizable(false);
        let (window, canvas) = Canvas::floating(event_loop, gpu, attributes.with_inner_size(PhysicalSize::new(16, 16)))?;
        Ok(Shell::with(event_loop, window, canvas, proxy, Some(Float::default())))
    }

    fn with(
        event_loop: &ActiveEventLoop,
        window: Arc<Window>,
        canvas: Canvas,
        proxy: EventLoopProxy<impl From<accesskit_winit::Event> + Send + 'static>,
        float: Option<Float>,
    ) -> Shell {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        super::brand::install(&ctx);
        pulse::accept(&ctx);
        let mut state = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            Some(16384),
        );
        // Screen readers and other assistive tools see the interface's buttons and fields by name. The
        // adapter has to exist before the window is first shown.
        state.init_accesskit(event_loop, &window, proxy);
        Shell {
            window,
            ctx,
            state,
            canvas,
            repaint_at: Some(Instant::now()),
            pulse_at: None,
            drawn: None,
            moved: None,
            stale: Cell::new(true),
            hidden: false,
            forward: false,
            float,
        }
    }

    /// Whether what is behind a floating window shows where nothing is drawn, so it can have a shadow and fade.
    pub fn is_see_through(&self) -> bool {
        self.canvas.is_see_through()
    }

    /// Moves a floating window there, in physical pixels. A new size has it drawn again; a new place alone does not.
    pub fn place(&mut self, at: PhysicalPosition<i32>, size: PhysicalSize<u32>) {
        let Some(float) = &mut self.float else { return };
        let before = float.place.replace((at, size));
        if before == Some((at, size)) {
            return;
        }
        system::put(&self.window, at, size, false);
        if before.is_none_or(|(_, before)| before != size) {
            self.redraw();
        }
    }

    /// Whether a floating window is on the screen.
    pub fn is_shown(&self) -> bool {
        self.float.as_ref().is_some_and(|float| float.shown)
    }

    /// Gives a floating window the keyboard, now or as soon as it is on the screen.
    pub fn take_keyboard(&mut self) {
        match &self.float {
            Some(float) if float.shown => system::take_keyboard(&self.window),
            _ => self.forward = true,
        }
    }

    /// Gives the keyboard back to the window that had it before [`Self::take_keyboard`].
    pub fn give_back_keyboard(&mut self) {
        self.forward = false;
        system::give_back_keyboard(&self.window);
    }

    /// Takes the window out of sight until `show`. A floating one needs a new place then.
    pub fn hide(&mut self) {
        self.hidden = true;
        self.forward = false;
        match &mut self.float {
            Some(float) => {
                *float = Float::default();
                system::give_back_keyboard(&self.window);
                system::put_away(&self.window);
            }
            None => self.window.set_visible(false),
        }
        self.rest();
    }

    /// Whether the window is minimized. Windows still gives such a window a size, that of its old icon. Elsewhere
    /// drawing goes on: a desktop there may not say when the window is back.
    pub fn is_minimized(&self) -> bool {
        cfg!(windows) && self.window.is_minimized().unwrap_or(false)
    }

    /// Leaves out a frame that nobody can see, in a minimized window. False when the interface has to run all the
    /// same: it still has to take in what happened, such as a key let go, or it asked to run by now.
    pub fn skip(&mut self) -> bool {
        if !self.is_minimized() || self.wanted() {
            return false;
        }
        self.pulse_at = None;
        self.drawn = None;
        true
    }

    /// Whether something happened that the interface has not taken in yet, or it asked to run by now.
    fn wanted(&self) -> bool {
        self.stale.get() || self.repaint_at.is_some_and(|at| at <= Instant::now())
    }

    /// Nothing is in sight: no frames, and none to show again.
    fn rest(&mut self) {
        self.repaint_at = None;
        self.pulse_at = None;
        self.drawn = None;
    }

    /// Has the interface run and drawn again: something it shows has changed.
    pub fn redraw(&self) {
        self.stale.set(true);
        self.window.request_redraw();
    }

    /// When this window wants to draw next, if it does.
    pub fn due(&self) -> Option<Instant> {
        [self.repaint_at, self.pulse_at].into_iter().flatten().min()
    }

    /// Lets the next `draw` show the window again, and brings it forward unless it floats.
    pub fn show(&mut self) {
        self.hidden = false;
        self.stale.set(true);
        if self.float.is_some() {
            return;
        }
        if self.window.is_minimized().unwrap_or(false) {
            self.window.set_minimized(false);
        }
        // Only a window in sight can come forward.
        self.forward = !self.window.is_visible().unwrap_or(true);
        self.window.focus_window();
        // Wayland lets no window come forward by itself; the desktop points to this one instead.
        #[cfg(target_os = "linux")]
        if system::on_wayland(&self.window) && !self.window.has_focus() {
            self.window.request_user_attention(Some(winit::window::UserAttentionType::Informational));
        }
    }

    /// Whether the desktop can only show this window anew: on Wayland a window that is out of sight, or behind others
    /// while the desktop just gave permission to come forward, which counts for new windows only.
    #[cfg(target_os = "linux")]
    pub fn shows_anew(&self) -> bool {
        system::on_wayland(&self.window) && system::may_activate() && !self.window.has_focus()
    }

    /// Whether this window has no way to be out of sight but not to be there: Wayland.
    #[cfg(target_os = "linux")]
    pub fn hides_by_closing(&self) -> bool {
        system::on_wayland(&self.window)
    }

    /// Passes a window event to egui; returns whether the window should draw again.
    pub fn on_event(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::Resized(size) => self.canvas.resize(size.width, size.height),
            // Windows then changes its size as well; it gets its place again.
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(float) = &mut self.float {
                    float.place = None;
                }
            }
            WindowEvent::CursorMoved { .. } => self.moved = Some(event.clone()),
            // On Windows, winit tells of no move when the pointer is back exactly where it last was, as when a window
            // opens again under a mouse at rest. egui would not know where the pointer is then, and miss the click.
            WindowEvent::CursorEntered { .. } if cfg!(windows) => {
                if let Some(moved) = &self.moved {
                    let _ = self.state.on_window_event(&self.window, moved);
                }
            }
            _ => {}
        }
        let response = self.state.on_window_event(&self.window, event);
        if response.repaint {
            self.stale.set(true);
        }
        response.repaint
    }

    /// Handles a request from assistive technology; returns whether the window should draw again.
    pub fn on_access(&mut self, event: accesskit_winit::WindowEvent) -> bool {
        self.stale.set(true);
        match event {
            accesskit_winit::WindowEvent::InitialTreeRequested => {
                self.ctx.enable_accesskit();
                true
            }
            accesskit_winit::WindowEvent::ActionRequested(request) => {
                self.state.on_accesskit_action_request(request);
                true
            }
            accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                self.ctx.disable_accesskit();
                false
            }
        }
    }

    /// Runs the user interface once and shows the result. `video` is drawn where the interface placed a
    /// [`VideoSlot`].
    pub fn draw(&mut self, video: Option<&Frame>, mut run: impl FnMut(&mut Ui)) {
        let size = self.window.inner_size();
        if self.hidden || size.width == 0 || size.height == 0 {
            // Minimized: nothing to draw, but keep egui's clock going.
            self.rest();
            return;
        }
        self.stale.set(false);
        let input = self.state.take_egui_input(&self.window);
        let (time, at) = (input.time.unwrap_or_default(), Instant::now());
        let output = self.ctx.run_ui(input, |ui| {
            // egui may run the interface twice for one frame; only the last run counts.
            let _ = pulse::take(ui.ctx());
            theme::wear(ui, AMOLED.load(Ordering::Relaxed));
            run(ui)
        });
        self.state.handle_platform_output(&self.window, output.platform_output);
        self.repaint_at = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
            .filter(|delay| *delay < Duration::from_secs(3600))
            .map(|delay| Instant::now() + if self.float.is_some() { delay.max(PACE) } else { delay });

        let pixels_per_point = output.pixels_per_point;
        let mut primitives = self.ctx.tessellate(output.shapes, pixels_per_point);
        let pulses = pulse::take(&self.ctx);
        // A picture freed after this frame may still be in it.
        let lasts = output.textures_delta.free.is_empty();
        self.canvas.paint(&self.window, pixels_per_point, &mut primitives, output.textures_delta, video);
        self.pulse_at = pulse::next(&pulses).map(|every| Instant::now() + every);
        self.drawn = lasts.then_some(Drawn { primitives, pulses, pixels_per_point, size, time, at });
        if let Some(float) = &mut self.float {
            if let (Some((at, size)), false) = (float.place, float.shown) {
                system::put(&self.window, at, size, true);
                float.shown = true;
                if std::mem::take(&mut self.forward) {
                    system::take_keyboard(&self.window);
                }
            }
        } else if !self.window.is_visible().unwrap_or(true) {
            // Shown after the first frame is drawn, so it never flashes white.
            self.window.set_visible(true);
            if std::mem::take(&mut self.forward) {
                self.window.focus_window();
            }
        }
    }

    /// Shows the last drawn interface again, with `video` in it and its animations moved on. That costs a small part
    /// of what [`Self::draw`] does. False when the interface has to run instead: something happened since, it asked
    /// to run by now, or the last one is too old.
    pub fn draw_again(&mut self, video: Option<&Frame>) -> bool {
        if self.hidden || self.wanted() {
            return false;
        }
        let now = Instant::now();
        let size = self.window.inner_size();
        let Some(drawn) = &mut self.drawn else { return false };
        if now >= drawn.at + STANDS_FOR || size != drawn.size {
            return false;
        }
        let time = drawn.time + (now - drawn.at).as_secs_f64();
        if !pulse::step(&drawn.pulses, &mut drawn.primitives, time) {
            return false;
        }
        self.canvas.paint(&self.window, drawn.pixels_per_point, &mut drawn.primitives, TexturesDelta::default(), video);
        self.pulse_at = pulse::next(&drawn.pulses).map(|every| Instant::now() + every);
        true
    }

    pub fn pixels_per_point(&self) -> f32 {
        self.ctx.pixels_per_point()
    }
}

/// Places the phone's picture over `rect` of the interface.
pub fn video_slot(ui: &Ui, rect: Rect) {
    ui.painter().add(egui::PaintCallback { rect, callback: Arc::new(VideoSlot) });
}

/// What a title bar button asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TitleAction {
    Pin,
    Minimize,
    Maximize,
    Close,
}

pub struct TitleBar<'a> {
    pub title: &'a str,
    pub height: f32,
    /// Shows the keep-on-top button, lit when on.
    pub pin: Option<bool>,
    pub maximize: bool,
    pub brand: bool,
}

/// Draws a title bar across the top of `rect` that moves the window, with its buttons on the right.
pub fn title_bar(ui: &mut Ui, window: &Window, rect: Rect, bar: &TitleBar) -> Option<TitleAction> {
    let mut action = None;
    let button = vec2(if bar.brand { 36.0 } else { 34.0 }, 30.0);
    let mut x = rect.max.x - 5.0;
    let y = rect.center().y;
    let look = IconLook::title(button.x);

    // Right to left: close, maximize, minimize, pin.
    x -= button.x;
    let close = Rect::from_center_size(pos2(x + button.x / 2.0, y), button);
    if widgets::close_button(ui, Id::unique("title-close"), close, look).clicked() {
        action = Some(TitleAction::Close);
    }
    if bar.maximize {
        x -= button.x + 2.0;
        let maximized = window.is_maximized();
        let (icon, label) = if maximized { (&icons::WINDOW_RESTORE, "Restore") } else { (&icons::WINDOW_MAXIMIZE, "Maximize") };
        let rect = Rect::from_center_size(pos2(x + button.x / 2.0, y), button);
        if widgets::icon_button(ui, Id::unique("title-max"), rect, icon, title_look(look), label).clicked() {
            action = Some(TitleAction::Maximize);
        }
    }
    x -= button.x + 2.0;
    let rect_min = Rect::from_center_size(pos2(x + button.x / 2.0, y), button);
    if widgets::icon_button(ui, Id::unique("title-min"), rect_min, &icons::WINDOW_MINIMIZE, title_look(look), "Minimize").clicked() {
        action = Some(TitleAction::Minimize);
    }
    if let Some(on) = bar.pin {
        x -= button.x + 2.0;
        let rect = Rect::from_center_size(pos2(x + button.x / 2.0, y), button);
        let label = if on { "Stop keeping on top (T)" } else { "Keep on top (T)" };
        let mut pin_look = title_look(look);
        pin_look.on = on;
        if widgets::icon_button(ui, Id::unique("title-pin"), rect, &icons::WINDOW_PIN, pin_look, label).clicked() {
            action = Some(TitleAction::Pin);
        }
    }

    // The rest of the bar moves the window; a double click maximizes it.
    let drag = Rect::from_min_max(rect.min, pos2(x - 4.0, rect.max.y));
    let response = ui.interact(drag, Id::unique("title-drag"), Sense::click_and_drag());
    if response.drag_started_by(egui::PointerButton::Primary) {
        let _ = window.drag_window();
    }
    if bar.maximize && response.double_clicked() {
        action = Some(TitleAction::Maximize);
    }
    let painter = ui.painter();
    let mut text_x = rect.min.x + if bar.brand { 16.0 } else { 12.0 };
    let mark = if bar.brand { 18.0 } else { 16.0 };
    brand_mark(ui, Rect::from_center_size(pos2(text_x + mark / 2.0, y), vec2(mark, mark)));
    text_x += mark + 9.0;
    let font = if bar.brand { theme::semibold(13.5) } else { theme::medium(13.0) };
    let color = if bar.brand { TEXT } else { MUTED };
    let width = (drag.max.x - text_x - 8.0).max(0.0);
    let galley = painter.layout(bar.title.to_string(), font, color, f32::INFINITY);
    let galley = if galley.size().x > width { elide(ui, bar.title, if bar.brand { theme::semibold(13.5) } else { theme::medium(13.0) }, color, width) } else { galley };
    painter.galley(pos2(text_x, y - galley.size().y / 2.0), galley, color);
    action
}

fn title_look(look: IconLook) -> IconLook {
    IconLook { radius: 8, ..look }
}

fn elide(ui: &Ui, text: &str, font: egui::FontId, color: egui::Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// Lets the window be resized from its edges and corners while it is neither maximized nor full screen.
pub fn resize_edges(ui: &mut Ui, window: &Window, rect: Rect) {
    if window.is_maximized() || window.fullscreen().is_some() {
        return;
    }
    const EDGE: f32 = 6.0;
    const CORNER: f32 = 14.0;
    let Some(pointer) = ui.input(|input| input.pointer.hover_pos()) else { return };
    if rect.shrink(EDGE).contains(pointer) || !rect.contains(pointer) {
        return;
    }
    let left = pointer.x < rect.min.x + CORNER;
    let right = pointer.x > rect.max.x - CORNER;
    let top = pointer.y < rect.min.y + CORNER;
    let bottom = pointer.y > rect.max.y - CORNER;
    let near_left = pointer.x < rect.min.x + EDGE;
    let near_right = pointer.x > rect.max.x - EDGE;
    let near_top = pointer.y < rect.min.y + EDGE;
    let near_bottom = pointer.y > rect.max.y - EDGE;
    let (direction, cursor) = if (near_top && left) || (near_left && top) {
        (ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest)
    } else if (near_top && right) || (near_right && top) {
        (ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast)
    } else if (near_bottom && left) || (near_left && bottom) {
        (ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest)
    } else if (near_bottom && right) || (near_right && bottom) {
        (ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast)
    } else if near_top {
        (ResizeDirection::North, CursorIcon::ResizeNorth)
    } else if near_bottom {
        (ResizeDirection::South, CursorIcon::ResizeSouth)
    } else if near_left {
        (ResizeDirection::West, CursorIcon::ResizeWest)
    } else {
        (ResizeDirection::East, CursorIcon::ResizeEast)
    };
    ui.ctx().set_cursor_icon(cursor);
    if ui.input(|input| input.pointer.primary_pressed()) {
        let _ = window.drag_resize_window(direction);
    }
}

fn window_icon() -> Option<winit::window::Icon> {
    let (width, height, rgba) = decode_png(include_bytes!("../../assets/32x32.png"))?;
    winit::window::Icon::from_rgba(rgba, width, height).ok()
}

pub use super::brand::{brand_mark, brand_mark_tinted, decode_png, BRAND_PNG};

/// Text centred in `rect`.
pub fn centered_text(ui: &Ui, rect: Rect, text: &str, font: egui::FontId, color: egui::Color32) {
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, color);
}
