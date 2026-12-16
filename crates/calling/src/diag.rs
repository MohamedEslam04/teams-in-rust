//! Call diagnostics shared by the crate's pieces: short ids for the log, a roster change as one
//! line, and the counters the audio and video pipelines keep for the call's media stats
//! ([`crate::media::stats`]).
//!
//! Privacy: nothing here names a person. An id (an MRI, a call or session id) is logged as its
//! last six characters ([`short`]); display names, addresses and message text never appear.
//!
//! The counters are process-wide (IronTeams runs one call at a time): the playout and the
//! decoders run on threads and tasks of their own, which tell them what they did, and the call's
//! stats monitor reads them every few seconds. They only grow; the reader takes differences, and
//! a session counts from what they were when it started ([`AudioCounts::since`],
//! [`VideoOut::since`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::signaling::roster::{Presence, Roster, RosterParticipant};
use crate::video::VideoRole;
use crate::video::receive::StatsSample;

/// `id` for the log: `..` and its last six characters (`..15b1d8`), as the roster's hold trace
/// writes it. Enough to follow one person or call through a log, not to look them up.
pub fn short(id: &str) -> String {
    let tail: Vec<char> = id.chars().rev().take(6).collect();
    format!("..{}", tail.into_iter().rev().collect::<String>())
}

/// What changed between two rosters, as one line for the log; `None` when nobody joined, left
/// or changed state. `count` and `lobby` are the people after the change, `joined` names each
/// newcomer with their role (and `lobby` when waiting there), `changed` each person whose role,
/// lobby, mute, hand, hold or presenting changed. People are short ids ([`short`]).
pub fn roster_delta(before: &Roster, after: &Roster) -> Option<String> {
    let joined: Vec<String> = after
        .participants()
        .iter()
        .filter(|p| before.get(&p.mri).is_none())
        .map(|p| format!("{}({})", short(&p.mri), standing(p)))
        .collect();
    let left: Vec<String> = before
        .participants()
        .iter()
        .filter(|p| after.get(&p.mri).is_none())
        .map(|p| short(&p.mri))
        .collect();
    let changed: Vec<String> = after
        .participants()
        .iter()
        .filter_map(|p| {
            let was = before.get(&p.mri)?;
            let what = changes(was, p);
            (!what.is_empty()).then(|| format!("{} {}", short(&p.mri), what.join("+")))
        })
        .collect();
    if joined.is_empty() && left.is_empty() && changed.is_empty() {
        return None;
    }
    let lobby = after
        .participants()
        .iter()
        .filter(|p| p.presence == Presence::Lobby)
        .count();
    Some(format!(
        "count={} lobby={lobby} joined=[{}] left=[{}] changed=[{}]",
        after.participants().len(),
        joined.join(" "),
        left.join(" "),
        changed.join(" ")
    ))
}

/// A person's meeting role in lower case (`attendee`), `-` when the roster names none.
fn role(p: &RosterParticipant) -> String {
    p.role
        .map_or_else(|| "-".to_owned(), |r| format!("{r:?}").to_lowercase())
}

fn standing(p: &RosterParticipant) -> String {
    match p.presence {
        Presence::Lobby => format!("{} lobby", role(p)),
        _ => role(p),
    }
}

fn changes(was: &RosterParticipant, now: &RosterParticipant) -> Vec<String> {
    let mut what = Vec::new();
    if was.role != now.role {
        what.push(format!("role {}->{}", role(was), role(now)));
    }
    if was.presence != now.presence {
        what.push(match now.presence {
            Presence::Lobby => "to lobby".to_owned(),
            _ => "admitted".to_owned(),
        });
    }
    if was.muted() != now.muted() {
        what.push(match (now.self_muted, now.server_muted) {
            (_, true) => "muted by the service".to_owned(),
            (true, false) => "muted".to_owned(),
            (false, false) => "unmuted".to_owned(),
        });
    }
    if was.hand.is_some() != now.hand.is_some() {
        what.push(
            if now.hand.is_some() {
                "hand up"
            } else {
                "hand down"
            }
            .to_owned(),
        );
    }
    if was.held != now.held {
        what.push(if now.held { "on hold" } else { "off hold" }.to_owned());
    }
    if was.content_sharing != now.content_sharing {
        what.push(
            if now.content_sharing {
                "presenting"
            } else {
                "stopped presenting"
            }
            .to_owned(),
        );
    }
    what
}

