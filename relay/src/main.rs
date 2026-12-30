//! A live rendezvous. No offline outbox, content keys or application logging.
mod budget;
mod calendar;
mod db;
mod delete_account;
mod github;
mod google;
mod google_flow;
mod google_http;
mod google_signin;
mod hub;
mod limits;
mod video;
use axum::{
    extract::{
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use budget::{Bucket, Usage};
use db::{Account, Store};
use futures_util::{SinkExt, StreamExt};
use github::{Github, Poll};
use hub::Hub;
use limits::Limits;
use lumen_link::relay::{
    self, closed, Auth, Enrollment, Ready, SignIn, SignInFailure, SignInStep, MAX_FRAME,
};
use serde::de::DeserializeOwned;
use std::{
    collections::HashMap,
    env,
    net::{IpAddr, Ipv6Addr},
    sync::{atomic::{AtomicU64, Ordering::SeqCst}, Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{watch, Semaphore},
    time::{sleep, timeout},
};
use video::Video;

type Shared = Arc<Relay>;
struct Relay {
    store: Mutex<Store>,
    hub: Arc<Hub>,
    usage: Usage,
    video: Option<Arc<Video>>,
    github: Option<Github>,
    google_flow: google_flow::Flow,
    google_attempts: Visits,
    google_global: Visits,
    google_invalid_browser_attempts: Visits,
    google_invalid_browser_global: Visits,
    google_login_browser_attempts: Visits,
    google_login_browser_global: Visits,
    google_delete_browser_attempts: Visits,
    google_delete_browser_global: Visits,
    google_login_proofs: Semaphore,
    google_delete_proofs: Semaphore,
    google_sign_ins: Semaphore,
    google_strangers: Arc<Semaphore>,
    google_preflight: Visits,
    google_preflight_global: Visits,
    limits: Limits,
    /// Connections that haven't proven who they are yet.
    strangers: Arc<Semaphore>,
    /// People looking for GitHub's page with their code.
    sign_ins: Arc<Semaphore>,
    deletions: Semaphore,
    deletion_attempts: Visits,
    deletion_global: Visits,
    deletion_flow: delete_account::Flow,
    attempts: Visits,
    sign_in_attempts: Visits,
    all_sign_ins: Visits,
    /// Goes up when devices may have been revoked.
    access: watch::Sender<u64>,
    deletion_epoch: AtomicU64,
}

/// Counts visits per address in a fixed window.
struct Visits {
    window: Duration,
    most: u32,
    seen: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}
impl Visits {
    fn new(minutes: u64, most: u32) -> Self {
        Self { window: Duration::from_secs(minutes * 60), most, seen: Mutex::default() }
    }
    fn allow(&self, ip: IpAddr) -> bool {
        let mut seen = self.seen.lock().unwrap();
        if seen.len() >= 4096 && !seen.contains_key(&ip) {
            seen.retain(|_, (start, _)| start.elapsed() < self.window);
            if seen.len() >= 4096 {
                return false;
            }
        }
        let entry = seen.entry(ip).or_insert((Instant::now(), 0));
        if entry.0.elapsed() >= self.window {
            *entry = (Instant::now(), 0);
        }
        entry.1 += 1;
        entry.1 <= self.most
    }
}
/// One home or phone usually owns a whole IPv6 /64, so its addresses count as one.
fn visitor(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from(u128::from(ip) & !(u128::MAX >> 64)).into(),
        ip => ip,
    }
}

const STRANGERS: usize = 24;
const SIGN_INS: usize = 8;
/// GitHub lets one app's users type 50 codes an hour.
const SIGN_INS_PER_HOUR: u32 = 40;
/// What still passes once the month's allowance is used: enough for messages, not for sound.
const SPENT_RATE: u64 = 8 * 1024;
/// The least a frame counts as, so that floods of tiny frames aren't free.
const LEAST_FRAME: usize = 256;

#[derive(Clone, Copy)]
enum Door {
    Enroll,
    SignIn,
    GoogleSignIn,
    GoogleCapability,
    Connect,
}

fn failure(ip: IpAddr, kind: &str) {
    println!("{}", serde_json::json!({"event":kind,"source_ip":ip}));
}
fn upgrade(ws: WebSocketUpgrade, state: Shared, headers: HeaderMap, door: Door) -> Response {
    // The private upstream is reachable only through a proxy that overwrites this field.
    let ip = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok()?.parse::<IpAddr>().ok())
        .unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let google = matches!(door, Door::GoogleSignIn | Door::GoogleCapability);
    let allowed = if google {
        state.google_preflight.allow(visitor(ip))
            && state.google_preflight_global.allow(IpAddr::from([0,0,0,0]))
    } else { state.attempts.allow(visitor(ip)) };
    if !allowed { return StatusCode::TOO_MANY_REQUESTS.into_response(); }
    let strangers = if google { &state.google_strangers } else { &state.strangers };
    let Ok(stranger) = strangers.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // Small isolated Google pre-auth messages cannot consume the existing
    // GitHub/connection permits or their visit budget, including when disabled.
    let max_frame = if google { 1024 } else { MAX_FRAME };
    ws.max_frame_size(max_frame)
        .max_message_size(max_frame)
        .on_upgrade(move |mut ws| async move {
            match door {
                Door::Enroll => enroll(ws, &state, ip).await,
                Door::GoogleCapability => {
                    let _ = say(&mut ws, &serde_json::json!({"available":state.google_flow.available()})).await;
                }
                Door::SignIn | Door::GoogleSignIn => {
                    let step = match read_request::<SignIn>(&mut ws).await.filter(SignIn::valid) {
                        Some(request) => {
                            drop(stranger);
                            match door {
                                Door::GoogleSignIn => google_signin::sign_in(&mut ws, &state, ip, &request).await,
                                _ => sign_in(&mut ws, &state, ip, &request).await,
                            }
                        }
                        None => return failure(ip, "invalid_token"),
                    };
                    match step {
                        Ok(partner) => say(&mut ws, &SignInStep::Done { partner }).await,
                        Err(Some(reason)) => say(&mut ws, &SignInStep::Failed { reason }).await,
                        Err(None) => false,
                    };
                }
                Door::Connect => {
                    // Before the check below, so that a revocation in between isn't missed.
                    let access = state.access.subscribe();
                    let epoch = state.deletion_epoch.load(SeqCst);
                    let Some((auth, account)) = admit(&mut ws, &state, ip, epoch).await else { return };
                    drop(stranger);
                    route(ws, state, auth, account, access, epoch).await;
                }
            }
        })
}

async fn read_request<T: DeserializeOwned>(ws: &mut WebSocket) -> Option<T> {
    match timeout(Duration::from_secs(8), ws.recv()).await.ok()??.ok()? {
        Message::Text(text) if text.len() <= 1024 => serde_json::from_str(&text).ok(),
        _ => None,
    }
}
async fn say(ws: &mut WebSocket, value: &impl serde::Serialize) -> bool {
    let text = serde_json::to_string(value).expect("answers serialise");
    matches!(timeout(Duration::from_secs(5), ws.send(Message::text(text))).await, Ok(Ok(())))
}
fn goodbye(code: u16) -> Message {
    Message::Close(Some(CloseFrame { code, reason: "".into() }))
}

async fn enroll(mut ws: WebSocket, state: &Relay, ip: IpAddr) {
    let request = read_request::<Enrollment>(&mut ws).await;
    let ok = request.is_some_and(|request| state.store.lock().unwrap().enroll(&request).unwrap_or(false));
    if ok {
        state.access.send_modify(|n| *n += 1);
        let _ = ws.send(Message::text("enrolled")).await;
    } else {
        failure(ip, "invalid_token");
    }
}

/// Shows a code, waits until it was typed on GitHub's page, and enrolls the device. The error is None when the app
/// went away.
async fn sign_in(ws: &mut WebSocket, state: &Relay, ip: IpAddr, request: &SignIn) -> Result<String, Option<SignInFailure>> {
    let epoch = state.deletion_epoch.load(SeqCst);
    let person = prove_owner(ws, state, ip).await?;
    if person.days < state.limits.account_days {
        return Err(Some(SignInFailure::NewAccount));
    }
    let partner = {
        let mut store = state.store.lock().unwrap();
        if state.deletion_epoch.load(SeqCst) != epoch { return Err(Some(SignInFailure::Busy)); }
        let account = store.account(person.number);
        store.sign_in(request, &account, state.limits.saved_pairs)?
    };
    state.access.send_modify(|n| *n += 1);
    Ok(partner)
}

async fn prove_owner(ws: &mut WebSocket, state: &Relay, ip: IpAddr) -> Result<github::Person, Option<SignInFailure>> {
    let github = state.github.as_ref().ok_or(SignInFailure::CodesOnly)?;
    let _place = state.sign_ins.try_acquire().map_err(|_| SignInFailure::Busy)?;
    if !state.sign_in_attempts.allow(visitor(ip)) || !state.all_sign_ins.allow(IpAddr::from([0, 0, 0, 0])) {
        return Err(Some(SignInFailure::Busy));
    }
    let code = github.code().await?;
    let seconds = code.expires_in.min(900);
    let ends = Instant::now() + Duration::from_secs(seconds);
    if !say(ws, &SignInStep::Code { code: code.user_code.clone(), seconds }).await {
        return Err(None);
    }
    let mut interval = code.interval.clamp(1, 60);
    let mut missed = 0;
    let token = loop {
        let pause = sleep(Duration::from_secs(interval));
        tokio::pin!(pause);
        loop {
            tokio::select! {
                _ = &mut pause => break,
                frame = ws.recv() => match frame {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    _ => return Err(None),
                }
            }
        }
        if Instant::now() >= ends {
            return Err(Some(SignInFailure::Expired));
        }
        // Keeps proxies from closing a quiet connection, and notices an app that is gone.
        if !matches!(timeout(Duration::from_secs(5), ws.send(Message::Ping(Default::default()))).await, Ok(Ok(()))) {
            return Err(None);
        }
        match github.poll(&code).await {
            Ok(Poll::Waiting) => missed = 0,
            Ok(Poll::Slower(more)) => interval = (interval + more).min(60),
            Ok(Poll::Token(token)) => break token,
            Err(SignInFailure::GithubUnavailable) if missed < 3 => missed += 1,
            Err(reason) => return Err(Some(reason)),
        }
    };
    Ok(github.person(token, relay::now()).await?)
}

async fn admit(ws: &mut WebSocket, state: &Relay, ip: IpAddr, epoch: u64) -> Option<(Auth, Option<Account>)> {
    let nonce = relay::random();
    ws.send(Message::text(lumen_link::to_hex(&nonce))).await.ok()?;
    let auth = read_request::<Auth>(ws).await.filter(|a| a.valid(&nonce, relay::now()));
    let Some(auth) = auth else {
        failure(ip, "invalid_signature");
        return None;
    };
    if auth.forget {
        let result = {
            let mut store = state.store.lock().unwrap();
            if state.deletion_epoch.load(SeqCst) != epoch { return None; }
            store.forget(&auth)
        };
        match result {
            Ok(true) => {
                state.access.send_modify(|n| *n += 1);
                let _ = ws.send(Message::text("forgotten")).await;
            }
            Ok(false) => {
                // The proof was good but there is no such phone.
                let _ = ws.send(goodbye(closed::REVOKED)).await;
            }
            // Do not acknowledge an uncommitted Forget: the phone must keep its retry.
            Err(_) => {}
        }
        return None;
    }
    let device = state.store.lock().unwrap().device(&auth);
    match device {
        Ok(Some(account)) => Some((auth, account)),
        // Not logged as an attack: a revoked device that still tries must not get its whole home banned.
        Ok(None) => {
            let _ = ws.send(goodbye(closed::REVOKED)).await;
            None
        }
        Err(_) => None,
    }
}

async fn route(ws: WebSocket, state: Shared, auth: Auth, account: Option<Account>, mut access: watch::Receiver<u64>, epoch: u64) {
    let (mut sink, mut stream) = ws.split();
    let admitted = (|| {
        let store = state.store.lock().unwrap();
        match store.device(&auth) {
            Ok(Some(bound)) if bound == account => {},
            Ok(_) => return Err(closed::REVOKED),
            Err(_) => return Err(closed::PARTNER_LEFT),
        }
        // A deletion on an unrelated account can force a fresh proof, but
        // must never send a permanent revocation for an unchanged binding.
        if state.deletion_epoch.load(SeqCst) != epoch { return Err(closed::PARTNER_LEFT); }
        let seat = state.hub.join(&auth, account)?;
        let meter = account.as_ref().map(|account| state.usage.account(&store, account, relay::now()))
            .transpose().map_err(|_| closed::PARTNER_LEFT)?;
        match store.record_admission(&auth, account) {
            Ok(true) => {},
            Ok(false) => return Err(closed::REVOKED),
            Err(_) => return Err(closed::PARTNER_LEFT),
        }
        Ok((seat, meter))
    })();
    let (mut seat, meter) = match admitted {
        Ok(ready) => ready,
        Err(why) => { let _ = sink.send(goodbye(why)).await; return; }
    };
    let spent = || state.usage.server.spent() || meter.as_ref().is_some_and(|meter| meter.spent());
    let (mut stop, ended) = (seat.stopped(), seat.stopped());
    let idle = Duration::from_secs(130);
    let rate = state.limits.link_rate;
    let mut bucket = Bucket::new(rate, (rate * 4).max(MAX_FRAME as u64), Instant::now());
    let serve = async {
        sink.send(Message::text("waiting")).await.ok()?;
        while !*seat.paired.borrow_and_update() {
            tokio::select! {
                changed = seat.paired.changed() => changed.ok()?,
                frame = timeout(idle, stream.next()) => match frame.ok()??.ok()? {
                    Message::Ping(_) | Message::Pong(_) => sleep(bucket.take(LEAST_FRAME, Instant::now())).await,
                    _ => return None,
                }
            }
        }
        let peer = seat.partner()?;
        let way = state.video.as_ref().and_then(|video| video.admit(&auth.mailbox, auth.role, meter.clone()));
        let (door, _pass) = way.unzip();
        let ready = serde_json::to_string(&Ready { limited: spent(), door }).expect("answers serialise");
        sink.send(Message::text(ready)).await.ok()?;
        let (frames, bytes) = (seat.frames.clone(), seat.bytes.clone());
        let receive = async {
            // Hello and proof are opaque binary values, including their first byte.
            let mut handshake = 2u8;
            while let Ok(Some(Ok(frame))) = timeout(idle, stream.next()).await {
                let size = match &frame {
                    Message::Binary(data) if !data.is_empty() => data.len(),
                    Message::Ping(_) | Message::Pong(_) => 0,
                    _ => break,
                };
                // Reading later slows the sender down through TCP. Dropping a sealed frame would break its counters.
                bucket.set_rate(if spent() { SPENT_RATE.min(rate) } else { rate });
                let wait = bucket.take(size.max(LEAST_FRAME), Instant::now());
                if !wait.is_zero() {
                    sleep(wait).await;
                }
                let Message::Binary(data) = &frame else { continue };
                if meter.as_ref().is_some_and(|meter| !meter.active()) { break; }
                // In and out again.
                let carried = 2 * size as u64;
                if meter.as_ref().is_some_and(|meter| !meter.add(carried)) { break; }
                state.usage.server.add(carried);
                // Never remove a sealed frame then forward a later counter. Shed a
                // stalled audio stream immediately and negotiate fresh keys on retry.
                let audio = handshake == 0 && data[0] == lumen_link::message::OPUS;
                handshake = handshake.saturating_sub(1);
                let acquire = async {
                    let slot = frames.clone().acquire_owned().await.ok()?;
                    let budget = bytes.clone().acquire_many_owned(size as u32).await.ok()?;
                    Some((slot, budget))
                };
                let wait = if audio { Duration::from_millis(20) } else { Duration::from_secs(3) };
                let Ok(Some((slot, budget))) = timeout(wait, acquire).await else {
                    break;
                };
                if peer.try_send((frame, slot, budget)).is_err() {
                    break;
                }
            }
        };
        let send = async {
            while let Some((frame, _slot, _bytes)) = seat.queue.recv().await {
                if meter.as_ref().is_some_and(|meter| !meter.active()) { break; }
                if !matches!(timeout(Duration::from_secs(5), sink.send(frame)).await, Ok(Ok(()))) {
                    break;
                }
            }
        };
        tokio::select! {_ = receive => {}, _ = send => {}}
        Some(())
    };
    let revoked = async {
        while access.changed().await.is_ok() {
            // An unreadable database is no reason to tell a device that it was revoked.
            if matches!(state.store.lock().unwrap().device(&auth), Ok(None)) {
                break;
            }
        }
    };
    let why = tokio::select! {
        why = stop.wait_for(|why| *why != 0) => why.ok().map(|why| *why),
        _ = revoked => Some(closed::REVOKED),
        // When the partner leaves, its messages end a moment after the reason is known.
        _ = serve => Some(*ended.borrow()).filter(|why| *why != 0),
    };
    drop(seat);
    if let Some(why) = why {
        // Until the device has read it: closing with its messages unread would throw the reason away.
        let _ = timeout(Duration::from_secs(2), async {
            sink.send(goodbye(why)).await.ok()?;
            while let Some(Ok(_)) = stream.next().await {}
            Some(())
        })
        .await;
    }
}

/// Notices changes made from the command line within a second, and writes down the traffic twice a minute.
async fn housekeeping(state: Shared) {
    // Read before the first wait, or a change made in the first second would go unnoticed.
    let mut version = state.store.lock().unwrap().version().ok();
    let mut turn = 0u32;
    loop {
        sleep(Duration::from_secs(1)).await;
        turn += 1;
        if turn % 30 == 0 {
            state.deletion_flow.purge_expired();
            state.google_flow.purge();
        }
        let store = state.store.lock().unwrap();
        if let Ok(now) = store.version() {
            if version.replace(now).is_some_and(|before| before != now) {
                state.access.send_modify(|n| *n += 1);
            }
        }
        if turn % 30 == 0 {
            let _ = state.usage.save(&store, relay::now());
        }
    }
}
async fn told_to_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {_ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {}}
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = env::var("LUMEN_DB").unwrap_or_else(|_| "/var/lib/lumen-relay/state.db".into());
    let mut store = Store::open(&path)?;
    let args: Vec<_> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("enroll")
            if args.len() == 3
                && args[1] == "--label"
                && (1..=64).contains(&args[2].len())
                && !args[2].chars().any(char::is_control) =>
        {
            let token = store.issue(&args[2])?;
            use qrcode::{render::unicode, QrCode};
            println!(
                "{}",
                QrCode::new(&token)?.render::<unicode::Dense1x2>().build()
            );
            println!("{token}");
        }
        Some("list") => store.list()?,
        Some("revoke") if args.len() == 2 => {
            if store.revoke(args[1].parse()?)? != 1 {
                return Err("no active device with this ID".into());
            }
        }
        Some("block") if args.len() == 2 => {
            if !store.block(args[1].parse()?)? {
                return Err("no device with this ID that someone signed in with".into());
            }
        }
        None | Some("serve") => serve(store).await?,
        _ => {
            return Err(
                "usage: lumen-relay [serve | enroll --label NAME | list | revoke ID | block ID]".into(),
            )
        }
    }
    Ok(())
}

