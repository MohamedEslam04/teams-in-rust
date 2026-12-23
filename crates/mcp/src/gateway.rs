//! The one enforcement point. The gateway owns the only handle to the Teams client, reads the
//! policy on every call, writes the access log, and hands out [`Permit`] values that only it can
//! create. Every method that fetches something takes a `Permit` (or a [`Call`], for a tool that
//! lists many conversations), so "a tool fetched a conversation without a check" does not compile.
//!
//! What it guarantees (docs/designs/mcp-access-control.md):
//! - The check runs before any network call, and again right after it, before the content is
//!   handed back: a change made during the call applies. A send is checked once, before it goes.
//! - A blocked, unknown or malformed id, and a thread suffix that is not exactly
//!   `;messageid=<digits>` on a channel, all get the same refusal. A channel thread is decided
//!   and logged as its channel.
//! - Lists hold only allowed chats and channels, and end with one account-wide count (never a
//!   total from Teams, never dependent on a query).
//! - A reply by itself (`auto_reply`) needs its own permit (`Need::Reply`), which sends nothing but
//!   a quoted text reply in its own chat; a draft permit is never used for it.
//! - A service error becomes one of a few fixed texts; raw error text never reaches the model.
//! - Every call is logged, denied ones too; when the log cannot be written the call is refused.
//! - An attachment is found in the message the gateway fetched itself, by the chat, channel (or
//!   channel thread), message id,
//!   kind and number the caller names; a caller never passes an address. Images come from AMS
//!   hosts only, under a byte cap, and every `read_attachment` call past its access line writes
//!   an attachment line (fail closed too).
//! - A voice message opens as text: the stored transcript of any engine (the per-account
//!   transcripts file, read-only), else Teams' own transcript, else a fixed "not transcribed yet".
//!   `read_attachment` never runs an engine. `transcribe_voice`, behind the same gate, returns the
//!   stored transcript when there is one and otherwise runs the engine the user chose in IronTeams
//!   Settings (`transcribe::select`: Whisper on this computer, or ElevenLabs with the user's key,
//!   which sends the audio to ElevenLabs), stores the result in that file so the desktop app shows
//!   it too, and returns it. One job at a time, a length cap and a timeout; nothing is ever
//!   downloaded to set an engine up, and a failure is a fixed text.
//! - A video file opens as pictures of evenly spaced moments, and its sound as text: a transcript
//!   stored before comes with the first pictures, and the engine runs only when the caller asks
//!   (`read_attachment` with `transcribe`), on the sound alone (an ADTS AAC stream copied from the
//!   video), keyed by the file's address.

use crate::access_log::write_status_reset;
use crate::audit::{Audit, ReplyNote};
use crate::policy::{
    Decision, Gate, Need, Policy, REFUSAL, REFUSAL_MEETING, Resource, ResourceKind, ScopeId,
    canonical_key, decide, decide_session, footer, gate_of,
};
use crate::server::drafts::Action;
use crate::server::uploads::{self, Upload};
use crate::state::{PolicyReader, file_path, legacy_allowed_accounts};
use crate::transcriber::Transcriber;
use anyhow::Context as _;
use async_trait::async_trait;
use calendar::{Event, EventDetail, FindTimes, FoundTimes};
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use stt::db::{Status, Stored, TranscriptDb};
use teams_proto::Client;
use teams_proto::activity::ActivityItem;
use teams_proto::ams::is_ams_url;
use teams_proto::calllog::{CallOutcome, CallRecord};
use teams_proto::cards::split_voice;
use teams_proto::chatsvc::HistoryPage;
use teams_proto::delivery::Importance;
use teams_proto::images::{
    ImageHost, ImageRef, image_refs, is_previewable_file, is_sharepoint_url, shared_file_ref,
};
use teams_proto::meeting_events::{
    MeetingEvent, RecordingEvent, RecordingState, parse_meeting_event,
};
use teams_proto::model::{Conversation, ConversationKind, FileRef, Message, conversation_kind};
use teams_proto::people::Person;
use teams_proto::presence::Presence;
use teams_proto::recaps::{ChatRecording, Cue, parse_recording_message};
use teams_proto::search::{MessageHit, MessagePage, SearchFilters};
use teams_proto::status_back::{
    Action as StatusAction, Decision as StatusDecision, HandSet, decide as decide_status,
};
use teams_proto::time::now_ms;

/// How many conversations one list call asks Teams for. A list this long may be cut short.
const LIST_PAGE: u32 = 100;
/// How many group chats without a topic `list_chats` looks the members of up, at most (one request
/// each).
const MAX_NAMED_GROUPS: usize = 20;
/// The most calls of the call log one `my_day` reads.
pub const MAX_CALLS: usize = 100;
/// How long the account's conversation list, kept for the footer count, is trusted.
const INDEX_TTL_MS: i64 = 10 * 60 * 1000;
/// How many pages of global search one call reads.
const SEARCH_PAGES: u32 = 3;
/// Hits per page of global search.
const SEARCH_PAGE_SIZE: u32 = 50;
/// With this many allowed conversations or fewer, search each one by itself instead.
const PER_THREAD_MAX: usize = 10;
/// The longest thread root id a caller may name. Roots are send times in milliseconds (13 digits).
const MAX_ROOT_LEN: usize = 20;

/// The most bytes of one image the gateway downloads for the AI (docs/designs/
/// mcp-attachments-and-transcripts.md, "Hard caps"). Half the desktop app's own cap for inline
/// images: a phone photo or a screenshot is far smaller, and the picture is scaled down before it
/// reaches the AI anyway.
pub const MAX_IMAGE_DOWNLOAD: usize = 10 * 1024 * 1024;
/// How many messages are read to find the one a caller names, and how far after its id (a time
/// in milliseconds) the page ends, so a sender's clock running ahead still finds it.
const FIND_PAGE: u32 = 50;
const FIND_MARGIN_MS: i64 = 120_000;

/// Returned instead of running a call whose access-log line could not be written.
pub const REFUSAL_LOG: &str = "The access log could not be written, so this call was not run. Ask the user to check the IronTeams data folder.";

/// An attachment that was found but is over a cap (bytes, or pixels to decode).
pub const ATTACHMENT_TOO_LARGE: &str = "The attachment is too large for IronTeams to give to AI.";
/// An attachment whose bytes are not a picture IronTeams can read.
pub const ATTACHMENT_UNREADABLE: &str = "The attachment could not be opened.";
/// The most bytes of one file the gateway downloads for the AI (a PDF, a document, a sheet).
pub const MAX_FILE_DOWNLOAD: usize = 25 * 1024 * 1024;
/// The most bytes of one video file the gateway downloads for the AI. A phone records about
/// a minute of 1080p video in this; a larger file is refused before any byte is downloaded.
pub const MAX_VIDEO_DOWNLOAD: usize = 100 * 1024 * 1024;
/// A video file over [`MAX_VIDEO_DOWNLOAD`].
pub const VIDEO_TOO_LARGE: &str = "This video is larger than 100 MB, the most IronTeams downloads for AI. The user can open it in Teams.";
/// How long reading one file (pages drawn, a video's frames decoded) may take before the call
/// gives up on it.
pub const PREPARE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
/// A file whose reading passed [`PREPARE_TIMEOUT`].
pub const ATTACHMENT_TOO_SLOW: &str = "Opening this file took too long, so IronTeams stopped.";
/// An attachment Teams no longer has, or that the account cannot reach (deleted, moved, its
/// sharing changed).
pub const ATTACHMENT_GONE: &str = "Teams no longer has this attachment, or this account cannot open it (it may have been deleted, moved or unshared).";
/// A picture on a site outside Teams and Microsoft 365: never downloaded.
pub const ATTACHMENT_OUTSIDE: &str = "This attachment is on a site outside Teams and Microsoft 365, so IronTeams does not download it.";

/// `read_attachment` named a message the conversation does not have (or a deleted one).
pub fn no_message(message_id: &str) -> String {
    let id: String = message_id.chars().take(40).collect();
    format!(
        "There is no message {id} in this conversation, or it was deleted. Use a message id read_chat printed for the same chat_id; for a reply in a channel thread, pass the thread id (`<channel id>;messageid=<root message id>`)."
    )
}

/// `read_attachment` named a number the message does not have for that kind: what it does have.
pub fn no_such_attachment(m: &Message, kind: AttachmentKind, index: u32) -> String {
    let voice = split_voice(&m.content).map_or(0, |(_, clips)| clips.len());
    let count = |n: usize, one: &str, many: &str| match n {
        0 => format!("no {many}"),
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    let has = format!(
        "{}, {} and {}",
        count(images_of(m).len(), "image", "images"),
        count(m.files.len(), "file", "files"),
        count(voice, "voice message", "voice messages"),
    );
    let what = match kind {
        AttachmentKind::Image => "image",
        AttachmentKind::File => "file",
        AttachmentKind::Voice => "voice message",
    };
    if index == 0 {
        return format!(
            "Attachments are numbered from 1. Message {} has {has}.",
            m.id
        );
    }
    format!(
        "Message {} has no {what} {index}: it has {has}. Use the kind and number read_chat printed next to it.",
        m.id
    )
}

/// The tool whose access lines a watch's polls write (`server::watch`).
pub const WATCH_TOOL: &str = "watch_conversation";

/// What the check before a watch's poll found ([`Gateway::watch_check`]).
#[derive(Debug)]
pub enum WatchCheck {
    /// Poll with this permit.
    Go(Permit),
    /// The conversation is no longer allowed (blocked, paused, settings unreadable): stop.
    Stop,
    /// The access line could not be written: skip this poll and try again later.
    Skip,
}

/// Said by the list tools, before their footer, when the account had an entry in the old allow
/// list and has no enabled conversation yet: the user's upgrade enabled nothing.
pub const NOTHING_ENABLED: &str = "AI access is active, but no conversation is enabled.";

/// What went wrong at Teams, as little as the model may know. Raw error text (which can name a
/// conversation or carry a response body) never leaves the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceError {
    SignedOut,
    Throttled,
    NotAllowed,
    NotFound,
    Unavailable,
    /// A download over its byte cap.
    TooLarge,
}

impl ServiceError {
    pub fn text(self) -> &'static str {
        match self {
            ServiceError::TooLarge => ATTACHMENT_TOO_LARGE,
            ServiceError::SignedOut => {
                "Teams did not accept the saved sign-in. Ask the user to sign in again in IronTeams."
            }
            ServiceError::Throttled => "Teams is limiting requests. Wait a moment and try again.",
            ServiceError::NotAllowed => "Teams did not allow this request.",
            ServiceError::NotFound => "Teams does not have that item.",
            ServiceError::Unavailable => {
                "Teams could not be reached or gave an unexpected answer. Try again later."
            }
        }
    }
}

/// Sorts a protocol error into one of the fixed [`ServiceError`]s.
pub fn service_error(e: &teams_proto::Error) -> ServiceError {
    use teams_proto::Error as E;
    match e {
        E::Auth(_) | E::PolicyBlocked { .. } | E::NotSignedIn => ServiceError::SignedOut,
        E::NotMember { .. } | E::NotForPersonal => ServiceError::NotAllowed,
        E::Status { status, .. } => match status {
            401 => ServiceError::SignedOut,
            403 => ServiceError::NotAllowed,
            404 => ServiceError::NotFound,
            429 => ServiceError::Throttled,
            _ => ServiceError::Unavailable,
        },
        E::Protocol(t) if t.starts_with(teams_proto::client::DOWNLOAD_TOO_LARGE) => {
            ServiceError::TooLarge
        }
        E::Http(_)
        | E::Json(_)
        | E::Ws(_)
        | E::Protocol(_)
        | E::DeviceCodeExpired
        | E::NotReady => ServiceError::Unavailable,
    }
}

pub type BResult<T> = Result<T, ServiceError>;

/// Everything the server asks of Teams, one method per request. The live implementation wraps
/// the client; tests use a fake that records what was fetched.
#[async_trait]
pub trait Backend: Send + Sync {
    async fn conversations(&self, since_ms: i64, page: u32) -> BResult<Vec<Conversation>>;
    async fn messages(
        &self,
        conversation: &str,
        before_ms: Option<i64>,
        n: u32,
    ) -> BResult<HistoryPage>;
    async fn mentions(&self, n: u32) -> BResult<Vec<ActivityItem>>;
    /// The user's call log, newest first: the calls that started at or after `since_ms`, at most
    /// [`MAX_CALLS`]. The log names the other side of every call, so only [`Gateway::calls`]
    /// may hand any of it on.
    async fn call_log(&self, _since_ms: i64) -> BResult<Vec<CallRecord>> {
        Err(ServiceError::NotAllowed)
    }
    async fn search_messages(
        &self,
        self_mri: &str,
        query: &str,
        filters: &SearchFilters,
        from: u32,
        size: u32,
    ) -> BResult<MessagePage>;
    async fn thread_members(&self, conversation: &str) -> BResult<(Vec<String>, Option<String>)>;
    /// The team and channel names of a channel (`(team, channel)`), from the account's list of
    /// teams; `None` when the list does not hold it.
    async fn channel_names(&self, channel: &str) -> BResult<Option<(String, String)>>;
    async fn search_people(&self, self_mri: &str, query: &str) -> BResult<Vec<Person>>;
    async fn presence(&self, mris: &[String]) -> BResult<Vec<Presence>>;
    /// Display names of people by MRI (`(mri, name)`); an MRI Teams does not know is left out.
    async fn display_names(&self, mris: &[String]) -> BResult<Vec<(String, String)>>;
    async fn calendar_view(&self, start_ms: i64, end_ms: i64) -> BResult<Vec<Event>>;
    async fn event_detail(&self, id: &str) -> BResult<EventDetail>;
    async fn find_times(&self, q: &FindTimes) -> BResult<FoundTimes>;
    /// Does what a draft froze.
    async fn execute(&self, action: &Action, display_name: &str) -> BResult<()>;
    /// The user's scheduled messages, in every conversation.
    async fn scheduled(&self) -> BResult<Vec<teams_proto::scheduled::ScheduledMessage>>;
    /// The bytes of an AMS image, at most `max_bytes`. Any other host, also after a redirect, is
    /// refused.
    async fn ams_image(&self, url: &str, max_bytes: usize) -> BResult<Vec<u8>>;
    /// The bytes of a picture file on OneDrive or SharePoint (`url` as the message names it), at
    /// most `max_bytes`, read with Graph `shares` on the account's own token. Any other address is
    /// refused.
    async fn shared_image(&self, _url: &str, _max_bytes: usize) -> BResult<Vec<u8>> {
        Err(ServiceError::NotAllowed)
    }
    /// The bytes of a file on OneDrive or SharePoint (`url` as the message names it), at most
    /// `max_bytes`, read with Graph on the account's own token; with `as_pdf`, the PDF Graph
    /// converts it to (a Word, PowerPoint or similar document). Any other address is refused.
    async fn shared_file(&self, _url: &str, _max_bytes: usize, _as_pdf: bool) -> BResult<Vec<u8>> {
        Err(ServiceError::NotAllowed)
    }
    /// Whisper's stored transcript of the voice object `object_id`, from the account's
    /// transcripts file opened read-only. A missing or unreadable file is `Ok(None)`.
    async fn voice_transcript(&self, object_id: &str) -> BResult<Option<Stored>>;
    /// Teams' own transcript of the voice message at `audio_url` (an AMS address; any other is
    /// refused). `None` when Teams has none.
    async fn voice_teams_transcript(&self, audio_url: &str) -> BResult<Option<Vec<Cue>>>;
    /// Transcribes the voice message at `audio_url` (an AMS address; any other is refused), whose
    /// object id is `object_id`, with the engine of the user's Settings, and stores the result in
    /// the account's transcripts file. One job at a time per process. `Err` only when the
    /// recording could not be downloaded.
    async fn transcribe_voice(&self, audio_url: &str, object_id: &str) -> BResult<Transcription>;
    /// Transcribes `sound`, the sound of a video file as an ADTS AAC stream, with the engine of the
    /// user's Settings, and stores the result in the account's transcripts file under `key`
    /// ([`sound_key`]). One job at a time per process, as [`Backend::transcribe_voice`].
    async fn transcribe_sound(&self, _key: &str, _sound: Vec<u8>) -> BResult<Transcription> {
        Err(ServiceError::NotAllowed)
    }
    /// Teams' transcript of a finished meeting recording a chat announced, read from the
    /// recording's SharePoint host on the account's own token
    /// (`teams_proto::Client::recording_transcript`). `Ok(None)` when the recording has none. A
    /// recording whose link is not on SharePoint is refused.
    async fn meeting_transcript(&self, _recording: &ChatRecording) -> BResult<Option<Vec<Cue>>> {
        Err(ServiceError::NotAllowed)
    }
    /// The user's Outlook working hours (mailbox settings), for `waiting_on_me`'s clock. `Ok(None)`
    /// when the account has no mailbox to read them from.
    async fn working_hours(&self) -> BResult<Option<calendar::WorkingHours>> {
        Err(ServiceError::NotAllowed)
    }
    /// Settings' quiet hours (when they are on) and the time zone chosen there, from the app's
    /// general settings file. Nothing here when it cannot be read.
    fn local_prefs(&self) -> (Option<waiting::Quiet>, Option<String>) {
        (None, None)
    }
}

