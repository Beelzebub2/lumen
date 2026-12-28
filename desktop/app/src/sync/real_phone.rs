//! Everything this PC asks of a phone, asked of a real one: Lumen on a phone, or on a virtual one.
//!
//! ```sh
//! LUMEN_PHONE=192.168.1.20:8080 LUMEN_PIN=123456 cargo test -p lumen-desktop -- --ignored --nocapture a_real_phone
//! ```
//!
//! The phone's Lumen is open, with files, photos, folders and texts allowed in its settings under "Phone link". It
//! leaves two small files in the phone's downloads, in the folder Lumen.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lumen_link::data::{Answer, Ask, Place, What, Why};
use lumen_link::message::features;

use super::data::{Data, Door, Trouble};
use super::link::{LinkEvent, Links, State};
use crate::store::Store;

const LARGE: usize = 5 * 1024 * 1024 + 17;

async fn asked(data: &mut Data, ask: Ask) -> Option<Answer> {
    let started = Instant::now();
    match data.ask(&ask).await {
        Ok(answer) => {
            println!("{ask:?} took {:?}", started.elapsed());
            Some(answer)
        }
        Err(Trouble::Refused(why @ (Why::Off | Why::NotAllowed), _)) => {
            println!("{ask:?}: {why:?} on this phone, so not tested");
            None
        }
        Err(error) => panic!("{ask:?}: {error}"),
    }
}

