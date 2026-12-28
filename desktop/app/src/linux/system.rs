//! Small things asked of the desktop.

use std::path::{Path, PathBuf};

use winit::window::Window;

pub use lumen_kit::system::{on_wayland, pass_activation_token, work_area, APP_ID};

/// What Lumen calls the system it runs on.
pub const NAME: &str = "Linux";

/// Where the system keeps icons such as Lumen's.
pub const TRAY: &str = "system tray";

/// What happens to text a phone sends, besides being copied.
pub const RECEIVED_TEXT: &str = "Text the phone marks as sensitive is kept out of clipboard histories.";

/// What Lumen's own notifications are, next to the system's.
pub const CARDS: &str = "With pictures, calls and replies. Off leaves them to your desktop. On, they also show while the desktop is set to not disturb you.";

/// Gets the desktop's own wishes ready before the first window opens.
pub fn prepare() {
    // The portal answers for every desktop; one that does not know the setting wants animations.
    let animated = || -> zbus::Result<bool> {
        let bus = zbus::blocking::connection::Builder::session()?.method_timeout(std::time::Duration::from_millis(500)).build()?;
        let portal = zbus::blocking::Proxy::new(&bus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings")?;
        let value: zbus::zvariant::OwnedValue = portal.call("Read", &("org.gnome.desktop.interface", "enable-animations"))?;
        let inner = value.downcast_ref::<zbus::zvariant::Value>()?;
        Ok(inner.downcast::<bool>()?)
    };
    lumen_kit::ui::theme::set_animations_on(animated().unwrap_or(true));
}

/// The computer's name: the one meant for people when it has one, or else the network's.
pub fn computer_name() -> Option<String> {
    let pretty = std::fs::read_to_string("/etc/machine-info").ok().and_then(|text| value(&text, "PRETTY_HOSTNAME"));
    let network = || std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|name| name.trim().to_string());
    pretty.or_else(network).filter(|name| !name.is_empty() && name != "localhost")
}

/// The value of `KEY=value` or `KEY="value"` in a file of such lines.
fn value(text: &str, key: &str) -> Option<String> {
    let line = text.lines().find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))?;
    let value = line.trim().trim_matches('"').replace("\\\"", "\"");
    (!value.is_empty()).then_some(value)
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
}

/// The folder an XDG variable names, or its usual place in the home folder. The standard only takes absolute paths.
pub fn xdg(variable: &str, usual: &str) -> Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from).filter(|dir| dir.is_absolute()).or_else(|| Some(home()?.join(usual)))
}

/// Where screenshots go: the user's Pictures folder, in a Lumen folder of its own.
pub fn screenshots_dir() -> PathBuf {
    lumens_folder("XDG_PICTURES_DIR", "Pictures")
}

/// Where files from phones go: the user's Downloads folder, in a Lumen folder of its own.
pub fn downloads_dir() -> PathBuf {
    lumens_folder("XDG_DOWNLOAD_DIR", "Downloads")
}

/// Where recordings go: the user's Videos folder, in a Lumen folder of its own.
pub fn recordings_dir() -> PathBuf {
    lumens_folder("XDG_VIDEOS_DIR", "Videos")
}

fn lumens_folder(key: &str, usual: &str) -> PathBuf {
    let named = || {
        let text = std::fs::read_to_string(xdg("XDG_CONFIG_HOME", ".config")?.join("user-dirs.dirs")).ok()?;
        user_folder(&text, key, &home()?)
    };
    named().or_else(|| Some(home()?.join(usual))).unwrap_or_else(std::env::temp_dir).join("Lumen")
}

fn user_folder(dirs: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let dir = value(dirs, key)?;
    let dir = match dir.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(dir),
    };
    dir.is_absolute().then_some(dir)
}

/// This program's file. After an update replaced it, the system says so in its name.
pub fn program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(match exe.to_str().and_then(|path| path.strip_suffix(" (deleted)")) {
        Some(path) => PathBuf::from(path),
        None => exe,
    })
}

fn autostart() -> Option<PathBuf> {
    Some(xdg("XDG_CONFIG_HOME", ".config")?.join("autostart").join(format!("{APP_ID}.desktop")))
}

/// A path as the Exec line of a .desktop file wants it.
fn quoted(path: &Path) -> String {
    let mut text = String::from("\"");
    for letter in path.to_string_lossy().chars() {
        match letter {
            // One backslash for the quotes, and each backslash twice because the file has escapes of its own.
            '"' | '`' | '$' => text.extend(['\\', '\\', letter]),
            '\\' => text.push_str("\\\\\\\\"),
            '%' => text.push_str("%%"),
            letter => text.push(letter),
        }
    }
    text.push('"');
    text
}

