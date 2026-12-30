use super::*;
use crate::{relay, budget::Usage, db::Store, google_flow::Flow, hub::Hub, limits::Limits, Relay, Visits};
use axum::{routing::post, Json};
use lumen_link::relay::{Auth, Role, SignIn, mailbox, random};
use std::sync::{Arc, Mutex, atomic::{AtomicU64, AtomicUsize, Ordering}};
use tokio::sync::{watch, Semaphore};

async fn server(app: Router) -> (String,tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}",listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (host, task)
}
fn config(k: &str) -> Option<String> {
    match k {
        "LUMEN_GOOGLE_CLIENT_ID" => Some("fixture.apps.googleusercontent.com".into()),
        "LUMEN_DELETE_GOOGLE_CLIENT_ID" => Some("delete-fixture.apps.googleusercontent.com".into()),
        "LUMEN_GOOGLE_CLIENT_SECRET"|"LUMEN_DELETE_GOOGLE_CLIENT_SECRET" => Some("synthetic-secret-1234".into()),
        "LUMEN_GOOGLE_SIGN_IN_POLICY" => Some("one-pair-shared-quota-no-age-proof".into()),
        _ => None,
    }
}
fn state(google_flow: Flow) -> Shared {
    let store = Store::open(":memory:").unwrap();
    let limits = Limits::default();
    let usage = Usage::open(&store,limits.account_month,limits.server_month,relay::now()).unwrap();
    Arc::new(Relay {
        usage, store: Mutex::new(store), hub: Hub::new(&limits), limits, video: None, github: None,
        google_flow, strangers: Arc::new(Semaphore::new(24)), sign_ins: Arc::new(Semaphore::new(8)),
        deletions: Semaphore::new(8), deletion_flow: crate::delete_account::Flow::new(None),
        deletion_attempts: Visits::new(10,4), deletion_global: Visits::new(60,40),
        attempts: Visits::new(1,60), sign_in_attempts: Visits::new(10,3), all_sign_ins: Visits::new(60,40),
        google_attempts: Visits::new(10,2), google_global: Visits::new(60,10),
        google_invalid_browser_attempts: Visits::new(10,4), google_invalid_browser_global: Visits::new(60,40),
        google_login_browser_attempts: Visits::new(10,4), google_login_browser_global: Visits::new(60,10),
        google_delete_browser_attempts: Visits::new(10,4), google_delete_browser_global: Visits::new(60,30),
        google_login_proofs: Semaphore::new(4), google_delete_proofs: Semaphore::new(2),
        google_sign_ins: Semaphore::new(4), google_strangers: Arc::new(Semaphore::new(4)),
        google_preflight: Visits::new(1,12), google_preflight_global: Visits::new(1,120),
        access: watch::channel(0).0, deletion_epoch: AtomicU64::new(0),
    })
}
fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}
fn cookie_value(response: &reqwest::Response) -> String {
    response.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned()
}
fn private(response: &reqwest::Response) {
    assert_eq!(response.headers()[header::CACHE_CONTROL],"no-store");
    assert_eq!(response.headers()[header::REFERRER_POLICY],"no-referrer");
    assert!(response.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("frame-ancestors 'none'"));
}
fn form_csrf(page: &str) -> String {
    page.split("name=csrf value='").nth(1).unwrap().split("'").next().unwrap().into()
}
fn login_pending(relay: &Relay) -> (String, tokio::sync::oneshot::Receiver<crate::db::Account>) {
    let (sender,receiver) = tokio::sync::oneshot::channel();
    let id = relay.google_flow.create(Stage::Pending { target: Target::Login(sender), proof: Proof {
            state: "fixture-state".into(), nonce: "fixture-nonce".into(), verifier: "fixture-verifier".into(),
        } }, Instant::now()+flow::LIFETIME).unwrap();
    (format!("{LOGIN_COOKIE}={id}"),receiver)
}
#[tokio::test]
async fn browser_code_origin_state_signature_confirmation_and_replay() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!("../google/signed-fixture.json")).unwrap();
    let token = fixture["id_token"].clone();
    let keys = fixture["keys"].clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let fake = Router::new().route("/token", post(move |Form(form): Form<std::collections::HashMap<String,String>>| async move {
        seen.fetch_add(1,Ordering::SeqCst);
        assert_eq!(form["code"],"fixture-code");
        assert_eq!(form["code_verifier"],"fixture-verifier");
        assert_eq!(form["redirect_uri"],flow::LOGIN_CALLBACK);
        Json(serde_json::json!({"id_token":token,"scope":"openid"}))
    })).route("/keys", get(move || async move { Json(keys) }));
    let (fake_host,fake_task) = server(fake).await;
    let mut f = Flow::new(config).unwrap();
    f.test_endpoints(&fake_host,1000);
    let relay = state(f);
    let (host,task) = server(routes().with_state(relay.clone())).await;
    let c = client();

    let (code,_receiver) = relay.google_flow.offer().unwrap();
    let endpoint = format!("{host}{START}");
    let res = c.post(&endpoint).header(header::ORIGIN,"https://other.invalid").form(&[("code",&code)]).send().await.unwrap();
    assert_eq!(res.status(),StatusCode::FORBIDDEN);
    let res = c.post(&endpoint).header(header::ORIGIN,ORIGIN).form(&[("code",&code)]).send().await.unwrap();
    assert_eq!(res.status(),StatusCode::SEE_OTHER);
    private(&res);
    let location = res.headers()[header::LOCATION].to_str().unwrap();
    assert!(location.starts_with("https://accounts.google.com/"));
    assert!(!location.contains(&code)); // device capability never in URL
    let cookie = cookie_value(&res);
    let repeat = c.post(&endpoint).header(header::ORIGIN,ORIGIN).form(&[("code",&code)]).send().await.unwrap();
    assert_eq!(repeat.status(),StatusCode::FORBIDDEN);
    let wrong = c.get(format!("{host}{CALLBACK}?code=never-sent&state=wrong"))
        .header(header::COOKIE,cookie).send().await.unwrap();
    assert_eq!(wrong.headers()[header::LOCATION],ERROR_PATH);
    assert_eq!(calls.load(Ordering::SeqCst),0);

    let (cookie,mut receiver) = login_pending(&relay);
    let callback = format!("{host}{CALLBACK}?code=fixture-code&state=fixture-state");
    let wrong_route = c.get(format!("{host}{DELETE_CALLBACK}?code=fixture-code&state=fixture-state"))
        .header(header::COOKIE,&cookie).send().await.unwrap();
    assert_eq!(wrong_route.headers()[header::LOCATION],ERROR_PATH);
    assert_eq!(calls.load(Ordering::SeqCst),0);
    let res = c.get(&callback).header(header::COOKIE,&cookie).send().await.unwrap();
    assert_eq!(res.status(),StatusCode::SEE_OTHER);
    private(&res);
    assert_eq!(res.headers()[header::LOCATION],CONFIRM);
    let verified = cookie_value(&res);
    assert_ne!(verified,cookie);
    assert!(receiver.try_recv().is_err()); // browser callback alone cannot enroll
    let replay = c.get(&callback).header(header::COOKIE,&cookie).send().await.unwrap();
    assert_eq!(replay.headers()[header::LOCATION],ERROR_PATH);
    assert_eq!(calls.load(Ordering::SeqCst),1);
    let review = c.get(format!("{host}{CONFIRM}")).header(header::COOKIE,&verified).send().await.unwrap();
    private(&review);
    let text = review.text().await.unwrap();
    assert!(!text.contains("synthetic-subject"));
    let csrf = form_csrf(&text);
    let bad_origin = c.post(format!("{host}{CONFIRM}")).header(header::ORIGIN,"https://other.invalid")
        .header(header::COOKIE,&verified).form(&[("csrf",csrf.as_str()),("decision","confirm")]).send().await.unwrap();
    assert_eq!(bad_origin.status(),StatusCode::FORBIDDEN);
    let submit = c.post(format!("{host}{CONFIRM}")).header(header::ORIGIN,ORIGIN)
        .header(header::COOKIE,&verified).form(&[("csrf",csrf.as_str()),("decision","confirm")]).send().await.unwrap();
    assert_eq!(submit.status(),StatusCode::OK);
    let expected = relay.store.lock().unwrap().google_account("synthetic-subject");
    assert_eq!(receiver.await.unwrap(),expected);
    let repeated = c.post(format!("{host}{CONFIRM}")).header(header::ORIGIN,ORIGIN)
        .header(header::COOKIE,&verified).form(&[("csrf",csrf.as_str()),("decision","confirm")]).send().await.unwrap();
    assert_eq!(repeated.status(),StatusCode::FORBIDDEN);
    task.abort(); fake_task.abort();
}

