//! What plays on this PC, for phones to show and control: every program that Windows lists beside the volume, as
//! browsers, Spotify and the media player are. Lumen listens while a phone wants to know.

use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_link::message::{Media, MediaAction, Player};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Sessions,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};

use super::players::{cover, Events};

/// Programs change several things in a row: look once they are done.
const SETTLE: Duration = Duration::from_millis(150);
/// Not every program says when its cover is ready.
const LOOK_AGAIN: Duration = Duration::from_secs(5);
const MOST_COVER: u32 = 16 * 1024 * 1024;
/// 100 ns, as Windows counts time.
const TICKS_IN_MS: i64 = 10_000;

enum Job {
    Listen(bool),
    Act { player: String, action: MediaAction, at: Option<u64> },
    PauseAll(Box<dyn FnOnce(Vec<String>) + Send>),
    Resume(Vec<String>),
    /// Something changed.
    Look,
}

pub struct Playing {
    jobs: Sender<Job>,
}

const MAX_COVER_RETRIES: u8 = 3;

fn look_wait(on: bool, scheduled: Option<Instant>, cover_retry: bool, now: Instant) -> Option<Duration> {
    if !on {
        None
    } else if let Some(at) = scheduled {
        Some(at.saturating_duration_since(now))
    } else if cover_retry {
        Some(LOOK_AGAIN)
    } else {
        None
    }
}

fn retry_failed_look(failed: bool, now: Instant) -> Option<Instant> {
    failed.then_some(now + LOOK_AGAIN)
}