/// What a `transcribe_voice` job of the backend ended with.
#[derive(Debug, Clone, PartialEq)]
pub enum Transcription {
    /// The transcript, as it was stored (or found stored by a job that ran meanwhile).
    Done(Stored),
    /// The chosen engine is not set up; nothing was downloaded or run.
    NotReady(transcribe::NotReady),
    /// The engine gave no transcript: a fixed text (`transcribe::JobError::text`, or the timeout).
    Failed(&'static str),
}

/// The most bytes of one voice message the server downloads to transcribe. AAC voice messages are
/// about 0.25 MB a minute, so this is hours of audio; the length cap below stops far earlier.
pub const MAX_VOICE_DOWNLOAD: usize = 32 * 1024 * 1024;

/// `transcribe_voice` when the engine the user chose is not set up. Names what to set up; nothing
/// is ever downloaded from here.
pub fn transcribe_not_ready(n: transcribe::NotReady) -> String {
    format!(
        "Speech to text is not set up in IronTeams, so this voice message cannot be transcribed. Ask the user to set up {} in IronTeams.",
        n.what()
    )
}

/// `read_attachment` with `transcribe` on a video when the engine the user chose is not set up.
pub fn sound_not_ready(n: transcribe::NotReady) -> String {
    format!(
        "Speech to text is not set up in IronTeams, so this video's sound cannot be transcribed. Ask the user to set up {} in IronTeams.",
        n.what()
    )
}

/// A video longer than the engines take (`transcriber::MAX_TRANSCRIBE_MS`).
pub const SOUND_TOO_LONG: &str = "The video is too long to transcribe (over 40 minutes).";

/// The key of a video file's transcript in the transcripts file: `video-` and 32 hex characters
/// of the SHA-256 of its address. It never matches a voice message's AMS object id.
pub fn sound_key(url: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut key = String::from("video-");
    for b in Sha256::digest(url.as_bytes()).iter().take(16) {
        key.push_str(&format!("{b:02x}"));
    }
    key
}

/// The backend over the real client. This is the only place the client is named.
struct Live {
    client: Arc<Client>,
    /// The account's transcripts file (`session::Paths::transcripts_path_for`).
    transcripts: Option<PathBuf>,
    /// `transcribe_voice`'s jobs: the engine of Settings, one at a time.
    transcriber: Transcriber,
    /// The app's settings folder: `waiting_on_me` reads the quiet hours and time zone there.
    config_dir: PathBuf,
}

/// Reads one stored transcript from the transcripts file at `path`, read-only. A missing file, a
/// file a newer IronTeams wrote, and one that cannot be read all give `None`: no transcript. The
/// error is printed to stderr (never stdout, which is MCP), without any transcript text.
pub fn read_transcript(path: &Path, object_id: &str) -> Option<Stored> {
    let read = TranscriptDb::open_ro(path).and_then(|db| match db {
        Some(db) => db.get(object_id),
        None => Ok(None),
    });
    read.unwrap_or_else(|e| {
        eprintln!("ironteams mcp: could not read the transcripts file: {e}");
        tracing::warn!(err = %e, "mcp: could not read the transcripts file");
        None
    })
}

/// The delivery option that sends a message with `importance`.
fn delivery_of(importance: Importance) -> teams_proto::delivery::Delivery {
    match importance {
        Importance::Standard => teams_proto::delivery::Delivery::Standard,
        Importance::Important => teams_proto::delivery::Delivery::Important,
        Importance::Urgent => teams_proto::delivery::Delivery::Urgent,
    }
}

fn svc<T>(r: teams_proto::Result<T>) -> BResult<T> {
    r.map_err(|e| {
        let kind = service_error(&e);
        // Only the kind: the raw error can name a conversation or carry a response body.
        tracing::warn!(?kind, "mcp: Teams request failed");
        kind
    })
}

impl Live {
    /// A drafted message with files, the way the desktop app sends them: each picture is
    /// uploaded to the media service and shown inside the message after its text (the text and
    /// pictures are one message, with the quote or subject, if any); then each other file is
    /// uploaded (the chat's OneDrive folder, shared with its members, or the channel's files
    /// folder) and posted as its own message. Every file is read again and must still match the
    /// draft. The client message ids are the draft's, and the draft's with the file's number, so
    /// a retried send does not post twice.
    #[allow(clippy::too_many_arguments)]
    async fn send_with_files(
        &self,
        chat_id: &str,
        html: &str,
        quote: Option<&str>,
        subject: Option<&str>,
        client_message_id: &str,
        files: &[Upload],
        mentions: &[teams_proto::mentions::Mention],
        importance: Importance,
        display_name: &str,
    ) -> teams_proto::Result<()> {
        let c = &self.client;
        let conversation = chat_id.split(";messageid=").next().unwrap_or(chat_id);
        let mut body = html.to_string();
        for u in files {
            let Some((w, h)) = u.inline else { continue };
            let data = read_upload(u).await?;
            let id = c.upload_image(conversation, &u.name, data).await?;
            body.push_str(&teams_proto::ams::image_html(&id, w, h));
        }
        if !body.is_empty() && importance != Importance::Standard {
            c.send_outgoing_delivery_as(
                chat_id,
                &body,
                display_name,
                subject,
                mentions,
                quote,
                &delivery_of(importance),
                client_message_id,
            )
            .await?;
        } else if !body.is_empty() && !mentions.is_empty() {
            c.send_message_with_mentions_as(
                chat_id,
                &body,
                display_name,
                subject,
                mentions,
                quote,
                client_message_id,
            )
            .await?;
        } else if !body.is_empty() {
            match quote {
                Some(qtd) => {
                    c.send_quote_reply_as(chat_id, &body, display_name, qtd, client_message_id)
                        .await?
                }
                None => {
                    c.send_message_as(chat_id, &body, display_name, subject, client_message_id)
                        .await?
                }
            }
        }
        for (n, u) in files.iter().filter(|u| u.inline.is_none()).enumerate() {
            let data = read_upload(u).await?;
            let id = format!("{client_message_id}{}", n + 1);
            c.send_file_as(chat_id, &u.name, data, display_name, &id)
                .await?;
        }
        Ok(())
    }

    /// An edit with pictures from this computer: each is uploaded to the media service (visible
    /// to the conversation) and shown at the end of the new content, the way `send_with_files`
    /// puts a message's pictures. UNVERIFIED live: whether Teams keeps a picture added to a
    /// message by an edit.
    async fn edit_with_pictures(
        &self,
        chat_id: &str,
        message_id: &str,
        html: &str,
        mentions: &[teams_proto::mentions::Mention],
        files: &[Upload],
        display_name: &str,
    ) -> teams_proto::Result<()> {
        let c = &self.client;
        let conversation = chat_id.split(";messageid=").next().unwrap_or(chat_id);
        let mut body = html.to_string();
        for u in files {
            let Some((w, h)) = u.inline else { continue };
            let data = read_upload(u).await?;
            let id = c.upload_image(conversation, &u.name, data).await?;
            body.push_str(&teams_proto::ams::image_html(&id, w, h));
        }
        if mentions.is_empty() {
            c.edit_message(chat_id, message_id, &body, display_name)
                .await
        } else {
            c.edit_message_with_mentions(chat_id, message_id, &body, display_name, mentions)
                .await
        }
    }
}

/// The bytes of a drafted file, read off the async threads and checked against the draft.
async fn read_upload(u: &Upload) -> teams_proto::Result<Vec<u8>> {
    let u = u.clone();
    tokio::task::spawn_blocking(move || uploads::read_checked(&u))
        .await
        .map_err(|_| teams_proto::Error::Protocol("reading a file stopped".into()))?
        .map_err(|e| {
            tracing::warn!("mcp: a drafted file could not be sent as drafted");
            teams_proto::Error::Protocol(e)
        })
}

#[async_trait]
impl Backend for Live {
    async fn conversations(&self, since_ms: i64, page: u32) -> BResult<Vec<Conversation>> {
        svc(self.client.conversations(since_ms, page).await)
    }

    async fn scheduled(&self) -> BResult<Vec<teams_proto::scheduled::ScheduledMessage>> {
        svc(self.client.scheduled_messages().await)
    }

    async fn messages(
        &self,
        conversation: &str,
        before_ms: Option<i64>,
        n: u32,
    ) -> BResult<HistoryPage> {
        svc(self.client.messages(conversation, before_ms, n).await)
    }

    async fn mentions(&self, n: u32) -> BResult<Vec<ActivityItem>> {
        svc(self.client.mentions(n).await)
    }

    async fn call_log(&self, since_ms: i64) -> BResult<Vec<CallRecord>> {
        svc(teams_proto::calllog::calls_since(&self.client, since_ms, MAX_CALLS).await)
    }

    async fn search_messages(
        &self,
        self_mri: &str,
        query: &str,
        filters: &SearchFilters,
        from: u32,
        size: u32,
    ) -> BResult<MessagePage> {
        svc(self
            .client
            .search_messages(self_mri, query, filters, from, size)
            .await)
    }

    async fn thread_members(&self, conversation: &str) -> BResult<(Vec<String>, Option<String>)> {
        svc(self.client.thread_members(conversation).await)
    }

    async fn channel_names(&self, channel: &str) -> BResult<Option<(String, String)>> {
        // The list the app also reads (shared for a moment, it is large).
        let teams = svc(self.client.teams_and_channels_recent().await)?;
        Ok(teams.into_iter().find_map(|t| {
            let c = t.channels.into_iter().find(|c| c.id == channel)?;
            Some((t.name, c.name))
        }))
    }

    async fn search_people(&self, self_mri: &str, query: &str) -> BResult<Vec<Person>> {
        svc(self.client.search_people(self_mri, query).await)
    }

    async fn presence(&self, mris: &[String]) -> BResult<Vec<Presence>> {
        svc(self.client.get_presence(mris).await)
    }

    async fn display_names(&self, mris: &[String]) -> BResult<Vec<(String, String)>> {
        let profiles = svc(self.client.profiles(mris).await)?;
        Ok(profiles
            .into_iter()
            .map(|p| (p.mri, p.display_name))
            .collect())
    }

    async fn calendar_view(&self, start_ms: i64, end_ms: i64) -> BResult<Vec<Event>> {
        svc(calendar::Calendar::view(&self.client, start_ms, end_ms).await)
    }

    async fn event_detail(&self, id: &str) -> BResult<EventDetail> {
        svc(calendar::event_detail(&self.client, id).await)
    }

    async fn find_times(&self, q: &FindTimes) -> BResult<FoundTimes> {
        svc(calendar::find_meeting_times(&self.client, q).await)
    }