/// The call's audio pipeline so far: what the speaker's playout went through and what the
/// decoder made of the packets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioCounts {
    /// Times the playout ran dry and played silence.
    pub underruns: u64,
    /// Times the playout went over its cap and dropped the oldest audio.
    pub overflows: u64,
    /// Audio the overflows dropped, in ms.
    pub dropped_ms: u64,
    /// Packets the decoder skipped because they did not decode.
    pub decode_errors: u64,
    /// The audio one packet decodes to, in ms (20, or 40/60 from a meeting's media server); 0
    /// before the first.
    pub packet_ms: u32,
    /// Times lost packets were concealed (each a gap of one or a few packets).
    pub concealments: u64,
    /// Audio made up for lost packets, in ms.
    pub concealed_ms: u64,
    /// Packets dropped for coming after their place was concealed or played past (or twice).
    pub late_dropped: u64,
}

struct AudioCounters {
    underruns: AtomicU64,
    overflows: AtomicU64,
    dropped_ms: AtomicU64,
    decode_errors: AtomicU64,
    packet_ms: AtomicU32,
    concealments: AtomicU64,
    concealed_ms: AtomicU64,
    late_dropped: AtomicU64,
}

static AUDIO: AudioCounters = AudioCounters {
    underruns: AtomicU64::new(0),
    overflows: AtomicU64::new(0),
    dropped_ms: AtomicU64::new(0),
    decode_errors: AtomicU64::new(0),
    packet_ms: AtomicU32::new(0),
    concealments: AtomicU64::new(0),
    concealed_ms: AtomicU64::new(0),
    late_dropped: AtomicU64::new(0),
};

impl AudioCounts {
    /// What was counted after `start` (an earlier reading): the totals less `start`'s; the
    /// latest packet length as it is.
    pub fn since(&self, start: &AudioCounts) -> AudioCounts {
        AudioCounts {
            underruns: self.underruns.saturating_sub(start.underruns),
            overflows: self.overflows.saturating_sub(start.overflows),
            dropped_ms: self.dropped_ms.saturating_sub(start.dropped_ms),
            decode_errors: self.decode_errors.saturating_sub(start.decode_errors),
            packet_ms: self.packet_ms,
            concealments: self.concealments.saturating_sub(start.concealments),
            concealed_ms: self.concealed_ms.saturating_sub(start.concealed_ms),
            late_dropped: self.late_dropped.saturating_sub(start.late_dropped),
        }
    }
}

/// The playout adds what it went through since it last said.
pub fn playout(underruns: u64, overflows: u64, dropped_ms: u64) {
    AUDIO.underruns.fetch_add(underruns, Ordering::Relaxed);
    AUDIO.overflows.fetch_add(overflows, Ordering::Relaxed);
    AUDIO.dropped_ms.fetch_add(dropped_ms, Ordering::Relaxed);
}

/// The decoder skipped a packet that did not decode.
pub fn decode_error() {
    AUDIO.decode_errors.fetch_add(1, Ordering::Relaxed);
}

/// What the latest packet decoded to, in ms.
pub fn packet_ms(ms: u32) {
    AUDIO.packet_ms.store(ms, Ordering::Relaxed);
}

/// The decoder made up `ms` of audio for packets that were lost.
pub fn concealed(ms: u64) {
    AUDIO.concealments.fetch_add(1, Ordering::Relaxed);
    AUDIO.concealed_ms.fetch_add(ms, Ordering::Relaxed);
}

/// An audio packet came too late (or twice) and was dropped.
pub fn late_dropped() {
    AUDIO.late_dropped.fetch_add(1, Ordering::Relaxed);
}

