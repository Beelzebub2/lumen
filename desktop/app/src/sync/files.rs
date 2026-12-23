//! Files on their way between this PC and its phones. Each phone gets one at a time each way, in the order they were
//! asked for; the Files page shows them, and what came of them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use lumen_link::data::{numbered, safe_folder, safe_name, Place, What};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

use super::data::{Arriving, Data, Door, Trouble};

/// How many finished files the list keeps.
const KEPT: usize = 60;
/// The most files taken from one drop; more is likely a mistake, such as a whole disk.
const MOST: usize = 2000;
/// How often the window hears how far a file is.
const TELL_EVERY: Duration = Duration::from_millis(120);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Going,
    Done,
    Stopped,
    Failed(String),
}

impl State {
    pub fn is_over(&self) -> bool {
        !matches!(self, State::Waiting | State::Going)
    }
}

/// A file on its way, or one that arrived.
#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: u64,
    pub phone: String,
    pub name: String,
    /// From the phone to this PC.
    pub incoming: bool,
    pub size: Option<u64>,
    pub done: u64,
    /// Bytes a second, once there is something to go by.
    pub speed: Option<f64>,
    pub state: State,
    /// Where it is on this PC.
    pub path: Option<PathBuf>,
}

/// What to do for a transfer.
#[derive(Clone, Debug)]
enum Job {
    Send { path: PathBuf, to: Place },
    Fetch { what: What, into: PathBuf },
}

struct Item {
    transfer: Transfer,
    job: Job,
    /// The person stopped it.
    stop: Arc<Notify>,
    /// Files asked for together, to say once that they arrived.
    batch: u64,
}

#[derive(Default)]
struct Inner {
    items: VecDeque<Item>,
    /// Phones that a file goes to (or comes from) now.
    busy: HashSet<(String, bool)>,
    next: u64,
}

/// Files that were asked for together have all gone or come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrived {
    pub phone: String,
    pub incoming: bool,
    /// The ones that made it, by where they are on this PC.
    pub files: Vec<PathBuf>,
    pub failed: usize,
    /// Why the first that failed did.
    pub why: Option<String>,
}

pub enum FilesEvent {
    /// The list shows something new.
    Changed,
    Arrived(Arrived),
}

type Doors = Arc<dyn Fn(&str) -> Option<Door> + Send + Sync>;
type Events = Arc<dyn Fn(FilesEvent) + Send + Sync>;

pub struct Files {
    inner: Mutex<Inner>,
    runtime: tokio::runtime::Handle,
    /// Where a phone answers, while it is linked.
    doors: Doors,
    events: Events,
}

impl Files {
    pub fn new(runtime: tokio::runtime::Handle, doors: Doors, events: Events) -> Arc<Files> {
        Arc::new(Files { inner: Mutex::new(Inner::default()), runtime, doors, events })
    }

    /// Every transfer, the newest first.
    pub fn list(&self) -> Vec<Transfer> {
        self.inner.lock().unwrap().items.iter().rev().map(|item| item.transfer.clone()).collect()
    }

    /// Sends files, and folders with what is in them. They go to Lumen's folder in the phone's downloads, unless
    /// `to` names a folder there. Returns how many files that is.
    pub fn send(self: &Arc<Self>, phone: &str, paths: &[PathBuf], to: Option<&str>) -> usize {
        let mut found = Vec::new();
        for path in paths {
            collect(path, "", &mut found);
        }
        let jobs = found.into_iter().map(|(path, folder)| {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let size = path.metadata().ok().map(|about| about.len());
            let to = match to {
                Some(to) => Place::Path { path: to.into() },
                None => Place::Downloads { folder },
            };
            (name, size, Some(path.clone()), Job::Send { path, to })
        });
        self.add(phone, false, jobs.collect())
    }

