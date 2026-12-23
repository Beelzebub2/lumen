//! Drawing on Linux: OpenGL ES 3 through EGL, on Wayland and on X11. Every window has a context of its own; what they
//! share is the choice of how pixels are stored, made when the first window opens.

pub mod canvas;
pub mod capture;
pub mod video;

pub use canvas::Canvas;

use std::sync::{Arc, OnceLock};

use glutin::config::{Config, ConfigTemplateBuilder, GlConfig};
use glutin_winit::DisplayBuilder;
use winit::event_loop::ActiveEventLoop;

/// Marks where the phone's picture goes; the window draws it there.
pub struct VideoSlot;

/// The display's way of drawing. It is only known once the window loop runs.
#[derive(Default)]
pub struct Gpu {
    config: OnceLock<Config>,
}

impl Gpu {
    pub fn new() -> Result<Arc<Gpu>, String> {
        Ok(Arc::default())
    }

    fn config(&self, event_loop: &ActiveEventLoop) -> Result<&Config, String> {
        if let Some(config) = self.config.get() {
            return Ok(config);
        }
        // Windows with rounded corners let what is behind them through.
        let clear = |config: &Config| config.supports_transparency().unwrap_or(false) && config.alpha_size() == 8;
        let mut found = None;
        let template = ConfigTemplateBuilder::new().with_alpha_size(8);
        let (_, config) = DisplayBuilder::new()
            .build(event_loop, template, |configs| {
                configs
                    .reduce(|best, config| {
                        let better = (clear(&config), std::cmp::Reverse(config.num_samples())) > (clear(&best), std::cmp::Reverse(best.num_samples()));
                        if better { config } else { best }
                    })
                    .inspect(|config| found = Some(config.num_samples()))
                    .expect("EGL gives at least one way to draw, or an error")
            })
            .map_err(|error| format!("no OpenGL: {error}"))?;
        log::debug!("Drawing with {config:?} ({found:?} samples)");
        Ok(self.config.get_or_init(|| config))
    }
}
