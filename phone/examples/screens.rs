//! Draws the phone's screens into pictures on the PC, with made-up PCs and settings, to see a change without a
//! phone. Each screen is one PNG, named after it.
//!
//! cargo run -p lumen-phone --example screens -- <folder> [width x height in points, 411x891, and pixels a point, @2] [only these screens]
//!
//! The pictures for Google Play are the ones that start with `store`, drawn as its build shows them:
//! cargo run -p lumen-phone --features play-distribution --example screens -- <folder> 432x768@2.5 store

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use egui::epaint::{ImageData, Primitive};
use egui::{pos2, vec2, Color32, ColorImage, Id, Pos2, Rect, TextureId};
use lumen::gate::SavedPc;
use lumen::meter::Sent;
use lumen::ui::{self, Access, App, Check, Control, Insets, Linked, Nav, Remote, Screen, Speaker, Speaking, Update, View};
use lumen_kit::ui::icons::{self, Icon};
use lumen_link::message::{Look, Player};
use lumen_link::remote::{Device, Trouble, OUR_SERVER};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.first().expect("a folder for the pictures");
    let size = args.get(1).map_or("411x891", String::as_str);
    // Pixels a point takes: 2, as on a sharp phone, unless it says otherwise.
    let (size, scale) = size.split_once('@').map_or((size, 2.0), |(size, scale)| (size, scale.parse().expect("a scale such as 3")));
    let (width, height) = size.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).expect("a size such as 411x891");
    std::fs::create_dir_all(folder).expect("the folder");
    lumen_kit::ui::theme::set_animations_on(true);
    let wanted = |name: &str| args.len() <= 2 || args[2..].iter().any(|only| name.starts_with(only.as_str()));
    let screens: Vec<_> = screens().into_iter().filter(|(name, ..)| wanted(name)).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|threads| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            threads.spawn(|| {
                while let Some((name, path, view)) = screens.get(next.fetch_add(1, Ordering::Relaxed)) {
                    save(&format!("{folder}/{name}.png"), &draw(vec2(width, height), path, view, scale, name.starts_with("pcs-remote")));
                    println!("{name}");
                }
            });
        }
    });
}

