//! Lumen for Windows and Linux: one window for the phones on the network and every setting, and each phone's screen in a
//! window of its own, in that phone's shape.
//! Native throughout: winit windows and WebRTC from str0m, with Direct3D 11 drawing and Media Foundation decoding on
//! Windows, OpenGL and GStreamer on Linux. What each system does its own way has a file for Linux in `linux`, under the
//! name of the one for Windows, with the same things in it.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desk;
mod discovery;
mod events;
mod explorer;
#[cfg_attr(target_os = "linux", path = "linux/instance.rs")]
mod instance;
#[cfg(windows)]
mod legacy;
mod media;
mod net;
mod notes;
#[cfg_attr(target_os = "linux", path = "linux/ocr.rs")]
mod ocr;
#[cfg_attr(target_os = "linux", path = "linux/present.rs")]
mod present;
mod scene;
mod shared;
mod start;
mod store;
mod sync;
#[cfg_attr(target_os = "linux", path = "linux/system.rs")]
mod system;
#[cfg_attr(target_os = "linux", path = "linux/tray.rs")]
mod tray;
mod update;
mod viewer;
mod window;

use lumen_kit::ui::shell;
use lumen_kit::{gfx, picture, ui};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

use discovery::Discovery;
use explorer::{Explorer, PhoneSpec};
use gfx::Gpu;
use lumen_link::message::features;
use notes::cards::{Cards, Job};
use notes::menu::{Contents, Menu, Pick};
use shared::Shared;
use start::beside::Beside;
use start::message::Act;
use start::{StartEvent, StartPanel};
use store::{Settings, Store};
use sync::files::{Files, FilesEvent};
use sync::link::{LinkEvent, Links, PhoneLink};
use desk::Desk;
use sync::remote::Remote;
use sync::shelf::Shelf;
use sync::toast::ToastEvent;
use sync::{Hub, HubEvent};
use tray::{Tray, TrayEvent};
use update::Updater;
use viewer::Viewer;
use window::{MainWindow, Request, Tab, View};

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
    /// Something in Lumen's panel in the Start menu.
    Start(StartEvent),
    /// Files came or went, or what plays here changed.
    Hub(HubEvent),
    /// Lumen's own window shows something new.
    Draw,
    /// A phone began to look at this PC's screen, or stopped.
    Desk,
    /// The person chose files to send to this phone.
    Chosen { phone: String, to: Option<String>, files: Result<Vec<PathBuf>, String> },
    /// A photo that the person wants to copy is here.
    Photo(Arc<Vec<u8>>),
    /// Action requested from Windows 11 File Explorer's native status flyout.
    ExplorerAction(explorer::ExplorerAction),
}

impl From<egui_winit::accesskit_winit::Event> for UserEvent {
    fn from(event: egui_winit::accesskit_winit::Event) -> Self {
        UserEvent::Access(event)
    }
}

/// How large a copied photo is, at most: enough for any page or message, and small enough for every program.
const COPIED_PHOTO: u32 = 2048;

struct App {
    shared: Arc<Shared>,
    main: Option<MainWindow>,
    viewers: HashMap<WindowId, Viewer>,
    tray: Option<Tray>,
    hub: Option<Hub>,
    /// Phone notifications in a corner of the screen, and the menu at the icon.
    cards: Cards,
    menu: Menu,
    /// Small windows can float above others here, as cards and the menu do.
    floats: bool,
    /// The phone panel in the Start menu, where Windows has a place for it.
    start: Option<StartPanel>,
    /// The same panel in a window of its own, next to the Start of Smooth.
    beside: Beside,
    /// Cached base64 wallpaper JPEG per saved phone ID for the Start menu panel: `(wallpaper_id, jpeg_base64)`.
    start_wallpapers: HashMap<String, (Option<u32>, Option<String>)>,
    /// Started at sign-in: Lumen's window waits in the notification area until asked for.
    background: bool,
    /// Files that are being dropped on a window. They come one by one.
    dropped: Option<(WindowId, Vec<PathBuf>)>,
}

impl App {
    /// Shows the window, at `tab` when one is asked for.
    fn show_main(&mut self, event_loop: &ActiveEventLoop, tab: Option<Tab>) {
        let Some(main) = &mut self.main else { return };
        if let Some(tab) = tab {
            main.open_tab(tab);
        }
        self.shared.discovery.set_active(true);
        self.shared.links.look();
        main.show(event_loop);
        // A hidden window gets no paint messages: drawing it here shows it.
        self.draw_main(event_loop);
    }

    fn view(&self) -> View {
        let settings = self.shared.store.get();
        let links = self.saved_links(&settings);
        let (apps, feed, history) = match &self.hub {
            Some(hub) => (hub.apps(), hub.feed(&settings), hub.history.len()),
            None => Default::default(),
        };
        let update = self.shared.updater.state();
        // For testing a debug build: LUMEN_UPDATE_READY=9.9.9 shows that version as ready to install.
        #[cfg(debug_assertions)]
        let update = std::env::var("LUMEN_UPDATE_READY").map_or(update, |version| update::UpdateState::Ready { version });
        let doing = self.hub.as_ref().map(|hub| hub.doing.clone()).unwrap_or_default();
        View { open: self.open_ids(), links, doing, apps, feed, history, update, start: self.start.as_ref().map(StartPanel::status), floats: self.floats }
    }

