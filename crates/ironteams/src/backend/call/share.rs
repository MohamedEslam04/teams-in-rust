//! Screen sharing in a live call: the desktop's ScreenCast picker, the encoder task feeding the
//! call's sharing line, and telling the service (see `docs/protocol-calls.md`, Screen sharing).
//!
//! The sharing line is negotiated by default; `IRONTEAMS_SCREEN_SHARE=0` is the kill switch that
//! goes back to the audio-only offer. Not yet confirmed against every media server. Then:
//! - a meeting flips the line with `UpdateMediaDescriptions` (no renegotiation), only when its
//!   join declared the line (the default; not with `IRONTEAMS_MEETING_VIDEO_DESCRIBE=0` or after
//!   the media servers refused the lines and the join was redone audio only, see `fallback`);
//! - a 1:1 call sends a re-offer with `ScreenSharer` on the other side's `mediaRenegotiation`.
//!
//! The camera will reuse this path with `VideoRole::MainVideo` and a camera frame source.

use calling::Links;
use calling::media::{MediaOptions, MediaSession};
use calling::signaling::content_sharing::{
    ADD_MODALITY_FAILURE, ADD_MODALITY_SUCCESS, SESSION_END, SESSION_UPDATE, SharingSession, new_id,
};
use calling::signaling::video::{
    JOIN_REQUEST_ID, MediaDescription, meeting_descriptions, negotiation_tag, sender_requests,
};
use calling::signaling::{CallSession, NgcClient};
use calling::video::control_overlay::ShareArea;
use calling::video::h264::{EncoderSettings, H264Encoder};
use calling::video::remote_input::{InputInjector, request_control};
use calling::video::screencast::{
    CaptureNotice, CaptureSettings, NO_SYSTEM_PICKER, ScreenCapture, ShareKind, pick,
};
use calling::video::send::SenderRequest;
use calling::video::{VideoRole, pump};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{ShareOptions, ShareSource};

pub const ROLE: VideoRole = VideoRole::ApplicationSharing;

/// Whether calls negotiate a sharing line: on unless `IRONTEAMS_SCREEN_SHARE=0`.
pub fn wanted() -> bool {
    wanted_by(compat::var_os("IRONTEAMS_SCREEN_SHARE").as_deref())
}

fn wanted_by(v: Option<&std::ffi::OsStr>) -> bool {
    v.is_none_or(|v| v != "0")
}

/// Whether a capture error is the missing `gst-launch-1.0` (GStreamer is not installed).
pub(super) fn gstreamer_missing(e: &str) -> bool {
    e.contains("(GStreamer) not started")
}

/// What the red bar says when the screen capture failed: `e` is the media error (logged in full).
pub fn capture_error_text(e: &str) -> String {
    // Windows reads the screen and windows itself and tries every way it has (GStreamer's only
    // as the last one), so its error is never about installing GStreamer.
    if e.contains(NO_SYSTEM_PICKER) {
        // The next Share lists the screens and windows in the app instead.
        "Windows couldn't open its share picker. Select Share again to choose from a list.".into()
    } else if e.contains("could not read what was picked") {
        "Couldn't share what you picked. Try again, or pick something else.".into()
    } else if e.contains("could not read the window") {
        "Couldn't share that window. Choose it again, or share your screen instead.".into()
    } else if e.contains("could not read the screen") {
        // It cannot while the secure desktop shows.
        "Couldn't read your screen. Close any Windows permission prompt or lock screen, then try \
         again."
            .into()
    } else if gstreamer_missing(e) {
        "Sharing your screen needs GStreamer, which isn't installed on this computer.".into()
    } else if e.contains("no element") {
        // GStreamer is there but lacks the capture plugin (macOS: `avfvideosrc`).
        "Sharing your screen needs a complete GStreamer: install it again with every plugin \
         (Complete), then restart IronTeams."
            .into()
    } else {
        format!("Couldn't share your screen: {e}")
    }
}

/// The media options of a call's session: audio, plus the camera's main-video line when
/// [`super::camera::wanted`] and the sharing line when [`wanted`].
pub fn media_options() -> MediaOptions {
    let mut video = Vec::new();
    if super::camera::wanted() {
        video.push(super::camera::ROLE);
    }
    if wanted() {
        video.push(ROLE);
    }
    MediaOptions {
        video,
        ..MediaOptions::default()
    }
}

/// The desktop's picker kinds for the Share picker's choice.
fn share_kind(source: ShareSource) -> ShareKind {
    match source {
        ShareSource::Any => ShareKind::Any,
        ShareSource::Screen => ShareKind::Screen,
        ShareSource::Window => ShareKind::Window,
        ShareSource::ThisScreen(id) => ShareKind::ThisScreen(id),
        ShareSource::ThisWindow(id) => ShareKind::ThisWindow(id),
    }
}

/// What the call shows for something the running capture told ([`CaptureNotice`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeNews {
    /// Part of the shared picture can't be shown (`true`), or it can again (`false`).
    Hidden(bool),
    /// A calm note on the call.
    Note(&'static str),
}

/// The note shown when the shared window was closed (the share then ends by itself).
pub const WINDOW_CLOSED: &str = "The window you shared was closed, so sharing stopped.";
/// The note shown when what was picked in Windows' share picker went away (the share ends).
pub const SOURCE_CLOSED: &str = "What you shared was closed, so sharing stopped.";
/// The note shown when the shared screen was disconnected and the main one is shared instead.
pub const SCREEN_GONE: &str = "The screen you shared was disconnected. Sharing your main screen.";