/// Every picture: its name, the screens opened to get there, and what they show.
fn screens() -> Vec<(&'static str, Vec<Screen>, View)> {
    let now = 1_700_000_000_000;
    let pc = |id: &str, name: &str, ago: u64| SavedPc { id: id.into(), name: name.into(), added_at: 1, last_seen_at: now - ago, ..SavedPc::default() };
    let look = Look { width: 1440, height: 3120, corner: Some(60), cutouts: vec![[665, 0, 775, 126]], colors: vec![0x6a7fb5, 0xc98a7a, 0x2b2440], wallpaper: None };
    let mut fresh = View { url: Some("http://192.168.1.42:8080".into()), look: Some(look), max_fps: 120, now_ms: now, ..View::default() };
    fresh.settings.pin = "482913".into();

    let mut home = View { notification_access: true, control: Control::On, ..fresh.clone() };
    home.settings.clipboard = true;
    home.settings.pcs = vec![pc("a", "Desk PC", 0), pc("b", "Living room", 7_200_000), pc("c", "Work laptop with a rather long name", 260_000_000)];
    home.settings.notification_apps = [("a", "Calendar"), ("b", "Mail"), ("c", "Messages"), ("d", "My Bank")].map(|(app, name)| (app.to_string(), name.to_string())).into();
    home.settings.muted_apps = [("d".to_string(), "My Bank".to_string())].into();
    home.linked = vec![Linked { id: "a".into(), name: "Desk PC".into(), plays: true, away: false, remote: true, screen: true, player: None }];

    let mut live = View { sharing: true, viewers: vec!["Desk PC".into()], ..home.clone() };
    for second in 0..60 {
        let fps = 60.0 - (second as f32 * 0.37).sin().abs() * 9.0 - if second % 17 == 5 { 22.0 } else { 0.0 };
        live.meter.record(1, Sent { fps, bps: 18_400_000 });
    }
    let waiting = View { sharing: true, viewers: Vec::new(), ..fresh.clone() };
    let song = Player { title: "Low Tide".into(), artist: "Harbour Lights".into(), app: "Music".into(), playing: true, next: true, previous: true, ..Player::default() };
    let mut music = home.clone();
    music.linked[0].player = Some(song);
    let mut shared = home.clone();
    (shared.settings.photos, shared.settings.storage, shared.settings.texts, shared.settings.calls) = (true, true, true, true);
    let asking = View { restricted_settings: true, ..shared.clone() };
    shared.settings.wallpaper = true;
    shared.allowed = [true; 5];
    let playing = View { speaker: Some(Speaker { id: "a".into(), name: "Desk PC".into(), speaking: Speaking::Playing }), ..home.clone() };
    let mut busy = View {
        presenting: Some("Living room".into()),
        speaker: Some(Speaker { id: "a".into(), name: "Desk PC".into(), speaking: Speaking::NeedsTap }),
        update: Some(Update::Available { version: "1.6.0".into() }),
        ..home.clone()
    };
    busy.notification_access = false;
    let offline = View { url: None, problem: Some("Android stopped sharing the screen.".into()), ..home.clone() };
    let mut unlinked = View { control: Control::Setup, restricted_settings: true, ..fresh.clone() };
    unlinked.settings.link = false;
    let mut away = View { linked: Vec::new(), ..home.clone() };
    away.settings.link = false;
    away.settings.pcs.push(pc("d", "Office", 900_000_000));
    let clipboard_setup = View { control: Control::Setup, restricted_settings: true, ..home.clone() };
    let clipboard_left = View { restricted_settings: false, ..clipboard_setup.clone() };
    let mut clipboard_off = clipboard_left.clone();
    clipboard_off.settings.clipboard = false;
    let updating = View { update: Some(Update::Downloading { version: "1.6.0".into(), percent: 42 }), ..home.clone() };

    let mut both = home.clone();
    both.linked.push(Linked { id: "b".into(), name: "Living room".into(), plays: true, away: false, remote: false, screen: false, player: None });
    let mut few = home.clone();
    few.settings.notifications = false;
    few.settings.clipboard = false;
    few.settings.hide_screenshot_tip = true;
    few.control = Control::Off;

    let checked = |check| View { check, ..home.clone() };
    let newer = |update| View { update: Some(update), ..home.clone() };
    let version = || "1.7.0".to_string();
    let broken = "The download doesn't match the release.".to_string();
    let amoled = |mut view: View| {
        view.settings.amoled = true;
        view
    };

    let mut listing = View { apps: Some(apps().into()), ..home.clone() };
    listing.settings.notification_apps.insert("android".into(), "Android System".into());
    let mut picking = listing.clone();
    picking.settings.only_picked_apps = true;
    picking.settings.picked_apps = [("c".to_string(), "Messages".to_string()), ("k".to_string(), "Tasks".to_string())].into();
    let mut quiet = listing.clone();
    quiet.settings.notifications = false;

    let mut remote = home.clone();
    let device = serde_json::json!({ "server": OUR_SERVER, "mailbox": "", "seed": vec![0; 32], "enabled": true });
    remote.settings.relays = [("a".to_string(), serde_json::from_value::<Device>(device).unwrap())].into();
    (remote.linked[0].away, remote.linked[0].remote) = (true, false);
    let remotely = |state| View { remote: [("a".to_string(), state)].into(), ..home.clone() };
    let trouble = View { remote: [("a".to_string(), Remote::Trouble(Trouble::Full.text()))].into(), ..remote.clone() };

    // For the store: two PCs, a song, and every part a new install can turn on.
    let mut store = music.clone();
    store.settings.pcs.truncate(2);
    store.settings.muted_apps.clear();
    let store_home = View { speaker: playing.speaker.clone(), ..store.clone() };
    let mut store_live = live.clone();
    store_live.settings = store.settings.clone();
    let mut store_apps = View { apps: Some(store_apps_list().into()), ..store.clone() };
    let named = |apps: &[&str]| apps.iter().map(|app| (app.to_string(), app.to_string())).collect();
    store_apps.settings.only_picked_apps = true;
    store_apps.settings.picked_apps = named(&["Messages", "Phone", "Tasks"]);
    store_apps.settings.notification_apps = named(&["Messages", "My Bank", "Phone", "Tasks"]);

    let away_files = away.clone();
    let lost = View { access: Access::Lost, ..clipboard_setup.clone() };
    let stuck = View { access: Access::Stuck, ..clipboard_setup.clone() };
    let tried = View { access_tried: true, ..clipboard_setup.clone() };
    let samsung = View { samsung: true, ..clipboard_setup.clone() };
    let alone = View { turns_itself_on: true, ..home.clone() };
    use Screen::{About, Apps, Clipboard, Files, Link, Notifications, Pcs, Settings, Sharing, Shortcuts, Texts};
    vec![
        ("home-new", vec![], fresh.clone()),
        ("home", vec![], home.clone()),
        ("home-both", vec![], both),
        ("home-few", vec![], few),
        ("home-live", vec![], live),
        ("home-live-waiting", vec![], waiting),
        ("home-playing", vec![], playing),
        ("home-busy", vec![], busy.clone()),
        ("home-offline", vec![], offline),
        ("home-away", vec![], away),
        ("home-clipboard-off", vec![], clipboard_off),
        ("home-clipboard-left", vec![], clipboard_left),
        ("home-updating", vec![], updating.clone()),
        ("settings", vec![Settings], home.clone()),
        ("sharing", vec![Settings, Sharing], home.clone()),
        ("control", vec![Settings, Screen::Control], home.clone()),
        ("control-lost", vec![Settings, Screen::Control], lost.clone()),
        ("home-control-lost", vec![], lost),
        ("home-control-stuck", vec![], stuck.clone()),
        ("access", vec![Settings, Screen::Control, Screen::Access], clipboard_setup.clone()),
        ("access-samsung", vec![Settings, Screen::Control, Screen::Access], samsung),
        ("access-tried", vec![Settings, Screen::Control, Screen::Access], tried),
        ("access-stuck", vec![Settings, Screen::Control, Screen::Access], stuck),
        ("access-done", vec![Settings, Screen::Control, Screen::Access], home.clone()),
        ("access-keep", vec![Settings, Screen::Control, Screen::KeepAccess], home.clone()),
        ("access-kept", vec![Settings, Screen::Control, Screen::KeepAccess], alone),
        ("control-setup", vec![Settings, Screen::Control], unlinked.clone()),
        ("pcs", vec![Pcs], home.clone()),
        ("pcs-busy", vec![Pcs], busy),
        ("pcs-none", vec![Pcs], fresh),
        ("home-remote", vec![], remote.clone()),
        ("pcs-remote", vec![Pcs], remote),
        ("pcs-remote-off", vec![Pcs], home.clone()),
        ("pcs-remote-starting", vec![Pcs], remotely(Remote::Starting)),
        ("pcs-remote-code", vec![Pcs], remotely(Remote::Code("WDJB-MJHT".into()))),
        ("pcs-remote-failed", vec![Pcs], remotely(Remote::Failed(lumen_link::relay::SignInFailure::NewAccount.text()))),
        ("pcs-remote-trouble", vec![Pcs], trouble),
        ("link", vec![Settings, Link], home.clone()),
        ("link-off", vec![Settings, Link], unlinked),
        ("notifications", vec![Settings, Notifications], home.clone()),
        ("apps", vec![Settings, Notifications, Apps], listing),
        ("apps-picked", vec![Settings, Notifications, Apps], picking),
        ("apps-quiet", vec![Settings, Notifications, Apps], quiet),
        ("apps-reading", vec![Settings, Notifications, Apps], home.clone()),
        ("clipboard", vec![Settings, Clipboard], home.clone()),
        ("home-music", vec![], music),
        ("files", vec![Settings, Files], shared.clone()),
        ("files-asking", vec![Settings, Files], asking.clone()),
        ("files-off", vec![Settings, Files], away_files),
        ("texts", vec![Settings, Texts], shared),
        ("texts-asking", vec![Settings, Texts], asking),
        ("clipboard-setup", vec![Settings, Clipboard], clipboard_setup),
        ("shortcuts", vec![Settings, Shortcuts], View { adds_tile: true, ..home.clone() }),
        ("shortcuts-by-hand", vec![Settings, Shortcuts], home.clone()),
        ("about", vec![Settings, About], checked(Check::Current(now - 300_000))),
        ("about-checking", vec![Settings, About], checked(Check::Checking)),
        ("about-failed", vec![Settings, About], checked(Check::Failed)),
        ("about-not-yet", vec![Settings, About], checked(Check::NotYet)),
        ("about-never", vec![Settings, About], checked(Check::Never)),
        ("about-found", vec![Settings, About], newer(Update::Available { version: version() })),
        ("about-updating", vec![Settings, About], updating.clone()),
        ("about-installing", vec![Settings, About], newer(Update::Installing { version: version() })),
        ("about-broken", vec![Settings, About], newer(Update::Failed { version: version(), message: broken.clone() })),
        ("home-found", vec![], newer(Update::Available { version: version() })),
        ("home-broken", vec![], newer(Update::Failed { version: version(), message: broken })),
        ("store-1-home", vec![], store_home),
        ("store-2-live", vec![], store_live),
        ("store-3-pcs", vec![Pcs], store.clone()),
        ("store-4-apps", vec![Settings, Notifications, Apps], store_apps),
        ("store-5-clipboard", vec![Settings, Clipboard], store.clone()),
        ("store-6-settings", vec![Settings], store),
        ("amoled-home", vec![], amoled(home.clone())),
        ("amoled-home-updating", vec![], amoled(updating.clone())),
        ("amoled-pcs", vec![Pcs], amoled(home.clone())),
        ("amoled-settings", vec![Settings], amoled(home.clone())),
        ("amoled-about", vec![Settings, About], amoled(updating)),
    ]
}

