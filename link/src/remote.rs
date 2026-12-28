//! Outbound WSS only. Each enrollment is scoped to one saved pairing and one origin.
use crate::{
    door::Door,
    from_hex,
    relay::{self, closed, Auth, Enrollment, Ready, Role, SignIn, SignInStep, MAX_FRAME},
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
/// The open socket, its keys, and whether the server only lets messages pass for now.
pub struct Remote {
    pub socket: Socket,
    pub transport: Transport,
    pub limited: bool,
    /// The server's name and this side's key to its way for video.
    pub door: Option<(String, Door)>,
}
const DEADLINE: Duration = Duration::from_secs(12);
/// The server Lumen uses unless someone enters another one. It needs a GitHub account.
pub const OUR_SERVER: &str = "https://relay.lumen.rrmtools.uk";

/// Why there is no remote link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Revoked on the server. Trying again won't help; signing in again does.
    Revoked,
    /// Every place on the server is taken.
    Full,
    TooManyPairs,
    /// The saved pairing changed since this device was enrolled.
    Unpaired,
    /// The other device couldn't prove that it knows the pairing.
    Untrusted,
    Unavailable,
}
impl Trouble {
    pub fn text(self) -> &'static str {
        match self {
            Self::Revoked => "Remote Link was turned off for this device. Turn it on again.",
            Self::Full => "The server is full. PhoneDeskSync tries again later.",
            Self::TooManyPairs => "Too many of your devices use this server right now.",
            Self::Unpaired => "Turn on Remote Link for this pairing again.",
            Self::Untrusted => "The other device couldn't prove who it is.",
            Self::Unavailable => "The server can't be reached.",
        }
    }
    /// How long to leave the server alone. None: until something changes on this device.
    pub fn wait(self) -> Option<Duration> {
        match self {
            Self::Revoked | Self::Unpaired => None,
            Self::Full | Self::TooManyPairs => Some(Duration::from_secs(300)),
            Self::Untrusted => Some(Duration::from_secs(60)),
            Self::Unavailable => Some(Duration::ZERO),
        }
    }
    fn from_close(code: u16) -> Self {
        match code {
            closed::REVOKED => Self::Revoked,
            closed::FULL => Self::Full,
            closed::TOO_MANY_PAIRS => Self::TooManyPairs,
            _ => Self::Unavailable,
        }
    }
}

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
    let local = cfg!(feature = "loopback")
        && matches!(url.scheme(), "http" | "ws")
        && url.host_str() == Some("127.0.0.1");
    if !(local || matches!(url.scheme(), "https" | "wss"))
        || url.host().is_none()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Use an HTTPS origin without a path or credentials");
    }
    url.set_scheme(if local { "ws" } else { "wss" })
        .map_err(|_| "Invalid relay URL")?;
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
/// The next text the relay sends, or why it closed the connection.
async fn answer(ws: &mut Socket) -> Result<String, Trouble> {
    match ws.next().await {
        Some(Ok(Frame::Text(s))) => Ok(s.to_string()),
        Some(Ok(Frame::Close(Some(frame)))) => Err(Trouble::from_close(frame.code.into())),
        _ => Err(Trouble::Unavailable),
    }
}
async fn bytes(ws: &mut Socket) -> Option<Vec<u8>> {
    match ws.next().await?.ok()? {
        Frame::Binary(b) => Some(b.to_vec()),
        _ => None,
    }
}

