//! The activity's side: Android's native window, an OpenGL ES context on it, and egui drawn into it.
//!
//! Android takes the window away when the activity goes to the background (`TerminateWindow`) and gives a new one
//! when it comes back (`InitWindow`): the GL surface follows the window, while the context and the painter's
//! textures stay. The activity itself can end while Lumen keeps sharing or stays linked, for example when the person
//! swipes it away in Recents. Then `android_main` returns, and Android calls it again for the next activity. That is
//! why there is no winit here: it ignores the activity's end, which hangs the app, and starts only once per process.

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use android_activity::input::{InputEvent, KeyAction, Keycode, MotionAction};
use android_activity::{AndroidApp, AndroidAppWaker, InputStatus, MainEvent, PollEvent};
use glutin::config::{Config, ConfigTemplateBuilder};
use glutin::context::{ContextApi, ContextAttributesBuilder, NotCurrentContext, PossiblyCurrentContext, Version};
use glutin::display::{Display, DisplayApiPreference, GetGlDisplay, GlDisplay};
use glutin::prelude::{NotCurrentGlContext, PossiblyCurrentGlContext};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use lumen_kit::ui::form::Sizes;
use lumen_link::message::Look;
use ndk::native_window::NativeWindow;
use raw_window_handle::{AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle};

use crate::core::Core;
use crate::ui::{self, Action, Insets, Linked, Nav, Need, Screen, Speaker, View};
use crate::{apps, jvm};

/// How long what Android said is trusted. It changes only in Android's settings, so it is asked again whenever
/// Lumen comes back to the front, and at most this often while drawing.
const ANDROID_CHECK: Duration = Duration::from_secs(2);
/// How tall this phone's own wallpaper preview is loaded on the home screen.
const WALLPAPER_SIDE: i32 = 640;

/// What Android says about itself and Lumen.
#[derive(Clone, Copy)]
struct Said {
    at: Instant,
    /// Whether Lumen may read notifications.
    notification_access: bool,
    screenshot_access: bool,
    /// The screen's highest refresh rate now: the screen's settings and Power saving change it.
    max_fps: u32,
    restricted_settings: bool,
    turns_itself_on: bool,
    samsung: bool,
    battery_restricted: bool,
    allowed: [bool; Need::ALL.len()],
}

impl Said {
    fn now() -> Said {
        Said {
            at: Instant::now(),
            notification_access: jvm::call_bool("notificationAccess", "()Z", &[]).unwrap_or(false),
            screenshot_access: jvm::call_bool("screenshotAccess", "()Z", &[]).unwrap_or(false),
            max_fps: jvm::call_int("maxFps", "()I", &[]).unwrap_or(0).max(0) as u32,
            restricted_settings: jvm::call_bool("restrictsSettings", "()Z", &[]).unwrap_or(false),
            turns_itself_on: jvm::call_bool("turnsItselfOn", "()Z", &[]).unwrap_or(false),
            samsung: jvm::call_bool("isSamsung", "()Z", &[]).unwrap_or(false),
            battery_restricted: !jvm::call_bool("batteryUnrestricted", "()Z", &[]).unwrap_or(true),
            allowed: Need::ALL.map(allowed),
        }
    }
}

fn allowed(need: Need) -> bool {
    jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let need = env.new_string(need.id())?;
        env.call_static_method(class, "allowed", "(Ljava/lang/String;)Z", &[jni::objects::JValue::Object(&need)])?.z()
    })
    .unwrap_or(false)
}

/// Wakes the loop of the activity that started last.
static WAKER: Mutex<Option<AndroidAppWaker>> = Mutex::new(None);

/// Asks the window to draw again, from any thread.
pub fn redraw() {
    if let Some(waker) = &*WAKER.lock().unwrap() {
        waker.wake();
    }
}

/// Back was pressed or swiped, and the loop has yet to act on it.
static BACK: AtomicBool = AtomicBool::new(false);

/// The first Android version that reports Back to the activity. It may send the key as well.
const REPORTS_BACK: i32 = 33;

/// The first Android version where an app can offer its Quick Settings tile.
const ADDS_TILE: i32 = 33;

/// Android reports Back, pressed or swiped.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_LumenActivity_back(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    BACK.store(true, Ordering::Relaxed);
    redraw();
}

