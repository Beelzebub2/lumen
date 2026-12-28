//! Cards: a phone's notifications in a corner of the screen, as Lumen draws them itself. Each card is a small window of
//! its own that floats above others and leaves the keyboard alone until the person wants to reply. Nothing is drawn while
//! a card just sits there; it moves by moving its window. A window that is done waits for the next notification, so that
//! one shows without delay.
//!
//! A card leaves by itself after a while, but not while the pointer is on any of them, and then none moves either: what
//! the person is about to click stays where it is. A call or an alarm stays for as long as it rings. What left is still
//! in the menu at Lumen's icon.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Color32, CornerRadius, Rect, Shadow, Stroke, StrokeKind, Ui};
use lumen_link::message::Kind;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::face::{Draft, Face, Touch, CARD};
use super::place::{self, Gaps, Spot};
use super::Note;
use crate::events::ToastEvent;
use crate::shared::Shared;
use crate::system;
use crate::ui::shell::Shell;
use crate::ui::theme::{self, *};

const WIDTH: f32 = 372.0;
/// Around a card, for its shadow, where what is behind a window shows through.
pub const MARGIN: f32 = 16.0;
/// From a card to the screen's edges, and between two cards.
pub const EDGE: f32 = 12.0;
const BETWEEN: f32 = 10.0;
/// How many cards there are at once. An older one makes room for a new one; it is still in the menu.
const MOST: usize = 3;
/// How long a card takes to come, to leave, and to move to another place, in seconds.
const COME: f32 = 0.24;
const LEAVE: f32 = 0.16;
const MOVE: f32 = 0.22;
/// How far a card slides in from the side.
const SLIDE: f32 = 14.0;
/// What a card gets at least once the pointer leaves it.
const AFTERWARDS: Duration = Duration::from_secs(2);
/// How often a moving card moves.
const STEP: Duration = Duration::from_millis(8);

/// Something to do with the cards.
#[derive(Debug)]
pub enum Job {
    Show(Box<Note>),
    /// Take away the card with this key, from this phone.
    Remove(String, String),
    /// Take away all of a phone's cards.
    RemovePhone(String),
    Clear,
}

pub struct Cards {
    shared: Arc<Shared>,
    /// The one nearest to the corner comes first.
    cards: Vec<Card>,
    /// A window that is ready for the next card.
    spare: Option<Shell>,
    /// The pointer is on a card since then: nothing leaves or moves.
    held: Option<Instant>,
}

struct Card {
    shell: Shell,
    note: Note,
    draft: Option<Draft>,
    hovered: bool,
    /// When it came, and when it began to leave.
    came: Instant,
    leaving: Option<Instant>,
    /// When it leaves by itself.
    until: Option<Instant>,
    /// In points; none before it is first laid out.
    height: Option<f32>,
    near: Option<i32>,
    /// Where its window is, and where it was when it began to move there.
    at: PhysicalPosition<i32>,
    moving: Option<(PhysicalPosition<i32>, Instant)>,
    size: PhysicalSize<u32>,
}

impl Card {
    /// Whether another card may take its place.
    fn may_go(&self) -> bool {
        self.note.kind != Kind::Ringing && !self.hovered && self.draft.is_none()
    }

    fn margin(&self) -> f32 {
        if self.shell.is_see_through() { MARGIN } else { 0.0 }
    }

    fn leave(&mut self) {
        if self.leaving.is_none() {
            self.leaving = Some(Instant::now());
            self.shell.redraw();
        }
    }
}

/// How far something that takes `seconds` is by now, from 0 to 1.
fn share(since: Instant, seconds: f32) -> f32 {
    let seconds = theme::motion(seconds);
    if seconds == 0.0 { 1.0 } else { (since.elapsed().as_secs_f32() / seconds).min(1.0) }
}

impl Cards {
    pub fn new(shared: Arc<Shared>) -> Cards {
        Cards { shared, cards: Vec::new(), spare: None, held: None }
    }

