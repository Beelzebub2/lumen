//! What the screens show of looking for a newer PhoneDeskSync and installing it: at the top of the About page, and on the home
//! screen once there is one. How it moves is in [`lumen_kit::ui::update`].

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Align, Align2, Galley, Id, Painter, Rect, Sense, Ui};
use lumen_kit::ui::form::{self, Card, Page};
use lumen_kit::ui::update::{percentage, Flow, Stage, State};
use lumen_kit::ui::widgets::{self, Kind};
use lumen_kit::ui::{ago, theme};

use super::{light, tall, Action, Check, Update, View, GAP};

/// How tall the buttons are.
const TALL: f32 = 48.0;

/// How looking for a newer version goes, and the one there is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct News {
    check: Check,
    update: Option<Update>,
}

impl State for News {
    fn stage(&self) -> Stage {
        match (&self.update, self.check) {
            (Some(Update::Available { .. }), _) => Stage::Ready,
            (Some(Update::Downloading { percent, .. }), _) => Stage::Getting(*percent as f32 / 100.0),
            (Some(Update::Installing { .. }), _) => Stage::Installing,
            (Some(Update::Failed { .. }), _) | (None, Check::Failed) => Stage::Failed,
            (None, Check::Checking) => Stage::Looking,
            (None, Check::Current(_)) => Stage::Current,
            (None, Check::NotYet | Check::Never) => Stage::Rest,
        }
    }
}

impl News {
    pub fn of(view: &View) -> News {
        News { check: view.check, update: view.update.clone() }
    }

    /// What there is to say, in a few words and a sentence. A download has its percent for a sentence.
    fn says(&self, now_ms: u64) -> (String, String) {
        if cfg!(feature = "play-distribution") {
            return ("Google Play updates".into(), "Manage app updates in the Play Store.".into());
        }
        let (title, detail) = match (&self.update, self.check) {
            (Some(Update::Available { version }), _) => return (format!("PhoneDeskSync {version} is ready"), "It downloads from GitHub, then Android installs it.".into()),
            (Some(Update::Downloading { version, .. }), _) => return (format!("Downloading PhoneDeskSync {version}"), String::new()),
            (Some(Update::Installing { version }), _) => {
                return (format!("Installing PhoneDeskSync {version}"), "Android may ask you to confirm. PhoneDeskSync closes when it is done.".into());
            }
            (Some(Update::Failed { version, message }), _) => return (format!("PhoneDeskSync {version} wasn't installed"), message.clone()),
            (None, Check::Current(at)) => return ("PhoneDeskSync is up to date".into(), format!("Checked {}.", ago(now_ms, at))),
            (None, Check::NotYet) => ("New versions", "PhoneDeskSync looks for one when it opens."),
            (None, Check::Checking) => ("Checking for updates…", "Asking GitHub for the latest version."),
            (None, Check::Failed) => ("Couldn't check for updates", "Check the connection, or try again later."),
            (None, Check::Never) => ("This is a test build", "It doesn't update itself."),
        };
        (title.into(), detail.into())
    }

    /// The button for what can be done about it.
    fn button(&self) -> Option<(&'static str, Kind, Action)> {
        if cfg!(feature = "play-distribution") { return None; }
        match (&self.update, self.check) {
            (Some(Update::Failed { .. }), _) => Some(("Try again", Kind::Ghost, Action::Update)),
            (Some(_), _) => Some(("Update", Kind::Primary, Action::Update)),
            (None, Check::Never) => None,
            (None, Check::Current(_)) => Some(("Check again", Kind::Ghost, Action::CheckForUpdates)),
            (None, Check::Failed) => Some(("Try again", Kind::Ghost, Action::CheckForUpdates)),
            (None, _) => Some(("Check for updates", Kind::Ghost, Action::CheckForUpdates)),
        }
    }
}

/// How large the words are, and how they stand.
struct Type {
    title: f32,
    detail: f32,
    width: f32,
    align: Align,
}

impl Type {
    fn lay(&self, painter: &Painter, news: &News, percent: u8, now_ms: u64) -> Arc<Galley> {
        let (title, detail) = news.says(now_ms);
        let mut job = LayoutJob { halign: self.align, ..LayoutJob::default() };
        job.wrap.max_width = self.width;
        job.append(&title, 0.0, TextFormat { line_height: Some(self.title * 1.4), ..TextFormat::simple(theme::semibold(self.title), theme::TEXT) });
        job.append("\n", 0.0, TextFormat::simple(theme::regular(self.detail), theme::MUTED));
        let format = TextFormat { line_height: Some(self.detail * 1.35), ..TextFormat::simple(theme::regular(self.detail), theme::MUTED) };
        if let Some(Update::Downloading { .. }) = news.update {
            percentage(painter, &mut job, percent, &format);
        } else {
            job.append(&detail, 0.0, format);
        }
        painter.layout_job(job)
    }
}

