//! Picks updates out of what GitHub's releases API answers.

use serde_json::Value;

pub use lumen_kit::release_origin::LATEST as LATEST_URL;
use lumen_kit::release_origin;
const MAX_APK_BYTES: u64 = 200 * 1024 * 1024;

/// A PhoneDeskSync release with an APK this phone can install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// In bytes, as GitHub reports it.
    pub size: u64,
    /// SHA-256 of the APK in lowercase hex, from GitHub's own record of the upload.
    pub sha256: String,
}

/// The APK of the release GitHub described, or None when it has none PhoneDeskSync can trust: it must be named
/// `phonedesksync-<version>.apk` (or its original `lumen-` name), come from this repository's releases and have a SHA-256 digest.
pub fn pick(answer: &str) -> Option<Release> {
    let release: Value = serde_json::from_str(answer).ok()?;
    if release["draft"].as_bool() != Some(false) || release["prerelease"].as_bool() != Some(false) {
        return None;
    }
    let version = release["tag_name"].as_str()?.strip_prefix('v')?;
    parse(version)?;
    let assets = release["assets"].as_array()?;
    let (asset, name) = [format!("phonedesksync-{version}.apk"), format!("lumen-{version}.apk")].into_iter().find_map(|name| {
        assets.iter().find(|a| a["name"].as_str() == Some(&name)).map(|a| (a, name))
    })?;
    let url = asset["browser_download_url"].as_str().filter(|url| release_origin::asset(url, version, &name))?;
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?.to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let size = asset["size"].as_u64().filter(|size| (1..=MAX_APK_BYTES).contains(size))?;
    Some(Release { version: version.into(), url: url.into(), size, sha256 })
}

/// Plain `major.minor.patch`, the only kind of version PhoneDeskSync's releases use.
fn parse(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|part| part.bytes().all(|byte| byte.is_ascii_digit()).then(|| part.parse().ok()).flatten());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

/// Whether `candidate` is a later version than `current`. Anything unreadable is never newer.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse(candidate), parse(current)), (Some(candidate), Some(current)) if candidate > current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DOWNLOAD_PREFIX: &str = "https://github.com/Beelzebub2/lumen/releases/download/";
    const SHA: &str = "f92c6a5f5d6f473a288325bc4a6f3704d0437969b0aed32a53d867503d3653c5";

    fn release() -> Value {
        json!({
            "tag_name": "v1.2.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                { "name": "lumen-1.2.0.apk.sha256", "browser_download_url": format!("{DOWNLOAD_PREFIX}v1.2.0/lumen-1.2.0.apk.sha256"), "size": 82, "digest": format!("sha256:{SHA}") },
                { "name": "lumen-1.2.0.apk", "browser_download_url": format!("{DOWNLOAD_PREFIX}v1.2.0/lumen-1.2.0.apk"), "size": 21_000_000, "digest": format!("sha256:{SHA}") },
            ],
        })
    }

    #[test]
    fn picks_the_apk_of_the_release() {
        let picked = pick(&release().to_string()).unwrap();
        assert_eq!((picked.version.as_str(), picked.size, picked.sha256.as_str()), ("1.2.0", 21_000_000, SHA));
        assert!(picked.url.ends_with("/v1.2.0/lumen-1.2.0.apk"));
    }

    #[test]
    fn accepts_both_asset_names_from_the_renamed_repository() {
        for name in ["lumen-1.2.0.apk", "phonedesksync-1.2.0.apk"] {
            let mut item = release();
            item["assets"][1]["name"] = json!(name);
            let url = format!("https://github.com/Beelzebub2/phonedesksync/releases/download/v1.2.0/{name}");
            item["assets"][1]["browser_download_url"] = json!(url);
            assert_eq!(pick(&item.to_string()).unwrap().url, url);
        }
    }

    #[test]
    fn refuses_what_it_cannot_trust() {
        let refused = |change: &dyn Fn(&mut Value)| {
            let mut release = release();
            change(&mut release);
            assert_eq!(pick(&release.to_string()), None, "{release}");
        };
        refused(&|release| release["draft"] = json!(true));
        refused(&|release| release["prerelease"] = json!(true));
        // The APK must carry the release's own version.
        refused(&|release| release["tag_name"] = json!("v1.3.0"));
        refused(&|release| release["tag_name"] = json!("nightly"));
        // Only this repository's downloads, and only with a SHA-256 digest.
        refused(&|release| release["assets"][1]["browser_download_url"] = json!("https://example.com/lumen-1.2.0.apk"));
        refused(&|release| release["assets"][1]["digest"] = json!(""));
        refused(&|release| release["assets"][1]["digest"] = json!("sha1:abc"));
        refused(&|release| release["assets"][1]["size"] = json!(0));
        refused(&|release| release["assets"][1]["size"] = json!(MAX_APK_BYTES + 1));
        assert_eq!(pick("<html>"), None);
    }

    #[test]
    fn compares_versions() {
        assert!(is_newer("1.2.0", "1.1.9"));
        assert!(is_newer("1.10.0", "1.9.0"));
        assert!(is_newer("2.0.0", "1.99.99"));
        assert!(!is_newer("1.1.0", "1.1.0"));
        assert!(!is_newer("1.0.9", "1.1.0"));
        assert!(!is_newer("garbage", "1.0.0"));
        assert!(!is_newer("1.2", "1.0.0"));
        assert!(!is_newer("1.2.0.1", "1.0.0"));
    }
}
