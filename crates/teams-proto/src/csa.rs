//! Chat service aggregator: the list of teams, their channels, and chat metadata.

use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::Result;
use crate::shared_read::Reuse;
use crate::teams::TEAMS_RECENT;
use reqwest::Method;
use serde_json::Value;
use std::time::Duration;

/// A channel inside a team.
#[derive(Debug, Clone, PartialEq)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub is_general: bool,
}

/// A team and its channels.
#[derive(Debug, Clone, PartialEq)]
pub struct Team {
    pub id: String,
    pub name: String,
    pub channels: Vec<Channel>,
}

/// Chat metadata from the aggregator (titles and members are not in the chat-service list).
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMeta {
    pub id: String,
    pub title: Option<String>,
    pub is_one_on_one: bool,
    pub members: Vec<String>,
    /// MRIs of the members who muted the chat (the `isMuted` flag of each member).
    pub muted_by: Vec<String>,
    pub hidden: bool,
}

/// Teams, channels and chats.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub teams: Vec<Team>,
    pub chats: Vec<ChatMeta>,
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
}

/// Parses the `teams/users/me` response.
pub fn parse_snapshot(v: &Value) -> Snapshot {
    let teams = v
        .get("teams")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|t| {
                    // The v3 list also names the teams that were deleted.
                    !["isArchived", "isDeleted"]
                        .iter()
                        .any(|k| t.get(k).and_then(Value::as_bool).unwrap_or(false))
                })
                .filter_map(|t| {
                    let channels = t
                        .get("channels")
                        .and_then(Value::as_array)
                        .map(|c| {
                            c.iter()
                                .filter(|ch| {
                                    !ch.get("isDeleted")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false)
                                })
                                .filter_map(|ch| {
                                    let is_general = ch
                                        .get("isGeneral")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false);
                                    Some(Channel {
                                        id: s(ch, "id")?,
                                        // Only the General channel arrives without a name. Any
                                        // other channel without one is unknown, not "General".
                                        name: s(ch, "displayName")
                                            .or_else(|| is_general.then(|| "General".into()))
                                            .unwrap_or_default(),
                                        is_general,
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(Team {
                        id: s(t, "id")?,
                        name: s(t, "displayName").unwrap_or_default(),
                        channels,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let chats = v
        .get("chats")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    Some(ChatMeta {
                        id: s(c, "id")?,
                        title: s(c, "title"),
                        is_one_on_one: c
                            .get("isOneOnOne")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        members: c
                            .get("members")
                            .and_then(Value::as_array)
                            .map(|m| m.iter().filter_map(|x| s(x, "mri")).collect())
                            .unwrap_or_default(),
                        muted_by: c
                            .get("members")
                            .and_then(Value::as_array)
                            .map(|m| {
                                m.iter()
                                    .filter(|x| {
                                        x.get("isMuted").and_then(Value::as_bool) == Some(true)
                                    })
                                    .filter_map(|x| s(x, "mri"))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        // `hidden` is true for many active 1:1 chats, so it is not a visibility flag;
                        // deleted conversations are the ones to drop.
                        hidden: c
                            .get("isConversationDeleted")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Snapshot { teams, chats }
}

/// Whether the v3 answer can stand in for the v1 one: it lists the chats.
fn has_chats(v: &Value) -> bool {
    v.get("chats").is_some_and(Value::is_array)
}

impl Client {
    /// Fetches teams, channels and chat metadata.
    ///
    /// Read from the v3 answer (`csa/api/v3/teams/users/me`), which carries every field
    /// [`parse_snapshot`] reads (chat title, members and their mute flag, `isOneOnOne`,
    /// `isConversationDeleted`, the teams and their channels) and is the one request the
    /// management page and the chat list state send as well, so a start sends it once. The v1
    /// request (`csa/api/v1/teams/users/me`, the same 730 KB) is the fallback, for a v3 request
    /// that failed or an answer without chats. A request of this call that comes while one is in
    /// flight takes its answer; an older one is not reused ([`Client::snapshot_recent`] does).
    pub async fn snapshot(&self) -> Result<Snapshot> {
        self.snapshot_with(Reuse::Within(Duration::ZERO)).await
    }

    /// [`Client::snapshot`] for the first sync of a run: it also takes an answer up to
    /// [`TEAMS_RECENT`] old, such as the one the management page read at the same start.
    pub async fn snapshot_recent(&self) -> Result<Snapshot> {
        self.snapshot_with(Reuse::Within(TEAMS_RECENT)).await
    }

    /// [`Client::snapshot`] for a read that accepts an answer up to `age` old, or the one of a
    /// request already in flight: a sync that a push started (the caller checks that the answer
    /// lists what the push is about, and asks [`Client::snapshot`] when it does not).
    pub async fn snapshot_within(&self, age: Duration) -> Result<Snapshot> {
        self.snapshot_with(Reuse::Within(age)).await
    }

    async fn snapshot_with(&self, reuse: Reuse) -> Result<Snapshot> {
        match self.csa_v3_answer(reuse).await {
            Ok(v) if has_chats(&v) => return Ok(parse_snapshot(&v)),
            Ok(_) => tracing::warn!("csa: the v3 answer has no chats, reading v1"),
            Err(e) => tracing::warn!(err = %e, "csa: the v3 request failed, reading v1"),
        }
        let url = "https://teams.microsoft.com/api/csa/api/v1/teams/users/me?isPrefetch=false&enableMembershipSummary=true";
        let v = self
            .csa_reads
            .snapshot
            .get(Reuse::Within(Duration::ZERO), || {
                self.json(Endpoint::CsaGetSnapshot, Method::GET, url, None)
            })
            .await?;
        Ok(parse_snapshot(&v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_channels_and_a_host_team_from_another_organization_are_listed() {
        let snap = parse_snapshot(&json!({"teams": [
            {"id": "19:own@thread.tacv2", "displayName": "Design", "channels": [
                {"id": "19:own@thread.tacv2", "displayName": "General", "isGeneral": true},
                {"id": "19:sh@thread.tacv2", "displayName": "Partners", "isShared": true,
                 "channelType": 2}
            ]},
            {"id": "19:host@thread.tacv2", "displayName": "Fabrikam", "channels": [
                {"id": "19:in@thread.tacv2", "displayName": "Joint work", "isShared": true,
                 "isMember": true}
            ]}
        ]}));
        let names: Vec<(&str, Vec<&str>)> = snap
            .teams
            .iter()
            .map(|t| {
                (
                    t.name.as_str(),
                    t.channels.iter().map(|c| c.name.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("Design", vec!["General", "Partners"]),
                ("Fabrikam", vec!["Joint work"])
            ]
        );
    }

    #[test]
    fn parses_teams_and_chats() {
        let snap = parse_snapshot(&json!({
            "teams": [
                {"id": "19:t1@thread.tacv2", "displayName": "Contoso Ltd.", "channels": [
                    {"id": "19:t1@thread.tacv2", "displayName": "General", "isGeneral": true},
                    {"id": "19:c2@thread.tacv2", "displayName": "tech only"},
                    {"id": "19:c3@thread.tacv2", "displayName": "old", "isDeleted": true}
                ]},
                {"id": "19:arch@thread.tacv2", "displayName": "Archived", "isArchived": true, "channels": []}
            ],
            "chats": [
                {"id": "19:g@thread.v2", "title": "Morning Standup", "isOneOnOne": false, "members": [{"mri": "8:orgid:a"}, {"mri": "8:orgid:b", "isMuted": true}]},
                {"id": "19:a_b@unq.gbl.spaces", "title": "", "isOneOnOne": true, "hidden": true, "members": [{"mri": "8:orgid:a"}]},
                {"id": "19:gone@thread.v2", "isConversationDeleted": true}
            ]
        }));
        assert_eq!(snap.teams.len(), 1);
        assert_eq!(snap.teams[0].channels.len(), 2);
        assert!(snap.teams[0].channels[0].is_general);
        assert_eq!(snap.chats[0].title.as_deref(), Some("Morning Standup"));
        assert_eq!(snap.chats[1].title, None);
        assert!(snap.chats[1].is_one_on_one);
        assert!(
            !snap.chats[1].hidden,
            "hidden:true must not hide an active 1:1 chat"
        );
        assert!(snap.chats[2].hidden);
        assert_eq!(snap.chats[0].members, vec!["8:orgid:a", "8:orgid:b"]);
        assert_eq!(snap.chats[0].muted_by, vec!["8:orgid:b"]);
        assert!(snap.chats[1].muted_by.is_empty());
    }

    #[test]
    fn the_v3_answer_stands_in_for_v1_only_when_it_lists_chats() {
        assert!(has_chats(&json!({"teams": [], "chats": []})));
        assert!(!has_chats(&json!({"teams": []})));
        assert!(!has_chats(&json!({"chats": null})));
    }

    #[test]
    fn a_deleted_team_of_the_v3_list_is_not_a_team() {
        let snap = parse_snapshot(&json!({"teams": [
            {"id": "19:a@thread.tacv2", "displayName": "Live", "channels": []},
            {"id": "19:b@thread.tacv2", "displayName": "Gone", "isDeleted": true, "channels": []}
        ]}));
        assert_eq!(snap.teams.len(), 1);
        assert_eq!(snap.teams[0].name, "Live");
    }

    #[test]
    fn tolerates_empty() {
        assert_eq!(parse_snapshot(&json!({})), Snapshot::default());
    }

    #[test]
    fn a_channel_without_a_name_is_general_only_when_it_is_the_general_channel() {
        let snap = parse_snapshot(&json!({"teams": [{"id": "19:t@thread.tacv2", "channels": [
            {"id": "19:t@thread.tacv2", "isGeneral": true},
            {"id": "19:p@thread.tacv2", "channelType": 1},
            {"id": "19:q@thread.tacv2", "displayName": "", "channelType": 1}
        ]}]}));
        let names: Vec<&str> = snap.teams[0]
            .channels
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["General", "", ""]);
    }
}
