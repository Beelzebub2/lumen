//! A phone as this PC's mouse and keyboard, and the commands it may run here. Off until the person turns it on, and
//! asked again with every movement whether it still is.

use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_link::message::{Button, Command, Remote as Asked, KEYS};

use super::hands::Hands;
pub use super::hands::FocusProbe;
use crate::store::{SavedCommand, Settings, Store};

/// The desktop's permission is given back once no phone used it for this long.
const REST: Duration = Duration::from_secs(300);
/// After the desktop said no, a phone's next touch does not ask again at once.
const NO_FOR: Duration = Duration::from_secs(20);
/// The longest text typed in one go.
const MOST_TEXT: usize = 4096;
/// How many commands a phone lists.
pub const MOST_COMMANDS: usize = 24;

enum Job {
    Do { phone: String, asked: Asked },
    /// These phones are linked; the others hold nothing down any more.
    Linked(Vec<String>),
    /// Get the desktop's permission now, while the person is here to give it.
    Ready,
    Stop,
}

pub struct Remote {
    jobs: Mutex<Sender<Job>>,
    store: Arc<Store>,
    /// Why it does not work, for the settings page.
    trouble: Arc<Mutex<Option<String>>>,
}

impl Remote {
    /// `changed` hears that `trouble` says something else.
    pub fn new(store: Arc<Store>, changed: Arc<dyn Fn() + Send + Sync>) -> Remote {
        let (jobs, queue) = channel();
        let trouble = Arc::new(Mutex::new(None));
        {
            let (store, trouble) = (Arc::clone(&store), Arc::clone(&trouble));
            // With the screens at once where phones may see them, so that the desktop asks only one question.
            let open = move || open_hands(&store, store.get().remote_screen);
            let said = move |now: Option<String>| {
                let mut trouble = trouble.lock().unwrap();
                if *trouble != now {
                    if let Some(now) = &now {
                        log::warn!("The phone can't be this PC's mouse and keyboard: {now}");
                    }
                    *trouble = now;
                    drop(trouble);
                    changed();
                }
            };
            let _ = std::thread::Builder::new().name("lumen-remote".into()).spawn(move || work(&queue, open, said));
        }
        Remote { jobs: Mutex::new(jobs), store, trouble }
    }

    fn send(&self, job: Job) {
        let _ = self.jobs.lock().unwrap().send(job);
    }

    /// What a phone asks for. Nothing happens unless the person allows it.
    pub fn ask(&self, phone: &str, asked: Asked) {
        if self.store.get().remote {
            self.send(Job::Do { phone: phone.into(), asked });
        }
    }

    pub fn linked(&self, phones: Vec<String>) {
        self.send(Job::Linked(phones));
    }

    /// The person turned it on or off, or changed what phones may do with it.
    pub fn turned(&self, on: bool) {
        self.send(Job::Stop);
        if on {
            self.send(Job::Ready);
        }
    }

    pub fn trouble(&self) -> Option<String> {
        self.trouble.lock().unwrap().clone()
    }

    /// Runs one of the person's commands. The phone names it by its id; what it is stays here.
    pub fn run(&self, id: &str) {
        let settings = self.store.get();
        if !settings.remote {
            return;
        }
        let Some(command) = settings.commands.iter().find(|command| command.id == id && !command.run.trim().is_empty()) else { return };
        log::info!("A phone runs {:?}", command.name);
        if let Err(error) = crate::system::run_command(&command.run) {
            log::warn!("Could not run {:?}: {error}", command.name);
        }
    }
}

/// Gets the desktop's permission to move the pointer and press keys, and for a phone to see the screens if it `sees`. One
/// at a time, so that the person never has two questions open.
pub fn open_hands(store: &Store, sees: bool) -> Result<Hands, String> {
    static ASKING: Mutex<()> = Mutex::new(());
    let _asking = ASKING.lock().unwrap_or_else(|broken| broken.into_inner());
    let kept = |settings: &Settings| if sees { settings.screen_token.clone() } else { settings.remote_token.clone() };
    let known = kept(&store.get());
    let (hands, token) = Hands::open(known.as_deref(), sees)?;
    if token != known {
        store.update(|settings| *(if sees { &mut settings.screen_token } else { &mut settings.remote_token }) = token);
    }
    Ok(hands)
}