    /// Opens the window for the first card ahead of time, so it does not have to wait for one.
    pub fn prepare(&mut self, event_loop: &ActiveEventLoop) {
        if self.spare.is_none() && self.cards.is_empty() {
            match self.open(event_loop) {
                Ok(mut shell) => {
                    // Drawn once out of sight: letters are ready then.
                    shell.draw(None, |ui| {
                        ui.painter().text(pos2(0.0, 0.0), egui::Align2::LEFT_TOP, "PhoneDeskSync", theme::semibold(14.5), TEXT);
                    });
                    shell.hide();
                    self.spare = Some(shell);
                }
                Err(error) => log::debug!("No window for cards: {error}"),
            }
        }
    }

    fn open(&self, event_loop: &ActiveEventLoop) -> Result<Shell, String> {
        Shell::floating(event_loop, &self.shared.gpu, "PhoneDeskSync notification", self.shared.proxy.clone())
    }

    /// Does what the notifications ask for. Gives a note back that no card could be made for.
    pub fn apply(&mut self, event_loop: &ActiveEventLoop, job: Job) -> Result<(), Box<Note>> {
        match job {
            Job::Show(note) => return self.show(event_loop, note),
            Job::Remove(phone, key) => self.cards.iter_mut().filter(|card| card.note.is(&phone, &key)).for_each(Card::leave),
            Job::RemovePhone(phone) => self.cards.iter_mut().filter(|card| card.note.phone == phone).for_each(Card::leave),
            Job::Clear => self.cards.iter_mut().for_each(Card::leave),
        }
        Ok(())
    }

    /// Takes every card off the screen that is there to be read: this PC is about to be seen by others.
    pub fn put_away(&mut self) {
        self.cards.iter_mut().filter(|card| card.note.kind == Kind::Plain).for_each(Card::leave);
    }

    /// Takes every card off the screen: the menu opens, which has all of them in it.
    pub fn make_room(&mut self) {
        self.cards.iter_mut().for_each(Card::leave);
    }

    fn show(&mut self, event_loop: &ActiveEventLoop, note: Box<Note>) -> Result<(), Box<Note>> {
        let asked = Instant::now();
        let until = self.until(&note);
        if let Some(card) = self.cards.iter_mut().find(|card| card.leaving.is_none() && card.note.is(&note.phone, &note.key)) {
            if note.sound && !card.note.says_the_same(&note) {
                system::chime();
            }
            // What is being written stays, as long as there is still a button that takes it.
            card.draft = card.draft.take().filter(|draft| note.buttons.iter().any(|button| button.index == draft.index && button.reply));
            (card.note, card.until) = (*note, until);
            card.shell.redraw();
            return Ok(());
        }
        let there = self.cards.iter().filter(|card| card.leaving.is_none()).count();
        if there >= MOST {
            if let Some(oldest) = self.cards.iter().position(|card| card.leaving.is_none() && card.may_go()) {
                self.take_off(oldest);
            }
        }
        let shell = match self.spare.take().map_or_else(|| self.open(event_loop), Ok) {
            Ok(shell) => shell,
            Err(error) => {
                log::warn!("No card for a notification: {error}");
                return Err(note);
            }
        };
        let sound = note.sound;
        let mut card = Card {
            shell,
            note: *note,
            draft: None,
            hovered: false,
            came: asked,
            leaving: None,
            until,
            height: None,
            near: None,
            at: PhysicalPosition::default(),
            moving: None,
            size: PhysicalSize::default(),
        };
        card.shell.show();
        self.cards.push(card);
        let index = self.cards.len() - 1;
        // Laid out first, which says how tall it is, and then drawn where it goes. A window out of sight gets no paint
        // messages.
        self.draw_card(index);
        self.arrange(event_loop);
        if self.cards[index].near.is_none() {
            // No room left on this screen: it is in the menu.
            self.take_off(index);
            return Ok(());
        }
        self.cards[index].came = Instant::now();
        self.draw_card(index);
        if sound {
            system::chime();
        }
        log::debug!("A card took {:.1} ms", asked.elapsed().as_secs_f32() * 1000.0);
        Ok(())
    }

    /// When a card with this note leaves by itself.
    fn until(&self, note: &Note) -> Option<Instant> {
        let seconds = self.shared.store.get().card_seconds;
        (note.kind != Kind::Ringing && seconds > 0).then(|| Instant::now() + Duration::from_secs(seconds.into()))
    }

