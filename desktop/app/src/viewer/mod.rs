//! A phone's window: the PIN card, the connection status, and the phone's live screen with its controls.
//! It follows the browser viewer (app.js on the phone): the same words, the same reconnect timing and the same
//! way of docking the controls beside the picture instead of over it.

pub mod control;
pub mod decode;

use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Event as InputEvent, Id, Key, Rect, Sense, Stroke, Ui};
use lumen_link::greet::Proof;
use tokio::sync::mpsc::UnboundedSender;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Fullscreen, Window, WindowLevel};

use crate::discovery::Phone;
use crate::gfx::video::Frame;
use crate::media::h264;
use crate::media::recorder::{Recorded, Recorder};
use crate::media::sound::{Output, Player};
use crate::net::session::{self, AudioPacket, Command, End, Event, Media, Path, Refusal, Route, Stats, VideoFrame, Visit, Welcome};
use crate::present::limits::HOME;
use crate::present::{capture, Presenter};
use crate::scene::{self, WALLPAPER};
use crate::shared::Shared;
use crate::store::is_hex;
use crate::sync::link::State as LinkState;
use crate::ui::icons::{self, Icon};
use crate::ui::pulse;
use crate::ui::shell::{self, Shell, TitleAction, TitleBar};
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, IconLook, Kind, Look};
use crate::window::parts::Textures;
use crate::{system, UserEvent};
use control::{Outgoing, Pointer};
use decode::{Counters, Picture};

/// The title bar's height, and the strip of controls beside a docked picture (--title and --strip in CSS).
const TITLE: f32 = 40.0;
const STRIP: f32 = 52.0;
const PIN_LENGTH: usize = 6;
/// Floating controls hide when the mouse rests this long.
const IDLE_AFTER: Duration = Duration::from_millis(2600);
/// How often to look whether the speakers went away.
const SPEAKERS_EVERY: Duration = Duration::from_millis(250);
/// After the phone says hello, the picture should follow within this long.
const LIVE_TIMEOUT: Duration = Duration::from_secs(20);
const TOAST_FOR: Duration = Duration::from_millis(1800);
/// Longer words stay a little longer.
fn toast_for(message: &str) -> Duration {
    TOAST_FOR + Duration::from_millis(45) * message.chars().count().saturating_sub(30).min(100) as u32
}
/// The last picture stays this long while the window changes from the internet to the local network.
const MOVE_TIMEOUT: Duration = Duration::from_secs(8);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LONGEST_RETRY: Duration = Duration::from_secs(5);

/// What stands over the picture: a surface that lets a little of it through.
fn over_picture() -> Color32 {
    surface().gamma_multiply(0.91)
}

#[derive(Clone)]
enum View {
    Gate,
    Status(Status),
    Live,
}

#[derive(Clone)]
struct Status {
    title: String,
    detail: String,
    spinner: bool,
    primary: Option<(String, Action)>,
    /// The "Use a different PIN" or "Forget this phone" button.
    change_pin: bool,
}

#[derive(Clone, Copy)]
enum Action {
    TryAgain,
}

enum Message {
    Event(Event),
    Ended(End),
    Saved(Result<std::path::PathBuf, String>),
    /// The recording with this number is written.
    Recorded(u64, Recorded),
    /// What the system's picker returned: a screen or window to show on the phone, or `None` when it was closed.
    Picked(Option<capture::Item>),
}

/// Hands the session's video to the decoder thread, and to the recorder while there is one.
struct Sink {
    video: std::sync::mpsc::SyncSender<VideoFrame>,
    sound: Arc<Player>,
    recorder: Arc<Mutex<Option<Recorder>>>,
}

impl Media for Sink {
    fn video(&self, frame: VideoFrame) {
        if let Some(recorder) = self.recorder.lock().unwrap().as_ref() {
            recorder.picture(&frame);
        }
        // A full queue means the decoder fell far behind; dropping here asks for a keyframe further on.
        let _ = self.video.try_send(frame);
    }

    fn audio(&self, packet: AudioPacket) {
        if let Some(recorder) = self.recorder.lock().unwrap().as_ref() {
            recorder.sound(&packet);
        }
        self.sound.push_timed(&packet.data, packet.time_100ns);
    }
}

/// Figures for the statistics panel, measured once a second.
#[derive(Default)]
struct Meter {
    at: Option<Instant>,
    decoded: u64,
    replaced: u64,
    shown: u64,
    bytes: u64,
    received_fps: f32,
    shown_fps: f32,
    bitrate: f32,
    lag_total: f64,
    lag_count: u64,
    lag_ms: f32,
}

pub struct Viewer {
    pub shell: Shell,
    state: State,
}

struct State {
    shared: Arc<Shared>,
    wallpapers: Textures,
    window_id: winit::window::WindowId,
    phone_id: String,
    address: String,
    name: String,
    view: View,
    view_since: Instant,

    key: Option<String>,
    pin: Option<String>,
    remember: bool,

    generation: u64,
    commands: Option<UnboundedSender<Command>>,
    /// The phone is reached on another network.
    away: bool,
    /// Whether the phone's link goes through a server, while there is one that the screen can use.
    reach: Option<bool>,
    /// The phone came back to this network: until when its picture has to follow there.
    moving: Option<Instant>,
    messages: (Sender<(u64, Message)>, Receiver<(u64, Message)>),
    halted: bool,
    had_welcome: bool,
    stopped: bool,
    retry_delay: Duration,
    retry_at: Option<Instant>,
    live_deadline: Option<Instant>,
    welcome: Option<Welcome>,

    pin_text: String,
    digit_at: [Option<Instant>; PIN_LENGTH],
    gate_message: String,
    gate_error: bool,
    checking: bool,
    lock_until: Option<Instant>,
    lock_ended: bool,

    latest: Arc<Mutex<Option<Picture>>>,
    counters: Arc<Counters>,
    frame: Option<Frame>,
    shape: Option<f32>,
    shown: u64,
    toast: Option<(String, Instant)>,
    recorder: Arc<Mutex<Option<Recorder>>>,
    /// The recording that goes on: its number, and when it began.
    recording: Option<(u64, Instant)>,
    recordings: u64,
    stats_open: bool,
    stats: Stats,
    meter: Meter,
    on_top: bool,
    last_activity: Instant,
    over_controls: bool,
    /// When the floating controls hide, unless the mouse moves; none while they stay or are hidden already.
    hide_at: Option<Instant>,
    display_hz: Option<f32>,

    sound: Arc<Player>,
    /// The speakers, opened when the phone first sends sound.
    output: Option<Output>,
    /// When to try the speakers again after they went away.
    output_retry: Option<Instant>,
    /// The phone sends sound on this connection.
    sound_on: bool,
    volume: f32,
    muted: bool,
    /// The volume panel beside a column of controls is open.
    volume_open: bool,

    /// Whether the phone may be controlled: `on`, `off` or `setup`, while its control channel is open.
    control_phone: Option<String>,
    /// The user wants clicks and keys to go to phones that allow it.
    control_wanted: bool,
    control_hinted: bool,
    pointer: Pointer,
    /// Typed text goes to the phone.
    typing: bool,
    /// The phone offered a slot for this PC's screen on this connection.
    present_ready: bool,
    /// The system's picker is open.
    picking: bool,
    /// This PC's screen or window, showing on the phone.
    presenter: Option<Presenter>,
}

impl Viewer {
    pub fn new(event_loop: &ActiveEventLoop, shared: Arc<Shared>, phone: &Phone) -> Result<Viewer, String> {
        let attributes = Window::default_attributes()
            .with_title(format!("{} · PhoneDeskSync", phone.name))
            .with_inner_size(LogicalSize::new(420.0, 860.0))
            .with_min_inner_size(LogicalSize::new(240.0, 240.0));
        // X11 desktops only leave a window where Lumen puts it when it had a place from the start.
        #[cfg(target_os = "linux")]
        let attributes = match event_loop.primary_monitor() {
            Some(monitor) => attributes.with_position(monitor.position()),
            None => attributes,
        };
        let shell = Shell::new(event_loop, &shared.gpu, attributes, shared.proxy.clone())?;
        first_size(&shell.window);
        let settings = shared.store.get();
        let key = settings.phones.get(&phone.id).map(|saved| saved.key.clone()).filter(|key| is_hex(key, 64));
        let wallpapers = Textures::new(Arc::clone(&shared));
        let mut state = State {
            window_id: shell.window.id(),
            shared,
            wallpapers,
            phone_id: phone.id.clone(),
            address: phone.address.clone(),
            name: phone.name.clone(),
            view: View::Gate,
            view_since: Instant::now(),
            key,
            pin: None,
            remember: settings.remember,
            generation: 0,
            commands: None,
            away: false,
            reach: None,
            moving: None,
            messages: channel(),
            halted: true,
            had_welcome: false,
            stopped: false,
            retry_delay: FIRST_RETRY,
            retry_at: None,
            live_deadline: None,
            welcome: None,
            pin_text: String::new(),
            digit_at: [None; PIN_LENGTH],
            gate_message: String::new(),
            gate_error: false,
            checking: false,
            lock_until: None,
            lock_ended: false,
            latest: Arc::new(Mutex::new(None)),
            counters: Arc::new(Counters::default()),
            frame: None,
            shape: None,
            shown: 0,
            toast: None,
            recorder: Arc::default(),
            recording: None,
            recordings: 0,
            stats_open: false,
            stats: Stats::default(),
            meter: Meter::default(),
            on_top: false,
            last_activity: Instant::now(),
            over_controls: false,
            hide_at: None,
            display_hz: None,
            sound: Player::new(),
            output: None,
            output_retry: None,
            sound_on: false,
            volume: f32::from(settings.volume.min(100)) / 100.0,
            muted: settings.muted,
            volume_open: false,
            control_phone: None,
            control_wanted: settings.control,
            control_hinted: settings.control_hint,
            pointer: Pointer::default(),
            typing: false,
            present_ready: false,
            picking: false,
            presenter: None,
        };
        state.stats_open = settings.stats;
        state.apply_volume();
        if state.key.is_some() {
            state.start(None, false);
        } else {
            state.show_gate("", false);
        }
        Ok(Viewer { shell, state })
    }

    /// This PC is shown on the phone through this window.
    pub fn is_presenting(&self) -> bool {
        self.state.presenter.is_some()
    }

    pub fn is_live(&self) -> bool {
        matches!(self.state.view, View::Live)
    }

    pub fn phone_id(&self) -> &str {
        &self.state.phone_id
    }

    /// Files were dropped on the phone's screen, and this many of them go to it.
    pub fn dropped(&mut self, takes: bool, count: usize) {
        let name = &self.state.name;
        let words = match (takes, count) {
            (false, _) => format!("{name} has to be linked and take files from your PCs, in its PhoneDeskSync settings"),
            (true, 0) => "There was no file in that".to_string(),
            (true, 1) => format!("Sending 1 file to {name}"),
            (true, count) => format!("Sending {count} files to {name}"),
        };
        self.state.toast(&words);
        self.shell.redraw();
    }

    /// The phone moved to another address (found again after a restart of its server).
    pub fn set_address(&mut self, address: &str) {
        self.state.address = address.to_string();
    }

    /// Once the phone can be reached another way, a window that waits to try again does so at once.
    pub fn link_changed(&mut self) {
        let state = &mut self.state;
        let link = state.shared.links.get(&state.phone_id).filter(|link| link.state == LinkState::Linked);
        let reach = link.filter(|link| !link.remote || link.shows_screen()).map(|link| link.remote);
        if std::mem::replace(&mut state.reach, reach) != reach && reach.is_some() && state.retry_at.is_some() {
            state.retry_at = Some(Instant::now());
            self.shell.window.request_redraw();
        }
    }

