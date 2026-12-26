//! A window and everything it is drawn with: its OpenGL surface and context, the interface's painter and the phone's
//! picture.

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};

use egui::epaint::Primitive;
use egui::{ClippedPrimitive, TexturesDelta};
use egui_glow::glow::HasContext;
use egui_glow::{glow, CallbackFn, Painter};
use glutin::context::{ContextApi, ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext, PossiblyCurrentGlContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use winit::event_loop::ActiveEventLoop;
use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
use winit::platform::wayland::WindowAttributesExtWayland;
use winit::platform::x11::{WindowAttributesExtX11, WindowType};
use winit::raw_window_handle::HasWindowHandle;
use winit::window::{ActivationToken, Window, WindowAttributes};

use super::video::{Extras, Frame};
use super::{Gpu, VideoSlot};
use crate::system;
use crate::ui::theme::bg;

/// How round a window's corners are, in points.
const CORNER: f32 = 12.0;

pub struct Canvas {
    painter: Painter,
    extras: Arc<Mutex<Extras>>,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    size: (u32, u32),
    wayland: bool,
    /// What is behind the window shows where nothing is drawn.
    see_through: bool,
    /// The surface has to go before its window does.
    _window: Arc<Window>,
}

impl Canvas {
    /// Opens a window without a system frame, out of sight, and gets ready to draw on it. On Wayland every window is
    /// out of sight until it is first drawn.
    pub fn open(event_loop: &ActiveEventLoop, gpu: &Arc<Gpu>, attributes: WindowAttributes) -> Result<(Arc<Window>, Canvas), String> {
        let mut attributes = WindowAttributesExtWayland::with_name(attributes, system::APP_ID, "lumen");
        // Whoever started Lumen may have passed on the right to come to the front. It is good for one window.
        if let Some(token) = system::pass_activation_token(None) {
            attributes = attributes.with_activation_token(ActivationToken::from_raw(token));
        }
        Canvas::create(event_loop, gpu, attributes, false)
    }

    /// Opens a window that floats above others, out of sight. On a desktop that puts windows together, what is behind it
    /// shows where nothing is drawn; elsewhere it is a plain rectangle.
    pub fn floating(event_loop: &ActiveEventLoop, gpu: &Arc<Gpu>, attributes: WindowAttributes) -> Result<(Arc<Window>, Canvas), String> {
        if !system::floats(event_loop) {
            return Err("this desktop has no windows that float".into());
        }
        let attributes = WindowAttributesExtX11::with_name(attributes, system::APP_ID, "lumen")
            .with_override_redirect(true)
            .with_x11_window_type(vec![WindowType::Notification]);
        Canvas::create(event_loop, gpu, attributes, true)
    }

    fn create(event_loop: &ActiveEventLoop, gpu: &Arc<Gpu>, attributes: WindowAttributes, floating: bool) -> Result<(Arc<Window>, Canvas), String> {
        let config = gpu.config(event_loop)?;
        let attributes = attributes.with_transparent(true);
        let window = Arc::new(glutin_winit::finalize_window(event_loop, attributes, config).map_err(|error| error.to_string())?);
        let raw = window.window_handle().map_err(|error| error.to_string())?.as_raw();
        let size = window.inner_size();
        let size = (size.width.max(1), size.height.max(1));
        let wayland = system::on_wayland(&window);
        let see_through = floating && system::composited();

        let display = config.display();
        let text = |error: glutin::error::Error| error.to_string();
        let wanted = ContextAttributesBuilder::new().with_context_api(ContextApi::Gles(Some(Version::new(3, 0)))).build(Some(raw));
        let context = unsafe { display.create_context(config, &wanted) }.map_err(text)?;
        let place = SurfaceAttributesBuilder::<WindowSurface>::new().build(raw, NonZeroU32::new(size.0).unwrap(), NonZeroU32::new(size.1).unwrap());
        let surface = unsafe { display.create_window_surface(config, &place) }.map_err(text)?;
        let context = context.make_current(&surface).map_err(text)?;
        // On Wayland the desktop itself says when to draw the next picture. Waiting here as well would stop all of
        // Lumen for as long as this window is covered.
        // Neither may a notification hold up the others.
        let interval = if wayland || floating { SwapInterval::DontWait } else { SwapInterval::Wait(NonZeroU32::MIN) };
        if let Err(error) = surface.set_swap_interval(&context, interval) {
            log::debug!("Drawing does not follow the display: {error}");
        }
        let gl = Arc::new(unsafe { glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name)) });
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| log::info!("Drawing with {} on {}", unsafe { gl.get_parameter_string(glow::RENDERER) }, if wayland { "Wayland" } else { "X11" }));
        let extras = Extras::new(&gl)?;
        // Without noise where nothing should show.
        let painter = Painter::new(gl, "", None, !see_through).map_err(|error| error.to_string())?;
        Ok((Arc::clone(&window), Canvas { painter, extras: Arc::new(Mutex::new(extras)), surface, context, size, wayland, see_through, _window: window }))
    }

    /// Whether what is behind the window shows where nothing is drawn.
    pub fn is_see_through(&self) -> bool {
        self.see_through
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.size = (width.max(1), height.max(1));
        self.surface.resize(&self.context, NonZeroU32::new(self.size.0).unwrap(), NonZeroU32::new(self.size.1).unwrap());
    }

    /// Draws the interface and shows it, with `video` where the interface left a [`VideoSlot`].
    pub fn paint(&mut self, window: &Window, pixels_per_point: f32, primitives: &mut [ClippedPrimitive], mut textures: TexturesDelta, video: Option<&Frame>) {
        if let Err(error) = self.context.make_current(&self.surface) {
            log::warn!("Can't draw on a window: {error}");
            return;
        }
        // On Wayland a size Lumen asks for counts at once, with no event to say so.
        let now = window.inner_size();
        if (now.width.max(1), now.height.max(1)) != self.size {
            self.resize(now.width, now.height);
        }
        let mut slots = Vec::new();
        for (index, primitive) in primitives.iter_mut().enumerate() {
            if let Primitive::Callback(callback) = &mut primitive.primitive {
                if callback.callback.is::<VideoSlot>() {
                    slots.push(index);
                    let (extras, frame) = (Arc::clone(&self.extras), video.cloned());
                    callback.callback = Arc::new(CallbackFn::new(move |info, painter| {
                        if let Some(frame) = &frame {
                            extras.lock().unwrap().draw(painter.gl(), frame, info.viewport_in_pixels().height_px);
                        }
                    }));
                }
            }
        }
        let size = [self.size.0, self.size.1];
        self.painter.clear(size, if self.see_through { [0.0; 4] } else { bg().to_normalized_gamma_f32() });
        self.painter.paint_and_update_textures(size, pixels_per_point, primitives, &mut textures);
        // The slots stay slots: the same interface may be drawn again with another picture.
        for index in slots {
            if let Primitive::Callback(callback) = &mut primitives[index].primitive {
                callback.callback = Arc::new(VideoSlot);
            }
        }
        if self.wayland && !window.is_maximized() && window.fullscreen().is_none() {
            self.extras.lock().unwrap().round(self.painter.gl(), self.size, CORNER * pixels_per_point);
        }
        window.pre_present_notify();
        if let Err(error) = self.surface.swap_buffers(&self.context) {
            log::warn!("Showing a drawn window failed: {error}");
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // Its textures belong to this window's context.
        if self.context.make_current(&self.surface).is_ok() {
            self.painter.destroy();
        }
    }
}
