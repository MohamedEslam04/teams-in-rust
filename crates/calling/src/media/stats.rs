//! A media session's stats: what went over the network each few seconds, for the log and for
//! the call window's Call health panel.
//!
//! Every [`super::MediaSession`] runs [`monitor`] while it lives. It samples webrtc-rs's stats
//! report (`getStats`: packets, bytes, loss and jitter from the RTCP reports, NACKs and PLIs)
//! every [`SAMPLE_EVERY`], adds the round-trip time [`super::inbound_probe`] reads from the
//! other side's receiver reports and the counters of our own pipeline ([`crate::diag`]: playout
//! underruns, packets that did not decode, video pictures sent), and
//! - logs one INFO line per direction and kind every [`LOG_EVERY`] (`media stats audio in: ...`),
//!   video only while it flows;
//! - publishes the latest sample as a [`Health`] for the window ([`latest`]), with whether the
//!   network has been unstable ([`Unstable`]: loss over [`UNSTABLE_LOSS_PCT`] or a round trip
//!   over [`UNSTABLE_RTT_MS`] for [`UNSTABLE_AFTER`]);
//! - logs the ICE candidate pair in use when it is chosen or changes (kinds and transport only,
//!   never an address);
//! - logs one summary when the session closes: its duration, totals and its worst window.
//!
//! Nothing is logged before the session moved its first packet. The pure parts ([`Counters`],
//! [`window`], [`Unstable`], [`Summary`], the formatting) are tested without a network.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rtc::rtp_transceiver::rtp_sender::RtpCodecKind;
use webrtc::peer_connection::{
    PeerConnection, RTCIceCandidate, RTCStatsReport, RTCStatsReportEntry, StatsSelector,
};

use crate::diag::{self, AudioCounts, VideoIn, VideoOut};
use crate::video::VideoRole;

/// How often a session's stats are sampled (and the window's panel refreshed).
pub const SAMPLE_EVERY: Duration = Duration::from_secs(2);
/// How often they are logged.
pub const LOG_EVERY: Duration = Duration::from_secs(10);
/// Packet loss (either way) above which the network counts as unstable, in percent (the Teams
/// client warns from about 5%).
pub const UNSTABLE_LOSS_PCT: f64 = 5.0;
/// Round-trip time above which the network counts as unstable, in ms.
pub const UNSTABLE_RTT_MS: f64 = 500.0;
/// How long the network must stay bad before the window says so.
pub const UNSTABLE_AFTER: Duration = Duration::from_secs(10);
/// How long it must stay good again before the warning goes.
pub const STABLE_AFTER: Duration = Duration::from_secs(10);

/// One direction of one kind of media, counted since the session started.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Flow {
    pub packets: u64,
    pub bytes: u64,
    /// Packets lost: of what we receive as our receiver reports count it, of what we send as the
    /// other side's receiver reports say.
    pub lost: u64,
    /// Interarrival jitter in ms, as the latest report gives it (the worst stream's).
    pub jitter_ms: f64,
    /// NACKs and keyframe requests (PLI, FIR): sent by us for what we receive, received by us
    /// for what we send.
    pub nacks: u64,
    pub plis: u64,
}

impl Flow {
    fn merge(&mut self, other: &Flow) {
        self.packets += other.packets;
        self.bytes += other.bytes;
        self.lost += other.lost;
        self.jitter_ms = self.jitter_ms.max(other.jitter_ms);
        self.nacks += other.nacks;
        self.plis += other.plis;
    }
}

/// Everything a session counted so far: the network's view from webrtc-rs, and our pipeline's.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counters {
    pub audio_in: Flow,
    pub audio_out: Flow,
    pub video_in: Flow,
    pub video_out: Flow,
    pub audio: AudioCounts,
    pub camera: VideoOut,
    pub share: VideoOut,
}

