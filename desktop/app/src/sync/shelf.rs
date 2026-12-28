//! What linked phones hold that this PC shows: photos, folders and texts. A page that shows some of it has it asked for
//! over the phone's data connection. It is kept in memory while the phone is linked, and never written to disk.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::ColorImage;
use lumen_link::data::{Answer, Ask, Conversation, Entry, Person, Photo, Text, What};
use tokio::sync::Notify;

use super::data::{Data, Door, Trouble};

/// How much is asked for at once.
const PHOTOS: u32 = 120;
const CONVERSATIONS: u32 = 200;
const TEXTS: u32 = 60;
/// How long a connection stays open for the next question.
const LINGER: Duration = Duration::from_secs(20);
/// The largest picture taken from a phone to look at.
const MOST_PICTURE: usize = 12 * 1024 * 1024;
/// How many small pictures are kept as they came, and how many may wait.
const PICTURES_KEPT: usize = 1500;
const PICTURES_WAITING: usize = 300;

/// Some of what a phone has, as far as this PC knows it.
#[derive(Clone, Debug)]
pub struct List<T> {
    pub items: Arc<Vec<T>>,
    /// The phone has more of it.
    pub more: bool,
    pub loading: bool,
    /// Why there is nothing, or nothing new.
    pub trouble: Option<String>,
    /// It was never asked for, or something changed since.
    stale: bool,
    /// It came at least once.
    pub known: bool,
}

impl<T> Default for List<T> {
    fn default() -> Self {
        List { items: Arc::default(), more: false, loading: false, trouble: None, stale: true, known: false }
    }
}

impl<T: Clone> List<T> {
    /// Whether to ask now, for something that is shown.
    fn ask(&mut self) -> bool {
        let ask = self.stale && !self.loading;
        if ask {
            (self.stale, self.loading) = (false, true);
        }
        ask
    }

    /// Takes in an answer. `join` puts it together with what is here already.
    fn take(&mut self, result: Result<(Vec<T>, bool), String>, join: impl FnOnce(&mut Vec<T>, Vec<T>, &mut bool, bool)) {
        self.loading = false;
        match result {
            Ok((items, more)) => {
                join(Arc::make_mut(&mut self.items), items, &mut self.more, more);
                (self.trouble, self.known) = (None, true);
            }
            Err(trouble) => self.trouble = Some(trouble),
        }
    }
}

/// Puts the newest page in front of the older ones that are here, when they meet.
fn newest_first<T: Clone>(id: impl Fn(&T) -> String) -> impl FnOnce(&mut Vec<T>, Vec<T>, &mut bool, bool) {
    move |here, mut page, had_more, more| {
        let meets = page.last().and_then(|last| here.iter().position(|item| id(item) == id(last)));
        match meets {
            Some(at) => page.extend(here.drain(at + 1..)),
            None => *had_more = more,
        }
        *here = page;
    }
}

/// Puts the newest page behind the older ones that are here, when they meet.
fn newest_last<T: Clone>(id: impl Fn(&T) -> String) -> impl FnOnce(&mut Vec<T>, Vec<T>, &mut bool, bool) {
    move |here, page, had_more, more| {
        match page.first().and_then(|first| here.iter().position(|item| id(item) == id(first))) {
            Some(at) => here.truncate(at),
            None => {
                here.clear();
                *had_more = more;
            }
        }
        here.extend(page);
    }
}

/// How large a picture may be: as large as it was asked for.
fn side(what: &What) -> u32 {
    match what {
        What::Thumbnail { side, .. } | What::Wallpaper { side, .. } => *side,
        _ => u32::MAX,
    }
}

/// A small picture of a photo, or of the wallpaper.
pub enum Picture {
    /// On its way.
    Waiting,
    /// Here it is, once: keep it while it is shown, and ask again later.
    Ready(ColorImage),
    /// The phone has none.
    None,
}

