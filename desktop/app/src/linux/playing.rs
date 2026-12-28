//! What plays on this PC, for phones to show and control: every player that speaks MPRIS, as browsers, Spotify and VLC
//! do. Lumen listens while a phone wants to know, and only reads what the players say on the desktop's own bus.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use lumen_link::message::{Media, MediaAction, Player};
use tokio::sync::Notify;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream, Proxy};

use crate::sync::players::{cover, Events};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Players change several things in a row: look once they are done.
const SETTLE: Duration = Duration::from_millis(120);
/// How long a player may take over an answer; one that hangs is left out.
const PATIENCE: Duration = Duration::from_millis(800);

type Values = HashMap<String, OwnedValue>;

pub struct Playing {
    runtime: tokio::runtime::Handle,
    bus: Arc<Mutex<Option<Connection>>>,
    /// Listening goes on until this says stop.
    stop: Mutex<Option<Arc<Notify>>>,
    events: Events,
}

impl Playing {
    pub fn new(runtime: tokio::runtime::Handle, events: Events) -> Playing {
        Playing { runtime, bus: Arc::default(), stop: Mutex::new(None), events }
    }

    /// Starts telling what plays, or stops.
    pub fn listen(&self, on: bool) {
        let mut stop = self.stop.lock().unwrap();
        match (&*stop, on) {
            (None, true) => {
                let done = Arc::new(Notify::new());
                *stop = Some(Arc::clone(&done));
                let (bus, events) = (Arc::clone(&self.bus), Arc::clone(&self.events));
                self.runtime.spawn(async move {
                    tokio::select! {
                        result = watch(&bus, &events) => {
                            if let Err(error) = result {
                                log::warn!("PhoneDeskSync does not see what plays here: {error}");
                            }
                        }
                        _ = done.notified() => {}
                    }
                });
            }
            (Some(done), false) => {
                done.notify_one();
                *stop = None;
            }
            _ => {}
        }
    }

    /// Does what a phone asked of a player. One that is gone is left alone.
    pub fn act(&self, player: &str, action: MediaAction, at: Option<u64>) {
        let (bus, player) = (Arc::clone(&self.bus), player.to_string());
        self.runtime.spawn(async move {
            if let Err(error) = act(&bus, &player, action, at).await {
                log::info!("A player did not do that: {error}");
            }
        });
    }

    /// Pauses everything that plays. `paused` hears which players that were.
    pub fn pause_all(&self, paused: impl FnOnce(Vec<String>) + Send + 'static) {
        let bus = Arc::clone(&self.bus);
        self.runtime.spawn(async move {
            let mut names = Vec::new();
            let Ok(bus) = connection(&bus).await else { return };
            for player in players(&bus).await.unwrap_or_default().into_iter().filter(|player| player.playing) {
                if call(&bus, &player.id, "Pause").await.is_ok() {
                    names.push(player.id);
                }
            }
            paused(names);
        });
    }

    /// Goes on with players that were paused, unless the person did something else with them since.
    pub fn resume(&self, names: Vec<String>) {
        let bus = Arc::clone(&self.bus);
        self.runtime.spawn(async move {
            let Ok(bus) = connection(&bus).await else { return };
            for name in names {
                let paused = values(&bus, &name, PLAYER).await.is_ok_and(|about| text(&about, "PlaybackStatus") == "Paused");
                if paused {
                    let _ = call(&bus, &name, "Play").await;
                }
            }
        });
    }
}

async fn connection(bus: &Mutex<Option<Connection>>) -> zbus::Result<Connection> {
    if let Some(bus) = &*bus.lock().unwrap() {
        return Ok(bus.clone());
    }
    let new = zbus::connection::Builder::session()?.method_timeout(PATIENCE).build().await?;
    Ok(bus.lock().unwrap().get_or_insert(new).clone())
}