impl Counters {
    /// The network's half from a webrtc-rs stats report, every stream of a kind added up. Jitter
    /// comes in RTP clock units; the stream's codec clock makes it ms (48 kHz audio, 90 kHz
    /// video when the codec is not listed).
    pub fn from_report(report: &RTCStatsReport) -> Self {
        let mut clocks: HashMap<&str, u32> = HashMap::new();
        for entry in report.iter() {
            if let RTCStatsReportEntry::Codec(c) = entry {
                clocks.insert(c.stats.id.as_str(), c.clock_rate);
            }
        }
        let jitter_ms = |jitter: f64, codec: &str, kind: RtpCodecKind| {
            let clock = clocks.get(codec).copied().filter(|c| *c > 0).unwrap_or(
                if kind == RtpCodecKind::Video {
                    90_000
                } else {
                    48_000
                },
            );
            jitter * 1000.0 / f64::from(clock)
        };
        let mut c = Counters::default();
        for entry in report.iter() {
            match entry {
                RTCStatsReportEntry::InboundRtp(s) => {
                    let r = &s.received_rtp_stream_stats;
                    let stream = &r.rtp_stream_stats;
                    let Some(flow) = c.flow(stream.kind, true) else {
                        continue;
                    };
                    flow.merge(&Flow {
                        packets: r.packets_received,
                        bytes: s.bytes_received,
                        lost: u64::try_from(r.packets_lost).unwrap_or(0),
                        jitter_ms: jitter_ms(r.jitter, &stream.codec_id, stream.kind),
                        nacks: u64::from(s.nack_count),
                        plis: u64::from(s.pli_count) + u64::from(s.fir_count),
                    });
                }
                RTCStatsReportEntry::OutboundRtp(s) => {
                    let sent = &s.sent_rtp_stream_stats;
                    let Some(flow) = c.flow(sent.rtp_stream_stats.kind, false) else {
                        continue;
                    };
                    flow.merge(&Flow {
                        packets: sent.packets_sent,
                        bytes: sent.bytes_sent,
                        nacks: u64::from(s.nack_count),
                        plis: u64::from(s.pli_count) + u64::from(s.fir_count),
                        ..Flow::default()
                    });
                }
                // What the other side's receiver reports say about what we send.
                RTCStatsReportEntry::RemoteInboundRtp(s) => {
                    let r = &s.received_rtp_stream_stats;
                    let stream = &r.rtp_stream_stats;
                    let Some(flow) = c.flow(stream.kind, false) else {
                        continue;
                    };
                    flow.merge(&Flow {
                        lost: u64::try_from(r.packets_lost).unwrap_or(0),
                        jitter_ms: jitter_ms(r.jitter, &stream.codec_id, stream.kind),
                        ..Flow::default()
                    });
                }
                _ => {}
            }
        }
        c
    }

    /// Our pipeline's half as counted since `start` (the process-wide counters when the session
    /// began, so a call's summary counts no call before it). The keyframes asked of our video
    /// that reached its encoder stand in for the PLIs webrtc-rs counts for what we send, which it
    /// never fills.
    pub fn take_pipeline(&mut self, now: &Pipeline, start: &Pipeline) {
        self.audio = now.audio.since(&start.audio);
        self.camera = now.camera.since(&start.camera);
        self.share = now.share.since(&start.share);
        let asked = self.camera.keyframes_asked + self.share.keyframes_asked;
        self.video_out.plis = self.video_out.plis.max(asked);
    }

    fn flow(&mut self, kind: RtpCodecKind, inbound: bool) -> Option<&mut Flow> {
        match (kind, inbound) {
            (RtpCodecKind::Audio, true) => Some(&mut self.audio_in),
            (RtpCodecKind::Audio, false) => Some(&mut self.audio_out),
            (RtpCodecKind::Video, true) => Some(&mut self.video_in),
            (RtpCodecKind::Video, false) => Some(&mut self.video_out),
            _ => None,
        }
    }

    /// Whether any media moved yet.
    pub fn moved(&self) -> bool {
        self.audio_in.packets
            + self.audio_out.packets
            + self.video_in.packets
            + self.video_out.packets
            > 0
    }
}

/// The process-wide counters of our audio and video pipeline ([`diag`]) at one moment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pipeline {
    pub audio: AudioCounts,
    pub camera: VideoOut,
    pub share: VideoOut,
}

impl Pipeline {
    pub fn now() -> Self {
        Pipeline {
            audio: diag::audio(),
            camera: diag::video_out(VideoRole::MainVideo),
            share: diag::video_out(VideoRole::ApplicationSharing),
        }
    }
}

