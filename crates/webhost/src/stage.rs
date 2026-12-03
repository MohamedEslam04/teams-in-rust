//! An app on the meeting stage (`meeting.shareAppContentToStage`): what the meeting's
//! content-sharing session carries for it.
//!
//! Facts (the Teams web client's calling and platform code, read 2026-12-03, no code copied):
//! - the side panel's `shareAppContentToStage` handler builds `{conversationId:
//!   "<thread>|<app id>", id: <app id>, type, url, messageId: <the call's message id or "0">,
//!   loaderLabel: <app name>, permittedFileUsers, extensibleAppContext, substrateFileId}`; `type`
//!   is `whiteboard` for the Whiteboard app and `extensible_app` for any other app;
//! - the calling service turns it into `{appId, type, conversationId, messageId, url, shareUrl:
//!   "", loaderLabel, permittedFileUsers: [], initialNoteContent: [], …}` (unset fields left out);
//! - the content-sharing session's `identifier` is that object as JSON, UTF-8, then base64; the
//!   session is started like a screen share's (`POST <addModality>` with `contentSharing
//!   {identifier, subject, sessionState, sequenceNumber: 1, links}`, see
//!   `calling::signaling::content_sharing`), but it carries no media.
//!
//! UNVERIFIED: no app was shared to a live meeting's stage from IronTeams, and IronTeams does not
//! send this session yet (the call driver only starts screen shares); [`StageContent::read`]
//! reads what another client shares.

use base64::Engine as _;
use serde_json::Value;

/// The Whiteboard app's id (Teams' `type: "whiteboard"` sharing).
pub const WHITEBOARD_APP_ID: &str = "95de633a-083e-42f5-b444-a4295d8e9314";

/// An app page on the meeting stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageContent {
    pub app_id: String,
    /// `whiteboard` or `extensible_app` (or what another client named).
    pub kind: String,
    /// The meeting chat's thread.
    pub thread_id: String,
    /// The call's message id, `0` when it has none.
    pub message_id: String,
    /// The page the stage shows.
    pub url: String,
    /// The app's name, shown while the page loads.
    pub label: String,
}

impl StageContent {
    /// The content for `url` of app `app_id` shared from the meeting `thread_id`.
    pub fn new(app_id: &str, app_name: &str, thread_id: &str, message_id: &str, url: &str) -> Self {
        let kind = if app_id.eq_ignore_ascii_case(WHITEBOARD_APP_ID) {
            "whiteboard"
        } else {
            "extensible_app"
        };
        StageContent {
            app_id: app_id.to_owned(),
            kind: kind.to_owned(),
            thread_id: thread_id.to_owned(),
            message_id: if message_id.is_empty() {
                "0".to_owned()
            } else {
                message_id.to_owned()
            },
            url: url.to_owned(),
            label: app_name.to_owned(),
        }
    }

    /// The JSON the session's identifier encodes, in the calling service's field order
    /// (`serde_json` objects sort their keys, so the text is put together here).
    pub fn dto_json(&self) -> String {
        let q = |s: &str| Value::String(s.to_owned()).to_string();
        let conversation = format!("{}|{}", self.thread_id, self.app_id);
        format!(
            "{{\"appId\":{},\"type\":{},\"conversationId\":{},\"messageId\":{},\"url\":{},\
             \"shareUrl\":\"\",\"loaderLabel\":{},\"permittedFileUsers\":[],\"initialNoteContent\":[]}}",
            q(&self.app_id),
            q(&self.kind),
            q(&conversation),
            q(&self.message_id),
            q(&self.url),
            q(&self.label),
        )
    }

    /// The content-sharing session's `identifier`: [`Self::dto_json`], base64.
    pub fn identifier(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(self.dto_json())
    }

    /// An app shared to the stage, from a content-sharing `identifier` another client sent.
    /// `None` for anything else (a screen share's identifier is not this JSON) or a page that is
    /// not https.
    pub fn read(identifier: &str) -> Option<StageContent> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(identifier.trim())
            .ok()?;
        let v: Value = serde_json::from_slice(&bytes).ok()?;
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
        let kind = s("type");
        if !matches!(kind.as_str(), "whiteboard" | "extensible_app") {
            return None;
        }
        let url = s("url");
        if !url.starts_with("https://") {
            return None;
        }
        let conversation = s("conversationId");
        let thread = conversation
            .split_once('|')
            .map(|(t, _)| t.to_owned())
            .unwrap_or(conversation);
        Some(StageContent {
            app_id: s("appId"),
            kind,
            thread_id: thread,
            message_id: s("messageId"),
            url,
            label: s("loaderLabel"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREAD: &str = "19:meeting_abc@thread.v2";

    #[test]
    fn whiteboard_is_its_own_kind_and_other_apps_are_extensible() {
        let wb = StageContent::new(WHITEBOARD_APP_ID, "Whiteboard", THREAD, "", "https://w/x");
        assert_eq!(wb.kind, "whiteboard");
        assert_eq!(wb.message_id, "0", "no message id is 0");
        let other = StageContent::new("app-1", "Polls", THREAD, "1700", "https://p/x");
        assert_eq!(other.kind, "extensible_app");
        assert_eq!(other.message_id, "1700");
    }

    #[test]
    fn the_dto_has_the_web_clients_fields_and_order() {
        let c = StageContent::new(
            WHITEBOARD_APP_ID,
            "Whiteboard",
            THREAD,
            "0",
            "https://whiteboard.cloud.microsoft/me/whiteboards/1",
        );
        assert_eq!(
            c.dto_json(),
            concat!(
                r#"{"appId":"95de633a-083e-42f5-b444-a4295d8e9314","type":"whiteboard","#,
                r#""conversationId":"19:meeting_abc@thread.v2|95de633a-083e-42f5-b444-a4295d8e9314","#,
                r#""messageId":"0","url":"https://whiteboard.cloud.microsoft/me/whiteboards/1","#,
                r#""shareUrl":"","loaderLabel":"Whiteboard","permittedFileUsers":[],"#,
                r#""initialNoteContent":[]}"#
            )
        );
    }

    #[test]
    fn the_identifier_is_base64_json_and_reads_back() {
        let c = StageContent::new("app-1", "Q&A ✓", THREAD, "0", "https://qna.example/x?a=1");
        let id = c.identifier();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(&id)
            .unwrap();
        let v: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(
            v["loaderLabel"], "Q&A ✓",
            "UTF-8, as the web client encodes it"
        );
        assert_eq!(StageContent::read(&id), Some(c));
    }

    #[test]
    fn other_identifiers_are_not_stage_apps() {
        assert_eq!(
            StageContent::read("0d5e1a2b-3c4d-4e5f-8a9b-0c1d2e3f4a5b"),
            None
        );
        assert_eq!(StageContent::read("not base64 !"), None);
        let screen = base64::engine::general_purpose::STANDARD.encode(r#"{"type":"screen"}"#);
        assert_eq!(StageContent::read(&screen), None);
        let http = base64::engine::general_purpose::STANDARD
            .encode(r#"{"type":"whiteboard","url":"http://plain.example"}"#);
        assert_eq!(StageContent::read(&http), None);
    }
}