    pub fn draw(&mut self) {
        let window = Arc::clone(&self.shell.window);
        let changed = self.state.update(&window);
        let before = self.state.pictured();
        let frame = self.state.next_frame(&window);
        // Most often only the picture is new, and the interface around it stays as it is.
        let same = !changed && self.state.pictured() == before;
        // The connection and the sound of a minimized window go on. Coming back is an event, which draws again.
        if !(same && (self.shell.skip() || self.shell.draw_again(frame.as_ref()))) {
            let state = &mut self.state;
            self.shell.draw(frame.as_ref(), |ui| state.ui(ui, &window));
        }
        if let Some(deadline) = self.state.next_deadline(!self.shell.is_minimized()) {
            self.shell.repaint_at = Some(self.shell.repaint_at.map_or(deadline, |at| at.min(deadline)));
        }
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        // Lumen may be about to quit, and the recording is only a film once its end is written.
        self.state.stop_recording(true);
        self.state.teardown();
    }
}

impl State {
    // ------------------------------------------------------------------ connection

    /// From the PIN card the card stays up until the phone answers; otherwise a status card shows progress.
    fn start(&mut self, pin: Option<String>, from_gate: bool) {
        if pin.is_some() {
            self.pin = pin;
        }
        self.halted = false;
        self.retry_delay = FIRST_RETRY;
        if from_gate && matches!(self.view, View::Gate) {
            self.set_gate_message("Checking the PIN…", false);
            self.checking = true;
        } else {
            let away = self.shared.links.get(&self.phone_id).is_some_and(|link| link.shows_screen());
            let detail = if away { "Reaching your phone over the internet." } else { "Reaching your phone on the local network." };
            self.show_status("Connecting…", detail, true, None, false);
        }
        self.connect();
    }

    fn connect(&mut self) {
        self.retry_at = None;
        self.teardown();
        self.had_welcome = false;
        self.stopped = false;
        let generation = self.generation;
        let saved = self.key.as_deref().and_then(lumen_link::link_key).map(|key| {
            let settings = self.shared.store.get();
            lumen_link::Saved { pc: settings.pc_id, key, fresh: true }
        });
        let remember = (saved.is_none() && self.remember).then(|| (self.shared.pc_name.clone(), self.shared.store.get().pc_id));
        let proof = match (saved, &self.pin) {
            (Some(saved), _) => Proof::Saved(saved),
            (None, Some(pin)) => Proof::Pin(pin.clone()),
            (None, None) => return self.show_gate("", false),
        };
        let visit = Visit { phone_id: self.phone_id.clone(), proof, remember };
        // Only a saved phone has a remote link, and only while it isn't on this network.
        let route = match self.shared.links.screen(&self.phone_id).filter(|_| self.key.is_some()) {
            Some(line) => Route::Away(line),
            None => {
                if let Some(phone) = self.shared.discovery.phone(&self.phone_id) {
                    self.address = phone.address;
                }
                Route::Here(self.address.clone())
            }
        };
        self.away = matches!(route, Route::Away(_));
        let (commands, command_queue) = tokio::sync::mpsc::unbounded_channel();
        let (video, frames) = std::sync::mpsc::sync_channel(240);
        self.sound.clear();
        self.sound_on = false;
        let (sound, recorder) = (Arc::clone(&self.sound), Arc::clone(&self.recorder));
        *self.latest.lock().unwrap() = None;
        self.counters = Arc::new(Counters::default());
        self.meter = Meter::default();
        self.stats = Stats::default();
        let proxy = self.shared.proxy.clone();
        let window = self.window_id;
        decode::spawn(
            Arc::clone(&self.shared.gpu),
            frames,
            Arc::clone(&self.latest),
            generation,
            Arc::clone(&self.counters),
            commands.clone(),
            move || {
                let _ = proxy.send_event(UserEvent::Wake(window));
            },
        );
        let sender = self.messages.0.clone();
        let events_sender = sender.clone();
        let proxy = self.shared.proxy.clone();
        let events_proxy = proxy.clone();
        self.shared.runtime.spawn(async move {
            let media: Arc<dyn Media> = Arc::new(Sink { video, sound, recorder });
            let end = session::run(
                route,
                visit,
                media,
                move |event| {
                    let _ = events_sender.send((generation, Message::Event(event)));
                    let _ = events_proxy.send_event(UserEvent::Wake(window));
                },
                command_queue,
            )
            .await;
            let _ = sender.send((generation, Message::Ended(end)));
            let _ = proxy.send_event(UserEvent::Wake(window));
        });
        self.commands = Some(commands);
    }

    /// Drops the current connection; its end is not reported.
    fn teardown(&mut self) {
        self.stop_recording(false);
        self.generation += 1;
        self.moving = None;
        self.live_deadline = None;
        self.control_phone = None;
        self.presenter = None;
        self.present_ready = false;
        self.pointer = Pointer::default();
        self.typing = false;
        if let Some(commands) = self.commands.take() {
            let _ = commands.send(Command::Close);
        }
        self.frame = None;
        *self.latest.lock().unwrap() = None;
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    /// Takes in what happened since the last frame; returns whether the interface may look different for it.
    fn update(&mut self, window: &Window) -> bool {
        let mut changed = false;
        while let Ok((generation, message)) = self.messages.1.try_recv() {
            changed = true;
            match message {
                Message::Saved(result) => match result {
                    Ok(_) => self.toast("Screenshot saved"),
                    Err(error) => self.toast(&format!("Could not save the screenshot: {error}")),
                },
                Message::Recorded(number, recorded) => {
                    if self.recording.is_some_and(|(current, _)| current == number) {
                        // It ended by itself, such as when the disk is full.
                        self.stop_recording(false);
                    }
                    self.toast(&recorded_words(&recorded));
                }
                Message::Picked(item) => {
                    self.picking = false;
                    if generation == self.generation {
                        self.start_presenting(item);
                    }
                }
                _ if generation != self.generation => {}
                Message::Event(event) => self.on_event(event, window),
                Message::Ended(end) => self.on_end(end, window),
            }
        }
        let now = Instant::now();
        if self.retry_at.is_some_and(|at| now >= at) && !self.halted {
            changed = true;
            self.connect();
        }
        if self.live_deadline.is_some_and(|at| now >= at) && !matches!(self.view, View::Live) {
            changed = true;
            self.reconnect_soon();
        }
        if self.moving.is_some_and(|at| now >= at) {
            changed = true;
            self.reconnect_soon();
        }
        if self.output.is_some() && self.sound.is_broken() && self.output_retry.is_none() {
            // Headphones unplugged or the default device changed: follow Windows to the new one.
            changed = true;
            self.output = None;
            self.output_retry = Some(now + Duration::from_millis(500));
        }
        if self.presenter.as_ref().is_some_and(Presenter::is_closed) {
            // The window shown on the phone was closed.
            changed = true;
            self.stop_presenting(true);
        }
        if self.output_retry.is_some_and(|at| now >= at) {
            changed = true;
            self.output_retry = None;
            self.open_output();
        }
        if self.toast.as_ref().is_some_and(|(message, at)| now >= *at + toast_for(message) + Duration::from_millis(400)) {
            changed = true;
            self.toast = None;
        }
        if let Some(until) = self.lock_until {
            changed = true;
            if now >= until {
                self.lock_until = None;
                self.lock_ended = true;
                self.set_gate_message("You can try again now.", false);
            } else {
                let remaining = (until - now).as_secs_f32().ceil() as u64;
                self.set_gate_message(&format!("Too many wrong PINs. Try again in {remaining} s."), true);
            }
        }
        changed
    }

    fn on_event(&mut self, event: Event, window: &Window) {
        match event {
            Event::Welcome(welcome) => {
                self.had_welcome = true;
                self.retry_delay = FIRST_RETRY;
                let name = if welcome.device.trim().is_empty() { "Phone".to_string() } else { welcome.device.trim().to_string() };
                self.name = name.clone();
                window.set_title(&format!("{name} · PhoneDeskSync"));
                self.remember_credentials(&welcome, &name);
                if !matches!(self.view, View::Live) {
                    self.show_status("Starting the stream…", &format!("Connected to {name}."), true, None, false);
                }
                self.live_deadline = Some(Instant::now() + LIVE_TIMEOUT);
                self.welcome = Some(welcome);
            }
            Event::Refused(refusal) => self.refused(refusal),
            Event::Notice(code) => match code.as_str() {
                "password" => self.toast("For your safety, type passwords on the phone itself"),
                "no_field" => self.toast("Tap a text box on the phone first"),
                "hidden" => self.toast("Open the shared app on the phone to go on"),
                "partly" => self.toast("Let the app fill the phone's screen to control it"),
                _ => {}
            },
            Event::Stats(stats) => self.stats = stats,
            Event::Sound => {
                self.sound_on = true;
                if self.output.is_none() {
                    self.open_output();
                }
            }
            Event::Control(state) => {
                let before = self.control_phone.take();
                self.control_phone = state.filter(|state| matches!(state.as_str(), "on" | "off" | "setup"));
                self.sync_control();
                if self.control_phone.is_some() {
                    if before.as_deref() == Some("on") && self.control_phone.as_deref() != Some("on") && self.control_wanted {
                        self.toast("Control was turned off on the phone");
                    } else if self.controlling() && !self.control_hinted {
                        self.control_hinted = true;
                        self.shared.store.update(|settings| settings.control_hint = true);
                        self.toast("Clicks, scrolling and keys now go to the phone");
                    }
                }
            }
            // Only `crate::desk` asks for those.
            Event::PresentRate(_) | Event::Remote(_) => {}
            Event::PresentReady => self.present_ready = true,
            Event::PresentStopped => self.stop_presenting(false),
            Event::PresentKeyframe => {
                if let Some(presenter) = &self.presenter {
                    presenter.request_keyframe();
                }
            }
            Event::Connected | Event::Disconnected => {}
        }
    }

    fn remember_credentials(&mut self, welcome: &Welcome, name: &str) {
        if let Some(key) = welcome.key.as_deref().filter(|key| is_hex(key, 64)) {
            let is_new = self.key.as_deref() != Some(key);
            self.key = Some(key.to_string());
            self.shared.store.save_phone(&self.phone_id, Some(key), name);
            self.wake_main();
            if is_new {
                self.toast("This PC is saved. It connects by itself from now on");
            }
        } else if let Some(key) = self.key.as_deref() {
            // Already saved: keep the phone's current name.
            self.shared.store.save_phone(&self.phone_id, None, name);
            if let Some(key) = lumen_link::link_key(key) {
                self.shared.store.is_fresh(&self.phone_id, key);
            }
        }
    }

    // ------------------------------------------------------------------ sound

    fn open_output(&mut self) {
        match Output::open(&self.sound) {
            Ok(output) => self.output = Some(output),
            Err(error) => {
                log::warn!("No sound output: {error}");
                self.output_retry = Some(Instant::now() + Duration::from_secs(3));
            }
        }
    }

    fn apply_volume(&self) {
        self.sound.set_gain(if self.muted { 0.0 } else { self.volume });
    }

    fn silent(&self) -> bool {
        self.muted || self.volume <= 0.0
    }

    fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if !self.muted && self.volume <= 0.0 {
            self.volume = 0.6;
        }
        self.apply_volume();
        self.save_volume();
    }

