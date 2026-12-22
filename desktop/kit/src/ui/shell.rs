//! One window: its swap chain, its egui context and the frame loop that draws the user interface, with the
//! phone's picture where the interface leaves a [`VideoSlot`]. Windows have no system frame; [`title_bar`] and
//! [`resize_edges`] give them the title bar, buttons and borders the system would.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, CursorIcon, Id, Rect, Sense, Ui, ViewportId};
use winit::event::WindowEvent;
use egui_winit::accesskit_winit;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::window::{ResizeDirection, Window, WindowAttributes};

use crate::gfx::painter::{Painter, VideoSlot};
use crate::gfx::surface::Surface;
use crate::gfx::video::{Frame, VideoBlit};
use crate::gfx::Gpu;
use crate::system;
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook};

pub struct Shell {
    pub window: Arc<Window>,
    pub ctx: egui::Context,
    state: egui_winit::State,
    surface: Surface,
    painter: Painter,
    blit: VideoBlit,
    gpu: Arc<Gpu>,
    /// When egui wants the next frame, if it asked for one.
    pub repaint_at: Option<Instant>,
    /// Kept out of sight: drawing does not show it.
    pub hidden: bool,
    /// The person asked for the window, so it comes forward as soon as drawing shows it.
    forward: bool,
}

impl Shell {
    pub fn new(
        event_loop: &ActiveEventLoop,
        gpu: &Arc<Gpu>,
        attributes: WindowAttributes,
        proxy: EventLoopProxy<impl From<accesskit_winit::Event> + Send + 'static>,
    ) -> Result<Shell, String> {
        use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
        let attributes = attributes
            .with_decorations(false)
            .with_undecorated_shadow(true)
            .with_corner_preference(CornerPreference::Round)
            .with_visible(false)
            .with_window_icon(window_icon());
        let window = Arc::new(event_loop.create_window(attributes).map_err(|error| error.to_string())?);
        let hwnd = system::hwnd(&window).ok_or("no window handle")?;
        let size = window.inner_size();
        let surface = Surface::new(gpu, hwnd, size.width.max(1), size.height.max(1)).map_err(|error| error.to_string())?;
        let painter = Painter::new(Arc::clone(gpu)).map_err(|error| error.to_string())?;
        let ctx = egui::Context::default();
        theme::install(&ctx);
        super::brand::install(&ctx);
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
        Ok(Shell {
            window,
            ctx,
            state,
            surface,
            painter,
            blit: VideoBlit::default(),
            gpu: Arc::clone(gpu),
            repaint_at: Some(Instant::now()),
            hidden: false,
            forward: false,
        })
    }

    /// Takes the window out of sight until `show`.
    pub fn hide(&mut self) {
        self.hidden = true;
        self.forward = false;
        self.window.set_visible(false);
        self.repaint_at = None;
    }

    /// Lets the next `draw` show the window again, and brings it forward.
    pub fn show(&mut self) {
        self.hidden = false;
        if self.window.is_minimized().unwrap_or(false) {
            self.window.set_minimized(false);
        }
        // Only a window in sight can come forward.
        self.forward = !self.window.is_visible().unwrap_or(true);
        self.window.focus_window();
    }

    /// Passes a window event to egui; returns whether the window should draw again.
    pub fn on_event(&mut self, event: &WindowEvent) -> bool {
        if let WindowEvent::Resized(size) = event {
            self.blit.release_output();
            if let Err(error) = self.surface.resize(size.width.max(1), size.height.max(1)) {
                log::warn!("Resize failed: {error}");
            }
        }
        let response = self.state.on_window_event(&self.window, event);
        response.repaint
    }

    /// Handles a request from assistive technology; returns whether the window should draw again.
    pub fn on_access(&mut self, event: accesskit_winit::WindowEvent) -> bool {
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
            self.repaint_at = None;
            return;
        }
        let input = self.state.take_egui_input(&self.window);
        let output = self.ctx.run_ui(input, |ui| run(ui));
        self.state.handle_platform_output(&self.window, output.platform_output);
        self.repaint_at = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
            .filter(|delay| *delay < Duration::from_secs(3600))
            .map(|delay| Instant::now() + delay);

        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let mut textures = output.textures_delta;
        if let Err(error) = self.painter.update_textures(&mut textures) {
            log::warn!("Texture upload failed: {error}");
        }
        let gpu = Arc::clone(&self.gpu);
        let surface_size = self.surface.size();
        let Ok(target) = self.surface.target(&gpu) else {
            self.painter.free_textures(&mut textures);
            return;
        };
        unsafe {
            let [r, g, b, _] = BG.to_normalized_gamma_f32();
            gpu.context.ClearRenderTargetView(&target.view, &[r, g, b, 1.0]);
        }
        let blit = &mut self.blit;
        let result = self.painter.paint(&target.view, surface_size, output.pixels_per_point, &primitives, |rect| {
            if let Some(frame) = video {
                if let Err(error) = blit.draw(&gpu, target, surface_size, frame, rect) {
                    log::warn!("Video draw failed: {error}");
                }
            }
        });
        if let Err(error) = result {
            log::warn!("Paint failed: {error}");
        }
        if let Err(error) = self.surface.present(false) {
            log::warn!("Present failed: {error}");
        }
        self.painter.free_textures(&mut textures);
        if !self.window.is_visible().unwrap_or(true) {
            // Shown after the first frame is drawn, so it never flashes white.
            self.window.set_visible(true);
            if std::mem::take(&mut self.forward) {
                self.window.focus_window();
            }
        }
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
