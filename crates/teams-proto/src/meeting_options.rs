//! Meeting options: who bypasses the lobby, who presents, attendee mic and camera, meeting chat,
//! reactions and automatic recording, read and written through the Teams middle tier's
//! `meetings/v1/options` service (the one Teams' own "Meeting options" dialog uses).
//!
//! The wire format (URLs, headers, option names and value sets, the one-option-per-request
//! write) comes from Rusty Teams (MIT), `crates/calling/src/meeting_options.rs`, which read,
//! wrote and restored every option live in a Meet now meeting. UNVERIFIED for IronTeams: the
//! service is sent our Spaces token (`api.spaces.skype.com/.default`, which covers Rusty's
//! `user_impersonation` scope), not yet tried by IronTeams against any account. A 401 or 403 is
//! reported as such (see [`Client::meeting_options`]) so the caller can fall back to the browser
//! page ([`MeetingRef::web_url`]).
//!
//! Only the organizer changes options; the service refuses everyone else.

use crate::broker::Audience;
use crate::client::Client;
use crate::error::{Error, Result};
use reqwest::Method;
use serde_json::{Value, json};

const READ_HOST: &str = "https://teams.microsoft.com";
const WRITE_HOST: &str = "https://teams.cloud.microsoft";
/// The region of the options URLs when the middle tier's own is not known (Rusty sends `emea`).
const FALLBACK_REGION: &str = "emea";
/// What the service is told the request comes from.
const CALLER: &str = "meeting-options-dialog";

pub const AUTO_ADMITTED: &str = "AutoAdmittedUsers";
pub const PRESENTER: &str = "PresenterOption";
pub const MEETING_CHAT: &str = "AllowMeetingChat";
pub const REACTIONS: &str = "AllowTeamsMeetingReactions";
pub const AUTO_RECORD: &str = "AutoRecordAndTranscribeMode";
pub const RESTRICTIONS: &str = "AttendeeRestrictions";
const RECORD_ON: &str = "AutoRecordingAndTranscription";
const RECORD_OFF: &str = "Off";
const DISABLE_AUDIO: &str = "DisableAudio";
const DISABLE_VIDEO: &str = "DisableVideo";
/// The value of `AttendeeRestrictions` that lets attendees use mic and camera.
const UNRESTRICTED: &str = "UnRestricted";
const LIST: &str = "List";
const BOOLEAN: &str = "Boolean";
const BIT_MASK: &str = "BitMask";

/// The values `AutoAdmittedUsers` takes: who goes straight into the meeting.
pub const BYPASS_VALUES: [&str; 6] = [
    "Everyone",
    "EveryoneInSameAndFederatedCompany",
    "EveryoneInCompany",
    "EveryoneInCompanyExcludingGuests",
    "InvitedUsers",
    "OrganizerOnly",
];
/// The values `PresenterOption` takes: who can present.
pub const PRESENTER_VALUES: [&str; 3] = ["Everyone", "EveryoneInCompany", "OrganizerOnly"];
/// The values `AllowMeetingChat` takes: `Enabled`, only during the meeting, or off.
pub const CHAT_VALUES: [&str; 3] = ["Enabled", "InMeeting", "Disabled"];

/// Where a meeting's options live: the tenant and organizer from the join link's `context` and
/// the meeting's chat thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingRef {
    pub tenant_id: String,
    pub organizer_id: String,
    pub thread_id: String,
}

impl MeetingRef {
    /// The three ids as the path of the options URLs.
    fn coordinates(&self) -> String {
        format!(
            "{}/{}/{}",
            enc(&self.tenant_id),
            enc(&self.organizer_id),
            enc(&self.thread_id)
        )
    }

    /// The organizer's browser page for the same options (the fallback when the service does not
    /// take our token). Shape from `docs/research/calendar-meetings.md`.
    pub fn web_url(&self) -> String {
        format!(
            "https://teams.microsoft.com/meetingOptions/?organizerId={}&tenantId={}&threadId={}&messageId=0&language=en-US",
            enc(&self.organizer_id),
            enc(&self.tenant_id),
            enc(&self.thread_id)
        )
    }

    /// The meeting for a log line: the first characters of its chat thread (after `19:`).
    pub fn short(&self) -> String {
        let id = self
            .thread_id
            .strip_prefix("19:")
            .unwrap_or(&self.thread_id);
        id.chars().take(8).collect()
    }
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The meeting options as the dialog shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingOptions {
    /// One of [`BYPASS_VALUES`] (or a value this list does not know).
    pub bypass_lobby: String,
    /// One of [`PRESENTER_VALUES`] (or a value this list does not know).
    pub presenters: String,
    pub attendee_mic: bool,
    pub attendee_camera: bool,
    /// One of [`CHAT_VALUES`] (or a value this list does not know).
    pub meeting_chat: String,
    pub reactions: bool,
    pub record_automatically: bool,
    /// What `AutoRecordAndTranscribeMode` said: `record_automatically` is true only for
    /// recording and transcribing together, other modes (transcription only) read as off.
    record_mode: String,
}

/// One option to change, sent alone (the service takes one option per write).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionWrite {
    pub name: &'static str,
    kind: &'static str,
    pub value: Value,
}

