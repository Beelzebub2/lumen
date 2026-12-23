//! What one server gives away. Each limit is an environment variable, so an operator changes it without a rebuild.
use std::str::FromStr;

#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    /// Phones and PCs connected at once, on the whole server.
    pub phones: usize,
    pub pcs: usize,
    /// Pairs one account may have connected at once, and enrolled.
    pub live_pairs: usize,
    pub saved_pairs: u32,
    /// How old a GitHub account must be to sign in.
    pub account_days: u64,
    /// Messages and sound from one device, in bytes a second.
    pub link_rate: u64,
    /// Forwarded video of one pair and of the whole server, in bytes a second.
    pub video_rate: u64,
    pub server_video_rate: u64,
    /// Bytes a calendar month, in and out. After that only messages pass, slowly.
    pub account_month: u64,
    pub server_month: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            phones: 5,
            pcs: 5,
            live_pairs: 2,
            saved_pairs: 4,
            account_days: 30,
            link_rate: 128 * 1024,
            video_rate: 500_000,
            server_video_rate: 2_500_000,
            account_month: 20_000_000_000,
            server_month: 500_000_000_000,
        }
    }
}

impl Limits {
    /// A value that can't be read stops the relay: running with a limit nobody asked for would be worse.
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        fn set<T: FromStr>(
            get: &impl Fn(&str) -> Option<String>,
            name: &str,
            value: &mut T,
        ) -> Result<(), String> {
            if let Some(text) = get(name) {
                *value = text
                    .trim()
                    .parse()
                    .map_err(|_| format!("{name} is not a whole number"))?;
            }
            Ok(())
        }
        let mut limits = Self::default();
        set(&get, "LUMEN_MAX_PHONES", &mut limits.phones)?;
        set(&get, "LUMEN_MAX_PCS", &mut limits.pcs)?;
        set(&get, "LUMEN_MAX_LIVE_PAIRS", &mut limits.live_pairs)?;
        set(&get, "LUMEN_MAX_SAVED_PAIRS", &mut limits.saved_pairs)?;
        set(&get, "LUMEN_MIN_ACCOUNT_DAYS", &mut limits.account_days)?;
        set(&get, "LUMEN_LINK_BYTES_PER_SECOND", &mut limits.link_rate)?;
        set(&get, "LUMEN_VIDEO_BYTES_PER_SECOND", &mut limits.video_rate)?;
        set(&get, "LUMEN_SERVER_VIDEO_BYTES_PER_SECOND", &mut limits.server_video_rate)?;
        set(&get, "LUMEN_ACCOUNT_BYTES_PER_MONTH", &mut limits.account_month)?;
        set(&get, "LUMEN_SERVER_BYTES_PER_MONTH", &mut limits.server_month)?;
        if limits.link_rate == 0 {
            return Err("LUMEN_LINK_BYTES_PER_SECOND must be more than 0".into());
        }
        Ok(limits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_what_is_set_and_refuses_nonsense() {
        let limits = Limits::read(|name| (name == "LUMEN_MAX_PHONES").then(|| " 12 ".into())).unwrap();
        assert_eq!(limits, Limits { phones: 12, ..Limits::default() });
        for bad in ["-1", "many", ""] {
            assert!(Limits::read(|name| (name == "LUMEN_MAX_PCS").then(|| bad.into())).is_err());
        }
        assert!(Limits::read(|name| name.starts_with("LUMEN_LINK").then(|| "0".into())).is_err());
    }
}
