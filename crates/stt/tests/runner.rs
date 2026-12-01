//! The runner against `stt-fake-helper`, which prints recorded protocol lines (no model, no real
//! helper). It is a Rust program, so the same tests run on Windows.

use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use stt::pins::HELPER_VERSION;
use stt::runner::{Device, Event, Job, JobSpec, RunError, Runner, list_devices, version};

const FAKE: &str = env!("CARGO_BIN_EXE_stt-fake-helper");
const WAIT: Duration = Duration::from_secs(20);

/// The fake reads its scenario from the model path and the heartbeat file from the VAD path.
fn spec(scenario: &str, vad: impl Into<PathBuf>) -> JobSpec {
    JobSpec {
        helper: FAKE.into(),
        model: scenario.into(),
        vad_model: vad.into(),
        device: Device::Cpu,
        threads: 2,
        beam_size: None,
    }
}

/// Every event up to and including `Exited`, each with the time it arrived.
fn collect(job: &Job) -> Vec<(Instant, Event)> {
    let mut out = Vec::new();
    loop {
        match job.recv_timeout(WAIT) {
            Ok(e) => {
                let last = matches!(e, Event::Exited(_));
                out.push((Instant::now(), e));
                if last {
                    return out;
                }
            }
            Err(RecvTimeoutError::Timeout) => panic!("no event for {WAIT:?}: {out:?}"),
            Err(RecvTimeoutError::Disconnected) => panic!("the stream ended without Exited"),
        }
    }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn events_arrive_in_order_and_before_the_process_exits() {
    let job = Runner::start(&spec("stream", ""), vec![0.0; 16_000]).unwrap();
    let got = collect(&job);
    let events: Vec<&Event> = got.iter().map(|(_, e)| e).collect();
    assert_eq!(events.len(), 7, "{events:?}");

    assert_eq!(*events[0], Event::Ready { load_ms: 5 });
    let Event::Segment(first) = events[1] else {
        panic!("{:?}", events[1]);
    };
    assert_eq!((first.i, first.t0_ms, first.t1_ms), (0, 0, 4200));
    assert_eq!(first.text, "hello there");
    assert!(near(first.p, 0.81) && near(first.no_speech, 0.02));
    assert_eq!(*events[2], Event::Progress(40));
    // The `future` line is skipped; the Arabic segment came in two writes that split a character.
    let Event::Segment(second) = events[3] else {
        panic!("{:?}", events[3]);
    };
    assert_eq!((second.i, second.t0_ms, second.t1_ms), (1, 4200, 9000));
    assert_eq!(second.text, "أهلا يا عمر");
    assert_eq!(*events[4], Event::Progress(100));
    let Event::Done { speech_ms, mean_p } = events[5] else {
        panic!("{:?}", events[5]);
    };
    // One second of PCM reached the helper.
    assert_eq!(*speech_ms, 1_000);
    assert!(near(*mean_p, 0.74));
    assert_eq!(*events[6], Event::Exited(Some(0)));

    // The helper waits 400 ms between its last segment and `done`: the segment was delivered
    // while the process was still running, not after it ended.
    let progress_at = got[4].0;
    let exited_at = got[6].0;
    assert!(
        exited_at - progress_at >= Duration::from_millis(100),
        "the text arrived only {:?} before the exit",
        exited_at - progress_at
    );
}

#[test]
fn a_long_recording_reaches_the_helper_whole() {
    // 6.4 MB, far more than a pipe holds: the writer thread must not block `start`.
    let job = Runner::start(&spec("stream", ""), vec![0.25; 1_600_000]).unwrap();
    let got = collect(&job);
    let done = got.iter().find_map(|(_, e)| match e {
        Event::Done { speech_ms, .. } => Some(*speech_ms),
        _ => None,
    });
    assert_eq!(done, Some(100_000));
}

#[test]
fn no_speech_is_a_done_with_zero_speech() {
    let job = Runner::start(&spec("no-speech", ""), vec![0.0; 800]).unwrap();
    let events: Vec<Event> = collect(&job).into_iter().map(|(_, e)| e).collect();
    assert_eq!(
        events,
        [
            Event::Ready { load_ms: 5 },
            Event::Done {
                speech_ms: 0,
                mean_p: 0.0
            },
            Event::Exited(Some(0)),
        ]
    );
}

#[test]
fn an_error_line_and_a_bad_exit_become_error_then_exited() {
    let job = Runner::start(&spec("error", ""), vec![0.0; 800]).unwrap();
    let events: Vec<Event> = collect(&job).into_iter().map(|(_, e)| e).collect();
    assert_eq!(
        events,
        [
            Event::Ready { load_ms: 5 },
            Event::Error {
                code: "decode".into(),
                msg: "the audio could not be read".into()
            },
            Event::Exited(Some(2)),
        ]
    );
}

#[test]
fn after_exited_the_channel_is_closed() {
    let job = Runner::start(&spec("no-speech", ""), vec![0.0; 800]).unwrap();
    collect(&job);
    assert_eq!(
        job.recv_timeout(Duration::from_secs(5)),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn cancel_ends_a_run_that_would_never_end() {
    let mut job = Runner::start(&spec("hang", ""), vec![0.0; 800]).unwrap();
    assert!(matches!(
        job.recv_timeout(WAIT),
        Ok(Event::Ready { load_ms: 5 })
    ));
    job.cancel();
    let rest = collect(&job);
    let (_, last) = rest.last().unwrap();
    assert!(
        matches!(last, Event::Exited(code) if *code != Some(0)),
        "{last:?}"
    );
}

fn size(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

#[test]
fn dropping_a_job_kills_the_child() {
    let dir = tempfile::tempdir().unwrap();
    let beat = dir.path().join("heartbeat");
    let job = Runner::start(&spec("hang", &beat), vec![0.0; 800]).unwrap();
    let start = Instant::now();
    while size(&beat) < 3 {
        assert!(start.elapsed() < WAIT, "the helper never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(job);
    // The helper writes every 20 ms: if it were alive the file would keep growing.
    std::thread::sleep(Duration::from_millis(300));
    let after_kill = size(&beat);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(size(&beat), after_kill, "the helper is still running");
}

#[test]
fn a_missing_helper_is_not_found() {
    let mut s = spec("stream", "");
    s.helper = "/no/such/ironteams-whisper".into();
    assert!(matches!(
        Runner::start(&s, Vec::new()),
        Err(RunError::NotFound)
    ));
    assert!(matches!(
        version(Path::new("/no/such/ironteams-whisper")),
        Err(RunError::NotFound)
    ));
}

#[test]
fn version_is_what_the_helper_prints() {
    assert_eq!(
        version(Path::new(FAKE)).unwrap(),
        format!("ironteams-whisper {HELPER_VERSION}")
    );
}

#[test]
fn list_devices_reads_the_device_lines() {
    let gpus = list_devices(Path::new(FAKE)).unwrap();
    assert_eq!(gpus.len(), 2);
    assert_eq!((gpus[0].index, gpus[0].name.as_str()), (1, "Fake GPU"));
    assert!(!gpus[0].integrated);
    assert_eq!(gpus[0].mem_mb, 4096);
    assert!(gpus[1].integrated);
}

#[test]
fn a_spare_is_ready_before_its_audio_and_runs_it_once_fed() {
    let (job, feed) = Runner::start_spare(&spec("stream", "")).unwrap();
    // The model loads before any audio exists...
    assert_eq!(job.recv_timeout(WAIT), Ok(Event::Ready { load_ms: 5 }));
    // ... and the helper then waits on stdin.
    assert_eq!(
        job.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout)
    );
    feed.send(vec![0.0; 32_000]);
    let got = collect(&job);
    let speech = got.iter().find_map(|(_, e)| match e {
        Event::Done { speech_ms, .. } => Some(*speech_ms),
        _ => None,
    });
    assert_eq!(speech, Some(2_000), "the two seconds fed reached it whole");
    assert_eq!(got.last().map(|(_, e)| e), Some(&Event::Exited(Some(0))));
}

#[test]
fn a_spare_dropped_before_its_audio_is_killed() {
    let dir = tempfile::tempdir().unwrap();
    let beat = dir.path().join("heartbeat");
    let (job, _feed) = Runner::start_spare(&spec("hang", &beat)).unwrap();
    let start = Instant::now();
    while size(&beat) < 3 {
        assert!(start.elapsed() < WAIT, "the helper never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(job);
    std::thread::sleep(Duration::from_millis(300));
    let after_kill = size(&beat);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(size(&beat), after_kill, "the spare is still running");
}
