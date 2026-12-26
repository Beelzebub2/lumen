//! The saved phones: their places in the list on the left, and the page each one has, with how it is doing, what it can
//! do now, its latest notifications and its options. Saved phones open by themselves when they go live, unless that is
//! turned off.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Color32, CursorIcon, Id, Rect, Role, Sense, Ui, WidgetInfo};

use lumen_link::message::features;

use super::add::Add;
use super::away::Away;
use super::parts::Textures;
use super::{feed, ground, Request, Tab, View, APART, GAP};
use crate::discovery::{Phone, Via};
use crate::scene::{looks, standing};
use crate::shared::Shared;
use crate::store::Settings;
use crate::sync::link::{PhoneLink, State as LinkState};
use crate::ui::device::Device;
use crate::ui::form::{Card, Page};
use crate::ui::icons;
use crate::ui::theme::{self, *};
use crate::ui::widgets::{self, Corner, Pressed, Tile, QUIET};

/// The height of the picture at the top of a phone's page.
pub const HERO: f32 = 236.0;
/// How tall the wallpaper is asked for, for the phone on its page and for the one in the list.
const WALLPAPER: u32 = 640;
const SMALL_WALLPAPER: u32 = 128;
/// How many of a phone's notifications its page shows.
const LATEST: usize = 3;
/// How long the page says that a phone rings.
const RINGS: Duration = Duration::from_secs(5);

/// A saved phone in the list: either reachable on the network or away.
pub struct Row {
    pub id: String,
    pub name: String,
    /// The phone as it shares now.
    live: Option<Phone>,
    /// Where the phone answers, sharing or not.
    address: Option<(String, Via)>,
    /// Address where this saved phone accepts screen-free re-pairing over `/link`.
    pair_address: Option<String>,
}

impl Row {
    /// The phone is linked now, or shares its screen.
    pub fn there(&self, view: &View) -> bool {
        self.live.is_some() || view.links.get(&self.id).is_some_and(|link| link.state == LinkState::Linked)
    }
}

/// The phone to open: one that shares its screen on this network, or one on another network that can show it from there.
fn opens(row: &Row, link: Option<&PhoneLink>) -> Option<Phone> {
    row.live.clone().or_else(|| link.is_some_and(PhoneLink::shows_screen).then(|| Phone::away(&row.id, &row.name)))
}

/// What one frame of the window shows.
pub struct List {
    /// The saved phones, by name.
    pub rows: Vec<Row>,
    /// Phones found on this network that are not saved: only the page that adds one shows them.
    pub nearby: Vec<Phone>,
    pub searching: bool,
    pub settings: Settings,
}

fn saved_rows(found: &[Phone], settings: &Settings) -> Vec<Row> {
    let mut rows: Vec<Row> = settings
        .phones
        .iter()
        .map(|(id, saved)| {
            let phone = found.iter().find(|phone| phone.id == *id);
            let name = phone
                .map(|phone| phone.name.as_str())
                .filter(|name| !name.is_empty())
                .or_else(|| (!saved.name.is_empty()).then_some(saved.name.as_str()))
                .unwrap_or("Saved phone")
                .to_string();
            Row {
                id: id.clone(),
                name,
                live: phone.filter(|phone| phone.live).cloned(),
                address: phone.map(|phone| (phone.address.clone(), phone.via)),
                pair_address: phone.filter(|phone| phone.link && phone.pair).map(|phone| phone.address.clone()),
            }
        })
        .collect();
    // By name, whatever they are doing, so none moves away from the mouse.
    rows.sort_by_cached_key(|row| (row.name.to_lowercase(), row.id.clone()));
    rows
}

/// The phone whose page opens when none was picked: one that shares, or else one that is there.
fn first(rows: &[Row]) -> Option<&Row> {
    rows.iter().min_by_key(|row| (row.live.is_none(), row.address.is_none()))
}

fn nearby_phones(found: &[Phone], settings: &Settings) -> Vec<Phone> {
    let mut nearby: Vec<Phone> = found
        .iter()
        .filter(|phone| !settings.phones.contains_key(&phone.id) && (phone.live || (phone.link && phone.pair)))
        .cloned()
        .collect();
    nearby.sort_by(|a, b| {
        (a.via != Via::Added, !a.live, a.name.to_lowercase(), a.id.as_str())
            .cmp(&(b.via != Via::Added, !b.live, b.name.to_lowercase(), b.id.as_str()))
    });
    nearby
}

