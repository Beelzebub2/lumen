//! Keeps an installed Lumen up to date from its GitHub releases.
//!
//! Every few hours, and when the person asks, the app asks GitHub for the latest release. When it is newer, the app
//! downloads that release's Lumen Setup over HTTPS, checks it against the SHA-256 GitHub recorded for the upload, and
//! tells the window, which offers a restart. Restarting runs the setup in update mode on the folder Lumen is installed
//! in; the setup waits for Lumen to close, replaces it and opens it again.
//!
//! Only a copy installed by Lumen Setup updates itself: a copy run from a build folder has no setup to hand over to.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use tokio::sync::Notify;

const LATEST: &str = "https://api.github.com/repos/Beelzebub2/lumen/releases/latest";
const DOWNLOAD_PREFIX: &str = "https://github.com/Beelzebub2/lumen/releases/download/";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const FIRST_CHECK_AFTER: Duration = Duration::from_secs(5);
/// How long GitHub has to name the latest release.
const ANSWER_WITHIN: Duration = Duration::from_secs(20);
const MAX_SETUP_BYTES: u64 = 200 * 1024 * 1024;
/// Written next to Lumen.exe by Lumen Setup; its presence marks an installed copy.
const UNINSTALLER: &str = "Uninstall Lumen.exe";

/// What the window shows about updates.
#[derive(Clone, PartialEq, Debug)]
pub enum UpdateState {
    /// Not checked yet.
    NotYet,
    /// Lumen Setup didn't install this copy, so it doesn't update itself.
    Never,
    Checking,
    Downloading { version: String },
    /// There was nothing newer, at this time in milliseconds since the epoch.
    Current { checked: u64 },
    /// What went wrong, in words for the person.
    Failed(String),
    /// Downloaded and checked; a restart installs it.
    Ready { version: String },
}

pub struct Updater {
    state: Mutex<UpdateState>,
    /// The checked setup waiting to run, once one is ready.
    setup: Mutex<Option<PathBuf>>,
    /// The person asked to check now.
    asked: Notify,
}

/// A release's setup, as picked from the GitHub API.
#[derive(Debug, PartialEq)]
struct Download {
    version: String,
    url: String,
    size: u64,
    sha256: String,
}

impl Updater {
    pub fn new() -> Updater {
        Updater { state: Mutex::new(UpdateState::NotYet), setup: Mutex::new(None), asked: Notify::new() }
    }

    pub fn state(&self) -> UpdateState {
        self.state.lock().unwrap().clone()
    }

    /// Starts checking in the background, if this copy was installed by Lumen Setup.
    pub fn start(updater: Arc<Updater>, notify: Arc<dyn Fn() + Send + Sync>) {
        if install_dir().is_none() {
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

    /// Looks for a newer release and downloads its setup, showing how that goes.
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
                match save(&client, &download).await {
                    Ok(path) => {
                        *self.setup.lock().unwrap() = Some(path);
                        UpdateState::Ready { version }
                    }
                    Err(error) => failed(error, format!("Couldn't download Lumen {version}. Try again later.")),
                }
            }
            Err(error) => failed(error, "Couldn't check. See if you're online, or try again later.".into()),
        };
        show(state);
    }

    /// Runs the downloaded setup on Lumen's folder. The caller then closes Lumen, which the setup waits for.
    pub fn install(&self) -> Result<(), String> {
        let setup = self.setup.lock().unwrap().clone().ok_or("No update is ready.")?;
        let dir = install_dir().ok_or("This copy of Lumen wasn't installed by Lumen Setup.")?;
        std::process::Command::new(&setup)
            .arg("--update")
            .arg("--install-dir")
            .arg(&dir)
            .current_dir(std::env::temp_dir())
            .spawn()
            .map_err(|error| format!("Couldn't start the update: {error}"))?;
        Ok(())
    }
}

/// The folder of this Lumen, if Lumen Setup installed it there.
fn install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join(UNINSTALLER).is_file().then(|| dir.to_path_buf())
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
async fn newer() -> Result<Option<(reqwest::Client, Download)>, String> {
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
    let download = pick(&release).ok_or("The latest release has no setup Lumen can trust.")?;
    Ok(is_newer(&download.version, &current).then_some((client, download)))
}

