//! What of this phone a linked PC may see and change over its data connection: files, photos, folders and texts.
//! Android's side of it is in `PhoneFiles` and `PhoneTexts`; each question checks the settings first.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jni::objects::{JByteArray, JClass, JIntArray, JLongArray, JObjectArray, JString, JValue};
use jni::sys::jint;
use jni::JNIEnv;
use lumen_link::data::{Conversation, Entry, Person, Photo, Place, Text, What, Why};
use lumen_link::message::{page, Call, CallState, Media, Offered, Remote};
use lumen_link::Message;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::core::{self, Core, Out};
use crate::data::{Failure, Going, Incoming, Opened, Phone, Result};
use crate::folders::Folders;
use crate::jvm;
use crate::server::Socket;
use crate::store::Settings;
use crate::touch;

/// How long a file sent to a PC can be fetched.
const OFFERED_FOR: Duration = Duration::from_secs(2 * 60 * 60);

struct Ready {
    name: String,
    size: Option<u64>,
    file: File,
    at: Instant,
    /// The saved PC it is for; any for `None`.
    pc: Option<String>,
}

/// Files the person sent to a PC, open, until it fetched them.
static READY: Mutex<Option<HashMap<String, Ready>>> = Mutex::new(None);

/// A PC's data connection.
pub async fn serve(mut ws: Socket, remote: SocketAddr, core: &'static Core) {
    let settings = core.store.get();
    if settings.link {
        let key_for = |pc: &str| settings.pcs.iter().find(|saved| saved.id == pc).and_then(|saved| saved.link_key());
        if let Some((pc, session)) = crate::data::admit(&mut ws, &settings.id, key_for).await {
            let name = settings.pcs.iter().find(|saved| saved.id == pc).map_or_else(|| "A PC".into(), |saved| saved.name.clone());
            let phone: Arc<dyn Phone> = Arc::new(Android { core, pc: pc.clone() });
            let mut changes = core.watch_settings();
            // Link turned off, or this PC forgotten: whatever is on its way stops.
            let revoked = async {
                loop {
                    let settings = core.store.get();
                    if !settings.link || !settings.pcs.iter().any(|saved| saved.id == pc) || changes.changed().await.is_err() {
                        return;
                    }
                }
            };
            tokio::select! {
                result = crate::data::serve(&mut ws, session, phone, &name) => if let Err(error) = result {
                    log::info!("The data connection of {name} ended: {error}");
                },
                _ = revoked => log::info!("The data connection of {name} is no longer allowed"),
            }
        } else {
            log::info!("Data connection from {} refused", remote.ip());
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), ws.close(None)).await;
}

/// Looks out for calls, texts and players, or no longer, as the settings say.
pub fn watch(settings: &Settings) {
    let on = |on: bool| JValue::Bool((settings.link && !settings.pcs.is_empty() && on) as u8);
    jvm::call("watch", "(ZZZ)V", &[on(settings.media), on(settings.texts), on(settings.calls)]);
}

struct Android {
    core: &'static Core,
    /// The saved PC that asks.
    pc: String,
}

/// What Android answers, in JSON: what was asked for, or why not.
#[derive(Deserialize)]
#[serde(untagged)]
enum Said<T> {
    No {
        why: Why,
        #[serde(default)]
        detail: String,
    },
    Yes(T),
}

/// Asks a method of Bridge that takes texts and answers in JSON.
fn ask<T: DeserializeOwned>(method: &str, texts: &[&str]) -> Result<T> {
    let answer = jvm::ask(method, texts).ok_or(Failure::new(Why::Failed))?;
    match serde_json::from_str(&answer) {
        Ok(Said::Yes(answer)) => Ok(answer),
        Ok(Said::No { why, detail }) => Err(Failure { why, detail }),
        Err(error) => Err(Failure { why: Why::Failed, detail: error.to_string() }),
    }
}

