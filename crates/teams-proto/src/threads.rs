//! Creating group chats and managing their roster and topic.
//!
//! Endpoints are in `docs/research/open-source.md` §3.3 (better-teams, purple-teams, Jezza).
//! None of these have been run live against a shared chat: they are visible to other people.
//! Adding people, removing them and the group photo follow the Teams web client's own requests.

use crate::chatsvc::encode_conversation;
use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use reqwest::Method;
use serde_json::{Value, json};

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The deterministic id of the 1:1 chat between two people: `19:<low>_<high>@unq.gbl.spaces`
/// with both AAD object ids lowercased and sorted. It needs no create call.
pub fn one_on_one_id(oid_a: &str, oid_b: &str) -> String {
    let (a, b) = (oid_a.to_ascii_lowercase(), oid_b.to_ascii_lowercase());
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    format!("19:{lo}_{hi}@unq.gbl.spaces")
}

/// Body for `POST /v1/threads` creating a group chat. The creator comes first and every member
/// is an admin, which is how Teams lets any member manage a group chat.
pub fn create_group_body(self_mri: &str, members: &[String], topic: Option<&str>) -> Value {
    let mut roster = vec![json!({"id": self_mri, "role": "Admin"})];
    roster.extend(
        members
            .iter()
            .filter(|m| m.as_str() != self_mri)
            .map(|m| json!({"id": m, "role": "Admin"})),
    );
    let mut props = json!({"threadType": "chat", "chatFilesIndexId": "2"});
    if let Some(t) = topic.filter(|t| !t.is_empty()) {
        props["topic"] = Value::from(t);
    }
    json!({"members": roster, "properties": props})
}

/// Body for renaming a thread. An empty topic clears the name.
pub fn rename_body(topic: &str) -> Value {
    json!({ "topic": topic })
}

const DAY_MS: i64 = 86_400_000;

/// The most days of history Teams' "Include history from the past N days" takes.
pub const MAX_HISTORY_DAYS: u32 = 999;

/// How much of a chat's history a person added to it can read: the three choices of Teams' Add
/// people dialog ("Don't include history", "Include history from the past N days", "Include all
/// chat history").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryShare {
    #[default]
    None,
    Days(u32),
    All,
}

impl HistoryShare {
    /// The `shareHistoryTime` of the roster change: -1 shares none, 0 shares all, and the start
    /// of the last N days (epoch ms) shares those days. The web client keeps -1/0/N days in its
    /// dialog and turns N into `now - N * 86400000` before the REST call (facts from its code).
    pub fn share_history_time(self, now_ms: i64) -> i64 {
        match self {
            HistoryShare::None => -1,
            HistoryShare::All => 0,
            HistoryShare::Days(d) => now_ms - i64::from(d.clamp(1, MAX_HISTORY_DAYS)) * DAY_MS,
        }
    }

    /// The choice from the UI's word: `none`, `all` or `days:N` (N from 1 to 999; anything else
    /// is no history, the safe choice).
    pub fn parse(s: &str) -> Self {
        match s {
            "all" => HistoryShare::All,
            _ => match s
                .strip_prefix("days:")
                .and_then(|n| n.trim().parse::<u32>().ok())
            {
                Some(n) if n >= 1 => HistoryShare::Days(n.min(MAX_HISTORY_DAYS)),
                _ => HistoryShare::None,
            },
        }
    }
}

/// Body for `PUT /v1/threads/{id}/members`, adding `members` with one history choice. Everyone
/// is an admin, which is how Teams lets any member manage a group chat.
pub fn add_members_body(members: &[String], share: HistoryShare, now_ms: i64) -> Value {
    let when = share.share_history_time(now_ms);
    let roster: Vec<Value> = members
        .iter()
        .map(|m| json!({"id": m, "role": "Admin", "shareHistoryTime": when}))
        .collect();
    json!({ "members": roster })
}

/// `PUT` the group photo (the picture itself as the body) here, on the service the sign-in
/// answer names as `groupsServiceV2`; `DELETE` removes it. From the web client's code.
pub fn profilepicture_url(groups_service: &str, thread_id: &str) -> String {
    format!(
        "{}/v1/threads/{}/profilepicture",
        groups_service.trim_end_matches('/'),
        encode_conversation(thread_id)
    )
}