#[tokio::test]
async fn deletion_confirmation_is_provider_separate_single_use_and_epoch_fenced() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!("../google/delete-signed-fixture.json")).unwrap();
    let token = fixture["id_token"].clone();
    let keys = fixture["keys"].clone();
    let fake = Router::new().route("/token", post(move |Form(form): Form<std::collections::HashMap<String,String>>| async move {
        assert_eq!(form["client_id"],"delete-fixture.apps.googleusercontent.com");
        assert_eq!(form["redirect_uri"],flow::DELETE_CALLBACK);
        assert_eq!(form["code_verifier"],"delete-fixture-verifier");
        assert_eq!(form["code"],"delete-fixture-code");
        Json(serde_json::json!({"id_token":token,"scope":"openid"}))
    })).route("/keys", get(move || async move { Json(keys) }));
    let (fake_host,fake_task) = server(fake).await;
    let mut f = Flow::new(|key| if key.ends_with("POLICY") { None } else { config(key) }).unwrap();
    assert!(!f.available());
    f.test_endpoints(&fake_host,1000);
    let relay = state(f);
    let (google,github) = {
        let mut store = relay.store.lock().unwrap();
        let g = store.google_account("123");
        let gh = store.account(123);
        let prepare = |role| Auth::sign(&random(),&random(),role,mailbox(&random()),false);
        let phone = prepare(Role::Phone); let pc = prepare(Role::Pc);
        let req = |a:&Auth| SignIn { public:a.public.clone(), role:a.role, mailbox:a.mailbox.clone() };
        store.sign_in_google(&req(&phone),&g,1).unwrap();
        store.sign_in(&req(&pc),&gh,4).unwrap();
        (phone,pc)
    };
    let (host,task) = server(routes().with_state(relay.clone())).await;
    let c = client();
    let make = |epoch| {
        let owner = relay.store.lock().unwrap().google_account("123");
        let csrf = flow::random();
        let id = relay.google_flow.create(Stage::Verified{target:Target::Delete(epoch),owner,csrf:csrf.clone()},
            Instant::now()+flow::LIFETIME).unwrap();
        (format!("{DELETE_COOKIE}={id}"),csrf)
    };
    let (stale,csrf) = make(0);
    relay.deletion_epoch.store(1,Ordering::SeqCst);
    let post = |cookie: &str,csrf: &str| c.post(format!("{host}{DELETE_CONFIRM}")).header(header::ORIGIN,ORIGIN)
        .header(header::COOKIE,cookie).form(&[("csrf",csrf),("decision","confirm")]);
    let failed = post(&stale,&csrf).send().await.unwrap();
    assert_eq!(failed.status(),StatusCode::INTERNAL_SERVER_ERROR);
    assert!(relay.store.lock().unwrap().device(&google).unwrap().is_some());
    // A real signed, separate deletion-audience proof is required before
    // issuing a new confirmation. The fixture injects only the synthetic
    // pending nonce to make its offline RSA-signed response deterministic.
    let pending = relay.google_flow.create(Stage::Pending{target:Target::Delete(1),proof:Proof{
            state:"delete-fixture-state".into(),nonce:"delete-fixture-nonce".into(),verifier:"delete-fixture-verifier".into(),
        }},Instant::now()+flow::LIFETIME).unwrap();
    let _all_login_proofs = relay.google_login_proofs.acquire_many(4).await.unwrap();
    let _all_github_proofs = relay.deletions.acquire_many(8).await.unwrap();
    let callback = c.get(format!("{host}{DELETE_CALLBACK}?code=delete-fixture-code&state=delete-fixture-state"))
        .header(header::COOKIE,format!("{DELETE_COOKIE}={pending}")).send().await.unwrap();
    assert_eq!(callback.headers()[header::LOCATION],DELETE_CONFIRM);
    let cookie = cookie_value(&callback);
    assert!(relay.store.lock().unwrap().device(&google).unwrap().is_some());
    let review = c.get(format!("{host}{DELETE_CONFIRM}")).header(header::COOKIE,&cookie).send().await.unwrap();
    let csrf = form_csrf(&review.text().await.unwrap());
    let done = post(&cookie,&csrf).send().await.unwrap();
    assert_eq!(done.status(),StatusCode::OK);
    assert!(relay.store.lock().unwrap().device(&google).unwrap().is_none());
    assert!(relay.store.lock().unwrap().device(&github).unwrap().is_some());
    assert_eq!(relay.deletion_epoch.load(Ordering::SeqCst),2);
    assert_eq!(post(&cookie,&csrf).send().await.unwrap().status(),StatusCode::FORBIDDEN);
    task.abort(); fake_task.abort();
}