#[derive(Default)]
struct Pictures {
    /// As they came from the phone.
    files: HashMap<What, Arc<Vec<u8>>>,
    /// In the order they came.
    order: VecDeque<What>,
    ready: HashMap<What, ColorImage>,
    none: HashSet<What>,
    /// The ones to get, with when a page last showed their place, and the order they were first asked for in.
    waiting: HashMap<What, (u64, u64)>,
    count: u64,
}

impl Pictures {
    /// The next one to get: what is on the screen now comes before what was scrolled past.
    fn next(&mut self) -> Option<What> {
        let next = self.waiting.iter().max_by_key(|(_, (shown, order))| (*shown, std::cmp::Reverse(*order))).map(|(what, _)| what.clone())?;
        self.waiting.remove(&next);
        Some(next)
    }

    fn keep(&mut self, what: What, file: Arc<Vec<u8>>) {
        if self.files.insert(what.clone(), file).is_none() {
            self.order.push_back(what);
        }
        while self.order.len() > PICTURES_KEPT {
            if let Some(oldest) = self.order.pop_front() {
                self.files.remove(&oldest);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Job {
    Photos { before: Option<String> },
    Folder { path: String },
    Conversations,
    Texts { conversation: String, before: Option<u64> },
    Say { to: String, text: String },
    People { search: String },
}

/// What one phone holds.
#[derive(Default)]
struct Held {
    photos: List<Photo>,
    folders: HashMap<String, List<Entry>>,
    conversations: List<Conversation>,
    texts: HashMap<String, List<Text>>,
    /// Who was looked for last, and who was found.
    people: (String, List<Person>),
    /// How the texts sent from here went, for the page to say.
    sent: VecDeque<(String, Result<(), String>)>,
    pictures: Pictures,
    jobs: VecDeque<Job>,
    /// The connections for questions and for pictures are open, or being opened.
    asking: bool,
    drawing: bool,
    wake: Arc<Notify>,
}

type Doors = Arc<dyn Fn(&str) -> Option<Door> + Send + Sync>;

pub struct Shelf {
    phones: Mutex<HashMap<String, Held>>,
    runtime: tokio::runtime::Handle,
    doors: Doors,
    /// Something new is here to show.
    changed: Arc<dyn Fn() + Send + Sync>,
    frame: std::sync::atomic::AtomicU64,
}

impl Shelf {
    pub fn new(runtime: tokio::runtime::Handle, doors: Doors, changed: Arc<dyn Fn() + Send + Sync>) -> Arc<Shelf> {
        Arc::new(Shelf { phones: Mutex::default(), runtime, doors, changed, frame: Default::default() })
    }

    /// Only these phones are linked now. What the others hold is forgotten.
    pub fn linked(&self, phones: &[String]) {
        self.phones.lock().unwrap().retain(|phone, held| {
            let keep = phones.contains(phone);
            if !keep {
                held.jobs.clear();
                held.wake.notify_waiters();
            }
            keep
        });
    }

    /// A page is about to be drawn: pictures it shows now come before those it showed earlier.
    pub fn frame(&self) {
        self.frame.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn with<T>(self: &Arc<Self>, phone: &str, work: impl FnOnce(&mut Held) -> T) -> T {
        let (result, ask) = {
            let mut phones = self.phones.lock().unwrap();
            let held = phones.entry(phone.to_string()).or_default();
            let result = work(held);
            let (ask, draw) = (!held.jobs.is_empty(), !held.pictures.waiting.is_empty());
            if ask || draw {
                held.wake.notify_waiters();
            }
            (result, (ask && !std::mem::replace(&mut held.asking, true), draw && !std::mem::replace(&mut held.drawing, true)))
        };
        if ask.0 {
            self.runtime.spawn(Arc::clone(self).answer(phone.to_string()));
        }
        if ask.1 {
            self.runtime.spawn(Arc::clone(self).draw(phone.to_string()));
        }
        result
    }

    /// The phone's photos and videos, the newest first.
    pub fn photos(self: &Arc<Self>, phone: &str) -> List<Photo> {
        self.with(phone, |held| {
            if held.photos.ask() {
                held.jobs.push_back(Job::Photos { before: None });
            }
            held.photos.clone()
        })
    }

    pub fn more_photos(self: &Arc<Self>, phone: &str) {
        self.with(phone, |held| {
            if held.photos.more && !held.photos.loading {
                held.photos.loading = true;
                held.jobs.push_back(Job::Photos { before: held.photos.items.last().map(|photo| photo.id.clone()) });
            }
        });
    }

    /// What is in a folder of the phone; an empty path is where its folders start.
    pub fn folder(self: &Arc<Self>, phone: &str, path: &str) -> List<Entry> {
        self.with(phone, |held| {
            let folder = held.folders.entry(path.to_string()).or_default();
            if folder.ask() {
                held.jobs.push_back(Job::Folder { path: path.to_string() });
            }
            folder.clone()
        })
    }

    /// The phone's conversations, the one with the latest text first.
    pub fn conversations(self: &Arc<Self>, phone: &str) -> List<Conversation> {
        self.with(phone, |held| {
            if held.conversations.ask() {
                held.jobs.push_back(Job::Conversations);
            }
            held.conversations.clone()
        })
    }

    /// A conversation's texts, the latest last.
    pub fn texts(self: &Arc<Self>, phone: &str, conversation: &str) -> List<Text> {
        self.with(phone, |held| {
            let texts = held.texts.entry(conversation.to_string()).or_default();
            if texts.ask() {
                held.jobs.push_back(Job::Texts { conversation: conversation.to_string(), before: None });
            }
            texts.clone()
        })
    }

    pub fn older_texts(self: &Arc<Self>, phone: &str, conversation: &str) {
        self.with(phone, |held| {
            let Some(texts) = held.texts.get_mut(conversation).filter(|texts| texts.more && !texts.loading) else { return };
            texts.loading = true;
            let before = texts.items.first().map(|text| text.time);
            held.jobs.push_back(Job::Texts { conversation: conversation.to_string(), before });
        });
    }

    /// People in the phone's contacts who fit `search`.
    pub fn people(self: &Arc<Self>, phone: &str, search: &str) -> List<Person> {
        self.with(phone, |held| {
            if held.people.0 != search {
                // The earlier ones stay until the new ones are here.
                held.people.0 = search.to_string();
                held.people.1.loading = true;
                held.jobs.retain(|job| !matches!(job, Job::People { .. }));
                held.jobs.push_back(Job::People { search: search.to_string() });
            }
            held.people.1.clone()
        })
    }

    pub fn send_text(self: &Arc<Self>, phone: &str, to: &str, text: &str) {
        self.with(phone, |held| held.jobs.push_back(Job::Say { to: to.into(), text: text.into() }));
    }

    /// How a text that was sent from here went, once each: to whom, and why not when it did not work.
    pub fn sent(&self, phone: &str) -> Option<(String, Result<(), String>)> {
        self.phones.lock().unwrap().get_mut(phone)?.sent.pop_front()
    }

    /// A text came in, went out or was read on the phone.
    pub fn texts_changed(&self, phone: &str) {
        if let Some(held) = self.phones.lock().unwrap().get_mut(phone) {
            held.conversations.stale = true;
            held.texts.values_mut().for_each(|texts| texts.stale = true);
        }
        (self.changed)();
    }

    /// Asks for the photos anew: a page with them opens, or the person wants to see new ones.
    pub fn renew_photos(&self, phone: &str) {
        if let Some(held) = self.phones.lock().unwrap().get_mut(phone) {
            held.photos.stale = true;
            held.pictures.none.clear();
        }
    }

    /// Clears remembered wallpaper misses so a changed setting or permission retries without reconnecting.
    pub fn renew_wallpaper(&self, phone: &str) {
        if let Some(held) = self.phones.lock().unwrap().get_mut(phone) {
            held.pictures.none.retain(|what| !matches!(what, What::Wallpaper { .. }));
        }
    }

    pub fn renew_folder(&self, phone: &str, path: &str) {
        if let Some(folder) = self.phones.lock().unwrap().get_mut(phone).and_then(|held| held.folders.get_mut(path)) {
            folder.stale = true;
        }
    }

    /// Asks for everything about texts anew, after it did not work.
    pub fn renew_texts(&self, phone: &str) {
        self.texts_changed(phone);
    }

    /// The phone's picture of a photo or video (`What::Thumbnail`), or of its wallpaper.
    pub fn picture(self: &Arc<Self>, phone: &str, what: &What) -> Picture {
        let frame = self.frame.load(std::sync::atomic::Ordering::Relaxed);
        self.with(phone, |held| {
            let pictures = &mut held.pictures;
            if let Some(ready) = pictures.ready.remove(what) {
                return Picture::Ready(ready);
            }
            if pictures.none.contains(what) {
                return Picture::None;
            }
            enqueue(pictures, what, frame);
            Picture::Waiting
        })
    }

    /// The raw bytes of a small picture once fetched; queues a fetch when not yet here.
    pub fn file(self: &Arc<Self>, phone: &str, what: &What) -> Option<Arc<Vec<u8>>> {
        let frame = self.frame.load(std::sync::atomic::Ordering::Relaxed);
        self.with(phone, |held| {
            let pictures = &mut held.pictures;
            if let Some(file) = pictures.files.get(what) {
                return Some(Arc::clone(file));
            }
            if !pictures.none.contains(what) {
                enqueue(pictures, what, frame);
            }
            None
        })
    }

    /// The file of a small picture, straight from the phone: to copy it.
    pub async fn picture_file(&self, phone: &str, id: &str, side: u32) -> Result<Arc<Vec<u8>>, Trouble> {
        let mut data = None;
        let file = self.bring(phone, &mut data, &What::Thumbnail { id: id.into(), side }).await;
        if let Some(data) = data {
            data.close().await;
        }
        file
    }

    /// Changes what is held of a phone, if it still is.
    fn change(&self, phone: &str, change: impl FnOnce(&mut Held)) {
        if let Some(held) = self.phones.lock().unwrap().get_mut(phone) {
            change(held);
        }
        (self.changed)();
    }

    /// Asks what waits to be asked, one after the other, and a while longer in case there is more.
    async fn answer(self: Arc<Self>, phone: String) {
        let mut data: Option<Data> = None;
        loop {
            let wake = {
                let mut phones = self.phones.lock().unwrap();
                let Some(held) = phones.get_mut(&phone) else { break };
                match held.jobs.pop_front() {
                    Some(job) => Ok(job),
                    None if data.is_none() => {
                        held.asking = false;
                        break;
                    }
                    None => Err(Arc::clone(&held.wake)),
                }
            };
            match wake {
                Ok(job) => {
                    let result = self.ask(&phone, &mut data, &job).await;
                    if matches!(result, Err(Trouble::Broken(_))) {
                        data = None;
                    }
                    self.change(&phone, |held| settle(held, job, result));
                }
                Err(wake) => {
                    let woken = wake.notified();
                    // Something may have come between looking and waiting.
                    let idle = self.phones.lock().unwrap().get(&phone).is_none_or(|held| held.jobs.is_empty());
                    if idle && tokio::time::timeout(LINGER, woken).await.is_err() {
                        if let Some(data) = data.take() {
                            data.close().await;
                        }
                    }
                }
            }
        }
    }

    async fn ask(&self, phone: &str, data: &mut Option<Data>, job: &Job) -> Result<Answer, Trouble> {
        let ask = match job.clone() {
            Job::Photos { before } => Ask::Photos { before, count: PHOTOS },
            Job::Folder { path } => Ask::Folder { path },
            Job::Conversations => Ask::Conversations { count: CONVERSATIONS },
            Job::Texts { conversation, before } => Ask::Texts { conversation, before, count: TEXTS },
            Job::Say { to, text } => Ask::Text { to, text },
            Job::People { search } => Ask::People { search },
        };
        // The phone may have closed a connection that was idle; a text is only sent once, so it gets a new one.
        let kept = data.is_some() && !matches!(job, Job::Say { .. });
        if !kept {
            *data = Some(self.open(phone).await?);
        }
        match data.as_mut().expect("just opened").ask(&ask).await {
            Err(Trouble::Broken(_)) if kept => {
                *data = Some(self.open(phone).await?);
                data.as_mut().expect("just opened").ask(&ask).await
            }
            result => result,
        }
    }

    async fn open(&self, phone: &str) -> Result<Data, Trouble> {
        let door = (self.doors)(phone).ok_or_else(|| Trouble::Broken("the phone is not linked".into()))?;
        Data::open(&door).await
    }

    /// Gets the pictures that wait, those on the screen first.
    async fn draw(self: Arc<Self>, phone: String) {
        let mut data: Option<Data> = None;
        let mut failures = 0;
        loop {
            let next = {
                let mut phones = self.phones.lock().unwrap();
                let Some(held) = phones.get_mut(&phone) else { break };
                match held.pictures.next() {
                    Some(what) => {
                        let file = held.pictures.files.get(&what).cloned();
                        Ok((what, file))
                    }
                    None if data.is_none() => {
                        held.drawing = false;
                        break;
                    }
                    None => Err(Arc::clone(&held.wake)),
                }
            };
            let (what, file) = match next {
                Ok(next) => next,
                Err(wake) => {
                    let woken = wake.notified();
                    let idle = self.phones.lock().unwrap().get(&phone).is_none_or(|held| held.pictures.waiting.is_empty());
                    if idle && tokio::time::timeout(LINGER, woken).await.is_err() {
                        if let Some(data) = data.take() {
                            data.close().await;
                        }
                    }
                    continue;
                }
            };
            let file = match file {
                Some(file) => Ok(file),
                None => self.bring(&phone, &mut data, &what).await,
            };
            let picture = match file {
                Ok(file) => {
                    failures = 0;
                    let decode = Arc::clone(&file);
                    let side = side(&what);
                    let picture = tokio::task::spawn_blocking(move || unpack(&decode, side)).await.ok().flatten();
                    picture.map(|picture| (file, picture))
                }
                Err(Trouble::Broken(error)) => {
                    data = None;
                    failures += 1;
                    log::debug!("No small picture from the phone: {error}");
                    if failures < 3 {
                        // Asked for again by the page while it shows the place.
                        self.change(&phone, |_| {});
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue;
                    }
                    None
                }
                Err(_) => None,
            };
            self.change(&phone, |held| match picture {
                Some((file, picture)) => {
                    held.pictures.keep(what.clone(), file);
                    held.pictures.ready.insert(what, picture);
                }
                None => {
                    held.pictures.none.insert(what);
                }
            });
        }
    }

    async fn bring(&self, phone: &str, data: &mut Option<Data>, what: &What) -> Result<Arc<Vec<u8>>, Trouble> {
        let kept = data.is_some();
        if !kept {
            *data = Some(self.open(phone).await?);
        }
        let file = match data.as_mut().expect("just opened").whole(what.clone(), MOST_PICTURE).await {
            Err(Trouble::Broken(_)) if kept => {
                *data = Some(self.open(phone).await?);
                data.as_mut().expect("just opened").whole(what.clone(), MOST_PICTURE).await
            }
            result => result,
        };
        file.map(Arc::new)
    }
}

fn enqueue(pictures: &mut Pictures, what: &What, frame: u64) {
    match pictures.waiting.get_mut(what) {
        Some((shown, _)) => *shown = frame,
        None => {
            pictures.count += 1;
            let count = pictures.count;
            pictures.waiting.insert(what.clone(), (frame, count));
            if pictures.waiting.len() > PICTURES_WAITING {
                let oldest = pictures.waiting.iter().min_by_key(|(_, (shown, order))| (*shown, *order)).map(|(what, _)| what.clone());
                oldest.and_then(|oldest| pictures.waiting.remove(&oldest));
            }
        }
    }
}

const ODD: &str = "The phone answered something else. Is PhoneDeskSync up to date there?";

/// Puts the answer to `job` where it belongs.
fn settle(held: &mut Held, job: Job, result: Result<Answer, Trouble>) {
    let said = result.map_err(|trouble| trouble.to_string());
    match job {
        Job::Photos { before } => {
            let page = said.and_then(|answer| if let Answer::Photos { photos, more } = answer { Ok((photos, more)) } else { Err(ODD.to_string()) });
            match before {
                None => held.photos.take(page, newest_first(|photo: &Photo| photo.id.clone())),
                Some(_) => held.photos.take(page, |here, page, had_more, more| {
                    here.extend(page);
                    *had_more = more;
                }),
            }
        }
        Job::Folder { path } => {
            let entries = said.and_then(|answer| if let Answer::Folder { entries, more } = answer { Ok((entries, more)) } else { Err(ODD.to_string()) });
            held.folders.entry(path).or_default().take(entries, |here, entries, had_more, more| (*here, *had_more) = (entries, more));
        }
        Job::Conversations => {
            let list = said.and_then(|answer| if let Answer::Conversations { conversations } = answer { Ok((conversations, false)) } else { Err(ODD.to_string()) });
            held.conversations.take(list, |here, list, _, _| *here = list);
        }
        Job::Texts { conversation, before } => {
            let page = said.and_then(|answer| if let Answer::Texts { texts, more } = answer { Ok((texts, more)) } else { Err(ODD.to_string()) });
            let texts = held.texts.entry(conversation).or_default();
            match before {
                None => texts.take(page, newest_last(|text: &Text| text.id.clone())),
                Some(_) => texts.take(page, |here, mut page, had_more, more| {
                    page.append(here);
                    *here = page;
                    *had_more = more;
                }),
            }
        }
        Job::Say { to, .. } => {
            let sent = said.and_then(|answer| if answer == Answer::Sent { Ok(()) } else { Err(ODD.to_string()) });
            held.sent.push_back((to, sent));
            held.conversations.stale = true;
            held.texts.values_mut().for_each(|texts| texts.stale = true);
        }
        Job::People { search } => {
            if held.people.0 == search {
                let people = said.and_then(|answer| if let Answer::People { people } = answer { Ok((people, false)) } else { Err(ODD.to_string()) });
                held.people.1.take(people, |here, people, _, _| *here = people);
            }
        }
    }
}

/// A picture from a phone as the window draws it, no larger than `side`. `None` when it is not one.
pub fn unpack(file: &[u8], side: u32) -> Option<ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(file)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(16_384), Some(16_384), Some(256 * 1024 * 1024));
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    if picture.width() > side || picture.height() > side {
        picture = picture.thumbnail(side, side);
    }
    let picture = picture.into_rgb8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(ColorImage::from_rgb(size, picture.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::data::pretend_phone;
    use lumen::pretend::Pretend;
    use lumen_link::data::Why;

    struct Pair {
        root: std::path::PathBuf,
        phone: Arc<Pretend>,
        shelf: Arc<Shelf>,
    }

    impl Drop for Pair {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    async fn pair(name: &str) -> Pair {
        let root = std::env::temp_dir().join(format!("lumen-shelf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (phone, door) = pretend_phone(&root).await;
        let shelf = Shelf::new(tokio::runtime::Handle::current(), Arc::new(move |id| (id == "phone-1").then(|| door.clone())), Arc::new(|| {}));
        Pair { root, phone, shelf }
    }

    /// Asks again, as a page does with every frame, until `done` is content.
    async fn until<T>(look: impl Fn() -> T, done: impl Fn(&T) -> bool) -> T {
        for _ in 0..1000 {
            let seen = look();
            if done(&seen) {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("it never came");
    }

    fn photo(pair: &Pair, number: u32) {
        let picture = image::RgbImage::from_pixel(40, 30, image::Rgb([number as u8, 80, 120]));
        let path = pair.root.join(format!("DCIM/Camera/IMG_{number:04}.png"));
        picture.save(&path).unwrap();
        let time = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + u64::from(number));
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn photos_come_a_page_at_a_time_and_new_ones_go_in_front() {
        let pair = pair("photos").await;
        for number in 0..200 {
            photo(&pair, number);
        }
        let look = || pair.shelf.photos("phone-1");
        let first = until(look, |photos| photos.known).await;
        assert_eq!((first.items.len(), first.more, first.items[0].name.as_str()), (PHOTOS as usize, true, "IMG_0199.png"));
        pair.shelf.more_photos("phone-1");
        let all = until(look, |photos| !photos.loading).await;
        assert_eq!((all.items.len(), all.more), (200, false));

        photo(&pair, 200);
        std::fs::remove_file(pair.root.join("DCIM/Camera/IMG_0199.png")).unwrap();
        pair.shelf.renew_photos("phone-1");
        let anew = until(look, |photos| photos.items[0].name == "IMG_0200.png").await;
        let mut names: Vec<&str> = anew.items.iter().map(|photo| photo.name.as_str()).collect();
        assert_eq!((names.len(), names[1], anew.more), (200, "IMG_0198.png", false), "the older ones stay");
        names.dedup();
        assert_eq!(names.len(), 200, "none is there twice");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn small_pictures_come_once_and_then_from_memory() {
        let pair = pair("pictures").await;
        photo(&pair, 7);
        std::fs::write(pair.root.join("DCIM/Camera/broken.png"), b"no picture").unwrap();
        let get = |id: &str| {
            let (shelf, id) = (Arc::clone(&pair.shelf), id.to_string());
            async move {
                until(|| shelf.picture("phone-1", &What::Thumbnail { id: id.clone(), side: 20 }), |picture| !matches!(picture, Picture::Waiting)).await
            }
        };
        let Picture::Ready(picture) = get("IMG_0007.png").await else { panic!("no picture") };
        assert_eq!((picture.resolution(), picture.pixels()[0]), ([20, 15], egui::Color32::from_rgb(7, 80, 120)));
        assert!(matches!(get("broken.png").await, Picture::None));
        assert!(matches!(get("gone.png").await, Picture::None));
        std::fs::remove_file(pair.root.join("DCIM/Camera/IMG_0007.png")).unwrap();
        assert!(matches!(get("IMG_0007.png").await, Picture::Ready(_)), "from memory");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wallpaper_is_the_one_with_its_number() {
        let pair = pair("wallpaper").await;
        image::RgbImage::from_pixel(90, 200, image::Rgb([200, 80, 40])).save(pair.root.join("wallpaper-7.jpg")).unwrap();
        let get = |id: u32| {
            let shelf = Arc::clone(&pair.shelf);
            async move { until(|| shelf.picture("phone-1", &What::Wallpaper { id, side: 100 }), |picture| !matches!(picture, Picture::Waiting)).await }
        };
        let Picture::Ready(picture) = get(7).await else { panic!("no wallpaper") };
        assert_eq!(picture.resolution(), [45, 100]);
        assert!(matches!(get(8).await, Picture::None), "the phone has another one by now");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wallpaper_file_is_fetched_and_cached() {
        let pair = pair("wallpaper-file").await;
        let wp = What::Wallpaper { id: 7, side: 640 };
        image::RgbImage::from_pixel(90, 200, image::Rgb([200, 80, 40])).save(pair.root.join("wallpaper-7.jpg")).unwrap();
        assert!(pair.shelf.file("phone-1", &wp).is_none());
        let first = until(|| pair.shelf.file("phone-1", &wp), Option::is_some).await.unwrap();
        assert!(!first.is_empty());
        let second = pair.shelf.file("phone-1", &wp).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_wallpaper_is_asked_again_after_renew() {
        let pair = pair("wallpaper-renew").await;
        let wp = What::Wallpaper { id: 9, side: 100 };
        let missing_thumb = What::Thumbnail { id: "missing".into(), side: 20 };
        let get = |what: What| {
            let shelf = Arc::clone(&pair.shelf);
            async move { until(|| shelf.picture("phone-1", &what), |picture| !matches!(picture, Picture::Waiting)).await }
        };
        assert!(matches!(get(wp.clone()).await, Picture::None));
        assert!(matches!(get(missing_thumb.clone()).await, Picture::None));
        image::RgbImage::from_pixel(90, 200, image::Rgb([200, 80, 40])).save(pair.root.join("wallpaper-9.jpg")).unwrap();
        pair.shelf.renew_wallpaper("phone-1");
        let Picture::Ready(picture) = get(wp).await else { panic!("wallpaper did not retry after renew") };
        assert_eq!(picture.resolution(), [45, 100]);
        assert!(matches!(pair.shelf.picture("phone-1", &missing_thumb), Picture::None), "thumbnail miss stays cached");
    }

    #[test]
    fn what_is_on_the_screen_comes_first() {
        let mut pictures = Pictures::default();
        let what = |id: &str| What::Thumbnail { id: id.into(), side: 1 };
        for (name, shown, order) in [("scrolled past", 1, 1), ("second", 5, 3), ("first", 5, 2)] {
            pictures.waiting.insert(what(name), (shown, order));
        }
        let order: Vec<What> = std::iter::from_fn(|| pictures.next()).collect();
        assert_eq!(order, ["first", "second", "scrolled past"].map(what));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_text_is_sent_once_and_shows_in_its_conversation() {
        let pair = pair("texts").await;
        let list = until(|| pair.shelf.conversations("phone-1"), |list| list.known).await;
        assert_eq!(list.items[0].people[0].name, "Ana Pereira");
        let look = || pair.shelf.texts("phone-1", "1");
        let before = until(look, |texts| texts.known).await;
        assert_eq!(before.items.last().unwrap().text, "See you there!");
        pair.shelf.send_text("phone-1", "+351 912 345 678", "On my way");
        assert_eq!(until(|| pair.shelf.sent("phone-1"), Option::is_some).await, Some(("+351 912 345 678".into(), Ok(()))));
        let after = until(look, |texts| texts.items.len() > before.items.len()).await;
        assert_eq!(after.items.last().unwrap().text, "On my way");
        assert_eq!(pair.phone.texts.lock().unwrap().iter().filter(|(_, text)| text.text == "On my way").count(), 1);

        let people = until(|| pair.shelf.people("phone-1", "rui"), |people| people.known && !people.loading).await;
        assert_eq!(people.items[0].name, "Rui Costa");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_the_phone_refuses_is_said_and_can_be_asked_again() {
        let pair = pair("refused").await;
        *pair.phone.refuses.lock().unwrap() = Some(Why::NotAllowed);
        let look = || pair.shelf.folder("phone-1", "");
        let refused = until(look, |folder| folder.trouble.is_some()).await;
        assert!(refused.trouble.unwrap().contains("permission"));
        *pair.phone.refuses.lock().unwrap() = None;
        pair.shelf.renew_folder("phone-1", "");
        let folder = until(look, |folder| folder.known).await;
        assert!(folder.trouble.is_none() && !folder.items.is_empty());
        pair.shelf.linked(&[]);
        assert!(pair.shelf.phones.lock().unwrap().is_empty(), "nothing is kept of a phone that is gone");
    }

    #[test]
    fn pages_join_where_they_meet() {
        let same = |number: &i32| number.to_string();
        let (mut here, mut more) = (vec![5, 4, 3, 2], true);
        newest_first(same)(&mut here, vec![6, 5, 4], &mut more, false);
        assert_eq!((here.clone(), more), (vec![6, 5, 4, 3, 2], true));
        newest_first(same)(&mut here, vec![20, 19], &mut more, false);
        assert_eq!((here, more), (vec![20, 19], false), "too much is new: start over");
        let (mut here, mut more) = (vec![1, 2, 3, 4], true);
        newest_last(same)(&mut here, vec![3, 4, 5], &mut more, false);
        assert_eq!((here, more), (vec![1, 2, 3, 4, 5], true));
    }
}