/// One direction of one kind over a window.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rate {
    pub packets: u64,
    pub lost: u64,
    pub kbps: f64,
    pub loss_pct: f64,
    pub jitter_ms: f64,
    pub nacks: u64,
    pub plis: u64,
}

/// What happened between two [`Counters`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Window {
    pub secs: f64,
    pub audio_in: Rate,
    pub audio_out: Rate,
    pub video_in: Rate,
    pub video_out: Rate,
    /// The latest round-trip time, when the other side's reports gave one.
    pub rtt_ms: Option<f64>,
    pub underruns: u64,
    pub overflows: u64,
    pub decode_errors: u64,
    /// What one received audio packet holds, in ms.
    pub packet_ms: u32,
    /// Pictures per second we sent, and their latest size, per video line.
    pub camera_fps: f64,
    pub camera_size: (u32, u32),
    pub share_fps: f64,
    pub share_size: (u32, u32),
}

fn pct(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        (part as f64 * 100.0 / whole as f64).min(100.0)
    }
}

/// `prev` to `now` over `secs`. Loss of what we receive is lost / (received + lost); of what we
/// send, what the other side reports lost / sent.
fn rate(prev: &Flow, now: &Flow, secs: f64, inbound: bool) -> Rate {
    let packets = now.packets.saturating_sub(prev.packets);
    let lost = now.lost.saturating_sub(prev.lost);
    let bytes = now.bytes.saturating_sub(prev.bytes);
    Rate {
        packets,
        lost,
        kbps: if secs > 0.0 {
            bytes as f64 * 8.0 / secs / 1000.0
        } else {
            0.0
        },
        loss_pct: if inbound {
            pct(lost, packets + lost)
        } else {
            pct(lost, packets.max(lost))
        },
        jitter_ms: now.jitter_ms,
        nacks: now.nacks.saturating_sub(prev.nacks),
        plis: now.plis.saturating_sub(prev.plis),
    }
}

fn fps(prev: &VideoOut, now: &VideoOut, secs: f64) -> f64 {
    if secs > 0.0 {
        now.frames.saturating_sub(prev.frames) as f64 / secs
    } else {
        0.0
    }
}

/// The window from `prev` to `now`, `secs` apart.
pub fn window(prev: &Counters, now: &Counters, secs: f64, rtt_ms: Option<f64>) -> Window {
    Window {
        secs,
        audio_in: rate(&prev.audio_in, &now.audio_in, secs, true),
        audio_out: rate(&prev.audio_out, &now.audio_out, secs, false),
        video_in: rate(&prev.video_in, &now.video_in, secs, true),
        video_out: rate(&prev.video_out, &now.video_out, secs, false),
        rtt_ms,
        underruns: now.audio.underruns.saturating_sub(prev.audio.underruns),
        overflows: now.audio.overflows.saturating_sub(prev.audio.overflows),
        decode_errors: now
            .audio
            .decode_errors
            .saturating_sub(prev.audio.decode_errors),
        packet_ms: now.audio.packet_ms,
        camera_fps: fps(&prev.camera, &now.camera, secs),
        camera_size: (now.camera.width, now.camera.height),
        share_fps: fps(&prev.share, &now.share, secs),
        share_size: (now.share.width, now.share.height),
    }
}

impl Window {
    /// Loss of everything we received, in percent.
    pub fn loss_in_pct(&self) -> f64 {
        let lost = self.audio_in.lost + self.video_in.lost;
        pct(lost, self.audio_in.packets + self.video_in.packets + lost)
    }

    /// Loss of everything we sent, as the other side reports it, in percent.
    pub fn loss_out_pct(&self) -> f64 {
        let lost = self.audio_out.lost + self.video_out.lost;
        pct(
            lost,
            (self.audio_out.packets + self.video_out.packets).max(lost),
        )
    }

    pub fn send_kbps(&self) -> f64 {
        self.audio_out.kbps + self.video_out.kbps
    }

    pub fn receive_kbps(&self) -> f64 {
        self.audio_in.kbps + self.video_in.kbps
    }

    /// The worst jitter either way, in ms.
    pub fn jitter_ms(&self) -> f64 {
        [self.audio_in, self.video_in, self.audio_out, self.video_out]
            .iter()
            .map(|r| r.jitter_ms)
            .fold(0.0, f64::max)
    }