    async fn execute(&self, action: &Action, display_name: &str) -> BResult<()> {
        let c = &self.client;
        let done = match action {
            // A message with files from this computer: see `send_with_files`.
            Action::Message {
                chat_id,
                html,
                quote,
                subject,
                client_message_id,
                files,
                mentions,
                importance,
            } if !files.is_empty() => {
                self.send_with_files(
                    chat_id,
                    html,
                    quote.as_deref(),
                    subject.as_deref(),
                    client_message_id,
                    files,
                    mentions,
                    *importance,
                    display_name,
                )
                .await
            }
            // An Important or Urgent message: the app outbox's delivery send, which also carries
            // the mentions, the subject line and the quote of a reply.
            Action::Message {
                chat_id,
                html,
                quote,
                subject,
                client_message_id,
                mentions,
                importance,
                ..
            } if *importance != Importance::Standard => {
                c.send_outgoing_delivery_as(
                    chat_id,
                    html,
                    display_name,
                    subject.as_deref(),
                    mentions,
                    quote.as_deref(),
                    &delivery_of(*importance),
                    client_message_id,
                )
                .await
            }
            Action::Schedule {
                chat_id,
                html,
                send_at_ms,
            } => c
                .schedule_message(chat_id, html, display_name, *send_at_ms)
                .await
                .map(|_| ()),
            Action::CancelScheduled { id, .. } => c.cancel_scheduled(id).await,
            // A message that @mentions people: the spans are in its HTML, `properties.mentions`
            // makes Teams notify them (the app's outbox call, quote reply included).
            Action::Message {
                chat_id,
                html,
                quote,
                subject,
                client_message_id,
                mentions,
                ..
            } if !mentions.is_empty() => {
                c.send_message_with_mentions_as(
                    chat_id,
                    html,
                    display_name,
                    subject.as_deref(),
                    mentions,
                    quote.as_deref(),
                    client_message_id,
                )
                .await
            }
            // A chat message, a new channel post (with its subject, if any) or a reply in a
            // channel thread (`chat_id` is then `<channel>;messageid=<root>`), as the app sends
            // them.
            Action::Message {
                chat_id,
                html,
                quote: None,
                subject,
                client_message_id,
                ..
            } => {
                c.send_message_as(
                    chat_id,
                    html,
                    display_name,
                    subject.as_deref(),
                    client_message_id,
                )
                .await
            }
            Action::Message {
                chat_id,
                html,
                quote: Some(qtd),
                client_message_id,
                ..
            } => {
                c.send_quote_reply_as(chat_id, html, display_name, qtd, client_message_id)
                    .await
            }
            // An edit with pictures: see `edit_with_pictures`.
            Action::EditMessage {
                chat_id,
                message_id,
                html,
                mentions,
                files,
            } if !files.is_empty() => {
                self.edit_with_pictures(chat_id, message_id, html, mentions, files, display_name)
                    .await
            }
            // An edit of one of the user's own messages; one that @mentions people resends the
            // mentions, or Teams would drop them.
            Action::EditMessage {
                chat_id,
                message_id,
                html,
                mentions,
                ..
            } if !mentions.is_empty() => {
                c.edit_message_with_mentions(chat_id, message_id, html, display_name, mentions)
                    .await
            }
            Action::EditMessage {
                chat_id,
                message_id,
                html,
                ..
            } => {
                c.edit_message(chat_id, message_id, html, display_name)
                    .await
            }
            Action::DeleteMessage {
                chat_id,
                message_id,
            } => c.delete_message(chat_id, message_id).await,
            Action::UndeleteMessage {
                chat_id,
                message_id,
            } => c.undelete_message(chat_id, message_id).await,
            Action::Reaction {
                chat_id,
                message_id,
                key,
                remove: false,
            } => c.add_reaction(chat_id, message_id, key).await,
            Action::Reaction {
                chat_id,
                message_id,
                key,
                remove: true,
            } => c.remove_reaction(chat_id, message_id, key).await,
            Action::Forward {
                from,
                message_id,
                to,
                note_html,
                mentions,
            } => {
                let note = (!note_html.is_empty()).then_some(note_html.as_str());
                let sent = c
                    .forward_with_mentions(
                        from,
                        std::slice::from_ref(message_id),
                        std::slice::from_ref(to),
                        note,
                        display_name,
                        mentions,
                    )
                    .await;
                // Teams answers one status per target: anything but 2xx is a forward that did
                // not happen.
                sent.and_then(
                    |results| match results.iter().find(|r| r.status / 100 != 2) {
                        Some(r) => Err(teams_proto::Error::status("forward", r.status, "")),
                        None => Ok(()),
                    },
                )
            }
            Action::PinMessage {
                chat_id,
                message_id,
                pinned,
            } => c.set_pinned(chat_id, message_id, *pinned).await,
            Action::SaveMessage {
                chat_id,
                root_id,
                message_id,
                saved,
            } => c.set_saved(chat_id, root_id, message_id, *saved).await,
            Action::MarkUnread {
                chat_id,
                previous_id,
            } => {
                c.mark_unread(chat_id, previous_id, &now_ms().to_string())
                    .await
            }
            Action::MarkRead { chat_id, message } => c.mark_read(chat_id, message).await,
            Action::Presence {
                availability: Some(av),
                until_iso,
            } => c.set_presence(*av, until_iso.as_deref()).await,
            Action::Presence {
                availability: None, ..
            } => c.reset_presence().await,
            Action::StatusNote { text, until_iso } => {
                c.set_status_note(text, until_iso.as_deref(), false).await
            }
            Action::MeetingResponse {
                event_id,
                rsvp,
                comment,
                ..
            } => calendar::respond(c, event_id, *rsvp, comment, true, None).await,
        };
        svc(done)
    }

    async fn ams_image(&self, url: &str, max_bytes: usize) -> BResult<Vec<u8>> {
        if !is_ams_url(url) {
            return Err(ServiceError::NotAllowed);
        }
        svc(self.client.download_image_ams_only(url, max_bytes).await)
    }

    async fn shared_image(&self, url: &str, max_bytes: usize) -> BResult<Vec<u8>> {
        let Some(image) = shared_file_ref(url) else {
            return Err(ServiceError::NotAllowed);
        };
        let fetched = svc(teams_proto::images::fetch(&self.client, &image).await)?;
        if fetched.bytes.len() > max_bytes {
            return Err(ServiceError::TooLarge);
        }
        Ok(fetched.bytes)
    }

    async fn shared_file(&self, url: &str, max_bytes: usize, as_pdf: bool) -> BResult<Vec<u8>> {
        if !is_sharepoint_url(url) {
            return Err(ServiceError::NotAllowed);
        }
        let item = svc(onedrive::browse::item_from_share(&self.client, url).await)?;
        if item.is_folder {
            return Err(ServiceError::NotFound);
        }
        // Known before any byte is read: a file over the cap is not downloaded.
        if !as_pdf && usize::try_from(item.size).unwrap_or(usize::MAX) > max_bytes {
            return Err(ServiceError::TooLarge);
        }
        let bytes = if as_pdf {
            match preview::office_to_pdf(&self.client, &item.drive_id, &item.id, &item.name).await {
                Ok(b) => b,
                Err(preview::Error::Graph(e)) => return svc(Err(e)),
                Err(e) => {
                    tracing::warn!(err = %e, "mcp: a document could not be converted to pdf");
                    return Err(ServiceError::Unavailable);
                }
            }
        } else {
            svc(onedrive::ops::download(&self.client, &item).await)?
        };
        if bytes.len() > max_bytes {
            return Err(ServiceError::TooLarge);
        }
        Ok(bytes)
    }

    async fn voice_transcript(&self, object_id: &str) -> BResult<Option<Stored>> {
        let Some(path) = self.transcripts.clone() else {
            return Ok(None);
        };
        let id = object_id.to_string();
        // SQLite blocks; the read is small, but it must not hold a runtime thread.
        let stored = tokio::task::spawn_blocking(move || read_transcript(&path, &id))
            .await
            .inspect_err(|err| tracing::warn!(%err, "mcp: the transcript read task failed"))
            .ok()
            .flatten();
        Ok(stored)
    }

    async fn voice_teams_transcript(&self, audio_url: &str) -> BResult<Option<Vec<Cue>>> {
        if !is_ams_url(audio_url) {
            return Err(ServiceError::NotAllowed);
        }
        svc(self.client.voice_teams_transcript(audio_url).await)
    }

    async fn transcribe_voice(&self, audio_url: &str, object_id: &str) -> BResult<Transcription> {
        if !is_ams_url(audio_url) {
            return Err(ServiceError::NotAllowed);
        }
        let client = self.client.clone();
        let url = audio_url.to_string();
        // Downloaded only once the engine is known to be ready.
        self.transcriber
            .run(object_id, move || async move {
                svc(client.download_media(&url, MAX_VOICE_DOWNLOAD).await)
            })
            .await
    }

    async fn transcribe_sound(&self, key: &str, sound: Vec<u8>) -> BResult<Transcription> {
        // Nothing to download: the sound was read with the video.
        self.transcriber
            .run(key, move || async move { Ok(sound) })
            .await
    }

    async fn meeting_transcript(&self, recording: &ChatRecording) -> BResult<Option<Vec<Cue>>> {
        if !recording.web_url.as_deref().is_some_and(is_sharepoint_url) {
            return Err(ServiceError::NotAllowed);
        }
        svc(self.client.recording_transcript(recording).await)
    }

    async fn working_hours(&self) -> BResult<Option<calendar::WorkingHours>> {
        // Teams free has no mailbox: its clock is the default work week.
        if self.client.is_personal() {
            return Ok(None);
        }
        svc(calendar::mailbox_settings(&self.client).await).map(|m| Some(m.working_hours))
    }

    fn local_prefs(&self) -> (Option<waiting::Quiet>, Option<String>) {
        let prefs = appearance::GeneralPrefs::load_from(
            &self.config_dir.join(appearance::general::FILE_NAME),
        );
        let q = &prefs.quiet_hours;
        let quiet = q.enabled.then_some(waiting::Quiet {
            days: q.days,
            start_min: q.start_min,
            end_min: q.end_min,
        });
        (quiet, prefs.time_zone)
    }
}

/// Proof that one resource may be used for one tool. Only the gateway makes them: the fields are
/// private to this module.
#[derive(Debug)]
pub struct Permit {
    tool: &'static str,
    resource: Resource,
    need: Need,
    /// The root message id of the channel thread the caller named, checked to be digits only.
    /// The decision and the access log use the channel; only the fetch uses the thread.
    thread: Option<String>,
}

impl Permit {
    pub fn resource(&self) -> &Resource {
        &self.resource
    }

    pub fn need(&self) -> Need {
        self.need
    }

    /// The root message id of the channel thread the caller named (`<channel>;messageid=<root>`),
    /// checked to be digits only; `None` for a chat or a whole channel.
    pub fn thread(&self) -> Option<&str> {
        self.thread.as_deref()
    }

    /// The key of the chat this permit is for (never a channel).
    pub fn chat_id(&self) -> Option<&str> {
        match &self.resource {
            Resource::Chat(key) => Some(key),
            _ => None,
        }
    }

    /// The key of the chat or channel this permit is for.
    pub fn conversation_id(&self) -> Option<&str> {
        match &self.resource {
            Resource::Chat(key) | Resource::Channel(key) => Some(key),
            _ => None,
        }
    }

    /// What a fetch of messages asks Teams for: the conversation, or the channel thread the
    /// caller named (`<channel>;messageid=<root>`).
    fn fetch_id(&self) -> Option<String> {
        let key = self.conversation_id()?;
        Some(match &self.thread {
            Some(root) => format!("{key};messageid={root}"),
            None => key.to_string(),
        })
    }

    /// The key of the meeting chat this permit is for.
    pub fn meeting_chat(&self) -> Option<&str> {
        match &self.resource {
            Resource::Meeting(key) => Some(key),
            _ => None,
        }
    }
}

/// A call of the call log whose chat is shared with AI ([`Gateway::calls`]).
#[derive(Debug, Clone)]
pub struct SharedCall {
    pub record: CallRecord,
    /// The key of the shared chat or channel the call belongs to.
    pub chat_id: String,
    pub kind: ConversationKind,
    /// The chat's title when the conversation list names one.
    pub title: Option<String>,
}

/// A tool call that lists conversations: the one policy snapshot it decides from, and proof that
/// the session is live (not paused, settings readable).
#[derive(Debug)]
pub struct Call {
    tool: &'static str,
    policy: Arc<Policy>,
    started: std::time::Instant,
}

/// What a caller of `read_attachment` asks to open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentKind {
    /// Also taken as `picture`, `photo`, `screenshot`, `png`, `jpg`, `jpeg` or `gif`.
    #[serde(
        alias = "picture",
        alias = "photo",
        alias = "screenshot",
        alias = "png"
    )]
    #[serde(alias = "jpg", alias = "jpeg", alias = "gif", alias = "images")]
    Image,
    /// Also taken as `document`, `attachment`, `pdf` or `files`.
    #[serde(
        alias = "document",
        alias = "attachment",
        alias = "pdf",
        alias = "files"
    )]
    File,
    /// Also taken as `audio` or `voice_message`.
    #[serde(alias = "audio", alias = "voice_message")]
    Voice,
}

impl AttachmentKind {
    /// The `attachment` field of the attachment line.
    pub fn audit_name(self) -> &'static str {
        match self {
            AttachmentKind::Image => "image",
            AttachmentKind::File => "file",
            AttachmentKind::Voice => "voice",
        }
    }
}

/// Why fetched attachment bytes were not handed to the AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentFailure {
    TooLarge,
    Unreadable,
}

impl AttachmentFailure {
    pub fn text(self) -> &'static str {
        match self {
            AttachmentFailure::TooLarge => ATTACHMENT_TOO_LARGE,
            AttachmentFailure::Unreadable => ATTACHMENT_UNREADABLE,
        }
    }

    pub fn outcome(self) -> &'static str {
        match self {
            AttachmentFailure::TooLarge => "too_large",
            AttachmentFailure::Unreadable => "unreadable",
        }
    }
}

/// What `read_attachment` gives for a voice message (docs/designs/speech-to-text.md, section 10).
#[derive(Debug, Clone, PartialEq)]
pub enum VoiceText {
    /// A stored transcript, with its segments and marks. The variant keeps its name from release
    /// 1; the transcript's `engine` says whether it is Whisper's or another engine's.
    Whisper(Stored),
    /// Whisper found no speech in it.
    NoSpeech,
    /// Teams' own transcript, when there is no stored one.
    Teams(Vec<Cue>),
    /// Neither.
    NotTranscribed,
}

impl VoiceText {
    /// The `outcome` of the attachment line.
    fn outcome(&self) -> &'static str {
        match self {
            VoiceText::Whisper(_) => "returned",
            VoiceText::NoSpeech => "no_speech",
            VoiceText::Teams(_) => "returned_teams",
            VoiceText::NotTranscribed => "not_transcribed",
        }
    }
}

/// How a file is read for the AI: its own bytes, the PDF Graph converts it to, or a video's bytes
/// (under [`MAX_VIDEO_DOWNLOAD`] instead of [`MAX_FILE_DOWNLOAD`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileWay {
    Bytes,
    Pdf,
    Video,
}

/// What `prepare` made of a file's bytes for [`Gateway::file`].
#[derive(Debug)]
pub struct Prepared<T> {
    pub content: T,
    /// A video's sound as an ADTS AAC stream the speech-to-text engines take, when it has one
    /// IronTeams can send and the caller wants its text; `None` for every other file.
    pub sound: Option<Vec<u8>>,
}

/// What a video's sound gave, next to its pictures.
#[derive(Debug, Clone, PartialEq)]
pub enum Speech {
    /// A transcript of any engine (`status` `no_speech` when it found none): stored before, or
    /// made now (`made_now`).
    Text { transcript: Stored, made_now: bool },
    /// No transcript is stored, and the caller did not ask for one.
    NotTranscribed,
    /// The engine of Settings is not set up ([`sound_not_ready`]), or it gave no transcript (a
    /// fixed text).
    Failed(String),
}

/// Why a file was not handed to the AI: the attachment line's outcome and the text returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFailure {
    pub outcome: &'static str,
    pub text: String,
}

/// An opened attachment and what its header line names: never more of the message than that.
#[derive(Debug)]
pub struct Opened<T> {
    pub content: T,
    /// The name the message gives it (an image's title or alt text), if any. Written by the
    /// sender: data, like the message text.
    pub name: Option<String>,
    pub sender_name: String,
    pub sender_mri: String,
    pub sent_ms: i64,
}

/// The images of a message in the order `read_chat` numbers them (from 1): every picture of its
/// body, whatever its host, then its attached picture files on OneDrive or SharePoint (a
/// screenshot sent as a file), as the chat draws them inline. An AMS picture and such a file can
/// be opened.
pub fn images_of(m: &Message) -> Vec<ImageRef> {
    let mut out = image_refs(&m.content);
    for f in &m.files {
        if !is_picture_file(f) || out.iter().any(|i| i.url == f.url) {
            continue;
        }
        if let Some(mut r) = shared_file_ref(&f.url) {
            r.name = Some(f.name.clone()).filter(|n| !n.trim().is_empty());
            out.push(r);
        }
    }
    out
}

/// A file of a message that [`images_of`] lists as a picture: a decodable picture on OneDrive or
/// SharePoint.
fn is_picture_file(f: &FileRef) -> bool {
    is_previewable_file(&f.name, &f.file_type, &f.url)
}

