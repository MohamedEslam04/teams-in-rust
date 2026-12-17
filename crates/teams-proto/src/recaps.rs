//! Meeting Recaps (plans/meeting-recaps.md R1): past meetings that have a recording or a
//! transcript, and what the user can read of them without an AI license.
//!
//! IronTeams's screen lists meetings from the calendar and reads each meeting's chat: the recording
//! and transcript messages it carries are parsed by [`parse_recording_message`] and
//! [`parse_transcript_message`]. The sources below only complete that.
//!
//! Sources, in the order IronTeams tries them:
//! 1. The meeting content service (MCPS), `GET <mcps>/user/meetings/contents?top=&startDateTime=
//!    &endDateTime=&includeTypes=Recording,TranscriptV2`, documented by the mautrix OpenAPI from a
//!    captured web client. Each entry pairs `threadInfo` (thread id, iCalUid, subject, organizer,
//!    start, end) with `resources` (`Recording`, `TranscriptV2`, `AISummary`, each with a
//!    `metadata` of `driveId`, `driveItemId`, `webUrl`, `transcriptId`). UNVERIFIED here: the
//!    capture strips the bearer; the token is the one the mautrix bridge sends there, the web
//!    client's meeting artifacts resource ([`Audience::MeetingContent`]). The host is
//!    `regionGtms.mcpService`, or a guess from the geography of the other `regionGtms` hosts.
//! 2. The files in the user's OneDrive `Recordings` folder (Graph, known to work), grouped by
//!    the name Teams gives them, `<subject>-<yyyymmdd_hhmmss>UTC-Meeting Recording.mp4`.
//!
//! A transcript is read from SharePoint (`_api/v2.1/drives/<d>/items/<i>/media/transcripts`,
//! named by the plan; the `streamContent` path to the text is UNVERIFIED), or, when it is a
//! `.vtt` file of the folder, from Graph `/drives/<d>/items/<i>/content`. The AI notes, tasks and
//! chapters (`AISummary`) need Teams Premium or Copilot and are not read.

use crate::broker::Audience;
use crate::channel_tabs::{ChannelTab, parse_tabs};
use crate::client::Client;
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::graph::{graph_url, ms_of, str_of, values};
use crate::time::{iso_utc, parse_iso_ms};
use reqwest::Method;
use serde_json::Value;

/// What a recap resource is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Recording,
    Transcript,
    /// AI notes, tasks and chapters (license-gated).
    AiSummary,
}

/// A recording, transcript or AI summary of a meeting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapResource {
    pub kind: ResourceKind,
    /// A file name when the source gave one.
    pub name: String,
    /// Opens it in the browser (SharePoint, Stream).
    pub web_url: Option<String>,
    pub drive_id: Option<String>,
    pub item_id: Option<String>,
    pub transcript_id: Option<String>,
}

/// A past meeting with something to watch or read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapMeeting {
    /// Stable key: the thread id with the iCalUid, else the subject and start.
    pub key: String,
    pub thread_id: String,
    pub subject: String,
    pub organizer: String,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub resources: Vec<RecapResource>,
}

impl RecapMeeting {
    pub fn first(&self, kind: ResourceKind) -> Option<&RecapResource> {
        self.resources.iter().find(|r| r.kind == kind)
    }

    /// Recorded or transcribed (an AI summary alone is not listed).
    pub fn has_content(&self) -> bool {
        self.first(ResourceKind::Recording).is_some()
            || self.first(ResourceKind::Transcript).is_some()
    }
}

fn resource_kind(t: &str) -> Option<ResourceKind> {
    match t {
        "Recording" => Some(ResourceKind::Recording),
        "TranscriptV2" | "Transcript" => Some(ResourceKind::Transcript),
        "AISummary" => Some(ResourceKind::AiSummary),
        _ => None,
    }
}

fn parse_resource(r: &Value) -> Option<RecapResource> {
    let m = &r["metadata"];
    Some(RecapResource {
        kind: resource_kind(r["type"].as_str()?)?,
        name: String::new(),
        web_url: str_of(m, "webUrl").filter(|u| u.starts_with("https://")),
        drive_id: str_of(m, "driveId"),
        item_id: str_of(m, "driveItemId"),
        transcript_id: str_of(m, "transcriptId"),
    })
}

/// The meetings of an MCPS list answer, newest first. Entries without a recording or
/// transcript are left out.
pub fn parse_meetings(v: &Value) -> Vec<RecapMeeting> {
    let mut out: Vec<RecapMeeting> = values(v)
        .iter()
        .filter_map(|e| {
            let t = &e["threadInfo"];
            let thread_id = str_of(t, "threadId").unwrap_or_default();
            let subject = str_of(t, "subject").unwrap_or_default();
            let start_ms = ms_of(t, "start");
            let key = match str_of(t, "iCalUid") {
                Some(u) => format!("{thread_id}|{u}"),
                None => format!("{subject}|{}", start_ms.unwrap_or(0)),
            };
            let m = RecapMeeting {
                key,
                thread_id,
                subject,
                organizer: str_of(&t["organizer"], "emailAddress")
                    .or_else(|| str_of(&t["organizer"]["emailAddress"], "name"))
                    .unwrap_or_default(),
                start_ms,
                end_ms: ms_of(t, "end"),
                resources: e["resources"]
                    .as_array()
                    .map(|a| a.iter().filter_map(parse_resource).collect())
                    .unwrap_or_default(),
            };
            m.has_content().then_some(m)
        })
        .collect();
    out.sort_by_key(|m| std::cmp::Reverse(m.start_ms));
    out
}

/// A guess at the MCPS host for a skypetoken answer without `regionGtms.mcpService` (which
/// [`Client::mcp_service`] prefers): the geography the other `regionGtms` hosts name (`geo`,
/// see `auth::geo_of`), else the middle tier's partition, on the middle tier's host:
/// `emea` gives `https://teams.microsoft.com/api/mcps/eu`. The middle tier's partition need not
/// be where the meetings live (the reference capture pairs an `amer` middle tier with an `eu`
/// meeting service), so it is the last resort, and the names are a guess from the one
/// documented pair (`eu`); UNVERIFIED.
pub fn mcps_base(geo: Option<&str>, middle_tier: &str) -> String {
    let mt = middle_tier.trim_end_matches('/');
    let (host, region) = mt.split_once("/api/mt/").unwrap_or((mt, ""));
    let region = region.strip_prefix("part/").unwrap_or(region);
    let part = geo.unwrap_or_else(|| region.split(['-', '/']).next().unwrap_or_default());
    let geo = match part {
        "emea" => "eu",
        "amer" | "noam" => "us",
        "apac" => "ap",
        other if !other.is_empty() => other,
        _ => "eu",
    };
    format!("{host}/api/mcps/{geo}")
}

