//! The activity's side: Android's native window, an OpenGL ES context on it, and egui drawn into it.
//!
//! Android takes the window away when the activity goes to the background (`suspended`) and gives a new one when
//! it comes back (`resumed`): the GL surface follows the window, while the context and the painter's textures stay.

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use glutin::config::{Config, ConfigTemplateBuilder};
use glutin::context::{ContextApi, ContextAttributesBuilder, NotCurrentContext, PossiblyCurrentContext, Version};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::prelude::{NotCurrentGlContext, PossiblyCurrentGlContext};
use glutin::surface::{GlSurface, Surface, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::platform::android::activity::AndroidApp;
use winit::platform::android::EventLoopBuilderExtAndroid;
use winit::raw_window_handle::HasWindowHandle;
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

use crate::jvm;
use crate::ui::{self, Action, Insets, Linked, Nav, View};

/// How long what Android said is trusted. It changes only in Android's settings, so it is asked again whenever
/// Lumen comes back to the front, and at most this often while drawing.
const ANDROID_CHECK: Duration = Duration::from_secs(2);

/// What Android says about itself and Lumen.
#[derive(Clone, Copy)]
struct Said {
    at: Instant,
    /// Whether Lumen may read notifications.
    notification_access: bool,
    /// The screen's highest refresh rate now: the screen's settings and Power saving change it.
    max_fps: u32,
    restricted_settings: bool,
}

impl Said {
    fn now() -> Said {
        Said {
            at: Instant::now(),
            notification_access: jvm::call_bool("notificationAccess", "()Z", &[]).unwrap_or(false),
            max_fps: jvm::call_int("maxFps", "()I", &[]).unwrap_or(0).max(0) as u32,
            restricted_settings: jvm::call_bool("restrictsSettings", "()Z", &[]).unwrap_or(false),
        }
    }
}

/// Something outside the event loop changed what the window shows.
#[derive(Debug)]
pub enum Wake {
    Redraw,
}

static WAKE: OnceLock<Mutex<EventLoopProxy<Wake>>> = OnceLock::new();

/// Asks the window to draw again, from any thread.
pub fn redraw() {
    if let Some(proxy) = WAKE.get() {
        let _ = proxy.lock().unwrap().send_event(Wake::Redraw);
    }
}

/// The space the system bars, cutout and keyboard take at each edge, in pixels: left, top, right, bottom.
static INSETS: [AtomicI32; 4] = [AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0)];

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_LumenActivity_setInsets(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
    left: jni::sys::jint,
    top: jni::sys::jint,
    right: jni::sys::jint,
    bottom: jni::sys::jint,
) {
    for (slot, value) in INSETS.iter().zip([left, top, right, bottom]) {
        slot.store(value.max(0), Ordering::Relaxed);
    }
    redraw();
}

/// Android calls this on the activity's own thread once the library is loaded.
#[no_mangle]
fn android_main(app: AndroidApp) {
    crate::logging();
    log::info!("Lumen {} starting", env!("CARGO_PKG_VERSION"));
    let event_loop = match EventLoop::<Wake>::with_user_event().with_android_app(app.clone()).build() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            log::error!("No event loop: {error}");
            return;
        }
    };
    let _ = WAKE.set(Mutex::new(event_loop.create_proxy()));
    if let Some(core) = crate::core::get() {
        core.on_change(redraw);
    }
    // Android's "Remove animations" sets the animator scale to 0: transitions then finish at once.
    lumen_kit::ui::theme::set_animations_on(jvm::call_bool("animationsOn", "()Z", &[]).unwrap_or(true));
    let mut phone = Phone {
        app,
        gl: None,
        view: None,
        egui: egui::Context::default(),
        nav: Nav::default(),
        said: None,
    };
    if let Err(error) = event_loop.run_app(&mut phone) {
        log::error!("Event loop ended: {error}");
    }
}

/// What lasts while the activity is alive: the GL config and context.
struct Gl {
    config: Config,
    /// Current while there is a window, not current in between.
    context: Option<PossiblyCurrentContext>,
    idle: Option<NotCurrentContext>,
    painter: Option<egui_glow::Painter>,
}

/// What lasts while the activity is in front: its window and the surface drawn on it.
struct Surface_ {
    window: Arc<Window>,
    surface: Surface<WindowSurface>,
    input: egui_winit::State,
}

struct Phone {
    #[allow(dead_code)]
    app: AndroidApp,
    gl: Option<Gl>,
    view: Option<Surface_>,
    egui: egui::Context,
    nav: Nav,
    said: Option<Said>,
}

