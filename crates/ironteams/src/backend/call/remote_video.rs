//! Other people's video in a live call: which of our lines each picture came on, who a meeting's
//! gallery slots show, and who presents (see `docs/protocol-calls.md`, Remote video).
//!
//! Every remote video packet carries the mid of its line. One decoder per line:
//! - the camera line (`main-video`): the other person in a 1:1 call ([`VideoSlot::Remote`]);
//! - the sharing line (`applicationsharing-video`): a shared screen ([`VideoSlot::Content`]);
//! - a meeting's receive-only gallery slots ([`VideoSlot::Gallery`]): whoever the slot is
//!   subscribed to with `applyChannelParameters` (the participant's camera MSI from the roster on
//!   the slot's `x-source-streamid` from the media server's answer).
//!
//! The gallery slots are offered unless `IRONTEAMS_CAMERA=0` (as the camera line), the sharing
//! line unless `IRONTEAMS_SCREEN_SHARE=0`. Everything here is UNVERIFIED live.
//!
//! Who the slots show follows the window ([`RemoteVideo::set_view`], from
//! [`super::view_plan::visible_roles`]): a person on the stage is asked for at 1280x720, a gallery
//! tile at 640x360, a strip tile at 320x180, and nobody off screen; each slot's decoder draws at
//! its tile's width. Until the window says (and with `IRONTEAMS_VIDEO_SUBSCRIBE=static`) the
//! latest speakers get the slots at the gallery size, as before. Should the service refuse a
//! role-sized subscription, or a resized line stop sending, every slot goes back to the gallery
//! size for the rest of the call ([`RemoteVideo::check_fallback`]).
//!
//! The two lines nobody subscribes to, `Remote` and `Content`, follow what is seen instead
//! ([`RemoteVideo::set_seen`]): a line no surface shows (the main window out of sight, no
//! pop-out) is still decoded, so it needs no keyframe when seen again, but not drawn.

use super::view_plan::{Seen, TileRole};
use super::{EventSink, VideoSlot};
use calling::media::sdp::{
    live_mid_of_role, live_role_direction, mid_of_role, source_stream_ids, video_mids,
};
use calling::media::{MediaSession, VideoLayout};
use calling::signaling::roster::{Presence, Roster};
use calling::signaling::video::{
    ReceiveLimits, SCREEN_LIMITS, SourceRequest, TILE_LIMITS, plan_receive,
};
use calling::signaling::{CallSession, NgcClient};
use calling::video::receive::{VideoPacket, spawn_decoder_sized};
use calling::video::{RgbFrame, VideoRole};
use calling::{Links, Modality};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The gallery's receive-only lines a meeting join offers (as the web client and rusty-teams).
pub const RECEIVE_SLOTS: usize = 9;
/// The other side's camera in a 1:1 call, in their tile: no wider than this. 1280 so a 720p peer
/// is decoded and drawn whole (a lower cap point-sampled it down and the UI upscaled the result).
const REMOTE_WIDTH: usize = 1280;
/// A gallery tile.
const TILE_WIDTH: usize = 640;
/// A shared screen, on the whole stage.
const CONTENT_WIDTH: usize = 1920;
/// Packets waiting for one line's decoder.
const LINE_QUEUE: usize = 512;
/// A line that sends no picture for this long is cleared (a share that stopped, a camera that
/// went off without a renegotiation).
const IDLE: Duration = Duration::from_secs(10);
/// How often a drawn line checks that its route is still the one it drew on.
const ROUTE_CHECK: Duration = Duration::from_millis(500);
/// A line that drew pictures and then sends none for this long after its slot was asked for a
/// role size (720p, 180p) is taken as the size refused (UNVERIFIED live).
const RESIZE_STALL: Duration = Duration::from_secs(5);

/// The gallery slots a meeting join offers: [`RECEIVE_SLOTS`], none with `IRONTEAMS_CAMERA=0`.
pub fn wanted_slots() -> usize {
    if super::camera::wanted() {
        RECEIVE_SLOTS
    } else {
        0
    }
}

/// How many gallery slots a session answering the media server's `offer` (a media restart) can
/// place: the offer's live `main-video` lines beyond the `camera` lines ours sends on.
pub fn offered_slots(offer: &str, camera: usize) -> usize {
    let sharing = mid_of_role(offer, VideoRole::ApplicationSharing);
    video_mids(offer)
        .into_iter()
        .filter(|mid| Some(mid) != sharing.as_ref())
        .count()
        .saturating_sub(camera)
}

/// Which negotiation [`RemoteVideo::negotiated`] reads: the join's answer, a re-offer on the
/// same session, a media restart's fresh session taking over, or a direct (1:1) call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Join,
    Reoffer,
    Restart,
    Direct,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Join => "join",
            Phase::Reoffer => "reoffer",
            Phase::Restart => "restart",
            Phase::Direct => "direct",
        }
    }
}

/// The gallery slots of `mids` that can be subscribed: each with its `x-source-streamid` in `ids`,
/// else the one `known` for it before (a re-offer on the same session that leaves the line out
/// does not take its slot away).
fn slot_table(
    mids: Vec<String>,
    ids: &HashMap<String, u32>,
    known: &[(String, u32)],
) -> Vec<(String, u32)> {
    mids.into_iter()
        .filter_map(|mid| {
            let id = ids
                .get(&mid)
                .copied()
                .or_else(|| known.iter().find(|(m, _)| *m == mid).map(|(_, id)| *id))?;
            Some((mid, id))
        })
        .collect()
}

/// The order of a meeting join's video lines: the web client's (camera, gallery, then the
/// sharing line at mid 11), or IronTeams's first (the sharing line right after the camera) with
/// `IRONTEAMS_MEETING_VIDEO_LAYOUT=sharing-second`, to try both against the live service.
pub fn wanted_layout() -> VideoLayout {
    layout_by(compat::var_os("IRONTEAMS_MEETING_VIDEO_LAYOUT").as_deref())
}

fn layout_by(v: Option<&std::ffi::OsStr>) -> VideoLayout {
    match v.and_then(|v| v.to_str()) {
        Some("sharing-second") => VideoLayout::SharingSecond,
        _ => VideoLayout::WebClient,
    }
}

/// Whether the slots follow the window: unless `IRONTEAMS_VIDEO_SUBSCRIBE=static`, which keeps
/// the latest speakers at the gallery size whatever is on screen (the kill switch, should a live
/// service refuse the larger or smaller sizes).
fn follows_view() -> bool {
    view_switch(compat::var_os("IRONTEAMS_VIDEO_SUBSCRIBE").as_deref())
}

fn view_switch(v: Option<&std::ffi::OsStr>) -> bool {
    v.is_none_or(|v| v != "static")
}

/// What a slot asks the media server for when its tile has `role`.
fn limits_of(role: TileRole) -> ReceiveLimits {
    let s = role.size();
    ReceiveLimits::for_size(s.width, s.height, s.fps)
}

/// How wide a slot's decoder draws for a tile with `role`: the width it subscribed to, so a
/// stage tile is not shrunk to the gallery's.
fn width_of(role: TileRole) -> usize {
    usize::try_from(role.size().width).unwrap_or(TILE_WIDTH)
}

/// A meeting join's `callModalities`: `Audio`, plus `ScreenViewer` (which also makes the join
/// declare its send-capable video lines, `mediaDescriptions`, UNVERIFIED) when `video` is set and
/// `IRONTEAMS_MEETING_VIDEO_DESCRIBE` is not `0`. The join declaring every video line was ended
/// with 410 "InvalidFinalAnswerMediaDescriptions" (live 2026-11-20); `video` is cleared for the
/// audio-only rejoin that follows such a refusal ([`super::fallback`]).
pub fn join_modalities(video: bool) -> &'static [Modality] {
    if video {
        modalities_by(compat::var_os("IRONTEAMS_MEETING_VIDEO_DESCRIBE").as_deref())
    } else {
        &[Modality::Audio]
    }
}

fn modalities_by(v: Option<&std::ffi::OsStr>) -> &'static [Modality] {
    if v.is_none_or(|v| v != "0") {
        &[Modality::Audio, Modality::ScreenViewer]
    } else {
        &[Modality::Audio]
    }
}

/// Which picture each of our lines (by mid) draws.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Routes {
    share: Option<String>,
    slots: Vec<String>,
}

impl Routes {
    /// The sharing line is the stage's content, a gallery line its slot; anything else (the
    /// camera line, a line not known yet) is the other side's video, as before lines were told
    /// apart.
    fn slot_for(&self, mid: Option<&str>) -> VideoSlot {
        let Some(mid) = mid else {
            return VideoSlot::Remote;
        };
        if self.share.as_deref() == Some(mid) {
            return VideoSlot::Content;
        }
        match self.slots.iter().position(|s| s == mid) {
            Some(i) => VideoSlot::Gallery(i),
            None => VideoSlot::Remote,
        }
    }
}