fn start_line() -> Option<String> {
    Some(format!("Exec={} --background", quoted(&program()?)))
}

/// Starts Lumen, out of sight, when the person signs in; or stops doing so.
pub fn set_start_at_sign_in(on: bool) -> Result<(), String> {
    let file = autostart().ok_or("there is no home folder")?;
    if on {
        let line = start_line().ok_or("PhoneDeskSync's own file is unknown")?;
        std::fs::create_dir_all(file.parent().unwrap()).map_err(|error| error.to_string())?;
        let entry = format!("[Desktop Entry]\nType=Application\nName=PhoneDeskSync\nIcon={APP_ID}\n{line}\nTerminal=false\n");
        std::fs::write(file, entry).map_err(|error| error.to_string())
    } else {
        match std::fs::remove_file(file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        }
    }
}

/// Whether the desktop starts this Lumen at sign-in now. Desktops' own settings turn an entry off without removing it.
pub fn starts_at_sign_in() -> bool {
    let entry = autostart().and_then(|file| std::fs::read_to_string(file).ok()).unwrap_or_default();
    let off = ["Hidden=true", "X-GNOME-Autostart-enabled=false"];
    start_line().is_some_and(|line| entry.lines().any(|found| found == line)) && !entry.lines().any(|line| off.contains(&line))
}

/// Whether now is a bad moment for notifications: a program covers the screen. Only X11 tells; on Wayland the desktop
/// decides by itself what to show over a full-screen program.
pub fn busy() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_none() && full_screen().unwrap_or(false)
}

fn full_screen() -> Result<bool, Box<dyn std::error::Error>> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let (x11, screen) = x11rb::connect(None)?;
    let root = x11rb::connection::Connection::setup(&x11).roots[screen].root;
    let atom = |name: &str| -> Result<u32, Box<dyn std::error::Error>> { Ok(x11.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let (active, state, covers) = (atom("_NET_ACTIVE_WINDOW")?, atom("_NET_WM_STATE")?, atom("_NET_WM_STATE_FULLSCREEN")?);
    let property = |window, name, kind: AtomEnum| -> Result<Vec<u32>, Box<dyn std::error::Error>> {
        Ok(x11.get_property(false, window, name, kind, 0, 32)?.reply()?.value32().into_iter().flatten().collect())
    };
    match property(root, active, AtomEnum::WINDOW)?.first() {
        Some(&window) if window != 0 => Ok(property(window, state, AtomEnum::ATOM)?.contains(&covers)),
        _ => Ok(false),
    }
}

/// Whether the person wants no notifications now. Desktops each have their own way to say so; Lumen's cards, which are
/// off here until the person turns them on, do not follow it, and the settings say that.
pub fn do_not_disturb() -> bool {
    false
}

/// Whether a screen reader runs, which reads the desktop's own notifications out loud. Cards are off here until the
/// person turns them on, so that is their choice.
pub fn reads_aloud() -> bool {
    false
}

/// Plays the desktop's sound for a new message, when it has one.
pub fn chime() {
    use gstreamer::prelude::*;
    const NAME: &str = "sounds/freedesktop/stereo/message-new-instant.oga";
    let shared = xdg("XDG_DATA_HOME", ".local/share").into_iter().chain(["/usr/local/share".into(), "/usr/share".into()]);
    let Some(sound) = shared.map(|dir: PathBuf| dir.join(NAME)).find(|file| file.is_file()) else { return };
    let play = move || -> Result<(), Box<dyn std::error::Error>> {
        let player = gstreamer::ElementFactory::make("playbin").property("uri", url::Url::from_file_path(&sound).map_err(|()| "no address")?.as_str()).build()?;
        player.set_state(gstreamer::State::Playing)?;
        let over = [gstreamer::MessageType::Eos, gstreamer::MessageType::Error];
        player.bus().ok_or("no bus")?.timed_pop_filtered(gstreamer::ClockTime::from_seconds(5), &over);
        player.set_state(gstreamer::State::Null)?;
        Ok(())
    };
    std::thread::spawn(move || {
        if let Err(error) = play() {
            log::debug!("No sound for a notification: {error}");
        }
    });
}

/// Whether windows can be kept on top of others here.
pub fn keeps_on_top(window: &Window) -> bool {
    !on_wayland(window)
}

/// The local date and time: year, month, day, hour, minute, second.
pub fn local_time() -> [i32; 6] {
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut time: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut time);
        [time.tm_year + 1900, time.tm_mon + 1, time.tm_mday, time.tm_hour, time.tm_min, time.tm_sec]
    }
}

