//! A pretend Lumen phone with Link on, for testing the PC and the browser page without a device. It answers `/info`,
//! `/link` and `/data` and serves the page the way the phone app does, with the phone's own code for the files, photos and texts, then plays a short script: hello,
//! battery, a chat notification with a reply box, a copied text, a sensitive notification, and removing the first
//! notification. It plays a song that the PC can pause and skip, and takes the calls the PC starts. It prints what the
//! PC sends, and counts the sound.
//!
//! A line typed here goes to the PC when it is a message in JSON: `{"type":"call","state":"ringing","name":"Ana"}`,
//! `{"type":"remote","do":"move","dx":40,"dy":0}`, or `{"type":"offer","files":[{"id":"a.txt","name":"a.txt"}]}` for a
//! file in its Download folder.
//!
//! It opens the PC's screen at `{"type":"desktop","data":{"type":"look"}}`, with a `screen` for another than the main one,
//! and leaves it at `{"type":"desktop","data":{"type":"leave"}}`. Meanwhile `{"type":"remote","do":"at","x":0.5,"y":0.5}` and
//! the like go to that screen. The pictures go into the file FAKE_PHONE_SEES, as raw H.264.
//!
//! With FAKE_PHONE_SPEAKER set, it asks for the PC's sound after two seconds. With FAKE_PHONE_LIVE set, it says it shares
//! its screen, though there is no picture to open. With FAKE_PHONE_SCREEN set to H.264 files, it shares those, one after
//! the other and again, at 30 pictures a second and with a tone. Give them a delimiter before each picture:
//! `ffmpeg -i in.mp4 -an -c:v libx264 -bf 0 -g 30 -bsf:v h264_metadata=aud=insert screen.h264`. With FAKE_PHONE_PICTURE set to a PNG or JPEG file, it copies that
//! picture after eight seconds, and keeps a picture copied on the PC next to it, as "<file>.from-pc". FAKE_PHONE_FOLDER
//! is the folder that stands in for its storage, a new one unless set. FAKE_PHONE_MODEL and FAKE_PHONE_LOOK (JSON, see
//! `Look`) say what it looks like. With a `wallpaper` number in the look, such as 7, the picture is `wallpaper-7.jpg` in
//! that folder. With FAKE_PHONE_ART set to a folder, it plays another script, with every kind of notification: a chat with
//! a photo, a call in an app, a download and more, and then someone calls the phone itself. It takes the pictures from
//! there: chat.png, files.png and so on for the apps, and avatar.png, photo.jpg, caller.png and cover.png.
//! FAKE_PHONE_PIN is its PIN, 123456 unless set, and FAKE_PHONE_ADDRESS is where it listens, 127.0.0.1 unless set. With FAKE_PHONE_OLD set, it asks after the PC
//! by the clock, as phones did before `features::CALM`. With FAKE_PHONE_ASLEEP set, it never asks by itself, like a phone in
//! a pocket.
//!
//! cargo run -p lumen-phone --example fake_phone -- <port> <phone id> <the PC's saved key: 64 hex> [name]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lumen::data;
use lumen::desk::{self, Ask, News, Where};
use lumen::page;
use lumen::peer::{Frame as Encoded, Happening, Peer, Place, Rates};
use lumen::pretend::Pretend;
use lumen_kit::sound::{Encoder, Layout};
use lumen_link::greet::{welcome, Private, Welcomer};
use lumen_link::message::{base64, features, Action, Call, CallAction, CallState, Clip, Hello, Kind, Media, MediaAction, Notification, Player, Progress, Role, Status};
use lumen_link::pulse::{Beat, Pulse};
use lumen_link::secure::{codes, Paired, Pairing};
use lumen_link::{link_key, Channel, Hand, Message, Saved, Who};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::WebSocketStream;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [port, id, key, rest @ ..] = args.as_slice() else {
        eprintln!("usage: fake_phone <port> <phone id> <key: 64 hex> [name]");
        std::process::exit(2);
    };
    link_key(key).expect("the key is 64 lowercase hex digits");
    let name = rest.first().cloned().unwrap_or_else(|| "Fake phone".into());
    let folder = std::env::var_os("FAKE_PHONE_FOLDER").map_or_else(|| std::env::temp_dir().join(format!("lumen-fake-phone-{port}")), PathBuf::from);
    let phone = Pretend::new(&folder);
    println!("its storage is {}", folder.display());
    let typed = broadcast::channel(64).0;
    let lines = typed.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok).filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str::<Message>(&line) {
                Ok(message) if message != Message::Unknown => drop(lines.send(message)),
                Ok(_) => println!("no such message"),
                Err(error) => println!("not a message: {error}"),
            }
        }
    });
    let song = Arc::new(Mutex::new(Song { track: 0, playing: false }));
    let address = std::env::var("FAKE_PHONE_ADDRESS").unwrap_or_else(|_| "127.0.0.1".into());
    let listener = TcpListener::bind((address.as_str(), port.parse::<u16>().expect("a port"))).await.expect("bind");
    println!("fake phone {id} ({name}) on {address}:{port}");
    loop {
        let (stream, _) = listener.accept().await.expect("accept");
        let (id, key, name, phone, song, typed) = (id.clone(), key.clone(), name.clone(), Arc::clone(&phone), Arc::clone(&song), typed.subscribe());
        tokio::spawn(async move {
            if let Err(error) = serve(stream, &id, &name, &key, phone, song, typed).await {
                println!("connection ended: {error}");
            }
        });
    }
}

