//! "Undo" after deleting a message or hiding a chat: a notice with an Undo button that stays a few
//! seconds, as in Teams. One undo is offered at a time; a newer one replaces it.
//!
//! A deleted message is only soft-deleted on the service, so Undo clears its `deletetime`
//! (`Client::undelete_message`) and puts back the row that was kept here. A hidden chat is shown
//! again, on the service too (`Client::set_hidden(false)`, which also clears the history time).

use super::Engine;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use store::MessageRow;

/// How long an offered undo is accepted. The notice itself goes after 5 s (`UiHandle::undo_toast`);
/// the rest is for a click that lands as it goes.
const ACCEPT_FOR: Duration = Duration::from_secs(8);

/// How many of my deleted messages stay restorable from their row ("Undo" under "This message has
/// been deleted") for the session.
const KEEP: usize = 50;

/// What Undo puts back.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Undo {
    /// A message deleted in `conv` (the conversation as the delete addressed it), as it was.
    Delete { conv: String, row: Box<MessageRow> },
    /// A chat hidden from the list.
    Hide { conv: String },
    /// My hand-set status reset by an action of mine (`status_back`): `was` goes back, with its
    /// end (ms) when it had one.
    Status {
        was: teams_proto::status_back::HandSet,
        until_ms: Option<i64>,
    },
}

/// The undo on offer, by the number its notice carries.
#[derive(Default)]
pub(super) struct State {
    last: u64,
    offered: Option<(u64, Instant, Undo)>,
    /// My messages deleted in this session, oldest first, each with the conversation the delete
    /// addressed and the row as it was. The notice's Undo goes after seconds; the deleted row's
    /// own Undo link stays for the session.
    kept: VecDeque<(String, MessageRow)>,
}

impl State {
    /// Offers `undo`, replacing the one before; returns the number the notice carries.
    pub(super) fn offer(&mut self, undo: Undo, now: Instant) -> u64 {
        self.last += 1;
        self.offered = Some((self.last, now, undo));
        self.last
    }

    /// Keeps `row`, deleted in `conv`, for the row's Undo link (the oldest past `KEEP` go).
    pub(super) fn keep(&mut self, conv: String, row: MessageRow) {
        self.kept.retain(|(_, r)| r.id != row.id);
        self.kept.push_back((conv, row));
        while self.kept.len() > KEEP {
            self.kept.pop_front();
        }
    }

    /// The row deleted as `id` still can be brought back.
    pub(super) fn is_kept(&self, id: &str) -> bool {
        self.kept.iter().any(|(_, r)| r.id == id)
    }

    /// The conversation and the row kept for `id`, left kept (it goes when the service accepted
    /// the undo, `forget`).
    pub(super) fn kept(&self, id: &str) -> Option<(String, MessageRow)> {
        self.kept.iter().find(|(_, r)| r.id == id).cloned()
    }

    /// `id` is back (or gone for good): no Undo link, and no notice button either.
    pub(super) fn forget(&mut self, id: &str) {
        self.kept.retain(|(_, r)| r.id != id);
        if matches!(&self.offered, Some((_, _, Undo::Delete { row, .. })) if row.id == id) {
            self.offered = None;
        }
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
    /// My deleted message `id` has an Undo link (deleted in this session, `State::keep`).
    pub(super) fn can_undelete(&self, id: &str) -> bool {
        self.undo.lock().unwrap().is_kept(id)
    }

    /// The Undo link on a deleted message of mine: asks the service to bring it back, puts the
    /// kept row back here and draws it again. When the service refuses, the message stays kept so
    /// the link can be tried once more.
    pub(super) async fn undelete_kept(self: &Arc<Self>, id: &str) {
        let kept = self.undo.lock().unwrap().kept(id);
        let Some((conv, row)) = kept else {
            tracing::debug!("undo: that message is not kept any more");
            return;
        };
        if let Err(err) = self.client.undelete_message(&conv, &row.id).await {
            tracing::warn!(%err, "undoing a message delete failed");
            self.ui
                .banner("Couldn't bring the message back. Try again later.".into());
            return;
        }
        let stored = self.store.lock().unwrap().upsert_message(&row);
        if let Err(err) = stored {
            tracing::warn!(%err, "undo: the message could not be stored again");
        }
        self.undo.lock().unwrap().forget(id);
        self.mark(|d| d.messages = true);
        tracing::info!("undo: message restored from its row");
    }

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
                self.undo.lock().unwrap().forget(&row.id);
                self.mark(|d| d.messages = true);
                tracing::info!("undo: message restored");
            }
            Undo::Hide { conv } => {
                self.show_chat_again(&conv).await;
                tracing::info!("undo: chat shown again");
            }
            Undo::Status { was, until_ms } => self.undo_status(was, until_ms).await,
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

