//! Keeps this PC's real link to a phone up with nothing to say, so what it costs the phone can be counted on the phone's
//! side of the network.
//!
//! ```sh
//! LUMEN_PHONE=10.0.0.2:8080 LUMEN_PHONE_ID=... LUMEN_KEY=<64 hex> LUMEN_WINDOW=hidden LUMEN_SECONDS=180 \
//!   cargo test -p lumen-desktop -- --ignored --nocapture an_idle_link
//! ```

use std::sync::Arc;
use std::time::Duration;

use super::link::{LinkEvent, Links, State};
use crate::store::Store;

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn an_idle_link() {
    let _ = env_logger::Builder::from_default_env().try_init();
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let (address, phone, key) = (var("LUMEN_PHONE"), var("LUMEN_PHONE_ID"), var("LUMEN_KEY"));
    let seconds: u64 = var("LUMEN_SECONDS").parse().unwrap();
    let store = Arc::new(Store::open_memory_for_test());
    store.save_phone(&phone, Some(&key), "Phone");
    store.remember_address(&phone, &address);
    let nothing: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
    let runtime = tokio::runtime::Handle::current();
    let discovery = crate::discovery::Discovery::start(Arc::clone(&store), runtime.clone(), Arc::clone(&nothing), nothing);
    discovery.set_active(var("LUMEN_WINDOW") == "open");
    let started = std::time::Instant::now();
    let events: Arc<dyn Fn(LinkEvent) + Send + Sync> = Arc::new(move |event| println!("{:.1} {event:?}", started.elapsed().as_secs_f32()));
    let links = Links::start(store, discovery, &runtime, "Test PC", events);
    while links.get(&phone).is_none_or(|link| link.state != State::Linked) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    println!("linked after {:?}", started.elapsed());
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    println!("after {seconds} s: {:?}", links.get(&phone).unwrap().state);
}