/// The list request for meetings that ended between `from_ms` and `to_ms`.
pub fn contents_url(base: &str, from_ms: i64, to_ms: i64, top: u32) -> String {
    format!(
        "{base}/user/meetings/contents?top={top}&startDateTime={}&endDateTime={}\
         &includeTypes=Recording,TranscriptV2",
        iso_utc(from_ms),
        iso_utc(to_ms)
    )
}

/// A file of the OneDrive `Recordings` folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingFile {
    pub id: String,
    pub drive_id: String,
    pub name: String,
    pub web_url: String,
    pub modified_ms: i64,
}

/// `20260105_100000` at the start of `s` as UTC milliseconds.
fn stamp_ms(s: &str) -> Option<i64> {
    let b = s.get(..15)?;
    if b.as_bytes()[8] != b'_' {
        return None;
    }
    let (d, t) = (&b[..8], &b[9..]);
    parse_iso_ms(&format!(
        "{}-{}-{}T{}:{}:{}Z",
        &d[..4],
        &d[4..6],
        &d[6..],
        &t[..2],
        &t[2..4],
        &t[4..]
    ))
}

/// Groups the files of the `Recordings` folder into meetings: Teams names a recording
/// `<subject>-<yyyymmdd_hhmmss>UTC-Meeting Recording.mp4` and a transcript
/// `…-Meeting Transcript.vtt` (or `.docx`). Other files are ignored. Newest first.
pub fn meetings_from_files(files: &[RecordingFile]) -> Vec<RecapMeeting> {
    let mut out: Vec<RecapMeeting> = Vec::new();
    for f in files {
        let cut = f.name.len().saturating_sub(4);
        let kind = match f.name.get(cut..) {
            Some(e) if e.eq_ignore_ascii_case(".mp4") => ResourceKind::Recording,
            Some(e) if e.eq_ignore_ascii_case(".vtt") => ResourceKind::Transcript,
            _ => continue,
        };
        let stem = &f.name[..cut];
        // Drop `-Meeting Recording` / `-Meeting Transcript`.
        let stem = stem
            .rfind("-Meeting ")
            .map_or(stem, |i| &stem[..i])
            .to_owned();
        let (subject, start) = match stem.rsplit_once('-') {
            Some((subject, stamp)) if stamp_ms(stamp).is_some() => {
                (subject.to_owned(), stamp_ms(stamp))
            }
            _ => (stem.clone(), None),
        };
        let start_ms = start.or(Some(f.modified_ms));
        let key = format!("{subject}|{}", start.unwrap_or(f.modified_ms));
        let res = RecapResource {
            kind,
            name: f.name.clone(),
            web_url: Some(f.web_url.clone()).filter(|u| u.starts_with("https://")),
            drive_id: Some(f.drive_id.clone()).filter(|d| !d.is_empty()),
            item_id: Some(f.id.clone()),
            transcript_id: None,
        };
        match out.iter_mut().find(|m| m.key == key) {
            Some(m) => m.resources.push(res),
            None => out.push(RecapMeeting {
                key,
                thread_id: String::new(),
                subject,
                organizer: String::new(),
                start_ms,
                end_ms: None,
                resources: vec![res],
            }),
        }
    }
    out.sort_by_key(|m| std::cmp::Reverse(m.start_ms));
    out
}

/// One line of a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: i64,
    pub speaker: String,
    pub text: String,
}

fn cue_time(s: &str) -> Option<i64> {
    // `hh:mm:ss.mmm` or `mm:ss.mmm`.
    let (hms, frac) = s.trim().split_once('.')?;
    let parts: Vec<i64> = hms.split(':').filter_map(|p| p.parse().ok()).collect();
    let secs = match parts[..] {
        [h, m, s] => h * 3600 + m * 60 + s,
        [m, s] => m * 60 + s,
        _ => return None,
    };
    let ms: String = frac.chars().take(3).collect();
    Some(secs * 1000 + format!("{ms:0<3}").parse::<i64>().ok()?)
}