/// Has screen readers say how it goes; a download's percent only when they are asked to read it.
fn tell(ui: &mut Ui, flow: &Flow<News>, id: &str, rect: Rect, now_ms: u64) {
    let (title, detail) = flow.shown().says(now_ms);
    flow.tell(ui, Id::unique((id, "news")), rect, format!("{title}. {detail}").trim());
}

/// The top of the About page: PhoneDeskSync's icon with the light around it, its version, and how looking for a newer one goes.
pub fn hero(ui: &mut Ui, page: &Page, flow: &Flow<News>, now_ms: u64, action: &mut Option<Action>) {
    const MARK: f32 = 92.0;
    let top = ui.cursor().min.y;
    let middle = page.left + page.width / 2.0;
    let mark = Rect::from_center_size(pos2(middle, top + 66.0), vec2(MARK, MARK));
    widgets::glow(&light(ui, top), mark.center(), 190.0, theme::AMBER.gamma_multiply(0.18));
    flow.mark(ui, mark, theme::bg());
    let name = theme::headline(ui.painter(), "PhoneDeskSync", 32.0, theme::TEXT, page.width);
    ui.painter().galley(pos2(middle - name.size().x / 2.0, mark.max.y + 18.0), name, theme::TEXT);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    ui.painter().text(pos2(middle, mark.max.y + 59.0), Align2::CENTER_TOP, version, theme::regular(15.0), theme::MUTED);

    let look = Type { title: 17.5, detail: 14.5, width: page.width - 16.0, align: Align::Center };
    let painter = ui.painter().clone();
    let lay = |news: &News| look.lay(&painter, news, flow.percent(), now_ms);
    let words = pos2(middle, mark.max.y + 104.0);
    let height = flow.blend(|news| lay(news).size().y);
    flow.words(ui, words, |news| Some(lay(news)));
    tell(ui, flow, "about", Rect::from_min_size(pos2(page.left, words.y), vec2(page.width, height)), now_ms);
    let mut end = words.y + height + 32.0;
    if let Some((label, kind, does)) = flow.rested().button() {
        let look = tall(kind, TALL);
        // It keeps its room while it is gone, so nothing below it moves.
        let size = vec2(widgets::button_width(ui, label, &look).max(210.0).min(page.width), TALL);
        let button = Rect::from_min_size(pos2(middle - size.x / 2.0, words.y + height + 20.0), size);
        if flow.button(ui, Id::unique("about-update"), button, label, &look, true) {
            *action = Some(does);
        }
        end = button.max.y + 32.0;
    }
    ui.allocate_exact_size(vec2(ui.available_width(), end - top), Sense::hover());
}

/// On the home screen: a newer version to install, and how that goes.
pub fn card(ui: &mut Ui, page: &Page, flow: &Flow<News>, now_ms: u64, action: &mut Option<Action>) {
    form::reveal(ui, Id::unique("home-update"), flow.shown().update.is_some(), |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        const MARK: f32 = 46.0;
        let mut card = Card::begin(ui, page);
        let side = page.sizes.side;
        let left = side + MARK + 14.0;
        let look = Type { title: 16.0, detail: 13.5, width: page.width - left - side, align: Align::Min };
        let painter = ui.painter().clone();
        let lay = |news: &News| look.lay(&painter, news, flow.percent(), now_ms);
        // Before there was a newer version, there was no card, and nothing to say on it.
        let height = flow.blend(|news| lay(if news.update.is_none() { flow.shown() } else { news }).size().y);
        let text = height.max(MARK) + 32.0;
        // The button's room closes while there is nothing to press.
        let room = flow.blend(|news| if matches!(news.stage(), Stage::Getting(_) | Stage::Installing) { 0.0 } else { TALL + side - 4.0 });
        let row = card.row(ui, text + room);
        let middle = row.min.y + text / 2.0;
        flow.mark(ui, Rect::from_center_size(pos2(row.min.x + side + MARK / 2.0 - 2.0, middle), vec2(MARK, MARK)), theme::surface());
        let words = pos2(row.min.x + left, middle - height / 2.0);
        flow.words(ui, words, |news| news.update.is_some().then(|| lay(news)));
        tell(ui, flow, "home", Rect::from_min_size(words, vec2(look.width, height)), now_ms);
        if let Some((label, kind, does)) = flow.rested().button() {
            let button = Rect::from_min_size(pos2(row.min.x + side, row.min.y + text - 4.0), vec2(row.width() - 2.0 * side, TALL));
            let pressed = ui.scope(|ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(row));
                flow.button(ui, Id::unique("home-update-button"), button, label, &tall(kind, TALL), true)
            });
            if pressed.inner {
                *action = Some(does);
            }
        }
        card.end(ui);
        ui.add_space(GAP);
    });
}

#[cfg(all(test, feature = "play-distribution"))]
mod play_tests {
    use super::{Check, News, Update};

    #[test]
    fn play_offers_no_download_or_install_actions_even_with_existing_update_state() {
        for update in [None, Some(Update::Available { version: "2.0.0".into() })] {
            let item = News { update, check: Check::NotYet };
            assert!(item.button().is_none());
            assert_eq!(item.says(0).0, "Google Play updates");
        }
    }
}
