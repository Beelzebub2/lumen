//! A pretend Lumen PC, for testing a phone's Link without the desktop app. It links to the phone at the given
//! address, asks for everything, optionally puts a text on the phone's clipboard, and prints what the phone sends
//! for a while. FAKE_PC_PICTURE names a PNG or JPEG file to put on the phone's clipboard, and pictures copied on the
//! phone are saved in the folder FAKE_PC_PICTURES names. With FAKE_PC_DISMISS set to a title, it dismisses each
//! notification with that title. With FAKE_PC_SOUND set to a file of Opus packets (20 ms each, every one after its
//! length as a little-endian u16), it makes the phone its speaker and plays the file over and over; FAKE_PC_CHANNELS
//! says how many channels it has. With FAKE_PC_OLD set, it asks after the phone by the clock, as PCs did before
//! `features::CALM`.
//!
//! cargo run -p lumen-link --example fake_pc -- <host:port> <phone id> <PC id> <saved key: 64 hex> [seconds] [clip text]

use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use lumen_link::message::{base64, features, Clip, Hello, Wants};
use lumen_link::pulse::{Beat, Pulse, ANSWER_WITHIN};
use lumen_link::{link_key, Hand, Message, PcHandshake};
use tokio_tungstenite::tungstenite::Message as Frame;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [address, phone, pc, key, rest @ ..] = args.as_slice() else {
        eprintln!("usage: fake_pc <host:port> <phone id> <PC id> <key: 64 hex> [seconds] [clip text]");
        std::process::exit(2);
    };
    let key = link_key(key).expect("the key is 64 lowercase hex digits");
    let seconds: u64 = rest.first().and_then(|text| text.parse().ok()).unwrap_or(20);
    let clip = rest.get(1).cloned();
    if let Err(error) = run(address, phone, pc, key, seconds, clip).await {
        println!("link ended: {error}");
        std::process::exit(1);
    }
}