fn width_for(slot: VideoSlot) -> usize {
    match slot {
        VideoSlot::Content => CONTENT_WIDTH,
        VideoSlot::Gallery(_) => TILE_WIDTH,
        VideoSlot::Remote | VideoSlot::SelfView | VideoSlot::Preview => REMOTE_WIDTH,
    }
}

/// How wide the `Remote` and `Content` lines draw: their full width while some surface shows
/// them, 0 (decoded, not drawn) while none does. One pair per call, handed to every such line it
/// starts: the `Remote` line can come without a mid, so `RemoteVideo::widths` cannot hold it.
#[derive(Clone)]
struct SeenWidths {
    remote: Arc<AtomicUsize>,
    content: Arc<AtomicUsize>,
}

/// A call starts with every line seen.
impl Default for SeenWidths {
    fn default() -> Self {
        SeenWidths {
            remote: Arc::new(AtomicUsize::new(REMOTE_WIDTH)),
            content: Arc::new(AtomicUsize::new(CONTENT_WIDTH)),
        }
    }
}

impl SeenWidths {
    /// The lines `seen` names draw at full width from their next picture on, the others not at
    /// all; nothing changes unless the lines `follow` what is seen.
    fn set(&self, seen: Seen, follow: bool) {
        if !follow {
            return;
        }
        let width = |on: bool, full: usize| if on { full } else { 0 };
        self.remote
            .store(width(seen.remote, REMOTE_WIDTH), Ordering::Relaxed);
        self.content
            .store(width(seen.content, CONTENT_WIDTH), Ordering::Relaxed);
    }
}

/// The width a new line on `slot` draws at, which may change while it runs: a gallery line's
/// is its subscription's (by mid), the `Remote` and `Content` lines' what is seen; any other
/// line's is fixed.
fn line_width_for(
    slot: VideoSlot,
    mid: Option<&str>,
    widths: &Mutex<HashMap<String, Arc<AtomicUsize>>>,
    seen: &SeenWidths,
) -> Arc<AtomicUsize> {
    match (slot, mid) {
        (VideoSlot::Gallery(_), Some(mid)) => line_width(widths, mid),
        (VideoSlot::Remote, _) => Arc::clone(&seen.remote),
        (VideoSlot::Content, _) => Arc::clone(&seen.content),
        _ => Arc::new(AtomicUsize::new(width_for(slot))),
    }
}

/// The call leg's `applyChannelParameters` link, or `{callLeg}/applyChannelParameters` (as the
/// `updateMediaDescriptions` fallback; UNVERIFIED).
fn apply_link(links: &Links) -> Option<String> {
    links
        .get("applyChannelParameters")
        .map(str::to_owned)
        .or_else(|| {
            links
                .get("callLeg")
                .map(|leg| format!("{}/applyChannelParameters", leg.trim_end_matches('/')))
        })
}

/// One call's remote video.
#[derive(Default)]
pub struct RemoteVideo {
    routes: Arc<Mutex<Routes>>,
    /// The gallery slots: (mid, `x-source-streamid`).
    table: Vec<(String, u32)>,
    /// The sharing line, when the answer gave it a stream id.
    share_line: Option<(String, u32)>,
    /// Who each slot is subscribed to: (MRI, camera MSI).
    held: Vec<Option<(String, u32)>>,
    /// The tile role each slot's subscription asked for (its size).
    held_roles: Vec<Option<TileRole>>,
    /// Who the window shows and how large, in priority order ([`Self::set_view`]); `None` until
    /// it says: the latest speakers then.
    view: Option<Vec<(String, TileRole)>>,
    /// How wide each gallery line's decoder draws (by mid): its subscription's tile width.
    widths: Arc<Mutex<HashMap<String, Arc<AtomicUsize>>>>,
    /// How wide the `Remote` and `Content` lines draw ([`Self::set_seen`]).
    seen: SeenWidths,
    /// When each line (by mid) last drew a picture.
    frames: Arc<Mutex<HashMap<String, Instant>>>,
    /// The service refused a role-sized subscription (set by the sending task).
    refused: Arc<AtomicBool>,
    /// Role sizes given up for the rest of the call: every slot asks for the gallery size.
    sizes_off: bool,
    /// When each slot that had drawn pictures was asked for a role size: watched for a stall.
    resized: Vec<Option<Instant>>,
    /// The share subscribed to: (MRI, share MSI).
    share_held: Option<(String, u32)>,
    /// The `sequenceNumber` of the last subscription.
    sequence: u64,
    /// Sends the subscriptions in order.
    requests: Option<mpsc::UnboundedSender<(String, SourceRequest, u64)>>,
    router: Option<JoinHandle<()>>,
    /// The presenter's name the UI was last told.
    presenter: Option<String>,
    /// We present a screen ourselves: a meeting has one presenter, so nobody else does, and the
    /// roster must not make our own share look like someone else's (see [`presenter_mri`]).
    own_share: bool,
    /// The other side of a person-to-person (1:1) call shares a screen: its last offer sends on
    /// a sharing line our answer receives on ([`peer_shares`]). Such a call's roster names no
    /// media streams, so it alone says who presents there.
    peer_share: bool,
    /// Someone presents but the sharing line was not checked yet because the media answer was
    /// not applied ([`Self::check_share_line`]): their name.
    unchecked_presenter: Option<String>,
}

impl RemoteVideo {
    /// Draws the video of a session's [`calling::media::MediaEvents::video`]; replaces what a
    /// previous session drew.
    pub fn show(&mut self, mut packets: mpsc::Receiver<VideoPacket>, sink: &EventSink) {
        if let Some(r) = self.router.take() {
            r.abort();
        }
        let routes = Arc::clone(&self.routes);
        let widths = Arc::clone(&self.widths);
        let seen = self.seen.clone();
        let drawn_at = Arc::clone(&self.frames);
        let sink = sink.clone();
        self.router = Some(tokio::spawn(async move {
            let mut lines: HashMap<Option<Arc<str>>, mpsc::Sender<VideoPacket>> = HashMap::new();
            while let Some(mut p) = packets.recv().await {
                let tx = lines.entry(p.mid.clone()).or_insert_with(|| {
                    let slot = lock(&routes).slot_for(p.mid.as_deref());
                    // Which line carries what (a meeting's unasked stream comes as `Remote`).
                    tracing::info!(mid = ?p.mid, ?slot, "remote video line started");
                    let (tx, rx) = mpsc::channel(LINE_QUEUE);
                    // A gallery line draws at the width its subscription asked for, the
                    // `Remote` and `Content` lines at the width of what is seen; both may change
                    // while it runs.
                    let width = line_width_for(slot, p.mid.as_deref(), &widths, &seen);
                    let frames = spawn_decoder_sized(rx, p.mid.clone(), Arc::clone(&width));
                    tokio::spawn(forward_frames(
                        frames,
                        p.mid.clone(),
                        width,
                        Arc::clone(&routes),
                        Arc::clone(&drawn_at),
                        sink.clone(),
                    ));
                    tx
                });
                // One line is one picture, whichever track (SSRC) webrtc-rs reports it on: a
                // slot that changes person may come on a new one.
                if let Some(mid) = &p.mid {
                    p.track = Arc::clone(mid);
                }
                let _ = tx.try_send(p);
            }
        }));
    }

    /// Stops drawing and clears every remote picture.
    pub fn stop(&mut self, sink: &EventSink) {
        if let Some(r) = self.router.take() {
            r.abort();
        }
        sink.video(VideoSlot::Remote, None);
        sink.video(VideoSlot::Content, None);
        for i in 0..self.table.len() {
            sink.video(VideoSlot::Gallery(i), None);
        }
    }

    /// Reads the lines of a negotiated session: its gallery slots' and sharing line's mids, and
    /// their `x-source-streamid`s in the media server's SDP (`sdp`, an answer or its offer). A
    /// re-offer on the same session keeps the stream ids it does not name; a fresh session
    /// ([`Phase::Restart`]) reads its own. Every subscription starts over.
    pub async fn negotiated(&mut self, media: &MediaSession, sdp: &str, phase: Phase) {
        let own = media.video_mid(VideoRole::ApplicationSharing).await;
        let mids = media.slot_mids().await;
        self.place(sdp, own, mids, phase);
    }