/// The commands as phones hear of them: only their names.
pub fn names(commands: &[SavedCommand]) -> Vec<Command> {
    let whole = commands.iter().filter(|command| !command.name.trim().is_empty() && !command.run.trim().is_empty());
    whole.take(MOST_COMMANDS).map(|command| Command { id: command.id.clone(), name: command.name.trim().to_string() }).collect()
}

/// What moves the pointer and presses keys: the desktop, or a list in tests.
pub trait Input {
    /// Moves the pointer by whole points.
    fn move_by(&mut self, dx: i32, dy: i32) -> Result<(), String>;
    /// Moves the pointer to this part of the screen a phone shows: 0 to 1 from its left and from its top. Nothing happens
    /// while none does.
    fn point_at(&mut self, x: f32, y: f32) -> Result<(), String>;
    /// Turns the wheel; down and right are positive.
    fn scroll(&mut self, dx: f32, dy: f32) -> Result<(), String>;
    fn button(&mut self, button: Button, down: bool) -> Result<(), String>;
    fn text(&mut self, text: &str) -> Result<(), String>;
    /// Presses and lets go of a key with others held down. Both are names the link knows.
    fn key(&mut self, key: &str, with: &[&str]) -> Result<(), String>;
}

/// What is held down, and the parts of a point that are left over.
#[derive(Default)]
pub struct Hold {
    buttons: HashMap<String, BTreeSet<u8>>,
    rest: (f32, f32),
}

const BUTTONS: [Button; 3] = [Button::Left, Button::Right, Button::Middle];

impl Hold {
    /// Does what a phone asks, as far as it makes sense.
    pub fn act(&mut self, input: &mut impl Input, phone: &str, asked: Asked) -> Result<(), String> {
        let sane = |value: f32| if value.is_finite() { value.clamp(-4000.0, 4000.0) } else { 0.0 };
        match asked {
            Asked::Move { dx, dy } => {
                let (x, y) = (self.rest.0 + sane(dx), self.rest.1 + sane(dy));
                let whole = (x.trunc(), y.trunc());
                self.rest = (x - whole.0, y - whole.1);
                if whole != (0.0, 0.0) {
                    input.move_by(whole.0 as i32, whole.1 as i32)?;
                }
            }
            Asked::At { x, y } if x.is_finite() && y.is_finite() => input.point_at(x, y)?,
            Asked::At { .. } => {}
            Asked::Scroll { dx, dy } => input.scroll(sane(dx).clamp(-50.0, 50.0), sane(dy).clamp(-50.0, 50.0))?,
            Asked::Button { button, down } => {
                let Some(index) = BUTTONS.iter().position(|known| *known == button) else { return Ok(()) };
                let held = self.buttons.entry(phone.to_string()).or_default();
                let changed = if down { held.insert(index as u8) } else { held.remove(&(index as u8)) };
                if changed {
                    input.button(button, down)?;
                }
            }
            Asked::Type { text } => {
                let text: String = text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).take(MOST_TEXT).collect();
                if !text.is_empty() {
                    input.text(&text)?;
                }
            }
            Asked::Key { key, with } => {
                let single = key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric();
                if single || KEYS.contains(&key.as_str()) {
                    let with: Vec<&str> = ["ctrl", "alt", "shift", "super"].into_iter().filter(|held| with.iter().any(|name| name == held)).collect();
                    input.key(&key.to_ascii_lowercase(), &with)?;
                }
            }
            Asked::Unknown => {}
        }
        Ok(())
    }

    /// Lets go of what phones hold, except these.
    pub fn release(&mut self, input: Option<&mut impl Input>, except: &[String]) {
        let gone: Vec<String> = self.buttons.keys().filter(|phone| !except.contains(phone)).cloned().collect();
        let held: Vec<u8> = gone.iter().filter_map(|phone| self.buttons.remove(phone)).flatten().collect();
        if let Some(input) = input {
            for index in held {
                let _ = input.button(BUTTONS[usize::from(index)], false);
            }
        }
    }
}

