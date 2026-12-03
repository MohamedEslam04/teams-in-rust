//! Automatic replies ("Out of office"): the `automaticRepliesSetting` of Graph's
//! `/me/mailboxSettings`.
//!
//! Reading `/me/mailboxSettings` answers for this client (see [`crate::settings`]); whether the
//! token also carries `MailboxSettings.ReadWrite` for the write is not known, so a refused write
//! reaches the caller as an ordinary status error to explain, never as a panic or a retry.
//!
//! The reply messages are HTML on the wire. This client edits plain text: [`html_to_text`] reads
//! what Outlook stored and [`text_to_html`] writes it back.

use reqwest::Method;
use serde_json::{Value, json};
use teams_proto::{Client, Result};

use crate::graph::{date_time, graph, wall_utc};

const PATH: &str = "/me/mailboxSettings/automaticRepliesSetting";
const WRITE_PATH: &str = "/me/mailboxSettings";

/// When the replies go out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplyStatus {
    #[default]
    Disabled,
    /// Until turned off.
    AlwaysEnabled,
    /// From `start_ms` to `end_ms`.
    Scheduled,
}

impl ReplyStatus {
    fn parse(s: &str) -> ReplyStatus {
        match s.to_ascii_lowercase().as_str() {
            "alwaysenabled" => ReplyStatus::AlwaysEnabled,
            "scheduled" => ReplyStatus::Scheduled,
            _ => ReplyStatus::Disabled,
        }
    }

    fn wire(self) -> &'static str {
        match self {
            ReplyStatus::Disabled => "disabled",
            ReplyStatus::AlwaysEnabled => "alwaysEnabled",
            ReplyStatus::Scheduled => "scheduled",
        }
    }
}

/// Who outside the organization gets the external reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExternalAudience {
    None,
    /// People in my contacts only.
    Contacts,
    #[default]
    All,
}

impl ExternalAudience {
    fn parse(s: &str) -> ExternalAudience {
        match s.to_ascii_lowercase().as_str() {
            "none" => ExternalAudience::None,
            "contactsonly" => ExternalAudience::Contacts,
            _ => ExternalAudience::All,
        }
    }

    fn wire(self) -> &'static str {
        match self {
            ExternalAudience::None => "none",
            ExternalAudience::Contacts => "contactsOnly",
            ExternalAudience::All => "all",
        }
    }
}

/// My automatic replies setting, with the messages as plain text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AutoReplies {
    pub status: ReplyStatus,
    pub external_audience: ExternalAudience,
    /// The reply to people in my organization.
    pub internal_message: String,
    /// The reply to people outside it.
    pub external_message: String,
    /// The schedule (UTC ms); only a [`ReplyStatus::Scheduled`] setting uses it, the others keep
    /// what Outlook stored.
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

impl AutoReplies {
    /// Why this cannot be saved, `None` when it can.
    pub fn problem(&self) -> Option<&'static str> {
        if self.status != ReplyStatus::Scheduled {
            return None;
        }
        match (self.start_ms, self.end_ms) {
            (Some(start), Some(end)) if end > start => None,
            (Some(_), Some(_)) => Some("The end must be after the start."),
            _ => Some("A scheduled reply needs a start and an end."),
        }
    }

    /// Whether replies are going out at `now_ms`.
    pub fn active_at(&self, now_ms: i64) -> bool {
        match self.status {
            ReplyStatus::Disabled => false,
            ReplyStatus::AlwaysEnabled => true,
            ReplyStatus::Scheduled => match (self.start_ms, self.end_ms) {
                (Some(start), Some(end)) => now_ms >= start && now_ms < end,
                _ => false,
            },
        }
    }
}

/// Reads the setting from `/me/mailboxSettings` (`automaticRepliesSetting` inside) or from
/// `/me/mailboxSettings/automaticRepliesSetting` itself.
pub fn parse_auto_replies(v: &Value) -> AutoReplies {
    let v = v.get("automaticRepliesSetting").unwrap_or(v);
    let text = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .map(html_to_text)
            .unwrap_or_default()
    };
    let when = |key: &str| v.get(key).and_then(crate::tz::date_time_zone_ms);
    AutoReplies {
        status: ReplyStatus::parse(v.get("status").and_then(Value::as_str).unwrap_or("")),
        external_audience: ExternalAudience::parse(
            v.get("externalAudience")
                .and_then(Value::as_str)
                .unwrap_or(""),
        ),
        internal_message: text("internalReplyMessage"),
        external_message: text("externalReplyMessage"),
        start_ms: when("scheduledStartDateTime"),
        end_ms: when("scheduledEndDateTime"),
    }
}

