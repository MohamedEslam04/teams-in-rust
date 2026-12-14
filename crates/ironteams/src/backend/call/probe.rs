//! The transcript probe of a measurement build (`docs/egm/call_transcripts_probe_build.md`): with
//! `IRONTEAMS_TRANSCRIPT_PROBE=<dir>` each call writes a folder of its own there,
//! `<dir>/<start, UTC yyyymmdd-hhmmss>-<short call id>/`: `events.jsonl` (the data channel, the
//! recorder bot, roster and call state, hold, media restarts, rejoins), `captions.jsonl` (each
//! caption message raw, the other data ids by length only), `rtp.jsonl` (the audio RTP of each
//! second and the CSRC timeline), `remote.wav` and `mic.wav`, and at the end `summary.json`. It
//! also opens the data channel in 1:1 and group calls ([`with_data_channel`]), which only
//! meetings open otherwise.
//!
//! Unset (the default) nothing changes: [`on`] is false, no folder, no file, no extra log line.
//! Set, one INFO line of the normal log names the folder; nothing else of the probe goes to the
//! log, the diagnostics bundle, a crash report or the MCP server. The files hold names and
//! caption text: they are the user's own, in the folder the user named.
//!
//! One call is probed at a time (the media taps are process-wide, `calling::probe`): a call that
//! starts while another is probed (call waiting) is not. A meeting's rejoins and breakout moves
//! stay in the folder of its first join.

use calling::audio::{Frame, FrameTap};
use calling::captions::{CAPTIONS_DATA_ID, DataMessage};
use calling::media::MediaOptions;
use calling::probe::{Note, RtpSecond, WavCounts, WavTap};
use calling::signaling::Roster;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The switch: a directory path turns the probe on.
pub(crate) const ENV: &str = "IRONTEAMS_TRANSCRIPT_PROBE";
/// Lines waiting for the writer; more are dropped and counted.
const LINE_QUEUE: usize = 4096;
/// The data channel's message counts and the WAV writers' counts go to `events.jsonl` this often.
const COUNTS_EVERY: Duration = Duration::from_secs(10);
/// Keys whose values a roster or conversation body is searched for, written as received.
const STATE_KEYS: [&str; 11] = [
    "meetingStates",
    "callType",
    "callMode",
    "isMultiParty",
    "processingModes",
    "closedCaptions",
    "transcription",
    "realTimeTranscript",
    "role",
    "meetingRole",
    "spokenLanguage",
];

/// Whether a call is being probed now.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The probe's folder, when `IRONTEAMS_TRANSCRIPT_PROBE` names one (read once; the first read
/// logs it).
pub(crate) fn dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = dir_from(compat::var_os(ENV).as_deref());
        if let Some(d) = &dir {
            tracing::info!("transcript probe on: writing to {}", d.display());
        }
        dir
    })
    .as_deref()
}

/// Whether the probe is on.
pub(crate) fn on() -> bool {
    dir().is_some()
}

/// The folder an `IRONTEAMS_TRANSCRIPT_PROBE` value names; `None` unset or empty.
pub(crate) fn dir_from(value: Option<&OsStr>) -> Option<PathBuf> {
    value.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Whether a call's session opens the data channel: a meeting's always, any call's while the
/// probe is on.
pub(crate) fn data_channel(meeting: bool, probe: bool) -> bool {
    meeting || probe
}

/// `options` with the data channel when the probe is on: a 1:1 call's session (answered or
/// placed) opens it too.
pub(crate) fn with_data_channel(options: MediaOptions, probe: bool) -> MediaOptions {
    MediaOptions {
        data_channel: data_channel(options.data_channel, probe),
        ..options
    }
}

/// A call's folder name: its start (UTC) and the last six letters and digits of its id.
pub(crate) fn folder_name(start: DateTime<Utc>, call_id: &str) -> String {
    let id: String = call_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let tail = &id[id.len().saturating_sub(6)..];
    let tail = if tail.is_empty() { "call" } else { tail };
    format!("{}-{tail}", start.format("%Y%m%d-%H%M%S"))
}

/// One line of `events.jsonl`: `t` (UTC ms), `mono_ms` (since the call's start), `kind`, then
/// `fields`.
pub(crate) fn record(kind: &str, t: i64, mono_ms: u64, fields: Value) -> Value {
    let mut out = json!({"t": t, "mono_ms": mono_ms, "kind": kind});
    if let (Some(o), Value::Object(f)) = (out.as_object_mut(), fields) {
        o.extend(f);
    }
    out
}

/// One caption message of `captions.jsonl`: its payload as received (JSON, or the text when it
/// is none).
pub(crate) fn caption_record(t: i64, mono_ms: u64, source_id: u32, payload: &[u8]) -> Value {
    let raw = serde_json::from_slice::<Value>(payload)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(payload).into_owned()));
    json!({"t": t, "mono_ms": mono_ms, "data_id": CAPTIONS_DATA_ID, "source_id": source_id, "payload": raw})
}

