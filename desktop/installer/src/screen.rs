//! The setup's one window: what it is about to do, the progress while it works, and what it did. It follows the
//! setup's earlier web page: the same words, the same steps and the same timing.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::epaint::Shadow;
use egui::{pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Id, Mesh, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo};
use lumen_kit::ui::icons;
use lumen_kit::ui::pulse;
use lumen_kit::ui::shell::{self, TitleAction, TitleBar};
use lumen_kit::ui::theme::{self, *};
use lumen_kit::ui::widgets::{self, mix, Kind, Look};
use winit::window::Window;

use crate::setup::{self, Failure, Mode, Overview, Plan, Progress};

const TITLE: f32 = 42.0;
const FOOTER: f32 = 66.0;
/// How far the light behind the app mark reaches.
const GLOW: f32 = 230.0;
const KEEP: &str = "Your saved phones are kept.";
const SURFACE_HOVER: Color32 = Color32::from_rgb(0x1b, 0x1a, 0x16);
const NOTICE_TEXT: Color32 = Color32::from_rgb(0xf6, 0xb9, 0xb1);


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Ready,
    Working,
    Done,
}

/// What the work thread reports back.
#[derive(Default)]
struct Work {
    progress: Vec<Progress>,
    result: Option<Result<(), Failure>>,
}

/// The words for installing, given what is on the PC already.
struct Words {
    title: String,
    lede: String,
    action: String,
    working: String,
    busy: &'static str,
}

pub struct Screen {
    plan: Arc<Plan>,
    info: Overview,
    wake: Arc<dyn Fn() + Send + Sync>,
    stage: Stage,
    opened: Instant,
    /// The switch on the first screen: the desktop shortcut, or deleting the saved phones.
    option: bool,
    notice: Option<String>,
    /// The work failed once, so the primary button offers to try again.
    retry: bool,
    work: Arc<Mutex<Work>>,
    started: Instant,
    /// The bar as shown, eased towards `target`, the share the work reported.
    shown: f32,
    target: f32,
    marks: Vec<(f32, &'static str)>,
    finished: Option<Instant>,
    full: Option<Instant>,
    /// What the switch was when the work started.
    choice: bool,
    opening: bool,
    title: (String, Instant),
    summary_since: Instant,
    /// Set when the window should close.
    pub close: bool,
}

impl Screen {
    pub fn new(plan: Arc<Plan>, wake: Arc<dyn Fn() + Send + Sync>) -> Screen {
        let info = setup::overview(&plan);
        let option = info.mode == Mode::Install && info.desktop_shortcut;
        let now = Instant::now();
        let mut screen = Screen {
            plan,
            info,
            wake,
            stage: Stage::Ready,
            opened: now,
            option,
            notice: None,
            retry: false,
            work: Arc::default(),
            started: now,
            shown: 0.0,
            target: 0.0,
            marks: Vec::new(),
            finished: None,
            full: None,
            choice: option,
            opening: false,
            title: (String::new(), now),
            summary_since: now,
            close: false,
        };
        if screen.info.running {
            screen.notice = Some("Lumen is open. Close it before you go on.".into());
        }
        // Started by Lumen to update itself: no questions, the shortcuts stay as they are.
        if screen.info.update {
            screen.run();
        }
        screen
    }

    pub fn title(&self) -> &'static str {
        if self.info.mode == Mode::Install {
            "Lumen Setup"
        } else {
            "Uninstall Lumen"
        }
    }

    /// Files are being changed: the window must not close halfway.
    pub fn busy(&self) -> bool {
        self.stage == Stage::Working
    }

    fn installing(&self) -> bool {
        self.info.mode == Mode::Install
    }

