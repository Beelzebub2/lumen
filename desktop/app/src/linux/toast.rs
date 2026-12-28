//! Phone notifications as the desktop's own, with the phone's buttons. KDE also has a reply box; GNOME has none, so
//! there the phone's reply button is left out.
//!
//! Buttons and dismissals reach Lumen while it runs; that is enough, because the phone's notification is only worth
//! acting on while the link is up.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::blocking::{connection, Connection, MessageIterator, Proxy};
use zbus::zvariant::Value;

pub use crate::events::{Shown, ToastEvent};
use crate::system::{self, APP_ID};

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
/// The action key of a reply box, where the desktop has one.
const REPLY: &str = "inline-reply";
/// Why a notification closed: the person closed it.
const DISMISSED: u32 = 2;

type Events = Arc<dyn Fn(ToastEvent) + Send + Sync>;

/// A notification on screen or in the desktop's list.
struct Live {
    phone: String,
    key: String,
    /// The phone's button that takes the typed reply.
    reply: Option<usize>,
}

/// By the desktop's number for them.
type Lives = Arc<Mutex<HashMap<u32, Live>>>;

/// A notification to show, with nothing borrowed.
struct Note {
    phone: String,
    key: String,
    app_name: String,
    title: String,
    body: String,
    icon: Option<String>,
    actions: Vec<(usize, String, bool)>,
    sound: bool,
    stays: bool,
}

enum Job {
    Show(Note),
    /// Take away the notifications of a phone, or the one with this key.
    Remove(String, Option<String>),
    Clear(Option<Sender<()>>),
}

pub struct Toaster {
    jobs: Sender<Job>,
}

impl Toaster {
    /// Connects to the desktop. Whoever shows notifications there may come later, or be replaced.
    pub fn new(events: Events) -> Result<Toaster, String> {
        let bus = connection::Builder::session()
            .map(|builder| builder.method_timeout(Duration::from_secs(5)))
            .and_then(connection::Builder::build)
            .map_err(|error| error.to_string())?;
        let lives = Lives::default();
        let (jobs, queue) = channel();
        let start = |name: &str, run: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name(name.into()).spawn(run).map_err(|error| error.to_string());
        {
            let (bus, lives) = (bus.clone(), Arc::clone(&lives));
            let listen = move || {
                if let Err(error) = listen(&bus, &lives, &events) {
                    log::warn!("Buttons on notifications do nothing: {error}");
                }
            };
            start("lumen-answers", Box::new(listen))?;
        }
        let work = move || {
            for job in queue {
                if let Err(error) = work(&bus, &lives, job) {
                    log::warn!("Notifications: {error}");
                }
            }
        };
        start("lumen-notify", Box::new(work))?;
        Ok(Toaster { jobs })
    }

    pub fn show(&self, shown: &Shown) -> Result<(), String> {
        let title = if shown.title.is_empty() { shown.app_name } else { shown.title };
        let note = Note {
            phone: shown.phone.into(),
            key: shown.key.into(),
            app_name: from(shown),
            title: title.into(),
            body: shown.body.into(),
            icon: shown.icon.and_then(|path| url::Url::from_file_path(path).ok()).map(String::from),
            actions: shown.actions.iter().map(|(index, title, typed)| (*index, title.to_string(), *typed)).collect(),
            sound: shown.sound,
            stays: shown.stays,
        };
        self.jobs.send(Job::Show(note)).map_err(|error| error.to_string())
    }

    /// Takes a notification away, when the phone dismissed it.
    pub fn remove(&self, phone: &str, key: &str) {
        let _ = self.jobs.send(Job::Remove(phone.into(), Some(key.into())));
    }

    /// Takes every notification from one phone away, when it unlinks.
    pub fn remove_phone(&self, phone: &str) {
        let _ = self.jobs.send(Job::Remove(phone.into(), None));
    }

    /// Takes all of Lumen's notifications away.
    pub fn clear(&self) {
        let _ = self.jobs.send(Job::Clear(None));
    }
}

impl Drop for Toaster {
    /// Lumen quits: what it was last asked still gets done.
    fn drop(&mut self) {
        let (done, wait) = channel();
        if self.jobs.send(Job::Clear(Some(done))).is_ok() {
            let _ = wait.recv_timeout(Duration::from_millis(500));
        }
    }
}

/// The app and the phone it is on.
fn from(shown: &Shown) -> String {
    match (shown.app_name, shown.phone_name) {
        ("", "") => "PhoneDeskSync".into(),
        ("", phone) => phone.into(),
        (app, "") => app.into(),
        (app, phone) => format!("{app} · {phone}"),
    }
}

/// Text for a desktop that reads some HTML in notifications.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The buttons as the desktop takes them, name and label in turn, and which of the phone's is the reply box.
fn buttons(actions: &[(usize, String, bool)], can_reply: bool) -> (Vec<String>, Option<usize>) {
    let mut buttons = vec!["default".to_string(), "Open".to_string()];
    let mut reply = None;
    for (index, title, typed) in actions {
        if !typed {
            buttons.extend([format!("act:{index}"), title.clone()]);
        } else if can_reply && reply.is_none() {
            // There is one box: the first reply button gets it.
            reply = Some(*index);
            buttons.extend([REPLY.to_string(), title.clone()]);
        }
    }
    (buttons, reply)
}

