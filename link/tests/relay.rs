//! End-to-end fixture for the local relay binary. No external service or real pairing required.
//! Run with LUMEN_TEST_RELAY set to the absolute path of a built lumen-relay.
use futures_util::{SinkExt, StreamExt};
use lumen_link::{
    from_hex,
    message::Clip,
    relay::{mailbox, random, Auth, Enrollment, Role},
    remote::Socket,
    secure::v2::{Channel, Hello},
    to_hex, Message, Notification,
};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::{connect_async, tungstenite::Message as Frame};

struct Fixture {
    child: Child,
    dir: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(self.dir.join(format!("state.db{suffix}")));
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}
fn command(dir: &std::path::Path) -> Command {
    let mut cmd =
        Command::new(std::env::var_os("LUMEN_TEST_RELAY").expect("build lumen-relay first"));
    cmd.env("LUMEN_DB", dir.join("state.db"));
    cmd
}
/// An address on this computer that no other test uses. The relay is told its port before it listens there, and on
/// 127.0.0.1 another test could take that port in between.
fn own_ip() -> std::net::Ipv4Addr {
    let [a, b, c, ..] = random();
    std::net::Ipv4Addr::new(127, a.max(1), b, c.clamp(1, 254))
}
impl Fixture {
    async fn start() -> (Self, String) {
        let dir = std::env::temp_dir().join(format!("lumen-test-{}", to_hex(&random())));
        std::fs::create_dir(&dir).unwrap();
        let addr = std::net::TcpListener::bind((own_ip(), 0))
            .unwrap()
            .local_addr()
            .unwrap();
        let child = command(&dir)
            .env("LUMEN_LISTEN", addr.to_string())
            .env("LUMEN_HEALTH", "127.0.0.1:0")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let fixture = Self { dir, child };
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(addr).await.is_ok() {
                return (fixture, format!("ws://{addr}/v1"));
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("relay failed to start")
    }
    fn issue(&self) -> String {
        let output = command(&self.dir)
            .args(["enroll", "--label", "fixture"])
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap()
            .to_owned()
    }
}
async fn read(ws: &mut Socket) -> Vec<u8> {
    timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_data()
        .to_vec()
}
async fn closed(ws: &mut Socket) {
    assert!(matches!(
        timeout(Duration::from_secs(2), ws.next()).await.unwrap(),
        None | Some(Err(_)) | Some(Ok(Frame::Close(_)))
    ));
}
async fn sign(base: &str, seed: &[u8; 32], role: Role, room: &str, forget: bool) -> Socket {
    let (mut ws, _) = connect_async(format!("{base}/connect")).await.unwrap();
    let nonce = from_hex(std::str::from_utf8(&read(&mut ws).await).unwrap()).unwrap();
    let auth = Auth::sign(seed, &nonce, role, room.into(), forget);
    ws.send(Frame::text(serde_json::to_string(&auth).unwrap()))
        .await
        .unwrap();
    ws
}
async fn exchange(ws: &mut Socket, role: Role, secret: &[u8; 32]) -> Channel {
    assert_eq!(read(ws).await, b"waiting");
    assert_eq!(read(ws).await, br#"{"limited":false}"#);
    let (hello, public) = Hello::start(role);
    ws.send(Frame::binary(public.to_vec())).await.unwrap();
    let (proof, tag) = hello.exchange(secret, &read(ws).await).unwrap();
    ws.send(Frame::binary(tag.to_vec())).await.unwrap();
    proof.finish(&read(ws).await).unwrap()
}

#[tokio::test]
#[ignore = "requires a built relay binary"]
async fn live_mailbox() {
    let (server, base) = Fixture::start().await;
    for forget in [true, false] {
        let (secret, phone, pc) = (random(), random(), random());
        let room = mailbox(&secret);
        for (role, seed) in [(Role::Phone, phone), (Role::Pc, pc)] {
            let public = Auth::sign(&seed, &random(), role, room.clone(), false).public;
            let e = Enrollment {
                public,
                role,
                mailbox: room.clone(),
                token: server.issue(),
            };
            let (mut ws, _) = connect_async(format!("{base}/enroll")).await.unwrap();
            ws.send(Frame::text(serde_json::to_string(&e).unwrap()))
                .await
                .unwrap();
            assert_eq!(read(&mut ws).await, b"enrolled");
        }
        let mut a = sign(&base, &phone, Role::Phone, &room, false).await;
        let mut b = sign(&base, &pc, Role::Pc, &room, false).await;
        let (mut left, mut right) = tokio::join!(
            exchange(&mut a, Role::Phone, &secret),
            exchange(&mut b, Role::Pc, &secret)
        );
        if forget {
            // Simulate roaming without a FIN from the former network.
            let mut fresh = sign(&base, &phone, Role::Phone, &room, false).await;
            closed(&mut a).await;
            closed(&mut b).await;
            b = sign(&base, &pc, Role::Pc, &room, false).await;
            (left, right) = tokio::join!(
                exchange(&mut fresh, Role::Phone, &secret),
                exchange(&mut b, Role::Pc, &secret)
            );
            a = fresh;
        }
        let marker = to_hex(&random());
        for message in [
            Message::Notification(Notification {
                text: marker.clone(),
                ..Default::default()
            }),
            Message::Clip(Clip::text(marker.clone(), false)),
            Message::Opus { data: marker.as_bytes().to_vec(), channels: 8 },
        ] {
            let frame = left.seal(&message).unwrap();
            a.send(Frame::binary(frame)).await.unwrap();
            let wire = read(&mut b).await;
            assert!(!wire
                .windows(marker.len())
                .any(|part| part == marker.as_bytes()));
            assert_eq!(right.open(&wire).unwrap(), message);
            b.send(Frame::binary(right.seal(&Message::Pong).unwrap()))
                .await
                .unwrap();
            assert_eq!(left.open(&read(&mut a).await).unwrap(), Message::Pong);
        }
        if forget {
            for mode in ["tamper", "replay", "reflect", "reorder"] {
                let mut packet = left.seal(&Message::Ping).unwrap();
                match mode {
                    "tamper" => packet[3] ^= 1,
                    "replay" => {
                        a.send(Frame::binary(packet.clone())).await.unwrap();
                        assert_eq!(right.open(&read(&mut b).await).unwrap(), Message::Ping);
                    }
                    "reflect" => packet = right.seal(&Message::Ping).unwrap(),
                    "reorder" => packet = left.seal(&Message::Ping).unwrap(),
                    _ => unreachable!(),
                }
                a.send(Frame::binary(packet)).await.unwrap();
                assert!(right.open(&read(&mut b).await).is_err());
                assert!(right.seal(&Message::Pong).is_err());
                // Both application loops drop a failed transport. The relay must
                // also close the other socket and discard the old mailbox.
                drop(b);
                closed(&mut a).await;
                a = sign(&base, &phone, Role::Phone, &room, false).await;
                b = sign(&base, &pc, Role::Pc, &room, false).await;
                (left, right) = tokio::join!(
                    exchange(&mut a, Role::Phone, &secret),
                    exchange(&mut b, Role::Pc, &secret)
                );
            }
            let mut request = sign(&base, &phone, Role::Phone, &room, true).await;
            assert_eq!(read(&mut request).await, b"forgotten");
        } else {
            assert!(command(&server.dir)
                .args(["revoke", "4"])
                .status()
                .unwrap()
                .success());
        }
        closed(&mut a).await;
        closed(&mut b).await;
        closed(&mut sign(&base, &pc, Role::Pc, &room, false).await).await;
    }
}