/// The JPEG that a method of Bridge makes of the picture `id`, to fit in a square of `side` pixels.
fn small(method: &str, id: &str, side: u32) -> Result<Opened> {
    let side = side.clamp(32, 2048) as jint;
    let picture = jvm::with_env(|env| {
        let class = jvm::bridge(env)?;
        let id = env.new_string(id)?;
        let picture = env.call_static_method(class, method, "(Ljava/lang/String;I)[B", &[JValue::Object(&id), JValue::Int(side)])?.l()?;
        if picture.is_null() {
            return Ok(None);
        }
        env.convert_byte_array(JByteArray::from(picture)).map(Some)
    });
    let picture = picture.flatten().ok_or(Failure::new(Why::Gone))?;
    let size = Some(picture.len() as u64);
    Ok(Opened { name: format!("{id}.jpg"), size, modified: None, file: Box::new(std::io::Cursor::new(picture)), shown: false })
}

#[derive(Deserialize)]
struct Photos {
    photos: Vec<Photo>,
    more: bool,
}

#[derive(Deserialize)]
struct Texts {
    texts: Vec<Text>,
    more: bool,
}

#[derive(Deserialize)]
struct Done {}

/// A file Android opened for Lumen.
#[derive(Deserialize)]
struct Fd {
    fd: i32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    modified: Option<u64>,
    /// Where it is, for Android.
    #[serde(default)]
    uri: String,
}

impl Fd {
    /// The file. Java gave its descriptor away, so it is closed here.
    fn file(&self) -> File {
        unsafe { File::from_raw_fd(self.fd) }
    }
}

#[derive(Serialize)]
struct NewDownload<'a> {
    name: &'a str,
    folder: &'a str,
    size: u64,
}

/// A file on its way into the phone's downloads. Other apps see it once it is kept.
struct Download {
    uri: String,
    file: Option<File>,
    modified: Option<u64>,
}

impl Write for Download {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Incoming for Download {
    fn keep(mut self: Box<Self>) -> Result<String> {
        let file = self.file.take().ok_or(Failure::new(Why::Failed))?;
        if let Some(modified) = self.modified {
            // Only some phones let an app say this.
            let _ = file.set_modified(std::time::UNIX_EPOCH + Duration::from_millis(modified));
        }
        file.sync_all()?;
        drop(file);
        #[derive(Deserialize)]
        struct Kept {
            name: String,
        }
        let kept: Kept = ask("keepDownload", &[&self.uri])?;
        self.uri.clear();
        Ok(kept.name)
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        if !self.uri.is_empty() {
            self.file = None;
            jvm::tell("dropDownload", &[&self.uri]);
        }
    }
}

impl Android {
    /// Whether the person lets linked PCs do this, now.
    fn allowed(&self, on: impl FnOnce(&Settings) -> bool) -> Result<()> {
        if on(&self.core.store.get()) { Ok(()) } else { Err(Failure::new(Why::Off)) }
    }

    fn folders(&self) -> Result<Folders> {
        self.allowed(|settings| settings.storage)?;
        #[derive(Deserialize)]
        struct Places {
            places: Vec<(String, PathBuf)>,
        }
        let Places { places } = ask("storagePlaces", &[])?;
        Ok(Folders { places })
    }
}

impl Phone for Android {
    fn photos(&self, before: Option<&str>, count: u32) -> Result<(Vec<Photo>, bool)> {
        self.allowed(|settings| settings.photos)?;
        let Photos { photos, more } = ask("photos", &[before.unwrap_or_default(), &count.to_string()])?;
        Ok((photos, more))
    }

    fn folder(&self, path: &str) -> Result<(Vec<Entry>, bool)> {
        self.folders()?.list(path)
    }