/// How the call shows a capture's notice.
pub fn notice_news(n: CaptureNotice) -> NoticeNews {
    match n {
        CaptureNotice::Hidden => NoticeNews::Hidden(true),
        CaptureNotice::Shown => NoticeNews::Hidden(false),
        CaptureNotice::WindowClosed => NoticeNews::Note(WINDOW_CLOSED),
        CaptureNotice::ScreenGone => NoticeNews::Note(SCREEN_GONE),
        CaptureNotice::SourceClosed => NoticeNews::Note(SOURCE_CLOSED),
    }
}

/// The capture for the sharp (default) or the motion profile.
fn capture_settings(motion: bool) -> CaptureSettings {
    if motion {
        CaptureSettings::motion()
    } else {
        CaptureSettings::default()
    }
}

/// The encoder for the sharp (default) or the motion profile: its frame rate is the capture's.
fn encoder_settings(motion: bool) -> EncoderSettings {
    if motion {
        EncoderSettings::screen_motion()
    } else {
        EncoderSettings::screen()
    }
}

/// What the share tasks report to the call loop.
pub enum ShareMsg {
    /// The picker closed: a capture, `None` when cancelled, or why it failed.
    Picked(Result<Option<Box<ScreenCapture>>, String>),
    /// The desktop answered the input-consent question asked when control was granted
    /// ([`ask_input`]): the injector, `None` when declined, or why it failed.
    Input(Result<Option<Box<InputInjector>>, String>),
    /// The capture ended on its own (the user stopped it from the desktop's indicator, or closed
    /// the shared window).
    Ended,
    /// The running capture told something ([`notice_news`]).
    Notice(CaptureNotice),
    /// The meeting did not grant the content-sharing session in time (correlation id).
    GrantTimeout(String),
}

/// How long a meeting may take to grant the content-sharing session before the share is sent
/// anyway (UNVERIFIED: the web client waits for the grant).
const GRANT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What a content-sharing callback changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionNews {
    /// The session we asked for was granted: the share can go out.
    Granted,
    /// The meeting refused it.
    Refused,
    /// Our session ended (someone else presents now, or the meeting ended it).
    Ended,
    Nothing,
}

/// Asks the desktop for permission to drive the shared screen `area`; the answer comes as
/// [`ShareMsg::Input`].
pub fn ask_input(area: ShareArea, tx: &mpsc::UnboundedSender<ShareMsg>) {
    let tx = tx.clone();
    tokio::spawn(async move {
        let r = request_control(area)
            .await
            .map(|i| i.map(Box::new))
            .map_err(|e| e.to_string());
        let _ = tx.send(ShareMsg::Input(r));
    });
}

/// One call's share state.
#[derive(Default)]
pub struct Share {
    picking: bool,
    /// What the Share picker chose for the share being picked or running.
    options: ShareOptions,
    capture: Option<ScreenCapture>,
    encoder: Option<JoinHandle<()>>,
    /// The media controller's asks (keyframes, limits) to the running encoder.
    keyframes: Option<mpsc::UnboundedSender<SenderRequest>>,
    /// `requestId` of the last `UpdateMediaDescriptions` (the camera's included).
    request_id: u64,
    /// What the UI was last told: (available, sharing).
    shown: Option<(bool, bool)>,
    /// The meeting's content-sharing session we present in (never merged into the call's links).
    pub session: Option<SharingSession>,
    /// The correlation id of the session we asked for, until it is granted.
    asking: Option<String>,
}

impl Share {
    pub fn sharing(&self) -> bool {
        self.capture.is_some()
    }

    /// Opens the desktop's picker without blocking the call; the result comes as
    /// [`ShareMsg::Picked`]. Always the plain ScreenCast picker (one screen or window): sharing
    /// never asks for control, that is asked when it is granted ([`ask_input`]). `options` is
    /// what the Share picker chose: the kinds of source the desktop's dialog offers, and the
    /// motion or sharp profile ([`capture_settings`], [`encoder_settings`]).
    pub fn pick(&mut self, options: ShareOptions, tx: &mpsc::UnboundedSender<ShareMsg>) {
        self.pick_via(options, tx, pick);
    }

    /// [`Share::pick`] with the picker given, so a test can stand in for the desktop.
    fn pick_via<F, Fut>(
        &mut self,
        options: ShareOptions,
        tx: &mpsc::UnboundedSender<ShareMsg>,
        picker: F,
    ) where
        F: FnOnce(ShareKind, CaptureSettings) -> Fut + Send + 'static,
        Fut: Future<Output = calling::Result<Option<ScreenCapture>>> + Send,
    {
        if self.picking || self.sharing() {
            return;
        }
        self.picking = true;
        self.options = options;
        tracing::info!(options = %options.words(), "share picker opened");
        let tx = tx.clone();
        tokio::spawn(async move {
            let r = picker(share_kind(options.source), capture_settings(options.motion)).await;
            let r = r.map(|c| c.map(Box::new)).map_err(|e| e.to_string());
            let _ = tx.send(ShareMsg::Picked(r));
        });
    }

