//! What Lumen's widgets and its Quick Settings tile show: the PC, the screen sharing and the PC's sound in a few
//! words, made from what the app's own screens show.

use crate::ui::{Linked, Speaking, View};

/// Whether this phone can play a PC's sound. Widgets.java knows the numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sound {
    /// No PC can send it now, or the person turned it off.
    #[default]
    Away = 0,
    /// A tap starts it.
    Ready = 1,
    Playing = 2,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Glance {
    /// The screen is shared.
    pub live: bool,
    pub viewers: usize,
    /// A PC is linked, watching or playing.
    pub active: bool,
    /// The PC this is about, or Lumen while there is none.
    pub title: String,
    pub detail: String,
    /// What sharing the screen does, or how many watch. Short, for a widget of two cells.
    pub sharing: String,
    pub sound: Sound,
    /// The PC a tap plays or that plays, or why nothing can. As short.
    pub sound_detail: String,
}

impl Glance {
    pub fn of(view: &View) -> Glance {
        let (sound, sound_detail) = sound(view);
        Glance {
            live: view.sharing,
            viewers: view.viewers.len(),
            active: !view.linked.is_empty() || view.speaker.is_some() || !view.viewers.is_empty(),
            title: title(view),
            detail: detail(view),
            sharing: match view.viewers.len() {
                _ if !view.sharing => "On your PC".into(),
                0 => "Live".into(),
                viewers => format!("{viewers} watching"),
            },
            sound,
            sound_detail,
        }
    }
}

/// The PC whose sound a tap asks for: the first linked one that can send it.
pub fn player(view: &View) -> Option<&Linked> {
    view.linked.iter().find(|linked| linked.plays).filter(|_| view.settings.link && view.settings.speaker)
}

fn title(view: &View) -> String {
    if let Some(speaker) = &view.speaker {
        return speaker.name.clone();
    }
    match view.linked.as_slice() {
        [] => view.settings.pcs.iter().max_by_key(|pc| pc.last_seen_at.max(pc.added_at)).map_or("PhoneDeskSync".into(), |pc| pc.name.clone()),
        [pc] => pc.name.clone(),
        pcs => format!("{} PCs", pcs.len()),
    }
}

fn detail(view: &View) -> String {
    if view.sharing {
        return match view.viewers.as_slice() {
            [] if view.url.is_none() && !view.linked.iter().any(|pc| pc.away) => "Live · no Wi-Fi".into(),
            [] => "Live · waiting for a PC".into(),
            [name] => format!("Live · {name} is watching"),
            viewers => format!("Live · {} PCs are watching", viewers.len()),
        };
    }
    if let Some(problem) = &view.problem {
        return problem.clone();
    }
    if let Some(speaker) = &view.speaker {
        return speaker.speaking.describe(&speaker.name).trim_end_matches('.').to_string();
    }
    let settings = &view.settings;
    let text = match (view.linked.is_empty(), settings.pcs.is_empty()) {
        (false, _) => "Linked",
        (true, false) if !settings.link => "Link is off",
        _ if view.url.is_none() => "No Wi-Fi",
        (true, false) => "Not linked right now",
        (true, true) => "Show this phone on your PC",
    };
    text.into()
}