    fn open(&self, what: &What) -> Result<Opened> {
        match what {
            What::Offered { id } => {
                let mut ready = READY.lock().unwrap();
                let file = ready.as_mut().and_then(|ready| ready.get_mut(id)).filter(|file| file.at.elapsed() < OFFERED_FOR && file.pc.as_ref().is_none_or(|pc| *pc == self.pc));
                let file = file.ok_or(Failure::new(Why::Gone))?;
                // From the start again, for a PC that asks twice. What can't go back, such as a pipe, is read once.
                let mut again = file.file.try_clone()?;
                let _ = again.seek(SeekFrom::Start(0));
                Ok(Opened { name: file.name.clone(), size: file.size, modified: None, file: Box::new(again), shown: true })
            }
            What::Photo { id } => {
                self.allowed(|settings| settings.photos)?;
                let opened: Fd = ask("openPhoto", &[id])?;
                Ok(Opened { file: Box::new(opened.file()), name: opened.name, size: opened.size, modified: opened.modified, shown: false })
            }
            What::Thumbnail { id, side } => {
                self.allowed(|settings| settings.photos)?;
                small("thumbnail", id, *side)
            }
            What::Wallpaper { id, side } => {
                self.allowed(|settings| settings.wallpaper)?;
                small("wallpaper", &id.to_string(), *side)
            }
            What::Path { path } => Ok(Opened { shown: false, ..self.folders()?.open(path)? }),
            What::Unknown => Err(Failure::new(Why::Failed)),
        }
    }

    fn create(&self, name: &str, size: u64, to: &Place, modified: Option<u64>) -> Result<Box<dyn Incoming>> {
        match to {
            Place::Downloads { folder } => {
                self.allowed(|settings| settings.files)?;
                let (name, folder) = (lumen_link::data::safe_name(name), lumen_link::data::safe_folder(folder));
                let about = serde_json::to_string(&NewDownload { name: &name, folder: &folder, size }).map_err(std::io::Error::from)?;
                let opened: Fd = ask("newDownload", &[&about])?;
                Ok(Box::new(Download { file: Some(opened.file()), uri: opened.uri, modified }))
            }
            Place::Path { path } => {
                let folders = self.folders()?;
                let room = jvm::ask("roomIn", &[path]).and_then(|room| room.parse::<u64>().ok());
                if room.is_some_and(|room| room < size) {
                    return Err(Failure::new(Why::Full));
                }
                Ok(Box::new(folders.create(path, name, modified)?))
            }
            Place::Unknown => Err(Failure::new(Why::Failed)),
        }
    }

    fn conversations(&self, count: u32) -> Result<Vec<Conversation>> {
        self.allowed(|settings| settings.texts)?;
        #[derive(Deserialize)]
        struct Conversations {
            conversations: Vec<Conversation>,
        }
        let answer: Conversations = ask("conversations", &[&count.to_string()])?;
        Ok(answer.conversations)
    }

    fn texts(&self, conversation: &str, before: Option<u64>, count: u32) -> Result<(Vec<Text>, bool)> {
        self.allowed(|settings| settings.texts)?;
        let before = before.map(|before| before.to_string()).unwrap_or_default();
        let Texts { texts, more } = ask("texts", &[conversation, &before, &count.to_string()])?;
        Ok((texts, more))
    }

    fn send_text(&self, to: &str, text: &str) -> Result<()> {
        self.allowed(|settings| settings.texts)?;
        let to = touch::callable(to).ok_or(Failure { why: Why::Failed, detail: "that is no phone number".into() })?;
        if text.trim().is_empty() || text.len() > 8 * 1024 {
            return Err(Failure { why: Why::Failed, detail: "the text is empty or too long".into() });
        }
        ask::<Done>("sendText", &[&to, text]).map(|_| ())
    }

    fn people(&self, search: &str) -> Result<Vec<Person>> {
        self.allowed(|settings| settings.texts || settings.calls)?;
        #[derive(Deserialize)]
        struct People {
            people: Vec<Person>,
        }
        let answer: People = ask("people", &[search])?;
        Ok(answer.people)
    }