    /// Starts sending `capture` on `media`'s sharing line. The service is told by the caller.
    pub fn start(
        &mut self,
        mut capture: ScreenCapture,
        media: &MediaSession,
        tx: &mpsc::UnboundedSender<ShareMsg>,
    ) -> Result<(), String> {
        self.picking = false;
        let sender = media
            .video_sender(ROLE)
            .ok_or("this call has no screen-sharing line")?;
        let encoder =
            H264Encoder::new(encoder_settings(self.options.motion)).map_err(|e| e.to_string())?;
        tracing::info!(options = %self.options.words(), "screen share started");
        let (keys_tx, keys_rx) = mpsc::unbounded_channel();
        let task = pump(capture.take_frames(), encoder, sender, keys_rx);
        if let Some(mut notices) = capture.take_notices() {
            let tx = tx.clone();
            // Ends with the capture, which drops the sender.
            tokio::spawn(async move {
                while let Some(n) = notices.recv().await {
                    tracing::info!(notice = ?n, "the screen capture told");
                    if tx.send(ShareMsg::Notice(n)).is_err() {
                        return;
                    }
                }
            });
        }
        let tx = tx.clone();
        // The pump ends when the capture does; the watcher reports it unless we stopped it.
        let watcher = tokio::spawn(async move {
            let _ = task.await;
            let _ = tx.send(ShareMsg::Ended);
        });
        self.capture = Some(capture);
        self.encoder = Some(watcher);
        self.keyframes = Some(keys_tx);
        Ok(())
    }

    /// Stops the capture and the encoder. True when something was being shared. The
    /// content-sharing session is given back by the caller ([`leave_session`]).
    pub async fn stop(&mut self) -> bool {
        self.picking = false;
        self.keyframes = None;
        self.asking = None;
        if let Some(e) = self.encoder.take() {
            e.abort();
        }
        match self.capture.take() {
            Some(c) => {
                c.stop().await;
                true
            }
            None => false,
        }
    }

    pub fn picked_nothing(&mut self) {
        self.picking = false;
    }

    /// A `controlVideoStreaming` callback: its keyframe request and its limits (`max-fs`,
    /// `max-fps`, `max-br`; 0 pauses) reach the encoder, which takes the limits named for its
    /// own source.
    pub fn sender_control(&self, body: &serde_json::Value) {
        if let Some(k) = &self.keyframes {
            for request in sender_requests(body) {
                let _ = k.send(request);
            }
        }
    }

    /// A conversation callback about the content-sharing session (`event` is its name).
    pub fn session_frame(&mut self, event: &str, body: &serde_json::Value) -> SessionNews {
        match event {
            ADD_MODALITY_SUCCESS | SESSION_UPDATE => {
                let corr = self
                    .asking
                    .clone()
                    .or_else(|| self.session.as_ref().map(|s| s.correlation_id.clone()));
                let Some(corr) = corr else {
                    return SessionNews::Nothing;
                };
                match SharingSession::read(&corr, body) {
                    Some(granted) => {
                        self.session = Some(granted);
                        if self.asking.take().is_some() {
                            SessionNews::Granted
                        } else {
                            SessionNews::Nothing
                        }
                    }
                    None => SessionNews::Nothing,
                }
            }
            ADD_MODALITY_FAILURE if self.asking.take().is_some() => SessionNews::Refused,
            SESSION_END if self.session.take().is_some() => SessionNews::Ended,
            _ => SessionNews::Nothing,
        }
    }

    /// The next `requestId` of the call's `UpdateMediaDescriptions` (the camera's too: one count
    /// per call, on from the one the join declared its lines with).
    pub fn next_request_id(&mut self) -> u64 {
        self.request_id = self.request_id.max(JOIN_REQUEST_ID) + 1;
        self.request_id
    }

    /// The state to show, when it changed since last shown.
    pub fn changed(&mut self, available: bool) -> Option<(bool, bool)> {
        let now = (available, self.sharing());
        (self.shown.replace(now) != Some(now)).then_some(now)
    }
}

/// Whether `media` has a sharing line and the call has the link to switch it with. `meeting` is
/// `None` in a 1:1 call, and in a meeting the mids its join declared
/// (`calling::signaling::bodies::declared_video_mids`): see [`meeting_mid`].
pub async fn available(media: &MediaSession, links: &Links, meeting: Option<&[String]>) -> bool {
    line_available(media, links, meeting, ROLE).await
}

/// [`available`] for `role`'s line (the camera's is [`super::camera::available`]).
pub(super) async fn line_available(
    media: &MediaSession,
    links: &Links,
    meeting: Option<&[String]>,
    role: VideoRole,
) -> bool {
    if media.video_sender(role).is_none() {
        return false;
    }
    match meeting {
        Some(declared) => {
            update_link(links).is_some() && meeting_mid(media, declared, role).await.is_some()
        }
        None => links.get("mediaRenegotiation").is_some(),
    }
}

/// The mid of `role`'s line when a meeting may switch it: the join declared it (`declared`, the
/// mids of its `mediaDescriptions`) and the media server answered it live (not port 0). Live
/// 2026-11-20: after the default join, which declares none, the lines were answered live and an
/// update naming them was refused (400, 1047 "Invalid MediaDescriptions"); the service then
/// ended the call (410, 301999 "InvalidUpdatedMediaDescriptions"). An update naming a line
/// answered with port 0 was refused the same way.
pub(super) async fn meeting_mid(
    media: &MediaSession,
    declared: &[String],
    role: VideoRole,
) -> Option<String> {
    media
        .live_video_mid(role)
        .await
        .filter(|mid| declared.contains(mid))
}