/// Reads WebVTT: each cue's start, its speaker (`<v Name>` voice tag) and its text.
pub fn parse_vtt(vtt: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = vtt.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((from, _)) = line.split_once("-->") else {
            continue;
        };
        let Some(start_ms) = cue_time(from) else {
            continue;
        };
        let mut body = String::new();
        while let Some(l) = lines.peek() {
            if l.trim().is_empty() {
                break;
            }
            body.push_str(l.trim());
            body.push(' ');
            lines.next();
        }
        let (speaker, text) = match body.strip_prefix("<v ").and_then(|b| b.split_once('>')) {
            Some((name, rest)) => (name.trim().to_owned(), rest.to_owned()),
            None => (String::new(), body.clone()),
        };
        let text = strip_tags(&text);
        if !text.is_empty() {
            cues.push(Cue {
                start_ms,
                speaker,
                text,
            });
        }
    }
    cues
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The transcript as lines: `[0:01:05] Ada: text` (the speaker is left out when unknown).
pub fn transcript_text(cues: &[Cue]) -> String {
    cues.iter()
        .map(|c| {
            let s = c.start_ms / 1000;
            let at = format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60);
            if c.speaker.is_empty() {
                format!("[{at}] {}", c.text)
            } else {
                format!("[{at}] {}: {}", c.speaker, c.text)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `https://<tenant>.sharepoint.com` of a SharePoint web URL.
pub fn sharepoint_origin(web_url: &str) -> Option<String> {
    let u = url::Url::parse(web_url).ok()?;
    let host = u.host_str()?;
    (u.scheme() == "https" && host.ends_with(".sharepoint.com")).then(|| format!("https://{host}"))
}

/// `GET <origin>/_api/v2.1/drives/<d>/items/<i>/media/transcripts`, which lists a recording's
/// transcripts (named by plans/meeting-recaps.md).
pub fn transcripts_url(origin: &str, drive_id: &str, item_id: &str) -> String {
    format!("{origin}/_api/v2.1/drives/{drive_id}/items/{item_id}/media/transcripts")
}

/// The ids of the transcripts a [`transcripts_url`] answer lists.
pub fn parse_transcript_ids(v: &Value) -> Vec<String> {
    values(v).iter().filter_map(|t| str_of(t, "id")).collect()
}

/// The text of one transcript as WebVTT. UNVERIFIED path: `…/transcripts/<id>/streamContent`.
pub fn transcript_content_url(origin: &str, drive_id: &str, item_id: &str, id: &str) -> String {
    format!(
        "{}/{id}/streamContent?format=vtt",
        transcripts_url(origin, drive_id, item_id)
    )
}

/// The id of the newest transcript a [`transcripts_url`] answer lists. One marked
/// `isVisible: false` (a transcript the organizer deleted) and one without an id are left out.
pub fn newest_transcript_id(v: &Value) -> Option<String> {
    values(v)
        .iter()
        .filter(|t| t["isVisible"].as_bool() != Some(false))
        .filter_map(|t| Some((str_of(t, "id")?, str_of(t, "createdDateTime"))))
        .max_by(|a, b| a.1.cmp(&b.1))
        .map(|(id, _)| id)
}

/// `GET <origin>/_api/v2.1/shares/u!<base64url>/driveItem?$select=id,parentReference`: the drive
/// item behind a recording's link, when the chat message named no drive and item id.
pub fn share_item_url(origin: &str, web_url: &str) -> String {
    format!(
        "{origin}/_api/v2.1/shares/{}/driveItem?$select=id,parentReference",
        crate::images::graph_share_id(web_url)
    )
}

/// The drive id and item id of a [`share_item_url`] answer.
pub fn drive_item_of(v: &Value) -> Option<(String, String)> {
    let drive = str_of(&v["parentReference"], "driveId").filter(|d| !d.is_empty())?;
    let item = str_of(v, "id").filter(|i| !i.is_empty())?;
    Some((drive, item))
}

/// The text of one transcript as JSON (`entries` with speaker names and offsets), the format
/// the Teams web client reads.
pub fn transcript_json_url(origin: &str, drive_id: &str, item_id: &str, id: &str) -> String {
    format!(
        "{}/{id}/streamContent?format=json",
        transcripts_url(origin, drive_id, item_id)
    )
}

/// `hh:mm:ss.fffffff` (or without the fraction) as milliseconds.
fn offset_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.contains('.') {
        cue_time(s)
    } else {
        cue_time(&format!("{s}.0"))
    }
}

/// The lines of a transcript as `streamContent` returns it: JSON whose `entries` each have a
/// `speakerDisplayName`, a `startOffset` (`00:01:09.2500000`) and a `text`; or WebVTT (with a
/// byte order mark or not). Entries without text are left out, and the entries one speaker says
/// in a row become one line that starts with the first of them.
pub fn parse_transcript_content(body: &str) -> Vec<Cue> {
    let body = body.trim_start_matches('\u{feff}');
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return parse_vtt(body);
    };
    let mut cues: Vec<Cue> = Vec::new();
    for e in v["entries"].as_array().into_iter().flatten() {
        let text = e["text"]
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            continue;
        }
        let speaker = str_of(e, "speakerDisplayName")
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        match cues.last_mut() {
            Some(last) if last.speaker == speaker => {
                last.text.push(' ');
                last.text.push_str(&text);
            }
            _ => cues.push(Cue {
                start_ms: e["startOffset"]
                    .as_str()
                    .and_then(offset_ms)
                    .unwrap_or_default(),
                speaker,
                text,
            }),
        }
    }
    cues
}

/// The meeting-notes tab of a meeting chat's tabs (named "Notes"): where to open it.
pub fn notes_link(tabs: &[ChannelTab]) -> Option<String> {
    tabs.iter()
        .find(|t| t.name.eq_ignore_ascii_case("notes") && t.open_url.starts_with("https://"))
        .map(|t| t.open_url.clone())
}

/// The chat message type of a finished (or started) meeting recording.
pub const RECORDING_MESSAGE: &str = "RichText/Media_CallRecording";
/// The chat message type that announces a meeting transcript.
pub const TRANSCRIPT_MESSAGE: &str = "RichText/Media_CallTranscript";

/// A recording a meeting chat announces (`RichText/Media_CallRecording`). The recording lives in
/// the OneDrive of whoever recorded it (usually the organizer), which is why the user's own
/// `Recordings` folder often has none. The content is XML, as the chat service sends it:
///
/// ```text
/// <URIObject type="Video.2/CallRecording.1"><RecordingStatus status="Success" code="200"/>
///   <a href="https://…sharepoint.com/:v:/…">…</a><OriginalName v="<name>.mp4"/>
///   <RecordingContent contentTypes="Recording+Transcript" duration="0:30:32.00">
///     <item type="onedriveForBusinessVideo" uri="https://…" driveId="…" driveItemId="…"/>
///   </RecordingContent><Identifiers><Id type="callId" value="…"/></Identifiers></URIObject>
/// ```
///
/// The shape comes from the reference clients (rusty-teams `graph_events.rs`, which maps it to
/// Graph's `callRecordingEventMessageDetail`); only a `Success` status is a finished recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRecording {
    pub name: String,
    /// The SharePoint or Stream page of the recording (https only).
    pub web_url: Option<String>,
    pub drive_id: Option<String>,
    pub item_id: Option<String>,
    pub duration_ms: Option<i64>,
    /// The recording says a transcript was made with it (`contentTypes` names one).
    pub with_transcript: bool,
    pub call_id: Option<String>,
}

/// Each `<element …>` start tag of `content`, without its `<` and `>`.
pub(crate) fn start_tags<'a>(content: &'a str, element: &str) -> Vec<&'a str> {
    let open = format!("<{element} ");
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(i) = rest.find(&open) {
        let tag = &rest[i + 1..];
        let end = tag.find('>').unwrap_or(tag.len());
        out.push(&tag[..end]);
        rest = &tag[end..];
    }
    out
}

