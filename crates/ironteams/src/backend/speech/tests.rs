//! The transcription queue, the row states, a job's loop on scripted helper events (no helper
//! runs), the pick of a build, the GPU count, what is stored, and the transcripts files of
//! removed accounts. The texts are synthetic English sentences. ElevenLabs jobs run against the
//! loopback server of `cloud_stt/tests.rs`; Whisper never runs (a made-up recording does not
//! decode, so a job that reaches Whisper ends with "Couldn't load the voice message.").

use super::*;
use crate::backend::cloud_stt::tests::{ANSWER, KEY, NO_CREDITS, Server, reply};
use crate::backend::cloud_stt::{Cloud, CloudText, HOSTS, cloud_stored};
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};
use stt::db::StoredSegment;
use stt::pins::{self, Build};
use stt::runner::{Device, Event, JobSpec};
use stt::speed::{self, Choice, Pick};
use transcribe::TOO_LONG;
use transcribe::whisper::{Done, JobEvents, Outcome, Plan, count_gpu, drive, run_plan, stored};

const URL: &str = "https://example.invalid/v1/objects/0-a/views/audio";

/// A Whisper job of `key`.
fn job(key: &str) -> Job {
    Job::new(key, URL, SttEngine::Whisper)
}

fn seg(i: u32, t0_ms: i64, t1_ms: i64, text: &str) -> Segment {
    Segment {
        i,
        t0_ms,
        t1_ms,
        text: text.into(),
        p: 0.9,
        no_speech: 0.0,
    }
}

// ---- the queue ----

#[test]
fn a_click_on_a_waiting_or_running_message_is_ignored_and_the_order_is_first_in_first_out() {
    let mut q = Queue::default();
    assert!(q.push(job("0-a")));
    assert!(q.push(job("0-b")));
    assert!(!q.push(job("0-a")), "already waiting");
    let (j, _) = q.start_next().unwrap();
    assert_eq!((j.key.as_str(), j.url.as_str()), ("0-a", URL));
    assert!(q.start_next().is_none(), "one job at a time");
    assert!(!q.push(job("0-a")), "already running");
    assert!(q.push(job("0-c")));
    q.finish("0-a");
    assert_eq!(q.start_next().unwrap().0.key, "0-b");
    q.finish("0-b");
    assert_eq!(q.start_next().unwrap().0.key, "0-c");
    q.finish("0-c");
    assert!(q.start_next().is_none());
}

#[test]
fn a_message_being_sent_or_without_a_key_is_never_queued() {
    let mut q = Queue::default();
    assert!(!q.push(job("local-1795000000000")));
    assert!(!q.push(job("")));
    assert!(q.waiting.is_empty());
}

#[test]
fn cancel_takes_a_waiting_message_out_and_stops_the_running_one() {
    let mut q = Queue::default();
    q.push(job("0-a"));
    q.push(job("0-b"));
    let (_, flag) = q.start_next().unwrap();
    assert!(q.cancel("0-b"), "the waiting one");
    assert!(q.waiting.is_empty());
    assert!(!flag.load(Ordering::SeqCst));
    assert!(q.cancel("0-a"), "the running one");
    assert!(flag.load(Ordering::SeqCst), "its helper is told to stop");
    assert!(!q.cancel("0-c"), "no job of that key");
    // Clicked again while it is being stopped: it waits for the stop.
    assert!(q.push(job("0-a")));
    assert!(
        q.start_next().is_none(),
        "the stopped job has not ended yet"
    );
    q.finish("0-a");
    let (j, fresh) = q.start_next().unwrap();
    assert_eq!(j.key, "0-a");
    assert!(!fresh.load(Ordering::SeqCst), "a new flag");
}

#[test]
fn dictation_stops_the_running_job_and_puts_it_back_first_in_line() {
    let mut q = Queue::default();
    assert!(!q.preempt(), "nothing runs");
    q.push(job("0-a"));
    q.push(job("0-b"));
    let (_, flag) = q.start_next().unwrap();
    assert!(q.preempt());
    assert!(flag.load(Ordering::SeqCst), "its helper is told to stop");
    let waiting: Vec<&str> = q.waiting.iter().map(|j| j.key.as_str()).collect();
    assert_eq!(waiting, ["0-a", "0-b"], "back at the front, with its URL");
    assert_eq!(q.waiting[0].url, URL);
    assert!(!q.preempt(), "already stopped");
    // Once its helper has ended it runs again first.
    q.finish("0-a");
    assert_eq!(q.start_next().unwrap().0.key, "0-a");

    // A job its Cancel is stopping is not put back.
    let mut q = Queue::default();
    q.push(job("0-c"));
    q.start_next();
    q.cancel("0-c");
    assert!(!q.preempt());
    assert!(q.waiting.is_empty());
}

#[tokio::test]
async fn no_transcript_job_starts_while_dictation_holds_the_whisper_slot() {
    let (e, _w) = engine(session::Config::default());
    e.speech_hold_for_dictation();
    e.test_speech_queued("0-a", URL);
    e.speech_next();
    assert_eq!(
        e.test_speech_queue(),
        (vec!["0-a".to_string()], None),
        "it waits"
    );
    e.speech_release_from_dictation();
    assert_eq!(
        e.test_speech_queue(),
        (vec![], Some("0-a".to_string())),
        "it starts once dictation ends"
    );
}

