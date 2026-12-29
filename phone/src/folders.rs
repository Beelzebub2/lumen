//! The phone's storage as a PC sees it: the folders under a few places, and nothing outside them.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lumen_link::data::{numbered, safe_folder, safe_name, Entry, Why};

use crate::data::{Failure, Incoming, Opened, Result};

/// The most a folder lists.
const MOST: usize = 5000;

/// The places a PC can look in: the phone's own storage, and a memory card.
#[derive(Clone, Debug, Default)]
pub struct Folders {
    /// Each with the name it is shown under.
    pub places: Vec<(String, PathBuf)>,
}

fn millis(time: std::io::Result<SystemTime>) -> u64 {
    time.ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map_or(0, |time| time.as_millis() as u64)
}

impl Folders {
    /// Where `path` really is, links followed, when that is in one of the places. What is missing and what is elsewhere
    /// get the same answer, so that a PC can't find out what else is on the phone.
    fn inside(&self, path: &str) -> Result<PathBuf> {
        let real = Path::new(path).canonicalize().map_err(|_| Failure::new(Why::Gone))?;
        let allowed = self.places.iter().filter_map(|(_, place)| place.canonicalize().ok()).any(|place| real.starts_with(place));
        if allowed { Ok(real) } else { Err(Failure::new(Why::Gone)) }
    }

    /// What is in the folder, folders first and by name; the places themselves for an empty path. Files whose name
    /// starts with a dot are left out, as Android's own app does. Whether there was more than it lists.
    pub fn list(&self, path: &str) -> Result<(Vec<Entry>, bool)> {
        if path.is_empty() {
            let places = self.places.iter().map(|(name, path)| Entry {
                name: name.clone(),
                path: path.display().to_string(),
                folder: true,
                ..Entry::default()
            });
            return Ok((places.collect(), false));
        }
        let folder = self.inside(path)?;
        let mut entries = Vec::new();
        for found in std::fs::read_dir(folder)?.flatten() {
            let Ok(name) = found.file_name().into_string() else { continue };
            let Ok(about) = found.metadata() else { continue };
            // Links could lead anywhere; there are none in a phone's shared storage.
            if name.starts_with('.') || about.is_symlink() {
                continue;
            }
            entries.push(Entry {
                path: Path::new(path).join(&name).display().to_string(),
                name,
                folder: about.is_dir(),
                size: if about.is_dir() { 0 } else { about.len() },
                modified: millis(about.modified()),
            });
        }
        entries.sort_by_cached_key(|entry| (!entry.folder, entry.name.to_lowercase()));
        let more = entries.len() > MOST;
        entries.truncate(MOST);
        Ok((entries, more))
    }

    pub fn open(&self, path: &str) -> Result<Opened> {
        let path = self.inside(path)?;
        let about = path.metadata()?;
        if !about.is_file() {
            return Err(Failure::new(Why::Gone));
        }
        Ok(Opened {
            name: path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            size: Some(about.len()),
            modified: Some(millis(about.modified())),
            file: Box::new(File::open(path)?),
            shown: true,
        })
    }

    /// A new file in the folder `path`. One that is there keeps its name: the new one gets a number.
    pub fn create(&self, path: &str, name: &str, modified: Option<u64>) -> Result<NewFile> {
        let folder = self.inside(path)?;
        if !folder.is_dir() {
            return Err(Failure::new(Why::Gone));
        }
        NewFile::create(&folder, "", name, modified)
    }
}

/// A file that is being written, under a name that says so until it is all there.
pub struct NewFile {
    file: Option<File>,
    partial: PathBuf,
    folder: PathBuf,
    name: String,
    modified: Option<u64>,
    /// Where it went, once it is kept.
    pub kept: Option<PathBuf>,
}