/// The value of `name="…"` in a start tag, entities decoded.
pub(crate) fn tag_attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let at = from + i;
        let before = tag[..at].chars().last();
        if before.is_some_and(char::is_whitespace)
            && let Some(v) = tag[at + name.len()..].strip_prefix("=\"")
        {
            return v.find('"').map(|end| unescape_xml(&v[..end]));
        }
        from = at + name.len();
    }
    None
}

pub(crate) fn first_attr(content: &str, element: &str, name: &str) -> Option<String> {
    start_tags(content, element)
        .into_iter()
        .find_map(|t| tag_attr(t, name))
}

pub(crate) fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// `0:30:32.00` (or ISO `PT30M32S`) as milliseconds.
pub(crate) fn recording_length_ms(s: &str) -> Option<i64> {
    if let Some(iso) = s.strip_prefix("PT") {
        let (mut total, mut num) = (0.0, String::new());
        for c in iso.chars() {
            let unit = match c {
                'H' => 3_600_000.0,
                'M' => 60_000.0,
                'S' => 1_000.0,
                _ => {
                    num.push(c);
                    continue;
                }
            };
            total += num.parse::<f64>().ok()? * unit;
            num.clear();
        }
        return num.is_empty().then_some(total as i64);
    }
    let parts: Vec<f64> = s
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let secs = match parts[..] {
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        [m, s] => m * 60.0 + s,
        _ => return None,
    };
    Some((secs * 1000.0) as i64)
}

/// A call id named by `<Id type="callId" value="…"/>`.
pub(crate) fn call_id_of(content: &str) -> Option<String> {
    start_tags(content, "Id")
        .into_iter()
        .find(|t| tag_attr(t, "type").as_deref() == Some("callId"))
        .and_then(|t| tag_attr(t, "value"))
        .filter(|v| !v.is_empty())
}

/// The finished recording a chat message announces; `None` for other messages and for a
/// recording that started, is still being processed or failed.
pub fn parse_recording_message(message_type: &str, content: &str) -> Option<ChatRecording> {
    if message_type != RECORDING_MESSAGE {
        return None;
    }
    let status = first_attr(content, "RecordingStatus", "status")?;
    if !status.eq_ignore_ascii_case("success") {
        return None;
    }
    let https = |u: String| u.starts_with("https://").then_some(u);
    // The OneDrive item of the recording, else any item with a web address.
    let items = start_tags(content, "item");
    let item = items
        .iter()
        .find(|t| tag_attr(t, "type").as_deref() == Some("onedriveForBusinessVideo"))
        .or_else(|| {
            items
                .iter()
                .find(|t| tag_attr(t, "uri").is_some_and(|u| u.starts_with("https://")))
        });
    let web_url = item
        .and_then(|t| tag_attr(t, "uri"))
        .and_then(https)
        .or_else(|| first_attr(content, "a", "href").and_then(https));
    let content_types = first_attr(content, "RecordingContent", "contentTypes").unwrap_or_default();
    Some(ChatRecording {
        name: first_attr(content, "OriginalName", "v").unwrap_or_default(),
        web_url,
        drive_id: item
            .and_then(|t| tag_attr(t, "driveId"))
            .filter(|s| !s.is_empty()),
        item_id: item
            .and_then(|t| tag_attr(t, "driveItemId"))
            .filter(|s| !s.is_empty()),
        duration_ms: first_attr(content, "RecordingContent", "duration")
            .as_deref()
            .and_then(recording_length_ms),
        with_transcript: content_types.to_ascii_lowercase().contains("transcript"),
        call_id: call_id_of(content),
    })
}

/// The call whose transcript a `RichText/Media_CallTranscript` message announces: `Some("")`
/// when the message names no call. Its content is JSON with escaped quotes
/// (`{\"callId\":\"…\",\"isExportedToOdsp\":true}`, mautrix `transcripts.go`) or the XML
/// `<Id type="callId">` of a recording message. `None` for other messages.
pub fn parse_transcript_message(message_type: &str, content: &str) -> Option<String> {
    if message_type != TRANSCRIPT_MESSAGE {
        return None;
    }
    let json: Option<Value> = serde_json::from_str(&content.replace("\\\"", "\"")).ok();
    let id = json
        .as_ref()
        .and_then(|v| str_of(v, "callId"))
        .or_else(|| call_id_of(content))
        .unwrap_or_default();
    Some(id)
}

/// Whether the user can play a recording, from Graph's answer for its drive item. IronTeams asks
/// before it opens the player window, so a recording the user cannot watch gets a plain line
/// instead of an error page. The statuses are Graph's documented ones; which one a recording
/// that expired or is still processing gets is UNVERIFIED without a live capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordingAccess {
    /// The item is there and the user can read it.
    Ready,
    /// The user was not invited or the recording was not shared with them (403).
    NoAccess,
    /// Expired (Teams recordings expire) or deleted: 404, 410, or a `deleted` item.
    Gone,
    /// Still uploading or being processed: 423, or an empty file.
    Processing,
    /// Graph could not say (another answer): the player opens the page anyway.
    Unknown,
}

/// What [`recording_item_url`] asks Graph for.
const RECORDING_SELECT: &str = "$select=id,size,deleted";

/// The Graph URL of a recording's drive item: `/drives/{driveId}/items/{itemId}` when the chat
/// message named both (the `onedriveForBusinessVideo` item), else `/shares/u!…/driveItem` for its
/// https link. `None` when there is neither.
pub fn recording_item_url(
    drive_id: Option<&str>,
    item_id: Option<&str>,
    web_url: Option<&str>,
) -> Option<String> {
    fn given(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|s| !s.is_empty())
    }
    match (given(drive_id), given(item_id)) {
        (Some(d), Some(i)) => Some(graph_url(&["drives", d, "items", i], RECORDING_SELECT)),
        _ => given(web_url)
            .filter(|u| u.starts_with("https://"))
            .map(|u| {
                format!(
                    "{}?{RECORDING_SELECT}",
                    crate::images::graph_share_item_url(u)
                )
            }),
    }
}