/// A message of another data id in `captions.jsonl`: its length only.
pub(crate) fn other_data_record(data_id: u8, len: usize, t: i64) -> Value {
    json!({"data_id": data_id, "len": len, "t": t})
}

/// One second of `rtp.jsonl`.
pub(crate) fn rtp_record(t: i64, mono_ms: u64, s: &RtpSecond) -> Value {
    json!({
        "t": t,
        "mono_ms": mono_ms,
        "kind": "second",
        "in": {"packets": s.in_packets, "bytes": s.in_bytes, "dtx": s.in_dtx, "empty": s.in_empty},
        "out": {"packets": s.out_packets, "bytes": s.out_bytes},
    })
}

/// A change of the received CSRC list in `rtp.jsonl`.
pub(crate) fn csrc_record(t: i64, mono_ms: u64, ssrc: u32, timestamp: u32, csrc: &[u32]) -> Value {
    json!({"t": t, "mono_ms": mono_ms, "kind": "csrc", "ssrc": ssrc, "rtp_timestamp": timestamp, "csrc": csrc})
}

/// An MRI's kind: its prefix up to the first colon (`8:`, `28:`, `4:`...).
pub(crate) fn mri_kind(mri: &str) -> &str {
    mri.find(':').map_or("", |i| &mri[..=i])
}

/// Every [`STATE_KEYS`] value anywhere in `body`, with its JSON pointer, as received.
pub(crate) fn state_fields(body: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    walk(body, &mut String::new(), &mut out);
    out
}

fn walk(v: &Value, path: &mut String, out: &mut Vec<Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                visit(k, x, path, out);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                visit(&i.to_string(), x, path, out);
            }
        }
        _ => {}
    }
}

fn visit(key: &str, x: &Value, path: &mut String, out: &mut Vec<Value>) {
    let len = path.len();
    path.push('/');
    path.push_str(key);
    if STATE_KEYS.contains(&key) {
        out.push(json!({"path": path.as_str(), "value": x}));
    } else {
        walk(x, path, out);
    }
    path.truncate(len);
}

/// The roster after a change: each participant's kind, short id, name, role and audio sources
/// (MSIs), and the state fields of the `body` that changed it.
pub(crate) fn roster_record(roster: &Roster, body: &Value) -> Value {
    let people: Vec<Value> = roster
        .participants()
        .iter()
        .map(|p| {
            let endpoints: Vec<Value> = p
                .endpoints
                .iter()
                .map(|e| {
                    json!({
                        "id": calling::diag::short(&e.id),
                        "in_call": e.in_call,
                        "in_lobby": e.in_lobby,
                        "audio_sources": e.audio_sources,
                        "video_source": e.video_source,
                        "screen_source": e.screen_source,
                    })
                })
                .collect();
            json!({
                "kind": mri_kind(&p.mri),
                "id": calling::diag::short(&p.mri),
                "name": p.display_name,
                "role": p.role.map(|r| format!("{r:?}")),
                "presence": format!("{:?}", p.presence),
                "muted": p.muted(),
                "held": p.held,
                "guest": p.guest,
                "endpoints": endpoints,
            })
        })
        .collect();
    json!({
        "count": people.len(),
        "lobby_count": roster.lobby_count,
        "participants": people,
        "fields": state_fields(body),
    })
}

