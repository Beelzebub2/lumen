//! Remote Link for a phone: turning it on, on Lumen's server or another one, signing in for it, and turning it off. It
//! keeps the two linked while they are on different networks; `docs/remote-link.md` describes it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{vec2, Id, Rect, Role, Ui, WidgetInfo};

use lumen_link::relay::{Role as Side, GOOGLE_SIGN_IN_PAGE, SIGN_IN_PAGE};
use lumen_link::remote::{self, Device, GoogleAvailability, SignInProvider, OUR_SERVER};

use super::{parts, Request};
use crate::shared::Shared;
use crate::store::{SavedPhone, Settings, Store};
use crate::ui::form::Card;
use crate::ui::icons;
use crate::ui::theme;
use crate::ui::widgets;
use crate::UserEvent;

/// Turning on Remote Link for one phone.
#[derive(Default)]
struct Form {
    /// The person wants a server other than Lumen's.
    own: bool,
    url: String,
    token: String,
    setup: Arc<Mutex<Setup>>,
    task: Option<tokio::task::AbortHandle>,
}

#[derive(Clone, Default)]
enum Setup {
    #[default]
    Idle,
    Starting,
    /// Waits for the person to type this code on GitHub's page.
    Code(SignInProvider, String),
    Failed(&'static str),
}

impl Drop for Form {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub struct Away {
    shared: Arc<Shared>,
    /// By the phone's ID.
    forms: HashMap<String, Form>,
    google: Arc<Mutex<GoogleAvailability>>,
}

impl Away {
    pub fn new(shared: Arc<Shared>) -> Away {
        Away { shared, forms: HashMap::new(), google: Default::default() }
    }

    /// Ends what was started for phones that are forgotten, or have a server now.
    pub fn keep(&mut self, settings: &Settings) {
        self.forms.retain(|id, _| settings.phones.get(id).is_some_and(|phone| phone.relay.is_none()));
    }

