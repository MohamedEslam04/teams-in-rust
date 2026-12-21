//! My status goes back to automatic when I act. A Be right back or Appear away I set by hand says
//! "I am not here"; when I then send a message (a new one or a reply, in a chat or a channel, a
//! voice message, a GIF, a file), answer or place a call or join a meeting, I am here, so the
//! status is reset, as the status menu's "Reset status" does: Teams then shows Available, In a
//! call, In a meeting or Out of office by itself. Busy, Do not disturb, Appear offline and an
//! automatic status are never touched, and a reaction, reading, editing or typing do not count
//! (the rules and their tests: `teams_proto::status_back`).
//!
//! [`note`] is called where the action happens (the outbox's `enqueue`, answering and placing a
//! call, joining a meeting); it only queues the action, so it never delays or blocks it. One task
//! ([`Engine::start_status_back`]) takes them in order: it reads my status as the service shows it
//! (`people_presence::known`), logs the decision at info, resets the status, reads it again and
//! shows "Your status is back to automatic (it was …)" with an Undo ([`Undo::Status`]). A failed
//! reset is a warning, nothing else. Actions that follow within seconds (a burst of sends) reset
//! once.
//!
//! Undo sets the status again with its previous end. The service does not say when a status ends,
//! so the end is the one this app set it with ([`remember_set`]); a status set elsewhere is put
//! back without an end. One whose end has passed is not put back.
//!
//! A message the MCP server sent (`send_draft`) is another process: it resets the status itself
//! and leaves a note (`mcp::write_status_reset`); the app finds it when my status changes
//! ([`Engine::mcp_reset_seen`]) and shows the same notice.

use super::Engine;
use super::people_presence;
use super::undo::Undo;
use crate::backend::settings::SettingsCmd;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use teams_proto::status_back::{Action, Decision, HandSet, Restore, decide, restore};
use teams_proto::time::{now_ms, parse_iso_ms};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Actions within this long of a reset are part of the same burst.
const SAME_BURST: Duration = Duration::from_secs(15);

static QUEUE: Mutex<Option<UnboundedSender<Action>>> = Mutex::new(None);

/// The hand-set status I set here last and when it ends (ms, `None` for never).
static SET: Mutex<Option<(String, Option<i64>)>> = Mutex::new(None);

/// When the status was last reset by this app.
static RESET_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// The user did `action`. Queued for the status task; a no-op where none runs (demo, tests).
pub fn note(action: Action) {
    if let Some(tx) = QUEUE.lock().unwrap().as_ref() {
        let _ = tx.send(action);
    }
}

/// A status was set (`availability`, `None` end for never) or reset (an empty `availability`)
/// from the app: kept for the Undo of a later reset.
pub fn remember_set(availability: &str, until_iso: Option<&str>) {
    *SET.lock().unwrap() = (!availability.is_empty())
        .then(|| (availability.to_string(), until_iso.and_then(parse_iso_ms)));
    // A status picked now is not covered by the reset before it.
    *RESET_AT.lock().unwrap() = None;
}

/// When `status` ends, as far as this app knows (`None`: never, or set elsewhere).
fn known_end(status: HandSet) -> Option<i64> {
    SET.lock()
        .unwrap()
        .as_ref()
        .filter(|(availability, _)| availability == status.availability())
        .and_then(|(_, until)| *until)
}

/// The notice after a reset.
fn notice(was: HandSet) -> String {
    format!("Your status is back to automatic (it was {}).", was.label())
}

impl Engine {
    /// Starts the task that resets my status when I act (live only).
    pub(super) fn start_status_back(self: &Arc<Self>) {
        let (tx, mut rx) = unbounded_channel();
        // A new engine (another account) replaces the queue, which ends the old task.
        *QUEUE.lock().unwrap() = Some(tx);
        let e = self.clone();
        tokio::spawn(async move {
            while let Some(action) = rx.recv().await {
                e.status_back(action).await;
            }
        });
    }

