//! A pretend phone on another network, to try a PC's screen through a server without a device:
//!
//! `cargo run -p lumen-phone --features lumen-link/loopback --example away_phone -- <server> <key> <code for the PC> <code for the phone>`
//!
//! The codes come from `lumen-relay enroll --label test`. It takes the PC's place on the server first and prints it as
//! `pc: {...}`: that goes into the PC's settings, as `relay` of the saved phone with this key (64 hex digits). Then it opens
//! the PC's screen, touches it at a few points, and says what it sees. `loopback` allows a server at `http://127.0.0.1`.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use lumen_link::message::{features, Remote as Hand};
use lumen_link::relay::Role;
use lumen_link::remote::Device;
use lumen_link::{Hello, Message};
use lumen::desk::{self, Ask, News, Where};
use tokio::sync::mpsc::unbounded_channel;
use tokio_tungstenite::tungstenite::Message as Frame;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [server, key, pc_code, phone_code] = &args[..] else { panic!("say the server, the key and two codes") };
    let key = lumen_link::link_key(key).expect("64 hex digits");
    let pc = Device::enroll(server, pc_code, Role::Pc, &key).await.expect("the PC's place");
    println!("pc: {}", serde_json::to_string(&pc).unwrap());
    let phone = Device::enroll(server, phone_code, Role::Phone, &key).await.expect("the phone's place");

    let link = loop {
        match phone.connect(Role::Phone, &key).await {
            Ok(link) => break link,
            Err(trouble) => println!("waits: {}", trouble.text()),
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let (mut ws, mut transport) = (link.socket, link.transport);
    println!("linked, with a way for video: {}", link.door.is_some());
    let (say, mut said) = unbounded_channel();
    let (pc, from_pc) = unbounded_channel();
    let (asks, asked) = tokio::sync::mpsc::channel(desk::ASK_QUEUE_CAPACITY);
    let _ = say.send(Message::Hello(Hello { features: vec![features::DESKTOP.into()], ..Hello::default() }));

    let mut screen = None;
    if let Some((host, door)) = link.door {
        let touches = asks.clone();
        let mut pictures = 0u8;
        let tell = move |news| match news {
            News::Welcome(screens) => println!("screen: {screens:?}"),
            News::Live => println!("screen: live"),
            News::Picture(..) => {
                pictures = pictures.saturating_add(1);
                // Nobody touches what they don't see yet.
                if let 10 | 20 | 30 = pictures {
                    println!("screen: {pictures} pictures");
                    let point = f32::from(pictures) / 40.0;
                    assert!(touches.try_send(Ask::Touch(Hand::At { x: point, y: point })).is_ok(), "synthetic pointer queue has room");
                }
            }
            News::Waits | News::Shows(_, _) | News::Keyboard(_) => {}
        };
        let say = move |mut data: serde_json::Value| {
            data["session"] = 1.into();
            let _ = say.send(Message::Desktop { data });
        };
        screen = Some(tokio::spawn(async move { desk::look(Where::Away(host, door), None, say, from_pc, asked, || true, tell).await }));
    }
    loop {
        tokio::select! {
            Some(message) = said.recv() => ws.send(Frame::binary(transport.seal(&message).unwrap())).await.expect("the server takes it"),
            frame = ws.next() => match frame {
                Some(Ok(Frame::Binary(bytes))) => match transport.open(&bytes).expect("only the PC can have sealed it") {
                    Message::Hello(hello) => println!("from PC: {:?}", hello.features),
                    Message::Desktop { data } => _ = pc.send(data),
                    Message::Ping => ws.send(Frame::binary(transport.seal(&Message::Pong).unwrap())).await.expect("the server takes it"),
                    _ => {}
                },
                Some(Ok(_)) => {}
                _ => return println!("the link ended"),
            },
            why = async { screen.as_mut().unwrap().await }, if screen.is_some() => return println!("screen: over, {}", why.unwrap()),
        }
    }
}