impl OptionWrite {
    /// The request body: one option in the shape Teams' own dialog sends.
    pub fn body(&self) -> Value {
        json!({"options": [{"name": self.name, "type": self.kind, "currentValue": self.value, "isRecommended": null}]})
    }

    fn list(name: &'static str, value: &str) -> Self {
        OptionWrite {
            name,
            kind: LIST,
            value: json!(value),
        }
    }

    /// `AttendeeRestrictions`: the flags of what attendees may not use, or the unrestricted value.
    fn restrictions(mic_off: bool, camera_off: bool) -> Self {
        let flags: Vec<&str> = [(mic_off, DISABLE_AUDIO), (camera_off, DISABLE_VIDEO)]
            .into_iter()
            .filter_map(|(off, flag)| off.then_some(flag))
            .collect();
        OptionWrite {
            name: RESTRICTIONS,
            kind: BIT_MASK,
            value: json!(if flags.is_empty() {
                UNRESTRICTED.to_owned()
            } else {
                flags.join(",")
            }),
        }
    }
}

impl MeetingOptions {
    /// Reads the answer of the options service. `None` when it lacks the lobby, presenter or chat
    /// option (not an options answer).
    pub fn from_response(body: &Value) -> Option<MeetingOptions> {
        let options = body["options"].as_array()?;
        let current = |name: &str| {
            options
                .iter()
                .find(|option| option["name"].as_str() == Some(name))
                .map(|option| &option["currentValue"])
        };
        let text = |name: &str| current(name).and_then(Value::as_str).map(str::to_owned);
        let flag = |name: &str| {
            current(name).and_then(|value| {
                value
                    .as_bool()
                    .or_else(|| value.as_str().map(|text| text.eq_ignore_ascii_case("true")))
            })
        };
        let restrictions = text(RESTRICTIONS).unwrap_or_default();
        let record_mode = text(AUTO_RECORD).unwrap_or_else(|| RECORD_OFF.to_owned());
        Some(MeetingOptions {
            bypass_lobby: text(AUTO_ADMITTED)?,
            presenters: text(PRESENTER)?,
            attendee_mic: !restrictions.contains(DISABLE_AUDIO),
            attendee_camera: !restrictions.contains(DISABLE_VIDEO),
            meeting_chat: text(MEETING_CHAT)?,
            reactions: flag(REACTIONS).unwrap_or(true),
            record_automatically: record_mode == RECORD_ON,
            record_mode,
        })
    }

    /// What `AutoRecordAndTranscribeMode` said when the options were read.
    pub fn record_mode(&self) -> &str {
        &self.record_mode
    }

    /// The writes that turn these options into `edited`: one per changed option, in the order of
    /// the dialog. Empty when nothing changed.
    pub fn changes(&self, edited: &MeetingOptions) -> Vec<OptionWrite> {
        let mut writes = Vec::new();
        let mut list = |name: &'static str, before: &str, after: &str| {
            if before != after {
                writes.push(OptionWrite::list(name, after));
            }
        };
        list(AUTO_ADMITTED, &self.bypass_lobby, &edited.bypass_lobby);
        list(PRESENTER, &self.presenters, &edited.presenters);
        list(MEETING_CHAT, &self.meeting_chat, &edited.meeting_chat);
        if self.record_automatically != edited.record_automatically {
            let mode = if edited.record_automatically {
                RECORD_ON
            } else {
                RECORD_OFF
            };
            writes.push(OptionWrite::list(AUTO_RECORD, mode));
        }
        if self.reactions != edited.reactions {
            writes.push(OptionWrite {
                name: REACTIONS,
                kind: BOOLEAN,
                value: json!(edited.reactions),
            });
        }
        if (self.attendee_mic, self.attendee_camera)
            != (edited.attendee_mic, edited.attendee_camera)
        {
            writes.push(OptionWrite::restrictions(
                !edited.attendee_mic,
                !edited.attendee_camera,
            ));
        }
        writes
    }
}

/// The region of a middle tier URL (`https://teams.microsoft.com/api/mt/emea` is `emea`).
fn region_of(middle_tier: &str) -> &str {
    middle_tier
        .split_once("/api/mt/")
        .map(|(_, region)| region.trim_matches('/'))
        .filter(|region| !region.is_empty() && !region.contains('/'))
        .unwrap_or(FALLBACK_REGION)
}