    fn row(id: &str) -> MessageRow {
        MessageRow {
            id: id.into(),
            conversation_id: "c1".into(),
            parent_id: None,
            sender_mri: "8:me".into(),
            sender_name: "Me".into(),
            compose_ms: 1,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content_html: "<p>hello</p>".into(),
            client_message_id: None,
            reactions_json: String::new(),
        }
    }

    #[test]
    fn a_deleted_message_stays_restorable_past_the_notice() {
        let t0 = Instant::now();
        let mut s = State::default();
        s.keep("c1".into(), row("m1"));
        let n = s.offer(
            Undo::Delete {
                conv: "c1".into(),
                row: Box::new(row("m1")),
            },
            t0,
        );
        // The notice's button is dead after a while, the row's link is not.
        assert_eq!(s.take(n, t0 + ACCEPT_FOR + Duration::from_secs(1)), None);
        assert!(s.is_kept("m1"));
        assert_eq!(
            s.kept("m1").map(|(c, r)| (c, r.id)),
            Some(("c1".into(), "m1".into()))
        );
        assert!(!s.is_kept("m2"), "only what was deleted");
    }

    #[test]
    fn forgetting_a_message_takes_away_its_link_and_its_notice() {
        let t0 = Instant::now();
        let mut s = State::default();
        s.keep("c1".into(), row("m1"));
        let n = s.offer(
            Undo::Delete {
                conv: "c1".into(),
                row: Box::new(row("m1")),
            },
            t0,
        );
        s.forget("m1");
        assert!(!s.is_kept("m1"));
        assert_eq!(
            s.take(n, t0),
            None,
            "restored from the row: the notice has nothing left"
        );
    }

    #[test]
    fn forgetting_one_message_leaves_another_notice_alone() {
        let t0 = Instant::now();
        let mut s = State::default();
        s.keep("c1".into(), row("m1"));
        s.keep("c1".into(), row("m2"));
        let n = s.offer(
            Undo::Delete {
                conv: "c1".into(),
                row: Box::new(row("m2")),
            },
            t0,
        );
        s.forget("m1");
        assert!(s.is_kept("m2"));
        assert!(s.take(n, t0).is_some());
    }

    #[test]
    fn only_the_newest_deleted_messages_are_kept() {
        let mut s = State::default();
        for i in 0..KEEP + 5 {
            s.keep("c1".into(), row(&format!("m{i}")));
        }
        assert!(!s.is_kept("m0"), "the oldest went");
        assert!(s.is_kept(&format!("m{}", KEEP + 4)));
        s.keep("c1".into(), row("m10"));
        s.keep("c1".into(), row("m10"));
        assert_eq!(s.kept.iter().filter(|(_, r)| r.id == "m10").count(), 1);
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
    fn a_status_reset_is_undone_with_its_end() {
        let t0 = Instant::now();
        let mut s = State::default();
        let status = Undo::Status {
            was: teams_proto::status_back::HandSet::BeRightBack,
            until_ms: Some(42),
        };
        let n = s.offer(status.clone(), t0);
        assert_eq!(s.take(n, t0), Some(status));
        assert_eq!(s.take(n, t0), None, "taken: a second click does nothing");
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
