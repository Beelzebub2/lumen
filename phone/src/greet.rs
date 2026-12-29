//! Finding out who a PC is before anything private is said: the handshake (see lumen-link) with this phone's settings, the
//! same for a link, for files and for watching the screen.

use std::net::SocketAddr;

use lumen_link::greet::{welcome, Welcomer};
use lumen_link::secure::codes;
use lumen_link::{Channel, Session, Who};

use crate::core::Core;
use crate::gate;

/// Keep the credential generation actually authenticated, not a later entry with the same PC ID.
pub enum Identity {
    Guest,
    Saved(gate::SavedPc),
}

/// What the phone shows when a PC only knows the ways from before 1.12.
const OUTDATED: &str = "A PC with an older PhoneDeskSync tried to connect. Update PhoneDeskSync there, or reload the page in its browser.";

/// Finds out who the PC at `remote` is. `None` when it can't prove itself, and was told so.
pub async fn arrive(ws: &mut impl lumen_link::greet::Socket, remote: SocketAddr, core: &'static Core, channel: Channel) -> Option<(Identity, Session)> {
    let settings = core.store.get();
    let saved = gate::pairs(&settings.pcs);
    let client = remote.ip().to_string();
    let phone = Welcomer { phone_id: &settings.id, saved: &saved, pin: (channel != Channel::Data).then_some(&settings.pin) };
    let found = welcome(ws, channel, phone, |right| core.guard.judge(&client, right)).await;
    let outdated = matches!(&found, Err(why) if why == codes::VERSION);
    core.change(|state| match &state.problem {
        None if outdated => state.problem = Some(OUTDATED.into()),
        Some(problem) if problem == OUTDATED && found.is_ok() => state.problem = None,
        _ => {}
    });
    let (who, session) = found.map_err(|why| log::info!("{channel:?} from {client} refused: {why}")).ok()?;
    let identity = match who {
        Who::Guest => Identity::Guest,
        Who::Saved(id) => {
            let pc = settings.pcs.into_iter().find(|pc| pc.id == id)?;
            if session.is_fresh() && !pc.fresh {
                core.store.update(|settings| {
                    if let Some(current) = settings.pcs.iter_mut().find(|p| p.id == id && p.key_hash == pc.key_hash) {
                        current.fresh = true;
                    }
                });
            }
            Identity::Saved(pc)
        }
    };
    Some((identity, session))
}
