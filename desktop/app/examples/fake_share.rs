//! A pretend phone that shares its screen, for testing and measuring the PC's viewer without a device. It answers
//! `/info` and `/signal` the way the phone app does and plays an H.264 file over WebRTC, again and again. It serves
//! only this PC. Its PIN is 123456 unless FAKE_SHARE_PIN says another, and FAKE_SHARE_KEY is the key it saved a PC with
//! (64 hex digits).
//!
//! cargo run --release -p lumen-desktop --example fake_share -- <port> <phone id> <file.h264> [frames a second, 60]
//!
//! FAKE_SHARE_STILL=<seconds> stops the picture after that long, like a phone nobody touches. FAKE_SHARE_CONTROL=on lets
//! the PC control it: what the PC sends is printed. The file is a raw Annex B stream with an access unit delimiter
//! before every picture and the parameter sets before every key frame, such as this makes:
//!
//! ffmpeg -f lavfi -i testsrc2=size=1080x2340:rate=60:duration=10 -c:v libx264 -pix_fmt yuv420p -b:v 12M \
//!   -x264-params repeat-headers=1:aud=1:keyint=60:bframes=0:sliced-threads=0 -f h264 phone.h264

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lumen_link::greet::{welcome, Private, Welcomer};
use lumen_link::secure::codes;
use lumen_link::{link_key, Channel, Hand, Saved};
use serde_json::{json, Value};
use str0m::change::SdpAnswer;
use str0m::format::Codec;
use str0m::media::{Direction, MediaKind, MediaTime};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_tungstenite::WebSocketStream;

struct Picture {
    data: Arc<[u8]>,
    keyframe: bool,
}

struct Phone {
    id: String,
    pin: String,
    saved: Vec<Saved>,
    pictures: Vec<Picture>,
    fps: u32,
    still_after: Option<Duration>,
    control: bool,
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [port, id, file, rest @ ..] = args.as_slice() else {
        eprintln!("usage: fake_share <port> <phone id> <file.h264> [frames a second]");
        std::process::exit(2);
    };
    let pictures = pictures(&std::fs::read(file).expect("the H.264 file"));
    assert!(pictures.first().is_some_and(|picture| picture.keyframe), "the file starts with a key frame, after a delimiter");
    let phone = Arc::new(Phone {
        id: id.clone(),
        pin: std::env::var("FAKE_SHARE_PIN").unwrap_or_else(|_| "123456".into()),
        saved: std::env::var("FAKE_SHARE_KEY").iter().map(|key| Saved { pc: "pc".into(), key: link_key(key).expect("64 hex digits"), fresh: false }).collect(),
        pictures,
        fps: rest.first().map_or(60, |fps| fps.parse().expect("frames a second")),
        still_after: std::env::var("FAKE_SHARE_STILL").ok().map(|seconds| Duration::from_secs_f32(seconds.parse().expect("seconds"))),
        control: std::env::var("FAKE_SHARE_CONTROL").is_ok_and(|state| state == "on"),
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port.parse::<u16>().expect("a port"))).await.expect("bind");
    println!("{} shares {} pictures at {} fps on 127.0.0.1:{port}", phone.id, phone.pictures.len(), phone.fps);
    loop {
        let (stream, _) = listener.accept().await.expect("accept");
        let phone = Arc::clone(&phone);
        tokio::spawn(async move {
            if let Err(error) = serve(stream, &phone).await {
                println!("connection ended: {error}");
            }
        });
    }
}

/// Splits an Annex B stream into pictures, at its access unit delimiters.
fn pictures(stream: &[u8]) -> Vec<Picture> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at + 4 < stream.len() {
        if stream[at..at + 3] == [0, 0, 1] {
            starts.push((if at > 0 && stream[at - 1] == 0 { at - 1 } else { at }, stream[at + 3] & 0x1f));
            at += 3;
        } else {
            at += 1;
        }
    }
    let edges: Vec<usize> = starts.iter().filter(|(_, kind)| *kind == 9).map(|(at, _)| *at).chain([stream.len()]).collect();
    edges
        .windows(2)
        .map(|edge| Picture {
            data: stream[edge[0]..edge[1]].into(),
            keyframe: starts.iter().any(|(at, kind)| *kind == 5 && (edge[0]..edge[1]).contains(at)),
        })
        .collect()
}

async fn serve(mut stream: TcpStream, phone: &Phone) -> Result<(), String> {
    let mut head = [0u8; 64];
    let read = stream.peek(&mut head).await.map_err(|error| error.to_string())?;
    let line = String::from_utf8_lossy(&head[..read]).to_string();
    if line.starts_with("GET /signal") {
        let mut ws = tokio_tungstenite::accept_async(stream).await.map_err(|error| error.to_string())?;
        let me = Welcomer { phone_id: &phone.id, saved: &phone.saved, pin: Some(&phone.pin) };
        let judge = |right: bool| right.then_some(()).ok_or_else(|| Hand::refusal(codes::BAD_PIN));
        let (_, session) = welcome(&mut ws, Channel::Screen, me, judge).await?;
        return share(Private::new(ws, session), phone).await;
    }
    let mut request = vec![0u8; 4096];
    let _ = stream.read(&mut request).await;
    let (status, body) = if line.starts_with("GET /info") {
        ("200 OK", json!({ "app": "lumen", "name": "Fake phone", "id": phone.id, "live": true }).to_string())
    } else {
        ("404 Not Found", String::new())
    };
    let answer = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    stream.write_all(answer.as_bytes()).await.map_err(|error| error.to_string())
}

