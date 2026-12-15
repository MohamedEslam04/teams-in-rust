//! Our ICE restart re-offer on a connected 1:1 session (the call's media went away while the
//! signalling still works): new ICE credentials, candidates gathered again, the negotiated lines
//! kept, and an offer the other side reads as a restart. Two `MediaSession`s on localhost (no
//! TURN, no network).

use std::time::Duration;

use calling::media::{MediaEvents, MediaOptions, MediaSession, MediaState};
use tokio::time::timeout;

fn local() -> MediaOptions {
    MediaOptions {
        udp_addrs: vec!["127.0.0.1:0".into()],
        ..Default::default()
    }
}

async fn wait_for(events: &mut MediaEvents, want: MediaState) {
    timeout(Duration::from_secs(10), async {
        while let Some(state) = events.state.recv().await {
            if state == want {
                return;
            }
        }
        panic!("state channel closed before {want:?}");
    })
    .await
    .unwrap_or_else(|_| panic!("no {want:?} within 10 s"));
}

/// The first value of `a=<name>:` in `sdp`.
fn attr<'a>(sdp: &'a str, name: &str) -> Option<&'a str> {
    let prefix = format!("a={name}:");
    sdp.lines().find_map(|l| l.strip_prefix(prefix.as_str()))
}

fn mids(sdp: &str) -> Vec<&str> {
    sdp.lines()
        .filter_map(|l| l.strip_prefix("a=mid:"))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ice_restart_re_offer_has_new_credentials_and_the_same_lines() {
    let (caller, mut caller_events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let (callee, mut callee_events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let offer = caller.create_offer().await.unwrap();
    let answer = callee.accept_offer(&offer).await.unwrap();
    caller.set_answer(&answer).await.unwrap();
    wait_for(&mut caller_events, MediaState::Connected).await;
    wait_for(&mut callee_events, MediaState::Connected).await;

    // Gathering runs again for the restart, and its end is waited for: well inside the 10 s
    // the session would otherwise wait before sending what it has.
    let restart = timeout(Duration::from_secs(8), caller.create_ice_restart_offer())
        .await
        .expect("the restart's gathering never reported its end")
        .unwrap();

    assert_ne!(
        attr(&restart, "ice-ufrag"),
        attr(&offer, "ice-ufrag"),
        "{restart}"
    );
    assert_ne!(
        attr(&restart, "ice-pwd"),
        attr(&offer, "ice-pwd"),
        "{restart}"
    );
    assert!(attr(&restart, "ice-ufrag").is_some(), "{restart}");
    assert!(attr(&restart, "candidate").is_some(), "{restart}");
    // The DTLS session stays: same certificate.
    assert_eq!(
        attr(&restart, "fingerprint"),
        attr(&offer, "fingerprint"),
        "{restart}"
    );
    assert_eq!(mids(&restart), mids(&offer), "{restart}");
    // What the other side sees: an offer that restarts its session.
    assert!(callee.offer_restarts(&restart).await, "{restart}");

    caller.close().await.unwrap();
    callee.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_ice_restart_rolls_back_and_can_be_offered_again() {
    let (caller, mut caller_events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let (callee, _callee_events) = MediaSession::with_options(vec![], local()).await.unwrap();
    let offer = caller.create_offer().await.unwrap();
    let answer = callee.accept_offer(&offer).await.unwrap();
    caller.set_answer(&answer).await.unwrap();
    wait_for(&mut caller_events, MediaState::Connected).await;

    let first = caller.create_ice_restart_offer().await.unwrap();
    // The service refused it (or its request failed): withdrawn, the next attempt goes out.
    caller.rollback_offer().await.unwrap();
    let second = caller.create_ice_restart_offer().await.unwrap();
    assert_ne!(
        attr(&second, "ice-ufrag"),
        attr(&first, "ice-ufrag"),
        "{second}"
    );
    assert_eq!(mids(&second), mids(&offer), "{second}");

    caller.close().await.unwrap();
    callee.close().await.unwrap();
}