async fn run(address: &str, phone: &str, pc: &str, key: [u8; 32], seconds: u64, clip: Option<String>) -> Result<(), String> {
    let url = format!("ws://{address}{}", lumen_link::PATH);
    let (mut ws, _) = tokio_tungstenite::connect_async(url.as_str()).await.map_err(|error| error.to_string())?;
    let challenge: Hand = match ws.next().await {
        Some(Ok(Frame::Text(text))) => serde_json::from_str(text.as_str()).map_err(|error| error.to_string())?,
        other => return Err(format!("no challenge: {other:?}")),
    };
    if let Hand::Error { code, .. } = &challenge {
        return Err(format!("refused: {code}"));
    }
    let (handshake, hello) = PcHandshake::answer(&challenge, phone, pc, key).map_err(|error| format!("{error:?}"))?;
    ws.send(Frame::text(serde_json::to_string(&hello).unwrap())).await.map_err(|error| error.to_string())?;
    let reply: Hand = match ws.next().await {
        Some(Ok(Frame::Text(text))) => serde_json::from_str(text.as_str()).map_err(|error| error.to_string())?,
        other => return Err(format!("no reply: {other:?}")),
    };
    let mut session = handshake.finish(&reply).map_err(|error| format!("{error:?}"))?;
    println!("linked to {phone}");
    let calm = std::env::var_os("FAKE_PC_OLD").is_none();
    let can = [features::SPEAKER, features::PICTURES].into_iter().chain(calm.then_some(features::CALM));
    let hello = Message::Hello(Hello { name: "Fake PC".into(), features: can.map(String::from).collect(), ..Default::default() });
    ws.send(Frame::binary(session.seal(&hello))).await.map_err(|error| error.to_string())?;
    let wants = Message::Wants(Wants { notifications: true, clipboard: true, status: true, pictures: true, calls: true, live: true });
    ws.send(Frame::binary(session.seal(&wants))).await.map_err(|error| error.to_string())?;
    if let Some(text) = clip {
        let message = Message::Clip(Clip::text(text, false));
        ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
        println!("sent a clip");
    }
    if let Ok(path) = std::env::var("FAKE_PC_PICTURE") {
        let clip = Clip::picture(&std::fs::read(path).expect("the picture"), false).expect("a PNG or JPEG that is small enough");
        ws.send(Frame::binary(session.seal(&Message::Clip(clip)))).await.map_err(|error| error.to_string())?;
        println!("sent a picture");
    }
    let pictures = std::env::var("FAKE_PC_PICTURES").ok();
    let mut saved = 0;
    let sound = std::env::var("FAKE_PC_SOUND").ok().map(|path| packets(&std::fs::read(path).expect("the sound file")));
    if sound.is_some() {
        ws.send(Frame::binary(session.seal(&Message::Speaker { on: true }))).await.map_err(|error| error.to_string())?;
    }
    let channels = std::env::var("FAKE_PC_CHANNELS").map_or(2, |text| text.parse().expect("a number of channels"));
    let mut playing = sound.is_some();
    let sound = sound.unwrap_or_default();
    let mut next_packet = sound.iter().cycle();
    let mut clock = tokio::time::interval(Duration::from_millis(20));
    let dismiss = std::env::var("FAKE_PC_DISMISS").ok();
    let mut pulse = Pulse::new(Instant::now());
    let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
    loop {
        let frame = tokio::select! {
            frame = tokio::time::timeout_at(until, ws.next()) => frame,
            _ = clock.tick(), if playing => {
                if let Some(data) = next_packet.next() {
                    ws.send(Frame::binary(session.seal(&Message::Sound { data: data.clone(), channels }))).await.map_err(|error| error.to_string())?;
                }
                continue;
            }
            _ = tokio::time::sleep_until(pulse.next().into()) => {
                match pulse.beat(Instant::now()) {
                    Some(Beat::Ask) => {
                        ws.send(Frame::binary(session.seal(&Message::Ping))).await.map_err(|error| error.to_string())?;
                        pulse.asked(Instant::now(), ANSWER_WITHIN);
                    }
                    Some(gone) => return Err(format!("the phone is gone: {gone:?}")),
                    None => {}
                }
                continue;
            }
        };
        pulse.heard(Instant::now());
        let frame = match frame {
            Err(_) => break,
            Ok(Some(Ok(Frame::Binary(bytes)))) => bytes,
            Ok(Some(Ok(Frame::Close(_)))) | Ok(None) => return Err("the phone closed the link".into()),
            Ok(Some(Err(error))) => return Err(error.to_string()),
            Ok(Some(Ok(_))) => continue,
        };
        let message = session.open(&frame).map_err(|error| format!("{error:?}"))?;
        match &message {
            Message::Notification(notification) => {
                let mut shown = notification.clone();
                let icon = shown.icon.take().map(|icon| format!(" icon {} chars", icon.len())).unwrap_or_default();
                println!("got {shown:?}{icon}");
                if dismiss.as_deref() == Some(notification.title.as_str()) {
                    let message = Message::Dismiss { key: notification.key.clone() };
                    ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
                    println!("dismissed {}", notification.key);
                }
            }
            Message::Clip(clip) if clip.picture.is_some() => {
                let file = clip.picture_file().ok_or("the phone sent a broken picture")?;
                println!("got a picture, {} bytes", file.len());
                if let Some(folder) = &pictures {
                    saved += 1;
                    let kind = if file.starts_with(b"\x89PNG") { "png" } else { "jpg" };
                    std::fs::write(format!("{folder}/{saved}.{kind}"), &file).map_err(|error| error.to_string())?;
                }
            }
            Message::Ping => {
                ws.send(Frame::binary(session.seal(&Message::Pong))).await.map_err(|error| error.to_string())?;
                pulse.sent(Instant::now(), false);
            }
            Message::Pong => pulse.answered(),
            Message::Hello(hello) if calm && hello.can(features::CALM) => {
                println!("got {hello:?}");
                pulse.calm(lumen_link::CALM_FOR);
            }
            Message::Speaker { on } => {
                println!("the phone {} the sound", if *on { "asks for" } else { "stops" });
                playing = *on && !sound.is_empty();
                if playing {
                    let message = Message::Speaker { on: true };
                    ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
                }
            }
            other => println!("got {other:?}"),
        }
    }
    let _ = ws.close(None).await;
    Ok(())
}

/// The packets of a sound file, in base64 as they go over the link.
fn packets(mut file: &[u8]) -> Vec<String> {
    let mut packets = Vec::new();
    while let [low, high, rest @ ..] = file {
        let (packet, rest) = rest.split_at(u16::from_le_bytes([*low, *high]) as usize);
        packets.push(base64::encode(packet));
        file = rest;
    }
    packets
}