    fn tell(&self, number: u64, pc: &str, name: &str, incoming: bool, going: Going) {
        let (percent, state) = match going {
            Going::On(done, size) => (size.filter(|size| *size > 0).map_or(-1, |size| (done * 100 / size).min(100) as i32), 0),
            Going::Done => (100, 1),
            Going::Failed(_) => (-1, 2),
        };
        jvm::with_env(|env| {
            let class = jvm::bridge(env)?;
            let (pc, name) = (env.new_string(pc)?, env.new_string(name)?);
            let args =
                [JValue::Long(number as i64), JValue::Object(&pc), JValue::Object(&name), JValue::Bool(incoming as u8), JValue::Int(percent), JValue::Int(state)];
            env.call_static_method(class, "transfer", "(JLjava/lang/String;Ljava/lang/String;ZII)V", &args)?;
            Ok(())
        });
    }
}

fn string(env: &mut JNIEnv, value: &JString) -> String {
    if value.is_null() {
        return String::new();
    }
    env.get_string(value).map(Into::into).unwrap_or_default()
}

/// The linked PCs that take files (or open pages), as "id\nname".
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_pcsFor<'a>(mut env: JNIEnv<'a>, _class: JClass<'a>, pages: jni::sys::jboolean) -> JObjectArray<'a> {
    let pcs: Vec<String> = core::get()
        .map(|core| core.state().linked)
        .unwrap_or_default()
        .into_iter()
        .filter(|linked| if pages != 0 { linked.links } else { linked.files })
        .map(|linked| format!("{}\n{}", linked.pc, linked.name))
        .collect();
    let array = |env: &mut JNIEnv<'a>| -> jni::errors::Result<JObjectArray<'a>> {
        let array = env.new_object_array(pcs.len() as jint, "java/lang/String", jni::objects::JObject::null())?;
        for (index, pc) in pcs.iter().enumerate() {
            let text = env.new_string(pc)?;
            env.set_object_array_element(&array, index as jint, text)?;
        }
        Ok(array)
    };
    array(&mut env).unwrap_or_default()
}

#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_linkedPcs(_env: JNIEnv, _class: JClass) -> jint {
    core::get().map_or(0, |core| core.state().linked.len() as jint)
}

/// Android may have allowed more, or less.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_accessChanged(_env: JNIEnv, _class: JClass) {
    let Some(core) = core::get() else { return };
    watch(&core.store.get());
    core.look_changed();
    core.notify();
}

/// The phone has another wallpaper.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_wallpaperChanged(_env: JNIEnv, _class: JClass) {
    if let Some(core) = core::get() {
        core.look_changed();
    }
}

/// Files from the share sheet, already open, for the saved PC `pc`, or for the next one to link when that is empty.
/// Takes the descriptors in any case. Returns 1 when a PC was told, 0 when none is linked yet, -1 when Link is off.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_filesShared(
    mut env: JNIEnv,
    _class: JClass,
    pc: JString,
    names: JObjectArray,
    sizes: JLongArray,
    fds: JIntArray,
) -> jint {
    let count = env.get_array_length(&fds).unwrap_or(0).max(0) as usize;
    let (mut raw, mut bytes) = (vec![-1; count], vec![-1i64; count]);
    let _ = env.get_int_array_region(&fds, 0, &mut raw);
    let _ = env.get_long_array_region(&sizes, 0, &mut bytes);
    let files: Vec<Option<File>> = raw.into_iter().map(|fd| (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) })).collect();
    let Some(core) = core::get() else { return -1 };
    if !core.store.get().link {
        return -1;
    }
    let to = Some(string(&mut env, &pc)).filter(|pc| !pc.is_empty());
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut offered = Vec::new();
    let mut guard = READY.lock().unwrap();
    let ready = guard.get_or_insert_default();
    ready.retain(|_, file| file.at.elapsed() < OFFERED_FOR);
    for (index, file) in files.into_iter().enumerate() {
        let Some(file) = file else { continue };
        let Ok(name) = env.get_object_array_element(&names, index as jint) else { continue };
        let name = lumen_link::data::safe_name(&string(&mut env, &JString::from(name)));
        let size = u64::try_from(bytes[index]).ok();
        // Not to be guessed by a PC it isn't for, though that is checked too.
        let id = format!("{}-{}", NEXT.fetch_add(1, Ordering::Relaxed), crate::store::new_device_id());
        offered.push(Offered { id: id.clone(), name: name.clone(), size });
        ready.insert(id, Ready { name, size, file, at: Instant::now(), pc: to.clone() });
    }
    drop(guard);
    if offered.is_empty() {
        return 0;
    }
    if to.is_none() {
        core.link_state_mut(|state| state.shared_files = Some((Instant::now(), offered)));
        return 0;
    }
    let _ = core.link_out.send(Out { shared: true, to, ..Out::new(Message::Offer { files: offered }) });
    1
}