impl Phone {
    fn open_view(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let attributes = Window::default_attributes().with_title("Lumen");
        let (window, config) = match &self.gl {
            Some(gl) => {
                let window = glutin_winit::finalize_window(event_loop, attributes, &gl.config).map_err(|error| error.to_string())?;
                (window, gl.config.clone())
            }
            None => {
                let template = ConfigTemplateBuilder::new().with_alpha_size(8);
                let (window, config) = DisplayBuilder::new()
                    .with_window_attributes(Some(attributes))
                    .build(event_loop, template, |mut configs| configs.next().expect("an EGL config"))
                    .map_err(|error| error.to_string())?;
                (window.ok_or("no window")?, config)
            }
        };
        let window = Arc::new(window);
        if self.gl.is_none() {
            let raw = window.window_handle().ok().map(|handle| handle.as_raw());
            let attributes = ContextAttributesBuilder::new().with_context_api(ContextApi::Gles(Some(Version::new(3, 0)))).build(raw);
            let context = unsafe { config.display().create_context(&config, &attributes) }.map_err(|error| error.to_string())?;
            self.gl = Some(Gl { config: config.clone(), context: None, idle: Some(context), painter: None });
            lumen_kit::ui::theme::install(&self.egui);
            lumen_kit::ui::brand::install(&self.egui);
        }
        let gl = self.gl.as_mut().unwrap();
        let attributes = window.build_surface_attributes(Default::default()).map_err(|error| error.to_string())?;
        let surface = unsafe { config.display().create_window_surface(&config, &attributes) }.map_err(|error| error.to_string())?;
        let context = gl.idle.take().ok_or("context in use")?.make_current(&surface).map_err(|error| error.to_string())?;
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::new(1).unwrap()));
        if gl.painter.is_none() {
            let glow = unsafe { egui_glow::glow::Context::from_loader_function_cstr(|name| config.display().get_proc_address(name)) };
            gl.painter = Some(egui_glow::Painter::new(Arc::new(glow), "", None, false).map_err(|error| error.to_string())?);
        }
        gl.context = Some(context);
        let input = egui_winit::State::new(self.egui.clone(), egui::ViewportId::ROOT, &window, Some(window.scale_factor() as f32), None, None);
        self.view = Some(Surface_ { window, surface, input });
        Ok(())
    }

    fn close_view(&mut self) {
        self.view = None;
        if let Some(gl) = &mut self.gl {
            if let Some(context) = gl.context.take() {
                gl.idle = context.make_not_current().ok();
            }
        }
    }

    fn draw(&mut self) {
        let Some(view) = &mut self.view else { return };
        let Some(gl) = &mut self.gl else { return };
        let (Some(context), Some(painter)) = (&gl.context, &mut gl.painter) else { return };
        let scale = view.window.scale_factor() as f32;
        let [left, top, right, bottom] = INSETS.each_ref().map(|slot| slot.load(Ordering::Relaxed) as f32 / scale);
        let insets = Insets { left, top, right, bottom };
        let input = view.input.take_egui_input(&view.window);
        let core = crate::core::get();
        let said = match self.said {
            Some(said) if said.at.elapsed() < ANDROID_CHECK => said,
            _ => *self.said.insert(Said::now()),
        };
        let shown = screen_view(said);
        let nav = &mut self.nav;
        let mut action = None;
        let output = self.egui.run_ui(input, |ui| action = ui::draw(ui, insets, nav, &shown));
        match (action, core) {
            (Some(Action::Share), Some(core)) => {
                if !crate::share::request(core) {
                    core.change(|state| state.problem = Some("Could not ask Android to share the screen.".into()));
                }
            }
            (Some(Action::Stop), Some(_)) => crate::share::stop(),
            (Some(Action::Change(change)), Some(core)) => core.change_settings(change),
            (Some(Action::NotificationAccess), _) => {
                // Asked again when the person comes back from Android's page.
                self.said = None;
                jvm::call("openNotificationAccess", "()V", &[]);
            }
            (Some(Action::CopyLink), Some(core)) => {
                if let Some(url) = core.url() {
                    call_with_texts("copyLink", &[&url]);
                }
            }
            (Some(Action::SendLink), Some(core)) => {
                if let Some(url) = core.url() {
                    call_with_texts("sendLink", &[&url, &core.store.get().pin]);
                }
            }
            (Some(Action::Play(pc)), Some(core)) => crate::speaker::tell(core, &pc, true),
            (Some(Action::PlayNow), Some(_)) => crate::speaker::play_now(),
            (Some(Action::StopPlaying), Some(core)) => crate::speaker::stop(core),
            (Some(Action::Present), _) => {
                jvm::call("openPresentation", "()V", &[]);
            }
            (Some(Action::Update), Some(core)) => crate::updates::install(core),
            (Some(Action::Accessibility), _) => {
                jvm::call("openAccessibility", "()V", &[]);
            }
            (Some(Action::AppInfo), _) => {
                jvm::call("openAppInfo", "()V", &[]);
            }
            _ => {}
        }
        view.input.handle_platform_output(&view.window, output.platform_output);
        let size = view.window.inner_size();
        let primitives = self.egui.tessellate(output.shapes, output.pixels_per_point);
        let mut textures = output.textures_delta;
        let background = lumen_kit::ui::theme::BG.to_normalized_gamma_f32();
        painter.clear([size.width, size.height], background);
        painter.paint_and_update_textures([size.width, size.height], output.pixels_per_point, &primitives, &mut textures);
        if let Err(error) = view.surface.swap_buffers(context) {
            log::warn!("Swap failed: {error}");
        }
        let repaint = output.viewport_output.get(&egui::ViewportId::ROOT).map(|viewport| viewport.repaint_delay);
        if repaint.is_some_and(|delay| delay.is_zero()) {
            view.window.request_redraw();
        }
    }
}

