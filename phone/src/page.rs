//! The browser viewer's page: its files, and the headers they are served with.

pub struct Asset {
    path: &'static str,
    pub body: &'static [u8],
    pub kind: &'static str,
}

const ASSETS: &[Asset] = &[
    Asset { path: "/", body: include_bytes!("../web/index.html"), kind: "text/html; charset=utf-8" },
    Asset { path: "/app.js", body: include_bytes!("../web/app.js"), kind: "text/javascript; charset=utf-8" },
    Asset { path: "/secure.js", body: include_bytes!("../web/secure.js"), kind: "text/javascript; charset=utf-8" },
    Asset { path: "/noble.js", body: include_bytes!("../web/noble.js"), kind: "text/javascript; charset=utf-8" },
    Asset { path: "/app.css", body: include_bytes!("../web/app.css"), kind: "text/css; charset=utf-8" },
    Asset { path: "/icon.png", body: include_bytes!("../../desktop/kit/assets/128x128.png"), kind: "image/png" },
    Asset { path: "/geist.ttf", body: include_bytes!("../../desktop/kit/assets/geist.ttf"), kind: "font/ttf" },
];

const SECURITY_HEADERS: &str = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
X-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'; \
img-src 'self' data: blob:; connect-src 'self' ws: wss:; media-src 'self' blob:; object-src 'none'; base-uri 'none'; \
frame-ancestors 'none'; form-action 'none'\r\n";

/// The file at `path`.
pub fn asset(path: &str) -> Option<&'static Asset> {
    ASSETS.iter().find(|asset| asset.path == path)
}

/// What comes before a response's body.
pub fn head(status: &str, kind: &str, length: usize) -> String {
    format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nConnection: close\r\n{SECURITY_HEADERS}\r\n")
}
