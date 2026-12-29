//! GitHub's device sign-in, run by the relay itself. It asks for no permission, so the token can only read what is
//! public about the account. The token is used once, to learn the account's number and age, and then dropped: it is
//! never stored, logged or sent to the app. The separate browser deletion proof may display the verified login in a
//! private confirmation page, but does not store it in the account database. Asking GitHub from here also means that a token made for some other app
//! can't be used to get in.
use crate::calendar;
use lumen_link::relay::SignInFailure;
use serde::{de::DeserializeOwned, Deserialize};
use std::time::Duration;

pub struct Github {
    client: reqwest::Client,
    id: String,
    web: String,
    api: String,
}
/// Separate OAuth app for destructive account deletion. The ordinary device
/// authorization app cannot create a deletion session.
pub struct WebAuth {
    github: Github,
    secret: String,
}
impl WebAuth {
    pub fn new(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let id = get("LUMEN_DELETE_GITHUB_CLIENT_ID");
        let secret = get("LUMEN_DELETE_GITHUB_CLIENT_SECRET");
        match (id, secret) {
            (None, None) => Ok(None),
            (Some(id), Some(secret)) if !id.trim().is_empty() && !secret.trim().is_empty() && get("LUMEN_GITHUB_CLIENT_ID").as_deref() != Some(id.as_str()) => {
                let github = Github::new(|key| if key == "LUMEN_GITHUB_CLIENT_ID" { Some(id.clone()) } else { get(key) })?
                    .ok_or("invalid deletion OAuth client")?;
                Ok(Some(Self { github, secret }))
            }
            _ => Err("deletion OAuth client ID and secret must both be configured".into()),
        }
    }
    pub fn authorization_url(&self, state: &str, challenge: &str) -> Result<reqwest::Url, SignInFailure> {
        let mut url = reqwest::Url::parse(&format!("{}/login/oauth/authorize", self.github.web))
            .map_err(|_| SignInFailure::GithubUnavailable)?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", self.github.id.as_str()), ("redirect_uri", crate::delete_account::CALLBACK),
            ("state", state), ("code_challenge", challenge), ("code_challenge_method", "S256"), ("scope", ""),
        ]);
        Ok(url)
    }
    pub async fn complete(&self, code: &str, verifier: &str, now: u64) -> Result<Person, SignInFailure> {
        #[derive(Deserialize)]
        struct Answer { access_token: Option<String> }
        let answer: Answer = self.github.post("/login/oauth/access_token", &[
            ("client_id", &self.github.id), ("client_secret", &self.secret), ("code", code),
            ("redirect_uri", crate::delete_account::CALLBACK), ("code_verifier", verifier),
        ]).await?;
        self.github.person(Token(answer.access_token.ok_or(SignInFailure::Denied)?), now).await
    }
}

#[derive(Deserialize)]
pub struct Code {
    device_code: String,
    pub user_code: String,
    pub expires_in: u64,
    pub interval: u64,
}
pub enum Poll {
    Waiting,
    /// Ask this many seconds less often.
    Slower(u64),
    Token(Token),
}
/// Kept out of `Debug` so that it can't end up in a log.
pub struct Token(String);
pub struct Person {
    pub number: u64,
    pub days: u64,
    pub login: Option<String>,
}

impl Github {
    /// None without a client ID: the server then only takes codes from its operator. The two addresses exist for
    /// tests, which run a pretend GitHub.
    pub fn new(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(id) = get("LUMEN_GITHUB_CLIENT_ID").filter(|id| !id.trim().is_empty()) else {
            return Ok(None);
        };
        let client = reqwest::Client::builder()
            .user_agent("lumen-relay")
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| error.to_string())?;
        let address = |name, default: &str| get(name).unwrap_or_else(|| default.into());
        Ok(Some(Self {
            client,
            id: id.trim().into(),
            web: address("LUMEN_GITHUB_WEB", "https://github.com"),
            api: address("LUMEN_GITHUB_API", "https://api.github.com"),
        }))
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, form: &[(&str, &str)]) -> Result<T, SignInFailure> {
        self.client
            .post(format!("{}{path}", self.web))
            .header("Accept", "application/json")
            .form(form)
            .send()
            .await
            .and_then(|answer| answer.error_for_status())
            .map_err(|_| SignInFailure::GithubUnavailable)?
            .json()
            .await
            .map_err(|_| SignInFailure::GithubUnavailable)
    }

    pub async fn code(&self) -> Result<Code, SignInFailure> {
        let code: Code = self.post("/login/device/code", &[("client_id", &self.id)]).await?;
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if code.user_code.is_empty() || code.user_code.len() > 16 || !code.user_code.chars().all(plain) {
            return Err(SignInFailure::GithubUnavailable);
        }
        Ok(code)
    }

    pub async fn poll(&self, code: &Code) -> Result<Poll, SignInFailure> {
        #[derive(Deserialize)]
        struct Answer {
            access_token: Option<String>,
            error: Option<String>,
        }
        let answer: Answer = self
            .post(
                "/login/oauth/access_token",
                &[
                    ("client_id", &self.id),
                    ("device_code", &code.device_code),
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ],
            )
            .await?;
        if let Some(token) = answer.access_token {
            return Ok(Poll::Token(Token(token)));
        }
        match answer.error.as_deref() {
            Some("authorization_pending") => Ok(Poll::Waiting),
            Some("slow_down") => Ok(Poll::Slower(5)),
            Some("expired_token") => Err(SignInFailure::Expired),
            Some("access_denied") => Err(SignInFailure::Denied),
            _ => Err(SignInFailure::GithubUnavailable),
        }
    }

    pub async fn person(&self, token: Token, now: u64) -> Result<Person, SignInFailure> {
        #[derive(Deserialize)]
        struct User {
            id: u64,
            created_at: String,
            login: Option<String>,
        }
        let user: User = self
            .client
            .get(format!("{}/user", self.api))
            .header("Accept", "application/vnd.github+json")
            .bearer_auth(token.0)
            .send()
            .await
            .and_then(|answer| answer.error_for_status())
            .map_err(|_| SignInFailure::GithubUnavailable)?
            .json()
            .await
            .map_err(|_| SignInFailure::GithubUnavailable)?;
        // An account whose age can't be read counts as brand new.
        Ok(Person { number: user.id, days: calendar::age_in_days(&user.created_at, now).unwrap_or(0),
            login: user.login.filter(|login| !login.is_empty() && login.len() <= 64 && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) })
    }
}