/// Made-up apps, with plain round icons; one has none.
fn apps() -> Vec<App> {
    const SIDE: usize = 84;
    let named = [
        ("a", "Calendar"),
        ("b", "Mail"),
        ("c", "Messages"),
        ("d", "My Bank"),
        ("e", "Camera"),
        ("f", "Clock"),
        ("g", "Gallery"),
        ("h", "An app with a name so long that it doesn't fit on one line"),
        ("i", "Maps"),
        ("j", "Password Vault"),
        ("k", "Tasks"),
        ("l", "Weather"),
    ];
    let icon = |index: usize| {
        let color = egui::ecolor::Hsva::new(index as f32 / named.len() as f32, 0.55, 0.85, 1.0);
        let mut image = ColorImage::filled([SIDE, SIDE], Color32::TRANSPARENT);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let from_middle = vec2(x as f32 + 0.5, y as f32 + 0.5) - vec2(SIDE as f32, SIDE as f32) / 2.0;
                let cover = (SIDE as f32 / 2.0 - from_middle.length()).clamp(0.0, 1.0);
                image[(x, y)] = Color32::from(color).gamma_multiply(cover);
            }
        }
        image
    };
    let app = |(index, (app, label)): (usize, &(&str, &str))| App {
        app: app.to_string(),
        label: label.to_string(),
        icon: (index != 5).then(|| icon(index).into()),
    };
    named.iter().enumerate().map(app).collect()
}

