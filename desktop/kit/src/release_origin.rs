//! The repository ID is unchanged by a rename. Accept only official, version-specific release URLs.

pub const LATEST: &str = "https://api.github.com/repositories/1491809710/releases/latest";
const ORIGINS: [&str; 2] = ["https://github.com/Beelzebub2/phonedesksync", "https://github.com/Beelzebub2/lumen"];

fn matches(url: &str, version: &str, path: &str) -> bool {
    let mut parts = version.split('.');
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit());
    (0..3).all(|_| parts.next().is_some_and(numeric)) && parts.next().is_none()
        && ORIGINS.iter().any(|origin| url.strip_prefix(origin) == Some(path))
}

/// The filename comes from the platform's explicit list, never an arbitrary name from the feed.
pub fn asset(url: &str, version: &str, filename: &str) -> bool {
    matches(url, version, &format!("/releases/download/v{version}/{filename}"))
}

/// Linux opens the official release page in the browser rather than running a downloaded binary.
pub fn page(url: &str, version: &str) -> bool {
    matches(url, version, &format!("/releases/tag/v{version}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_exact_asset_and_tag_at_either_repository_name() {
        for origin in ORIGINS {
            assert!(asset(&format!("{origin}/releases/download/v1.14.0/lumen-1.14.0.apk"), "1.14.0", "lumen-1.14.0.apk"));
            assert!(page(&format!("{origin}/releases/tag/v1.14.0"), "1.14.0"));
        }
    }

    #[test]
    fn rejects_other_origins_versions_names_and_noncanonical_urls() {
        let origin = ORIGINS[0];
        let path = "/releases/download/v1.14.0/lumen-1.14.0.apk";
        for url in [format!("{origin}-other{path}"), format!("https://github.com/other/phonedesksync{path}"),
            format!("{origin}{path}?x"), format!("{origin}{path}#x"), format!("{origin}{}", path.replace("/v1.14.0/", "/v1.13.0/")),
            format!("{origin}{}", path.replace("lumen-", "other-"))] {
            assert!(!asset(&url, "1.14.0", "lumen-1.14.0.apk"));
        }
        assert!(!page(&format!("{origin}/releases/tag/v1.2.3/extra"), "1.2.3/extra"));
    }
}