    /// Brings files from the phone into a folder of this PC.
    pub fn fetch(self: &Arc<Self>, phone: &str, files: Vec<(String, Option<u64>, What)>, into: &Path) -> usize {
        let jobs = files.into_iter().map(|(name, size, what)| (safe_name(&name), size, None, Job::Fetch { what, into: into.into() }));
        self.add(phone, true, jobs.collect())
    }

    fn add(self: &Arc<Self>, phone: &str, incoming: bool, jobs: Vec<(String, Option<u64>, Option<PathBuf>, Job)>) -> usize {
        let count = jobs.len();
        if count == 0 {
            return 0;
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.next += 1;
            let batch = inner.next;
            for (name, size, path, job) in jobs {
                inner.next += 1;
                let transfer = Transfer { id: inner.next, phone: phone.into(), name, incoming, size, done: 0, speed: None, state: State::Waiting, path };
                inner.items.push_back(Item { transfer, job, stop: Arc::new(Notify::new()), batch });
            }
        }
        self.start(phone, incoming);
        (self.events)(FilesEvent::Changed);
        count
    }

    /// Stops a file on its way; what there was of it is dropped.
    pub fn stop(&self, id: u64) {
        let arrived = {
            let mut inner = self.inner.lock().unwrap();
            let Some(item) = inner.items.iter_mut().find(|item| item.transfer.id == id) else { return };
            match item.transfer.state {
                State::Waiting => {
                    item.transfer.state = State::Stopped;
                    let batch = item.batch;
                    inner.arrived(batch)
                }
                State::Going => {
                    item.stop.notify_one();
                    None
                }
                _ => None,
            }
        };
        if let Some(arrived) = arrived {
            (self.events)(FilesEvent::Arrived(arrived));
        }
        (self.events)(FilesEvent::Changed);
    }

    /// Tries one again that failed or was stopped.
    pub fn again(self: &Arc<Self>, id: u64) {
        let lane = {
            let mut inner = self.inner.lock().unwrap();
            inner.next += 1;
            let batch = inner.next;
            let Some(index) = inner.items.iter().position(|item| item.transfer.id == id) else { return };
            if !matches!(inner.items[index].transfer.state, State::Failed(_) | State::Stopped) {
                return;
            }
            let Some(mut item) = inner.items.remove(index) else { return };
            (item.transfer.state, item.transfer.done, item.transfer.speed, item.batch) = (State::Waiting, 0, None, batch);
            item.stop = Arc::new(Notify::new());
            let lane = (item.transfer.phone.clone(), item.transfer.incoming);
            inner.items.push_back(item);
            lane
        };
        self.start(&lane.0, lane.1);
        (self.events)(FilesEvent::Changed);
    }

    /// Takes the finished ones off the list. The files stay.
    pub fn clear(&self) {
        self.inner.lock().unwrap().items.retain(|item| !item.transfer.state.is_over());
        (self.events)(FilesEvent::Changed);
    }

    /// Whether any file is on its way.
    pub fn busy(&self) -> bool {
        self.inner.lock().unwrap().items.iter().any(|item| !item.transfer.state.is_over())
    }

    /// Works through what waits for a phone, unless that goes on already.
    fn start(self: &Arc<Self>, phone: &str, incoming: bool) {
        let lane = (phone.to_string(), incoming);
        if !self.inner.lock().unwrap().busy.insert(lane.clone()) {
            return;
        }
        let files = Arc::clone(self);
        self.runtime.spawn(async move {
            // One connection for all of them, opened again after it broke.
            let mut data: Option<Data> = None;
            while let Some((id, job, stop)) = files.next(&lane) {
                let door = (files.doors)(&lane.0);
                let work = async {
                    let door = door.ok_or(Trouble::Broken("the phone is not linked".into()))?;
                    if data.is_none() {
                        data = Some(Data::open(&door).await?);
                    }
                    let open = data.as_mut().expect("just opened");
                    match &job {
                        Job::Send { path, to } => files.send_one(id, open, path, to).await.map(|()| None),
                        Job::Fetch { what, into } => files.fetch_one(id, open, what, into).await.map(Some),
                    }
                };
                let result = tokio::select! {
                    result = work => Some(result),
                    _ = stop.notified() => None,
                };
                // After anything but a plain no, the connection is in the middle of something.
                if !matches!(result, Some(Ok(_) | Err(Trouble::Refused(..)))) {
                    data = None;
                }
                files.over(id, result);
            }
            if let Some(data) = data {
                data.close().await;
            }
        });
    }

