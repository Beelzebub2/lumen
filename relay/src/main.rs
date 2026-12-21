//! A live rendezvous. No offline outbox, content keys or application logging.
mod db;
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use db::Store;
use futures_util::{SinkExt, StreamExt};
use lumen_link::relay::{self, Auth, Enrollment, Role, MAX_FRAME};
use std::{
    collections::HashMap,
    env,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

type Shared = Arc<Relay>;
type Key = (String, Role);
struct Relay {
    db: Mutex<Store>,
    rooms: Mutex<HashMap<String, Room>>,
    capacity: Arc<Semaphore>,
    attempts: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}
struct Room {
    peers: HashMap<Role, Peer>,
    bytes: Arc<Semaphore>,
    frames: Arc<Semaphore>,
    stop: watch::Sender<bool>,
}
struct Peer {
    sender: mpsc::Sender<Packet>,
    paired: watch::Sender<bool>,
}
type Packet = (Message, OwnedSemaphorePermit, OwnedSemaphorePermit);

struct Registration {
    state: Shared,
    key: Key,
    stop: watch::Sender<bool>,
}
impl Drop for Registration {
    fn drop(&mut self) {
        let mut rooms = self.state.rooms.lock().unwrap();
        if rooms
            .get(&self.key.0)
            .is_some_and(|room| room.stop.same_channel(&self.stop))
        {
            rooms.remove(&self.key.0);
            self.stop.send_replace(true);
        }
    }
}

fn failure(ip: IpAddr, kind: &str) {
    println!("{}", serde_json::json!({"event":kind,"source_ip":ip}));
}
fn upgrade(ws: WebSocketUpgrade, state: Shared, headers: HeaderMap, enrolling: bool) -> Response {
    // The private upstream is reachable only through a proxy that overwrites this field.
    let ip = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok()?.parse::<IpAddr>().ok())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    {
        let mut rates = state.attempts.lock().unwrap();
        rates.retain(|_, (start, _)| start.elapsed().as_secs() < 60);
        if rates.len() >= 4096 && !rates.contains_key(&ip) {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        let entry = rates.entry(ip).or_insert((Instant::now(), 0));
        entry.1 += 1;
        if entry.1 > 60 {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
    }
    let Ok(permit) = state.capacity.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_frame_size(MAX_FRAME)
        .max_message_size(MAX_FRAME)
        .on_upgrade(move |mut ws| async move {
            let _permit = permit;
            if enrolling {
                let req = read_request(&mut ws)
                    .await
                    .and_then(|s| serde_json::from_str::<Enrollment>(&s).ok());
                let ok =
                    req.is_some_and(|req| state.db.lock().unwrap().enroll(&req).unwrap_or(false));
                if ok {
                    let _ = ws.send(Message::text("enrolled")).await;
                } else {
                    failure(ip, "invalid_token");
                }
                return;
            }
            let nonce = relay::random();
            if ws
                .send(Message::text(lumen_link::to_hex(&nonce)))
                .await
                .is_err()
            {
                return;
            }
            let auth = read_request(&mut ws)
                .await
                .and_then(|s| serde_json::from_str::<Auth>(&s).ok());
            let Some(auth) = auth.filter(|a| a.valid(&nonce, relay::now())) else {
                failure(ip, "invalid_signature");
                return;
            };
            if auth.forget {
                let ok = state.db.lock().unwrap().forget(&auth).unwrap_or(false);
                if ok {
                    let _ = ws.send(Message::text("forgotten")).await;
                } else {
                    failure(ip, "invalid_signature");
                }
                return;
            }
            if !state.db.lock().unwrap().allowed(&auth) {
                failure(ip, "invalid_signature");
                return;
            }
            route(ws, state, auth).await;
        })
}
async fn read_request(ws: &mut WebSocket) -> Option<String> {
    match timeout(Duration::from_secs(8), ws.recv())
        .await
        .ok()??
        .ok()?
    {
        Message::Text(s) if s.len() <= 1024 => Some(s.to_string()),
        _ => None,
    }
}

async fn route(mut ws: WebSocket, state: Shared, auth: Auth) {
    let (sender, mut queue) = mpsc::channel::<Packet>(64);
    let (paired, mut ready) = watch::channel(false);
    let (registration, bytes, frames) = {
        let mut rooms = state.rooms.lock().unwrap();
        // A network change can leave a half-open TCP connection behind. Authentication
        // and the unique active binding per role have already been checked. Retire
        // both old endpoints so ciphertext from different sessions can never mix.
        if rooms
            .get(&auth.mailbox)
            .is_some_and(|room| room.peers.contains_key(&auth.role))
        {
            if let Some(old) = rooms.remove(&auth.mailbox) {
                old.stop.send_replace(true);
            }
        }
        let room = rooms.entry(auth.mailbox.clone()).or_insert_with(|| Room {
            peers: HashMap::new(),
            bytes: Arc::new(Semaphore::new(MAX_FRAME)),
            frames: Arc::new(Semaphore::new(64)),
            stop: watch::channel(false).0,
        });
        room.peers.insert(auth.role, Peer { sender, paired });
        if room.peers.len() == 2 {
            for p in room.peers.values() {
                p.paired.send_replace(true);
            }
        }
        (
            Registration {
                state: state.clone(),
                key: (auth.mailbox.clone(), auth.role),
                stop: room.stop.clone(),
            },
            room.bytes.clone(),
            room.frames.clone(),
        )
    };
    let mut stop = registration.stop.subscribe();
    let idle = Duration::from_secs(130);
    let serve = async {
        ws.send(Message::text("waiting")).await.ok()?;
        loop {
            if *ready.borrow() {
                break;
            }
            tokio::select! {
                _=ready.changed()=>{},
                frame=timeout(idle, ws.recv())=>match frame.ok()??.ok()? {
                    Message::Ping(_)|Message::Pong(_)=>{},
                    _=>return None,
                }
            }
        }
        let peer = state
            .rooms
            .lock()
            .unwrap()
            .get(&auth.mailbox)
            .filter(|room| room.stop.same_channel(&registration.stop))?
            .peers
            .get(&auth.role.peer())?
            .sender
            .clone();
        ws.send(Message::text("ready")).await.ok()?;
        let (mut sink, mut stream) = ws.split();
        let receive = async {
            let mut start = Instant::now();
            let mut total = 0;
            // Hello and proof are opaque binary values, including their first byte.
            let mut handshake = 2u8;
            while let Ok(Some(Ok(frame))) = timeout(idle, stream.next()).await {
                let data = match &frame {
                    Message::Binary(b) => b,
                    Message::Ping(_) | Message::Pong(_) => continue,
                    _ => break,
                };
                if start.elapsed().as_secs() >= 1 {
                    total = 0;
                    start = Instant::now();
                }
                total += data.len().max(4096);
                if total > 2 * 1024 * 1024 || data.is_empty() {
                    break;
                }
                // Never remove a sealed frame then forward a later counter. Shed a
                // stalled audio stream immediately and negotiate fresh keys on retry.
                let audio = handshake == 0 && data[0] == lumen_link::message::OPUS;
                handshake = handshake.saturating_sub(1);
                let acquire = async {
                    let slot = frames.clone().acquire_owned().await.ok()?;
                    let budget = bytes
                        .clone()
                        .acquire_many_owned(data.len() as u32)
                        .await
                        .ok()?;
                    Some((slot, budget))
                };
                let wait = if audio {
                    Duration::from_millis(20)
                } else {
                    Duration::from_secs(3)
                };
                let Ok(Some((slot, budget))) = timeout(wait, acquire).await else {
                    break;
                };
                if peer.try_send((frame, slot, budget)).is_err() {
                    break;
                }
            }
        };
        let send = async {
            while let Some((frame, _slot, _bytes)) = queue.recv().await {
                if !matches!(
                    timeout(Duration::from_secs(5), sink.send(frame)).await,
                    Ok(Ok(()))
                ) {
                    break;
                }
            }
        };
        tokio::select! {_=receive=>{},_=send=>{}}
        Some(())
    };
    let revoked = async {
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !state.db.lock().unwrap().allowed(&auth) {
                break;
            }
        }
    };
    tokio::select! {_=serve=>{},_=stop.wait_for(|b|*b)=>{},_=revoked=>{}}
    drop(registration);
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::var("LUMEN_DB").unwrap_or_else(|_| "/var/lib/lumen-relay/state.db".into());
    let db = Store::open(&path)?;
    let args: Vec<_> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("enroll")
            if args.len() == 3
                && args[1] == "--label"
                && (1..=64).contains(&args[2].len())
                && !args[2].chars().any(char::is_control) =>
        {
            let token = db.issue(&args[2])?;
            use qrcode::{render::unicode, QrCode};
            println!(
                "{}",
                QrCode::new(&token)?.render::<unicode::Dense1x2>().build()
            );
            println!("{token}");
        }
        Some("list") => db.list()?,
        Some("revoke") if args.len() == 2 => {
            if db.revoke(args[1].parse()?)? != 1 {
                return Err("no active device with this ID".into());
            }
        }
        None | Some("serve") => {
            let state = Arc::new(Relay {
                db: Mutex::new(db),
                rooms: Mutex::new(HashMap::new()),
                capacity: Arc::new(Semaphore::new(96)),
                attempts: Mutex::new(HashMap::new()),
            });
            let app = Router::new()
                .route(
                    "/v1/enroll",
                    get(|ws, State(s), h| async move { upgrade(ws, s, h, true) }),
                )
                .route(
                    "/v1/connect",
                    get(|ws, State(s), h| async move { upgrade(ws, s, h, false) }),
                )
                .with_state(state.clone());
            let metrics = Router::new()
                .route("/health", get(|| async { "ok" }))
                .route(
                    "/metrics",
                    get(move || async move {
                        format!(
                            "lumen_relay_mailboxes {}\n",
                            state.rooms.lock().unwrap().len()
                        )
                    }),
                );
            let listener = |var, default: &str| {
                tokio::net::TcpListener::bind(env::var(var).unwrap_or_else(|_| default.into()))
            };
            let server = listener("LUMEN_LISTEN", "127.0.0.1:18210").await?;
            let health = listener("LUMEN_HEALTH", "127.0.0.1:18211").await?;
            tokio::try_join!(async { axum::serve(server, app).await }, async {
                axum::serve(health, metrics).await
            })?;
        }
        _ => {
            return Err(
                "usage: lumen-relay [serve | enroll --label NAME | list | revoke ID]".into(),
            )
        }
    }
    Ok(())
}
