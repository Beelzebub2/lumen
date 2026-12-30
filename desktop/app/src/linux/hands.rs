//! Moves the pointer and presses keys for a phone, and knows the screens it may see. X11 lets any program do it (XTEST);
//! on Wayland the desktop asks the person first (the RemoteDesktop portal), and remembers the answer.

use std::collections::VecDeque;
use std::time::Duration;

use ashpd::desktop::remote_desktop::{Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::screencast::{CursorMode, OpenPipeWireRemoteOptions, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};
use lumen_link::message::Button;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::desk::Screen;
use crate::present::capture::{Item, Source};
use crate::present::screens;
use crate::sync::remote::Input;

pub enum Hands {
    X11(Box<X11>),
    Portal(Portal),
}

impl Hands {
    /// Gets ready, for the phone to see the screens too if it `sees`, and asks the person when the desktop wants that.
    /// Comes with what to give the next time, so they are not asked again.
    pub fn open(token: Option<&str>, sees: bool) -> Result<(Hands, Option<String>), String> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty()) {
            let (portal, token) = zbus::block_on(Portal::open(token, sees)).map_err(|error| match error {
                ashpd::Error::Response(_) => "You did not allow it. Turn it on again to be asked again.".to_string(),
                error => format!("This desktop has no way for it: {error}"),
            })?;
            Ok((Hands::Portal(portal), token))
        } else {
            let x11 = X11::open().map_err(|error| format!("This desktop has no way for it: {error}"))?;
            Ok((Hands::X11(Box::new(x11)), None))
        }
    }
}

impl Input for Hands {
    fn move_by(&mut self, dx: i32, dy: i32) -> Result<(), String> {
        match self {
            Hands::X11(x11) => x11.move_by(dx, dy).map_err(text_of),
            Hands::Portal(portal) => portal.move_by(dx, dy).map_err(text_of),
        }
    }

    fn point_at(&mut self, x: f32, y: f32) -> Result<(), String> {
        match self {
            Hands::X11(x11) => x11.point_at(x, y).map_err(text_of),
            Hands::Portal(portal) => portal.point_at(x, y).map_err(text_of),
        }
    }

    fn scroll(&mut self, dx: f32, dy: f32) -> Result<(), String> {
        match self {
            Hands::X11(x11) => x11.scroll(dx, dy).map_err(text_of),
            Hands::Portal(portal) => portal.scroll(dx, dy).map_err(text_of),
        }
    }

    fn button(&mut self, button: Button, down: bool) -> Result<(), String> {
        match self {
            Hands::X11(x11) => x11.button(button, down).map_err(text_of),
            Hands::Portal(portal) => portal.button(button, down).map_err(text_of),
        }
    }

    fn text(&mut self, text: &str) -> Result<(), String> {
        for letter in text.chars() {
            self.press(letter_sym(letter), &[])?;
        }
        Ok(())
    }

    fn key(&mut self, key: &str, with: &[&str]) -> Result<(), String> {
        let Some(sym) = key_sym(key) else { return Ok(()) };
        self.press(sym, with)
    }
}

impl Hands {
    /// This PC's screens, the main one first. On Wayland those the person picked.
    pub fn screens(&self) -> Result<Vec<Screen>, String> {
        match self {
            Hands::X11(x11) => screens::of_x11(&x11.x11, x11.root).map_err(text_of),
            Hands::Portal(portal) => Ok(portal.screens.clone()),
        }
    }

    /// From now on, pointing at something means on this screen. Returns it, to be captured.
    pub fn turn_to(&mut self, screen: &Screen) -> Result<Item, String> {
        let item = match self {
            Hands::X11(x11) => {
                x11.on = Some(screen.clone());
                let from = (screen.left.max(0) as u32, screen.top.max(0) as u32);
                Item::screen(Source::X11 { from, to: (from.0 + screen.width - 1, from.1 + screen.height - 1) })
            }
            Hands::Portal(portal) => {
                let node = screen.id.parse().map_err(|_| "no such screen")?;
                portal.on = Some((node, screen.width, screen.height));
                let remote = zbus::block_on(async {
                    Screencast::new().await?.open_pipe_wire_remote(&portal.session, OpenPipeWireRemoteOptions::default()).await
                });
                Item::screen(Source::PipeWire { remote: remote.map_err(text_of)?, node })
            }
        };
        let _ = self.point_at(0.5, 0.5);
        Ok(item)
    }

    pub fn cursor_on_screen(&self) -> Option<(f32, f32)> {
        None
    }

