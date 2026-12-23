//! Test support for the gateway and the server: a fake Teams backend that records every fetch,
//! and a harness that wires it to a real state file and access log in a temp directory.

use crate::access_log::AUDIT_FILE;
use crate::audit::Audit;
use crate::gateway::{BResult, Backend, Gateway, MAX_IMAGE_DOWNLOAD, ServiceError, Transcription};
use crate::policy::{Level, Policy, ScopeId};
use crate::server::Server;
use crate::server::drafts::Action;
use crate::state::{PolicyReader, PolicyWriter, file_path};
use async_trait::async_trait;
use calendar::{Event, EventDetail, FindTimes, FoundTimes};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use stt::db::{Status, Stored, StoredSegment};
use teams_proto::activity::{ActivityItem, ActivityKind};
use teams_proto::calllog::{CallDirection, CallOutcome, CallRecord};
use teams_proto::chatsvc::HistoryPage;
use teams_proto::model::{Conversation, ConversationKind, FileRef, Message};
use teams_proto::people::Person;
use teams_proto::presence::Presence;
use teams_proto::recaps::{ChatRecording, Cue};
use teams_proto::search::{MessageHit, MessagePage, SearchFilters};

pub const ALLOWED: &str = "19:allowed@thread.v2";
pub const BLOCKED: &str = "19:blocked@thread.v2";
pub const NOTES: &str = "48:notes";
/// A group chat with no topic, members Me, Sam, an app and Pat ([`PEER_MRI`]).
pub const GROUP_NO_TOPIC: &str = "19:notopic@thread.v2";
/// A channel the tests may allow, and one they always leave blocked.
pub const CHANNEL: &str = "19:chan@thread.tacv2";
pub const CHANNEL_BLOCKED: &str = "19:hidden@thread.tacv2";
/// The root message of a thread in each channel.
pub const ROOT: &str = "1700000000000";
pub const BLOCKED_ROOT: &str = "1700000000001";
pub const CHANNEL_NAME: &str = "General";
/// The team of `CHANNEL`, as Teams' list of teams names it.
pub const TEAM_NAME: &str = "Team";
pub const BLOCKED_CHANNEL_NAME: &str = "SECRET mergers";
pub const BLOCKED_CHANNEL_TEXT: &str = "acquisition of Contoso closes Friday";
pub const BLOCKED_CHANNEL_SENDER: &str = "Eve Insider";
/// Everything the blocked channel holds, its id included.
pub const CHANNEL_SECRETS: [&str; 6] = [
    CHANNEL_BLOCKED,
    "hidden@thread",
    BLOCKED_CHANNEL_NAME,
    BLOCKED_CHANNEL_TEXT,
    BLOCKED_CHANNEL_SENDER,
    "Contoso",
];

/// `<channel>;messageid=<root>`: the id of a thread in a channel.
pub fn thread_of(channel: &str, root: &str) -> String {
    format!("{channel};messageid={root}")
}

/// Meeting chats, and the calendar events whose join link names them.
pub const MEETING_ALLOWED: &str = "19:meeting_allowed@thread.v2";
pub const MEETING_BLOCKED: &str = "19:meeting_blocked@thread.v2";
pub const EV_ALLOWED: &str = "EV-allowed";
pub const EV_BLOCKED: &str = "EV-blocked";
/// A Teams meeting joined by `/meet/<code>`: no chat thread in its link.
pub const EV_MEETCODE: &str = "EV-meetcode";
/// An appointment with no online meeting at all.
pub const EV_PLAIN: &str = "EV-plain";

pub const ALLOWED_TITLE: &str = "Lunch plans";
pub const BLOCKED_TITLE: &str = "SECRET devops";
pub const BLOCKED_TEXT: &str = "password hunter2 for prod";
pub const BLOCKED_SENDER: &str = "Mallory Blocked";
pub const TOTAL: u64 = 98_765;

/// 1:1 chats with no topic, listed only while `Fake::one_on_ones` is on. The last message of
/// `ONE_PEER` and `ONE_GHOST` is the user's own, so their other person's name has to come from
/// Teams' profiles (`PEER_NAME` is known, the ghost is not); the last message of `ONE_SAM` is
/// from `OTHER`, named "Sam Example", so no profile is asked for. `ONE_BLOCKED` is never allowed.
pub const ONE_PEER: &str = "19:oid-1_peer@unq.gbl.spaces";
pub const ONE_SAM: &str = "19:oid-1_other@unq.gbl.spaces";
pub const ONE_GHOST: &str = "19:oid-1_ghost@unq.gbl.spaces";
pub const ONE_BLOCKED: &str = "19:oid-1_hidden@unq.gbl.spaces";
pub const PEER_MRI: &str = "8:orgid:peer";
pub const PEER_NAME: &str = "Pat Peer";

/// Everything a blocked meeting (or one with no chat) holds besides its title and time.
pub const MEETING_SECRETS: [&str; 6] = [
    "dial-in code 99887766",
    "Mallory Attendee",
    "mallory@example.com",
    "99887766",
    "meeting_blocked",
    "meet/9876543210",
];
pub const ALLOWED_AGENDA: &str = "Quarterly planning";
pub const BLOCKED_AGENDA: &str = "SECRET budget review";
pub const MEETCODE_AGENDA: &str = "Standup by link code";
pub const PLAIN_AGENDA: &str = "Dentist";

