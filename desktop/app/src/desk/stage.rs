//! What a phone sees of this PC and does to it: the screen it looks at, captured and encoded, and the hands that touch it.
//! All on a thread of its own, as the desktop may ask the person first, and an encoder takes a moment to start.

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_link::message::{Button, Remote as Asked};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use super::Screen;
use crate::gfx::Gpu;
use crate::present::limits::Quality;
use crate::present::Presenter;
use crate::store::Store;
use crate::sync::remote::{open_hands, Hold};

enum Job {
    Show(Screen),
    Touch(Asked),
    Keyframe,
    Bitrate(u32),
}

pub enum News {
    /// The person allows it, now or before: these are the screens, the main one first.
    Open(Vec<Screen>),
    /// This one is captured from now on.
    Shows(Screen),
    /// One encoded picture (H.264, Annex B) and its time on a 90 kHz clock.
    Picture(Arc<[u8]>, u64),
    /// Focus landed in an editable text control on the PC; asks the phone to show or hide its keyboard.
    Keyboard(bool),
    /// It ended, or never began, for this reason.
    Over(String),
}

/// Lets go of all that is held down, and stops capturing, when it is dropped.
pub struct Stage {
    jobs: Sender<Job>,
    pub news: UnboundedReceiver<News>,
}

impl Stage {
    pub fn open(store: Arc<Store>, gpu: Arc<Gpu>, quality: Quality) -> Stage {
        let (jobs, queue) = channel();
        let (tell, news) = unbounded_channel();
        let told = tell.clone();
        let started = std::thread::Builder::new().name("lumen-desk".into()).spawn(move || {
            #[cfg(windows)]
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            if let Err(why) = work(&store, &gpu, quality, &queue, &tell) {
                let _ = tell.send(News::Over(why));
            }
        });
        if let Err(error) = started {
            let _ = told.send(News::Over(error.to_string()));
        }
        Stage { jobs, news }
    }

    fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    pub fn show(&self, screen: &Screen) {
        self.send(Job::Show(screen.clone()));
    }

    pub fn touch(&self, asked: Asked) {
        self.send(Job::Touch(asked));
    }

    /// The phone lost a picture and asked for a whole one.
    pub fn keyframe(&self) {
        self.send(Job::Keyframe);
    }

    pub fn bitrate(&self, bits: u32) {
        self.send(Job::Bitrate(bits));
    }
}

