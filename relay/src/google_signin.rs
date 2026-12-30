//! Google enrollment inherits the shared relay rate/seat and quota limits,
//! with stricter new-enrollment caps and no claim about Google account age.
use crate::{google_flow::LIFETIME, say, visitor, Relay};
use axum::extract::ws::{Message, WebSocket};
use lumen_link::relay::{SignIn, SignInFailure, SignInStep};
use std::{net::IpAddr, sync::atomic::Ordering::SeqCst, time::{Duration, Instant}};
use tokio::time::{interval, timeout};

pub async fn sign_in(ws: &mut WebSocket, state: &Relay, ip: IpAddr, request: &SignIn)
    -> Result<String, Option<SignInFailure>> {
    if !state.google_flow.available() { return Err(Some(SignInFailure::GoogleUnavailable)); }
    let epoch = state.deletion_epoch.load(SeqCst);
    // Reject Google-specific excess before touching existing shared
    // counters or sign-in slots. At most four of the shared eight slots
    // can be occupied by Google; GitHub retains the remaining capacity.
    let _google = state.google_sign_ins.try_acquire().map_err(|_| SignInFailure::Busy)?;
    if !state.google_attempts.allow(visitor(ip)) || !state.google_global.allow(IpAddr::from([0,0,0,0])) {
        return Err(Some(SignInFailure::Busy));
    }
    let _place = state.sign_ins.try_acquire().map_err(|_| SignInFailure::Busy)?;
    if !state.sign_in_attempts.allow(visitor(ip)) || !state.all_sign_ins.allow(IpAddr::from([0,0,0,0])) {
        return Err(Some(SignInFailure::Busy));
    }
    let ends = Instant::now()+LIFETIME;
    let (code, mut result) = state.google_flow.offer().ok_or(SignInFailure::Busy)?;
    if !say(ws, &SignInStep::Code { code, seconds: LIFETIME.as_secs() }).await { return Err(None); }
    let mut ping = interval(Duration::from_secs(10));
    let end = tokio::time::sleep_until(tokio::time::Instant::from_std(ends));
    tokio::pin!(end);
    let owner = loop {
        tokio::select! {
            biased;
            _ = &mut end => return Err(Some(SignInFailure::Expired)),
            frame = ws.recv() => match frame {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {},
                _ => return Err(None),
            },
            result = &mut result => break result.map_err(|_| SignInFailure::GoogleDenied)?,
            _ = ping.tick() => {
                if !matches!(timeout(Duration::from_secs(5), ws.send(Message::Ping(Default::default()))).await, Ok(Ok(()))) {
                    return Err(None);
                }
            },
        }
    };
    let partner = {
        let mut store = state.store.lock().unwrap();
        if Instant::now() >= ends || state.deletion_epoch.load(SeqCst) != epoch {
            return Err(Some(SignInFailure::Expired));
        }
        // No compatibility migration: the provider-separated account hash is
        // checked by the existing mailbox binding and token transaction.
        store.sign_in_google(request, &owner, state.limits.saved_pairs.min(1)).map_err(|why| {
            if why == SignInFailure::Denied { SignInFailure::GoogleDenied } else { why }
        })?
    };
    state.access.send_modify(|n| *n += 1);
    Ok(partner)
}
