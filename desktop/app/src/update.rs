//! Keeps an installed Lumen up to date from its GitHub releases.
//!
//! Every few hours, and when the person asks, the app asks GitHub for the latest release. When it is newer, the window
//! offers it. How it then gets on this PC is in `setup`: on Windows the app downloads and installs it, on Linux it
//! shows where the packages are. Only an installed copy looks for updates, not one run from a build folder.

#[cfg_attr(target_os = "linux", path = "linux/setup.rs")]
mod setup;

pub use setup::WORDS;

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Notify;

const LATEST: &str = "https://api.github.com/repos/Beelzebub2/lumen/releases/latest";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(5);
/// How long GitHub has to name the latest release.
const ANSWER_WITHIN: Duration = Duration::from_secs(20);

/// What the window says about updates where systems differ.
pub struct Words {
    /// About a copy that doesn't look for updates.
    pub never: &'static str,
    /// After "Lumen" and the new version: in the side bar, and in the settings.
    pub ready: (&'static str, &'static str),
    /// The button that gets it, and the same once pressed.
    pub get: (&'static str, &'static str),
}

/// What the window shows about updates.
#[derive(Clone, PartialEq, Debug)]
pub enum UpdateState {
    /// Not checked yet.
    NotYet,
    /// This copy was not installed, so it doesn't look for updates.
    Never,
    Checking,
    Downloading { version: String },
    /// There was nothing newer, at this time in milliseconds since the epoch.
    Current { checked: u64 },
    /// What went wrong, in words for the person.
    Failed(String),
    /// Found, and on Windows downloaded and checked: a restart installs it.
    Ready { version: String },
}

pub struct Updater {
    state: Mutex<UpdateState>,
    /// What installs the update, once there is one.
    setup: Mutex<Option<setup::Ready>>,
    /// The person asked to check now.
    asked: Notify,
}

impl Updater {
    pub fn new() -> Updater {
        Updater { state: Mutex::new(UpdateState::NotYet), setup: Mutex::new(None), asked: Notify::new() }
    }

    pub fn state(&self) -> UpdateState {
        self.state.lock().unwrap().clone()
    }

    /// Starts checking in the background, if this copy was installed.
    pub fn start(updater: Arc<Updater>, notify: Arc<dyn Fn() + Send + Sync>) {
        if !setup::installed() {
            *updater.state.lock().unwrap() = UpdateState::Never;
            return;
        }
        tokio::spawn(async move {
            updater.wait(FIRST_CHECK_AFTER).await;
            loop {
                updater.check(&notify).await;
                if matches!(updater.state(), UpdateState::Ready { .. }) {
                    break;
                }
                updater.wait(CHECK_EVERY).await;
            }
        });
    }

    /// Checks now instead of at the next time it is due, unless a check runs already or an update waits.
    pub fn check_now(&self) {
        let mut state = self.state.lock().unwrap();
        if matches!(*state, UpdateState::NotYet | UpdateState::Current { .. } | UpdateState::Failed(_)) {
            *state = UpdateState::Checking;
            self.asked.notify_one();
        }
    }

    /// Waits until the next check is due, or the person asks for one.
    async fn wait(&self, due: Duration) {
        tokio::select! {
            _ = tokio::time::sleep(due) => {}
            _ = self.asked.notified() => {}
        }
    }

    /// Looks for a newer release and gets its setup, showing how that goes.
    async fn check(&self, notify: &Arc<dyn Fn() + Send + Sync>) {
        let show = |state| {
            *self.state.lock().unwrap() = state;
            notify();
        };
        log::info!("Checking for updates");
        show(UpdateState::Checking);
        // Offline, rate limited or GitHub down: tried again at the next check.
        let failed = |error: String, told: String| {
            log::warn!("Update check: {error}");
            UpdateState::Failed(told)
        };
        let state = match newer().await {
            Ok(None) => UpdateState::Current { checked: now_ms() },
            Ok(Some((client, download))) => {
                let version = download.version.clone();
                show(UpdateState::Downloading { version: version.clone() });
                match setup::get(&client, download).await {
                    Ok(ready) => {
                        *self.setup.lock().unwrap() = Some(ready);
                        UpdateState::Ready { version }
                    }
                    Err(error) => failed(error, format!("Couldn't download Lumen {version}. Try again later.")),
                }
            }
            Err(error) => failed(error, "Couldn't check. See if you're online, or try again later.".into()),
        };
        show(state);
    }

    /// Installs the update, or shows the person where it is. Returns whether Lumen has to close for that now.
    pub fn install(&self) -> Result<bool, String> {
        setup::install(self.setup.lock().unwrap().as_ref().ok_or("No update is ready.")?)
    }
}

/// This copy's version.
fn current() -> String {
    // For testing a debug build: LUMEN_VERSION=1.0.0 makes the latest release newer than this copy.
    #[cfg(debug_assertions)]
    if let Ok(version) = std::env::var("LUMEN_VERSION") {
        return version;
    }
    env!("CARGO_PKG_VERSION").to_string()
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

/// The latest release's setup when it is newer than this copy, with the client to download it.
async fn newer() -> Result<Option<(reqwest::Client, setup::Download)>, String> {
    let current = current();
    let client = reqwest::Client::builder()
        .user_agent(format!("Lumen-Desktop/{current}"))
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|error| error.to_string())?;

    let release: serde_json::Value = client
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(ANSWER_WITHIN)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|error| error.to_string())?
        .json()
        .await
        .map_err(|error| error.to_string())?;
    let download = setup::pick(&release).ok_or("The latest release has nothing for this PC that Lumen can trust.")?;
    Ok(is_newer(&download.version, &current).then_some((client, download)))
}

fn parse_version(text: &str) -> Option<[u64; 3]> {
    let core = text.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

/// Whether `candidate` is later than `current`. Anything unreadable is never newer.
fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn asking_twice_checks_once() {
        let updater = Updater::new();
        updater.check_now();
        updater.check_now();
        assert_eq!(updater.state(), UpdateState::Checking);
        let long = Duration::from_secs(60);
        let soon = Duration::from_millis(20);
        assert!(tokio::time::timeout(soon, updater.wait(long)).await.is_ok(), "the check that was asked for starts");
        assert!(tokio::time::timeout(soon, updater.wait(long)).await.is_err(), "and no other follows it");

        let ready = UpdateState::Ready { version: "9.9.9".into() };
        *updater.state.lock().unwrap() = ready.clone();
        updater.check_now();
        assert_eq!(updater.state(), ready);
    }

    #[test]
    fn compares_versions() {
        assert!(is_newer("1.2.0", "1.1.9"));
        assert!(is_newer("1.10.0", "1.9.0"));
        assert!(!is_newer("1.1.0", "1.1.0"));
        assert!(!is_newer("1.0.9", "1.1.0"));
        assert!(!is_newer("1.2", "1.0.0"));
        assert!(!is_newer("1.2.0.1", "1.0.0"));
        assert!(!is_newer("garbage", "1.0.0"));
    }
}