fn work(bus: &Connection, lives: &Lives, job: Job) -> zbus::Result<()> {
    let desktop = Proxy::new(bus, NAME, PATH, NAME)?;
    let close = |ids: Vec<u32>| -> zbus::Result<()> {
        for id in ids {
            lives.lock().unwrap().remove(&id);
            desktop.call::<_, _, ()>("CloseNotification", &(id,))?;
        }
        Ok(())
    };
    let of = |phone: &str, key: Option<&str>| -> Vec<u32> {
        let lives = lives.lock().unwrap();
        lives.iter().filter(|(_, live)| live.phone == phone && key.is_none_or(|key| live.key == key)).map(|(id, _)| *id).collect()
    };
    match job {
        Job::Show(note) => {
            let can: Vec<String> = desktop.call("GetCapabilities", &())?;
            let can = |what: &str| can.iter().any(|name| name == what);
            let (buttons, reply) = buttons(&note.actions, can(REPLY));
            let buttons: Vec<&str> = if can("actions") { buttons.iter().map(String::as_str).collect() } else { Vec::new() };
            let mut hints = HashMap::from([
                ("desktop-entry", Value::from(APP_ID)),
                ("category", Value::from("device")),
                // KDE writes this above the notification, beside Lumen's name.
                ("x-kde-origin-name", Value::from(note.app_name.as_str())),
            ]);
            if let Some(icon) = &note.icon {
                hints.insert("image-path", Value::from(icon.as_str()));
            }
            if note.sound {
                hints.insert("sound-name", Value::from("message-new-instant"));
            } else {
                hints.insert("suppress-sound", Value::from(true));
            }
            if note.stays {
                // GNOME keeps only urgent ones on the screen.
                hints.insert("urgency", Value::from(2u8));
            }
            let lasts = if note.stays { 0i32 } else { -1 };
            let body = if can("body-markup") { escaped(&note.body) } else { note.body };
            // Only KDE says by itself which app and phone it is from.
            let body = if can("x-kde-origin-name") { body } else { [note.app_name.as_str(), body.as_str()].map(str::trim).into_iter().filter(|part| !part.is_empty() && *part != note.title).collect::<Vec<_>>().join("\n") };
            let replaces = of(&note.phone, Some(&note.key)).first().copied().unwrap_or(0);
            let id: u32 = desktop.call("Notify", &("PhoneDeskSync", replaces, APP_ID, &note.title, &body, buttons, hints, lasts))?;
            let mut lives = lives.lock().unwrap();
            if id != replaces {
                lives.remove(&replaces);
            }
            lives.insert(id, Live { phone: note.phone, key: note.key, reply });
        }
        Job::Remove(phone, key) => close(of(&phone, key.as_deref()))?,
        Job::Clear(done) => {
            let all = lives.lock().unwrap().keys().copied().collect();
            let closed = close(all);
            if let Some(done) = done {
                let _ = done.send(());
            }
            closed?;
        }
    }
    Ok(())
}

/// What the person does with the notifications.
fn listen(bus: &Connection, lives: &Lives, events: &Events) -> zbus::Result<()> {
    let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(NAME)?.path(PATH)?.build();
    let desktop = Proxy::new(bus, NAME, PATH, NAME)?;
    // Most desktops take a notification away once it was used, but not all.
    let used = |id: u32| {
        let _ = desktop.call_noreply("CloseNotification", &(id,));
    };
    for message in MessageIterator::for_match_rule(rule, bus, None)? {
        let message = message?;
        let (header, body) = (message.header(), message.body());
        let member = header.member().map(|name| name.as_str()).unwrap_or_default();
        // Clicking a notification also closes it, which is not the same as dismissing it: whoever comes first counts.
        let event = match member {
            "ActivationToken" => {
                if let Ok((id, token)) = body.deserialize::<(u32, String)>() {
                    if lives.lock().unwrap().contains_key(&id) {
                        system::pass_activation_token(Some(token));
                    }
                }
                None
            }
            "ActionInvoked" => body.deserialize::<(u32, String)>().ok().and_then(|(id, action)| {
                let index = match action.as_str() {
                    "default" => None,
                    action => Some(action.strip_prefix("act:")?.parse::<usize>().ok()?),
                };
                let Live { phone, key, .. } = lives.lock().unwrap().remove(&id)?;
                used(id);
                Some(match index {
                    Some(index) => ToastEvent::Act { phone, key, index, reply: None },
                    None => ToastEvent::Open { phone, key },
                })
            }),
            "NotificationReplied" => body.deserialize::<(u32, String)>().ok().and_then(|(id, text)| {
                let Live { phone, key, reply } = lives.lock().unwrap().remove(&id)?;
                used(id);
                Some(ToastEvent::Act { phone, key, index: reply?, reply: Some(text).filter(|text| !text.trim().is_empty()) })
            }),
            "NotificationClosed" => body.deserialize::<(u32, u32)>().ok().and_then(|(id, reason)| {
                let Live { phone, key, .. } = lives.lock().unwrap().remove(&id)?;
                (reason == DISMISSED).then_some(ToastEvent::Dismissed { phone, key })
            }),
            _ => None,
        };
        if let Some(event) = event {
            events(event);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phones_buttons_keep_their_places() {
        let actions = [(0, "Mark as read".to_string(), false), (1, "Reply".to_string(), true), (3, "Archive".to_string(), false)];
        let (shown, reply) = buttons(&actions, false);
        assert_eq!((shown.join("|").as_str(), reply), ("default|Open|act:0|Mark as read|act:3|Archive", None));
        let (shown, reply) = buttons(&actions, true);
        assert_eq!((shown.join("|").as_str(), reply), ("default|Open|act:0|Mark as read|inline-reply|Reply|act:3|Archive", Some(1)));
    }

    #[test]
    fn text_from_the_phone_is_not_read_as_markup() {
        assert_eq!(escaped("<b>1 & 2</b>"), "&lt;b&gt;1 &amp; 2&lt;/b&gt;");
    }
}