#[test]
fn quitting_stops_the_running_job_and_drops_the_waiting_ones() {
    let mut q = Queue::default();
    q.push(job("0-a"));
    q.push(job("0-b"));
    let (_, flag) = q.start_next().unwrap();
    q.stop_all();
    assert!(flag.load(Ordering::SeqCst));
    assert!(q.waiting.is_empty());
}

// ---- row states ----

fn stored_of(status: Status, mean_p: f32, segments: &[(&str, bool)]) -> Stored {
    Stored {
        object_id: "0-a".into(),
        status,
        model: "m".into(),
        helper_version: "v".into(),
        created_ms: 0,
        audio_ms: 9_000,
        speech_ms: 8_000,
        mean_p,
        wall_ms: 3_000,
        engine: stt::db::ENGINE_WHISPER.into(),
        segments: segments
            .iter()
            .enumerate()
            .map(|(i, (text, low))| StoredSegment {
                idx: i as u32,
                t0_ms: i as i64 * 2_000,
                t1_ms: i as i64 * 2_000 + 1_500,
                text: (*text).into(),
                p: 0.9,
                no_speech: 0.0,
                low: *low,
            })
            .collect(),
    }
}

#[test]
fn a_stored_elevenlabs_transcript_shows_no_warning_and_no_marks() {
    let st = State::default();
    // Whatever the numbers say, ElevenLabs text has no Whisper confidence: neutral mean_p and
    // p are stored, and a mark or a mean below the threshold must not show.
    let mut cloud = stored_of(
        Status::Done,
        stt::MEAN_P_WARN - 0.1,
        &[("The build is green.", true), ("maybe", true)],
    );
    cloud.engine = stt::db::ENGINE_ELEVENLABS.into();
    let row = st.row("0-a", Some(&cloud));
    assert_eq!(row.state, "done");
    assert!(!row.warn);
    assert_eq!(
        row.whisper,
        [
            segment_data("The build is green.", false, 0),
            segment_data("maybe", false, 2_000),
        ]
    );

    // The same numbers under Whisper do show both.
    let mut local = cloud.clone();
    local.engine = stt::db::ENGINE_WHISPER.into();
    let row = st.row("0-a", Some(&local));
    assert!(row.warn);
    assert!(row.whisper.iter().all(|s| s.low));
}

#[test]
fn a_row_shows_the_running_job_then_a_waiting_one_then_a_failure_then_the_stored_text() {
    let mut st = State::default();
    assert_eq!(st.row("0-a", None), RowState::default());
    assert_eq!(st.row("0-a", None).state, "none");

    let done = stored_of(
        Status::Done,
        0.9,
        &[("The build is green.", false), ("maybe", true)],
    );
    let row = st.row("0-a", Some(&done));
    assert_eq!(row.state, "done");
    assert!(!row.warn);
    assert_eq!(
        row.whisper,
        [
            segment_data("The build is green.", false, 0),
            segment_data("maybe", true, 2_000),
        ]
    );
    let unsure = stored_of(Status::Done, stt::MEAN_P_WARN - 0.1, &[("Hello.", false)]);
    assert!(st.row("0-a", Some(&unsure)).warn);
    let silent = stored_of(Status::NoSpeech, 0.0, &[]);
    assert_eq!(st.row("0-a", Some(&silent)).state, "no-speech");

    st.failed.insert("0-a".into(), FAILED.into());
    let row = st.row("0-a", Some(&done));
    assert_eq!((row.state, row.error.as_str()), ("failed", FAILED));

    st.queue.push(job("0-a"));
    assert_eq!(st.row("0-a", Some(&done)).state, "queued");

    st.queue.start_next();
    {
        let r = st.queue.running.as_mut().unwrap();
        r.segments.push(seg(0, 0, 1_500, "First part."));
        r.segments.push(seg(
            1,
            1_500,
            1_600,
            "far too many characters for a tenth of a second",
        ));
        r.progress = 40;
    }
    let row = st.row("0-a", None);
    assert_eq!(row.state, "running");
    assert_eq!(row.progress, 40);
    assert_eq!(
        row.whisper,
        [
            segment_data("First part.", false, 0),
            segment_data(
                "far too many characters for a tenth of a second",
                true,
                1_500
            ),
        ],
        "the rules mark the streaming text too"
    );
    assert_eq!(st.row("0-b", None).state, "none", "another message");

    st.queue.cancel("0-a");
    assert_ne!(
        st.row("0-a", None).state,
        "running",
        "a stopped job is not shown"
    );
}

// ---- a job's loop ----

/// Helper events, in order, then silence; records the kill.
struct Script {
    events: VecDeque<Event>,
    killed: bool,
}

impl Script {
    fn new(events: Vec<Event>) -> Script {
        Script {
            events: events.into(),
            killed: false,
        }
    }
}

