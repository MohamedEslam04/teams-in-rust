//! The content of `ThreadActivity/…` messages: who was added, joined, was removed or left, and
//! the new name of a chat, a channel or a team. Chats send XML, meeting chats and channels JSON.

use crate::recaps::unescape_xml;
use serde_json::Value;

/// What happened to the members a line names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberChange {
    Added,
    Joined,
    Removed,
    Left,
}

/// Someone a member line is about. `name` is what the message itself calls them: often empty,
/// set for the guests of a meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub mri: String,
    pub name: Option<String>,
}

/// A member line: `by` did `change` to `who` (never empty). `by` is `None` for someone who joined
/// or left by themselves, and when the message does not say who did it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberLine {
    pub change: MemberChange,
    pub by: Option<String>,
    pub who: Vec<Member>,
}

/// The texts of every `<name>…</name>`, entities decoded.
fn element_texts(content: &str, name: &str) -> Vec<String> {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    content
        .split(open.as_str())
        .skip(1)
        .filter_map(|rest| rest.split_once(close.as_str()))
        .map(|(text, _)| unescape_xml(text.trim()))
        .collect()
}

/// The members a message of type `message_type` is about; `None` for other messages and for a
/// content that names nobody.
pub fn parse_members(message_type: &str, content: &str) -> Option<MemberLine> {
    let change = match message_type.strip_prefix("ThreadActivity/")? {
        "AddMember" => MemberChange::Added,
        "MemberJoined" => MemberChange::Joined,
        "DeleteMember" => MemberChange::Removed,
        "MemberLeft" => MemberChange::Left,
        _ => return None,
    };
    let text = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let (by, mut who): (Option<String>, Vec<Member>) =
        if let Ok(v) = serde_json::from_str::<Value>(content) {
            let who = v.get("members").and_then(Value::as_array)?;
            let who = who.iter().filter_map(|m| {
                Some(Member {
                    mri: text(m, "id")?,
                    name: text(m, "friendlyname"),
                })
            });
            (text(&v, "initiator"), who.collect())
        } else {
            let who = element_texts(content, "target").into_iter();
            let who = who.filter(|t| !t.is_empty());
            let by = element_texts(content, "initiator").into_iter().next();
            (
                by.filter(|b| !b.is_empty()),
                who.map(|mri| Member { mri, name: None }).collect(),
            )
        };
    let mut seen = std::collections::HashSet::new();
    who.retain(|m| seen.insert(m.mri.clone()));
    if who.is_empty() {
        return None;
    }
    // "MemberJoined" and "MemberLeft" carry an initiator who did not necessarily do it.
    let by = match change {
        MemberChange::Joined | MemberChange::Left => None,
        MemberChange::Added | MemberChange::Removed => by,
    };
    if let Some(b) = &by
        && who.iter().any(|m| m.mri == *b)
    {
        if who.len() == 1 {
            let change = match change {
                MemberChange::Added => MemberChange::Joined,
                _ => MemberChange::Left,
            };
            return Some(MemberLine {
                change,
                by: None,
                who,
            });
        }
        // Whoever starts a group chat is in its own list of added people.
        who.retain(|m| m.mri != *b);
    }
    Some(MemberLine { change, by, who })
}

/// The new name a rename message says, empty when the name was removed; `None` when it does not
/// say one. Chats send `<topicupdate>` XML, channels and teams JSON with a `newValue`.
pub fn new_topic(content: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<Value>(content) {
        return Some(v.get("newValue")?.as_str()?.trim().to_owned());
    }
    if content.contains("<value/>") || content.contains("<value />") {
        return Some(String::new());
    }
    element_texts(content, "value").into_iter().next()
}

/// The channels a `SpaceThreadChannelRenamed` message renamed: id, old name, new name. It carries
/// the team's channels before and after, as JSON text.
pub fn renamed_channels(content: &str) -> Vec<(String, String, String)> {
    let Ok(v) = serde_json::from_str::<Value>(content) else {
        return Vec::new();
    };
    let (Some(old), Some(new)) = (channel_list(&v, "oldValue"), channel_list(&v, "newValue"))
    else {
        return Vec::new();
    };
    new.into_iter()
        .filter_map(|(id, now)| {
            let (_, was) = old.iter().find(|(o, _)| *o == id)?;
            (*was != now && !was.is_empty() && !now.is_empty()).then(|| (id, was.clone(), now))
        })
        .collect()
}