    fn next(&self, lane: &(String, bool)) -> Option<(u64, Job, Arc<Notify>)> {
        let mut inner = self.inner.lock().unwrap();
        let waiting = inner.items.iter_mut().find(|item| item.transfer.state == State::Waiting && (&item.transfer.phone, item.transfer.incoming) == (&lane.0, lane.1));
        match waiting {
            Some(item) => {
                item.transfer.state = State::Going;
                Some((item.transfer.id, item.job.clone(), Arc::clone(&item.stop)))
            }
            None => {
                // In the same breath, so one that is added now starts anew.
                inner.busy.remove(lane);
                None
            }
        }
    }

    fn change(&self, id: u64, change: impl FnOnce(&mut Transfer)) {
        if let Some(item) = self.inner.lock().unwrap().items.iter_mut().find(|item| item.transfer.id == id) {
            change(&mut item.transfer);
        }
    }

    fn over(&self, id: u64, result: Option<Result<Option<PathBuf>, Trouble>>) {
        let arrived = {
            let mut inner = self.inner.lock().unwrap();
            let Some(item) = inner.items.iter_mut().find(|item| item.transfer.id == id) else { return };
            let transfer = &mut item.transfer;
            transfer.speed = None;
            match result {
                Some(Ok(path)) => {
                    transfer.state = State::Done;
                    transfer.done = transfer.size.unwrap_or(transfer.done);
                    if path.is_some() {
                        transfer.path = path;
                    }
                }
                Some(Err(trouble)) => {
                    if let Trouble::Broken(error) = &trouble {
                        log::info!("A file did not get through: {error}");
                    }
                    transfer.state = State::Failed(trouble.to_string());
                }
                None => transfer.state = State::Stopped,
            }
            let batch = item.batch;
            let arrived = inner.arrived(batch);
            let mut over = inner.items.iter().filter(|item| item.transfer.state.is_over()).count();
            inner.items.retain(|item| {
                let drop = over > KEPT && item.transfer.state.is_over();
                over -= usize::from(drop);
                !drop
            });
            arrived
        };
        if let Some(arrived) = arrived {
            (self.events)(FilesEvent::Arrived(arrived));
        }
        (self.events)(FilesEvent::Changed);
    }

    async fn send_one(&self, id: u64, data: &mut Data, path: &Path, to: &Place) -> Result<(), Trouble> {
        let here = |error: std::io::Error| Trouble::Here(format!("The file could not be read: {error}."));
        let mut file = tokio::fs::File::open(path).await.map_err(here)?;
        let about = file.metadata().await.map_err(here)?;
        let modified = about.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|time| time.as_millis() as u64);
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        self.change(id, |transfer| transfer.size = Some(about.len()));
        let mut pace = Pace::new();
        data.put(&mut file, &name, about.len(), modified, to.clone(), |sent| self.so_far(id, &mut pace, sent)).await?;
        Ok(())
    }

    async fn fetch_one(&self, id: u64, data: &mut Data, what: &What, into: &Path) -> Result<PathBuf, Trouble> {
        let here = |error: std::io::Error| Trouble::Here(format!("The file could not be saved: {error}."));
        let Arriving { name, size, modified } = data.get(what.clone()).await?;
        let name = safe_name(&name);
        self.change(id, |transfer| {
            transfer.name.clone_from(&name);
            transfer.size = size.or(transfer.size);
        });
        let partial = Partial::create(into, &name).map_err(here)?;
        let mut file = tokio::fs::File::from_std(partial.open().map_err(here)?);
        let mut pace = Pace::new();
        let mut done = 0;
        while let Some(piece) = data.piece().await? {
            file.write_all(&piece).await.map_err(here)?;
            done += piece.len() as u64;
            self.so_far(id, &mut pace, done);
        }
        if size.is_some_and(|size| size != done) {
            return Err(Trouble::Broken("some of the file is missing".into()));
        }
        file.flush().await.map_err(here)?;
        let file = file.into_std().await;
        if let Some(modified) = modified {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_millis(modified));
        }
        drop(file);
        self.change(id, |transfer| transfer.done = done);
        partial.keep(&name).map_err(here)
    }

    fn so_far(&self, id: u64, pace: &mut Pace, bytes: u64) {
        let Some(speed) = pace.so_far(bytes) else { return };
        self.change(id, |transfer| (transfer.done, transfer.speed) = (bytes, speed));
        (self.events)(FilesEvent::Changed);
    }
}