/// Tells what plays, now and whenever it changes.
async fn watch(bus: &Mutex<Option<Connection>>, events: &Events) -> zbus::Result<()> {
    let bus = connection(bus).await?;
    let signals = |rule: MatchRule<'static>| MessageStream::for_match_rule(rule, &bus, Some(64));
    let changes = signals(MatchRule::builder().msg_type(zbus::message::Type::Signal).path(PATH)?.build()).await?;
    let comings = signals(
        MatchRule::builder().msg_type(zbus::message::Type::Signal).sender("org.freedesktop.DBus")?.member("NameOwnerChanged")?.arg0ns(ROOT)?.build(),
    )
    .await?;
    let mut news = futures_util::stream::select(changes, comings);
    let mut said: Option<Media> = None;
    let mut order: Vec<String> = Vec::new();
    loop {
        let mut players = players(&bus).await?;
        put_in_order(&mut players, &mut order);
        let media = Media { players };
        if said.as_ref() != Some(&media) {
            events(media.clone());
            said = Some(media);
        }
        if news.next().await.is_none() {
            return Ok(());
        }
        // More follows at once: take it all in.
        let settled = tokio::time::sleep(SETTLE);
        tokio::pin!(settled);
        loop {
            tokio::select! {
                _ = &mut settled => break,
                more = news.next() => if more.is_none() { return Ok(()) },
            }
        }
    }
}

/// Puts the player that plays, or played last, first.
fn put_in_order(players: &mut [Player], order: &mut Vec<String>) {
    order.retain(|id| players.iter().any(|player| player.id == *id));
    for player in players.iter() {
        if !order.contains(&player.id) {
            order.push(player.id.clone());
        }
    }
    let playing: Vec<String> = order.iter().filter(|id| players.iter().any(|player| player.id == **id && player.playing)).cloned().collect();
    order.retain(|id| !playing.contains(id));
    order.splice(0..0, playing);
    players.sort_by_key(|player| order.iter().position(|id| *id == player.id));
}

async fn players(bus: &Connection) -> zbus::Result<Vec<Player>> {
    let names = zbus::fdo::DBusProxy::new(bus).await?.list_names().await?;
    // playerctld only speaks for another player that is here too.
    let names = names.iter().map(|name| name.as_str()).filter(|name| name.starts_with(PREFIX) && !name.ends_with(".playerctld"));
    let names: Vec<&str> = names.collect();
    let asked = names.iter().map(|name| async move {
        let (about, root) = tokio::join!(values(bus, name, PLAYER), values(bus, name, ROOT));
        about.ok().map(|about| player(name, &about, &root.unwrap_or_default()))
    });
    let mut players: Vec<Player> = futures_util::future::join_all(asked).await.into_iter().flatten().flatten().collect();
    leave_out_twins(&mut players);
    Ok(players)
}

/// Plasma has a player of its own for what a browser plays, with more to it: the browser's own is left out.
fn leave_out_twins(players: &mut Vec<Player>) {
    const PLASMA: &str = "plasma-browser-integration";
    const BROWSERS: [&str; 7] = ["chromium", "chrome", "firefox", "brave", "edge", "opera", "vivaldi"];
    let Some(title) = players.iter().find(|player| player.id.ends_with(PLASMA)).map(|player| player.title.clone()) else { return };
    players.retain(|player| {
        let name = player.id.trim_start_matches(PREFIX);
        player.title != title || !BROWSERS.iter().any(|browser| name.starts_with(browser))
    });
}

async fn values(bus: &Connection, name: &str, interface: &str) -> zbus::Result<Values> {
    let proxy = Proxy::new(bus, name.to_string(), PATH, PROPERTIES).await?;
    proxy.call("GetAll", &(interface,)).await
}

fn text(values: &Values, key: &str) -> String {
    values.get(key).and_then(|value| <&str>::try_from(value).ok()).unwrap_or_default().to_string()
}

fn flag(values: &Values, key: &str) -> bool {
    values.get(key).and_then(|value| bool::try_from(value).ok()).unwrap_or_default()
}

