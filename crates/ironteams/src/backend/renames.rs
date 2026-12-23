//! Renames as they arrive live: a chat, a channel or a team takes its new name at once, and a
//! sync that still reads the old one (a push's sync may reuse a team list `SNAPSHOT_REUSE` old,
//! and the aggregator can lag behind the chat service) does not bring it back.

use super::Engine;
use super::util::{others_of, row_title};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use store::{ConvFilter, ConvKind, TeamRow};
use teams_proto::model::Message;
use teams_proto::thread_activity::{new_topic, renamed_channels};

/// How long an old name is refused after a rename; well past the oldest answer a sync reads.
const HOLD: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone)]
struct Rename {
    /// The names it had before, within [`HOLD`].
    was: Vec<String>,
    /// Empty: the name was removed.
    now: String,
    /// When the rename message was written; 0 for a rename made here, whose message follows.
    compose_ms: i64,
    at: Instant,
}

/// The renames of the last [`HOLD`], by conversation id or [`team_key`].
#[derive(Debug, Clone, Default)]
pub(super) struct Renames(HashMap<String, Rename>);

/// A team's id is also its General channel's, so a team's name has a key of its own.
pub(super) fn team_key(id: &str) -> String {
    format!("team:{id}")
}

impl Renames {
    /// Records that `key`, called `was`, is now called `now`. False when a newer rename of it is
    /// known already (a line delivered again).
    pub(super) fn note(
        &mut self,
        key: &str,
        was: &str,
        now: &str,
        compose_ms: i64,
        at: Instant,
    ) -> bool {
        self.0
            .retain(|_, r| at.saturating_duration_since(r.at) < HOLD);
        let mut names = vec![was.to_owned()];
        let mut newest = compose_ms;
        if let Some(r) = self.0.remove(key) {
            if compose_ms != 0 && compose_ms < r.compose_ms {
                self.0.insert(key.to_owned(), r);
                return false;
            }
            newest = newest.max(r.compose_ms);
            names.extend(r.was);
            names.push(r.now);
        }
        names.retain(|n| n != now);
        let rename = Rename {
            was: names,
            now: now.to_owned(),
            compose_ms: newest,
            at,
        };
        self.0.insert(key.to_owned(), rename);
        true
    }

    /// The name of `key` among those the services gave, best first: the first one that is not
    /// blank and not a name it had before a rename of the last [`HOLD`], else the new name of
    /// that rename, else nothing.
    pub(super) fn pick<'a>(
        &'a self,
        key: &str,
        names: &[Option<&'a str>],
        at: Instant,
    ) -> Option<&'a str> {
        let held = self
            .0
            .get(key)
            .filter(|r| at.saturating_duration_since(r.at) < HOLD);
        names
            .iter()
            .flatten()
            .copied()
            .find(|n| !n.trim().is_empty() && held.is_none_or(|r| !r.was.iter().any(|w| w == n)))
            .or_else(|| held.map(|r| r.now.as_str()))
    }
}

impl Engine {
    /// The renames a sync has to respect. A copy, so no lock is held while the store's is taken.
    pub(super) fn renames_now(&self) -> Renames {
        self.renames.lock().unwrap().clone()
    }

    /// Applies a live rename message. `existed`: the line was stored before it arrived; then only
    /// a recent one counts, an old one delivered again must not undo later renames.
    pub(super) fn apply_rename(&self, m: &Message, existed: bool) {
        let Some(what) = m.message_type.strip_prefix("ThreadActivity/") else {
            return;
        };
        let age = teams_proto::time::now_ms() - m.compose_ms;
        if existed && age >= HOLD.as_millis() as i64 {
            return;
        }
        match what {
            "TopicUpdate" | "TopicTopicUpdated" => {
                if let Some(name) = new_topic(&m.content) {
                    let channel = what == "TopicTopicUpdated";
                    self.rename_conversation(&m.conversation_id, &name, channel, m.compose_ms);
                }
            }
            "SpaceThreadChannelRenamed" => {
                for (id, _, name) in renamed_channels(&m.content) {
                    self.rename_conversation(&id, &name, true, m.compose_ms);
                }
            }
            // It names the team, in whichever of its channels the line sits.
            "SpaceTopicUpdated" => {
                if let Some(name) = new_topic(&m.content).filter(|n| !n.is_empty()) {
                    self.rename_team_of(&m.conversation_id, &name, m.compose_ms);
                }
            }
            _ => {}
        }
    }