    pub fn text_input_focused(&mut self) -> bool {
        false
    }

    fn press(&mut self, sym: u32, with: &[&str]) -> Result<(), String> {
        let with: Vec<u32> = with.iter().filter_map(|held| held_sym(held)).collect();
        match self {
            Hands::X11(x11) => x11.press(sym, &with).map_err(text_of),
            Hands::Portal(portal) => portal.press(sym, &with).map_err(text_of),
        }
    }
}

/// No-op focus probe stub on Linux.
pub struct FocusProbe;

impl FocusProbe {
    pub fn new(_on_focused: impl Fn() + Send + 'static) -> FocusProbe {
        FocusProbe
    }

    pub fn schedule(&self, _delay: Duration) {}
}

fn text_of(error: impl std::fmt::Display) -> String {
    error.to_string()
}

const SHIFT: u32 = 0xffe1;

fn held_sym(name: &str) -> Option<u32> {
    Some(match name {
        "shift" => SHIFT,
        "ctrl" => 0xffe3,
        "alt" => 0xffe9,
        "super" => 0xffeb,
        _ => return None,
    })
}

/// X11's number for a key, which Wayland desktops use as well.
fn key_sym(name: &str) -> Option<u32> {
    if let (Some(letter), true) = (name.chars().next(), name.len() == 1) {
        return Some(letter_sym(letter));
    }
    if let Some(number) = name.strip_prefix('f').and_then(|number| number.parse::<u32>().ok()) {
        return (1..=12).contains(&number).then(|| 0xffbd + number);
    }
    Some(match name {
        "enter" => 0xff0d,
        "backspace" => 0xff08,
        "delete" => 0xffff,
        "tab" => 0xff09,
        "escape" => 0xff1b,
        "space" => 0x20,
        "up" => 0xff52,
        "down" => 0xff54,
        "left" => 0xff51,
        "right" => 0xff53,
        "home" => 0xff50,
        "end" => 0xff57,
        "page-up" => 0xff55,
        "page-down" => 0xff56,
        "super" => 0xffeb,
        "volume-up" => 0x1008_ff13,
        "volume-down" => 0x1008_ff11,
        "mute" => 0x1008_ff12,
        "play-pause" => 0x1008_ff14,
        "next" => 0x1008_ff17,
        "previous" => 0x1008_ff16,
        _ => return None,
    })
}

fn letter_sym(letter: char) -> u32 {
    match letter {
        '\n' => 0xff0d,
        '\t' => 0xff09,
        ' '..='~' | '\u{a0}'..='\u{ff}' => letter as u32,
        letter => 0x0100_0000 + letter as u32,
    }
}

/// Whole notches of the wheel, with what is left over for the next time.
#[derive(Default)]
struct Notches(f32, f32);

impl Notches {
    fn turn(&mut self, dx: f32, dy: f32) -> (i32, i32) {
        let (x, y) = (self.0 + dx, self.1 + dy);
        (self.0, self.1) = (x.fract(), y.fract());
        (x.trunc() as i32, y.trunc() as i32)
    }
}

// ---------------------------------------------------------------------- X11

/// How many letters the keyboard has no key for are kept on spare keys.
const SPARE: usize = 8;

type X11Result<T> = Result<T, Box<dyn std::error::Error>>;

pub struct X11 {
    x11: RustConnection,
    root: u32,
    first: u8,
    per_key: usize,
    /// What each key types, `per_key` of them for every key from `first`.
    keymap: Vec<u32>,
    /// Keys that type nothing by themselves, and what Lumen put on them, the oldest first.
    spare: VecDeque<(u8, Option<u32>)>,
    notches: Notches,
    /// The screen a phone shows.
    on: Option<Screen>,
}

impl X11 {
    fn open() -> X11Result<X11> {
        let (x11, screen) = x11rb::connect(None)?;
        if x11.extension_information(xtest::X11_EXTENSION_NAME)?.is_none() {
            return Err("the X server has no XTEST".into());
        }
        let _ = x11.xtest_get_version(2, 2)?.reply()?;
        let setup = x11.setup();
        let (root, first) = (setup.roots[screen].root, setup.min_keycode);
        let mut x11 = X11 { x11, root, first, per_key: 1, keymap: Vec::new(), spare: VecDeque::new(), notches: Notches::default(), on: None };
        x11.read_keymap()?;
        let empty = x11.keymap.chunks(x11.per_key).enumerate().filter(|(_, syms)| syms.iter().all(|sym| *sym == 0));
        x11.spare = empty.map(|(index, _)| (first + index as u8, None)).rev().take(SPARE).collect();
        Ok(x11)
    }