/// The message with attachments the fake adds to every page while `attachments` is on: its id,
/// and the AMS objects of its images. In order, its images are: 1) an AMS picture that opens
/// (800x600 in the tag, a 1600x800 PNG), 2) a picture on another host, 3) an AMS object over the
/// download cap, 4) an AMS object whose bytes are no picture, 5) a screenshot sent as a file on
/// SharePoint ([`SHOT_NAME`]). It also has two files (a PDF, a picture on a host that is not
/// SharePoint, which stays a file) and five voice
/// messages: 1) with Whisper's transcript (Teams has one too), 2) where Whisper found no speech,
/// 3) with Teams' transcript only, 4) with neither, 5) on a host that is not AMS.
pub const ATTACHMENT_MESSAGE: &str = "6000";
pub const IMG_OK: &str = "0-weu-d1-aaaaaaaa";
pub const IMG_HUGE: &str = "0-weu-d1-bbbbbbbb";
pub const IMG_JUNK: &str = "0-weu-d1-cccccccc";
pub const EXTERNAL_HOST: &str = "evil.example.com";
pub const IMAGE_NAME: &str = "whiteboard.png";
/// The screenshot sent as a file: its name and the marker of its SharePoint address.
pub const SHOT_NAME: &str = "Screenshot_20261209_100203.png";
pub const SHOT_OK: &str = "shot-aaaaaaaa";
/// The size of the picture behind the screenshot.
pub const SHOT_SIZE: (u32, u32) = (640, 360);
pub const VOICE_WHISPER: &str = "0-weu-d2-11111111";
pub const VOICE_SILENT: &str = "0-weu-d2-22222222";
pub const VOICE_TEAMS: &str = "0-weu-d2-33333333";
pub const VOICE_NONE: &str = "0-weu-d2-44444444";
pub const VOICE_ELSEWHERE: &str = "0-weu-d2-55555555";
/// The synthetic text of the fixture transcripts. The second Whisper segment is marked unsure.
pub const WHISPER_SAID: &str = "The build is green.";
pub const WHISPER_UNSURE: &str = "Please check the logs.";
pub const TEAMS_SAID: &str = "Teams heard the meeting moved to Friday.";
/// Teams' text of the message Whisper also transcribed: never returned, Whisper's wins.
pub const TEAMS_LOSES: &str = "Teams text that Whisper replaces.";
/// How `read_chat` lists the attachments of that message.
pub const ATTACHMENTS_LISTED: &str = "files: 1) plan.pdf (pdf) 2) Screenshot_20261209_100203.png (png) = image 5 3) diagram.png (png) 4) notes.txt (txt) 5) spec.docx (docx) 6) logs.zip (zip)  images: 1) 800x600 2) 10x10 3) 4000x3000 4) image 5) Screenshot_20261209_100203.png  voice: 1) 0:23 2) 0:05 3) 0:41 4) 0:12 5) 0:09";
/// The pages of the fixture's plan.pdf, and the text of its notes.txt.
pub const PLAN_PAGES: usize = 6;
pub const NOTES_TEXT: &str = "Deploy at 5.\nRollback plan: revert the tag.";
/// The pixel size of the picture behind image 1.
pub const IMG_OK_SIZE: (u32, u32) = (1600, 800);

fn ams_img(object: &str, size: &str) -> String {
    format!(
        r#"<img src="https://eu-api.asm.skype.com/v1/objects/{object}/views/imgo" itemtype="http://schema.skype.com/AMSImage" {size}>"#
    )
}

fn voice_clip(host: &str, object: &str, length: &str) -> String {
    format!(
        r#"<p><b>🎤 Voice message · {length}</b></p><p><a href="kelma-media:https://{host}/v1/objects/{object}/views/audio">▶ Play</a></p>"#
    )
}

/// A stored Whisper transcript of `object`, synthetic English.
pub fn stored(object: &str, status: Status) -> Stored {
    let seg = |idx: u32, text: &str, low: bool| StoredSegment {
        idx,
        t0_ms: i64::from(idx) * 3_000,
        t1_ms: i64::from(idx) * 3_000 + 2_500,
        text: text.into(),
        p: 0.8,
        no_speech: 0.02,
        low,
    };
    let segments = match status {
        Status::Done => vec![seg(0, WHISPER_SAID, false), seg(1, WHISPER_UNSURE, true)],
        Status::NoSpeech => vec![],
    };
    Stored {
        object_id: object.into(),
        status,
        model: "large-v3-turbo-q8_0".into(),
        helper_version: "1.9.6-1".into(),
        created_ms: 1_000,
        audio_ms: 23_000,
        speech_ms: if status == Status::Done { 20_000 } else { 0 },
        // The highest mean: never below the warning threshold, whatever the D8 run sets.
        mean_p: 1.0,
        wall_ms: 4_000,
        engine: stt::db::ENGINE_WHISPER.into(),
        segments,
    }
}

/// What a meeting transcript says, by default.
pub const MEETING_SAID: &str = "we ship the release on Thursday";

/// The default transcript of every meeting recording: two speakers.
pub fn meeting_cues() -> Vec<Cue> {
    vec![
        Cue {
            start_ms: 5_000,
            speaker: "Alex Example".into(),
            text: MEETING_SAID.into(),
        },
        Cue {
            start_ms: 65_000,
            speaker: "Sam Example".into(),
            text: "sounds good".into(),
        },
    ]
}