/// Lumen was opened for the page about its accessibility service, which the loop has yet to show.
static SHOW_ACCESS: AtomicBool = AtomicBool::new(false);

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_LumenActivity_showAccess(_env: jni::JNIEnv, _class: jni::objects::JClass) {
    SHOW_ACCESS.store(true, Ordering::Relaxed);
    redraw();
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

/// Runs for as long as one activity lives, on a thread of its own.
#[no_mangle]
fn android_main(app: AndroidApp) {
    crate::logging();
    log::info!("PhoneDeskSync {} starting", env!("CARGO_PKG_VERSION"));
    *WAKER.lock().unwrap() = Some(app.create_waker());
    static LISTEN: Once = Once::new();
    if let Some(core) = crate::core::get() {
        LISTEN.call_once(|| core.on_change(redraw));
    }
    // Android's "Remove animations" sets the animator scale to 0: transitions then finish at once.
    lumen_kit::ui::theme::set_animations_on(jvm::call_bool("animationsOn", "()Z", &[]).unwrap_or(true));
    let (wallpaper_tx, wallpaper_rx) = std::sync::mpsc::channel();
    let (pc_wallpaper_tx, pc_wallpaper_rx) = std::sync::mpsc::channel();
    let look_watch = crate::core::get().map(Core::watch_look);
    let pc_wallpapers_watch = crate::core::get().map(Core::watch_pc_wallpapers);
    let mut phone = Phone {
        gl: None,
        view: None,
        egui: egui::Context::default(),
        nav: Nav::default(),
        said: None,
        look: None,
        look_watch,
        wallpaper_asked: None,
        wallpaper: None,
        wallpaper_tx,
        wallpaper_rx,
        pc_wallpapers_watch,
        pc_wallpaper_asked: std::collections::HashMap::new(),
        pc_wallpapers: std::collections::HashMap::new(),
        pc_wallpaper_tx,
        pc_wallpaper_rx,
        lists_apps: false,
        started: Instant::now(),
        events: Vec::new(),
        touch: None,
        focused: false,
        draw_at: None,
    };
    phone.run(&app);
    *WAKER.lock().unwrap() = None;
    log::info!("The window is closed for good");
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
struct Front {
    window: NativeWindow,
    surface: Surface<WindowSurface>,
}

struct Phone {
    gl: Option<Gl>,
    view: Option<Front>,
    egui: egui::Context,
    nav: Nav,
    said: Option<Said>,
    /// What this phone looks like, asked again each time the window opens: the wallpaper may have changed.
    look: Option<Look>,
    look_watch: Option<tokio::sync::watch::Receiver<u64>>,
    wallpaper_asked: Option<u32>,
    wallpaper: Option<(u32, Arc<egui::ColorImage>)>,
    wallpaper_tx: std::sync::mpsc::Sender<(u32, Option<Arc<egui::ColorImage>>)>,
    wallpaper_rx: std::sync::mpsc::Receiver<(u32, Option<Arc<egui::ColorImage>>)>,
    pc_wallpapers_watch: Option<tokio::sync::watch::Receiver<u64>>,
    pc_wallpaper_asked: std::collections::HashMap<String, u64>,
    pc_wallpapers: std::collections::HashMap<String, (u64, Arc<egui::ColorImage>)>,
    pc_wallpaper_tx: std::sync::mpsc::Sender<(String, u64, Option<Arc<egui::ColorImage>>)>,
    pc_wallpaper_rx: std::sync::mpsc::Receiver<(String, u64, Option<Arc<egui::ColorImage>>)>,
    /// The page that lists the phone's apps is open.
    lists_apps: bool,
    started: Instant,
    /// Input since the last drawing.
    events: Vec<egui::Event>,
    /// The finger that acts as egui's pointer.
    touch: Option<i32>,
    focused: bool,
    /// When to draw next; not at all while nothing changes.
    draw_at: Option<Instant>,
}

impl Phone {
    /// Handles Android's events and draws, until the activity ends.
    fn run(&mut self, app: &AndroidApp) {
        let mut ended = false;
        while !ended {
            let wait = match (self.draw_at, &self.view) {
                (Some(at), Some(_)) => Some(at.saturating_duration_since(Instant::now())),
                _ => None,
            };
            app.poll_events(wait, |event| match event {
                PollEvent::Wake => self.draw_soon(),
                PollEvent::Main(MainEvent::Destroy) => ended = true,
                PollEvent::Main(event) => self.on_main(app, event),
                _ => {}
            });
            if ended {
                break;
            }
            let scale = scale(app);
            self.read_input(app, scale);
            if BACK.swap(false, Ordering::Relaxed) {
                self.back();
            }
            if SHOW_ACCESS.swap(false, Ordering::Relaxed) {
                self.nav.show(Screen::Access, self.started.elapsed().as_secs_f64());
                self.draw_soon();
            }
            if self.draw_at.is_some_and(|at| at <= Instant::now()) {
                self.draw_at = None;
                self.draw(scale);
            }
        }
        self.close();
    }

    fn on_main(&mut self, app: &AndroidApp, event: MainEvent) {
        match event {
            MainEvent::InitWindow { .. } => {
                let Some(window) = app.native_window() else { return };
                if let Err(error) = self.open_view(window) {
                    log::error!("Could not open the window: {error}");
                }
                if self.look.is_none() {
                    self.refresh_look();
                }
                self.sync_pc_wallpapers();
                #[cfg(not(feature = "play-distribution"))]
                if let Some(core) = crate::core::get() {
                    crate::updates::check(core);
                }
                self.draw_soon();
            }
            MainEvent::TerminateWindow { .. } => self.close_view(),
            // Coming back, perhaps from Android's settings.
            MainEvent::Resume { .. } => {
                self.said = None;
                self.refresh_look();
                self.sync_pc_wallpapers();
                if let Some(core) = crate::core::get() {
                    core.looked_at();
                }
                // Perhaps with an app more, or one fewer: the next drawing reads them again.
                self.lists_apps = false;
                self.draw_soon();
            }
            MainEvent::GainedFocus => self.focus(true),
            MainEvent::LostFocus => self.focus(false),
            MainEvent::WindowResized { .. }
            | MainEvent::RedrawNeeded { .. }
            | MainEvent::ContentRectChanged { .. }
            | MainEvent::ConfigChanged { .. } => self.draw_soon(),
            _ => {}
        }
    }

    fn refresh_look(&mut self) {
        self.look = crate::link::look();
        let wanted = self.look.as_ref().and_then(|look| look.wallpaper);
        let Some(id) = wanted else {
            self.wallpaper_asked = None;
            self.wallpaper = None;
            return;
        };
        if self.wallpaper_asked == Some(id) {
            return;
        }
        self.wallpaper_asked = Some(id);
        if self.wallpaper.as_ref().is_some_and(|(loaded, _)| *loaded != id) {
            self.wallpaper = None;
        }
        let tx = self.wallpaper_tx.clone();
        let spawned = std::thread::Builder::new().name("lumen-wallpaper".into()).spawn(move || {
            let image = wallpaper_pixels(id, WALLPAPER_SIDE).map(Arc::new);
            let _ = tx.send((id, image));
            redraw();
        });
        if let Err(error) = spawned {
            log::warn!("Can't load the wallpaper: {error}");
        }
    }

    fn sync_pc_wallpapers(&mut self) {
        let Some(core) = crate::core::get() else { return };
        let current = core.pc_wallpapers();
        self.pc_wallpaper_asked.retain(|id, _| current.contains_key(id));
        self.pc_wallpapers.retain(|id, _| current.contains_key(id));
        for (pc_id, (version, bytes)) in current {
            if self.pc_wallpaper_asked.get(&pc_id) == Some(&version) {
                continue;
            }
            self.pc_wallpaper_asked.insert(pc_id.clone(), version);
            let tx = self.pc_wallpaper_tx.clone();
            let spawned = std::thread::Builder::new().name("lumen-pc-wp".into()).spawn(move || {
                let image = decode_picture_bytes(&bytes, WALLPAPER_SIDE).map(Arc::new);
                let _ = tx.send((pc_id, version, image));
                redraw();
            });
            if let Err(error) = spawned {
                log::warn!("Can't decode PC wallpaper: {error}");
            }
        }
    }

    fn draw_soon(&mut self) {
        self.draw_at = Some(Instant::now());
    }

    fn focus(&mut self, focused: bool) {
        self.focused = focused;
        self.events.push(egui::Event::WindowFocused(focused));
        self.draw_soon();
    }

    /// Goes up a screen. On the home screen it leaves, keeping Lumen running.
    fn back(&mut self) {
        if !self.nav.back(self.started.elapsed().as_secs_f64()) {
            jvm::call("leave", "()V", &[]);
        }
        self.draw_soon();
    }

    fn read_input(&mut self, app: &AndroidApp, scale: f32) {
        let Ok(mut inputs) = app.input_events_iter() else { return };
        let (mut back, mut any) = (false, false);
        while inputs.next(|event| {
            any = true;
            match event {
                InputEvent::MotionEvent(motion) => {
                    let phase = match motion.action() {
                        MotionAction::Down | MotionAction::PointerDown => egui::TouchPhase::Start,
                        MotionAction::Move => egui::TouchPhase::Move,
                        MotionAction::Up | MotionAction::PointerUp => egui::TouchPhase::End,
                        MotionAction::Cancel => egui::TouchPhase::Cancel,
                        _ => return InputStatus::Unhandled,
                    };
                    let lone = matches!(phase, egui::TouchPhase::Start | egui::TouchPhase::End).then(|| motion.pointer_index());
                    for pointer in motion.pointers().filter(|pointer| lone.is_none_or(|index| pointer.pointer_index() == index)) {
                        self.on_touch(pointer.pointer_id(), phase, egui::pos2(pointer.x() / scale, pointer.y() / scale));
                    }
                    InputStatus::Handled
                }
                InputEvent::KeyEvent(key) if key.key_code() == Keycode::Back => {
                    back |= AndroidApp::sdk_version() < REPORTS_BACK && key.action() == KeyAction::Down && key.repeat_count() == 0;
                    InputStatus::Handled
                }
                // The volume keys, for one, are Android's.
                _ => InputStatus::Unhandled,
            }
        }) {}
        if any {
            self.draw_soon();
        }
        if back {
            self.back();
        }
    }

    /// Tells egui about a finger, and lets the first one down act as its pointer.
    fn on_touch(&mut self, finger: i32, phase: egui::TouchPhase, pos: egui::Pos2) {
        self.events.push(egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId::from(finger as u64),
            phase,
            pos,
            force: None,
        });
        if self.touch.is_some_and(|touch| touch != finger) {
            return;
        }
        let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        match phase {
            egui::TouchPhase::Start => {
                self.touch = Some(finger);
                self.events.extend([egui::Event::PointerMoved(pos), press(true)]);
            }
            egui::TouchPhase::Move => self.events.push(egui::Event::PointerMoved(pos)),
            egui::TouchPhase::End => {
                self.touch = None;
                self.events.extend([press(false), egui::Event::PointerGone]);
            }
            egui::TouchPhase::Cancel => {
                self.touch = None;
                self.events.push(egui::Event::PointerGone);
            }
        }
    }

    fn open_view(&mut self, window: NativeWindow) -> Result<(), String> {
        let text = |error: glutin::error::Error| error.to_string();
        let raw = RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(window.ptr().cast()));
        if self.gl.is_none() {
            let display = RawDisplayHandle::Android(AndroidDisplayHandle::new());
            let display = unsafe { Display::new(display, DisplayApiPreference::Egl) }.map_err(text)?;
            let template = ConfigTemplateBuilder::new().with_alpha_size(8).compatible_with_native_window(raw).build();
            let config = unsafe { display.find_configs(template) }.map_err(text)?.next().ok_or("no EGL config")?;
            let attributes = ContextAttributesBuilder::new().with_context_api(ContextApi::Gles(Some(Version::new(3, 0)))).build(Some(raw));
            let context = unsafe { display.create_context(&config, &attributes) }.map_err(text)?;
            self.gl = Some(Gl { config, context: None, idle: Some(context), painter: None });
            lumen_kit::ui::theme::install(&self.egui);
            lumen_kit::ui::brand::install(&self.egui);
        }
        let gl = self.gl.as_mut().unwrap();
        let display = gl.config.display();
        let [width, height] = size(&window).ok_or("the window has no size")?;
        let attributes = SurfaceAttributesBuilder::<WindowSurface>::new().build(raw, width, height);
        let surface = unsafe { display.create_window_surface(&gl.config, &attributes) }.map_err(text)?;
        let context = gl.idle.take().ok_or("context in use")?.make_current(&surface).map_err(text)?;
        let _ = surface.set_swap_interval(&context, SwapInterval::Wait(NonZeroU32::MIN));
        if gl.painter.is_none() {
            let glow = unsafe { egui_glow::glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name)) };
            gl.painter = Some(egui_glow::Painter::new(Arc::new(glow), "", None, true).map_err(|error| error.to_string())?);
        }
        gl.context = Some(context);
        self.view = Some(Front { window, surface });
        Ok(())
    }

    /// Frees what was drawn with, as the activity ends.
    fn close(&mut self) {
        self.close_view();
        apps::close();
        let Some(Gl { idle: Some(context), painter: Some(mut painter), .. }) = self.gl.take() else { return };
        // The textures go with the context; the painter wants to hear it first, which takes a current context.
        let NotCurrentContext::Egl(context) = context;
        if let Ok(_current) = context.make_current_surfaceless() {
            painter.destroy();
        }
    }

    fn close_view(&mut self) {
        self.view = None;
        if let Some(gl) = &mut self.gl {
            if let Some(context) = gl.context.take() {
                gl.idle = context.make_not_current().ok();
            }
        }
    }

    fn draw(&mut self, scale: f32) {
        if self.view.is_none() {
            return;
        }
        let look_changed = self.look_watch.as_mut().is_some_and(|watch| {
            let changed = watch.has_changed().unwrap_or(false);
            if changed {
                let _ = watch.borrow_and_update();
            }
            changed
        });
        if look_changed {
            self.refresh_look();
        }
        while let Ok((id, image)) = self.wallpaper_rx.try_recv() {
            if self.look.as_ref().and_then(|look| look.wallpaper) == Some(id) {
                self.wallpaper = image.map(|image| (id, image));
            }
        }
        let pc_wp_changed = self.pc_wallpapers_watch.as_mut().is_some_and(|watch| {
            let changed = watch.has_changed().unwrap_or(false);
            if changed {
                let _ = watch.borrow_and_update();
            }
            changed
        });
        if pc_wp_changed {
            self.sync_pc_wallpapers();
        }
        while let Ok((pc_id, version, image)) = self.pc_wallpaper_rx.try_recv() {
            if self.pc_wallpaper_asked.get(&pc_id) == Some(&version) {
                match image {
                    Some(image) => {
                        self.pc_wallpapers.insert(pc_id, (version, image));
                    }
                    None => {
                        self.pc_wallpapers.remove(&pc_id);
                    }
                }
            }
        }
        let Some(view) = &self.view else { return };
        let Some(gl) = &mut self.gl else { return };
        let (Some(context), Some(painter)) = (&gl.context, &mut gl.painter) else { return };
        let Some([width, height]) = size(&view.window) else { return };
        view.surface.resize(context, width, height);
        let pixels = [width.get(), height.get()];
        let [left, top, right, bottom] = INSETS.each_ref().map(|slot| slot.load(Ordering::Relaxed) as f32 / scale);
        let insets = Insets { left, top, right, bottom };
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(pixels[0] as f32, pixels[1] as f32) / scale)),
            time: Some(self.started.elapsed().as_secs_f64()),
            focused: self.focused,
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
        let core = crate::core::get();
        let said = match self.said {
            Some(said) if said.at.elapsed() < ANDROID_CHECK => said,
            _ => *self.said.insert(Said::now()),
        };
        let shown = View { look: self.look.clone(), wallpaper: self.wallpaper.clone(), pc_wallpapers: self.pc_wallpapers.clone(), ..screen_view(said) };
        let nav = &mut self.nav;
        let mut action = None;
        let output = self.egui.run_ui(input, |ui| action = ui::draw(ui, insets, nav, &shown));
        let lists_apps = self.nav.screen() == Screen::Apps;
        if lists_apps != std::mem::replace(&mut self.lists_apps, lists_apps) {
            if lists_apps {
                apps::open((Sizes::TOUCH.tile * scale).round() as u32);
            } else {
                apps::close();
            }
        }
        match (action, core) {
            (Some(Action::Share), Some(core)) => {
                if !crate::share::request() {
                    core.change(|state| state.problem = Some("Could not ask Android to share the screen.".into()));
                }
            }
            (Some(Action::Stop), Some(_)) => crate::share::stop(),
            (Some(Action::Change(change)), Some(core)) => {
                let before = core.store.get();
                core.change_settings(change);
                let now = core.store.get();
                // Turning one on asks Android right away.
                let on = |settings: &crate::store::Settings| [settings.photos, settings.storage, settings.texts, settings.calls, settings.wallpaper];
                let turned_on = Need::ALL.into_iter().find(|need| on(&now)[*need as usize] && !on(&before)[*need as usize]);
                if let Some(need) = turned_on.filter(|need| !said.allowed[*need as usize]) {
                    self.said = None;
                    jvm::tell("allow", &[need.id()]);
                }
            }
            (Some(Action::Allow(need)), _) => {
                self.said = None;
                jvm::tell("allow", &[need.id()]);
            }
            (Some(Action::Remote(pc)), _) => {
                jvm::tell("openRemote", &[&pc]);
            }
            (Some(Action::Desk(pc)), _) => {
                jvm::tell("openDesk", &[&pc]);
            }
            (Some(Action::Media { pc, player, action }), _) => crate::shelf::remote(&pc, lumen_link::Message::MediaDo { player, action, at: None }),
            (Some(Action::RemoteOn(pc)), Some(core)) => crate::remote::turn_on_ours(core, pc),
            (Some(Action::CheckRemoteProviders), Some(core)) => crate::remote::check_google(core),
            (Some(Action::RemoteGoogle(pc)), Some(core)) => crate::remote::turn_on_google(core, pc),
            (Some(Action::RemoteGoogleCode(code)), _) => {
                jvm::tell("openGoogleSignIn", &[&code]);
            }
            (Some(Action::RemoteElsewhere(pc)), _) => {
                jvm::tell("remoteDialog", &[&pc]);
            }
            (Some(Action::RemoteCode(code)), _) => {
                jvm::tell("openSignIn", &[&code, lumen_link::relay::SIGN_IN_PAGE]);
            }
            (Some(Action::RemoteCancel(pc)), Some(core)) => crate::remote::cancel(core, &pc),
            #[cfg(feature = "play-distribution")]
            (Some(Action::DeleteRemoteAccount), _) => {
                jvm::call("openDeleteRemoteAccount", "()V", &[]);
            }
            (Some(Action::NotificationAccess), _) => {
                // Asked again when the person comes back from Android's page.
                self.said = None;
                jvm::call("openNotificationAccess", "()V", &[]);
            }
            (Some(Action::ChooseScreenshots), _) => {
                self.said = None;
                jvm::call("chooseScreenshots", "()V", &[]);
            }
            (Some(Action::ForgetScreenshots), _) => {
                jvm::call("forgetScreenshots", "()V", &[]);
                self.said = None;
            }
            (Some(Action::CopyLink), Some(core)) => {
                if let Some(url) = core.url() {
                    jvm::tell("copyText", &[&url]);
                }
            }
            (Some(Action::SendLink), Some(core)) => {
                if let Some(url) = core.url() {
                    jvm::tell("sendLink", &[&url, &core.store.get().pin]);
                }
            }
            (Some(Action::Play(pc)), Some(core)) => crate::speaker::tell(core, &pc, true),
            (Some(Action::PlayNow), Some(_)) => crate::speaker::play_now(),
            (Some(Action::StopPlaying), Some(core)) => crate::speaker::stop(core),
            (Some(Action::Present), _) => {
                jvm::call("openPresentation", "()V", &[]);
            }
            #[cfg(not(feature = "play-distribution"))]
            (Some(Action::CheckForUpdates), Some(core)) => crate::updates::check_now(core),
            #[cfg(not(feature = "play-distribution"))]
            (Some(Action::Update), Some(core)) => crate::updates::install(core),
            (Some(Action::PrivacyPolicy), _) => {
                jvm::call("openPrivacyPolicy", "()V", &[]);
            }
            (Some(Action::TurnOnControl), _) => {
                jvm::call("turnOnControl", "()V", &[]);
            }
            (Some(Action::CopyKeepCommand), _) => {
                jvm::tell("copyText", &[ui::KEEP_COMMAND]);
            }
            (Some(Action::SendKeepCommand), _) => {
                jvm::tell("sendText", &[ui::KEEP_COMMAND]);
            }
            (Some(Action::Accessibility), _) => {
                jvm::call("openAccessibility", "()V", &[]);
            }
            (Some(Action::AppInfo), _) => {
                jvm::call("openAppInfo", "()V", &[]);
            }
            (Some(Action::BatteryOptimization), _) => {
                self.said = None;
                jvm::call("requestBatteryUnrestricted", "()V", &[]);
            }
            (Some(Action::Add(shortcut)), _) => {
                jvm::call("addShortcut", "(I)V", &[jni::objects::JValue::Int(shortcut as i32)]);
            }
            _ => {}
        }
        let primitives = self.egui.tessellate(output.shapes, output.pixels_per_point);
        let mut textures = output.textures_delta;
        let background = lumen_kit::ui::theme::bg().to_normalized_gamma_f32();
        painter.clear(pixels, background);
        painter.paint_and_update_textures(pixels, output.pixels_per_point, &primitives, &mut textures);
        if let Err(error) = view.surface.swap_buffers(context) {
            log::warn!("Swap failed: {error}");
        }
        // An animation asks for the next picture at once, a slower change for one a little later.
        let delay = output.viewport_output.get(&egui::ViewportId::ROOT).map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        if let Some(at) = Instant::now().checked_add(delay) {
            self.draw_at = Some(self.draw_at.map_or(at, |sooner| sooner.min(at)));
        }
    }
}