    fn words(&self) -> Words {
        let version = self.info.version;
        if !self.installing() {
            return Words {
                title: "Uninstall Lumen".into(),
                lede: format!(
                    "This removes Lumen{} and its shortcuts from this PC.",
                    self.info.installed.as_deref().filter(|had| !had.is_empty()).map(|had| format!(" {had}")).unwrap_or_default()
                ),
                action: "Uninstall".into(),
                working: "Uninstalling Lumen".into(),
                busy: "Uninstalling…",
            };
        }
        match self.info.installed.as_deref() {
            None => Words {
                title: "Install Lumen".into(),
                lede: "See and hear your phone on this PC, and show this PC on your phone.".into(),
                action: "Install".into(),
                working: "Installing Lumen".into(),
                busy: "Installing…",
            },
            Some(had) if had.is_empty() || compare(had, version) == 0 => Words {
                title: "Reinstall Lumen".into(),
                lede: format!("{} is already on this PC. {KEEP}", if had.is_empty() { "Lumen".to_string() } else { format!("Lumen {had}") }),
                action: "Reinstall".into(),
                working: "Reinstalling Lumen".into(),
                busy: "Reinstalling…",
            },
            Some(had) if compare(had, version) < 0 => Words {
                title: "Update Lumen".into(),
                lede: format!("Lumen {had} is on this PC. Updating to {version} keeps your saved phones."),
                action: "Update".into(),
                working: "Updating Lumen".into(),
                busy: "Updating…",
            },
            Some(had) => Words {
                title: format!("Go back to Lumen {version}"),
                lede: format!("This PC has Lumen {had}, which is newer. {KEEP}"),
                action: format!("Install {version}"),
                working: format!("Installing Lumen {version}"),
                busy: "Installing…",
            },
        }
    }