    /// Takes a card off the screen at once and keeps its window.
    fn take_off(&mut self, index: usize) {
        let mut card = self.cards.remove(index);
        card.shell.hide();
        self.spare.get_or_insert(card.shell);
        self.follow_pointer();
    }

    /// Gives every card its place. While the pointer is on one, those that have a place keep it.
    fn arrange(&mut self, event_loop: &ActiveEventLoop) {
        let Some((area, scale)) = place::main_display(event_loop) else { return };
        let corner = self.shared.store.get().card_corner;
        let pixels = |points: f32| (points * scale).round() as i32;
        let gaps = Gaps { edge: pixels(EDGE), between: pixels(BETWEEN) };
        let held = self.held.is_some();
        let mut cards: Vec<&mut Card> = self.cards.iter_mut().filter(|card| card.leaving.is_none() && card.height.is_some()).collect();
        let size = |card: &Card| PhysicalSize::new(pixels(WIDTH) as u32, pixels(card.height.unwrap_or_default()) as u32);
        let sizes: Vec<_> = cards.iter().map(|card| (size(card), card.near.filter(|_| held))).collect();
        for (card, (spot, (size, _))) in cards.iter_mut().zip(place::stack(area, corner, gaps, &sizes).into_iter().zip(sizes)) {
            let Some(Spot { at, near }) = spot else { continue };
            // The window reaches past the card, for its shadow.
            let margin = pixels(card.margin());
            let to = PhysicalPosition::new(at.x - margin, at.y - margin);
            let size = PhysicalSize::new(size.width + 2 * margin as u32, size.height + 2 * margin as u32);
            // One that only grew stays at its corner; the others move there.
            let slides = card.near.is_some_and(|before| before != near) && theme::motion(1.0) > 0.0;
            if slides {
                let now = card.position();
                card.moving = Some((now, Instant::now()));
            } else if card.at != to {
                card.moving = None;
            }
            (card.at, card.size, card.near) = (to, size, Some(near));
            let now = card.position();
            card.shell.place(now, size);
        }
    }

    pub fn owns(&self, id: WindowId) -> bool {
        self.cards.iter().any(|card| card.shell.window.id() == id) || self.spare.as_ref().is_some_and(|shell| shell.window.id() == id)
    }

    pub fn shells(&self) -> impl Iterator<Item = &Shell> {
        self.cards.iter().map(|card| &card.shell)
    }

    pub fn shell(&mut self, id: WindowId) -> Option<&mut Shell> {
        self.cards.iter_mut().map(|card| &mut card.shell).chain(self.spare.as_mut()).find(|shell| shell.window.id() == id)
    }