    fn read_keymap(&mut self) -> X11Result<()> {
        let count = self.x11.setup().max_keycode - self.first + 1;
        let map = self.x11.get_keyboard_mapping(self.first, count)?.reply()?;
        (self.per_key, self.keymap) = (usize::from(map.keysyms_per_keycode).max(1), map.keysyms);
        Ok(())
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> X11Result<()> {
        self.x11.xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?;
        Ok(())
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> X11Result<()> {
        // 1 says that it is by, not to.
        self.fake(MOTION_NOTIFY_EVENT, 1, short(dx), short(dy))?;
        Ok(self.x11.flush()?)
    }

    fn point_at(&mut self, x: f32, y: f32) -> X11Result<()> {
        let Some(screen) = &self.on else { return Ok(()) };
        let (x, y) = screen.point(x, y);
        self.fake(MOTION_NOTIFY_EVENT, 0, short(x), short(y))?;
        Ok(self.x11.flush()?)
    }

    fn scroll(&mut self, dx: f32, dy: f32) -> X11Result<()> {
        let (x, y) = self.notches.turn(dx, dy);
        for (count, back, on) in [(y, 4, 5), (x, 6, 7)] {
            let button = if count < 0 { back } else { on };
            for _ in 0..count.unsigned_abs() {
                self.fake(BUTTON_PRESS_EVENT, button, 0, 0)?;
                self.fake(BUTTON_RELEASE_EVENT, button, 0, 0)?;
            }
        }
        Ok(self.x11.flush()?)
    }

    fn button(&mut self, button: Button, down: bool) -> X11Result<()> {
        let button = match button {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
            Button::Unknown => return Ok(()),
        };
        self.fake(if down { BUTTON_PRESS_EVENT } else { BUTTON_RELEASE_EVENT }, button, 0, 0)?;
        Ok(self.x11.flush()?)
    }

    fn press(&mut self, sym: u32, with: &[u32]) -> X11Result<()> {
        let state = self.x11.query_pointer(self.root)?.reply()?.mask;
        // The keyboard layout in use, when there are several.
        let group = usize::from((u16::from(state) >> 13) & 3);
        let caps = state.contains(KeyButMask::LOCK);
        let (key, shift) = match find(&self.keymap, self.first, self.per_key, sym, group, caps) {
            Some(found) => found,
            None => (self.lend(sym)?, false),
        };
        let mut held: Vec<u8> = with.iter().filter_map(|sym| self.any_key(*sym)).collect();
        if let (true, Some(shift)) = (shift && !with.contains(&SHIFT), self.any_key(SHIFT)) {
            held.push(shift);
        }
        for key in &held {
            self.fake(KEY_PRESS_EVENT, *key, 0, 0)?;
        }
        self.fake(KEY_PRESS_EVENT, key, 0, 0)?;
        self.fake(KEY_RELEASE_EVENT, key, 0, 0)?;
        for key in held.iter().rev() {
            self.fake(KEY_RELEASE_EVENT, *key, 0, 0)?;
        }
        // Wait for the X server, so what comes next comes after it.
        self.x11.get_input_focus()?.reply()?;
        Ok(())
    }

    fn any_key(&self, sym: u32) -> Option<u8> {
        let index = self.keymap.iter().position(|found| *found == sym)?;
        Some(self.first + (index / self.per_key) as u8)
    }

    /// Puts a letter that no key types on a spare one.
    fn lend(&mut self, sym: u32) -> X11Result<u8> {
        if let Some(index) = self.spare.iter().position(|(_, on)| *on == Some(sym)) {
            let known = self.spare.remove(index).expect("just found");
            self.spare.push_back(known);
            return Ok(known.0);
        }
        let (key, _) = self.spare.pop_front().ok_or("the keyboard has no key to spare")?;
        self.x11.change_keyboard_mapping(1, key, 2, &[sym, sym])?.check()?;
        self.spare.push_back((key, Some(sym)));
        // Programs hear of the new key by themselves, but need a moment to look at it.
        std::thread::sleep(Duration::from_millis(30));
        Ok(key)
    }
}

fn short(value: i32) -> i16 {
    value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

impl Drop for X11 {
    /// The spare keys are given back empty.
    fn drop(&mut self) {
        for (key, on) in &self.spare {
            if on.is_some() {
                let _ = self.x11.change_keyboard_mapping(1, *key, 1, &[0]);
            }
        }
        let _ = self.x11.flush();
    }
}

/// The key that types `sym` in the layout `group`, and whether with Shift.
fn find(keymap: &[u32], first: u8, per_key: usize, sym: u32, group: usize, caps: bool) -> Option<(u8, bool)> {
    // The first four places of a key are two for each of the first two layouts; more layouts follow the same way.
    let start = if per_key > group * 2 { group * 2 } else { 0 };
    let letter = char::from_u32(if sym > 0x0100_0000 { sym - 0x0100_0000 } else { sym }).filter(|_| sym < 0xff00 || sym > 0x0100_0000);
    for level in 0..2 {
        for (index, syms) in keymap.chunks(per_key).enumerate() {
            let on = |level: usize| {
                let own = syms.get(start + level).copied().unwrap_or(0);
                match own {
                    // A key with nothing for Shift types the capital of its letter.
                    0 if level == 1 => syms.get(start).and_then(|sym| capital(*sym)).unwrap_or(0),
                    own => own,
                }
            };
            if on(level) == sym && sym != 0 {
                let turned = caps && letter.is_some_and(char::is_alphabetic) && on(0) != on(1);
                return Some((first + index as u8, (level == 1) != turned));
            }
        }
    }
    None
}

fn capital(sym: u32) -> Option<u32> {
    (0x61..=0x7a).contains(&sym).then(|| sym - 0x20)
}

// ---------------------------------------------------------------------- Wayland

pub struct Portal {
    portal: RemoteDesktop,
    session: Session<RemoteDesktop>,
    notches: Notches,
    screens: Vec<Screen>,
    /// The screen a phone shows: its stream, and how large the desktop counts it.
    on: Option<(u32, u32, u32)>,
}

impl Portal {
    async fn open(token: Option<&str>, sees: bool) -> ashpd::Result<(Portal, Option<String>)> {
        let portal = RemoteDesktop::new().await?;
        let session = portal.create_session(Default::default()).await?;
        let options = SelectDevicesOptions::default()
            .set_devices(DeviceType::Keyboard | DeviceType::Pointer)
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_restore_token(token);
        portal.select_devices(&session, options).await?;
        if sees {
            let cast = Screencast::new().await?;
            // Not every desktop can draw the pointer into the picture.
            let cursor = match cast.available_cursor_modes().await {
                Ok(modes) if modes.contains(CursorMode::Embedded) => CursorMode::Embedded,
                _ => CursorMode::Hidden,
            };
            let sources = SelectSourcesOptions::default().set_cursor_mode(cursor).set_sources(Some(SourceType::Monitor.into())).set_multiple(true);
            cast.select_sources(&session, sources).await?.response()?;
        }
        let given = portal.start(&session, None, Default::default()).await?.response()?;
        let token = given.restore_token().map(String::from);
        let screens = screens::of_streams(given.streams());
        Ok((Portal { portal, session, notches: Notches::default(), screens, on: None }, token))
    }

    fn point_at(&mut self, x: f32, y: f32) -> ashpd::Result<()> {
        let Some((node, width, height)) = self.on else { return Ok(()) };
        let on = |part: f32, all: u32| f64::from(part.clamp(0.0, 1.0)) * f64::from(all.saturating_sub(1));
        zbus::block_on(self.portal.notify_pointer_motion_absolute(&self.session, node, on(x, width), on(y, height), Default::default()))
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> ashpd::Result<()> {
        zbus::block_on(self.portal.notify_pointer_motion(&self.session, f64::from(dx), f64::from(dy), Default::default()))
    }

    fn scroll(&mut self, dx: f32, dy: f32) -> ashpd::Result<()> {
        let (x, y) = self.notches.turn(dx, dy);
        for (axis, steps) in [(Axis::Vertical, y), (Axis::Horizontal, x)] {
            if steps != 0 {
                zbus::block_on(self.portal.notify_pointer_axis_discrete(&self.session, axis, steps, Default::default()))?;
            }
        }
        Ok(())
    }

    fn button(&mut self, button: Button, down: bool) -> ashpd::Result<()> {
        // Linux' own numbers for the mouse's buttons.
        let button = match button {
            Button::Left => 0x110,
            Button::Right => 0x111,
            Button::Middle => 0x112,
            Button::Unknown => return Ok(()),
        };
        zbus::block_on(self.portal.notify_pointer_button(&self.session, button, state(down), Default::default()))
    }

    fn press(&mut self, sym: u32, with: &[u32]) -> ashpd::Result<()> {
        zbus::block_on(async {
            let key = |sym: u32, down| self.portal.notify_keyboard_keysym(&self.session, sym as i32, state(down), Default::default());
            for held in with {
                key(*held, true).await?;
            }
            key(sym, true).await?;
            key(sym, false).await?;
            for held in with.iter().rev() {
                key(*held, false).await?;
            }
            Ok(())
        })
    }
}

impl Drop for Portal {
    fn drop(&mut self) {
        let _ = zbus::block_on(self.session.close());
    }
}

fn state(down: bool) -> KeyState {
    if down { KeyState::Pressed } else { KeyState::Released }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::message::KEYS;

    #[test]
    fn every_key_the_link_knows_is_one_here() {
        for key in KEYS {
            assert!(key_sym(key).is_some(), "{key}");
        }
        assert_eq!((key_sym("f1"), key_sym("f12"), key_sym("f13")), (Some(0xffbe), Some(0xffc9), None));
        assert_eq!((key_sym("a"), letter_sym('ç'), letter_sym('€')), (Some(0x61), 0xe7, 0x0100_20ac));
    }

    #[test]
    fn letters_are_found_in_the_layout_in_use() {
        // Two keys, two layouts: "a A" and "1 !" in the first, "q Q" and "ç Ç" in the second.
        let keymap = [0x61, 0x41, 0x71, 0x51, 0x31, 0x21, 0xe7, 0xc7];
        let find = |sym: char, group, caps| find(&keymap, 10, 4, letter_sym(sym), group, caps);
        assert_eq!((find('a', 0, false), find('A', 0, false), find('!', 0, false)), (Some((10, false)), Some((10, true)), Some((11, true))));
        assert_eq!((find('a', 0, true), find('A', 0, true), find('1', 0, true)), (Some((10, true)), Some((10, false)), Some((11, false))));
        assert_eq!((find('ç', 0, false), find('Ç', 1, false), find('a', 1, false)), (None, Some((11, true)), None));
    }

    #[test]
    fn small_turns_of_the_wheel_add_up() {
        let mut notches = Notches::default();
        assert_eq!([0.4, 0.4, 0.4, -1.5].map(|dy| notches.turn(0.0, dy).1), [0, 0, 1, -1]);
    }

    /// Needs an X server: run it with `xvfb-run cargo test -p lumen-desktop -- --ignored types_on_x11`, with xdotool
    /// and xterm there to look at what arrived.
    #[test]
    #[ignore]
    fn types_on_x11() {
        std::env::remove_var("WAYLAND_DISPLAY");
        let file = std::env::temp_dir().join(format!("lumen-typed-{}", std::process::id()));
        let mut terminal = std::process::Command::new("xterm").env("LC_ALL", "C.UTF-8").args(["-u8", "-e", "sh", "-c", &format!("cat > {}", file.display())]).spawn().unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let (mut hands, _) = Hands::open(None, false).unwrap();
        hands.move_by(-5000, -5000).unwrap();
        hands.move_by(60, 60).unwrap();
        hands.button(Button::Left, true).unwrap();
        hands.button(Button::Left, false).unwrap();
        let text = "Olá, Maçã! 100% €5 «ñ» (Ω) aAbB_-+=~\n";
        hands.text(text).unwrap();
        hands.text("wrong").unwrap();
        hands.key("u", &["ctrl"]).unwrap();
        hands.key("d", &["ctrl"]).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let typed = std::fs::read_to_string(&file).unwrap();
        let _ = terminal.kill();
        let _ = std::fs::remove_file(&file);
        assert_eq!(typed, text);
        let place = std::process::Command::new("xdotool").arg("getmouselocation").output().unwrap();
        assert!(String::from_utf8_lossy(&place.stdout).starts_with("x:60 y:60"), "{place:?}");

        let screen = hands.screens().unwrap().remove(0);
        hands.turn_to(&screen).unwrap();
        hands.point_at(0.5, 1.0).unwrap();
        let place = std::process::Command::new("xdotool").arg("getmouselocation").output().unwrap();
        let (x, y) = (screen.left + screen.width as i32 / 2, screen.top + screen.height as i32 - 1);
        assert!(String::from_utf8_lossy(&place.stdout).starts_with(&format!("x:{x} y:{y}")), "{place:?} on {screen:?}");
    }
}
