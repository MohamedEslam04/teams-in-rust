//! The native Meeting options dialog: who bypasses the lobby, who presents, attendee mic and
//! camera, meeting chat, reactions and automatic recording, read from and written to the Teams
//! options service (`teams_proto::meeting_options`, wire format from Rusty Teams, MIT).
//!
//! Anything that knows a meeting's [`MeetingRef`] opens it with [`MeetingOptionsCmd::Open`]: the
//! calendar's event peek does, and the call window's More menu can later. The dialog is not
//! part of either screen (it is `MeetingOptionsStore`, shown over the whole window). Only the
//! organizer changes options, so `editable` says whether the dialog may change them: without it
//! the choices are shown and cannot be changed. One option goes out per request; after the last
//! one the options are read again, and the dialog closes only when Teams kept every change.

use super::Engine;
use std::sync::Arc;
use teams_proto::Error;
use teams_proto::meeting_options::{
    BYPASS_VALUES, CHAT_VALUES, MeetingOptions, MeetingRef, PRESENTER_VALUES,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeetingOptionsCmd {
    /// Opens the dialog for a meeting and reads its options. `editable` is whether the user may
    /// change them (the organizer).
    Open {
        meeting: MeetingRef,
        editable: bool,
    },
    /// One field of the dialog changed: `bypass`, `presenters` or `chat` to one of the values of
    /// the option, `mic`, `camera`, `reactions` or `record` to `true` or `false`.
    Set(String, String),
    Save,
    Close,
    /// The same options on the organizer's page in the browser.
    OpenInBrowser,
}

impl MeetingOptionsCmd {
    /// The command a `MeetingOptionsStore.command(name, arg)` stands for (`set` takes
    /// `field<TAB>value`). `Open` comes from the backend, never from the dialog.
    pub fn parse(name: &str, arg: &str) -> Option<Self> {
        match name {
            "set" => {
                let (field, value) = arg.split_once('\t')?;
                Some(Self::Set(field.into(), value.into()))
            }
            "save" => Some(Self::Save),
            "close" => Some(Self::Close),
            "browser" => Some(Self::OpenInBrowser),
            _ => None,
        }
    }
}

/// What the dialog shows (`MeetingOptionsStore`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MeetingOptionsView {
    pub open: bool,
    /// The options are being read.
    pub loading: bool,
    /// The options were read: the choices below hold them (or the user's edits of them).
    pub loaded: bool,
    /// The changes are being sent.
    pub saving: bool,
    /// The user may change the options (they organize the meeting).
    pub editable: bool,
    /// There is a change to save.
    pub can_save: bool,
    /// Why a read or a write failed, in words for the user; empty when it did not.
    pub error: String,
    pub bypass: String,
    pub presenters: String,
    pub chat: String,
    pub attendee_mic: bool,
    pub attendee_camera: bool,
    pub reactions: bool,
    pub record: bool,
}

/// The dialog's state: the meeting, the options as Teams has them and the draft the user edits.
#[derive(Default)]
pub(super) struct State {
    meeting: Option<MeetingRef>,
    editable: bool,
    original: Option<MeetingOptions>,
    draft: Option<MeetingOptions>,
    saving: bool,
    error: String,
    /// Bumped on every open and close: an answer of an earlier one is dropped.
    generation: u64,
}

impl State {
    fn view(&self) -> MeetingOptionsView {
        let mut view = MeetingOptionsView {
            open: self.meeting.is_some(),
            loading: self.meeting.is_some() && self.draft.is_none() && self.error.is_empty(),
            loaded: self.draft.is_some(),
            saving: self.saving,
            editable: self.editable,
            can_save: self.can_save(),
            error: self.error.clone(),
            ..Default::default()
        };
        if let Some(d) = &self.draft {
            view.bypass = d.bypass_lobby.clone();
            view.presenters = d.presenters.clone();
            view.chat = d.meeting_chat.clone();
            view.attendee_mic = d.attendee_mic;
            view.attendee_camera = d.attendee_camera;
            view.reactions = d.reactions;
            view.record = d.record_automatically;
        }
        view
    }

    fn changes(&self) -> Vec<teams_proto::meeting_options::OptionWrite> {
        match (&self.original, &self.draft) {
            (Some(original), Some(draft)) => original.changes(draft),
            _ => Vec::new(),
        }
    }