/// The codes and phrase of a refusal body (`addParticipantFailure`, an error answer), or nulls.
pub(crate) fn refusal(body: &Value) -> Value {
    match calling::signaling::recorder::refusal(body) {
        Some(r) => json!({"code": r.code, "sub_code": r.sub_code, "phrase": r.phrase}),
        None => json!({"code": null, "sub_code": null, "phrase": null}),
    }
}

/// What a failed request says, for `events.jsonl`: an error answer's status, the class of its
/// body (`json`, `text` or `empty`) and its refusal codes; any other error's text.
pub(crate) fn error_fields(e: &calling::Error) -> Value {
    match e {
        calling::Error::Status { op, status, body } => {
            let parsed = serde_json::from_str::<Value>(body).ok();
            let class = match (&parsed, body.trim().is_empty()) {
                (_, true) => "empty",
                (Some(_), _) => "json",
                (None, _) => "text",
            };
            json!({
                "op": op,
                "status": status,
                "body_class": class,
                "refusal": parsed.as_ref().map(refusal),
            })
        }
        other => json!({"error": other.to_string()}),
    }
}

/// A request's outcome for `events.jsonl`: `fields`, `ok`, and [`error_fields`] when it failed.
pub(crate) fn outcome<T>(result: &calling::Result<T>, mut fields: Value) -> Value {
    if let Value::Object(o) = &mut fields {
        o.insert("ok".into(), json!(result.is_ok()));
        if let Err(e) = result
            && let Value::Object(more) = error_fields(e)
        {
            o.extend(more);
        }
    }
    fields
}

/// The two audio tracks' taps of one call's audio ([`CallProbe::audio_taps`]).
pub(crate) struct AudioTaps {
    pub(crate) mic: FrameTap,
    pub(crate) remote: FrameTap,
}

/// The probe of one call (a meeting's joins and rejoins included): its files are written by a
/// thread of its own, which finishes them (and writes `summary.json`) once this is dropped.
pub(crate) struct CallProbe {
    shared: Arc<Shared>,
    tx: SyncSender<Out>,
}

struct Shared {
    folder: PathBuf,
    t0: Instant,
    started: DateTime<Utc>,
    call: String,
    meeting: bool,
    adopted: bool,
    mic: Arc<WavTap>,
    remote: Arc<WavTap>,
    data: Mutex<DataCounts>,
    lines_dropped: AtomicU64,
}

impl Shared {
    fn t(&self, at: Instant) -> i64 {
        let since = at.saturating_duration_since(self.t0).as_millis();
        self.started.timestamp_millis() + i64::try_from(since).unwrap_or(i64::MAX)
    }

    fn mono_ms(&self, at: Instant) -> u64 {
        u64::try_from(at.saturating_duration_since(self.t0).as_millis()).unwrap_or(u64::MAX)
    }
}

/// Data-channel frames and whole messages by data id: in the last [`COUNTS_EVERY`], and in all.
#[derive(Default)]
struct DataCounts {
    frames: u64,
    window: BTreeMap<u8, u64>,
    total: BTreeMap<u8, u64>,
}

enum Out {
    Event(Value),
    Caption(Value),
}

impl CallProbe {
    /// The probe of a call that starts now (`call_id`: any id of it, for the folder's name;
    /// `adopted`: it came from the ringing flows, a 1:1 call answered or placed or a group call
    /// answered, not a meeting join); `None` while the probe is off, while another call is
    /// probed, or when its folder or files cannot be made (logged).
    pub(crate) fn open(call_id: &str, meeting: bool, adopted: bool) -> Option<Arc<Self>> {
        let dir = dir()?;
        if ACTIVE.swap(true, Ordering::SeqCst) {
            tracing::info!("transcript probe: another call is probed; this one is not");
            return None;
        }
        match Self::create(dir, call_id, meeting, adopted) {
            Ok(p) => Some(Arc::new(p)),
            Err(e) => {
                calling::probe::stop();
                ACTIVE.store(false, Ordering::SeqCst);
                tracing::warn!(%e, "transcript probe: no folder for this call");
                None
            }
        }
    }

