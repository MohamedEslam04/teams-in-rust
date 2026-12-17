//! `ironteams-cli meeting-transcript <meeting chat id>`: the live check of the path the MCP tool
//! `read_meeting_transcript` reads a meeting transcript by (`teams_proto::Client::
//! recording_transcript`). It reads up to five pages of the chat, counts its recording and
//! transcript messages by state, and for the newest finished recording says whether the message
//! names its drive item and what the transcript requests gave: how many lines and speakers, or
//! the failing step's status. It prints no name, id, link or word of the transcript, so its output
//! can be pasted into a ticket. Reads only.

use anyhow::{Result, bail};
use teams_proto::Client;
use teams_proto::meeting_events::{MeetingEvent, RecordingState, parse_meeting_event};
use teams_proto::recaps::parse_recording_message;

const PAGES: usize = 5;
const PAGE: u32 = 200;

pub const USAGE: &str = "usage: ironteams-cli meeting-transcript <meeting chat id>";

/// What a failed step reports: the context and the status, never the body.
fn shape(e: &teams_proto::Error) -> String {
    match e {
        teams_proto::Error::Status {
            context, status, ..
        } => format!("{context}: HTTP {status}"),
        teams_proto::Error::Protocol(t) => format!("protocol: {t}"),
        teams_proto::Error::Auth(_) | teams_proto::Error::NotSignedIn => "sign-in".into(),
        _ => "network or an unreadable answer".into(),
    }
}

pub async fn run(client: &Client, args: &[String]) -> Result<()> {
    let Some(chat) = args.first().map(|a| a.trim()).filter(|a| !a.is_empty()) else {
        bail!(USAGE);
    };
    let mut messages = Vec::new();
    let mut before = None;
    for _ in 0..PAGES {
        let page = client.messages(chat, before, PAGE).await?;
        let oldest = page.messages.iter().map(|m| m.compose_ms).min();
        let more = page.more;
        messages.extend(page.messages);
        if messages
            .iter()
            .any(|m| parse_recording_message(&m.message_type, &m.content).is_some())
        {
            break;
        }
        match oldest {
            Some(o) if more => before = Some(o),
            _ => break,
        }
    }
    let (mut started, mut ready, mut failed, mut transcripts) = (0, 0, 0, 0);
    for m in &messages {
        match parse_meeting_event(&m.message_type, &m.content) {
            Some(MeetingEvent::Recording(r)) => match r.state {
                RecordingState::InProgress => started += 1,
                RecordingState::Ready => ready += 1,
                RecordingState::Failed => failed += 1,
            },
            Some(MeetingEvent::Transcript { .. }) => transcripts += 1,
            _ => {}
        }
    }
    println!(
        "messages read: {}; recording messages: {started} in progress, {ready} ready, {failed} failed; transcript messages: {transcripts}",
        messages.len()
    );
    let newest = messages
        .iter()
        .filter(|m| !m.deleted)
        .filter_map(|m| parse_recording_message(&m.message_type, &m.content).map(|r| (m, r)))
        .max_by_key(|(m, _)| m.compose_ms);
    let Some((_, rec)) = newest else {
        println!("no finished recording: nothing more to check");
        return Ok(());
    };
    let host = rec
        .web_url
        .as_deref()
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.host_str().map(str::to_owned))
        .map(|h| {
            if h.ends_with("-my.sharepoint.com") {
                "<tenant>-my.sharepoint.com"
            } else if h.ends_with(".sharepoint.com") {
                "<tenant>.sharepoint.com"
            } else {
                "not SharePoint"
            }
        })
        .unwrap_or("no link");
    println!(
        "newest finished recording: link on {host}; names its drive item: {}; says it has a transcript: {}; length known: {}",
        rec.drive_id.is_some() && rec.item_id.is_some(),
        rec.with_transcript,
        rec.duration_ms.is_some()
    );
    match client.recording_transcript(&rec).await {
        Ok(Some(cues)) => {
            let mut speakers: Vec<&str> = cues
                .iter()
                .map(|c| c.speaker.as_str())
                .filter(|s| !s.is_empty())
                .collect();
            speakers.sort_unstable();
            speakers.dedup();
            let words: usize = cues.iter().map(|c| c.text.split_whitespace().count()).sum();
            let last = cues.last().map_or(0, |c| c.start_ms / 1000);
            println!(
                "transcript: {} lines, {} speakers, {} lines without a speaker, {words} words, last line at {}:{:02}",
                cues.len(),
                speakers.len(),
                cues.iter().filter(|c| c.speaker.is_empty()).count(),
                last / 60,
                last % 60
            );
        }
        Ok(None) => println!("transcript: the recording has none"),
        Err(e) => println!("transcript: failed at {}", shape(&e)),
    }
    Ok(())
}