/// `GET`: the options of a meeting. The double slash after the region is how Teams sends it.
pub fn read_url(region: &str, meeting: &MeetingRef) -> String {
    format!(
        "{READ_HOST}/api/mt/{region}//beta/meetings/v1/options/{}/0?monarch=true",
        meeting.coordinates()
    )
}

/// `POST`: one option of a meeting.
pub fn write_url(region: &str, meeting: &MeetingRef) -> String {
    format!(
        "{WRITE_HOST}/api/mt/{region}/beta/meetings/v1/options/{}/0/0?monarch=true",
        meeting.coordinates()
    )
}

/// True when a write's answer says the service did not take the option: `success: false` on the
/// answer or on one of its options.
pub fn write_failed(body: &Value) -> bool {
    body["success"].as_bool() == Some(false)
        || body["options"].as_array().is_some_and(|options| {
            options
                .iter()
                .any(|option| option["success"].as_bool() == Some(false))
        })
}

impl Client {
    /// Reads the options of `meeting`. Errors: [`Error::Status`] (401 and 403 mean the service
    /// refused our token or the user is not the organizer), [`Error::Protocol`] for an answer that
    /// is not an options answer.
    pub async fn meeting_options(&self, meeting: &MeetingRef) -> Result<MeetingOptions> {
        let region = region_of(&self.middle_tier().await).to_owned();
        let request_id = uuid::Uuid::new_v4().to_string();
        let (status, text) = self
            .request_as(
                &Audience::Spaces,
                Method::GET,
                &read_url(&region, meeting),
                None,
                &[
                    ("X-Ms-Migration", "True"),
                    ("x-ms-client-caller", CALLER),
                    ("X-MS-Request-Id", &request_id),
                ],
            )
            .await?;
        if !(200..300).contains(&status) {
            return Err(Error::status("meeting options", status, &text));
        }
        let body: Value = serde_json::from_str(&text)?;
        MeetingOptions::from_response(&body)
            .ok_or_else(|| Error::Protocol("meeting options answer without the options".into()))
    }