    fn can_save(&self) -> bool {
        self.editable && !self.saving && !self.changes().is_empty()
    }
}

/// Sets one field of `draft`; false when the field or the value is not one the dialog has.
fn apply_set(draft: &mut MeetingOptions, field: &str, value: &str) -> bool {
    let flag = match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    };
    match (field, flag) {
        ("bypass", _) if BYPASS_VALUES.contains(&value) => draft.bypass_lobby = value.into(),
        ("presenters", _) if PRESENTER_VALUES.contains(&value) => draft.presenters = value.into(),
        ("chat", _) if CHAT_VALUES.contains(&value) => draft.meeting_chat = value.into(),
        ("mic", Some(on)) => draft.attendee_mic = on,
        ("camera", Some(on)) => draft.attendee_camera = on,
        ("reactions", Some(on)) => draft.reactions = on,
        ("record", Some(on)) => draft.record_automatically = on,
        _ => return false,
    }
    true
}

/// The name of an option as the dialog calls it, for messages.
fn option_label(name: &str) -> &'static str {
    use teams_proto::meeting_options::{
        AUTO_ADMITTED, AUTO_RECORD, MEETING_CHAT, PRESENTER, REACTIONS, RESTRICTIONS,
    };
    match name {
        AUTO_ADMITTED => "who can bypass the lobby",
        PRESENTER => "who can present",
        MEETING_CHAT => "meeting chat",
        REACTIONS => "reactions",
        AUTO_RECORD => "record automatically",
        RESTRICTIONS => "attendee mic and camera",
        _ => "a meeting option",
    }
}

/// What a failed read or write says to the user. A 401 or 403 means Teams did not accept the
/// request: the user is not the organizer, or the service does not take IronTeams' sign-in for
/// the options (not yet tried on every account), so the browser page is offered.
fn describe(err: &Error, doing: &str) -> String {
    match err {
        Error::Status {
            status: 401 | 403, ..
        } => format!(
            "Teams did not allow {doing}. Only the organizer can change meeting options, and Teams may not accept this app's sign-in for them. Use the browser page instead."
        ),
        Error::NotReady => "Still signing in to Teams, try again in a moment.".into(),
        Error::Http(_) => format!("Could not {doing}: the connection to Teams failed."),
        _ => format!("Could not {doing}."),
    }
}

/// The options Teams still shows differently from the draft, in words (`save` read them back).
fn not_kept(original: &MeetingOptions, draft: &MeetingOptions) -> Vec<&'static str> {
    original
        .changes(draft)
        .iter()
        .map(|w| option_label(w.name))
        .collect()
}

impl Engine {
    pub(super) async fn meeting_options_cmd(self: &Arc<Self>, cmd: MeetingOptionsCmd) {
        match cmd {
            MeetingOptionsCmd::Open { meeting, editable } => {
                self.meeting_options_open(meeting, editable)
            }
            MeetingOptionsCmd::Set(field, value) => {
                {
                    let mut s = self.meeting_options.lock().unwrap();
                    if s.saving || !s.editable {
                        return;
                    }
                    let Some(draft) = s.draft.as_mut() else {
                        return;
                    };
                    if !apply_set(draft, &field, &value) {
                        return;
                    }
                    s.error.clear();
                }
                self.push_meeting_options();
            }
            MeetingOptionsCmd::Save => self.meeting_options_save().await,
            MeetingOptionsCmd::Close => self.meeting_options_close(),
            MeetingOptionsCmd::OpenInBrowser => {
                let url = self
                    .meeting_options
                    .lock()
                    .unwrap()
                    .meeting
                    .as_ref()
                    .map(MeetingRef::web_url);
                if let Some(url) = url {
                    let _ = crate::external::open(&url);
                }
            }
        }
    }

    fn meeting_options_close(&self) {
        {
            let mut s = self.meeting_options.lock().unwrap();
            let generation = s.generation + 1;
            *s = State {
                generation,
                ..State::default()
            };
        }
        self.push_meeting_options();
    }

    fn push_meeting_options(&self) {
        let view = self.meeting_options.lock().unwrap().view();
        self.ui.meeting_options(view);
    }