/// The made-up apps in the pictures for Google Play, with icons like those of real ones.
fn store_apps_list() -> Vec<App> {
    [
        ("Browser", 0xc4_6a_45, &icons::GLOBE),
        ("Files", 0x3a_7d_8f, &icons::FOLDER),
        ("Messages", 0x47_6f_b8, &icons::CHAT),
        ("Music", 0x8f_4f_80, &icons::MUSIC),
        ("My Bank", 0x4f_56_8a, &icons::SHIELD),
        ("Phone", 0x3d_8a_6a, &icons::CALL),
        ("Photos", 0x6a_5f_b0, &icons::PHOTO),
        ("Tasks", 0xc9_8a_45, &icons::CHECK),
    ]
    .map(|(name, color, icon)| App { app: name.into(), label: name.into(), icon: Some(tile(color, icon).into()) })
    .into()
}

/// An app's icon: `icon` in white on a rounded square of `color`.
fn tile(color: u32, icon: &'static Icon) -> ColorImage {
    const SIDE: f32 = 48.0;
    const SCALE: f32 = 3.0;
    let whole = Rect::from_min_size(Pos2::ZERO, vec2(SIDE, SIDE));
    let [_, red, green, blue] = color.to_be_bytes();
    let ctx = egui::Context::default();
    let mut input = egui::RawInput { screen_rect: Some(whole), ..Default::default() };
    input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(SCALE);
    let mut output = ctx.run_ui(input, |ui| icons::paint(ui.painter(), whole.shrink(12.0), icon, Color32::WHITE, 2.2));
    let mut textures = HashMap::new();
    load(&mut textures, &mut output);
    let side = (SIDE * SCALE) as usize;
    let mut picture = ColorImage::filled([side, side], Color32::from_rgb(red, green, blue));
    fill(&mut picture, &ctx, output, &textures, SCALE);
    let (half, radius) = (side as f32 / 2.0, side as f32 * 0.28);
    for y in 0..side {
        for x in 0..side {
            let from_middle = vec2(x as f32 + 0.5 - half, y as f32 + 0.5 - half).abs() - egui::Vec2::splat(half - radius);
            let cover = (radius - from_middle.max(egui::Vec2::ZERO).length()).clamp(0.0, 1.0);
            picture[(x, y)] = picture[(x, y)].gamma_multiply(cover);
        }
    }
    picture
}