#[test]
fn browser_cookie_and_origin_are_exact_and_purpose_bound() {
    let code = flow::random();
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE,format!("{LOGIN_COOKIE}={code}").parse().unwrap());
    assert_eq!(cookie(&headers,Purpose::Login).as_deref(),Some(code.as_str()));
    assert_eq!(cookie(&headers,Purpose::Delete),None);
    headers.append(header::COOKIE,format!("{LOGIN_COOKIE}={code}").parse().unwrap());
    assert_eq!(cookie(&headers,Purpose::Login),None);
    headers.insert(header::ORIGIN,ORIGIN.parse().unwrap());
    assert!(same_origin(&headers));
    headers.append(header::ORIGIN,ORIGIN.parse().unwrap());
    assert!(!same_origin(&headers));
}

#[tokio::test]
async fn websocket_capability_and_enrollment_are_default_off_and_use_existing_invitation() {
    use futures_util::{SinkExt,StreamExt};
    use axum::extract::ws::WebSocketUpgrade;
    use lumen_link::relay::{SignInStep,SignInFailure,Enrollment};
    use tokio_tungstenite::{connect_async,tungstenite::Message};
    use std::time::Duration;
    async fn run(relay: Shared) -> (String,tokio::task::JoinHandle<()>) {
        let app = Router::new()
            .route("/v1/signin-google",get(|ws:WebSocketUpgrade,State(relay):State<Shared>,headers:HeaderMap| async {
                crate::upgrade(ws,relay,headers,crate::Door::GoogleSignIn)
            }))
            .route("/v1/google/capability",get(|ws:WebSocketUpgrade,State(relay):State<Shared>,headers:HeaderMap| async {
                crate::upgrade(ws,relay,headers,crate::Door::GoogleCapability)
            })).with_state(relay);
        let (host,task) = server(app).await;
        (host.replacen("http://","ws://",1),task)
    }
    async fn text(ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>) -> String {
        tokio::time::timeout(Duration::from_secs(3),async {
            loop {
                match ws.next().await.unwrap().unwrap() {
                    Message::Text(t) => return t.to_string(),
                    Message::Ping(p) => ws.send(Message::Pong(p)).await.unwrap(),
                    _ => panic!("unexpected websocket frame"),
                }
            }
        }).await.unwrap()
    }
    let off = state(Flow::new(|_|None).unwrap());
    let (host,task) = run(off).await;
    let (mut probe,_) = connect_async(format!("{host}/v1/google/capability")).await.unwrap();
    assert_eq!(text(&mut probe).await,r#"{"available":false}"#);
    let a = Auth::sign(&random(),&random(),Role::Pc,mailbox(&random()),false);
    let req = SignIn{public:a.public.clone(),role:a.role,mailbox:a.mailbox.clone()};
    let (mut ws,_) = connect_async(format!("{host}/v1/signin-google")).await.unwrap();
    ws.send(Message::text(serde_json::to_string(&req).unwrap())).await.unwrap();
    assert_eq!(serde_json::from_str::<SignInStep>(&text(&mut ws).await).unwrap(),SignInStep::Failed{reason:SignInFailure::GoogleUnavailable});
    task.abort();

    let relay = state(Flow::new(config).unwrap());
    let (host,task) = run(relay.clone()).await;
    let (mut probe,_) = connect_async(format!("{host}/v1/google/capability")).await.unwrap();
    assert_eq!(text(&mut probe).await,r#"{"available":true}"#);
    let (mut ws,_) = connect_async(format!("{host}/v1/signin-google")).await.unwrap();
    ws.send(Message::text(serde_json::to_string(&req).unwrap())).await.unwrap();
    let SignInStep::Code{code,seconds} = serde_json::from_str(&text(&mut ws).await).unwrap() else { panic!() };
    assert_eq!(seconds,flow::LIFETIME.as_secs());
    assert!(flow::valid(&code));
    let Some(Session{stage:Stage::Offer(Target::Login(sender)),..}) = relay.google_flow.take(&code,Purpose::Login) else { panic!() };
    let account = relay.store.lock().unwrap().google_account("test-sub");
    sender.send(account).unwrap(); // browser end-to-end proof is covered above
    let SignInStep::Done{partner} = serde_json::from_str(&text(&mut ws).await).unwrap() else { panic!() };
    let other = Auth::sign(&random(),&random(),Role::Phone,a.mailbox.clone(),false);
    let mut db = relay.store.lock().unwrap();
    assert_eq!(db.device(&a).unwrap(),Some(Some(account)));
    assert!(db.enroll(&Enrollment{token:partner,public:other.public.clone(),role:other.role,mailbox:other.mailbox.clone()}).unwrap());
    assert_eq!(db.device(&other).unwrap(),Some(Some(account)));
    drop(db);
    task.abort();
}

mod availability;