    async fn status_back(self: &Arc<Self>, action: Action) {
        let availability = people_presence::known(&self.me);
        let activity = people_presence::known_activity(&self.me);
        let decision = decide(&availability, &activity, action);
        tracing::info!(
            action = action.name(),
            availability = %availability,
            activity = %activity,
            ?decision,
            "status back: decision"
        );
        let Decision::Reset(was) = decision else {
            return;
        };
        let burst = RESET_AT
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < SAME_BURST);
        if burst {
            tracing::info!("status back: already reset a moment ago");
            return;
        }
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let until = known_end(was);
        let turn = self.settings_writes.lock().await;
        let r = self.client.reset_presence().await;
        drop(turn);
        match r {
            Ok(()) => {
                *RESET_AT.lock().unwrap() = Some(Instant::now());
                *SET.lock().unwrap() = None;
                tracing::info!(status = was.label(), "status back: status reset");
                // The dot and the menu follow the service.
                people_presence::refresh_mine();
                self.offer_status_undo(was, until);
                self.settings_reload(false).await;
            }
            Err(err) => tracing::warn!(%err, "status back: could not reset the status"),
        }
    }

    /// Shows "Your status is back to automatic (it was …)" with an Undo.
    fn offer_status_undo(&self, was: HandSet, until_ms: Option<i64>) {
        self.offer_undo(Undo::Status { was, until_ms }, &notice(was));
    }

    /// The Undo of a reset: the status is set again with its end, unless that has passed.
    pub(super) async fn undo_status(self: &Arc<Self>, was: HandSet, until_ms: Option<i64>) {
        match restore(until_ms, now_ms()) {
            Restore::Expired => {
                tracing::info!(status = was.label(), "status back: undo, status had ended");
                self.ui
                    .info("That status had already ended, so it was not put back.".into());
            }
            Restore::Set(until) => {
                tracing::info!(status = was.label(), "status back: undo, status put back");
                let until = until
                    .and_then(chrono::DateTime::from_timestamp_millis)
                    .map(super::expiry::iso);
                remember_set(was.availability(), until.as_deref());
                let cmd = SettingsCmd::SetStatus(was.availability().to_string(), until);
                if let Err(err) = self.settings_cmd(cmd).await {
                    tracing::warn!(%err, "status back: undo failed");
                }
            }
        }
    }

    /// My status changed from `previous`: when the MCP server reset it a moment ago it left a note,
    /// and the same notice is shown (called with the availability before the change).
    pub(super) fn mcp_reset_seen(&self, previous: Option<&str>) {
        if !previous.is_some_and(|p| {
            HandSet::from_availability(p.strip_suffix("Idle").unwrap_or(p)).is_some()
        }) {
            return;
        }
        let Some(availability) = self.take_mcp_status_reset() else {
            return;
        };
        if let Some(was) = HandSet::from_availability(&availability) {
            tracing::info!(status = was.label(), "status back: reset by the MCP server");
            self.offer_status_undo(was, known_end(was));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_names_the_status_that_was_reset() {
        assert_eq!(
            notice(HandSet::BeRightBack),
            "Your status is back to automatic (it was Be right back)."
        );
        assert_eq!(
            notice(HandSet::AppearAway),
            "Your status is back to automatic (it was Appear away)."
        );
    }

    #[test]
    fn the_end_of_a_status_set_here_is_kept_for_undo() {
        remember_set("BeRightBack", Some("2030-01-01T00:00:00.000Z"));
        assert_eq!(
            known_end(HandSet::BeRightBack),
            parse_iso_ms("2030-01-01T00:00:00.000Z")
        );
        // Another status was set here, or this one without an end: nothing to put back with.
        assert_eq!(known_end(HandSet::AppearAway), None);
        remember_set("BeRightBack", None);
        assert_eq!(known_end(HandSet::BeRightBack), None);
        remember_set("", None);
        assert_eq!(known_end(HandSet::BeRightBack), None);
    }
}
