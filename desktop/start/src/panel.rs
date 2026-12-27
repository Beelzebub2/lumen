//! The panel itself: its markup, what it shows, and where it goes in Start. Everything here runs on Start's window
//! thread.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows_core::{EventRevoker, Interface, Result};
use windows_time::TimeSpan;

use crate::bindings::{
    AutomationProperties, Border, ButtonBase, Control, DependencyObject, DispatcherTimer, FontIcon,
    FrameworkElement, Grid, IFrameworkElement7, Image, ImageBrush, Panel, TextBlock, UIElement, Visibility, VisualTreeHelper, Window, XamlReader,
};
use crate::message::{Act, Phone, Picture, Recent, Screen, Speaker, State, RECENT};
use crate::{guard, picture, pipe};

/// The room for the phone's picture.
const PICTURE: (f32, f32) = (76.0, 128.0);
/// How often Start is looked at while it is open: it can build Phone Link's content anew at any time.
const LOOK: TimeSpan = TimeSpan { duration: 5_000_000 };
/// How long the panel says that it had the phone ring.
const RANG: Duration = Duration::from_secs(4);

thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
}

/// Shows `state`, putting the panel up first when it is not there yet.
pub fn show(session: u32, state: State) {
    VIEW.with(|view| {
        let Ok(mut view) = view.try_borrow_mut() else { return };
        if view.as_ref().is_some_and(|view| view.session > session) {
            return;
        }
        if view.as_ref().is_some_and(|view| view.session != session) {
            if let Some(mut old) = view.take() {
                old.leave();
            }
        }
        if view.is_none() {
            match View::new(session) {
                Ok(new) => *view = Some(new),
                Err(error) => return pipe::send(&Act::Problem(format!("The panel could not be made: {error}"))),
            }
        }
        if let Some(view) = view.as_mut() {
            view.state = state;
            report("The panel could not show the phone", view.draw());
            report("The panel found no place", view.settle());
        }
    });
}

/// Takes the panel out of Start, unless a later session owns it.
pub fn remove(session: u32) {
    VIEW.with(|view| {
        let Ok(mut view) = view.try_borrow_mut() else { return };
        if view.as_ref().is_some_and(|view| view.session <= session) {
            if let Some(mut old) = view.take() {
                old.leave();
            }
        }
    });
}

/// Tells Lumen what went wrong, once: the same thing goes wrong again at every look.
fn report(what: &str, result: Result<()>) {
    thread_local! {
        static LAST: RefCell<String> = const { RefCell::new(String::new()) };
    }
    if let Err(error) = result {
        let problem = format!("{what}: {error}");
        if LAST.replace(problem.clone()) != problem {
            pipe::send(&Act::Problem(problem));
        }
    }
}

/// Runs `work` on the panel, when there is one and nothing else is working on it.
fn with(work: impl FnOnce(&mut View) -> Result<()>) {
    guard(|| {
        VIEW.with(|view| {
            if let Some(view) = view.try_borrow_mut().ok().as_mut().and_then(|view| view.as_mut()) {
                report("The panel could not follow", work(view));
            }
        });
    });
}

#[derive(Clone, Copy)]
enum Press {
    Screen,
    Ring,
    Speaker,
    Recent(usize),
    Before,
    After,
    Lumen,
    Settings,
}

struct View {
    session: u32,
    root: FrameworkElement,
    state: State,
    /// The phone the person switched to.
    chosen: Option<String>,
    /// When the person had the phone ring.
    rang: Option<Instant>,
    drawn: Option<Picture>,
    /// The icon file of each notification listed, and whether it could be opened.
    icons: [(Option<String>, bool); RECENT],
    place: Option<Place>,
    /// Whether Lumen was told that the panel is in Start (true) or finds no room there (false).
    told: Option<bool>,
    timer: DispatcherTimer,
    /// Handlers, taken off when dropped.
    _events: Vec<EventRevoker>,
}

/// Where the panel is.
struct Place {
    /// What it was put in.
    host: Panel,
    /// The panel.
    content: UIElement,
    /// Phone Link's content, hidden for as long as the panel is there.
    hidden: Option<UIElement>,
}

