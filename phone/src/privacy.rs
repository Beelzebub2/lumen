//! What of a phone notification goes to linked PCs. Nothing is sent for apps the person left out, for Lumen's
//! own and ongoing notifications (music players, running services), or when sending notifications is off.
//! Notifications the app or the person marked private, and ones that hold a one-time code, are sent as
//! "sensitive": without their title and text unless the person chose to send those too.

use lumen_link::{Action, Notification};

use crate::store::Settings;

/// A notification as Android posted it.
#[derive(Clone, Debug, Default)]
pub struct Posted {
    pub key: String,
    pub app: String,
    pub app_name: String,
    pub title: String,
    pub text: String,
    pub time: u64,
    /// Marked private or secret, for the lock screen.
    pub private: bool,
    pub silent: bool,
    /// Ongoing: a player, a call, a running service.
    pub ongoing: bool,
    pub actions: Vec<Action>,
}

/// Lumen's own package names, release and debug.
const OWN: [&str; 2] = ["dev.lumen.screencast", "dev.lumen.screencast.debug"];

/// Password managers and authenticators: what they show is a secret by nature.
const SECRET_KEEPERS: [&str; 16] = [
    "com.google.android.apps.authenticator2",
    "com.azure.authenticator",
    "com.authy.authy",
    "com.duosecurity.duomobile",
    "com.beemdevelopment.aegis",
    "org.fedorahosted.freeotp",
    "org.liberty.android.freeotpplus",
    "com.x8bit.bitwarden",
    "com.agilebits.onepassword",
    "com.lastpass.lpandroid",
    "com.dashlane",
    "keepass2android.keepass2android",
    "com.kunzisoft.keepass.free",
    "com.kunzisoft.keepass.libre",
    "proton.android.pass",
    "com.google.android.apps.walletnfcrel",
];

/// Words in an app's name or package that mark a bank or a payment app.
const MONEY_WORDS: [&str; 10] = ["bank", "banco", "banque", "banca", "bancaire", "paypal", "revolut", "monzo", "n26", "wallet"];

/// Whether an app's notifications start muted when it first posts one: banks, payment apps, password managers
/// and authenticators. The person can unmute them.
pub fn starts_muted(app: &str, label: &str) -> bool {
    if SECRET_KEEPERS.contains(&app) {
        return true;
    }
    let app = app.to_lowercase();
    let label = label.to_lowercase();
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_string).collect()
    };
    let package_words = words(&app);
    let label_words = words(&label);
    MONEY_WORDS.iter().any(|money| {
        package_words.iter().chain(label_words.iter()).any(|word| word == money || (money.len() >= 5 && word.starts_with(money)))
    }) || label.contains("authenticator") || label.contains("password")
}

/// Whether `app` is Lumen itself.
pub fn is_own(app: &str) -> bool {
    OWN.contains(&app)
}

pub fn shape(posted: Posted, settings: &Settings) -> Option<Notification> {
    if !settings.notifications || posted.ongoing || is_own(&posted.app) || !settings.sends_app(&posted.app, &posted.app_name) {
        return None;
    }
    if posted.title.trim().is_empty() && posted.text.trim().is_empty() {
        return None;
    }
    let sensitive = posted.private || holds_code(&posted.title) || holds_code(&posted.text);
    let hide = sensitive && !settings.notification_sensitive;
    Some(Notification {
        key: posted.key,
        app: posted.app,
        app_name: posted.app_name,
        title: if hide { String::new() } else { posted.title },
        text: if hide { String::new() } else { posted.text },
        time: posted.time,
        sensitive,
        silent: posted.silent,
        icon: None,
        // A reply typed on the PC would answer a message the PC never showed.
        actions: if hide { posted.actions.into_iter().filter(|action| !action.reply).collect() } else { posted.actions },
    })
}

/// Words that come with one-time codes, in the languages Lumen's people most likely use: whole words, and
/// beginnings of words.
const CODE_WORDS: [&str; 5] = ["code", "otp", "pin", "token", "2fa"];
const CODE_STARTS: [&str; 11] =
    ["verif", "passcode", "password", "login", "sign-in", "código", "codigo", "senha", "palavra-passe", "contraseña", "autentica"];