fn work<I: Input>(queue: &Receiver<Job>, open: impl Fn() -> Result<I, String>, said: impl Fn(Option<String>)) {
    let mut input: Option<I> = None;
    let mut hold = Hold::default();
    let mut no_until: Option<Instant> = None;
    let mut waiting: Option<Job> = None;
    loop {
        let job = match waiting.take() {
            Some(job) => job,
            None if input.is_none() => match queue.recv() {
                Ok(job) => job,
                Err(_) => return,
            },
            None => match queue.recv_timeout(REST) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    hold.release(input.as_mut(), &[]);
                    input = None;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            },
        };
        match job {
            Job::Linked(phones) => hold.release(input.as_mut(), &phones),
            Job::Stop => {
                hold.release(input.as_mut(), &[]);
                input = None;
                no_until = None;
                said(None);
            }
            Job::Ready | Job::Do { .. } => {
                let ready = matches!(job, Job::Ready);
                if input.is_none() && (ready || no_until.is_none_or(|until| Instant::now() >= until)) {
                    match open() {
                        Ok(opened) => {
                            input = Some(opened);
                            no_until = None;
                            said(None);
                        }
                        Err(error) => {
                            no_until = Some(Instant::now() + NO_FOR);
                            said(Some(error));
                        }
                    }
                }
                let (Some(hands), Job::Do { phone, mut asked }) = (input.as_mut(), job) else { continue };
                // Movements that piled up become one.
                while let Asked::Move { dx, dy } = &mut asked {
                    match queue.try_recv() {
                        Ok(Job::Do { phone: from, asked: Asked::Move { dx: x, dy: y } }) if from == phone => (*dx, *dy) = (*dx + x, *dy + y),
                        Ok(job) => {
                            waiting = Some(job);
                            break;
                        }
                        Err(_) => break,
                    }
                }
                if let Err(error) = hold.act(hands, &phone, asked) {
                    // The desktop took its permission back, or went away: ask again next time.
                    input = None;
                    no_until = Some(Instant::now() + NO_FOR);
                    hold = Hold::default();
                    said(Some(error));
                }
            }
        }
    }
    hold.release(input.as_mut(), &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes down what it is asked to do.
    #[derive(Clone, Default)]
    struct Notes(Arc<Mutex<Vec<String>>>);

    impl Notes {
        fn note(&self, what: String) -> Result<(), String> {
            self.0.lock().unwrap().push(what);
            Ok(())
        }

        fn all(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Input for Notes {
        fn move_by(&mut self, dx: i32, dy: i32) -> Result<(), String> {
            self.note(format!("move {dx} {dy}"))
        }
        fn point_at(&mut self, x: f32, y: f32) -> Result<(), String> {
            self.note(format!("at {x} {y}"))
        }
        fn scroll(&mut self, dx: f32, dy: f32) -> Result<(), String> {
            self.note(format!("scroll {dx} {dy}"))
        }
        fn button(&mut self, button: Button, down: bool) -> Result<(), String> {
            self.note(format!("{button:?} {}", if down { "down" } else { "up" }))
        }
        fn text(&mut self, text: &str) -> Result<(), String> {
            self.note(format!("text {text:?}"))
        }
        fn key(&mut self, key: &str, with: &[&str]) -> Result<(), String> {
            self.note(format!("key {}{key}", with.iter().map(|held| format!("{held}+")).collect::<String>()))
        }
    }

    #[test]
    fn slow_movements_add_up() {
        let (mut hold, mut notes) = (Hold::default(), Notes::default());
        for _ in 0..5 {
            hold.act(&mut notes, "a", Asked::Move { dx: 0.5, dy: -0.25 }).unwrap();
        }
        hold.act(&mut notes, "a", Asked::Move { dx: f32::NAN, dy: f32::INFINITY }).unwrap();
        assert_eq!(notes.all(), ["move 1 0", "move 1 -1"]);
    }

    #[test]
    fn a_phone_that_goes_lets_go() {
        let (mut hold, mut notes) = (Hold::default(), Notes::default());
        let left = |down| Asked::Button { button: Button::Left, down };
        hold.act(&mut notes, "a", left(true)).unwrap();
        hold.act(&mut notes, "a", left(true)).unwrap();
        hold.release(Some(&mut notes), &["a".into()]);
        hold.release(Some(&mut notes), &[]);
        hold.act(&mut notes, "a", left(false)).unwrap();
        assert_eq!(notes.all(), ["Left down", "Left up"]);
    }

    #[test]
    fn only_known_keys_are_pressed() {
        let (mut hold, mut notes) = (Hold::default(), Notes::default());
        let key = |key: &str, with: &[&str]| Asked::Key { key: key.into(), with: with.iter().map(|name| name.to_string()).collect() };
        for asked in [key("C", &["ctrl"]), key("f5", &[]), key("reboot", &[]), key("é", &[]), key("tab", &["super", "alt", "hyper"])] {
            hold.act(&mut notes, "a", asked).unwrap();
        }
        hold.act(&mut notes, "a", Asked::Type { text: "a\u{1b}[b\n".into() }).unwrap();
        assert_eq!(notes.all(), ["key ctrl+c", "key f5", "key alt+super+tab", "text \"a[b\\n\""]);
    }

    #[test]
    fn a_desktop_that_says_no_is_not_asked_again_at_once() {
        let (jobs, queue) = channel();
        let moves = || Job::Do { phone: "a".into(), asked: Asked::Move { dx: 3.0, dy: 0.0 } };
        for job in [moves(), moves(), moves(), Job::Ready, moves()] {
            jobs.send(job).unwrap();
        }
        drop(jobs);
        let (asked, said, notes) = (Mutex::new(0), Mutex::new(Vec::new()), Notes::default());
        let open = || {
            *asked.lock().unwrap() += 1;
            if *asked.lock().unwrap() == 1 { Err("no".to_string()) } else { Ok(notes.clone()) }
        };
        work(&queue, open, |trouble| said.lock().unwrap().push(trouble));
        assert_eq!(*asked.lock().unwrap(), 2, "once for the phone, once for the person");
        assert_eq!(said.into_inner().unwrap(), [Some("no".to_string()), None]);
        assert_eq!(notes.all(), ["move 3 0"]);
    }

    #[test]
    fn movements_that_pile_up_become_one() {
        let (jobs, queue) = channel();
        let moves = |dx| Job::Do { phone: "a".into(), asked: Asked::Move { dx, dy: 1.0 } };
        for job in [moves(3.0), moves(4.0), Job::Do { phone: "a".into(), asked: Asked::Button { button: Button::Left, down: true } }, moves(5.0)] {
            jobs.send(job).unwrap();
        }
        drop(jobs);
        let notes = Notes::default();
        work(&queue, || Ok(notes.clone()), |_| {});
        assert_eq!(notes.all(), ["move 7 2", "Left down", "move 5 1", "Left up"]);
    }

    #[test]
    fn phones_hear_only_names() {
        let command = |id: &str, name: &str, run: &str| SavedCommand { id: id.into(), name: name.into(), run: run.into() };
        let commands = [command("1", " Lock ", "loginctl lock-session"), command("2", "", "true"), command("3", "Empty", " ")];
        assert_eq!(names(&commands), [Command { id: "1".into(), name: "Lock".into() }]);
    }
}
