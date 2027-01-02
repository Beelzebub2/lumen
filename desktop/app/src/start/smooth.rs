//! Where the Start of Smooth is while it is open. Smooth (<https://github.com/fursonek/smooth>) stands in for the
//! taskbar and has a Start of its own, so the one of Windows, with Lumen's panel in it, never opens. It takes no panels
//! from other programs. But it tells screen readers what is open and where, and that is all Lumen needs to show its
//! panel next to it, in a window of its own ([`super::beside`]). Nothing of Smooth's is changed, and nothing is pressed.
//!
//! Smooth's window gets the keyboard when its Start opens, and Windows tells everybody which window has it. Until then
//! this waits. While that window has the keyboard, Windows also tells when it changes its size, and after each of these
//! Smooth is asked what is open.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use lumen_kit::system::Area;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement, SetWinEventHook, TreeScope_Children, UIA_BoundingRectanglePropertyId,
    UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_NamePropertyId, UnhookWinEvent, HWINEVENTHOOK,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, KillTimer, PeekMessageW, PostThreadMessageW, SetTimer,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, MSG, OBJID_WINDOW, PM_NOREMOVE, WINEVENT_OUTOFCONTEXT, WM_APP, WM_QUIT, WM_TIMER,
};

/// The class of the windows that Smooth is used through.
const CLASS: &str = "SmoothShell";
/// Another window got the keyboard.
const LOOK: u32 = WM_APP + 1;
/// Smooth says what is open a moment after its window changed, so it is asked this often for a while.
const OFTEN: Duration = Duration::from_millis(30);
const WHILE: Duration = Duration::from_millis(900);
/// How often it is asked after that, as long as its Start stays open.
const SELDOM: Duration = Duration::from_millis(150);

/// What Smooth calls its Start in the languages it has, as of version 0.7.2.
const START: [&str; 25] = [
    "Start", "Aloitus", "Başlat", "Démarrer", "Inici", "Iniciar", "Inicio", "Mulai", "Pradėti", "Sākt", "Začetek", "Štart", "Έναρξη", "Бастау", "Пуск", "Старт",
    "ابدأ", "استارت", "स्टार्ट", "স্টার্ট", "เมนูเริ่ม", "スタート", "开始", "開始", "시작",
];

/// Tells where Smooth's Start is for as long as this is kept.
pub struct Watch {
    thread: u32,
}