/// What the call says when a meeting can't switch `role`'s line: the join declared no lines
/// (`declared` empty, the default), or the media server refused the line.
pub fn unavailable_text(role: VideoRole, declared: &[String]) -> &'static str {
    match (role, declared.is_empty()) {
        (VideoRole::MainVideo, true) => "Video isn't available in meetings yet.",
        (VideoRole::ApplicationSharing, true) => "Sharing isn't available in meetings yet.",
        (VideoRole::MainVideo, false) => "Video isn't available in this meeting.",
        (VideoRole::ApplicationSharing, false) => "Sharing isn't available in this meeting.",
    }
}

/// Which of our lines send in a meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sending {
    pub camera: bool,
    pub share: bool,
}

impl Sending {
    fn of(self, role: VideoRole) -> bool {
        match role {
            VideoRole::MainVideo => self.camera,
            VideoRole::ApplicationSharing => self.share,
        }
    }
}

/// The call leg's `updateMediaDescriptions` link, or `{callLeg}/updateMediaDescriptions` (equal
/// in the web client's capture, mautrix-teams openapi).
pub(super) fn update_link(links: &Links) -> Option<String> {
    links
        .get("updateMediaDescriptions")
        .map(str::to_owned)
        .or_else(|| {
            links
                .get("callLeg")
                .map(|leg| format!("{}/updateMediaDescriptions", leg.trim_end_matches('/')))
        })
}

/// Asks a meeting for its content-sharing session before our share goes out (see
/// `calling::signaling::content_sharing`, UNVERIFIED). Returns true when the share can go out
/// now: the grant came in the answer, or the call names no `addModality` link (the share then
/// goes out without a session, as before). Otherwise the grant comes on a callback
/// ([`Share::session_frame`]) or [`ShareMsg::GrantTimeout`] fires.
pub async fn start_session(
    ngc: &NgcClient,
    s: &CallSession,
    links: &Links,
    share: &mut Share,
    tx: &mpsc::UnboundedSender<ShareMsg>,
) -> anyhow::Result<bool> {
    let Some(url) = links.get("addModality") else {
        tracing::info!("no addModality link: sharing without a content-sharing session");
        return Ok(true);
    };
    let correlation = new_id();
    let answer = ngc
        .start_content_sharing(s, url, &correlation, &new_id())
        .await?;
    if let Some(granted) = SharingSession::read(&correlation, &answer.body) {
        share.session = Some(granted);
        return Ok(true);
    }
    share.asking = Some(correlation.clone());
    let tx = tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(GRANT_WAIT).await;
        let _ = tx.send(ShareMsg::GrantTimeout(correlation));
    });
    Ok(false)
}

/// The grant did not come: stop waiting for it (true when we still were).
pub fn grant_timed_out(share: &mut Share, correlation: &str) -> bool {
    if share.asking.as_deref() == Some(correlation) {
        share.asking = None;
        true
    } else {
        false
    }
}

/// Gives the content-sharing session back on its own `leave` link, if we hold one.
pub async fn leave_session(ngc: &NgcClient, s: &CallSession, share: &mut Share) {
    share.asking = None;
    if let Some(session) = share.session.take()
        && let Err(e) = ngc.leave_content_sharing(s, &session).await
    {
        tracing::warn!(
            "content-sharing session not given back: {}",
            teams_proto::logsafe::text(&format!("{e:#}"))
        );
    }
}

/// The lines of a meeting's `UpdateMediaDescriptions` for a change of `role`'s line: every line
/// the join declared (`declared`) that is live, receive-only but for those `sending`, as the web
/// client's updates name only its send-capable (declared) mids. An error, and so nothing to post,
/// when `role`'s line is not one the meeting may switch ([`meeting_mid`]): the server refuses
/// such an update (400, 1047) and then ends the call (410, live 2026-11-20).
pub async fn meeting_update(
    media: &MediaSession,
    declared: &[String],
    role: VideoRole,
    sending: Sending,
) -> anyhow::Result<Vec<MediaDescription>> {
    if meeting_mid(media, declared, role).await.is_none() {
        anyhow::bail!("{}", unavailable_text(role, declared));
    }
    let mut sends = Vec::new();
    for r in [VideoRole::MainVideo, VideoRole::ApplicationSharing] {
        if sending.of(r)
            && let Some(mid) = meeting_mid(media, declared, r).await
        {
            sends.push((mid, r));
        }
    }
    let live: Vec<String> = media
        .live_video_mids()
        .into_iter()
        .filter(|mid| declared.contains(mid))
        .collect();
    Ok(meeting_descriptions(&live, &sends))
}

/// Posts a meeting's `UpdateMediaDescriptions` (`lines` from [`meeting_update`]) for a change of
/// `role`'s line, now `sending` or not.
pub async fn tell_meeting(
    ngc: &NgcClient,
    s: &CallSession,
    links: &Links,
    lines: &[MediaDescription],
    role: VideoRole,
    sending: bool,
    request_id: u64,
) -> anyhow::Result<()> {
    let url = update_link(links).ok_or_else(|| anyhow::anyhow!("no updateMediaDescriptions"))?;
    let mut with = links.clone();
    with.0.insert("updateMediaDescriptions".into(), url);
    let tag = negotiation_tag(s, role, sending);
    ngc.update_media_descriptions(s, &with, lines, &tag, request_id)
        .await
        .inspect_err(|e| {
            // The service ends the call after refusing one; the join is redone audio only.
            tracing::info!(%e, sending, "the meeting refused UpdateMediaDescriptions");
        })?;
    Ok(())
}