impl Inner {
    /// What became of a batch, once all of it is over. What was only stopped is no news to the person who did it.
    fn arrived(&self, batch: u64) -> Option<Arrived> {
        let batch: Vec<&Transfer> = self.items.iter().filter(|item| item.batch == batch).map(|item| &item.transfer).collect();
        if !batch.iter().all(|transfer| transfer.state.is_over()) {
            return None;
        }
        let files: Vec<PathBuf> = batch.iter().filter(|transfer| transfer.state == State::Done).filter_map(|transfer| transfer.path.clone()).collect();
        let mut whys = batch.iter().filter_map(|transfer| match &transfer.state {
            State::Failed(why) => Some(why.clone()),
            _ => None,
        });
        let why = whys.next();
        let failed = whys.count() + usize::from(why.is_some());
        let first = batch.first()?;
        (!files.is_empty() || failed > 0).then(|| Arrived { phone: first.phone.clone(), incoming: first.incoming, files, failed, why })
    }
}

/// How fast a file goes, over the last few seconds.
struct Pace {
    told: Instant,
    /// Now and then, how far it was.
    marks: VecDeque<(Instant, u64)>,
}

impl Pace {
    fn new() -> Pace {
        let now = Instant::now();
        Pace { told: now, marks: VecDeque::from([(now, 0)]) }
    }

    /// The speed, when it is time to say something.
    fn so_far(&mut self, bytes: u64) -> Option<Option<f64>> {
        let now = Instant::now();
        if now - self.told < TELL_EVERY {
            return None;
        }
        self.told = now;
        self.marks.push_back((now, bytes));
        while self.marks.len() > 2 && now - self.marks[0].0 > Duration::from_secs(4) {
            self.marks.pop_front();
        }
        let (at, before) = self.marks[0];
        let seconds = (now - at).as_secs_f64();
        Some((seconds > 0.5).then(|| (bytes - before) as f64 / seconds))
    }
}

/// The files in `path`, each with the folder it goes in: none for a file, the folder's own name for what is in one.
fn collect(path: &Path, inside: &str, found: &mut Vec<(PathBuf, String)>) {
    if found.len() >= MOST {
        return;
    }
    // A link to a file or folder that was dropped is followed; the ones inside a folder could go in circles.
    let about = if inside.is_empty() { path.metadata() } else { path.symlink_metadata() };
    let Ok(about) = about else { return };
    if about.is_file() {
        found.push((path.into(), safe_folder(inside)));
    } else if about.is_dir() {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let inner = if inside.is_empty() { name } else { format!("{inside}/{name}") };
        let mut entries: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        entries.sort();
        for entry in entries {
            collect(&entry, &inner, found);
        }
    }
}

/// A file that is being written, under a name that says so. It goes away again unless it is kept.
struct Partial {
    folder: PathBuf,
    path: PathBuf,
    kept: AtomicBool,
}