/// The audio counts so far.
pub fn audio() -> AudioCounts {
    AudioCounts {
        underruns: AUDIO.underruns.load(Ordering::Relaxed),
        overflows: AUDIO.overflows.load(Ordering::Relaxed),
        dropped_ms: AUDIO.dropped_ms.load(Ordering::Relaxed),
        decode_errors: AUDIO.decode_errors.load(Ordering::Relaxed),
        packet_ms: AUDIO.packet_ms.load(Ordering::Relaxed),
        concealments: AUDIO.concealments.load(Ordering::Relaxed),
        concealed_ms: AUDIO.concealed_ms.load(Ordering::Relaxed),
        late_dropped: AUDIO.late_dropped.load(Ordering::Relaxed),
    }
}

/// What we sent on one video line so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VideoOut {
    /// Encoded pictures sent.
    pub frames: u64,
    /// The size of the latest one.
    pub width: u32,
    pub height: u32,
    /// Keyframes the other side asked of us that reached the encoder (a PLI, a FIR, or
    /// `KeyFrame=1` in a sender control).
    pub keyframes_asked: u64,
}

impl VideoOut {
    /// What went out after `start` (an earlier reading); the size is the latest picture's, or 0
    /// x 0 when none went out since.
    pub fn since(&self, start: &VideoOut) -> VideoOut {
        let frames = self.frames.saturating_sub(start.frames);
        let (width, height) = if frames > 0 {
            (self.width, self.height)
        } else {
            (0, 0)
        };
        VideoOut {
            frames,
            width,
            height,
            keyframes_asked: self.keyframes_asked.saturating_sub(start.keyframes_asked),
        }
    }
}

struct VideoOutCounters {
    frames: AtomicU64,
    width: AtomicU32,
    height: AtomicU32,
    keyframes_asked: AtomicU64,
}

impl VideoOutCounters {
    const fn new() -> Self {
        Self {
            frames: AtomicU64::new(0),
            width: AtomicU32::new(0),
            height: AtomicU32::new(0),
            keyframes_asked: AtomicU64::new(0),
        }
    }
}

/// The camera's line, then the share's.
static VIDEO_OUT: [VideoOutCounters; 2] = [VideoOutCounters::new(), VideoOutCounters::new()];

fn out_of(role: VideoRole) -> &'static VideoOutCounters {
    match role {
        VideoRole::MainVideo => &VIDEO_OUT[0],
        VideoRole::ApplicationSharing => &VIDEO_OUT[1],
    }
}

/// One encoded picture of `width` x `height` went out on `role`'s line.
pub fn video_sent(role: VideoRole, width: usize, height: usize) {
    let c = out_of(role);
    c.frames.fetch_add(1, Ordering::Relaxed);
    c.width
        .store(u32::try_from(width).unwrap_or(u32::MAX), Ordering::Relaxed);
    c.height
        .store(u32::try_from(height).unwrap_or(u32::MAX), Ordering::Relaxed);
}

/// The other side asked `role`'s line for a keyframe; returns how many times so far.
pub fn keyframe_asked(role: VideoRole) -> u64 {
    out_of(role).keyframes_asked.fetch_add(1, Ordering::Relaxed) + 1
}

/// What went out on `role`'s line so far.
pub fn video_out(role: VideoRole) -> VideoOut {
    let c = out_of(role);
    VideoOut {
        frames: c.frames.load(Ordering::Relaxed),
        width: c.width.load(Ordering::Relaxed),
        height: c.height.load(Ordering::Relaxed),
        keyframes_asked: c.keyframes_asked.load(Ordering::Relaxed),
    }
}

/// One remote video line as its decoder last saw it (one [`StatsSample`] every few seconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoIn {
    /// The line's mid (`-` when not known).
    pub mid: String,
    /// The decoded picture's size, before any downscale (0 x 0 before the first picture).
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    pub kbit_s: u32,
    /// Packets missing, access units dropped and keyframes asked over the last sample.
    pub lost: u64,
    pub au_dropped: u64,
    pub plis: u64,
}

/// A line no sample came from for this long has stopped (its sender went away).
pub const VIDEO_IN_STALE: Duration = Duration::from_secs(12);

static VIDEO_IN: Mutex<Vec<(VideoIn, Instant)>> = Mutex::new(Vec::new());