    /// Shows the dialog and reads the meeting's options in the background.
    fn meeting_options_open(self: &Arc<Self>, meeting: MeetingRef, editable: bool) {
        tracing::info!(meeting = %meeting.short(), editable, "opening the meeting options");
        let generation = {
            let mut s = self.meeting_options.lock().unwrap();
            let generation = s.generation + 1;
            *s = State {
                meeting: Some(meeting.clone()),
                editable,
                generation,
                ..State::default()
            };
            generation
        };
        self.push_meeting_options();
        let e = self.clone();
        tokio::spawn(async move {
            let result = e.client.meeting_options(&meeting).await;
            {
                let mut s = e.meeting_options.lock().unwrap();
                if s.generation != generation {
                    return;
                }
                match result {
                    Ok(options) => {
                        tracing::info!(meeting = %meeting.short(), "meeting options read");
                        s.original = Some(options.clone());
                        s.draft = Some(options);
                    }
                    Err(err) => {
                        tracing::warn!(meeting = %meeting.short(), %err, "reading the meeting options failed");
                        s.error = describe(&err, "read the meeting options");
                    }
                }
            }
            e.push_meeting_options();
        });
    }

    /// Sends each changed option on its own, reads the options again and closes the dialog when
    /// Teams kept every change; else the dialog shows what Teams has and what went wrong.
    async fn meeting_options_save(self: &Arc<Self>) {
        let (meeting, writes, generation) = {
            let mut s = self.meeting_options.lock().unwrap();
            if !s.can_save() {
                return;
            }
            let Some(meeting) = s.meeting.clone() else {
                return;
            };
            s.saving = true;
            s.error.clear();
            (meeting, s.changes(), s.generation)
        };
        self.push_meeting_options();
        let mut failure = None;
        for write in &writes {
            match self.client.set_meeting_option(&meeting, write).await {
                Ok(()) => {
                    tracing::info!(meeting = %meeting.short(), option = write.name, value = %write.value, "meeting option written");
                }
                Err(err) => {
                    tracing::warn!(meeting = %meeting.short(), option = write.name, %err, "writing a meeting option failed");
                    failure = Some(describe(
                        &err,
                        &format!("the change to {}", option_label(write.name)),
                    ));
                    break;
                }
            }
        }
        let read_back = self.client.meeting_options(&meeting).await;
        let close = {
            let mut s = self.meeting_options.lock().unwrap();
            if s.generation != generation {
                return;
            }
            s.saving = false;
            match read_back {
                Ok(options) => {
                    let kept = s.draft.as_ref().map(|d| not_kept(&options, d));
                    s.original = Some(options.clone());
                    match (failure, kept) {
                        // The draft stays, so the user can save again what did not go out.
                        (Some(error), _) => s.error = error,
                        (None, Some(missing)) if !missing.is_empty() => {
                            s.draft = Some(options);
                            s.error =
                                format!("Teams did not keep the change to {}.", missing.join(", "));
                        }
                        (None, _) => {}
                    }
                }
                Err(err) => {
                    tracing::warn!(meeting = %meeting.short(), %err, "reading the meeting options back failed");
                    s.error =
                        failure.unwrap_or_else(|| describe(&err, "read the meeting options back"));
                }
            }
            s.error.is_empty()
        };
        if close {
            tracing::info!(meeting = %meeting.short(), changed = writes.len(), "meeting options saved");
            self.meeting_options_close();
        } else {
            self.push_meeting_options();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn options() -> MeetingOptions {
        let option =
            |name: &str, value: serde_json::Value| json!({"name": name, "currentValue": value});
        MeetingOptions::from_response(&json!({"options": [
            option("AutoAdmittedUsers", json!("EveryoneInCompany")),
            option("PresenterOption", json!("Everyone")),
            option("AttendeeRestrictions", json!("UnRestricted")),
            option("AllowMeetingChat", json!("Enabled")),
            option("AllowTeamsMeetingReactions", json!(true)),
            option("AutoRecordAndTranscribeMode", json!("Off")),
        ]}))
        .unwrap()
    }

    fn loaded(editable: bool) -> State {
        State {
            meeting: Some(MeetingRef {
                tenant_id: "t".into(),
                organizer_id: "o".into(),
                thread_id: "19:meeting_abc@thread.v2".into(),
            }),
            editable,
            original: Some(options()),
            draft: Some(options()),
            ..State::default()
        }
    }

    #[test]
    fn the_dialogs_commands_are_parsed() {
        assert_eq!(
            MeetingOptionsCmd::parse("set", "chat\tDisabled"),
            Some(MeetingOptionsCmd::Set("chat".into(), "Disabled".into()))
        );
        assert_eq!(MeetingOptionsCmd::parse("set", "chat"), None);
        assert_eq!(
            MeetingOptionsCmd::parse("save", ""),
            Some(MeetingOptionsCmd::Save)
        );
        assert_eq!(
            MeetingOptionsCmd::parse("close", ""),
            Some(MeetingOptionsCmd::Close)
        );
        assert_eq!(
            MeetingOptionsCmd::parse("browser", ""),
            Some(MeetingOptionsCmd::OpenInBrowser)
        );
        assert_eq!(MeetingOptionsCmd::parse("open", ""), None);
    }

    #[test]
    fn a_closed_dialog_shows_nothing_and_a_new_one_is_loading() {
        assert_eq!(State::default().view(), MeetingOptionsView::default());
        let opening = State {
            meeting: loaded(true).meeting,
            editable: true,
            ..State::default()
        };
        let view = opening.view();
        assert!(view.open && view.loading && !view.loaded && !view.can_save);
    }

    #[test]
    fn a_failed_read_stops_the_loading_and_says_why() {
        let failed = State {
            error: "Could not read the meeting options.".into(),
            ..loaded(true)
        };
        let failed = State {
            draft: None,
            original: None,
            ..failed
        };
        let view = failed.view();
        assert!(view.open && !view.loading && !view.loaded);
        assert!(view.error.starts_with("Could not read"));
    }

    #[test]
    fn a_change_can_be_saved_only_by_the_organizer() {
        let mut s = loaded(true);
        assert!(!s.view().can_save, "nothing changed");
        assert!(apply_set(s.draft.as_mut().unwrap(), "chat", "InMeeting"));
        assert!(s.view().can_save);
        s.saving = true;
        assert!(!s.view().can_save, "one save at a time");
        let mut s = loaded(false);
        assert!(apply_set(s.draft.as_mut().unwrap(), "chat", "InMeeting"));
        assert!(!s.view().can_save, "a read-only dialog saves nothing");
        assert!(!s.view().editable);
    }

    #[test]
    fn edits_take_only_the_values_each_option_has() {
        let mut d = options();
        assert!(apply_set(&mut d, "bypass", "OrganizerOnly"));
        assert_eq!(d.bypass_lobby, "OrganizerOnly");
        assert!(!apply_set(&mut d, "bypass", "Nobody"));
        assert!(!apply_set(
            &mut d,
            "presenters",
            "EveryoneInSameAndFederatedCompany"
        ));
        assert!(apply_set(&mut d, "mic", "false"));
        assert!(!d.attendee_mic);
        assert!(!apply_set(&mut d, "camera", "maybe"));
        assert!(!apply_set(&mut d, "unknown", "true"));
        assert!(apply_set(&mut d, "record", "true"));
        assert!(d.record_automatically);
    }

    #[test]
    fn the_view_follows_the_draft() {
        let mut s = loaded(true);
        apply_set(s.draft.as_mut().unwrap(), "reactions", "false");
        apply_set(s.draft.as_mut().unwrap(), "camera", "false");
        let view = s.view();
        assert_eq!(view.bypass, "EveryoneInCompany");
        assert_eq!(view.chat, "Enabled");
        assert!(view.attendee_mic && !view.attendee_camera && !view.reactions && !view.record);
    }

    #[test]
    fn a_refused_request_points_to_the_browser_page() {
        let refused = Error::status("meeting options", 403, "forbidden");
        let text = describe(&refused, "read the meeting options");
        assert!(text.contains("Only the organizer"), "{text}");
        assert!(text.contains("browser page"), "{text}");
        assert!(
            describe(
                &Error::status("meeting options", 500, "x"),
                "read the meeting options"
            )
            .starts_with("Could not read")
        );
        assert!(describe(&Error::NotReady, "read it").contains("signing in"));
    }

    #[test]
    fn what_teams_did_not_keep_is_named() {
        let before = options();
        let mut wanted = options();
        apply_set(&mut wanted, "chat", "Disabled");
        apply_set(&mut wanted, "mic", "false");
        assert_eq!(
            not_kept(&before, &wanted),
            ["meeting chat", "attendee mic and camera"]
        );
        assert!(not_kept(&before, &before).is_empty());
    }
}