    fn create(dir: &Path, call_id: &str, meeting: bool, adopted: bool) -> std::io::Result<Self> {
        let (t0, started) = (Instant::now(), Utc::now());
        let folder = dir.join(folder_name(started, call_id));
        std::fs::create_dir_all(&folder)?;
        let file = |name: &str| File::create(folder.join(name)).map(BufWriter::new);
        let files = Files {
            events: file("events.jsonl")?,
            captions: file("captions.jsonl")?,
            rtp: file("rtp.jsonl")?,
            lines: [0; 3],
        };
        let shared = Arc::new(Shared {
            mic: WavTap::start(&folder.join("mic.wav"), t0)?,
            remote: WavTap::start(&folder.join("remote.wav"), t0)?,
            folder,
            t0,
            started,
            call: calling::diag::short(call_id),
            meeting,
            adopted,
            data: Mutex::new(DataCounts::default()),
            lines_dropped: AtomicU64::new(0),
        });
        let (tx, rx) = sync_channel(LINE_QUEUE);
        let notes = calling::probe::start();
        let writer = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("probe-writer".into())
            .spawn(move || run_writer(&writer, rx, notes, files))?;
        let probe = Self { shared, tx };
        probe.event(
            "call_start",
            json!({"call": probe.shared.call, "meeting": meeting, "adopted": adopted}),
        );
        Ok(probe)
    }