fn video_in_lines() -> std::sync::MutexGuard<'static, Vec<(VideoIn, Instant)>> {
    VIDEO_IN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A remote line's decoder took a sample of its receive stats.
pub fn video_received(mid: Option<&str>, s: &StatsSample, now: Instant) {
    let line = VideoIn {
        mid: mid.unwrap_or("-").to_owned(),
        width: s.decoded.0,
        height: s.decoded.1,
        fps: s.fps,
        kbit_s: s.kbit_s,
        lost: s.lost,
        au_dropped: s.au_dropped,
        plis: s.plis,
    };
    let mut lines = video_in_lines();
    match lines.iter_mut().find(|(l, _)| l.mid == line.mid) {
        Some(known) => *known = (line, now),
        None => lines.push((line, now)),
    }
}

/// The remote lines that sent a sample within [`VIDEO_IN_STALE`] of `now`, by mid; older ones
/// are forgotten.
pub fn video_in(now: Instant) -> Vec<VideoIn> {
    let mut lines = video_in_lines();
    lines.retain(|(_, at)| now.saturating_duration_since(*at) < VIDEO_IN_STALE);
    let mut out: Vec<VideoIn> = lines.iter().map(|(l, _)| l.clone()).collect();
    out.sort_by(|a, b| a.mid.cmp(&b.mid));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_id_is_its_last_six_characters() {
        assert_eq!(
            short("8:orgid:00000000-0000-0000-0000-00000015b1d8"),
            "..15b1d8"
        );
        assert_eq!(short("abc"), "..abc");
        assert_eq!(short(""), "..");
    }

    #[test]
    fn a_video_line_is_kept_by_mid_and_forgotten_once_stale() {
        let t0 = Instant::now();
        let sample = StatsSample {
            decoded: (1280, 720),
            fps: 15,
            kbit_s: 900,
            ..StatsSample::default()
        };
        video_received(Some("diag-test-a"), &sample, t0);
        video_received(Some("diag-test-a"), &StatsSample { fps: 30, ..sample }, t0);
        let mine = |lines: Vec<VideoIn>| -> Vec<VideoIn> {
            lines
                .into_iter()
                .filter(|l| l.mid.starts_with("diag-test-"))
                .collect()
        };
        let seen = mine(video_in(t0 + Duration::from_secs(1)));
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].width, seen[0].height, seen[0].fps),
            (1280, 720, 30)
        );
        assert!(mine(video_in(t0 + VIDEO_IN_STALE)).is_empty());
    }

    /// One-to-one audit #9: a session's summary counted the calls before it too.
    #[test]
    fn a_session_counts_from_where_the_counters_were_when_it_started() {
        let start = AudioCounts {
            underruns: 5,
            decode_errors: 2,
            packet_ms: 20,
            ..AudioCounts::default()
        };
        let now = AudioCounts {
            underruns: 7,
            decode_errors: 2,
            packet_ms: 60,
            ..AudioCounts::default()
        };
        let session = now.since(&start);
        assert_eq!(
            (session.underruns, session.decode_errors, session.packet_ms),
            (2, 0, 60)
        );
        let before = VideoOut {
            frames: 900,
            width: 1280,
            height: 720,
            keyframes_asked: 4,
        };
        let idle = before.since(&before);
        assert_eq!((idle.frames, idle.width, idle.keyframes_asked), (0, 0, 0));
        let sent = VideoOut {
            frames: 930,
            keyframes_asked: 5,
            ..before
        }
        .since(&before);
        assert_eq!(
            (sent.frames, sent.width, sent.height, sent.keyframes_asked),
            (30, 1280, 720, 1)
        );
    }

    #[test]
    fn video_out_counts_per_line() {
        let before = video_out(VideoRole::ApplicationSharing);
        video_sent(VideoRole::ApplicationSharing, 1280, 720);
        let after = video_out(VideoRole::ApplicationSharing);
        assert!(after.frames > before.frames);
        assert_eq!((after.width, after.height), (1280, 720));
        assert!(keyframe_asked(VideoRole::ApplicationSharing) > before.keyframes_asked);
    }
}