    /// Sets the volume while the slider moves; `done` saves it, once the slider is let go.
    fn set_volume(&mut self, volume: f32, done: bool) {
        self.volume = volume.clamp(0.0, 1.0);
        if self.muted && self.volume > 0.0 {
            self.muted = false;
        }
        self.apply_volume();
        if done {
            self.save_volume();
        }
    }

    /// The mute button, and the volume slider: beside it in a row, or in a little panel to its left that
    /// opens while the mouse or the keyboard is on it in a column.
    fn sound_control(&mut self, ui: &mut Ui, button: Rect, look: IconLook, slider: Option<Rect>, popover_right: Option<f32>) {
        let silent = self.silent();
        let (icon, label) = if silent { (&icons::MUTED, "Unmute (M)") } else { (&icons::SPEAKER, "Mute (M)") };
        if widgets::icon_button(ui, Id::unique("tool-sound"), button, icon, IconLook { dim: silent, ..look }, label).clicked() {
            self.toggle_mute();
        }
        let mut volume = if silent { 0.0 } else { self.volume };
        let slider_id = Id::unique("volume");
        if let Some(rect) = slider {
            let response = widgets::slider(ui, slider_id, rect, &mut volume, "Phone sound volume");
            if response.changed() || response.drag_stopped() {
                self.set_volume(volume, !response.dragged());
            }
            return;
        }
        let Some(right) = popover_right else { return };
        let panel = Rect::from_min_max(pos2(right - 150.0, button.center().y - 20.0), pos2(right, button.center().y + 20.0));
        let focused = ui.memory(|memory| memory.has_focus(slider_id));
        // Once open, the panel stays while the mouse crosses the gap to it.
        let reach = if self.volume_open { button.union(panel).expand2(vec2(0.0, 4.0)) } else { button };
        let open = focused || ui.ctx().pointer_hover_pos().is_some_and(|at| reach.contains(at));
        self.volume_open = open;
        let shown = ui.ctx().animate_bool_with_time(slider_id.with("open"), open, theme::motion(0.2));
        if shown <= 0.0 {
            return;
        }
        let panel = panel.translate(vec2(8.0 * (1.0 - shown), 0.0));
        ui.scope(|ui| {
            ui.set_opacity(shown);
            ui.painter().rect_filled(panel, CornerRadius::same(16), over_picture());
            let track = Rect::from_min_max(pos2(panel.min.x + 14.0, panel.center().y - 11.0), pos2(panel.max.x - 14.0, panel.center().y + 11.0));
            let response = widgets::slider(ui, slider_id, track, &mut volume, "Phone sound volume");
            if response.changed() || response.drag_stopped() {
                self.set_volume(volume, !response.dragged());
            }
        });
        self.over_controls = true;
    }

    fn save_volume(&self) {
        let (volume, muted) = ((self.volume * 100.0).round() as u8, self.muted);
        self.shared.store.update(|settings| {
            settings.volume = volume;
            settings.muted = muted;
        });
    }

    // ------------------------------------------------------------------ control

    fn controlling(&self) -> bool {
        self.control_wanted
            && self.control_phone.as_deref() == Some("on")
            && self.commands.is_some()
            && matches!(self.view, View::Live)
            && !self.covering()
    }

    fn send_control(&self, outgoing: Vec<Outgoing>) {
        for Outgoing { message, droppable } in outgoing {
            self.send(Command::Control { text: message.to_string(), droppable });
        }
    }

    fn press_key(&self, key: &str) {
        if self.controlling() {
            self.send_control(vec![control::key(key)]);
        }
    }

    /// Lifts a touch and ends typing once control stops.
    fn sync_control(&mut self) {
        if !self.controlling() {
            let mut out = Vec::new();
            self.pointer.release(&mut out);
            self.send_control(out);
            self.typing = false;
        }
    }

    fn toggle_control(&mut self) {
        match self.control_phone.as_deref() {
            Some("setup") => return self.toast("To control the phone, open PhoneDeskSync's settings on it and set up Control from your PC"),
            Some("off") => return self.toast("Control is off on the phone. Turn it on under Control in PhoneDeskSync."),
            _ => {}
        }
        if self.covering() {
            return self.toast("Stop showing this PC to control the phone");
        }
        self.control_wanted = !self.controlling();
        let wanted = self.control_wanted;
        self.shared.store.update(|settings| settings.control = wanted);
        self.sync_control();
        self.toast(if wanted { "Clicks, scrolling and keys now go to the phone" } else { "Stopped controlling the phone" });
    }

    // ------------------------------------------------------------------ this PC on the phone

    /// A whole screen is showing on the phone. It includes this window, so the phone's picture of it would
    /// repeat inside itself: the picture is hidden and control is off meanwhile.
    fn covering(&self) -> bool {
        self.presenter.as_ref().is_some_and(|presenter| presenter.covering)
    }

    fn toggle_present(&mut self, window: &Window) {
        if self.presenter.is_some() {
            return self.stop_presenting(true);
        }
        if !self.present_ready || self.picking || self.commands.is_none() {
            return;
        }
        #[cfg(debug_assertions)]
        if let Ok(title) = std::env::var("LUMEN_PRESENT_WINDOW") {
            // Tests show a known window instead of asking the picker.
            return self.start_presenting(capture::window_titled(&title));
        }
        let sender = self.messages.0.clone();
        let generation = self.generation;
        let proxy = self.shared.proxy.clone();
        let window_id = self.window_id;
        let opened = capture::pick(window, move |item| {
            let _ = sender.send((generation, Message::Picked(item)));
            let _ = proxy.send_event(UserEvent::Wake(window_id));
        });
        match opened {
            Ok(()) => self.picking = true,
            Err(error) => {
                log::warn!("The screen picker did not open: {error}");
                self.toast("Could not capture this PC");
            }
        }
    }

    fn start_presenting(&mut self, item: Option<capture::Item>) {
        // The picker was closed, or the connection changed while it was open.
        let Some(item) = item else { return };
        let Some(commands) = self.commands.clone() else { return };
        if !self.present_ready || !matches!(self.view, View::Live) || self.presenter.is_some() {
            return;
        }
        let proxy = self.shared.proxy.clone();
        let window_id = self.window_id;
        let wake = move || {
            let _ = proxy.send_event(UserEvent::Wake(window_id));
        };
        let send = move |data, rtp_time| commands.send(Command::PresentFrame { data, rtp_time }).is_ok();
        match Presenter::start(&self.shared.gpu, item, HOME, send, wake) {
            Ok(presenter) => {
                self.presenter = Some(presenter);
                let source = system::computer_name().unwrap_or_else(|| "This PC".to_string());
                self.send(Command::Present { on: true, source: Some(source) });
                self.sync_control();
            }
            Err(failure) => {
                log::warn!("Could not show this PC on the phone: {}", failure.detail);
                self.toast(failure.message);
            }
        }
    }

    fn stop_presenting(&mut self, tell_phone: bool) {
        if self.presenter.take().is_some() && tell_phone {
            self.send(Command::Present { on: false, source: None });
        }
    }

    fn set_typing(&mut self, on: bool) {
        if on && !self.controlling() {
            return;
        }
        self.typing = on;
        if on {
            self.toast("Typing goes to the phone. Press Esc to stop.");
        }
    }

    fn refused(&mut self, refusal: Refusal) {
        match refusal {
            Refusal::Unknown => {
                self.forget_credentials();
                self.show_gate("Your phone no longer knows this PC. Type the PIN to connect again.", false);
            }
            Refusal::BadPin => {
                self.forget_credentials();
                self.show_gate("That PIN is not right. Check the PIN in the PhoneDeskSync app on your phone.", true);
            }
            Refusal::Locked(wait) => {
                self.forget_credentials();
                self.show_gate("", true);
                self.lock_until = Some(Instant::now() + wait.max(Duration::from_secs(1)));
                self.lock_ended = false;
            }
            Refusal::Busy => self.give_up("Too many viewers", "Up to 4 viewers can watch at the same time. Close another one and try again."),
            Refusal::PhoneOutdated => self.give_up("Update PhoneDeskSync on your phone", "The one there is from before PhoneDeskSync kept the PIN to itself on your network, so this PC doesn't connect to it."),
            Refusal::PcOutdated => self.give_up("Update PhoneDeskSync on this PC", "Your phone has a newer PhoneDeskSync, and this one can't connect to it."),
            Refusal::Impostor => self.give_up("This isn't your phone", "What answers at its address couldn't prove that it is your phone. Nothing was shown to it."),
            // Temporary: the connection ends next and the window reconnects.
            Refusal::NotNow => {}
        }
    }

    /// Says what is wrong, and leaves it to the person when to try again.
    fn give_up(&mut self, title: &str, detail: &str) {
        self.halted = true;
        self.teardown();
        self.show_status(title, detail, false, Some(("Try again".into(), Action::TryAgain)), true);
    }

    /// The phone came home while this window showed its screen over the internet: goes on there. The last picture
    /// stays until the first one from the local network, which comes at full quality.
    fn move_home(&mut self) {
        let frame = self.frame.take();
        self.connect();
        self.frame = frame;
        self.moving = Some(Instant::now() + MOVE_TIMEOUT);
    }

    fn on_end(&mut self, end: End, window: &Window) {
        self.stop_recording(false);
        let home = self.shared.links.get(&self.phone_id).is_some_and(|link| link.state == LinkState::Linked && !link.remote);
        if self.away && home && !self.halted && end != End::Closed && matches!(self.view, View::Live) {
            return self.move_home();
        }
        self.commands = None;
        self.presenter = None;
        self.present_ready = false;
        self.live_deadline = None;
        self.frame = None;
        if self.halted || end == End::Closed {
            return;
        }
        if end == End::Stopped {
            self.leave_fullscreen(window);
            self.show_status("Sharing stopped", "Start sharing again in the PhoneDeskSync app and this window reconnects by itself.", true, None, true);
            self.retry_delay = Duration::from_secs(2);
        } else if end == End::InUse {
            self.leave_fullscreen(window);
            let detail = "Someone watches it on its own network, which comes first. This window connects once they stop.";
            self.show_status("Your phone is being watched", detail, true, None, false);
            self.retry_delay = LONGEST_RETRY;
        } else if !self.had_welcome {
            self.show_status("Waiting for your phone", "Open PhoneDeskSync on your phone and tap Go live. This window connects by itself.", true, None, true);
        } else {
            self.show_status("Reconnecting…", "The connection to your phone was interrupted.", true, None, true);
        }
        self.schedule_reconnect();
    }

    fn reconnect_soon(&mut self) {
        if self.halted {
            return;
        }
        self.teardown();
        self.show_status("Reconnecting…", "The connection to your phone was interrupted.", true, None, true);
        self.retry_delay = Duration::from_millis(600);
        self.schedule_reconnect();
    }

    fn schedule_reconnect(&mut self) {
        let wait = self.retry_delay;
        self.retry_delay = (self.retry_delay.mul_f32(1.6)).min(LONGEST_RETRY);
        self.retry_at = Some(Instant::now() + wait);
    }

    fn disconnect(&mut self, window: &Window) {
        self.halted = true;
        self.retry_at = None;
        self.teardown();
        self.leave_fullscreen(window);
        self.show_status(
            "Disconnected",
            "You stopped watching. Your phone keeps sharing until you stop it there.",
            false,
            Some(("Reconnect".into(), Action::TryAgain)),
            true,
        );
    }

    fn forget_credentials(&mut self) {
        self.key = None;
        self.pin = None;
        self.shared.store.forget_phone(&self.phone_id);
        self.wake_main();
    }