fn sound(view: &View) -> (Sound, String) {
    if let Some(speaker) = &view.speaker {
        let name = &speaker.name;
        return match speaker.speaking {
            Speaking::Playing => (Sound::Playing, name.clone()),
            Speaking::Held => (Sound::Playing, "Muted for now".into()),
            Speaking::Waiting => (Sound::Playing, format!("Waiting for {name}")),
            Speaking::NeedsTap => (Sound::Ready, "Tap to play".into()),
        };
    }
    if let Some(pc) = player(view) {
        return (Sound::Ready, pc.name.clone());
    }
    let why = match view.linked.first() {
        _ if !view.settings.link => "Link is off".into(),
        _ if !view.settings.speaker => "Off in PhoneDeskSync".into(),
        Some(pc) => format!("{} can't send its sound", pc.name),
        None => "No PC linked".into(),
    };
    (Sound::Away, why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::SavedPc;
    use crate::ui::Speaker;

    fn pc(name: &str, seen: u64) -> SavedPc {
        SavedPc { id: name.into(), name: name.into(), added_at: 1, last_seen_at: seen, ..SavedPc::default() }
    }

    fn linked(name: &str, plays: bool) -> Linked {
        Linked { id: name.into(), name: name.into(), plays, away: false, remote: false, screen: false, player: None }
    }

    fn at_home() -> View {
        let mut view = View { url: Some("http://192.168.1.42".into()), ..View::default() };
        view.settings.pcs = vec![pc("Laptop", 5), pc("Desk PC", 9)];
        view
    }

    fn says(view: &View) -> (String, String) {
        let glance = Glance::of(view);
        (glance.title, glance.detail)
    }

    #[test]
    fn names_the_pc_and_how_it_is() {
        let mut view = View { url: Some("http://192.168.1.42".into()), ..View::default() };
        assert_eq!(says(&view), ("PhoneDeskSync".into(), "Show this phone on your PC".into()));
        view = at_home();
        assert_eq!(says(&view), ("Desk PC".into(), "Not linked right now".into()), "the one seen last");
        assert!(!Glance::of(&view).active);
        view.url = None;
        assert_eq!(says(&view).1, "No Wi-Fi");
        view.settings.link = false;
        assert_eq!(says(&view).1, "Link is off");
        view = View { linked: vec![linked("Laptop", true)], ..at_home() };
        assert_eq!(says(&view), ("Laptop".into(), "Linked".into()));
        assert!(Glance::of(&view).active);
        view.linked.push(linked("Desk PC", true));
        assert_eq!(says(&view), ("2 PCs".into(), "Linked".into()));
        view.problem = Some("Could not start sharing".into());
        assert_eq!(says(&view).1, "Could not start sharing");
    }

    #[test]
    fn says_who_watches_while_live() {
        let mut view = View { sharing: true, ..at_home() };
        let says = |view: &View| {
            let glance = Glance::of(view);
            (glance.live, glance.viewers, glance.detail, glance.sharing)
        };
        assert_eq!(says(&view), (true, 0, "Live · waiting for a PC".into(), "Live".into()));
        view.viewers = vec!["Desk PC".into()];
        assert_eq!(says(&view), (true, 1, "Live · Desk PC is watching".into(), "1 watching".into()));
        view.viewers.push("192.168.1.7".into());
        assert_eq!(says(&view), (true, 2, "Live · 2 PCs are watching".into(), "2 watching".into()));
        view = View { sharing: true, url: None, ..at_home() };
        assert_eq!(says(&view), (true, 0, "Live · no Wi-Fi".into(), "Live".into()));
        // A PC linked through a server can watch all the same.
        view.linked = vec![Linked { away: true, ..linked("Desk PC", true) }];
        assert_eq!(says(&view).2, "Live · waiting for a PC");
        view.sharing = false;
        assert_eq!(Glance::of(&view).sharing, "On your PC");
    }

    #[test]
    fn offers_the_sound_of_a_pc_that_can_send_it() {
        let sound = |view: &View| {
            let glance = Glance::of(view);
            (glance.sound, glance.sound_detail)
        };
        let mut view = at_home();
        assert_eq!(sound(&view), (Sound::Away, "No PC linked".into()));
        view.linked = vec![linked("Laptop", false)];
        assert_eq!(sound(&view), (Sound::Away, "Laptop can't send its sound".into()));
        view.linked.push(linked("Desk PC", true));
        assert_eq!(sound(&view), (Sound::Ready, "Desk PC".into()));
        assert_eq!(player(&view).map(|pc| pc.id.as_str()), Some("Desk PC"));

        let speaker = |speaking| Some(Speaker { id: "Desk PC".into(), name: "Desk PC".into(), speaking });
        view.speaker = speaker(Speaking::Playing);
        assert_eq!(sound(&view), (Sound::Playing, "Desk PC".into()));
        assert_eq!(says(&view), ("Desk PC".into(), "This phone is its speaker".into()));
        view.speaker = speaker(Speaking::NeedsTap);
        assert_eq!(sound(&view), (Sound::Ready, "Tap to play".into()));

        view.speaker = None;
        view.settings.speaker = false;
        assert_eq!(sound(&view), (Sound::Away, "Off in PhoneDeskSync".into()));
        assert!(player(&view).is_none());
    }
}