/// Reads Graph's answer for a recording's drive item (see [`RecordingAccess`]).
pub fn recording_access(status: u16, body: &str) -> RecordingAccess {
    match status {
        200..=299 => {
            let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            if !v["deleted"].is_null() {
                RecordingAccess::Gone
            } else if v["size"].as_i64() == Some(0) {
                RecordingAccess::Processing
            } else {
                RecordingAccess::Ready
            }
        }
        403 => RecordingAccess::NoAccess,
        404 | 410 => RecordingAccess::Gone,
        423 => RecordingAccess::Processing,
        _ => RecordingAccess::Unknown,
    }
}

impl Client {
    /// Meetings that ended in the last `days` days and have a recording or transcript (MCPS,
    /// UNVERIFIED audience: the bridge's, see [`Audience::MeetingContent`]). The host is
    /// [`Client::mcp_service`].
    pub async fn recap_meetings(&self, days: i64) -> Result<Vec<RecapMeeting>> {
        let now = crate::time::now_ms();
        let base = self.mcp_service().await;
        let url = contents_url(&base, now - days * 86_400_000, now, 50);
        let v = self
            .json_as(
                Endpoint::RecapListMeetings,
                &Audience::MeetingContent,
                Method::GET,
                &url,
                None,
            )
            .await?;
        Ok(parse_meetings(&v))
    }

    /// A transcript of a recording as WebVTT, from SharePoint (see [`transcripts_url`]).
    pub async fn sharepoint_transcript(
        &self,
        web_url: &str,
        drive_id: &str,
        item_id: &str,
    ) -> Result<String> {
        let origin = sharepoint_origin(web_url)
            .ok_or_else(|| Error::Protocol("the recording is not on SharePoint".into()))?;
        let host = origin.trim_start_matches("https://").to_owned();
        let aud = Audience::SharePoint(host);
        let list = self
            .json_as(
                Endpoint::RecapListTranscripts,
                &aud,
                Method::GET,
                &transcripts_url(&origin, drive_id, item_id),
                None,
            )
            .await?;
        let id = parse_transcript_ids(&list)
            .into_iter()
            .next()
            .ok_or_else(|| Error::Protocol("this recording has no transcript".into()))?;
        let url = transcript_content_url(&origin, drive_id, item_id, &id);
        let (status, text) = self.request_as(&aud, Method::GET, &url, None, &[]).await?;
        if !(200..300).contains(&status) {
            return Err(Error::status("transcript", status, &text));
        }
        Ok(text)
    }