pub struct Phones {
    shared: Arc<Shared>,
    /// Phones listed the last time, to tell which ones just arrived.
    previous: HashSet<String>,
    first_list: bool,
    /// Phones opened by themselves while they stay on the network; one that leaves and comes back opens again.
    auto_opened: HashSet<String>,
    /// The phone whose page was picked.
    selected: Option<String>,
    /// Lumen asks whether to forget the phone on the page.
    forgetting: bool,
    /// The phone that was asked to ring, and when.
    rang: Option<(String, Instant)>,
    covers: super::playing::Covers,
    away: Away,
    wallpapers: Textures,
}

impl Phones {
    pub fn new(shared: Arc<Shared>) -> Phones {
        Phones {
            away: Away::new(Arc::clone(&shared)),
            wallpapers: Textures::new(Arc::clone(&shared)),
            shared,
            previous: HashSet::new(),
            first_list: true,
            auto_opened: HashSet::new(),
            selected: None,
            forgetting: false,
            rang: None,
            covers: Default::default(),
        }
    }

    /// Another page opens: a question left unanswered here is taken back.
    pub fn leave(&mut self) {
        self.forgetting = false;
    }

    /// Picks the phone whose page shows. Returns whether that is another one than before.
    pub fn select(&mut self, phone: &str) -> bool {
        let new = self.selected.as_deref() != Some(phone);
        self.selected = Some(phone.to_string());
        new
    }