/// A page from the share sheet, for one PC to open.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_pageShared(mut env: JNIEnv, _class: JClass, pc: JString, url: JString) {
    let Some(core) = core::get() else { return };
    let (pc, url) = (string(&mut env, &pc), string(&mut env, &url));
    if let Some(url) = page(&url) {
        let _ = core.link_out.send(Out { shared: true, to: Some(pc), ..Out::new(Message::OpenLink { url: url.into() }) });
    }
}

/// Whether this text is a page and nothing else.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_isPage(mut env: JNIEnv, _class: JClass, text: JString) -> jni::sys::jboolean {
    page(&string(&mut env, &text)).is_some() as _
}

/// What plays on this phone now, in JSON.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_mediaChanged(mut env: JNIEnv, _class: JClass, json: JString) {
    let Some(core) = core::get() else { return };
    let Ok(media) = serde_json::from_str::<Media>(&string(&mut env, &json)) else { return };
    let changed = core.link_state_mut(|state| {
        let changed = match &state.media {
            Some((at, before)) => touch::media_changed(Some(before), &media, at.elapsed()),
            None => touch::media_changed(None, &media, Duration::ZERO),
        };
        if changed {
            state.media = Some((Instant::now(), media.clone()));
        }
        changed
    });
    if changed {
        let _ = core.link_out.send(Out::new(Message::Media(media)));
    }
}

/// The phone rings (1), is in a call (2), or neither (0).
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_callChanged(mut env: JNIEnv, _class: JClass, state: jint, number: JString, name: JString) {
    let Some(core) = core::get() else { return };
    let some = |text: String| Some(text).filter(|text| !text.is_empty());
    let state = match state {
        1 => CallState::Ringing,
        2 => CallState::Active,
        _ => CallState::Idle,
    };
    let call = if state == CallState::Idle { Call::default() } else { Call { state, number: some(string(&mut env, &number)), name: some(string(&mut env, &name)) } };
    let changed = core.link_state_mut(|state| {
        let changed = state.call != call;
        state.call = call.clone();
        changed
    });
    if changed {
        let _ = core.link_out.send(Out::new(Message::Call(call)));
    }
}

/// A text came in, went out or was read.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_textsChanged(_env: JNIEnv, _class: JClass) {
    if let Some(core) = core::get() {
        let _ = core.link_out.send(Out::new(Message::TextsChanged));
    }
}

/// Moves the pointer and turns the wheel of a PC: apart from the other input, because there is so much of it.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_remoteMove(mut env: JNIEnv, _class: JClass, pc: JString, dx: f32, dy: f32, scroll: jni::sys::jboolean) {
    let what = if scroll != 0 { Remote::Scroll { dx, dy } } else { Remote::Move { dx, dy } };
    remote(&string(&mut env, &pc), Message::Remote(what));
}

/// What the remote's buttons and keyboard do, in the link's own JSON.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_remote(mut env: JNIEnv, _class: JClass, pc: JString, json: JString) {
    let Ok(message) = serde_json::from_str::<Message>(&string(&mut env, &json)) else { return };
    if matches!(message, Message::Remote(_) | Message::Run { .. } | Message::MediaDo { .. }) {
        remote(&string(&mut env, &pc), message);
    }
}

pub fn remote(pc: &str, message: Message) {
    if let Some(core) = core::get() {
        let _ = core.link_out.send(Out { to: Some(pc.into()), ..Out::new(message) });
    }
}

/// What the remote for this PC shows, in JSON: its name, commands and player. Null once the PC is gone, or doesn't let
/// this phone control it.
#[no_mangle]
extern "system" fn Java_dev_lumen_screencast_Bridge_remoteState<'a>(mut env: JNIEnv<'a>, _class: JClass<'a>, pc: JString<'a>) -> JString<'a> {
    let pc = string(&mut env, &pc);
    let linked = core::get().and_then(|core| core.state().linked.into_iter().find(|linked| linked.pc == pc && linked.remote));
    let json = linked.map(|linked| serde_json::json!({ "name": linked.name, "commands": linked.commands, "player": linked.media.players.first() }).to_string());
    json.and_then(|json| env.new_string(json).ok()).unwrap_or_default()
}
