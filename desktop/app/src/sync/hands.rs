//! Moves the pointer and presses keys for a phone, as Windows lets any program do. Windows keeps them away from its own
//! questions and from programs that run as administrator.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lumen_link::message::Button;
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, UIA_ComboBoxControlTypeId, UIA_CustomControlTypeId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_GroupControlTypeId, UIA_IsTextEditPatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId, UIA_PaneControlTypeId, UIA_PROPERTY_ID, UIA_ValueIsReadOnlyPropertyId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE,
    VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_HOME, VK_LEFT, VK_LWIN, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_MENU, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorInfo, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowThreadProcessId, LoadCursorW, CURSORINFO, GUITHREADINFO, IDC_IBEAM,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use super::remote::Input;
use crate::desk::Screen;
use crate::present::capture::Item;
use crate::present::screens;

/// One notch of the wheel, as Windows counts it.
const NOTCH: f32 = 120.0;

#[derive(Default)]
pub struct Hands {
    /// Parts of the smallest turn of the wheel that are left over.
    wheel: (f32, f32),
    /// The screen a phone shows.
    on: Option<Screen>,
    uia: Option<IUIAutomation>,
    uia_tried: bool,
}

impl Hands {
    /// Windows asks no one.
    pub fn open(_token: Option<&str>, _sees: bool) -> Result<(Hands, Option<String>), String> {
        Ok((Hands::default(), None))
    }

    /// This PC's screens, the main one first.
    pub fn screens(&self) -> Result<Vec<Screen>, String> {
        Ok(screens::all())
    }

    /// From now on, pointing at something means on this screen. Warps the cursor to its centre if it sits elsewhere.
    pub fn turn_to(&mut self, screen: &Screen) -> Result<Item, String> {
        self.on = Some(screen.clone());
        let mut pt = POINT::default();
        let on_screen = unsafe { GetCursorPos(&mut pt) }.is_ok() && inside_screen(screen, pt.x, pt.y);
        if !on_screen {
            let _ = self.point_at(0.5, 0.5);
        }
        screens::item(&screen.id).map_err(|error| error.to_string())
    }

    /// Normalized `(0..=1, 0..=1)` cursor coordinates on the active viewed screen, if inside it.
    pub fn cursor_on_screen(&self) -> Option<(f32, f32)> {
        let screen = self.on.as_ref()?;
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() && inside_screen(screen, pt.x, pt.y) {
            Some((
                (pt.x - screen.left) as f32 / screen.width.max(1) as f32,
                (pt.y - screen.top) as f32 / screen.height.max(1) as f32,
            ))
        } else {
            None
        }
    }

    /// Whether the currently focused control accepts text input (for auto-opening the phone keyboard).
    pub fn text_input_focused(&mut self) -> bool {
        let hwnd = unsafe { GetForegroundWindow() };
        if !hwnd.0.is_null() {
            let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
            if thread != 0 {
                let mut gui = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
                if unsafe { GetGUIThreadInfo(thread, &mut gui) }.is_ok() && !gui.hwndCaret.0.is_null() {
                    return true;
                }
            }
        }
        if !self.uia_tried {
            self.uia_tried = true;
            self.uia = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok();
        }
        if let Some(uia) = &self.uia {
            if let Ok(elem) = unsafe { uia.GetFocusedElement() } {
                let kind = unsafe { elem.CurrentControlType() }.ok();
                let readonly = bool_prop(&elem, UIA_ValueIsReadOnlyPropertyId);
                if readonly == Some(true) {
                    return false;
                }
                if kind == Some(UIA_EditControlTypeId) || kind == Some(UIA_ComboBoxControlTypeId) {
                    return true;
                }
                if bool_prop(&elem, UIA_IsTextEditPatternAvailablePropertyId) == Some(true) {
                    return true;
                }
                if bool_prop(&elem, UIA_IsValuePatternAvailablePropertyId) == Some(true) && readonly == Some(false) {
                    return true;
                }
                // Ambiguous containers (browsers, Electron, custom widgets) fall through to the I-beam check.
                let ambiguous = kind.is_none()
                    || kind == Some(UIA_DocumentControlTypeId)
                    || kind == Some(UIA_PaneControlTypeId)
                    || kind == Some(UIA_GroupControlTypeId)
                    || kind == Some(UIA_CustomControlTypeId);
                if !ambiguous {
                    return false;
                }
            }
        }
        let mut info = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
        if unsafe { GetCursorInfo(&mut info) }.is_ok() {
            if let Ok(ibeam) = unsafe { LoadCursorW(None, IDC_IBEAM) } {
                return info.hCursor == ibeam;
            }
        }
        false
    }
}

struct ProbeState {
    due: Option<Instant>,
    stop: bool,
}

/// Runs UI Automation focus checks off the input thread so slow apps never stall pointer or key events.
pub struct FocusProbe(Arc<(Mutex<ProbeState>, Condvar)>);