    fn step_name(&self, step: &str) -> Option<&'static str> {
        let name = match (self.installing(), step) {
            (true, "unpack") => "Unpacking Lumen",
            (true, "shortcuts") => "Adding shortcuts",
            (true, "register") => "Adding Lumen to Apps",
            (false, "shortcuts") => "Removing shortcuts",
            (false, "register") => "Removing Lumen from Apps",
            (false, "files") => "Deleting files",
            (false, "data") => "Deleting saved phones",
            (_, "done") => "Done",
            _ => return None,
        };
        Some(name)
    }

    fn run(&mut self) {
        if self.stage == Stage::Working {
            return;
        }
        let now = Instant::now();
        self.stage = Stage::Working;
        self.notice = None;
        self.shown = 0.0;
        self.target = 0.0;
        self.marks = vec![(0.0, if self.installing() { "Unpacking Lumen" } else { "Removing shortcuts" })];
        self.finished = None;
        self.full = None;
        self.started = now;
        self.choice = self.option;

        let work = Arc::new(Mutex::new(Work::default()));
        self.work = Arc::clone(&work);
        let plan = Arc::clone(&self.plan);
        let wake = Arc::clone(&self.wake);
        let (installing, choice) = (self.installing(), self.option);
        thread::spawn(move || {
            let report = |progress: Progress| {
                work.lock().unwrap().progress.push(progress);
                wake();
            };
            let result = if installing { setup::install(&plan, choice, report) } else { setup::uninstall(&plan, choice, report) };
            work.lock().unwrap().result = Some(result);
            wake();
        });
    }

    /// Takes in what the work reported and moves the bar; once it shows 100%, the done screen follows.
    fn update(&mut self, ui: &Ui) {
        if self.stage != Stage::Working {
            return;
        }
        let (progress, result) = {
            let mut work = self.work.lock().unwrap();
            (std::mem::take(&mut work.progress), work.result.take())
        };
        for item in progress {
            if let Some(name) = self.step_name(item.step) {
                if self.marks.last().map(|(_, last)| *last) != Some(name) {
                    self.marks.push((item.done, name));
                }
            }
            self.target = self.target.max(item.done.min(1.0));
        }
        match result {
            Some(Ok(())) => {
                self.target = 1.0;
                self.finished = Some(Instant::now());
            }
            Some(Err(failure)) => return self.failed(failure),
            None => {}
        }
        let dt = ui.input(|input| input.stable_dt).clamp(0.001, 0.1);
        let gap = self.target - self.shown;
        if gap.abs() < 0.002 || theme::motion(1.0) == 0.0 {
            self.shown = self.target;
        } else {
            let frames = dt * 60.0;
            let step = (gap * (1.0 - 0.88f32.powf(frames))).min(0.022 * frames);
            self.shown += step;
            ui.ctx().request_repaint();
        }
        let now = Instant::now();
        if let Some(finished) = self.finished {
            // Waits for the bar to read 100%, or a while if the window is not drawing.
            if self.full.is_none() && (self.shown >= 1.0 || now - finished > Duration::from_millis(2500)) {
                self.full = Some(now);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        if let Some(full) = self.full {
            // A fast PC finishes in a blink; a short pause lets the bar read as one smooth run.
            let wait = Duration::from_millis(250).max(Duration::from_millis(1100).saturating_sub(full - self.started));
            if now >= full + wait {
                self.done();
            } else {
                ui.ctx().request_repaint_after(full + wait - now);
            }
        }
    }

    fn done(&mut self) {
        self.stage = Stage::Done;
        self.summary_since = Instant::now();
        if self.installing() && self.info.update {
            // Lumen started this setup to update itself: open it again straight away.
            self.open();
        }
    }

    fn failed(&mut self, failure: Failure) {
        self.stage = Stage::Ready;
        self.retry = true;
        self.notice = Some(match failure.kind {
            "running" => "Lumen is still open. Close it, then try again.".to_string(),
            "missing" => "Lumen isn’t installed any more.".to_string(),
            _ => format!("Setup couldn’t finish. {}", failure.message),
        });
    }

    fn open(&mut self) {
        self.opening = true;
        match setup::launch(&self.plan) {
            Ok(()) => self.close = true,
            Err(failure) => {
                self.opening = false;
                self.notice = Some(format!("Lumen couldn’t start. {}", failure.message));
            }
        }
    }

    /// The heading and the line under it.
    fn heading(&self) -> (String, String) {
        let words = self.words();
        match self.stage {
            Stage::Ready if !self.installing() && self.info.installed.is_none() => {
                ("Lumen isn’t installed".into(), "There’s nothing to remove from this PC.".into())
            }
            Stage::Ready => (words.title, words.lede),
            Stage::Working => (words.working, "This takes a few seconds.".into()),
            Stage::Done if self.installing() && self.info.update => {
                (format!("Lumen {} is installed", self.info.version), "Lumen opens again in a moment.".into())
            }
            Stage::Done if self.installing() => ("Lumen is ready".into(), "Next, open Lumen on your phone and tap Go live.".into()),
            Stage::Done => (
                "Lumen is uninstalled".into(),
                if self.choice { "Nothing of Lumen is left on this PC." } else { "Your saved phones stay, in case you install Lumen again." }.into(),
            ),
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, window: &Window) {
        self.update(ui);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, CornerRadius::ZERO, BG);
        self.glow(ui);

        let bar = TitleBar { title: self.title(), height: TITLE, pin: None, maximize: false, brand: true };
        match shell::title_bar(ui, window, Rect::from_min_size(full.min, vec2(full.width(), TITLE)), &bar) {
            Some(TitleAction::Minimize) => window.set_minimized(true),
            Some(TitleAction::Close) if !self.busy() => self.close = true,
            _ => {}
        }

        let stage = Rect::from_min_max(pos2(full.min.x + 32.0, full.min.y + TITLE + 18.0), pos2(full.max.x - 32.0, full.max.y - FOOTER - 22.0));
        self.hero(ui, stage);
        self.panels(ui, stage);
        self.footer(ui, Rect::from_min_max(pos2(full.min.x, full.max.y - FOOTER), full.max));
    }

    /// A soft amber light behind the app mark; it quickens while files are being changed.
    fn glow(&self, ui: &Ui) {
        let full = ui.max_rect();
        let strength = if self.installing() { 1.0 } else { 0.6 };
        let center = pos2(full.min.x + 80.0, full.min.y + 60.0);
        let light = move |wave: f32| {
            let alpha = (1.0 - 0.45 * wave) * strength;
            let amber = |a: f32| Color32::from_rgba_unmultiplied(237, 184, 111, (a * alpha * 255.0) as u8);
            radial(center, GLOW * (1.0 - 0.1 * wave), &[(0.0, amber(0.15)), (0.55, amber(0.05)), (1.0, amber(0.0))])
        };
        if theme::motion(1.0) == 0.0 {
            ui.painter().add(light(0.0));
            return;
        }
        // The slow light changes by less than one shade of a colour in a tenth of a second.
        let (period, every) = if self.stage == Stage::Working { (2.0, pulse::SLOW) } else { (7.0, Duration::from_millis(100)) };
        let around = Rect::from_center_size(center, vec2(2.0, 2.0) * GLOW);
        pulse::mesh(ui, around, every, move |time| light(pulse::wave(time, period)));
    }

    fn hero(&mut self, ui: &mut Ui, stage: Rect) {
        let (title, lede) = self.heading();
        if title != self.title.0 {
            self.title = (title.clone(), Instant::now());
        }
        let text_x = stage.min.x + 68.0 + 22.0;
        let width = stage.max.x - text_x;
        let painter = ui.painter().clone();
        let title_galley = painter.layout(title, theme::semibold(27.0), TEXT, width);
        let lede_galley = painter.layout(lede, theme::regular(13.5), MUTED, width.min(300.0));
        let text_height = title_galley.size().y + 7.0 + lede_galley.size().y;
        let height = text_height.max(68.0);
        let mark = Rect::from_min_size(pos2(stage.min.x, stage.min.y + (height - 68.0) / 2.0), vec2(68.0, 68.0));

        // The mark arrives once; rings run out from it while working; a tick badge pops in when done.
        let arrive = theme::ease((self.opened.elapsed().as_secs_f32() / theme::motion(0.8).max(0.001)).min(1.0));
        if arrive < 1.0 {
            ui.ctx().request_repaint();
        }
        let shown = Rect::from_center_size(mark.center() + vec2(0.0, 8.0 * (1.0 - arrive)), mark.size() * (0.92 + 0.08 * arrive));
        ui.scope(|ui| {
            ui.set_opacity(arrive);
            let shadow_color = if self.installing() { Color32::from_rgba_unmultiplied(201, 138, 66, 71) } else { Color32::from_black_alpha(102) };
            let shadow = Shadow { offset: [0, 12], blur: 22, spread: 0, color: shadow_color };
            ui.painter().add(shadow.as_shape(shown.shrink(6.0), CornerRadius::same(17)));
            let tint = if self.installing() { Color32::WHITE } else { Color32::from_gray(190) };
            shell::brand_mark_tinted(ui, shown, tint);
        });
        if self.stage == Stage::Working && theme::motion(1.0) > 0.0 {
            let time = ui.input(|input| input.time);
            for offset in [0.0, 1.0] {
                let t = (((time + offset) % 2.0) / 2.0) as f32;
                let eased = theme::ease_out(t);
                let ring = Rect::from_center_size(mark.center(), mark.size() * (1.0 + 0.55 * eased));
                let color = Color32::from_rgba_unmultiplied(237, 184, 111, (0.55 * 0.85 * (1.0 - eased) * 255.0) as u8);
                ui.painter().rect_stroke(ring, CornerRadius::same(17), Stroke::new(1.0, color), StrokeKind::Middle);
            }
            ui.ctx().request_repaint();
        }
        if self.stage == Stage::Done {
            let t = (self.summary_since.elapsed().as_secs_f32() / theme::motion(0.6).max(0.001)).min(1.0);
            let pop = spring(t);
            if t < 1.0 {
                ui.ctx().request_repaint();
            }
            let center = pos2(mark.max.x + 7.0 - 14.0, mark.max.y + 7.0 - 14.0);
            let radius = 14.0 * (0.3 + 0.7 * pop);
            let fill = if self.installing() { AMBER } else { MUTED };
            ui.painter().circle(center, radius, fill.gamma_multiply(t.min(1.0)), Stroke::new(3.0, BG));
            let tick = ((self.summary_since.elapsed().as_secs_f32() - theme::motion(0.25)) / theme::motion(0.45).max(0.001)).clamp(0.0, 1.0);
            if tick > 0.0 {
                let icon = Rect::from_center_size(center, vec2(18.0, 18.0) * (0.3 + 0.7 * pop));
                icons::paint(ui.painter(), icon, &icons::CHECK, ON_AMBER.gamma_multiply(theme::ease(tick)), 2.5);
                if tick < 1.0 {
                    ui.ctx().request_repaint();
                }
            }
        }

        // The heading rises in whenever it changes; the line under it follows 40 ms later.
        let since = self.title.1.elapsed().as_secs_f32();
        let rise = |delay: f32| theme::ease(((since - delay) / theme::motion(0.5).max(0.001)).clamp(0.0, 1.0));
        let (t1, t2) = (rise(0.0), rise(0.04));
        if t2 < 1.0 {
            ui.ctx().request_repaint();
        }
        let top = stage.min.y + (height - text_height) / 2.0;
        let title_height = title_galley.size().y;
        painter.galley(pos2(text_x, top + 8.0 * (1.0 - t1)), title_galley, TEXT.gamma_multiply(t1));
        painter.galley(pos2(text_x, top + title_height + 7.0 + 8.0 * (1.0 - t2)), lede_galley, MUTED.gamma_multiply(t2));
    }

    /// The switch, the progress, the summary and any problem, stacked at the bottom of the stage.
    fn panels(&mut self, ui: &mut Ui, stage: Rect) {
        let width = stage.width();
        let mut bottom = stage.max.y;
        if let Some(notice) = self.notice.clone() {
            let galley = ui.painter().layout(notice, theme::regular(13.0), NOTICE_TEXT, width - 28.0);
            let rect = Rect::from_min_max(pos2(stage.min.x, bottom - galley.size().y - 20.0), pos2(stage.max.x, bottom));
            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(12), Color32::from_rgba_unmultiplied(240, 124, 112, 23));
            painter.rect_stroke(rect, CornerRadius::same(12), Stroke::new(1.0, Color32::from_rgba_unmultiplied(240, 124, 112, 77)), StrokeKind::Inside);
            painter.galley(rect.min + vec2(14.0, 10.0), galley, NOTICE_TEXT);
            bottom = rect.min.y - 10.0;
        }
        match self.stage {
            Stage::Ready => {
                let kind = if self.installing() { Some(true) } else if self.info.installed.is_some() { Some(false) } else { None };
                if let Some(desktop) = kind {
                    let rect = Rect::from_min_max(pos2(stage.min.x, bottom - 66.0), pos2(stage.max.x, bottom));
                    self.option_row(ui, rect, desktop);
                }
            }
            Stage::Working => {
                let rect = Rect::from_min_max(pos2(stage.min.x, bottom - 68.0), pos2(stage.max.x, bottom));
                self.progress(ui, rect);
            }
            Stage::Done => {
                let lines = self.summary_lines();
                if !lines.is_empty() {
                    let height = 12.0 + lines.len() as f32 * 34.0;
                    let rect = Rect::from_min_max(pos2(stage.min.x, bottom - height), pos2(stage.max.x, bottom));
                    self.summary(ui, rect, &lines);
                }
            }
        }
    }

    fn option_row(&mut self, ui: &mut Ui, rect: Rect, desktop: bool) {
        let (title, sub, icon) = if desktop {
            ("Desktop shortcut", "Put Lumen on the desktop too.", &icons::DESKTOP)
        } else {
            ("Saved phones", "Remove them from this PC too.", &icons::PHONE)
        };
        let response = ui.interact(rect, Id::unique("option"), Sense::click());
        if response.clicked() {
            self.option = !self.option;
        }
        let on = self.option;
        response.widget_info(|| WidgetInfo::selected(Role::Switch, true, on, title));
        let hover = ui.ctx().animate_bool_with_time(Id::unique("option-hover"), response.hovered(), theme::motion(0.2));
        let t = theme::ease(ui.ctx().animate_bool_with_time(Id::unique("option-on"), on, theme::motion(0.4)));
        let accent = if desktop { AMBER } else { DANGER };
        let border = mix(HAIRLINE, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), if desktop { 82 } else { 89 }), t);
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(16), mix(SURFACE, SURFACE_HOVER, hover));
        painter.rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, border), StrokeKind::Inside);
        let well = Rect::from_min_size(pos2(rect.min.x + 12.0, rect.center().y - 20.0), vec2(40.0, 40.0));
        painter.rect_filled(well, CornerRadius::same(12), RAISED);
        icons::paint(painter, Rect::from_center_size(well.center(), vec2(21.0, 21.0)), icon, if desktop { AMBER } else { MUTED }, 1.7);
        let text_x = well.max.x + 14.0;
        let title_galley = painter.layout_no_wrap(title.to_string(), theme::semibold(14.5), TEXT);
        let sub_galley = painter.layout_no_wrap(sub.to_string(), theme::regular(12.5), FAINT);
        let top = rect.center().y - (title_galley.size().y + 3.0 + sub_galley.size().y) / 2.0;
        let title_height = title_galley.size().y;
        painter.galley(pos2(text_x, top), title_galley, TEXT);
        painter.galley(pos2(text_x, top + title_height + 3.0), sub_galley, FAINT);
        let track = Rect::from_min_size(pos2(rect.max.x - 16.0 - 36.0, rect.center().y - 10.0), vec2(36.0, 20.0));
        painter.rect_filled(track, CornerRadius::same(10), mix(HIGH, accent, t));
        painter.circle_filled(pos2(track.min.x + 10.0 + 16.0 * t, track.center().y), 7.0, mix(MUTED, if desktop { ON_AMBER } else { ON_DANGER }, t));
        widgets::focus_ring(ui, &response, track, 10);
        response.on_hover_cursor(CursorIcon::PointingHand);
    }

    fn progress(&self, ui: &mut Ui, rect: Rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(16), SURFACE);
        painter.rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, HAIRLINE), StrokeKind::Inside);
        let step = self.marks.iter().filter(|(at, _)| *at <= self.shown + 0.001).last().map(|(_, name)| *name).unwrap_or("");
        let percent = (self.shown * 100.0).round() as u32;
        let head = rect.min.y + 15.0;
        painter.text(pos2(rect.min.x + 16.0, head), Align2::LEFT_TOP, step, theme::regular(13.0), MUTED);
        painter.text(pos2(rect.max.x - 16.0, head), Align2::RIGHT_TOP, format!("{percent}%"), theme::medium(13.0), TEXT);
        let bar = Rect::from_min_max(pos2(rect.min.x + 16.0, rect.max.y - 17.0 - 6.0), pos2(rect.max.x - 16.0, rect.max.y - 17.0));
        painter.rect_filled(bar, CornerRadius::same(3), HIGH);
        let fill = Rect::from_min_max(bar.min, pos2(bar.min.x + bar.width() * self.shown, bar.max.y));
        if fill.width() > 0.5 {
            let stops: &[(f32, Color32)] = if self.installing() {
                &[(0.0, Color32::from_rgb(0xc9, 0x8a, 0x42)), (0.7, AMBER), (1.0, Color32::from_rgb(0xff, 0xdc, 0xaa))]
            } else {
                &[(0.0, Color32::from_rgb(0x6f, 0x6a, 0x61)), (1.0, MUTED)]
            };
            // The gradient spans the whole bar, and the fill shows the part of it that is done.
            let clipped = ui.painter().with_clip_rect(fill);
            widgets::gradient_h(&clipped, bar, stops);
            if theme::motion(1.0) > 0.0 {
                // A sheen that runs along the filled part.
                let phase = ((ui.input(|input| input.time) % 1.4) / 1.4) as f32;
                let sheen_width = fill.width() * 0.3;
                let x = fill.min.x + (-1.0 + 4.4 * theme::ease_out(phase)) * sheen_width;
                let sheen = Rect::from_min_size(pos2(x, fill.min.y), vec2(sheen_width, fill.height()));
                let light = Color32::from_rgba_unmultiplied(255, 244, 226, 140);
                widgets::gradient_h(&clipped, sheen, &[(0.0, Color32::TRANSPARENT), (0.5, light), (1.0, Color32::TRANSPARENT)]);
                ui.ctx().request_repaint();
            }
        }
        let response = ui.interact(rect, Id::unique("progress"), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, format!("{step}, {percent}%")));
    }

    /// Lists what was done. Each line is plain text, emphasised text, plain text.
    fn summary_lines(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        if self.installing() {
            if self.info.update {
                return Vec::new();
            }
            let mut lines = vec![("Added to the ", "Start menu", "")];
            if self.choice {
                lines.push(("Shortcut on the ", "desktop", ""));
            }
            lines.push(("Listed in ", "Settings > Apps", ", where you can uninstall it"));
            lines
        } else {
            vec![
                ("", "Shortcuts", " removed"),
                ("Removed from ", "Settings > Apps", ""),
                ("Saved phones ", if self.choice { "deleted" } else { "kept" }, ""),
            ]
        }
    }

    fn summary(&self, ui: &mut Ui, rect: Rect, lines: &[(&str, &str, &str)]) {
        let since = self.summary_since.elapsed().as_secs_f32();
        let rise = |delay: f32| theme::ease(((since - delay) / theme::motion(0.5).max(0.001)).clamp(0.0, 1.0));
        let t = rise(0.0);
        let box_rect = rect.translate(vec2(0.0, 8.0 * (1.0 - t)));
        let painter = ui.painter();
        painter.rect_filled(box_rect, CornerRadius::same(16), SURFACE.gamma_multiply(t));
        painter.rect_stroke(box_rect, CornerRadius::same(16), Stroke::new(1.0, HAIRLINE.gamma_multiply(t)), StrokeKind::Inside);
        let tick_color = if self.installing() { AMBER } else { MUTED };
        for (index, (before, strong, after)) in lines.iter().enumerate() {
            let t = rise(0.07 * index as f32);
            let y = rect.min.y + 6.0 + index as f32 * 34.0 + 17.0 + 8.0 * (1.0 - t);
            icons::paint(painter, Rect::from_center_size(pos2(rect.min.x + 16.0 + 8.5, y), vec2(17.0, 17.0)), &icons::CHECK, tick_color.gamma_multiply(t), 2.2);
            let mut job = egui::text::LayoutJob::default();
            let plain = egui::TextFormat::simple(theme::regular(13.5), MUTED.gamma_multiply(t));
            let bold = egui::TextFormat::simple(theme::medium(13.5), TEXT.gamma_multiply(t));
            job.append(before, 0.0, plain.clone());
            job.append(strong, 0.0, bold);
            job.append(after, 0.0, plain);
            let galley = painter.layout_job(job);
            painter.galley(pos2(rect.min.x + 16.0 + 17.0 + 12.0, y - galley.size().y / 2.0), galley, MUTED);
        }
        if since < 0.7 {
            ui.ctx().request_repaint();
        }
    }

    fn footer(&mut self, ui: &mut Ui, rect: Rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::ZERO, WELL);
        painter.hline(rect.x_range(), rect.min.y + 0.5, Stroke::new(1.0, HAIRLINE));

        let words = self.words();
        let installed = self.info.installed.is_some();
        let installing = self.installing();
        // The buttons on the right: a ghost one, then the primary one.
        let (secondary, primary, primary_kind, enabled): (Option<&str>, String, Kind, bool) = match self.stage {
            Stage::Ready if !installing && !installed => (None, "Close".into(), Kind::Primary, true),
            Stage::Ready => {
                let label = if self.retry { "Try again".to_string() } else { words.action.clone() };
                (if installing { None } else { Some("Cancel") }, label, if installing { Kind::Primary } else { Kind::Danger }, true)
            }
            Stage::Working => (None, words.busy.into(), if installing { Kind::Primary } else { Kind::Danger }, false),
            Stage::Done if installing && self.info.update => (None, "Opening…".into(), Kind::Primary, false),
            Stage::Done if installing => {
                (Some("Close"), if self.opening { "Opening…".into() } else { "Open Lumen".into() }, Kind::Primary, !self.opening)
            }
            Stage::Done => (None, "Close".into(), Kind::Primary, true),
        };
        let look = |kind: Kind| Look {
            kind,
            height: 38.0,
            radius: 11,
            font: if kind == Kind::Ghost { theme::medium(13.5) } else { theme::semibold(13.5) },
            padding: 20.0,
            min_width: 96.0,
        };
        let primary_look = look(primary_kind);
        let primary_width = widgets::button_width(ui, &primary, &primary_look);
        let mut x = rect.max.x - 16.0 - primary_width;
        let y = rect.center().y - 19.0;
        let primary_rect = Rect::from_min_size(pos2(x, y), vec2(primary_width, 38.0));
        let primary_clicked = widgets::button_in(ui, primary_rect, &primary, &primary_look, enabled).clicked();
        let mut secondary_clicked = false;
        if let Some(label) = secondary {
            let ghost = look(Kind::Ghost);
            let width = widgets::button_width(ui, label, &ghost);
            x -= 8.0 + width;
            secondary_clicked = widgets::button_in(ui, Rect::from_min_size(pos2(x, y), vec2(width, 38.0)), label, &ghost, true).clicked();
        }

        // Where Lumen goes, shortened to fit before the buttons.
        let place = match self.stage {
            Stage::Ready | Stage::Working if installing => Some("Installs to"),
            Stage::Ready | Stage::Working if installed => Some("Installed in"),
            _ => None,
        };
        if let (Some(label), Some(dir)) = (place, self.info.dir.clone()) {
            let room = (x - 18.0 - (rect.min.x + 32.0)).max(40.0);
            let mut job = egui::text::LayoutJob::default();
            job.append(&format!("{label} "), 0.0, egui::TextFormat::simple(theme::regular(12.5), FAINT));
            job.append(&dir, 0.0, egui::TextFormat::simple(theme::medium(12.5), MUTED));
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            let galley = ui.painter().layout_job(job);
            let response = ui.interact(Rect::from_min_size(pos2(rect.min.x + 32.0, rect.center().y - 9.0), vec2(galley.size().x, 18.0)), Id::unique("where"), Sense::hover());
            ui.painter().galley(pos2(rect.min.x + 32.0, rect.center().y - galley.size().y / 2.0), galley, FAINT);
            response.on_hover_text(dir);
        }

        if secondary_clicked {
            self.close = true;
        }
        if primary_clicked {
            match self.stage {
                Stage::Ready if !installing && !installed => self.close = true,
                Stage::Ready => self.run(),
                Stage::Done if installing => self.open(),
                Stage::Done => self.close = true,
                Stage::Working => {}
            }
        }
    }
}