impl View {
    fn new(session: u32) -> Result<View> {
        let root: FrameworkElement = XamlReader::Load(&markup())?.cast()?;
        let timer = DispatcherTimer::new()?;
        timer.SetInterval(LOOK)?;
        let mut events = vec![timer.Tick(|_, _| with(View::tick))?];
        let window = Window::Current()?;
        events.push(window.VisibilityChanged(|_, _| with(View::look))?);
        let presses = [
            ("Phone", Press::Screen),
            ("Screen", Press::Screen),
            ("Ring", Press::Ring),
            ("Speaker", Press::Speaker),
            ("Before", Press::Before),
            ("After", Press::After),
            ("Lumen", Press::Lumen),
            ("Settings", Press::Settings),
        ];
        let recent = (0..RECENT).map(|index| (format!("Recent{index}"), Press::Recent(index)));
        for (name, press) in presses.into_iter().map(|(name, press)| (name.to_string(), press)).chain(recent) {
            let button: ButtonBase = root.FindName(&name)?.cast()?;
            events.push(button.Click(move |_, _| with(|view| view.press(press)))?);
        }
        let mut view = View {
            session,
            root,
            state: State::default(),
            chosen: None,
            rang: None,
            drawn: None,
            icons: Default::default(),
            place: None,
            told: None,
            timer,
            _events: events,
        };
        view.look()?;
        Ok(view)
    }

    fn part<T: Interface>(&self, name: &str) -> Result<T> {
        self.root.FindName(name)?.cast()
    }

    fn text(&self, name: &str, text: &str) -> Result<()> {
        self.part::<TextBlock>(name)?.SetText(text)
    }

    fn shown(&self, name: &str, shown: bool) -> Result<()> {
        self.part::<UIElement>(name)?.SetVisibility(if shown { Visibility::Visible } else { Visibility::Collapsed })
    }

    /// The name screen readers say for a button.
    fn label(&self, name: &str, label: &str) -> Result<()> {
        AutomationProperties::SetName(&self.part::<DependencyObject>(name)?, label)
    }

    fn index(&self) -> usize {
        self.chosen.as_ref().and_then(|id| self.state.phones.iter().position(|phone| phone.id == *id)).unwrap_or(0)
    }

    fn draw(&mut self) -> Result<()> {
        let several = self.state.phones.len() > 1;
        for name in ["Before", "After"] {
            self.shown(name, several)?;
        }
        let phone = self.state.phones.get(self.index()).cloned();
        let known = phone.is_some();
        self.shown("Actions", known)?;
        self.shown("Status", known)?;
        self.shown("Empty", !known)?;
        let phone = phone.unwrap_or_else(|| Phone { name: "No phone yet".into(), picture: Picture::blank(), ..Phone::default() });
        self.text("Name", &phone.name)?;
        self.draw_picture(&phone.picture)?;
        self.draw_status(&phone)?;
        self.draw_actions(&phone)?;
        self.draw_recent(&phone, known)
    }

    fn draw_picture(&mut self, picture: &Picture) -> Result<()> {
        if self.drawn.as_ref() != Some(picture) {
            let drawing: FrameworkElement = XamlReader::Load(&picture::markup(picture, PICTURE.0, PICTURE.1))?.cast()?;
            if let Some(bytes) = picture.wallpaper.as_deref().and_then(picture::decode_base64) {
                if let Ok(image) = picture::load_bytes(&bytes) {
                    if let Ok(layer) = drawing.FindName("Wallpaper").and_then(|element| element.cast::<Border>()) {
                        if let Ok(brush) = layer.Background().and_then(|background| background.cast::<ImageBrush>()) {
                            let _ = brush.SetImageSource(&image);
                        }
                    }
                }
            }
            self.part::<Border>("Picture")?.SetChild(&drawing.cast::<UIElement>()?)?;
            self.drawn = Some(picture.clone());
        }
        Ok(())
    }

    fn draw_status(&self, phone: &Phone) -> Result<()> {
        self.text("Doing", &phone.status)?;
        self.shown("Here", phone.here)?;
        self.shown("Away", !phone.here)?;
        self.shown("Battery", phone.battery.is_some())?;
        if let Some(percent) = phone.battery {
            self.part::<FontIcon>("BatteryIcon")?.SetGlyph(battery(percent, phone.charging))?;
            self.text("BatteryText", &format!("{percent}%"))?;
            let charging = if phone.charging { ", charging" } else { "" };
            self.label("BatteryText", &format!("Battery {percent}%{charging}"))?;
        }
        Ok(())
    }

