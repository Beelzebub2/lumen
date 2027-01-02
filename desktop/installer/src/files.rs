//! Puts new program files in the place of old ones, so that a failure halfway leaves the old ones as they were.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// Virus scanners, search and backups open a file for a moment right after it was written or run.
const PATIENCE: Duration = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(5) };

/// A new file next to the one it will replace. It goes again unless it was put in place.
pub struct Fresh {
    path: PathBuf,
    target: PathBuf,
}

/// A file that was put in place, and where the one before it waits until all went well.
pub struct Placed {
    target: PathBuf,
    before: Option<PathBuf>,
}

impl Fresh {
    pub fn new(target: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<Fresh> {
        let fresh = Fresh { path: with_ending(target, ".partial"), target: target.to_path_buf() };
        write(&fresh.path)?;
        Ok(fresh)
    }

    /// Moves the old file aside and this one to its place. Windows allows moving a file even while it is in use.
    pub fn place(self) -> io::Result<Placed> {
        let before = match fs::symlink_metadata(&self.target) {
            Ok(_) => {
                let aside = free_name(&self.target);
                patiently(|| fs::rename(&self.target, &aside))?;
                Some(aside)
            }
            Err(_) => None,
        };
        let placed = Placed { target: self.target.clone(), before };
        if let Err(error) = patiently(|| fs::rename(&self.path, &self.target)) {
            placed.undo();
            return Err(error);
        }
        Ok(placed)
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Placed {
    /// Brings back the file that was there before, or leaves none if there was none.
    pub fn undo(self) {
        let _ = match self.before {
            Some(before) => patiently(|| fs::rename(&before, &self.target)),
            None => remove(&self.target),
        };
    }

    /// Lets go of the file that was there before. One still in use is removed by `tidy`, the next time.
    pub fn keep(self) {
        if let Some(before) = self.before {
            let _ = fs::remove_file(before);
        }
    }
}

/// Removes what an interrupted setup, or a file in use, left next to `target`.
pub fn tidy(target: &Path) {
    let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else { return };
    let name = name.to_string_lossy().to_lowercase();
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let found = file.file_name().to_string_lossy().to_lowercase();
        if found.strip_prefix(&name).is_some_and(|ending| ending == ".partial" || ending.starts_with(".old")) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Removes a file, if it is there.
pub fn remove(file: &Path) -> io::Result<()> {
    match patiently(|| fs::remove_file(file)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Does `action` again for a while when another program is in its way.
fn patiently<T>(action: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let started = Instant::now();
    loop {
        match action() {
            Err(error) if in_the_way(&error) && started.elapsed() < PATIENCE => thread::sleep(Duration::from_millis(100)),
            result => return result,
        }
    }
}

/// Whether the error is what Windows says when another program has the file open.
pub fn in_the_way(error: &io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    const USER_MAPPED_FILE: i32 = 1224;
    matches!(error.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION | USER_MAPPED_FILE))
}

/// A name next to `target` that is not taken; an earlier file there may still be in use.
fn free_name(target: &Path) -> PathBuf {
    (1..100)
        .map(|number| with_ending(target, &if number == 1 { ".old".to_string() } else { format!(".old{number}") }))
        .find(|name| fs::remove_file(name).is_ok() || !name.exists())
        .unwrap_or_else(|| with_ending(target, ".old"))
}

fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(ending);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lumen-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn waits_for_a_program_that_has_the_file_open_for_a_moment() {
        let dir = folder("moment");
        let target = dir.join("app.exe");
        fs::write(&target, b"old").unwrap();
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&target).unwrap();
        let scanner = thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            drop(held);
        });
        Fresh::new(&target, |to| fs::write(to, b"new")).unwrap().place().unwrap().keep();
        scanner.join().unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn undoing_brings_back_what_was_there() {
        let dir = folder("undo");
        let target = dir.join("app.exe");
        // Nothing was there.
        Fresh::new(&target, |to| fs::write(to, b"first")).unwrap().place().unwrap().undo();
        assert!(!target.exists());
        fs::write(&target, b"old").unwrap();
        Fresh::new(&target, |to| fs::write(to, b"new")).unwrap().place().unwrap().undo();
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tidies_only_what_a_setup_left() {
        let dir = folder("tidy");
        for name in ["app.exe", "APP.exe.partial", "app.exe.old", "app.exe.old2", "app.exe.config", "mine.txt"] {
            fs::write(dir.join(name), b"").unwrap();
        }
        tidy(&dir.join("app.exe"));
        let mut left: Vec<_> = fs::read_dir(&dir).unwrap().map(|file| file.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["app.exe", "app.exe.config", "mine.txt"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
