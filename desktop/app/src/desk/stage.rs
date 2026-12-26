//! What a phone sees of this PC and does to it: the screen it looks at, captured and encoded, and the hands that touch it.
//! All on a thread of its own, as the desktop may ask the person first, and an encoder takes a moment to start.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use lumen_link::message::Remote as Asked;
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
    while let Some(mut job) = waiting.take().or_else(|| queue.recv().ok()) {
        // Only the last of several places the pointer was sent to matters.
        while let Job::Touch(Asked::At { .. }) = job {
            match queue.try_recv() {
                Ok(next @ Job::Touch(Asked::At { .. })) => job = next,
                Ok(next) => {
                    waiting = Some(next);
                    break;
                }
                Err(_) => break,
            }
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
