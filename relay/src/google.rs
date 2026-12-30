//! Server-side Google OpenID Connect. Only the authenticated, immutable sub
//! leaves this module; no email, profile, access token or refresh token is retained.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde::{de::DeserializeOwned, Deserialize};
use sha2::{Digest, Sha256};
use std::time::Duration;

const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const JWKS: &str = "https://www.googleapis.com/oauth2/v3/certs";
const BODY_MAX: usize = 64 * 1024;
const TOKEN_MAX: usize = 16 * 1024;

pub struct Provider {
    client: reqwest::Client,
    id: String,
    secret: String,
    callback: &'static str,
    #[cfg(test)] test_endpoints: Option<(String, String, u64)>,
}

pub struct Proof {
    pub state: String,
    pub verifier: String,
    pub nonce: String,
}
impl Proof {
    pub fn new() -> Self {
        let random = || B64.encode(lumen_link::relay::random());
        Self { state: random(), verifier: random(), nonce: random() }
    }
}

impl Provider {
    pub fn new(get: &impl Fn(&str) -> Option<String>, prefix: &str, callback: &'static str)
        -> Result<Option<Self>, &'static str> {
        let id = get(&format!("{prefix}_CLIENT_ID"));
        let secret = get(&format!("{prefix}_CLIENT_SECRET"));
        match (id, secret) {
            (None, None) => Ok(None),
            (Some(id), Some(secret)) if id.len() <= 256 && id.ends_with(".apps.googleusercontent.com")
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
                && (16..=256).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_graphic()) => {
                let client = reqwest::Client::builder().timeout(Duration::from_secs(10))
                    .redirect(reqwest::redirect::Policy::none()).no_proxy().build()
                    .map_err(|_| "Google HTTP client unavailable")?;
                Ok(Some(Self { client, id, secret, callback, #[cfg(test)] test_endpoints: None }))
            }
            _ => Err("Invalid Google OAuth client configuration"),
        }
    }

    pub fn id(&self) -> &str { &self.id }

    pub fn authorize(&self, proof: &Proof, deletion: bool) -> reqwest::Url {
        let mut url = reqwest::Url::parse(AUTH).expect("fixed authorization endpoint");
        let challenge = B64.encode(Sha256::digest(proof.verifier.as_bytes()));
        url.query_pairs_mut().extend_pairs([
            ("client_id", self.id.as_str()), ("redirect_uri", self.callback),
            ("response_type", "code"), ("scope", "openid"), ("access_type", "online"),
            ("prompt", if deletion { "consent select_account" } else { "select_account" }), ("include_granted_scopes", "false"), ("state", &proof.state), ("nonce", &proof.nonce),
            ("code_challenge", &challenge), ("code_challenge_method", "S256"),
        ]);
        url
    }

    #[cfg(test)]
    pub(crate) fn set_test_endpoints(&mut self, token: String, jwks: String, now: u64) {
        self.test_endpoints = Some((token,jwks,now));
    }

    pub async fn complete(&self, code: &str, proof: &Proof) -> Option<String> {
        #[cfg(test)]
        if let Some((token, jwks, now)) = &self.test_endpoints {
            return self.complete_at(code, proof, token, jwks, || *now).await;
        }
        self.complete_at(code, proof, TOKEN, JWKS, lumen_link::relay::now).await
    }

    async fn complete_at(&self, code: &str, proof: &Proof, token_endpoint: &str, jwks_endpoint: &str, clock: impl FnOnce() -> u64) -> Option<String> {
        // Never log provider errors, headers, response body or token-bearing URLs.
        #[derive(Deserialize)]
        struct Answer { id_token: String, error: Option<String>, scope: Option<String> }
        let answer: Answer = bounded(self.client.post(token_endpoint).form(&[
            ("grant_type", "authorization_code"), ("client_id", self.id.as_str()),
            ("client_secret", self.secret.as_str()), ("redirect_uri", self.callback),
            ("code", code), ("code_verifier", proof.verifier.as_str()),
        ]).send().await.ok()?).await?;
        if answer.error.is_some() || answer.scope.as_deref().is_some_and(|scope| scope != "openid") { return None; }
        let keys: Keys = bounded(self.client.get(jwks_endpoint).send().await.ok()?).await?;
        verify(&answer.id_token, &keys, &self.id, &proof.nonce, clock())
    }
}

async fn bounded<T: DeserializeOwned>(mut response: reqwest::Response) -> Option<T> {
    if !response.status().is_success() || response.content_length().is_some_and(|n| n > BODY_MAX as u64) {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > BODY_MAX - body.len() { return None; }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

#[derive(Deserialize)]
struct Header { alg: String, kid: String, crit: Option<Vec<String>>, b64: Option<bool> }
#[derive(Deserialize)]
struct Keys { keys: Vec<Key> }
#[derive(Deserialize)]
struct Key { kty: String, kid: String, alg: String, #[serde(rename="use")] usage: String, n: String, e: String }
#[derive(Deserialize)]
struct Claims {
    iss: String, aud: String, sub: String, nonce: String, exp: u64, iat: u64,
    azp: Option<String>,
    nbf: Option<u64>,
}

fn verify(token: &str, keys: &Keys, client: &str, nonce: &str, now: u64) -> Option<String> {
    if token.len() > TOKEN_MAX || keys.keys.len() > 32 { return None; }
    let (signed, sig) = token.rsplit_once('.')?;
    let (header, claims) = signed.split_once('.')?;
    let header: Header = serde_json::from_slice(&B64.decode(header).ok()?).ok()?;
    if header.alg != "RS256" || header.crit.is_some() || header.b64 == Some(false) || header.kid.is_empty() || header.kid.len() > 128 { return None; }
    let mut matches = keys.keys.iter().filter(|k| k.kid == header.kid);
    let key = matches.next()?;
    if matches.next().is_some() || key.kty != "RSA" || key.alg != "RS256" || key.usage != "sig" {
        return None;
    }
    let n = B64.decode(&key.n).ok()?;
    let e = B64.decode(&key.e).ok()?;
    if !(256..=1024).contains(&n.len()) || !(1..=8).contains(&e.len()) { return None; }
    let signature = B64.decode(sig).ok()?;
    RsaPublicKeyComponents { n: &n, e: &e }.verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature).ok()?;
    let claims: Claims = serde_json::from_slice(&B64.decode(claims).ok()?).ok()?;
    checked_claims(claims, client, nonce, now)
}

fn checked_claims(claims: Claims, client: &str, nonce: &str, now: u64) -> Option<String> {
    if !matches!(claims.iss.as_str(), "accounts.google.com" | "https://accounts.google.com")
        || claims.aud != client || claims.azp.as_ref().is_some_and(|azp| azp != client)
        || claims.nonce != nonce || claims.exp <= now
        || claims.iat > now.saturating_add(30) || now.saturating_sub(claims.iat) > 600
        || claims.exp <= claims.iat || claims.nbf.is_some_and(|nbf| nbf > now)
        || claims.sub.is_empty() || claims.sub.len() > 255 || !claims.sub.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some(claims.sub)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (String, Keys) {
        let v: serde_json::Value = serde_json::from_str(include_str!("google/signed-fixture.json")).unwrap();
        (v["id_token"].as_str().unwrap().into(), serde_json::from_value(v["keys"].clone()).unwrap())
    }
    #[test]
    fn verifies_real_rsa_signature_and_rejects_tampering() {
        let (token, mut keys) = fixture();
        let check = |token: &str, keys: &Keys| verify(token, keys, "fixture.apps.googleusercontent.com", "fixture-nonce", 1000);
        assert_eq!(check(&token, &keys).as_deref(), Some("synthetic-subject"));
        let (signed, sig) = token.rsplit_once('.').unwrap();
        let (header, _) = signed.split_once('.').unwrap();
        let altered = format!("{header}.{}.{sig}", B64.encode(br#"{"iss":"https://accounts.google.com","aud":"fixture.apps.googleusercontent.com","sub":"other","nonce":"fixture-nonce","exp":1100,"iat":950}"#));
        assert_eq!(check(&altered, &keys), None);
        assert_eq!(verify(&token, &keys, "other", "fixture-nonce", 1000), None);
        assert_eq!(verify(&token, &keys, "fixture.apps.googleusercontent.com", "replayed-nonce", 1000), None);
        assert_eq!(verify(&token, &keys, "fixture.apps.googleusercontent.com", "fixture-nonce", 1100), None);
        keys.keys[0].kid = "other".into();
        assert_eq!(check(&token, &keys), None);
    }
    #[tokio::test]
    async fn fake_provider_checks_code_exchange_and_returns_only_subject() {
        use axum::{routing::{get,post}, Form, Json, Router};
        use std::collections::HashMap;
        let fixture: serde_json::Value = serde_json::from_str(include_str!("google/signed-fixture.json")).unwrap();
        let token = fixture["id_token"].clone();
        let keys = fixture["keys"].clone();
        let app = Router::new().route("/token", post(move |Form(form): Form<HashMap<String,String>>| async move {
            assert_eq!(form["grant_type"],"authorization_code");
            assert_eq!(form["client_id"],"fixture.apps.googleusercontent.com");
            assert_eq!(form["client_secret"],"synthetic-secret-1234");
            assert_eq!(form["redirect_uri"],"https://example.test/callback");
            assert_eq!(form["code"],"fixture-code");
            assert_eq!(form["code_verifier"],"fixture-verifier");
            Json(serde_json::json!({"id_token":token,"access_token":"discard-me","refresh_token":"discard-me"}))
        })).route("/keys", get(move || async move { Json(keys) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener,app).await.unwrap() });
        let p = Provider::new(&|name| match name {
            "TEST_CLIENT_ID" => Some("fixture.apps.googleusercontent.com".into()),
            "TEST_CLIENT_SECRET" => Some("synthetic-secret-1234".into()),
            _ => None,
        }, "TEST", "https://example.test/callback").unwrap().unwrap();
        let proof = Proof { state:"fixture-state".into(), verifier:"fixture-verifier".into(), nonce:"fixture-nonce".into() };
        assert_eq!(p.complete_at("fixture-code",&proof,&format!("{host}/token"),&format!("{host}/keys"),||1000).await.as_deref(),Some("synthetic-subject"));
        task.abort();
    }
    #[tokio::test]
    async fn bounded_http_rejects_redirects_errors_and_large_bodies() {
        use axum::{routing::get, Router, response::Redirect};
        let app = Router::new()
            .route("/oversize",get(||async { "x".repeat(BODY_MAX+1) }))
            .route("/redirect",get(||async { Redirect::to("/good") }))
            .route("/good",get(||async { axum::Json(serde_json::json!({"ok":true})) }))
            .route("/error",get(||async { (axum::http::StatusCode::BAD_REQUEST,"private provider error") }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}",listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener,app).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        for path in ["/oversize","/redirect","/error"] {
            assert!(bounded::<serde_json::Value>(client.get(format!("{host}{path}")).send().await.unwrap()).await.is_none());
        }
        assert!(bounded::<serde_json::Value>(client.get(format!("{host}/good")).send().await.unwrap()).await.is_some());
        task.abort();
    }
    #[test]
    fn exact_claims_only() {
        let base = serde_json::json!({"iss":"https://accounts.google.com","aud":"client",
            "sub":"synthetic-subject","nonce":"nonce","exp":1100,"iat":950});
        let check = |value| checked_claims(serde_json::from_value(value).unwrap(), "client", "nonce", 1000);
        assert_eq!(check(base.clone()).as_deref(), Some("synthetic-subject"));
        for (field, bad) in [("iss",serde_json::json!("https://example.test")),("aud",serde_json::json!("other")),
            ("nonce",serde_json::json!("other")),("exp",serde_json::json!(1000)),("iat",serde_json::json!(1031)),
            ("azp",serde_json::json!("other")),("nbf",serde_json::json!(1001)),("sub",serde_json::json!(""))] {
            let mut value = base.clone(); value[field] = bad; assert_eq!(check(value), None, "{field}");
        }
    }
    #[test]
    fn authorization_uses_exact_scope_pkce_nonce_state_and_no_secret() {
        let p = Provider::new(&|name| match name {
            "TEST_CLIENT_ID" => Some("fixture.apps.googleusercontent.com".into()),
            "TEST_CLIENT_SECRET" => Some("synthetic-secret-1234".into()),
            _ => None,
        }, "TEST", "https://example.test/callback").unwrap().unwrap();
        let proof = Proof::new();
        let url = p.authorize(&proof, false);
        let pairs: std::collections::HashMap<_,_> = url.query_pairs().collect();
        assert_eq!(pairs["scope"], "openid");
        assert_eq!(pairs["state"], proof.state);
        assert_eq!(pairs["nonce"], proof.nonce);
        assert_eq!(pairs["code_challenge_method"], "S256");
        assert_eq!(pairs["code_challenge"], B64.encode(Sha256::digest(proof.verifier.as_bytes())));
        assert!(!url.as_str().contains(&proof.verifier));
        assert!(!url.as_str().contains("synthetic-secret"));
        let delete = p.authorize(&proof,true);
        assert!(delete.query_pairs().any(|(k,v)| k=="prompt" && v=="consent select_account"));
    }
}