/// What the pretend phone plays.
struct Song {
    track: usize,
    playing: bool,
}

const TRACKS: [(&str, u64); 3] = [("Bright Morning", 214_000), ("Down by the River", 187_000), ("Last Train", 251_000)];

impl Song {
    fn media(&self) -> Message {
        let (title, length) = TRACKS[self.track];
        let player = Player {
            id: "music".into(),
            app: "Music".into(),
            title: title.into(),
            artist: "The Rivers".into(),
            playing: self.playing,
            position: Some(30_000),
            length: Some(length),
            next: true,
            previous: true,
            seek: true,
            cover: std::env::var("FAKE_PHONE_ART").ok().and_then(|art| file(&art, "cover.png")),
        };
        Message::Media(Media { players: vec![player] })
    }

    fn act(&mut self, action: MediaAction) {
        match action {
            MediaAction::Play => self.playing = true,
            MediaAction::Pause => self.playing = false,
            MediaAction::Next => self.track = (self.track + 1) % TRACKS.len(),
            MediaAction::Previous => self.track = (self.track + TRACKS.len() - 1) % TRACKS.len(),
            MediaAction::Seek | MediaAction::Unknown => {}
        }
    }
}

/// Shares the pictures in the files, separated by commas, with a viewer.
async fn share(mut line: Private<WebSocketStream<TcpStream>>, id: &str, name: &str, key: &str, files: &str) -> Result<(), String> {
    let hello = line.hear::<Value>().await?.ok_or("the viewer said nothing")?;
    println!("a viewer: {hello}");
    let mut pictures: Vec<Arc<[u8]>> = Vec::new();
    for file in files.split(',') {
        let data = std::fs::read(file).map_err(|error| format!("{file}: {error}"))?;
        let mut starts: Vec<usize> = (0..data.len().saturating_sub(4)).filter(|&at| data[at..at + 4] == [0, 0, 0, 1] && data[at + 4] & 0x1f == 9).collect();
        starts.push(data.len());
        pictures.extend(starts.windows(2).map(|range| Arc::from(&data[range[0]..range[1]])));
    }
    let mut welcome = json!({ "type": "welcome", "device": name, "id": id, "codec": "H.264", "sound": true, "saved": true });
    if hello["remember"] == true {
        welcome["key"] = json!(key);
    }
    line.say(&welcome).await?;
    let rates = Rates { min: 4_000_000, start: 20_000_000, max: 40_000_000 };
    let (mut peer, offer) = Peer::new(Place::Here(&[std::net::Ipv4Addr::LOCALHOST.into()]), true, rates).await?;
    line.say(&offer).await?;
    let mut encoder = Encoder::new(Layout::Stereo, 128_000).ok_or("no Opus encoder")?;
    let (start, mut shown, mut heard) = (tokio::time::Instant::now(), 0u64, 0u64);
    while !peer.ended {
        let mut open = false;
        let wake = peer.drive(&mut |happening| match happening {
            Happening::ControlOpen => open = true,
            Happening::Connected => println!("the viewer watches"),
            Happening::Keyframe => println!("the viewer asks for a key frame"),
            Happening::Control(message) => println!("from the viewer: {message}"),
            _ => {}
        });
        if open {
            peer.send_control(&json!({ "type": "control", "state": "on" }));
        }
        let picture_at = start + Duration::from_micros(shown * 1_000_000 / 30);
        let sound_at = start + Duration::from_millis(heard * 20);
        tokio::select! {
            packet = peer.packets.recv() => peer.receive(packet.ok_or("no network")?),
            message = line.hear::<Value>() => {
                let Some(message) = message? else { continue };
                match message["type"].as_str() {
                    Some("answer") => peer.accept_answer(&message)?,
                    Some("ice") => peer.add_candidate(&message),
                    Some("bye") => return Ok(()),
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(picture_at) => {
                let data = Arc::clone(&pictures[shown as usize % pictures.len()]);
                let keyframe = (0..data.len().saturating_sub(3)).any(|at| data[at..at + 3] == [0, 0, 1] && data[at + 3] & 0x1f == 5);
                peer.send_frame(&Encoded { data, keyframe, time_us: shown * 1_000_000 / 30 });
                shown += 1;
            }
            _ = tokio::time::sleep_until(sound_at) => {
                // Half a second of tone, and half a second of quiet.
                let loud = if heard / 25 % 2 == 0 { 6_000.0 } else { 0.0 };
                let samples: Vec<i16> = (0..1_920).map(|sample| (((heard * 960 + sample / 2) as f32 * 0.0576).sin() * loud) as i16).collect();
                if let Some(packet) = encoder.encode(&samples) {
                    peer.send_sound(&packet, heard * 960);
                }
                heard += 1;
            }
            _ = tokio::time::sleep_until(wake.into()) => peer.tick(),
        }
    }
    Ok(())
}

fn is_live() -> bool {
    std::env::var_os("FAKE_PHONE_LIVE").is_some() || std::env::var_os("FAKE_PHONE_SCREEN").is_some()
}

async fn serve(
    mut stream: TcpStream,
    id: &str,
    name: &str,
    saved_key: &str,
    phone: Arc<Pretend>,
    song: Arc<Mutex<Song>>,
    mut typed: broadcast::Receiver<Message>,
) -> Result<(), String> {
    // The phone keeps only the hash of the key it gave the PC, and that hash is what the handshake proves.
    let saved = [Saved { pc: "pc".into(), key: link_key(saved_key).ok_or("no key")?, fresh: false }];
    let pin = std::env::var("FAKE_PHONE_PIN").unwrap_or_else(|_| "123456".into());
    let mut head = [0u8; 64];
    let read = stream.peek(&mut head).await.map_err(|error| error.to_string())?;
    let line = String::from_utf8_lossy(&head[..read]).to_string();
    if line.starts_with("GET /info") {
        let mut buffer = vec![0u8; 4096];
        let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer).await;
        let live = is_live();
        let body = format!(r#"{{"app":"lumen","name":"{name}","id":"{id}","live":{live},"link":1,"pair":true}}"#);
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        stream.write_all(response.as_bytes()).await.map_err(|error| error.to_string())?;
        return Ok(());
    }
    if let (true, Ok(files)) = (line.starts_with("GET /signal"), std::env::var("FAKE_PHONE_SCREEN")) {
        let mut ws = tokio_tungstenite::accept_async(stream).await.map_err(|error| error.to_string())?;
        let phone_side = Welcomer { phone_id: id, saved: &saved, pin: Some(&pin) };
        let judge = |right: bool| right.then_some(()).ok_or_else(|| Hand::refusal(codes::BAD_PIN));
        let (who, session) = welcome(&mut ws, Channel::Screen, phone_side, judge).await?;
        println!("a viewer proved to be {who:?}");
        return share(Private::new(ws, session), id, name, saved_key, &files).await;
    }
    if line.starts_with("GET /data") {
        let mut ws = tokio_tungstenite::accept_async(stream).await.map_err(|error| error.to_string())?;
        let (_, session) = data::admit(&mut ws, id, &saved).await.ok_or("the PC's key is another one")?;
        return data::serve(&mut ws, session, phone, "PC").await;
    }
    if !line.starts_with("GET /link") {
        if let Some(file) = line.split(' ').nth(1).and_then(page::asset) {
            let mut request = [0u8; 4096];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut request).await;
            let answer = [page::head("200 OK", file.kind, file.body.len()).as_bytes(), file.body].concat();
            return stream.write_all(&answer).await.map_err(|error| error.to_string());
        }
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        return Ok(());
    }
    let mut ws = tokio_tungstenite::accept_async(stream).await.map_err(|error| error.to_string())?;
    let phone_side = Welcomer { phone_id: id, saved: &saved, pin: Some(&pin) };
    let judge = |right: bool| right.then_some(()).ok_or_else(|| Hand::refusal(codes::BAD_PIN));
    let (who, mut session) = welcome(&mut ws, Channel::Link, phone_side, judge).await?;
    if who == Who::Guest {
        let mut line = Private::new(ws, session);
        let pairing = line.hear::<Pairing>().await?.ok_or("no word who to save")?;
        println!("paired with {pairing:?}");
        return line.say(&Paired { key: saved_key.into() }).await;
    }
    println!("linked: {who:?}");

    let chat = Notification {
        key: "0|com.example.chat|7|null|10001".into(),
        app: "com.example.chat".into(),
        app_name: "Chat".into(),
        title: "Ana".into(),
        text: "Are we still on for lunch at 1?".into(),
        time: 0,
        actions: vec![
            Action { id: "read".into(), title: "Mark as read".into(), ..Default::default() },
            Action { id: "reply".into(), title: "Reply".into(), reply: true, ..Default::default() },
        ],
        ..Default::default()
    };
    let code = Notification {
        key: "0|com.example.bank|1|null|10002".into(),
        app: "com.example.bank".into(),
        app_name: "Bank".into(),
        sensitive: true,
        ..Default::default()
    };
    let picture = std::env::var("FAKE_PHONE_PICTURE").ok();
    let mut features = [
        features::NOTIFICATIONS,
        features::CLIPBOARD,
        features::STATUS,
        features::RING,
        features::SPEAKER,
        features::FILES,
        features::LINKS,
        features::PHOTOS,
        features::STORAGE,
        features::TEXTS,
        features::MEDIA,
        features::CALLS,
        features::DIAL,
    ]
    .map(String::from)
    .to_vec();
    if picture.is_some() {
        features.push(features::PICTURES.into());
    }
    let calm = std::env::var_os("FAKE_PHONE_OLD").is_none();
    if calm {
        features.push(features::CALM.into());
    }
    let asleep = std::env::var_os("FAKE_PHONE_ASLEEP").is_some();
    let script: Vec<(u64, Message)> = vec![
        (
            0,
            Message::Hello(Hello {
                name: name.to_string(),
                model: std::env::var("FAKE_PHONE_MODEL").unwrap_or_else(|_| "Fake Phone 1".into()),
                system: "Android 14".into(),
                app: "1.2.1".into(),
                features,
                look: std::env::var("FAKE_PHONE_LOOK").ok().map(|look| serde_json::from_str(&look).expect("FAKE_PHONE_LOOK is a Look")),
            }),
        ),
        (0, Message::Status(Status { battery: Some(76), charging: true, dnd: false, ..Status::default() })),
        (0, song.lock().unwrap().media()),
    ];
    let mut script = script;
    if let Ok(art) = std::env::var("FAKE_PHONE_ART") {
        script.extend(every_kind(&art));
    } else {
        script.extend([
            (3, Message::Notification(chat.clone())),
            (6, Message::Clip(Clip::text("Copied on the fake phone", false))),
            (9, Message::Notification(code)),
            (12, Message::Status(Status { battery: Some(75), charging: false, dnd: true, ..Status::default() })),
            (40, Message::NotificationRemoved { key: chat.key.clone() }),
        ]);
    }
    if std::env::var_os("FAKE_PHONE_SPEAKER").is_some() {
        script.insert(3, (2, Message::Speaker { on: true }));
    }
    if let Some(path) = &picture {
        let file = std::fs::read(path).expect("FAKE_PHONE_PICTURE is a file");
        script.push((8, Message::Clip(Clip::picture(&file, false).expect("FAKE_PHONE_PICTURE is a PNG or JPEG, not too large"))));
        script.sort_by_key(|(at, _)| *at);
    }
    let start = tokio::time::Instant::now();
    let mut script = script.into_iter().peekable();
    let (mut packets, mut size) = (0u32, 0usize);
    let mut pulse = Pulse::new(Instant::now());
    let (say, mut said) = tokio::sync::mpsc::unbounded_channel::<Message>();
    let mut looking: Option<Looking> = None;
    loop {
        let next_at = script.peek().map(|(at, _)| start + Duration::from_secs(*at)).unwrap_or(start + Duration::from_secs(86_400));
        tokio::select! {
            frame = ws.next() => match frame.inspect(|_| pulse.heard(Instant::now())) {
                Some(Ok(Frame::Binary(bytes))) => match session.open(&bytes) {
                    Ok(Message::Ping) => {
                        ws.send(Frame::binary(session.seal(&Message::Pong))).await.map_err(|error| error.to_string())?;
                        pulse.sent(Instant::now(), false);
                    }
                    Ok(Message::Pong) => pulse.answered(),
                    Ok(Message::Hello(hello)) if calm && hello.can(features::CALM) => {
                        println!("from PC: {hello:?}");
                        pulse.calm(if asleep { Duration::from_secs(86_400) } else { lumen_link::PHONE_CALM_FOR });
                        let live = Message::Live { on: is_live() };
                        ws.send(Frame::binary(session.seal(&live))).await.map_err(|error| error.to_string())?;
                    }
                    Ok(Message::Sound { data, .. }) => {
                        packets += 1;
                        size += data.len();
                        if packets % 50 == 0 {
                            println!("from PC: {packets} sound packets, {size} bytes");
                        }
                    }
                    Ok(Message::Clip(clip)) if clip.picture.is_some() => {
                        let file = clip.picture_file().ok_or("the PC's picture is none")?;
                        println!("from PC: a picture, {} bytes", file.len());
                        if let Some(path) = &picture {
                            std::fs::write(format!("{path}.from-pc"), file).map_err(|error| error.to_string())?;
                        }
                    }
                    Ok(Message::Desktop { data }) => {
                        println!("from PC: {}", data["type"]);
                        if let Some(looking) = looking.as_ref().filter(|looking| data["session"] == looking.session) {
                            let _ = looking.pc.send(data);
                        }
                    }
                    Ok(message) => {
                        println!("from PC: {message:?}");
                        let answer = match message {
                            Message::MediaDo { action, .. } => {
                                let mut song = song.lock().unwrap();
                                song.act(action);
                                Some(song.media())
                            }
                            Message::Dial { number } => Some(Message::Call(Call { state: CallState::Active, number: Some(number), name: None })),
                            Message::CallDo { action: CallAction::Answer } => {
                                Some(Message::Call(Call { state: CallState::Active, number: None, name: Some("Ana Pereira".into()) }))
                            }
                            Message::CallDo { action: CallAction::End } => Some(Message::Call(Call::default())),
                            _ => None,
                        };
                        if let Some(answer) = answer {
                            ws.send(Frame::binary(session.seal(&answer))).await.map_err(|error| error.to_string())?;
                        }
                    }
                    Err(error) => return Err(error.to_string()),
                },
                Some(Ok(Frame::Close(_))) | None => return Ok(()),
                Some(Ok(_)) => {}
                Some(Err(error)) => return Err(error.to_string()),
            },
            _ = tokio::time::sleep_until(next_at) => {
                let (_, message) = script.next().unwrap();
                match &message {
                    Message::Clip(clip) if clip.picture.is_some() => println!("to PC: a picture"),
                    message => println!("to PC: {message:?}"),
                }
                ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
                pulse.sent(Instant::now(), true);
            }
            Ok(message) = typed.recv() => {
                match (&message, &looking) {
                    (Message::Desktop { data }, _) => {
                        looking = (data["type"] == "look").then(|| Looking::open(data["screen"].as_str().map(str::to_string), say.clone()));
                        continue;
                    }
                    (Message::Remote(what), Some(looking)) => {
                        looking.asks.try_send(Ask::Touch(what.clone())).map_err(|_| "screen control queue closed or full".to_owned())?;
                        continue;
                    }
                    _ => println!("to PC: {message:?}"),
                }
                ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
                pulse.sent(Instant::now(), true);
            }
            Some(message) = said.recv() => {
                ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
                pulse.sent(Instant::now(), true);
            }
            _ = tokio::time::sleep_until(pulse.next().into()) => match pulse.beat(Instant::now()) {
                Some(Beat::Ask) => {
                    ws.send(Frame::binary(session.seal(&Message::Ping))).await.map_err(|error| error.to_string())?;
                    pulse.asked(Instant::now(), pulse.answer_within());
                }
                Some(gone) => return Err(format!("the PC is gone: {gone:?}")),
                None => {}
            }
        }
    }
}

/// The PC's screen, open on this pretend phone.
struct Looking {
    session: u64,
    pc: tokio::sync::mpsc::UnboundedSender<serde_json::Value>,
    asks: tokio::sync::mpsc::Sender<Ask>,
}

impl Looking {
    fn open(screen: Option<String>, say: tokio::sync::mpsc::UnboundedSender<Message>) -> Looking {
        static SESSIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let session = SESSIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ((pc, said), (asks, asked)) = (tokio::sync::mpsc::unbounded_channel(), tokio::sync::mpsc::channel(desk::ASK_QUEUE_CAPACITY));
        // Not one that keeps the session going.
        let keyframe = asks.downgrade();
        tokio::spawn(async move {
            let say = move |mut data: serde_json::Value| {
                data["session"] = session.into();
                let _ = say.send(Message::Desktop { data });
            };
            let mut file = std::env::var("FAKE_PHONE_SEES").ok().and_then(|path| std::fs::File::create(path).ok());
            let (mut pictures, mut bytes, since) = (0u32, 0usize, Instant::now());
            let tell = |news| match news {
                News::Waits => println!("screen: the PC asks its person"),
                News::Welcome(screens) => println!("screen: {screens:?}"),
                News::Shows(id, _) => println!("screen: shows {id}"),
                News::Live => println!("screen: live"),
                News::Picture(data, whole) => {
                    (pictures, bytes) = (pictures + 1, bytes + data.len());
                    if let Some(asks) = keyframe.upgrade().filter(|_| !whole) {
                        let _ = asks.try_send(Ask::Keyframe);
                    }
                    if let Some(file) = &mut file {
                        let _ = std::io::Write::write_all(file, &data);
                    }
                    if pictures % 30 == 1 {
                        println!("screen: {pictures} pictures, {bytes} bytes after {:?}", since.elapsed());
                    }
                }
                News::Keyboard(_) => {}
            };
            let place = Where::Here(vec![[127, 0, 0, 1].into()]);
            println!("screen: over, {}", desk::look(place, screen, say, said, asked, || true, tell).await);
        });
        Looking { session, pc, asks }
    }
}

/// A picture from the folder `art`, as messages carry it.
fn file(art: &str, name: &str) -> Option<String> {
    std::fs::read(format!("{art}/{name}")).ok().map(|file| base64::encode(&file))
}

/// Notifications of every kind, with pictures from the folder `art`.
fn every_kind(art: &str) -> Vec<(u64, Message)> {
    let file = |name: &str| file(art, name);
    let action = |id: &str, title: &str| Action { id: id.into(), title: title.into(), ..Default::default() };
    let note = |id: u32, app: &str, title: &str, text: &str| Notification {
        key: format!("0|com.example.{app}|{id}|null|10001"),
        app: format!("com.example.{app}"),
        app_name: app[..1].to_uppercase() + &app[1..],
        title: title.into(),
        text: text.into(),
        icon: file(&format!("{app}.png")),
        ..Default::default()
    };
    let reply = || Action { reply: true, ..action("reply", "Reply") };
    let download = |percent: u8| Notification {
        kind: Kind::Live,
        progress: Some(Progress { percent: Some(percent) }),
        silent: true,
        actions: vec![action("0", "Cancel")],
        ..note(4, "files", "holiday-videos.zip", &format!("{} MB of 240 MB", u32::from(percent) * 240 / 100))
    };
    let chat = Notification { avatar: file("avatar.png"), actions: vec![action("read", "Mark as read"), reply()], ..note(1, "chat", "Ana", "Are we still on for lunch at 1?") };
    let photo = Notification { picture: file("photo.jpg"), text: "Look at this view!".into(), ..chat.clone() };
    let mail = Notification {
        about: "work".into(),
        actions: vec![action("0", "Archive"), reply()],
        ..note(2, "mail", "Rui Costa", "Agenda for Thursday\nHi all, here is what I would like to go through on Thursday: the budget for next year, who joins the new team, and when we move to the new office. Please add anything I forgot before tomorrow evening.")
    };
    let call = Notification {
        kind: Kind::Ringing,
        avatar: file("caller.png"),
        actions: vec![Action { role: Role::End, ..action("0", "Decline") }, Action { role: Role::Answer, ..action("1", "Answer") }],
        ..note(5, "talk", "Marta Lopes", "Incoming video call")
    };
    let code = Notification { sensitive: true, ..note(6, "bank", "", "") };
    let mut script = vec![
        (2, Message::Notification(chat)),
        (3, Message::Notification(mail)),
        (5, Message::Notification(photo)),
        (12, Message::Notification(code)),
        (14, Message::Notification(call.clone())),
        (24, Message::NotificationRemoved { key: call.key }),
        (27, Message::Call(Call { state: CallState::Ringing, number: Some("+351 912 345 678".into()), name: Some("Ana Pereira".into()) })),
    ];
    script.extend((0..20).map(|step| (2 + 2 * step, Message::Notification(download(step as u8 * 5)))));
    script.sort_by_key(|(at, _)| *at);
    script
}