    fn draw_actions(&self, phone: &Phone) -> Result<()> {
        let (screen, hint) = match phone.screen {
            Screen::Open => ("Show screen", ""),
            Screen::Ready => ("Open screen", ""),
            Screen::Off if phone.here => ("Open screen", "Go live on the phone first"),
            Screen::Off => ("Open screen", ""),
        };
        self.action("Screen", screen, hint, phone.screen != Screen::Off)?;
        self.part::<Control>("Phone")?.SetIsEnabled(phone.screen != Screen::Off)?;
        self.action("Ring", if self.rang.is_some() { "Ringing…" } else { "Ring" }, "", phone.ring)?;
        let speaker = if phone.speaker == Speaker::Playing { "Stop speaker" } else { "Use as speaker" };
        self.action("Speaker", speaker, "", phone.speaker != Speaker::Unable)?;
        self.shown("SpeakerOn", phone.speaker == Speaker::Playing)
    }

    fn action(&self, name: &str, label: &str, hint: &str, enabled: bool) -> Result<()> {
        self.text(&format!("{name}Label"), label)?;
        self.text(&format!("{name}Hint"), hint)?;
        self.shown(&format!("{name}Hint"), !hint.is_empty())?;
        self.label(name, &if hint.is_empty() { label.to_string() } else { format!("{label}. {hint}") })?;
        self.part::<Control>(name)?.SetIsEnabled(enabled)
    }

    fn draw_recent(&mut self, phone: &Phone, known: bool) -> Result<()> {
        self.shown("RecentTitle", known && (phone.here || !phone.recent.is_empty()))?;
        self.shown("RecentNone", known && phone.here && phone.recent.is_empty())?;
        for index in 0..RECENT {
            let entry = phone.recent.get(index);
            self.shown(&format!("Recent{index}"), entry.is_some())?;
            if let Some(Recent { title, text, icon, .. }) = entry {
                self.text(&format!("Title{index}"), title)?;
                self.text(&format!("Text{index}"), text)?;
                self.shown(&format!("Text{index}"), !text.is_empty())?;
                self.label(&format!("Recent{index}"), &spoken(title, text))?;
                if self.icons[index].0 != *icon {
                    let image = icon.as_ref().and_then(|path| picture::load(path).ok());
                    if let Some(image) = &image {
                        self.part::<Image>(&format!("Icon{index}"))?.SetSource(image)?;
                    }
                    self.icons[index] = (icon.clone(), image.is_some());
                }
                self.shown(&format!("Icon{index}"), self.icons[index].1)?;
                self.shown(&format!("Bell{index}"), !self.icons[index].1)?;
            }
        }
        Ok(())
    }