/// The files of a message that are not listed as pictures, in order.
pub fn files_of(m: &Message) -> Vec<&FileRef> {
    m.files.iter().filter(|f| !is_picture_file(f)).collect()
}

/// The send time a message id names: 1 to 20 ASCII digits (Teams message ids are times in
/// milliseconds). `None` for anything else, which no message has.
fn message_time(id: &str) -> Option<i64> {
    if !(1..=MAX_ROOT_LEN).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

/// How many pages of a conversation `read_meeting_transcript` reads to find a finished
/// recording, and how many messages each page holds.
pub const TRANSCRIPT_PAGES: usize = 5;
const TRANSCRIPT_PAGE: u32 = 200;

/// The conversation announced no finished recording and nothing in progress.
pub const NO_MEETING_RECORDING: &str = "This chat has no finished meeting recording or transcript. Teams posts one in the meeting chat a few minutes after a recorded or transcribed meeting ends.";
/// A transcript or a recording was started, but Teams has not posted the finished one yet.
pub const MEETING_TRANSCRIPT_NOT_READY: &str = "Teams has not finished saving this meeting's recording and transcript yet. Try again a few minutes after the meeting ends.";
/// The recording has no transcript.
pub const NO_MEETING_TRANSCRIPT: &str =
    "This meeting recording has no transcript: nobody turned on transcription in the meeting.";
/// SharePoint refused the transcript (or the recording is not on SharePoint).
pub const MEETING_TRANSCRIPT_NO_ACCESS: &str = "This account cannot open the meeting's transcript. Teams lets only the people the recording is shared with read it, usually the organizer and the people invited.";
/// The recording or its transcript is gone.
pub const MEETING_TRANSCRIPT_GONE: &str = "Teams no longer has this meeting recording or its transcript: it may have expired or been deleted.";

/// `read_meeting_transcript` named a message that is not a finished recording.
pub fn not_a_recording(message_id: &str, recordings: &[&str]) -> String {
    let named: String = message_id.chars().take(40).collect();
    format!(
        "Message {named} is not a finished meeting recording in this chat. The finished recordings here are messages {}.",
        recordings.join(", ")
    )
}

/// The finished recording a message announces (status `Success`), from a message that is still
/// there.
fn finished_recording(m: &Message) -> Option<ChatRecording> {
    if m.deleted || !m.is_chat_content() {
        return None;
    }
    parse_recording_message(&m.message_type, &m.content)
}

/// Teams' transcript of one meeting recording.
#[derive(Debug, Clone, PartialEq)]
pub struct MeetingTranscript {
    /// The recording's file name without `.mp4` (often the meeting title and a time).
    pub title: String,
    /// The chat message that announced the finished recording.
    pub message_id: String,
    pub posted_ms: i64,
    /// When the recording started: the first message of the same recording.
    pub started_ms: Option<i64>,
    pub duration_ms: Option<i64>,
    /// Speaker, offset from the start of the recording, and text.
    pub cues: Vec<Cue>,
}

/// A search the gateway runs.
pub struct SearchRequest<'a> {
    pub query: &'a str,
    /// Only in this chat (its permit).
    pub in_chat: Option<&'a Permit>,
    /// Only messages from this person (their id).
    pub from_mri: Option<&'a str>,
    pub limit: usize,
}

/// The account's chats and channels as last listed, for the footer: keys only, nothing about
/// their content.
#[derive(Default)]
struct ConversationIndex {
    keys: BTreeSet<String>,
    capped: bool,
    fetched_ms: Option<i64>,
}

pub struct Gateway {
    backend: Arc<dyn Backend>,
    reader: PolicyReader,
    scope: ScopeId,
    audit: Audit,
    self_mri: String,
    display_name: String,
    index: tokio::sync::Mutex<ConversationIndex>,
    /// Display names by MRI, for naming 1:1 chats that have no topic. In memory only.
    names: Mutex<HashMap<String, String>>,
    /// The account had an entry in the old allow list (see [`Gateway::nothing_enabled_note`]).
    legacy_notice: bool,
}

/// True for no text, or only blanks.
fn is_blank(s: Option<&str>) -> bool {
    s.is_none_or(|s| s.trim().is_empty())
}

/// A display name for a title line: one line, trimmed, at most 80 characters.
fn clean_name(name: &str) -> String {
    let flat: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    flat.trim().chars().take(80).collect()
}

/// The chat or channel a conversation id names (a channel thread names its channel), if it names
/// one: not an unknown kind, not a malformed id.
fn conversation_of(id: &str) -> Option<Resource> {
    Resource::from_conversation_id(id).ok()
}

/// What a conversation id a caller named resolves to: its chat or channel, and for a channel
/// thread (`<channel>;messageid=<root>`) the root message id. `None` for every id the tools
/// refuse with [`REFUSAL`]: an unknown kind, a malformed id, a thread suffix on a chat (chats
/// have no threads), and a suffix that is not exactly one `;messageid=` and 1 to 20 digits.
fn resolve(raw_id: &str) -> Option<(Resource, Option<String>)> {
    let id = raw_id.trim();
    let (root, thread) = match id.split_once(";messageid=") {
        Some((root, n)) => (root, Some(n)),
        None => (id, None),
    };
    let resource = Resource::from_conversation_id(root).ok()?;
    match thread {
        None => Some((resource, None)),
        Some(n)
            if matches!(resource, Resource::Channel(_))
                && (1..=MAX_ROOT_LEN).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Some((resource, Some(n.to_string())))
        }
        Some(_) => None,
    }
}

/// Whether a tool whose gate names `gate` may take a resource of kind `kind`: the same kind, or
/// a channel for a chat tool (the conversation tools serve both). Whether the channel allows the
/// need is `decide`'s to say.
fn fits(gate: ResourceKind, kind: ResourceKind) -> bool {
    gate == kind || (gate == ResourceKind::Chat && kind == ResourceKind::Channel)
}

/// The only thing a reply permit may send: a text in a chat that quotes the message it answers,
/// with no files, mentions, subject line or importance.
fn is_plain_reply(resource: &Resource, action: &Action) -> bool {
    matches!(resource, Resource::Chat(_))
        && matches!(
            action,
            Action::Message {
                quote: Some(_),
                subject: None,
                importance: Importance::Standard,
                files,
                mentions,
                ..
            } if files.is_empty() && mentions.is_empty()
        )
}

/// The meeting a calendar event names: its meeting chat (from the join link, with the series
/// master's link for an occurrence). `None` for an event with no Teams chat: an appointment, a
/// meeting joined by a `/meet/<code>` link, or a link of another service.
fn meeting_of(e: &Event) -> Option<Resource> {
    let thread = calendar::meeting_chat_thread_id(e.join_url.as_deref()?)?;
    Resource::meeting(&thread).ok()
}

/// A caller's id as the access log hashes it when it names no conversation.
fn shown(raw_id: &str) -> String {
    raw_id.trim().chars().take(512).collect()
}

fn ids_of(r: &Resource) -> Vec<String> {
    match r {
        Resource::Chat(k) | Resource::Channel(k) | Resource::Meeting(k) => vec![k.clone()],
        _ => vec![],
    }
}

impl Gateway {
    pub fn new(
        backend: Arc<dyn Backend>,
        reader: PolicyReader,
        scope: ScopeId,
        audit: Audit,
        self_mri: String,
        display_name: String,
    ) -> Gateway {
        Gateway {
            backend,
            reader,
            scope,
            audit,
            self_mri,
            display_name,
            index: tokio::sync::Mutex::new(ConversationIndex::default()),
            names: Mutex::new(HashMap::new()),
            legacy_notice: false,
        }
    }

    /// Turns on [`Gateway::nothing_enabled_note`]: for an account that the old allow list named.
    pub fn with_legacy_notice(mut self, on: bool) -> Gateway {
        self.legacy_notice = on;
        self
    }