/// The SharePoint page of the recording of call `call` (an invented tenant).
pub fn recording_link(call: &str) -> String {
    format!("https://contoso-my.sharepoint.com/personal/organizer/Documents/Recordings/{call}.mp4")
}

/// A `RichText/Media_CallRecording` message of `conv` for call `call` in state `status`
/// (`Initial`, `ChunkFinished`, `Success`, `Failure`), sent at `at`. The shape of a live one, every
/// id and name invented; only `Success` has its link, drive and item.
pub fn recording_message(conv: &str, at: i64, status: &str, call: &str) -> Message {
    let (href, duration, types) = if status == "Success" {
        (recording_link(call), "0:19:02.3", "Recording+Transcript")
    } else {
        (String::new(), "0:00:00", "Recording")
    };
    let mut m = msg(conv, OTHER, "", at);
    m.sender_name = String::new();
    m.message_type = "RichText/Media_CallRecording".into();
    m.content = format!(
        r#"<URIObject format_version="1.1" type="Video.2/CallRecording.1" url_thumbnail="" uri="" version="1.0"><RecordingStatus status="{status}" code="200" shortChunk="False"><amsErrorResult /></RecordingStatus><Title>Weekly sync</Title><a href="{href}">Play</a><OriginalName v="Weekly sync-20261201_100000-Meeting Recording.mp4" /><RecordingInitiatorId value="{OTHER}" isAutoRecording="False" /><Identifiers><Id type="callId" value="{call}" /><Id type="chunkIndex" value="0" /><Id type="AMSDocumentID" value="0-doc-{call}" /></Identifiers><RecordingContent contentTypes="{types}" timestamp="2026-12-01T10:00:00Z" duration="{duration}" canVideoExpire="True"><item type="video" uri="" /><item type="onedriveForBusinessVideo" uri="{href}" driveId="b!drive-{call}" driveItemId="item-{call}" /></RecordingContent></URIObject>"#
    );
    m
}

/// A `RichText/Media_CallTranscript` message of `conv` for call `call`, as Teams sends it when
/// transcription starts (escaped JSON, every id invented).
pub fn transcript_message(conv: &str, at: i64, call: &str) -> Message {
    let mut m = msg(conv, OTHER, "", at);
    m.sender_name = String::new();
    m.message_type = "RichText/Media_CallTranscript".into();
    m.content = format!(
        r#"{{\"scopeId\":\"{call}\",\"storageId\":\"organizer@tenant\",\"callId\":\"{call}\",\"iCalUid\":\"uid-1\",\"meetingOrganizerId\":\"{OTHER}\",\"isDeleted\":false,\"isExportedToOdsp\":true}}"#
    );
    m
}

fn cue(text: &str) -> Cue {
    Cue {
        start_ms: 0,
        speaker: String::new(),
        text: text.into(),
    }
}