/// A 1:1 re-offer's lines (`offer`, as the media session made it; every 1:1 re-offer, hold and
/// camera too, goes through the run loop's queue, `live::reoffers`): the sharing line
/// `sendonly` while we send and `recvonly` otherwise (the peer can then still present to us
/// without a renegotiation it does not start), and the camera line, when there is
/// one (`camera_on` is `Some`), as the camera is ([`super::camera::direct_direction`]): webrtc-rs leaves it `sendonly` from
/// the answer to a caller who offered it `recvonly`, which said our camera sends while it was off.
pub fn direct_offer(offer: &str, sending: bool, camera_on: Option<bool>) -> String {
    direct_offer_closing(offer, sending, camera_on, false)
}

/// [`direct_offer`], and `closes_share` (the re-offer that stops our share) says the sharing line
/// `inactive`, so the viewer is told the share ended on the line itself and not left on a line
/// that still looks open (audit 2026-12-16). Their next presentation to us reopens it
/// (`Reoffers::reopen_due`, or their own re-offer).
pub fn direct_offer_closing(
    offer: &str,
    sending: bool,
    camera_on: Option<bool>,
    closes_share: bool,
) -> String {
    let share = match (sending, closes_share) {
        (true, _) => "sendonly",
        (false, true) => "inactive",
        (false, false) => "recvonly",
    };
    let mut offer = calling::media::sdp::with_role_direction(offer, ROLE, share);
    if let Some(on) = camera_on {
        offer = calling::media::sdp::with_role_direction(
            &offer,
            VideoRole::MainVideo,
            super::camera::direct_direction(on),
        );
    }
    offer
}

/// Whether a 1:1 answer left our share without a line to go on: we share (`sharing`), yet the
/// negotiation in force carries no live sharing line (the other side answered it with port 0).
/// The UI said "presenting" while nobody could see the screen (live 2026-12-15 13:15 and 14:44).
pub async fn declined(media: &MediaSession, sharing: bool) -> bool {
    sharing && media.live_video_mid(ROLE).await.is_none()
}