    /// The phone whose page shows: the one that was picked, while it is saved.
    pub fn current<'a>(&self, list: &'a List) -> Option<&'a Row> {
        list.rows.iter().find(|row| self.selected.as_deref() == Some(row.id.as_str())).or_else(|| first(&list.rows))
    }

    /// Opens saved phones that just went live, when that is on. Called whenever the list changes.
    pub fn auto_open(&mut self, open: &HashSet<String>) -> Vec<Phone> {
        let phones: Vec<Phone> = self.shared.discovery.phones().into_iter().filter(|phone| phone.live).collect();
        let present: HashSet<String> = phones.iter().map(|phone| phone.id.clone()).collect();
        self.auto_opened.retain(|id| present.contains(id));
        let settings = self.shared.store.get();
        let mut opening = Vec::new();
        if settings.open_saved {
            for phone in &phones {
                let is_new = self.first_list || !self.previous.contains(&phone.id);
                if is_new && settings.phones.contains_key(&phone.id) && !open.contains(&phone.id) && self.auto_opened.insert(phone.id.clone()) {
                    opening.push(phone.clone());
                }
            }
        }
        if !phones.is_empty() || self.first_list {
            self.first_list = false;
        }
        self.previous = present;
        opening
    }

    /// Opening saved phones was just turned on: those that share already open too.
    pub fn look_again(&mut self) {
        self.first_list = true;
    }

    pub fn prepare(&mut self) -> List {
        let found = self.shared.discovery.phones();
        let settings = self.shared.store.get();
        self.away.keep(&settings);
        List { rows: saved_rows(&found, &settings), nearby: nearby_phones(&found, &settings), searching: self.shared.discovery.is_searching(), settings }
    }

    fn change(&self, requests: &mut Vec<Request>, change: impl FnOnce(&mut Settings)) {
        self.shared.store.update(change);
        requests.push(Request::Changed);
    }

    /// Call it before any phone is drawn.
    pub fn begin(&mut self, ui: &Ui) {
        self.wallpapers.begin(ui);
    }

    /// The phone as its place in the list on the left shows it.
    pub fn small(&mut self, ui: &Ui, row: &Row, view: &View, list: &List) -> Device {
        self.device(ui, row, view, &list.settings, SMALL_WALLPAPER)
    }

    /// A phone as it looks, with its wallpaper when it shows it, at most `side` pixels tall.
    fn device(&mut self, ui: &Ui, row: &Row, view: &View, settings: &Settings, side: u32) -> Device {
        let saved = settings.phones.get(&row.id);
        // The picture doesn't go through a server.
        let here = view.links.get(&row.id).is_some_and(|link| link.state == LinkState::Linked && !link.remote);
        let wallpaper = saved.and_then(|saved| self.wallpapers.wallpaper(ui, &row.id, saved, here, side));
        looks(saved, &row.name).with_picture(wallpaper)
    }

    /// The page of the phone that is picked. `within` is all its light may reach. Returns the page to go to.
    #[allow(clippy::too_many_arguments)]
    pub fn page(&mut self, ui: &mut Ui, page: &Page, within: Rect, view: &View, list: &List, add: &mut Add, requests: &mut Vec<Request>) -> Option<Tab> {
        let row = self.current(list)?;
        let (settings, link) = (&list.settings, view.links.get(&row.id));
        let is_open = view.open.contains(&row.id);
        let device = self.device(ui, row, view, settings, WALLPAPER);
        hero(ui, page, within, row, &device, view, settings, requests);

        self.trouble(ui, page, row, link, settings, add, requests);
        if self.shared.desk.seen_by().as_ref() == Some(&row.id) {
            let mut card = Card::begin(ui, page);
            let detail = "It can move the pointer and type here too. The settings say what phones may do with this PC.";
            if card.icon(&icons::PRESENT, true).button(ui, "desk-stop", "This phone sees this PC's screen", detail, "Stop", true) {
                requests.push(Request::StopDesk);
            }
            card.end(ui);
            page.space(ui, GAP);
        }
        let doing = view.doing.get(&row.id);
        if let Some(call) = doing.and_then(|doing| doing.call.as_ref()) {
            let mut card = Card::begin(ui, page);
            super::playing::call(ui, &mut card, &row.id, call, requests);
            card.end(ui);
            page.space(ui, GAP);
        }
        self.tiles(ui, page, row, link, settings, is_open, requests);
        if let Some(heard) = doing.and_then(|doing| doing.media.as_ref()).filter(|heard| !heard.media.players.is_empty()) {
            page.space(ui, GAP);
            let mut card = Card::begin(ui, page);
            super::playing::players(ui, &mut card, &row.id, heard, &mut self.covers, requests);
            card.end(ui);
        }

        let latest: Vec<_> = view.feed.iter().filter(|item| item.phone == row.id).collect();
        let linked = link.is_some_and(|link| link.state == LinkState::Linked);
        let mut go = None;
        if !latest.is_empty() || (linked && settings.notifications) {
            page.space(ui, APART);
            if feed::heading(ui, page, "Notifications", (latest.len() > LATEST).then_some("See all")) {
                go = Some(Tab::Notifications);
            }
            if latest.is_empty() {
                feed::nothing(ui, page, "Nothing new", "This phone's notifications show up here.");
            } else {
                feed::list(ui, page, latest.into_iter().take(LATEST), |_| None, requests);
            }
        }

        page.space(ui, APART);
        page.subheading(ui, "This phone");
        self.options(ui, page, row, link, settings, requests);
        go
    }

    /// What keeps the phone from being linked, with what the person can do about it.
    #[allow(clippy::too_many_arguments)]
    fn trouble(&self, ui: &mut Ui, page: &Page, row: &Row, link: Option<&PhoneLink>, settings: &Settings, add: &mut Add, requests: &mut Vec<Request>) {
        let refused = link.is_some_and(|link| link.state == LinkState::Refused);
        let mut card = Card::begin(ui, page);
        match &row.pair_address {
            _ if !settings.link => {
                let detail = "Your phones' notifications, clipboard, battery and sound come over it.";
                if card.icon(&icons::LINK, false).button(ui, "link-on", "Link is off", detail, "Turn on", true) {
                    self.change(requests, |settings| settings.link = true);
                }
            }
            Some(address) if refused => add.pin(ui, &mut card, page, &row.id, &format!("Link {} again", row.name), &row.name, address),
            _ if refused => {
                card.icon(&icons::INFO, true).text(ui, "The phone forgot this PC", "Go live on the phone, open its screen here and enter the PIN again.");
            }
            _ => return,
        }
        card.end(ui);
        page.space(ui, GAP);
    }

    /// What the phone and this PC can do together now.
    #[allow(clippy::too_many_arguments)]
    fn tiles(&mut self, ui: &mut Ui, page: &Page, row: &Row, link: Option<&PhoneLink>, settings: &Settings, is_open: bool, requests: &mut Vec<Request>) {
        let height = widgets::tile_height(false);
        // In a narrow window the screen gets a line of its own.
        let wide = page.width >= 480.0;
        let columns = if wide { 3.0 } else { 2.0 };
        let width = (page.width - GAP * (columns - 1.0)) / columns;
        let top = ui.cursor().min.y;
        ui.allocate_exact_size(vec2(ui.available_width(), if wide { height } else { 2.0 * height + GAP }), Sense::hover());
        let cell = |column: f32, line: f32| Rect::from_min_size(pos2(page.left + (width + GAP) * column, top + (height + GAP) * line), vec2(width, height));
        let [screen, sound, ring] =
            if wide { [cell(0.0, 0.0), cell(1.0, 0.0), cell(2.0, 0.0)] } else { [cell(0.0, 0.0).union(cell(1.0, 0.0)), cell(0.0, 1.0), cell(1.0, 1.0)] };
        let base = Id::unique(("tile", &row.id));

        let (phone, live) = (opens(row, link), row.live.is_some());
        let ready = phone.is_some();
        let tile = Tile {
            icon: &icons::PRESENT,
            title: if ready && !is_open { "Open screen" } else { "Screen" },
            state: match (ready, is_open) {
                (true, true) => "Open on this PC",
                (true, false) if live => "See and use it on this PC",
                (true, false) => "Over the internet, while the phone is live",
                _ if settings.open_saved => "Opens here when you tap Go live on the phone",
                _ => "Tap Go live on the phone first",
            },
            corner: if ready { Corner::Mark(&icons::CHEVRON) } else { Corner::Nothing },
            on: is_open,
            // Whether one that is away shares its screen is not known here.
            primary: live && !is_open,
            enabled: ready,
            touch: false,
        };
        if let (Some(_), Some(phone)) = (widgets::tile(ui, base.with("screen"), screen, &tile), phone) {
            requests.push(Request::Open(phone));
        }

        let linked = link.is_some_and(|link| link.state == LinkState::Linked);
        let plays = link.is_some_and(|link| link.speaker);
        let can_play = link.is_some_and(|link| link.can(features::SPEAKER));
        let tile = Tile {
            icon: &icons::SPEAKER,
            title: "PC sound",
            state: match (plays, can_play, linked) {
                (true, _, true) => "Playing on this phone",
                (true, _, false) => "Goes on when the phone is back",
                (_, true, _) => "Play it on this phone",
                (_, _, true) => "Not ready on the phone",
                _ => "When the phone is linked",
            },
            corner: match (plays, can_play) {
                (true, _) => Corner::Mark(&icons::STOP),
                (_, true) => Corner::Mark(&icons::PLAY),
                _ => Corner::Nothing,
            },
            on: plays,
            primary: false,
            enabled: plays || can_play,
            touch: false,
        };
        if widgets::tile(ui, base.with("sound"), sound, &tile) == Some(Pressed::Tile) {
            requests.push(Request::Speaker(row.id.clone(), !plays));
        }

        self.rang.take_if(|(_, at)| at.elapsed() >= RINGS);
        let rings = self.rang.as_ref().filter(|(phone, _)| *phone == row.id);
        if let Some((_, at)) = rings {
            ui.ctx().request_repaint_after(RINGS.saturating_sub(at.elapsed()));
        }
        let can_ring = link.is_some_and(|link| link.can(features::RING));
        let tile = Tile {
            icon: &icons::RING,
            title: "Ring",
            state: match (rings.is_some(), can_ring, linked) {
                (true, ..) => "Ringing at full volume",
                (_, true, _) => "Find your phone",
                (_, _, true) => "Turned off on the phone",
                _ => "When the phone is linked",
            },
            corner: Corner::Nothing,
            on: rings.is_some(),
            primary: false,
            enabled: can_ring,
            touch: false,
        };
        if widgets::tile(ui, base.with("ring"), ring, &tile).is_some() {
            self.rang = Some((row.id.clone(), Instant::now()));
            requests.push(Request::Ring(row.id.clone()));
        }
    }

    fn options(&mut self, ui: &mut Ui, page: &Page, row: &Row, link: Option<&PhoneLink>, settings: &Settings, requests: &mut Vec<Request>) {
        let mut card = Card::begin(ui, page);
        if let Some(saved) = settings.phones.get(&row.id) {
            let detail = "Notifications, clipboard, battery and sound. Off keeps the phone saved for its screen only.";
            if let Some(on) = card.icon(&icons::LINK, false).switch(ui, &format!("link-{}", row.id), "Link this phone", detail, saved.link, settings.link) {
                self.change(requests, |settings| {
                    if let Some(saved) = settings.phones.get_mut(&row.id) {
                        saved.link = on;
                    }
                });
            }
            self.away.options(ui, &mut card, &row.id, saved, settings.link && saved.link, requests);
        }
        if link.is_some_and(|link| link.state == LinkState::Linked && !link.can(features::SPEAKER)) {
            let detail = "To play this PC's sound, the phone needs Lumen 1.4 or later, with Play a PC's sound turned on in its Link settings.";
            card.icon(&icons::SPEAKER, false).text(ui, "Not ready as a speaker", detail);
        }
        match &row.address {
            Some((address, via)) => {
                let via = match via {
                    Via::Nearby => "announced by the phone",
                    Via::Search => "found by search",
                    Via::Added => "added by you",
                };
                card.icon(&icons::PHONE, false).text(ui, "Address", &format!("{address} · {via}"));
            }
            None if link.is_some_and(|link| link.state == LinkState::Linked && link.remote) => {
                let detail = match settings.remote_away {
                    true => "Files, photos and texts work once it is on this PC's network again.",
                    false => "Files, photos and texts, and controlling this PC from the phone, work once it is on this PC's network again.",
                };
                card.icon(&icons::INFO, false).text(ui, "On another network", detail);
            }
            None => {
                card.icon(&icons::INFO, false).text(ui, "Not on this network", "Open Lumen on the phone, on the same Wi-Fi as this PC. It links by itself.");
            }
        }
        if self.forgetting {
            match card.confirm(ui, &format!("Forget {}?", row.name), "It unlinks from this PC, and asks for its PIN the next time you open it.", "Forget") {
                Some(true) => {
                    self.shared.store.forget_phone(&row.id);
                    self.forgetting = false;
                    self.selected = None;
                    requests.push(Request::Changed);
                }
                Some(false) => self.forgetting = false,
                None => {}
            }
        } else if card.icon(&icons::CLOSE, false).button(ui, "forget", "Forget this phone", "Removes it, and the key that opens it without a PIN.", "Forget…", true) {
            self.forgetting = true;
        }
        card.end(ui);
    }
}

