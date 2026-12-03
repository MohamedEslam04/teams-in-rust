//! The two chat list switches Teams keeps in the account: "Muted" and "Meeting chats" in their own
//! sections.
//!
//! Where they live (the wire format is adapted from rusty-teams, MIT, `chatsvc/src/settings.rs`,
//! which ran the write live as a no-op round trip): the property bag of
//! `GET /v1/users/ME/properties` has `simpleCollabUserSettings`, a JSON object stored as a string.
//! Its `hasUserEnabledMutedChatSection` and `hasUserEnabledMeetingChatSection` are plain bools and
//! may be missing. Writing is `PUT /v1/users/ME/properties?name=simpleCollabUserSettings` with
//! `{"simpleCollabUserSettings": "<the whole object as a string>"}`, so every write reads the bag
//! fresh, changes one key, keeps all the others and reads the bag back.

use crate::client::Client;
use crate::error::{Error, Result};
use crate::user_settings::{PlannedRequest, properties, property_request};
use serde_json::{Map, Value};

const KEY: &str = "simpleCollabUserSettings";
/// The `id` Teams gives the object; added only when the account has none yet.
const OBJECT_ID: &str = "simpleCollabUserSettingsId";
const MUTED_FIELD: &str = "hasUserEnabledMutedChatSection";
const MEETING_FIELD: &str = "hasUserEnabledMeetingChatSection";
/// What a missing key means here. Muted chats stay in place and meeting chats get their own
/// section, as IronTeams drew the list before it read these keys; rusty-teams assumes both are
/// off. Teams' own default is UNVERIFIED (live check: a fresh account's Teams web).
const MUTED_DEFAULT: bool = false;
const MEETING_DEFAULT: bool = true;

/// One of the two switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatSection {
    Muted,
    Meeting,
}

impl ChatSection {
    fn field(self) -> &'static str {
        match self {
            ChatSection::Muted => MUTED_FIELD,
            ChatSection::Meeting => MEETING_FIELD,
        }
    }

    /// `muted` or `meeting`, as the UI and the log name it.
    pub fn slug(self) -> &'static str {
        match self {
            ChatSection::Muted => "muted",
            ChatSection::Meeting => "meeting",
        }
    }

    pub fn from_slug(s: &str) -> Option<ChatSection> {
        match s {
            "muted" => Some(ChatSection::Muted),
            "meeting" => Some(ChatSection::Meeting),
            _ => None,
        }
    }
}

/// The switches as the account has them; `None` is a key the account does not have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChatSectionSettings {
    pub muted: Option<bool>,
    pub meeting: Option<bool>,
}

impl ChatSectionSettings {
    /// The stored value of one switch.
    pub fn get(&self, section: ChatSection) -> Option<bool> {
        match section {
            ChatSection::Muted => self.muted,
            ChatSection::Meeting => self.meeting,
        }
    }

    /// Whether the section is on: the stored value, else the default.
    pub fn enabled(&self, section: ChatSection) -> bool {
        self.get(section).unwrap_or(match section {
            ChatSection::Muted => MUTED_DEFAULT,
            ChatSection::Meeting => MEETING_DEFAULT,
        })
    }

    pub fn set(&mut self, section: ChatSection, value: Option<bool>) {
        match section {
            ChatSection::Muted => self.muted = value,
            ChatSection::Meeting => self.meeting = value,
        }
    }
}

/// The stored object. A bag without it is empty; a value that is not a JSON object is an error,
/// so a write never replaces something it could not read.
fn stored(props: &Value) -> Result<Map<String, Value>> {
    match props.get(KEY) {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(o)) => Ok(o.clone()),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(Map::new()),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(o)) => Ok(o),
            _ => Err(Error::Protocol(format!("{KEY} is not a JSON object"))),
        },
        Some(_) => Err(Error::Protocol(format!("{KEY} is not a string"))),
    }
}

/// Reads the switches out of the property bag; missing or broken settings read as no value.
pub fn parse_chat_sections(props: &Value) -> ChatSectionSettings {
    let object = stored(props).unwrap_or_default();
    let flag = |k: &str| object.get(k).and_then(Value::as_bool);
    ChatSectionSettings {
        muted: flag(MUTED_FIELD),
        meeting: flag(MEETING_FIELD),
    }
}

/// The value to write: the stored object with one switch set and every other key kept.
pub fn merge_chat_section(props: &Value, section: ChatSection, enabled: bool) -> Result<String> {
    let mut object = stored(props)?;
    object
        .entry("id")
        .or_insert_with(|| Value::String(OBJECT_ID.to_owned()));
    object.insert(section.field().to_owned(), Value::Bool(enabled));
    Ok(Value::Object(object).to_string())
}

/// The write of the merged object. Not sent by this function.
pub fn chat_section_request(chat_service: &str, merged: String) -> PlannedRequest {
    property_request(chat_service, KEY, Value::String(merged))
}