/// What the call says when the other side refused our sharing line: `name` is who, when known.
pub fn cant_see_text(name: Option<&str>) -> String {
    format!(
        "{} can't see your screen.",
        name.unwrap_or("The other person")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever `IRONTEAMS_REMOTE_CONTROL` says, Share asks the plain picker for one screen or
    /// window ([`ShareKind::Any`]); the picker's type has no way to hand back an injector.
    #[tokio::test]
    async fn sharing_only_uses_the_plain_picker_for_a_screen_or_a_window() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (asked_tx, asked_rx) = std::sync::mpsc::channel();
        let mut share = Share::default();
        share.pick_via(ShareOptions::default(), &tx, move |kind, _| async move {
            asked_tx.send(kind).unwrap();
            Ok(None)
        });
        assert!(matches!(rx.recv().await, Some(ShareMsg::Picked(Ok(None)))));
        assert_eq!(asked_rx.recv().unwrap(), ShareKind::Any);
    }

    /// The Share picker's choice reaches the desktop's picker: Screen or Window narrows what it
    /// lists, and motion gives the capture the motion profile.
    #[tokio::test]
    async fn the_share_picker_s_choice_reaches_the_desktop_picker() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (asked_tx, asked_rx) = std::sync::mpsc::channel();
        let mut share = Share::default();
        let options = ShareOptions {
            source: ShareSource::Window,
            motion: true,
        };
        share.pick_via(options, &tx, move |kind, settings| async move {
            asked_tx.send((kind, settings)).unwrap();
            Ok(None)
        });
        assert!(matches!(rx.recv().await, Some(ShareMsg::Picked(Ok(None)))));
        assert_eq!(
            asked_rx.recv().unwrap(),
            (ShareKind::Window, CaptureSettings::motion())
        );
        assert_eq!(share.options, options, "the encoder follows it at start");
    }

    #[test]
    fn the_encoder_runs_at_the_rate_the_capture_delivers() {
        for motion in [false, true] {
            assert_eq!(
                encoder_settings(motion).fps,
                capture_settings(motion).fps as f32
            );
        }
        assert!(encoder_settings(true).fps > encoder_settings(false).fps);
        assert_eq!(share_kind(ShareSource::Screen), ShareKind::Screen);
        assert_eq!(
            share_kind(ShareSource::ThisWindow(9)),
            ShareKind::ThisWindow(9)
        );
        assert_eq!(
            share_kind(ShareSource::ThisScreen(3)),
            ShareKind::ThisScreen(3)
        );
    }

    #[test]
    fn what_a_capture_tells_becomes_a_note_or_the_hidden_picture_notice() {
        assert_eq!(notice_news(CaptureNotice::Hidden), NoticeNews::Hidden(true));
        assert_eq!(notice_news(CaptureNotice::Shown), NoticeNews::Hidden(false));
        assert_eq!(
            notice_news(CaptureNotice::WindowClosed),
            NoticeNews::Note(WINDOW_CLOSED)
        );
        assert_eq!(
            notice_news(CaptureNotice::ScreenGone),
            NoticeNews::Note(SCREEN_GONE)
        );
        assert_eq!(
            notice_news(CaptureNotice::SourceClosed),
            NoticeNews::Note(SOURCE_CLOSED)
        );
    }

    #[test]
    fn sharing_is_on_unless_switched_off() {
        assert!(wanted_by(None));
        assert!(wanted_by(Some("".as_ref())));
        assert!(wanted_by(Some("1".as_ref())));
        assert!(!wanted_by(Some("0".as_ref())));
    }

    #[test]
    fn a_missing_gstreamer_is_said_calmly() {
        let e =
            "media: gst-launch-1.0 (GStreamer) not started: program not found. Install GStreamer.";
        assert_eq!(
            capture_error_text(e),
            "Sharing your screen needs GStreamer, which isn't installed on this computer."
        );
        assert_eq!(
            capture_error_text(
                "media: GStreamer could not capture the screen (avfvideosrc): \
                 WARNING: erroneous pipeline: no element \"avfvideosrc\""
            ),
            "Sharing your screen needs a complete GStreamer: install it again with every plugin \
             (Complete), then restart IronTeams."
        );
        // Windows reads the screen itself; GStreamer is only its last way, never asked for.
        let screen = "Couldn't read your screen. Close any Windows permission prompt or lock \
                      screen, then try again.";
        assert_eq!(
            capture_error_text(
                "media: could not read the screen (GDI): BitBlt: Access is denied. (0x80070005)"
            ),
            screen
        );
        assert_eq!(
            capture_error_text(
                "media: could not read the screen (GDI, WGC, GStreamer): GDI: BitBlt: Access is \
                 denied.; WGC: no picture within 2 s; GStreamer: GStreamer is not installed"
            ),
            screen
        );
        assert_eq!(
            capture_error_text(
                "media: could not read the screen (GDI, WGC, GStreamer): GDI: x; WGC: y; \
                 GStreamer: WARNING: erroneous pipeline: no element \"d3d11screencapturesrc\""
            ),
            screen
        );
        assert_eq!(
            capture_error_text(
                "media: could not read the window (WGC, GDI): WGC: the window was closed; GDI: the \
                 window was closed"
            ),
            "Couldn't share that window. Choose it again, or share your screen instead."
        );
        // Windows' own picker: it did not open, or what was picked could not be read.
        assert_eq!(
            capture_error_text(&format!(
                "media: {NO_SYSTEM_PICKER}: IInitializeWithWindow::Initialize: Invalid window handle."
            )),
            "Windows couldn't open its share picker. Select Share again to choose from a list."
        );
        assert_eq!(
            capture_error_text(
                "media: could not read what was picked (WGC): WGC: no picture within 2 s"
            ),
            "Couldn't share what you picked. Try again, or pick something else."
        );
        assert_eq!(
            capture_error_text("media: portal refused"),
            "Couldn't share your screen: media: portal refused"
        );
    }

    #[test]
    fn the_update_link_falls_back_to_the_call_leg() {
        let mut links = Links::default();
        assert_eq!(update_link(&links), None);
        links
            .0
            .insert("callLeg".into(), "https://cc.example.invalid/leg/7/".into());
        assert_eq!(
            update_link(&links).as_deref(),
            Some("https://cc.example.invalid/leg/7/updateMediaDescriptions")
        );
        links.0.insert(
            "updateMediaDescriptions".into(),
            "https://cc.example.invalid/u".into(),
        );
        assert_eq!(
            update_link(&links).as_deref(),
            Some("https://cc.example.invalid/u")
        );
    }

    #[test]
    fn a_session_is_granted_by_its_callback_and_ended_by_its_end() {
        let mut s = Share {
            asking: Some("corr".into()),
            ..Default::default()
        };
        assert!(s.asking.is_some());
        let grant = serde_json::json!({"links": {"leave": "https://x/cs-leave"}});
        assert_eq!(
            s.session_frame("conversationUpdate", &grant),
            SessionNews::Nothing
        );
        assert_eq!(
            s.session_frame("contentSharingUpdate", &grant),
            SessionNews::Granted
        );
        assert!(!s.asking.is_some());
        assert_eq!(
            s.session.as_ref().and_then(|x| x.leave()),
            Some("https://x/cs-leave")
        );
        assert_eq!(s.session.as_ref().unwrap().correlation_id, "corr");
        // A later update refreshes the links; nothing to send again.
        assert_eq!(
            s.session_frame("contentSharingUpdate", &grant),
            SessionNews::Nothing
        );
        assert_eq!(
            s.session_frame("contentSharingEnd", &grant),
            SessionNews::Ended
        );
        assert!(s.session.is_none());
        assert_eq!(
            s.session_frame("contentSharingEnd", &grant),
            SessionNews::Nothing
        );
    }

    #[test]
    fn a_refused_or_late_grant_stops_the_wait_once() {
        let mut s = Share {
            asking: Some("c1".into()),
            ..Default::default()
        };
        assert!(!grant_timed_out(&mut s, "c0"), "an older ask");
        assert!(grant_timed_out(&mut s, "c1"));
        assert!(!grant_timed_out(&mut s, "c1"));
        s.asking = Some("c2".into());
        let nothing = serde_json::json!({});
        assert_eq!(
            s.session_frame("addModalityFailure", &nothing),
            SessionNews::Refused
        );
        assert_eq!(
            s.session_frame("addModalityFailure", &nothing),
            SessionNews::Nothing
        );
        // Without an ask, a stray grant is not ours.
        assert_eq!(
            s.session_frame(
                "addModalitySuccess",
                &serde_json::json!({"links": {"leave": "x"}})
            ),
            SessionNews::Nothing
        );
        assert!(s.session.is_none());
    }

    /// The live 1:1 share re-offer (2026-11-20) said `sendonly` on the camera line with the
    /// camera off: the sharing line alone sends.
    #[test]
    fn a_direct_share_offer_sends_on_the_sharing_line_only() {
        let offer = "v=0\r\n\
            m=video 9 RTP/SAVP 107\r\na=mid:1\r\na=sendonly\r\na=label:main-video\r\n\
            m=video 9 RTP/SAVP 107\r\na=mid:2\r\na=inactive\r\n\
            a=label:applicationsharing-video\r\n";
        let directions = |sdp: &str| -> Vec<String> {
            sdp.lines()
                .filter(|l| ["a=sendrecv", "a=sendonly", "a=recvonly", "a=inactive"].contains(l))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(
            directions(&direct_offer(offer, true, Some(false))),
            ["a=recvonly", "a=sendonly"]
        );
        assert_eq!(
            directions(&direct_offer(offer, true, Some(true))),
            ["a=sendrecv", "a=sendonly"]
        );
        assert_eq!(
            directions(&direct_offer(offer, false, None)),
            ["a=sendonly", "a=recvonly"]
        );
    }

    /// Live 2026-11-25: after we stopped sharing, the re-offer said the sharing line `inactive`;
    /// the peer answered `inactive` and its later presentation had no line to arrive on ("Waiting
    /// for the shared screen..." for good). Stopping keeps the line `recvonly`, as our first
    /// answer had it, so the peer can still present to us.
    #[test]
    fn stopping_a_direct_share_keeps_the_sharing_line_receiving() {
        let sharing = "v=0\r\n\
            m=audio 9 RTP/SAVP 111\r\na=mid:0\r\na=sendrecv\r\n\
            m=video 9 RTP/SAVP 107\r\na=mid:2\r\na=recvonly\r\na=label:main-video\r\n\
            m=video 9 RTP/SAVP 107\r\na=mid:3\r\na=sendonly\r\n\
            a=label:applicationsharing-video\r\n";
        let stopped = direct_offer(sharing, false, Some(false));
        let share_line = stopped
            .split("m=video")
            .find(|m| m.contains("a=label:applicationsharing-video"))
            .unwrap();
        assert!(share_line.contains("a=recvonly"), "{stopped}");
        assert!(!stopped.contains("a=inactive"), "{stopped}");
    }

    /// Audit 2026-12-16: the re-offer that stops a 1:1 share says the sharing line `inactive`, so
    /// the viewer is told on the line itself. Any other re-offer without a share keeps it
    /// `recvonly`, and a share sends on it.
    #[test]
    fn the_re_offer_that_stops_a_direct_share_closes_the_sharing_line() {
        let sharing = "v=0\r\n\
            m=audio 9 RTP/SAVP 111\r\na=mid:0\r\na=sendrecv\r\n\
            m=video 9 RTP/SAVP 107\r\na=mid:2\r\na=recvonly\r\na=label:main-video\r\n\
            m=video 9 RTP/SAVP 107\r\na=mid:3\r\na=sendonly\r\n\
            a=label:applicationsharing-video\r\n";
        let share_line = |sdp: &str| -> String {
            sdp.split("m=video")
                .find(|m| m.contains("a=label:applicationsharing-video"))
                .unwrap()
                .to_owned()
        };
        let stopped = direct_offer_closing(sharing, false, Some(false), true);
        assert!(share_line(&stopped).contains("a=inactive"), "{stopped}");
        assert!(!share_line(&stopped).contains("a=recvonly"), "{stopped}");
        let idle = direct_offer_closing(sharing, false, Some(false), false);
        assert!(share_line(&idle).contains("a=recvonly"), "{idle}");
        let on = direct_offer_closing(sharing, true, Some(false), true);
        assert!(share_line(&on).contains("a=sendonly"), "sending wins: {on}");
    }

    /// The 1:1 answer that gives our share no line ends the share (audit 2026-12-16, live
    /// 2026-12-15): `declined` is true only while we share and the negotiation in force has no
    /// live sharing line. The caller's browser accepts the line first; its answer to our share
    /// re-offer then refuses it with a bare port-0 stub, as live calls did.
    #[tokio::test]
    async fn a_share_the_answer_gave_no_line_is_declined() {
        use calling::signaling::call_ops::keep_media_running;
        const OFFER: &str =
            include_str!("../../../../calling/tests/fixtures/media/teams_web_video_offer.sdp");
        let options = MediaOptions {
            udp_addrs: vec!["127.0.0.1:0".into()],
            video: vec![VideoRole::MainVideo, ROLE],
            ..MediaOptions::default()
        };
        let (media, _events) = MediaSession::with_options(vec![], options).await.unwrap();
        media.accept_offer(OFFER).await.unwrap();
        assert!(!declined(&media, true).await, "the answer gave the line");
        assert!(!declined(&media, false).await);

        // Their answer to our re-offer: audio and camera kept, the sharing line refused.
        let ours = media.create_offer().await.unwrap();
        let refused = refuse_sharing_line(OFFER);
        media
            .set_answer(&keep_media_running(&refused, &ours))
            .await
            .unwrap();
        assert!(declined(&media, true).await, "no live sharing line");
        assert!(
            !declined(&media, false).await,
            "not sharing: nothing to stop"
        );
        assert_eq!(cant_see_text(Some("Sam")), "Sam can't see your screen.");
        assert_eq!(
            cant_see_text(None),
            "The other person can't see your screen."
        );
        media.close().await.unwrap();
    }

    /// The browser's answer as a live 1:1 call had it after a re-offer: audio (mid 0) and camera
    /// (mid 1) kept, the sharing line and the data line refused with bare port-0 stubs.
    fn refuse_sharing_line(offer: &str) -> String {
        let mut out: Vec<String> = Vec::new();
        let mut sections = 0;
        for line in offer.lines() {
            if line.starts_with("m=") {
                sections += 1;
            }
            match line {
                l if l.starts_with("a=group:BUNDLE") => out.push("a=group:BUNDLE 0 1".into()),
                l if sections <= 2 => out.push(l.into()),
                _ => {}
            }
        }
        out.extend(
            [
                "m=video 0 RTP/SAVP 34",
                "a=label:applicationsharing-video",
                "m=x-data 0 RTP/SAVP 34",
                "a=label:data",
            ]
            .map(String::from),
        );
        out.join("\r\n") + "\r\n"
    }

    const FULL_REOFFER: &str =
        include_str!("../../../../calling/tests/fixtures/media/teams_meeting_full_reoffer.sdp");

    /// A meeting's media whose camera (mid 2) and sharing (mid 3) lines the media server
    /// answered live, as the live default join's were (`slots=9 share=true`, 2026-11-20).
    async fn live_meeting_media() -> (MediaSession, calling::media::MediaEvents) {
        let options = MediaOptions {
            udp_addrs: vec!["127.0.0.1:0".into()],
            video: vec![VideoRole::MainVideo, ROLE],
            ..MediaOptions::default()
        };
        let (media, events) = MediaSession::with_options(vec![], options).await.unwrap();
        media.accept_offer(FULL_REOFFER).await.unwrap();
        (media, events)
    }

    fn call_links() -> Links {
        let mut links = Links::default();
        for (name, url) in [
            ("updateMediaDescriptions", "https://cc.example.invalid/u"),
            ("mediaRenegotiation", "https://cc.example.invalid/r"),
        ] {
            links.0.insert(name.into(), url.into());
        }
        links
    }

    fn wire(lines: &[MediaDescription]) -> Vec<serde_json::Value> {
        lines.iter().map(MediaDescription::wire).collect()
    }

    /// Live 2026-11-20: a default meeting join (no `mediaDescriptions`) had its video lines
    /// answered live, Share was enabled, and the update naming them was refused (400, 1047) and
    /// the call ended (410). Without declared lines, neither Share nor Camera is offered and no
    /// update can be built, whatever the ports say.
    #[tokio::test]
    async fn a_default_meeting_join_offers_no_share_or_camera_and_builds_no_update() {
        let (media, _events) = live_meeting_media().await;
        let links = call_links();
        assert!(
            media.live_video_mid(ROLE).await.is_some(),
            "the line is live"
        );
        let declared: &[String] = &[];
        assert!(!available(&media, &links, Some(declared)).await);
        assert!(!super::super::camera::available(&media, &links, Some(declared)).await);
        let both = Sending {
            camera: true,
            share: true,
        };
        for role in [ROLE, VideoRole::MainVideo] {
            let e = meeting_update(&media, declared, role, both)
                .await
                .unwrap_err();
            assert_eq!(e.to_string(), unavailable_text(role, declared));
        }
        assert_eq!(
            unavailable_text(ROLE, declared),
            "Sharing isn't available in meetings yet."
        );
        assert_eq!(
            unavailable_text(VideoRole::MainVideo, declared),
            "Video isn't available in meetings yet."
        );
        media.close().await.unwrap();
    }

    /// A join that declared its send-capable lines (the default for meetings) may switch
    /// them, and its update names only the lines it declared (as the web client's names only its
    /// send-capable mids), never another live line.
    #[tokio::test]
    async fn a_described_join_updates_only_the_lines_it_declared() {
        let (media, _events) = live_meeting_media().await;
        let links = call_links();
        let share_only = ["3".to_owned()];
        assert!(available(&media, &links, Some(&share_only)).await);
        assert!(!super::super::camera::available(&media, &links, Some(&share_only)).await);
        let sharing = Sending {
            camera: false,
            share: true,
        };
        let lines = meeting_update(&media, &share_only, ROLE, sharing)
            .await
            .unwrap();
        let sends = serde_json::json!({"mid": "3", "direction": "sendonly", "label": "applicationsharing-video"});
        assert_eq!(wire(&lines), std::slice::from_ref(&sends));
        assert!(
            meeting_update(&media, &share_only, VideoRole::MainVideo, sharing)
                .await
                .is_err()
        );
        let both = ["2".to_owned(), "3".to_owned()];
        let lines = meeting_update(&media, &both, ROLE, sharing).await.unwrap();
        assert_eq!(
            wire(&lines),
            [
                serde_json::json!({"mid": "2", "direction": "recvonly"}),
                sends
            ]
        );
        // A declared line the media server refused is still not offered, and says so.
        assert_eq!(
            unavailable_text(ROLE, &both),
            "Sharing isn't available in this meeting."
        );
        media.close().await.unwrap();
    }

    /// A 1:1 call shares through its re-offer link: nothing a meeting join declares applies.
    #[tokio::test]
    async fn a_direct_call_shares_through_its_re_offer_link() {
        let (media, _events) = live_meeting_media().await;
        let mut links = call_links();
        assert!(available(&media, &links, None).await);
        assert!(super::super::camera::available(&media, &links, None).await);
        links.0.remove("mediaRenegotiation");
        assert!(!available(&media, &links, None).await);
        media.close().await.unwrap();
    }

    #[test]
    fn the_ui_hears_only_changes() {
        let mut s = Share::default();
        assert_eq!(s.changed(false), Some((false, false)));
        assert_eq!(s.changed(false), None);
        assert_eq!(s.changed(true), Some((true, false)));
    }
}
