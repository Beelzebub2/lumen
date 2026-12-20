//! Lumen for Windows: finds Lumen phones on the network and shows each phone's screen in a window of its own.
//! Native throughout: winit windows, Direct3D 11 drawing, Media Foundation decoding and WebRTC from str0m.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod discovery;
mod legacy;
mod main_window;
mod media;
mod net;
mod present;
mod settings_window;
mod shared;
mod store;
mod sync;
mod system;
mod tray;
mod update;
mod viewer;

use lumen_kit::{gfx, ui};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use discovery::Discovery;
use gfx::Gpu;
use lumen_link::message::features;
use main_window::{MainWindow, Request};
use settings_window::{Section, SettingsWindow, View};
use shared::Shared;
use store::Store;
use sync::link::{LinkEvent, Links};
use sync::toast::ToastEvent;
use sync::Hub;
use tray::{Tray, TrayEvent, TrayPhone};
use update::Updater;
use viewer::Viewer;

/// Wake-ups for the window loop from other threads.
#[derive(Debug)]
pub enum UserEvent {
    /// Something for this window changed: draw it again.
    Wake(WindowId),
    /// The phone list or the saved phones changed.
    Phones,
    /// A window asked to close.
    Close(WindowId),
    /// Assistive technology asked a window for its contents or to act on a control.
    Access(egui_winit::accesskit_winit::Event),
    /// A linked phone said something, or a link came up or went down.
    Link(LinkEvent),
    /// The notification-area icon, the clipboard, or the PC being locked.
    Tray(TrayEvent),
    /// The person acted on a phone notification.
    Toast(ToastEvent),
}

impl From<egui_winit::accesskit_winit::Event> for UserEvent {
    fn from(event: egui_winit::accesskit_winit::Event) -> Self {
        UserEvent::Access(event)
    }
}

struct App {
    shared: Arc<Shared>,
    main: Option<MainWindow>,
    viewers: HashMap<WindowId, Viewer>,
    settings: Option<SettingsWindow>,
    tray: Option<Tray>,
    hub: Option<Hub>,
    /// Started at sign-in: the main window waits in the notification area until asked for.
    background: bool,
}

impl App {
    fn show_main(&mut self) {
        let open = self.open_ids();
        let Some(main) = &mut self.main else { return };
        main.shell.show();
        // A hidden window gets no paint messages: drawing it here shows it.
        let _ = main.draw(&open);
    }

    fn open_settings(&mut self, event_loop: &ActiveEventLoop, section: Option<Section>) {
        if let Some(settings) = &mut self.settings {
            if let Some(section) = section {
                settings.open_section(section);
            }
            settings.shell.show();
            settings.shell.window.request_redraw();
            return;
        }
        match SettingsWindow::new(event_loop, Arc::clone(&self.shared), section.unwrap_or(Section::General)) {
            Ok(settings) => {
                self.settings = Some(settings);
                self.draw_settings(event_loop);
            }
            Err(error) => log::error!("Could not open Lumen's settings: {error}"),
        }
    }

    fn view(&self) -> View {
        let settings = self.shared.store.get();
        let links = settings.phones.keys().filter_map(|id| self.shared.links.get(id).map(|link| (id.clone(), link))).collect();
        let (apps, history) = match &self.hub {
            Some(hub) => (hub.apps(), hub.history.len()),
            None => Default::default(),
        };
        View { links, apps, history, update: self.shared.updater.state() }
    }

    fn draw_settings(&mut self, event_loop: &ActiveEventLoop) {
        let view = self.view();
        let Some(settings) = &mut self.settings else { return };
        let requests = settings.draw(&view);
        for request in requests {
            match request {
                settings_window::Request::Changed => {
                    if let Some(hub) = &self.hub {
                        hub.apply_settings();
                    }
                    self.redraw_main();
                }
                settings_window::Request::ClearNotifications => {
                    if let Some(hub) = &mut self.hub {
                        hub.clear();
                    }
                }
                settings_window::Request::Ring(phone) => {
                    if let Some(hub) = &self.hub {
                        hub.ring(&phone);
                    }
                }
                settings_window::Request::Speaker(phone, on) => self.shared.links.set_speaker(&phone, on),
                settings_window::Request::ForgetEverything => {
                    let _ = system::set_start_at_sign_in(false);
                    self.shared.store.forget_everything();
                    if let Some(hub) = &mut self.hub {
                        hub.clear();
                        hub.apply_settings();
                    }
                    self.redraw_main();
                }
                settings_window::Request::Close => self.settings = None,
            }
        }
        let _ = event_loop;
    }

