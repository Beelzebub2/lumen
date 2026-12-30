//! The PC's screen as `remote/ScreenActivity` shows it: Java opens and closes it, gives it a surface and tells of the
//! fingers; what it hears back is `Bridge.deskChanged`, after which it reads `deskState`, and `Bridge.deskSized`. One PC at
//! a time.

use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use jni::objects::{JClass, JObject, JString, JValue};
use jni::JNIEnv;
use lumen_link::message::Remote;
use lumen_link::Message;
use ndk::native_window::NativeWindow;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

use super::{look, Ask, News, Screen, Where};
use crate::core::{self, Core, Out};
use crate::decoder::Decoder;
use crate::jvm;

struct Desk {
    pc: String,
    session: u64,
    said: UnboundedSender<Value>,
    asks: UnboundedSender<Ask>,
    decoder: Option<Decoder>,
    state: State,
}

/// What the activity shows around the picture.
#[derive(Clone, Default, Serialize)]
struct State {
    /// `connecting`, `waiting` while the PC may ask the person there, `live`, or `over`.
    state: &'static str,
    /// Why it is over, in the PC's word or this phone's: see `look`.
    why: String,
    screens: Vec<Screen>,
    /// The screen that shows.
    screen: String,
    /// Normalized `[x, y]` cursor position reported when switching to a screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<[f32; 2]>,
}

static DESK: Mutex<Option<Desk>> = Mutex::new(None);
/// Tells sessions apart, on both sides: what is late for one must not reach the next.
static SESSIONS: AtomicU64 = AtomicU64::new(1);

/// The PC said something about its screen.
pub fn hear(pc: &str, data: Value) {
    let desk = DESK.lock().unwrap();
    if let Some(desk) = desk.as_ref().filter(|desk| desk.pc == pc && data["session"] == desk.session) {
        let _ = desk.said.send(data);
    }
}

fn open(core: &'static Core, pc: String, screen: Option<String>) {
    close();
    let linked = core.state().linked.into_iter().find(|linked| linked.pc == pc && linked.screen);
    let session = SESSIONS.fetch_add(1, Ordering::Relaxed);
    let ((said, hears), (asks, asked)) = (unbounded_channel(), unbounded_channel());
    let state = State { state: if linked.is_some() { "connecting" } else { "over" }, why: "lost".into(), ..State::default() };
    *DESK.lock().unwrap() = Some(Desk { pc: pc.clone(), session, said, asks, decoder: None, state });
    let Some(linked) = linked else { return changed() };
    let place = match linked.door {
        Some((relay, door)) => Where::Away(relay, door),
        None => Where::Here(core.addresses().into_iter().map(IpAddr::V4).collect()),
    };
    let pc_for_stands = pc.clone();
    core.runtime.spawn(async move {
        let say = |mut data: Value| {
            data["session"] = json!(session);
            let _ = core.link_out.send(Out { to: Some(pc.clone()), ..Out::new(Message::Desktop { data }) });
        };
        // Follow the PC's screen capability rather than a single ephemeral WebSocket link ID.
        let stands = || core.state().linked.iter().any(|linked| linked.pc == pc_for_stands && linked.screen);
        let why = look(place, screen, say, hears, asked, stands, |news| tell(session, news)).await;
        log::info!("The PC's screen closed: {why}");
        change(session, |state| if state.state != "over" { (state.state, state.why) = ("over", why) });
    });
}

/// Closes the PC's screen, if one is open. Returns once nothing draws any more.
fn close() {
    let desk = DESK.lock().unwrap().take();
    drop(desk);
}

/// Notes something about the session, if it is still the one that is open.
fn change(session: u64, note: impl FnOnce(&mut State)) {
    let mut desk = DESK.lock().unwrap();
    let Some(desk_now) = desk.as_mut().filter(|desk| desk.session == session) else { return };
    note(&mut desk_now.state);
    drop(desk);
    changed();
}

/// Ends the session from this side, for this reason.
fn give_up(session: u64, why: &str) {
    if let Some(desk) = DESK.lock().unwrap().as_mut().filter(|desk| desk.session == session) {
        // Nobody is at the other end of these, which ends `look`.
        (desk.said, desk.asks) = (unbounded_channel().0, unbounded_channel().0);
    }
    change(session, |state| (state.state, state.why) = ("over", why.into()));
}