    /// Handles what happened to a card's window. Returns what the person did with the notification, if anything.
    pub fn on_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: &WindowEvent) -> Option<ToastEvent> {
        let index = self.cards.iter().position(|card| card.shell.window.id() == id)?;
        if matches!(event, WindowEvent::RedrawRequested) {
            return self.draw(event_loop, index);
        }
        let card = &mut self.cards[index];
        if card.shell.on_event(event) {
            card.shell.window.request_redraw();
        }
        match event {
            WindowEvent::CursorEntered { .. } => card.hovered = true,
            WindowEvent::CursorLeft { .. } => card.hovered = false,
            // An empty box for a reply is not worth keeping when the person goes elsewhere.
            WindowEvent::Focused(false) if card.draft.as_ref().is_some_and(|draft| !draft.fresh && draft.text.trim().is_empty()) => {
                card.draft = None;
                card.shell.redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.arrange(event_loop),
            _ => {}
        }
        if self.follow_pointer() {
            self.arrange(event_loop);
        }
        None
    }

    /// Holds the cards while the pointer is on one. True when it just left.
    fn follow_pointer(&mut self) -> bool {
        let now = Instant::now();
        match (self.cards.iter().any(|card| card.hovered && card.leaving.is_none()), self.held) {
            (true, None) => self.held = Some(now),
            (false, Some(since)) => {
                self.held = None;
                for card in &mut self.cards {
                    let waited = now - since.max(card.came).min(now);
                    card.until = card.until.map(|until| (until + waited).max(now + AFTERWARDS));
                }
                return true;
            }
            _ => {}
        }
        false
    }

    /// When something is due next, besides drawing.
    pub fn due(&self) -> Option<Instant> {
        let moving = self.cards.iter().any(|card| card.moving.is_some()).then(|| Instant::now() + STEP);
        let leaving = self.cards.iter().filter(|card| self.held.is_none() && card.leaving.is_none() && card.draft.is_none()).filter_map(|card| card.until);
        leaving.chain(moving).min()
    }

    /// Moves cards on, and lets those go whose time is up.
    pub fn tick(&mut self) {
        let now = Instant::now();
        for card in &mut self.cards {
            if card.moving.is_some() {
                let at = card.position();
                card.shell.place(at, card.size);
            }
            if self.held.is_none() && card.draft.is_none() && card.until.is_some_and(|until| until <= now) {
                card.leave();
            }
        }
    }

    fn draw(&mut self, event_loop: &ActiveEventLoop, index: usize) -> Option<ToastEvent> {
        let card = &mut self.cards[index];
        if card.leaving.is_none() && card.shell.draw_again(None) {
            return None;
        }
        let (height, writing) = (card.height, card.draft.is_some());
        let touch = self.draw_card(index);
        let card = &mut self.cards[index];
        match (writing, card.draft.is_some()) {
            (false, true) => card.shell.take_keyboard(),
            (true, false) => card.shell.give_back_keyboard(),
            _ => {}
        }
        let event = match touch {
            Some(Touch::Did(deed)) if card.leaving.is_none() => {
                card.leave();
                Some(card.note.event(deed))
            }
            _ => None,
        };
        let gone = card.leaving.is_some_and(|since| !card.shell.is_see_through() || share(since, LEAVE) >= 1.0);
        let grew = card.height != height;
        if gone {
            self.take_off(index);
        }
        if gone || grew || event.is_some() {
            self.arrange(event_loop);
        }
        event
    }

    fn draw_card(&mut self, index: usize) -> Option<Touch> {
        let side = if self.shared.store.get().card_corner.is_left() { -1.0 } else { 1.0 };
        let card = &mut self.cards[index];
        let (margin, clear) = (card.margin(), card.shell.is_see_through());
        let come = if clear { theme::ease_out(share(card.came, COME)) } else { 1.0 };
        let left = card.leaving.map_or(0.0, |since| share(since, LEAVE));
        let moves = clear && (come < 1.0 || left > 0.0);
        let (note, draft, leaving) = (&card.note, &mut card.draft, card.leaving.is_some());
        let (mut touch, mut height) = (None, 0.0);
        card.shell.draw(None, |ui| {
            let face = Face::new(ui, note, &CARD, WIDTH, true);
            height = face.height;
            let at = pos2(margin + side * SLIDE * ((1.0 - come) + 0.6 * left), margin);
            ui.set_opacity(come * (1.0 - left));
            panel(ui, Rect::from_min_size(at, vec2(WIDTH, height)), clear);
            if leaving {
                ui.disable();
            }
            touch = face.show(ui, at, draft).or(touch.take());
            if moves {
                ui.ctx().request_repaint();
            }
        });
        // Whole points, so the same text always makes the same window.
        card.height = Some(height.ceil());
        touch
    }
}

impl Card {
    /// Where its window is at this moment. It stops moving when it gets there.
    fn position(&mut self) -> PhysicalPosition<i32> {
        let Some((from, since)) = self.moving else { return self.at };
        let part = share(since, MOVE);
        if part >= 1.0 {
            self.moving = None;
            return self.at;
        }
        let part = theme::ease_out(part);
        let between = |from: i32, to: i32| from + ((to - from) as f32 * part).round() as i32;
        PhysicalPosition::new(between(from.x, self.at.x), between(from.y, self.at.y))
    }
}

/// What the cards and the menu are drawn on. Without a shadow and round corners where nothing shows through the window;
/// Windows 11 rounds it by itself then.
pub fn panel(ui: &Ui, rect: Rect, clear: bool) {
    let painter = ui.painter();
    let radius = CornerRadius::same(if clear { 16 } else { 0 });
    if clear {
        painter.add(Shadow { offset: [0, 4], blur: 20, spread: 0, color: Color32::from_black_alpha(130) }.as_shape(rect, radius));
    }
    painter.rect_filled(rect, radius, surface());
    painter.rect_stroke(rect, radius, Stroke::new(1.0, hairline()), StrokeKind::Inside);
}