async fn wait_for(what: &str, ready: impl Fn() -> bool) {
    for _ in 0..600 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{what} did not happen in a minute");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_real_phone() {
    let address = std::env::var("LUMEN_PHONE").expect("LUMEN_PHONE says where the phone is, as in 192.168.1.20:8080");
    let pin = std::env::var("LUMEN_PIN").expect("LUMEN_PIN is the PIN the phone shows");
    let info: serde_json::Value = {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(&address).await.unwrap();
        stream.write_all(format!("GET /info HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).await.unwrap();
        serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    };
    let phone = info["id"].as_str().unwrap().to_string();

    // The link, kept as the app keeps it.
    let store = Arc::new(Store::open_memory_for_test());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let links = {
        let heard = Arc::clone(&heard);
        let events: Arc<dyn Fn(LinkEvent) + Send + Sync> = Arc::new(move |event| {
            if let LinkEvent::Message { message, .. } = event {
                heard.lock().unwrap().push(message);
            }
        });
        let nothing: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let discovery = crate::discovery::Discovery::start(Arc::clone(&store), tokio::runtime::Handle::current(), Arc::clone(&nothing), nothing);
        Links::start(Arc::clone(&store), discovery, &tokio::runtime::Handle::current(), "Test PC", events)
    };
    links.set_offers(&[features::FILES, features::LINKS, features::MEDIA, features::CALLS, features::TEXTS], Vec::new(), false);
    let key = links.pair(&phone, &address, &pin).await.unwrap_or_else(|error| panic!("{error:?}"));
    store.save_phone(&phone, Some(&key), "Phone");
    store.remember_address(&phone, &address);
    links.wake();
    wait_for("the link", || links.get(&phone).is_some_and(|link| link.state == State::Linked)).await;
    let link = links.get(&phone).unwrap();
    println!("Linked: {link:?}");
    let door: Door = links.door(&phone).expect("a linked phone has a door");

    let mut data = Data::open(&door).await.unwrap();
    // A file there, and what is there again here.
    let folder = std::env::temp_dir().join(format!("lumen-real-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let large: Vec<u8> = (0..LARGE).map(|index| (index * 31 % 251) as u8).collect();
    let file = folder.join("Olá large.bin");
    std::fs::write(&file, &large).unwrap();
    put(&mut data, &file, "").await;
    let small = folder.join("empty.txt");
    std::fs::write(&small, b"").unwrap();
    put(&mut data, &small, "Test/Inside").await;

    if let Some(Answer::Folder { entries, .. }) = asked(&mut data, Ask::Folder { path: String::new() }).await {
        println!("  {:?}", entries.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>());
        // The phone's own storage comes first, then its cards.
        let downloads = format!("{}/Download/Lumen", entries.first().expect("a phone has storage").path);
        let Some(Answer::Folder { entries, .. }) = asked(&mut data, Ask::Folder { path: downloads }).await else { panic!("no answer") };
        let sent = entries.iter().filter(|entry| entry.name.starts_with("Olá large")).max_by_key(|entry| entry.modified).expect("the file that was just sent");
        assert_eq!(sent.size, LARGE as u64);
        let started = Instant::now();
        let back = data.whole(What::Path { path: sent.path.clone() }, LARGE).await.unwrap();
        println!("It came back after {:?}", started.elapsed());
        assert!(back == large, "it came back as it went");
        for path in ["../..", "Download/../../../data", "/data/data"] {
            let answer = data.ask(&Ask::Folder { path: path.into() }).await;
            assert!(!matches!(answer, Ok(Answer::Folder { .. })), "{path} is not the phone's storage: {answer:?}");
        }
    }

    if let Some(Answer::Photos { photos, more }) = asked(&mut data, Ask::Photos { before: None, count: 4 }).await {
        println!("  {photos:?}, more: {more}");
        if let (true, Some(last)) = (more, photos.last()) {
            let older = asked(&mut data, Ask::Photos { before: Some(last.id.clone()), count: 4 }).await;
            let Some(Answer::Photos { photos: older, .. }) = older else { panic!("{older:?}") };
            assert!(!older.is_empty() && older.iter().all(|older| photos.iter().all(|photo| photo.id != older.id)), "{older:?}");
        }
        for photo in &photos {
            let small = data.whole(What::Thumbnail { id: photo.id.clone(), side: 320 }, 1 << 20).await.unwrap();
            let picture = image::load_from_memory(&small).unwrap();
            assert!(picture.width().max(picture.height()) <= 320, "{}x{}", picture.width(), picture.height());
            let whole = data.whole(What::Photo { id: photo.id.clone() }, 1 << 28).await.unwrap();
            assert_eq!(photo.size, whole.len() as u64, "{}", photo.name);
        }
    }

    if let Some(Answer::Conversations { conversations }) = asked(&mut data, Ask::Conversations { count: 20 }).await {
        for conversation in &conversations {
            let ask = Ask::Texts { conversation: conversation.id.clone(), before: None, count: 30 };
            let Some(Answer::Texts { texts, .. }) = asked(&mut data, ask).await else { panic!("no answer") };
            println!("  {conversation:?}: {} texts", texts.len());
            assert!(!texts.is_empty());
        }
        if let Some(Answer::People { people }) = asked(&mut data, Ask::People { search: "a".into() }).await {
            println!("  {people:?}");
        }
        // Only ever to a number the person names here.
        if let Ok(to) = std::env::var("LUMEN_TEXT_TO") {
            let before = heard.lock().unwrap().len();
            asked(&mut data, Ask::Text { to, text: "A test from PhoneDeskSync: olá €".into() }).await.unwrap();
            wait_for("the news of the text", || heard.lock().unwrap()[before..].contains(&lumen_link::Message::TextsChanged)).await;
        }
    }
    data.close().await;
    println!("Heard on the link: {:#?}", heard.lock().unwrap());
    let _ = std::fs::remove_dir_all(&folder);
}

async fn put(data: &mut Data, file: &Path, folder: &str) {
    let started = Instant::now();
    let size = std::fs::metadata(file).unwrap().len();
    let mut open = tokio::fs::File::open(file).await.unwrap();
    let to = Place::Downloads { folder: folder.into() };
    let name = file.file_name().unwrap().to_string_lossy();
    let name = data.put(&mut open, &name, size, None, to, |_| {}).await.unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    println!("{} was kept as {name} after {:?}", file.display(), started.elapsed());
}
