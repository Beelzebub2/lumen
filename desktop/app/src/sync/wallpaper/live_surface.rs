//! A live wallpaper is a recognized renderer attached directly to the Windows desktop shell.
//! Never rank an unknown desktop child as a fallback, even when it fills the whole screen.

pub(super) fn recognized(host_class: &str, host_exe: &str, renderer_exe: &str) -> bool {
    const RENDERERS: &[&str] = &[
        "wallpaper32.exe", "wallpaper64.exe", "webwallpaper32.exe",
        "Lively.Player.CefSharp.exe", "Lively.Player.WebView2.exe", "Lively.Player.Vlc.exe", "Lively.Player.Wmf.exe",
        "Sucrose.Live.CefSharp.exe", "Sucrose.Live.MpvPlayer.exe", "Sucrose.Live.VlcPlayer.exe", "Sucrose.Live.WebView.exe",
    ];
    matches!(host_class, "Progman" | "WorkerW")
        && host_exe.eq_ignore_ascii_case("explorer.exe")
        && RENDERERS.iter().any(|name| renderer_exe.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::recognized;

    #[test]
    fn an_unknown_or_settings_child_is_never_a_wallpaper() {
        for name in ["", "widget.exe", "explorer.exe", "ui32.exe", "Lively.exe", "lively-widget.exe", "Sucrose.Portal.exe", "mpv.exe"] {
            assert!(!recognized("WorkerW", "explorer.exe", name), "{name}");
        }
    }

    #[test]
    fn accepts_known_renderers_only_on_shell_hosts() {
        for name in ["Wallpaper64.EXE", "webwallpaper32.exe", "Lively.Player.WebView2.exe", "Sucrose.Live.MpvPlayer.exe"] {
            for shell in ["Progman", "WorkerW"] {
                assert!(recognized(shell, "Explorer.exe", name));
                assert!(!recognized(shell, "widget.exe", name));
            }
            assert!(!recognized("OtherWindow", "explorer.exe", name));
        }
    }
}