impl JobEvents for Script {
    fn next_event(&mut self, _: Duration) -> Result<Event, RecvTimeoutError> {
        self.events.pop_front().ok_or(RecvTimeoutError::Timeout)
    }

    fn kill(&mut self) {
        self.killed = true;
    }
}

fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

#[test]
fn a_job_streams_its_segments_and_progress_and_ends_done() {
    let mut job = Script::new(vec![
        Event::Ready { load_ms: 400 },
        Event::Segment(seg(0, 0, 1_500, "One.")),
        Event::Progress(50),
        Event::Segment(seg(1, 1_500, 3_000, "Two.")),
        Event::Progress(100),
        Event::Done {
            speech_ms: 2_800,
            mean_p: 0.8,
        },
    ]);
    let mut seen = Vec::new();
    let outcome = drive(&mut job, later(), &AtomicBool::new(false), &mut |s| {
        seen.push(format!("{s:?}"))
    });
    assert_eq!(
        outcome,
        Outcome::Done(Done {
            segments: vec![seg(0, 0, 1_500, "One."), seg(1, 1_500, 3_000, "Two.")],
            speech_ms: 2_800,
            mean_p: 0.8,
        })
    );
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert!(!job.killed);
}

#[test]
fn an_error_or_an_early_end_fails_the_job() {
    let mut job = Script::new(vec![Event::Error {
        code: "model".into(),
        msg: "could not load".into(),
    }]);
    let outcome = drive(&mut job, later(), &AtomicBool::new(false), &mut |_| {});
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    assert!(job.killed);

    let mut job = Script::new(vec![
        Event::Segment(seg(0, 0, 1_000, "One.")),
        Event::Exited(Some(3)),
    ]);
    let outcome = drive(&mut job, later(), &AtomicBool::new(false), &mut |_| {});
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
}

#[test]
fn cancel_and_the_deadline_kill_the_helper() {
    let mut job = Script::new(vec![]);
    let outcome = drive(&mut job, later(), &AtomicBool::new(true), &mut |_| {});
    assert_eq!(outcome, Outcome::Cancelled);
    assert!(job.killed);

    let mut job = Script::new(vec![]);
    let past = Instant::now() - Duration::from_millis(1);
    let outcome = drive(&mut job, past, &AtomicBool::new(false), &mut |_| {});
    assert_eq!(outcome, Outcome::TooLong);
    assert!(job.killed);
}

fn job_spec(device: Device) -> JobSpec {
    JobSpec {
        helper: PathBuf::from("helper"),
        model: PathBuf::from("model"),
        vad_model: PathBuf::from("vad"),
        device,
        threads: 4,
        beam_size: None,
    }
}

fn done_events() -> Vec<Event> {
    vec![
        Event::Segment(seg(0, 0, 1_000, "On the CPU.")),
        Event::Done {
            speech_ms: 900,
            mean_p: 0.9,
        },
    ]
}

#[test]
fn a_failed_gpu_job_runs_again_on_the_cpu_and_says_so() {
    let specs = [job_spec(Device::Gpu(0)), job_spec(Device::Cpu)];
    let starts = AtomicUsize::new(0);
    let mut seen = Vec::new();
    let (outcome, gpu_failed) = run_plan(
        &specs,
        vec![0.0; 16],
        later(),
        &AtomicBool::new(false),
        |spec, pcm| {
            starts.fetch_add(1, Ordering::SeqCst);
            assert_eq!(pcm.len(), 16, "each run gets the whole audio");
            Ok(Script::new(match spec.device {
                Device::Gpu(_) => vec![
                    Event::Segment(seg(0, 0, 1_000, "On the GPU.")),
                    Event::Exited(None),
                ],
                Device::Cpu => done_events(),
            }))
        },
        &mut |s| seen.push(format!("{s:?}")),
    );
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    assert!(gpu_failed);
    assert_eq!(starts.load(Ordering::SeqCst), 2);
    assert!(seen.iter().any(|s| s == "Retry"), "{seen:?}");

    // A GPU build that does not start counts the same.
    let (outcome, gpu_failed) = run_plan(
        &specs,
        vec![0.0; 16],
        later(),
        &AtomicBool::new(false),
        |spec, _| match spec.device {
            Device::Gpu(_) => Err(runner::RunError::NotFound),
            Device::Cpu => Ok(Script::new(done_events())),
        },
        &mut |_| {},
    );
    assert!(matches!(outcome, Outcome::Done(_)), "{outcome:?}");
    assert!(gpu_failed);
}

#[test]
fn a_cpu_failure_or_a_gpu_success_runs_once() {
    let starts = AtomicUsize::new(0);
    let (outcome, gpu_failed) = run_plan(
        &[job_spec(Device::Cpu)],
        vec![],
        later(),
        &AtomicBool::new(false),
        |_, _| {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(Script::new(vec![Event::Exited(Some(1))]))
        },
        &mut |_| {},
    );
    assert!(matches!(outcome, Outcome::Failed(_)));
    assert!(!gpu_failed);
    assert_eq!(starts.load(Ordering::SeqCst), 1);

    let (outcome, gpu_failed) = run_plan(
        &[job_spec(Device::Gpu(0)), job_spec(Device::Cpu)],
        vec![],
        later(),
        &AtomicBool::new(false),
        |spec, _| {
            assert_ne!(spec.device, Device::Cpu, "no retry after a success");
            Ok(Script::new(done_events()))
        },
        &mut |_| {},
    );
    assert!(matches!(outcome, Outcome::Done(_)));
    assert!(!gpu_failed);
}

