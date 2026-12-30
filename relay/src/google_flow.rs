//! Bounded, one-use links between a requesting WebSocket and a browser proof.
//! A browser cannot enroll a device itself, and proof never survives socket loss.
use crate::{db::Account, google::{Proof, Provider}, relay};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};

pub const LIFETIME: Duration = Duration::from_secs(300);
const LOGIN_SESSIONS: usize = 24;
const DELETE_SESSIONS: usize = 8;
pub const LOGIN_CALLBACK: &str = "https://relay.lumen.rrmtools.uk/v1/google/callback";
pub const DELETE_CALLBACK: &str = "https://relay.lumen.rrmtools.uk/v1/google/delete/callback";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose { Login, Delete }

pub enum Target {
    Login(oneshot::Sender<Account>),
    Delete(u64),
}
impl Target {
    pub fn purpose(&self) -> Purpose {
        match self { Self::Login(_) => Purpose::Login, Self::Delete(_) => Purpose::Delete }
    }
    fn alive(&self) -> bool {
        match self { Self::Login(sender) => !sender.is_closed(), Self::Delete(_) => true }
    }
}
pub enum Stage {
    Offer(Target),
    Pending { target: Target, proof: Proof },
    Verified { target: Target, owner: Account, csrf: String },
}
impl Stage {
    fn target(&self) -> &Target {
        match self {
            Self::Offer(target) | Self::Pending { target, .. } | Self::Verified { target, .. } => target,
        }
    }
}
pub struct Reservation {
    purpose: Purpose,
    _permit: OwnedSemaphorePermit,
}
pub struct Session {
    pub expires: Instant,
    pub stage: Stage,
    pub reservation: Reservation,
}
impl Session {
    fn alive(&self) -> bool { self.expires > Instant::now() && self.stage.target().alive() }
}

pub struct Flow {
    login: Option<Provider>,
    delete: Option<Provider>,
    sessions: Mutex<HashMap<String, Session>>,
    login_slots: Arc<Semaphore>,
    delete_slots: Arc<Semaphore>,
}
impl Flow {
    /// An invalid optional sign-in config never stops the existing relay.
    /// Keep a valid dedicated deletion provider available where possible, but
    /// don't accept the same OAuth client for the two different purposes.
    pub fn configured(get: impl Fn(&str) -> Option<String>) -> Self {
        match Self::new(&get) {
            Ok(flow) => flow,
            Err(error) => {
                eprintln!("Google enrollment disabled: {error}");
                let login_id = get("LUMEN_GOOGLE_CLIENT_ID");
                let delete_id = get("LUMEN_DELETE_GOOGLE_CLIENT_ID");
                if delete_id.is_some() && delete_id != login_id {
                    if let Ok(flow) = Self::new(|key| key.starts_with("LUMEN_DELETE_GOOGLE_").then(|| get(key)).flatten()) {
                        return flow;
                    }
                }
                Self::new(|_| None).expect("disabled configuration")
            }
        }
    }