/// The phone's own wallpaper pixels as decoded RGBA, loaded on a background thread.
fn wallpaper_pixels(id: u32, side: i32) -> Option<egui::ColorImage> {
    let bytes = jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let number = env.new_string(id.to_string())?;
        let args = [jni::objects::JValue::Object(&number), jni::objects::JValue::Int(side)];
        let pixels = env.call_static_method(class, "wallpaperPixels", "(Ljava/lang/String;I)[B", &args)?.l()?;
        if pixels.is_null() {
            return Ok(None);
        }
        env.convert_byte_array(jni::objects::JByteArray::from(pixels)).map(Some)
    })??;
    ui::decode_rgba(&bytes)
}

/// Decodes a received PC wallpaper (JPEG/PNG) into RGBA pixels on a background thread.
fn decode_picture_bytes(file: &[u8], side: i32) -> Option<egui::ColorImage> {
    let bytes = jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let input = env.byte_array_from_slice(file)?;
        let args = [jni::objects::JValue::Object(&input), jni::objects::JValue::Int(side)];
        let pixels = env.call_static_method(class, "decodePicture", "([BI)[B", &args)?.l()?;
        if pixels.is_null() {
            return Ok(None);
        }
        env.convert_byte_array(jni::objects::JByteArray::from(pixels)).map(Some)
    })??;
    ui::decode_rgba(&bytes)
}