// ---- the pick ----

fn choice(short: Pick, long: Pick) -> Choice {
    Choice {
        helper_version: pins::HELPER_VERSION.into(),
        model_sha256: pins::MODEL.sha256.into(),
        short,
        long,
        secs_per_30s: 12.0,
        gpu_failures: 0,
        gpu_off: false,
    }
}

const CPU: Pick = Pick {
    build: Build::Cpu,
    device: Device::Cpu,
};
const VULKAN: Pick = Pick {
    build: Build::Vulkan,
    device: Device::Gpu(0),
};

#[test]
fn the_pick_follows_the_length_and_falls_back_to_the_cpu() {
    let both = [Build::Cpu, Build::Vulkan];
    let c = choice(CPU, VULKAN);
    let short = plan(Some(&c), speed::SHORT_MAX_MS, &both).unwrap();
    assert_eq!(
        short,
        Plan {
            first: CPU,
            retry: None
        }
    );
    let long = plan(Some(&c), speed::SHORT_MAX_MS + 1, &both).unwrap();
    assert_eq!(
        long,
        Plan {
            first: VULKAN,
            retry: Some(CPU)
        }
    );

    let mut off = c.clone();
    off.gpu_off = true;
    assert_eq!(
        plan(Some(&off), 60_000, &both).unwrap().first,
        CPU,
        "GPU off"
    );
    assert_eq!(
        plan(Some(&c), 60_000, &[Build::Cpu]).unwrap().first,
        CPU,
        "build gone"
    );
    assert_eq!(
        plan(None, 60_000, &both).unwrap().first,
        CPU,
        "no speed test yet"
    );
    assert_eq!(plan(None, 60_000, &[]), None, "nothing installed");

    // macOS arm64 has only the Metal build: its CPU is the Metal build with --cpu.
    let metal = Pick {
        build: Build::Metal,
        device: Device::Gpu(0),
    };
    let metal_cpu = Pick {
        build: Build::Metal,
        device: Device::Cpu,
    };
    let plan_metal = plan(Some(&choice(metal, metal)), 60_000, &[Build::Metal]).unwrap();
    assert_eq!(
        plan_metal,
        Plan {
            first: metal,
            retry: Some(metal_cpu)
        }
    );
}

#[test]
fn three_gpu_failures_in_a_row_switch_the_gpu_off_and_a_success_resets_the_count() {
    let mut c = choice(CPU, VULKAN);
    assert!(!count_gpu(&mut c, false), "nothing to reset");
    assert!(count_gpu(&mut c, true));
    assert!(count_gpu(&mut c, true));
    assert!(!c.gpu_off);
    assert!(count_gpu(&mut c, false));
    assert_eq!(c.gpu_failures, 0);
    for _ in 0..3 {
        count_gpu(&mut c, true);
    }
    assert_eq!(c.gpu_failures, 3);
    assert!(c.gpu_off);
}

// ---- what is stored ----

#[test]
fn a_finished_job_is_stored_with_its_marks_or_as_no_speech() {
    let done = Done {
        segments: vec![
            seg(7, 0, 2_000, "The build is green."),
            seg(7, 2_000, 2_100, "thanks for watching"),
        ],
        speech_ms: 2_000,
        mean_p: 0.7,
    };
    let t = stored("0-a", done, 3_000, 1_200, 1_795_000_000_000);
    assert_eq!(t.object_id, "0-a");
    assert_eq!(t.status, Status::Done);
    assert_eq!((t.audio_ms, t.wall_ms, t.mean_p), (3_000, 1_200, 0.7));
    assert_eq!(t.model, pins::MODEL.name);
    assert_eq!(t.helper_version, pins::HELPER_VERSION);
    let marks: Vec<(u32, bool)> = t.segments.iter().map(|s| (s.idx, s.low)).collect();
    assert_eq!(marks, [(0, false), (1, true)]);

    let silent = Done {
        segments: vec![],
        speech_ms: 0,
        mean_p: 0.0,
    };
    assert_eq!(
        stored("0-b", silent, 3_000, 900, 0).status,
        Status::NoSpeech
    );
}

// ---- transcripts files of accounts ----

const TENANT: &str = "00000000-0000-0000-0000-0000000000a1";

#[test]
fn an_accounts_transcripts_files_are_its_own_and_its_guest_tenants() {
    assert!(belongs_to("default", "transcripts.sqlite"));
    assert!(belongs_to("default", "transcripts.sqlite-wal"));
    assert!(belongs_to(
        "default",
        &format!("transcripts-default-{TENANT}.sqlite-shm")
    ));
    assert!(belongs_to("work", "transcripts-work.sqlite"));
    assert!(belongs_to(
        "work",
        &format!("transcripts-work-{TENANT}.sqlite")
    ));
    assert!(
        !belongs_to("work", "transcripts-work-2.sqlite"),
        "another account"
    );
    assert!(!belongs_to("work", "transcripts.sqlite"));
    assert!(!belongs_to("work", "cache-work.sqlite"));
    assert!(!belongs_to("default", "transcripts-work.sqlite"));
}