fn changed() {
    jvm::call("deskChanged", "()V", &[]);
}

fn tell(session: u64, news: News) {
    match news {
        News::Waits => change(session, |state| state.state = "waiting"),
        News::Welcome(screens) => change(session, |state| (state.state, state.screens) = ("connecting", screens)),
        News::Shows(screen, cursor) => change(session, |state| (state.screen, state.cursor) = (screen, cursor)),
        News::Live => change(session, |state| state.state = "live"),
        News::Picture(data, whole) => picture(session, data, whole),
        News::Keyboard(show) => {
            jvm::call("deskKeyboard", "(Z)V", &[JValue::Bool(show.into())]);
        }
    }
}

fn picture(session: u64, data: Arc<[u8]>, whole: bool) {
    let desk = DESK.lock().unwrap();
    let Some(desk) = desk.as_ref().filter(|desk| desk.session == session) else { return };
    let Some(decoder) = &desk.decoder else { return };
    decoder.picture(data, whole);
    if decoder.wants_keyframe() {
        let _ = desk.asks.send(Ask::Keyframe);
    }
}

fn ask(ask: Ask) {
    if let Some(desk) = DESK.lock().unwrap().as_ref() {
        let _ = desk.asks.send(ask);
    }
}

fn string(env: &mut JNIEnv, text: &JString) -> String {
    env.get_string(text).map(String::from).unwrap_or_default()
}

/// Opens a linked PC's screen: this one of them, or its main one when it is empty.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskOpen(mut env: JNIEnv, _class: JClass, pc: JString, screen: JString) {
    let (pc, screen) = (string(&mut env, &pc), string(&mut env, &screen));
    if let Some(core) = core::get() {
        open(core, pc, Some(screen).filter(|screen| !screen.is_empty()));
    }
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskClose(_env: JNIEnv, _class: JClass) {
    close();
}

/// The activity's surface is there to draw on, or about to go: then this returns once nothing uses it.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskSurface(env: JNIEnv, _class: JClass, surface: JObject) {
    let window = if surface.is_null() {
        None
    } else {
        // SAFETY: env and surface are the valid ones Java passed to this call.
        unsafe { NativeWindow::from_surface(env.get_raw() as _, surface.as_raw() as _) }
    };
    // Without the lock: a decoder that just failed takes it to say so, and this waits for its thread.
    let before = DESK.lock().unwrap().as_mut().and_then(|desk| desk.decoder.take());
    drop(before);
    let mut desk = DESK.lock().unwrap();
    let Some(desk) = desk.as_mut() else { return };
    let session = desk.session;
    let failed = move || give_up(session, "decoder");
    let sized = |width, height| {
        jvm::call("deskSized", "(II)V", &[JValue::Int(width), JValue::Int(height)]);
    };
    desk.decoder = window.and_then(|window| Decoder::start(window, sized, failed));
    // It starts from a whole picture, which the PC may have sent before.
    let _ = desk.asks.send(Ask::Keyframe);
}

/// The finger is here on the PC's screen: 0 to 1 from its left and from its top. Apart from the rest, as there is so much
/// of it.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskPoint(_env: JNIEnv, _class: JClass, x: f32, y: f32) {
    ask(Ask::Touch(Remote::At { x, y }));
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskMove(_env: JNIEnv, _class: JClass, dx: f32, dy: f32) {
    ask(Ask::Touch(Remote::Move { dx, dy }));
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskScroll(_env: JNIEnv, _class: JClass, dx: f32, dy: f32) {
    ask(Ask::Touch(Remote::Scroll { dx, dy }));
}

/// A key, a button or text for the PC, as the link writes it.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskDo(mut env: JNIEnv, _class: JClass, json: JString) {
    if let Ok(Message::Remote(what)) = serde_json::from_str(&string(&mut env, &json)) {
        ask(Ask::Touch(what));
    }
}

/// Shows another of the PC's screens.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskShow(mut env: JNIEnv, _class: JClass, screen: JString) {
    ask(Ask::Show(string(&mut env, &screen)));
}

/// How it goes, in JSON: see `State`. Null when none is open.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_deskState<'a>(env: JNIEnv<'a>, _class: JClass<'a>) -> JString<'a> {
    let state = DESK.lock().unwrap().as_ref().map(|desk| desk.state.clone());
    state.and_then(|state| env.new_string(json!(state).to_string()).ok()).unwrap_or_default()
}
