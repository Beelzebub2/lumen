//! The real relay program with a pretend GitHub, both on this computer, used through the code the apps use.
use axum::{extract::State, http::HeaderMap, routing::{get, post}, Json, Router};
use futures_util::{SinkExt, StreamExt};
use lumen_link::{
    door::{Heard, Way},
    message::Clip,
    relay::{closed, random, Role, SignInFailure},
    remote::{Device, Remote, Trouble},
    to_hex, Message,
};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::Message as Frame;

/// What the pretend GitHub answers next, and what it was asked.
struct Script {
    polls: Vec<Value>,
    account: u64,
    created: String,
    asked: Vec<String>,
}
type Shared = Arc<Mutex<Script>>;
const OLD: &str = "2015-05-05T05:05:05Z";

async fn github(script: Shared) -> String {
    async fn code(State(s): State<Shared>, body: String) -> Json<Value> {
        s.lock().unwrap().asked.push(body);
        Json(json!({"device_code":"secret-device-code","user_code":"ABCD-1234",
            "verification_uri":"https://evil.example/","expires_in":900,"interval":1}))
    }
    async fn token(State(s): State<Shared>, body: String) -> Json<Value> {
        let mut s = s.lock().unwrap();
        s.asked.push(body);
        Json(if s.polls.is_empty() { json!({"access_token":"gho_secret-token","token_type":"bearer","scope":""}) } else { s.polls.remove(0) })
    }
    async fn user(State(s): State<Shared>, headers: HeaderMap) -> Json<Value> {
        assert_eq!(headers["authorization"], "Bearer gho_secret-token");
        assert_eq!(headers["user-agent"], "lumen-relay");
        let s = s.lock().unwrap();
        Json(json!({"id":s.account,"login":"secret-login","created_at":s.created}))
    }
    let app = Router::new()
        .route("/login/device/code", post(code))
        .route("/login/oauth/access_token", post(token))
        .route("/user", get(user))
        .with_state(script);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    address
}