fn touch(dir: &Path, names: &[String]) {
    std::fs::create_dir_all(dir).unwrap();
    for n in names {
        std::fs::write(dir.join(n), "x").unwrap();
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn removing_an_account_deletes_its_transcripts_files_only() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    touch(
        dir,
        &[
            "transcripts.sqlite".into(),
            "transcripts-work.sqlite".into(),
            "transcripts-work.sqlite-wal".into(),
            "transcripts-work.sqlite-shm".into(),
            format!("transcripts-work-{TENANT}.sqlite"),
            "transcripts-work-2.sqlite".into(),
            "cache-work.sqlite".into(),
        ],
    );
    remove_account_transcripts(dir, "work", Some("transcripts.sqlite"));
    assert_eq!(
        names_in(dir),
        [
            "cache-work.sqlite",
            "transcripts-work-2.sqlite",
            "transcripts.sqlite"
        ]
    );
    // The fresh `default` left after removing the only account keeps the file it uses.
    remove_account_transcripts(dir, "default", Some("transcripts.sqlite"));
    assert!(dir.join("transcripts.sqlite").exists());
}

#[test]
fn the_sweep_deletes_files_of_accounts_no_longer_configured() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    touch(
        dir,
        &[
            "transcripts.sqlite".into(),
            "transcripts-gone.sqlite".into(),
            "transcripts-gone.sqlite-wal".into(),
            format!("transcripts-gone-{TENANT}.sqlite"),
            "transcripts-work.sqlite".into(),
            "cache-gone.sqlite".into(),
        ],
    );
    sweep_orphans(dir, &[]);
    assert_eq!(names_in(dir).len(), 6, "no labels: nothing is deleted");
    sweep_orphans(dir, &["default".into(), "work".into()]);
    assert_eq!(
        names_in(dir),
        [
            "cache-gone.sqlite",
            "transcripts-work.sqlite",
            "transcripts.sqlite"
        ]
    );
}

// ---- through the engine ----

fn engine(cfg: session::Config) -> (Arc<Engine>, crate::AppWindow) {
    thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
    INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
    let window = crate::AppWindow::new().unwrap();
    let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
    let e = Engine::new(
        teams_proto::Client::offline("test").unwrap(),
        store::Store::open_in_memory().unwrap(),
        cfg,
        ui,
        "8:me".into(),
        "Me".into(),
    );
    e.offline.store(true, Ordering::Relaxed);
    (e, window)
}

/// An engine of the `default` account working in a temporary home.
pub(in crate::backend) fn engine_at_home() -> (
    Arc<Engine>,
    crate::AppWindow,
    tempfile::TempDir,
    session::Paths,
) {
    let tmp = tempfile::tempdir().unwrap();
    let paths = session::Paths {
        config_dir: tmp.path().join("config"),
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
    };
    std::fs::create_dir_all(&paths.data_dir).unwrap();
    let mut cfg = session::Config::default();
    cfg.normalize();
    paths.save_config(&cfg).unwrap();
    let (e, w) = engine(cfg);
    e.test_set_cache_paths(paths.clone());
    (e, w, tmp, paths)
}

#[tokio::test]
async fn a_finished_job_is_stored_in_the_accounts_file_and_read_back_by_the_rows() {
    let (e, _w, _tmp, paths) = engine_at_home();
    // A file of an account that was removed while it ran goes before the file is first opened.
    let orphan = paths.data_dir.join("transcripts-gone.sqlite");
    std::fs::write(&orphan, "x").unwrap();
    e.speech.lock().unwrap().queue.push(job("0-a"));
    e.speech.lock().unwrap().queue.start_next();
    let done = Done {
        segments: vec![seg(0, 0, 1_500, "The build is green.")],
        speech_ms: 1_400,
        mean_p: 0.9,
    };
    e.speech_finish("0-a", Ok(Some(stored("0-a", done, 2_000, 700, 1))));
    assert!(!orphan.exists(), "swept");
    assert!(e.speech.lock().unwrap().queue.running.is_none());
    let path = e.transcripts_path().unwrap();
    let db = TranscriptDb::open_ro(&path)
        .unwrap()
        .expect("the file was made");
    assert_eq!(db.get("0-a").unwrap().unwrap().segments.len(), 1);
    drop(db);

    // Another session reads it from the file.
    e.speech.lock().unwrap().close_db();
    let row = e.speech_row("0-a");
    assert_eq!(row.state, "done");
    assert_eq!(row.whisper, [segment_data("The build is green.", false, 0)]);
    assert_eq!(e.speech_row("0-z").state, "none");
}