    /// [`Self::negotiated`] with what the session says: `own`, the mid of our sharing
    /// transceiver (the share's line only while there is no `sdp` to read it from: a direct call's
    /// start), and `mids`, the gallery lines it placed. The sharing line is read from `sdp` every
    /// time: the peer's share that stopped and starts again comes on a new mid, our transceiver
    /// keeps the old one.
    fn place(&mut self, sdp: &str, own: Option<String>, mids: Vec<String>, phase: Phase) {
        let ids = source_stream_ids(sdp);
        let share = if sdp.is_empty() {
            own
        } else {
            live_mid_of_role(sdp, VideoRole::ApplicationSharing)
        };
        let slot_lines = mids.len();
        let same_session = phase == Phase::Reoffer;
        let known = if same_session { &self.table[..] } else { &[] };
        self.table = slot_table(mids, &ids, known);
        let known_share = self.share_line.take().filter(|_| same_session);
        self.share_line = share.as_ref().and_then(|mid| {
            let id = ids
                .get(mid)
                .copied()
                .or_else(|| known_share.filter(|(m, _)| m == mid).map(|(_, id)| id))?;
            Some((mid.clone(), id))
        });
        *lock(&self.routes) = Routes {
            share: share.clone(),
            slots: self.table.iter().map(|(mid, _)| mid.clone()).collect(),
        };
        self.held = vec![None; self.table.len()];
        self.held_roles = vec![None; self.table.len()];
        self.share_held = None;
        // `slots`: the gallery lines that can be subscribed (placed, with a stream id);
        // `slot_lines`: the gallery lines the negotiation placed at all.
        tracing::info!(
            phase = %phase.name(),
            slots = self.table.len(),
            slot_lines,
            share = self.share_line.is_some(),
            share_mid = ?share,
            "remote video lines"
        );
        // What receiver feedback each video line actually negotiated: is transport-cc/REMB there,
        // and did the answer carry any bandwidth or fmtp caps? Read once per negotiation so a live
        // run answers it from the SDP we really negotiated, not a guess (measurement only).
        for summary in video_feedback_summary(sdp) {
            tracing::info!(phase = %phase.name(), summary = %summary, "negotiated video feedback");
        }
    }

    /// Whether a media server routes this session's video: its SDP gave a gallery slot or the
    /// sharing line an `x-source-streamid`, so nothing comes on them until subscribed. A meeting,
    /// and a 1:1 call whose media the server took over (a media restart with `x-plaza-msi-range`,
    /// live 2026-11-25); never a person-to-person call, whose browser SDP names no stream ids.
    pub fn subscribes(&self) -> bool {
        !self.table.is_empty() || self.share_line.is_some()
    }

    /// The gallery slot showing `mri`'s camera.
    pub fn slot_of(&self, mri: &str) -> Option<usize> {
        self.held
            .iter()
            .position(|h| h.as_ref().is_some_and(|(m, _)| m == mri))
    }

    /// Who the window shows and how large ([`super::view_plan::visible_roles`]); true when the
    /// slots should follow (it changed, and `IRONTEAMS_VIDEO_SUBSCRIBE` is not `static`).
    pub fn set_view(&mut self, view: Vec<(String, TileRole)>) -> bool {
        if !follows_view() || self.view.as_ref() == Some(&view) {
            return false;
        }
        self.view = Some(view);
        true
    }

    /// Which of the `Remote` and `Content` lines some surface shows: a line nobody sees is
    /// decoded but not drawn, from its next picture on. Does nothing with
    /// `IRONTEAMS_VIDEO_SUBSCRIBE=static`, where every line is drawn as before.
    pub fn set_seen(&self, seen: Seen) {
        self.seen.set(seen, follows_view());
    }

    /// Whether the slots must give up role sizes now: the service refused one (the sending task
    /// says so), or a line resized while it drew has sent nothing for [`RESIZE_STALL`] since.
    /// True once, when it gives them up for the rest of the call; the caller then re-plans
    /// ([`Self::reselect`]), which asks every resized slot again at the gallery size.
    pub fn check_fallback(&mut self, now: Instant) -> bool {
        if self.sizes_off {
            return false;
        }
        let refused = self.refused.load(Ordering::Relaxed);
        let frames = lock_frames(&self.frames);
        let stalled = self.table.iter().zip(&self.resized).any(|((mid, _), at)| {
            at.is_some_and(|at| {
                let drew_since = frames.get(mid).is_some_and(|f| *f >= at);
                !drew_since && now.saturating_duration_since(at) >= RESIZE_STALL
            })
        });
        drop(frames);
        if !refused && !stalled {
            return false;
        }
        tracing::warn!(
            refused,
            stalled,
            "role sizes refused; falling back to static subscriptions"
        );
        self.sizes_off = true;
        self.resized.iter_mut().for_each(|r| *r = None);
        true
    }

    /// Who the slots should show, in priority order, and at which size: the window's view (the
    /// people on screen with a camera that sends), else the latest speakers (by `spoke`) at the
    /// gallery size.
    fn wanted(
        &self,
        roster: &Roster,
        me: &str,
        spoke: impl Fn(&str) -> u64,
    ) -> Vec<((String, u32), TileRole)> {
        let mut candidates = roster.video_candidates(me);
        match &self.view {
            Some(view) => view
                .iter()
                .filter_map(|(mri, role)| {
                    let c = candidates.iter().find(|(m, _)| m == mri)?;
                    // Role sizes refused: who is on screen still decides, at the gallery size.
                    let role = if self.sizes_off {
                        TileRole::Gallery
                    } else {
                        *role
                    };
                    Some((c.clone(), role))
                })
                .collect(),
            None => {
                // Stable: people who never spoke keep the roster's order.
                candidates.sort_by_key(|(mri, _)| std::cmp::Reverse(spoke(mri)));
                candidates
                    .into_iter()
                    .map(|c| (c, TileRole::Gallery))
                    .collect()
            }
        }
    }

    /// The subscriptions the roster and the window now call for: the others' cameras into the
    /// slots ([`Self::wanted`]: who is on screen, each at their tile's size; nobody off screen),
    /// and the share someone else presents onto the sharing line. A slot is asked again when its
    /// person or its size changed; slots whose person changed are cleared through `cleared`.
    fn plan(
        &mut self,
        roster: &Roster,
        me: &str,
        spoke: impl Fn(&str) -> u64,
        mut cleared: impl FnMut(usize),
    ) -> Vec<SourceRequest> {
        let wanted = self.wanted(roster, me, spoke);
        let who: Vec<(String, u32)> = wanted.iter().map(|(c, _)| c.clone()).collect();
        let next = plan_receive(&self.held, &who);
        let role_of = |held: &Option<(String, u32)>| {
            let held = held.as_ref()?;
            wanted.iter().find(|(c, _)| c == held).map(|(_, r)| *r)
        };
        let roles: Vec<Option<TileRole>> = next.iter().map(role_of).collect();
        self.held_roles.resize(self.table.len(), None);
        self.resized.resize(self.table.len(), None);
        let now = Instant::now();
        let mut out = Vec::new();
        for (i, ((mid, msid), (before, after))) in self
            .table
            .iter()
            .zip(self.held.iter().zip(&next))
            .enumerate()
        {
            let role = roles[i];
            if before == after && self.held_roles[i] == role {
                continue;
            }
            let same_person = before.as_ref().map(|b| &b.0) == after.as_ref().map(|a| &a.0);
            if !same_person {
                cleared(i);
            }
            if let Some(role) = role {
                set_line_width(&self.widths, mid, width_of(role));
            }
            // The same person asked for a role size while their line draws: if it then goes
            // quiet, the service did not take the size ([`Self::check_fallback`]).
            let drew = lock_frames(&self.frames).contains_key(mid);
            self.resized[i] = (same_person
                && after.is_some()
                && role.is_some_and(|r| r != TileRole::Gallery)
                && drew)
                .then_some(now);
            let size = role.map(TileRole::size);
            tracing::info!(
                slot = i,
                mid = %mid,
                mri = after.as_ref().map_or("", |(m, _)| m.as_str()),
                role = role.map_or("off screen", TileRole::name),
                width = size.map_or(0, |s| s.width),
                height = size.map_or(0, |s| s.height),
                fps = size.map_or(0, |s| s.fps),
                "video subscription changed"
            );
            out.push(SourceRequest {
                mid: mid.clone(),
                stream_msid: *msid,
                source: after.as_ref().map(|(_, source)| *source),
                limits: role.map_or(TILE_LIMITS, limits_of),
            });
        }
        self.held_roles = roles;
        self.held = next;
        if let Some((mid, msid)) = &self.share_line {
            let sharer = if self.own_share {
                None
            } else {
                roster.screen_sharer(me)
            };
            if sharer != self.share_held {
                out.push(SourceRequest {
                    mid: mid.clone(),
                    stream_msid: *msid,
                    source: sharer.as_ref().map(|(_, source)| *source),
                    limits: SCREEN_LIMITS,
                });
                self.share_held = sharer;
            }
        }
        out
    }