/// The thread id at the end of a `Location` header such as `https://…/v1/threads/19%3Aabc%40thread.v2`.
pub fn thread_id_from_location(location: &str) -> Option<String> {
    let last = location.split('?').next()?.rsplit('/').next()?;
    let decoded = percent_decode(last);
    decoded.starts_with("19:").then_some(decoded)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Client {
    async fn thread_url(&self, thread_id: &str) -> String {
        format!(
            "{}/v1/threads/{}",
            self.chat_service().await,
            encode_conversation(thread_id)
        )
    }

    /// Creates a group chat with `members` (MRIs, without ourselves) and returns its thread id.
    /// A group needs at least two other people: for one person use [`one_on_one_id`].
    pub async fn create_group_chat(
        &self,
        members: &[String],
        topic: Option<&str>,
    ) -> Result<String> {
        let me = self.self_mri().await?;
        let body = create_group_body(&me, members, topic);
        let url = format!("{}/v1/threads", self.chat_service().await);
        let (status, text, location) = self
            .request_location(Method::POST, &url, Some(&body), &[])
            .await?;
        if !(200..300).contains(&status) {
            return Err(Error::status("create group chat", status, &text));
        }
        location
            .as_deref()
            .and_then(thread_id_from_location)
            .ok_or_else(|| Error::Protocol("thread created but no id in Location".into()))
    }

    /// Sets the topic (group name) of a thread.
    pub async fn rename_thread(&self, thread_id: &str, topic: &str) -> Result<()> {
        let url = format!("{}/properties?name=topic", self.thread_url(thread_id).await);
        self.json(
            Endpoint::ThreadSetProperty,
            Method::PUT,
            &url,
            Some(&rename_body(topic)),
        )
        .await
        .map(|_| ())
    }

    /// Adds people to a group chat, with the history choice of [`HistoryShare`]. UNVERIFIED
    /// against a shared chat: the body and path are the web client's.
    pub async fn add_members(
        &self,
        thread_id: &str,
        mris: &[String],
        share: HistoryShare,
    ) -> Result<()> {
        let url = format!("{}/members", self.thread_url(thread_id).await);
        let body = add_members_body(mris, share, crate::time::now_ms());
        self.json(Endpoint::ThreadAddMembers, Method::PUT, &url, Some(&body))
            .await
            .map(|_| ())
    }

    /// Removes a membership (somebody else's, or our own: leaving) from a group chat.
    pub async fn remove_member(&self, thread_id: &str, mri: &str) -> Result<()> {
        let url = format!("{}/members/{}", self.thread_url(thread_id).await, enc(mri));
        self.json(Endpoint::ThreadRemoveMember, Method::DELETE, &url, None)
            .await
            .map(|_| ())
    }

    /// Removes our own membership from a group chat.
    pub async fn leave_thread(&self, thread_id: &str, self_mri: &str) -> Result<()> {
        self.remove_member(thread_id, self_mri).await
    }

    /// Sets the group chat's own picture (JPEG or PNG, checked with
    /// [`crate::photo::check_photo`] by the caller). UNVERIFIED: the request is the web client's
    /// (`PUT v1/threads/{id}/profilepicture` on `groupsServiceV2`, the picture as the body); no
    /// account has been tried, and the sign-in answer may not name that service.
    pub async fn set_group_photo(
        &self,
        thread_id: &str,
        content_type: &'static str,
        bytes: Vec<u8>,
    ) -> Result<()> {
        self.group_photo_call(thread_id, Method::PUT, Some((content_type, bytes)))
            .await
    }

    /// Removes the group chat's own picture (the members' photos show again).
    pub async fn remove_group_photo(&self, thread_id: &str) -> Result<()> {
        self.group_photo_call(thread_id, Method::DELETE, None).await
    }

    async fn group_photo_call(
        &self,
        thread_id: &str,
        method: Method,
        body: Option<(&'static str, Vec<u8>)>,
    ) -> Result<()> {
        let Some(base) = self.groups_service().await else {
            return Err(Error::Protocol(
                "this account's sign-in answer names no group photo service".into(),
            ));
        };
        let url = profilepicture_url(&base, thread_id);
        let parsed = url::Url::parse(&url).map_err(|e| Error::Protocol(format!("bad url: {e}")))?;
        self.ensure_fresh().await?;
        let tokens = self.tokens().await;
        let mut req = self.http().request(method.clone(), parsed.clone());
        for (k, v) in crate::http::headers_for(&parsed, &tokens, self.epid()) {
            req = req.header(k, v);
        }
        req = match body {
            Some((kind, bytes)) => req.header("Content-Type", kind).body(bytes),
            None => req,
        };
        let mut rq = crate::reqlog::Req::begin(&method, &parsed, 1);
        let resp = rq.send(req).await?;
        let status = resp.status().as_u16();
        let text = rq.text(resp).await.unwrap_or_default();
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(Error::status("group photo", status, &text))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_on_one_id_is_lowercase_and_sorted() {
        let a = "AAAA1111-0000-0000-0000-000000000001";
        let b = "bbbb2222-0000-0000-0000-000000000002";
        let want = "19:aaaa1111-0000-0000-0000-000000000001_bbbb2222-0000-0000-0000-000000000002@unq.gbl.spaces";
        assert_eq!(one_on_one_id(a, b), want);
        assert_eq!(one_on_one_id(b, a), want);
        // A chat with yourself repeats the id.
        assert_eq!(one_on_one_id("X", "x"), "19:x_x@unq.gbl.spaces");
    }

    #[test]
    fn group_body_puts_the_creator_first_and_skips_duplicates() {
        let members = vec![
            "8:orgid:b".to_string(),
            "8:orgid:me".to_string(),
            "8:orgid:c".to_string(),
        ];
        let b = create_group_body("8:orgid:me", &members, Some("Project X"));
        let r = b["members"].as_array().unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0]["id"], "8:orgid:me");
        assert!(r.iter().all(|m| m["role"] == "Admin"));
        assert_eq!(b["properties"]["threadType"], "chat");
        assert_eq!(b["properties"]["topic"], "Project X");
        let no_topic = create_group_body("8:orgid:me", &members, Some(""));
        assert!(no_topic["properties"].get("topic").is_none());
    }

    #[test]
    fn rename_body_holds_the_topic() {
        assert_eq!(rename_body("New"), json!({"topic": "New"}));
    }

    #[test]
    fn the_history_choice_becomes_a_share_history_time() {
        let now = 1_700_000_000_000;
        assert_eq!(HistoryShare::None.share_history_time(now), -1);
        assert_eq!(HistoryShare::All.share_history_time(now), 0);
        assert_eq!(
            HistoryShare::Days(7).share_history_time(now),
            now - 7 * 86_400_000
        );
        // Out of range days are brought into Teams' 1 to 999.
        assert_eq!(
            HistoryShare::Days(0).share_history_time(now),
            now - 86_400_000
        );
        assert_eq!(
            HistoryShare::Days(5000).share_history_time(now),
            now - 999 * 86_400_000
        );
        assert_eq!(HistoryShare::default(), HistoryShare::None);
    }

    #[test]
    fn the_history_choice_is_read_from_the_ui_word() {
        assert_eq!(HistoryShare::parse("none"), HistoryShare::None);
        assert_eq!(HistoryShare::parse("all"), HistoryShare::All);
        assert_eq!(HistoryShare::parse("days:30"), HistoryShare::Days(30));
        assert_eq!(HistoryShare::parse("days:5000"), HistoryShare::Days(999));
        // What cannot be read shares nothing.
        assert_eq!(HistoryShare::parse("days:0"), HistoryShare::None);
        assert_eq!(HistoryShare::parse("days:x"), HistoryShare::None);
        assert_eq!(HistoryShare::parse(""), HistoryShare::None);
    }

    #[test]
    fn add_members_body_lists_every_person_with_the_same_history_choice() {
        let now = 1_700_000_000_000;
        let who = vec!["8:orgid:a".to_string(), "8:orgid:b".to_string()];
        let b = add_members_body(&who, HistoryShare::Days(3), now);
        let r = b["members"].as_array().unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["id"], "8:orgid:a");
        assert_eq!(r[1]["id"], "8:orgid:b");
        assert!(r.iter().all(|m| m["role"] == "Admin"));
        assert!(
            r.iter()
                .all(|m| m["shareHistoryTime"] == now - 3 * 86_400_000)
        );
        let none = add_members_body(&who, HistoryShare::None, now);
        assert_eq!(none["members"][0]["shareHistoryTime"], -1);
        let all = add_members_body(&who, HistoryShare::All, now);
        assert_eq!(all["members"][1]["shareHistoryTime"], 0);
    }

    #[test]
    fn the_group_photo_url_names_the_thread_and_trims_the_host() {
        assert_eq!(
            profilepicture_url("https://groups.example/", "19:abc@thread.v2"),
            "https://groups.example/v1/threads/19%3Aabc%40thread.v2/profilepicture"
        );
    }

    #[test]
    fn thread_id_comes_from_the_location_header() {
        assert_eq!(
            thread_id_from_location(
                "https://x.ng.msg.teams.microsoft.com/v1/threads/19:abc@thread.v2"
            )
            .as_deref(),
            Some("19:abc@thread.v2")
        );
        assert_eq!(
            thread_id_from_location("https://x/v1/threads/19%3Aabc%40thread.v2?x=1").as_deref(),
            Some("19:abc@thread.v2")
        );
        assert_eq!(thread_id_from_location("https://x/v1/threads/"), None);
        assert_eq!(thread_id_from_location("https://x/v1/other/48:notes"), None);
    }

    #[test]
    fn member_mris_are_path_encoded() {
        assert_eq!(enc("8:orgid:aaa"), "8%3Aorgid%3Aaaa");
    }
}