    /// Writes one option of `meeting`. A `success: false` answer is an [`Error::Protocol`] that
    /// names the option.
    pub async fn set_meeting_option(
        &self,
        meeting: &MeetingRef,
        change: &OptionWrite,
    ) -> Result<()> {
        let region = region_of(&self.middle_tier().await).to_owned();
        let request_id = uuid::Uuid::new_v4().to_string();
        let (status, text) = self
            .request_as(
                &Audience::Spaces,
                Method::POST,
                &write_url(&region, meeting),
                Some(&change.body()),
                &[
                    ("X-Ms-Migration", "True"),
                    ("x-ms-client-caller", CALLER),
                    ("X-MS-Request-Id", &request_id),
                    ("x-ms-test-user", "False"),
                ],
            )
            .await?;
        if !(200..300).contains(&status) {
            return Err(Error::status("meeting option", status, &text));
        }
        // An answer with no body is a success; one that parses says whether it was.
        if let Ok(body) = serde_json::from_str::<Value>(&text)
            && write_failed(&body)
        {
            return Err(Error::Protocol(format!(
                "the service refused {}",
                change.name
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting() -> MeetingRef {
        MeetingRef {
            tenant_id: "00000000-0000-0000-0000-000000000001".into(),
            organizer_id: "00000000-0000-0000-0000-000000000002".into(),
            thread_id: "19:meeting_abc@thread.v2".into(),
        }
    }

    fn option(name: &str, kind: &str, value: Value) -> Value {
        json!({"name": name, "type": kind, "currentValue": value, "category": "x", "isDisabled": false})
    }

    fn response() -> Value {
        json!({"options": [
            option("AutoAdmittedUsers", "List", json!("EveryoneInCompany")),
            option("PresenterOption", "List", json!("Everyone")),
            option("AttendeeRestrictions", "BitMask", json!("DisableAudio")),
            option("AllowMeetingChat", "List", json!("InMeeting")),
            option("AllowTeamsMeetingReactions", "Boolean", json!(true)),
            option("AutoRecordAndTranscribeMode", "List", json!("AutoTranscriptionOnly")),
        ], "meetingDetails": {"title": "Standup"}})
    }

    #[test]
    fn the_read_url_keeps_the_double_slash_and_the_write_url_adds_a_zero() {
        assert_eq!(
            read_url("emea", &meeting()),
            "https://teams.microsoft.com/api/mt/emea//beta/meetings/v1/options/00000000-0000-0000-0000-000000000001/00000000-0000-0000-0000-000000000002/19%3Ameeting_abc%40thread.v2/0?monarch=true"
        );
        assert_eq!(
            write_url("emea", &meeting()),
            "https://teams.cloud.microsoft/api/mt/emea/beta/meetings/v1/options/00000000-0000-0000-0000-000000000001/00000000-0000-0000-0000-000000000002/19%3Ameeting_abc%40thread.v2/0/0?monarch=true"
        );
    }

    #[test]
    fn the_region_is_the_middle_tiers() {
        assert_eq!(region_of("https://teams.microsoft.com/api/mt/apac"), "apac");
        assert_eq!(
            region_of("https://teams.microsoft.com/api/mt/amer/"),
            "amer"
        );
        assert_eq!(region_of(""), "emea");
        assert_eq!(region_of("https://teams.microsoft.com/api/mt/a/b"), "emea");
    }

    #[test]
    fn the_browser_page_is_the_organizers_options_page() {
        assert_eq!(
            meeting().web_url(),
            "https://teams.microsoft.com/meetingOptions/?organizerId=00000000-0000-0000-0000-000000000002&tenantId=00000000-0000-0000-0000-000000000001&threadId=19%3Ameeting_abc%40thread.v2&messageId=0&language=en-US"
        );
        assert_eq!(meeting().short(), "meeting_");
    }

    #[test]
    fn the_read_answer_becomes_the_dialog_fields() {
        let options = MeetingOptions::from_response(&response()).unwrap();
        assert_eq!(options.bypass_lobby, "EveryoneInCompany");
        assert_eq!(options.presenters, "Everyone");
        assert!(!options.attendee_mic);
        assert!(options.attendee_camera);
        assert_eq!(options.meeting_chat, "InMeeting");
        assert!(options.reactions);
        assert!(!options.record_automatically);
        assert_eq!(options.record_mode(), "AutoTranscriptionOnly");
        assert!(MeetingOptions::from_response(&json!({"options": []})).is_none());
        assert!(MeetingOptions::from_response(&json!({"success": true})).is_none());
    }

    #[test]
    fn a_boolean_sent_as_text_and_missing_restrictions_read_sensibly() {
        let body = json!({"options": [
            option("AutoAdmittedUsers", "List", json!("Everyone")),
            option("PresenterOption", "List", json!("Everyone")),
            option("AllowMeetingChat", "List", json!("Enabled")),
            option("AllowTeamsMeetingReactions", "Boolean", json!("False")),
            option("AutoRecordAndTranscribeMode", "List", json!("AutoRecordingAndTranscription")),
        ]});
        let options = MeetingOptions::from_response(&body).unwrap();
        assert!(options.attendee_mic && options.attendee_camera);
        assert!(!options.reactions);
        assert!(options.record_automatically);
    }

    #[test]
    fn only_changed_options_are_written() {
        let before = MeetingOptions::from_response(&response()).unwrap();
        assert!(before.changes(&before.clone()).is_empty());
        let edited = MeetingOptions {
            bypass_lobby: "OrganizerOnly".into(),
            meeting_chat: "Disabled".into(),
            record_automatically: true,
            reactions: false,
            attendee_mic: true,
            attendee_camera: false,
            ..before.clone()
        };
        let writes = before.changes(&edited);
        let names: Vec<&str> = writes.iter().map(|write| write.name).collect();
        assert_eq!(
            names,
            [
                "AutoAdmittedUsers",
                "AllowMeetingChat",
                "AutoRecordAndTranscribeMode",
                "AllowTeamsMeetingReactions",
                "AttendeeRestrictions"
            ]
        );
        assert_eq!(writes[2].value, json!("AutoRecordingAndTranscription"));
        assert_eq!(writes[4].value, json!("DisableVideo"));
    }

    #[test]
    fn a_write_sends_one_option_in_the_captured_shape() {
        let write = OptionWrite::list("AllowMeetingChat", "Disabled");
        assert_eq!(
            write.body(),
            json!({"options": [{"name": "AllowMeetingChat", "type": "List", "currentValue": "Disabled", "isRecommended": null}]})
        );
        let both = OptionWrite::restrictions(true, true);
        assert_eq!(both.body()["options"][0]["type"], "BitMask");
        assert_eq!(
            both.body()["options"][0]["currentValue"],
            "DisableAudio,DisableVideo"
        );
        assert_eq!(
            OptionWrite::restrictions(false, false).value,
            json!("UnRestricted")
        );
    }

    #[test]
    fn a_refused_write_is_told_apart_from_an_accepted_one() {
        assert!(!write_failed(
            &json!({"success": true, "options": [{"success": true}]})
        ));
        assert!(!write_failed(&json!({})));
        assert!(write_failed(&json!({"success": false})));
        assert!(write_failed(
            &json!({"success": true, "options": [{"success": false}]})
        ));
    }
}