/// Downloads a release's setup to a folder of its own. Returns where it is.
async fn save(client: &reqwest::Client, download: &Download) -> Result<PathBuf, String> {
    let folder = std::env::temp_dir().join("Lumen Update");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let path = folder.join(format!("Lumen-Setup-{}.exe", download.version));
    fetch(client, download, &path).await?;
    Ok(path)
}

/// Downloads the setup to `path` and checks it, deleting it unless it matches.
async fn fetch(client: &reqwest::Client, download: &Download, path: &Path) -> Result<(), String> {
    let mut response = client
        .get(&download.url)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut bytes = Vec::with_capacity(download.size as usize);
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len() as u64 + chunk.len() as u64 > download.size.min(MAX_SETUP_BYTES) {
            return Err("The download is bigger than GitHub said.".into());
        }
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
    }
    if bytes.len() as u64 != download.size {
        return Err("The download stopped early.".into());
    }
    let actual: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if actual != download.sha256 {
        return Err("The download doesn't match the release.".into());
    }
    std::fs::write(path, &bytes).map_err(|error| error.to_string())
}

/// The setup of a release, if it has one Lumen can trust: named `Lumen-Setup-<version>.exe`, from this
/// repository's releases, with a SHA-256 digest.
fn pick(release: &serde_json::Value) -> Option<Download> {
    if release["draft"].as_bool().unwrap_or(false) || release["prerelease"].as_bool().unwrap_or(false) {
        return None;
    }
    let version = release["tag_name"].as_str()?.strip_prefix('v')?.to_owned();
    parse_version(&version)?;
    let name = format!("Lumen-Setup-{version}.exe");
    let asset = release["assets"].as_array()?.iter().find(|asset| asset["name"].as_str() == Some(name.as_str()))?;
    let url = asset["browser_download_url"].as_str()?;
    if !url.starts_with(DOWNLOAD_PREFIX) {
        return None;
    }
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let size = asset["size"].as_u64().filter(|size| *size > 0)?;
    Some(Download { version, url: url.to_owned(), size, sha256 })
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
    use serde_json::json;

    const SHA: &str = "f92c6a5f5d6f473a288325bc4a6f3704d0437969b0aed32a53d867503d3653c5";

    fn release(tag: &str, name: &str, url: &str, digest: &str) -> serde_json::Value {
        json!({
            "tag_name": tag, "draft": false, "prerelease": false,
            "assets": [
                { "name": "lumen-1.2.0.apk", "browser_download_url": url, "size": 21_000_000, "digest": digest },
                { "name": name, "browser_download_url": url, "size": 4_900_000, "digest": digest }
            ]
        })
    }

    #[test]
    fn picks_the_setup_of_the_release() {
        let url = "https://github.com/Beelzebub2/lumen/releases/download/v1.2.0/Lumen-Setup-1.2.0.exe";
        let picked = pick(&release("v1.2.0", "Lumen-Setup-1.2.0.exe", url, &format!("sha256:{SHA}")));
        assert_eq!(
            picked,
            Some(Download { version: "1.2.0".into(), url: url.into(), size: 4_900_000, sha256: SHA.into() })
        );
    }

    #[test]
    fn refuses_what_it_cannot_trust() {
        let url = "https://github.com/Beelzebub2/lumen/releases/download/v1.2.0/Lumen-Setup-1.2.0.exe";
        let digest = format!("sha256:{SHA}");
        assert_eq!(pick(&release("v1.3.0", "Lumen-Setup-1.2.0.exe", url, &digest)), None);
        assert_eq!(pick(&release("v1.2.0", "Lumen-Setup-1.2.0.exe", "https://example.com/x.exe", &digest)), None);
        assert_eq!(pick(&release("v1.2.0", "Lumen-Setup-1.2.0.exe", url, "")), None);
        assert_eq!(pick(&release("v1.2.0", "Lumen-Setup-1.2.0.exe", url, "sha256:abc")), None);
        assert_eq!(pick(&release("nightly", "Lumen-Setup-1.2.0.exe", url, &digest)), None);
        let mut draft = release("v1.2.0", "Lumen-Setup-1.2.0.exe", url, &digest);
        draft["draft"] = json!(true);
        assert_eq!(pick(&draft), None);
    }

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