/// A length or position in microseconds, as milliseconds. Players write them as any kind of number.
fn time(value: Option<&OwnedValue>) -> Option<u64> {
    let micros = match &**value? {
        Value::I64(time) => *time,
        Value::U64(time) => i64::try_from(*time).ok()?,
        Value::I32(time) => i64::from(*time),
        Value::U32(time) => i64::from(*time),
        Value::F64(time) => *time as i64,
        _ => return None,
    };
    u64::try_from(micros).ok().map(|micros| micros / 1000)
}

/// What a player says about itself. `None` for one with nothing to play.
fn player(name: &str, about: &Values, root: &Values) -> Option<Player> {
    let status = text(about, "PlaybackStatus");
    let empty = Values::new();
    let track: Values = about.get("Metadata").and_then(|track| track.try_clone().ok()).and_then(|track| track.try_into().ok()).unwrap_or(empty);
    let title = text(&track, "xesam:title");
    if status == "Stopped" || !flag(about, "CanControl") && about.contains_key("CanControl") || (title.is_empty() && status != "Playing") {
        return None;
    }
    let artist = track.get("xesam:artist").and_then(|artist| artist.try_clone().ok()).map(|artist| match Vec::<String>::try_from(artist.try_clone().unwrap_or(artist)) {
        Ok(names) => names.join(", "),
        Err(_) => text(&track, "xesam:artist"),
    });
    let app = match text(root, "Identity") {
        app if app.is_empty() => name.trim_start_matches(PREFIX).split('.').next().unwrap_or_default().to_string(),
        app => app,
    };
    let length = time(track.get("mpris:length")).filter(|length| *length > 0);
    Some(Player {
        id: name.to_string(),
        app,
        title,
        artist: artist.unwrap_or_default(),
        playing: status == "Playing",
        position: time(about.get("Position")).filter(|_| length.is_some()),
        length,
        next: flag(about, "CanGoNext"),
        previous: flag(about, "CanGoPrevious"),
        seek: flag(about, "CanSeek") && length.is_some() && track.contains_key("mpris:trackid"),
        cover: art(&text(&track, "mpris:artUrl")),
    })
}

/// The cover, when it is a file here. One on the web stays there: getting it would tell its server what plays.
fn art(address: &str) -> Option<String> {
    let path = url::Url::parse(address).ok().filter(|url| url.scheme() == "file")?.to_file_path().ok()?;
    cover_file(&path)
}

/// The same cover is asked for with every change: the last ones are kept.
fn cover_file(path: &Path) -> Option<String> {
    type Known = Vec<(std::path::PathBuf, std::time::SystemTime, Option<String>)>;
    static KNOWN: Mutex<Known> = Mutex::new(Vec::new());
    let about = path.metadata().ok().filter(|about| about.is_file() && about.len() < 32 * 1024 * 1024)?;
    let changed = about.modified().ok()?;
    if let Some((_, _, cover)) = KNOWN.lock().unwrap().iter().find(|(known, at, _)| known == path && *at == changed) {
        return cover.clone();
    }
    let made = std::fs::read(path).ok().and_then(|file| cover(&file));
    let mut known = KNOWN.lock().unwrap();
    known.retain(|(known, _, _)| known != path);
    known.push((path.to_path_buf(), changed, made.clone()));
    if known.len() > 8 {
        known.remove(0);
    }
    made
}

async fn call(bus: &Connection, name: &str, method: &str) -> zbus::Result<()> {
    Proxy::new(bus, name.to_string(), PATH, PLAYER).await?.call_method(method, &()).await.map(drop)
}

