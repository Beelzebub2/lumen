//! A pretend Lumen phone with Link on, for testing the PC without a device. It answers `/info` and `/link` the
//! way the phone app does, then plays a short script: hello, battery, a chat notification with a reply box, a
//! copied text, a sensitive notification, and removing the first notification. It prints what the PC sends, and counts
//! the sound. With FAKE_PHONE_SPEAKER set, it asks for the PC's sound after two seconds. With FAKE_PHONE_LIVE set, it
//! says it shares its screen, though there is no picture to open. With FAKE_PHONE_PICTURE set to a PNG or JPEG file, it
//! copies that picture after eight seconds, and keeps a picture copied on the PC next to it, as "<file>.from-pc".
//! FAKE_PHONE_MODEL and FAKE_PHONE_LOOK (JSON, see `Look`) say what it looks like. With FAKE_PHONE_ART set to a folder, it
//! plays another script, with every kind of notification: a chat with a photo, a call, a player, a download and more. It
//! takes their pictures from there: chat.png, music.png and so on for the apps, and avatar.png, photo.jpg, caller.png,
//! cover.png, previous.png, pause.png and next.png.
//!
//! cargo run -p lumen-link --example fake_phone -- <port> <phone id> <the PC's saved key: 64 hex> [name]

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use lumen_link::message::{base64, features, Action, Clip, Hello, Kind, Notification, Progress, Role, Status};
use lumen_link::{link_key, Hand, Message, PhoneHandshake};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message as Frame;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [port, id, key, rest @ ..] = args.as_slice() else {
        eprintln!("usage: fake_phone <port> <phone id> <key: 64 hex> [name]");
        std::process::exit(2);
    };
    // The phone keeps only the hash of the key it gave the PC, and that hash is what the link proves.
    let key: [u8; 32] = link_key(key).expect("the key is 64 lowercase hex digits");
    let name = rest.first().cloned().unwrap_or_else(|| "Fake phone".into());
    let listener = TcpListener::bind(("127.0.0.1", port.parse::<u16>().expect("a port"))).await.expect("bind");
    println!("fake phone {id} ({name}) on 127.0.0.1:{port}");
    loop {
        let (stream, _) = listener.accept().await.expect("accept");
        let (id, name) = (id.clone(), name.clone());
        tokio::spawn(async move {
            if let Err(error) = serve(stream, &id, &name, key).await {
                println!("connection ended: {error}");
            }
        });
    }
}

