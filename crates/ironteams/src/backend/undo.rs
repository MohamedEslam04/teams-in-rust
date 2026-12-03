//! "Undo" after deleting a message or hiding a chat: a notice with an Undo button that stays a few
//! seconds, as in Teams. One undo is offered at a time; a newer one replaces it.
//!
//! A deleted message is only soft-deleted on the service, so Undo clears its `deletetime`
//! (`Client::undelete_message`) and puts back the row that was kept here. A hidden chat is shown
//! again, on the service too (`Client::set_hidden(false)`, which also clears the history time).

use super::Engine;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::MessageRow;

/// How long an offered undo is accepted. The notice itself goes after 5 s (`UiHandle::undo_toast`);
/// the rest is for a click that lands as it goes.
const ACCEPT_FOR: Duration = Duration::from_secs(8);

/// What Undo puts back.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Undo {
    /// A message deleted in `conv` (the conversation as the delete addressed it), as it was.
    Delete { conv: String, row: Box<MessageRow> },
    /// A chat hidden from the list.
    Hide { conv: String },
}

/// The undo on offer, by the number its notice carries.
#[derive(Default)]
pub(super) struct State {
    last: u64,
    offered: Option<(u64, Instant, Undo)>,
}

impl State {
    /// Offers `undo`, replacing the one before; returns the number the notice carries.
    pub(super) fn offer(&mut self, undo: Undo, now: Instant) -> u64 {
        self.last += 1;
        self.offered = Some((self.last, now, undo));
        self.last
    }

    /// The undo behind `token`, once: `None` when it was replaced, taken or is too old.
    pub(super) fn take(&mut self, token: u64, now: Instant) -> Option<Undo> {
        match self.offered.take() {
            Some((n, at, undo))
                if n == token && now.saturating_duration_since(at) <= ACCEPT_FOR =>
            {
                Some(undo)
            }
            // Not this one: it stays on offer for its own notice.
            other => {
                self.offered = other;
                None
            }
        }
    }
}

impl Engine {
    /// Shows the notice `text` with an Undo button for `undo`.
    pub(super) fn offer_undo(&self, undo: Undo, text: &str) {
        let token = self.undo.lock().unwrap().offer(undo, Instant::now());
        self.ui.undo_toast(text.to_string(), token);
    }

    /// The Undo button was pressed on the notice numbered `token`.
    pub(super) async fn undo_cmd(self: &Arc<Self>, token: u64) -> anyhow::Result<()> {
        let taken = self.undo.lock().unwrap().take(token, Instant::now());
        let Some(undo) = taken else {
            tracing::debug!("undo: nothing to undo any more");
            return Ok(());
        };
        match undo {
            Undo::Delete { conv, row } => {
                if let Err(err) = self.client.undelete_message(&conv, &row.id).await {
                    tracing::warn!(%err, "undoing a message delete failed");
                    self.ui
                        .banner("Couldn't bring the message back. Try again later.".into());
                    return Ok(());
                }
                self.store.lock().unwrap().upsert_message(&row)?;
                self.mark(|d| d.messages = true);
                tracing::info!("undo: message restored");
            }
            Undo::Hide { conv } => {
                self.show_chat_again(&conv).await;
                tracing::info!("undo: chat shown again");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hide(conv: &str) -> Undo {
        Undo::Hide { conv: conv.into() }
    }

    #[test]
    fn an_offer_is_taken_once_with_its_own_number() {
        let t0 = Instant::now();
        let mut s = State::default();
        let a = s.offer(hide("c1"), t0);
        assert_eq!(s.take(a, t0), Some(hide("c1")));
        assert_eq!(s.take(a, t0), None, "taken: a second click does nothing");
    }

    #[test]
    fn a_newer_offer_replaces_the_older_one() {
        let t0 = Instant::now();
        let mut s = State::default();
        let a = s.offer(hide("c1"), t0);
        let b = s.offer(hide("c2"), t0);
        assert_ne!(a, b);
        assert_eq!(s.take(a, t0), None, "the old notice's button is dead");
        assert_eq!(
            s.take(b, t0),
            Some(hide("c2")),
            "and the new one still works"
        );
    }

    #[test]
    fn a_wrong_number_leaves_the_offer_on() {
        let t0 = Instant::now();
        let mut s = State::default();
        let a = s.offer(hide("c1"), t0);
        assert_eq!(s.take(a + 7, t0), None);
        assert_eq!(s.take(a, t0), Some(hide("c1")));
    }

    #[test]
    fn an_old_offer_is_not_accepted() {
        let t0 = Instant::now();
        let mut s = State::default();
        let a = s.offer(hide("c1"), t0);
        assert_eq!(s.take(a, t0 + ACCEPT_FOR + Duration::from_secs(1)), None);
    }
}