    /// Follows a roster change where a media server routes the video ([`Self::subscribes`]):
    /// sends the subscriptions it calls for.
    pub fn reselect(
        &mut self,
        ngc: &NgcClient,
        s: &CallSession,
        links: &Links,
        roster: &Roster,
        spoke: impl Fn(&str) -> u64,
        sink: &EventSink,
    ) {
        let me = s.me.mri.clone();
        let requests = self.plan(roster, &me, spoke, |i| {
            sink.video(VideoSlot::Gallery(i), None);
        });
        if requests.is_empty() {
            return;
        }
        let Some(url) = apply_link(links) else {
            tracing::warn!("no applyChannelParameters link: remote video not subscribed");
            return;
        };
        let queue = self.requests.get_or_insert_with(|| {
            let (tx, mut rx) = mpsc::unbounded_channel::<(String, SourceRequest, u64)>();
            let (ngc, s) = (ngc.clone(), s.clone());
            let refused = Arc::clone(&self.refused);
            tokio::spawn(async move {
                while let Some((url, r, n)) = rx.recv().await {
                    match ngc.apply_channel_parameters(&s, &url, &r, n).await {
                        Ok(()) => tracing::info!(
                            mid = %r.mid,
                            source = ?r.source,
                            stream = r.stream_msid,
                            sequence = n,
                            "video subscribed"
                        ),
                        Err(e) => {
                            tracing::warn!(
                                %e,
                                mid = %r.mid,
                                source = ?r.source,
                                stream = r.stream_msid,
                                max_fs = r.limits.max_fs,
                                sequence = n,
                                "video subscription refused"
                            );
                            note_refusal(&refused, &r);
                        }
                    }
                }
            });
            tx
        });
        for r in requests {
            self.sequence += 1;
            tracing::info!(
                mid = %r.mid,
                source = ?r.source,
                sequence = self.sequence,
                "video subscription sent"
            );
            let _ = queue.send((url.clone(), r, self.sequence));
        }
    }

    /// Tells whether we present a screen ourselves; true when that changed (the subscription and
    /// the presenter's name are then due again).
    pub fn set_own_share(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.own_share, on) != on
    }

    /// The negotiation left us a sharing line someone else's screen can arrive on. None when the
    /// media server closed it (live 2026-12-02: a group chat's call answered as a 1:1 call, whose
    /// re-offer closed every video line; the stage waited for the shared screen for good).
    pub fn can_show_share(&self) -> bool {
        lock(&self.routes).share.is_some()
    }

    /// Whether to say that `presenter`'s screen has no sharing line to arrive on. `changed` is
    /// the presenter's name when it just changed ([`Self::presenter_changed`]; empty: nobody).
    /// While the media answer is not applied (`answered` false: a join's, whose lines are not
    /// known yet) nothing is said and the check is kept; the next call once it is applied
    /// answers it, so a join while someone presents no longer warns before the lines exist
    /// (live 2026-12-09 and 2026-12-15). Said once per presenter.
    pub fn check_share_line(&mut self, changed: Option<&str>, answered: bool) -> Option<String> {
        if let Some(name) = changed {
            self.unchecked_presenter = (!name.is_empty()).then(|| name.to_owned());
        }
        if !answered {
            return None;
        }
        let name = self.unchecked_presenter.take()?;
        (!self.can_show_share()).then_some(name)
    }

    /// Tells whether the other side of a 1:1 call shares a screen by its SDP ([`peer_shares`]);
    /// true when that changed.
    pub fn set_peer_share(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.peer_share, on) != on
    }

    /// The presenter's name when it changed since last told: someone else in the roster shares
    /// a screen, or the roster names them the content-sharing session's presenter
    /// (`contentSharing`, UNVERIFIED) before their stream sends, or the other side of a 1:1 call
    /// re-offered its sharing line sending ([`Self::set_peer_share`]; empty: nobody).
    pub fn presenter_changed(&mut self, roster: &Roster, me: &str) -> Option<String> {
        let peer = self.peer_share && !self.own_share;
        let mri = presenter_mri(roster, me, self.own_share)
            .or_else(|| other_person(roster, me).filter(|_| peer));
        let name = match mri.and_then(|mri| roster.get(&mri).map(|p| p.display_name.clone())) {
            Some(n) if !n.is_empty() => n,
            Some(_) => "Someone".to_owned(),
            // The 1:1 peer shares, before the roster lists them.
            None if peer => "Someone".to_owned(),
            None => String::new(),
        };
        (self.presenter.as_ref() != Some(&name)).then(|| {
            self.presenter = Some(name.clone());
            name
        })
    }
}

/// Who else presents: the one whose share sends, else the content-sharing presenter. Nobody
/// while we present (`own_share`): the meeting has one content-sharing session, and whatever the
/// roster shows of it then (the other side's endpoint mirrors our own share) is not their screen.
pub fn presenter_mri(roster: &Roster, me: &str, own_share: bool) -> Option<String> {
    if own_share {
        return None;
    }
    roster
        .screen_sharer(me)
        .map(|(mri, _)| mri)
        .or_else(|| roster.content_presenter(me))
}

/// The name of the other side of a 1:1 call, when the roster lists them.
pub fn other_name(roster: &Roster, me: &str) -> Option<String> {
    let mri = other_person(roster, me)?;
    roster
        .get(&mri)
        .map(|p| p.display_name.clone())
        .filter(|n| !n.is_empty())
}

/// The first other connected person in the roster: the other side of a 1:1 call.
fn other_person(roster: &Roster, me: &str) -> Option<String> {
    roster
        .participants()
        .iter()
        .find(|p| p.mri != me && p.presence == Presence::Connected)
        .map(|p| p.mri.clone())
}

/// Whether the other side of a person-to-person (1:1) call shares a screen: its `offer` sends on
/// its live sharing line (`sendonly`/`sendrecv`) and our `answer` receives on that line. A 1:1
/// share is the sharer's re-offer and nothing else (NoSlacking `docs/research/teams-calls.md`
/// §C.6, recorded): no roster stream and no content-sharing session name it, so the presenter
/// came from nowhere and the stage never said someone presents (live 2026-12-14). Only for a
/// call no media server routes: a media server offers its sharing line `sendonly` whoever
/// presents.
pub fn peer_shares(offer: &str, answer: &str) -> bool {
    let role = VideoRole::ApplicationSharing;
    let Some(mid) = live_mid_of_role(offer, role) else {
        return false;
    };
    let they_send = matches!(
        live_role_direction(offer, role).as_deref(),
        Some("sendonly" | "sendrecv")
    );
    let same_line = live_mid_of_role(answer, role).as_deref() == Some(mid.as_str());
    let we_receive = matches!(
        live_role_direction(answer, role).as_deref(),
        Some("recvonly" | "sendrecv")
    );
    they_send && same_line && we_receive
}

/// A short summary of each `m=video` line's receiver feedback in a negotiated `sdp`: its
/// `rtcp-fb` types (nack, pli, transport-cc, remb, fir…), the extmaps present (is transport-wide-cc
/// or abs-send-time negotiated?), and any bandwidth or fmtp caps (`b=`, `max-fs`, `max-br`,
/// `max-fps`, `max-mbps`). One string per `m=video` line; empty for an empty `sdp` (a direct
/// call's start). This only reads the SDP for a log line; it does not change negotiation.
fn video_feedback_summary(sdp: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_video = false;
    let mut mid = String::new();
    let (mut fb, mut ext, mut bw, mut caps): (Vec<String>, Vec<String>, Vec<String>, Vec<String>) =
        Default::default();
    let push = |mid: &str, fb: &[String], ext: &[String], bw: &[String], caps: &[String]| {
        format!(
            "mid={} rtcp-fb=[{}] extmap=[{}] bandwidth=[{}] fmtp-caps=[{}]",
            if mid.is_empty() { "?" } else { mid },
            fb.join(", "),
            ext.join(", "),
            bw.join(", "),
            caps.join(", "),
        )
    };
    for line in sdp.split('\n').map(|l| l.trim_end_matches('\r')) {
        if let Some(rest) = line.strip_prefix("m=") {
            if in_video {
                out.push(push(&mid, &fb, &ext, &bw, &caps));
            }
            in_video = rest.starts_with("video");
            mid.clear();
            fb.clear();
            ext.clear();
            bw.clear();
            caps.clear();
        } else if !in_video {
            continue;
        } else if let Some(m) = line.strip_prefix("a=mid:") {
            mid = m.to_owned();
        } else if let Some(f) = line.strip_prefix("a=rtcp-fb:") {
            // "<pt> <type> [param]" -> keep "<type> [param]".
            if let Some((_, typ)) = f.split_once(' ') {
                let typ = typ.to_owned();
                if !fb.contains(&typ) {
                    fb.push(typ);
                }
            }
        } else if let Some(e) = line.strip_prefix("a=extmap:") {
            // The URI is the last token; keep its final path segment (abs-send-time, …).
            if let Some(uri) = e.split_whitespace().last() {
                let short = uri.rsplit('/').next().unwrap_or(uri).to_owned();
                if !ext.contains(&short) {
                    ext.push(short);
                }
            }
        } else if let Some(b) = line.strip_prefix("b=") {
            bw.push(b.to_owned());
        } else if let Some(fmtp) = line.strip_prefix("a=fmtp:") {
            // "<pt> key=val;key=val;…" — drop the payload type, keep the caps.
            let params = fmtp.split_once(' ').map_or(fmtp, |(_, p)| p);
            for part in params.split(';').map(str::trim) {
                if ["max-fs=", "max-br=", "max-fps=", "max-mbps="]
                    .iter()
                    .any(|k| part.starts_with(k))
                {
                    caps.push(part.to_owned());
                }
            }
        }
    }
    if in_video {
        out.push(push(&mid, &fb, &ext, &bw, &caps));
    }
    out
}