/// The top of a phone's page, in the light of its wallpaper: its name, what it is doing, and the phone as it looks.
#[allow(clippy::too_many_arguments)]
fn hero(ui: &mut Ui, page: &Page, within: Rect, row: &Row, device: &Device, view: &View, settings: &Settings, requests: &mut Vec<Request>) {
    let (link, is_open) = (view.links.get(&row.id), view.open.contains(&row.id));
    let (space, _) = ui.allocate_exact_size(vec2(ui.available_width(), HERO), Sense::hover());
    let hero = Rect::from_min_size(pos2(page.left, space.min.y), vec2(page.width, HERO - 24.0));
    let base = Id::unique(("hero", &row.id));
    let status = status(row, link, settings, is_open);
    ui.interact(hero, base, Sense::hover()).widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{}: {status}", row.name)));

    // The phone. Its picture opens it too.
    let slot = Rect::from_min_max(pos2(hero.max.x - if page.width < 420.0 { 104.0 } else { 150.0 }, hero.min.y + 2.0), hero.max - vec2(6.0, 0.0));
    let live = row.live.is_some();
    let hover = if let Some(phone) = opens(row, link) {
        let response = ui.interact(slot, base.with("picture"), Sense::CLICK).on_hover_cursor(CursorIcon::PointingHand);
        if response.clicked() {
            requests.push(Request::Open(phone));
        }
        ui.ctx().animate_bool_with_time(base.with("hover"), response.hovered(), theme::motion(0.2))
    } else {
        0.0
    };
    let shares = theme::ease(ui.ctx().animate_bool_with_time(base.with("live"), live, theme::motion(0.6)));
    let lit = theme::ease(ui.ctx().animate_bool_with_time(base.with("lit"), row.there(view), theme::motion(0.5)));
    standing(ui, within, slot, device, lit + hover, shares);

    let width = slot.min.x - 20.0 - hero.min.x;
    let mut size = 42.0;
    let mut name = theme::headline(ui.painter(), &row.name, size, TEXT, width);
    while name.elided && size > 26.0 {
        size -= 4.0;
        name = theme::headline(ui.painter(), &row.name, size, TEXT, width);
    }
    let dot = 17.0 * shares;
    let detail = ui.painter().layout(status, theme::regular(14.5), TEXT.gamma_multiply(QUIET), width - dot);

    // The chips, one line of them.
    let facts = link.filter(|link| link.state == LinkState::Linked).and_then(|link| link.status);
    let mut chips = Vec::new();
    if let Some(percent) = facts.and_then(|facts| facts.battery) {
        let charging = facts.is_some_and(|facts| facts.charging);
        chips.push((&icons::BATTERY, if charging { format!("{percent}%, charging") } else { format!("{percent}%") }));
    }
    if facts.is_some_and(|facts| facts.dnd) {
        chips.push((&icons::MOON, "Do Not Disturb".to_string()));
    }
    let below = if chips.is_empty() { 0.0 } else { 14.0 + 28.0 };
    let top = hero.max.y - below - detail.size().y - 4.0 - name.size().y;
    let under = top + name.size().y + 4.0;
    if live {
        widgets::live_dot(ui, pos2(hero.min.x + 6.0, under + 10.0), 4.5);
    }
    ui.painter().galley(pos2(hero.min.x, top), name, TEXT);
    ui.painter().galley(pos2(hero.min.x + dot, under), detail, TEXT);
    let mut at = pos2(hero.min.x, hero.max.y - 28.0);
    for (icon, label) in chips {
        at.x += widgets::chip(ui.painter(), at, Some(icon), &label) + 6.0;
    }
}