impl Watch {
    /// Calls `tell` with the place of Smooth's Start when it opens or changes, and with `None` when it has closed.
    pub fn new(tell: impl Fn(Option<Area>) + Send + 'static) -> Option<Watch> {
        let (ready, started) = mpsc::channel();
        let watch = move || {
            let mut message = MSG::default();
            unsafe {
                // Messages can only be sent to a thread that has asked for one.
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                let _ = ready.send(GetCurrentThreadId());
                let com = CoInitializeEx(None, COINIT_MULTITHREADED);
                if let Err(error) = watch(&tell) {
                    log::warn!("Cannot tell when the Start of Smooth opens: {error}");
                }
                if com.is_ok() {
                    CoUninitialize();
                }
            }
        };
        std::thread::Builder::new().name("smooth-start".into()).spawn(watch).ok()?;
        Some(Watch { thread: started.recv().ok()? })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // It may be waiting for an answer of Smooth's, so nobody waits for it.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

/// A window came to the front, or Smooth's has another size.
unsafe extern "system" fn changed(_: HWINEVENTHOOK, _: u32, _: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 {
        let _ = PostThreadMessageW(GetCurrentThreadId(), LOOK, WPARAM(0), LPARAM(0));
    }
}

/// Has Windows tell this thread about such events, in one program or in all.
struct Hook(HWINEVENTHOOK);

impl Hook {
    fn new(event: u32, process: u32) -> windows::core::Result<Hook> {
        let hook = unsafe { SetWinEventHook(event, event, None, Some(changed), process, 0, WINEVENT_OUTOFCONTEXT) };
        if hook.is_invalid() { Err(windows::core::Error::from_thread()) } else { Ok(Hook(hook)) }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWinEvent(self.0) };
    }
}

unsafe fn watch(tell: &impl Fn(Option<Area>)) -> windows::core::Result<()> {
    let eyes = Eyes::new()?;
    let _front = Hook::new(EVENT_SYSTEM_FOREGROUND, 0)?;
    // Only while Smooth has the keyboard, with its process.
    let mut size: Option<(u32, Hook)> = None;
    let (mut told, mut until, mut timer) = (None, Instant::now(), 0);
    let mut message = MSG::default();
    let _ = PostThreadMessageW(GetCurrentThreadId(), LOOK, WPARAM(0), LPARAM(0));
    while GetMessageW(&mut message, None, 0, 0).0 > 0 {
        if message.message != LOOK && message.message != WM_TIMER {
            DispatchMessageW(&message);
            continue;
        }
        if timer != 0 {
            let _ = KillTimer(None, timer);
            timer = 0;
        }
        let Some(window) = smooth_in_front() else {
            size = None;
            if told.take().is_some() {
                tell(None);
            }
            continue;
        };
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        if size.as_ref().is_none_or(|(of, _)| *of != process) {
            // Windows refuses for a program that is just closing. This goes on without, and tries again at the next look.
            size = Hook::new(EVENT_OBJECT_LOCATIONCHANGE, process).ok().map(|hook| (process, hook));
        }
        let found = eyes.start(window);
        if message.message == LOOK || found != told {
            until = Instant::now() + WHILE;
        }
        if found != told {
            told = found;
            tell(found);
        }
        let again = if Instant::now() < until { Some(OFTEN) } else { told.map(|_| SELDOM) };
        if let Some(again) = again {
            timer = SetTimer(None, 0, again.as_millis() as u32, None);
        }
    }
    if told.is_some() {
        tell(None);
    }
    Ok(())
}

/// The window that has the keyboard, if it is Smooth's.
fn smooth_in_front() -> Option<HWND> {
    let window = unsafe { GetForegroundWindow() };
    let mut name = [0; 32];
    let length = unsafe { GetClassNameW(window, &mut name) };
    (String::from_utf16_lossy(&name[..length.max(0) as usize]) == CLASS).then_some(window)
}

/// Looks at windows the way a screen reader does.
struct Eyes {
    automation: IUIAutomation,
    /// What to read of each thing in one go, as every question waits for Smooth.
    read: IUIAutomationCacheRequest,
}

impl Eyes {
    fn new() -> windows::core::Result<Eyes> {
        unsafe {
            let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let read = automation.CreateCacheRequest()?;
            for property in [UIA_NamePropertyId, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId] {
                read.AddProperty(property)?;
            }
            Ok(Eyes { automation, read })
        }
    }

    /// Where Start is in this window of Smooth's, if it is open there.
    fn start(&self, window: HWND) -> Option<Area> {
        self.find(window).unwrap_or_else(|error| {
            // Smooth may be closing, or about to open something.
            log::debug!("Smooth did not say what is open: {error}");
            None
        })
    }

    fn find(&self, window: HWND) -> windows::core::Result<Option<Area>> {
        unsafe {
            let all = self.automation.CreateTrueCondition()?;
            let parts = self.automation.ElementFromHandle(window)?.FindAllBuildCache(TreeScope_Children, &all, &self.read)?;
            for index in 0..parts.Length()? {
                let part = parts.GetElement(index)?;
                if !is_start(&part.CachedName()?.to_string()) || !self.begins_with_field(&part)? {
                    continue;
                }
                let at = part.CachedBoundingRectangle()?;
                return Ok(Some(Area { left: at.left, top: at.top, right: at.right, bottom: at.bottom }));
            }
            Ok(None)
        }
    }

    /// Start begins with its search field. In some languages Smooth's home panel has the same name, but not that.
    unsafe fn begins_with_field(&self, part: &IUIAutomationElement) -> windows::core::Result<bool> {
        let first = self.automation.RawViewWalker()?.GetFirstChildElementBuildCache(part, &self.read)?;
        Ok(first.CachedControlType()? == UIA_EditControlTypeId)
    }
}

fn is_start(name: &str) -> bool {
    START.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_start_by_its_name_in_every_language() {
        for name in ["Start", "Iniciar", "Démarrer", "スタート", "시작"] {
            assert!(is_start(name), "{name}");
        }
        for other in ["", "Pill", "Home", "Clipboard", "Quick settings", "Apps", "start"] {
            assert!(!is_start(other), "{other}");
        }
    }

    #[test]
    fn stops_when_it_is_dropped() {
        // The sender goes with the thread.
        let (kept, gone) = mpsc::channel::<()>();
        let watch = Watch::new(move |_| drop(kept.clone())).unwrap();
        assert_eq!(gone.recv_timeout(Duration::from_millis(200)), Err(mpsc::RecvTimeoutError::Timeout));
        drop(watch);
        assert_eq!(gone.recv_timeout(Duration::from_secs(5)), Err(mpsc::RecvTimeoutError::Disconnected));
    }
}