    /// Loss either way over [`UNSTABLE_LOSS_PCT`], or a round trip over [`UNSTABLE_RTT_MS`].
    pub fn is_bad(&self) -> bool {
        self.loss_in_pct() > UNSTABLE_LOSS_PCT
            || self.loss_out_pct() > UNSTABLE_LOSS_PCT
            || self.rtt_ms.is_some_and(|r| r > UNSTABLE_RTT_MS)
    }

    /// How bad, to pick a call's worst window: loss in percent, 100 ms of round trip counting as
    /// one percent, each playout underrun as one.
    pub fn badness(&self) -> f64 {
        self.loss_in_pct().max(self.loss_out_pct())
            + self.rtt_ms.unwrap_or(0.0) / 100.0
            + self.underruns as f64
    }

    /// The window's log lines, `(stream, text)`: audio both ways always, video each way only
    /// when it moved.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let rtt = self
            .rtt_ms
            .map_or_else(|| "-".to_owned(), |r| format!("{r:.0}ms"));
        let mut lines = vec![
            (
                "audio in",
                format!(
                    "packets={} loss={:.1}% jitter={:.0}ms kbps={:.0} underruns={} overflows={} decode_errors={} packet_ms={}",
                    self.audio_in.packets,
                    self.audio_in.loss_pct,
                    self.audio_in.jitter_ms,
                    self.audio_in.kbps,
                    self.underruns,
                    self.overflows,
                    self.decode_errors,
                    self.packet_ms
                ),
            ),
            (
                "audio out",
                format!(
                    "packets={} loss={:.1}% jitter={:.0}ms kbps={:.0} rtt={rtt}",
                    self.audio_out.packets,
                    self.audio_out.loss_pct,
                    self.audio_out.jitter_ms,
                    self.audio_out.kbps
                ),
            ),
        ];
        if self.video_in.packets > 0 {
            lines.push((
                "video in",
                format!(
                    "packets={} loss={:.1}% kbps={:.0} nacks={} plis={}",
                    self.video_in.packets,
                    self.video_in.loss_pct,
                    self.video_in.kbps,
                    self.video_in.nacks,
                    self.video_in.plis
                ),
            ));
        }
        if self.video_out.packets > 0 {
            lines.push((
                "video out",
                format!(
                    "packets={} loss={:.1}% kbps={:.0} nacks={} plis={} camera={} share={}",
                    self.video_out.packets,
                    self.video_out.loss_pct,
                    self.video_out.kbps,
                    self.video_out.nacks,
                    self.video_out.plis,
                    picture(self.camera_size, self.camera_fps),
                    picture(self.share_size, self.share_fps)
                ),
            ));
        }
        lines
    }
}

/// `1280x720@30.0fps` (one decimal: a still share sends under one a second), or `-` for a line
/// that sent nothing.
fn picture(size: (u32, u32), fps: f64) -> String {
    if fps <= 0.0 {
        "-".to_owned()
    } else {
        format!("{}x{}@{fps:.1}fps", size.0, size.1)
    }
}

/// Whether the network has been unstable long enough to say so, and stable long enough to stop.
#[derive(Debug, Default)]
pub struct Unstable {
    bad_since: Option<Instant>,
    good_since: Option<Instant>,
    shown: bool,
}

impl Unstable {
    /// Takes the latest window, sampled at `now`; returns whether the warning shows.
    pub fn see(&mut self, w: &Window, now: Instant) -> bool {
        if w.is_bad() {
            self.good_since = None;
            let since = *self.bad_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= UNSTABLE_AFTER {
                self.shown = true;
            }
        } else {
            self.bad_since = None;
            let since = *self.good_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= STABLE_AFTER {
                self.shown = false;
            }
        }
        self.shown
    }

    pub fn shown(&self) -> bool {
        self.shown
    }
}

/// A session's logged windows, for its summary at the end.
#[derive(Debug, Default)]
pub struct Summary {
    windows: u64,
    /// The worst window and when it ended, from the session's start.
    worst: Option<(Duration, Window)>,
    unstable: u64,
}

impl Summary {
    /// Takes one logged window that ended `at` after the session started.
    pub fn add(&mut self, w: &Window, at: Duration) {
        self.windows += 1;
        if w.is_bad() {
            self.unstable += 1;
        }
        if self
            .worst
            .as_ref()
            .is_none_or(|(_, worst)| w.badness() > worst.badness())
        {
            self.worst = Some((at, *w));
        }
    }

