//! A pretend phone for tests and examples on a PC: a folder stands in for its storage, and made-up texts for its
//! messages. What answers the PC is the phone's own code.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lumen_link::data::{Conversation, Entry, Person, Photo, Place, Text, What, Why};

use crate::data::{Failure, Going, Incoming, Opened, Phone, Result};
use crate::folders::{Folders, NewFile};

/// A file's transfer as the phone was told of it: name, whether it came in, how it went.
pub type Told = (String, bool, Going);

pub struct Pretend {
    root: PathBuf,
    /// What the phone refuses, and why.
    pub refuses: Mutex<Option<Why>>,
    /// Stop writing after this many bytes, as a full phone does.
    pub room: Mutex<Option<u64>>,
    pub told: Mutex<Vec<Told>>,
    pub texts: Mutex<Vec<(String, Text)>>,
}

impl Pretend {
    /// A phone whose storage is the folder `root`. It gets the folders a phone has.
    pub fn new(root: &Path) -> Arc<Pretend> {
        for folder in ["DCIM/Camera", "Download"] {
            let _ = std::fs::create_dir_all(root.join(folder));
        }
        let text = |id: &str, mine, text: &str, time| Text { id: id.into(), mine, text: text.into(), time, ..Text::default() };
        let texts = [
            ("1", text("1", false, "Are we still on for lunch?", 1_700_000_000_000)),
            ("1", text("2", true, "Yes, at 1. The usual place.", 1_700_000_060_000)),
            ("1", text("3", false, "See you there!", 1_700_000_120_000)),
            ("2", text("4", false, "Your parcel arrives today between 14:00 and 16:00.", 1_699_990_000_000)),
        ];
        Arc::new(Pretend {
            root: root.into(),
            refuses: Mutex::new(None),
            room: Mutex::new(None),
            told: Mutex::new(Vec::new()),
            texts: Mutex::new(texts.map(|(conversation, text)| (conversation.to_string(), text)).to_vec()),
        })
    }

    fn allowed(&self) -> Result<()> {
        self.refuses.lock().unwrap().map_or(Ok(()), |why| Err(Failure::new(why)))
    }

    fn folders(&self) -> Folders {
        Folders { places: vec![("Internal storage".into(), self.root.clone())] }
    }

    fn person(conversation: &str) -> Person {
        match conversation {
            "1" => Person { name: "Ana Pereira".into(), number: "+351 912 345 678".into() },
            "2" => Person { name: String::new(), number: "PARCELS".into() },
            number => Person { name: String::new(), number: number.into() },
        }
    }

    /// The pictures in the camera's folder, the newest first.
    fn pictures(&self) -> Vec<Photo> {
        let Ok((entries, _)) = self.folders().list(&self.root.join("DCIM/Camera").display().to_string()) else { return Vec::new() };
        let mut photos: Vec<Photo> = entries
            .into_iter()
            .filter(|entry| !entry.folder)
            .map(|entry| Photo {
                id: entry.name.clone(),
                video: entry.name.ends_with(".mp4").then_some(83_000),
                name: entry.name,
                time: entry.modified,
                size: entry.size,
                ..Photo::default()
            })
            .collect();
        photos.sort_by(|a, b| (b.time, &b.id).cmp(&(a.time, &a.id)));
        photos
    }
}

/// A file that runs out of room.
struct Limited(NewFile, Option<u64>);