/// Opens a page in the person's browser.
pub fn open_page(address: &str) -> Result<(), String> {
    start(std::process::Command::new("xdg-open").arg(address))
}

/// Opens a file with the program it belongs to, or a folder.
pub fn open_file(path: &Path) -> Result<(), String> {
    start(std::process::Command::new("xdg-open").arg(path))
}

/// Shows a file in its folder.
pub fn show_file(path: &Path) -> Result<(), String> {
    let shown = || -> Result<(), Box<dyn std::error::Error>> {
        let address = url::Url::from_file_path(path).map_err(|()| "no whole path")?.to_string();
        let bus = zbus::blocking::connection::Builder::session()?.method_timeout(std::time::Duration::from_secs(3)).build()?;
        let files = zbus::blocking::Proxy::new(&bus, "org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1")?;
        files.call_method("ShowItems", &(vec![address], ""))?;
        Ok(())
    };
    // Every desktop can open the folder, but not every one can point at the file.
    shown().or_else(|_| open_file(path.parent().unwrap_or(path)))
}

/// Runs a command as if it was typed in a terminal, without one.
pub fn run_command(command: &str) -> Result<(), String> {
    use std::process::Stdio;
    let mut run = std::process::Command::new("sh");
    run.args(["-c", command]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(home) = home() {
        run.current_dir(home);
    }
    start(&mut run)
}

fn start(command: &mut std::process::Command) -> Result<(), String> {
    let mut started = command.spawn().map_err(|error| error.to_string())?;
    std::thread::spawn(move || started.wait());
    Ok(())
}

/// Why phones can't be shown this PC's screen.
pub const NO_SCREEN: &str = "PhoneDeskSync needs GStreamer's plugins for this, one that encodes H.264 among them. Install them, then start PhoneDeskSync again.";
/// What the field for a command shows while it is empty.
pub const COMMAND_HINT: &str = "Command, such as loginctl lock-session";

/// Whether the desktop asks the person before a phone controls this PC.
pub fn asks_for_control() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty())
}

/// Whether files can be dropped on Lumen's windows. The window library takes them only on X11.
pub fn drops_files() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_none_or(|name| name.is_empty())
}

/// Asks which files to send, in the desktop's own window. `chosen` hears them, or nothing when it was closed.
pub fn choose_files(title: &str, chosen: impl FnOnce(Result<Vec<PathBuf>, String>) + Send + 'static) {
    use ashpd::desktop::file_chooser::SelectedFiles;
    let title = title.to_string();
    std::thread::spawn(move || {
        let files = zbus::block_on(async { SelectedFiles::open_file().title(title.as_str()).modal(true).multiple(true).send().await?.response() });
        chosen(match files {
            Ok(files) => Ok(files.uris().iter().filter_map(|uri| url::Url::parse(uri.as_str()).ok()?.to_file_path().ok()).collect()),
            Err(ashpd::Error::Response(_)) => Ok(Vec::new()),
            Err(error) => Err(format!("This desktop has no window to choose files in: {error}")),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_names_are_read_as_desktops_write_them() {
        let dirs = "# made by xdg-user-dirs\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_PICTURES_DIR=\"$HOME/Imagens\"\n";
        assert_eq!(user_folder(dirs, "XDG_PICTURES_DIR", Path::new("/home/ana")), Some("/home/ana/Imagens".into()));
        assert_eq!(user_folder("XDG_PICTURES_DIR=\"/data/pictures\"", "XDG_PICTURES_DIR", Path::new("/home/ana")), Some("/data/pictures".into()));
        assert_eq!(user_folder("XDG_PICTURES_DIR=\"\"", "XDG_PICTURES_DIR", Path::new("/home/ana")), None);
        assert_eq!(value("PRETTY_HOSTNAME=\"Ana's laptop\"\nICON_NAME=computer\n", "PRETTY_HOSTNAME").as_deref(), Some("Ana's laptop"));
        assert_eq!(value("ICON_NAME=computer", "PRETTY_HOSTNAME"), None);
    }

    #[test]
    fn program_paths_survive_the_exec_line() {
        assert_eq!(quoted(Path::new("/usr/bin/lumen")), "\"/usr/bin/lumen\"");
        assert_eq!(quoted(Path::new("/home/a b/100%/$x")), "\"/home/a b/100%%/\\\\$x\"");
    }
}
