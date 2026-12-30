use super::*;
use axum::extract::ws::WebSocketUpgrade;
use futures_util::{SinkExt, StreamExt};
use lumen_link::relay::{SignInFailure, SignInStep};
use tokio_tungstenite::{connect_async, tungstenite::{client::IntoClientRequest, Message}};
use std::time::Duration;

#[tokio::test]
async fn disabled_or_invalid_login_posts_do_not_charge_deletion_or_valid_login_budget() {
    for enabled in [false,true] {
        let f = Flow::new(|key| if !enabled && key.ends_with("POLICY") { None } else { config(key) }).unwrap();
        let relay = state(f);
        let (host,task) = server(routes().with_state(relay.clone())).await;
        let c = client();
        for n in 1..=50 {
            let code = flow::random();
            let res = c.post(format!("{host}{START}")).header(header::ORIGIN,ORIGIN)
                .header("x-real-ip",format!("192.0.2.{n}"))
                .form(&[("code",&code)]).send().await.unwrap();
            if enabled { assert!(matches!(res.status(),StatusCode::FORBIDDEN|StatusCode::TOO_MANY_REQUESTS)); }
            else { assert_eq!(res.status(),StatusCode::SERVICE_UNAVAILABLE); }
        }
        assert!(relay.google_login_browser_attempts.seen.lock().unwrap().is_empty());
        assert!(relay.google_login_browser_global.seen.lock().unwrap().is_empty());
        assert!(relay.google_delete_browser_attempts.seen.lock().unwrap().is_empty());
        assert!(relay.google_delete_browser_global.seen.lock().unwrap().is_empty());
        if enabled {
            // Even exhausted invalid-probe allowance cannot deny a valid code.
            let (code,_rx) = relay.google_flow.offer().unwrap();
            assert_eq!(c.post(format!("{host}{START}")).header(header::ORIGIN,ORIGIN)
                .header("x-real-ip","192.0.2.1").form(&[("code",&code)]).send().await.unwrap().status(),StatusCode::SEE_OTHER);
        } else {
            assert!(relay.google_invalid_browser_global.seen.lock().unwrap().is_empty());
        }
        // Deletion remains usable even with new Google enrollment turned off.
        let res = c.get(format!("{host}{DELETE_START}")).header("x-real-ip","192.0.2.1").send().await.unwrap();
        assert_eq!(res.status(),StatusCode::SEE_OTHER);
        let location = res.headers()[header::LOCATION].to_str().unwrap();
        assert!(location.starts_with("https://accounts.google.com/"));
        assert!(location.contains("delete-fixture.apps.googleusercontent.com"));
        task.abort();
    }
}