/// Whether the text reads like a one-time code: a code word and a group of 4 to 8 digits (maybe split by a
/// space or a dash, as in "123 456").
pub fn holds_code(text: &str) -> bool {
    let lower = text.to_lowercase();
    let worded = lower.contains("sign in")
        || lower
            .split(|c: char| !c.is_alphanumeric() && c != '-')
            .any(|token| CODE_WORDS.contains(&token) || CODE_STARTS.iter().any(|start| token.starts_with(start)));
    if !worded {
        return false;
    }
    let mut run = 0;
    let mut previous_digit = false;
    let mut chars = lower.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            run += 1;
            previous_digit = true;
        } else if previous_digit && (c == ' ' || c == '-') && chars.peek().is_some_and(|next| next.is_ascii_digit()) {
            previous_digit = false;
        } else {
            if (4..=8).contains(&run) {
                return true;
            }
            run = 0;
            previous_digit = false;
        }
    }
    (4..=8).contains(&run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banks_and_secret_keepers_start_muted() {
        assert!(starts_muted("com.x8bit.bitwarden", "Bitwarden"));
        assert!(starts_muted("com.google.android.apps.authenticator2", "Authenticator"));
        assert!(starts_muted("pt.cgd.caixadirecta", "Caixadirecta Banco"));
        assert!(starts_muted("com.example.money", "My Bank"));
        assert!(starts_muted("com.paypal.android.p2pmobile", "PayPal"));
        assert!(starts_muted("com.revolut.revolut", "Revolut"));
        assert!(starts_muted("de.number26.android", "N26"));
        assert!(starts_muted("com.example.vault", "Password Vault"));
        assert!(!starts_muted("com.whatsapp", "WhatsApp"));
        assert!(!starts_muted("com.google.android.gm", "Gmail"));
        assert!(!starts_muted("com.example.banksy", "Street Art"));
        assert!(!starts_muted("org.telegram.messenger", "Telegram"));
    }

    fn chat() -> Posted {
        Posted {
            key: "0|com.whatsapp|1".into(),
            app: "com.whatsapp".into(),
            app_name: "WhatsApp".into(),
            title: "Ana".into(),
            text: "Dinner at 8?".into(),
            time: 1,
            actions: vec![Action { id: "0".into(), title: "Reply".into(), reply: true }],
            ..Posted::default()
        }
    }

    #[test]
    fn ordinary_notifications_go_as_they_are() {
        let sent = shape(chat(), &Settings::default()).unwrap();
        assert_eq!((sent.title.as_str(), sent.text.as_str(), sent.sensitive), ("Ana", "Dinner at 8?", false));
        assert_eq!(sent.actions.len(), 1);
    }

    #[test]
    fn muted_apps_ongoing_and_lumen_itself_stay_on_the_phone() {
        let mut settings = Settings::default();
        settings.muted_apps.insert("com.whatsapp".into(), "WhatsApp".into());
        assert!(shape(chat(), &settings).is_none());
        let mut picked = Settings { only_picked_apps: true, ..Settings::default() };
        assert!(shape(chat(), &picked).is_none());
        picked.picked_apps.insert("com.whatsapp".into(), "WhatsApp".into());
        assert!(shape(chat(), &picked).is_some());
        assert!(shape(Posted { ongoing: true, ..chat() }, &Settings::default()).is_none());
        assert!(shape(Posted { app: "dev.lumen.screencast".into(), ..chat() }, &Settings::default()).is_none());
        let off = Settings { notifications: false, ..Settings::default() };
        assert!(shape(chat(), &off).is_none());
    }

    #[test]
    fn private_notifications_and_codes_lose_their_text_unless_allowed() {
        let private = shape(Posted { private: true, ..chat() }, &Settings::default()).unwrap();
        assert!(private.sensitive && private.title.is_empty() && private.text.is_empty());
        assert!(private.actions.is_empty(), "no reply to a message the PC can't show");
        let code = Posted { title: "Bank".into(), text: "Your verification code is 482 913".into(), ..chat() };
        assert!(shape(code.clone(), &Settings::default()).unwrap().text.is_empty());
        let allowed = Settings { notification_sensitive: true, ..Settings::default() };
        let sent = shape(code, &allowed).unwrap();
        assert!(sent.sensitive && sent.text.contains("482"));
    }

    #[test]
    fn codes_are_told_from_other_numbers() {
        assert!(holds_code("Use 7731 to sign in"));
        assert!(holds_code("O seu código é 123-456"));
        assert!(holds_code("G-482913 is your Google verification code"));
        assert!(!holds_code("Your order 12345678 has shipped"));
        assert!(!holds_code("Meeting at 10:30, code review after"));
        assert!(!holds_code("Code 12 broke"));
        assert!(!holds_code("Shipping update: parcel 55120 is on its way"));
    }
}