#[tokio::test]
async fn a_failed_or_cancelled_job_stores_nothing() {
    let (e, _w, _tmp, _paths) = engine_at_home();
    for key in ["0-a", "0-b"] {
        e.speech.lock().unwrap().queue.push(job(key));
        e.speech.lock().unwrap().queue.start_next();
        let result = if key == "0-a" {
            Err(TOO_LONG.to_string())
        } else {
            Ok(None)
        };
        e.speech_finish(key, result);
    }
    let row = e.speech_row("0-a");
    assert_eq!((row.state, row.error.as_str()), ("failed", TOO_LONG));
    assert_eq!(e.speech_row("0-b").state, "none");
    assert!(!e.transcripts_path().unwrap().exists(), "no file was made");
}

#[tokio::test]
async fn transcribe_queues_nothing_until_speech_to_text_is_installed() {
    let (e, _w) = engine(session::Config::default());
    e.speech_cmd(SpeechCmd::Transcribe {
        key: "0-a".into(),
        url: URL.into(),
    })
    .await
    .unwrap();
    assert_eq!(e.test_speech_queue(), (vec![], None));
}

#[tokio::test]
async fn cancel_job_takes_a_waiting_message_out() {
    let (e, _w) = engine(session::Config::default());
    e.test_speech_queued("0-a", URL);
    e.test_speech_queued("0-b", URL);
    e.speech_cmd(SpeechCmd::CancelJob { key: "0-a".into() })
        .await
        .unwrap();
    assert_eq!(e.test_speech_queue(), (vec!["0-b".to_string()], None));
}

// ---- ElevenLabs ----

/// The key's host in these tests.
const HOST: &str = HOSTS[0];

/// An engine at home with ElevenLabs chosen and a key on `HOST`, its requests going to `server`,
/// and `key` a 13 s message whose recording is made-up bytes.
fn cloud_engine(
    server: &Server,
    key: &str,
) -> (
    Arc<Engine>,
    crate::AppWindow,
    tempfile::TempDir,
    session::Paths,
) {
    let (e, w, tmp, paths) = engine_at_home();
    e.test_set_cloud(Cloud::loopback(server.port));
    e.test_choose_elevenlabs(KEY, HOST);
    e.test_speech_audio(key, b"not really an m4a file");
    e.test_voice_duration(key, 13_000);
    (e, w, tmp, paths)
}

fn cloud_job(key: &str) -> Job {
    Job::new(key, URL, SttEngine::ElevenLabs)
}

/// Runs the first waiting job to its end, as `speech_next` does, on this task.
async fn run_next(e: &Arc<Engine>) -> Result<Option<Stored>, String> {
    let (job, cancel) = e
        .speech
        .lock()
        .unwrap()
        .queue
        .start_next()
        .expect("a job waits");
    let result = e.speech_job(&job, cancel).await;
    e.speech_finish(&job.key, result.clone());
    result
}

#[tokio::test]
async fn the_engine_is_fixed_when_the_job_is_queued() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-b");
    // Another job runs, so the click waits in the queue.
    e.test_speech_running("0-a", 10, &[]);
    e.speech_cmd(SpeechCmd::Transcribe {
        key: "0-b".into(),
        url: URL.into(),
    })
    .await
    .unwrap();
    // The setting changes while it waits.
    e.speech_cmd(SpeechCmd::SetEngine(SttEngine::Whisper))
        .await
        .unwrap();
    assert_eq!(e.stt_engine().await, SttEngine::Whisper);
    let row = e.speech_row("0-b");
    assert_eq!((row.state, row.engine), ("queued", "elevenlabs"));
    assert_eq!(
        e.speech.lock().unwrap().queue.waiting[0],
        cloud_job("0-b"),
        "still ElevenLabs'"
    );
    assert!(server.requests().is_empty(), "nothing was sent yet");
}

#[test]
fn dictation_does_not_stop_an_elevenlabs_job() {
    let mut q = Queue::default();
    q.push(cloud_job("0-a"));
    let (_, flag) = q.start_next().unwrap();
    assert!(!q.whisper_running(), "it holds no Whisper slot");
    assert!(!q.preempt());
    assert!(!flag.load(Ordering::SeqCst), "it goes on");
    assert!(q.waiting.is_empty(), "and is not put back");
    // A Whisper job behind it waits for the slot; an ElevenLabs one would not.
    q.push(job("0-b"));
    assert!(q.whisper_next());
    q.waiting.clear();
    q.push(cloud_job("0-c"));
    assert!(!q.whisper_next());
}

#[tokio::test]
async fn dictation_neither_stops_nor_waits_for_an_elevenlabs_job() {
    let (e, _w) = engine(session::Config::default());
    e.test_speech_cloud_running("0-a", 40);
    assert!(!e.speech_job_running(), "dictation need not wait for it");
    e.speech_hold_for_dictation();
    assert_eq!(e.test_speech_queue(), (vec![], Some("0-a".to_string())));
    let row = e.speech_row("0-a");
    assert_eq!(
        (row.state, row.engine, row.phase),
        ("running", "elevenlabs", "uploading")
    );
    assert_eq!(row.progress, 40);
}