async fn share(mut line: Private<WebSocketStream<TcpStream>>, phone: &Phone) -> Result<(), String> {
    let _hello = line.hear::<Value>().await?;
    let welcome = json!({ "type": "welcome", "device": "Fake phone", "id": phone.id, "codec": "H.264", "sound": false, "saved": true });
    line.say(&welcome).await?;

    let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await.map_err(|error| error.to_string())?;
    let local = socket.local_addr().map_err(|error| error.to_string())?;
    let mut rtc = Rtc::builder().clear_codecs().enable_h264(true).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp").map_err(|error| error.to_string())?);
    let mut api = rtc.sdp_api();
    let video = api.add_media(MediaKind::Video, Direction::SendOnly, Some("lumen".into()), None, None);
    let present = api.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
    let control = api.add_channel("control".into());
    let (offer, pending) = api.apply().ok_or("nothing to offer")?;
    let mut pending = Some(pending);
    line.say(&json!({ "type": "offer", "sdp": offer.to_sdp_string(), "presentMid": present.to_string() })).await?;

    let mut clock = tokio::time::interval(Duration::from_secs(1) / phone.fps);
    let mut buffer = vec![0u8; 2048];
    let (mut connected, mut needs_keyframe) = (None, true);
    let (mut next, mut shown) = (0usize, 0u64);
    loop {
        let wake = loop {
            match rtc.poll_output().map_err(|error| error.to_string())? {
                Output::Timeout(at) => break at,
                Output::Transmit(packet) => {
                    let _ = socket.send_to(&packet.contents, packet.destination).await;
                }
                Output::Event(Event::Connected) => {
                    println!("the PC is connected");
                    connected = Some(Instant::now());
                }
                Output::Event(Event::KeyframeRequest(_)) => needs_keyframe = true,
                Output::Event(Event::ChannelOpen(id, _)) if id == control => {
                    let state = json!({ "type": "control", "state": if phone.control { "on" } else { "off" } });
                    if let Some(mut channel) = rtc.channel(id) {
                        let _ = channel.write(false, state.to_string().as_bytes());
                    }
                }
                Output::Event(Event::ChannelData(data)) => println!("control: {}", String::from_utf8_lossy(&data.data)),
                Output::Event(_) => {}
            }
        };
        tokio::select! {
            packet = socket.recv_from(&mut buffer) => {
                // Windows reports an earlier packet nobody took as an error here.
                let Ok((size, source)) = packet else { continue };
                let Ok(contents) = buffer[..size].try_into() else { continue };
                let input = Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents });
                let _ = rtc.handle_input(input);
            }
            message = line.hear::<Value>() => {
                let Some(message) = message? else { continue };
                match message["type"].as_str() {
                    Some("answer") => {
                        let answer = SdpAnswer::from_sdp_string(message["sdp"].as_str().unwrap_or_default()).map_err(|error| error.to_string())?;
                        if let Some(pending) = pending.take() {
                            rtc.sdp_api().accept_answer(pending, answer).map_err(|error| error.to_string())?;
                        }
                    }
                    Some("ice") => {
                        if let Ok(candidate) = Candidate::from_sdp_string(message["candidate"].as_str().unwrap_or_default()) {
                            rtc.add_remote_candidate(candidate);
                        }
                    }
                    Some("bye") => return Ok(()),
                    _ => {}
                }
            }
            _ = clock.tick() => {
                let Some(since) = connected else { continue };
                if phone.still_after.is_some_and(|after| since.elapsed() > after) && !needs_keyframe {
                    continue;
                }
                let picture = &phone.pictures[next];
                next = (next + 1) % phone.pictures.len();
                shown += 1;
                if needs_keyframe && !picture.keyframe {
                    continue;
                }
                let Some(writer) = rtc.writer(video) else { continue };
                let pt = writer
                    .payload_params()
                    .find(|params| params.spec().codec == Codec::H264 && params.spec().format.packetization_mode == Some(1))
                    .map(|params| params.pt())
                    .ok_or("the PC takes no H.264")?;
                let time = MediaTime::from_90khz(shown * 90_000 / u64::from(phone.fps));
                writer.write(pt, Instant::now(), time, Arc::clone(&picture.data)).map_err(|error| error.to_string())?;
                needs_keyframe = false;
            }
            _ = tokio::time::sleep_until(wake.into()) => {
                rtc.handle_input(Input::Timeout(Instant::now())).map_err(|error| error.to_string())?;
            }
        }
    }
}