    fn send(&self, out: Out) {
        if let Err(TrySendError::Full(_)) = self.tx.try_send(out) {
            self.shared.lines_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A line of `events.jsonl`.
    pub(crate) fn event(&self, kind: &str, fields: Value) {
        let now = Instant::now();
        let s = &self.shared;
        self.send(Out::Event(record(kind, s.t(now), s.mono_ms(now), fields)));
    }

    /// One frame of the data channel, before it is joined into messages.
    pub(crate) fn data_frame(&self) {
        lock(&self.shared.data).frames += 1;
    }

    /// One whole data-channel message: counted, and written to `captions.jsonl` (a caption whole,
    /// another data id by its length).
    pub(crate) fn data_message(&self, msg: &DataMessage) {
        {
            let mut d = lock(&self.shared.data);
            *d.window.entry(msg.data_id).or_default() += 1;
            *d.total.entry(msg.data_id).or_default() += 1;
        }
        let now = Instant::now();
        let s = &self.shared;
        self.send(Out::Caption(if msg.data_id == CAPTIONS_DATA_ID {
            caption_record(s.t(now), s.mono_ms(now), msg.source_id, &msg.payload)
        } else {
            other_data_record(msg.data_id, msg.payload.len(), s.t(now))
        }));
    }

    /// The roster after a change, and the body that changed it.
    pub(crate) fn roster(&self, roster: &Roster, body: &Value) {
        self.event("roster", roster_record(roster, body));
    }

    /// A conversation update's state fields (meeting states, call type...), when it has some.
    pub(crate) fn conversation(&self, body: &Value) {
        let fields = state_fields(body);
        if !fields.is_empty() {
            self.event("conversation_state", json!({"fields": fields}));
        }
    }

    /// The taps of one call's audio: what is played (`remote.wav`), and what goes out after the
    /// microphone's processing, silence while `muted` or `held` (`mic.wav`).
    pub(crate) fn audio_taps(&self, muted: &Arc<AtomicBool>, held: &Arc<AtomicBool>) -> AudioTaps {
        let (mic, remote) = (
            Arc::clone(&self.shared.mic),
            Arc::clone(&self.shared.remote),
        );
        let (muted, held) = (Arc::clone(muted), Arc::clone(held));
        AudioTaps {
            mic: Arc::new(move |mut frame: Frame| {
                if muted.load(Ordering::Relaxed) || held.load(Ordering::Relaxed) {
                    frame.fill(0);
                }
                mic.push(Instant::now(), frame);
            }),
            remote: Arc::new(move |frame: Frame| remote.push(Instant::now(), frame)),
        }
    }
}

impl Drop for CallProbe {
    /// The writer finishes on its own once its queue is gone (`tx` drops with this).
    fn drop(&mut self) {
        self.event("call_end", json!({}));
        calling::probe::stop();
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The three line files and how many lines each got.
struct Files {
    events: BufWriter<File>,
    captions: BufWriter<File>,
    rtp: BufWriter<File>,
    lines: [u64; 3],
}

impl Files {
    fn line(&mut self, which: usize, v: &Value) {
        let out = match which {
            0 => &mut self.events,
            1 => &mut self.captions,
            _ => &mut self.rtp,
        };
        if serde_json::to_writer(&mut *out, v).is_ok() && out.write_all(b"\n").is_ok() {
            self.lines[which] += 1;
        }
    }

    fn flush(&mut self) {
        let _ = self.events.flush();
        let _ = self.captions.flush();
        let _ = self.rtp.flush();
    }
}

/// What the writer adds up for `summary.json`.
#[derive(Default)]
struct Totals {
    rtp: RtpSecond,
    seconds: u64,
    csrc_changes: u64,
}

/// The writer thread: lines as they come, each second the RTP counts and the media layer's notes,
/// every [`COUNTS_EVERY`] the data and WAV counts (and the files flushed); once the probe is
/// dropped, the rest, the WAV files finished and `summary.json`.
fn run_writer(s: &Shared, rx: Receiver<Out>, notes: Receiver<Note>, mut files: Files) {
    let mut totals = Totals::default();
    let mut next_second = s.t0 + Duration::from_secs(1);
    let mut next_counts = s.t0 + COUNTS_EVERY;
    loop {
        let wait = next_second.saturating_duration_since(Instant::now());
        let gone = match rx.recv_timeout(wait) {
            Ok(Out::Event(v)) => {
                files.line(0, &v);
                false
            }
            Ok(Out::Caption(v)) => {
                files.line(1, &v);
                false
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => true,
        };
        let now = Instant::now();
        if now >= next_second || gone {
            while next_second <= now {
                next_second += Duration::from_secs(1);
            }
            second(s, &notes, &mut files, &mut totals, now);
        }
        if now >= next_counts || gone {
            next_counts = now + COUNTS_EVERY;
            counts(s, &mut files, now);
            files.flush();
        }
        if gone {
            break;
        }
    }
    let (mic, remote) = (s.mic.close(), s.remote.close());
    let now = Instant::now();
    let wav = |c: WavCounts| {
        json!({
            "samples": c.samples,
            "seconds": c.samples as f64 / f64::from(calling::SAMPLE_RATE),
            "padded_samples": c.padded,
            "frames": c.frames,
            "dropped_frames": c.dropped,
            "write_errors": c.errors,
        })
    };
    let data = lock(&s.data);
    let summary = json!({
        "call": s.call,
        "meeting": s.meeting,
        "adopted": s.adopted,
        "started_utc": s.started.to_rfc3339(),
        "t_start": s.t(s.t0),
        "t_end": s.t(now),
        "duration_ms": s.mono_ms(now),
        "lines": {
            "events": files.lines[0],
            "captions": files.lines[1],
            "rtp": files.lines[2],
            "dropped": s.lines_dropped.load(Ordering::Relaxed),
            "notes_dropped": calling::probe::notes_dropped(),
        },
        "rtp": {
            "seconds": totals.seconds,
            "csrc_changes": totals.csrc_changes,
            "in": {"packets": totals.rtp.in_packets, "bytes": totals.rtp.in_bytes, "dtx": totals.rtp.in_dtx, "empty": totals.rtp.in_empty},
            "out": {"packets": totals.rtp.out_packets, "bytes": totals.rtp.out_bytes},
        },
        "data_channel": {"frames": data.frames, "messages_by_data_id": data.total},
        "mic": wav(mic),
        "remote": wav(remote),
        "files": ["events.jsonl", "captions.jsonl", "rtp.jsonl", "mic.wav", "remote.wav", "summary.json"],
    });
    drop(data);
    files.flush();
    if let Ok(f) = File::create(s.folder.join("summary.json")) {
        let _ = serde_json::to_writer_pretty(BufWriter::new(f), &summary);
    }
}

/// One second: the RTP counts, and the media layer's notes (CSRC changes to `rtp.jsonl`, the
/// data channel and SDP data lines to `events.jsonl`).
fn second(
    s: &Shared,
    notes: &Receiver<Note>,
    files: &mut Files,
    totals: &mut Totals,
    now: Instant,
) {
    let r = calling::probe::take_rtp();
    totals.seconds += 1;
    let t = &mut totals.rtp;
    t.in_packets += r.in_packets;
    t.in_bytes += r.in_bytes;
    t.in_dtx += r.in_dtx;
    t.in_empty += r.in_empty;
    t.out_packets += r.out_packets;
    t.out_bytes += r.out_bytes;
    files.line(2, &rtp_record(s.t(now), s.mono_ms(now), &r));
    while let Ok(n) = notes.try_recv() {
        match n {
            Note::Csrc {
                at,
                ssrc,
                timestamp,
                csrc,
            } => {
                totals.csrc_changes += 1;
                let v = csrc_record(s.t(at), s.mono_ms(at), ssrc, timestamp, &csrc);
                files.line(2, &v);
            }
            Note::DataChannel { at, label, event } => {
                let v = record(
                    "data_channel",
                    s.t(at),
                    s.mono_ms(at),
                    json!({"label": label, "event": event}),
                );
                files.line(0, &v);
            }
            Note::Sdp { at, stage, data } => {
                let data = data.map(|d| json!({"kind": d.kind, "port": d.port}));
                let v = record(
                    "sdp",
                    s.t(at),
                    s.mono_ms(at),
                    json!({"stage": stage, "data_line": data}),
                );
                files.line(0, &v);
            }
        }
    }
}

/// The data channel's counts of the last [`COUNTS_EVERY`] and the WAV writers' counts.
fn counts(s: &Shared, files: &mut Files, now: Instant) {
    let (frames, window) = {
        let mut d = lock(&s.data);
        (d.frames, std::mem::take(&mut d.window))
    };
    let v = record(
        "data_counts",
        s.t(now),
        s.mono_ms(now),
        json!({"frames_total": frames, "messages_by_data_id": window}),
    );
    files.line(0, &v);
    let wav = |c: WavCounts| json!({"samples": c.samples, "frames": c.frames, "dropped_frames": c.dropped, "write_errors": c.errors});
    let v = record(
        "audio_counts",
        s.t(now),
        s.mono_ms(now),
        json!({"mic": wav(s.mic.counts()), "remote": wav(s.remote.counts())}),
    );
    files.line(0, &v);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_is_off_unless_the_variable_names_a_folder() {
        assert_eq!(dir_from(None), None);
        assert_eq!(dir_from(Some(OsStr::new(""))), None);
        assert_eq!(
            dir_from(Some(OsStr::new("/tmp/probe"))),
            Some(PathBuf::from("/tmp/probe"))
        );
    }

    #[test]
    fn the_data_channel_opens_in_a_meeting_and_with_the_probe_in_any_call() {
        assert!(data_channel(true, false));
        assert!(!data_channel(false, false));
        assert!(data_channel(false, true));
        let direct = MediaOptions::default();
        assert_eq!(with_data_channel(direct.clone(), false), direct);
        assert!(with_data_channel(direct.clone(), true).data_channel);
        // Nothing else changes.
        assert_eq!(
            MediaOptions {
                data_channel: false,
                ..with_data_channel(direct.clone(), true)
            },
            direct
        );
    }

    #[test]
    fn a_folder_is_named_after_its_start_and_the_call_id() {
        let start = DateTime::parse_from_rfc3339("2026-12-14T09:05:07Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            folder_name(start, "a1b2c3d4-e5f6-7890-abcd-ef1234567890"),
            "20261214-090507-567890"
        );
        assert_eq!(folder_name(start, "x"), "20261214-090507-x");
        assert_eq!(folder_name(start, "--"), "20261214-090507-call");
    }

    #[test]
    fn records_carry_utc_and_monotonic_times() {
        let r = record("hold", 1000, 20, json!({"on": true}));
        assert_eq!(
            r,
            json!({"t": 1000, "mono_ms": 20, "kind": "hold", "on": true})
        );
        let c = caption_record(5, 6, 42, br#"{"recognitionResults":[{"text":"hi"}]}"#);
        assert_eq!(
            c,
            json!({"t": 5, "mono_ms": 6, "data_id": 3, "source_id": 42,
                   "payload": {"recognitionResults": [{"text": "hi"}]}})
        );
        // Not JSON: kept as text.
        assert_eq!(caption_record(5, 6, 1, b"oops")["payload"], json!("oops"));
        assert_eq!(
            other_data_record(9, 120, 7),
            json!({"data_id": 9, "len": 120, "t": 7})
        );
        let second = RtpSecond {
            in_packets: 50,
            in_bytes: 4000,
            in_dtx: 3,
            in_empty: 1,
            out_packets: 49,
            out_bytes: 3900,
        };
        assert_eq!(
            rtp_record(1, 2, &second),
            json!({"t": 1, "mono_ms": 2, "kind": "second",
                   "in": {"packets": 50, "bytes": 4000, "dtx": 3, "empty": 1},
                   "out": {"packets": 49, "bytes": 3900}})
        );
        assert_eq!(
            csrc_record(1, 2, 7, 960, &[11, 12]),
            json!({"t": 1, "mono_ms": 2, "kind": "csrc", "ssrc": 7, "rtp_timestamp": 960, "csrc": [11, 12]})
        );
    }

    #[test]
    fn a_failed_request_says_its_status_body_class_and_refusal() {
        let refused: calling::Result<()> = Err(calling::Error::Status {
            op: "add_recorder_bot",
            status: 403,
            body: r#"{"code": 403, "subCode": 7, "phrase": "Disabled by policy"}"#.into(),
        });
        assert_eq!(
            outcome(&refused, json!({"step": "add"})),
            json!({"step": "add", "ok": false, "op": "add_recorder_bot", "status": 403,
                   "body_class": "json",
                   "refusal": {"code": 403, "sub_code": 7, "phrase": "Disabled by policy"}})
        );
        let empty = calling::Error::Status {
            op: "x",
            status: 500,
            body: " ".into(),
        };
        assert_eq!(error_fields(&empty)["body_class"], "empty");
        assert_eq!(
            outcome(&Ok::<(), calling::Error>(()), json!({})),
            json!({"ok": true})
        );
        let other = calling::Error::Protocol("no skypetoken".into());
        assert_eq!(error_fields(&other)["error"], json!(other.to_string()));
    }

    #[test]
    fn an_mri_s_kind_is_its_prefix() {
        assert_eq!(mri_kind("8:orgid:abc"), "8:");
        assert_eq!(mri_kind("28:bot-id"), "28:");
        assert_eq!(mri_kind("nocolon"), "");
    }

    #[test]
    fn state_fields_are_found_anywhere_and_kept_whole() {
        let body = json!({
            "callType": "groupCall",
            "conversationResponse": {"meetingStates": {"transcription": {"state": "on"}}},
            "participants": {"28:bot": {"endpoints": [{"processingModes": {"closedCaptions": {"state": "Active"}}}]}},
            "other": 1
        });
        let found = state_fields(&body);
        assert!(found.contains(&json!({"path": "/callType", "value": "groupCall"})));
        assert!(
            found.contains(&json!({"path": "/conversationResponse/meetingStates",
                                       "value": {"transcription": {"state": "on"}}}))
        );
        assert!(found.contains(
            &json!({"path": "/participants/28:bot/endpoints/0/processingModes",
                                       "value": {"closedCaptions": {"state": "Active"}}})
        ));
        // Inside a found value nothing is listed twice.
        assert_eq!(found.len(), 3);
        assert!(state_fields(&json!({"a": [1, 2]})).is_empty());
    }

    #[test]
    fn a_roster_record_names_kinds_and_audio_sources() {
        let mut roster = Roster::default();
        roster.apply(&json!({"participants": {
            "8:orgid:person-1": {"state": "active", "version": 1, "details": {"displayName": "Ana"},
                "endpoints": {"e1": {"call": {"mediaStreams": [
                    {"type": "audio", "sourceId": 11, "direction": "sendrecv"}]}}}},
        }}));
        let r = roster_record(&roster, &json!({"callType": "x"}));
        assert_eq!(r["count"], 1);
        let p = &r["participants"][0];
        assert_eq!(p["kind"], "8:");
        assert_eq!(p["name"], "Ana");
        assert_eq!(p["endpoints"][0]["audio_sources"], json!([11]));
        assert_eq!(r["fields"][0]["path"], "/callType");
    }
}