    fn press(&mut self, press: Press) -> Result<()> {
        let count = self.state.phones.len();
        if count > 0 && matches!(press, Press::Before | Press::After) {
            let step = if matches!(press, Press::After) { 1 } else { count - 1 };
            self.chosen = Some(self.state.phones[(self.index() + step) % count].id.clone());
            self.rang = None;
            return self.draw();
        }
        let phone = self.state.phones.get(self.index());
        let id = phone.map(|phone| phone.id.clone());
        let act = match (press, id) {
            (Press::Lumen, _) => Act::Lumen,
            (Press::Settings, _) => Act::Settings,
            (Press::Screen, Some(id)) => Act::Screen(id),
            (Press::Ring, Some(id)) => Act::Ring(id),
            (Press::Speaker, Some(id)) => Act::Speaker(id, phone.is_some_and(|phone| phone.speaker != Speaker::Playing)),
            (Press::Recent(index), Some(id)) => match phone.and_then(|phone| phone.recent.get(index)) {
                Some(entry) => Act::Notification { phone: id, key: entry.key.clone() },
                None => return Ok(()),
            },
            _ => return Ok(()),
        };
        pipe::send(&act);
        if matches!(act, Act::Ring(_)) {
            self.rang = Some(Instant::now());
            self.draw()?;
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<()> {
        if self.rang.is_some_and(|rang| rang.elapsed() > RANG) {
            self.rang = None;
            self.draw()?;
        }
        self.settle()
    }

    /// Start opened or closed. While it is open, its own changes to the panel's place are followed.
    fn look(&mut self) -> Result<()> {
        if Window::Current()?.Visible()? {
            self.timer.Start()?;
            self.tick()
        } else {
            self.timer.Stop()
        }
    }

    /// Makes sure that the panel is in Start.
    fn settle(&mut self) -> Result<()> {
        if let Some(place) = &mut self.place {
            if place.host.cast::<IFrameworkElement7>()?.IsLoaded()? {
                return place.hide_phone_link();
            }
            // Start built its content anew. The next look finds the panel's new place, if it is not there yet.
            self.give_back();
        }
        let Ok(content) = Window::Current()?.Content() else { return Ok(()) };
        let content = content.cast()?;
        if let Some(host) = find(&content, "CompanionRoot", 5)? {
            let mut place = Place { host: host.cast()?, content: self.root.cast()?, hidden: None };
            place.fill()?;
            place.hide_phone_link()?;
            self.place = Some(place);
            return self.tell(true);
        }
        // With Start's own button the person hides the panel and brings it back.
        let button = find(&content, "ShowHideCompanion", 7)?.map(|button| button.cast::<UIElement>()?.Visibility()).transpose()?;
        if button == Some(Visibility::Visible) {
            return Ok(());
        }
        self.tell(false)
    }

    fn tell(&mut self, shown: bool) -> Result<()> {
        // Start fills its window the first time it opens; until then nothing in it says anything.
        if self.told != Some(shown) && (shown || Window::Current()?.Visible()?) {
            self.told = Some(shown);
            pipe::send(if shown { &Act::Shown } else { &Act::NoRoom });
        }
        Ok(())
    }

    /// Takes the panel out and gives Phone Link its place back.
    fn give_back(&mut self) {
        if let Some(place) = self.place.take() {
            place.empty();
        }
    }

    fn leave(&mut self) {
        self.give_back();
        let _ = self.timer.Stop();
    }
}

impl Place {
    fn fill(&self) -> Result<()> {
        Grid::SetRowSpan(&self.content.cast::<FrameworkElement>()?, 99)?;
        Grid::SetColumnSpan(&self.content.cast::<FrameworkElement>()?, 99)?;
        self.host.Children()?.Append(&self.content)
    }

    /// Phone Link's content stays hidden, also when Start built it anew.
    fn hide_phone_link(&mut self) -> Result<()> {
        if let Some(found) = find(&self.host.cast()?, "MainContent", 1)? {
            let found: UIElement = found.cast()?;
            if found.Visibility()? != Visibility::Collapsed {
                found.SetVisibility(Visibility::Collapsed)?;
                self.hidden = Some(found);
            }
        }
        Ok(())
    }

    fn empty(self) {
        let _ = (|| {
            let children = self.host.Children()?;
            let mut index = 0;
            if children.IndexOf(&self.content, &mut index)? {
                children.RemoveAt(index)?;
            }
            Ok::<(), windows_core::Error>(())
        })();
        if let Some(hidden) = self.hidden {
            let _ = hidden.SetVisibility(Visibility::Visible);
        }
    }
}

/// The element called `name` at most `depth` levels under `node`, the nearest first.
fn find(node: &DependencyObject, name: &str, depth: usize) -> Result<Option<DependencyObject>> {
    let mut level = vec![node.clone()];
    for _ in 0..depth {
        let mut next = Vec::new();
        for node in &level {
            for index in 0..VisualTreeHelper::GetChildrenCount(node)? {
                let child = VisualTreeHelper::GetChild(node, index)?;
                if child.cast::<FrameworkElement>().is_ok_and(|child| child.Name().is_ok_and(|found| found == name)) {
                    return Ok(Some(child));
                }
                next.push(child);
            }
        }
        level = next;
    }
    Ok(None)
}

/// The battery's picture in Windows' icon font.
fn battery(percent: u8, charging: bool) -> &'static str {
    const PLAIN: [&str; 11] =
        ["\u{e850}", "\u{e851}", "\u{e852}", "\u{e853}", "\u{e854}", "\u{e855}", "\u{e856}", "\u{e857}", "\u{e858}", "\u{e859}", "\u{e83f}"];
    const CHARGING: [&str; 11] =
        ["\u{e85a}", "\u{e85b}", "\u{e85c}", "\u{e85d}", "\u{e85e}", "\u{e85f}", "\u{e860}", "\u{e861}", "\u{e862}", "\u{e83e}", "\u{ea93}"];
    let step = (usize::from(percent.min(100)) + 5) / 10;
    if charging { CHARGING[step] } else { PLAIN[step] }
}

const FONT: &str = "Segoe Fluent Icons,Segoe MDL2 Assets";

/// A row with an icon that does something: its label, a hint under it, and a tick for something that is on.
/// What a screen reader says for a notification.
fn spoken(title: &str, text: &str) -> String {
    let mut words = String::new();
    for part in [title, text].map(str::trim).into_iter().filter(|part| !part.is_empty()) {
        words.push_str(part);
        words.push_str(if part.ends_with(['.', '!', '?', '…']) { " " } else { ". " });
    }
    words + "Opens on the phone"
}

fn action(name: &str, glyph: &str) -> String {
    format!(
        r#"<Button x:Name="{name}" Style="{{StaticResource Row}}">
<Grid ColumnSpacing="12"><Grid.ColumnDefinitions><ColumnDefinition Width="20"/><ColumnDefinition Width="*"/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
<FontIcon Glyph="{glyph}" FontSize="16" FontFamily="{FONT}"/>
<StackPanel Grid.Column="1" VerticalAlignment="Center"><TextBlock x:Name="{name}Label" FontSize="13" TextWrapping="Wrap"/><TextBlock x:Name="{name}Hint" FontSize="11" TextWrapping="Wrap" Visibility="Collapsed"/></StackPanel>
<FontIcon x:Name="{name}On" Grid.Column="2" Glyph="&#xE73E;" FontSize="13" FontFamily="{FONT}" Foreground="{{ThemeResource SystemControlForegroundAccentBrush}}" Visibility="Collapsed"/>
</Grid></Button>"#
    )
}

fn recent(index: usize) -> String {
    format!(
        r#"<Button x:Name="Recent{index}" Style="{{StaticResource Row}}" Padding="12,7" ToolTipService.ToolTip="Open on the phone" Visibility="Collapsed">
<Grid ColumnSpacing="12"><Grid.ColumnDefinitions><ColumnDefinition Width="20"/><ColumnDefinition Width="*"/></Grid.ColumnDefinitions>
<FontIcon x:Name="Bell{index}" Glyph="&#xEA8F;" FontSize="16" FontFamily="{FONT}"/>
<Image x:Name="Icon{index}" Width="20" Height="20" Visibility="Collapsed"/>
<StackPanel Grid.Column="1" VerticalAlignment="Center"><TextBlock x:Name="Title{index}" FontSize="12" FontWeight="SemiBold" TextTrimming="CharacterEllipsis" TextWrapping="NoWrap"/><TextBlock x:Name="Text{index}" FontSize="12" TextTrimming="CharacterEllipsis" TextWrapping="Wrap" MaxLines="2" Foreground="{{ThemeResource SystemControlForegroundBaseMediumHighBrush}}"/></StackPanel>
</Grid></Button>"#
    )
}

fn markup() -> String {
    let actions = [("Screen", "&#xE7F4;"), ("Ring", "&#xEA8F;"), ("Speaker", "&#xE767;")].map(|(name, glyph)| action(name, glyph)).concat();
    let recents: String = (0..RECENT).map(recent).collect();
    PANEL.replace("%ACTIONS%", &actions).replace("%RECENTS%", &recents).replace("%FONT%", FONT)
}

const PANEL: &str = include_str!("panel.xaml");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_battery_picture_follows_the_charge() {
        assert_eq!(battery(0, false), "\u{e850}");
        assert_eq!(battery(48, false), "\u{e855}");
        assert_eq!(battery(100, false), "\u{e83f}");
        assert_eq!(battery(255, true), "\u{ea93}");
    }

    #[test]
    fn notifications_are_spoken_as_sentences() {
        assert_eq!(spoken("Ana", "Lunch at 1?"), "Ana. Lunch at 1? Opens on the phone");
        assert_eq!(spoken("Bank", ""), "Bank. Opens on the phone");
    }

    #[test]
    fn the_markup_has_every_part() {
        let markup = markup();
        assert!(!markup.contains('%'), "a placeholder is left");
        for name in ["LumenPanel", "Phone", "Picture", "Name", "Before", "After", "Status", "Here", "Away", "Doing", "Battery", "BatteryIcon", "BatteryText"]
            .into_iter()
            .chain(["Actions", "Empty", "Screen", "ScreenHint", "Ring", "Speaker", "SpeakerOn", "RecentTitle", "RecentNone", "Recent7", "Lumen", "Settings"])
        {
            assert_eq!(markup.matches(&format!(r#"x:Name="{name}""#)).count(), 1, "{name}");
        }
    }
}