impl Device {
    fn new(server: &str, key: &[u8; 32]) -> Result<Self, &'static str> {
        Ok(Self {
            server: origin(server)?,
            seed: relay::random(),
            mailbox: relay::mailbox(key),
            enabled: true,
        })
    }
    /// The server as people know it.
    pub fn place(&self) -> String {
        if origin(OUR_SERVER).is_ok_and(|ours| ours == self.server) {
            return "PhoneDeskSync's server".into();
        }
        let name = self.server.split_once("://").map_or(self.server.as_str(), |(_, rest)| rest);
        name.trim_end_matches('/').into()
    }
    fn public(&self) -> String {
        to_hex(
            SigningKey::from_bytes(&self.seed)
                .verifying_key()
                .as_bytes(),
        )
    }

    /// Enrolls this device with a single-use code, from the server's owner or from the other half of the pair.
    pub async fn enroll(
        server: &str,
        token: &str,
        role: Role,
        key: &[u8; 32],
    ) -> Result<Self, &'static str> {
        let device = Self::new(server, key)?;
        let request = Enrollment {
            token: token.trim().to_owned(),
            role,
            public: device.public(),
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

    /// Enrolls this device with a GitHub account. `show` gets the code to type at [`relay::SIGN_IN_PAGE`] and for how
    /// many seconds it works. Returns the device and a single-use code for the other half of the pair. Dropping the
    /// future cancels the sign-in.
    pub async fn sign_in(
        server: &str,
        role: Role,
        key: &[u8; 32],
        show: impl FnOnce(String, u64),
    ) -> Result<(Self, String), &'static str> {
        const GONE: &str = "The server can't be reached.";
        let device = Self::new(server, key)?;
        let request = SignIn {
            public: device.public(),
            role,
            mailbox: device.mailbox.clone(),
        };
        let first = async {
            let mut ws = dial(&device.server, "signin").await?;
            ws.send(Frame::text(serde_json::to_string(&request).ok()?))
                .await
                .ok()?;
            let step = step(&mut ws).await?;
            Some((ws, step))
        };
        let (mut ws, first) = timeout(DEADLINE, first).await.ok().flatten().ok_or(GONE)?;
        let (code, seconds) = match first {
            SignInStep::Code { code, seconds } => (code, seconds.min(3600)),
            SignInStep::Failed { reason } => return Err(reason.text()),
            SignInStep::Done { .. } => return Err(GONE),
        };
        show(code, seconds);
        let last = timeout(Duration::from_secs(seconds) + DEADLINE, step(&mut ws));
        match last.await.ok().flatten().ok_or(GONE)? {
            SignInStep::Done { partner } => Ok((device, partner)),
            SignInStep::Failed { reason } => Err(reason.text()),
            SignInStep::Code { .. } => Err(GONE),
        }
    }

    async fn auth(&self, role: Role, forget: bool) -> Result<Socket, Trouble> {
        let auth = async {
            let mut ws = dial(&self.server, "connect").await.ok_or(Trouble::Unavailable)?;
            let nonce = from_hex(&answer(&mut ws).await?).ok_or(Trouble::Unavailable)?;
            let auth = Auth::sign(&self.seed, &nonce, role, self.mailbox.clone(), forget);
            ws.send(Frame::text(serde_json::to_string(&auth).expect("proofs serialise")))
                .await
                .map_err(|_| Trouble::Unavailable)?;
            let wanted = if forget { "forgotten" } else { "waiting" };
            (answer(&mut ws).await? == wanted).then_some(ws).ok_or(Trouble::Unavailable)
        };
        timeout(DEADLINE, auth).await.unwrap_or(Err(Trouble::Unavailable))
    }
    pub async fn forget(&self) -> bool {
        // A device the server no longer knows has nothing left there.
        matches!(self.auth(Role::Phone, true).await, Ok(_) | Err(Trouble::Revoked))
    }

    pub async fn connect(&self, role: Role, key: &[u8; 32]) -> Result<Remote, Trouble> {
        if !self.enabled || self.mailbox != relay::mailbox(key) {
            return Err(Trouble::Unpaired);
        }
        let mut ws = self.auth(role, false).await?;
        let mut asked = false;
        let ready = loop {
            let patience = if asked { DEADLINE } else { Duration::from_secs(50) };
            match timeout(patience, ws.next()).await {
                Ok(Some(Ok(Frame::Text(s)))) => {
                    break serde_json::from_str::<Ready>(&s).map_err(|_| Trouble::Unavailable)?
                }
                Ok(Some(Ok(Frame::Ping(_) | Frame::Pong(_)))) => asked = false,
                Ok(Some(Ok(Frame::Close(Some(frame))))) => {
                    return Err(Trouble::from_close(frame.code.into()))
                }
                Err(_) if !asked => {
                    asked = true;
                    ws.send(Frame::Ping(Default::default()))
                        .await
                        .map_err(|_| Trouble::Unavailable)?;
                }
                _ => return Err(Trouble::Unavailable),
            }
        };
        let channel = timeout(DEADLINE, async {
            let (hello, public) = Hello::start(role);
            ws.send(Frame::binary(public.to_vec())).await.ok()?;
            let theirs = bytes(&mut ws).await?;
            let (proof, tag) = match hello.exchange(key, &theirs) {
                Ok(next) => next,
                Err(_) => return Some(Err(Trouble::Untrusted)),
            };
            ws.send(Frame::binary(tag.to_vec())).await.ok()?;
            let theirs = bytes(&mut ws).await?;
            Some(proof.finish(&theirs).map_err(|_| Trouble::Untrusted))
        })
        .await
        .ok()
        .flatten()
        .unwrap_or(Err(Trouble::Unavailable))?;
        Ok(Remote {
            socket: ws,
            transport: Transport::Remote(channel),
            limited: ready.limited,
            door: ready.door.and_then(|door| {
                let server = url::Url::parse(&self.server).ok()?;
                Some((server.host_str()?.to_owned(), door))
            }),
        })
    }
}

/// The next step of a sign-in. The relay pings in between.
async fn step(ws: &mut Socket) -> Option<SignInStep> {
    loop {
        match ws.next().await?.ok()? {
            Frame::Text(s) => return serde_json::from_str(&s).ok(),
            Frame::Ping(_) | Frame::Pong(_) => {}
            _ => return None,
        }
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
        #[cfg(not(feature = "loopback"))]
        assert!(origin("http://127.0.0.1:18210").is_err());
        assert!(origin(OUR_SERVER).is_ok());
        for input in [
            "http://example.org",
            "http://127.0.0.1.example.org",
            "http://localhost",
            "ws://example.org",
            "https://u@example.org",
            "https://example.org/?q",
            "https://example.org/path",
        ] {
            assert!(origin(input).is_err());
        }
    }
}