fn attachment_message(conv: &str) -> Message {
    let html = [
        "<p>see the pictures</p>".to_string(),
        ams_img(
            IMG_OK,
            &format!(r#"width="800" height="600" title="{IMAGE_NAME}""#),
        ),
        format!(r#"<img src="https://{EXTERNAL_HOST}/tracker.png" width="10" height="10">"#),
        ams_img(IMG_HUGE, r#"width="4000" height="3000""#),
        ams_img(IMG_JUNK, ""),
        voice_clip("us-api.asm.skype.com", VOICE_WHISPER, "0:23"),
        voice_clip("us-api.asm.skype.com", VOICE_SILENT, "0:05"),
        voice_clip("us-api.asm.skype.com", VOICE_TEAMS, "0:41"),
        voice_clip("us-api.asm.skype.com", VOICE_NONE, "0:12"),
        voice_clip(EXTERNAL_HOST, VOICE_ELSEWHERE, "0:09"),
    ]
    .concat();
    let mut m = msg(conv, OTHER, "", 6_000);
    m.content = html;
    m.files = vec![
        FileRef {
            name: "plan.pdf".into(),
            url: "https://contoso.sharepoint.com/sites/x/plan.pdf".into(),
            file_type: "pdf".into(),
        },
        FileRef {
            name: SHOT_NAME.into(),
            url: format!("https://contoso.sharepoint.com/sites/x/{SHOT_OK}.png"),
            file_type: "png".into(),
        },
        FileRef {
            name: "diagram.png".into(),
            url: format!("https://{EXTERNAL_HOST}/diagram.png"),
            file_type: "png".into(),
        },
        FileRef {
            name: "notes.txt".into(),
            url: "https://contoso.sharepoint.com/sites/x/notes.txt".into(),
            file_type: "txt".into(),
        },
        FileRef {
            name: "spec.docx".into(),
            url: "https://contoso.sharepoint.com/sites/x/spec.docx".into(),
            file_type: "docx".into(),
        },
        FileRef {
            name: "logs.zip".into(),
            url: "https://contoso.sharepoint.com/sites/x/logs.zip".into(),
            file_type: "zip".into(),
        },
    ];
    m
}

/// A one-colour PNG of `w` x `h` pixels.
/// A minimal valid PDF (as `preview`'s own tests build it): one page per `(width, height)` in points, each with a black square
/// filling the top-left quarter. The xref offsets are computed, so hayro reads it as is.
pub fn synthetic_pdf(pages: &[(u32, u32)]) -> Vec<u8> {
    let n = pages.len();
    // Objects: 1 catalog, 2 pages, then a page and its content stream per page.
    let mut objects: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        format!(
            "<< /Type /Pages /Count {n} /Kids [{}] >>",
            (0..n)
                .map(|i| format!("{} 0 R", 3 + 2 * i))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ];
    for (i, (w, h)) in pages.iter().enumerate() {
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R >>",
            4 + 2 * i
        ));
        let content = format!("0 0 0 rg 0 {} {} {} re f", h / 2, w / 2, h / 2);
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

pub fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        w,
        h,
        image::Rgb([30, 120, 200]),
    ));
    let mut out = Vec::new();
    img.write_to(std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

pub const ME: &str = "8:orgid:oid-1";
pub const OTHER: &str = "8:orgid:other";

pub type Hook = Box<dyn FnOnce() + Send>;

/// A fake Teams. Every fetch is recorded as one string; a call that is never made leaves nothing.
#[derive(Default)]
pub struct Fake {
    calls: Mutex<Vec<String>>,
    /// Run once, inside the next `messages` fetch, before it answers (a setting changing while
    /// the request is in flight).
    pub during_messages: Mutex<Option<Hook>>,
    /// Whether global search says more pages exist.
    pub search_more: std::sync::atomic::AtomicBool,
    /// Leave the blocked chat out of the account's list (an account with nothing blocked).
    pub no_blocked_chat: std::sync::atomic::AtomicBool,
    /// Add the message with attachments ([`ATTACHMENT_MESSAGE`]) to every page of messages.
    pub attachments: std::sync::atomic::AtomicBool,
    /// Run once, inside the next image download, before it answers.
    pub during_image: Mutex<Option<Hook>>,
    /// Run once, inside the next read of a stored transcript, before it answers.
    pub during_transcript: Mutex<Option<Hook>>,
    /// What Teams answers to every request for its transcript, instead of the fixtures.
    pub teams_transcript_error: Mutex<Option<ServiceError>>,
    /// Run once, inside the next `transcribe_voice` job, before it answers.
    pub during_transcribe: Mutex<Option<Hook>>,
    /// What the next `transcribe_voice` job answers; by default a Whisper transcript of the
    /// object made now (`stored(object, Done)`). Taken by one job.
    pub transcription: Mutex<Option<Transcription>>,
    /// The message with attachments comes back deleted.
    pub attachment_deleted: std::sync::atomic::AtomicBool,
    /// Add the 1:1 chats with no topic (`ONE_*`) to the list, a mention and a search hit each.
    pub one_on_ones: std::sync::atomic::AtomicBool,
    /// Teams' profile lookup fails.
    pub names_fail: std::sync::atomic::AtomicBool,
    /// When set, every page of messages is these (a watch's polls), whatever the conversation.
    pub page: Mutex<Option<Vec<Message>>>,
    /// When set, the account's conversation list is these, instead of the fixtures.
    pub chats: Mutex<Option<Vec<Conversation>>>,
    /// The user's scheduled messages, in every conversation.
    pub scheduled: Mutex<Vec<teams_proto::scheduled::ScheduledMessage>>,
    /// The user's call log, as the backend hands it over (newest first is not required).
    pub call_log: Mutex<Vec<CallRecord>>,
    /// When set, every page of messages fails with this.
    pub messages_error: Mutex<Option<ServiceError>>,
    /// When set, every send fails with this (after it was recorded).
    pub execute_error: Mutex<Option<ServiceError>>,
    /// Run once, inside the next send, before it answers.
    pub during_execute: Mutex<Option<Hook>>,
    /// The bytes of every `.mp4` or `.mov` file on SharePoint (one whose name holds `huge` is over
    /// the cap); none: Teams does not have it.
    pub video: Mutex<Option<Vec<u8>>>,
    /// A transcript is stored for every video's sound.
    pub sound_stored: std::sync::atomic::AtomicBool,
    /// What every meeting recording's transcript request answers; by default [`meeting_cues`].
    pub meeting_transcript: Mutex<Option<BResult<Option<Vec<Cue>>>>>,
    /// Run once, inside the next meeting transcript request, before it answers.
    pub during_meeting_transcript: Mutex<Option<Hook>>,
    /// The user's own presence as the service shows it: `(availability, activity)`. None: the
    /// service knows nothing of the user.
    pub my_presence: Mutex<Option<(String, String)>>,
}

impl Fake {
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn fetched(&self, needle: &str) -> bool {
        self.calls().iter().any(|c| c.contains(needle))
    }

    fn note(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
}

/// One entry of the call log: an answered call (`Accepted`, 60 s) unless `outcome` says
/// otherwise. `thread` is the chat the log names (a meeting or group call), `other` the other
/// side's MRI (a 1:1 call).
pub fn call_record(
    id: &str,
    thread: Option<&str>,
    other: Option<&str>,
    group: bool,
    outcome: CallOutcome,
    start_ms: i64,
) -> CallRecord {
    CallRecord {
        id: id.into(),
        start_ms,
        end_ms: Some(start_ms + 60_000),
        duration_secs: (outcome == CallOutcome::Accepted).then_some(60),
        direction: CallDirection::Outgoing,
        outcome,
        other_mri: other.map(str::to_string),
        other_name: None,
        is_group: group,
        thread_id: thread.map(str::to_string),
        participants: Vec::new(),
        voicemail_message_id: None,
    }
}

pub fn msg(conv: &str, sender: &str, text: &str, at: i64) -> Message {
    Message {
        id: format!("{at}"),
        conversation_id: conv.into(),
        parent_id: None,
        sender_mri: sender.into(),
        sender_name: if sender == ME {
            "Me".into()
        } else {
            "Sam Example".into()
        },
        compose_ms: at,
        edited_ms: None,
        deleted: false,
        message_type: "RichText/Html".into(),
        content: format!("<p>{text}</p>"),
        client_message_id: None,
        reactions: vec![],
        files: vec![],
        subject: None,
        mentions: vec![],
        card: None,
        importance: Default::default(),
        announcement: None,
        language_stamp: None,
        acknowledged_by: Vec::new(),
        links: vec![],
    }
}

fn conv(id: &str, kind: ConversationKind, topic: &str, text: &str, at: i64) -> Conversation {
    Conversation {
        id: id.into(),
        kind,
        topic: Some(topic.into()),
        last_message: Some(msg(id, OTHER, text, at)),
        read_horizon_ms: 0,
        last_activity_ms: at,
        unread_bookmark: None,
    }
}

/// A 1:1 chat with no topic, whose last message is from `OTHER`, or from the user when `mine`.
fn one_on_one(id: &str, mine: bool, at: i64) -> Conversation {
    let mut c = conv(id, ConversationKind::OneOnOne, "", "hello there", at);
    c.topic = None;
    if mine {
        c.last_message = Some(msg(id, ME, "hello there", at));
    }
    c
}

fn mention(thread: &str, topic: &str, preview: &str, actor: &str, at: i64) -> ActivityItem {
    ActivityItem {
        id: format!("n{at}"),
        kind: ActivityKind::Mention,
        source_thread_id: thread.into(),
        source_message_id: format!("m{at}"),
        source_reply_chain_id: String::new(),
        actor_mri: OTHER.into(),
        actor_name: actor.into(),
        thread_topic: topic.into(),
        preview: preview.into(),
        timestamp_ms: at,
        is_read: false,
    }
}

/// The join link of a Teams meeting whose chat is `thread`.
fn join_link(thread: &str) -> String {
    format!(
        "https://teams.microsoft.com/l/meetup-join/{}/0?context=%7b%22Tid%22%3a%22t1%22%7d",
        thread.replace(':', "%3a").replace('@', "%40")
    )
}

/// One calendar event as Graph sends it. The invitation text and the attendee carry the secrets
/// of a blocked meeting; `join` is the link, if the event has one.
fn event_json(id: &str, subject: &str, join: Option<String>, body: &str, attendee: &str) -> Value {
    let mut v = json!({
        "id": id,
        "subject": subject,
        "start": {"dateTime": "2026-11-18T09:00:00.0000000", "timeZone": "UTC"},
        "end": {"dateTime": "2026-11-18T10:00:00.0000000", "timeZone": "UTC"},
        "organizer": {"emailAddress": {"name": "Olivia Organizer", "address": "olivia@example.com"}},
        "responseStatus": {"response": "notResponded"},
        "isOnlineMeeting": join.is_some(),
        "bodyPreview": body,
        "body": {"contentType": "text", "content": body},
        "attendees": [{
            "emailAddress": {"name": attendee, "address": format!("{}@example.com", attendee.to_lowercase().replace(' ', "."))},
            "type": "required",
            "status": {"response": "accepted"}
        }],
    });
    if let Some(url) = join {
        v["onlineMeeting"] = json!({ "joinUrl": url });
    }
    v
}

/// The fake calendar: a meeting with a chat the tests allow, one with a chat they leave blocked,
/// a Teams meeting by `/meet/<code>` and an appointment with no meeting. `None` for any other id.
fn fake_event(id: &str) -> Option<Value> {
    Some(match id {
        EV_ALLOWED => event_json(
            id,
            ALLOWED_AGENDA,
            Some(join_link(MEETING_ALLOWED)),
            "Agenda: roadmap and budget",
            "Alex Attendee",
        ),
        EV_BLOCKED => event_json(
            id,
            BLOCKED_AGENDA,
            Some(join_link(MEETING_BLOCKED)),
            "dial-in code 99887766",
            "Mallory Attendee",
        ),
        EV_MEETCODE => event_json(
            id,
            MEETCODE_AGENDA,
            Some("https://teams.microsoft.com/meet/9876543210?p=abc".into()),
            "dial-in code 99887766",
            "Mallory Attendee",
        ),
        EV_PLAIN => event_json(
            id,
            PLAIN_AGENDA,
            None,
            "dial-in code 99887766",
            "Mallory Attendee",
        ),
        _ => return None,
    })
}

/// A search hit in `conv`; `root` is the thread root of a channel reply (empty otherwise).
fn hit(conv: &str, root: &str, text: &str, at: i64) -> MessageHit {
    let (sender, topic) = match conv {
        BLOCKED => (BLOCKED_SENDER, BLOCKED_TITLE),
        CHANNEL_BLOCKED => (BLOCKED_CHANNEL_SENDER, BLOCKED_CHANNEL_NAME),
        CHANNEL => ("Sam Example", CHANNEL_NAME),
        ONE_PEER | ONE_SAM | ONE_GHOST => ("Sam Example", ""),
        ONE_BLOCKED => (BLOCKED_SENDER, ""),
        _ => ("Sam Example", ALLOWED_TITLE),
    };
    let channel = conv == CHANNEL || conv == CHANNEL_BLOCKED;
    MessageHit {
        conversation_id: conv.into(),
        message_id: format!("{at}"),
        root_id: root.into(),
        sender_name: sender.into(),
        sender_mri: OTHER.into(),
        time_ms: at,
        snippet: text.into(),
        topic: topic.into(),
        team_name: if channel {
            "Team".into()
        } else {
            String::new()
        },
        thread_type: if channel { "topic" } else { "chat" }.into(),
        ..Default::default()
    }
}

#[async_trait]
impl Backend for Fake {
    async fn conversations(&self, since_ms: i64, page: u32) -> BResult<Vec<Conversation>> {
        self.note(format!("conversations since={since_ms} page={page}"));
        if let Some(chats) = self.chats.lock().unwrap().clone() {
            return Ok(chats);
        }
        let mut all = vec![
            conv(
                ALLOWED,
                ConversationKind::Group,
                ALLOWED_TITLE,
                "see you at noon",
                4_000,
            ),
            conv(
                NOTES,
                ConversationKind::Notes,
                "Notes",
                "my private note",
                2_000,
            ),
            conv(
                CHANNEL,
                ConversationKind::Channel,
                CHANNEL_NAME,
                "channel news",
                1_000,
            ),
            conv(
                CHANNEL_BLOCKED,
                ConversationKind::Channel,
                BLOCKED_CHANNEL_NAME,
                BLOCKED_CHANNEL_TEXT,
                1_500,
            ),
        ];
        if !self
            .no_blocked_chat
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            all.push(conv(
                BLOCKED,
                ConversationKind::Group,
                BLOCKED_TITLE,
                BLOCKED_TEXT,
                3_000,
            ));
        }
        if self.one_on_ones.load(std::sync::atomic::Ordering::SeqCst) {
            all.extend([
                one_on_one(ONE_PEER, true, 3_900),
                one_on_one(ONE_SAM, false, 3_800),
                one_on_one(ONE_GHOST, true, 3_700),
                one_on_one(ONE_BLOCKED, true, 3_600),
            ]);
        }
        Ok(all)
    }

    async fn call_log(&self, since_ms: i64) -> BResult<Vec<CallRecord>> {
        self.note(format!("call_log since={since_ms}"));
        Ok(self.call_log.lock().unwrap().clone())
    }

    async fn messages(&self, id: &str, _before: Option<i64>, n: u32) -> BResult<HistoryPage> {
        self.note(format!("messages {id} n={n}"));
        let hook = self.during_messages.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        if let Some(e) = *self.messages_error.lock().unwrap() {
            return Err(e);
        }
        if let Some(page) = self.page.lock().unwrap().clone() {
            return Ok(HistoryPage {
                messages: page,
                more: false,
            });
        }
        let mut messages = vec![msg(id, OTHER, &format!("body of {id}"), 5_000)];
        if self.attachments.load(std::sync::atomic::Ordering::SeqCst) {
            let mut m = attachment_message(id);
            m.deleted = self
                .attachment_deleted
                .load(std::sync::atomic::Ordering::SeqCst);
            messages.push(m);
        }
        Ok(HistoryPage {
            messages,
            more: false,
        })
    }

    async fn mentions(&self, n: u32) -> BResult<Vec<ActivityItem>> {
        self.note(format!("mentions n={n}"));
        let now = teams_proto::time::now_ms();
        let mut all = vec![
            mention(BLOCKED, BLOCKED_TITLE, "token abc123", BLOCKED_SENDER, now),
            mention(
                &format!("{BLOCKED};messageid=7"),
                BLOCKED_TITLE,
                "token def456",
                BLOCKED_SENDER,
                now,
            ),
            mention(
                &format!("{ALLOWED};messageid=7"),
                ALLOWED_TITLE,
                "bring the report",
                "Alex Allowed",
                now,
            ),
            mention(
                &thread_of(CHANNEL, ROOT),
                "Team > General",
                "channel mention text",
                "Chan Nel",
                now,
            ),
            mention(
                &thread_of(CHANNEL_BLOCKED, BLOCKED_ROOT),
                BLOCKED_CHANNEL_NAME,
                BLOCKED_CHANNEL_TEXT,
                BLOCKED_CHANNEL_SENDER,
                now,
            ),
            mention("48:calllogs", "calls", "call log text", "Cal Ler", now),
        ];
        if self.one_on_ones.load(std::sync::atomic::Ordering::SeqCst) {
            all.push(mention(
                ONE_PEER,
                "",
                "ping from the peer",
                "Sam Example",
                now,
            ));
            all.push(mention(
                ONE_BLOCKED,
                "",
                "token zzz999",
                BLOCKED_SENDER,
                now,
            ));
        }
        Ok(all)
    }

    async fn search_messages(
        &self,
        _self_mri: &str,
        query: &str,
        filters: &SearchFilters,
        from: u32,
        size: u32,
    ) -> BResult<MessagePage> {
        self.note(format!(
            "search q={query} in={:?} from={:?} offset={from} size={size}",
            filters.in_thread, filters.from_mri
        ));
        let mut hits = vec![
            hit(BLOCKED, "", BLOCKED_TEXT, 9_000),
            hit(ALLOWED, "", "lunch at noon", 8_000),
            hit(CHANNEL, "", "channel post text", 7_000),
            hit(CHANNEL, ROOT, "channel reply text", 6_500),
            hit(CHANNEL_BLOCKED, "", BLOCKED_CHANNEL_TEXT, 6_000),
            hit(CHANNEL_BLOCKED, BLOCKED_ROOT, BLOCKED_CHANNEL_TEXT, 5_500),
        ];
        if self.one_on_ones.load(std::sync::atomic::Ordering::SeqCst) {
            hits.push(hit(ONE_PEER, "", "peer lunch", 8_500));
            hits.push(hit(ONE_BLOCKED, "", "token yyy888", 8_400));
        }
        Ok(MessagePage {
            total: TOTAL,
            more: self.search_more.load(std::sync::atomic::Ordering::SeqCst),
            hits,
        })
    }

    async fn thread_members(&self, id: &str) -> BResult<(Vec<String>, Option<String>)> {
        self.note(format!("thread_members {id}"));
        if id == GROUP_NO_TOPIC {
            // Me, Sam, an app and Pat (whom only Teams' profiles name), and no topic.
            let members = [ME, OTHER, "28:linear", PEER_MRI];
            return Ok((members.map(String::from).into(), None));
        }
        Ok((vec![ME.into(), OTHER.into()], Some(ALLOWED_TITLE.into())))
    }

    async fn channel_names(&self, channel: &str) -> BResult<Option<(String, String)>> {
        self.note(format!("channel_names {channel}"));
        Ok((channel == CHANNEL).then(|| (TEAM_NAME.to_string(), CHANNEL_NAME.to_string())))
    }

    async fn search_people(&self, _self_mri: &str, query: &str) -> BResult<Vec<Person>> {
        self.note(format!("search_people {query}"));
        Ok(vec![Person {
            mri: OTHER.into(),
            display_name: "Sam Example".into(),
            email: None,
            job_title: None,
            department: None,
        }])
    }

    async fn presence(&self, mris: &[String]) -> BResult<Vec<Presence>> {
        self.note(format!("presence {}", mris.join(",")));
        let mine = self.my_presence.lock().unwrap().clone();
        Ok(mine
            .filter(|_| mris.iter().any(|m| m == ME))
            .map(|(availability, activity)| Presence {
                mri: ME.to_string(),
                availability,
                activity,
                ooo: false,
                ooo_note: None,
                note: None,
                work_location: None,
            })
            .into_iter()
            .collect())
    }

    async fn display_names(&self, mris: &[String]) -> BResult<Vec<(String, String)>> {
        self.note(format!("display_names {}", mris.join(",")));
        if self.names_fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ServiceError::Unavailable);
        }
        // Only the peer is known to Teams; the ghost has no profile.
        Ok(mris
            .iter()
            .filter(|m| *m == PEER_MRI)
            .map(|m| (m.clone(), PEER_NAME.to_string()))
            .collect())
    }

    async fn calendar_view(&self, start_ms: i64, end_ms: i64) -> BResult<Vec<Event>> {
        self.note(format!("calendar_view {start_ms} {end_ms}"));
        let all: Vec<Value> = [EV_ALLOWED, EV_BLOCKED, EV_MEETCODE, EV_PLAIN]
            .into_iter()
            .filter_map(fake_event)
            .collect();
        Ok(calendar::parse_events(&json!({ "value": all })))
    }

    async fn event_detail(&self, id: &str) -> BResult<EventDetail> {
        self.note(format!("event_detail {id}"));
        fake_event(id)
            .and_then(|v| calendar::parse_event_detail(&v))
            .ok_or(ServiceError::NotFound)
    }

    async fn find_times(&self, _q: &FindTimes) -> BResult<FoundTimes> {
        self.note("find_times".into());
        Err(ServiceError::NotFound)
    }

    async fn execute(&self, action: &Action, _display_name: &str) -> BResult<()> {
        self.note(format!("execute {action:?}"));
        let hook = self.during_execute.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        match *self.execute_error.lock().unwrap() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    async fn scheduled(&self) -> BResult<Vec<teams_proto::scheduled::ScheduledMessage>> {
        self.note("scheduled".to_string());
        Ok(self.scheduled.lock().unwrap().clone())
    }

    /// The pictures of the attachment message. It ignores `max_bytes` on purpose: the gateway
    /// must enforce its own cap whatever the backend hands back.
    async fn shared_image(&self, url: &str, max_bytes: usize) -> BResult<Vec<u8>> {
        self.note(format!("shared_image {url} max={max_bytes}"));
        if url.contains(SHOT_OK) {
            Ok(png(SHOT_SIZE.0, SHOT_SIZE.1))
        } else {
            Err(ServiceError::NotFound)
        }
    }

    async fn shared_file(&self, url: &str, max_bytes: usize, as_pdf: bool) -> BResult<Vec<u8>> {
        self.note(format!("shared_file {url} max={max_bytes} pdf={as_pdf}"));
        if url.ends_with("/plan.pdf") && !as_pdf {
            Ok(synthetic_pdf(&[(612, 792); PLAN_PAGES]))
        } else if url.ends_with("/spec.docx") && as_pdf {
            Ok(synthetic_pdf(&[(612, 792)]))
        } else if url.ends_with("/notes.txt") && !as_pdf {
            Ok(NOTES_TEXT.as_bytes().to_vec())
        } else if url.contains(SHOT_OK) && !as_pdf {
            Ok(png(SHOT_SIZE.0, SHOT_SIZE.1))
        } else if url.contains("huge") {
            // What the backend answers for a file over the cap, known before any download.
            Err(ServiceError::TooLarge)
        } else if (url.ends_with(".mp4") || url.ends_with(".mov")) && !as_pdf {
            self.video
                .lock()
                .unwrap()
                .clone()
                .ok_or(ServiceError::NotFound)
        } else {
            Err(ServiceError::NotFound)
        }
    }

    async fn ams_image(&self, url: &str, max_bytes: usize) -> BResult<Vec<u8>> {
        self.note(format!("ams_image {url} max={max_bytes}"));
        let hook = self.during_image.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        if url.contains(IMG_OK) {
            Ok(png(IMG_OK_SIZE.0, IMG_OK_SIZE.1))
        } else if url.contains(IMG_HUGE) {
            Ok(vec![0; MAX_IMAGE_DOWNLOAD + 1])
        } else if url.contains(IMG_JUNK) {
            Ok(b"this is not a picture".to_vec())
        } else {
            Err(ServiceError::NotFound)
        }
    }

    async fn voice_transcript(&self, object_id: &str) -> BResult<Option<Stored>> {
        self.note(format!("voice_transcript {object_id}"));
        let hook = self.during_transcript.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        Ok(match object_id {
            VOICE_WHISPER => Some(stored(object_id, Status::Done)),
            VOICE_SILENT => Some(stored(object_id, Status::NoSpeech)),
            id if id.starts_with("video-")
                && self.sound_stored.load(std::sync::atomic::Ordering::SeqCst) =>
            {
                Some(stored(object_id, Status::Done))
            }
            _ => None,
        })
    }

    async fn voice_teams_transcript(&self, audio_url: &str) -> BResult<Option<Vec<Cue>>> {
        self.note(format!("voice_teams_transcript {audio_url}"));
        if let Some(e) = *self.teams_transcript_error.lock().unwrap() {
            return Err(e);
        }
        if audio_url.contains(VOICE_TEAMS) {
            Ok(Some(vec![cue(TEAMS_SAID)]))
        } else if audio_url.contains(VOICE_WHISPER) {
            Ok(Some(vec![cue(TEAMS_LOSES)]))
        } else {
            Ok(None)
        }
    }

    /// The engine of Settings, faked: the answer set in `transcription`, else a Whisper
    /// transcript of `object_id`. The audio is never fetched.
    async fn transcribe_voice(&self, audio_url: &str, object_id: &str) -> BResult<Transcription> {
        self.note(format!("transcribe_voice {object_id}"));
        assert!(audio_url.contains(object_id), "the clip's own address");
        let hook = self.during_transcribe.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        Ok(self
            .transcription
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| Transcription::Done(stored(object_id, Status::Done))))
    }

    /// A meeting recording's transcript: [`meeting_cues`], or what `meeting_transcript` says.
    async fn meeting_transcript(&self, recording: &ChatRecording) -> BResult<Option<Vec<Cue>>> {
        self.note(format!(
            "meeting_transcript {}",
            recording.item_id.as_deref().unwrap_or("-")
        ));
        let hook = self.during_meeting_transcript.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        self.meeting_transcript
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Ok(Some(meeting_cues())))
    }

    /// The engine of Settings on a video's sound, faked like `transcribe_voice`.
    async fn transcribe_sound(&self, key: &str, sound: Vec<u8>) -> BResult<Transcription> {
        self.note(format!("transcribe_sound {key} bytes={}", sound.len()));
        let hook = self.during_transcribe.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        Ok(self
            .transcription
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| Transcription::Done(stored(key, Status::Done))))
    }
}