    /// The summary line: the session's `duration`, its `totals` and its worst window.
    pub fn line(&self, duration: Duration, totals: &Counters) -> String {
        let flow = |f: &Flow| format!("{}/{}", f.packets, f.lost);
        let worst = match &self.worst {
            Some((at, w)) => format!(
                "at={} loss_in={:.1}% loss_out={:.1}% rtt={} jitter={:.0}ms underruns={}",
                clock(*at),
                w.loss_in_pct(),
                w.loss_out_pct(),
                w.rtt_ms
                    .map_or_else(|| "-".to_owned(), |r| format!("{r:.0}ms")),
                w.jitter_ms(),
                w.underruns
            ),
            None => "-".to_owned(),
        };
        format!(
            "duration={} packets/lost audio_in={} audio_out={} video_in={} video_out={} underruns={} overflows={} decode_errors={} video_sent camera={} share={} unstable_windows={}/{} worst=[{worst}]",
            clock(duration),
            flow(&totals.audio_in),
            flow(&totals.audio_out),
            flow(&totals.video_in),
            flow(&totals.video_out),
            totals.audio.underruns,
            totals.audio.overflows,
            totals.audio.decode_errors,
            totals.camera.frames,
            totals.share.frames,
            self.unstable,
            self.windows
        )
    }
}

/// `1m05s`.
fn clock(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}m{:02}s", s / 60, s % 60)
}

/// The ICE candidate pair in use: each end's candidate type (`host`, `srflx`, `prflx`,
/// `relay`), the transport between them (`udp`, `tcp`) and, for our relay candidate, how we
/// reach the TURN server (`udp`, `tcp`, `tls`). Never an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub local: String,
    pub remote: String,
    pub protocol: String,
    pub relay_protocol: Option<String>,
}

impl Route {
    fn of(local: &RTCIceCandidate, remote: &RTCIceCandidate) -> Self {
        let kind = local.typ.to_string();
        let relay = format!("{:?}", local.relay_protocol).to_ascii_lowercase();
        let relay_protocol = (kind == "relay" && relay != "unspecified").then_some(relay);
        Self {
            local: kind,
            remote: remote.typ.to_string(),
            protocol: local.protocol.to_string(),
            relay_protocol,
        }
    }

    /// Through a TURN relay (ours or theirs), rather than straight to the other side.
    pub fn relayed(&self) -> bool {
        self.local == "relay" || self.remote == "relay"
    }

    /// How the media reaches the other side: our relay's transport when we relay, else the
    /// pair's.
    pub fn transport(&self) -> &str {
        self.relay_protocol.as_deref().unwrap_or(&self.protocol)
    }
}

impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} -> {} over {}",
            self.local, self.remote, self.protocol
        )?;
        if let Some(relay) = &self.relay_protocol {
            write!(f, " (TURN over {relay})")?;
        }
        Ok(())
    }
}

/// The latest sample of the call's media, for the Call health panel.
#[derive(Debug, Clone, PartialEq)]
pub struct Health {
    /// The last [`SAMPLE_EVERY`].
    pub window: Window,
    pub route: Option<Route>,
    /// The audio codec we send with and its payload type (`Opus 111`).
    pub codec: Option<String>,
    /// Each remote video line its decoder is drawing.
    pub video_in: Vec<VideoIn>,
    /// The network has been unstable (see [`Unstable`]).
    pub unstable: bool,
}

/// The session the window shows ([`latest`]) and its sample.
static LATEST: Mutex<Option<(u64, Health)>> = Mutex::new(None);
static SESSIONS: AtomicU64 = AtomicU64::new(0);

fn latest_slot() -> std::sync::MutexGuard<'static, Option<(u64, Health)>> {
    LATEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The latest sample of the media session moving the call's media; `None` when none is.
pub fn latest() -> Option<Health> {
    latest_slot().as_ref().map(|(_, h)| h.clone())
}

/// A round trip measured from the other side's receiver reports, kept in ms + 1 (0: none yet).
pub type RoundTrip = Arc<AtomicU32>;

