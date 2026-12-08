//! Which syncs a push may start, and how old a team list they may reuse.
//!
//! A sync reads the conversation list and the whole-teams snapshot (`csa/api/v3/teams/users/me`,
//! 750 KB, 4-6 s). Pushes used to start one each: a message in a conversation the store did not
//! list, a thread update for one, every reconnect of the live link. A conversation that no list
//! ever returns made every one of its messages cost a full snapshot, and a flapping link made it
//! one per reconnect (47 in one day). Now a push sync
//!
//! - runs one at a time: pushes that arrive meanwhile are folded into one more run
//!   ([`PushedSyncs`]);
//! - reuses a snapshot up to [`SNAPSHOT_REUSE`] old, unless it does not list the conversation the
//!   push is about ([`covers`]): a new chat, team or channel is always read fresh;
//! - leaves a conversation alone for [`UNLISTED_FOR`] once a fresh read still did not list it.
//!
//! The first sync of a run, the explicit ones (clearing the cache, the live service's "resync")
//! and the periodic one (`live.rs`) read fresh, so renames and removals still arrive.

use std::collections::HashMap;
use std::time::{Duration, Instant};
use teams_proto::csa::Snapshot;

/// A push sync takes the team list read this recently instead of reading it again.
pub(super) const SNAPSHOT_REUSE: Duration = Duration::from_secs(120);

/// A conversation that a fresh read did not list is not synced for again this long.
const UNLISTED_FOR: Duration = Duration::from_secs(10 * 60);

/// How often a full sync runs by itself, so a rename, a new team or a removed channel that no
/// push announced still arrives.
pub(super) const PERIODIC_EVERY: Duration = Duration::from_secs(20 * 60);

/// The state of the push-started syncs.
#[derive(Debug, Default)]
pub(super) struct PushedSyncs {
    running: bool,
    /// A push came while a sync ran: one more run follows.
    again: bool,
    /// The conversations the pushes since the last run named.
    queued: Vec<String>,
    /// When a fresh read last failed to list a conversation.
    unlisted: HashMap<String, Instant>,
}

impl PushedSyncs {
    /// A push asks for a sync; `conv` is the conversation it is about (none for a reconnect).
    /// True: the caller runs the sync, then calls [`PushedSyncs::finished`]. False: no sync is
    /// needed, or the one running will be followed by another.
    pub(super) fn request(&mut self, conv: Option<&str>, now: Instant) -> bool {
        if let Some(c) = conv
            && self
                .unlisted
                .get(c)
                .is_some_and(|t| now.saturating_duration_since(*t) < UNLISTED_FOR)
        {
            return false;
        }
        if let Some(c) = conv
            && !self.queued.iter().any(|q| q == c)
        {
            self.queued.push(c.to_owned());
        }
        if self.running {
            self.again = true;
            return false;
        }
        self.running = true;
        true
    }

    /// The conversations the pushes named since the last call: what the next run must find.
    pub(super) fn take_wanted(&mut self) -> Vec<String> {
        self.again = false;
        std::mem::take(&mut self.queued)
    }

    /// The run is done. True: pushes came in meanwhile, run once more.
    pub(super) fn finished(&mut self) -> bool {
        if self.again {
            return true;
        }
        self.running = false;
        false
    }

    /// A fresh read did not list `conv` (and the store has no row for it either).
    pub(super) fn note_unlisted(&mut self, conv: &str, now: Instant) {
        self.unlisted.insert(conv.to_owned(), now);
    }
}

/// True if `snap` lists `conv`: as a chat, or as a channel of a team.
pub(super) fn lists(snap: &Snapshot, conv: &str) -> bool {
    snap.chats.iter().any(|c| c.id == conv)
        || snap
            .teams
            .iter()
            .any(|t| t.channels.iter().any(|c| c.id == conv))
}

/// True if `snap` lists every conversation of `wanted`: a snapshot read earlier may serve a sync
/// that looks for them.
pub(super) fn covers(snap: &Snapshot, wanted: &[String]) -> bool {
    wanted.iter().all(|w| lists(snap, w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_proto::csa::{Channel, ChatMeta, Team};

    fn chat(id: &str) -> ChatMeta {
        ChatMeta {
            id: id.into(),
            title: None,
            is_one_on_one: false,
            members: vec![],
            muted_by: vec![],
            hidden: false,
        }
    }

    fn snap(chats: &[&str], channels: &[&str]) -> Snapshot {
        Snapshot {
            chats: chats.iter().map(|c| chat(c)).collect(),
            teams: vec![Team {
                id: "19:team".into(),
                name: "Team".into(),
                channels: channels
                    .iter()
                    .map(|c| Channel {
                        id: (*c).into(),
                        name: "Channel".into(),
                        is_general: false,
                    })
                    .collect(),
            }],
        }
    }

    #[test]
    fn the_first_push_runs_and_a_burst_during_the_run_makes_one_more_run() {
        let mut g = PushedSyncs::default();
        let t = Instant::now();
        assert!(g.request(Some("19:a"), t), "the first push runs");
        assert_eq!(g.take_wanted(), vec!["19:a".to_string()]);
        for c in ["19:b", "19:c", "19:b", "19:d"] {
            assert!(!g.request(Some(c), t), "pushes during the run only queue");
        }
        assert!(g.finished(), "one more run for the whole burst");
        assert_eq!(
            g.take_wanted(),
            vec!["19:b".to_string(), "19:c".to_string(), "19:d".to_string()],
            "each conversation once"
        );
        assert!(!g.finished(), "and then it is done");
        assert!(g.request(Some("19:e"), t), "the next push runs at once");
    }

    #[test]
    fn a_reconnect_during_a_run_is_folded_in_too() {
        let mut g = PushedSyncs::default();
        let t = Instant::now();
        assert!(g.request(None, t));
        g.take_wanted();
        assert!(!g.request(None, t));
        assert!(g.finished());
        assert!(g.take_wanted().is_empty());
        assert!(!g.finished());
    }

    #[test]
    fn a_conversation_no_read_lists_is_left_alone_for_a_while() {
        let mut g = PushedSyncs::default();
        let t = Instant::now();
        assert!(g.request(Some("19:ghost"), t));
        g.take_wanted();
        g.note_unlisted("19:ghost", t);
        assert!(!g.finished());
        // Each of its messages used to cost a whole-teams snapshot.
        for s in [1, 60, 599] {
            assert!(
                !g.request(Some("19:ghost"), t + Duration::from_secs(s)),
                "{s} s later"
            );
        }
        assert!(
            g.request(Some("19:ghost"), t + UNLISTED_FOR),
            "asked again after the wait"
        );
    }

    #[test]
    fn another_conversation_is_never_held_back_by_an_unlisted_one() {
        let mut g = PushedSyncs::default();
        let t = Instant::now();
        g.note_unlisted("19:ghost", t);
        assert!(g.request(Some("19:new-chat"), t));
    }

    #[test]
    fn a_snapshot_serves_a_push_only_when_it_lists_the_conversation() {
        let s = snap(&["19:chat"], &["19:channel"]);
        assert!(covers(&s, &[]), "a reconnect looks for nothing");
        assert!(covers(&s, &["19:chat".into(), "19:channel".into()]));
        assert!(
            !covers(&s, &["19:chat".into(), "19:brand-new".into()]),
            "a new chat needs a fresh read"
        );
        assert!(!covers(&Snapshot::default(), &["19:chat".into()]));
    }
}