/// A saved phone's place in the list on the left. Returns true when it was picked.
#[allow(clippy::too_many_arguments)]
pub fn listed(ui: &mut Ui, id: Id, rect: Rect, row: &Row, device: &Device, view: &View, list: &List, selected: bool, narrow: bool) -> bool {
    let link = view.links.get(&row.id);
    let (state, color) = brief(row, link, &list.settings, view.open.contains(&row.id));
    let (response, on, hover) = ground(ui, id, rect, &format!("{}: {state}", row.name), selected);
    let live = row.live.is_some();
    let lit = theme::ease(ui.ctx().animate_bool_with_time(id.with("lit"), row.there(view), theme::motion(0.5)));
    let center = if narrow { rect.center() } else { pos2(rect.min.x + 25.0, rect.center().y) };
    device.draw(ui.painter(), Rect::from_center_size(center, vec2(26.0, 42.0)), lit * (0.92 + 0.3 * hover));
    if live {
        let dot = center + vec2(13.0, -20.0);
        ui.painter().circle_filled(dot, 6.0, widgets::mix(well(), raised(), on));
        ui.painter().circle_filled(dot, 4.0, LIVE);
    }
    if narrow {
        return response.on_hover_text(format!("{}: {state}", row.name)).clicked();
    }
    let left = rect.min.x + 50.0;
    let short = |text: &str, font: egui::FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.max.x - 12.0 - left);
        ui.painter().layout_job(job)
    };
    let name = short(&row.name, theme::semibold(14.0), TEXT);
    let state = short(&state, theme::regular(12.5), color);
    let top = rect.center().y - (name.size().y + 1.0 + state.size().y) / 2.0;
    let under = top + name.size().y + 1.0;
    ui.painter().galley(pos2(left, top), name, TEXT);
    ui.painter().galley(pos2(left, under), state, color);
    response.clicked()
}

