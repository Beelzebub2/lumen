//! Destructive requests use browser authorization-code OAuth with PKCE and a
//! dedicated client, not the phishing-prone device-code enrollment flow.
use super::{db::Account, github::WebAuth, relay, visitor, Shared};
use axum::{
    extract::{DefaultBodyLimit, Form, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, net::IpAddr, sync::{atomic::Ordering::SeqCst, Mutex}, time::{Duration, Instant}};

const ORIGIN: &str = "https://relay.lumen.rrmtools.uk";
pub const CALLBACK: &str = "https://relay.lumen.rrmtools.uk/v1/delete-account/callback";
const CONFIRM: &str = "/v1/delete-account/confirm";
const COOKIE: &str = "__Host-pds-delete";
const LIFETIME: Duration = Duration::from_secs(600);
const MAX_SESSIONS: usize = 64;

struct Session { expires: Instant, stage: Stage }
enum Stage {
    Pending { state: String, verifier: String },
    Verified { owner: Account, identity: String, csrf: String },
}
pub struct Flow { provider: Option<WebAuth>, sessions: Mutex<HashMap<String, Session>> }
impl Flow {
    pub fn new(provider: Option<WebAuth>) -> Self { Self { provider, sessions: Mutex::default() } }
    /// Remove expired proofs even when no further deletion requests arrive.
    pub fn purge_expired(&self) {
        self.sessions.lock().unwrap().retain(|_, session| session.expires > Instant::now());
    }
    fn insert(&self, id: String, stage: Stage) -> bool {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, session| session.expires > Instant::now());
        if sessions.len() >= MAX_SESSIONS { return false; }
        sessions.insert(id, Session { expires: Instant::now() + LIFETIME, stage }); true
    }
    fn take(&self, id: &str) -> Option<Stage> {
        self.sessions.lock().unwrap().remove(id).filter(|session| session.expires > Instant::now()).map(|session| session.stage)
    }
}
fn random() -> String { lumen_link::to_hex(&relay::random()) }
fn valid(value: &str) -> bool { value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) }
fn cookie(headers: &HeaderMap) -> Option<String> {
    let mut found = headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';')).filter_map(|part| part.trim().split_once('='))
        .filter(|(name, _)| *name == COOKIE).map(|(_, value)| value);
    let id = found.next()?;
    if found.next().is_some() || !valid(id) { return None; }
    Some(id.to_owned())
}
fn secured(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    response
}
fn page(status: StatusCode, heading: &str, body: &str) -> Response {
    secured((status, Html(format!("<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content='width=device-width, initial-scale=1'><meta name=color-scheme content=dark><meta name=theme-color content='#0e0e10'><title>PhoneDeskSync account deletion</title></head><body><main><h1>{heading}</h1>{body}<p><a href='https://phonedesksync.rrmtools.uk/delete-account/'>Back to PhoneDeskSync</a></p></main></body></html>"))).into_response())
}
fn error(status: StatusCode) -> Response { page(status, "Request not completed", "<p>No account deletion is confirmed. Please return to the official website and try again.</p>") }
fn set_cookie(mut response: Response, value: &str, seconds: u64) -> Response {
    response.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&format!("{COOKIE}={value}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age={seconds}")).expect("generated cookie"));
    response
}
fn ip(headers: &HeaderMap) -> IpAddr {
    headers.get("x-real-ip").and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(IpAddr::from([127, 0, 0, 1]))
}
fn same_origin(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    values.next().is_some_and(|origin| origin == ORIGIN) && values.next().is_none()
}
async fn secure_all(response: Response) -> Response { secured(response) }
pub fn routes() -> Router<Shared> {
    Router::new().route("/v1/delete-account/start", get(start))
        .route("/v1/delete-account/callback", get(callback))
        .route(CONFIRM, get(review).post(confirm))
        .layer(DefaultBodyLimit::max(1024))
        .layer(axum::middleware::map_response(secure_all))
}
async fn start(State(relay): State<Shared>, headers: HeaderMap) -> Response {
    let Some(provider) = &relay.deletion_flow.provider else { return error(StatusCode::SERVICE_UNAVAILABLE) };
    if !relay.deletion_attempts.allow(visitor(ip(&headers))) || !relay.deletion_global.allow(IpAddr::from([0, 0, 0, 0])) {
        return error(StatusCode::TOO_MANY_REQUESTS);
    }
    let (id, state, verifier) = (random(), random(), random());
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let Ok(url) = provider.authorization_url(&state, &challenge) else { return error(StatusCode::SERVICE_UNAVAILABLE) };
    if !relay.deletion_flow.insert(id.clone(), Stage::Pending { state, verifier }) { return error(StatusCode::SERVICE_UNAVAILABLE) }
    set_cookie(secured(Redirect::to(url.as_str()).into_response()), &id, LIFETIME.as_secs())
}
#[derive(Deserialize)]
struct Return { code: Option<String>, state: Option<String> }
async fn callback(State(relay): State<Shared>, headers: HeaderMap, Query(result): Query<Return>) -> Response {
    let Some(id) = cookie(&headers) else { return error(StatusCode::FORBIDDEN) };
    let Some(Stage::Pending { state, verifier }) = relay.deletion_flow.take(&id) else { return error(StatusCode::FORBIDDEN) };
    let Some(code) = result.code.filter(|code| !code.is_empty() && code.len() <= 256 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')) else { return error(StatusCode::FORBIDDEN) };
    if result.state.as_deref() != Some(state.as_str()) { return error(StatusCode::FORBIDDEN) }
    let Some(provider) = &relay.deletion_flow.provider else { return error(StatusCode::SERVICE_UNAVAILABLE) };
    let Ok(_permit) = relay.deletions.try_acquire() else { return error(StatusCode::SERVICE_UNAVAILABLE) };
    let Ok(owner) = provider.complete(&code, &verifier, relay::now()).await else { return error(StatusCode::FORBIDDEN) };
    let account = relay.store.lock().unwrap().account(owner.number);
    let identity = owner.login.unwrap_or_else(|| format!("GitHub account #{}", owner.number));
    // Rotate cookie after proof; neither OAuth code nor state appears on the
    // clean review page, and the fresh CSRF nonce is never in the URL.
    let verified = random();
    if !relay.deletion_flow.insert(verified.clone(), Stage::Verified { owner: account, identity, csrf: random() }) {
        return error(StatusCode::SERVICE_UNAVAILABLE);
    }
    set_cookie(secured(Redirect::to(CONFIRM).into_response()), &verified, LIFETIME.as_secs())
}
async fn review(State(relay): State<Shared>, headers: HeaderMap) -> Response {
    let Some(id) = cookie(&headers) else { return error(StatusCode::FORBIDDEN) };
    let sessions = relay.deletion_flow.sessions.lock().unwrap();
    let Some(Session { expires, stage: Stage::Verified { identity, csrf, .. }}) = sessions.get(&id) else { return error(StatusCode::FORBIDDEN) };
    if *expires <= Instant::now() { return error(StatusCode::FORBIDDEN) }
    // identity is constrained to provider-validated alphanumeric/hyphen, or
    // built locally from the numeric ID. csrf is fixed-format random hex.
    page(StatusCode::OK, "Confirm Remote Link account deletion", &format!("<p>Verified GitHub identity: <strong>{identity}</strong>.</p><p>Delete this account’s data from the official PhoneDeskSync relay and disconnect all Remote Link pairs? Local Wi-Fi pairs and files on your devices are unchanged. Only a month-specific pseudonymous quota marker and consumed allowance (capped at the limit) remain until the UTC monthly reset to prevent quota abuse; permanent abuse blocks and previously forgotten security tombstones may also remain as disclosed on the request page.</p><form method=post action='{CONFIRM}'><input type=hidden name=csrf value='{csrf}'><button type=submit name=decision value=delete>Delete Remote Link account</button> <button type=submit name=decision value=cancel>Cancel</button></form>"))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision { csrf: String, decision: String }
async fn confirm(State(relay): State<Shared>, headers: HeaderMap, Form(form): Form<Decision>) -> Response {
    if !same_origin(&headers) || !matches!(form.decision.as_str(), "delete" | "cancel") || !valid(&form.csrf) { return error(StatusCode::FORBIDDEN) }
    let Some(id) = cookie(&headers) else { return error(StatusCode::FORBIDDEN) };
    let Some(Stage::Verified { owner, csrf, .. }) = relay.deletion_flow.take(&id) else { return error(StatusCode::FORBIDDEN) };
    if form.csrf != csrf { return error(StatusCode::FORBIDDEN) }
    if form.decision == "cancel" {
        return set_cookie(page(StatusCode::OK, "Request cancelled", "<p>Your account data was not deleted.</p>"), "", 0);
    }
    let ok = erase(&relay, owner);
    let response = if ok { page(StatusCode::OK, "Account data deleted", "<p>The official Remote Link relay no longer holds this account’s enrolled devices, invitations or linked individual usage history. Only the month-specific consumed-quota marker remains until the UTC monthly reset to prevent quota abuse, along with the security exceptions described on the request page.</p>") }
        else { error(StatusCode::INTERNAL_SERVER_ERROR) };
    set_cookie(response, "", 0)
}

/// Erase a verified provider-separated owner through the same quota and revocation path.
pub(crate) fn erase(relay: &super::Relay, owner: Account) -> bool {
    erase_at_epoch(relay, owner, None)
}
pub(crate) fn erase_at_epoch(relay: &super::Relay, owner: Account, epoch: Option<u64>) -> bool {
    let result = {
        let mut store = relay.store.lock().unwrap();
        if epoch.is_some_and(|expected| relay.deletion_epoch.load(SeqCst) != expected) { return false; }
        let result = relay.usage.delete_account(&mut store, &owner, relay::now());
        if result.is_ok() {
            relay.deletion_epoch.fetch_add(1, SeqCst);
            relay.hub.close_owner(owner);
            relay.access.send_modify(|n| *n += 1);
        }
        result
    };
    result.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn random_sessions_require_unique_host_only_cookie_and_exact_origin() {
        let id = random();
        let mut headers = HeaderMap::new();
        assert_eq!(cookie(&headers), None);
        headers.insert(header::COOKIE, format!("{COOKIE}={id}").parse().unwrap());
        assert_eq!(cookie(&headers).as_deref(), Some(id.as_str()));
        headers.append(header::COOKIE, format!("{COOKIE}={id}").parse().unwrap());
        assert_eq!(cookie(&headers), None);
        assert!(!same_origin(&headers));
        headers.insert(header::ORIGIN, ORIGIN.parse().unwrap());
        assert!(same_origin(&headers));
        headers.append(header::ORIGIN, ORIGIN.parse().unwrap());
        assert!(!same_origin(&headers));
    }
    #[test]
    fn idle_housekeeping_removes_expired_identity_and_preserves_live_sessions() {
        let flow = Flow::new(None);
        let expired = random();
        let live = random();
        assert!(flow.insert(expired.clone(), Stage::Verified {
            owner: [1; 32], identity: "synthetic-expired".into(), csrf: random(),
        }));
        assert!(flow.insert(live.clone(), Stage::Pending { state: random(), verifier: random() }));
        flow.sessions.lock().unwrap().get_mut(&expired).unwrap().expires =
            Instant::now() - Duration::from_secs(1);
        flow.purge_expired();
        assert!(!flow.sessions.lock().unwrap().contains_key(&expired));
        assert!(matches!(flow.take(&live), Some(Stage::Pending { .. })));
    }
    #[test]
    fn session_is_single_use() {
        let flow = Flow::new(None);
        let id = random();
        assert!(flow.insert(id.clone(), Stage::Pending { state: random(), verifier: random() }));
        assert!(matches!(flow.take(&id), Some(Stage::Pending { .. })));
        assert!(flow.take(&id).is_none());
    }
}