/// Runs the screen until its animations are over, and draws the last picture. With `options`, those of the first PC are opened on the way.
fn draw(size: egui::Vec2, path: &[Screen], view: &View, scale: f32, options: bool) -> ColorImage {
    let ctx = egui::Context::default();
    lumen_kit::ui::theme::install(&ctx);
    lumen_kit::ui::brand::install(&ctx);
    let mut nav = Nav::default();
    let mut textures = HashMap::new();
    let mut picture = ColorImage::filled([(size.x * scale) as usize, (size.y * scale) as usize], Color32::BLACK);
    for frame in 0..24 {
        if let Some(screen) = path.get(frame) {
            nav.open(*screen, frame as f64 * 0.1);
        }
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), time: Some(frame as f64 * 0.1), ..Default::default() };
        if let (true, 6 | 7) = (options, frame) {
            let more = Id::unique(("pc-more", view.settings.pcs[0].id.as_str()));
            let pos = ctx.read_response(more).expect("the button for a PC's options").rect.center();
            let touch = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: frame == 6, modifiers: Default::default() };
            input.events = vec![egui::Event::PointerMoved(pos), touch];
        }
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
        let insets = Insets { top: 32.0, bottom: 24.0, left: 0.0, right: 0.0 };
        let mut output = ctx.run_ui(input, |ui| {
            ui::draw(ui, insets, &mut nav, view);
        });
        load(&mut textures, &mut output);
        if frame == 23 {
            fill(&mut picture, &ctx, output, &textures, scale);
        }
    }
    picture
}

/// Keeps the textures that `output` sends, or changes.
fn load(textures: &mut HashMap<TextureId, ColorImage>, output: &mut egui::FullOutput) {
    for (id, deltas) in std::mem::take(&mut output.textures_delta.set) {
        for delta in deltas {
            let ImageData::Color(image) = &delta.image;
            let Some([left, top]) = delta.pos else {
                textures.insert(id, (**image).clone());
                continue;
            };
            let whole: &mut ColorImage = textures.get_mut(&id).expect("a texture to change");
            for y in 0..image.resolution()[1] {
                for x in 0..image.resolution()[0] {
                    whole[(left + x, top + y)] = image[(x, y)];
                }
            }
        }
    }
}

/// Draws what `output` shows on `picture`.
fn fill(picture: &mut ColorImage, ctx: &egui::Context, output: egui::FullOutput, textures: &HashMap<TextureId, ColorImage>, scale: f32) {
    for clipped in ctx.tessellate(output.shapes, output.pixels_per_point) {
        if let Primitive::Mesh(mesh) = clipped.primitive {
            paint(picture, &mesh, clipped.clip_rect, textures, scale);
        }
    }
}