    fn change_pin(&mut self) {
        let was_saved = self.key.is_some();
        self.forget_credentials();
        self.show_gate(if was_saved { "This PC forgot your phone. Type the PIN to connect again." } else { "" }, false);
    }

    fn wake_main(&self) {
        let _ = self.shared.proxy.send_event(UserEvent::Phones);
    }

    // ------------------------------------------------------------------ views

    fn set_view(&mut self, view: View) {
        let same_kind = std::mem::discriminant(&self.view) == std::mem::discriminant(&view);
        if !same_kind {
            self.view_since = Instant::now();
        }
        if !matches!(view, View::Gate) {
            self.checking = false;
        }
        self.view = view;
        self.sync_control();
    }

    fn toggle_stats(&mut self) {
        self.stats_open = !self.stats_open;
        let open = self.stats_open;
        self.shared.store.update(|settings| settings.stats = open);
    }

    fn show_status(&mut self, title: &str, detail: &str, spinner: bool, primary: Option<(String, Action)>, change_pin: bool) {
        self.set_view(View::Status(Status { title: title.into(), detail: detail.into(), spinner, primary, change_pin }));
    }

    fn show_gate(&mut self, message: &str, error: bool) {
        self.halted = true;
        self.retry_at = None;
        self.teardown();
        self.pin_text.clear();
        self.digit_at = [None; PIN_LENGTH];
        self.set_view(View::Gate);
        self.checking = false;
        self.set_gate_message(message, error);
    }

    fn set_gate_message(&mut self, message: &str, error: bool) {
        self.gate_message = message.to_string();
        self.gate_error = error;
    }

    fn toast(&mut self, message: &str) {
        self.toast = Some((message.to_string(), Instant::now()));
    }

    /// The picture to draw now, and the switch to the live view once the first one shows.
    fn next_frame(&mut self, window: &Window) -> Option<Frame> {
        let fresh = {
            let mut latest = self.latest.lock().unwrap();
            match latest.as_mut() {
                Some(picture) if picture.generation == self.generation => {
                    let fresh = picture.fresh;
                    if fresh {
                        picture.fresh = false;
                        self.meter.lag_total += picture.arrived.elapsed().as_secs_f64() * 1000.0;
                        self.meter.lag_count += 1;
                    }
                    self.frame = Some(picture.frame.clone());
                    fresh
                }
                _ => false,
            }
        };
        if fresh {
            self.shown += 1;
            if self.moving.take().is_some() {
                self.toast("Your phone is on this network now: full quality");
            }
            if !matches!(self.view, View::Live) && !self.halted && self.commands.is_some() {
                self.live_deadline = None;
                self.set_view(View::Live);
                if self.away {
                    self.toast("Over the internet: a smaller picture to save data");
                }
                self.last_activity = Instant::now();
            }
            if let Some(frame) = &self.frame {
                self.fit_shape(window, frame.width() as f32 / frame.height().max(1) as f32);
            }
        }
        if matches!(self.view, View::Live) {
            self.frame.clone()
        } else {
            None
        }
    }

    /// What the interface around the picture depends on: whether it shows, its size, and whether it is still the last
    /// one from the internet.
    fn pictured(&self) -> (bool, Option<(u32, u32)>, bool) {
        (matches!(self.view, View::Live), self.frame.as_ref().map(|frame| (frame.width(), frame.height())), self.moving.is_some())
    }

    /// When to look again although nothing happens; for the interface only while it is `seen`. A time that has passed
    /// and changes nothing any more must not count: the window would draw again without end.
    fn next_deadline(&self, seen: bool) -> Option<Instant> {
        let live = matches!(self.view, View::Live);
        let mut deadline: Option<Instant> = None;
        let mut consider = |at: Option<Instant>| {
            if let Some(at) = at {
                deadline = Some(deadline.map_or(at, |current| current.min(at)));
            }
        };
        consider(self.retry_at.filter(|_| !self.halted));
        consider(self.moving);
        consider(self.live_deadline.filter(|_| !live));
        consider(self.lock_until.map(|until| {
            let now = Instant::now();
            let left = until.saturating_duration_since(now);
            now + Duration::from_nanos((left.as_nanos() % 1_000_000_000) as u64).max(Duration::from_millis(20))
        }));
        if live {
            consider(self.output_retry);
            if self.output.is_some() {
                consider(Some(Instant::now() + SPEAKERS_EVERY));
            }
        }
        if seen {
            consider(self.toast.as_ref().map(|(message, at)| *at + toast_for(message)));
            consider(self.pointer.deadline());
        }
        if seen && live {
            consider(self.hide_at);
            if self.stats_open {
                consider(Some(Instant::now() + Duration::from_millis(500)));
            }
        }
        deadline.map(|at| at.max(Instant::now()))
    }

    // ------------------------------------------------------------------ window shape

    /// Takes the phone's shape on the first picture and again when the phone turns, keeping the window's
    /// centre where it was. Other size changes (quality adapting) leave a window the user resized alone.
    fn fit_shape(&mut self, window: &Window, aspect: f32) {
        if let Some(shape) = self.shape {
            if (aspect - shape).abs() / shape < 0.04 {
                return;
            }
        }
        self.shape = Some(aspect);
        if window.is_maximized() || window.fullscreen().is_some() {
            return;
        }
        let scale = window.scale_factor() as f32;
        let inner = window.inner_size();
        // Wayland tells no one where a window is, and places it by itself.
        let outer = window.outer_position().unwrap_or_default();
        let current = vec2(inner.width as f32 / scale, inner.height as f32 / scale);
        let room = work_area(window, scale);
        // The controls go on the right of an upright picture and below a wide one.
        let extra = if aspect >= 1.0 { vec2(0.0, TITLE + STRIP) } else { vec2(STRIP, TITLE) };
        // Keep the picture's longer side, then fit the window inside 92 % of the screen.
        let long = current.x.max(current.y - TITLE);
        let (mut w, mut h) = if aspect >= 1.0 { (long, long / aspect) } else { (long * aspect, long) };
        let shrink = 1f32.min((room.width() * 0.92 - extra.x) / w).min((room.height() * 0.92 - extra.y) / h);
        w = (w * shrink + extra.x).round();
        h = (h * shrink + extra.y).round();
        let centre = pos2(outer.x as f32 / scale + current.x / 2.0, outer.y as f32 / scale + current.y / 2.0);
        place(window, vec2(w, h), centre, room);
    }

    fn leave_fullscreen(&self, window: &Window) {
        if window.fullscreen().is_some() {
            window.set_fullscreen(None);
        }
    }

