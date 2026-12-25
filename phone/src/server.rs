//! The phone's web server on the local network: the browser viewer's page, `/info`, the viewers' signaling
//! WebSocket (`/signal`) and linked PCs' WebSocket (`/link`). Plain HTTP/1.1, one request per connection.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::WebSocketStream;

use crate::core::Core;

pub type Socket = lumen_link::remote::Socket;

const PORTS: std::ops::RangeInclusive<u16> = 8080..=8090;
const MAX_HEAD: usize = 8 * 1024;

struct Asset {
    path: &'static str,
    body: &'static [u8],
    kind: &'static str,
}

const ASSETS: &[Asset] = &[
    Asset { path: "/", body: include_bytes!("../web/index.html"), kind: "text/html; charset=utf-8" },
    Asset { path: "/app.js", body: include_bytes!("../web/app.js"), kind: "text/javascript; charset=utf-8" },
    Asset { path: "/app.css", body: include_bytes!("../web/app.css"), kind: "text/css; charset=utf-8" },
    Asset { path: "/icon.svg", body: include_bytes!("../web/icon.svg"), kind: "image/svg+xml" },
    Asset { path: "/geist.ttf", body: include_bytes!("../../desktop/kit/assets/geist.ttf"), kind: "font/ttf" },
];

const SECURITY_HEADERS: &str = "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n\
X-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self'; \
img-src 'self' data: blob:; connect-src 'self' ws: wss:; media-src 'self' blob:; object-src 'none'; base-uri 'none'; \
frame-ancestors 'none'; form-action 'none'\r\n";

pub async fn run(core: &'static Core) {
    let mut listener = None;
    for port in PORTS {
        match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await {
            Ok(bound) => {
                listener = Some((bound, port));
                break;
            }
            Err(error) => log::info!("Port {port} unavailable: {error}"),
        }
    }
    let Some((listener, port)) = listener else {
        core.change(|state| state.problem = Some("Could not start the local web server.".into()));
        return;
    };
    log::info!("Listening on port {port}");
    core.change(|state| state.port = Some(port));
    core.sync_announcement(false);
    tokio::spawn(udp_discovery(core));
    loop {
        match listener.accept().await {
            Ok((stream, remote)) => {
                tokio::spawn(async move {
                    if let Err(error) = connection(stream, remote, core).await {
                        log::debug!("{remote}: {error}");
                    }
                });
            }
            Err(error) => {
                log::warn!("Accept failed: {error}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// Answers single-packet LAN discovery probes with the same JSON as `/info`.
async fn udp_discovery(core: &'static Core) {
    let socket = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, lumen_link::DISCOVERY_PORT)).await {
        Ok(socket) => socket,
        Err(error) => {
            log::warn!("UDP discovery unavailable on port {}: {error}", lumen_link::DISCOVERY_PORT);
            return;
        }
    };
    let mut buf = [0u8; 64];
    loop {
        let Ok((len, remote)) = socket.recv_from(&mut buf).await else { continue };
        if !crate::net::is_discovery_query(&buf[..len]) || !crate::net::allows_discovery_peer(remote.ip()) {
            continue;
        }
        if !core.sharing() && !core.store.get().link {
            continue;
        }
        let payload = core.info();
        let _ = socket.send_to(payload.as_bytes(), remote).await;
    }
}

enum Route {
    Signal,
    Link,
    Data,
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    fn wants_websocket(&self) -> bool {
        self.header("upgrade").is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
    }
}

async fn connection(mut stream: TcpStream, remote: SocketAddr, core: &'static Core) -> Result<(), String> {
    let _ = stream.set_nodelay(true);
    let head = tokio::time::timeout(Duration::from_secs(10), read_head(&mut stream))
        .await
        .map_err(|_| "no request".to_string())??;
    let request = parse(&head).ok_or("bad request")?;
    if request.method != "GET" {
        return respond(&mut stream, "405 Method Not Allowed", "text/plain", b"").await;
    }
    let path = request.path.split('?').next().unwrap_or("/").to_string();
    if request.wants_websocket() {
        let (route, limit) = match path.as_str() {
            "/signal" => (Route::Signal, 256 * 1024),
            lumen_link::PATH => (Route::Link, lumen_link::MAX_MESSAGE + 1024),
            lumen_link::data::PATH => (Route::Data, lumen_link::MAX_MESSAGE + 1024),
            _ => return respond(&mut stream, "404 Not Found", "text/plain", b"").await,
        };
        let key = request.header("sec-websocket-key").ok_or("no websocket key")?;
        let accept = derive_accept_key(key.as_bytes());
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).await.map_err(|error| error.to_string())?;
        let config = WebSocketConfig::default().max_message_size(Some(limit)).max_frame_size(Some(limit));
        let socket = WebSocketStream::from_raw_socket(tokio_tungstenite::MaybeTlsStream::Plain(stream), Role::Server, Some(config)).await;
        match route {
            Route::Signal => crate::signal::viewer(socket, remote, core).await,
            Route::Link => crate::link::serve(socket, remote, core).await,
            Route::Data => crate::shelf::serve(socket, remote, core).await,
        }
        return Ok(());
    }
    if path == "/info" {
        let info = core.info();
        return respond(&mut stream, "200 OK", "application/json", info.as_bytes()).await;
    }
    match ASSETS.iter().find(|asset| asset.path == path) {
        Some(asset) => respond(&mut stream, "200 OK", asset.kind, asset.body).await,
        None => respond(&mut stream, "404 Not Found", "text/plain", b"").await,
    }
}

/// Reads up to the blank line ending the request head. Clients send nothing more before the response (a GET has
/// no body, and a WebSocket client waits for the 101), so nothing past it is lost.
async fn read_head(stream: &mut TcpStream) -> Result<Vec<u8>, String> {
    let mut head = Vec::with_capacity(1024);
    let mut buffer = [0u8; 1024];
    loop {
        let read = stream.read(&mut buffer).await.map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("closed".into());
        }
        head.extend_from_slice(&buffer[..read]);
        if let Some(end) = head.windows(4).position(|window| window == b"\r\n\r\n") {
            head.truncate(end + 4);
            return Ok(head);
        }
        if head.len() > MAX_HEAD {
            return Err("request head too long".into());
        }
    }
}

fn parse(head: &[u8]) -> Option<Request> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let headers = lines
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':').map(|(key, value)| (key.trim().to_string(), value.trim().to_string())))
        .collect();
    Some(Request { method, path, headers })
}

async fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> Result<(), String> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n{SECURITY_HEADERS}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.map_err(|error| error.to_string())?;
    stream.write_all(body).await.map_err(|error| error.to_string())?;
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_request_head() {
        let request = parse(b"GET /signal?x=1 HTTP/1.1\r\nHost: phone\r\nUpgrade: WebSocket\r\nSec-WebSocket-Key: abc\r\n\r\n").unwrap();
        assert_eq!((request.method.as_str(), request.path.as_str()), ("GET", "/signal?x=1"));
        assert!(request.wants_websocket());
        assert_eq!(request.header("SEC-WEBSOCKET-KEY"), Some("abc"));
    }
}