    /// Signs in with the saved session of `label` and builds the gateway. The app's own config is
    /// never written, and neither is the token: a refreshed one stays in memory.
    pub async fn connect(
        paths: &session::Paths,
        label: &str,
        server_version: &str,
    ) -> anyhow::Result<Gateway> {
        let started = std::time::Instant::now();
        let mut cfg = paths
            .load_config()
            .inspect_err(|err| tracing::warn!(%err, "mcp: cannot load the app config"))?;
        cfg.switch_account(label).inspect_err(|_| {
            tracing::warn!("mcp: the account to serve is not in the app config");
        })?;
        let stored = session::stored_session(&cfg)
            .inspect_err(|err| tracing::warn!(%err, "mcp: cannot read the saved session"))?;
        if stored.is_none() {
            tracing::warn!("mcp: the account to serve is not signed in");
        }
        let sess = stored.with_context(|| {
            format!("account {label:?} is not signed in; sign in with IronTeams first")
        })?;
        let client = Arc::new(Client::resume(sess).await.inspect_err(|e| {
            tracing::warn!(kind = ?service_error(e), "mcp: signing in with the saved session failed");
        })?);
        let self_mri = match cfg.self_mri.clone() {
            Some(m) => m,
            None => client.self_mri().await.inspect_err(|e| {
                tracing::warn!(kind = ?service_error(e), "mcp: reading the own user id failed");
            })?,
        };
        let scope = ScopeId::from_identity(label, &cfg.tenant, &self_mri)
            .with_context(|| format!("account {label:?} has no organization user id"))?;
        let had_legacy_entry = legacy_allowed_accounts(&paths.config_dir)
            .iter()
            .any(|l| l == label);
        let gw = Gateway::new(
            Arc::new(Live {
                client,
                transcripts: Some(paths.transcripts_path_for(&cfg)),
                transcriber: Transcriber::new(
                    paths.config_dir.clone(),
                    paths.data_dir.clone(),
                    Some(paths.transcripts_path_for(&cfg)),
                ),
                config_dir: paths.config_dir.clone(),
            }),
            PolicyReader::new(file_path(&paths.config_dir)),
            scope,
            Audit::new(&paths.data_dir, label, server_version),
            self_mri,
            cfg.display_name.clone().unwrap_or_default(),
        )
        .with_legacy_notice(had_legacy_entry);
        // Read the account's conversation list once at start. A failure is not fatal: the
        // footer count is read again on first use.
        if let Err(err) = gw.refresh_index(true).await {
            tracing::warn!(%err, "mcp: the first conversation list could not be read");
        }
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            legacy_entry = had_legacy_entry,
            "mcp: gateway connected"
        );
        Ok(gw)
    }

    pub fn self_mri(&self) -> &str {
        &self.self_mri
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    pub fn audit(&self) -> &Audit {
        &self.audit
    }

    /// The account and tenant this server works for, and its signed-in user.
    pub fn scope(&self) -> &ScopeId {
        &self.scope
    }

    /// The data directory: the access log's folder.
    pub fn data_dir(&self) -> &Path {
        self.audit.path().parent().unwrap_or(Path::new("."))
    }

    /// For the start-up message: how many conversations the account has enabled now, or `None`
    /// when the settings could not be read.
    pub fn enabled_count(&self) -> Option<usize> {
        let p = self.reader.snapshot();
        if p.unreadable_reason().is_some() {
            return None;
        }
        Some(p.scope(&self.scope).map_or(0, |s| s.conversations.len()))
    }

    /// The sentence the list tools put before their footer: `Some` only for an account that had
    /// an entry in the old allow list, while the settings can be read and the account has no
    /// enabled conversation (no scope, or an empty one).
    pub fn nothing_enabled_note(&self) -> Option<&'static str> {
        if !self.legacy_notice {
            return None;
        }
        let p = self.reader.snapshot();
        (p.unreadable_reason().is_none()
            && p.scope(&self.scope)
                .is_none_or(|s| s.conversations.is_empty()))
        .then_some(NOTHING_ENABLED)
    }

    // ---- logging ----

    fn log(
        &self,
        tool: &str,
        decision: Decision,
        generation: u64,
        ids: &[String],
    ) -> Result<(), String> {
        self.log_timed(tool, decision, generation, ids, None)
    }

    /// [`Gateway::log`] with the call's duration when it is known (a list call ends with it).
    /// The tracing line names the tool, the decision and how many conversations: never an id, an
    /// argument or a result.
    fn log_timed(
        &self,
        tool: &str,
        decision: Decision,
        generation: u64,
        ids: &[String],
        elapsed_ms: Option<u64>,
    ) -> Result<(), String> {
        let outcome = if decision.is_allowed() {
            "ok"
        } else {
            "denied"
        };
        tracing::info!(
            tool,
            outcome,
            decision = decision.audit_name(),
            conversations = ids.len(),
            generation,
            elapsed_ms,
            "mcp: tool call"
        );
        self.audit
            .record_access(now_ms(), tool, decision, generation, ids)
            .map_err(|e| {
                eprintln!(
                    "ironteams mcp: could not write {}: {e}",
                    self.audit.path().display()
                );
                tracing::warn!(err = %e, tool, "mcp: could not write the access log, call refused");
                REFUSAL_LOG.to_string()
            })
    }

    // ---- permits ----

    /// The permit for a tool that works on one resource. Decides, logs the decision, and refuses
    /// with the fixed text when it is not allowed. `tool` must be in `TOOL_GATES` and `resource`
    /// of the kind it names (a chat tool also takes a channel, see [`fits`]; for `send_draft`,
    /// the kind the draft froze).
    pub fn permit(&self, tool: &'static str, resource: Resource) -> Result<Permit, String> {
        let need = match gate_of(tool) {
            Some(Gate::Resource { kind, need }) if fits(kind, resource.kind()) => need,
            Some(Gate::FromDraft)
                if matches!(
                    resource.kind(),
                    ResourceKind::Chat
                        | ResourceKind::Channel
                        | ResourceKind::Meeting
                        | ResourceKind::SelfStatus
                ) =>
            {
                Need::Draft
            }
            // A tool missing from the table, or asking for the wrong kind: a bug, never a grant.
            _ => {
                self.log(
                    tool,
                    Decision::Blocked,
                    self.reader.snapshot().generation,
                    &[],
                )?;
                return Err(REFUSAL.to_string());
            }
        };
        self.decide_and_log(tool, resource, need)
    }

    /// Decides `need` on `resource` from the policy as it is now, logs the decision and refuses
    /// with the fixed text when it is not allowed.
    fn decide_and_log(
        &self,
        tool: &'static str,
        resource: Resource,
        need: Need,
    ) -> Result<Permit, String> {
        let policy = self.reader.snapshot();
        let decision = decide(&policy, &self.scope, &resource, need);
        self.log(tool, decision, policy.generation, &ids_of(&resource))?;
        match decision.refusal(resource.kind()) {
            Some(text) => Err(text.to_string()),
            None => Ok(Permit {
                tool,
                resource,
                need,
                thread: None,
            }),
        }
    }

    /// The permit for a tool that works on the conversation a caller named: a chat, a channel,
    /// or a thread of a channel (decided and logged as the channel; the permit remembers the
    /// thread for the fetch). A blocked, unknown or malformed id and a bad thread suffix all give
    /// the same refusal.
    pub fn conversation(&self, tool: &'static str, raw_id: &str) -> Result<Permit, String> {
        match resolve(raw_id) {
            Some((r, thread)) => {
                let permit = self.permit(tool, r)?;
                Ok(Permit { thread, ..permit })
            }
            None => self.refuse_conversation(tool, &[shown(raw_id)]),
        }
    }

    /// Refuses a conversation the caller named without deciding it: the pause or unreadable
    /// text when the session is not live, else [`REFUSAL`]. Logged with `ids`.
    fn refuse_conversation(&self, tool: &'static str, ids: &[String]) -> Result<Permit, String> {
        let policy = self.reader.snapshot();
        let session = decide_session(&policy, &self.scope);
        let (decision, text) = match session.refusal(ResourceKind::Chat) {
            Some(t) => (session, t),
            None => (Decision::Blocked, REFUSAL),
        };
        self.log(tool, decision, policy.generation, ids)?;
        Err(text.to_string())
    }

    /// The permit for a tool that works on a chat only (`draft_mark_read`): a channel or a
    /// channel thread, any other kind of id and a malformed one are refused like a blocked chat,
    /// before anything is decided.
    pub fn chat_conversation(&self, tool: &'static str, raw_id: &str) -> Result<Permit, String> {
        match resolve(raw_id) {
            Some((r @ Resource::Chat(_), _)) => self.permit(tool, r),
            Some((r, _)) => self.refuse_conversation(tool, &ids_of(&r)),
            None => self.refuse_conversation(tool, &[shown(raw_id)]),
        }
    }

    /// The permit to open the attachments of the conversation a caller named
    /// (`read_attachment`): a chat, a channel or a channel thread (decided and logged as its
    /// channel, the permit remembers the thread for the fetch). Any other kind of id, and a
    /// malformed one, is refused like a blocked chat before it is decided.
    pub fn attachments_conversation(
        &self,
        tool: &'static str,
        raw_id: &str,
    ) -> Result<Permit, String> {
        match resolve(raw_id) {
            Some((r @ (Resource::Chat(_) | Resource::Channel(_)), thread)) => {
                let permit = self.permit(tool, r)?;
                Ok(Permit { thread, ..permit })
            }
            Some((r, _)) => self.refuse_conversation(tool, &ids_of(&r)),
            None => self.refuse_conversation(tool, &[shown(raw_id)]),
        }
    }

    /// Whether the AI may open the attachments of this conversation now: a chat or a channel
    /// whose level and attachments switch allow it. What `read_chat` says next to the
    /// attachments it lists.
    pub fn attachments_shared(&self, r: &Resource) -> bool {
        matches!(r, Resource::Chat(_) | Resource::Channel(_))
            && self.allows_now(r, Need::Attachments)
    }

    /// The permit for the conversation a caller named inside a call (a search filter), from the
    /// call's snapshot. A refusal is logged as the call's one line; it names nothing about the
    /// conversation and is the same text as for an unknown id.
    pub fn call_conversation(&self, call: &Call, raw_id: &str) -> Result<Permit, String> {
        let resolved = resolve(raw_id);
        let shown: String = raw_id.trim().chars().take(512).collect();
        let ids = resolved
            .as_ref()
            .map_or_else(|| vec![shown], |(r, _)| ids_of(r));
        let permit = resolved.and_then(|(r, thread)| {
            self.call_permit(call, r)
                .map(|permit| Permit { thread, ..permit })
        });
        match permit {
            Some(p) => Ok(p),
            None => {
                self.log(call.tool, Decision::Blocked, call.policy.generation, &ids)?;
                Err(REFUSAL.to_string())
            }
        }
    }

    /// Starts a call that lists conversations or touches none of its own. Refuses (and logs) when
    /// the session is paused or the settings cannot be read.
    pub fn begin(&self, tool: &'static str) -> Result<Call, String> {
        let policy = self.reader.snapshot();
        let decision = decide_session(&policy, &self.scope);
        if let Some(text) = decision.refusal(ResourceKind::Chat) {
            self.log(tool, decision, policy.generation, &[])?;
            return Err(text.to_string());
        }
        Ok(Call {
            tool,
            policy,
            started: std::time::Instant::now(),
        })
    }

    /// Ends a call: writes its access line with the conversations whose content it returned.
    /// An error means the line could not be written, and the content must not be returned.
    pub fn finish(&self, call: Call, ids: &[String]) -> Result<(), String> {
        let elapsed_ms = call.started.elapsed().as_millis() as u64;
        self.log_timed(
            call.tool,
            Decision::Allowed,
            call.policy.generation,
            ids,
            Some(elapsed_ms),
        )
    }

    /// The permit for one conversation inside a call, from the call's snapshot. `None` when it
    /// is not allowed. Not logged by itself: the call's line names what was returned.
    pub fn call_permit(&self, call: &Call, resource: Resource) -> Option<Permit> {
        let need = match gate_of(call.tool) {
            Some(Gate::Resource { kind, need }) if fits(kind, resource.kind()) => need,
            _ => return None,
        };
        decide(&call.policy, &self.scope, &resource, need)
            .is_allowed()
            .then_some(Permit {
                tool: call.tool,
                resource,
                need,
                thread: None,
            })
    }

    /// True when the policy as it is now still allows `resource` for `need`.
    pub fn allows_now(&self, resource: &Resource, need: Need) -> bool {
        decide(&self.reader.snapshot(), &self.scope, resource, need).is_allowed()
    }

    /// Checks a permit against the policy as it is now. A permit that no longer holds is logged
    /// (best effort) and refused with the fixed text.
    fn ensure(&self, p: &Permit) -> Result<(), String> {
        let policy = self.reader.snapshot();
        let decision = decide(&policy, &self.scope, &p.resource, p.need);
        match decision.refusal(p.resource.kind()) {
            None => Ok(()),
            Some(text) => {
                let _ = self.log(p.tool, decision, policy.generation, &ids_of(&p.resource));
                Err(text.to_string())
            }
        }
    }

    /// Runs a fetch for a permit: checked before, and again after, so content fetched while the
    /// setting changed is dropped.
    async fn read<T>(
        &self,
        p: &Permit,
        fetch: impl Future<Output = BResult<T>>,
    ) -> Result<T, String> {
        self.ensure(p)?;
        let got = fetch.await;
        self.ensure(p)?;
        got.map_err(|e| e.text().to_string())
    }

    fn need_resource(p: &Permit, kind: ResourceKind) -> Result<(), String> {
        if p.resource.kind() == kind {
            Ok(())
        } else {
            Err(REFUSAL.to_string())
        }
    }

    // ---- one conversation ----

    /// The messages of the permit's chat or channel, or of the channel thread it names.
    pub async fn messages(
        &self,
        p: &Permit,
        before_ms: Option<i64>,
        n: u32,
    ) -> Result<HistoryPage, String> {
        let id = p.fetch_id().ok_or_else(|| REFUSAL.to_string())?;
        self.read(p, self.backend.messages(&id, before_ms, n)).await
    }

    /// The user's scheduled messages in the permit's chat, soonest first.
    pub async fn scheduled(
        &self,
        p: &Permit,
    ) -> Result<Vec<teams_proto::scheduled::ScheduledMessage>, String> {
        let id = p.chat_id().ok_or_else(|| REFUSAL.to_string())?.to_string();
        let mut all = self.read(p, self.backend.scheduled()).await?;
        all.retain(|m| m.conversation_id == id);
        all.sort_by_key(|m| m.send_at_ms);
        Ok(all)
    }

    pub async fn thread_members(
        &self,
        p: &Permit,
    ) -> Result<(Vec<String>, Option<String>), String> {
        let id = p.chat_id().ok_or_else(|| REFUSAL.to_string())?;
        self.read(p, self.backend.thread_members(id)).await
    }

    /// The team and channel names of the permit's channel (`(team, channel)`), for a draft's
    /// preview. `Ok(None)` when Teams' list does not hold it or cannot be read: the preview then
    /// names the channel by its id.
    pub async fn channel_names(&self, p: &Permit) -> Result<Option<(String, String)>, String> {
        let Resource::Channel(key) = &p.resource else {
            return Err(REFUSAL.to_string());
        };
        let names = self
            .read(p, async { Ok(self.backend.channel_names(key).await) })
            .await?;
        Ok(names
            .ok()
            .flatten()
            .map(|(team, channel)| (clean_name(&team), clean_name(&channel))))
    }

    /// The display names of people a draft mentions (`mris`), under the draft's permit: names
    /// already seen as senders, then Teams' short profiles for the rest in one request. A person
    /// nobody knows is left out; a failed request is not an error.
    pub async fn mention_names(
        &self,
        p: &Permit,
        mris: &[String],
    ) -> Result<HashMap<String, String>, String> {
        self.ensure(p)?;
        let missing: Vec<String> = {
            let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
            mris.iter()
                .filter(|m| !names.contains_key(*m))
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        if !missing.is_empty()
            && let Ok(found) = self.backend.display_names(&missing).await
        {
            for (mri, name) in found {
                self.remember(&mri, &name);
            }
        }
        self.ensure(p)?;
        let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        Ok(mris
            .iter()
            .filter_map(|m| names.get(m).map(|n| (m.clone(), n.clone())))
            .collect())
    }

    // ---- watches ----

    /// The check before a watch (`watch_conversation`) polls its chat or channel: `Need::Read`
    /// decided on the policy as it is now. A decision that is not allowed is logged (best effort)
    /// and stops the watch. An allowed one writes its access line only when `log` is true: the
    /// caller keeps it to one line per watch per minute. When that line cannot be written the
    /// poll is skipped (fail closed). Any resource but a chat or a channel stops.
    pub fn watch_check(&self, resource: &Resource, log: bool) -> WatchCheck {
        if !matches!(resource, Resource::Chat(_) | Resource::Channel(_)) {
            return WatchCheck::Stop;
        }
        let policy = self.reader.snapshot();
        let decision = decide(&policy, &self.scope, resource, Need::Read);
        let ids = ids_of(resource);
        if !decision.is_allowed() {
            let _ = self.log(WATCH_TOOL, decision, policy.generation, &ids);
            return WatchCheck::Stop;
        }
        if log
            && self
                .log(WATCH_TOOL, decision, policy.generation, &ids)
                .is_err()
        {
            return WatchCheck::Skip;
        }
        WatchCheck::Go(Permit {
            tool: WATCH_TOOL,
            resource: resource.clone(),
            need: Need::Read,
            thread: None,
        })
    }

    /// The title of the permit's chat or channel, for a watch's events: its topic, or for a 1:1
    /// chat the other person's name (as `list_chats` names it). Read from the account's
    /// conversation list (one request, which also refreshes the footer count). `Ok(None)` when
    /// the list cannot be read or does not hold it (it is capped at 100); `Err` with the refusal
    /// when the permit no longer holds, before or after the request.
    pub async fn conversation_title(&self, p: &Permit) -> Result<Option<String>, String> {
        let key = p
            .conversation_id()
            .ok_or_else(|| REFUSAL.to_string())?
            .to_string();
        self.ensure(p)?;
        let listed = self.backend.conversations(0, LIST_PAGE).await;
        self.ensure(p)?;
        let Ok(all) = listed else {
            return Ok(None);
        };
        self.index_from(&all).await;
        let Some(c) = all.into_iter().find(|c| {
            matches!(conversation_of(&c.id), Some(Resource::Chat(k) | Resource::Channel(k)) if k == key)
        }) else {
            return Ok(None);
        };
        if let Some(topic) = c.topic.as_deref().filter(|t| !t.trim().is_empty()) {
            return Ok(Some(clean_name(topic)));
        }
        if c.kind != ConversationKind::OneOnOne {
            return Ok(None);
        }
        if let Some(m) = &c.last_message {
            self.remember(&m.sender_mri, &m.sender_name);
        }
        let mut named = self.one_on_one_names(vec![c.id.clone()]).await;
        Ok(named.remove(&c.id))
    }

    // ---- attachments ----

    /// The chat or channel of an attachments permit: a conversation permit for
    /// `Need::Attachments`, nothing else.
    fn attachment_chat(p: &Permit) -> Result<&str, String> {
        match p.conversation_id() {
            Some(key) if p.need == Need::Attachments => Ok(key),
            _ => Err(REFUSAL.to_string()),
        }
    }

    /// What the fetch of an attachments permit's message page asks Teams for: the chat, the
    /// channel, or the channel thread the caller named.
    fn attachment_fetch(p: &Permit) -> Result<String, String> {
        Self::attachment_chat(p)?;
        p.fetch_id().ok_or_else(|| REFUSAL.to_string())
    }

    /// Writes the attachment line of a call. An error means it could not be written, and nothing
    /// may be returned.
    fn attachment_row(
        &self,
        kind: AttachmentKind,
        chat: &str,
        message_id: &str,
        size: usize,
        outcome: &str,
    ) -> Result<(), String> {
        let message: String = message_id.chars().take(512).collect();
        tracing::info!(
            kind = kind.audit_name(),
            size,
            outcome,
            "mcp: attachment call"
        );
        self.audit
            .record_attachment(now_ms(), kind.audit_name(), size, chat, &message, outcome)
            .map_err(|e| {
                eprintln!(
                    "ironteams mcp: could not write {}: {e}",
                    self.audit.path().display()
                );
                tracing::warn!(err = %e, "mcp: could not write the attachment access log, call refused");
                REFUSAL_LOG.to_string()
            })
    }

    /// Logs an attachment call that returns `text` instead of the attachment.
    fn attachment_refused<R>(
        &self,
        kind: AttachmentKind,
        chat: &str,
        message_id: &str,
        size: usize,
        outcome: &str,
        text: &str,
    ) -> Result<R, String> {
        self.attachment_row(kind, chat, message_id, size, outcome)?;
        Err(text.to_string())
    }

    /// Opens file `index` (from 1, as `read_chat` numbers them) of message `message_id` in the
    /// permit's chat, channel or channel thread, the same way as [`Gateway::image`]:
    ///
    /// 1. the message is fetched by the gateway itself, and the file is looked up in it;
    /// 2. only a file on OneDrive or SharePoint is read, through Graph with the account's own
    ///    token; `way` decides first (from its name and type) whether it is read as it is, as the
    ///    PDF Graph converts it to, or not at all (its text is returned, nothing is downloaded);
    /// 3. the download is capped at [`MAX_FILE_DOWNLOAD`] bytes ([`MAX_VIDEO_DOWNLOAD`] for a
    ///    video);
    /// 4. `prepare` runs off the async threads, for at most [`PREPARE_TIMEOUT`];
    /// 5. for a video whose sound `prepare` handed back: its stored transcript (any engine),
    ///    else, only when `transcribe` is true, the engine of the user's Settings on that sound
    ///    (stored under [`sound_key`] of the file's address); an engine not set up or failing
    ///    still returns the pictures, with [`Speech::Failed`];
    /// 6. the permit is checked before the download, after it, after `prepare`, and before and
    ///    after each transcript step;
    /// 7. every outcome writes one attachment line (`transcribed` when the engine ran); when it
    ///    cannot be written nothing is returned.
    pub async fn file<T, W, F>(
        &self,
        p: &Permit,
        message_id: &str,
        index: u32,
        way: W,
        transcribe: bool,
        prepare: F,
    ) -> Result<Opened<(T, Option<Speech>)>, String>
    where
        T: Send + 'static,
        W: FnOnce(&FileRef) -> Result<FileWay, String> + Send,
        F: FnOnce(&FileRef, Vec<u8>) -> Result<Prepared<T>, FileFailure> + Send + 'static,
    {
        let kind = AttachmentKind::File;
        let chat = Self::attachment_chat(p)?;
        let fetch = Self::attachment_fetch(p)?;
        let Some(at) = message_time(message_id) else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_message(message_id),
            );
        };
        let fetched = self
            .read(
                p,
                self.backend
                    .messages(&fetch, Some(at.saturating_add(FIND_MARGIN_MS)), FIND_PAGE),
            )
            .await;
        let page = match fetched {
            Ok(page) => page,
            Err(text) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    0,
                    self.failed_or_refused(p),
                    text.as_str(),
                );
            }
        };
        let Some(m) = page
            .messages
            .iter()
            .find(|m| m.id == message_id && m.is_chat_content() && !m.deleted)
        else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_message(message_id),
            );
        };
        let Some(file) = (index as usize).checked_sub(1).and_then(|i| m.files.get(i)) else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_such_attachment(m, kind, index),
            );
        };
        if !is_sharepoint_url(&file.url) {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "not_sharepoint",
                ATTACHMENT_OUTSIDE,
            );
        }
        let how = match way(file) {
            Ok(how) => how,
            Err(text) => {
                return self.attachment_refused(kind, chat, message_id, 0, "unsupported", &text);
            }
        };
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", text.as_str());
        }
        let (cap, too_large) = if how == FileWay::Video {
            (MAX_VIDEO_DOWNLOAD, VIDEO_TOO_LARGE)
        } else {
            (MAX_FILE_DOWNLOAD, ATTACHMENT_TOO_LARGE)
        };
        let got = self
            .backend
            .shared_file(&file.url, cap, how == FileWay::Pdf)
            .await;
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", text.as_str());
        }
        let bytes = match got {
            Ok(b) if b.len() <= cap => b,
            Ok(b) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    b.len(),
                    "too_large",
                    too_large,
                );
            }
            Err(ServiceError::TooLarge) => {
                return self.attachment_refused(kind, chat, message_id, 0, "too_large", too_large);
            }
            Err(ServiceError::NotFound | ServiceError::NotAllowed) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    0,
                    "missing",
                    ATTACHMENT_GONE,
                );
            }
            Err(e) => {
                return self.attachment_refused(kind, chat, message_id, 0, "failed", e.text());
            }
        };
        let size = bytes.len();
        // Pages drawn and frames decoded take CPU: off the async threads, under a time limit. The
        // video reader stops itself well before it (`files::video`).
        let named = file.clone();
        let job = tokio::task::spawn_blocking(move || prepare(&named, bytes));
        let prepared = match tokio::time::timeout(PREPARE_TIMEOUT, job).await {
            Ok(Ok(Ok(prepared))) => prepared,
            Ok(Ok(Err(f))) => {
                return self.attachment_refused(kind, chat, message_id, size, f.outcome, &f.text);
            }
            Ok(Err(err)) => {
                tracing::warn!(%err, "mcp: reading a file failed");
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    size,
                    "unreadable",
                    ATTACHMENT_UNREADABLE,
                );
            }
            Err(_) => {
                tracing::warn!("mcp: reading a file passed its time limit");
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    size,
                    "timed_out",
                    ATTACHMENT_TOO_SLOW,
                );
            }
        };
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, size, "refused", text.as_str());
        }
        let speech = match prepared.sound {
            Some(sound) => match self.speech(p, &file.url, sound, transcribe).await {
                Ok(speech) => Some(speech),
                Err(text) => {
                    return self.attachment_refused(kind, chat, message_id, size, "refused", &text);
                }
            },
            None => None,
        };
        let outcome = match &speech {
            Some(Speech::Text { made_now: true, .. }) => "transcribed",
            _ => "returned",
        };
        // Checked once more right before the content goes out.
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, size, "refused", text.as_str());
        }
        self.attachment_row(kind, chat, message_id, size, outcome)?;
        Ok(Opened {
            content: (prepared.content, speech),
            name: Some(file.name.clone()).filter(|n| !n.trim().is_empty()),
            sender_name: m.sender_name.clone(),
            sender_mri: m.sender_mri.clone(),
            sent_ms: m.compose_ms,
        })
    }

    /// The text of a video's `sound`: the transcript stored under [`sound_key`] of its `url`, else
    /// (when `transcribe`) the engine of Settings now, else [`Speech::NotTranscribed`]. The permit
    /// is checked before and after each step; `Err` is the refusal when it no longer holds.
    async fn speech(
        &self,
        p: &Permit,
        url: &str,
        sound: Vec<u8>,
        transcribe: bool,
    ) -> Result<Speech, String> {
        let key = sound_key(url);
        self.ensure(p)?;
        let stored = self.backend.voice_transcript(&key).await;
        self.ensure(p)?;
        match stored {
            Ok(Some(t)) => {
                return Ok(Speech::Text {
                    transcript: t,
                    made_now: false,
                });
            }
            Ok(None) if !transcribe => return Ok(Speech::NotTranscribed),
            Ok(None) => {}
            Err(e) => return Ok(Speech::Failed(e.text().to_string())),
        }
        let job = self.backend.transcribe_sound(&key, sound).await;
        self.ensure(p)?;
        Ok(match job {
            Ok(Transcription::Done(t)) => Speech::Text {
                transcript: t,
                made_now: true,
            },
            Ok(Transcription::NotReady(n)) => Speech::Failed(sound_not_ready(n)),
            Ok(Transcription::Failed(text)) if text == transcribe::CLIP_TOO_LONG => {
                Speech::Failed(SOUND_TOO_LONG.to_string())
            }
            Ok(Transcription::Failed(text)) => Speech::Failed(text.to_string()),
            Err(e) => Speech::Failed(e.text().to_string()),
        })
    }

    /// Opens image `index` (from 1, as `read_chat` numbers them) of message `message_id` in the
    /// permit's chat, channel or channel thread (a reply is found by naming its thread), and hands its bytes to `prepare` (decode, scale, encode) before anything is
    /// returned:
    ///
    /// 1. the message is fetched by the gateway itself, from the conversation the permit is for, and the
    ///    image is looked up in it; nothing about it comes from the caller;
    /// 2. only an image on an AMS host, or a picture file of the message on OneDrive or
    ///    SharePoint (read through Graph), is fetched; the download is capped at
    ///    [`MAX_IMAGE_DOWNLOAD`] bytes (by the backend and again here);
    /// 3. the permit is checked before each fetch, after it, and again after `prepare`, so a
    ///    setting changed during the call drops the image;
    /// 4. a missing message, a number out of range, any other host and an image Teams
    ///    does not have all return [`REFUSAL`], the text of a blocked chat;
    /// 5. every outcome writes an attachment line (hashes, the kind, the bytes read, the
    ///    outcome); when it cannot be written nothing is returned.
    pub async fn image<T, F>(
        &self,
        p: &Permit,
        message_id: &str,
        index: u32,
        prepare: F,
    ) -> Result<Opened<T>, String>
    where
        T: Send,
        F: FnOnce(&[u8]) -> Result<T, AttachmentFailure> + Send,
    {
        let kind = AttachmentKind::Image;
        let chat = Self::attachment_chat(p)?;
        let fetch = Self::attachment_fetch(p)?;
        let Some(at) = message_time(message_id) else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_message(message_id),
            );
        };
        let fetched = self
            .read(
                p,
                self.backend
                    .messages(&fetch, Some(at.saturating_add(FIND_MARGIN_MS)), FIND_PAGE),
            )
            .await;
        let page = match fetched {
            Ok(page) => page,
            Err(text) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    0,
                    self.failed_or_refused(p),
                    text.as_str(),
                );
            }
        };
        let Some(m) = page
            .messages
            .iter()
            .find(|m| m.id == message_id && m.is_chat_content() && !m.deleted)
        else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_message(message_id),
            );
        };
        let images = images_of(m);
        let Some(image) = (index as usize).checked_sub(1).and_then(|i| images.get(i)) else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_such_attachment(m, kind, index),
            );
        };
        // A picture file on OneDrive or SharePoint: read with Graph on the account's own token.
        let shared =
            matches!(image.host, ImageHost::SharePoint(_)) && is_sharepoint_url(&image.url);
        if !shared && (image.host != ImageHost::Ams || !is_ams_url(&image.url)) {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "not_ams",
                ATTACHMENT_OUTSIDE,
            );
        }
        // AMS: the full-size view first, then the original; both on the image's own AMS host.
        let urls: Vec<String> = if shared {
            vec![image.url.clone()]
        } else {
            image
                .candidates()
                .into_iter()
                .filter(|u| is_ams_url(u))
                .collect()
        };
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", text.as_str());
        }
        let mut got: BResult<Vec<u8>> = Err(ServiceError::NotFound);
        for url in &urls {
            got = if shared {
                self.backend.shared_image(url, MAX_IMAGE_DOWNLOAD).await
            } else {
                self.backend.ams_image(url, MAX_IMAGE_DOWNLOAD).await
            };
            if !matches!(got, Err(ServiceError::NotFound | ServiceError::TooLarge)) {
                break;
            }
        }
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", text.as_str());
        }
        let bytes = match got {
            Ok(b) if b.len() <= MAX_IMAGE_DOWNLOAD => b,
            Ok(b) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    b.len(),
                    "too_large",
                    ATTACHMENT_TOO_LARGE,
                );
            }
            Err(ServiceError::TooLarge) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    0,
                    "too_large",
                    ATTACHMENT_TOO_LARGE,
                );
            }
            Err(ServiceError::NotFound | ServiceError::NotAllowed) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    0,
                    "missing",
                    ATTACHMENT_GONE,
                );
            }
            Err(e) => {
                return self.attachment_refused(kind, chat, message_id, 0, "failed", e.text());
            }
        };
        let content = match prepare(bytes.as_slice()) {
            Ok(c) => c,
            Err(f) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    bytes.len(),
                    f.outcome(),
                    f.text(),
                );
            }
        };
        // Checked once more right before the picture goes out.
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                bytes.len(),
                "refused",
                text.as_str(),
            );
        }
        self.attachment_row(kind, chat, message_id, bytes.len(), "returned")?;
        Ok(Opened {
            content,
            name: image.name.clone(),
            sender_name: m.sender_name.clone(),
            sender_mri: m.sender_mri.clone(),
            sent_ms: m.compose_ms,
        })
    }

    /// Finds voice message `index` (from 1, as `read_chat` numbers them) of message `message_id`
    /// in the permit's chat, channel or channel thread: the message fetched by the gateway itself,
    /// as for [`Gateway::image`],
    /// and the clip's AMS address. A missing or deleted message, a number out of range and a clip
    /// that is not on an AMS host write their attachment line and return [`REFUSAL`]; nothing is
    /// read for them.
    async fn voice_clip(
        &self,
        p: &Permit,
        chat: &str,
        message_id: &str,
        index: u32,
    ) -> Result<(Message, String), String> {
        let kind = AttachmentKind::Voice;
        let fetch = Self::attachment_fetch(p)?;
        let Some(at) = message_time(message_id) else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_message(message_id),
            );
        };
        let fetched = self
            .read(
                p,
                self.backend
                    .messages(&fetch, Some(at.saturating_add(FIND_MARGIN_MS)), FIND_PAGE),
            )
            .await;
        let page = match fetched {
            Ok(page) => page,
            Err(text) => {
                return self.attachment_refused(
                    kind,
                    chat,
                    message_id,
                    0,
                    self.failed_or_refused(p),
                    text.as_str(),
                );
            }
        };
        let Some(m) = page
            .messages
            .into_iter()
            .find(|m| m.id == message_id && m.is_chat_content() && !m.deleted)
        else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_message(message_id),
            );
        };
        let clips = split_voice(&m.content)
            .map(|(_, clips)| clips)
            .unwrap_or_default();
        let Some(clip) = (index as usize).checked_sub(1).and_then(|i| clips.get(i)) else {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                &no_such_attachment(&m, kind, index),
            );
        };
        if !is_ams_url(&clip.url) {
            return self.attachment_refused(
                kind,
                chat,
                message_id,
                0,
                "missing",
                ATTACHMENT_OUTSIDE,
            );
        }
        let url = clip.url.clone();
        Ok((m, url))
    }

    /// Opens voice message `index` (from 1, as `read_chat` numbers them) of message `message_id`
    /// in the permit's chat, channel or channel thread, as text (docs/designs/speech-to-text.md,
    /// section 10):
    ///
    /// 1. the message is fetched by the gateway itself, as for [`Gateway::image`]; a missing or
    ///    deleted message and a number out of range return [`REFUSAL`];
    /// 2. a clip whose address is not on an AMS host returns [`REFUSAL`] and nothing is read;
    /// 3. the stored transcript of its object id is read (a missing or unreadable file is no
    ///    transcript); `no_speech` gives [`VoiceText::NoSpeech`];
    /// 4. without one, Teams' own transcript is fetched; without that, [`VoiceText::NotTranscribed`];
    /// 5. the permit is checked before and after each read, so a switch turned off during the
    ///    call returns nothing; every outcome writes an attachment line, never the text.
    ///
    /// No engine runs here; [`Gateway::transcribe_voice`] does that.
    pub async fn voice(
        &self,
        p: &Permit,
        message_id: &str,
        index: u32,
    ) -> Result<Opened<VoiceText>, String> {
        let kind = AttachmentKind::Voice;
        let chat = Self::attachment_chat(p)?;
        let (m, url) = self.voice_clip(p, chat, message_id, index).await?;
        let object_id = teams_proto::voice::object_id(&url);
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", &text);
        }
        let stored = self.backend.voice_transcript(&object_id).await;
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", &text);
        }
        let content = match stored {
            Ok(Some(t)) if t.status == Status::NoSpeech => VoiceText::NoSpeech,
            Ok(Some(t)) => VoiceText::Whisper(t),
            Ok(None) => {
                let teams = self.backend.voice_teams_transcript(&url).await;
                if let Err(text) = self.ensure(p) {
                    return self.attachment_refused(kind, chat, message_id, 0, "refused", &text);
                }
                match teams {
                    Ok(Some(cues)) if !cues.is_empty() => VoiceText::Teams(cues),
                    // No transcript at Teams, or no such object or view there.
                    Ok(_) | Err(ServiceError::NotFound) => VoiceText::NotTranscribed,
                    Err(e) => {
                        return self.attachment_refused(
                            kind,
                            chat,
                            message_id,
                            0,
                            "failed",
                            e.text(),
                        );
                    }
                }
            }
            Err(e) => {
                return self.attachment_refused(kind, chat, message_id, 0, "failed", e.text());
            }
        };
        self.attachment_row(kind, chat, message_id, 0, content.outcome())?;
        Ok(Opened {
            content,
            name: None,
            sender_name: m.sender_name,
            sender_mri: m.sender_mri,
            sent_ms: m.compose_ms,
        })
    }

    /// `transcribe_voice`: voice message `index` of message `message_id` in the permit's chat as
    /// text (a chat, a channel or a channel thread), transcribed now when no transcript is stored (docs/mcp.md, "Voice messages"):
    ///
    /// 1. the same message fetch, clip lookup and refusals as [`Gateway::voice`];
    /// 2. a stored transcript (any engine) is returned as it is, and nothing runs;
    /// 3. otherwise the backend runs the engine of the user's Settings on the recording and stores
    ///    the result (`Backend::transcribe_voice`); an engine that is not set up gives
    ///    [`transcribe_not_ready`] and a failure its fixed text, with nothing returned;
    /// 4. the permit is checked before and after each step, so a switch turned off while the
    ///    engine ran returns nothing (the transcript may already be stored for the app);
    /// 5. every outcome writes an attachment line (`returned`, `no_speech`, `transcribed`,
    ///    `not_ready`, `failed`, `refused`, `missing`), never the text.
    ///
    /// Teams' own transcript is not used here: the caller asked for IronTeams' transcript.
    pub async fn transcribe_voice(
        &self,
        p: &Permit,
        message_id: &str,
        index: u32,
    ) -> Result<Opened<VoiceText>, String> {
        let kind = AttachmentKind::Voice;
        let chat = Self::attachment_chat(p)?;
        let (m, url) = self.voice_clip(p, chat, message_id, index).await?;
        let object_id = teams_proto::voice::object_id(&url);
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", &text);
        }
        let stored = self.backend.voice_transcript(&object_id).await;
        if let Err(text) = self.ensure(p) {
            return self.attachment_refused(kind, chat, message_id, 0, "refused", &text);
        }
        let (transcript, ran) = match stored {
            Ok(Some(t)) => (t, false),
            Ok(None) => {
                let job = self.backend.transcribe_voice(&url, &object_id).await;
                if let Err(text) = self.ensure(p) {
                    return self.attachment_refused(kind, chat, message_id, 0, "refused", &text);
                }
                match job {
                    Ok(Transcription::Done(t)) => (t, true),
                    Ok(Transcription::NotReady(n)) => {
                        return self.attachment_refused(
                            kind,
                            chat,
                            message_id,
                            0,
                            "not_ready",
                            &transcribe_not_ready(n),
                        );
                    }
                    Ok(Transcription::Failed(text)) => {
                        return self.attachment_refused(kind, chat, message_id, 0, "failed", text);
                    }
                    Err(ServiceError::NotFound | ServiceError::NotAllowed) => {
                        return self.attachment_refused(
                            kind,
                            chat,
                            message_id,
                            0,
                            "missing",
                            ATTACHMENT_GONE,
                        );
                    }
                    Err(e) => {
                        return self.attachment_refused(
                            kind,
                            chat,
                            message_id,
                            0,
                            "failed",
                            e.text(),
                        );
                    }
                }
            }
            Err(e) => {
                return self.attachment_refused(kind, chat, message_id, 0, "failed", e.text());
            }
        };
        let (content, outcome) = if transcript.status == Status::NoSpeech {
            (VoiceText::NoSpeech, "no_speech")
        } else if ran {
            (VoiceText::Whisper(transcript), "transcribed")
        } else {
            (VoiceText::Whisper(transcript), "returned")
        };
        self.attachment_row(kind, chat, message_id, 0, outcome)?;
        Ok(Opened {
            content,
            name: None,
            sender_name: m.sender_name,
            sender_mri: m.sender_mri,
            sent_ms: m.compose_ms,
        })
    }

    /// `read_meeting_transcript`: Teams' transcript of a meeting recording announced in the
    /// permit's chat (a meeting chat, any chat, a channel or a channel thread), with speaker names
    /// and offsets:
    ///
    /// 1. the conversation's messages are fetched by the gateway itself, newest first, up to
    ///    [`TRANSCRIPT_PAGES`] pages, until a finished recording (`RichText/Media_CallRecording`
    ///    with status `Success`) is found, or the one `message_id` names;
    /// 2. without one, a fixed text says whether Teams is still saving it (a transcript or a
    ///    recording in progress was announced) or the chat has none;
    /// 3. the backend reads the transcript from the recording's SharePoint host
    ///    ([`Backend::meeting_transcript`]); the permit is checked before and after, so a setting
    ///    changed during the call returns nothing;
    /// 4. a refusal or a missing transcript is a fixed text; raw errors never reach the model.
    ///
    /// The access line is the permit's (the chat's level decides, as for `read_chat`).
    pub async fn meeting_transcript(
        &self,
        p: &Permit,
        message_id: Option<&str>,
    ) -> Result<MeetingTranscript, String> {
        let fetch = p.fetch_id().ok_or_else(|| REFUSAL.to_string())?;
        let wanted =
            |m: &Message| finished_recording(m).is_some() && message_id.is_none_or(|id| m.id == id);
        let mut seen: Vec<Message> = Vec::new();
        let mut before = None;
        for _ in 0..TRANSCRIPT_PAGES {
            let page = self
                .read(p, self.backend.messages(&fetch, before, TRANSCRIPT_PAGE))
                .await?;
            let oldest = page.messages.iter().map(|m| m.compose_ms).min();
            let more = page.more;
            seen.extend(page.messages);
            if seen.iter().any(&wanted) {
                break;
            }
            match oldest {
                Some(o) if more => before = Some(o),
                _ => break,
            }
        }
        let recordings: Vec<(&Message, ChatRecording)> = seen
            .iter()
            .filter_map(|m| finished_recording(m).map(|r| (m, r)))
            .collect();
        let chosen = match message_id {
            Some(id) => recordings.iter().find(|(m, _)| m.id == id),
            None => recordings.iter().max_by_key(|(m, _)| m.compose_ms),
        };
        let Some((m, rec)) = chosen else {
            if let Some(id) = message_id
                && !recordings.is_empty()
            {
                let ids: Vec<&str> = recordings.iter().map(|(m, _)| m.id.as_str()).collect();
                return Err(not_a_recording(id, &ids));
            }
            let pending = seen.iter().any(|m| {
                matches!(
                    parse_meeting_event(&m.message_type, &m.content),
                    Some(MeetingEvent::Transcript { .. })
                        | Some(MeetingEvent::Recording(RecordingEvent {
                            state: RecordingState::InProgress,
                            ..
                        }))
                )
            });
            return Err(if pending {
                MEETING_TRANSCRIPT_NOT_READY
            } else {
                NO_MEETING_RECORDING
            }
            .to_string());
        };
        // When the recording started: the first message of the same recording (its call id).
        let started_ms = rec.call_id.as_deref().and_then(|call| {
            seen.iter()
                .filter(|m| match parse_meeting_event(&m.message_type, &m.content) {
                    Some(MeetingEvent::Recording(r)) => r.call_id.as_deref() == Some(call),
                    _ => false,
                })
                .map(|m| m.compose_ms)
                .min()
        });
        self.ensure(p)?;
        let got = self.backend.meeting_transcript(rec).await;
        self.ensure(p)?;
        let cues = match got {
            Ok(Some(cues)) if !cues.is_empty() => cues,
            Ok(_) => return Err(NO_MEETING_TRANSCRIPT.to_string()),
            Err(ServiceError::NotAllowed) => return Err(MEETING_TRANSCRIPT_NO_ACCESS.to_string()),
            Err(ServiceError::NotFound) => return Err(MEETING_TRANSCRIPT_GONE.to_string()),
            Err(e) => return Err(e.text().to_string()),
        };
        let title = rec.name.trim();
        Ok(MeetingTranscript {
            title: title
                .strip_suffix(".mp4")
                .unwrap_or(title)
                .trim()
                .to_string(),
            message_id: m.id.clone(),
            posted_ms: m.compose_ms,
            started_ms,
            duration_ms: rec.duration_ms,
            cues,
        })
    }

    /// The outcome of a fetch that gave no answer: "refused" when the permit no longer holds,
    /// else "failed" (Teams said no or could not be reached).
    fn failed_or_refused(&self, p: &Permit) -> &'static str {
        if self.allows_now(&p.resource, p.need) {
            "failed"
        } else {
            "refused"
        }
    }

    /// Writes the line of a reply by itself (`auto_reply`, `hold_reply`) in the permit's chat. An
    /// error means it could not be written: a reply that has no line yet must not go out.
    pub fn log_reply(&self, p: &Permit, note: &ReplyNote<'_>) -> Result<(), String> {
        let chat = p.chat_id().ok_or_else(|| REFUSAL.to_string())?;
        tracing::info!(
            kind = note.kind,
            outcome = note.outcome,
            "mcp: a reply by itself"
        );
        self.audit.record_reply(now_ms(), chat, note).map_err(|e| {
            eprintln!(
                "ironteams mcp: could not write {}: {e}",
                self.audit.path().display()
            );
            tracing::warn!(err = %e, "mcp: could not write the line of a reply by itself");
            REFUSAL_LOG.to_string()
        })
    }

    /// Does what an approved draft froze, or sends a reply by itself. The permit must be a draft
    /// permit for exactly the resource the action touches; a reply permit (`auto_reply`) sends
    /// only a quoted text reply in its own chat ([`is_plain_reply`]). The permit's own need is
    /// decided once more, before it goes: a send that already happened is never reported as
    /// refused.
    pub async fn execute(&self, p: &Permit, action: &Action) -> Result<(), String> {
        let want = action.resource().map_err(|_| REFUSAL.to_string())?;
        let fits = match p.need {
            Need::Draft => true,
            Need::Reply => is_plain_reply(&p.resource, action),
            Need::Read | Need::Attachments => false,
        };
        if !fits || p.resource != want {
            return Err(REFUSAL.to_string());
        }
        self.ensure(p)?;
        // Every file still as drafted before anything is sent: a changed file sends nothing.
        if let Action::Message { files, .. } | Action::EditMessage { files, .. } = action
            && !files.is_empty()
        {
            let files = files.clone();
            tokio::task::spawn_blocking(move || files.iter().try_for_each(uploads::verify))
                .await
                .map_err(|_| "the files could not be checked".to_string())??;
        }
        self.backend
            .execute(action, &self.display_name)
            .await
            .map_err(|e| e.text().to_string())
    }

    /// After a message of the user's was sent (not a reaction, pin or status draft): when the
    /// user's own status is a hand-set Be right back or Appear away, goes back to the automatic
    /// status, as the status menu's "Reset status" does, and returns the status that was reset.
    /// Reads and writes only the user's own status, and tells the model nothing but the name of
    /// that status. A failure is logged and never fails the send. A note is left for the desktop
    /// app's Undo notice (`status-reset.json` next to the access log).
    pub async fn reset_status_after_message(&self) -> Option<HandSet> {
        let mine = [self.self_mri.clone()];
        let found = match self.backend.presence(&mine).await {
            Ok(found) => found,
            Err(e) => {
                tracing::warn!(err = e.text(), "mcp: could not read the user's status");
                return None;
            }
        };
        let me = found.into_iter().find(|p| p.mri == self.self_mri)?;
        let decision = decide_status(&me.availability, &me.activity, StatusAction::McpSend);
        match decision {
            StatusDecision::Leave(why) => {
                tracing::info!(reason = why.name(), "mcp: status left as it is");
                None
            }
            StatusDecision::Reset(status) => {
                tracing::info!(status = status.label(), "mcp: resetting the status");
                let reset = Action::Presence {
                    availability: None,
                    until_iso: None,
                };
                if let Err(e) = self.backend.execute(&reset, &self.display_name).await {
                    tracing::warn!(err = e.text(), "mcp: could not reset the status");
                    return None;
                }
                if let Some(dir) = self.audit.path().parent()
                    && let Err(e) = write_status_reset(dir, status.availability(), now_ms())
                {
                    tracing::warn!(%e, "mcp: could not leave the status note");
                }
                Some(status)
            }
        }
    }

    // ---- many conversations ----

    /// The chats and channels of the account that the policy allows, newest list from Teams.
    /// With `since_ms` of 0 the full list also refreshes the footer count.
    pub async fn chats(&self, call: &Call, since_ms: i64) -> Result<Vec<Conversation>, String> {
        let all = self
            .backend
            .conversations(since_ms, LIST_PAGE)
            .await
            .map_err(|e| e.text().to_string())?;
        if since_ms == 0 {
            self.index_from(&all).await;
        }
        let fresh = self.reader.snapshot();
        let mut kept: Vec<Conversation> = all
            .into_iter()
            .filter(|c| self.allowed_for(call, &fresh, conversation_of(&c.id).as_ref(), Need::Read))
            .collect();
        // A 1:1 chat has no topic: it is titled with the other person, as Teams does.
        for m in kept.iter().filter_map(|c| c.last_message.as_ref()) {
            self.remember(&m.sender_mri, &m.sender_name);
        }
        let untitled: Vec<String> = kept
            .iter()
            .filter(|c| c.kind == ConversationKind::OneOnOne && is_blank(c.topic.as_deref()))
            .map(|c| c.id.clone())
            .collect();
        let named = self.one_on_one_names(untitled).await;
        for c in &mut kept {
            if let Some(name) = named.get(&c.id) {
                c.topic = Some(name.clone());
            }
        }
        Ok(kept)
    }

    /// Titles the group chats and channels of `convs` (as `chats` returned them) that have none,
    /// as the app's list does: a group chat by its members' names (the first four, you left out,
    /// apps too unless the chat holds only apps), a channel as `Team > Channel`. At most
    /// [`MAX_NAMED_GROUPS`] group chats are looked up per call (one request each); one that
    /// cannot be named, or any failed request, leaves its title as it was.
    pub async fn name_untitled(&self, convs: &mut [Conversation]) {
        let mut groups: Vec<(usize, Vec<String>)> = Vec::new();
        for (i, c) in convs.iter_mut().enumerate() {
            if !is_blank(c.topic.as_deref()) {
                continue;
            }
            match c.kind {
                ConversationKind::Channel => {
                    let Some(Resource::Channel(key)) = conversation_of(&c.id) else {
                        continue;
                    };
                    if let Ok(Some((team, channel))) = self.backend.channel_names(&key).await {
                        let (team, channel) = (clean_name(&team), clean_name(&channel));
                        if !channel.is_empty() {
                            let title = if team.is_empty() {
                                channel
                            } else {
                                format!("{team} > {channel}")
                            };
                            c.topic = Some(title);
                        }
                    }
                }
                ConversationKind::Group if groups.len() < MAX_NAMED_GROUPS => {
                    if let Ok((members, _)) = self.backend.thread_members(&c.id).await {
                        let others: Vec<&String> =
                            members.iter().filter(|m| **m != self.self_mri).collect();
                        let all_apps = others.iter().all(|m| m.starts_with("28:"));
                        let named = others
                            .into_iter()
                            .filter(|m| all_apps || !m.starts_with("28:"))
                            .take(4)
                            .cloned()
                            .collect();
                        groups.push((i, named));
                    }
                }
                _ => {}
            }
        }
        let missing: Vec<String> = {
            let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
            groups
                .iter()
                .flat_map(|(_, m)| m)
                .filter(|m| !names.contains_key(*m))
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        if !missing.is_empty()
            && let Ok(found) = self.backend.display_names(&missing).await
        {
            for (mri, name) in found {
                self.remember(&mri, &name);
            }
        }
        let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        for (i, members) in groups {
            let title = members
                .iter()
                .filter_map(|m| names.get(m).map(String::as_str))
                .collect::<Vec<_>>()
                .join(", ");
            if !title.is_empty() {
                convs[i].topic = Some(title);
            }
        }
    }

    /// The clock `waiting_on_me` counts working time with. The user's Outlook working hours only
    /// when the user allowed AI the calendar (they are an input to the count, never shown); else
    /// the default work week of `waiting::default_hours`. Settings' quiet hours and time zone
    /// either way.
    pub async fn waiting_clock(&self, call: &Call) -> waiting::Clock {
        let calendar =
            decide(&call.policy, &self.scope, &Resource::Calendar, Need::Read).is_allowed();
        let outlook = if calendar {
            self.backend.working_hours().await.ok().flatten()
        } else {
            None
        };
        let (quiet, zone) = self.backend.local_prefs();
        waiting::Clock::new(outlook, quiet, &waiting::local_zone(zone.as_deref()))
    }

    /// Notes a person's display name for later (a sender of an allowed conversation).
    fn remember(&self, mri: &str, name: &str) {
        let name = clean_name(name);
        if !mri.is_empty() && !name.is_empty() {
            self.names
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(mri.to_string(), name);
        }
    }

    /// The other person of a 1:1 chat id (`19:<a>_<b>@unq.gbl.spaces`, or the person's own MRI
    /// `8:...`): `None` for any other id.
    fn other_party(&self, id: &str) -> Option<String> {
        if conversation_kind(id, None) != ConversationKind::OneOnOne {
            return None;
        }
        if id.starts_with("8:") {
            return Some(id.to_string());
        }
        id.strip_prefix("19:")?
            .strip_suffix("@unq.gbl.spaces")?
            .split('_')
            .map(|g| format!("8:orgid:{g}"))
            .find(|mri| *mri != self.self_mri)
    }

    /// The other person's display name for each 1:1 chat id given (chats of the caller's policy
    /// only; a blocked chat is never asked about). Names seen as senders count, then Teams'
    /// short profile answers for the rest in one request. A name nobody knows leaves the chat
    /// out of the map, and a failed request is not an error.
    async fn one_on_one_names(&self, ids: Vec<String>) -> HashMap<String, String> {
        let pairs: Vec<(String, String)> = ids
            .into_iter()
            .filter_map(|id| self.other_party(&id).map(|mri| (id, mri)))
            .collect();
        let missing: Vec<String> = {
            let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
            pairs
                .iter()
                .filter(|(_, mri)| !names.contains_key(mri))
                .map(|(_, mri)| mri.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        if !missing.is_empty()
            && let Ok(found) = self.backend.display_names(&missing).await
        {
            for (mri, name) in found {
                self.remember(&mri, &name);
            }
        }
        let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        pairs
            .into_iter()
            .filter_map(|(id, mri)| names.get(&mri).map(|n| (id, n.clone())))
            .collect()
    }

    /// The mentions of the user in allowed chats and channels only. A mention in a thread maps to
    /// its conversation first (a channel thread to its channel); one from a blocked chat or
    /// channel or an unknown id is dropped whole, topic and preview with it.
    pub async fn mentions(&self, call: &Call, n: u32) -> Result<Vec<ActivityItem>, String> {
        let all = self
            .backend
            .mentions(n)
            .await
            .map_err(|e| e.text().to_string())?;
        let fresh = self.reader.snapshot();
        let mut kept: Vec<ActivityItem> = all
            .into_iter()
            .filter(|m| {
                self.allowed_for(
                    call,
                    &fresh,
                    conversation_of(&m.source_thread_id).as_ref(),
                    Need::Read,
                )
            })
            .collect();
        for m in &kept {
            self.remember(&m.actor_mri, &m.actor_name);
        }
        let untitled = kept
            .iter()
            .filter(|m| is_blank(Some(&m.thread_topic)))
            .map(|m| m.source_thread_id.clone())
            .collect();
        let named = self.one_on_one_names(untitled).await;
        for m in &mut kept {
            if let Some(name) = named.get(&m.source_thread_id) {
                m.thread_topic = name.clone();
            }
        }
        Ok(kept)
    }

    /// The calls of the user's call log that started at or after `since_ms`, newest first, and
    /// only those whose chat is shared with AI. Each call is decided by its chat before it is
    /// handed back, so a call the user has not shared is dropped whole, with the name of the
    /// other side: a group call or meeting by the thread of the log entry, a 1:1 call by the
    /// allowed 1:1 chat of `chats` with the same person (a one-to-one entry whose thread is not
    /// a shared chat falls back to it). A call with no chat, a voicemail, and a call whose chat is
    /// not allowed leave no trace.
    pub async fn calls(
        &self,
        call: &Call,
        since_ms: i64,
        chats: &[Conversation],
    ) -> Result<Vec<SharedCall>, String> {
        let all = self
            .backend
            .call_log(since_ms)
            .await
            .map_err(|e| e.text().to_string())?;
        let fresh = self.reader.snapshot();
        let mut kept = Vec::new();
        for record in all {
            if record.start_ms < since_ms || record.outcome == CallOutcome::Voicemail {
                continue;
            }
            let by_thread = record
                .thread_id
                .as_deref()
                .and_then(conversation_of)
                .filter(|r| self.allowed_for(call, &fresh, Some(r), Need::Read));
            let resource = match by_thread {
                Some(r) => Some(r),
                None if record.is_group => None,
                None => record.other_mri.as_deref().and_then(|mri| {
                    chats.iter().find_map(|c| {
                        let r = conversation_of(&c.id)?;
                        (self.other_party(&c.id).as_deref() == Some(mri)
                            && self.allowed_for(call, &fresh, Some(&r), Need::Read))
                        .then_some(r)
                    })
                }),
            };
            let Some(Resource::Chat(key) | Resource::Channel(key)) = resource else {
                continue;
            };
            let title = chats
                .iter()
                .find(|c| canonical_key(&c.id).is_ok_and(|k| k == key))
                .and_then(|c| c.topic.clone())
                .filter(|t| !is_blank(Some(t.as_str())));
            kept.push(SharedCall {
                kind: conversation_kind(&key, None),
                chat_id: key,
                title,
                record,
            });
        }
        Ok(kept)
    }

    /// Searches the allowed chats and channels (posts and thread replies). No totals: only the
    /// hits themselves come back. A search in one channel thread searches its channel.
    pub async fn search(
        &self,
        call: &Call,
        req: SearchRequest<'_>,
    ) -> Result<Vec<MessageHit>, String> {
        let limit = req.limit.max(1);
        let size = u32::try_from(limit).unwrap_or(SEARCH_PAGE_SIZE);
        let mut hits: Vec<MessageHit> = Vec::new();
        if let Some(p) = req.in_chat {
            let id = p.conversation_id().ok_or_else(|| REFUSAL.to_string())?;
            let filters = self.filters(Some(id), req.from_mri);
            let page = self
                .read(
                    p,
                    self.backend
                        .search_messages(&self.self_mri, req.query, &filters, 0, size),
                )
                .await?;
            hits = page.hits;
        } else {
            let allowed = self.allowed_conversations(&call.policy);
            if allowed.is_empty() {
                return Ok(vec![]);
            }
            if allowed.len() <= PER_THREAD_MAX {
                for resource in allowed {
                    let Some(p) = self.call_permit(call, resource) else {
                        continue;
                    };
                    let filters = self.filters(p.conversation_id(), req.from_mri);
                    let page = self
                        .read(
                            &p,
                            self.backend.search_messages(
                                &self.self_mri,
                                req.query,
                                &filters,
                                0,
                                size,
                            ),
                        )
                        .await?;
                    hits.extend(page.hits);
                }
            } else {
                let filters = self.filters(None, req.from_mri);
                for page_no in 0..SEARCH_PAGES {
                    let page = self
                        .backend
                        .search_messages(
                            &self.self_mri,
                            req.query,
                            &filters,
                            page_no * SEARCH_PAGE_SIZE,
                            SEARCH_PAGE_SIZE,
                        )
                        .await
                        .map_err(|e| e.text().to_string())?;
                    let more = page.more;
                    let fresh = self.reader.snapshot();
                    hits.extend(page.hits.into_iter().filter(|h| {
                        self.allowed_for(
                            call,
                            &fresh,
                            conversation_of(&h.conversation_id).as_ref(),
                            Need::Read,
                        )
                    }));
                    if hits.len() >= limit || !more {
                        break;
                    }
                }
            }
        }
        // Whatever path found them, keep only hits of allowed chats and channels, as the policy
        // stands now. A channel post or reply belongs to its channel (`conversation_id` never
        // holds the thread suffix, and a stray one is cut by the canonical key).
        let fresh = self.reader.snapshot();
        hits.retain(|h| {
            self.allowed_for(
                call,
                &fresh,
                conversation_of(&h.conversation_id).as_ref(),
                Need::Read,
            )
        });
        hits.sort_by(|a, b| {
            b.time_ms
                .cmp(&a.time_ms)
                .then_with(|| a.message_id.cmp(&b.message_id))
        });
        hits.dedup_by(|a, b| {
            a.conversation_id == b.conversation_id && a.message_id == b.message_id
        });
        hits.truncate(limit);
        for h in &hits {
            self.remember(&h.sender_mri, &h.sender_name);
        }
        let untitled = hits
            .iter()
            .filter(|h| is_blank(Some(&h.topic)))
            .map(|h| h.conversation_id.clone())
            .collect();
        let named = self.one_on_one_names(untitled).await;
        for h in &mut hits {
            if let Some(name) = named.get(&h.conversation_id) {
                h.topic = name.clone();
            }
        }
        Ok(hits)
    }

    fn filters(&self, in_thread: Option<&str>, from_mri: Option<&str>) -> SearchFilters {
        SearchFilters {
            in_thread: in_thread.map(str::to_string),
            from_mri: from_mri.map(str::to_string),
            since_day: None,
        }
    }

    /// The chats and channels the call's snapshot allows reading.
    fn allowed_conversations(&self, policy: &Policy) -> Vec<Resource> {
        let Some(scope) = policy.scope(&self.scope) else {
            return vec![];
        };
        scope
            .conversations
            .keys()
            .filter_map(|k| conversation_of(k.as_str()))
            .filter(|r| decide(policy, &self.scope, r, Need::Read).is_allowed())
            .collect()
    }

    /// True when both the call's snapshot and the fresh one allow the resource.
    fn allowed_for(
        &self,
        call: &Call,
        fresh: &Policy,
        resource: Option<&Resource>,
        need: Need,
    ) -> bool {
        resource.is_some_and(|r| {
            decide(&call.policy, &self.scope, r, need).is_allowed()
                && decide(fresh, &self.scope, r, need).is_allowed()
        })
    }

    // ---- the footer ----

    async fn index_from(&self, all: &[Conversation]) {
        let mut idx = self.index.lock().await;
        idx.keys = all
            .iter()
            .filter_map(|c| match conversation_of(&c.id) {
                Some(Resource::Chat(k) | Resource::Channel(k)) => Some(k),
                _ => None,
            })
            .collect();
        idx.capped = all.len() >= LIST_PAGE as usize;
        idx.fetched_ms = Some(now_ms());
    }

    /// Reads the account's conversation list again when it is older than ten minutes (or
    /// `force`). A failure keeps the old list; with none at all it is an error.
    async fn refresh_index(&self, force: bool) -> Result<(), String> {
        let stale = {
            let idx = self.index.lock().await;
            match idx.fetched_ms {
                None => true,
                Some(t) => force || now_ms() - t >= INDEX_TTL_MS,
            }
        };
        if !stale {
            return Ok(());
        }
        match self.backend.conversations(0, LIST_PAGE).await {
            Ok(all) => {
                self.index_from(&all).await;
                Ok(())
            }
            Err(e) => {
                let kept = self.index.lock().await.fetched_ms.is_some();
                tracing::warn!(
                    kind = ?e,
                    kept_old_list = kept,
                    "mcp: the conversation list could not be refreshed"
                );
                if kept {
                    Ok(())
                } else {
                    Err(e.text().to_string())
                }
            }
        }
    }

    /// The sentence every list ends with: how many chats and channels of the account are not
    /// shared with AI (the ones the user could allow). The same number for every tool and every
    /// query.
    pub async fn footer(&self, _call: &Call) -> Result<String, String> {
        self.refresh_index(false).await?;
        let idx = self.index.lock().await;
        let fresh = self.reader.snapshot();
        let hidden = idx
            .keys
            .iter()
            .filter(|k| {
                !conversation_of(k)
                    .is_some_and(|r| decide(&fresh, &self.scope, &r, Need::Read).is_allowed())
            })
            .count();
        Ok(footer(hidden, idx.capped))
    }

    // ---- people, presence, calendar ----

    pub async fn search_people(&self, p: &Permit, query: &str) -> Result<Vec<Person>, String> {
        Self::need_resource(p, ResourceKind::Directory)?;
        self.read(p, self.backend.search_people(&self.self_mri, query))
            .await
    }

    pub async fn presence(&self, p: &Permit, mris: &[String]) -> Result<Vec<Presence>, String> {
        Self::need_resource(p, ResourceKind::Directory)?;
        self.read(p, self.backend.presence(mris)).await
    }

    pub async fn calendar_view(
        &self,
        p: &Permit,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<Event>, String> {
        Self::need_resource(p, ResourceKind::Calendar)?;
        self.read(p, self.backend.calendar_view(start_ms, end_ms))
            .await
    }

    /// The event of a calendar meeting with the permit for it, for the tools that look at one
    /// meeting (`meeting_detail`, `draft_meeting_response`). The setting of a meeting is the
    /// setting of its meeting chat, and it also needs the calendar switch, so:
    ///
    /// 1. the calendar switch (and both pauses) are decided and logged first, before anything is
    ///    fetched;
    /// 2. the event is fetched, because its join link is the only way to learn its chat. This is
    ///    the one place a blocked meeting's body and attendees are fetched, and they stay in
    ///    here: they are dropped unread unless step 4 allows them;
    /// 3. an event with no meeting chat (an appointment, a `/meet/<code>` link) is refused with
    ///    [`REFUSAL_MEETING`], the same text as a blocked meeting, and logged as blocked;
    /// 4. the meeting itself is decided and logged by [`Gateway::permit`], on the policy as it
    ///    is after the fetch, and only an allowed one gets the event back.
    pub async fn meeting(
        &self,
        tool: &'static str,
        event_id: &str,
    ) -> Result<(Permit, EventDetail), String> {
        let switch = self.decide_and_log(tool, Resource::Calendar, Need::Read)?;
        let detail = self
            .read(&switch, self.backend.event_detail(event_id))
            .await?;
        let Some(resource) = meeting_of(&detail.event) else {
            self.log(
                tool,
                Decision::Blocked,
                self.reader.snapshot().generation,
                &[],
            )?;
            return Err(REFUSAL_MEETING.to_string());
        };
        let permit = self.permit(tool, resource)?;
        Ok((permit, detail))
    }

    pub async fn find_times(&self, p: &Permit, q: &FindTimes) -> Result<FoundTimes, String> {
        Self::need_resource(p, ResourceKind::Calendar)?;
        self.read(p, self.backend.find_times(q)).await
    }
}

#[cfg(test)]
mod tests;