/// A circle filled with colours that change from the centre out: `stops` are (share of the radius, colour).
fn radial(center: Pos2, radius: f32, stops: &[(f32, Color32)]) -> Mesh {
    const SEGMENTS: usize = 64;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, stops[0].1);
    for (ring, (share, color)) in stops.iter().enumerate().skip(1) {
        for segment in 0..SEGMENTS {
            let angle = segment as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(center + vec2(angle.cos(), angle.sin()) * radius * *share, *color);
        }
        let start = 1 + (ring as u32 - 1) * SEGMENTS as u32;
        for segment in 0..SEGMENTS as u32 {
            let next = (segment + 1) % SEGMENTS as u32;
            if ring == 1 {
                mesh.add_triangle(0, start + segment, start + next);
            } else {
                let inner = start - SEGMENTS as u32;
                mesh.add_triangle(inner + segment, start + segment, start + next);
                mesh.add_triangle(inner + segment, start + next, inner + next);
            }
        }
    }
    mesh
}

/// An overshooting ease, like the page's spring curve.
fn spring(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.70158 * 1.2;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

/// Compares two versions such as 1.1.0; negative when `a` is older.
fn compare(a: &str, b: &str) -> i64 {
    let parts = |text: &str| text.split('.').map(|part| part.trim().parse::<i64>().unwrap_or(0)).collect::<Vec<_>>();
    let (left, right) = (parts(a), parts(b));
    for index in 0..left.len().max(right.len()) {
        let difference = left.get(index).copied().unwrap_or(0) - right.get(index).copied().unwrap_or(0);
        if difference != 0 {
            return difference;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_part_by_part() {
        assert!(compare("1.2.0", "1.10.0") < 0);
        assert_eq!(compare("1.2", "1.2.0"), 0);
        assert!(compare("2.0.0", "1.9.9") > 0);
    }

    #[test]
    fn the_spring_ends_where_it_should() {
        assert!((spring(1.0) - 1.0).abs() < 1e-6);
        assert!(spring(0.0).abs() < 1e-6);
        assert!(spring(0.6) > 1.0, "it overshoots on the way");
    }
}