/// A refused subscription that asked for a role size (not the gallery's or the share's) gives
/// role sizes up ([`RemoteVideo::check_fallback`]); true when it did.
fn note_refusal(refused: &AtomicBool, r: &SourceRequest) -> bool {
    let role_sized = r.source.is_some() && r.limits != TILE_LIMITS && r.limits != SCREEN_LIMITS;
    if role_sized {
        refused.store(true, Ordering::Relaxed);
    }
    role_sized
}

fn lock_frames(
    frames: &Mutex<HashMap<String, Instant>>,
) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
    frames.lock().unwrap_or_else(|e| e.into_inner())
}

/// The width a gallery line's decoder draws at (by mid), shared with [`RemoteVideo::plan`]: the
/// gallery size until a subscription says otherwise.
fn line_width(widths: &Mutex<HashMap<String, Arc<AtomicUsize>>>, mid: &str) -> Arc<AtomicUsize> {
    let mut w = widths.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        w.entry(mid.to_owned())
            .or_insert_with(|| Arc::new(AtomicUsize::new(TILE_WIDTH))),
    )
}

/// The gallery line `mid` draws `width` wide from its next picture on (and from its first, when
/// the subscription comes before it sends).
fn set_line_width(widths: &Mutex<HashMap<String, Arc<AtomicUsize>>>, mid: &str, width: usize) {
    line_width(widths, mid).store(width, Ordering::Relaxed);
}

fn lock(routes: &Mutex<Routes>) -> std::sync::MutexGuard<'_, Routes> {
    routes.lock().unwrap_or_else(|e| e.into_inner())
}