    pub fn new(get: impl Fn(&str) -> Option<String>) -> Result<Self, &'static str> {
        let login = Provider::new(&get, "LUMEN_GOOGLE", LOGIN_CALLBACK)?;
        let delete = Provider::new(&get, "LUMEN_DELETE_GOOGLE", DELETE_CALLBACK)?;
        if login.as_ref().zip(delete.as_ref()).is_some_and(|(a,b)| a.id() == b.id()) {
            return Err("Google login and deletion require distinct OAuth clients");
        }
        let enabled = match get("LUMEN_GOOGLE_SIGN_IN_POLICY").as_deref() {
            None => false,
            Some("one-pair-shared-quota-no-age-proof") => true,
            _ => return Err("Unrecognized Google enrollment policy"),
        };
        // Refuse to enable new enrollment without a separate deletion path.
        if enabled && (login.is_none() || delete.is_none()) {
            return Err("Google sign-in requires both dedicated OAuth clients");
        }
        Ok(Self { login: if enabled { login } else { None }, delete, sessions: Mutex::default(),
            login_slots: Arc::new(Semaphore::new(LOGIN_SESSIONS)),
            delete_slots: Arc::new(Semaphore::new(DELETE_SESSIONS)),
        })
    }

    #[cfg(test)]
    pub(crate) fn test_endpoints(&mut self, host: &str, now: u64) {
        for p in [&mut self.login,&mut self.delete].into_iter().flatten() {
            p.set_test_endpoints(format!("{host}/token"),format!("{host}/keys"),now);
        }
    }

    pub fn provider(&self, purpose: Purpose) -> Option<&Provider> {
        match purpose { Purpose::Login => self.login.as_ref(), Purpose::Delete => self.delete.as_ref() }
    }

    pub fn available(&self) -> bool { self.login.is_some() && self.delete.is_some() }
    pub fn purge(&self) { self.sessions.lock().unwrap().retain(|_, session| session.alive()); }

    /// Reserve capacity for the entire browser proof, including while its
    /// session is temporarily outside the map during a provider exchange.
    pub fn reserve(&self, purpose: Purpose) -> Option<Reservation> {
        self.purge();
        let slots = match purpose { Purpose::Login => &self.login_slots, Purpose::Delete => &self.delete_slots };
        let permit = slots.clone().try_acquire_owned().ok()?;
        Some(Reservation { purpose, _permit: permit })
    }

    pub fn create(&self, stage: Stage, expires: Instant) -> Option<String> {
        let reservation = self.reserve(stage.target().purpose())?;
        self.insert(Session { expires, stage, reservation })
    }

    pub fn insert(&self, session: Session) -> Option<String> {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, session| session.alive());
        if !session.alive() || session.reservation.purpose != session.stage.target().purpose() { return None; }
        let id = random();
        if sessions.contains_key(&id) { return None; }
        sessions.insert(id.clone(), session);
        Some(id)
    }

    pub fn take(&self, id: &str, purpose: Purpose) -> Option<Session> {
        let mut sessions = self.sessions.lock().unwrap();
        // Do not let a different route consume a valid same-cookie session.
        if sessions.get(id)?.stage.target().purpose() != purpose { return None; }
        sessions.remove(id).filter(Session::alive)
    }

    pub fn inspect<R>(&self, id: &str, purpose: Purpose, f: impl FnOnce(&Stage) -> Option<R>) -> Option<R> {
        let sessions = self.sessions.lock().unwrap();
        let s = sessions.get(id)?;
        if !s.alive() || s.stage.target().purpose() != purpose { return None; }
        f(&s.stage)
    }

    pub fn offer(&self) -> Option<(String, oneshot::Receiver<Account>)> {
        if !self.available() { return None; }
        let (sender, receiver) = oneshot::channel();
        let id = self.create(Stage::Offer(Target::Login(sender)), Instant::now() + LIFETIME)?;
        Some((id, receiver))
    }
}
pub fn random() -> String { lumen_link::to_hex(&relay::random()) }
pub fn valid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config(key: &str) -> Option<String> {
        match key {
            "LUMEN_GOOGLE_CLIENT_ID" => Some("login.apps.googleusercontent.com".into()),
            "LUMEN_DELETE_GOOGLE_CLIENT_ID" => Some("delete.apps.googleusercontent.com".into()),
            "LUMEN_GOOGLE_CLIENT_SECRET" | "LUMEN_DELETE_GOOGLE_CLIENT_SECRET" => Some("synthetic-secret-1234".into()),
            "LUMEN_GOOGLE_SIGN_IN_POLICY" => Some("one-pair-shared-quota-no-age-proof".into()),
            _ => None,
        }
    }
    #[test]
    fn disabled_by_default_and_requires_distinct_delete_client_and_explicit_policy() {
        assert!(!Flow::new(|_| None).unwrap().available());
        assert!(!Flow::new(|key| if key.ends_with("POLICY") { None } else { config(key) }).unwrap().available());
        assert!(Flow::new(|key| if key.starts_with("LUMEN_DELETE") { None } else { config(key) }).is_err());
        assert!(Flow::new(|key| if key == "LUMEN_DELETE_GOOGLE_CLIENT_ID" { config("LUMEN_GOOGLE_CLIENT_ID") } else { config(key) }).is_err());
        assert!(Flow::new(config).unwrap().available());
        let fallback = Flow::configured(|key| if key == "LUMEN_GOOGLE_CLIENT_SECRET" { Some("bad".into()) } else { config(key) });
        assert!(!fallback.available());
        assert!(fallback.provider(Purpose::Delete).is_some());
        let same = Flow::configured(|key| if key == "LUMEN_DELETE_GOOGLE_CLIENT_ID" { config("LUMEN_GOOGLE_CLIENT_ID") } else { config(key) });
        assert!(same.provider(Purpose::Delete).is_none());

    }
    #[test]
    fn offer_is_one_use_purpose_bound_and_dies_with_socket() {
        let f = Flow::new(config).unwrap();
        let (code, receiver) = f.offer().unwrap();
        assert!(valid(&code));
        assert!(f.take(&code, Purpose::Delete).is_none());
        let Some(Session { stage: Stage::Offer(Target::Login(sender)), .. }) = f.take(&code, Purpose::Login) else { panic!() };
        assert!(f.take(&code, Purpose::Login).is_none());
        drop(receiver);
        assert!(f.create(Stage::Offer(Target::Login(sender)), Instant::now()+LIFETIME).is_none());
    }
    #[test]
    fn expiry_and_capacity_are_enforced() {
        let f = Flow::new(config).unwrap();
        assert!(f.create(Stage::Offer(Target::Delete(0)), Instant::now()).is_none());
        let mut receivers = Vec::new();
        for _ in 0..LOGIN_SESSIONS {
            let (_,receiver) = f.offer().unwrap();
            receivers.push(receiver);
        }
        assert!(f.offer().is_none());
        let mut deletion_ids = Vec::new();
        for _ in 0..DELETE_SESSIONS {
            deletion_ids.push(f.create(Stage::Offer(Target::Delete(0)), Instant::now()+LIFETIME).unwrap());
        }
        assert!(f.create(Stage::Offer(Target::Delete(0)), Instant::now()+LIFETIME).is_none());
        // Taking a session for an in-flight OAuth exchange keeps its capacity
        // reserved and allows that same proof to be confirmed after exchange.
        let in_flight = f.take(&deletion_ids[0],Purpose::Delete).unwrap();
        assert!(f.create(Stage::Offer(Target::Delete(0)), Instant::now()+LIFETIME).is_none());
        assert!(f.insert(in_flight).is_some());
        drop(receivers);
        f.purge();
        assert!(f.offer().is_some());
    }
}
