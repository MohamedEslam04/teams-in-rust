//! My own out of office: automatic replies, a setting of the Outlook mailbox (Graph
//! `mailboxSettings`, the calls are `calendar::auto_replies`). What the profile menu knows of them,
//! what it says about them, and the editor's text turned into a setting.

use ::calendar::{AutoReplies, ExternalAudience, ReplyStatus};
use appearance::formats::Tz;

/// My automatic replies as the last read found them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Oof {
    /// Not read yet: offline, or before the first read.
    #[default]
    Unread,
    Read(AutoReplies),
    /// The read failed or was refused: why, in words for the editor.
    Unavailable(String),
    /// The account has no automatic replies to offer: no mailbox in this organization, or Teams
    /// free. The profile menu leaves the row out ().
    Absent,
}

/// Whether a failed read of the automatic replies means the account has none to offer, so the
/// profile menu hides the row instead of blocking its editor: a guest with no mailbox here (404
/// ) or a Teams free account (no request is sent for it).
pub fn oof_absent(err: &teams_proto::Error) -> bool {
    err.is_no_mailbox() || matches!(err, teams_proto::Error::NotForPersonal)
}

/// Words for a failed read or write of the automatic replies. A 401 or 403 means the sign-in does
/// not carry the mailbox settings permission (Graph `MailboxSettings.ReadWrite`): the person is
/// sent to Outlook or Teams rather than shown a status code.
pub fn oof_error_text(err: &teams_proto::Error, writing: bool) -> String {
    use teams_proto::Error;
    match err {
        Error::Status {
            status: 401 | 403, ..
        } => format!(
            "Microsoft does not let IronTeams {} your automatic replies on this account (the \
             sign-in lacks the mailbox settings permission). Set them in Outlook or Teams.",
            if writing { "change" } else { "read" }
        ),
        Error::Status { status: 404, .. } => {
            "This account has no mailbox, so it has no automatic replies.".to_string()
        }
        other => format!(
            "Could not {} your automatic replies: {other}",
            if writing { "save" } else { "read" }
        ),
    }
}

/// What the profile card says under my status: "Out of office until 12/24 9:00 AM" while a
/// scheduled reply runs, "Out of office from 12/24 9:00 AM" before it starts, "Automatic replies
/// are on" for one without an end, and nothing otherwise. `label` writes an instant (ms) as text.
pub fn oof_line(replies: &AutoReplies, now_ms: i64, label: impl Fn(i64) -> String) -> String {
    match (replies.status, replies.start_ms, replies.end_ms) {
        (ReplyStatus::AlwaysEnabled, ..) => "Automatic replies are on".to_string(),
        (ReplyStatus::Scheduled, Some(start), Some(end)) if now_ms >= start && now_ms < end => {
            format!("Out of office until {}", label(end))
        }
        (ReplyStatus::Scheduled, Some(start), Some(end)) if now_ms < start && start < end => {
            format!("Out of office from {}", label(start))
        }
        _ => String::new(),
    }
}

/// What the editor holds, as text.
#[derive(Debug, Clone, Default)]
pub struct OofForm {
    /// `off`, `on` or `scheduled`.
    pub mode: String,
    pub internal: String,
    pub external: String,
    /// `none`, `contacts` or `all`.
    pub audience: String,
    /// `2026-12-24 09:00` in the user's zone.
    pub start: String,
    pub end: String,
}

impl OofForm {
    /// The setting this form means, with the times read in `zone` (`None`: the system zone); why
    /// not, in words, when it cannot be saved.
    pub fn replies(&self, zone: Option<Tz>) -> Result<AutoReplies, String> {
        let status = match self.mode.as_str() {
            "on" => ReplyStatus::AlwaysEnabled,
            "scheduled" => ReplyStatus::Scheduled,
            _ => ReplyStatus::Disabled,
        };
        let external_audience = match self.audience.as_str() {
            "none" => ExternalAudience::None,
            "contacts" => ExternalAudience::Contacts,
            _ => ExternalAudience::All,
        };
        let when = |text: &str, what: &str| {
            crate::backend::expiry::wall_instant(zone, text)
                .map(|t| t.timestamp_millis())
                .map_err(|why| format!("{what}: {why}"))
        };
        let (start_ms, end_ms) = if status == ReplyStatus::Scheduled {
            (
                Some(when(&self.start, "Start")?),
                Some(when(&self.end, "End")?),
            )
        } else {
            (None, None)
        };
        let replies = AutoReplies {
            status,
            external_audience,
            internal_message: self.internal.trim().to_string(),
            external_message: self.external.trim().to_string(),
            start_ms,
            end_ms,
        };
        match replies.problem() {
            Some(why) => Err(why.to_string()),
            None => Ok(replies),
        }
    }
}

/// The editor's `mode` for a setting.
pub fn mode_of(status: ReplyStatus) -> &'static str {
    match status {
        ReplyStatus::Disabled => "off",
        ReplyStatus::AlwaysEnabled => "on",
        ReplyStatus::Scheduled => "scheduled",
    }
}