/// The `PATCH /me/mailboxSettings` body for `replies`. The schedule goes only with a scheduled
/// setting, in UTC.
pub fn auto_replies_body(replies: &AutoReplies) -> Value {
    let mut setting = json!({
        "status": replies.status.wire(),
        "externalAudience": replies.external_audience.wire(),
        "internalReplyMessage": text_to_html(&replies.internal_message),
        "externalReplyMessage": text_to_html(&replies.external_message),
    });
    if replies.status == ReplyStatus::Scheduled
        && let (Some(start), Some(end)) = (replies.start_ms, replies.end_ms)
    {
        setting["scheduledStartDateTime"] = date_time(&wall_utc(start), "UTC");
        setting["scheduledEndDateTime"] = date_time(&wall_utc(end), "UTC");
    }
    json!({ "automaticRepliesSetting": setting })
}

/// Reads my automatic replies.
pub async fn automatic_replies(client: &Client) -> Result<AutoReplies> {
    let v = graph(client, "automatic replies", Method::GET, PATH, None).await?;
    Ok(parse_auto_replies(&v))
}

/// Saves my automatic replies. A tenant or token that does not allow it answers 403, returned as
/// the status error.
pub async fn set_automatic_replies(client: &Client, replies: &AutoReplies) -> Result<()> {
    let body = auto_replies_body(replies);
    graph(
        client,
        "set automatic replies",
        Method::PATCH,
        WRITE_PATH,
        Some(&body),
    )
    .await?;
    Ok(())
}

/// Plain text as the HTML Outlook stores: one paragraph per line, markup characters escaped.
pub fn text_to_html(text: &str) -> String {
    let mut out = String::from("<html><body>");
    for line in text.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        out.push_str("<p>");
        for c in line.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                c => out.push(c),
            }
        }
        out.push_str("</p>");
    }
    out.push_str("</body></html>");
    out
}