    fn saved_links(&self, settings: &Settings) -> BTreeMap<String, PhoneLink> {
        settings.phones.keys().filter_map(|id| self.shared.links.get(id).map(|link| (id.clone(), link))).collect()
    }

    /// Something Lumen shows has changed: its window draws again, and the icon, its menu and the panel in the Start menu
    /// follow.
    fn refresh(&mut self) {
        self.redraw_main();
        self.update_tray();
        self.sync_explorer();
        if self.menu.is_open() {
            let contents = self.menu_contents();
            self.menu.set(contents);
        }
        self.refresh_start();
    }

    fn refresh_start(&mut self) {
        if self.start.is_none() {
            return;
        }
        let settings = self.shared.store.get();
        if !settings.start_panel {
            if let Some(start) = &mut self.start {
                start.show(None);
            }
            return;
        }
        let state = self.start_state(&settings);
        if self.beside.is_wanted() {
            self.beside.set(state.clone());
        }
        if let Some(start) = &mut self.start {
            start.show(Some(state));
        }
    }

    /// What the panel in the Start menu shows.
    fn start_state(&mut self, settings: &Settings) -> start::message::State {
        let links = self.saved_links(settings);
        self.start_wallpapers(settings, &links);
        let facts = start::Facts { settings, links: &links, found: &self.shared.discovery.phones(), open: &self.open_ids() };
        start::state(
            &facts,
            |phone| self.hub.as_ref().map(|hub| hub.recent(settings, phone)).unwrap_or_default(),
            |phone| self.start_wallpapers.get(phone).and_then(|(_, b64)| b64.clone()),
        )
    }

    fn start_wallpapers(&mut self, settings: &Settings, links: &BTreeMap<String, PhoneLink>) {
        self.start_wallpapers.retain(|id, _| settings.phones.contains_key(id));
        for (id, saved) in &settings.phones {
            let shown = saved.look.as_ref().and_then(|look| look.wallpaper);
            let entry = self.start_wallpapers.entry(id.clone()).or_insert((None, None));
            if entry.0 != shown {
                *entry = (shown, None);
                self.shared.shelf.renew_wallpaper(id);
            }
            if let Some(wp_id) = shown.filter(|_| entry.1.is_none()) {
                let lan = links.get(id).is_some_and(|link| link.state == sync::link::State::Linked && !link.remote);
                if lan {
                    let what = lumen_link::data::What::Wallpaper { id: wp_id, side: scene::WALLPAPER };
                    if let Some(bytes) = self.shared.shelf.file(id, &what) {
                        entry.1 = Some(lumen_link::message::base64::encode(&bytes));
                    }
                }
            }
        }
    }