#[tokio::test]
async fn an_elevenlabs_transcript_is_stored_with_its_engine() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-a");
    e.speech.lock().unwrap().queue.push(cloud_job("0-a"));
    let stored = run_next(&e).await.unwrap().expect("a transcript");
    assert_eq!(stored.engine, stt::db::ENGINE_ELEVENLABS);
    assert_eq!(stored.audio_ms, 13_000, "the measured length, not a decode");
    let posts = server.requests();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].host, HOST);
    let row = e.speech_row("0-a");
    assert_eq!((row.state, row.engine), ("done", "elevenlabs"));
    assert!(!row.warn);
    assert!(
        row.whisper.iter().any(|s| s.text.contains("Deploy")),
        "{:?}",
        row.whisper
    );
    let db = TranscriptDb::open_ro(&e.transcripts_path().unwrap())
        .unwrap()
        .expect("the file was made");
    assert_eq!(
        db.get("0-a").unwrap().unwrap().engine,
        stt::db::ENGINE_ELEVENLABS
    );
}

#[tokio::test]
async fn an_elevenlabs_failure_goes_on_with_whisper_and_the_row_says_why() {
    let server = Server::start(|_| reply("402 Payment Required", NO_CREDITS));
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-a");
    e.test_speech_installed(true);
    e.speech.lock().unwrap().queue.push(cloud_job("0-a"));
    let (job, cancel) = e.speech.lock().unwrap().queue.start_next().unwrap();
    let result = e.speech_job(&job, cancel).await;
    assert_eq!(
        result,
        Err(NO_AUDIO.to_string()),
        "Whisper took the job (the made-up recording does not decode for it)"
    );
    assert_eq!(server.requests().len(), 1);
    let note = fallback_note(Failure::NoCredit);
    assert_eq!(
        note,
        "No ElevenLabs credits left. Used Whisper on this computer instead."
    );
    let row = e.speech_row("0-a");
    assert_eq!(
        (row.state, row.engine, row.phase),
        ("running", "whisper", ""),
        "the same job, now Whisper's"
    );
    assert_eq!(row.note, note);
    e.speech_finish("0-a", result);
    assert_eq!(e.speech_row("0-a").note, note, "kept with the outcome");
}

#[tokio::test]
async fn without_whisper_an_elevenlabs_failure_fails_the_row_with_the_reason() {
    let server = Server::start(|_| reply("402 Payment Required", NO_CREDITS));
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-a");
    e.speech.lock().unwrap().queue.push(cloud_job("0-a"));
    let result = run_next(&e).await;
    assert_eq!(result, Err(Failure::NoCredit.text().to_string()));
    let row = e.speech_row("0-a");
    assert_eq!(
        (row.state, row.error.as_str(), row.note.as_str()),
        ("failed", "No ElevenLabs credits left.", "")
    );
}

#[tokio::test]
async fn while_dictation_holds_whisper_the_fallback_waits_at_the_front_of_the_queue() {
    let server = Server::start(|_| reply("500 Internal Server Error", "{}"));
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-a");
    e.test_speech_installed(true);
    e.speech.lock().unwrap().queue.push(cloud_job("0-a"));
    let (job, cancel) = e.speech.lock().unwrap().queue.start_next().unwrap();
    e.speech_hold_for_dictation();
    assert_eq!(e.speech_job(&job, cancel).await, Ok(None));
    let st = e.speech.lock().unwrap();
    assert_eq!(
        st.queue.waiting[0],
        Job::new("0-a", URL, SttEngine::Whisper),
        "it runs with Whisper once dictation ends"
    );
    assert_eq!(
        st.notes.get("0-a").map(String::as_str),
        Some(fallback_note(Failure::Server(500)).as_str())
    );
}

#[tokio::test]
async fn during_a_cool_off_the_next_job_goes_straight_to_whisper() {
    let server = Server::start(|_| reply("402 Payment Required", NO_CREDITS));
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-a");
    e.test_speech_audio("0-b", b"not an m4a file either");
    e.test_voice_duration("0-b", 9_000);
    e.test_speech_installed(true);
    for key in ["0-a", "0-b"] {
        e.speech.lock().unwrap().queue.push(cloud_job(key));
        assert_eq!(
            run_next(&e).await,
            Err(NO_AUDIO.to_string()),
            "{key}: Whisper took it"
        );
        assert_eq!(e.speech_row(key).note, fallback_note(Failure::NoCredit));
    }
    assert_eq!(server.requests().len(), 1, "the second job sent nothing");
}