impl std::io::Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Some(room) = &mut self.1 {
            if (bytes.len() as u64) > *room {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            *room -= bytes.len() as u64;
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Incoming for Limited {
    fn keep(self: Box<Self>) -> Result<String> {
        Box::new(self.0).keep()
    }
}

impl Phone for Pretend {
    fn photos(&self, before: Option<&str>, count: u32) -> Result<(Vec<Photo>, bool)> {
        self.allowed()?;
        let all = self.pictures();
        let start = before.map_or(0, |id| all.iter().position(|photo| photo.id == id).map_or(all.len(), |at| at + 1));
        let page: Vec<Photo> = all[start..].iter().take(count as usize).cloned().collect();
        let more = start + page.len() < all.len();
        Ok((page, more))
    }

    fn folder(&self, path: &str) -> Result<(Vec<Entry>, bool)> {
        self.allowed()?;
        self.folders().list(path)
    }

    fn open(&self, what: &What) -> Result<Opened> {
        self.allowed()?;
        let camera = |id: &str| self.root.join("DCIM/Camera").join(id).display().to_string();
        match what {
            What::Path { path } => self.folders().open(path),
            What::Photo { id } => self.folders().open(&camera(id)),
            // The picture itself: a PC makes it as small as it wants it.
            What::Thumbnail { id, .. } => Ok(Opened { shown: false, ..self.folders().open(&camera(id))? }),
            What::Wallpaper { id, .. } => Ok(Opened { shown: false, ..self.folders().open(&self.root.join(format!("wallpaper-{id}.jpg")).display().to_string())? }),
            What::Offered { id } => self.folders().open(&self.root.join("Download").join(id).display().to_string()),
            What::Unknown => Err(Failure::new(Why::Failed)),
        }
    }

    fn create(&self, name: &str, _size: u64, to: &Place, modified: Option<u64>) -> Result<Box<dyn Incoming>> {
        self.allowed()?;
        let file = match to {
            Place::Downloads { folder } => NewFile::create(&self.root.join("Download").join(crate::data::RECEIVED_FOLDER), folder, name, modified)?,
            Place::Path { path } => self.folders().create(path, name, modified)?,
            Place::Unknown => return Err(Failure::new(Why::Failed)),
        };
        Ok(Box::new(Limited(file, *self.room.lock().unwrap())))
    }

    fn conversations(&self, count: u32) -> Result<Vec<Conversation>> {
        self.allowed()?;
        let texts = self.texts.lock().unwrap();
        let mut list: Vec<Conversation> = Vec::new();
        for (id, text) in texts.iter().rev() {
            if !list.iter().any(|conversation| conversation.id == *id) {
                let people = vec![Pretend::person(id)];
                list.push(Conversation { id: id.clone(), people, latest: text.text.clone(), time: text.time, unread: !text.mine && id == "2" });
            }
        }
        list.sort_by_key(|conversation| std::cmp::Reverse(conversation.time));
        list.truncate(count as usize);
        Ok(list)
    }

    fn texts(&self, conversation: &str, before: Option<u64>, count: u32) -> Result<(Vec<Text>, bool)> {
        self.allowed()?;
        let texts = self.texts.lock().unwrap();
        let all: Vec<&Text> =
            texts.iter().filter(|(id, text)| id == conversation && before.is_none_or(|before| text.time < before)).map(|(_, text)| text).collect();
        let skip = all.len().saturating_sub(count as usize);
        Ok((all[skip..].iter().map(|text| (*text).clone()).collect(), skip > 0))
    }

    fn send_text(&self, to: &str, text: &str) -> Result<()> {
        self.allowed()?;
        let conversation = ["1", "2"].into_iter().find(|id| Pretend::person(id).number == to).unwrap_or(to);
        let mut texts = self.texts.lock().unwrap();
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
        let id = (texts.len() + 1).to_string();
        texts.push((conversation.into(), Text { id, mine: true, text: text.into(), time, ..Text::default() }));
        Ok(())
    }

    fn people(&self, search: &str) -> Result<Vec<Person>> {
        self.allowed()?;
        let known = [Pretend::person("1"), Person { name: "Rui Costa".into(), number: "+351 911 111 111".into() }];
        let search = search.to_lowercase();
        Ok(known.into_iter().filter(|person| person.name.to_lowercase().contains(&search) || person.number.contains(&search)).collect())
    }

    fn tell(&self, _number: u64, _pc: &str, name: &str, incoming: bool, going: Going) {
        self.told.lock().unwrap().push((name.into(), incoming, going));
    }
}