    fn toggle_fullscreen(&self, window: &Window) {
        if window.fullscreen().is_some() {
            window.set_fullscreen(None);
        } else {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
    }

    fn toggle_on_top(&mut self, window: &Window) {
        if !system::keeps_on_top(window) {
            return;
        }
        self.on_top = !self.on_top;
        window.set_window_level(if self.on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
    }

    fn screenshot(&mut self) {
        let Some(frame) = self.frame.clone() else { return };
        let pixels = crate::gfx::capture::read(&self.shared.gpu, &frame);
        let (width, height, pixels) = match pixels {
            Ok(pixels) => pixels,
            Err(error) => {
                self.toast(&format!("Could not take the screenshot: {error}"));
                return;
            }
        };
        let path = system::screenshots_dir().join(format!("{} {}.png", file_safe(&self.name), timestamp()));
        let sender = self.messages.0.clone();
        let proxy = self.shared.proxy.clone();
        let window = self.window_id;
        let generation = self.generation;
        std::thread::spawn(move || {
            let result = crate::picture::save_png(&path, width, height, &pixels).map(|_| path).map_err(|error| error.to_string());
            let _ = sender.send((generation, Message::Saved(result)));
            let _ = proxy.send_event(UserEvent::Wake(window));
        });
    }

    /// Starts or ends a recording of the phone's screen and sound.
    fn toggle_recording(&mut self) {
        if self.recording.is_some() {
            self.stop_recording(false);
            return;
        }
        let folder = system::recordings_dir();
        let path = folder.join(format!("{} {}", file_safe(&self.name), timestamp()));
        self.recordings += 1;
        let number = self.recordings;
        let (sender, proxy) = (self.messages.0.clone(), self.shared.proxy.clone());
        let (window, generation) = (self.window_id, self.generation);
        let started = std::fs::create_dir_all(&folder).and_then(|()| {
            Recorder::start(path, move |recorded| {
                let _ = sender.send((generation, Message::Recorded(number, recorded)));
                let _ = proxy.send_event(UserEvent::Wake(window));
            })
        });
        match started {
            Ok(recorder) => {
                *self.recorder.lock().unwrap() = Some(recorder);
                self.recording = Some((number, Instant::now()));
                // A film can only begin with a whole picture.
                self.send(Command::Keyframe);
            }
            Err(error) => self.toast(&format!("Could not record: {error}")),
        }
    }

    /// Ends the recording, if there is one. With `wait`, only once the file is whole.
    fn stop_recording(&mut self, wait: bool) {
        self.recording = None;
        let recorder = self.recorder.lock().unwrap().take();
        if let Some(recorder) = recorder {
            recorder.stop(wait);
        }
    }

    // ------------------------------------------------------------------ user interface

    fn ui(&mut self, ui: &mut Ui, window: &Window) {
        let full = ui.max_rect();
        let fullscreen = window.fullscreen().is_some();
        match self.view.clone() {
            View::Gate => {
                self.gate(ui, full);
                self.title_bar(ui, window, full, 1.0, false);
            }
            View::Status(status) => {
                self.status(ui, full, &status, window);
                self.title_bar(ui, window, full, 1.0, false);
            }
            View::Live => self.live(ui, full, window, fullscreen),
        }
        // Typing on the phone takes the keyboard first; Escape that ends it does nothing else.
        let typed = self.typing;
        if self.typing {
            let events = ui.input(|input| input.events.clone());
            let mut out = Vec::new();
            if control::typing(&events, &mut out) {
                self.typing = false;
            }
            self.send_control(out);
        }
        self.toast_ui(ui, full, fullscreen);
        if !fullscreen {
            shell::resize_edges(ui, window, full);
        }
        // Keys that work everywhere but the PIN card, and not while they type on the phone.
        if !matches!(self.view, View::Gate) && !self.typing && !typed && !ui.ctx().egui_wants_keyboard_input() {
            let pressed = |key: Key| ui.input(|input| input.key_pressed(key) && input.modifiers.is_none());
            if pressed(Key::T) {
                self.toggle_on_top(window);
            }
            if matches!(self.view, View::Live) {
                if pressed(Key::F) {
                    self.toggle_fullscreen(window);
                }
                if pressed(Key::S) {
                    self.toggle_stats();
                }
                if pressed(Key::K) && self.controlling() {
                    self.set_typing(true);
                }
                if pressed(Key::C) {
                    self.screenshot();
                }
                if pressed(Key::R) {
                    self.toggle_recording();
                }
                if pressed(Key::M) && self.sound_on {
                    self.toggle_mute();
                }
            }
            if pressed(Key::Escape) && fullscreen {
                window.set_fullscreen(None);
            }
        }
    }

    fn title_bar(&mut self, ui: &mut Ui, window: &Window, full: Rect, opacity: f32, over_picture: bool) {
        if window.fullscreen().is_some() || opacity <= 0.0 {
            return;
        }
        let rect = Rect::from_min_size(full.min, vec2(full.width(), TITLE));
        if over_picture {
            widgets::gradient_v(
                ui.painter(),
                rect,
                &[(0.0, well().gamma_multiply(0.82 * opacity)), (1.0, Color32::TRANSPARENT)],
            );
        }
        let title = format!("{}", self.name);
        let bar = TitleBar { title: &title, height: TITLE, pin: system::keeps_on_top(window).then_some(self.on_top), maximize: true, brand: false };
        let action = ui
            .scope(|ui| {
                ui.set_opacity(opacity);
                shell::title_bar(ui, window, rect.translate(vec2(0.0, -10.0 * (1.0 - opacity))), &bar)
            })
            .inner;
        match action {
            Some(TitleAction::Pin) => self.toggle_on_top(window),
            Some(TitleAction::Minimize) => window.set_minimized(true),
            Some(TitleAction::Maximize) => window.set_maximized(!window.is_maximized()),
            Some(TitleAction::Close) => {
                // The app closes the window when it sees the request.
                let _ = self.shared.proxy.send_event(UserEvent::Close(self.window_id));
            }
            None => {}
        }
    }

    /// What the window shows while it has no picture: the phone in its own light, and `content` under it, which rises in
    /// when its view starts. The phone calls out while Lumen `looks` for it.
    fn scene(&mut self, ui: &mut Ui, full: Rect, id: &str, looks: bool, content: impl FnOnce(&mut Ui, f32)) {
        const TALLEST: f32 = 780.0;
        let margin = if full.width() < 420.0 { 24.0 } else { 32.0 };
        let width = (full.width() - 2.0 * margin).min(380.0);
        let memory = Id::unique(id).with("height");
        let height: f32 = ui.data(|data| data.get_temp(memory)).unwrap_or(340.0);
        let area = Rect::from_min_max(pos2(full.min.x, full.min.y + TITLE), full.max);
        let stage = Rect::from_center_size(area.center(), vec2(area.width(), area.height().min(TALLEST)));
        let top = (stage.max.y - 28.0 - height).max(area.min.y + 8.0);
        let since = self.view_since.elapsed().as_secs_f32();
        let t = theme::ease((since / theme::motion(0.6).max(0.001)).min(1.0));
        if t < 1.0 {
            ui.ctx().request_repaint();
        }

        self.wallpapers.begin(ui);
        let settings = self.shared.store.get();
        let saved = settings.phones.get(&self.phone_id);
        let here = self.shared.links.get(&self.phone_id).is_some_and(|link| link.state == LinkState::Linked && !link.remote);
        let wallpaper = saved.and_then(|saved| self.wallpapers.wallpaper(ui, &self.phone_id, saved, here, WALLPAPER));
        let device = scene::looks(saved, &self.name).with_picture(wallpaper);
        let lit = theme::ease(ui.ctx().animate_bool_with_time(Id::unique("scene-lit"), looks, theme::motion(0.6)));
        device.sky().paint(ui.painter(), Rect::from_min_max(full.min, pos2(full.max.x, (top + 90.0).min(full.max.y))), 0.55 + 0.45 * lit);
        let room = Rect::from_min_max(stage.min + vec2(0.0, 10.0), pos2(stage.max.x, top - 30.0));
        if room.height() >= 90.0 {
            let slot = Rect::from_center_size(room.center(), vec2(room.width() * 0.7, room.height().min(290.0)));
            if looks {
                scene::calls(ui, full, slot, true);
            }
            scene::standing(ui, full, slot, &device, 0.35 + 0.65 * lit, 0.0);
        }

        let rect = Rect::from_min_size(pos2(area.center().x - width / 2.0, top + 12.0 * (1.0 - t)), vec2(width, height));
        let response = ui.scope_builder(egui::UiBuilder::new().max_rect(rect).id_salt(id), |ui| {
            ui.set_opacity(t);
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            content(ui, width);
        });
        let actual = response.response.rect.height();
        if (actual - height).abs() > 0.5 {
            ui.data_mut(|data| data.insert_temp(memory, actual));
            ui.ctx().request_repaint();
        }
    }

    fn heading(ui: &mut Ui, text: &str, width: f32) {
        let galley = theme::headlines(ui.painter(), text, if width < 330.0 { 30.0 } else { 34.0 }, TEXT, width, egui::Align::Center);
        let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
        ui.painter().galley(rect.center_top(), galley, TEXT);
        ui.add_space(8.0);
    }

    fn muted(ui: &mut Ui, text: &str, width: f32) {
        if text.is_empty() {
            return;
        }
        let galley = centered(ui.painter(), text, theme::regular(14.5), MUTED, width);
        let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
        ui.painter().galley(rect.center_top(), galley, MUTED);
    }

    fn gate(&mut self, ui: &mut Ui, full: Rect) {
        // Typing: digits only, Backspace, Enter to connect; pasted text keeps its digits.
        let locked = self.lock_until.is_some();
        let mut submit = false;
        let events = ui.input(|input| input.events.clone());
        for event in &events {
            match event {
                InputEvent::Text(text) | InputEvent::Paste(text) if !self.checking => {
                    for digit in text.chars().filter(char::is_ascii_digit) {
                        if self.pin_text.len() < PIN_LENGTH {
                            self.digit_at[self.pin_text.len()] = Some(Instant::now());
                            self.pin_text.push(digit);
                            if !locked {
                                self.set_gate_message("", false);
                            }
                        }
                    }
                }
                InputEvent::Key { key: Key::Backspace, pressed: true, .. } if !self.checking => {
                    if self.pin_text.pop().is_some() {
                        self.digit_at[self.pin_text.len()] = None;
                    }
                    if !locked {
                        self.set_gate_message("", false);
                    }
                }
                InputEvent::Key { key: Key::Enter, pressed: true, .. } => submit = true,
                _ => {}
            }
        }
        let ready = self.pin_text.len() == PIN_LENGTH && !locked && !self.checking;
        let mut remember = self.remember;
        let mut connect = false;
        let pin_text = self.pin_text.clone();
        let digit_at = self.digit_at;
        let checking = self.checking;
        let message = self.gate_message.clone();
        let error = self.gate_error;
        self.scene(ui, full, "gate", true, |ui, width| {
            Self::heading(ui, "Enter the PIN", width);
            Self::muted(ui, "The 6 digits PhoneDeskSync shows on your phone.", width);
            ui.add_space(24.0);
            pin_cells(ui, width, &pin_text, &digit_at, checking);
            ui.add_space(12.0);
            let color = if error { DANGER } else { MUTED };
            let text = if message.is_empty() { " " } else { message.as_str() };
            let galley = centered(ui.painter(), text, theme::regular(13.5), color, width);
            let (rect, _) = ui.allocate_exact_size(vec2(width, galley.size().y.max(18.0)), Sense::hover());
            ui.painter().galley(rect.center_top(), galley, color);
            ui.add_space(14.0);
            widgets::remember(ui, &mut remember, "Remember this PC", "Next time it connects as soon as you go live, without the PIN.", width);
            ui.add_space(18.0);
            let (rect, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
            connect = widgets::button_in(ui, rect, "Connect", &Look::large(Kind::Primary), ready).clicked();
        });
        if remember != self.remember {
            self.remember = remember;
            self.shared.store.update(|settings| settings.remember = remember);
        }
        if (connect || submit) && ready {
            self.start(Some(self.pin_text.clone()), true);
        }
        if self.checking {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        if digit_at.iter().flatten().any(|at| at.elapsed() < Duration::from_millis(400)) {
            ui.ctx().request_repaint();
        }
    }

    fn status(&mut self, ui: &mut Ui, full: Rect, status: &Status, window: &Window) {
        let mut primary_clicked = false;
        let mut secondary_clicked = false;
        let secondary_label = if self.key.is_some() { "Forget this phone" } else { "Use a different PIN" };
        self.scene(ui, full, "status", status.spinner, |ui, width| {
            Self::heading(ui, &status.title, width);
            Self::muted(ui, &status.detail, width);
            if status.primary.is_some() || status.change_pin {
                ui.add_space(22.0);
            }
            if let Some((label, _)) = &status.primary {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 52.0), Sense::hover());
                primary_clicked = widgets::button_in(ui, rect, label, &Look::large(Kind::Primary), true).clicked();
                if status.change_pin {
                    ui.add_space(10.0);
                }
            }
            if status.change_pin {
                let (rect, _) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
                secondary_clicked = widgets::button_in(ui, rect, secondary_label, &Look::large(Kind::Ghost), true).clicked();
            }
        });
        if primary_clicked {
            if let Some((_, Action::TryAgain)) = status.primary {
                let pin = self.pin.clone();
                self.start(pin, false);
            }
        }
        if secondary_clicked {
            self.change_pin();
        }
        let _ = window;
    }

    fn live(&mut self, ui: &mut Ui, full: Rect, window: &Window, fullscreen: bool) {
        let Some(frame) = self.frame.clone() else { return };
        let picture = vec2(frame.width() as f32, frame.height() as f32);
        let title = if fullscreen { 0.0 } else { TITLE };
        let area = Rect::from_min_max(pos2(full.min.x, full.min.y + title), full.max);

        // Activity: any pointer movement or press shows the floating controls again.
        let moved = ui.input(|input| input.pointer.delta() != egui::Vec2::ZERO || input.pointer.any_pressed() || !input.events.is_empty());
        if moved {
            self.last_activity = Instant::now();
        }

        let controlling = self.controlling();
        let buttons = self.toolbar_buttons().len() + 1 + usize::from(self.sound_on) + if controlling { 6 } else { 0 };
        let dock = dock(area.size(), picture, buttons, fullscreen);
        let (pic, strip) = match dock {
            Some((Dock::Side, _)) => {
                let size = fit(picture, vec2(area.width() - STRIP, area.height()));
                let left = area.center().x - (size.x + STRIP) / 2.0;
                let pic = Rect::from_min_size(pos2(left, area.center().y - size.y / 2.0), size);
                (pic, Some(Rect::from_min_max(pos2(pic.max.x, area.min.y), pos2(pic.max.x + STRIP, area.max.y))))
            }
            Some((Dock::Bottom, _)) => {
                let size = fit(picture, vec2(area.width(), area.height() - STRIP));
                let top = area.center().y - (size.y + STRIP) / 2.0;
                let pic = Rect::from_min_size(pos2(area.center().x - size.x / 2.0, top), size);
                (pic, Some(Rect::from_min_max(pos2(area.min.x, pic.max.y), pos2(area.max.x, pic.max.y + STRIP))))
            }
            None => {
                let space = if fullscreen { full } else { full };
                let size = fit(picture, space.size());
                (Rect::from_center_size(space.center(), size), None)
            }
        };
        if fullscreen {
            ui.painter().rect_filled(full, CornerRadius::ZERO, Color32::BLACK);
        }
        // A whole screen on the phone includes this window: its picture fades out so it does not repeat itself.
        let cover = ui.ctx().animate_bool_with_time(Id::unique("covering"), self.covering(), theme::motion(0.4));
        if cover < 1.0 {
            shell::video_slot(ui, pic);
        }
        if cover > 0.0 {
            let back = if fullscreen { Color32::BLACK } else { bg() };
            ui.painter().rect_filled(pic.expand(1.0), CornerRadius::ZERO, back.gamma_multiply(cover));
        }
        // The picture takes the mouse: while controlling, presses, drags and the wheel go to the phone;
        // otherwise a double click toggles full screen. It hides the cursor while idle.
        let picture_response = ui.interact(pic, Id::unique("picture"), Sense::click_and_drag());
        if controlling {
            let (events, hover) = ui.input(|input| (input.events.clone(), input.pointer.hover_pos()));
            let mut out = Vec::new();
            self.pointer.events(&events, hover, picture_response.hovered(), pic, Instant::now(), &mut out);
            self.send_control(out);
            if self.typing {
                // The picture has the keyboard: Tab and the arrows are for the phone, not for going round the buttons.
                ui.memory_mut(|memory| {
                    memory.request_focus(picture_response.id);
                    let filter = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
                    memory.set_focus_lock_filter(picture_response.id, filter);
                });
                // Lets the input method (for accents, Chinese, Japanese…) open its window over the picture.
                let cursor = Rect::from_center_size(pos2(pic.center().x, pic.max.y - 40.0), vec2(2.0, 20.0));
                ui.ctx().output_mut(|output| {
                    output.ime = Some(egui::output::IMEOutput {
                        purpose: egui::IMEPurpose::Normal,
                        rect: pic,
                        cursor_rect: cursor,
                        should_interrupt_composition: false,
                    })
                });
            }
        }
        if !self.typing && picture_response.has_focus() {
            picture_response.surrender_focus();
        }
        if !controlling && picture_response.double_clicked() {
            self.toggle_fullscreen(window);
        }

        let compact = dock.is_some_and(|(_, compact)| compact);
        let idle = dock.is_none() && !self.over_controls && self.last_activity.elapsed() >= IDLE_AFTER;
        let shown = 1.0 - ui.ctx().animate_bool_with_time(Id::unique("idle"), idle, theme::motion(0.3));
        if idle && picture_response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::None);
        }

        self.over_controls = false;
        let size = if compact { 32.0 } else { 40.0 };
        let keys = if controlling { Self::keys_length(size) } else { 0.0 };
        match (dock, strip) {
            (Some((Dock::Side, _)), Some(strip)) => {
                self.toolbar_column(ui, strip, compact, window);
                if controlling {
                    // The phone's buttons come first, at the top, so Disconnect stays far from them.
                    self.keys_strip(ui, pos2(strip.center().x, strip.min.y + 6.0), true, size);
                }
            }
            (Some((Dock::Bottom, _)), Some(strip)) => {
                let lead = if controlling { keys + 12.0 } else { 0.0 };
                let bar = self.toolbar_row(ui, strip, compact, window, false, 1.0, full.width() >= 1000.0, lead);
                if controlling {
                    self.keys_strip(ui, pos2(bar.min.x - lead, bar.center().y), false, size);
                }
            }
            _ => {
                if shown > 0.0 {
                    self.toolbar_row(ui, full, false, window, true, shown, full.width() >= 520.0, 0.0);
                    if controlling {
                        self.floating_keys(ui, full, shown);
                    }
                }
            }
        }
        if self.presenter.is_some() {
            let stage = match (dock, strip) {
                (Some((Dock::Side, _)), Some(strip)) => Rect::from_min_max(area.min, pos2(strip.min.x, area.max.y)),
                (Some((Dock::Bottom, _)), Some(strip)) => Rect::from_min_max(area.min, pos2(area.max.x, strip.min.y)),
                _ => area,
            };
            self.presenting_card(ui, stage, pic);
        }
        self.title_bar(ui, window, full, if dock.is_some() { 1.0 } else { shown }, dock.is_none());
        if self.stats_open {
            let monitor = window.current_monitor();
            self.display_hz = monitor.and_then(|monitor| monitor.refresh_rate_millihertz()).map(|mhz| mhz as f32 / 1000.0);
            self.stats_panel(ui, full, fullscreen, &frame);
        }
        self.recording_ui(ui, pic, if fullscreen { full.min.y } else { full.min.y + TITLE });
        self.hide_at = (dock.is_none() && !idle && !self.over_controls).then(|| self.last_activity + IDLE_AFTER);
        // Measure once a second for the statistics panel.
        self.measure();
    }