/// Fills the mesh's triangles, blending like the phone's graphics chip.
fn paint(picture: &mut ColorImage, mesh: &egui::Mesh, clip: Rect, textures: &HashMap<TextureId, ColorImage>, scale: f32) {
    let texture = &textures[&mesh.texture_id];
    let [width, height] = picture.resolution();
    let clip = Rect::from_min_max((clip.min.to_vec2() * scale).to_pos2(), (clip.max.to_vec2() * scale).to_pos2());
    for triangle in mesh.indices.chunks_exact(3) {
        let [a, mut b, mut c] = [0, 1, 2].map(|corner| mesh.vertices[triangle[corner] as usize]);
        let at = |vertex: egui::epaint::Vertex| vertex.pos.to_vec2() * scale;
        let mut area = (at(b) - at(a)).x * (at(c) - at(a)).y - (at(b) - at(a)).y * (at(c) - at(a)).x;
        if area == 0.0 {
            continue;
        }
        if area < 0.0 {
            std::mem::swap(&mut b, &mut c);
            area = -area;
        }
        let [pa, pb, pc] = [a, b, c].map(at);
        // A pixel on an edge belongs to the triangle right of it or below it, so two that share the edge don't both
        // fill it.
        let first = |from: egui::Vec2, to: egui::Vec2| (from.y == to.y && to.x > from.x) || to.y < from.y;
        let firsts = [first(pb, pc), first(pc, pa), first(pa, pb)];
        let bounds = Rect::from_points(&[pa.to_pos2(), pb.to_pos2(), pc.to_pos2()]).intersect(clip);
        for y in bounds.min.y.floor().max(0.0) as usize..(bounds.max.y.ceil().max(0.0) as usize).min(height) {
            for x in bounds.min.x.floor().max(0.0) as usize..(bounds.max.x.ceil().max(0.0) as usize).min(width) {
                let at = vec2(x as f32 + 0.5, y as f32 + 0.5);
                if !clip.contains(at.to_pos2()) {
                    continue;
                }
                let edge = |from: egui::Vec2, to: egui::Vec2| ((to - from).x * (at - from).y - (to - from).y * (at - from).x) / area;
                let (wa, wb, wc) = (edge(pb, pc), edge(pc, pa), edge(pa, pb));
                if [wa, wb, wc].iter().zip(firsts).any(|(weight, first)| *weight < 0.0 || (*weight == 0.0 && !first)) {
                    continue;
                }
                let uv = a.uv.to_vec2() * wa + b.uv.to_vec2() * wb + c.uv.to_vec2() * wc;
                let texel = sample(texture, uv.to_pos2());
                let channel = |index: usize| {
                    let tint = a.color.to_array()[index] as f32 * wa + b.color.to_array()[index] as f32 * wb + c.color.to_array()[index] as f32 * wc;
                    tint * texel[index] / 255.0
                };
                let (alpha, under) = (channel(3), picture[(x, y)].to_array());
                let mixed = |index: usize| (channel(index) + under[index] as f32 * (1.0 - alpha / 255.0)).round().clamp(0.0, 255.0) as u8;
                picture[(x, y)] = Color32::from_rgb(mixed(0), mixed(1), mixed(2));
            }
        }
    }
}

/// The texture's colour at `uv`, blended from the four texels around it.
fn sample(texture: &ColorImage, uv: Pos2) -> [f32; 4] {
    let at = pos2(uv.x * texture.resolution()[0] as f32 - 0.5, uv.y * texture.resolution()[1] as f32 - 0.5);
    let (left, top) = (at.x.floor(), at.y.floor());
    let mut mixed = [0.0; 4];
    for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let weight = (1.0 - (at.x - left - dx).abs()) * (1.0 - (at.y - top - dy).abs());
        let x = (left + dx).clamp(0.0, texture.resolution()[0] as f32 - 1.0) as usize;
        let y = (top + dy).clamp(0.0, texture.resolution()[1] as f32 - 1.0) as usize;
        for (sum, value) in mixed.iter_mut().zip(texture[(x, y)].to_array()) {
            *sum += value as f32 * weight;
        }
    }
    mixed
}

fn save(path: &str, image: &ColorImage) {
    let file = std::fs::File::create(path).expect("the picture");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.resolution()[0] as u32, image.resolution()[1] as u32);
    encoder.set_color(png::ColorType::Rgb);
    let pixels: Vec<u8> = image.pixels().iter().flat_map(|color| [color.r(), color.g(), color.b()]).collect();
    encoder.write_header().and_then(|mut writer| writer.write_image_data(&pixels)).expect("the picture");
}
