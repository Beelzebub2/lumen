//! A window and everything it is drawn with: its swap chain, the interface's painter and the phone's picture.

use std::sync::Arc;

use egui::{ClippedPrimitive, TexturesDelta};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

use super::painter::Painter;
use super::surface::Surface;
use super::video::{Frame, VideoBlit};
use super::Gpu;
use crate::system;
use crate::ui::theme::BG;

pub struct Canvas {
    surface: Surface,
    painter: Painter,
    blit: VideoBlit,
    gpu: Arc<Gpu>,
}

impl Canvas {
    /// Opens a window without a system frame, out of sight, and gets ready to draw on it.
    pub fn open(event_loop: &ActiveEventLoop, gpu: &Arc<Gpu>, attributes: WindowAttributes) -> Result<(Arc<Window>, Canvas), String> {
        use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
        let attributes = attributes.with_undecorated_shadow(true).with_corner_preference(CornerPreference::Round);
        let window = Arc::new(event_loop.create_window(attributes).map_err(|error| error.to_string())?);
        let hwnd = system::hwnd(&window).ok_or("no window handle")?;
        let size = window.inner_size();
        let surface = Surface::new(gpu, hwnd, size.width.max(1), size.height.max(1)).map_err(|error| error.to_string())?;
        let painter = Painter::new(Arc::clone(gpu)).map_err(|error| error.to_string())?;
        Ok((window, Canvas { surface, painter, blit: VideoBlit::default(), gpu: Arc::clone(gpu) }))
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.blit.release_output();
        if let Err(error) = self.surface.resize(width.max(1), height.max(1)) {
            log::warn!("Resize failed: {error}");
        }
    }

    /// Draws the interface and shows it, with `video` where the interface left a [`super::VideoSlot`].
    pub fn paint(&mut self, _window: &Window, pixels_per_point: f32, primitives: &mut [ClippedPrimitive], mut textures: TexturesDelta, video: Option<&Frame>) {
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
        let result = self.painter.paint(&target.view, surface_size, pixels_per_point, primitives, |rect| {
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
    }
}