/// The editor's `audience` for a setting.
pub fn audience_of(audience: ExternalAudience) -> &'static str {
    match audience {
        ExternalAudience::None => "none",
        ExternalAudience::Contacts => "contacts",
        ExternalAudience::All => "all",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(code: u16) -> teams_proto::Error {
        teams_proto::Error::status("automatic replies", code, "")
    }

    #[test]
    fn a_refused_read_or_write_sends_the_person_to_outlook() {
        let read = oof_error_text(&status(403), false);
        assert!(read.contains("read your automatic replies"), "{read}");
        assert!(read.contains("Outlook or Teams"), "{read}");
        let write = oof_error_text(&status(401), true);
        assert!(write.contains("change your automatic replies"), "{write}");
        assert!(!write.contains("403") && !write.contains("401"), "{write}");
        assert!(oof_error_text(&status(404), false).contains("no mailbox"));
        let other = oof_error_text(&status(500), true);
        assert!(
            other.starts_with("Could not save your automatic replies: "),
            "{other}"
        );
    }

    #[test]
    fn an_account_without_a_mailbox_or_a_teams_free_one_is_not_offered_automatic_replies() {
        let body = r#"{"error":{"code":"MailboxNotEnabledForRESTAPI"}}"#;
        assert!(oof_absent(&teams_proto::Error::status(
            "mailbox settings",
            404,
            body
        )));
        assert!(oof_absent(&teams_proto::Error::NotForPersonal));
        // A plain 404 or a refusal still says why in the editor.
        assert!(!oof_absent(&status(404)));
        assert!(!oof_absent(&status(403)));
    }

    fn at(ms: i64) -> String {
        format!("@{ms}")
    }

    #[test]
    fn the_card_says_when_the_replies_go_out() {
        let mut r = AutoReplies::default();
        assert_eq!(oof_line(&r, 50, at), "");
        r.status = ReplyStatus::AlwaysEnabled;
        assert_eq!(oof_line(&r, 50, at), "Automatic replies are on");
        r.status = ReplyStatus::Scheduled;
        r.start_ms = Some(100);
        r.end_ms = Some(200);
        assert_eq!(oof_line(&r, 50, at), "Out of office from @100");
        assert_eq!(oof_line(&r, 100, at), "Out of office until @200");
        assert_eq!(oof_line(&r, 199, at), "Out of office until @200");
        assert_eq!(oof_line(&r, 200, at), "");
        r.end_ms = None;
        assert_eq!(oof_line(&r, 150, at), "");
        // A disabled setting keeps its old times and says nothing.
        r.status = ReplyStatus::Disabled;
        r.end_ms = Some(200);
        assert_eq!(oof_line(&r, 150, at), "");
    }

    fn form(mode: &str) -> OofForm {
        OofForm {
            mode: mode.into(),
            internal: "  Back on the 2nd.  ".into(),
            external: "Away.".into(),
            audience: "contacts".into(),
            start: "2026-12-24 09:00".into(),
            end: "2027-01-02 17:30".into(),
        }
    }

    #[test]
    fn the_editor_becomes_a_setting_in_the_users_zone() {
        // Tokyo is UTC+9: 09:00 there is 00:00 UTC.
        let r = form("scheduled").replies(Some(Tz::Asia__Tokyo)).unwrap();
        assert_eq!(r.status, ReplyStatus::Scheduled);
        assert_eq!(r.external_audience, ExternalAudience::Contacts);
        assert_eq!(r.internal_message, "Back on the 2nd.");
        assert_eq!(r.start_ms, Some(1_798_070_400_000));
        assert_eq!(r.end_ms, Some(1_798_878_600_000));
        // The times only count for a scheduled reply: the others never fail on them.
        let mut on = form("on");
        on.start = "garbage".into();
        let r = on.replies(Some(Tz::Asia__Tokyo)).unwrap();
        assert_eq!(
            (r.status, r.start_ms, r.end_ms),
            (ReplyStatus::AlwaysEnabled, None, None)
        );
        let off = form("off").replies(None).unwrap();
        assert_eq!(off.status, ReplyStatus::Disabled);
    }

    #[test]
    fn a_schedule_that_cannot_be_saved_says_why() {
        let mut f = form("scheduled");
        f.start = "tomorrow".into();
        let why = f.replies(Some(Tz::Asia__Tokyo)).unwrap_err();
        assert!(why.starts_with("Start: "), "{why}");
        let mut f = form("scheduled");
        f.end = String::new();
        assert!(
            f.replies(Some(Tz::Asia__Tokyo))
                .unwrap_err()
                .starts_with("End: ")
        );
        let mut f = form("scheduled");
        std::mem::swap(&mut f.start, &mut f.end);
        assert_eq!(
            f.replies(Some(Tz::Asia__Tokyo)).unwrap_err(),
            "The end must be after the start."
        );
    }

    #[test]
    fn the_editor_words_round_trip() {
        for status in [
            ReplyStatus::Disabled,
            ReplyStatus::AlwaysEnabled,
            ReplyStatus::Scheduled,
        ] {
            let f = OofForm {
                mode: mode_of(status).into(),
                start: "2026-12-24 09:00".into(),
                end: "2026-12-25 09:00".into(),
                ..Default::default()
            };
            assert_eq!(f.replies(None).unwrap().status, status);
        }
        for audience in [
            ExternalAudience::None,
            ExternalAudience::Contacts,
            ExternalAudience::All,
        ] {
            let f = OofForm {
                audience: audience_of(audience).into(),
                ..Default::default()
            };
            assert_eq!(f.replies(None).unwrap().external_audience, audience);
        }
    }
}