    fn sync_explorer(&self) {
        let settings = self.shared.store.get();
        let links = self.saved_links(&settings);
        let specs = settings
            .phones
            .iter()
            .map(|(id, saved)| {
                let link = links.get(id);
                let hello = link.and_then(|link| link.hello.as_ref());
                let name = hello
                    .map(|hello| hello.name.as_str())
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&saved.name);
                let model = hello
                    .map(|hello| hello.model.as_str())
                    .filter(|model| !model.is_empty())
                    .unwrap_or(&saved.model);
                let look = hello.and_then(|hello| hello.look.clone()).or_else(|| saved.look.clone());
                let status = link.and_then(|link| link.status.as_ref());
                PhoneSpec {
                    id: id.clone(),
                    name: if name.is_empty() { "Phone".into() } else { name.into() },
                    online: link.is_some_and(|link| link.state == sync::link::State::Linked && !link.remote),
                    storage: link.is_some_and(|link| link.can(features::STORAGE)),
                    model: model.into(),
                    look,
                    battery: status.and_then(|s| s.battery),
                    storage_used: status.and_then(|s| s.storage_used),
                    storage_total: status.and_then(|s| s.storage_total),
                    ringing: link.is_some_and(|link| link.state == sync::link::State::Linked && link.ringing),
                }
            })
            .collect();
        self.shared.explorer.sync(settings.link && settings.explorer_folder, specs);
    }

    /// The saved phones and what can be done with each now.
    fn phones(&self, settings: &Settings, recent: impl Fn(&str) -> Vec<start::message::Recent>) -> start::message::State {
        let facts = start::Facts { settings, links: &self.saved_links(settings), found: &self.shared.discovery.phones(), open: &self.open_ids() };
        start::state(&facts, recent, |_| None)
    }

    fn menu_contents(&self) -> Contents {
        let settings = self.shared.store.get();
        let phones = self.phones(&settings, |_| Vec::new()).phones;
        let (live, notes) = self.hub.as_ref().map(|hub| hub.notes(&settings)).unwrap_or_default();
        Contents {
            phones,
            live,
            notes,
            notifications: settings.link && settings.notifications,
            quiet: self.hub.as_ref().is_some_and(|hub| hub.quiet),
        }
    }

    /// Opens the menu for the icon at this place. Without one, Lumen's window has all that is in it.
    fn open_menu(&mut self, event_loop: &ActiveEventLoop, icon: PhysicalPosition<i32>) {
        let contents = self.menu_contents();
        if let Err(error) = self.menu.open(event_loop, icon, contents) {
            log::warn!("No menu at the icon: {error}");
            return self.show_main(event_loop, None);
        }
        self.cards.make_room();
    }

    /// Does what the person picked in the menu.
    fn on_pick(&mut self, event_loop: &ActiveEventLoop, pick: Pick) {
        let closes = pick.closes();
        match pick {
            Pick::Screen(phone) => self.on_start(event_loop, StartEvent::Act(Act::Screen(phone))),
            Pick::Ring(phone, on) => self.on_start(event_loop, StartEvent::Act(Act::SetRing(phone, on))),
            Pick::Speaker(phone, on) => self.shared.links.set_speaker(&phone, on),
            Pick::Note(event) => self.on_toast(event_loop, event),
            Pick::Clear => {
                if let Some(hub) = &mut self.hub {
                    hub.dismiss_all();
                }
                self.do_card_jobs(event_loop);
            }
            Pick::Quiet(quiet) => {
                if let Some(hub) = &mut self.hub {
                    hub.quiet = quiet;
                }
            }
            Pick::Settings => self.show_main(event_loop, Some(Tab::Settings)),
            Pick::Lumen => self.show_main(event_loop, None),
            Pick::Quit => event_loop.exit(),
        }
        if closes {
            // Only now: whoever is in front may say who comes next.
            self.menu.close();
        }
        self.refresh();
    }

    /// Shows and takes away cards as the notifications ask for.
    fn do_card_jobs(&mut self, event_loop: &ActiveEventLoop) {
        let Some(hub) = &mut self.hub else { return };
        for job in hub.take_jobs() {
            match &job {
                // The menu lists it already, right where its card would come.
                Job::Show(note) if self.menu.is_open() && sync::in_menu(&note.key) => {
                    if note.sound {
                        system::chime();
                    }
                    continue;
                }
                Job::Show(note) if self.menu.is_open() => {
                    hub.toast(note);
                    continue;
                }
                _ => {}
            }
            if let Err(note) = self.cards.apply(event_loop, job) {
                hub.toast(&note);
            }
        }
    }

    /// The person did something with a notification, wherever it showed.
    fn on_toast(&mut self, event_loop: &ActiveEventLoop, event: ToastEvent) {
        self.update_presenting();
        if let ToastEvent::Open { phone, key } = &event {
            // A phone's page has more to do with a call or a player.
            if sync::on_phones_page(key) {
                self.show_main(event_loop, Some(Tab::Phones));
                if let Some(main) = &mut self.main {
                    main.select(phone);
                }
            }
        }
        let phone = self.hub.as_mut().and_then(|hub| hub.on_toast(event));
        if let Some(phone) = phone {
            // Clicked: bring that phone's window forward, when one is open.
            if let Some(viewer) = self.viewers.values_mut().find(|viewer| viewer.phone_id() == phone) {
                viewer.shell.show();
                viewer.shell.window.request_redraw();
            }
        }
        self.do_card_jobs(event_loop);
        self.refresh();
    }

    /// The phone whose screen opens: one that shares it on this network, or one that can show it from another network.
    fn opens(&self, id: &str) -> Option<discovery::Phone> {
        let here = self.shared.discovery.phones().into_iter().find(|phone| phone.id == id && phone.live);
        here.or_else(|| {
            self.shared.links.get(id).filter(PhoneLink::shows_screen)?;
            Some(discovery::Phone::away(id, &self.shared.store.get().phones.get(id)?.name))
        })
    }

    fn on_start(&mut self, event_loop: &ActiveEventLoop, event: StartEvent) {
        match event {
            StartEvent::Act(Act::Screen(id)) => match self.opens(&id) {
                Some(phone) => {
                    self.open_phone(event_loop, &phone);
                    // A phone's window may open behind others; this one was asked for.
                    if let Some(viewer) = self.viewers.values_mut().find(|viewer| viewer.phone_id() == id) {
                        viewer.shell.show();
                    }
                }
                None => {
                    if let Some(main) = &mut self.main {
                        main.select(&id);
                    }
                    self.show_main(event_loop, Some(Tab::Phones));
                }
            },
            StartEvent::Act(Act::Ring(phone)) => {
                self.shared.links.set_ring(&phone, true);
            }
            StartEvent::Act(Act::SetRing(phone, on)) => {
                self.shared.links.set_ring(&phone, on);
            }
            StartEvent::Act(Act::Speaker(phone, on)) => self.shared.links.set_speaker(&phone, on),
            StartEvent::Act(Act::Notification { phone, key }) => self.user_event(event_loop, UserEvent::Toast(ToastEvent::Open { phone, key })),
            StartEvent::Act(Act::Settings) => self.show_main(event_loop, Some(Tab::Settings)),
            StartEvent::Act(_) => self.show_main(event_loop, None),
            StartEvent::Changed => {
                if self.start.as_ref().is_some_and(|start| start.status() == start::Status::GaveUp) {
                    self.shared.store.update(|settings| settings.start_panel = false);
                }
                self.refresh();
            }
            StartEvent::Smooth(at) => {
                let settings = self.shared.store.get();
                // It may have been turned off since.
                let at = at.filter(|_| settings.start_panel && self.floats);
                if at.is_some() && !self.beside.is_wanted() {
                    let state = self.start_state(&settings);
                    self.beside.set(state);
                }
                self.beside.follow(event_loop, at);
                if let (true, Some(start)) = (self.beside.is_shown(), &mut self.start) {
                    if start.stands_beside() {
                        self.redraw_main();
                    }
                }
            }
        }
    }

    fn draw_main(&mut self, event_loop: &ActiveEventLoop) {
        // Only a small animation moved on.
        if self.main.as_mut().is_some_and(|main| main.shell.draw_again(None)) {
            return;
        }
        let view = self.view();
        let Some(main) = &mut self.main else { return };
        let requests = main.draw(&view);
        self.handle(event_loop, requests);
    }

    /// The window's close button: Lumen keeps running in the notification area when that is on.
    fn close_main(&mut self, event_loop: &ActiveEventLoop) {
        if self.shared.store.get().background && self.tray.is_some() {
            self.shared.discovery.set_active(false);
            if let Some(main) = &mut self.main {
                main.hide(event_loop);
            }
        } else {
            event_loop.exit();
        }
    }

    /// Has the icon say what there is to know at a glance.
    fn update_tray(&mut self) {
        #[cfg(target_os = "linux")]
        let listed = self.listed();
        let linked = self.shared.links.linked();
        let speakers = linked.iter().filter(|(_, link)| link.speaker).count();
        let unread = self.hub.as_ref().map_or(0, |hub| hub.history.len());
        let Some(tray) = &mut self.tray else { return };
        #[cfg(target_os = "linux")]
        tray.set_listed(listed);
        tray.set_tip(&tip(linked.len(), speakers, unread, self.shared.desk.seen_by().is_some()));
    }

    /// The same as in Lumen's own menu, for the desktop's.
    #[cfg(target_os = "linux")]
    fn listed(&self) -> tray::Listed {
        let contents = self.menu_contents();
        let says = |note: &notes::Note| if note.body.is_empty() { note.title.clone() } else { format!("{}: {}", note.title, note.body) };
        tray::Listed {
            phones: contents.phones.into_iter().filter(|phone| phone.here).collect(),
            notes: contents.notes.iter().map(|note| (note.phone.clone(), note.key.clone(), says(note))).collect(),
            quiet: contents.notifications.then_some(contents.quiet),
        }
    }

    fn update_presenting(&mut self) {
        let presenting = self.viewers.values().any(Viewer::is_presenting) || self.shared.desk.seen_by().is_some();
        let Some(hub) = &mut self.hub else { return };
        if hub.presenting != presenting {
            hub.presenting = presenting;
            if presenting && self.shared.store.get().quiet_when_presenting {
                self.cards.put_away();
            }
            self.refresh();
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
                self.refresh();
            }
            Err(error) => log::error!("Could not open a window for {}: {error}", phone.name),
        }
    }

    fn redraw_main(&self) {
        if let Some(main) = &self.main {
            main.shell.redraw();
        }
    }

    /// Has all of Lumen's windows follow the theme that is set.
    fn follow_theme(&self) {
        if !shell::set_amoled(self.shared.store.get().amoled) {
            return;
        }
        let shells = self.main.iter().map(|main| &main.shell).chain(self.viewers.values().map(|viewer| &viewer.shell));
        for shell in shells.chain(self.cards.shells()).chain(self.menu.shells()).chain(self.beside.shells()) {
            shell.redraw();
        }
    }

    fn handle(&mut self, event_loop: &ActiveEventLoop, requests: Vec<Request>) {
        for request in requests {
            match request {
                Request::Open(phone) => self.open_phone(event_loop, &phone),
                Request::Close => self.close_main(event_loop),
                Request::Speaker(phone, on) => self.shared.links.set_speaker(&phone, on),
                Request::Ring(phone, on) => {
                    self.shared.links.set_ring(&phone, on);
                }
                Request::Changed => {
                    self.follow_theme();
                    if let Some(hub) = &mut self.hub {
                        hub.apply_settings();
                    }
                    self.do_card_jobs(event_loop);
                    self.shared.links.wake();
                    if self.shared.store.get().link {
                        self.shared.discovery.nudge();
                    }
                    self.refresh();
                }
                Request::Dismiss(phone, key) => {
                    if let Some(hub) = &mut self.hub {
                        hub.dismiss(phone, key);
                    }
                    self.do_card_jobs(event_loop);
                    self.refresh();
                }
                Request::ClearNotifications => {
                    if let Some(hub) = &mut self.hub {
                        hub.clear();
                    }
                    self.do_card_jobs(event_loop);
                    self.refresh();
                }
                Request::ForgetEverything => {
                    let _ = system::set_start_at_sign_in(false);
                    self.shared.store.forget_everything();
                    self.follow_theme();
                    self.shared.remote.turned(false);
                    self.shared.desk.stop();
                    if let Some(hub) = &mut self.hub {
                        hub.clear();
                        hub.apply_settings();
                    }
                    self.do_card_jobs(event_loop);
                    self.refresh();
                }
                Request::ChooseFiles(phone, to) => {
                    let proxy = self.shared.proxy.clone();
                    let name = self.shared.store.get().phones.get(&phone).map(|saved| saved.name.clone()).unwrap_or_default();
                    let title = if name.is_empty() { "Send files".to_string() } else { format!("Send files to {name}") };
                    system::choose_files(&title, move |files| {
                        let _ = proxy.send_event(UserEvent::Chosen { phone, to, files });
                    });
                }
                Request::OpenExplorer(phone, subpath) => {
                    if let Err(error) = self.shared.explorer.open(&phone, &subpath) {
                        log::warn!("Could not open File Explorer: {error}");
                    }
                }
                Request::OpenPage(phone, url) => {
                    if let Some(hub) = &self.hub {
                        hub.open_page(&phone, &url);
                    }
                }
                #[cfg(windows)]
                Request::CopyGoogleCode(code) => {
                    if let Some(hub) = &self.hub {
                        hub.copy_google_code(&code);
                    }
                }
                Request::CopyPhoto(phone, id) => {
                    let (shelf, proxy) = (Arc::clone(&self.shared.shelf), self.shared.proxy.clone());
                    self.shared.runtime.spawn(async move {
                        match shelf.picture_file(&phone, &id, COPIED_PHOTO).await {
                            Ok(file) => drop(proxy.send_event(UserEvent::Photo(file))),
                            Err(error) => log::warn!("Could not copy a photo: {error}"),
                        }
                    });
                }
                Request::Media(phone, player, action, at) => {
                    if let Some(hub) = &self.hub {
                        hub.media(&phone, &player, action, at);
                    }
                }
                Request::Call(phone, action) => {
                    if let Some(hub) = &mut self.hub {
                        hub.call(&phone, action);
                    }
                    self.do_card_jobs(event_loop);
                }
                Request::Dial(phone, number) => {
                    if let Some(hub) = &self.hub {
                        hub.dial(&phone, &number);
                    }
                }
                Request::StopDesk => self.shared.desk.stop(),
                Request::Remote(_) | Request::RemoteScreen(_) => {
                    self.shared.store.update(|settings| match request {
                        // Whoever wants the one wants the other, unless they say otherwise.
                        Request::Remote(on) => (settings.remote, settings.remote_screen) = (on, on && present::screens::supported()),
                        Request::RemoteScreen(on) => settings.remote_screen = on,
                        _ => {}
                    });
                    self.shared.remote.turned(self.shared.store.get().remote);
                    if let Some(hub) = &mut self.hub {
                        hub.apply_settings();
                    }
                    self.do_card_jobs(event_loop);
                    self.refresh();
                }
                Request::CheckForUpdates => {
                    self.shared.updater.check_now();
                    self.redraw_main();
                }
                Request::InstallUpdate => match self.shared.updater.install(self.shared.store.get().amoled) {
                    Ok(true) => event_loop.exit(),
                    result => {
                        if let Err(error) = result {
                            log::error!("{error}");
                        }
                        if let Some(main) = &mut self.main {
                            main.update_over();
                        }
                        self.refresh();
                    }
                },
            }
        }
    }

    fn drop_file(&mut self, window: WindowId, path: PathBuf) {
        self.dropped.get_or_insert_with(|| (window, Vec::new())).1.push(path);
    }

    /// Sends what was dropped on a window: to the phone that window shows, or the one Lumen's own window is about.
    fn send_dropped(&mut self, window: WindowId, files: Vec<PathBuf>) {
        if let Some(viewer) = self.viewers.get_mut(&window) {
            let phone = viewer.phone_id().to_string();
            let takes = self.shared.links.linked().iter().any(|(id, link)| *id == phone && link.can(features::FILES));
            let count = if takes { self.shared.files.send(&phone, &files, None) } else { 0 };
            viewer.dropped(takes, count);
            return;
        }
        let view = self.view();
        let Some(main) = &mut self.main else { return };
        if let Some(phone) = main.drop_to(&view) {
            self.shared.files.send(&phone, &files, None);
        }
        self.redraw_main();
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
            self.floats = lumen_kit::system::floats(event_loop);
            let proxy = self.shared.proxy.clone();
            match Tray::new(move |event| {
                let _ = proxy.send_event(UserEvent::Tray(event));
            }) {
                Ok(tray) => {
                    let proxy = self.shared.proxy.clone();
                    let toasts: Arc<dyn Fn(ToastEvent) + Send + Sync> = Arc::new(move |event| {
                        let _ = proxy.send_event(UserEvent::Toast(event));
                    });
                    let proxy = self.shared.proxy.clone();
                    let events: Arc<dyn Fn(HubEvent) + Send + Sync> = Arc::new(move |event| {
                        let _ = proxy.send_event(UserEvent::Hub(event));
                    });
                    self.hub = Some(Hub::new(Arc::clone(&self.shared), Arc::clone(&self.shared.links), tray.window(), self.floats, toasts, events));
                    self.tray = Some(tray);
                }
                Err(error) => log::warn!("No icon in the {}: {error}", system::TRAY),
            }
            self.refresh();
        }
        if self.main.is_none() {
            match MainWindow::new(event_loop, Arc::clone(&self.shared)) {
                Ok(mut main) if self.background && self.tray.is_some() => {
                    self.shared.discovery.set_active(false);
                    main.hide(event_loop);
                    self.main = Some(main);
                }
                Ok(mut main) => {
                    self.shared.discovery.set_active(true);
                    // For testing a debug build: LUMEN_PAGE=clipboard opens the window at that page.
                    #[cfg(debug_assertions)]
                    match std::env::var("LUMEN_PAGE").unwrap_or_default().as_str() {
                        "add" => main.open_tab(Tab::Add),
                        "messages" => main.open_tab(Tab::Messages),
                        "photos" => main.open_tab(Tab::Photos),
                        "files" => main.open_tab(Tab::Files),
                        "notifications" => main.open_tab(Tab::Notifications),
                        "options" => main.open_notification_options(),
                        "clipboard" => main.open_tab(Tab::Clipboard),
                        "screen" => main.open_tab(Tab::Screen),
                        "settings" => main.open_tab(Tab::Settings),
                        _ => {}
                    }
                    // A hidden window gets no paint messages, so the first frame is drawn here; it shows the window.
                    main.show(event_loop);
                    self.main = Some(main);
                    self.draw_main(event_loop);
                    // For testing a debug build: LUMEN_PAGE=menu opens the menu, for an icon in the corner of the screen.
                    #[cfg(debug_assertions)]
                    if std::env::var("LUMEN_PAGE").is_ok_and(|page| page == "menu") {
                        if let Some((area, _)) = notes::place::main_display(event_loop) {
                            self.open_menu(event_loop, PhysicalPosition::new(area.right - 150, area.bottom));
                        }
                    }
                }
                Err(error) => {
                    log::error!("Could not open PhoneDeskSync's window: {error}");
                    event_loop.exit();
                }
            }
        }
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
                self.shared.links.wake();
                self.auto_open(event_loop);
                self.refresh();
            }
            UserEvent::Link(event) => {
                if matches!(event, LinkEvent::Changed) {
                    self.viewers.values_mut().for_each(Viewer::link_changed);
                }
                let changed = self.hub.as_mut().is_none_or(|hub| hub.on_link(event));
                self.do_card_jobs(event_loop);
                if self.floats && self.shared.store.get().cards && !self.shared.links.linked().is_empty() {
                    self.cards.prepare(event_loop);
                }
                if changed {
                    self.refresh();
                }
            }
            UserEvent::Hub(event) => {
                let changed = self.hub.as_mut().is_some_and(|hub| hub.on_event(event));
                self.do_card_jobs(event_loop);
                if changed {
                    self.redraw_main();
                }
            }
            UserEvent::Draw => {
                self.redraw_main();
                if self.menu.is_open() {
                    self.menu.redraw();
                }
                // A wallpaper may have come.
                self.beside.redraw();
                for viewer in self.viewers.values() {
                    if !viewer.is_live() {
                        viewer.shell.redraw();
                    }
                }
                self.refresh_start();
            }
            UserEvent::Desk => {
                self.update_presenting();
                if let Some(hub) = &mut self.hub {
                    hub.follow_desk();
                }
                self.do_card_jobs(event_loop);
                self.refresh();
            }
            UserEvent::Chosen { phone, to, files } => {
                match files {
                    Ok(files) => {
                        self.shared.files.send(&phone, &files, to.as_deref());
                    }
                    Err(error) => log::warn!("{error}"),
                }
                self.redraw_main();
            }
            UserEvent::Photo(file) => {
                if let Some(hub) = &mut self.hub {
                    hub.copy_picture(&file);
                }
            }
            UserEvent::ExplorerAction(action) => match action {
                explorer::ExplorerAction::OpenFiles(id) => {
                    if let Some(main) = &mut self.main {
                        main.choose(&id);
                    }
                    self.show_main(event_loop, Some(Tab::Files));
                }
                explorer::ExplorerAction::OpenPhotos(id) => {
                    if let Some(main) = &mut self.main {
                        main.choose(&id);
                    }
                    self.show_main(event_loop, Some(Tab::Photos));
                }
                explorer::ExplorerAction::OpenSettings(_) => {
                    self.show_main(event_loop, Some(Tab::Settings));
                }
                explorer::ExplorerAction::Ring(id, on) => {
                    self.shared.links.set_ring(&id, on);
                }
                explorer::ExplorerAction::Refresh(id) => self.shared.explorer.refresh(&id),
                explorer::ExplorerAction::Reconnect(_) => {
                    self.shared.discovery.set_active(true);
                    self.shared.links.look();
                }
            },
            UserEvent::Tray(event) => match event {
                TrayEvent::Open => self.show_main(event_loop, None),
                TrayEvent::Menu { x, y } => self.open_menu(event_loop, PhysicalPosition::new(x, y)),
                TrayEvent::Pick(pick) => self.on_pick(event_loop, pick),
                TrayEvent::Clipboard => {
                    if let Some(hub) = &mut self.hub {
                        hub.on_clipboard();
                    }
                }
                TrayEvent::Locked(locked) => {
                    if let Some(hub) = &mut self.hub {
                        hub.on_locked(locked);
                    }
                    if !locked {
                        self.shared.discovery.nudge();
                        self.shared.links.verify_and_wake();
                    }
                    self.refresh();
                }
                TrayEvent::Resumed => {
                    self.shared.discovery.nudge();
                    self.shared.links.verify_and_wake();
                    self.refresh();
                }
            },
            UserEvent::Toast(event) => self.on_toast(event_loop, event),
            UserEvent::Start(event) => self.on_start(event_loop, event),
            UserEvent::Close(id) => {
                self.viewers.remove(&id);
                self.update_presenting();
                self.refresh();
            }
            UserEvent::Access(event) => {
                let id = event.window_id;
                let shell = match self.viewers.get_mut(&id) {
                    Some(viewer) => Some(&mut viewer.shell),
                    None if self.cards.owns(id) => self.cards.shell(id),
                    None if self.menu.owns(id) => self.menu.shell(),
                    None if self.beside.owns(id) => self.beside.shell(),
                    None => self.main.as_mut().map(|main| &mut main.shell).filter(|shell| shell.window.id() == id),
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
        if let Some(main) = self.main.as_mut().filter(|main| main.shell.window.id() == id) {
            match event {
                WindowEvent::CloseRequested => self.close_main(event_loop),
                WindowEvent::RedrawRequested => self.draw_main(event_loop),
                WindowEvent::HoveredFile(_) => main.hold(true),
                WindowEvent::HoveredFileCancelled => main.hold(false),
                WindowEvent::DroppedFile(path) => self.drop_file(id, path),
                event => {
                    if event == WindowEvent::Focused(true) {
                        self.shared.links.look();
                    }
                    if main.shell.on_event(&event) {
                        main.shell.window.request_redraw();
                    }
                }
            }
            return;
        }
        if self.cards.owns(id) {
            if let Some(event) = self.cards.on_event(event_loop, id, &event) {
                self.on_toast(event_loop, event);
            }
            return;
        }
        if self.menu.owns(id) {
            let was_open = self.menu.is_open();
            if let Some(pick) = self.menu.on_event(event_loop, &event) {
                self.on_pick(event_loop, pick);
            }
            if was_open && !self.menu.is_open() {
                if let Some(hub) = &mut self.hub {
                    hub.ring_again();
                }
                self.do_card_jobs(event_loop);
            }
            return;
        }
        if self.beside.owns(id) {
            if let Some(act) = self.beside.on_event(event_loop, &event) {
                self.on_start(event_loop, StartEvent::Act(act));
            }
            return;
        }
        let Some(viewer) = self.viewers.get_mut(&id) else { return };
        match event {
            WindowEvent::CloseRequested => {
                self.viewers.remove(&id);
                self.refresh();
            }
            WindowEvent::RedrawRequested => {
                viewer.draw();
                self.update_presenting();
            }
            WindowEvent::DroppedFile(path) => self.drop_file(id, path),
            event => {
                if viewer.shell.on_event(&event) {
                    viewer.shell.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some((window, files)) = self.dropped.take() {
            self.send_dropped(window, files);
        }
        self.cards.tick();
        let now = Instant::now();
        let mut next = self.cards.due();
        let shells = self.main.iter().map(|main| &main.shell).chain(self.viewers.values().map(|viewer| &viewer.shell));
        for shell in shells.chain(self.cards.shells()).chain(self.menu.shells()).chain(self.beside.shells()) {
            if let Some(at) = shell.due() {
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

/// What the icon says when the pointer rests on it.
fn tip(linked: usize, speakers: usize, notifications: usize, seen: bool) -> String {
    let count = |count: usize, what: &str| format!("{count} {what}{}", if count == 1 { "" } else { "s" });
    let mut parts = vec!["PhoneDeskSync".to_string()];
    match (linked, speakers) {
        (0, _) => {}
        _ if seen => parts.push("a phone sees this screen".into()),
        (_, 1..) => parts.push("this PC's sound plays on your phone".into()),
        _ => parts.push(count(linked, "phone") + " linked"),
    }
    if notifications > 0 {
        parts.push(count(notifications, "notification"));
    }
    parts.join(" · ")
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,str0m=warn,mdns_sd=warn")).init();
    store::init_data_dir_from_args();
    let background = std::env::args().any(|arg| arg == "--background");
    let Some(_only) = instance::claim(!background) else { return };
    system::prepare();
    media::h264::startup();
    let gpu = match Gpu::new() {
        Ok(gpu) => gpu,
        Err(error) => {
            log::error!("No graphics: {error}");
            return;
        }
    };
    #[cfg(windows)]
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
    shell::set_amoled(store.get().amoled);
    #[cfg(windows)]
    legacy::import(&store);
    let links_ref: Arc<std::sync::OnceLock<std::sync::Weak<Links>>> = Arc::new(std::sync::OnceLock::new());
    let notify: Arc<dyn Fn() + Send + Sync> = {
        let proxy = proxy.clone();
        let links_ref = Arc::clone(&links_ref);
        Arc::new(move || {
            if let Some(links) = links_ref.get().and_then(std::sync::Weak::upgrade) {
                links.wake();
            }
            let _ = proxy.send_event(UserEvent::Phones);
        })
    };
    let on_network_change: Arc<dyn Fn() + Send + Sync> = {
        let links_ref = Arc::clone(&links_ref);
        Arc::new(move || {
            if let Some(links) = links_ref.get().and_then(std::sync::Weak::upgrade) {
                links.verify_and_wake();
            }
        })
    };
    let discovery = Discovery::start(Arc::clone(&store), runtime.handle().clone(), Arc::clone(&notify), on_network_change);
    let pc_name: String = system::computer_name().unwrap_or_else(|| format!("{} PC", system::NAME)).chars().take(48).collect();
    let remote = {
        let proxy = proxy.clone();
        Arc::new(Remote::new(
            Arc::clone(&store),
            Arc::new(move || {
                let _ = proxy.send_event(UserEvent::Draw);
            }),
        ))
    };
    let desk = {
        let proxy = proxy.clone();
        let changed = Arc::new(move || drop(proxy.send_event(UserEvent::Desk)));
        Desk::new(Arc::clone(&store), Arc::clone(&gpu), runtime.handle().clone(), changed)
    };
    let links = {
        let (proxy, remote, desk) = (proxy.clone(), Arc::clone(&remote), Arc::clone(&desk));
        let events: Arc<dyn Fn(LinkEvent) + Send + Sync> = Arc::new(move |event| match event {
            // Straight to the pointer: a finger moves it many times a second, and the windows have nothing to do with it.
            LinkEvent::Message { phone, message: lumen_link::Message::Remote(asked) } => remote.ask(&phone, asked),
            LinkEvent::Message { phone, message: lumen_link::Message::Desktop { data } } => desk.hear(&phone, data),
            event => {
                let _ = proxy.send_event(UserEvent::Link(event));
            }
        });
        Links::start(Arc::clone(&store), Arc::clone(&discovery), runtime.handle(), &pc_name, events)
    };
    let _ = links_ref.set(Arc::downgrade(&links));
    desk.over(&links);
    let draw: Arc<dyn Fn() + Send + Sync> = {
        let proxy = proxy.clone();
        Arc::new(move || {
            let _ = proxy.send_event(UserEvent::Draw);
        })
    };
    let doors: Arc<dyn Fn(&str) -> Option<sync::data::Door> + Send + Sync> = {
        let links = Arc::clone(&links);
        Arc::new(move |phone| links.door(phone))
    };
    let files = {
        let (proxy, draw) = (proxy.clone(), Arc::clone(&draw));
        let events: Arc<dyn Fn(FilesEvent) + Send + Sync> = Arc::new(move |event| match event {
            FilesEvent::Changed => draw(),
            FilesEvent::Arrived(arrived) => {
                let _ = proxy.send_event(UserEvent::Hub(HubEvent::Files(arrived)));
            }
        });
        Files::new(runtime.handle().clone(), Arc::clone(&doors), events)
    };
    let shelf = Shelf::new(runtime.handle().clone(), Arc::clone(&doors), Arc::clone(&draw));
    let explorer_action: Arc<dyn Fn(explorer::ExplorerAction) + Send + Sync> = {
        let proxy = proxy.clone();
        Arc::new(move |action| {
            let _ = proxy.send_event(UserEvent::ExplorerAction(action));
        })
    };
    let explorer = Explorer::new(runtime.handle().clone(), doors, Arc::clone(&draw), explorer_action);
    let updater = Arc::new(Updater::new());
    {
        let _guard = runtime.enter();
        Updater::start(Arc::clone(&updater), draw);
    }

    let start = start::available().then(|| {
        let proxy = proxy.clone();
        StartPanel::new(
            runtime.handle(),
            Arc::new(move |event| {
                let _ = proxy.send_event(UserEvent::Start(event));
            }),
        )
    });
    let shared = Arc::new(Shared {
        gpu,
        store,
        discovery,
        updater,
        links,
        files,
        shelf,
        explorer,
        remote,
        desk,
        runtime: runtime.handle().clone(),
        proxy,
        pc_name,
    });
    let (cards, menu, beside) = (Cards::new(Arc::clone(&shared)), Menu::new(Arc::clone(&shared)), Beside::new(Arc::clone(&shared)));
    let mut app = App {
        shared,
        main: None,
        viewers: HashMap::new(),
        tray: None,
        hub: None,
        cards,
        menu,
        floats: false,
        start,
        beside,
        start_wallpapers: HashMap::new(),
        background,
        dropped: None,
    };
    if let Err(error) = event_loop.run_app(&mut app) {
        log::error!("Window loop ended: {error}");
    }
    // Closing the windows says goodbye to each phone; give those messages a moment to leave.
    app.shared.explorer.shutdown();
    app.viewers.clear();
    drop(app);
    runtime.shutdown_timeout(Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::tip;

    #[test]
    fn the_icon_says_what_there_is_to_know() {
        assert_eq!(tip(0, 0, 0, false), "PhoneDeskSync");
        assert_eq!(tip(1, 0, 3, false), "PhoneDeskSync · 1 phone linked · 3 notifications");
        assert_eq!(tip(2, 1, 1, false), "PhoneDeskSync · this PC's sound plays on your phone · 1 notification");
        assert_eq!(tip(2, 1, 0, true), "PhoneDeskSync · a phone sees this screen");
    }
}
