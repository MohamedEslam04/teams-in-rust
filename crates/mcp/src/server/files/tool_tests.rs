//! `read_attachment` on a video file, through the gateway on the fake: the header, the pictures,
//! the sound as text, the caps and the gate.

use super::video::NOT_A_VIDEO;
use super::video::fixture::{Spec, movie, renamed_codec};
use crate::gateway::{
    AttachmentKind, MAX_VIDEO_DOWNLOAD, Transcription, VIDEO_TOO_LARGE, sound_key, sound_not_ready,
};
use crate::policy::{Level, REFUSAL};
use crate::server::read::{ReadAttachment, VIDEO_NOT_TRANSCRIBED};
use crate::server::text::VOICE_WHISPER_LABEL;
use crate::testing::*;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use teams_proto::model::FileRef;

const VIDEO_MESSAGE: &str = "6000";
const CLIP_URL: &str = "https://contoso.sharepoint.com/sites/x/clip.mp4";

/// `ALLOWED` shared with its attachments switch on, every page holding one message with two
/// videos: 1) clip.mp4 (`bytes`), 2) huge.mp4 (over the cap).
fn share_video(bytes: Vec<u8>) -> Harness {
    let h = harness();
    h.allow(ALLOWED, Level::Read);
    let scope = h.scope.clone();
    h.set(|p| {
        assert!(
            p.scope_entry(&scope)
                .set_attachments(ALLOWED, true)
                .unwrap()
        );
    });
    let mut m = msg(ALLOWED, OTHER, "the demo", 6_000);
    m.files = vec![
        FileRef {
            name: "clip.mp4".into(),
            url: CLIP_URL.into(),
            file_type: "mp4".into(),
        },
        FileRef {
            name: "huge.mp4".into(),
            url: "https://contoso.sharepoint.com/sites/x/huge.mp4".into(),
            file_type: "mp4".into(),
        },
    ];
    *h.fake.page.lock().unwrap() = Some(vec![m]);
    *h.fake.video.lock().unwrap() = Some(bytes);
    h
}

async fn open_video(
    h: &Harness,
    index: u32,
    page: Option<u32>,
    transcribe: Option<bool>,
) -> Result<CallToolResult, String> {
    h.server()
        .read_attachment(Parameters(ReadAttachment {
            chat_id: ALLOWED.to_string(),
            message_id: VIDEO_MESSAGE.to_string(),
            kind: AttachmentKind::File,
            index,
            page,
            transcribe,
        }))
        .await
}

fn texts(r: &CallToolResult) -> Vec<String> {
    r.content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect()
}

fn images(r: &CallToolResult) -> usize {
    r.content.iter().filter(|c| c.as_image().is_some()).count()
}

