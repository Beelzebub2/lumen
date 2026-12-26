//! Updates on Linux: Lumen came as a package, which the system's own tools install, so Lumen only tells when there is a
//! newer one and opens its page.

use super::{parse_version, Words};
use crate::system;

const PAGE: &str = "https://github.com/Beelzebub2/lumen/releases/tag/";

pub const WORDS: Words = Words {
    never: "This copy doesn't look for updates. One installed from a package does.",
    ready: ("is out", "is out"),
    get: ("Get it", "Opening its page…"),
};

/// The page of the release.
pub type Ready = String;

/// A release that has packages for Linux.
#[derive(Debug, PartialEq)]
pub struct Download {
    pub version: String,
}

/// Whether this copy came from a package.
pub fn installed() -> bool {
    // For testing a debug build: with LUMEN_VERSION set, it looks for updates as an installed one does.
    cfg!(debug_assertions) && std::env::var_os("LUMEN_VERSION").is_some() || system::program().is_some_and(|program| program.starts_with("/usr"))
}

pub fn pick(release: &serde_json::Value) -> Option<Download> {
    if release["draft"].as_bool().unwrap_or(false) || release["prerelease"].as_bool().unwrap_or(false) {
        return None;
    }
    let version = release["tag_name"].as_str()?.strip_prefix('v')?.to_owned();
    parse_version(&version)?;
    let package = |name: &str| name.ends_with(".deb") || name.ends_with(".rpm");
    let has = release["assets"].as_array()?.iter().any(|asset| asset["name"].as_str().is_some_and(package));
    has.then_some(Download { version })
}

/// There is nothing to download: the page is where the packages are.
pub async fn get(_client: &reqwest::Client, download: Download, _progress: &(dyn Fn(u8) + Send + Sync)) -> Result<Ready, String> {
    Ok(format!("{PAGE}v{}", download.version))
}

pub fn install(page: &Ready, _amoled: bool) -> Result<bool, String> {
    system::open_page(page).map(|()| false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_releases_with_a_package_are_offered() {
        let release = |tag: &str, asset: &str| json!({ "tag_name": tag, "assets": [{ "name": "lumen-1.7.0.apk" }, { "name": asset }] });
        assert_eq!(pick(&release("v1.7.0", "lumen_1.7.0_amd64.deb")), Some(Download { version: "1.7.0".into() }));
        assert_eq!(pick(&release("v1.7.0", "Lumen-Setup-1.7.0.exe")), None);
        assert_eq!(pick(&release("../x", "lumen_1.7.0_amd64.deb")), None);
        let mut draft = release("v1.7.0", "lumen_1.7.0_amd64.deb");
        draft["prerelease"] = json!(true);
        assert_eq!(pick(&draft), None);
    }
}