fn work(store: &Store, gpu: &Arc<Gpu>, mut quality: Quality, queue: &Receiver<Job>, tell: &UnboundedSender<News>) -> Result<(), String> {
    let mut hands = open_hands(store, true)?;
    let screens = hands.screens()?;
    if screens.is_empty() {
        return Err("the desktop gave no screen".into());
    }
    if tell.send(News::Open(screens)).is_err() {
        // The phone left while the person was asked.
        return Ok(());
    }
    let mut hold = Hold::default();
    let mut presenter: Option<Presenter> = None;
    let mut result = Ok(());
    let mut waiting: Option<Job> = None;
    let mut keyboard_check: Option<Instant> = None;
    loop {
        let next_job = if let Some(job) = waiting.take() {
            Some(job)
        } else if let Some(deadline) = keyboard_check {
            let now = Instant::now();
            if now >= deadline {
                keyboard_check = None;
                if hands.text_input_focused() {
                    let _ = tell.send(News::Keyboard(true));
                }
                continue;
            }
            match queue.recv_timeout(deadline - now) {
                Ok(job) => Some(job),
                Err(RecvTimeoutError::Timeout) => {
                    keyboard_check = None;
                    if hands.text_input_focused() {
                        let _ = tell.send(News::Keyboard(true));
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => None,
            }
        } else {
            queue.recv().ok()
        };
        let Some(mut job) = next_job else { break };
        // Coalesce queued pointer updates: keep only the newest absolute position and sum relative moves and scrolls.
        while matches!(job, Job::Touch(Asked::At { .. } | Asked::Move { .. } | Asked::Scroll { .. })) {
            match queue.try_recv() {
                Ok(next) => match coalesce(&mut job, next) {
                    None => {}
                    Some(other) => {
                        waiting = Some(other);
                        break;
                    }
                },
                Err(_) => break,
            }
        }
        if matches!(job, Job::Touch(Asked::Button { button: Button::Left, down: false })) {
            keyboard_check = Some(Instant::now() + Duration::from_millis(75));
        }
        result = match job {
            Job::Touch(asked) => hold.act(&mut hands, "", asked),
            Job::Show(screen) => {
                // One screen at a time: some graphics cards encode only a few pictures at once.
                presenter = None;
                hands.turn_to(&screen).and_then(|item| begin(gpu, item, quality, tell)).map(|started| {
                    presenter = Some(started);
                    let _ = tell.send(News::Shows(screen));
                })
            }
            Job::Keyframe => {
                presenter.iter().for_each(Presenter::request_keyframe);
                Ok(())
            }
            Job::Bitrate(bits) => {
                quality.bitrate = bits;
                presenter.iter().for_each(|presenter| presenter.set_bitrate(bits));
                Ok(())
            }
        };
        if result.is_err() {
            break;
        }
    }
    hold.release(Some(&mut hands), &[]);
    result
}

fn begin(gpu: &Arc<Gpu>, item: crate::present::capture::Item, quality: Quality, tell: &UnboundedSender<News>) -> Result<Presenter, String> {
    let (pictures, over) = (tell.clone(), tell.clone());
    let picture = move |data, time| pictures.send(News::Picture(data, time)).is_ok();
    let gone = move || drop(over.send(News::Over("the screen went away".into())));
    Presenter::start(gpu, item, quality, picture, gone).map_err(|failure| format!("{}: {}", failure.message, failure.detail))
}

/// Folds `next` into `job` when both are the same kind of pointer update; otherwise returns `next` to run after.
fn coalesce(job: &mut Job, next: Job) -> Option<Job> {
    match (&mut *job, next) {
        (current @ Job::Touch(Asked::At { .. }), next @ Job::Touch(Asked::At { .. })) => {
            *current = next;
            None
        }
        (Job::Touch(Asked::Move { dx, dy }), Job::Touch(Asked::Move { dx: nx, dy: ny })) => {
            *dx += nx;
            *dy += ny;
            None
        }
        (Job::Touch(Asked::Scroll { dx, dy }), Job::Touch(Asked::Scroll { dx: nx, dy: ny })) => {
            *dx += nx;
            *dy += ny;
            None
        }
        (_, other) => Some(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_absolute_and_relative_pointer_jobs() {
        let mut at = Job::Touch(Asked::At { x: 0.1, y: 0.2 });
        assert!(coalesce(&mut at, Job::Touch(Asked::At { x: 0.8, y: 0.9 })).is_none());
        assert!(matches!(at, Job::Touch(Asked::At { x, y }) if (x - 0.8).abs() < 1e-6 && (y - 0.9).abs() < 1e-6));

        let mut mv = Job::Touch(Asked::Move { dx: 3.5, dy: -2.0 });
        assert!(coalesce(&mut mv, Job::Touch(Asked::Move { dx: 1.5, dy: 5.0 })).is_none());
        assert!(matches!(mv, Job::Touch(Asked::Move { dx, dy }) if (dx - 5.0).abs() < 1e-6 && (dy - 3.0).abs() < 1e-6));

        let mut scroll = Job::Touch(Asked::Scroll { dx: 0.0, dy: 1.5 });
        assert!(coalesce(&mut scroll, Job::Touch(Asked::Scroll { dx: -0.5, dy: 2.0 })).is_none());
        assert!(matches!(scroll, Job::Touch(Asked::Scroll { dx, dy }) if (dx + 0.5).abs() < 1e-6 && (dy - 3.5).abs() < 1e-6));

        assert!(coalesce(&mut mv, Job::Touch(Asked::At { x: 0.5, y: 0.5 })).is_some());
        assert!(coalesce(&mut mv, Job::Keyframe).is_some());
    }
}