fn outcomes(h: &Harness) -> Vec<String> {
    h.log()
        .into_iter()
        .filter(|l| l.get("attachment").is_some())
        .map(|l| l["outcome"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn a_video_opens_as_its_facts_pictures_with_their_times_and_a_note_on_its_sound() {
    let bytes = movie(Spec::default());
    let size = bytes.len();
    let h = share_video(bytes);
    let r = open_video(&h, 1, None, None).await.unwrap();
    let t = texts(&r);
    assert_eq!(
        t[0],
        format!(
            "attachment: clip.mp4 (file 1) from Sam Example, 1970-01-01T00:00Z (video, 0:04, 64x48, H.264, sound AAC, {} KB; pictures 1 to 6 of 6, one every 0.7 s)",
            size.div_ceil(1000)
        )
    );
    assert_eq!(images(&r), 6);
    // Each picture comes after the line with its time.
    for (i, c) in r.content.iter().enumerate().skip(1).take(12) {
        if i % 2 == 1 {
            assert!(c.as_text().unwrap().text.starts_with("picture at 0:0"));
        } else {
            assert_eq!(c.as_image().unwrap().mime_type, "image/jpeg");
        }
    }
    assert_eq!(t.last().unwrap(), VIDEO_NOT_TRANSCRIBED);
    assert!(h.fake.fetched(&format!(
        "shared_file {CLIP_URL} max={MAX_VIDEO_DOWNLOAD} pdf=false"
    )));
    // The stored transcript was looked up by the file's key; nothing was transcribed.
    assert!(
        h.fake
            .fetched(&format!("voice_transcript {}", sound_key(CLIP_URL)))
    );
    assert!(!h.fake.fetched("transcribe_sound"));
    assert_eq!(outcomes(&h), ["returned"]);
}

#[tokio::test]
async fn transcribe_runs_the_engine_on_the_sound_alone_and_a_stored_transcript_comes_by_itself() {
    let bytes = movie(Spec::default());
    let whole = bytes.len();
    let h = share_video(bytes);
    let r = open_video(&h, 1, None, Some(true)).await.unwrap();
    let sound = texts(&r).last().unwrap().clone();
    assert!(
        sound.starts_with(&format!("Its sound: {VOICE_WHISPER_LABEL}\n{WHISPER_SAID}")),
        "{sound}"
    );
    let job = h
        .fake
        .calls()
        .into_iter()
        .find(|c| c.starts_with("transcribe_sound"))
        .unwrap();
    assert!(job.starts_with(&format!("transcribe_sound {}", sound_key(CLIP_URL))));
    let sent: usize = job.rsplit("bytes=").next().unwrap().parse().unwrap();
    assert!(
        sent > 0 && sent < whole,
        "the sound only: {sent} of {whole}"
    );
    assert_eq!(outcomes(&h), ["transcribed"]);

    // A transcript stored before comes with the first pictures; nothing runs.
    let h = share_video(movie(Spec::default()));
    h.fake
        .sound_stored
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let r = open_video(&h, 1, None, None).await.unwrap();
    assert!(texts(&r).last().unwrap().contains(WHISPER_SAID));
    assert!(!h.fake.fetched("transcribe_sound"));
    assert_eq!(outcomes(&h), ["returned"]);
}

#[tokio::test]
async fn later_pictures_come_without_the_sound_and_say_where_they_are() {
    let h = share_video(movie(Spec {
        frames: 120,
        fps: 2,
        keyframe_every: 30,
        ..Spec::default()
    }));
    let first = open_video(&h, 1, None, None).await.unwrap();
    assert!(
        texts(&first)[0]
            .ends_with("pictures 1 to 6 of 12, one every 5.0 s; pass page=7 for the next ones)"),
        "{}",
        texts(&first)[0]
    );
    let calls = h.fake.calls().len();
    let next = open_video(&h, 1, Some(7), None).await.unwrap();
    assert!(
        texts(&next)[0].ends_with("pictures 7 to 12 of 12, one every 5.0 s)"),
        "{}",
        texts(&next)[0]
    );
    assert_eq!(images(&next), 6);
    assert!(
        !h.fake.calls()[calls..]
            .iter()
            .any(|c| c.starts_with("voice_transcript")),
        "no transcript lookup for later pictures"
    );
    assert_eq!(texts(&next).last().unwrap(), "picture at 0:57");
    assert_eq!(
        open_video(&h, 1, Some(13), None).await.unwrap_err(),
        "This video is shown as 12 pictures; there is no picture 13."
    );
}

#[tokio::test]
async fn an_engine_not_set_up_still_gives_the_pictures() {
    let h = share_video(movie(Spec::default()));
    *h.fake.transcription.lock().unwrap() =
        Some(Transcription::NotReady(transcribe::NotReady::Whisper));
    let r = open_video(&h, 1, None, Some(true)).await.unwrap();
    assert_eq!(images(&r), 6);
    assert_eq!(
        texts(&r).last().unwrap(),
        &format!(
            "Its sound was not transcribed: {}",
            sound_not_ready(transcribe::NotReady::Whisper)
        )
    );
    assert_eq!(outcomes(&h), ["returned"]);
}

#[tokio::test]
async fn a_video_iron_teams_cannot_decode_says_so_and_offers_its_sound() {
    let h = share_video(renamed_codec(movie(Spec::default()), b"hvc1"));
    let r = open_video(&h, 1, None, None).await.unwrap();
    let t = texts(&r);
    assert!(
        t[0].contains("(video, 0:04, 64x48, HEVC (H.265), sound AAC, ")
            && t[0].ends_with("; no pictures)"),
        "{}",
        t[0]
    );
    assert_eq!(
        t[1],
        "This video uses HEVC (H.265), which IronTeams cannot decode yet, so it has no pictures here."
    );
    assert_eq!(images(&r), 0);
    assert_eq!(t.last().unwrap(), VIDEO_NOT_TRANSCRIBED);
}

#[tokio::test]
async fn a_video_over_the_cap_or_no_video_at_all_is_refused_with_its_reason() {
    let h = share_video(b"not a video at all".to_vec());
    assert_eq!(
        open_video(&h, 2, None, None).await.unwrap_err(),
        VIDEO_TOO_LARGE
    );
    assert_eq!(
        open_video(&h, 1, None, None).await.unwrap_err(),
        NOT_A_VIDEO
    );
    assert_eq!(outcomes(&h), ["too_large", "unreadable"]);
}

#[tokio::test]
async fn the_gate_comes_first_and_a_switch_turned_off_while_transcribing_returns_nothing() {
    let h = share_video(movie(Spec::default()));
    let scope = h.scope.clone();
    h.set(|p| {
        p.scope_entry(&scope)
            .set_attachments(ALLOWED, false)
            .unwrap();
    });
    assert_eq!(
        open_video(&h, 1, None, Some(true)).await.unwrap_err(),
        REFUSAL
    );
    assert!(h.fake.calls().is_empty(), "{:?}", h.fake.calls());

    let h = share_video(movie(Spec::default()));
    let (scope, w) = (h.scope.clone(), h.writer.clone());
    *h.fake.during_transcribe.lock().unwrap() = Some(Box::new(move || {
        w.update(|p| {
            p.scope_entry(&scope)
                .set_attachments(ALLOWED, false)
                .unwrap();
        })
        .unwrap();
    }));
    assert_eq!(
        open_video(&h, 1, None, Some(true)).await.unwrap_err(),
        REFUSAL
    );
    assert!(h.fake.fetched("transcribe_sound"));
    assert_eq!(outcomes(&h), ["refused"]);
}