/// Calls a method of Bridge that takes only texts.
fn call_with_texts(method: &str, texts: &[&str]) {
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let texts = texts.iter().map(|text| env.new_string(text)).collect::<Result<Vec<_>, _>>()?;
        let args: Vec<_> = texts.iter().map(|text| jni::objects::JValue::Object(text)).collect();
        env.call_static_method(class, method, format!("({})V", "Ljava/lang/String;".repeat(args.len())), &args)?;
        Ok(())
    });
}

/// What the screens show, read from the core.
fn screen_view(said: Said) -> View {
    let Some(core) = crate::core::get() else {
        return View { problem: Some("Lumen did not start.".into()), ..View::default() };
    };
    let state = core.state();
    View {
        sharing: core.sharing(),
        url: core.url(),
        viewers: state.viewers.iter().map(|viewer| viewer.pc.clone().unwrap_or_else(|| viewer.address.to_string())).collect(),
        problem: state.problem,
        settings: core.store.get(),
        linked: state.linked.iter().map(|linked| Linked { id: linked.pc.clone(), name: linked.name.clone(), plays: linked.plays }).collect(),
        speaker: state.speaker.map(|speaker| (speaker.name, speaker.speaking)),
        presenting: state.presenting,
        update: state.update,
        control: *core.control.borrow(),
        restricted_settings: said.restricted_settings,
        meter: state.meter,
        status: core.link_state().status,
        notification_access: said.notification_access,
        max_fps: said.max_fps,
        now_ms: crate::signal::now_ms(),
    }
}

impl ApplicationHandler<Wake> for Phone {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::Wait);
        if let Err(error) = self.open_view(event_loop) {
            log::error!("Could not open the window: {error}");
            return;
        }
        // Coming back, perhaps from Android's settings.
        self.said = None;
        if let Some(core) = crate::core::get() {
            crate::updates::check(core);
        }
        if let Some(view) = &self.view {
            view.window.request_redraw();
        }
    }

    fn suspended(&mut self, _event_loop: &ActiveEventLoop) {
        self.close_view();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: Wake) {
        match event {
            Wake::Redraw => {
                if let Some(view) = &self.view {
                    view.window.request_redraw();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(view) = &mut self.view else { return };
        let response = view.input.on_window_event(&view.window, &event);
        match event {
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(size) => {
                if let (Some(gl), Some(width), Some(height)) = (&self.gl, NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    if let Some(context) = &gl.context {
                        view.surface.resize(context, width, height);
                    }
                }
                view.window.request_redraw();
            }
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat && event.logical_key == Key::Named(NamedKey::BrowserBack) =>
            {
                // Back goes up a screen; on the home screen it leaves, keeping Lumen running.
                let now = self.egui.input(|input| input.time);
                if !self.nav.back(now) {
                    jvm::call("leave", "()V", &[]);
                }
                view.window.request_redraw();
            }
            _ => {
                if response.repaint {
                    view.window.request_redraw();
                }
            }
        }
    }
}