    /// Says this PC is showing on the phone, with a Stop button: a bar at the top of the picture, or a card in
    /// the middle once the picture is hidden (or the window is too narrow for a bar).
    fn presenting_card(&mut self, ui: &mut Ui, stage: Rect, pic: Rect) {
        let Some(presenter) = &self.presenter else { return };
        let covering = presenter.covering;
        let since = presenter.started.elapsed().as_secs_f32();
        let t = theme::ease((since / theme::motion(0.5).max(0.001)).min(1.0));
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        let title = "Your phone is showing this PC";
        let detail = if covering {
            "The phone shows your whole screen. Its picture is hidden here so it does not repeat itself."
        } else {
            "The phone shows the window you picked."
        };
        let room = (stage.width() - 36.0).max(120.0);
        let painter = ui.painter().clone();
        let stop_look = |height: f32| Look { kind: Kind::Primary, height, radius: 11, font: theme::semibold(14.0), padding: 18.0, min_width: 0.0 };
        let row_stop = widgets::button_width(ui, "Stop", &stop_look(38.0));
        let row_text = (room - 16.0 - 9.0 - 14.0 - 14.0 - row_stop - 10.0).min(290.0);
        let column = covering || row_text < 150.0;
        let lift = 10.0 * (1.0 - t);

        let (card, stop) = if column {
            let width = room.min(360.0);
            let (title_font, detail_font) = (theme::semibold(17.0), theme::regular(13.5));
            let inner = width - 52.0;
            let title_galley = centered(&painter, title, title_font, TEXT, inner);
            let detail_galley = centered(&painter, detail, detail_font, MUTED, inner);
            let height = 28.0 + 12.0 + 4.0 + 12.0 + title_galley.size().y + 6.0 + detail_galley.size().y + 12.0 + 8.0 + 46.0 + 22.0;
            let center = if covering { stage.center() } else { pos2(pic.center().x, stage.min.y + 18.0 + height / 2.0) };
            let card = Rect::from_center_size(center + vec2(0.0, lift), vec2(width, height));
            let mut y = card.min.y + 28.0;
            ui.scope(|ui| {
                ui.set_opacity(t);
                let painter = ui.painter();
                painter.rect_filled(card, CornerRadius::same(20), over_picture());
                amber_dot(ui, pos2(card.center().x, y + 6.0), 6.0);
                y += 12.0 + 4.0 + 12.0;
                let title_height = title_galley.size().y;
                painter.galley(pos2(card.center().x, y), title_galley, TEXT);
                y += title_height + 6.0;
                let detail_height = detail_galley.size().y;
                painter.galley(pos2(card.center().x, y), detail_galley, MUTED);
                y += detail_height + 12.0 + 8.0;
            });
            (card, Rect::from_min_size(pos2(card.min.x + 26.0, y), vec2(width - 52.0, 46.0)))
        } else {
            let title_galley = painter.layout(title.to_string(), theme::semibold(14.0), TEXT, row_text);
            let detail_galley = painter.layout(detail.to_string(), theme::regular(12.5), MUTED, row_text);
            let text_width = title_galley.size().x.max(detail_galley.size().x);
            let text_height = title_galley.size().y + 2.0 + detail_galley.size().y;
            let width = 16.0 + 9.0 + 14.0 + text_width + 14.0 + row_stop + 10.0;
            let height = text_height.max(38.0) + 20.0;
            let card = Rect::from_min_size(pos2(pic.center().x - width / 2.0, stage.min.y + 18.0 + lift), vec2(width, height));
            ui.scope(|ui| {
                ui.set_opacity(t);
                let painter = ui.painter();
                painter.rect_filled(card, CornerRadius::same(20), over_picture());
                amber_dot(ui, pos2(card.min.x + 16.0 + 4.5, card.center().y), 4.5);
                let x = card.min.x + 16.0 + 9.0 + 14.0;
                let top = card.center().y - text_height / 2.0;
                let title_height = title_galley.size().y;
                painter.galley(pos2(x, top), title_galley, TEXT);
                painter.galley(pos2(x, top + title_height + 2.0), detail_galley, MUTED);
            });
            (card, Rect::from_min_size(pos2(card.max.x - 10.0 - row_stop, card.center().y - 19.0), vec2(row_stop, 38.0)))
        };
        let stopped = ui
            .scope(|ui| {
                ui.set_opacity(t);
                widgets::button_in(ui, stop, "Stop", &stop_look(stop.height()), true).clicked()
            })
            .inner;
        if ui.rect_contains_pointer(card) {
            self.over_controls = true;
        }
        if stopped {
            self.stop_presenting(true);
        }
    }

    /// The toolbar's buttons, in order: icon, label, what it does, and whether it is lit.
    fn toolbar_buttons(&self) -> Vec<(&'static Icon, &'static str, Tool, bool)> {
        let mut buttons = Vec::new();
        if self.control_phone.is_some() {
            let on = self.controlling();
            buttons.push((&icons::POINTER, if on { "Stop controlling the phone" } else { "Control the phone" }, Tool::Control, on));
        }
        if self.present_ready && capture::supported() {
            let on = self.presenter.is_some();
            let label = if on { "Stop showing this PC on the phone" } else { "Show this PC on the phone" };
            buttons.push((&icons::PRESENT, label, Tool::Present, on));
        }
        buttons.extend([
            (&icons::STATS, "Statistics (S)", Tool::Stats, self.stats_open),
            (&icons::CAMERA, "Save screenshot (C)", Tool::Screenshot, false),
            if self.recording.is_some() {
                (&icons::STOP, "Stop recording (R)", Tool::Record, true)
            } else {
                (&icons::RECORD, "Record the screen (R)", Tool::Record, false)
            },
            (&icons::FULLSCREEN, "Full screen (F)", Tool::Fullscreen, false),
        ]);
        buttons
    }