impl NewFile {
    /// Starts a file in `folder`, or in `inner` inside it, which is made when it is not there.
    pub fn create(folder: &Path, inner: &str, name: &str, modified: Option<u64>) -> Result<NewFile> {
        let folder = folder.join(safe_folder(inner));
        std::fs::create_dir_all(&folder)?;
        let name = safe_name(name);
        for number in 1..1000 {
            let partial = folder.join(format!("{name}.{number}.part"));
            match OpenOptions::new().write(true).create_new(true).open(&partial) {
                Ok(file) => return Ok(NewFile { file: Some(file), partial, folder, name, modified, kept: None }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(Failure::new(Why::Failed))
    }

    /// Gives it its name; a taken one gets a number. Returns where it is.
    pub fn finish(&mut self) -> Result<PathBuf> {
        self.finish_if(&|| true)
    }

    fn finish_if(&mut self, allowed: &dyn Fn() -> bool) -> Result<PathBuf> {
        let file = self.file.take().ok_or(Failure::new(Why::Failed))?;
        if let Some(modified) = self.modified {
            // Not every file system keeps it.
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_millis(modified));
        }
        file.sync_all()?;
        drop(file);
        for number in 1..10_000 {
            if !allowed() { return Err(Failure::new(Why::NotAllowed)); }
            let name = if number == 1 { self.name.clone() } else { numbered(&self.name, number) };
            let path = self.folder.join(name);
            // Taking the name first keeps two files that finish at once from replacing each other.
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => {
                    std::fs::rename(&self.partial, &path).inspect_err(|_| {
                        let _ = std::fs::remove_file(&path);
                    })?;
                    self.kept = Some(path.clone());
                    return Ok(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(Failure::new(Why::Failed))
    }
}

impl Write for NewFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.as_mut().map_or(Ok(()), |file| file.flush())
    }
}

impl Incoming for NewFile {
    fn keep(self: Box<Self>) -> Result<String> {
        self.keep_if(&|| true)
    }

    fn keep_if(mut self: Box<Self>, allowed: &dyn Fn() -> bool) -> Result<String> {
        let path = self.finish_if(allowed)?;
        Ok(path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default())
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        if self.kept.is_none() {
            self.file = None;
            let _ = std::fs::remove_file(&self.partial);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test, gone when it ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let path = std::env::temp_dir().join(format!("lumen-folders-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn only_the_places_are_seen() {
        let scratch = Scratch::new("places");
        let place = scratch.0.join("storage");
        write(&place.join("DCIM/a.jpg"), "a");
        write(&place.join("notes.txt"), "note");
        write(&place.join(".hidden"), "x");
        write(&scratch.0.join("secret.txt"), "secret");
        let folders = Folders { places: vec![("Phone".into(), place.clone())] };
        let (places, _) = folders.list("").unwrap();
        assert_eq!((places.len(), places[0].name.as_str(), places[0].folder), (1, "Phone", true));
        let (inside, more) = folders.list(&places[0].path).unwrap();
        let names: Vec<&str> = inside.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!((names, more), (vec!["DCIM", "notes.txt"], false));
        assert_eq!(inside[1].size, 4);
        let outside = [
            scratch.0.display().to_string(),
            place.join("../secret.txt").display().to_string(),
            place.join("../missing.txt").display().to_string(),
            "/etc".into(),
            "relative".into(),
        ];
        // The same words for all of them: a PC can't find out what else is on the phone.
        for path in &outside {
            assert_eq!(folders.list(path).unwrap_err(), Failure::new(Why::Gone), "{path}");
            assert_eq!(folders.open(path).err().unwrap(), Failure::new(Why::Gone), "{path}");
            assert_eq!(folders.create(path, "a", None).err().unwrap(), Failure::new(Why::Gone), "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&scratch.0, place.join("way-out")).unwrap();
            assert_eq!(folders.list(&place.join("way-out").display().to_string()).unwrap_err().why, Why::Gone);
        }
        assert_eq!(folders.open(&inside[0].path).err().unwrap().why, Why::Gone, "a folder is no file");
    }

    #[test]
    fn files_never_replace_each_other() {
        let scratch = Scratch::new("numbers");
        let make = |text: &str| {
            let mut file = NewFile::create(&scratch.0, "Trip/../Day 1", "../a.txt", Some(1_600_000_000_000)).unwrap();
            file.write_all(text.as_bytes()).unwrap();
            file
        };
        let (mut one, mut two) = (make("one"), make("two"));
        assert_eq!(one.finish().unwrap(), scratch.0.join("Trip/Day 1/a.txt"));
        let second = two.finish().unwrap();
        assert_eq!(second, scratch.0.join("Trip/Day 1/a (2).txt"));
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "two");
        assert_eq!(millis(second.metadata().unwrap().modified()), 1_600_000_000_000);
        drop(make("half"));
        assert_eq!(std::fs::read_dir(scratch.0.join("Trip/Day 1")).unwrap().count(), 2, "half a file leaves nothing");
    }
}