    /// Gives a group or meeting chat, or a channel when the message is one that names channels,
    /// its new name. A chat whose name was removed is titled by its members again.
    fn rename_conversation(&self, conv: &str, name: &str, channels: bool, compose_ms: i64) {
        let row = self.store.lock().unwrap().conversation(conv);
        let Ok(Some(row)) = row else { return };
        let title = match row.kind {
            ConvKind::Channel if channels && !name.is_empty() => name.to_owned(),
            ConvKind::Group | ConvKind::Meeting => {
                let members = self.members_known(conv).unwrap_or_default();
                let others: Vec<String> =
                    others_of(&members, &self.me).into_iter().cloned().collect();
                let names = self.store.lock().unwrap().display_names(&others);
                let names = names.unwrap_or_default().into_iter().map(|(_, n)| n);
                row_title(row.kind, name, &names.collect::<Vec<_>>(), "")
            }
            _ => return,
        };
        if !self.hold_name(conv, &row.title, name, compose_ms) {
            return;
        }
        if row.kind == ConvKind::Channel {
            self.lists_channel_renamed(conv, name);
        }
        self.set_title(conv, &title);
    }

    /// Records a rename for the syncs that follow; see [`Renames::note`].
    pub(super) fn hold_name(&self, key: &str, was: &str, now: &str, compose_ms: i64) -> bool {
        let mut renames = self.renames.lock().unwrap();
        renames.note(key, was, now, compose_ms, Instant::now())
    }

    /// Renames the team the channel `conv` is in: its row in the Teams list and the "Team ›
    /// Channel" of its channels.
    fn rename_team_of(&self, conv: &str, name: &str, compose_ms: i64) {
        let team = {
            let st = self.store.lock().unwrap();
            let id = st
                .conversation(conv)
                .ok()
                .flatten()
                .and_then(|c| c.team_id)
                .unwrap_or_else(|| conv.to_owned());
            let teams = st.teams().unwrap_or_default();
            teams.into_iter().find(|t| t.id == id)
        };
        let Some(team) = team else { return };
        if !self.hold_name(&team_key(&team.id), &team.name, name, compose_ms) {
            return;
        }
        {
            let mut st = self.store.lock().unwrap();
            let mut rows = st
                .conversations(ConvFilter::Channels, 100_000)
                .unwrap_or_default();
            rows.retain(|c| c.team_id.as_deref() == Some(team.id.as_str()));
            for c in &mut rows {
                c.team_name = Some(name.to_owned());
            }
            let team = TeamRow {
                id: team.id,
                name: name.to_owned(),
            };
            if let Err(err) = st
                .upsert_team(&team)
                .and_then(|()| st.upsert_conversations(&rows))
            {
                tracing::warn!(%err, "storing a team's new name failed");
            }
        }
        self.mark(|d| {
            d.chats = true;
            d.teams = true;
            d.header = true;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_name_is_refused_and_a_third_one_is_taken() {
        let (mut r, t) = (Renames::default(), Instant::now());
        assert_eq!(r.pick("c", &[None, Some(" "), Some("A")], t), Some("A"));
        assert_eq!(r.pick("c", &[None], t), None);
        assert!(r.note("c", "A", "B", 10, t));
        assert!(r.note("c", "B", "C", 20, t));
        assert_eq!(r.pick("c", &[Some("A")], t), Some("C"));
        assert_eq!(r.pick("c", &[Some("B"), Some("C")], t), Some("C"));
        // Renamed again where no push told us.
        assert_eq!(r.pick("c", &[Some("A"), Some("D")], t), Some("D"));
        assert_eq!(r.pick("other", &[Some("A")], t), Some("A"));
        assert_eq!(r.pick("c", &[Some("A")], t + HOLD), Some("A"));
    }

    #[test]
    fn a_name_given_back_or_removed_holds_too() {
        let (mut r, t) = (Renames::default(), Instant::now());
        r.note("c", "A", "B", 10, t);
        r.note("c", "B", "A", 20, t);
        assert_eq!(r.pick("c", &[Some("B")], t), Some("A"));
        assert_eq!(r.pick("c", &[Some("A")], t), Some("A"));
        r.note("c", "A", "", 30, t);
        assert_eq!(r.pick("c", &[Some("A"), None], t), Some(""));
    }

    #[test]
    fn a_line_delivered_again_does_not_undo_a_later_rename() {
        let (mut r, t) = (Renames::default(), Instant::now());
        assert!(r.note("c", "A", "B", 10, t));
        // Made here: no message yet, then its own message.
        assert!(r.note("c", "B", "C", 0, t));
        assert!(!r.note("c", "C", "A", 5, t), "older than the last message");
        assert!(r.note("c", "C", "C", 20, t));
        assert_eq!(r.pick("c", &[Some("B")], t), Some("C"));
        assert_eq!(r.pick("c", &[Some("A")], t), Some("C"));
    }
}