impl FocusProbe {
    pub fn new(on_focused: impl Fn() + Send + 'static) -> FocusProbe {
        let shared = Arc::new((Mutex::new(ProbeState { due: None, stop: false }), Condvar::new()));
        let worker = Arc::clone(&shared);
        let _ = std::thread::Builder::new().name("lumen-focus-probe".into()).spawn(move || {
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut hands = Hands::default();
            loop {
                let mut state = worker.0.lock().unwrap();
                let wait = loop {
                    if state.stop {
                        if com.is_ok() {
                            unsafe { CoUninitialize() };
                        }
                        return;
                    }
                    match state.due {
                        None => state = worker.1.wait(state).unwrap(),
                        Some(at) => {
                            let now = Instant::now();
                            if now >= at {
                                state.due = None;
                                break None;
                            }
                            break Some(at - now);
                        }
                    }
                };
                if let Some(duration) = wait {
                    let _ = worker.1.wait_timeout(state, duration);
                    continue;
                }
                drop(state);
                if hands.text_input_focused() {
                    on_focused();
                }
            }
        });
        FocusProbe(shared)
    }

    pub fn schedule(&self, delay: Duration) {
        let mut state = self.0 .0.lock().unwrap();
        state.due = Some(Instant::now() + delay);
        self.0 .1.notify_one();
    }
}

impl Drop for FocusProbe {
    fn drop(&mut self) {
        let mut state = self.0 .0.lock().unwrap();
        state.stop = true;
        self.0 .1.notify_one();
    }
}

fn inside_screen(screen: &Screen, x: i32, y: i32) -> bool {
    x >= screen.left && x < screen.left + screen.width as i32 && y >= screen.top && y < screen.top + screen.height as i32
}

fn clamp_to_screen(screen: &Screen, x: i32, y: i32) -> (i32, i32) {
    (
        x.clamp(screen.left, screen.left + screen.width.max(1) as i32 - 1),
        y.clamp(screen.top, screen.top + screen.height.max(1) as i32 - 1),
    )
}

fn bool_prop(elem: &IUIAutomationElement, id: UIA_PROPERTY_ID) -> Option<bool> {
    let val = unsafe { elem.GetCurrentPropertyValue(id) }.ok()?;
    bool::try_from(&val).ok()
}

fn send_abs(x: i32, y: i32) -> Result<(), String> {
    let size = |metric| unsafe { GetSystemMetrics(metric) };
    let (left, top) = (size(SM_XVIRTUALSCREEN), size(SM_YVIRTUALSCREEN));
    let (width, height) = (size(SM_CXVIRTUALSCREEN), size(SM_CYVIRTUALSCREEN));
    let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    send(&[mouse(flags, of_65536(x - left, width), of_65536(y - top, height), 0)])
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, ..Default::default() } } }
}

fn key(key: VIRTUAL_KEY, down: bool) -> INPUT {
    let mut flags = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
    // The keys that stand twice on a keyboard: these are the ones beside the letters, not those among the numbers.
    if [VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_DELETE, VK_LWIN].contains(&key) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() } } }
}

fn letter(unit: u16, down: bool) -> INPUT {
    let flags = if down { KEYEVENTF_UNICODE } else { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wScan: unit, dwFlags: flags, ..Default::default() } } }
}

/// Windows takes none of it while a program run as administrator is in front, or during one of its own questions. That
/// passes by itself, so it is no reason to stop.
fn send(input: &[INPUT]) -> Result<(), String> {
    if unsafe { SendInput(input, std::mem::size_of::<INPUT>() as i32) } == 0 {
        log::debug!("Windows did not take that: {}", windows::core::Error::from_thread());
    }
    Ok(())
}

/// Windows counts places on all screens together from 0 to 65535. The middle of the point, so that rounding never lands
/// on the one beside it.
fn of_65536(point: i32, all: i32) -> i32 {
    ((i64::from(point) * 65536 + 32768) / i64::from(all.max(1))).clamp(0, 65535) as i32
}

fn virtual_key(name: &str) -> Option<VIRTUAL_KEY> {
    if let ([letter], true) = (name.as_bytes(), name.len() == 1) {
        // Letters and digits are their own numbers, in capitals.
        return letter.is_ascii_alphanumeric().then(|| VIRTUAL_KEY(u16::from(letter.to_ascii_uppercase())));
    }
    if let Some(number) = name.strip_prefix('f').and_then(|number| number.parse::<u16>().ok()) {
        return (1..=12).contains(&number).then(|| VIRTUAL_KEY(VK_F1.0 + number - 1));
    }
    Some(match name {
        "enter" => VK_RETURN,
        "backspace" => VK_BACK,
        "delete" => VK_DELETE,
        "tab" => VK_TAB,
        "escape" => VK_ESCAPE,
        "space" => VK_SPACE,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "home" => VK_HOME,
        "end" => VK_END,
        "page-up" => VK_PRIOR,
        "page-down" => VK_NEXT,
        "super" => VK_LWIN,
        "ctrl" => VK_CONTROL,
        "alt" => VK_MENU,
        "shift" => VK_SHIFT,
        "volume-up" => VK_VOLUME_UP,
        "volume-down" => VK_VOLUME_DOWN,
        "mute" => VK_VOLUME_MUTE,
        "play-pause" => VK_MEDIA_PLAY_PAUSE,
        "next" => VK_MEDIA_NEXT_TRACK,
        "previous" => VK_MEDIA_PREV_TRACK,
        _ => return None,
    })
}