/// How many pixels one of egui's points takes: Android's density, where 160 dots an inch is 1.
fn scale(app: &AndroidApp) -> f32 {
    app.config().density().map_or(1.0, |density| density as f32 / 160.0).max(0.5)
}

/// The window's size in pixels.
fn size(window: &NativeWindow) -> Option<[NonZeroU32; 2]> {
    let side = |pixels: i32| u32::try_from(pixels).ok().and_then(NonZeroU32::new);
    Some([side(window.width())?, side(window.height())?])
}

/// What the screens show.
fn screen_view(said: Said) -> View {
    let Some(core) = crate::core::get() else {
        return View { problem: Some("PhoneDeskSync did not start.".into()), ..View::default() };
    };
    View {
        restricted_settings: said.restricted_settings,
        turns_itself_on: said.turns_itself_on,
        samsung: said.samsung,
        adds_tile: AndroidApp::sdk_version() >= ADDS_TILE,
        notification_access: said.notification_access,
        screenshot_access: said.screenshot_access,
        battery_restricted: said.battery_restricted,
        allowed: said.allowed,
        apps: apps::read(),
        max_fps: said.max_fps,
        ..core_view(core)
    }
}

/// What the core knows, without what Android says.
pub fn core_view(core: &Core) -> View {
    let state = core.state();
    let (access, access_tried) = crate::control::access();
    View {
        sharing: core.sharing(),
        url: core.url(),
        viewers: state.viewers.iter().map(|viewer| viewer.pc.clone().unwrap_or_else(|| viewer.address.to_string())).collect(),
        problem: state.problem,
        settings: core.store.get(),
        linked: state
            .linked
            .into_iter()
            .map(|linked| Linked {
                id: linked.pc,
                name: linked.name,
                plays: linked.plays,
                away: linked.away,
                remote: linked.remote,
                screen: linked.screen,
                player: linked.media.players.into_iter().next(),
            })
            .collect(),
        speaker: state.speaker.map(|speaker| Speaker { id: speaker.pc, name: speaker.name, speaking: speaker.speaking }),
        presenting: state.presenting,
        update: state.update,
        check: state.check,
        control: *core.control.borrow(),
        access,
        access_tried,
        meter: state.meter,
        status: core.link_state().status,
        remote: state.remote,
        google_sign_in: state.google_sign_in,
        now_ms: crate::signal::now_ms(),
        ..View::default()
    }
}