    /// The transcript of a finished meeting recording a chat announced, with speaker names and
    /// offsets from the start of the recording. `Ok(None)` when the recording has no transcript.
    ///
    /// All on the recording's own SharePoint host, with a token for that host (the same requests
    /// rusty-teams checked against a live recording, from the Teams web client's token):
    /// 1. the drive item: the ids the chat message names, else
    ///    `GET <origin>/_api/v2.1/shares/u!<link>/driveItem` ([`share_item_url`]);
    /// 2. `GET …/drives/<d>/items/<i>/media/transcripts` ([`transcripts_url`]), the newest visible
    ///    one; a 404 there is no transcript;
    /// 3. `GET …/transcripts/<id>/streamContent?format=json` ([`transcript_json_url`]), read by
    ///    [`parse_transcript_content`].
    ///
    /// Only statuses and counts are logged, never an id or a word of the transcript.
    pub async fn recording_transcript(&self, rec: &ChatRecording) -> Result<Option<Vec<Cue>>> {
        let web_url = rec.web_url.as_deref().unwrap_or_default();
        let origin = sharepoint_origin(web_url)
            .ok_or_else(|| Error::Protocol("the recording is not on SharePoint".into()))?;
        let aud = Audience::SharePoint(origin.trim_start_matches("https://").to_owned());
        let named = rec.drive_id.clone().zip(rec.item_id.clone());
        let (drive, item) = match named {
            Some(ids) => ids,
            None => {
                let url = share_item_url(&origin, web_url);
                let (status, text) = self.request_as(&aud, Method::GET, &url, None, &[]).await?;
                tracing::info!(status, "recaps: recording drive item");
                if !(200..300).contains(&status) {
                    return Err(Error::status("recording item", status, &text));
                }
                let v: Value = serde_json::from_str(&text)?;
                drive_item_of(&v)
                    .ok_or_else(|| Error::Protocol("the recording item has no drive id".into()))?
            }
        };
        let list = self
            .json_as(
                Endpoint::RecapListTranscripts,
                &aud,
                Method::GET,
                &transcripts_url(&origin, &drive, &item),
                None,
            )
            .await;
        let list = match list {
            Ok(v) => v,
            Err(Error::Status { status: 404, .. }) => {
                tracing::info!(status = 404, "recaps: recording transcripts");
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let Some(id) = newest_transcript_id(&list) else {
            tracing::info!(
                listed = values(&list).len(),
                "recaps: no visible transcript"
            );
            return Ok(None);
        };
        let url = transcript_json_url(&origin, &drive, &item, &id);
        let (status, text) = self.request_as(&aud, Method::GET, &url, None, &[]).await?;
        if !(200..300).contains(&status) {
            tracing::info!(status, "recaps: transcript content");
            return Err(Error::status("transcript", status, &text));
        }
        let cues = parse_transcript_content(&text);
        tracing::info!(status, lines = cues.len(), "recaps: transcript content");
        Ok(Some(cues))
    }

    /// The text of a file in a drive (a `.vtt` transcript in the `Recordings` folder).
    pub async fn drive_file_text(&self, drive_id: &str, item_id: &str) -> Result<String> {
        let url = graph_url(&["drives", drive_id, "items", item_id, "content"], "");
        let (status, text) = self
            .request_as(&Audience::Graph, Method::GET, &url, None, &[])
            .await?;
        if !(200..300).contains(&status) {
            return Err(Error::status("transcript file", status, &text));
        }
        Ok(text)
    }

    /// Whether the user can play a recording (Graph, see [`recording_item_url`]). A recording
    /// with neither a drive item nor a link is [`RecordingAccess::Unknown`].
    pub async fn recording_access(
        &self,
        drive_id: Option<&str>,
        item_id: Option<&str>,
        web_url: Option<&str>,
    ) -> Result<RecordingAccess> {
        let Some(url) = recording_item_url(drive_id, item_id, web_url) else {
            return Ok(RecordingAccess::Unknown);
        };
        let (status, text) = self
            .request_as(&Audience::Graph, Method::GET, &url, None, &[])
            .await?;
        Ok(recording_access(status, &text))
    }

    /// The tabs of a meeting chat (`GET /chats/{id}/tabs?$expand=teamsApp`).
    pub async fn chat_tabs(&self, chat_id: &str) -> Result<Vec<ChannelTab>> {
        let url = graph_url(&["chats", chat_id, "tabs"], "$expand=teamsApp");
        let v = self
            .json_as(
                Endpoint::Graph("meeting tabs"),
                &Audience::Graph,
                Method::GET,
                &url,
                None,
            )
            .await?;
        Ok(parse_tabs(&v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer() -> Value {
        json!({"value": [
            {"threadInfo": {"threadId": "19:meeting_old@thread.v2", "iCalUid": "uid-1",
                "subject": "Weekly sync", "start": "2026-11-10T10:00:00.0000000Z",
                "end": "2026-11-10T10:30:00Z",
                "organizer": {"emailAddress": "ada@example.invalid"}},
             "resources": [
                {"type": "Recording", "metadata": {"driveId": "b!d", "driveItemId": "01A",
                    "webUrl": "https://contoso-my.sharepoint.com/x/rec.mp4"}},
                {"type": "TranscriptV2", "metadata": {"transcriptId": "tr1", "driveId": "b!d",
                    "driveItemId": "01A"}},
                {"type": "AISummary", "metadata": {}},
                {"type": "Whatever"}]},
            {"threadInfo": {"threadId": "19:meeting_new@thread.v2", "subject": "Retro",
                "start": "2026-11-12T09:00:00Z"},
             "resources": [{"type": "TranscriptV2", "metadata": {"webUrl": "http://insecure.invalid/t"}}]},
            {"threadInfo": {"subject": "Nothing recorded"}, "resources": null},
            {"threadInfo": {"subject": "Only AI"}, "resources": [{"type": "AISummary"}]}
        ]})
    }

    #[test]
    fn meetings_with_a_recording_or_transcript_come_newest_first() {
        let m = parse_meetings(&answer());
        let subjects: Vec<&str> = m.iter().map(|m| m.subject.as_str()).collect();
        assert_eq!(subjects, ["Retro", "Weekly sync"]);
        let sync = &m[1];
        assert_eq!(sync.thread_id, "19:meeting_old@thread.v2");
        assert_eq!(sync.key, "19:meeting_old@thread.v2|uid-1");
        assert_eq!(sync.organizer, "ada@example.invalid");
        assert_eq!(sync.start_ms, Some(1_794_304_800_000));
        assert_eq!(sync.resources.len(), 3, "the unknown type is dropped");
        let rec = sync.first(ResourceKind::Recording).unwrap();
        assert_eq!(rec.drive_id.as_deref(), Some("b!d"));
        assert_eq!(rec.item_id.as_deref(), Some("01A"));
        assert!(sync.first(ResourceKind::AiSummary).is_some());
        assert_eq!(
            sync.first(ResourceKind::Transcript)
                .unwrap()
                .transcript_id
                .as_deref(),
            Some("tr1")
        );
        // A link that is not https is never kept.
        assert_eq!(m[0].first(ResourceKind::Transcript).unwrap().web_url, None);
    }

    #[test]
    fn the_mcps_host_follows_the_middle_tier_region() {
        assert_eq!(
            mcps_base(None, "https://teams.microsoft.com/api/mt/emea-02/"),
            "https://teams.microsoft.com/api/mcps/eu"
        );
        assert_eq!(
            mcps_base(None, "https://teams.microsoft.com/api/mt/amer"),
            "https://teams.microsoft.com/api/mcps/us"
        );
        // The partition form of the middle tier.
        assert_eq!(
            mcps_base(None, "https://teams.microsoft.com/api/mt/part/emea-03"),
            "https://teams.microsoft.com/api/mcps/eu"
        );
        // The geography of the other hosts wins over the middle tier's partition: an EMEA
        // tenant with an `amer-03` middle tier (the live 401 went to `/mcps/us/`).
        assert_eq!(
            mcps_base(
                Some("emea"),
                "https://teams.microsoft.com/api/mt/part/amer-03"
            ),
            "https://teams.microsoft.com/api/mcps/eu"
        );
        assert_eq!(
            contents_url("https://h/api/mcps/eu", 0, 86_400_000, 20),
            "https://h/api/mcps/eu/user/meetings/contents?top=20&startDateTime=1970-01-01T00:00:00Z\
             &endDateTime=1970-01-02T00:00:00Z&includeTypes=Recording,TranscriptV2"
        );
    }

    fn file(name: &str, id: &str) -> RecordingFile {
        RecordingFile {
            id: id.into(),
            drive_id: "b!me".into(),
            name: name.into(),
            web_url: format!("https://contoso-my.sharepoint.com/{id}"),
            modified_ms: 5,
        }
    }

    #[test]
    fn recordings_folder_files_group_into_meetings() {
        let m = meetings_from_files(&[
            file("Weekly sync-20260105_100000UTC-Meeting Recording.mp4", "r1"),
            file(
                "Weekly sync-20260105_100000UTC-Meeting Transcript.vtt",
                "t1",
            ),
            file("Retro-20260112_090000UTC-Meeting Recording.mp4", "r2"),
            file("Notes.docx", "n"),
            file("Standalone.mp4", "r3"),
        ]);
        let got: Vec<(&str, usize, Option<i64>)> = m
            .iter()
            .map(|m| (m.subject.as_str(), m.resources.len(), m.start_ms))
            .collect();
        assert_eq!(
            got,
            [
                ("Retro", 1, Some(1_768_208_400_000)),
                ("Weekly sync", 2, Some(1_767_607_200_000)),
                ("Standalone", 1, Some(5)),
            ]
        );
        let sync = m.iter().find(|m| m.subject == "Weekly sync").unwrap();
        assert_eq!(
            sync.first(ResourceKind::Transcript)
                .unwrap()
                .item_id
                .as_deref(),
            Some("t1")
        );
        assert!(sync.has_content());
    }

    #[test]
    fn vtt_becomes_speaker_lines() {
        let vtt = "WEBVTT\n\n00:00:01.500 --> 00:00:04.000\n<v Ada Lovelace>Hello &amp; welcome</v>\n\n\
                   00:01:05.000 --> 00:01:08.000\n<v Sam>Two <c>lines</c>\nin a cue</v>\n\n\
                   2\n00:00:09.2 --> 00:00:10.000\nNo speaker here\n";
        let cues = parse_vtt(vtt);
        assert_eq!(cues.len(), 3);
        assert_eq!(cues[0].start_ms, 1_500);
        assert_eq!(cues[0].speaker, "Ada Lovelace");
        assert_eq!(cues[0].text, "Hello & welcome");
        assert_eq!(cues[1].text, "Two lines in a cue");
        assert_eq!(cues[2].speaker, "");
        assert_eq!(cues[2].start_ms, 9_200);
        assert_eq!(
            transcript_text(&cues),
            "[0:00:01] Ada Lovelace: Hello & welcome\n[0:01:05] Sam: Two lines in a cue\n[0:00:09] No speaker here"
        );
        assert!(parse_vtt("not a transcript").is_empty());
    }

    /// A recording message as the chat service sends it (the shape of the rusty-teams fixture).
    fn recording(status: &str, extra: &str) -> String {
        format!(
            r#"<URIObject type="Video.2/CallRecording.1"><RecordingStatus status="{status}" code="200"></RecordingStatus><OriginalName v="Weekly sync-20261110_100000-Meeting Recording.mp4" /><RecordingContent contentTypes="Recording+Transcript" duration="0:30:32.00"><item type="video" uri="" videoContent="CurtainOnly" /><item type="onedriveForBusinessVideo" uri="https://contoso-my.sharepoint.com/personal/x/rec.mp4?a=1&amp;b=2" driveId="b!d" driveItemId="01A" /></RecordingContent>{extra}</URIObject>"#
        )
    }

    #[test]
    fn a_finished_recording_message_names_its_file_link_and_length() {
        let r = parse_recording_message(
            RECORDING_MESSAGE,
            &recording(
                "Success",
                r#"<Identifiers><Id type="callId" value="call-1" /></Identifiers>"#,
            ),
        )
        .unwrap();
        assert_eq!(r.name, "Weekly sync-20261110_100000-Meeting Recording.mp4");
        assert_eq!(
            r.web_url.as_deref(),
            Some("https://contoso-my.sharepoint.com/personal/x/rec.mp4?a=1&b=2")
        );
        assert_eq!(
            (r.drive_id.as_deref(), r.item_id.as_deref()),
            (Some("b!d"), Some("01A"))
        );
        assert_eq!(r.duration_ms, Some(1_832_000));
        assert!(r.with_transcript);
        assert_eq!(r.call_id.as_deref(), Some("call-1"));
        // Started, processing or failed recordings, and other messages, are not parts.
        for status in ["Started", "ChunkFinished", "Failure"] {
            assert_eq!(
                parse_recording_message(RECORDING_MESSAGE, &recording(status, "")),
                None
            );
        }
        assert_eq!(
            parse_recording_message("RichText/Html", &recording("Success", "")),
            None
        );
    }

    #[test]
    fn a_recording_without_a_drive_item_keeps_its_play_link() {
        let content = r#"<URIObject type="Video.2/CallRecording.1"><RecordingStatus status="Success" code="200"></RecordingStatus><a href="https://contoso.sharepoint.com/:v:/rec">Play</a><OriginalName v="Daily.mp4" /><RecordingContent duration="PT13M34.1S"><item type="video" uri="" /></RecordingContent></URIObject>"#;
        let r = parse_recording_message(RECORDING_MESSAGE, content).unwrap();
        assert_eq!(
            r.web_url.as_deref(),
            Some("https://contoso.sharepoint.com/:v:/rec")
        );
        assert_eq!((r.drive_id, r.item_id), (None, None));
        assert_eq!(r.duration_ms, Some(814_100));
        assert!(!r.with_transcript);
        // A link that is not https is never kept.
        let plain = content.replace("https://contoso", "http://contoso");
        assert_eq!(
            parse_recording_message(RECORDING_MESSAGE, &plain)
                .unwrap()
                .web_url,
            None
        );
    }

    #[test]
    fn a_transcript_message_names_its_call() {
        let escaped = r#"{\"scopeId\":\"s\",\"callId\":\"call-1\",\"isExportedToOdsp\":true}"#;
        assert_eq!(
            parse_transcript_message(TRANSCRIPT_MESSAGE, escaped).as_deref(),
            Some("call-1")
        );
        assert_eq!(
            parse_transcript_message(
                TRANSCRIPT_MESSAGE,
                r#"<URIObject><Id type="callId" value="call-2" /></URIObject>"#
            )
            .as_deref(),
            Some("call-2")
        );
        assert_eq!(
            parse_transcript_message(TRANSCRIPT_MESSAGE, "").as_deref(),
            Some("")
        );
        assert_eq!(parse_transcript_message(RECORDING_MESSAGE, escaped), None);
    }

    #[test]
    fn sharepoint_urls_and_the_notes_tab() {
        assert_eq!(
            sharepoint_origin("https://contoso-my.sharepoint.com/personal/x/rec.mp4").as_deref(),
            Some("https://contoso-my.sharepoint.com")
        );
        assert_eq!(sharepoint_origin("https://evil.invalid/x"), None);
        assert_eq!(sharepoint_origin("http://a.sharepoint.com/x"), None);
        assert_eq!(
            transcript_content_url("https://a.sharepoint.com", "b!d", "01A", "tr1"),
            "https://a.sharepoint.com/_api/v2.1/drives/b!d/items/01A/media/transcripts/tr1/streamContent?format=vtt"
        );
        assert_eq!(
            parse_transcript_ids(&json!({"value": [{"id": "a"}, {"name": "x"}]})),
            ["a"]
        );
        let tabs = parse_tabs(&json!({"value": [
            {"displayName": "Whiteboard", "webUrl": "https://example.invalid/w"},
            {"displayName": "Notes", "webUrl": "https://example.invalid/n"}]}));
        assert_eq!(
            notes_link(&tabs).as_deref(),
            Some("https://example.invalid/n")
        );
        assert_eq!(notes_link(&tabs[..1]), None);
    }

    #[test]
    fn a_recording_resolves_to_its_drive_item_or_its_share_link() {
        assert_eq!(
            recording_item_url(
                Some("b!drive1"),
                Some("01ITEM"),
                Some("https://x.invalid/:v:/r")
            )
            .as_deref(),
            Some(
                "https://graph.microsoft.com/v1.0/drives/b!drive1/items/01ITEM?$select=id,size,deleted"
            ),
            "the drive item wins over the link"
        );
        // Without both ids: the Graph shares id of the link (`u!` + base64url, no padding).
        let link = "https://contoso-my.sharepoint.invalid/:v:/g/rec";
        let shared = recording_item_url(Some("b!drive1"), Some(" "), Some(link)).unwrap();
        assert_eq!(
            shared,
            format!(
                "{}?$select=id,size,deleted",
                crate::images::graph_share_item_url(link)
            )
        );
        assert!(shared.starts_with("https://graph.microsoft.com/v1.0/shares/u!"));
        assert_eq!(
            recording_item_url(None, None, Some("http://x.invalid/r")),
            None
        );
        assert_eq!(recording_item_url(None, Some("01ITEM"), None), None);
        assert_eq!(recording_item_url(None, None, None), None);
    }

    #[test]
    fn graphs_answer_says_whether_the_recording_can_play() {
        assert_eq!(
            recording_access(
                200,
                r#"{"id":"01ITEM","size":123,"webUrl":"https://x.invalid/stream.aspx?id=1"}"#
            ),
            RecordingAccess::Ready
        );
        assert_eq!(recording_access(200, "not json"), RecordingAccess::Ready);
        assert_eq!(
            recording_access(200, r#"{"size":5,"deleted":{"state":"softDeleted"}}"#),
            RecordingAccess::Gone
        );
        assert_eq!(
            recording_access(200, r#"{"size":0}"#),
            RecordingAccess::Processing
        );
        assert_eq!(
            recording_access(403, r#"{"error":{"code":"accessDenied"}}"#),
            RecordingAccess::NoAccess
        );
        assert_eq!(recording_access(404, ""), RecordingAccess::Gone);
        assert_eq!(recording_access(410, ""), RecordingAccess::Gone);
        assert_eq!(recording_access(423, ""), RecordingAccess::Processing);
        assert_eq!(recording_access(500, ""), RecordingAccess::Unknown);
        assert_eq!(recording_access(401, ""), RecordingAccess::Unknown);
    }

    #[test]
    fn the_newest_visible_transcript_is_read() {
        let list = json!({"value": [
            {"id": "t-old", "createdDateTime": "2026-12-01T10:31:00Z", "isVisible": true},
            {"id": "t-new", "createdDateTime": "2026-12-01T11:05:00Z"},
            {"id": "t-hidden", "createdDateTime": "2026-12-01T12:00:00Z", "isVisible": false},
            {"createdDateTime": "2026-12-01T13:00:00Z"}
        ]});
        assert_eq!(newest_transcript_id(&list).as_deref(), Some("t-new"));
        assert_eq!(newest_transcript_id(&json!({"value": []})), None);
        assert_eq!(newest_transcript_id(&json!({})), None);
    }

    #[test]
    fn a_recording_link_without_ids_is_looked_up_on_its_own_host() {
        let url = share_item_url(
            "https://contoso-my.sharepoint.com",
            "https://contoso-my.sharepoint.com/personal/a/Documents/Recordings/r.mp4",
        );
        assert!(
            url.starts_with("https://contoso-my.sharepoint.com/_api/v2.1/shares/u!"),
            "{url}"
        );
        assert!(
            url.ends_with("/driveItem?$select=id,parentReference"),
            "{url}"
        );
        assert!(!url.contains("=="), "base64url without padding: {url}");
        assert_eq!(
            drive_item_of(&json!({"id": "01ITEM", "parentReference": {"driveId": "b!drive"}})),
            Some(("b!drive".to_string(), "01ITEM".to_string()))
        );
        assert_eq!(drive_item_of(&json!({"id": "01ITEM"})), None);
        assert_eq!(
            transcript_json_url("https://contoso-my.sharepoint.com", "b!d", "01I", "t1"),
            "https://contoso-my.sharepoint.com/_api/v2.1/drives/b!d/items/01I/media/transcripts/t1/streamContent?format=json"
        );
    }

    #[test]
    fn a_json_transcript_becomes_speaker_lines_with_offsets() {
        // The shape of `streamContent?format=json` (rusty-teams fixture, names invented).
        let body = r#"{"entries": [
            {"speakerDisplayName": "Alex Example", "startOffset": "00:00:01.5000000", "endOffset": "00:00:04.0000000", "text": "Welcome everyone."},
            {"speakerDisplayName": "Alex Example", "startOffset": "00:00:04.2000000", "text": " Let us  start. "},
            {"speakerDisplayName": "Sam Sample", "startOffset": "00:00:07.5000000", "text": "Sounds good."},
            {"speakerDisplayName": "Sam Sample", "startOffset": "00:01:10.0000000", "text": "   "},
            {"startOffset": "01:00:00", "text": "Who is this?"},
            {"speakerDisplayName": "Alex Example", "startOffset": "01:00:03.0000000", "text": "يلا نبدأ"}
        ]}"#;
        let cues = parse_transcript_content(body);
        let lines: Vec<(i64, &str, &str)> = cues
            .iter()
            .map(|c| (c.start_ms, c.speaker.as_str(), c.text.as_str()))
            .collect();
        assert_eq!(
            lines,
            [
                (1_500, "Alex Example", "Welcome everyone. Let us start."),
                (7_500, "Sam Sample", "Sounds good."),
                (3_600_000, "", "Who is this?"),
                (3_603_000, "Alex Example", "يلا نبدأ"),
            ]
        );
        assert_eq!(
            transcript_text(&cues[..2]),
            "[0:00:01] Alex Example: Welcome everyone. Let us start.\n[0:00:07] Sam Sample: Sounds good."
        );
    }

    #[test]
    fn a_vtt_answer_with_a_byte_order_mark_is_read_too() {
        let body =
            "\u{feff}WEBVTT\n\n00:00:02.000 --> 00:00:04.000\n<v Alex Example>Hello there.</v>\n";
        let cues = parse_transcript_content(body);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 2_000);
        assert_eq!(cues[0].speaker, "Alex Example");
        assert_eq!(cues[0].text, "Hello there.");
        assert!(parse_transcript_content("{}").is_empty());
    }
}