impl Input for Hands {
    fn move_by(&mut self, dx: i32, dy: i32) -> Result<(), String> {
        if let Some(screen) = &self.on {
            // Absolute virtual-desk moves bypass Windows pointer acceleration and keep the cursor on the viewed screen.
            let mut pt = POINT::default();
            let (sx, sy) = if unsafe { GetCursorPos(&mut pt) }.is_ok() && inside_screen(screen, pt.x, pt.y) {
                (pt.x, pt.y)
            } else {
                screen.point(0.5, 0.5)
            };
            let (nx, ny) = clamp_to_screen(screen, sx.saturating_add(dx), sy.saturating_add(dy));
            return send_abs(nx, ny);
        }
        send(&[mouse(MOUSEEVENTF_MOVE, dx, dy, 0)])
    }

    fn point_at(&mut self, x: f32, y: f32) -> Result<(), String> {
        let Some(screen) = &self.on else { return Ok(()) };
        let (x, y) = screen.point(x, y);
        send_abs(x, y)
    }

    fn scroll(&mut self, dx: f32, dy: f32) -> Result<(), String> {
        let (x, y) = (self.wheel.0 + dx * NOTCH, self.wheel.1 - dy * NOTCH);
        self.wheel = (x.fract(), y.fract());
        let turns = [(MOUSEEVENTF_HWHEEL, x.trunc() as i32), (MOUSEEVENTF_WHEEL, y.trunc() as i32)];
        let turns: Vec<INPUT> = turns.into_iter().filter(|(_, turn)| *turn != 0).map(|(wheel, turn)| mouse(wheel, 0, 0, turn)).collect();
        if turns.is_empty() { Ok(()) } else { send(&turns) }
    }

    fn button(&mut self, button: Button, down: bool) -> Result<(), String> {
        let flags = match (button, down) {
            (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (Button::Left, false) => MOUSEEVENTF_LEFTUP,
            (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
            (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
            (Button::Unknown, _) => return Ok(()),
        };
        send(&[mouse(flags, 0, 0, 0)])
    }

    fn text(&mut self, text: &str) -> Result<(), String> {
        let mut input = Vec::new();
        for letter_typed in text.chars() {
            match letter_typed {
                '\n' => input.extend([key(VK_RETURN, true), key(VK_RETURN, false)]),
                '\t' => input.extend([key(VK_TAB, true), key(VK_TAB, false)]),
                other => {
                    for unit in other.encode_utf16(&mut [0; 2]) {
                        input.extend([letter(*unit, true), letter(*unit, false)]);
                    }
                }
            }
        }
        send(&input)
    }

    fn key(&mut self, name: &str, with: &[&str]) -> Result<(), String> {
        let Some(pressed) = virtual_key(name) else { return Ok(()) };
        let held: Vec<VIRTUAL_KEY> = with.iter().filter_map(|name| virtual_key(name)).collect();
        let mut input: Vec<INPUT> = held.iter().map(|held| key(*held, true)).collect();
        input.extend([key(pressed, true), key(pressed, false)]);
        input.extend(held.iter().rev().map(|held| key(*held, false)));
        send(&input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::message::KEYS;

    #[test]
    fn a_place_is_the_point_it_was() {
        for all in [1, 1366, 1920, 3840, 7680] {
            for point in [0, all / 3, all / 2, all - 1] {
                // How Windows turns it back into points.
                assert_eq!(i64::from(of_65536(point, all)) * i64::from(all) / 65536, i64::from(point), "{point} of {all}");
            }
        }
    }

    #[test]
    fn every_key_the_link_knows_is_one_here() {
        for name in KEYS {
            assert!(virtual_key(name).is_some(), "{name}");
        }
        assert_eq!((virtual_key("a"), virtual_key("f12"), virtual_key("f13")), (Some(VIRTUAL_KEY(0x41)), Some(VIRTUAL_KEY(0x7b)), None));
    }

    #[test]
    fn screen_bounds_and_clamping_stay_inside() {
        let screen = Screen { id: "2".into(), left: -1920, top: 0, width: 1920, height: 1080, main: false };
        assert!(inside_screen(&screen, -1920, 0));
        assert!(inside_screen(&screen, -1, 1079));
        assert!(!inside_screen(&screen, 0, 500));
        assert!(!inside_screen(&screen, -100, -1));
        assert_eq!(clamp_to_screen(&screen, 100, 2000), (-1, 1079));
        assert_eq!(clamp_to_screen(&screen, -5000, -50), (-1920, 0));
    }
}