impl Partial {
    fn create(folder: &Path, name: &str) -> std::io::Result<Partial> {
        std::fs::create_dir_all(folder)?;
        let mut number = 1;
        loop {
            let path = folder.join(format!("{name}.{number}.part"));
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Partial { folder: folder.into(), path, kept: false.into() }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && number < 1000 => number += 1,
                Err(error) => return Err(error),
            }
        }
    }

    fn open(&self) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new().write(true).open(&self.path)
    }

    /// Gives the file its name, or with a number when that is taken.
    fn keep(&self, name: &str) -> std::io::Result<PathBuf> {
        let mut number = 1;
        loop {
            let path = self.folder.join(if number == 1 { name.to_string() } else { numbered(name, number) });
            // Taking the name first keeps two files that arrive at once from replacing each other.
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => {
                    std::fs::rename(&self.path, &path).inspect_err(|_| {
                        let _ = std::fs::remove_file(&path);
                    })?;
                    self.kept.store(true, Ordering::Relaxed);
                    return Ok(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && number < 10_000 => number += 1,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.kept.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// "3.4 MB".
pub fn bytes(count: u64) -> String {
    let mut size = count as f64;
    let mut unit = "bytes";
    for next in ["KB", "MB", "GB", "TB"] {
        if size < 1000.0 {
            break;
        }
        size /= 1000.0;
        unit = next;
    }
    match unit {
        "bytes" if count == 1 => "1 byte".into(),
        "bytes" => format!("{count} bytes"),
        _ if size < 10.0 => format!("{size:.1} {unit}"),
        _ => format!("{size:.0} {unit}"),
    }
}

/// How many files are on their way for each phone.
pub fn on_their_way(transfers: &[Transfer]) -> HashMap<String, usize> {
    let mut count = HashMap::new();
    for transfer in transfers.iter().filter(|transfer| !transfer.state.is_over()) {
        *count.entry(transfer.phone.clone()).or_default() += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen::data::{Going, Phone};
    use lumen::pretend::Pretend;
    use lumen_link::data::{Answer, Ask, Why};
    use tokio::net::TcpListener;

    /// A pretend phone that answers on this PC, and this PC's list of files for it, each in a folder of its own.
    struct Pair {
        root: PathBuf,
        phone: Arc<Pretend>,
        files: Arc<Files>,
        door: Door,
        arrived: Arc<Mutex<Vec<Arrived>>>,
    }

    impl Drop for Pair {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Pair {
        async fn new(name: &str) -> Pair {
            let root = std::env::temp_dir().join(format!("lumen-files-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("pc")).unwrap();
            let phone = Pretend::new(&root.join("phone"));
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let door = Door { phone: "phone-1".into(), address: listener.local_addr().unwrap().to_string(), key: [7; 32], pc: "pc-1".into() };
            let serving = Arc::clone(&phone);
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let phone: Arc<dyn Phone> = Arc::clone(&serving) as Arc<dyn Phone>;
                    tokio::spawn(async move {
                        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                        let Some((pc, session)) = lumen::data::admit(&mut ws, "phone-1", |pc| (pc == "pc-1").then_some([7; 32])).await else { return };
                        let _ = lumen::data::serve(&mut ws, session, phone, &pc).await;
                    });
                }
            });
            let arrived = Arc::new(Mutex::new(Vec::new()));
            let (doors, news) = (door.clone(), Arc::clone(&arrived));
            let files = Files::new(
                tokio::runtime::Handle::current(),
                Arc::new(move |id| (id == "phone-1").then(|| doors.clone())),
                Arc::new(move |event| {
                    if let FilesEvent::Arrived(batch) = event {
                        news.lock().unwrap().push(batch);
                    }
                }),
            );
            Pair { root, phone, files, door, arrived }
        }

        async fn settled(&self) {
            for _ in 0..1000 {
                if !self.files.busy() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("still busy: {:?}", self.files.list());
        }

        fn pc(&self, name: &str) -> PathBuf {
            self.root.join("pc").join(name)
        }

        fn on_phone(&self, name: &str) -> PathBuf {
            self.root.join("phone").join(name)
        }

        fn write(&self, path: &Path, bytes: &[u8]) {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
    }

    /// Bytes that differ everywhere, so a piece lost or swapped shows.
    fn noise(length: usize) -> Vec<u8> {
        let mut state = 1u32;
        (0..length)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn files_and_folders_reach_the_phone_whole() {
        let pair = Pair::new("send").await;
        let large = noise(3 * lumen_link::data::CHUNK + 17);
        pair.write(&pair.pc("large.bin"), &large);
        pair.write(&pair.pc("empty.txt"), b"");
        pair.write(&pair.pc("Trip/Day 1/a.txt"), b"one");
        pair.write(&pair.pc("Trip/b.txt"), b"two");
        assert_eq!(pair.files.send("phone-1", &[pair.pc("large.bin"), pair.pc("empty.txt"), pair.pc("Trip"), pair.pc("missing")], None), 4);
        pair.settled().await;
        assert!(pair.files.list().iter().all(|transfer| transfer.state == State::Done), "{:?}", pair.files.list());
        let at = |name: &str| std::fs::read(pair.on_phone(&format!("Download/Lumen/{name}"))).unwrap();
        assert!(at("large.bin") == large);
        assert_eq!((at("empty.txt"), at("Trip/Day 1/a.txt"), at("Trip/b.txt")), (vec![], b"one".to_vec(), b"two".to_vec()));
        let arrived = pair.arrived.lock().unwrap().clone();
        assert_eq!((arrived.len(), arrived[0].files.len(), arrived[0].incoming), (1, 4, false));
        let told = pair.phone.told.lock().unwrap().clone();
        assert!(told.contains(&("large.bin".into(), true, Going::Done)), "{told:?}");
        // Into a folder the person looks at, beside what is there.
        pair.files.send("phone-1", &[pair.pc("large.bin")], Some(&pair.on_phone("DCIM").display().to_string()));
        pair.files.send("phone-1", &[pair.pc("large.bin")], None);
        pair.settled().await;
        assert!(pair.on_phone("DCIM/large.bin").is_file() && pair.on_phone("Download/Lumen/large (2).bin").is_file());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn files_come_from_the_phone_whole() {
        let pair = Pair::new("fetch").await;
        let video = noise(2 * lumen_link::data::CHUNK);
        pair.write(&pair.on_phone("DCIM/Camera/clip.mp4"), &video);
        pair.write(&pair.pc("in/clip.mp4"), b"mine");
        let what = What::Photo { id: "clip.mp4".into() };
        pair.files.fetch("phone-1", vec![("clip.mp4".into(), None, what), ("gone".into(), Some(3), What::Offered { id: "gone".into() })], &pair.pc("in"));
        pair.settled().await;
        assert_eq!(std::fs::read(pair.pc("in/clip.mp4")).unwrap(), b"mine", "what was there stays");
        assert!(std::fs::read(pair.pc("in/clip (2).mp4")).unwrap() == video);
        assert_eq!(std::fs::read_dir(pair.pc("in")).unwrap().count(), 2, "nothing half done is left");
        let arrived = pair.arrived.lock().unwrap().clone();
        assert_eq!((arrived[0].files.clone(), arrived[0].failed), (vec![pair.pc("in/clip (2).mp4")], 1));
        assert_eq!(arrived[0].why.as_deref(), Some("It is no longer on the phone."));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_full_phone_and_a_refusal_say_so() {
        let pair = Pair::new("full").await;
        pair.write(&pair.pc("large.bin"), &noise(40 * lumen_link::data::CHUNK));
        pair.write(&pair.pc("small.txt"), b"small");
        *pair.phone.room.lock().unwrap() = Some(lumen_link::data::CHUNK as u64);
        pair.files.send("phone-1", &[pair.pc("large.bin"), pair.pc("small.txt")], None);
        pair.settled().await;
        let states: Vec<State> = pair.files.list().into_iter().rev().map(|transfer| transfer.state).collect();
        assert_eq!(states, [State::Failed("The phone has no room for it.".into()), State::Done], "the next one still goes");
        assert_eq!(std::fs::read_dir(pair.on_phone("Download/Lumen")).unwrap().count(), 1);

        *pair.phone.refuses.lock().unwrap() = Some(Why::Off);
        pair.files.send("phone-1", &[pair.pc("small.txt")], None);
        pair.settled().await;
        let failed = pair.files.list()[0].clone();
        assert_eq!(failed.state, State::Failed("This is turned off in Lumen on the phone.".into()));
        *pair.phone.refuses.lock().unwrap() = None;
        pair.files.again(failed.id);
        pair.settled().await;
        assert_eq!(pair.files.list()[0].state, State::Done);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_file_leaves_nothing_behind() {
        let pair = Pair::new("stop").await;
        pair.write(&pair.pc("large.bin"), &vec![1; 400 << 20]);
        pair.write(&pair.pc("after.txt"), b"after");
        pair.files.send("phone-1", &[pair.pc("large.bin"), pair.pc("after.txt")], None);
        let id = pair.files.list().iter().find(|transfer| transfer.name == "large.bin").unwrap().id;
        for _ in 0..500 {
            if pair.files.list().iter().any(|transfer| transfer.id == id && transfer.done > 0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        pair.files.stop(id);
        pair.settled().await;
        let states: Vec<(String, State)> = pair.files.list().into_iter().map(|transfer| (transfer.name, transfer.state)).collect();
        assert_eq!(states, [("after.txt".to_string(), State::Done), ("large.bin".to_string(), State::Stopped)]);
        for _ in 0..200 {
            if std::fs::read_dir(pair.on_phone("Download/Lumen")).unwrap().count() == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the phone kept half a file");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_a_saved_pc_gets_in() {
        let pair = Pair::new("door").await;
        assert!(Data::open(&pair.door).await.is_ok());
        for door in [
            Door { key: [8; 32], ..pair.door.clone() },
            Door { pc: "pc-2".into(), ..pair.door.clone() },
            Door { phone: "phone-2".into(), ..pair.door.clone() },
        ] {
            assert!(matches!(Data::open(&door).await, Err(Trouble::Broken(_))));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn texts_and_folders_are_asked_for() {
        let pair = Pair::new("ask").await;
        let mut data = Data::open(&pair.door).await.unwrap();
        let Answer::Conversations { conversations } = data.ask(&Ask::Conversations { count: 10 }).await.unwrap() else { panic!() };
        assert_eq!(conversations[0].people[0].name, "Ana Pereira");
        assert_eq!(data.ask(&Ask::Text { to: "+351 912 345 678".into(), text: "On my way".into() }).await.unwrap(), Answer::Sent);
        let Answer::Texts { texts, more } = data.ask(&Ask::Texts { conversation: "1".into(), before: None, count: 2 }).await.unwrap() else { panic!() };
        assert_eq!((texts.len(), texts[1].text.as_str(), texts[1].mine, more), (2, "On my way", true, true));
        let Answer::Folder { entries, .. } = data.ask(&Ask::Folder { path: String::new() }).await.unwrap() else { panic!() };
        assert_eq!(entries.len(), 1);
        assert_eq!(data.ask(&Ask::Folder { path: "/etc".into() }).await, Err(Trouble::Refused(Why::Gone, String::new())));
        // A no leaves the connection as good as new.
        assert!(data.ask(&Ask::Folder { path: entries[0].path.clone() }).await.is_ok());
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!([0, 1, 999, 1000, 3_400_000, 128_000_000, 5_200_000_000].map(bytes), ["0 bytes", "1 byte", "999 bytes", "1.0 KB", "3.4 MB", "128 MB", "5.2 GB"]);
    }
}
