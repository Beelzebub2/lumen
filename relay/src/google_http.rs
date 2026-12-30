//! Browser flow fixed to the official HTTPS relay. Every response is private;
//! no login proof or result may be inferred from a browser URL.
use crate::{google::Proof, google_flow::{self as flow, Purpose, Reservation, Session, Stage, Target},
    visitor, Shared};
use axum::{
    extract::{DefaultBodyLimit, Form, Query, State, rejection::{FormRejection, QueryRejection}},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get, Router,
};
use serde::Deserialize;
use std::{net::IpAddr, sync::atomic::Ordering::SeqCst, time::Instant};

const ORIGIN: &str = "https://relay.lumen.rrmtools.uk";
const START: &str = "/v1/google/start";
const CALLBACK: &str = "/v1/google/callback";
const ERROR_PATH: &str = "/v1/google/error";
const CONFIRM: &str = "/v1/google/confirm";
const DELETE_START: &str = "/v1/google/delete/start";
const DELETE_CALLBACK: &str = "/v1/google/delete/callback";
const DELETE_CONFIRM: &str = "/v1/google/delete/confirm";
const LOGIN_COOKIE: &str = "__Host-pds-google-login";
const DELETE_COOKIE: &str = "__Host-pds-google-delete";

pub fn routes() -> Router<Shared> {
    Router::new()
        .route(START, get(start).post(begin))
        .route(CALLBACK, get(login_callback))
        .route(CONFIRM, get(login_review).post(login_confirm))
        .route(DELETE_START, get(delete_start))
        .route(DELETE_CALLBACK, get(delete_callback))
        .route(DELETE_CONFIRM, get(delete_review).post(delete_confirm))
        .route(ERROR_PATH, get(|| async { error(StatusCode::FORBIDDEN) }))
        .layer(DefaultBodyLimit::max(1024))
        .layer(axum::middleware::map_response(secure_all))
}
async fn secure_all(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    response
}
fn page(status: StatusCode, heading: &str, body: &str) -> Response {
    (status, Html(format!("<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content='width=device-width, initial-scale=1'><meta name=color-scheme content=dark><title>PhoneDeskSync Google authentication</title></head><body><main><h1>{heading}</h1>{body}</main></body></html>"))).into_response()
}
fn error(status: StatusCode) -> Response {
    page(status, "Request not completed", "<p>No new action was confirmed. Return to PhoneDeskSync or the official account deletion page and try again.</p>")
}
fn cookie_name(purpose: Purpose) -> &'static str {
    match purpose { Purpose::Login => LOGIN_COOKIE, Purpose::Delete => DELETE_COOKIE }
}
fn confirm_path(purpose: Purpose) -> &'static str {
    match purpose { Purpose::Login => CONFIRM, Purpose::Delete => DELETE_CONFIRM }
}
fn cookie(headers: &HeaderMap, purpose: Purpose) -> Option<String> {
    let mut found = None;
    for value in headers.get_all(header::COOKIE).iter() {
        for (name, id) in value.to_str().ok()?.split(';').filter_map(|part| part.trim().split_once('=')) {
            if name == cookie_name(purpose) {
                if found.is_some() || !flow::valid(id) { return None; }
                found = Some(id.to_owned());
            }
        }
    }
    found
}
fn set_cookie(mut response: Response, purpose: Purpose, id: &str, seconds: u64) -> Response {
    response.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&format!(
        "{}={id}; Secure; HttpOnly; SameSite=Lax; Path=/; Max-Age={seconds}", cookie_name(purpose)))
        .expect("generated cookie"));
    response
}
fn same_origin(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    values.next().is_some_and(|origin| origin == ORIGIN) && values.next().is_none()
}
fn ip(headers: &HeaderMap) -> IpAddr {
    headers.get("x-real-ip").and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(IpAddr::from([127,0,0,1]))
}
fn accepted(relay: &crate::Relay, headers: &HeaderMap, purpose: Purpose) -> bool {
    let (per_ip, global) = match purpose {
        Purpose::Login => (&relay.google_login_browser_attempts, &relay.google_login_browser_global),
        Purpose::Delete => (&relay.google_delete_browser_attempts, &relay.google_delete_browser_global),
    };
    per_ip.allow(visitor(ip(headers))) && global.allow(IpAddr::from([0,0,0,0]))
}
fn invalid_offer(relay: &crate::Relay, headers: &HeaderMap, status: StatusCode) -> Response {
    // Invalid probes get their own budget, never the capacity reserved for
    // valid offers or account erasure.
    if relay.google_invalid_browser_attempts.allow(visitor(ip(headers)))
        && relay.google_invalid_browser_global.allow(IpAddr::from([0,0,0,0])) {
        error(status)
    } else { error(StatusCode::TOO_MANY_REQUESTS) }
}
async fn start(State(relay): State<Shared>) -> Response {
    if !relay.google_flow.available() { return error(StatusCode::SERVICE_UNAVAILABLE); }
    page(StatusCode::OK, "Connect Remote Link using Google", &format!("<p>Only enter the code generated by your own PhoneDeskSync app for a locally paired device. Never enter a code sent by anyone else. This creates a separate Google-owned Remote Link enrollment; it does not migrate a GitHub account or grant access to Google files, email or contacts.</p><form method=post action='{START}'><label>Code from your app <input name=code type=password minlength=64 maxlength=64 autocomplete=off required></label><button type=submit>Continue to Google</button></form>"))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Paste { code: String }
async fn begin(State(relay): State<Shared>, headers: HeaderMap, form: Result<Form<Paste>, FormRejection>) -> Response {
    if !relay.google_flow.available() { return error(StatusCode::SERVICE_UNAVAILABLE); }
    if !same_origin(&headers) { return invalid_offer(&relay, &headers, StatusCode::FORBIDDEN); }
    let Ok(Form(form)) = form else { return invalid_offer(&relay, &headers, StatusCode::BAD_REQUEST); };
    if !flow::valid(&form.code) { return invalid_offer(&relay, &headers, StatusCode::FORBIDDEN); }
    let Some(Session { expires, stage: Stage::Offer(target), reservation }) = relay.google_flow.take(&form.code, Purpose::Login)
        else { return invalid_offer(&relay, &headers, StatusCode::FORBIDDEN); };
    if !accepted(&relay, &headers, Purpose::Login) { return error(StatusCode::TOO_MANY_REQUESTS); }
    pending(&relay, target, expires, reservation)
}
async fn delete_start(State(relay): State<Shared>, headers: HeaderMap) -> Response {
    if relay.google_flow.provider(Purpose::Delete).is_none() { return error(StatusCode::SERVICE_UNAVAILABLE); }
    // Requests denied because the deletion capacity is already occupied do
    // not consume its remaining hourly budget. Release on rate rejection.
    let Some(reservation) = relay.google_flow.reserve(Purpose::Delete) else { return error(StatusCode::SERVICE_UNAVAILABLE); };
    if !accepted(&relay, &headers, Purpose::Delete) { return error(StatusCode::TOO_MANY_REQUESTS); }
    pending(&relay, Target::Delete(relay.deletion_epoch.load(SeqCst)), Instant::now()+flow::LIFETIME, reservation)
}
fn pending(relay: &crate::Relay, target: Target, expires: Instant, reservation: Reservation) -> Response {
    let purpose = target.purpose();
    let Some(provider) = relay.google_flow.provider(purpose) else { return error(StatusCode::SERVICE_UNAVAILABLE); };
    let proof = Proof::new();
    let url = provider.authorize(&proof, purpose == Purpose::Delete);
    let stage = Stage::Pending { target, proof };
    let Some(id) = relay.google_flow.insert(Session { expires, stage, reservation })
        else { return error(StatusCode::SERVICE_UNAVAILABLE); };
    set_cookie(Redirect::to(url.as_str()).into_response(), purpose, &id, flow::LIFETIME.as_secs())
}
#[derive(Deserialize)]
struct Return { code: Option<String>, state: Option<String>, error: Option<String> }
type Callback = Result<Query<Return>, QueryRejection>;
async fn login_callback(State(relay): State<Shared>, headers: HeaderMap, result: Callback) -> Response {
    callback(relay, headers, result, Purpose::Login).await
}
async fn delete_callback(State(relay): State<Shared>, headers: HeaderMap, result: Callback) -> Response {
    callback(relay, headers, result, Purpose::Delete).await
}
async fn callback(relay: Shared, headers: HeaderMap, result: Callback, purpose: Purpose) -> Response {
    // All callback failures are generic, including parser rejections. Never
    // reflect the provider's error, authorization code, state or identity.
    let reject = || set_cookie(Redirect::to(ERROR_PATH).into_response(), purpose, "", 0);
    let Some(id) = cookie(&headers, purpose) else { return reject(); };
    let Some(Session { expires, stage: Stage::Pending { target, proof }, reservation }) = relay.google_flow.take(&id, purpose)
        else { return reject(); };
    let Ok(Query(result)) = result else { return reject(); };
    if result.error.is_some() || result.state.as_deref() != Some(&proof.state) { return reject(); }
    let Some(code) = result.code.filter(|c| !c.is_empty() && c.len() <= 2048 && c.bytes().all(|b| b.is_ascii_graphic()))
        else { return reject(); };
    let Some(provider) = relay.google_flow.provider(purpose) else { return reject(); };
    let proof_slots = match purpose {
        Purpose::Login => &relay.google_login_proofs,
        Purpose::Delete => &relay.google_delete_proofs,
    };
    let Ok(_permit) = proof_slots.try_acquire() else { return reject(); };
    let Some(sub) = provider.complete(&code, &proof).await else { return reject(); };
    let owner = relay.store.lock().unwrap().google_account(&sub);
    let Some(id) = relay.google_flow.insert(Session { expires, stage: Stage::Verified { target, owner, csrf: flow::random() }, reservation })
        else { return reject(); };
    set_cookie(Redirect::to(confirm_path(purpose)).into_response(), purpose, &id, flow::LIFETIME.as_secs())
}
async fn login_review(State(relay): State<Shared>, headers: HeaderMap) -> Response {
    review(&relay, &headers, Purpose::Login)
}
async fn delete_review(State(relay): State<Shared>, headers: HeaderMap) -> Response {
    review(&relay, &headers, Purpose::Delete)
}
fn review(relay: &crate::Relay, headers: &HeaderMap, purpose: Purpose) -> Response {
    let Some(id) = cookie(headers, purpose) else { return error(StatusCode::FORBIDDEN); };
    let Some(csrf) = relay.google_flow.inspect(&id, purpose, |stage| match stage {
        Stage::Verified { csrf, .. } => Some(csrf.clone()), _ => None,
    }) else { return error(StatusCode::FORBIDDEN); };
    let (heading, detail, action) = match purpose {
        Purpose::Login => ("Confirm Remote Link enrollment", "Google verified the account selected in this browser. Confirm only if the requesting PhoneDeskSync app and locally paired device are yours. This does not link or move a GitHub account.", "Connect my pair"),
        Purpose::Delete => ("Confirm Google-owned Remote Link account deletion", "Delete this Google-owned account’s relay records and disconnect all its Remote Link pairs? Local Wi-Fi pairs and files are unchanged. Only the month-specific consumed-quota marker and disclosed security exceptions remain. This does not delete your Google account or any separate GitHub-owned enrollment.", "Delete Remote Link account"),
    };
    page(StatusCode::OK, heading, &format!("<p>{detail}</p><form method=post action='{}'><input type=hidden name=csrf value='{csrf}'><button type=submit name=decision value=confirm>{action}</button> <button type=submit name=decision value=cancel>Cancel</button></form>", confirm_path(purpose)))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision { csrf: String, decision: String }
type DecisionForm = Result<Form<Decision>, FormRejection>;
async fn login_confirm(State(relay): State<Shared>, headers: HeaderMap, form: DecisionForm) -> Response {
    confirm(&relay, &headers, form, Purpose::Login)
}
async fn delete_confirm(State(relay): State<Shared>, headers: HeaderMap, form: DecisionForm) -> Response {
    confirm(&relay, &headers, form, Purpose::Delete)
}
fn confirm(relay: &crate::Relay, headers: &HeaderMap, form: DecisionForm, purpose: Purpose) -> Response {
    let reject = || error(StatusCode::FORBIDDEN);
    let Ok(Form(form)) = form else { return reject(); };
    if !same_origin(headers) || !flow::valid(&form.csrf) || !matches!(form.decision.as_str(), "confirm"|"cancel") { return reject(); }
    let Some(id) = cookie(headers, purpose) else { return reject(); };
    let Some(Session { stage: Stage::Verified { target, owner, csrf }, .. }) = relay.google_flow.take(&id, purpose)
        else { return reject(); };
    if csrf != form.csrf { return reject(); }
    let reply = if form.decision == "cancel" {
        page(StatusCode::OK, "Request cancelled", "<p>No action was confirmed.</p>")
    } else {
        match target {
            Target::Login(sender) => if sender.send(owner).is_ok() {
                page(StatusCode::OK, "Google verification approved", "<p>Return to your PhoneDeskSync app. It will report whether Remote Link enrollment succeeded.</p>")
            } else { reject() },
            Target::Delete(epoch) => if crate::delete_account::erase_at_epoch(relay, owner, Some(epoch)) {
                page(StatusCode::OK, "Account data deleted", "<p>Your Google-owned Remote Link account’s enrolled devices, invitations and linked usage history were removed, subject to the disclosed quota and security retention exceptions.</p>")
            } else { error(StatusCode::INTERNAL_SERVER_ERROR) },
        }
    };
    set_cookie(reply, purpose, "", 0)
}

#[cfg(test)]
mod tests;