async fn act(bus: &Mutex<Option<Connection>>, name: &str, action: MediaAction, at: Option<u64>) -> zbus::Result<()> {
    // The name comes from a phone: only players are called.
    if !name.starts_with(PREFIX) {
        return Ok(());
    }
    let bus = connection(bus).await?;
    let method = match action {
        MediaAction::Play => "Play",
        MediaAction::Pause => "Pause",
        MediaAction::Next => "Next",
        MediaAction::Previous => "Previous",
        MediaAction::Seek => {
            let Some(at) = at.and_then(|at| i64::try_from(at.saturating_mul(1000)).ok()) else { return Ok(()) };
            let about = values(&bus, name, PLAYER).await?;
            let track: Option<Values> = about.get("Metadata").and_then(|track| track.try_clone().ok()).and_then(|track| track.try_into().ok());
            let id = track.as_ref().and_then(|track| track.get("mpris:trackid"));
            // Some players write the id as text.
            let id = id.and_then(|id| match &**id {
                Value::ObjectPath(path) => Some(OwnedObjectPath::from(path.to_owned())),
                Value::Str(path) => OwnedObjectPath::try_from(path.as_str()).ok(),
                _ => None,
            });
            let Some(id) = id else { return Ok(()) };
            let player = Proxy::new(&bus, name.to_string(), PATH, PLAYER).await?;
            return player.call_method("SetPosition", &(id, at)).await.map(drop);
        }
        MediaAction::Unknown => return Ok(()),
    };
    call(&bus, name, method).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(value: impl Into<Value<'static>>) -> OwnedValue {
        OwnedValue::try_from(value.into()).unwrap()
    }

    #[test]
    fn players_are_read_however_they_write() {
        let track: HashMap<String, Value> = HashMap::from([
            ("xesam:title".into(), Value::from("Weightless")),
            ("xesam:artist".into(), Value::from(vec!["Marconi Union", "Guest"])),
            ("mpris:length".into(), Value::from(480_000_000u64)),
            ("mpris:trackid".into(), Value::from("/track/1")),
        ]);
        let about = Values::from([
            ("PlaybackStatus".into(), owned("Playing")),
            ("Metadata".into(), owned(Value::from(track))),
            ("Position".into(), owned(61_000_000i64)),
            ("CanGoNext".into(), owned(true)),
            ("CanSeek".into(), owned(true)),
        ]);
        let root = Values::from([("Identity".into(), owned("Spotify"))]);
        let player = player("org.mpris.MediaPlayer2.spotify", &about, &root).unwrap();
        assert_eq!((player.app.as_str(), player.title.as_str(), player.artist.as_str()), ("Spotify", "Weightless", "Marconi Union, Guest"));
        assert_eq!((player.playing, player.position, player.length), (true, Some(61_000), Some(480_000)));
        assert_eq!((player.next, player.previous, player.seek), (true, false, true));
        let stopped = Values::from([("PlaybackStatus".into(), owned("Stopped"))]);
        assert_eq!(super::player("org.mpris.MediaPlayer2.vlc", &stopped, &Values::new()), None);
    }

    #[test]
    fn the_one_that_plays_comes_first_and_stays_there() {
        let player = |id: &str, playing| Player { id: id.into(), playing, ..Player::default() };
        let mut order = Vec::new();
        let ids = |players: &[Player]| players.iter().map(|player| player.id.clone()).collect::<Vec<_>>();
        let mut players = vec![player("a", false), player("b", true)];
        put_in_order(&mut players, &mut order);
        assert_eq!(ids(&players), ["b", "a"]);
        let mut players = vec![player("a", false), player("b", false)];
        put_in_order(&mut players, &mut order);
        assert_eq!(ids(&players), ["b", "a"], "it played last");
    }

    #[test]
    fn a_browser_shows_once_on_plasma() {
        let player = |name: &str, title: &str| Player { id: format!("{PREFIX}{name}"), title: title.into(), ..Player::default() };
        let mut players = vec![player("firefox.instance_1_9", "A video"), player("plasma-browser-integration", "A video"), player("vlc", "A video")];
        leave_out_twins(&mut players);
        assert_eq!(players.iter().map(|player| player.id.trim_start_matches(PREFIX)).collect::<Vec<_>>(), ["plasma-browser-integration", "vlc"]);
    }

    #[test]
    fn a_cover_on_the_web_is_not_fetched() {
        assert_eq!(art("https://i.scdn.co/image/ab67"), None);
        assert_eq!(art("file:///nowhere/cover.jpg"), None);
    }
}
