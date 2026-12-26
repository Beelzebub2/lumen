//! The browser page proves itself in JavaScript (`web/secure.js`), against the same code the phone runs. Needs Node 22;
//! without it these tests say so and pass.

use lumen_link::greet::{welcome, Private, Welcomer};
use lumen_link::secure::codes;
use lumen_link::{link_key, Channel, Hand, Saved, Who};
use tokio::net::TcpListener;
use tokio::process::Command;

const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// What the phone and the page each make of the page's `proof`: who it is and what it said, and what the page printed.
async fn meet(proof: &str) -> Option<(Result<(Who, Option<String>), String>, String)> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/signal", listener.local_addr().unwrap());
    let known = Command::new("node").args(["-p", "typeof WebSocket"]).output().await;
    if !known.is_ok_and(|output| output.stdout.starts_with(b"function")) {
        eprintln!("Node 22 is not here: the browser page is not tested");
        return None;
    }
    let page = Command::new("node").args([concat!(env!("CARGO_MANIFEST_DIR"), "/tests/page.js"), &url, proof]).output();
    let phone = async {
        let mut ws = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0).await.unwrap();
        let saved = [Saved { pc: "pc-1".into(), key: link_key(KEY).unwrap(), fresh: true }];
        let me = Welcomer { phone_id: "phone-1", saved: &saved, pin: Some("123456") };
        let judge = |right: bool| right.then_some(()).ok_or_else(|| Hand::refusal(codes::BAD_PIN));
        let (who, session) = welcome(&mut ws, Channel::Screen, me, judge).await?;
        let mut line = Private::new(ws, session);
        let said = line.hear().await?;
        line.say(&"adeus").await?;
        Ok((who, said))
    };
    let (phone, page) = tokio::join!(phone, page);
    let page = page.unwrap();
    assert!(page.stderr.is_empty(), "{}", String::from_utf8_lossy(&page.stderr));
    Some((phone, String::from_utf8(page.stdout).unwrap().trim().into()))
}

#[tokio::test]
async fn the_page_comes_in_with_the_pin() {
    let Some(met) = meet(r#"{"pin":"123456"}"#).await else { return };
    assert_eq!(met, (Ok((Who::Guest, Some("olá".into()))), "heard adeus".into()));
}

#[tokio::test]
async fn the_page_comes_in_with_its_saved_key() {
    let Some(met) = meet(&format!(r#"{{"key":"{KEY}"}}"#)).await else { return };
    assert_eq!(met, (Ok((Who::Saved("pc-1".into()), Some("olá".into()))), "heard adeus".into()));
}

#[tokio::test]
async fn a_wrong_pin_or_key_is_refused() {
    let Some(met) = meet(r#"{"pin":"123457"}"#).await else { return };
    assert_eq!(met, (Err(codes::BAD_PIN.into()), "refused bad-pin".into()));
    let Some(met) = meet(&format!(r#"{{"key":"{}"}}"#, "ab".repeat(32))).await else { return };
    assert_eq!(met, (Err(codes::UNKNOWN_PC.into()), "refused unknown-pc".into()));
}