    fn redraw_settings(&self) {
        if let Some(settings) = &self.settings {
            settings.shell.window.request_redraw();
        }
    }

    /// The main window's close button: Lumen keeps running in the notification area when that is on.
    fn close_main(&mut self, event_loop: &ActiveEventLoop) {
        if self.shared.store.get().background && self.tray.is_some() {
            if let Some(main) = &mut self.main {
                main.shell.hide();
            }
        } else {
            event_loop.exit();
        }
    }

    /// Tells the notification-area menu and tip which phones are linked.
    fn update_tray(&mut self) {
        let Some(tray) = &mut self.tray else { return };
        let settings = self.shared.store.get();
        let linked = self.shared.links.linked();
        let phones: Vec<TrayPhone> = linked
            .iter()
            .map(|(id, link)| {
                let name = link.hello.as_ref().map(|hello| hello.name.clone()).filter(|name| !name.is_empty());
                TrayPhone {
                    id: id.clone(),
                    name: name.or_else(|| settings.phones.get(id).map(|saved| saved.name.clone())).unwrap_or_else(|| "phone".into()),
                    rings: link.can(features::RING),
                    plays: link.can(features::SPEAKER),
                    speaker: link.speaker,
                }
            })
            .collect();
        let speakers = phones.iter().filter(|phone| phone.speaker).count();
        tray.set_phones(phones);
        let tip = match (linked.len(), speakers) {
            (0, _) => "Lumen".to_string(),
            (_, 1..) => "Lumen · this PC's sound plays on your phone".to_string(),
            (1, _) => "Lumen · 1 phone linked".to_string(),
            (count, _) => format!("Lumen · {count} phones linked"),
        };
        tray.set_tip(&tip);
    }

    fn update_presenting(&mut self) {
        let presenting = self.viewers.values().any(Viewer::is_presenting);
        if let Some(hub) = &mut self.hub {
            hub.presenting = presenting;
        }
    }
    fn open_ids(&self) -> HashSet<String> {
        self.viewers.values().map(|viewer| viewer.phone_id().to_string()).collect()
    }

    fn open_phone(&mut self, event_loop: &ActiveEventLoop, phone: &discovery::Phone) {
        if let Some(viewer) = self.viewers.values_mut().find(|viewer| viewer.phone_id() == phone.id) {
            viewer.set_address(&phone.address);
            let window = &viewer.shell.window;
            window.set_minimized(false);
            window.focus_window();
            return;
        }
        match Viewer::new(event_loop, Arc::clone(&self.shared), phone) {
            Ok(mut viewer) => {
                // A hidden window gets no paint messages, so the first frame is drawn here; it shows the window.
                viewer.draw();
                self.viewers.insert(viewer.shell.window.id(), viewer);
                self.redraw_main();
            }
            Err(error) => log::error!("Could not open a window for {}: {error}", phone.name),
        }
    }

    fn redraw_main(&self) {
        if let Some(main) = &self.main {
            main.shell.window.request_redraw();
        }
    }

    fn handle(&mut self, event_loop: &ActiveEventLoop, requests: Vec<Request>) {
        for request in requests {
            match request {
                Request::Open(phone) => self.open_phone(event_loop, &phone),
                Request::Close => self.close_main(event_loop),
                Request::Settings => self.open_settings(event_loop, None),
                Request::Speaker(phone, on) => self.shared.links.set_speaker(&phone, on),
                Request::InstallUpdate => match self.shared.updater.install() {
                    Ok(()) => event_loop.exit(),
                    Err(error) => log::error!("{error}"),
                },
            }
        }
    }