/// The channels (id, name) listed as JSON text under `key` of a channel activity.
pub fn channel_list(v: &Value, key: &str) -> Option<Vec<(String, String)>> {
    let all: Value = serde_json::from_str(v.get(key)?.as_str()?).ok()?;
    let channel = |c: &Value| {
        Some((
            c.get("id")?.as_str()?.to_owned(),
            c.get("name")?.as_str()?.trim().to_owned(),
        ))
    };
    Some(all.as_array()?.iter().filter_map(channel).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(l: &MemberLine) -> Vec<&str> {
        l.who.iter().map(|m| m.mri.as_str()).collect()
    }

    #[test]
    fn an_added_line_lists_each_target_once_and_not_its_initiator() {
        let l = parse_members(
            "ThreadActivity/AddMember",
            "<addmember><eventtime>1</eventtime><initiator>8:orgid:a</initiator><rosterVersion>1</rosterVersion>\
             <target>8:orgid:a</target><target>8:orgid:b</target><target>28:bot</target><target>8:orgid:b</target>\
             <detailedtargetinfo><id>8:orgid:b</id></detailedtargetinfo></addmember>",
        )
        .unwrap();
        assert_eq!(l.change, MemberChange::Added);
        assert_eq!(l.by.as_deref(), Some("8:orgid:a"));
        assert_eq!(ids(&l), ["8:orgid:b", "28:bot"]);
    }

    #[test]
    fn someone_who_did_it_to_themselves_joined_or_left() {
        let of = |t: &str, tag: &str| {
            let xml = format!(
                "<{tag}><target>8:orgid:a</target><initiator>8:orgid:a</initiator></{tag}>"
            );
            let l = parse_members(&format!("ThreadActivity/{t}"), &xml).unwrap();
            (l.change, l.by)
        };
        assert_eq!(of("AddMember", "addmember"), (MemberChange::Joined, None));
        assert_eq!(
            of("DeleteMember", "deletemember"),
            (MemberChange::Left, None)
        );
    }

    #[test]
    fn a_meeting_line_does_not_say_who_added_the_person() {
        let l = parse_members(
            "ThreadActivity/MemberJoined",
            r#"{"eventtime":1,"initiator":"8:orgid:a","members":[{"id":"8:orgid:b","friendlyname":""},{"id":"8:teamsvisitor:1","friendlyname":"Mona"}]}"#,
        )
        .unwrap();
        assert_eq!((l.change, l.by), (MemberChange::Joined, None));
        assert_eq!(l.who[0].name, None);
        assert_eq!(l.who[1].name.as_deref(), Some("Mona"));
    }

    #[test]
    fn a_content_that_names_nobody_is_no_member_line() {
        for c in ["", "{}", "<addmember></addmember>", r#"{"members":[]}"#] {
            assert_eq!(parse_members("ThreadActivity/AddMember", c), None, "{c}");
        }
        assert_eq!(
            parse_members("ThreadActivity/TopicUpdate", "<target>8:a</target>"),
            None
        );
        assert_eq!(parse_members("RichText/Html", "<target>8:a</target>"), None);
    }

    #[test]
    fn a_new_name_is_read_from_both_shapes_and_an_empty_one_is_a_removed_name() {
        let xml = |v: &str| format!("<topicupdate><eventtime>1</eventtime>{v}</topicupdate>");
        assert_eq!(
            new_topic(&xml("<value>R&amp;D</value>")).as_deref(),
            Some("R&D")
        );
        assert_eq!(new_topic(&xml("<value></value>")).as_deref(), Some(""));
        assert_eq!(new_topic(&xml("<value/>")).as_deref(), Some(""));
        assert_eq!(new_topic(&xml("")), None);
        assert_eq!(
            new_topic(r#"{"oldValue":"a","newValue":"b"}"#).as_deref(),
            Some("b")
        );
        assert_eq!(new_topic("{}"), None);
        assert_eq!(new_topic(""), None);
    }
}
