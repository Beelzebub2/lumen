//! A pretend Lumen PC, for testing a phone's Link without the desktop app. It links to the phone at the given
//! address, asks for everything, optionally puts a text on the phone's clipboard, and prints what the phone sends
//! for a while. With FAKE_PC_DISMISS set to a title, it dismisses each notification with that title.
//!
//! cargo run -p lumen-link --example fake_pc -- <host:port> <phone id> <PC id> <saved key: 64 hex> [seconds] [clip text]

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use lumen_link::message::{Clip, Wants};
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
    if let Hand::Error { code } = &challenge {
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
    let wants = Message::Wants(Wants { notifications: true, clipboard: true, status: true });
    ws.send(Frame::binary(session.seal(&wants))).await.map_err(|error| error.to_string())?;
    if let Some(text) = clip {
        let message = Message::Clip(Clip { text, sensitive: false });
        ws.send(Frame::binary(session.seal(&message))).await.map_err(|error| error.to_string())?;
        println!("sent a clip");
    }
    let dismiss = std::env::var("FAKE_PC_DISMISS").ok();
    let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
    loop {
        let frame = match tokio::time::timeout_at(until, ws.next()).await {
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
            Message::Ping => {
                ws.send(Frame::binary(session.seal(&Message::Pong))).await.map_err(|error| error.to_string())?;
            }
            other => println!("got {other:?}"),
        }
    }
    let _ = ws.close(None).await;
    Ok(())
}