    fn auto_open(&mut self, event_loop: &ActiveEventLoop) {
        let open = self.open_ids();
        let Some(main) = &mut self.main else { return };
        for phone in main.auto_open(&open) {
            self.open_phone(event_loop, &phone);
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.tray.is_none() {
            let proxy = self.shared.proxy.clone();
            match Tray::new(move |event| {
                let _ = proxy.send_event(UserEvent::Tray(event));
            }) {
                Ok(tray) => {
                    let proxy = self.shared.proxy.clone();
                    let toasts: Arc<dyn Fn(ToastEvent) + Send + Sync> = Arc::new(move |event| {
                        let _ = proxy.send_event(UserEvent::Toast(event));
                    });
                    self.hub = Some(Hub::new(Arc::clone(&self.shared), Arc::clone(&self.shared.links), tray.window(), toasts));
                    self.tray = Some(tray);
                }
                Err(error) => log::warn!("No notification-area icon: {error}"),
            }
        }
        let first = self.main.is_none();
        if self.main.is_none() {
            match MainWindow::new(event_loop, Arc::clone(&self.shared)) {
                Ok(mut main) if self.background && self.tray.is_some() => {
                    main.shell.hide();
                    self.main = Some(main);
                }
                Ok(mut main) => {
                    // A hidden window gets no paint messages, so the first frame is drawn here; it shows the window.
                    let requests = main.draw(&HashSet::new());
                    self.main = Some(main);
                    self.handle(event_loop, requests);
                }
                Err(error) => {
                    log::error!("Could not open Lumen's window: {error}");
                    event_loop.exit();
                }
            }
        }
        // For testing a debug build: LUMEN_OPEN_SETTINGS=phones opens Settings at that section.
        #[cfg(debug_assertions)]
        if first {
            let section = match std::env::var("LUMEN_OPEN_SETTINGS").unwrap_or_default().as_str() {
                "general" => Some(Section::General),
                "phones" => Some(Section::Phones),
                "notifications" => Some(Section::Notifications),
                "clipboard" => Some(Section::Clipboard),
                "screen" => Some(Section::Screen),
                "privacy" => Some(Section::Privacy),
                "about" => Some(Section::About),
                _ => None,
            };
            if section.is_some() {
                self.open_settings(event_loop, section);
            }
        }
        let _ = first;
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wake(id) => {
                if let Some(viewer) = self.viewers.get(&id) {
                    viewer.shell.window.request_redraw();
                } else if self.main.as_ref().is_some_and(|main| main.shell.window.id() == id) {
                    self.redraw_main();
                }
            }
            UserEvent::Phones => {
                self.auto_open(event_loop);
                self.redraw_main();
                self.redraw_settings();
            }
            UserEvent::Link(event) => {
                if let Some(hub) = &mut self.hub {
                    hub.on_link(event);
                }
                self.update_tray();
                self.redraw_main();
                if let Some(settings) = &self.settings {
                    settings.shell.window.request_redraw();
                }
            }
            UserEvent::Tray(event) => match event {
                TrayEvent::Open => self.show_main(),
                TrayEvent::Settings => self.open_settings(event_loop, None),
                TrayEvent::Quit => event_loop.exit(),
                TrayEvent::Ring(phone) => {
                    if let Some(hub) = &self.hub {
                        hub.ring(&phone);
                    }
                }
                TrayEvent::Speaker(phone, on) => self.shared.links.set_speaker(&phone, on),
                TrayEvent::Clipboard => {
                    if let Some(hub) = &mut self.hub {
                        hub.on_clipboard();
                    }
                }
                TrayEvent::Locked(locked) => {
                    if let Some(hub) = &mut self.hub {
                        hub.on_locked(locked);
                    }
                }
            },
            UserEvent::Toast(event) => {
                self.update_presenting();
                let phone = self.hub.as_mut().and_then(|hub| hub.on_toast(event));
                if let Some(phone) = phone {
                    // Clicked: bring that phone's window forward, when one is open.
                    if let Some(viewer) = self.viewers.values_mut().find(|viewer| viewer.phone_id() == phone) {
                        viewer.shell.show();
                        viewer.shell.window.request_redraw();
                    }
                }
                if let Some(settings) = &self.settings {
                    settings.shell.window.request_redraw();
                }
            }
            UserEvent::Close(id) => {
                self.viewers.remove(&id);
                self.update_presenting();
                self.redraw_main();
            }
            UserEvent::Access(event) => {
                let id = event.window_id;
                let shell = match self.viewers.get_mut(&id) {
                    Some(viewer) => Some(&mut viewer.shell),
                    None => match self.main.as_mut().map(|main| &mut main.shell).filter(|shell| shell.window.id() == id) {
                        Some(shell) => Some(shell),
                        None => self.settings.as_mut().map(|settings| &mut settings.shell).filter(|shell| shell.window.id() == id),
                    },
                };
                if let Some(shell) = shell {
                    if shell.on_access(event.window_event) {
                        shell.window.request_redraw();
                    }
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(settings) = self.settings.as_mut().filter(|settings| settings.shell.window.id() == id) {
            match event {
                WindowEvent::CloseRequested => self.settings = None,
                WindowEvent::RedrawRequested => self.draw_settings(event_loop),
                event => {
                    if settings.shell.on_event(&event) {
                        settings.shell.window.request_redraw();
                    }
                }
            }
            return;
        }
        if let Some(main) = self.main.as_mut().filter(|main| main.shell.window.id() == id) {
            match event {
                WindowEvent::CloseRequested => self.close_main(event_loop),
                WindowEvent::RedrawRequested => {
                    let open = self.open_ids();
                    let main = self.main.as_mut().unwrap();
                    let requests = main.draw(&open);
                    self.handle(event_loop, requests);
                }
                event => {
                    if main.shell.on_event(&event) {
                        main.shell.window.request_redraw();
                    }
                }
            }
            return;
        }
        let Some(viewer) = self.viewers.get_mut(&id) else { return };
        match event {
            WindowEvent::CloseRequested => {
                self.viewers.remove(&id);
                self.redraw_main();
            }
            WindowEvent::RedrawRequested => {
                viewer.draw();
                self.update_presenting();
            }
            event => {
                if viewer.shell.on_event(&event) {
                    viewer.shell.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        let shells = self
            .main
            .iter()
            .map(|main| &main.shell)
            .chain(self.viewers.values().map(|viewer| &viewer.shell))
            .chain(self.settings.iter().map(|settings| &settings.shell));
        for shell in shells {
            if let Some(at) = shell.repaint_at {
                if at <= now {
                    shell.window.request_redraw();
                } else {
                    next = Some(next.map_or(at, |current| current.min(at)));
                }
            }
        }
        event_loop.set_control_flow(match next {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,str0m=warn,mdns_sd=warn")).init();
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    media::h264::startup();
    let gpu = match Gpu::new() {
        Ok(gpu) => gpu,
        Err(error) => {
            log::error!("No Direct3D 11 device: {error}");
            return;
        }
    };
    log::info!("Graphics ready (hardware: {}, tearing: {})", gpu.hardware, gpu.tearing);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("lumen-net")
        .enable_all()
        .build()
        .expect("network threads");
    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("window loop");
    let proxy = event_loop.create_proxy();

    let store = Arc::new(Store::open());
    legacy::import(&store);
    let notify: Arc<dyn Fn() + Send + Sync> = {
        let proxy = proxy.clone();
        Arc::new(move || {
            let _ = proxy.send_event(UserEvent::Phones);
        })
    };
    let discovery = {
        let _guard = runtime.enter();
        Discovery::start(Arc::clone(&notify))
    };
    let pc_name: String = system::computer_name().unwrap_or_else(|| "Windows PC".into()).chars().take(48).collect();
    let links = {
        let proxy = proxy.clone();
        let events: Arc<dyn Fn(LinkEvent) + Send + Sync> = Arc::new(move |event| {
            let _ = proxy.send_event(UserEvent::Link(event));
        });
        Links::start(Arc::clone(&store), Arc::clone(&discovery), runtime.handle(), &pc_name, events)
    };
    let updater = Arc::new(Updater::new());
    {
        let _guard = runtime.enter();
        Updater::start(Arc::clone(&updater), Arc::clone(&notify));
    }
    // Phones added by hand are looked for again while they are away; mDNS may never see them.
    {
        let discovery = Arc::clone(&discovery);
        let store = Arc::clone(&store);
        runtime.spawn(async move {
            loop {
                let listed: HashSet<String> = discovery.phones().into_iter().map(|phone| phone.address).collect();
                for address in store.get().addresses {
                    if !listed.contains(&address) {
                        let _ = discovery.add(&address).await;
                    }
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }

    let shared = Arc::new(Shared {
        gpu,
        store,
        discovery,
        updater,
        links,
        runtime: runtime.handle().clone(),
        proxy,
        pc_name,
    });
    let background = std::env::args().any(|arg| arg == "--background");
    let mut app = App { shared, main: None, viewers: HashMap::new(), settings: None, tray: None, hub: None, background };
    if let Err(error) = event_loop.run_app(&mut app) {
        log::error!("Window loop ended: {error}");
    }
    // Closing the windows says goodbye to each phone; give those messages a moment to leave.
    app.viewers.clear();
    drop(app);
    runtime.shutdown_timeout(Duration::from_millis(500));
}