struct Server {
    child: Child,
    dir: PathBuf,
    url: String,
    script: Shared,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
impl Server {
    async fn start(settings: &[(&str, &str)]) -> Self {
        let script = Arc::new(Mutex::new(Script { polls: vec![], account: 1, created: OLD.into(), asked: vec![] }));
        let github = github(script.clone()).await;
        let dir = std::env::temp_dir().join(format!("lumen-public-{}", to_hex(&random())));
        std::fs::create_dir(&dir).unwrap();
        let address = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let log = std::fs::File::create(dir.join("log.txt")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_lumen-relay"))
            .env("LUMEN_DB", dir.join("state.db"))
            .env("LUMEN_LISTEN", address.to_string())
            .env("LUMEN_HEALTH", "127.0.0.1:0")
            .env("LUMEN_GITHUB_CLIENT_ID", "test-client")
            .env("LUMEN_GITHUB_WEB", &github)
            .env("LUMEN_GITHUB_API", &github)
            .envs(settings.iter().copied())
            .stderr(log.try_clone().unwrap())
            .stdout(log)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let server = Self { child, dir, url: format!("http://{address}"), script };
        for _ in 0..400 {
            if tokio::net::TcpStream::connect(address).await.is_ok() {
                return server;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("relay failed to start")
    }
    fn cli(&self, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_lumen-relay"))
            .env("LUMEN_DB", self.dir.join("state.db"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    }
    async fn sign_in(&self, role: Role, key: &[u8; 32]) -> Result<(Device, String), &'static str> {
        let mut shown = None;
        let result = Device::sign_in(&self.url, role, key, |code, seconds| shown = Some((code, seconds))).await;
        if result.is_ok() {
            assert_eq!(shown, Some(("ABCD-1234".into(), 900)));
        }
        result
    }
    /// Signs in on the PC and hands its code to the phone, as the apps do.
    async fn pair(&self) -> Pair {
        let key = random();
        let (pc, code) = self.sign_in(Role::Pc, &key).await.unwrap();
        let phone = Device::enroll(&self.url, &code, Role::Phone, &key).await.unwrap();
        Pair { key, pc, phone }
    }
}
struct Pair {
    key: [u8; 32],
    pc: Device,
    phone: Device,
}
impl Pair {
    async fn connect(&self) -> (Remote, Remote) {
        let (pc, phone) = tokio::join!(self.pc.connect(Role::Pc, &self.key), self.phone.connect(Role::Phone, &self.key));
        (pc.map_err(Trouble::text).unwrap(), phone.map_err(Trouble::text).unwrap())
    }
}
async fn pass(from: &mut Remote, to: &mut Remote, message: &Message) {
    let sealed = from.transport.seal(message).unwrap();
    from.socket.send(Frame::binary(sealed)).await.unwrap();
    let frame = timeout(Duration::from_secs(5), to.socket.next()).await.unwrap().unwrap().unwrap();
    assert_eq!(&to.transport.open(&frame.into_data()).unwrap(), message);
}
async fn closed_with(side: &mut Remote) -> u16 {
    loop {
        match timeout(Duration::from_secs(4), side.socket.next()).await.expect("stays open").unwrap().unwrap() {
            Frame::Close(frame) => return frame.unwrap().code.into(),
            _ => continue,
        }
    }
}

#[tokio::test]
async fn one_sign_in_links_both_devices_and_leaves_no_trace_of_the_person() {
    let server = Server::start(&[]).await;
    server.script.lock().unwrap().polls = vec![json!({"error":"authorization_pending"})];
    let pair = server.pair().await;
    let (mut pc, mut phone) = pair.connect().await;
    assert!(!pc.limited && !phone.limited);
    let clip = |text: &str| Message::Clip(Clip::text(text, false));
    pass(&mut pc, &mut phone, &clip("secret-clip")).await;
    pass(&mut phone, &mut pc, &clip("secret-clip")).await;

    let asked = server.script.lock().unwrap().asked.clone();
    assert!(asked[0].contains("client_id=test-client") && !asked[0].contains("scope"));
    assert!(!asked.iter().any(|body| body.contains("client_secret")));

    // Revoked from the command line: told so within a moment, and every later try as well.
    assert!(server.cli(&["list"]).contains("1 pc active github"));
    server.cli(&["revoke", "1"]);
    assert_eq!(closed_with(&mut pc).await, closed::REVOKED);
    assert_eq!(closed_with(&mut phone).await, closed::PARTNER_LEFT);
    assert_eq!(pair.pc.connect(Role::Pc, &pair.key).await.err(), Some(Trouble::Revoked));

    for entry in std::fs::read_dir(&server.dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap_or_default();
        for secret in ["secret-clip", "secret-login", "secret-token", "secret-device-code", "ABCD-1234"] {
            assert!(!bytes.windows(secret.len()).any(|part| part == secret.as_bytes()), "{secret} in {path:?}");
        }
    }
    // A revoked device is not an attack: nothing here may get a home banned.
    assert_eq!(std::fs::read_to_string(server.dir.join("log.txt")).unwrap(), "");
}

#[tokio::test]
async fn forget_is_acknowledged_only_when_the_invitation_is_cancelled() {
    let server = Server::start(&[]).await;
    let key = random();
    let (phone, partner_code) = server.sign_in(Role::Phone, &key).await.unwrap();
    let db = rusqlite::Connection::open(server.dir.join("state.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stop_delete BEFORE DELETE ON tokens BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
    ).unwrap();
    assert!(!phone.forget().await, "a rolled-back request must be retried by the phone");
    db.execute_batch("DROP TRIGGER stop_delete").unwrap();
    assert!(phone.forget().await);
    assert!(Device::enroll(&server.url, &partner_code, Role::Pc, &key).await.is_err());
}

#[tokio::test]
async fn refusals_reach_the_app() {
    let server = Server::start(&[("LUMEN_MIN_ACCOUNT_DAYS", "30")]).await;
    let key = random();
    let mut expect = vec![(json!({"error":"access_denied"}), SignInFailure::Denied), (json!({"error":"expired_token"}), SignInFailure::Expired)];
    while let Some((answer, reason)) = expect.pop() {
        server.script.lock().unwrap().polls = vec![answer];
        assert_eq!(server.sign_in(Role::Pc, &key).await.err(), Some(reason.text()));
    }
    server.script.lock().unwrap().created = "2999-01-01T00:00:00Z".into();
    assert_eq!(server.sign_in(Role::Pc, &key).await.err(), Some(SignInFailure::NewAccount.text()));
    // The fourth try from one address within ten minutes.
    server.script.lock().unwrap().created = OLD.into();
    assert_eq!(server.sign_in(Role::Pc, &key).await.err(), Some(SignInFailure::Busy.text()));

    let codes = Server::start(&[("LUMEN_GITHUB_CLIENT_ID", "")]).await;
    assert_eq!(codes.sign_in(Role::Pc, &key).await.err(), Some(SignInFailure::CodesOnly.text()));
    let code = codes.cli(&["enroll", "--label", "mine"]);
    assert!(Device::enroll(&codes.url, code.lines().last().unwrap(), Role::Pc, &key).await.is_ok());
}

#[tokio::test]
async fn a_full_server_says_so() {
    let server = Server::start(&[("LUMEN_MAX_PHONES", "1"), ("LUMEN_MAX_PCS", "1")]).await;
    let first = server.pair().await;
    server.script.lock().unwrap().account = 2;
    let second = server.pair().await;
    let db = rusqlite::Connection::open(server.dir.join("state.db")).unwrap();
    // Distinguish enrollment from connection activity without waiting a day.
    db.execute("UPDATE devices SET seen=1", []).unwrap();
    let (_pc, _phone) = first.connect().await;
    let (pc, phone) = tokio::join!(second.pc.connect(Role::Pc, &second.key), second.phone.connect(Role::Phone, &second.key));
    assert_eq!((pc.err(), phone.err()), (Some(Trouble::Full), Some(Trouble::Full)));
    let mut statement = db.prepare("SELECT seen FROM devices ORDER BY id").unwrap();
    let days: Vec<i64> = statement.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(days.len(), 4);
    assert!(days[..2].iter().all(|day| *day > 1 && day % 86_400 == 0));
    assert_eq!(days[2..], [1, 1], "the full relay refused both seats");
}

#[tokio::test]
async fn a_device_cannot_send_faster_than_allowed() {
    // Bursts are at least one full frame, 256 KiB.
    let server = Server::start(&[("LUMEN_LINK_BYTES_PER_SECOND", "65536")]).await;
    let (mut pc, mut phone) = server.pair().await.connect().await;
    let start = Instant::now();
    let message = Message::Clip(Clip::text("x".repeat(32 * 1024), false));
    let mut sent = 0;
    while sent < 512 * 1024 {
        pass(&mut pc, &mut phone, &message).await;
        sent += 32 * 1024;
    }
    // 256 KiB at once and the other 256 KiB at 64 KiB a second.
    let took = start.elapsed().as_secs_f32();
    assert!((3.0..6.5).contains(&took), "{took} s");
}

#[tokio::test]
async fn a_used_up_month_leaves_messages_only() {
    let server = Server::start(&[("LUMEN_ACCOUNT_BYTES_PER_MONTH", "1000")]).await;
    let pair = server.pair().await;
    let (mut pc, mut phone) = pair.connect().await;
    assert!(!pc.limited);
    pass(&mut pc, &mut phone, &Message::Clip(Clip::text("y".repeat(1000), false))).await;
    drop((pc, phone));
    sleep(Duration::from_millis(300)).await;
    let (mut pc, mut phone) = pair.connect().await;
    assert!(pc.limited && phone.limited);
    pass(&mut phone, &mut pc, &Message::Ping).await;
}

/// Knocks until the way through the relay is open. Returns where the relay sees this side.
async fn enter(side: &Remote) -> (Way, tokio::net::UdpSocket, std::net::SocketAddr) {
    let (host, door) = side.door.as_ref().unwrap();
    let (mut way, socket) = Way::open(host, door).await.unwrap();
    let mut buffer = [0; 2000];
    for _ in 0..40 {
        if let Some(knock) = way.due(Instant::now()) {
            socket.send_to(&knock, way.relay).await.unwrap();
        }
        if let Ok(Ok((size, from))) = timeout(Duration::from_millis(100), socket.recv_from(&mut buffer)).await {
            assert_eq!(from, way.relay);
            if let Heard::Open { address: Some(address) } = way.take(&buffer[..size], Instant::now()) {
                return (way, socket, address);
            }
        }
    }
    panic!("the relay didn't answer")
}

// The sender must not keep the receiver from reading.
#[tokio::test(flavor = "multi_thread")]
async fn video_goes_between_the_two_halves_at_a_limited_rate() {
    let server = Server::start(&[("LUMEN_VIDEO_LISTEN", "127.0.0.1:0")]).await;
    let (mut pc, phone) = server.pair().await.connect().await;
    let (_, pc_socket, pc_address) = enter(&pc).await;
    let (way, phone_socket, _) = enter(&phone).await;
    assert_eq!(pc_address, pc_socket.local_addr().unwrap(), "the address the world sees");

    // Four times as much as the relay lets through.
    let relay = way.relay;
    let start = Instant::now();
    let send = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(5));
        while start.elapsed() < Duration::from_secs(3) {
            tick.tick().await;
            for _ in 0..10 {
                let _ = phone_socket.send_to(&[128; 1000], relay).await;
            }
        }
        phone_socket
    });
    let (mut got, mut buffer) = (0, [0; 2000]);
    while let Ok(Ok((size, from))) = timeout(Duration::from_millis(700), pc_socket.recv_from(&mut buffer)).await {
        assert_eq!((size, from), (1000, relay));
        got += size;
    }
    let most = 256 * 1024 + 3 * 500_000;
    assert!((most * 8 / 10..=most * 11 / 10).contains(&got), "{got} of {most}");

    // Once the phone's connection ends, so does its way.
    let phone_socket = send.await.unwrap();
    drop(phone);
    // The relay may hear of it late: some systems take most of a second to pass on that a connection was closed.
    assert_eq!(closed_with(&mut pc).await, closed::PARTNER_LEFT);
    phone_socket.send_to(&[128; 1000], relay).await.unwrap();
    assert!(timeout(Duration::from_millis(400), pc_socket.recv_from(&mut buffer)).await.is_err());
}

#[tokio::test]
async fn a_relay_without_a_way_for_video_offers_none() {
    let server = Server::start(&[]).await;
    let (pc, phone) = server.pair().await.connect().await;
    assert!(pc.door.is_none() && phone.door.is_none());
}