async fn serve(mut stream: TcpStream, id: &str, name: &str, key: [u8; 32]) -> Result<(), String> {
    let mut head = [0u8; 64];
    let read = stream.peek(&mut head).await.map_err(|error| error.to_string())?;
    let line = String::from_utf8_lossy(&head[..read]).to_string();
    if line.starts_with("GET /info") {
        let mut buffer = vec![0u8; 4096];
        let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer).await;
        let live = std::env::var_os("FAKE_PHONE_LIVE").is_some();
        let body = format!(r#"{{"app":"lumen","name":"{name}","id":"{id}","live":{live},"link":1}}"#);
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        stream.write_all(response.as_bytes()).await.map_err(|error| error.to_string())?;
        return Ok(());
    }
    if !line.starts_with("GET /link") {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        return Ok(());
    }
    let mut ws = tokio_tungstenite::accept_async(stream).await.map_err(|error| error.to_string())?;
    let (handshake, challenge) = PhoneHandshake::start(id);
    ws.send(Frame::text(serde_json::to_string(&challenge).unwrap())).await.map_err(|error| error.to_string())?;
    let hello: Hand = match ws.next().await {
        Some(Ok(Frame::Text(text))) => serde_json::from_str(text.as_str()).map_err(|error| error.to_string())?,
        other => return Err(format!("no hello: {other:?}")),
    };
    let (pc, ok, mut session) = match handshake.finish(&hello, |_| Some(key)) {
        Ok(done) => done,
        Err(refusal) => {
            ws.send(Frame::text(serde_json::to_string(&refusal).unwrap())).await.ok();
            return Err(format!("refused: {refusal:?}"));
        }
    };
    ws.send(Frame::text(serde_json::to_string(&ok).unwrap())).await.map_err(|error| error.to_string())?;
    println!("linked PC {pc}");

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
    let mut features = [features::NOTIFICATIONS, features::CLIPBOARD, features::STATUS, features::RING, features::SPEAKER].map(String::from).to_vec();
    if picture.is_some() {
        features.push(features::PICTURES.into());
    }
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
        (0, Message::Status(Status { battery: Some(76), charging: true, dnd: false })),
    ];
    let mut script = script;
    if let Ok(art) = std::env::var("FAKE_PHONE_ART") {
        script.extend(every_kind(&art));
    } else {
        script.extend([
            (3, Message::Notification(chat.clone())),
            (6, Message::Clip(Clip::text("Copied on the fake phone", false))),
            (9, Message::Notification(code)),
            (12, Message::Status(Status { battery: Some(75), charging: false, dnd: true })),
            (40, Message::NotificationRemoved { key: chat.key.clone() }),
        ]);
    }
    if std::env::var_os("FAKE_PHONE_SPEAKER").is_some() {
        script.insert(2, (2, Message::Speaker { on: true }));
    }
    if let Some(path) = &picture {
        let file = std::fs::read(path).expect("FAKE_PHONE_PICTURE is a file");
        script.push((8, Message::Clip(Clip::picture(&file, false).expect("FAKE_PHONE_PICTURE is a PNG or JPEG, not too large"))));
        script.sort_by_key(|(at, _)| *at);
    }
    let start = tokio::time::Instant::now();
    let mut script = script.into_iter().peekable();
    let (mut packets, mut size) = (0u32, 0usize);
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    loop {
        let next_at = script.peek().map(|(at, _)| start + Duration::from_secs(*at)).unwrap_or(start + Duration::from_secs(86_400));
        tokio::select! {
            frame = ws.next() => match frame {
                Some(Ok(Frame::Binary(bytes))) => match session.open(&bytes) {
                    Ok(Message::Ping) => {
                        ws.send(Frame::binary(session.seal(&Message::Pong))).await.map_err(|error| error.to_string())?;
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
                    Ok(message) => println!("from PC: {message:?}"),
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
            }
            _ = ping.tick() => {
                ws.send(Frame::binary(session.seal(&Message::Ping))).await.map_err(|error| error.to_string())?;
            }
        }
    }
}

/// Notifications of every kind, with pictures from the folder `art`.
fn every_kind(art: &str) -> Vec<(u64, Message)> {
    let file = |name: &str| std::fs::read(format!("{art}/{name}")).ok().map(|file| base64::encode(&file));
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
    let player = Notification {
        kind: Kind::Player,
        silent: true,
        avatar: file("cover.png"),
        actions: ["Previous", "Pause", "Next"]
            .iter()
            .enumerate()
            .map(|(index, title)| Action { icon: file(&format!("{}.png", title.to_lowercase())), ..action(&index.to_string(), title) })
            .collect(),
        ..note(3, "music", "Northern Lights", "The Quiet Hours")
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
        ..note(5, "phone", "Marta Lopes", "Incoming call")
    };
    let code = Notification { sensitive: true, ..note(6, "bank", "", "") };
    let mut script = vec![
        (1, Message::Notification(player)),
        (2, Message::Notification(chat)),
        (3, Message::Notification(mail)),
        (5, Message::Notification(photo)),
        (12, Message::Notification(code)),
        (14, Message::Notification(call.clone())),
        (24, Message::NotificationRemoved { key: call.key }),
    ];
    script.extend((0..20).map(|step| (2 + 2 * step, Message::Notification(download(step as u8 * 5)))));
    script.sort_by_key(|(at, _)| *at);
    script
}