    /// The rows of one phone. `enabled` while the phone may link at all.
    pub fn options(&mut self, ui: &mut Ui, card: &mut Card, id: &str, saved: &SavedPhone, enabled: bool, requests: &mut Vec<Request>) {
        let control = format!("remote-{id}");
        if let Some(device) = &saved.relay {
            let detail = format!("Away from home, this phone links through {}.", device.place());
            if let Some(on) = card.icon(&icons::GLOBE, false).switch(ui, &control, "Remote Link", &detail, device.enabled, enabled) {
                self.shared.store.update(|settings| {
                    if let Some(device) = settings.phones.get_mut(id).and_then(|phone| phone.relay.as_mut()) {
                        device.enabled = on;
                    }
                });
                requests.push(Request::Changed);
            }
            let detail = "Sign in again, or pick another server.";
            if card.icon(&icons::SHIELD, false).button(ui, &format!("{control}-change"), "Server", detail, "Change", enabled) {
                self.shared.store.update(|settings| {
                    if let Some(phone) = settings.phones.get_mut(id) {
                        phone.relay = None;
                    }
                });
                requests.push(Request::Changed);
            }
            return;
        }

        let form = self.forms.entry(id.to_owned()).or_default();
        let setup = form.setup.lock().unwrap().clone();
        if let Setup::Code(provider, code) = &setup {
            let waiting = match provider {
                SignInProvider::GitHub => {
                    let detail = "Sign in there and type this code. PhoneDeskSync asks GitHub for no permissions, and the server keeps neither your name nor your password.";
                    if card.icon(&icons::GLOBE, true).button(ui, &control, &format!("GitHub code: {code}"), detail, "Copy and open GitHub", true) {
                        ui.ctx().copy_text(code.clone());
                        if let Err(error) = crate::system::open_page(SIGN_IN_PAGE) {
                            log::info!("Could not open the sign-in page: {error}");
                        }
                    }
                    "Waiting for GitHub"
                }
                SignInProvider::Google => {
                    card.icon(&icons::GLOBE, true).labeled_text(ui, &format!("{control}-private-code"), "Google sign-in code", code);
                    #[cfg(windows)]
                    if card.button(ui, &format!("{control}-copy-local"), "Private code", "Copy only on this PC. If copying is unavailable, type the code instead.", "Copy locally", true) {
                        requests.push(Request::CopyGoogleCode(code.clone()));
                    }
                    if card.button(ui, &control, "Google sign-in", "Enter the code at the official page, sign in, then confirm this Remote Link pairing. Do not share the code. It expires within five minutes.", "Open Google sign-in", true) {
                        let _ = crate::system::open_page(GOOGLE_SIGN_IN_PAGE);
                    }
                    "Waiting for Google"
                }
            };
            let detail = "This goes on by itself once you are done there.";
            if card.icon(&icons::INFO, false).button(ui, &format!("{control}-cancel"), waiting, detail, "Cancel", true) {
                if let Some(task) = form.task.take() {
                    task.abort();
                }
                *form.setup.lock().unwrap() = Setup::Idle;
            }
            return;
        }
        let pending = matches!(setup, Setup::Starting);
        let detail = match setup {
            Setup::Starting => "One moment…",
            Setup::Failed(why) => why,
            _ if form.own => "Reach this phone away from home through a server of your choice.",
            _ => "Reach this phone away from home through PhoneDeskSync's server, encrypted between your devices. GitHub sign-in is available.",
        };
        let ready = enabled && !pending && (!form.own || !form.url.trim().is_empty());
        let start = card.icon(&icons::GLOBE, false).button(ui, &control, "Remote Link", detail, "Turn on", ready);
        let mut google = false;
        if !form.own {
            let availability = *self.google.lock().unwrap();
            if availability.can_offer(!form.own, saved.relay.is_none(), ready) {
                google = card.button(ui, &format!("{control}-google"), "Google sign-in",
                    "For a new Remote Link pairing. This does not link accounts or switch an existing account.", "Sign in with Google", ready);
            } else if card.button(ui, &format!("{control}-providers"), "Sign-in options", availability.detail(),
                "Check", ready && availability != GoogleAvailability::Checking) {
                *self.google.lock().unwrap() = GoogleAvailability::Checking;
                let (state, proxy) = (self.google.clone(), self.shared.proxy.clone());
                self.shared.runtime.spawn(async move {
                    *state.lock().unwrap() = GoogleAvailability::checked(remote::google_available().await);
                    let _ = proxy.send_event(UserEvent::Draw);
                });
            }
        }
        let detail = "Your own, or one a friend runs.";
        if let Some(own) = card.icon(&icons::SHIELD, false).switch(ui, &format!("{control}-own"), "Use another server", detail, form.own, enabled && !pending) {
            form.own = own;
            *form.setup.lock().unwrap() = Setup::Idle;
        }
        if form.own {
            let row = card.row(ui, 112.0);
            let fields = [(&mut form.url, "Server address (https://…)"), (&mut form.token, "Code from its owner, if you got one")];
            for (index, (value, hint)) in fields.into_iter().enumerate() {
                let field = Rect::from_min_size(row.min + vec2(14.0, 14.0 + index as f32 * 46.0), vec2(row.width() - 28.0, 38.0));
                let edit = egui::TextEdit::singleline(value)
                    .id(Id::unique((id, hint)))
                    .hint_text(hint)
                    .password(index == 1)
                    .interactive(!pending)
                    .font(theme::regular(14.0))
                    .char_limit(512)
                    .desired_width(field.width())
                    .frame(parts::frame());
                let response = ui.new_child(egui::UiBuilder::new().max_rect(field)).put(field, edit);
                // The hint disappears once something is typed, and is no name for a screen reader.
                response.widget_info(|| WidgetInfo::labeled(Role::TextInput, !pending, hint));
                widgets::focus_ring(ui, &response, field, 11);
            }
        }
        if start || google {
            self.start(ui, id, saved, if google { SignInProvider::Google } else { SignInProvider::GitHub });
        }
    }