/// Whether this PC tries to keep in touch with a phone.
fn linking(row: &Row, settings: &Settings) -> bool {
    settings.link && settings.phones.get(&row.id).is_some_and(|saved| saved.link)
}

/// A phone's state in the list, in a few words.
fn brief(row: &Row, link: Option<&PhoneLink>, settings: &Settings, is_open: bool) -> (String, Color32) {
    if row.live.is_some() {
        return (if is_open { "Its screen is open" } else { "Sharing its screen" }.to_string(), MUTED);
    }
    let state = link.filter(|_| linking(row, settings)).map(|link| (&link.state, link.speaker, link.status.and_then(|status| status.battery)));
    let linked = if link.is_some_and(|link| link.remote) { "Linked remotely" } else { "Linked" };
    match state {
        Some((LinkState::Refused, ..)) => ("Needs its PIN again".into(), AMBER),
        Some((LinkState::Failed(_), ..)) => ("Trying again".into(), FAINT),
        Some((LinkState::Connecting, ..)) => ("Linking…".into(), MUTED),
        Some((LinkState::Linked, true, _)) => ("Playing this PC".into(), MUTED),
        Some((LinkState::Linked, _, Some(percent))) => (format!("{linked} · {percent}%"), MUTED),
        Some((LinkState::Linked, ..)) => (linked.into(), MUTED),
        _ if linking(row, settings) => ("Away".into(), FAINT),
        _ => ("Not linked".into(), FAINT),
    }
}