impl Playing {
    pub fn new(_runtime: tokio::runtime::Handle, events: Events) -> Playing {
        let (jobs, queue) = channel();
        let look = jobs.clone();
        // Windows answers these from any thread; one of Lumen's own keeps the window from waiting for it.
        let _ = std::thread::Builder::new().name("lumen-playing".into()).spawn(move || {
            use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut listener = Listener {
                sessions: None,
                on: false,
                said: None,
                watched: Vec::new(),
                covers: Vec::new(),
                cover_retries: 0,
                track_sig: Vec::new(),
                look,
                events,
            };
            let mut look_at: Option<Instant> = None;
            loop {
                let wait = look_wait(listener.on, look_at, listener.wants_cover_retry(), Instant::now());
                let got = match wait {
                    Some(duration) => queue.recv_timeout(duration),
                    None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match got {
                    Ok(Job::Look) => look_at = look_at.or(Some(Instant::now() + SETTLE)),
                    Ok(Job::Listen(on)) => {
                        listener.on = on;
                        listener.said = None;
                        listener.cover_retries = 0;
                        look_at = on.then(Instant::now);
                    }
                    Ok(job) => {
                        if let Err(error) = listener.work(job) {
                            log::info!("A player did not do that: {error}");
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        let was_retry = look_at.is_none();
                        look_at = None;
                        if listener.on {
                            if was_retry {
                                listener.cover_retries = listener.cover_retries.saturating_add(1);
                            }
                            let result = listener.look();
                            // A failed initial session request has no callback
                            // and no media cover to trigger another look.
                            // Retry at the bounded interval while listening.
                            look_at = retry_failed_look(result.is_err(), Instant::now());
                            if let Err(error) = result {
                                log::debug!("PhoneDeskSync does not see what plays here: {error}");
                                listener.sessions = None;
                            }
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Playing { jobs }
    }

    /// Starts telling what plays, or stops.
    pub fn listen(&self, on: bool) {
        let _ = self.jobs.send(Job::Listen(on));
    }

    /// Does what a phone asked of a player. One that is gone is left alone.
    pub fn act(&self, player: &str, action: MediaAction, at: Option<u64>) {
        let _ = self.jobs.send(Job::Act { player: player.into(), action, at });
    }

    /// Pauses everything that plays. `paused` hears which players that were.
    pub fn pause_all(&self, paused: impl FnOnce(Vec<String>) + Send + 'static) {
        let _ = self.jobs.send(Job::PauseAll(Box::new(paused)));
    }

    /// Goes on with players that were paused, unless the person did something else with them since.
    pub fn resume(&self, names: Vec<String>) {
        let _ = self.jobs.send(Job::Resume(names));
    }
}

struct Listener {
    sessions: Option<Sessions>,
    on: bool,
    said: Option<Media>,
    /// Programs whose changes Windows reports to Lumen already.
    watched: Vec<(String, Session)>,
    /// The last covers: whose, of what, and the small one.
    covers: Vec<(String, String, Option<String>)>,
    cover_retries: u8,
    track_sig: Vec<(String, String, String)>,
    look: Sender<Job>,
    events: Events,
}

impl Listener {
    fn wants_cover_retry(&self) -> bool {
        self.cover_retries < MAX_COVER_RETRIES
            && self.said.as_ref().is_some_and(|media| media.players.iter().any(|p| p.cover.is_none()))
    }
    fn sessions(&mut self) -> windows::core::Result<Sessions> {
        if let Some(sessions) = &self.sessions {
            return Ok(sessions.clone());
        }
        let sessions = Sessions::RequestAsync()?.join()?;
        let look = Mutex::new(self.look.clone());
        sessions.SessionsChanged(&TypedEventHandler::new(move |_, _| {
            let _ = look.lock().unwrap().send(Job::Look);
            Ok(())
        }))?;
        self.watched.clear();
        self.sessions = Some(sessions.clone());
        Ok(sessions)
    }

    fn all(&mut self) -> windows::core::Result<Vec<(String, Session)>> {
        let sessions = self.sessions()?.GetSessions()?;
        Ok(sessions.into_iter().filter_map(|session| Some((session.SourceAppUserModelId().ok()?.to_string(), session))).collect())
    }

    fn look(&mut self) -> windows::core::Result<()> {
        let all = self.all()?;
        self.watched.retain(|(_, known)| all.iter().any(|(_, session)| session == known));
        for (id, session) in &all {
            if !self.watched.iter().any(|(_, known)| known == session) {
                let look = Arc::new(Mutex::new(self.look.clone()));
                let tell = |look: &Arc<Mutex<Sender<Job>>>| {
                    let look = Arc::clone(look);
                    move || {
                        let _ = look.lock().unwrap().send(Job::Look);
                    }
                };
                let (played, changed) = (tell(&look), tell(&look));
                session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                    played();
                    Ok(())
                }))?;
                session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    changed();
                    Ok(())
                }))?;
                self.watched.push((id.clone(), session.clone()));
            }
        }
        let mut players: Vec<Player> = all.iter().filter_map(|(id, session)| self.player(id, session).ok().flatten()).collect();
        // Windows puts the current one first already; one that plays comes before one that does not.
        players.sort_by_key(|player| !player.playing);
        let sig: Vec<(String, String, String)> =
            players.iter().map(|p| (p.id.clone(), p.title.clone(), p.artist.clone())).collect();
        if sig != self.track_sig {
            self.track_sig = sig;
            self.cover_retries = 0;
        }
        let media = Media { players };
        if self.said.as_ref().is_none_or(|said| differs(said, &media)) {
            (self.events)(media.clone());
            self.said = Some(media);
        }
        Ok(())
    }

    fn player(&mut self, id: &str, session: &Session) -> windows::core::Result<Option<Player>> {
        let info = session.GetPlaybackInfo()?;
        let status = info.PlaybackStatus()?;
        if status == Status::Closed || status == Status::Stopped {
            return Ok(None);
        }
        let about = session.TryGetMediaPropertiesAsync()?.join()?;
        let (title, artist) = (about.Title()?.to_string(), about.Artist()?.to_string());
        if title.is_empty() && status != Status::Playing {
            return Ok(None);
        }
        let can = info.Controls()?;
        let time = session.GetTimelineProperties()?;
        let length = u64::try_from((time.EndTime()?.Duration - time.StartTime()?.Duration) / TICKS_IN_MS).ok().filter(|length| *length > 0);
        let playing = status == Status::Playing;
        let position = length.and_then(|length| {
            // Windows says where it was at some moment; while it plays it went on from there.
            let since = if playing { now()? - time.LastUpdatedTime().ok()?.UniversalTime } else { 0 };
            let at = time.Position().ok()?.Duration + since.max(0);
            Some(u64::try_from(at / TICKS_IN_MS).ok()?.min(length))
        });
        let song = format!("{title}\n{artist}");
        let known = self.covers.iter().find(|(player, of, _)| player == id && *of == song).map(|(_, _, cover)| cover.clone());
        let cover = match known {
            Some(Some(cover)) => Some(cover),
            _ => {
                let made = about.Thumbnail().ok().and_then(|picture| read(&picture).ok()).and_then(|file| cover(&file));
                self.covers.retain(|(player, _, _)| player != id);
                self.covers.push((id.to_string(), song, made.clone()));
                self.covers.truncate(16);
                made
            }
        };
        Ok(Some(Player {
            id: id.to_string(),
            app: app_name(id),
            title,
            artist,
            playing,
            position,
            length,
            next: can.IsNextEnabled()?,
            previous: can.IsPreviousEnabled()?,
            seek: can.IsPlaybackPositionEnabled()? && length.is_some(),
            cover,
        }))
    }

    fn work(&mut self, job: Job) -> windows::core::Result<()> {
        match job {
            Job::Act { player, action, at } => {
                let Some((_, session)) = self.all()?.into_iter().find(|(id, _)| *id == player) else { return Ok(()) };
                let done = match action {
                    MediaAction::Play => session.TryPlayAsync()?,
                    MediaAction::Pause => session.TryPauseAsync()?,
                    MediaAction::Next => session.TrySkipNextAsync()?,
                    MediaAction::Previous => session.TrySkipPreviousAsync()?,
                    MediaAction::Seek => {
                        let start = session.GetTimelineProperties()?.StartTime()?.Duration;
                        let Some(at) = at.and_then(|at| i64::try_from(at).ok()) else { return Ok(()) };
                        session.TryChangePlaybackPositionAsync(start + at.saturating_mul(TICKS_IN_MS))?
                    }
                    MediaAction::Unknown => return Ok(()),
                };
                done.join()?;
                let _ = self.look.send(Job::Look);
            }
            Job::PauseAll(paused) => {
                let mut names = Vec::new();
                for (id, session) in self.all()? {
                    if session.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing && session.TryPauseAsync()?.join()? {
                        names.push(id);
                    }
                }
                paused(names);
            }
            Job::Resume(names) => {
                for (id, session) in self.all()? {
                    if names.contains(&id) && session.GetPlaybackInfo()?.PlaybackStatus()? == Status::Paused {
                        session.TryPlayAsync()?.join()?;
                    }
                }
            }
            Job::Listen(_) | Job::Look => {}
        }
        Ok(())
    }
}

/// Whether there is something new to say. Where a song is goes on by itself; only a jump is news.
fn differs(said: &Media, now: &Media) -> bool {
    let without = |media: &Media| media.players.iter().map(|player| Player { position: None, ..player.clone() }).collect::<Vec<_>>();
    without(said) != without(now) || said.players.iter().zip(&now.players).any(|(said, now)| !now.playing && said.position != now.position)
}

/// Now, as Windows counts it: in 100 ns since 1601.
fn now() -> Option<i64> {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(i64::try_from(since.as_nanos() / 100).ok()? + 116_444_736_000_000_000)
}

fn read(picture: &IRandomAccessStreamReference) -> windows::core::Result<Vec<u8>> {
    let stream = picture.OpenReadAsync()?.join()?;
    let size = u32::try_from(stream.Size()?).unwrap_or(u32::MAX).min(MOST_COVER);
    let reader = DataReader::CreateDataReader(&stream)?;
    let read = reader.LoadAsync(size)?.join()?;
    let mut file = vec![0; read as usize];
    reader.ReadBytes(&mut file)?;
    Ok(file)
}

/// The program's name from what Windows calls it: "Spotify.exe", "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" or
/// "C:\…\vlc.exe".
fn app_name(id: &str) -> String {
    let last = id.rsplit(['!', '\\', '/']).next().unwrap_or(id);
    let last = last.strip_suffix(".exe").or_else(|| last.strip_suffix(".EXE")).unwrap_or(last);
    let known = [("chrome", "Chrome"), ("msedge", "Edge"), ("firefox", "Firefox"), ("308046B0AF4A39CB", "Firefox"), ("brave", "Brave"), ("vlc", "VLC"), ("Microsoft.ZuneMusic", "Media Player")];
    if let Some((_, name)) = known.iter().find(|(part, _)| id.contains(part) || last.eq_ignore_ascii_case(part)) {
        return name.to_string();
    }
    let mut letters = last.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_initial_look_retries_without_a_cover_or_subscription() {
        let now = Instant::now();
        let scheduled = retry_failed_look(true, now);
        assert_eq!(look_wait(true, scheduled, false, now), Some(LOOK_AGAIN));
        assert_eq!(look_wait(true, scheduled, false, now + LOOK_AGAIN), Some(Duration::ZERO));
        assert_eq!(look_wait(false, scheduled, true, now), None);
        assert_eq!(look_wait(true, retry_failed_look(false, now), false, now), None);
        assert_eq!(look_wait(true, None, true, now), Some(LOOK_AGAIN));
    }

    #[test]
    fn programs_have_names_people_know() {
        assert_eq!(app_name("Spotify.exe"), "Spotify");
        assert_eq!(app_name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(app_name("Chrome"), "Chrome");
        assert_eq!(app_name(r"C:\Program Files\VideoLAN\VLC\vlc.exe"), "VLC");
        assert_eq!(app_name("308046B0AF4A39CB"), "Firefox");
        assert_eq!(app_name("foobar2000.exe"), "Foobar2000");
    }

    #[test]
    fn only_a_jump_is_news() {
        let media = |position, playing| Media { players: vec![Player { id: "a".into(), position: Some(position), playing, ..Player::default() }] };
        assert!(!differs(&media(1000, true), &media(6000, true)));
        assert!(differs(&media(1000, false), &media(6000, false)));
        assert!(differs(&media(1000, true), &media(1000, false)));
    }
}
