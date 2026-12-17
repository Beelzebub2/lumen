//! Phone notifications as Windows notifications, with the phone's buttons and a reply box.
//!
//! Lumen is not a packaged app, so it registers its app id under the user's classes: Windows then shows its
//! name and icon on each notification and in Settings > System > Notifications. Buttons and dismissals reach
//! Lumen while it runs; that is enough, because the phone's notification is only worth acting on while the
//! link is up.

use std::sync::Arc;

use windows::core::{IInspectable, Interface, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
    ToastNotifier,
};

use crate::store;

/// Lumen's app id: the same as its data folder.
pub const APP_ID: &str = "dev.lumen.desktop";

/// What the person did with one of Lumen's notifications.
#[derive(Debug)]
pub enum ToastEvent {
    /// Clicked the notification itself.
    Open { phone: String, key: String },
    /// Pressed button `index` of the phone's buttons, with the typed reply for a reply button.
    Act { phone: String, key: String, index: usize, reply: Option<String> },
    /// Closed it on this PC.
    Dismissed { phone: String, key: String },
}

/// A notification as this PC shows it, once the privacy settings have been applied.
pub struct Shown<'a> {
    pub phone: &'a str,
    pub phone_name: &'a str,
    pub key: &'a str,
    pub app_name: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    /// A PNG of the app's icon on disk.
    pub icon: Option<&'a std::path::Path>,
    /// The phone's buttons: (title, takes typed text).
    pub actions: Vec<(&'a str, bool)>,
    pub sound: bool,
}

pub struct Toaster {
    notifier: ToastNotifier,
    events: Arc<dyn Fn(ToastEvent) + Send + Sync>,
}

impl Toaster {
    /// Registers Lumen's app id and gets ready to show notifications.
    pub fn new(events: Arc<dyn Fn(ToastEvent) + Send + Sync>) -> windows::core::Result<Toaster> {
        register();
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?;
        Ok(Toaster { notifier, events })
    }

    pub fn show(&self, shown: &Shown) -> windows::core::Result<()> {
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(toast_xml(shown)))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&HSTRING::from(tag(shown.key)))?;
        toast.SetGroup(&HSTRING::from(tag(shown.phone)))?;

        let (phone, key) = (shown.phone.to_string(), shown.key.to_string());
        let events = Arc::clone(&self.events);
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, args| {
            let Some(args) = args.as_ref().and_then(|args| args.cast::<ToastActivatedEventArgs>().ok()) else { return Ok(()) };
            let arguments = args.Arguments()?.to_string();
            let reply = args.UserInput().ok().and_then(|input| {
                let value = input.Lookup(&HSTRING::from("reply")).ok()?;
                value.cast::<IPropertyValue>().ok()?.GetString().ok().map(|text| text.to_string())
            });
            let event = match arguments.strip_prefix("act:").and_then(|index| index.parse::<usize>().ok()) {
                Some(index) => ToastEvent::Act { phone: phone.clone(), key: key.clone(), index, reply: reply.filter(|text| !text.trim().is_empty()) },
                None => ToastEvent::Open { phone: phone.clone(), key: key.clone() },
            };
            events(event);
            Ok(())
        }))?;
        let (phone, key) = (shown.phone.to_string(), shown.key.to_string());
        let events = Arc::clone(&self.events);
        toast.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |_, args| {
            if let Some(args) = args.as_ref() {
                if args.Reason()? == ToastDismissalReason::UserCanceled {
                    events(ToastEvent::Dismissed { phone: phone.clone(), key: key.clone() });
                }
            }
            Ok(())
        }))?;
        self.notifier.Show(&toast)
    }

    /// Takes a notification away, when the phone dismissed it.
    pub fn remove(&self, phone: &str, key: &str) {
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupedTagWithId(&HSTRING::from(tag(key)), &HSTRING::from(tag(phone)), &HSTRING::from(APP_ID));
        }
    }

    /// Takes every notification from one phone away, when it unlinks.
    pub fn remove_phone(&self, phone: &str) {
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.RemoveGroupWithId(&HSTRING::from(tag(phone)), &HSTRING::from(APP_ID));
        }
    }

    /// Takes all of Lumen's notifications away.
    pub fn clear(&self) {
        if let Ok(history) = ToastNotificationManager::History() {
            let _ = history.ClearWithId(&HSTRING::from(APP_ID));
        }
    }
}