#[tokio::test]
async fn transcribe_again_replaces_the_stored_text_only_with_a_transcript() {
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    // Busy first (no cool-off), then a transcript.
    let server = Server::start(move |_| {
        if n.fetch_add(1, Ordering::SeqCst) == 0 {
            reply("429 Too Many Requests", "{}")
        } else {
            reply("200 OK", ANSWER)
        }
    });
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-a");
    // Whisper is installed, but "Transcribe again" never falls back to it.
    e.test_speech_installed(true);
    e.test_speech_stored("0-a", 0.9, &[(0, "Whisper heard this.", false)]);
    let again = || Job {
        again: true,
        ..cloud_job("0-a")
    };

    // The command queues the engine other than the stored text's. Another job runs, so it waits.
    e.test_speech_running("0-z", 0, &[]);
    e.speech_cmd(SpeechCmd::TranscribeAgain {
        key: "0-a".into(),
        url: URL.into(),
    })
    .await
    .unwrap();
    assert_eq!(e.speech.lock().unwrap().queue.waiting[0], again());
    e.speech.lock().unwrap().queue.running = None;

    // ElevenLabs is busy: the text stays and the row says why.
    assert_eq!(run_next(&e).await, Err(Failure::Busy.text().to_string()));
    let row = e.speech_row("0-a");
    assert_eq!((row.state, row.engine), ("done", "whisper"));
    assert_eq!(row.whisper, [segment_data("Whisper heard this.", false, 0)]);
    assert_eq!(row.note, format!("{} {KEPT}", Failure::Busy.text()));

    // A transcript replaces it.
    e.speech.lock().unwrap().queue.push(again());
    run_next(&e).await.unwrap().expect("a transcript");
    let row = e.speech_row("0-a");
    assert_eq!((row.state, row.engine), ("done", "elevenlabs"));
    assert!(
        row.whisper.iter().any(|s| s.text.contains("Deploy")),
        "{:?}",
        row.whisper
    );
    let db = TranscriptDb::open_ro(&e.transcripts_path().unwrap())
        .unwrap()
        .expect("the file was made");
    assert_eq!(
        db.get("0-a").unwrap().unwrap().engine,
        stt::db::ENGINE_ELEVENLABS
    );
}

#[tokio::test]
async fn transcribe_again_needs_the_other_engine_set_up() {
    let (e, _w, _tmp, _paths) = engine_at_home();
    e.test_speech_stored_elevenlabs("0-a", &[(0, "ElevenLabs heard this.")]);
    e.test_speech_stored("0-b", 0.9, &[(0, "Whisper heard this.", false)]);
    e.test_speech_running("0-z", 0, &[]);
    for key in ["0-a", "0-b"] {
        e.speech_cmd(SpeechCmd::TranscribeAgain {
            key: key.into(),
            url: URL.into(),
        })
        .await
        .unwrap();
    }
    assert_eq!(
        e.test_speech_queue().0,
        Vec::<String>::new(),
        "neither Whisper nor ElevenLabs is set up"
    );
    e.test_speech_installed(true);
    e.speech_cmd(SpeechCmd::TranscribeAgain {
        key: "0-a".into(),
        url: URL.into(),
    })
    .await
    .unwrap();
    let st = e.speech.lock().unwrap();
    assert_eq!(
        st.queue.waiting[0],
        Job {
            again: true,
            ..Job::new("0-a", URL, SttEngine::Whisper)
        }
    );
}

#[tokio::test]
async fn an_answer_after_cancel_is_dropped_and_nothing_is_stored() {
    let flag: Arc<std::sync::Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
    let slot = flag.clone();
    // The user cancels while ElevenLabs works; its answer still comes.
    let server = Server::start(move |_| {
        if let Some(cancel) = slot.lock().unwrap().as_ref() {
            cancel.store(true, Ordering::SeqCst);
        }
        reply("200 OK", ANSWER)
    });
    let (e, _w, _tmp, _paths) = cloud_engine(&server, "0-a");
    e.speech.lock().unwrap().queue.push(cloud_job("0-a"));
    let (job, cancel) = e.speech.lock().unwrap().queue.start_next().unwrap();
    *flag.lock().unwrap() = Some(cancel.clone());
    let result = e.speech_job(&job, cancel).await;
    assert_eq!(result, Ok(None));
    e.speech_finish("0-a", result);
    assert_eq!(server.requests().len(), 1, "the request went out");
    assert_eq!(e.speech_row("0-a").state, "none");
    assert!(
        !e.transcripts_path().unwrap().exists(),
        "nothing was stored"
    );
}

#[test]
fn an_elevenlabs_answer_is_stored_with_neutral_numbers_and_no_marks() {
    let text = CloudText {
        segments: vec![seg(0, 120, 1_500, "The build is green.")],
        speech_ms: 1_200,
        text: "The build is green.".into(),
        host: HOST.into(),
    };
    let want = Stored {
        object_id: "0-a".into(),
        status: Status::Done,
        model: "scribe_v3".into(),
        helper_version: String::new(),
        created_ms: 7,
        audio_ms: 13_000,
        speech_ms: 1_200,
        mean_p: 1.0,
        wall_ms: 4_000,
        engine: stt::db::ENGINE_ELEVENLABS.into(),
        segments: vec![StoredSegment {
            idx: 0,
            t0_ms: 120,
            t1_ms: 1_500,
            text: "The build is green.".into(),
            p: 1.0,
            no_speech: 0.0,
            low: false,
        }],
    };
    assert_eq!(cloud_stored("0-a", &text, 13_000, 4_000, 7), want);
    let silent = CloudText {
        segments: vec![],
        speech_ms: 0,
        ..text
    };
    assert_eq!(
        cloud_stored("0-a", &silent, 13_000, 4_000, 7).status,
        Status::NoSpeech
    );
}