    /// The phone's own buttons, shown while controlling it: icon, label, and the key sent (`None` for typing).
    fn phone_keys(&self) -> [(&'static Icon, &'static str, Option<&'static str>); 6] {
        [
            (&icons::VOLUME_UP, "Volume up", Some("volume_up")),
            (&icons::VOLUME_DOWN, "Volume down", Some("volume_down")),
            (&icons::BACK, "Back (right click)", Some("back")),
            (&icons::HOME, "Home (middle click)", Some("home")),
            (&icons::RECENTS, "Recent apps", Some("recents")),
            (&icons::KEYBOARD, if self.typing { "Stop typing on the phone (Esc)" } else { "Type on the phone (K)" }, None),
        ]
    }

    /// Draws the phone's buttons in a column (`vertical`) or a row from `start`; returns the far end. A rule
    /// follows the volume buttons.
    fn keys_strip(&mut self, ui: &mut Ui, start: egui::Pos2, vertical: bool, size: f32) -> f32 {
        let look = IconLook::toolbar(size);
        let mut at = if vertical { start.y } else { start.x };
        let mut pressed = None;
        for (index, (icon, label, key)) in self.phone_keys().into_iter().enumerate() {
            if index == 2 {
                let (a, b) = if vertical { (start.x - 11.0, start.x + 11.0) } else { (start.y - 11.0, start.y + 11.0) };
                if vertical {
                    ui.painter().hline(a..=b, at + 4.5, Stroke::new(1.0, hairline()));
                } else {
                    ui.painter().vline(at + 4.5, a..=b, Stroke::new(1.0, hairline()));
                }
                at += 9.0;
            }
            let rect = if vertical {
                Rect::from_min_size(pos2(start.x - size / 2.0, at), vec2(size, size))
            } else {
                Rect::from_min_size(pos2(at, start.y - size / 2.0), vec2(size, size))
            };
            let on = key.is_none() && self.typing;
            if widgets::icon_button(ui, Id::unique("phone-key").with(index), rect, icon, IconLook { on, ..look }, label).clicked() {
                pressed = Some(key);
            }
            at += size + 2.0;
        }
        match pressed {
            Some(Some(key)) => self.press_key(key),
            Some(None) => self.set_typing(!self.typing),
            None => {}
        }
        at - 2.0
    }

    /// The length of [`Self::keys_strip`] with buttons of `size`.
    fn keys_length(size: f32) -> f32 {
        6.0 * (size + 2.0) - 2.0 + 9.0
    }

    fn run_tool(&mut self, tool: Tool, window: &Window) {
        match tool {
            Tool::Stats => self.toggle_stats(),
            Tool::Control => self.toggle_control(),
            Tool::Present => self.toggle_present(window),
            Tool::Screenshot => self.screenshot(),
            Tool::Record => self.toggle_recording(),
            Tool::Fullscreen => self.toggle_fullscreen(window),
            Tool::Disconnect => self.disconnect(window),
        }
    }

    /// The controls in a column on the picture's right: the live dot at the top of the toolbar, Disconnect at
    /// the bottom.
    fn toolbar_column(&mut self, ui: &mut Ui, strip: Rect, compact: bool, window: &Window) {
        let size = if compact { 32.0 } else { 40.0 };
        let look = IconLook::toolbar(size);
        let buttons = self.toolbar_buttons();
        let fullscreen = window.fullscreen().is_some();
        let x = strip.center().x;
        let mut y = strip.max.y - 6.0;
        // Disconnect, then a rule, then the rest bottom-up.
        y -= size;
        let mut clicked = None;
        let disconnect = Rect::from_center_size(pos2(x, y + size / 2.0), vec2(size, size));
        if widgets::icon_button(ui, Id::unique("tool-disconnect"), disconnect, &icons::CLOSE, IconLook { danger: true, ..look }, "Disconnect").clicked() {
            clicked = Some(Tool::Disconnect);
        }
        y -= 4.0 + 1.0 + 4.0;
        ui.painter().hline((x - 11.0)..=(x + 11.0), y + 4.5, Stroke::new(1.0, hairline()));
        for (icon, label, tool, on) in buttons.iter().rev() {
            y -= size + 2.0;
            let rect = Rect::from_center_size(pos2(x, y + size / 2.0), vec2(size, size));
            let icon = if *tool == Tool::Fullscreen && fullscreen { &icons::EXIT_FULLSCREEN } else { *icon };
            if widgets::icon_button(ui, Id::unique(label), rect, icon, IconLook { on: *on, ..look }, label).clicked() {
                clicked = Some(*tool);
            }
        }
        if self.sound_on {
            y -= size + 2.0;
            let rect = Rect::from_center_size(pos2(x, y + size / 2.0), vec2(size, size));
            self.sound_control(ui, rect, look, None, Some(strip.min.x));
        }
        y -= 4.0 + 1.0 + 4.0;
        ui.painter().hline((x - 11.0)..=(x + 11.0), y + 4.5, Stroke::new(1.0, hairline()));
        y -= 8.0 + 10.0;
        widgets::live_dot(ui, pos2(x, y + 5.0), 3.5);
        if let Some(tool) = clicked {
            self.run_tool(tool, window);
        }
    }

    /// The controls in a row: below a wide picture, or floating over the picture near the bottom.
    #[allow(clippy::too_many_arguments)]
    /// `lead` keeps room on the left for the phone's buttons; returns where the row went.
    fn toolbar_row(&mut self, ui: &mut Ui, area: Rect, compact: bool, window: &Window, floating: bool, opacity: f32, show_name: bool, lead: f32) -> Rect {
        let size = if compact { 32.0 } else { 40.0 };
        let look = IconLook::toolbar(size);
        let buttons = self.toolbar_buttons();
        let fullscreen = window.fullscreen().is_some();
        let name = if show_name { self.name.clone() } else { String::new() };
        let name_galley = ui.painter().layout_no_wrap(name.clone(), theme::medium(13.5), TEXT);
        let badge = 7.0 + if name.is_empty() { 0.0 } else { 8.0 + name_galley.size().x.min(180.0) } + 8.0;
        let slider = if compact { 0.0 } else { 2.0 + 84.0 + 8.0 };
        let sound = if self.sound_on { size + slider + 2.0 } else { 0.0 };
        let width = badge + 9.0 + sound + buttons.len() as f32 * (size + 2.0) + 9.0 + size;
        let padding = if floating { (14.0, 6.0) } else { (0.0, 0.0) };
        let bar_width = width + padding.0 + padding.1;
        let bar_height = size + 12.0;
        let slide = 16.0 * (1.0 - opacity);
        let rect = if floating {
            Rect::from_min_size(pos2(area.center().x - bar_width / 2.0, area.max.y - 22.0 - bar_height + slide), vec2(bar_width, bar_height))
        } else {
            Rect::from_center_size(area.center() + vec2(lead / 2.0, 0.0), vec2(bar_width, bar_height))
        };
        let mut clicked = None;
        ui.scope(|ui| {
            ui.set_opacity(opacity);
            if floating {
                ui.painter().rect_filled(rect, CornerRadius::same(20), over_picture());
            }
            let y = rect.center().y;
            let mut x = rect.min.x + padding.0;
            widgets::live_dot(ui, pos2(x + 3.5, y), 3.5);
            x += 7.0;
            if !name.is_empty() {
                x += 8.0;
                let mut job = egui::text::LayoutJob::simple_singleline(name.clone(), theme::medium(13.5), TEXT);
                job.wrap = egui::text::TextWrapping::truncate_at_width(180.0);
                let galley = ui.painter().layout_job(job);
                let w = galley.size().x;
                ui.painter().galley(pos2(x, y - galley.size().y / 2.0), galley, TEXT);
                x += w;
            }
            x += 8.0 + 4.0;
            ui.painter().vline(x, (y - 11.0)..=(y + 11.0), Stroke::new(1.0, hairline()));
            x += 5.0;
            if self.sound_on {
                let button = Rect::from_min_size(pos2(x, y - size / 2.0), vec2(size, size));
                x += size + 2.0;
                let track = (!compact).then(|| Rect::from_min_size(pos2(x + 2.0, y - 11.0), vec2(84.0, 22.0)));
                self.sound_control(ui, button, look, track, None);
                x += slider;
            }
            for (icon, label, tool, on) in &buttons {
                let button = Rect::from_min_size(pos2(x, y - size / 2.0), vec2(size, size));
                let icon = if *tool == Tool::Fullscreen && fullscreen { &icons::EXIT_FULLSCREEN } else { *icon };
                if widgets::icon_button(ui, Id::unique(label), button, icon, IconLook { on: *on, ..look }, label).clicked() {
                    clicked = Some(*tool);
                }
                x += size + 2.0;
            }
            x += 2.0;
            ui.painter().vline(x, (y - 11.0)..=(y + 11.0), Stroke::new(1.0, hairline()));
            x += 5.0;
            let button = Rect::from_min_size(pos2(x, y - size / 2.0), vec2(size, size));
            if widgets::icon_button(ui, Id::unique("tool-disconnect"), button, &icons::CLOSE, IconLook { danger: true, ..look }, "Disconnect").clicked() {
                clicked = Some(Tool::Disconnect);
            }
        });
        if floating && ui.rect_contains_pointer(rect) {
            self.over_controls = true;
        }
        if let Some(tool) = clicked {
            self.run_tool(tool, window);
        }
        rect
    }

    /// The phone's buttons over the picture: a column at the right edge, or a row near the bottom in a short
    /// window. They hide with the other controls when the mouse rests.
    fn floating_keys(&mut self, ui: &mut Ui, full: Rect, shown: f32) {
        let size = 40.0;
        let length = Self::keys_length(size);
        let row = full.height() < 420.0;
        let panel = if row {
            Rect::from_min_size(pos2(full.max.x - 14.0 - length - 12.0, full.max.y - 84.0 - size - 12.0 + 12.0 * (1.0 - shown)), vec2(length + 12.0, size + 12.0))
        } else {
            Rect::from_min_size(pos2(full.max.x - 14.0 - size - 12.0 + 12.0 * (1.0 - shown), full.center().y - (length + 12.0) / 2.0), vec2(size + 12.0, length + 12.0))
        };
        ui.scope(|ui| {
            ui.set_opacity(shown);
            ui.painter().rect_filled(panel, CornerRadius::same(20), over_picture());
            if row {
                self.keys_strip(ui, pos2(panel.min.x + 6.0, panel.center().y), false, size);
            } else {
                self.keys_strip(ui, pos2(panel.center().x, panel.min.y + 6.0), true, size);
            }
        });
        if ui.rect_contains_pointer(panel) {
            self.over_controls = true;
        }
    }

    fn stats_panel(&mut self, ui: &mut Ui, full: Rect, fullscreen: bool, frame: &Frame) {
        let top = if fullscreen { 18.0 } else { 50.0 };
        let welcome = self.welcome.clone().unwrap_or_default();
        let display = self.display_hz.map(|hz| format!("{hz:.0} Hz")).unwrap_or_else(|| "–".into());
        let rows: Vec<(&str, String)> = vec![
            ("Connection", match self.stats.path {
                Path::Local => "Local network",
                Path::Direct => "Internet, direct",
                Path::Relayed => "Internet, server",
            }.to_string()),
            ("Resolution", format!("{} × {}", frame.width(), frame.height())),
            ("Received", format!("{:.0} fps", self.meter.received_fps)),
            ("Shown", format!("{:.0} fps", self.meter.shown_fps)),
            ("Display", display),
            ("Bitrate", format!("{:.1} Mbps", self.meter.bitrate)),
            ("Codec", if welcome.codec.is_empty() { "H.264".into() } else { welcome.codec.clone() }),
            ("Decoder", format!("{} · {}", h264::NAME, if self.counters.on_gpu.load(Ordering::Relaxed) { "GPU" } else { "CPU" })),
            ("Sound", match (self.sound_on, self.output.is_some()) {
                (false, _) => "Off on the phone".into(),
                (true, false) => "No speakers found".into(),
                (true, true) if self.silent() => "Muted".into(),
                (true, true) => format!("Opus stereo · {} ms queued", self.sound.queued_ms()),
            }),
            ("Round trip", self.stats.rtt.map(|rtt| format!("{} ms", rtt.as_millis())).unwrap_or_else(|| "–".into())),
            ("Delay on this PC", format!("{:.1} ms", self.meter.lag_ms)),
            ("Packet loss", self.stats.loss.map(|loss| format!("{:.1} %", loss * 100.0)).unwrap_or_else(|| "0 %".into())),
            ("Dropped frames", format!("{}", self.meter.replaced)),
        ];
        let width = 260.0f32.min(full.width() - 36.0);
        let row_height = 19.0;
        let height = 16.0 + 18.0 + 12.0 + rows.len() as f32 * row_height - 7.0 + 16.0;
        let rect = Rect::from_min_size(pos2(full.min.x + 18.0, full.min.y + top), vec2(width, height));
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(20), over_picture());
        let inner = rect.shrink2(vec2(18.0, 16.0));
        painter.text(inner.min, Align2::LEFT_TOP, "Stream", theme::medium(13.0), FAINT);
        let mut y = inner.min.y + 18.0 + 12.0;
        for (label, value) in rows {
            painter.text(pos2(inner.min.x, y), Align2::LEFT_TOP, label, theme::regular(13.0), FAINT);
            painter.text(pos2(inner.max.x, y), Align2::RIGHT_TOP, value, theme::regular(12.5), TEXT);
            y += row_height;
        }
        if ui.rect_contains_pointer(rect) {
            self.over_controls = true;
        }
    }