/// A gateway on the fake, with a real state file and access log under a temp directory.
pub struct Harness {
    pub dir: tempfile::TempDir,
    pub fake: Arc<Fake>,
    pub gw: Arc<Gateway>,
    pub writer: Arc<PolicyWriter>,
    pub scope: ScopeId,
}

pub fn scope() -> ScopeId {
    ScopeId::from_identity("work", "tenant-1", ME).unwrap()
}

pub fn harness() -> Harness {
    build(false)
}

/// A harness for an account that had an entry in the old allow list: its lists say when no
/// conversation is enabled.
pub fn harness_with_legacy_notice() -> Harness {
    build(true)
}

fn build(legacy_notice: bool) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let data = dir.path().join("data");
    let fake = Arc::new(Fake::default());
    let gw = Arc::new(
        Gateway::new(
            fake.clone(),
            PolicyReader::new(file_path(&config)),
            scope(),
            Audit::new(&data, "work", "9.9.9"),
            ME.into(),
            "Me".into(),
        )
        .with_legacy_notice(legacy_notice),
    );
    Harness {
        writer: Arc::new(PolicyWriter::new(file_path(&config))),
        dir,
        fake,
        gw,
        scope: scope(),
    }
}

impl Harness {
    pub fn set(&self, f: impl FnOnce(&mut Policy)) {
        self.writer.update(f).unwrap();
    }

    pub fn allow(&self, id: &str, level: Level) {
        let scope = self.scope.clone();
        self.set(|p| {
            p.scope_entry(&scope)
                .set_conversation(id, Some(level))
                .unwrap()
        });
    }

    pub fn server(&self) -> Server {
        Server::new(self.gw.clone())
    }

    /// The access log, one JSON value per line.
    pub fn log(&self) -> Vec<serde_json::Value> {
        let path = self.dir.path().join("data").join(AUDIT_FILE);
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    pub fn log_text(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("data").join(AUDIT_FILE)).unwrap_or_default()
    }

    pub fn state_path(&self) -> std::path::PathBuf {
        file_path(&self.dir.path().join("config"))
    }
}