async fn serve(store: Store) -> Result<(), Box<dyn std::error::Error>> {
    let var = |name: &str| env::var(name).ok();
    let limits = Limits::read(var)?;
    let usage = Usage::open(&store, limits.account_month, limits.server_month, relay::now())?;
    // Without an address for it, this relay forwards no video.
    let forwarder = match var("LUMEN_VIDEO_LISTEN").filter(|address| !address.is_empty()) {
        Some(address) => {
            let socket = lumen_link::udp::bind(address.parse()?).await?;
            let port = match var("LUMEN_VIDEO_PORT").filter(|port| !port.is_empty()) {
                Some(port) => port.parse()?,
                None => socket.local_addr()?.port(),
            };
            Some((Video::new(port, &limits, usage.server.clone()), socket))
        }
        None => None,
    };
    let state = Arc::new(Relay {
        usage,
        video: forwarder.as_ref().map(|(video, _)| video.clone()),
        store: Mutex::new(store),
        hub: Hub::new(&limits),
        github: Github::new(var)?,
        google_flow: google_flow::Flow::configured(var),
        google_attempts: Visits::new(10, 2),
        google_global: Visits::new(60, 10),
        google_invalid_browser_attempts: Visits::new(10, 4),
        google_invalid_browser_global: Visits::new(60, 40),
        google_login_browser_attempts: Visits::new(10, 4),
        google_login_browser_global: Visits::new(60, 10),
        google_delete_browser_attempts: Visits::new(10, 4),
        google_delete_browser_global: Visits::new(60, 30),
        google_login_proofs: Semaphore::new(4),
        google_delete_proofs: Semaphore::new(2),
        google_sign_ins: Semaphore::new(4),
        google_strangers: Arc::new(Semaphore::new(4)),
        google_preflight: Visits::new(1, 12),
        google_preflight_global: Visits::new(1, 120),
        limits,
        strangers: Arc::new(Semaphore::new(STRANGERS)),
        sign_ins: Arc::new(Semaphore::new(SIGN_INS)),
        attempts: Visits::new(1, 60),
        sign_in_attempts: Visits::new(10, 3),
        all_sign_ins: Visits::new(60, SIGN_INS_PER_HOUR),
        deletions: Semaphore::new(SIGN_INS),
        deletion_attempts: Visits::new(10, 4),
        deletion_global: Visits::new(60, SIGN_INS_PER_HOUR),
        deletion_flow: delete_account::Flow::new(match github::WebAuth::new(var) {
            Ok(provider) => provider,
            Err(_) => { eprintln!("Account deletion disabled: invalid dedicated OAuth configuration"); None }
        }),
        access: watch::channel(0).0,
        deletion_epoch: AtomicU64::new(0),
    });
    let door = |door| get(move |ws, State(state), headers| async move { upgrade(ws, state, headers, door) });
    let app = Router::new()
        .route("/v1/enroll", door(Door::Enroll))
        .route("/v1/signin", door(Door::SignIn))
        .route("/v1/signin-google", door(Door::GoogleSignIn))
        .route("/v1/google/capability", door(Door::GoogleCapability))
        .route("/v1/connect", door(Door::Connect))
        .merge(delete_account::routes())
        .merge(google_http::routes())
        .with_state(state.clone());
    let watched = state.clone();
    let metrics = Router::new().route("/health", get(|| async { "ok" })).route(
        "/metrics",
        get(move || async move {
            let (phones, pcs) = watched.hub.count();
            format!(
                "lumen_relay_phones {phones}\nlumen_relay_pcs {pcs}\nlumen_relay_month_bytes {}\n",
                watched.usage.server.used()
            )
        }),
    );
    let listener = |var, default: &str| {
        tokio::net::TcpListener::bind(env::var(var).unwrap_or_else(|_| default.into()))
    };
    let server = listener("LUMEN_LISTEN", "127.0.0.1:18210").await?;
    let health = listener("LUMEN_HEALTH", "127.0.0.1:18211").await?;
    tokio::select! {
        result = async { axum::serve(server, app).await } => result?,
        result = async { axum::serve(health, metrics).await } => result?,
        _ = async { match forwarder { Some((video, socket)) => video.serve(socket).await, None => std::future::pending().await } } => {}
        _ = housekeeping(state.clone()) => {}
        _ = told_to_stop() => {}
    }
    let store = state.store.lock().unwrap();
    state.usage.save(&store, relay::now())?;
    Ok(())
}