    /// Signs this PC in to the server, or enrolls it with the code its owner gave.
    fn start(&mut self, ui: &Ui, id: &str, saved: &SavedPhone, provider: SignInProvider) {
        let Some(key) = lumen_link::link_key(&saved.key) else { return };
        let Some(form) = self.forms.get_mut(id) else { return };
        if provider == SignInProvider::Google && !self.google.lock().unwrap().can_offer(!form.own, saved.relay.is_none(), saved.link && self.shared.store.get().link) {
            return;
        }
        let (url, token) =
            if form.own { (form.url.trim().to_string(), std::mem::take(&mut form.token)) } else { (OUR_SERVER.to_string(), String::new()) };
        let (target, setup) = (id.to_owned(), form.setup.clone());
        let (store, links, proxy) = (self.shared.store.clone(), self.shared.links.clone(), self.shared.proxy.clone());
        *setup.lock().unwrap() = Setup::Starting;
        ui.ctx().request_repaint();
        let task = self.shared.runtime.spawn(async move {
            let draw = || drop(proxy.send_event(UserEvent::Draw));
            let result = if token.trim().is_empty() {
                let show = |code, _| {
                    *setup.lock().unwrap() = Setup::Code(provider, code);
                    draw();
                };
                let signed = match provider {
                    SignInProvider::GitHub => Device::sign_in(&url, Side::Pc, &key, show).await,
                    SignInProvider::Google => google_for_current_phone(&store, &target, &key, show).await,
                };
                signed.map(|(device, code)| (device, Some(code)))
            } else {
                Device::enroll(&url, &token, Side::Pc, &key).await.map(|device| (device, None))
            };
            match result {
                Ok((device, code)) => {
                    let server = device.server.clone();
                    let mut kept = false;
                    store.update(|settings| {
                        // Unless the phone was forgotten or saved again in the meantime.
                        let enabled = settings.link;
                        if let Some(phone) = settings.phones.get_mut(&target).filter(|phone| {
                            lumen_link::link_key(&phone.key) == Some(key)
                                && (provider == SignInProvider::GitHub || (enabled && phone.link && phone.relay.is_none()))
                        }) {
                            phone.relay = Some(device);
                            kept = true;
                        }
                    });
                    if let (true, Some(code)) = (kept, code) {
                        links.share_remote(&target, &server, code);
                    }
                    *setup.lock().unwrap() = Setup::Idle;
                }
                Err(error) => *setup.lock().unwrap() = Setup::Failed(error),
            }
            draw();
        });
        form.task = Some(task.abort_handle());
    }
}

fn google_pair_current(store: &Store, id: &str, key: &[u8; 32]) -> bool {
    let settings = store.get();
    settings.phones.get(id).is_some_and(|phone| remote::google_setup_current(
        key, lumen_link::link_key(&phone.key), settings.link && phone.link, phone.relay.is_some()))
}

/// The desktop store has no settings watch. Check only while a Google sign-in is pending.
async fn google_for_current_phone(
    store: &Store,
    id: &str,
    key: &[u8; 32],
    show: impl FnOnce(String, u64),
) -> Result<(Device, String), &'static str> {
    const CANCELLED: &str = "Remote Link setup was cancelled because the pairing or link settings changed.";
    let signin = Device::sign_in_google(Side::Pc, key, |code, seconds| { show(code, seconds); true });
    tokio::pin!(signin);
    let mut check = tokio::time::interval(Duration::from_millis(250));
    loop {
        if !google_pair_current(store, id, key) { return Err(CANCELLED); }
        tokio::select! {
            biased;
            _ = check.tick() => {}
            signed = &mut signin => {
                return if google_pair_current(store, id, key) { signed } else { Err(CANCELLED) };
            }
        }
    }
}