/// Registers the app id with Lumen's name and icon, under the current user. Writing the same values again is
/// harmless, so it runs at every start and follows Lumen if it moves.
fn register() {
    let icon = store::data_dir().map(|dir| dir.join("lumen.png"));
    if let Some(icon) = &icon {
        if !icon.is_file() {
            if let Some(dir) = icon.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(icon, crate::ui::shell::BRAND_PNG);
        }
    }
    match windows_registry::CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{APP_ID}")) {
        Ok(key) => {
            let _ = key.set_string("DisplayName", "Lumen");
            if let Some(icon) = icon {
                let _ = key.set_string("IconUri", icon.to_string_lossy().as_ref());
            }
            let _ = key.set_string("IconBackgroundColor", "FF161512");
        }
        Err(error) => log::warn!("Could not register Lumen for notifications: {error}"),
    }
    unsafe {
        let _ = windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID));
    }
}

/// A short, stable name for a phone or a notification key: Windows limits tags and groups to 64 characters.
fn tag(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(text.as_bytes());
    hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            // XML 1.0 has no place for most control characters.
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => escaped.push(c),
        }
    }
    escaped
}

/// The notification's content, in Windows' toast schema.
fn toast_xml(shown: &Shown) -> String {
    let mut xml = String::from(r#"<toast launch="open"><visual><binding template="ToastGeneric">"#);
    xml += &format!("<text>{}</text>", escape(shown.title));
    if !shown.body.is_empty() {
        xml += &format!("<text>{}</text>", escape(shown.body));
    }
    xml += &format!(r#"<text placement="attribution">{} · {}</text>"#, escape(shown.app_name), escape(shown.phone_name));
    if let Some(icon) = shown.icon {
        xml += &format!(r#"<image placement="appLogoOverride" hint-crop="circle" src="{}"/>"#, escape(&icon.to_string_lossy()));
    }
    xml += "</binding></visual>";
    if !shown.actions.is_empty() {
        xml += "<actions>";
        // Windows shows one text box: the first reply button gets it.
        let reply = shown.actions.iter().position(|(_, reply)| *reply);
        if reply.is_some() {
            xml += r#"<input id="reply" type="text" placeHolderContent="Reply"/>"#;
        }
        for (index, (title, _)) in shown.actions.iter().enumerate().take(5) {
            let input = if Some(index) == reply { r#" hint-inputId="reply""# } else { "" };
            xml += &format!(r#"<action content="{}" arguments="act:{index}" activationType="foreground"{input}/>"#, escape(title));
        }
        xml += "</actions>";
    }
    if !shown.sound {
        xml += r#"<audio silent="true"/>"#;
    }
    xml += "</toast>";
    xml
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_is_escaped_and_buttons_numbered() {
        let shown = Shown {
            phone: "p",
            phone_name: "A7",
            key: "k",
            app_name: "Chat <beta>",
            title: "Ana & Rui",
            body: "\"hi\"\u{7}",
            icon: None,
            actions: vec![("Mark as read", false), ("Reply", true)],
            sound: false,
        };
        let xml = toast_xml(&shown);
        assert!(xml.contains("<text>Ana &amp; Rui</text><text>&quot;hi&quot;</text>"));
        assert!(xml.contains("Chat &lt;beta&gt; · A7"));
        assert!(xml.contains(r#"<action content="Mark as read" arguments="act:0" activationType="foreground"/>"#));
        assert!(xml.contains(r#"arguments="act:1" activationType="foreground" hint-inputId="reply""#));
        assert!(xml.contains(r#"<audio silent="true"/>"#));
        let doc = XmlDocument::new().unwrap();
        doc.LoadXml(&HSTRING::from(xml)).expect("valid toast XML");
    }

    #[test]
    fn tags_are_short_and_stable() {
        assert_eq!(tag("0|com.whatsapp|1|null|10123").len(), 16);
        assert_eq!(tag("a"), tag("a"));
        assert_ne!(tag("a"), tag("b"));
    }
}