/// The text of Outlook's reply HTML: breaks and paragraph ends become lines, other tags go,
/// entities are read, runs of spaces shrink and blank lines drop.
pub fn html_to_text(html: &str) -> String {
    let mut text = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            // A `<` that never closes is text.
            text.push('<');
            rest = after;
            continue;
        };
        let tag = after[..close].trim();
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        rest = &after[close + 1..];
        match name.as_str() {
            // What is inside these is not the message.
            "style" | "script" | "head" if !tag.starts_with('/') => {
                let end = format!("</{name}");
                match rest.to_ascii_lowercase().find(&end) {
                    Some(at) => {
                        let tail = &rest[at..];
                        rest = tail.find('>').map_or("", |i| &tail[i + 1..]);
                    }
                    None => rest = "",
                }
            }
            "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" => text.push('\n'),
            _ => {}
        }
    }
    text.push_str(rest);
    decode_entities(&text)
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let decoded = after
            .find(';')
            .filter(|&end| end <= 8)
            .and_then(|end| entity(&after[..end]).map(|c| (c, end)));
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-24 09:00:00 UTC and 2027-01-02 17:30:00 UTC.
    const START: i64 = 1_798_102_800_000;
    const END: i64 = 1_798_911_000_000;

    #[test]
    fn reads_the_setting_from_graphs_answer() {
        let v = json!({
            "@odata.context": "https://graph.microsoft.com/v1.0/$metadata#Me/mailboxSettings/automaticRepliesSetting",
            "status": "scheduled",
            "externalAudience": "contactsOnly",
            "internalReplyMessage": "<html>\n<body>\n<p>I'm at the conference &amp; back on the 2nd.</p>\n<p>Ask <b>Sam</b>.</p>\n</body>\n</html>\n",
            "externalReplyMessage": "Away.",
            "scheduledStartDateTime": {"dateTime": "2026-12-24T09:00:00.0000000", "timeZone": "UTC"},
            "scheduledEndDateTime": {"dateTime": "2027-01-02T17:30:00.0000000", "timeZone": "UTC"}
        });
        let r = parse_auto_replies(&v);
        assert_eq!(r.status, ReplyStatus::Scheduled);
        assert_eq!(r.external_audience, ExternalAudience::Contacts);
        assert_eq!(
            r.internal_message,
            "I'm at the conference & back on the 2nd.\nAsk Sam."
        );
        assert_eq!(r.external_message, "Away.");
        assert_eq!(r.start_ms, Some(START));
        assert_eq!(r.end_ms, Some(END));
        // The same inside the whole mailbox settings.
        let whole = json!({"timeZone": "UTC", "automaticRepliesSetting": v});
        assert_eq!(parse_auto_replies(&whole), r);
    }

    #[test]
    fn a_missing_or_odd_setting_reads_as_off() {
        assert_eq!(parse_auto_replies(&json!({})), AutoReplies::default());
        assert_eq!(parse_auto_replies(&Value::Null), AutoReplies::default());
        let r = parse_auto_replies(&json!({"status": "alwaysEnabled", "externalAudience": "none"}));
        assert_eq!(r.status, ReplyStatus::AlwaysEnabled);
        assert_eq!(r.external_audience, ExternalAudience::None);
        assert_eq!(r.start_ms, None);
        assert_eq!(
            parse_auto_replies(&json!({"status": "weird"})).status,
            ReplyStatus::Disabled
        );
    }

    #[test]
    fn the_body_has_the_schedule_only_when_scheduled() {
        let mut r = AutoReplies {
            status: ReplyStatus::Scheduled,
            external_audience: ExternalAudience::None,
            internal_message: "Out <until> the 2nd & back.\nBye".into(),
            external_message: String::new(),
            start_ms: Some(START),
            end_ms: Some(END),
        };
        assert_eq!(
            auto_replies_body(&r),
            json!({"automaticRepliesSetting": {
                "status": "scheduled",
                "externalAudience": "none",
                "internalReplyMessage": "<html><body><p>Out &lt;until&gt; the 2nd &amp; back.</p><p>Bye</p></body></html>",
                "externalReplyMessage": "<html><body></body></html>",
                "scheduledStartDateTime": {"dateTime": "2026-12-24T09:00:00", "timeZone": "UTC"},
                "scheduledEndDateTime": {"dateTime": "2027-01-02T17:30:00", "timeZone": "UTC"}
            }})
        );
        r.status = ReplyStatus::AlwaysEnabled;
        let body = auto_replies_body(&r);
        assert_eq!(body["automaticRepliesSetting"]["status"], "alwaysEnabled");
        assert!(
            body["automaticRepliesSetting"]
                .get("scheduledStartDateTime")
                .is_none()
        );
        r.status = ReplyStatus::Disabled;
        r.external_audience = ExternalAudience::Contacts;
        let body = auto_replies_body(&r);
        assert_eq!(body["automaticRepliesSetting"]["status"], "disabled");
        assert_eq!(
            body["automaticRepliesSetting"]["externalAudience"],
            "contactsOnly"
        );
    }

    #[test]
    fn what_cannot_be_saved() {
        let mut r = AutoReplies::default();
        assert_eq!(r.problem(), None);
        r.status = ReplyStatus::Scheduled;
        assert_eq!(
            r.problem(),
            Some("A scheduled reply needs a start and an end.")
        );
        r.start_ms = Some(END);
        r.end_ms = Some(START);
        assert_eq!(r.problem(), Some("The end must be after the start."));
        r.start_ms = Some(START);
        r.end_ms = Some(START);
        assert_eq!(r.problem(), Some("The end must be after the start."));
        r.end_ms = Some(END);
        assert_eq!(r.problem(), None);
    }

    #[test]
    fn whether_replies_go_out_now() {
        let mut r = AutoReplies::default();
        assert!(!r.active_at(START));
        r.status = ReplyStatus::AlwaysEnabled;
        assert!(r.active_at(0));
        r.status = ReplyStatus::Scheduled;
        r.start_ms = Some(START);
        r.end_ms = Some(END);
        assert!(!r.active_at(START - 1));
        assert!(r.active_at(START));
        assert!(r.active_at(END - 1));
        assert!(!r.active_at(END));
        r.end_ms = None;
        assert!(!r.active_at(START));
    }

    #[test]
    fn outlooks_html_becomes_text() {
        assert_eq!(html_to_text(""), "");
        assert_eq!(html_to_text("plain"), "plain");
        assert_eq!(
            html_to_text(
                "<html><head><style>p {margin:0}</style></head><body><div>Hello&nbsp;there,</div><div><br></div><div>Back   Monday.</div></body></html>"
            ),
            "Hello there,\nBack Monday."
        );
        assert_eq!(html_to_text("a<br>b<br/>c"), "a\nb\nc");
        assert_eq!(
            html_to_text("1 &lt; 2 &amp;&amp; 3 &gt; 2 &#169; &#x41; &unknown; & x"),
            "1 < 2 && 3 > 2 © A &unknown; & x"
        );
        assert_eq!(html_to_text("a < b"), "a < b");
        assert_eq!(html_to_text("<script>alert(1)</script>ok"), "ok");
        assert_eq!(html_to_text("<style>never closed"), "");
    }

    #[test]
    fn text_goes_to_html_and_back() {
        let text = "Line one & <two>\n\nLine \"three\"";
        let html = text_to_html(text);
        assert_eq!(
            html,
            "<html><body><p>Line one &amp; &lt;two&gt;</p><p>Line &quot;three&quot;</p></body></html>"
        );
        assert_eq!(html_to_text(&html), "Line one & <two>\nLine \"three\"");
        assert_eq!(text_to_html(""), "<html><body></body></html>");
    }
}
