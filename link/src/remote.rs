//! Outbound WSS only. Each enrollment is scoped to one saved pairing and one origin.
use crate::{
    from_hex,
    relay::{self, Auth, Enrollment, Role, MAX_FRAME},
    secure::v2::{Hello, Transport},
    to_hex,
};
use ed25519_dalek::SigningKey;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    tungstenite::{protocol::WebSocketConfig, Message as Frame},
    MaybeTlsStream, WebSocketStream,
};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub type Connected = (Socket, Transport);
const DEADLINE: Duration = Duration::from_secs(12);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub server: String,
    pub mailbox: String,
    seed: [u8; 32],
    pub enabled: bool,
}
impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Device(<private>)")
    }
}

fn origin(input: &str) -> Result<String, &'static str> {
    let mut url = url::Url::parse(input.trim()).map_err(|_| "Enter the HTTPS relay URL")?;
    if !matches!(url.scheme(), "https" | "wss")
        || url.host().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Use an HTTPS origin without a path or credentials");
    }
    url.set_scheme("wss").map_err(|_| "Invalid relay URL")?;
    Ok(url.to_string())
}
async fn dial(server: &str, path: &str) -> Option<Socket> {
    let url = format!("{}v1/{path}", origin(server).ok()?);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    Some(
        tokio_tungstenite::connect_async_with_config(url, Some(config), true)
            .await
            .ok()?
            .0,
    )
}
async fn text(ws: &mut Socket) -> Option<String> {
    match ws.next().await?.ok()? {
        Frame::Text(s) => Some(s.to_string()),
        _ => None,
    }
}
async fn bytes(ws: &mut Socket) -> Option<Vec<u8>> {
    match ws.next().await?.ok()? {
        Frame::Binary(b) => Some(b.to_vec()),
        _ => None,
    }
}

impl Device {
    pub async fn enroll(
        server: &str,
        token: &str,
        role: Role,
        key: &[u8; 32],
    ) -> Result<Self, &'static str> {
        let server = origin(server)?;
        let device = Self {
            server,
            seed: relay::random(),
            mailbox: relay::mailbox(key),
            enabled: true,
        };
        let public = to_hex(
            SigningKey::from_bytes(&device.seed)
                .verifying_key()
                .as_bytes(),
        );
        let request = Enrollment {
            token: token.trim().to_owned(),
            role,
            public,
            mailbox: device.mailbox.clone(),
        };
        if !request.valid() {
            return Err("Check the single-use token");
        }
        timeout(DEADLINE, async {
            let mut ws = dial(&device.server, "enroll").await?;
            ws.send(Frame::text(serde_json::to_string(&request).ok()?))
                .await
                .ok()?;
            (text(&mut ws).await? == "enrolled").then_some(device)
        })
        .await
        .ok()
        .flatten()
        .ok_or("Enrollment failed. Check the URL and use a fresh token.")
    }
    async fn auth(&self, role: Role, forget: bool) -> Option<Socket> {
        timeout(DEADLINE, async {
            let mut ws = dial(&self.server, "connect").await?;
            let nonce = from_hex(&text(&mut ws).await?)?;
            let auth = Auth::sign(&self.seed, &nonce, role, self.mailbox.clone(), forget);
            ws.send(Frame::text(serde_json::to_string(&auth).ok()?))
                .await
                .ok()?;
            (text(&mut ws).await? == if forget { "forgotten" } else { "waiting" }).then_some(ws)
        })
        .await
        .ok()
        .flatten()
    }
    pub async fn forget(&self) -> bool {
        self.auth(Role::Phone, true).await.is_some()
    }

    pub async fn connect(&self, role: Role, key: &[u8; 32]) -> Result<Connected, &'static str> {
        if !self.enabled || self.mailbox != relay::mailbox(key) {
            return Err("Enroll this pairing first");
        }
        let mut ws = self
            .auth(role, false)
            .await
            .ok_or("Relay unavailable or device revoked")?;
        loop {
            match timeout(Duration::from_secs(50), ws.next()).await {
                Ok(Some(Ok(Frame::Text(s)))) if s == "ready" => break,
                Ok(Some(Ok(Frame::Pong(_)))) => continue,
                Err(_) => {
                    ws.send(Frame::Ping(Default::default()))
                        .await
                        .map_err(|_| "Relay disconnected")?;
                    match timeout(DEADLINE, ws.next()).await {
                        Ok(Some(Ok(Frame::Text(s)))) if s == "ready" => break,
                        Ok(Some(Ok(Frame::Pong(_)))) => continue,
                        _ => return Err("Relay timed out"),
                    }
                }
                _ => return Err("Relay disconnected"),
            }
        }
        let channel = timeout(DEADLINE, async {
            let (hello, public) = Hello::start(role);
            ws.send(Frame::binary(public.to_vec())).await.ok()?;
            let (proof, tag) = hello.exchange(key, &bytes(&mut ws).await?).ok()?;
            ws.send(Frame::binary(tag.to_vec())).await.ok()?;
            proof.finish(&bytes(&mut ws).await?).ok()
        })
        .await
        .ok()
        .flatten()
        .ok_or("Link authentication failed")?;
        Ok((ws, Transport::Remote(channel)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_tls_origins() {
        assert_eq!(
            origin("https://example.org:8443").unwrap(),
            "wss://example.org:8443/"
        );
        for input in [
            "http://example.org",
            "ws://example.org",
            "https://u@example.org",
            "https://example.org/?q",
            "https://example.org/path",
        ] {
            assert!(origin(input).is_err());
        }
    }
}