    fn measure(&mut self) {
        let now = Instant::now();
        let Some(at) = self.meter.at else {
            self.meter.at = Some(now);
            self.meter.decoded = self.counters.decoded.load(Ordering::Relaxed);
            self.meter.shown = self.shown;
            self.meter.bytes = self.stats.bytes;
            return;
        };
        let elapsed = now.duration_since(at).as_secs_f32();
        if elapsed < 1.0 {
            return;
        }
        let decoded = self.counters.decoded.load(Ordering::Relaxed);
        self.meter.received_fps = (decoded - self.meter.decoded) as f32 / elapsed;
        self.meter.shown_fps = (self.shown - self.meter.shown) as f32 / elapsed;
        self.meter.bitrate = self.stats.bytes.saturating_sub(self.meter.bytes) as f32 * 8.0 / elapsed / 1_000_000.0;
        self.meter.replaced = self.counters.replaced.load(Ordering::Relaxed);
        if self.meter.lag_count > 0 {
            self.meter.lag_ms = (self.meter.lag_total / self.meter.lag_count as f64) as f32;
        }
        self.meter.lag_total = 0.0;
        self.meter.lag_count = 0;
        self.meter.at = Some(now);
        self.meter.decoded = decoded;
        self.meter.shown = self.shown;
        self.meter.bytes = self.stats.bytes;
    }

    /// A red dot and how long the recording is, in the picture's corner. It is not in the recording itself.
    fn recording_ui(&self, ui: &mut Ui, pic: Rect, top: f32) {
        let Some((_, since)) = self.recording else { return };
        let elapsed = since.elapsed();
        let words = crate::window::length(elapsed.as_millis() as u64);
        let galley = ui.painter().layout_no_wrap(words.clone(), theme::semibold(12.5), TEXT);
        let size = vec2(galley.size().x + 34.0, 26.0);
        // The statistics have the upper corner.
        let y = if self.stats_open { pic.max.y - 10.0 - size.y } else { pic.min.y.max(top) + 10.0 };
        let rect = Rect::from_min_size(pos2(pic.min.x + 10.0, y), size);
        let response = ui.interact(rect, Id::unique("recording"), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::accesskit::Role::Status, true, format!("Recording, {words}")));
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(13), well().gamma_multiply(0.78));
        painter.circle_filled(pos2(rect.min.x + 14.0, rect.center().y), 4.0, DANGER);
        painter.galley(pos2(rect.min.x + 24.0, rect.center().y - galley.size().y / 2.0), galley, TEXT);
        ui.ctx().request_repaint_after(Duration::from_millis(1_000 - u64::from(elapsed.subsec_millis())));
    }

    fn toast_ui(&mut self, ui: &mut Ui, full: Rect, fullscreen: bool) {
        let Some((message, at)) = &self.toast else { return };
        let elapsed = at.elapsed();
        let showing = elapsed < toast_for(message);
        let t = ui.ctx().animate_bool_with_time(Id::unique("toast").with(at), showing, theme::motion(0.3));
        if t <= 0.0 && !showing {
            return;
        }
        let top = if fullscreen { 22.0 } else { TITLE + 10.0 };
        let font = theme::regular(13.5);
        let galley = ui.painter().layout(message.clone(), font, TEXT, (full.width() - 56.0).max(80.0));
        let size = galley.size() + vec2(32.0, 20.0);
        let rect = Rect::from_min_size(pos2(full.center().x - size.x / 2.0, full.min.y + top - 10.0 * (1.0 - t)), size);
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(18), raised().gamma_multiply(t));
        painter.galley(rect.min + vec2(16.0, 10.0), galley, TEXT.gamma_multiply(t));
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
    }
}

/// Text wrapped to `width` and centred on the x it is painted at.
fn centered(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, width);
    job.halign = egui::Align::Center;
    painter.layout_job(job)
}

/// The amber dot of the presenting card, breathing slowly unless animations are off.
fn amber_dot(ui: &Ui, center: egui::Pos2, radius: f32) {
    if theme::motion(1.0) == 0.0 {
        ui.painter().circle_filled(center, radius + 4.0, AMBER.gamma_multiply(0.16));
        ui.painter().circle_filled(center, radius, AMBER);
        return;
    }
    pulse::circle(ui, center, radius + 4.0, AMBER, |time| 0.16 * (1.0 - 0.5 * pulse::wave(time, 1.6)));
    pulse::circle(ui, center, radius, AMBER, |time| 1.0 - 0.35 * pulse::wave(time, 1.6));
}

fn recorded_words(recorded: &Recorded) -> String {
    let place = recorded.files.first().and_then(|file| file.parent()).map(|folder| {
        // "Videos/Lumen": enough to find it by.
        let names: Vec<_> = folder.iter().rev().take(2).map(|name| name.to_string_lossy()).collect();
        names.into_iter().rev().collect::<Vec<_>>().join(std::path::MAIN_SEPARATOR_STR)
    });
    match (place, &recorded.problem) {
        (Some(place), None) if recorded.files.len() == 1 => format!("Recording saved in {place}"),
        (Some(place), None) => format!("Saved as {} recordings in {place}, one for each way the phone was turned", recorded.files.len()),
        (Some(place), Some(problem)) => format!("The recording ended early ({problem}). What there was is in {place}"),
        (None, problem) => format!("Could not record: {}", problem.as_deref().unwrap_or("nothing came")),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    Control,
    Present,
    Stats,
    Screenshot,
    Record,
    Fullscreen,
    Disconnect,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dock {
    Side,
    Bottom,
}

/// Puts the controls next to the picture instead of over it: in a column on its right or a row below it,
/// whichever leaves the picture larger. They float over it only when neither fits, and in full screen also when
/// a strip would make the picture smaller. Returns where, and whether the buttons must shrink to fit.
fn dock(area: egui::Vec2, picture: egui::Vec2, buttons: usize, fullscreen: bool) -> Option<(Dock, bool)> {
    if picture.x <= 0.0 || picture.y <= 0.0 {
        return None;
    }
    let scale = |w: f32, h: f32| (w / picture.x).min(h / picture.y);
    // The strip's length with buttons of this size: 2 px between them, and the rules and the live dot.
    let length = |size: f32| buttons as f32 * (size + 2.0) + 64.0;
    let full = scale(area.x, area.y) * 0.995;
    let places = [(Dock::Side, area.y, scale(area.x - STRIP, area.y)), (Dock::Bottom, area.x, scale(area.x, area.y - STRIP))];
    places
        .into_iter()
        .filter(|(_, room, scale)| *room >= length(32.0) && (!fullscreen || *scale >= full))
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(dock, room, _)| (dock, room < length(40.0)))
}

/// The largest size with the picture's shape inside `room`.
fn fit(picture: egui::Vec2, room: egui::Vec2) -> egui::Vec2 {
    let scale = (room.x / picture.x).min(room.y / picture.y).max(0.0);
    vec2((picture.x * scale).floor(), (picture.y * scale).floor())
}

/// The six PIN boxes: three, a gap, three. The next box to fill has an amber edge; while the PIN is checked, the boxes
/// light up one after another.
fn pin_cells(ui: &mut Ui, width: f32, pin: &str, digit_at: &[Option<Instant>; PIN_LENGTH], checking: bool) {
    const BETWEEN: f32 = 7.0;
    const MIDDLE: f32 = 12.0;
    let cell = (width - MIDDLE - BETWEEN * (PIN_LENGTH - 1) as f32) / PIN_LENGTH as f32;
    let (row, _) = ui.allocate_exact_size(vec2(width, (cell * 1.2).clamp(44.0, 62.0)), Sense::hover());
    let time = ui.input(|input| input.time);
    for index in 0..PIN_LENGTH {
        let x = row.min.x + (cell + BETWEEN) * index as f32 + if index >= PIN_LENGTH / 2 { MIDDLE } else { 0.0 };
        let rect = Rect::from_min_size(pos2(x, row.min.y), vec2(cell, row.height()));
        let edge = match checking {
            true if theme::motion(1.0) > 0.0 => {
                let phase = ((time - index as f64 * 0.06) % 0.9 / 0.9) as f32;
                (1.0 - (phase * 2.0 - 1.0).abs()).max(0.0)
            }
            true => 0.6,
            false if index == pin.len() => 1.0,
            false => 0.0,
        };
        let digit = pin.chars().nth(index).map(|digit| {
            let there = digit_at[index].map_or(1.0, |at| theme::ease((at.elapsed().as_secs_f32() / theme::motion(0.32).max(0.001)).min(1.0)));
            (digit, there)
        });
        scene::digit(ui.painter(), rect, digit, edge);
    }
}

/// A phone-shaped window that fits the screen; it refits once the first picture shows the real shape.
fn first_size(window: &Window) {
    let scale = window.scale_factor() as f32;
    let room = work_area(window, scale);
    let height = (room.height() * 0.82).min(860.0).max(320.0);
    let width = ((height - TITLE) * 9.0 / 19.5 + STRIP).min(room.width() * 0.9);
    place(window, vec2(width.round(), height.round()), room.center(), room);
}

/// The display's work area in logical pixels.
fn work_area(window: &Window, scale: f32) -> Rect {
    match system::work_area(window) {
        Some(area) => Rect::from_min_max(
            pos2(area.left as f32 / scale, area.top as f32 / scale),
            pos2(area.right as f32 / scale, area.bottom as f32 / scale),
        ),
        None => Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 800.0)),
    }
}

/// Gives the window this size with its centre at `centre`, kept inside `room`.
fn place(window: &Window, size: egui::Vec2, centre: egui::Pos2, room: Rect) {
    let x = (centre.x - size.x / 2.0).min(room.max.x - size.x).max(room.min.x);
    let y = (centre.y - size.y / 2.0).min(room.max.y - size.y).max(room.min.y);
    let _ = window.request_inner_size(LogicalSize::new(size.x as f64, size.y as f64));
    window.set_outer_position(LogicalPosition::new(x.round() as f64, y.round() as f64));
}

fn file_safe(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) || c.is_control() { ' ' } else { c }).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() { "Phone".into() } else { cleaned.chars().take(60).collect() }
}

/// Local date and time for a file name, like 2026-12-16 18.04.31.
fn timestamp() -> String {
    let [year, month, day, hour, minute, second] = system::local_time();
    format!("{year:04}-{month:02}-{day:02} {hour:02}.{minute:02}.{second:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upright_pictures_dock_on_the_side() {
        let dock = dock(vec2(420.0, 820.0), vec2(1080.0, 2340.0), 5, false);
        assert_eq!(dock.map(|(dock, _)| dock), Some(Dock::Side));
    }

    #[test]
    fn wide_pictures_dock_below() {
        let dock = dock(vec2(1200.0, 700.0), vec2(2340.0, 1080.0), 5, false);
        assert_eq!(dock.map(|(dock, _)| dock), Some(Dock::Bottom));
    }

    #[test]
    fn tiny_windows_float_the_controls() {
        assert_eq!(dock(vec2(200.0, 150.0), vec2(1080.0, 2340.0), 5, false), None);
    }

    #[test]
    fn full_screen_docks_only_when_the_picture_keeps_its_size() {
        // A phone picture on a wide screen has room on its side: it docks.
        assert_eq!(dock(vec2(1920.0, 1080.0), vec2(1080.0, 2340.0), 5, true).map(|(dock, _)| dock), Some(Dock::Side));
        // A wide picture filling the screen would shrink: the controls float.
        assert_eq!(dock(vec2(1920.0, 1080.0), vec2(1920.0, 1080.0), 5, true), None);
    }

    #[test]
    fn file_names_lose_reserved_characters() {
        assert_eq!(file_safe("Galaxy: A7?"), "Galaxy  A7");
        assert_eq!(file_safe("  "), "Phone");
    }
}