/// Draws one line's pictures where the line's route says, until its decoder ends; a line idle
/// for [`IDLE`] is cleared until it sends again, and so is one whose route moved on (a share's
/// line a re-offer declined: its last picture must not stay on the stage). A line nobody sees
/// (`width` 0) sends nothing and is not idle: its last picture stays until it is seen again.
async fn forward_frames(
    mut frames: mpsc::Receiver<RgbFrame>,
    mid: Option<Arc<str>>,
    width: Arc<AtomicUsize>,
    routes: Arc<Mutex<Routes>>,
    drawn_at: Arc<Mutex<HashMap<String, Instant>>>,
    sink: EventSink,
) {
    let mut drawn: Option<VideoSlot> = None;
    let mut last = tokio::time::Instant::now();
    let mut check = tokio::time::interval(ROUTE_CHECK);
    loop {
        tokio::select! {
            f = frames.recv() => {
                let Some(f) = f else { break };
                last = tokio::time::Instant::now();
                if let Some(mid) = mid.as_deref() {
                    let mut at = lock_frames(&drawn_at);
                    match at.get_mut(mid) {
                        Some(t) => *t = Instant::now(),
                        None => {
                            // The line's first picture on screen, once per line and call: with
                            // `remote video line started` and the decoder's logs it shows where a
                            // line that stays empty stopped.
                            tracing::info!(mid, width = f.width, height = f.height, "remote video first frame drawn");
                            at.insert(mid.to_owned(), Instant::now());
                        }
                    }
                }
                let slot = lock(&routes).slot_for(mid.as_deref());
                if let Some(old) = drawn.filter(|old| *old != slot) {
                    sink.video(old, None);
                }
                drawn = Some(slot);
                sink.video(slot, Some(f));
            }
            _ = check.tick() => {
                if width.load(Ordering::Relaxed) == 0 {
                    last = tokio::time::Instant::now();
                }
                let slot = lock(&routes).slot_for(mid.as_deref());
                if (drawn.is_some_and(|old| old != slot) || last.elapsed() >= IDLE)
                    && let Some(old) = drawn.take()
                {
                    sink.video(old, None);
                }
            }
        }
    }
    if let Some(old) = drawn {
        sink.video(old, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_web_client_layout_is_the_default_and_the_other_is_one_switch_away() {
        assert_eq!(layout_by(None), VideoLayout::WebClient);
        assert_eq!(layout_by(Some("web".as_ref())), VideoLayout::WebClient);
        assert_eq!(
            layout_by(Some("sharing-second".as_ref())),
            VideoLayout::SharingSecond
        );
    }

    #[test]
    fn a_meeting_join_declares_its_video_lines_unless_switched_off_or_refused() {
        let declared = [Modality::Audio, Modality::ScreenViewer];
        assert_eq!(modalities_by(None), declared);
        assert_eq!(modalities_by(Some("".as_ref())), declared);
        assert_eq!(modalities_by(Some("1".as_ref())), declared);
        assert_eq!(modalities_by(Some("0".as_ref())), [Modality::Audio]);
        // The audio-only rejoin after a refusal never declares them.
        assert_eq!(join_modalities(false), [Modality::Audio]);
    }
    use serde_json::json;

    fn roster(people: serde_json::Value) -> Roster {
        let mut r = Roster::default();
        r.apply(&json!({"type": "Delta", "participants": people}));
        r
    }

    fn person(name: &str, camera: Option<u32>, screen: Option<u32>) -> serde_json::Value {
        let mut streams = vec![json!({"type": "audio", "sourceId": 1, "direction": "sendrecv"})];
        if let Some(c) = camera {
            streams.push(json!({"type": "video", "label": "main-video", "sourceId": c, "direction": "sendonly"}));
        }
        if let Some(s) = screen {
            streams.push(
                json!({"type": "applicationsharing-video", "sourceId": s, "direction": "sendrecv"}),
            );
        }
        json!({"version": 1, "state": "active", "details": {"displayName": name},
               "endpoints": {"ep": {"call": {"mediaStreams": streams}}}})
    }

    fn with_lines(slots: usize, share: bool) -> RemoteVideo {
        RemoteVideo {
            table: (0..slots)
                .map(|i| (format!("{}", i + 3), 4000 + i as u32))
                .collect(),
            held: vec![None; slots],
            share_line: share.then(|| ("2".to_owned(), 3000)),
            ..Default::default()
        }
    }

    #[test]
    fn lines_route_to_the_stage_a_slot_or_the_other_side() {
        let r = Routes {
            share: Some("2".into()),
            slots: vec!["3".into(), "4".into()],
        };
        assert_eq!(r.slot_for(Some("2")), VideoSlot::Content);
        assert_eq!(r.slot_for(Some("4")), VideoSlot::Gallery(1));
        assert_eq!(r.slot_for(Some("1")), VideoSlot::Remote);
        assert_eq!(r.slot_for(None), VideoSlot::Remote);
    }

    #[test]
    fn the_latest_speakers_get_the_slots_and_keep_them() {
        let mut v = with_lines(2, false);
        let r = roster(json!({
            "8:me": person("Me", Some(10), None),
            "8:a": person("Ada", Some(11), None),
            "8:b": person("Bo", Some(12), None),
            "8:c": person("Cy", Some(13), None),
            "8:d": person("Di", None, None),
        }));
        let spoke = |m: &str| if m == "8:c" { 5 } else { 0 };
        let mut cleared = Vec::new();
        let first = v.plan(&r, "8:me", spoke, |i| cleared.push(i));
        let asked: Vec<_> = first.iter().map(|q| (q.mid.as_str(), q.source)).collect();
        assert_eq!(asked, [("3", Some(13)), ("4", Some(11))]);
        assert_eq!(first[0].stream_msid, 4000);
        assert_eq!(v.slot_of("8:c"), Some(0));
        assert_eq!(v.slot_of("8:me"), None);
        assert!(
            v.plan(&r, "8:me", spoke, |_| {}).is_empty(),
            "nothing changed"
        );
        assert_eq!(cleared, [0, 1]);
    }

    /// The `controlInfo` a request posts.
    fn control_info(r: &SourceRequest) -> serde_json::Value {
        let body = r.body(1);
        let inner: serde_json::Value = serde_json::from_str(
            body["applyChannelParameters"]["multiChannelParameter"]["mediaParameter"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        inner["controlVideoStreaming"]["controlInfo"].clone()
    }

    fn three_cameras() -> Roster {
        roster(json!({
            "8:me": person("Me", Some(10), None),
            "8:a": person("Ada", Some(11), None),
            "8:b": person("Bo", Some(12), None),
            "8:c": person("Cy", Some(13), None),
        }))
    }

    fn width(v: &RemoteVideo, mid: &str) -> usize {
        line_width(&v.widths, mid).load(Ordering::Relaxed)
    }

    #[test]
    fn a_stage_tile_asks_for_720p_and_a_person_off_screen_for_nothing() {
        let mut v = with_lines(2, false);
        let r = three_cameras();
        // Before the window says, the latest speakers at the gallery size.
        let first = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|q| q.limits == TILE_LIMITS));
        assert_eq!((v.slot_of("8:a"), v.slot_of("8:b")), (Some(0), Some(1)));

        // Bo is pinned: on the stage, alone on screen.
        assert!(v.set_view(vec![("8:b".into(), TileRole::Stage)]));
        assert!(
            !v.set_view(vec![("8:b".into(), TileRole::Stage)]),
            "unchanged"
        );
        let mut cleared = Vec::new();
        let asked = v.plan(&r, "8:me", |_| 0, |i| cleared.push(i));
        assert_eq!(asked.len(), 2);
        // Ada is off screen: her slot stops.
        assert_eq!(asked[0].mid, "3");
        assert_eq!(control_info(&asked[0])["sourceId"], -1);
        assert_eq!(cleared, [0]);
        // Bo keeps his slot, asked again at 720p, and his line draws 1280 wide.
        assert_eq!((asked[1].mid.as_str(), asked[1].source), ("4", Some(12)));
        let c = control_info(&asked[1]);
        assert_eq!(c["fmtParams"][0]["max-fs"], 3600);
        assert_eq!(c["fmtParams"][0]["max-fps"], 3000);
        assert_eq!(width(&v, "4"), 1280);
        assert!(v.plan(&r, "8:me", |_| 0, |_| {}).is_empty(), "settled");
    }

    #[test]
    fn strip_tiles_ask_for_180p_and_a_size_change_alone_asks_again() {
        let mut v = with_lines(2, false);
        let r = three_cameras();
        v.set_view(vec![
            ("8:c".into(), TileRole::Gallery),
            ("8:a".into(), TileRole::Gallery),
        ]);
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        let who: Vec<_> = asked.iter().map(|q| (q.mid.as_str(), q.source)).collect();
        assert_eq!(who, [("3", Some(13)), ("4", Some(11))]);
        assert!(asked.iter().all(|q| q.limits == TILE_LIMITS));
        assert_eq!(width(&v, "3"), 640);
        // A share took the stage: the same people, now in the filmstrip.
        v.set_view(vec![
            ("8:c".into(), TileRole::Strip),
            ("8:a".into(), TileRole::Strip),
        ]);
        let mut cleared = Vec::new();
        let asked = v.plan(&r, "8:me", |_| 0, |i| cleared.push(i));
        assert_eq!(asked.len(), 2, "both slots asked again");
        assert!(cleared.is_empty(), "nobody changed slot");
        for q in &asked {
            let c = control_info(q);
            assert_eq!(c["fmtParams"][0]["max-fs"], 240);
            assert_eq!(c["fmtParams"][0]["max-fps"], 1500);
        }
        assert_eq!(width(&v, "3"), 320);
        assert_eq!((v.slot_of("8:c"), v.slot_of("8:a")), (Some(0), Some(1)));
    }

    #[test]
    fn people_on_screen_without_a_camera_take_no_slot() {
        let mut v = with_lines(2, false);
        let r = roster(json!({
            "8:a": person("Ada", None, None),
            "8:b": person("Bo", Some(12), None),
        }));
        v.set_view(vec![
            ("8:a".into(), TileRole::Stage),
            ("8:b".into(), TileRole::Strip),
        ]);
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(asked.len(), 1);
        assert_eq!((asked[0].source, asked[0].limits.max_fs), (Some(12), 240));
    }

    /// No live meeting has confirmed 720p or 180p: a refused role size puts every slot back at
    /// the gallery size, once, for the rest of the call.
    #[test]
    fn a_refused_role_size_falls_back_to_the_gallery_size_for_the_rest_of_the_call() {
        let mut v = with_lines(2, false);
        let r = three_cameras();
        v.set_view(vec![
            ("8:b".into(), TileRole::Stage),
            ("8:a".into(), TileRole::Strip),
        ]);
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(asked.len(), 2);
        let now = Instant::now();
        assert!(!v.check_fallback(now), "nothing refused yet");
        // A refused unsubscribe or gallery-size request is no reason to give sizes up.
        let tile = SourceRequest {
            limits: TILE_LIMITS,
            ..asked[0].clone()
        };
        assert!(!note_refusal(&v.refused, &tile));
        assert!(!note_refusal(
            &v.refused,
            &SourceRequest {
                source: None,
                ..asked[0].clone()
            }
        ));
        assert!(!v.check_fallback(now));
        // The 720p one is refused.
        let stage = asked.iter().find(|q| q.limits.max_fs == 3600).unwrap();
        assert!(note_refusal(&v.refused, stage));
        assert!(v.check_fallback(now), "sizes given up");
        assert!(!v.check_fallback(now), "once");
        let again = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(again.len(), 2, "both slots asked again");
        for q in &again {
            assert!(q.source.is_some(), "the same people");
            assert_eq!(control_info(q)["fmtParams"][0]["max-fs"], 920);
        }
        assert_eq!(width(&v, "3"), 640);
        assert_eq!(width(&v, "4"), 640);
        // A later view keeps the gallery size.
        v.set_view(vec![("8:c".into(), TileRole::Stage)]);
        let later = v.plan(&r, "8:me", |_| 0, |_| {});
        assert!(later.iter().all(|q| q.limits == TILE_LIMITS));
        // A new negotiation (a media restart) does not bring the sizes back.
        v.place("", None, vec!["3".into()], Phase::Restart);
        assert!(v.sizes_off);
    }

    #[test]
    fn a_line_that_stops_after_a_resize_falls_back_to_the_gallery_size() {
        let mut v = with_lines(1, false);
        let r = three_cameras();
        v.set_view(vec![("8:a".into(), TileRole::Gallery)]);
        v.plan(&r, "8:me", |_| 0, |_| {});
        // Its line draws pictures, then it is put on the stage.
        lock_frames(&v.frames).insert("3".into(), Instant::now());
        v.set_view(vec![("8:a".into(), TileRole::Stage)]);
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(asked[0].limits.max_fs, 3600);
        let at = v.resized[0].expect("watched");
        assert!(!v.check_fallback(at + Duration::from_secs(4)), "not yet");
        // A picture after the resize: the size was taken.
        lock_frames(&v.frames).insert("3".into(), at + Duration::from_millis(1));
        assert!(!v.check_fallback(at + Duration::from_secs(6)));
        // Nothing since the resize for 5 s: given up.
        lock_frames(&v.frames).insert("3".into(), at - Duration::from_millis(1));
        assert!(v.check_fallback(at + Duration::from_secs(6)));
        let again = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(again[0].limits, TILE_LIMITS);
    }

    #[test]
    fn a_new_person_on_a_slot_is_not_watched_for_a_stall() {
        let mut v = with_lines(1, false);
        v.set_view(vec![("8:a".into(), TileRole::Stage)]);
        v.plan(&three_cameras(), "8:me", |_| 0, |_| {});
        assert_eq!(
            v.resized[0], None,
            "no pictures before: a slow start is no refusal"
        );
    }

    #[test]
    fn a_line_nobody_sees_draws_nothing_until_it_is_seen_again() {
        let v = RemoteVideo::default();
        let line =
            |slot: VideoSlot, mid: Option<&str>| line_width_for(slot, mid, &v.widths, &v.seen);
        let drawn = || {
            [
                line(VideoSlot::Remote, None),
                line(VideoSlot::Content, Some("2")),
            ]
            .map(|w| w.load(Ordering::Relaxed))
        };
        assert_eq!(drawn(), [1280, 1920], "a call starts with every line seen");
        let running = line(VideoSlot::Remote, Some("1"));
        let share_only = Seen {
            remote: false,
            content: true,
        };
        v.seen.set(share_only, true);
        assert_eq!(drawn(), [0, 1920], "a line started now");
        assert_eq!(running.load(Ordering::Relaxed), 0, "a line already drawing");
        v.seen.set(Seen::ALL, true);
        assert_eq!(drawn(), [1280, 1920], "seen again");
        // The gallery lines follow their subscriptions, not what is seen.
        v.seen.set(share_only, true);
        assert_eq!(
            line(VideoSlot::Gallery(0), Some("3")).load(Ordering::Relaxed),
            TILE_WIDTH
        );
        // `IRONTEAMS_VIDEO_SUBSCRIBE=static`: every line drawn as before.
        let fresh = RemoteVideo::default();
        fresh.seen.set(share_only, false);
        assert_eq!(
            fresh.seen.remote.load(Ordering::Relaxed),
            REMOTE_WIDTH,
            "static"
        );
    }

    #[test]
    fn the_slots_follow_the_window_unless_switched_to_static() {
        assert!(view_switch(None));
        assert!(view_switch(Some("".as_ref())));
        assert!(!view_switch(Some("static".as_ref())));
        assert_eq!(limits_of(TileRole::Gallery), TILE_LIMITS);
        assert_eq!(limits_of(TileRole::Stage).max_fs, 3600);
        assert_eq!(limits_of(TileRole::Strip).max_fs, 240);
        assert_eq!(
            [TileRole::Stage, TileRole::Gallery, TileRole::Strip].map(width_of),
            [1280, 640, 320]
        );
    }

    #[test]
    fn a_camera_that_stops_unsubscribes_its_slot() {
        let mut v = with_lines(1, false);
        let mut r = roster(json!({"8:a": person("Ada", Some(11), None)}));
        v.plan(&r, "8:me", |_| 0, |_| {});
        r.apply(&json!({"type": "Delta", "participants": {"8:a": {
            "version": 2, "state": "active", "details": {"displayName": "Ada"},
            "endpoints": {"ep": {"call": {"mediaStreams": []}}}}}}));
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].source, None);
        assert_eq!(v.slot_of("8:a"), None);
    }

    #[test]
    fn someone_else_s_share_is_subscribed_and_named() {
        let mut v = with_lines(0, true);
        let r = roster(json!({
            "8:me": person("Me", None, Some(20)),
            "8:a": person("Ada", None, Some(21)),
        }));
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(asked.len(), 1);
        assert_eq!((asked[0].mid.as_str(), asked[0].source), ("2", Some(21)));
        assert_eq!(asked[0].limits, SCREEN_LIMITS);
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some("Ada"));
        assert_eq!(v.presenter_changed(&r, "8:me"), None);
        let nobody = roster(json!({"8:me": person("Me", None, None)}));
        assert_eq!(v.presenter_changed(&nobody, "8:me").as_deref(), Some(""));
    }

    /// A 1:1 call the media server took over (live 2026-11-25, scrubbed): its answer gave our
    /// sharing line (mid 3) stream id 854, and the other side's roster entry then showed its share
    /// `sendonly` with MSI 212. Nothing was subscribed and the share never came.
    #[test]
    fn a_one_to_one_call_on_a_media_server_subscribes_the_other_side_s_share() {
        let mut v = RemoteVideo {
            share_line: Some(("3".to_owned(), 854)),
            ..Default::default()
        };
        assert!(v.subscribes());
        let r = roster(json!({
            "8:me": person("Me", None, None),
            "8:peer": {"version": 1, "state": "active", "details": {"displayName": "Peer"},
                "endpoints": {"ep": {"call": {"mediaStreams": [
                    {"type": "audio", "label": "main-audio", "sourceId": 201, "direction": "sendrecv"},
                    {"type": "video", "label": "main-video", "sourceId": 202, "direction": "recvonly"},
                    {"type": "applicationsharing-video", "label": "applicationsharing-video",
                     "sourceId": 212, "direction": "sendonly"}]}}}},
        }));
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(asked.len(), 1);
        assert_eq!(
            (asked[0].mid.as_str(), asked[0].stream_msid, asked[0].source),
            ("3", 854, Some(212))
        );
        assert_eq!(asked[0].limits, SCREEN_LIMITS);
    }

    #[test]
    fn a_person_to_person_call_subscribes_nothing() {
        // Its browser SDP names no stream ids: no line can be subscribed.
        assert!(!RemoteVideo::default().subscribes());
        assert!(with_lines(1, false).subscribes(), "a meeting's gallery");
    }

    /// Live 2026-12-09 and 2026-12-15: joining while someone presents warned that no sharing
    /// line was open, before the join's media answer was applied. The warning waits for the
    /// answer, then says it once, and only when the line is really missing.
    #[test]
    fn the_missing_share_line_warning_waits_for_the_media_answer() {
        let mut v = RemoteVideo::default();
        assert_eq!(v.check_share_line(Some("Sam"), false), None, "not answered");
        assert_eq!(v.check_share_line(None, false), None, "still not");
        assert_eq!(
            v.check_share_line(None, true).as_deref(),
            Some("Sam"),
            "answered: the line is missing"
        );
        assert_eq!(v.check_share_line(None, true), None, "said once");
        // Nobody presents any more before the answer: nothing to say after it.
        v.check_share_line(Some("Sam"), false);
        v.check_share_line(Some(""), false);
        assert_eq!(v.check_share_line(None, true), None);
        // Answered already (a 1:1 call): said at once.
        assert_eq!(
            v.check_share_line(Some("Kim"), true).as_deref(),
            Some("Kim")
        );
        // A line that is there needs no warning.
        let mut open = RemoteVideo::default();
        lock(&open.routes).share = Some("2".into());
        assert!(open.can_show_share());
        assert_eq!(open.check_share_line(Some("Sam"), true), None);
    }

    #[test]
    fn the_content_sharing_presenter_is_named_before_their_stream_sends() {
        let mut v = with_lines(0, true);
        let r = roster(json!({
            "8:me": person("Me", None, None),
            "8:a": {"version": 1, "state": "active", "details": {"displayName": "Ada"},
                    "contentSharing": {}, "endpoints": {"ep": {"call": {}}}},
        }));
        assert_eq!(presenter_mri(&r, "8:me", false).as_deref(), Some("8:a"));
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some("Ada"));
    }

    /// A meeting where the other person's endpoint shows a share and a content-sharing object
    /// while WE present (how the live service's roster looked during our own share).
    fn own_share_roster() -> Roster {
        roster(json!({
            "8:me": person("Me", None, Some(20)),
            "8:a": {"version": 1, "state": "active", "details": {"displayName": "Ada"},
                    "contentSharing": {},
                    "endpoints": {"ep": {"call": {"mediaStreams": [
                        {"type": "applicationsharing-video", "direction": "sendrecv",
                         "sourceId": 21}]}}}},
        }))
    }

    #[test]
    fn our_own_share_is_never_subscribed_nor_attributed_to_the_other_side() {
        let mut v = with_lines(0, true);
        let r = own_share_roster();
        // The roster alone would name Ada...
        assert_eq!(presenter_mri(&r, "8:me", false).as_deref(), Some("8:a"));
        // ...but while we present, nobody else does.
        assert!(v.set_own_share(true));
        assert!(!v.set_own_share(true), "unchanged");
        assert_eq!(presenter_mri(&r, "8:me", true), None);
        assert!(
            v.plan(&r, "8:me", |_| 0, |_| {}).is_empty(),
            "no subscription"
        );
        assert_eq!(
            v.presenter_changed(&r, "8:me").as_deref(),
            Some(""),
            "nobody"
        );
        assert_eq!(v.share_held, None);
        // Once we stop, a real share of theirs is subscribed and named after them.
        assert!(v.set_own_share(false));
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!((asked[0].mid.as_str(), asked[0].source), ("2", Some(21)));
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some("Ada"));
    }

    #[test]
    fn our_share_ends_a_subscription_to_someone_else_s() {
        let mut v = with_lines(0, true);
        let r = own_share_roster();
        v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some("Ada"));
        v.set_own_share(true);
        let asked = v.plan(&r, "8:me", |_| 0, |_| {});
        assert_eq!((asked.len(), asked[0].source), (1, None));
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some(""));
    }

    #[test]
    fn a_restart_offer_has_room_for_its_live_main_video_lines_beyond_the_camera() {
        let line = |port: u16, label: &str, mid: u16| {
            format!("m=video {port} RTP/AVP 107\r\na=label:{label}\r\na=mid:{mid}\r\n")
        };
        let offer = format!(
            "v=0\r\nm=audio 3478 RTP/AVP 111\r\na=mid:1\r\n{}{}{}{}",
            line(3478, "main-video", 2),
            line(3478, "main-video", 5),
            line(0, "main-video", 6),
            line(3481, "applicationsharing-video", 3),
        );
        // The declined line and the sharing line are no slot's.
        assert_eq!(offered_slots(&offer, 1), 1);
        assert_eq!(offered_slots(&offer, 0), 2);
        assert_eq!(offered_slots("", 1), 0);
    }

    #[test]
    fn a_re_offer_that_leaves_a_slot_out_keeps_its_stream_id() {
        let mids = || ["2", "5", "6"].map(String::from).to_vec();
        let ids = HashMap::from([("5".to_owned(), 5005)]);
        let known = [("2".to_owned(), 4002), ("5".to_owned(), 4005)];
        assert_eq!(
            slot_table(mids(), &ids, &known),
            [("2".to_owned(), 4002), ("5".to_owned(), 5005)]
        );
        // A fresh session (a restart) knows nothing from before.
        assert_eq!(slot_table(mids(), &ids, &[]), [("5".to_owned(), 5005)]);
    }

    /// One m-line of a 1:1 re-offer the way the web client writes it (live 2026-11-25, scrubbed).
    fn line(
        port: u16,
        mid: Option<&str>,
        label: &str,
        direction: &str,
        stream: Option<u32>,
    ) -> String {
        let mut l = format!("m=video {port} RTP/SAVP 102\r\n");
        if let Some(mid) = mid {
            l += &format!("a=mid:{mid}\r\n");
        }
        l += &format!("a={direction}\r\na=label:{label}\r\n");
        if let Some(id) = stream {
            l += &format!("a=x-source-streamid:{id}\r\n");
        }
        l
    }

    fn reoffer(lines: &[String]) -> String {
        format!(
            "v=0\r\nm=audio 9 RTP/SAVP 111\r\na=mid:0\r\na=sendrecv\r\n{}",
            lines.concat()
        )
    }

    fn stage(v: &RemoteVideo, mid: &str) -> VideoSlot {
        lock(&v.routes).slot_for(Some(mid))
    }

    /// Live 2026-11-25: the peer shared on mid 2, stopped (the line declined), and shared again
    /// on a NEW mid 4. The second share was drawn in the camera tile.
    #[test]
    fn a_share_that_comes_back_on_a_new_mid_is_the_stage_s_content() {
        let camera = line(9, Some("1"), "main-video", "inactive", None);
        let mut v = RemoteVideo::default();
        let first = reoffer(&[
            camera.clone(),
            line(
                9,
                Some("2"),
                "applicationsharing-video",
                "sendonly",
                Some(3000),
            ),
        ]);
        v.place(&first, Some("2".into()), vec![], Phase::Reoffer);
        assert_eq!(stage(&v, "2"), VideoSlot::Content);
        assert_eq!(v.share_line, Some(("2".to_owned(), 3000)));

        let stopped = reoffer(&[
            camera.clone(),
            line(0, None, "applicationsharing-video", "sendonly", None),
        ]);
        // Our own sharing transceiver still reports mid 2 (it was never renegotiated).
        v.place(&stopped, Some("2".into()), vec![], Phase::Reoffer);

        let again = reoffer(&[
            camera,
            line(9, Some("4"), "applicationsharing-video", "sendonly", None),
        ]);
        v.place(&again, Some("2".into()), vec![], Phase::Reoffer);
        assert_eq!(stage(&v, "4"), VideoSlot::Content);
        assert_eq!(
            stage(&v, "2"),
            VideoSlot::Remote,
            "the old line is no share"
        );
        assert_eq!(stage(&v, "1"), VideoSlot::Remote);
        assert_eq!(
            v.share_line, None,
            "the old stream id is not the new line's"
        );
    }

    #[test]
    fn a_declined_sharing_line_is_no_share() {
        let mut v = RemoteVideo::default();
        let on = reoffer(&[line(
            9,
            Some("2"),
            "applicationsharing-video",
            "sendonly",
            Some(3000),
        )]);
        v.place(&on, Some("2".into()), vec![], Phase::Reoffer);
        assert!(v.subscribes());
        // Declined with its mid kept, and declined without one.
        for declined in [
            line(0, Some("2"), "applicationsharing-video", "sendonly", None),
            line(0, None, "applicationsharing-video", "sendonly", None),
        ] {
            v.place(
                &reoffer(&[declined]),
                Some("2".into()),
                vec![],
                Phase::Reoffer,
            );
            assert_eq!(stage(&v, "2"), VideoSlot::Remote);
            assert_eq!(lock(&v.routes).share, None);
            assert_eq!(v.share_line, None);
            assert!(!v.subscribes());
            v.place(&on, Some("2".into()), vec![], Phase::Reoffer);
        }
        // Gone from the offer altogether.
        v.place(&reoffer(&[]), Some("2".into()), vec![], Phase::Reoffer);
        assert_eq!(lock(&v.routes).share, None);
    }

    #[test]
    fn a_direct_call_without_an_sdp_takes_its_sharing_transceiver_s_mid() {
        let mut v = RemoteVideo::default();
        v.place("", Some("3".into()), vec![], Phase::Direct);
        assert_eq!(stage(&v, "3"), VideoSlot::Content);
    }

    #[test]
    fn the_apply_link_falls_back_to_the_call_leg() {
        let mut links = Links::default();
        assert_eq!(apply_link(&links), None);
        links
            .0
            .insert("callLeg".into(), "https://cc.example.invalid/leg/7/".into());
        assert_eq!(
            apply_link(&links).as_deref(),
            Some("https://cc.example.invalid/leg/7/applyChannelParameters")
        );
    }

    #[test]
    fn the_negotiated_video_feedback_is_summarised_per_line() {
        let sdp = "v=0\r\n\
            m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\na=rtcp-fb:111 transport-cc\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 102\r\n\
            a=mid:1\r\n\
            a=rtcp-fb:102 nack\r\n\
            a=rtcp-fb:102 nack pli\r\n\
            a=rtcp-fb:102 transport-cc\r\n\
            a=extmap:3 http://www.webrtc.org/experiments/rtp-hdrext/abs-send-time\r\n\
            a=extmap:5 http://www.ietf.org/id/draft-holmer-rmcat-transport-wide-cc-extensions-01\r\n\
            b=AS:2000\r\n\
            a=fmtp:102 max-fs=3600;max-br=2000;max-fps=3000;profile-level-id=42e01f\r\n\
            m=video 0 UDP/TLS/RTP/SAVPF 102\r\na=mid:2\r\na=rtcp-fb:102 ccm fir\r\n";
        let s = video_feedback_summary(sdp);
        assert_eq!(s.len(), 2, "two m=video lines, the audio skipped");
        assert!(s[0].contains("mid=1"), "{}", s[0]);
        assert!(
            s[0].contains("nack") && s[0].contains("nack pli"),
            "{}",
            s[0]
        );
        assert!(s[0].contains("transport-cc"), "{}", s[0]);
        assert!(s[0].contains("abs-send-time"), "{}", s[0]);
        assert!(s[0].contains("transport-wide-cc"), "{}", s[0]);
        assert!(s[0].contains("AS:2000"), "{}", s[0]);
        assert!(
            s[0].contains("max-fs=3600") && s[0].contains("max-br=2000"),
            "{}",
            s[0]
        );
        assert!(
            !s[0].contains("profile-level-id"),
            "only the caps, {}",
            s[0]
        );
        assert!(
            s[1].contains("mid=2") && s[1].contains("ccm fir"),
            "{}",
            s[1]
        );
        assert!(
            video_feedback_summary("").is_empty(),
            "a direct call has no sdp"
        );
    }

    /// One 1:1 SDP: audio, the camera line and the sharing line, each with its direction
    /// (`None`: declined, port 0).
    fn direct_sdp(camera: &str, share: Option<(&str, &str)>) -> String {
        let mut sdp = format!(
            "v=0\r\ns=-\r\nt=0 0\r\nm=audio 9 RTP/SAVP 102\r\na=mid:audio_0\r\na=sendrecv\r\n\
             m=video 9 RTP/SAVP 107\r\na=mid:video_1\r\na={camera}\r\na=label:main-video\r\n"
        );
        sdp.push_str(&match share {
            Some((mid, d)) => format!(
                "m=video 9 RTP/SAVP 107\r\na=mid:{mid}\r\na={d}\r\na=label:applicationsharing-video\r\n"
            ),
            None => "m=video 0 RTP/SAVP 34\r\na=mid:appsharing_3\r\na=label:applicationsharing-video\r\n"
                .to_owned(),
        });
        sdp
    }

    /// Live 2026-12-14: a native caller's re-offer added `appsharing_3` `sendonly` and our answer
    /// took it `recvonly`; a 1:1 roster names no stream, so nothing said the peer presents.
    #[test]
    fn a_one_to_one_peer_shares_when_its_offer_sends_on_the_line_we_receive() {
        let offer = direct_sdp("inactive", Some(("appsharing_3", "sendonly")));
        let answer = direct_sdp("inactive", Some(("appsharing_3", "recvonly")));
        assert!(peer_shares(&offer, &answer));
        // Our answer did not take it (declined, or not receiving): no share can come.
        assert!(!peer_shares(&offer, &direct_sdp("inactive", None)));
        let refused = direct_sdp("inactive", Some(("appsharing_3", "inactive")));
        assert!(!peer_shares(&offer, &refused));
        // A browser's idle sharing line, or the line their stop declined.
        let idle = direct_sdp("recvonly", Some(("2", "inactive")));
        assert!(!peer_shares(
            &idle,
            &direct_sdp("inactive", Some(("2", "inactive")))
        ));
        assert!(!peer_shares(
            &direct_sdp("inactive", None),
            &direct_sdp("inactive", None)
        ));
        // Their camera alone is no share.
        let camera = direct_sdp("sendonly", Some(("2", "inactive")));
        assert!(!peer_shares(
            &camera,
            &direct_sdp("recvonly", Some(("2", "inactive")))
        ));
    }

    #[test]
    fn a_one_to_one_peer_s_share_names_them_the_presenter() {
        let mut v = RemoteVideo::default();
        // A 1:1 roster as the live one: endpoints in the call, no media streams.
        let r = roster(json!({
            "8:me": {"version": 1, "state": "active", "details": {"displayName": "Me"},
                     "endpoints": {"ep": {"call": {}}}},
            "8:peer": {"version": 1, "state": "active", "details": {"displayName": "Peer"},
                       "endpoints": {"ep": {"call": {}}}},
        }));
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some(""));
        assert!(v.set_peer_share(true));
        assert!(!v.set_peer_share(true), "unchanged");
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some("Peer"));
        assert_eq!(v.presenter_changed(&r, "8:me"), None);
        // While we present, nobody else does.
        v.set_own_share(true);
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some(""));
        v.set_own_share(false);
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some("Peer"));
        // Their stop (the line declined) clears it.
        assert!(v.set_peer_share(false));
        assert_eq!(v.presenter_changed(&r, "8:me").as_deref(), Some(""));
        // Before the roster lists them: still someone presents.
        let alone = roster(json!({"8:me": {"version": 1, "state": "active",
            "details": {"displayName": "Me"}, "endpoints": {"ep": {"call": {}}}}}));
        v.set_peer_share(true);
        assert_eq!(
            v.presenter_changed(&alone, "8:me").as_deref(),
            Some("Someone")
        );
    }
}
