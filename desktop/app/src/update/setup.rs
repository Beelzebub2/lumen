//! Updates on Windows: PhoneDeskSync downloads the release's PhoneDeskSync Setup over HTTPS and checks it against the SHA-256 GitHub
//! recorded for the upload. Restarting runs the setup in update mode on the folder PhoneDeskSync is installed in; the setup
//! waits for PhoneDeskSync to close, replaces it and opens it again.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{parse_version, Words};

use lumen_kit::release_origin;
const MAX_SETUP_BYTES: u64 = 200 * 1024 * 1024;
/// Written next to Lumen.exe by PhoneDeskSync Setup; its presence marks an installed copy.
const UNINSTALLER: &str = "Uninstall Lumen.exe";

pub const WORDS: Words = Words {
    never: "This copy doesn't update itself. One installed with PhoneDeskSync Setup does.",
    ready: ("is ready", "is ready to install"),
    get: ("Restart to install", "Restarting…"),
};

/// The checked setup, waiting to run.
pub type Ready = PathBuf;

/// A release's setup, as picked from the GitHub API.
#[derive(Debug, PartialEq)]
pub struct Download {
    pub version: String,
    url: String,
    size: u64,
    sha256: String,
}

/// The folder of this PhoneDeskSync, if PhoneDeskSync Setup installed it there.
fn install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join(UNINSTALLER).is_file().then(|| dir.to_path_buf())
}

/// Whether this copy was installed from the Microsoft Store.
pub fn from_store() -> bool {
    static STORE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *STORE.get_or_init(|| {
        use windows::ApplicationModel::{Package, PackageSignatureKind};
        use windows::Win32::System::Com::CoIncrementMTAUsage;
        let _ = unsafe { CoIncrementMTAUsage() };
        Package::Current()
            .and_then(|pkg| pkg.SignatureKind())
            .is_ok_and(|kind| kind == PackageSignatureKind::Store)
    })
}

pub fn installed() -> bool {
    if crate::explorer::is_packaged() {
        return false;
    }
    install_dir().is_some()
}

/// Runs the downloaded setup on PhoneDeskSync's folder, and has PhoneDeskSync close, which the setup waits for.
pub fn install(setup: &Ready, amoled: bool) -> Result<bool, String> {
    let dir = install_dir().ok_or("This copy of PhoneDeskSync wasn't installed by PhoneDeskSync Setup.")?;
    std::process::Command::new(setup)
        .arg("--update")
        .arg("--install-dir")
        .arg(&dir)
        // The setup's window wears the theme that PhoneDeskSync does.
        .args(amoled.then_some("--amoled"))
        .current_dir(std::env::temp_dir())
        .spawn()
        .map_err(|error| format!("Couldn't start the update: {error}"))?;
    Ok(true)
}

/// Downloads a release's setup to a folder of its own, and tells `progress` how much of it is here, in percent. Returns
/// where it is.
pub async fn get(client: &reqwest::Client, download: Download, progress: &(dyn Fn(u8) + Send + Sync)) -> Result<PathBuf, String> {
    progress(0);
    let folder = std::env::temp_dir().join("Lumen Update");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let path = folder.join(format!("Lumen-Setup-{}.exe", download.version));
    fetch(client, &download, &path, progress).await?;
    Ok(path)
}

/// Downloads the setup to `path` and checks it, deleting it unless it matches.
async fn fetch(client: &reqwest::Client, download: &Download, path: &Path, progress: &(dyn Fn(u8) + Send + Sync)) -> Result<(), String> {
    let mut response = client
        .get(&download.url)
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut bytes = Vec::with_capacity(download.size as usize);
    let mut told = 0;
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len() as u64 + chunk.len() as u64 > download.size.min(MAX_SETUP_BYTES) {
            return Err("The download is bigger than GitHub said.".into());
        }
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
        let percent = (bytes.len() as u64 * 100 / download.size) as u8;
        if percent > told {
            told = percent;
            progress(percent);
        }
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

/// The setup of a release, if it has one PhoneDeskSync can trust: named `PhoneDeskSync-Setup-<version>.exe` (or its original `Lumen-Setup-` name), from this
/// repository's releases, with a SHA-256 digest.
pub fn pick(release: &serde_json::Value) -> Option<Download> {
    if release["draft"].as_bool().unwrap_or(false) || release["prerelease"].as_bool().unwrap_or(false) {
        return None;
    }
    let version = release["tag_name"].as_str()?.strip_prefix('v')?.to_owned();
    parse_version(&version)?;
    let assets = release["assets"].as_array()?;
    let (asset, name) = [format!("PhoneDeskSync-Setup-{version}.exe"), format!("Lumen-Setup-{version}.exe")].into_iter().find_map(|name| {
        assets.iter().find(|a| a["name"].as_str() == Some(&name)).map(|a| (a, name))
    })?;
    let url = asset["browser_download_url"].as_str()?;
    if !release_origin::asset(url, &version, &name) {
        return None;
    }
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let size = asset["size"].as_u64().filter(|size| (1..=MAX_SETUP_BYTES).contains(size))?;
    Some(Download { version, url: url.to_owned(), size, sha256 })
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
    fn accepts_both_setup_names_from_the_renamed_repository() {
        for name in ["Lumen-Setup-1.2.0.exe", "PhoneDeskSync-Setup-1.2.0.exe"] {
            let url = format!("https://github.com/Beelzebub2/phonedesksync/releases/download/v1.2.0/{name}");
            let picked = pick(&release("v1.2.0", name, &url, &format!("sha256:{SHA}"))).unwrap();
            assert_eq!(picked.url, url);
        }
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
}