#[tokio::test]
async fn valid_login_browser_allowance_is_bounded_and_independent_of_delete() {
    let relay = state(Flow::new(config).unwrap());
    let (host,task) = server(routes().with_state(relay.clone())).await;
    let c = client();
    let mut receivers = Vec::new();
    for n in 1..=11 {
        let (code,rx) = relay.google_flow.offer().unwrap();
        receivers.push(rx);
        let res = c.post(format!("{host}{START}")).header(header::ORIGIN,ORIGIN)
            .header("x-real-ip",format!("192.0.2.{n}")).form(&[("code",&code)]).send().await.unwrap();
        assert_eq!(res.status(),if n<=10 {StatusCode::SEE_OTHER} else {StatusCode::TOO_MANY_REQUESTS});
    }
    assert!(relay.google_delete_browser_global.seen.lock().unwrap().is_empty());
    assert_eq!(c.get(format!("{host}{DELETE_START}")).send().await.unwrap().status(),StatusCode::SEE_OTHER);
    drop(receivers);
    task.abort();
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
async fn ws_server(relay: Shared) -> (String,tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route("/v1/signin-google",get(|ws:WebSocketUpgrade,State(relay):State<Shared>,headers:HeaderMap| async {
            crate::upgrade(ws,relay,headers,crate::Door::GoogleSignIn)
        })).with_state(relay);
    let (host,task) = server(app).await;
    (host.replacen("http://","ws://",1),task)
}
async fn request(host: &str, ip: &str) -> (Ws, SignInStep) {
    let mut req = format!("{host}/v1/signin-google").into_client_request().unwrap();
    req.headers_mut().insert("x-real-ip",ip.parse().unwrap());
    let (mut socket,_) = connect_async(req).await.unwrap();
    let a = Auth::sign(&random(),&random(),Role::Pc,mailbox(&random()),false);
    let req = SignIn{public:a.public,role:a.role,mailbox:a.mailbox};
    socket.send(Message::text(serde_json::to_string(&req).unwrap())).await.unwrap();
    let step = tokio::time::timeout(Duration::from_secs(3),async {
        loop {
            match socket.next().await.unwrap().unwrap() {
                Message::Text(t) => return serde_json::from_str(&t).unwrap(),
                Message::Ping(p) => socket.send(Message::Pong(p)).await.unwrap(),
                _ => panic!("unexpected websocket frame"),
            }
        }
    }).await.unwrap();
    (socket,step)
}

#[tokio::test]
async fn rejected_google_attempts_do_not_consume_github_counters_or_slots() {
    let off = state(Flow::new(|_|None).unwrap());
    let (host,task) = ws_server(off.clone()).await;
    for _ in 0..6 {
        let (_,step) = request(&host,"192.0.2.1").await;
        assert_eq!(step,SignInStep::Failed{reason:SignInFailure::GoogleUnavailable});
    }
    assert!(off.attempts.seen.lock().unwrap().is_empty());
    assert!(off.sign_in_attempts.seen.lock().unwrap().is_empty());
    assert!(off.all_sign_ins.seen.lock().unwrap().is_empty());
    assert_eq!(off.strangers.available_permits(),24);
    assert_eq!(off.sign_ins.available_permits(),8);
    task.abort();

    let relay = state(Flow::new(config).unwrap());
    let (host,task) = ws_server(relay.clone()).await;
    let mut held = Vec::new();
    for n in 0..6 {
        let (socket,step) = request(&host,"192.0.2.1").await;
        if n<2 { assert!(matches!(step,SignInStep::Code{..})); held.push(socket); }
        else { assert_eq!(step,SignInStep::Failed{reason:SignInFailure::Busy}); }
    }
    let visits = |v:&crate::Visits| v.seen.lock().unwrap().values().map(|(_,n)|*n).sum::<u32>();
    assert_eq!(visits(&relay.sign_in_attempts),2);
    assert_eq!(visits(&relay.all_sign_ins),2);
    assert_eq!(visits(&relay.attempts),0);
    assert_eq!(relay.strangers.available_permits(),24);
    for ip in ["192.0.2.2","192.0.2.3"] {
        let (socket,step) = request(&host,ip).await;
        assert!(matches!(step,SignInStep::Code{..}));
        held.push(socket);
    }
    assert_eq!(relay.google_sign_ins.available_permits(),0);
    assert_eq!(relay.sign_ins.available_permits(),4);
    let (_,step) = request(&host,"192.0.2.4").await;
    assert_eq!(step,SignInStep::Failed{reason:SignInFailure::Busy});
    assert_eq!(visits(&relay.sign_in_attempts),4);
    assert_eq!(visits(&relay.all_sign_ins),4);
    drop(held);
    task.abort();
}

#[tokio::test]
async fn per_ip_valid_browser_caps_are_independent() {
    let relay = state(Flow::new(config).unwrap());
    let (host,task) = server(routes().with_state(relay.clone())).await;
    let c = client();
    let mut receivers = Vec::new();
    for n in 1..=5 {
        let (code,rx) = relay.google_flow.offer().unwrap();
        receivers.push(rx);
        let res = c.post(format!("{host}{START}")).header(header::ORIGIN,ORIGIN)
            .header("x-real-ip","192.0.2.1").form(&[("code",&code)]).send().await.unwrap();
        assert_eq!(res.status(),if n<=4 {StatusCode::SEE_OTHER} else {StatusCode::TOO_MANY_REQUESTS});
    }
    for n in 1..=5 {
        let res = c.get(format!("{host}{DELETE_START}")).header("x-real-ip","192.0.2.1").send().await.unwrap();
        assert_eq!(res.status(),if n<=4 {StatusCode::SEE_OTHER} else {StatusCode::TOO_MANY_REQUESTS});
    }
    // A different address retains access to the separately bounded erasure route.
    assert_eq!(c.get(format!("{host}{DELETE_START}")).header("x-real-ip","192.0.2.2").send().await.unwrap().status(),StatusCode::SEE_OTHER);
    drop(receivers);
    task.abort();
}

#[tokio::test]
async fn requests_rejected_by_full_deletion_capacity_do_not_spend_its_rate_budget() {
    let relay = state(Flow::new(config).unwrap());
    let mut ids = Vec::new();
    for _ in 0..8 {
        ids.push(relay.google_flow.create(Stage::Offer(Target::Delete(0)),Instant::now()+flow::LIFETIME).unwrap());
    }
    let (host,task) = server(routes().with_state(relay.clone())).await;
    let c = client();
    for n in 1..=35 {
        let res = c.get(format!("{host}{DELETE_START}")).header("x-real-ip",format!("192.0.2.{n}")).send().await.unwrap();
        assert_eq!(res.status(),StatusCode::SERVICE_UNAVAILABLE);
    }
    assert!(relay.google_delete_browser_attempts.seen.lock().unwrap().is_empty());
    assert!(relay.google_delete_browser_global.seen.lock().unwrap().is_empty());
    drop(relay.google_flow.take(&ids[0],Purpose::Delete).unwrap());
    assert_eq!(c.get(format!("{host}{DELETE_START}")).header("x-real-ip","192.0.2.1").send().await.unwrap().status(),StatusCode::SEE_OTHER);
    task.abort();
}