/// Reads the switches from the account.
pub async fn read(client: &Client) -> Result<ChatSectionSettings> {
    Ok(parse_chat_sections(&properties(client).await?))
}

/// What the answer to the write was, for the log: the HTTP status, or why there was none.
fn outcome<T>(r: &Result<T>) -> String {
    match r {
        Ok(_) => "ok (2xx)".to_owned(),
        Err(Error::Status { status, .. }) => format!("http {status}"),
        Err(e) => format!("failed: {e}"),
    }
}

/// Turns one switch on or off in the account: reads the bag fresh, merges, writes, reads it back.
/// Returns the switches as the account has them afterwards.
pub async fn write(
    client: &Client,
    section: ChatSection,
    enabled: bool,
) -> Result<ChatSectionSettings> {
    let merged = merge_chat_section(&properties(client).await?, section, enabled)?;
    let request = chat_section_request(&client.chat_service().await, merged);
    let sent = client.send_planned(&request).await;
    tracing::info!(
        setting = KEY,
        field = section.field(),
        value = enabled,
        outcome = %outcome(&sent),
        "chat section setting written"
    );
    sent?;
    let after = read(client).await?;
    if after.get(section) != Some(enabled) {
        tracing::warn!(
            field = section.field(),
            wrote = enabled,
            read_back = ?after.get(section),
            "chat section setting did not read back as written"
        );
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::Method;
    use serde_json::json;

    fn bag(settings: &str) -> Value {
        json!({"other": "kept", KEY: settings})
    }

    #[test]
    fn a_bag_without_the_keys_reads_as_no_value_and_the_defaults_apply() {
        for props in [json!({}), bag("not json"), bag("[1]"), bag("{}")] {
            let read = parse_chat_sections(&props);
            assert_eq!(read, ChatSectionSettings::default());
            assert!(!read.enabled(ChatSection::Muted));
            assert!(read.enabled(ChatSection::Meeting));
        }
    }

    #[test]
    fn both_switches_are_read_from_the_json_string() {
        let read = parse_chat_sections(&bag(
            r#"{"id":"simpleCollabUserSettingsId","hasUserEnabledMutedChatSection":true,"hasUserEnabledMeetingChatSection":false}"#,
        ));
        assert_eq!(read.get(ChatSection::Muted), Some(true));
        assert_eq!(read.get(ChatSection::Meeting), Some(false));
        assert!(read.enabled(ChatSection::Muted));
        assert!(!read.enabled(ChatSection::Meeting));
    }

    #[test]
    fn an_object_in_the_bag_is_read_like_the_string() {
        let props = json!({KEY: {"hasUserEnabledMutedChatSection": true}});
        assert_eq!(parse_chat_sections(&props).muted, Some(true));
    }

    #[test]
    fn merging_keeps_every_other_key_and_the_other_switch() {
        let existing = bag(
            r#"{"id":"simpleCollabUserSettingsId","hasUserEnabledMeetingChatSection":true,"future":{"nested":[1,2]},"count":3}"#,
        );
        let merged = merge_chat_section(&existing, ChatSection::Muted, false).unwrap();
        let value: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(
            value,
            json!({
                "id": "simpleCollabUserSettingsId",
                "hasUserEnabledMeetingChatSection": true,
                "hasUserEnabledMutedChatSection": false,
                "future": {"nested": [1, 2]},
                "count": 3,
            })
        );
    }

    #[test]
    fn merging_into_an_empty_bag_creates_the_object_with_its_id() {
        let merged = merge_chat_section(&json!({}), ChatSection::Meeting, false).unwrap();
        let value: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(
            value,
            json!({"id": OBJECT_ID, "hasUserEnabledMeetingChatSection": false})
        );
    }

    #[test]
    fn a_merge_never_overwrites_a_value_it_cannot_read() {
        for broken in [bag("not json"), bag("[1,2]"), json!({KEY: 5})] {
            assert!(merge_chat_section(&broken, ChatSection::Muted, true).is_err());
        }
    }

    #[test]
    fn the_write_is_a_put_of_the_object_as_a_string() {
        let merged = merge_chat_section(&json!({}), ChatSection::Muted, true).unwrap();
        let request =
            chat_section_request("https://teams.example/api/chatsvc/emea", merged.clone());
        assert_eq!(request.method, Method::PUT);
        assert_eq!(
            request.url,
            "https://teams.example/api/chatsvc/emea/v1/users/ME/properties?name=simpleCollabUserSettings"
        );
        assert_eq!(request.body, Some(json!({KEY: merged})));
    }

    #[test]
    fn slugs_round_trip() {
        for s in [ChatSection::Muted, ChatSection::Meeting] {
            assert_eq!(ChatSection::from_slug(s.slug()), Some(s));
        }
        assert_eq!(ChatSection::from_slug("x"), None);
    }
}
