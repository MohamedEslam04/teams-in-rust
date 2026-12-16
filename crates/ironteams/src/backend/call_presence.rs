//! "In a call" presence: while a call or meeting is connected, this device publishes
//! Busy / `InACall` (`InAConferenceCall` for a meeting) to the presence service, and Available
//! when it ends, as Teams does. The device's presence is aggregated with the user's other
//! devices, so a status the user forced stays in charge.
//!
//! [`install`] is called once with the signed-in client; [`update`] from the call manager on
//! every call state change. Repeated updates with the same state send nothing. A publish the
//! service refused is sent again ([`retry_after`]: 5 s, doubling, then every 5 minutes) for as
//! long as its state is still the one wanted: a failed Available after a call (live 2026-11-30:
//! HTTP 503; a call ended by the network going away fails every try until it is back) otherwise
//! left us shown "In a call" until the next call. Each publish also asks for our own presence to
//! be read again, so the status shown follows at once.

pub mod lock;

use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use teams_proto::Client;
use teams_proto::presence::Availability;

static CLIENT: OnceLock<Client> = OnceLock::new();
/// How long after publishing our own presence is read a second time.
const SETTLE: Duration = Duration::from_secs(3);
/// The activity last published (`None` for no call: Available), and which change that was.
static PUBLISHED: Mutex<Published> = Mutex::new(Published {
    want: None,
    change: 0,
});

#[derive(Debug)]
struct Published {
    want: Option<&'static str>,
    /// Counts the changes: a publish still being tried goes on only while it is the latest, so
    /// a state left and come back to (a call, its end, the next call) is tried by one task.
    change: u64,
}

/// The first wait before a failed publish is tried again; each next one is twice as long, up to
/// [`RETRY_MAX`].
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(300);

/// The wait before try number `attempt + 2` of a publish (`attempt` 0 after the first failure).
fn retry_after(attempt: u32) -> Duration {
    RETRY_FIRST
        .saturating_mul(2u32.saturating_pow(attempt))
        .min(RETRY_MAX)
}

/// Whether a call is connected now (as last published).
pub fn in_call() -> bool {
    PUBLISHED.lock().unwrap().want.is_some()
}

/// Remembers the client presence updates go through. Tests never install one (no network).
#[cfg_attr(test, allow(dead_code))]
pub fn install(client: Client) {
    let _ = CLIENT.set(client);
}

/// The activity for a call state, `None` when no call is connected.
pub fn activity(connected: bool, meeting: bool) -> Option<&'static str> {
    match (connected, meeting) {
        (false, _) => None,
        (true, true) => Some("InAConferenceCall"),
        (true, false) => Some("InACall"),
    }
}

/// When `want` differs from what was last published: records it, and returns which change this
/// is.
fn changed(last: &Mutex<Published>, want: Option<&'static str>) -> Option<u64> {
    let mut last = last.lock().unwrap();
    if last.want == want {
        return None;
    }
    last.want = want;
    last.change += 1;
    Some(last.change)
}

/// Whether `change` is still the latest (no newer state replaced it).
fn current(last: &Mutex<Published>, change: u64) -> bool {
    last.lock().unwrap().change == change
}

/// Publishes the presence for the current call state, in the background.
pub fn update(connected: bool, meeting: bool) {
    // The other account windows of this user learn they are busy.
    lock::set_busy(connected);
    let want = activity(connected, meeting);
    let Some(change) = changed(&PUBLISHED, want) else {
        return;
    };
    // A short cue as the call connects and as it ends.
    super::sounds::call_cue(want.is_some());
    let (Some(client), Ok(rt)) = (CLIENT.get(), tokio::runtime::Handle::try_current()) else {
        return;
    };
    let client = client.clone();
    rt.spawn(async move {
        let mut attempt = 0;
        loop {
            let r = match want {
                Some(a) => client.publish_endpoint(Availability::Busy, a).await,
                None => {
                    client
                        .publish_endpoint(Availability::Available, "Available")
                        .await
                }
            };
            let Err(e) = r else { break };
            let wait = retry_after(attempt);
            attempt = attempt.saturating_add(1);
            // Every failure the first times, then the failures a 5-minute retry finds.
            if attempt <= 4 || wait == RETRY_MAX {
                tracing::warn!(attempt, retry_s = wait.as_secs(), "in-call presence: {e}");
            }
            tokio::time::sleep(wait).await;
            // A newer call state went out meanwhile: this one is not wanted any more.
            if !current(&PUBLISHED, change) {
                return;
            }
        }
        // The status shown to us follows the service: read it now, and once more shortly after
        // in case the service had not combined the devices yet, instead of at the next minute.
        super::people_presence::refresh_mine();
        tokio::time::sleep(SETTLE).await;
        super::people_presence::refresh_mine();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connected_call_or_meeting_is_in_a_call() {
        assert_eq!(activity(false, false), None);
        assert_eq!(activity(false, true), None);
        assert_eq!(activity(true, false), Some("InACall"));
        assert_eq!(activity(true, true), Some("InAConferenceCall"));
    }

    fn published() -> Mutex<Published> {
        Mutex::new(Published {
            want: None,
            change: 0,
        })
    }

    #[test]
    fn only_a_change_is_published() {
        let last = published();
        assert_eq!(changed(&last, None), None);
        assert_eq!(changed(&last, Some("InACall")), Some(1));
        assert_eq!(changed(&last, Some("InACall")), None);
        assert_eq!(changed(&last, None), Some(2));
    }

    #[test]
    fn a_failed_publish_is_retried_only_while_still_wanted() {
        let last = published();
        let meeting = changed(&last, Some("InAConferenceCall")).unwrap();
        assert!(current(&last, meeting));
        // The call ended meanwhile: the retry of "in a meeting" must not go out after Available.
        let ended = changed(&last, None).unwrap();
        assert!(!current(&last, meeting));
        assert!(current(&last, ended));
        // The next call, and its end: the first end's retries stop, only the latest one goes on.
        changed(&last, Some("InACall"));
        let ended_again = changed(&last, None).unwrap();
        assert!(!current(&last, ended), "an older Available stops");
        assert!(current(&last, ended_again));
    }

    /// A call ended by the network going away fails every publish until it is back: Available
    /// keeps being tried, not given up after a few tries (we stayed "In a call").
    #[test]
    fn a_failed_publish_keeps_being_tried_ever_less_often() {
        assert_eq!(retry_after(0), Duration::from_secs(5));
        assert_eq!(retry_after(1), Duration::from_secs(10));
        assert_eq!(retry_after(2), Duration::from_secs(20));
        assert_eq!(retry_after(5), Duration::from_secs(160));
        assert_eq!(retry_after(6), RETRY_MAX);
        assert_eq!(retry_after(1_000), RETRY_MAX, "no overflow, no end");
    }
}