fn round_trip_ms(rtt: &RoundTrip) -> Option<f64> {
    match rtt.load(Ordering::Relaxed) {
        0 => None,
        n => Some(f64::from(n - 1)),
    }
}

/// The candidate pair the session's transport uses, through its first sender's transport (every
/// line is bundled on one).
async fn route_of(pc: &Arc<dyn PeerConnection>) -> Option<Route> {
    for t in pc.get_transceivers().await {
        let Ok(Some(sender)) = t.sender().await else {
            continue;
        };
        let Ok(Some(dtls)) = sender.transport().await else {
            continue;
        };
        if let Ok(Some(pair)) = dtls.ice_transport().get_selected_candidate_pair().await {
            return Some(Route::of(pair.local(), pair.remote()));
        }
    }
    None
}

/// Samples the session behind `pc` every [`SAMPLE_EVERY`] until `closed` says it closed or the
/// peer connection is gone; see the module docs. `rtt` is the probe's round trip, `codec` names
/// the audio codec in force.
pub(super) async fn monitor(
    pc: Weak<dyn PeerConnection>,
    closed: impl Fn() -> bool + Send + 'static,
    rtt: RoundTrip,
    codec: impl Fn() -> Option<String> + Send + 'static,
) {
    let id = SESSIONS.fetch_add(1, Ordering::Relaxed);
    let born = Instant::now();
    // The pipeline's counters are the process's: this session counts from here.
    let start = Pipeline::now();
    let mut tick = tokio::time::interval(SAMPLE_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last: Option<(Instant, Counters)> = None;
    let mut logged: Option<(Instant, Counters)> = None;
    let mut unstable = Unstable::default();
    let mut summary = Summary::default();
    let mut route: Option<Route> = None;
    loop {
        tick.tick().await;
        if closed() {
            break;
        }
        let Some(peer) = pc.upgrade() else {
            break;
        };
        let now = Instant::now();
        let mut counters = Counters::from_report(&peer.get_stats(now, StatsSelector::None).await);
        let found = route_of(&peer).await;
        drop(peer);
        if found != route {
            if let Some(r) = &found {
                tracing::info!(
                    route = %r,
                    relayed = r.relayed(),
                    since_ms = born.elapsed().as_millis() as u64,
                    "ice candidate pair chosen"
                );
            }
            route = found;
        }
        counters.take_pipeline(&Pipeline::now(), &start);
        if !counters.moved() {
            continue;
        }
        let round_trip = round_trip_ms(&rtt);
        if let Some((at, prev)) = last {
            let w = window(
                &prev,
                &counters,
                now.duration_since(at).as_secs_f64(),
                round_trip,
            );
            let was = unstable.shown();
            let shown = unstable.see(&w, now);
            if shown && !was {
                tracing::warn!(
                    loss_in_pct = w.loss_in_pct(),
                    loss_out_pct = w.loss_out_pct(),
                    rtt_ms = ?round_trip,
                    "network unstable for {UNSTABLE_AFTER:?}: the window says so"
                );
            } else if was && !shown {
                tracing::info!("network stable again");
            }
            *latest_slot() = Some((
                id,
                Health {
                    window: w,
                    route: route.clone(),
                    codec: codec(),
                    video_in: diag::video_in(now),
                    unstable: shown,
                },
            ));
        }
        let due = logged.is_none_or(|(at, _)| now.duration_since(at) >= LOG_EVERY);
        if due {
            if let Some((at, prev)) = logged {
                let w = window(
                    &prev,
                    &counters,
                    now.duration_since(at).as_secs_f64(),
                    round_trip,
                );
                for (stream, text) in w.lines() {
                    tracing::info!("media stats {stream}: {text}");
                }
                summary.add(&w, born.elapsed());
            }
            logged = Some((now, counters));
        }
        last = Some((now, counters));
    }
    if let Some((_, totals)) = &last {
        tracing::info!(
            "media session summary: {}",
            summary.line(born.elapsed(), totals)
        );
    }
    let mut slot = latest_slot();
    if slot.as_ref().is_some_and(|(shown, _)| *shown == id) {
        *slot = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(packets: u64, bytes: u64, lost: u64) -> Flow {
        Flow {
            packets,
            bytes,
            lost,
            ..Flow::default()
        }
    }

    fn counters(audio_in: Flow, audio_out: Flow) -> Counters {
        Counters {
            audio_in,
            audio_out,
            ..Counters::default()
        }
    }

    #[test]
    fn a_window_has_rates_and_loss_both_ways() {
        let prev = counters(flow(100, 10_000, 0), flow(100, 10_000, 0));
        let now = Counters {
            audio_in: Flow {
                jitter_ms: 12.0,
                ..flow(590, 60_000, 10)
            },
            audio_out: flow(600, 60_000, 25),
            audio: AudioCounts {
                underruns: 2,
                packet_ms: 60,
                ..AudioCounts::default()
            },
            ..Counters::default()
        };
        let w = window(&prev, &now, 10.0, Some(45.0));
        // 490 received and 10 lost of 500: 2%. 50 kB in 10 s: 40 kbit/s.
        assert_eq!(w.audio_in.packets, 490);
        assert!((w.audio_in.loss_pct - 2.0).abs() < 1e-9);
        assert!((w.audio_in.kbps - 40.0).abs() < 1e-9);
        assert!((w.audio_in.jitter_ms - 12.0).abs() < 1e-9);
        // 25 of the 500 we sent reported lost: 5%.
        assert!((w.audio_out.loss_pct - 5.0).abs() < 1e-9);
        assert_eq!((w.underruns, w.packet_ms), (2, 60));
        assert!((w.loss_in_pct() - 2.0).abs() < 1e-9);
        assert!((w.send_kbps() - 40.0).abs() < 1e-9);
    }

    #[test]
    fn counters_going_back_give_no_negative_window() {
        let prev = counters(flow(500, 50_000, 10), flow(500, 50_000, 0));
        let w = window(&prev, &Counters::default(), 2.0, None);
        assert_eq!(w.audio_in.packets, 0);
        assert!(w.audio_in.loss_pct.abs() < 1e-9);
        assert!(w.audio_in.kbps.abs() < 1e-9);
    }

    #[test]
    fn the_log_lines_show_video_only_while_it_moves() {
        let prev = Counters::default();
        let mut now = counters(flow(500, 50_000, 5), flow(500, 45_000, 0));
        let w = window(&prev, &now, 10.0, None);
        let lines = w.lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0, "audio in");
        assert_eq!(
            lines[0].1,
            "packets=500 loss=1.0% jitter=0ms kbps=40 underruns=0 overflows=0 decode_errors=0 packet_ms=0"
        );
        assert_eq!(lines[1].1, "packets=500 loss=0.0% jitter=0ms kbps=36 rtt=-");
        now.video_out = Flow {
            plis: 3,
            ..flow(900, 1_250_000, 9)
        };
        now.share = VideoOut {
            frames: 150,
            width: 1280,
            height: 720,
            keyframes_asked: 3,
        };
        let lines = window(&prev, &now, 10.0, Some(80.0)).lines();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[1].1,
            "packets=500 loss=0.0% jitter=0ms kbps=36 rtt=80ms"
        );
        assert_eq!(lines[2].0, "video out");
        assert_eq!(
            lines[2].1,
            "packets=900 loss=1.0% kbps=1000 nacks=0 plis=3 camera=- share=1280x720@15.0fps"
        );
        // A still share: 5 pictures in 10 s.
        now.share.frames = 5;
        let lines = window(&prev, &now, 10.0, None).lines();
        assert!(
            lines[2].1.ends_with("share=1280x720@0.5fps"),
            "{}",
            lines[2].1
        );
    }

    /// One-to-one audit #9 and share audit #13: a session counts its pipeline from where it
    /// started, and the keyframes asked of our video show as the PLIs of what we send.
    #[test]
    fn a_session_takes_its_own_pipeline_counts() {
        let start = Pipeline {
            audio: AudioCounts {
                underruns: 10,
                ..AudioCounts::default()
            },
            share: VideoOut {
                frames: 1000,
                width: 1280,
                height: 720,
                keyframes_asked: 7,
            },
            ..Pipeline::default()
        };
        let now = Pipeline {
            audio: AudioCounts {
                underruns: 12,
                ..AudioCounts::default()
            },
            share: VideoOut {
                frames: 1150,
                keyframes_asked: 9,
                ..start.share
            },
            camera: VideoOut {
                keyframes_asked: 1,
                ..VideoOut::default()
            },
        };
        let mut c = Counters::default();
        c.take_pipeline(&now, &start);
        assert_eq!(c.audio.underruns, 2);
        assert_eq!((c.share.frames, c.share.keyframes_asked), (150, 2));
        assert_eq!(
            c.video_out.plis, 3,
            "two asked of the share, one of the camera"
        );
        c.video_out.plis = 40;
        c.take_pipeline(&now, &start);
        assert_eq!(c.video_out.plis, 40, "webrtc-rs's count when it has one");
    }

    fn bad() -> Window {
        Window {
            audio_in: Rate {
                packets: 90,
                lost: 10,
                ..Rate::default()
            },
            ..Window::default()
        }
    }

    #[test]
    fn loss_or_a_long_round_trip_make_a_bad_window() {
        assert!(bad().is_bad());
        assert!(!Window::default().is_bad());
        let slow = Window {
            rtt_ms: Some(600.0),
            ..Window::default()
        };
        assert!(slow.is_bad());
        let fine = Window {
            rtt_ms: Some(120.0),
            audio_in: Rate {
                packets: 99,
                lost: 1,
                ..Rate::default()
            },
            ..Window::default()
        };
        assert!(!fine.is_bad());
    }

    #[test]
    fn unstable_shows_after_ten_bad_seconds_and_goes_after_ten_good_ones() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut u = Unstable::default();
        for s in [0, 2, 4, 6, 8] {
            assert!(!u.see(&bad(), at(s)), "shown after {s} s");
        }
        assert!(u.see(&bad(), at(10)));
        // One good sample does not hide it; ten good seconds do.
        assert!(u.see(&Window::default(), at(12)));
        assert!(u.see(&bad(), at(14)));
        for s in [16, 18, 20, 22, 24] {
            assert!(u.see(&Window::default(), at(s)), "hidden after {s} s");
        }
        assert!(!u.see(&Window::default(), at(26)));
        // A short bad spell does not show it.
        assert!(!u.see(&bad(), at(28)));
        assert!(!u.see(&Window::default(), at(30)));
        assert!(!u.see(&bad(), at(32)));
    }

    #[test]
    fn the_summary_names_the_totals_and_the_worst_window() {
        let mut s = Summary::default();
        s.add(&Window::default(), Duration::from_secs(10));
        s.add(
            &Window {
                rtt_ms: Some(480.0),
                underruns: 1,
                ..bad()
            },
            Duration::from_secs(80),
        );
        s.add(&Window::default(), Duration::from_secs(90));
        let totals = Counters {
            audio: AudioCounts {
                underruns: 4,
                decode_errors: 1,
                ..AudioCounts::default()
            },
            ..counters(flow(4500, 0, 12), flow(4600, 0, 3))
        };
        assert_eq!(
            s.line(Duration::from_secs(95), &totals),
            "duration=1m35s packets/lost audio_in=4500/12 audio_out=4600/3 video_in=0/0 video_out=0/0 underruns=4 overflows=0 decode_errors=1 video_sent camera=0 share=0 unstable_windows=1/3 worst=[at=1m20s loss_in=10.0% loss_out=0.0% rtt=480ms jitter=0ms underruns=1]"
        );
    }

    #[test]
    fn a_route_says_relayed_and_its_transport() {
        let direct = Route {
            local: "srflx".into(),
            remote: "host".into(),
            protocol: "udp".into(),
            relay_protocol: None,
        };
        assert!(!direct.relayed());
        assert_eq!(direct.transport(), "udp");
        assert_eq!(direct.to_string(), "srflx -> host over udp");
        let relayed = Route {
            local: "relay".into(),
            remote: "host".into(),
            protocol: "udp".into(),
            relay_protocol: Some("tcp".into()),
        };
        assert!(relayed.relayed());
        assert_eq!(relayed.transport(), "tcp");
        assert_eq!(
            relayed.to_string(),
            "relay -> host over udp (TURN over tcp)"
        );
    }

    #[test]
    fn a_round_trip_of_zero_is_none_yet() {
        let rtt: RoundTrip = Arc::new(AtomicU32::new(0));
        assert_eq!(round_trip_ms(&rtt), None);
        rtt.store(46, Ordering::Relaxed);
        assert_eq!(round_trip_ms(&rtt), Some(45.0));
    }
}