/// The line under a phone's name on its page: what it is doing.
fn status(row: &Row, link: Option<&PhoneLink>, settings: &Settings, is_open: bool) -> String {
    let plays = link.is_some_and(|link| link.speaker && link.state == LinkState::Linked);
    let state = if row.live.is_some() {
        if is_open { "Its screen is open on this PC" } else { "Sharing its screen" }
    } else {
        match link.map(|link| &link.state).filter(|_| linking(row, settings)) {
            Some(LinkState::Refused) => return "It forgot this PC.".into(),
            Some(LinkState::Failed(_)) => return "Could not link. Trying again…".into(),
            Some(LinkState::Connecting) => return "Linking…".into(),
            Some(LinkState::Linked) if link.is_some_and(|link| link.remote) => "Linked with this PC over the internet",
            Some(LinkState::Linked) => "Linked with this PC",
            Some(LinkState::Waiting) | None if linking(row, settings) => {
                // With Remote Link on, why the server can't be used.
                return link.and_then(|link| link.trouble).unwrap_or("Not on this network").into();
            }
            _ => return "Saved, not linked".into(),
        }
    };
    if plays { format!("{state} · playing this PC's sound") } else { state.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SavedPhone;
    use lumen_link::{Hello, Status};

    fn phone(id: &str, name: &str, address: &str, via: Via, live: bool, link: bool, pair: bool) -> Phone {
        Phone { id: id.into(), name: name.into(), address: address.into(), via, live, link, pair, announced: None }
    }

    fn row(live: bool) -> Row {
        let p = phone("a", "A phone", "192.168.1.20:8080", Via::Nearby, live, true, true);
        let address = Some((p.address.clone(), p.via));
        Row { id: "a".into(), name: "A phone".into(), live: live.then_some(p), address, pair_address: None }
    }

    fn settings() -> Settings {
        let mut settings = Settings::default();
        settings.phones.insert("a".into(), SavedPhone::default());
        settings
    }

    fn link(state: LinkState) -> PhoneLink {
        PhoneLink { state, remote: false, limited: false, trouble: None, hello: None, status: None, speaker: false }
    }

    #[test]
    fn a_live_phone_says_it_shares() {
        assert_eq!(status(&row(true), None, &settings(), false), "Sharing its screen");
        assert_eq!(status(&row(true), None, &settings(), true), "Its screen is open on this PC");
        let playing = PhoneLink { speaker: true, ..link(LinkState::Linked) };
        assert_eq!(status(&row(true), Some(&playing), &settings(), true), "Its screen is open on this PC · playing this PC's sound");
        assert_eq!(brief(&row(true), Some(&playing), &settings(), false).0, "Sharing its screen");
    }

    #[test]
    fn a_quiet_phone_says_how_it_is_doing() {
        let settings = settings();
        let said = |link: Option<&PhoneLink>| (status(&row(false), link, &settings, false), brief(&row(false), link, &settings, false).0);
        let both = |long: &str, short: &str| (long.to_string(), short.to_string());
        let mut linked = link(LinkState::Linked);
        assert_eq!(said(Some(&linked)), both("Linked with this PC", "Linked"));
        linked.status = Some(Status { battery: Some(81), charging: true, dnd: true });
        assert_eq!(said(Some(&linked)), both("Linked with this PC", "Linked · 81%"));
        linked.speaker = true;
        assert_eq!(said(Some(&linked)), both("Linked with this PC · playing this PC's sound", "Playing this PC"));
        // One that plays while it is away does not play now.
        let away = PhoneLink { speaker: true, ..link(LinkState::Waiting) };
        assert_eq!(said(Some(&away)), both("Not on this network", "Away"));
        assert_eq!(said(None), both("Not on this network", "Away"));
        assert_eq!(said(Some(&link(LinkState::Refused))), both("It forgot this PC.", "Needs its PIN again"));
    }

    #[test]
    fn a_phone_on_another_network_says_so() {
        let settings = settings();
        let hello = |can: &[&str]| Hello { features: can.iter().map(|feature| feature.to_string()).collect(), ..Hello::default() };
        let mut far = PhoneLink { remote: true, hello: Some(hello(&[features::SCREEN])), ..link(LinkState::Linked) };
        assert_eq!(status(&row(false), Some(&far), &settings, false), "Linked with this PC over the internet");
        assert_eq!(brief(&row(false), Some(&far), &settings, false).0, "Linked remotely");
        assert!(opens(&row(false), Some(&far)).is_some_and(|phone| phone.id == "a" && !phone.live));
        assert!(opens(&row(true), Some(&far)).is_some_and(|phone| phone.live), "its own network comes first");
        far.hello = Some(hello(&[]));
        assert!(opens(&row(false), Some(&far)).is_none(), "it can't show its screen from there");
        let waits = PhoneLink { trouble: Some("Lumen's server is full"), ..link(LinkState::Waiting) };
        assert_eq!(status(&row(false), Some(&waits), &settings, false), "Lumen's server is full");
        assert_eq!(brief(&row(false), Some(&waits), &settings, false).0, "Away");
    }

    #[test]
    fn a_phone_left_out_of_link_says_so() {
        let mut settings = settings();
        settings.phones.get_mut("a").unwrap().link = false;
        assert_eq!(status(&row(false), Some(&link(LinkState::Waiting)), &settings, false), "Saved, not linked");
        assert_eq!(brief(&row(false), Some(&link(LinkState::Refused)), &settings, false).0, "Not linked");
    }

    #[test]
    fn saved_rows_excludes_unsaved_network_phones() {
        let mut settings = Settings::default();
        settings.phones.insert("saved".into(), SavedPhone { name: "My phone".into(), ..SavedPhone::default() });
        let found = vec![
            phone("saved", "My phone", "192.168.1.20:8080", Via::Nearby, false, true, true),
            phone("other-live", "Other live", "192.168.1.21:8080", Via::Nearby, true, true, false),
            phone("other-pair", "Other pair", "192.168.1.22:8080", Via::Nearby, false, true, true),
        ];
        let rows = saved_rows(&found, &settings);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["saved"]);
        assert_eq!(rows[0].pair_address.as_deref(), Some("192.168.1.20:8080"));
    }

    #[test]
    fn phones_stay_in_place_and_the_one_that_shares_opens() {
        let mut settings = Settings::default();
        settings.phones.insert("offline".into(), SavedPhone { name: "Alpha".into(), ..SavedPhone::default() });
        settings.phones.insert("reach".into(), SavedPhone { name: "Charlie".into(), ..SavedPhone::default() });
        settings.phones.insert("live".into(), SavedPhone { name: "Zulu".into(), ..SavedPhone::default() });
        let found = vec![
            phone("reach", "Charlie", "192.168.1.21:8080", Via::Nearby, false, true, false),
            phone("live", "Zulu", "192.168.1.20:8080", Via::Nearby, true, true, true),
        ];
        let rows = saved_rows(&found, &settings);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["offline", "reach", "live"]);
        assert_eq!(first(&rows).unwrap().id, "live");
        assert_eq!(first(&rows[..2]).unwrap().id, "reach");
        assert_eq!(first(&rows[..1]).unwrap().id, "offline");
        assert!(first(&[]).is_none());
    }

    #[test]
    fn nearby_phones_excludes_saved_and_prioritizes_added_then_live() {
        let mut settings = Settings::default();
        settings.phones.insert("saved".into(), SavedPhone::default());
        let found = vec![
            phone("saved", "Saved", "192.168.1.10:8080", Via::Added, true, true, true),
            phone("idle", "Idle", "192.168.1.11:8080", Via::Nearby, false, true, false),
            phone("pair-b", "Beta", "192.168.1.12:8080", Via::Nearby, false, true, true),
            phone("pair-a", "Alpha", "192.168.1.13:8080", Via::Nearby, false, true, true),
            phone("live", "Gamma", "192.168.1.14:8080", Via::Nearby, true, true, false),
            phone("added", "Zeta", "192.168.1.15:8080", Via::Added, false, true, true),
        ];
        let ids: Vec<String> = nearby_phones(&found, &settings).into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["added", "live", "pair-a", "pair-b"]);
    }
}
