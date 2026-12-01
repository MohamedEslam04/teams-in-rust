//! The cut policy on synthetic audio, the join, the filter, and a session driven by scripted
//! helper processes (no process is started; tests/dictation.rs runs the fake helper).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::runner::{Device, Event, JobSpec, RunError, Segment};

const RATE: u32 = 16_000;

fn ms(n: u32) -> usize {
    (RATE as usize) * n as usize / 1000
}

/// Speech stand-in: a 220 Hz tone at 0.3.
fn speech(len_ms: u32) -> Vec<f32> {
    (0..ms(len_ms))
        .map(|n| 0.3 * (std::f32::consts::TAU * 220.0 * n as f32 / RATE as f32).sin())
        .collect()
}

/// Room noise: small, steady, deterministic.
fn quiet(len_ms: u32) -> Vec<f32> {
    let mut x: u32 = 12_345;
    (0..ms(len_ms))
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((x >> 16) as f32 / 32_768.0 - 1.0) * 0.002
        })
        .collect()
}

fn cat(pieces: &[Vec<f32>]) -> Vec<f32> {
    pieces.concat()
}

/// Feeds `audio` in 100 ms pieces, as the recorder's drain gives it; the parts' lengths in ms.
fn cut_all(audio: &[f32], flush: bool) -> Vec<u32> {
    let mut c = Cutter::new(RATE);
    let mut parts = Vec::new();
    for piece in audio.chunks(ms(100)) {
        parts.extend(c.push(piece));
    }
    if flush {
        parts.extend(c.flush());
    }
    parts
        .iter()
        .map(|p| (p.len() * 1000 / RATE as usize) as u32)
        .collect()
}

#[test]
fn silence_alone_makes_no_part() {
    assert!(cut_all(&quiet(20_000), true).is_empty());
    assert!(cut_all(&vec![0.0; ms(3_000)], true).is_empty());
}

#[test]
fn a_pause_closes_a_part_once_it_is_long_enough() {
    // 4 s of speech, a 1 s pause, 2 s of speech, then stop.
    let audio = cat(&[speech(4_000), quiet(1_000), speech(2_000)]);
    let parts = cut_all(&audio, true);
    assert_eq!(parts.len(), 2, "{parts:?}");
    // The cut is in the middle of the pause: the speech and half the pause hold so far.
    assert!(
        (4_000..=4_600).contains(&parts[0]),
        "first part {} ms",
        parts[0]
    );
    // The rest of the pause before the second part is cut down to the pre-roll.
    assert!(
        (2_000..=2_400).contains(&parts[1]),
        "second part {} ms",
        parts[1]
    );
}

#[test]
fn a_pause_in_a_short_part_does_not_close_it() {
    // 1 s of speech and a pause: shorter than the shortest part, so it stays open.
    let audio = cat(&[speech(1_000), quiet(1_000), speech(1_000)]);
    assert!(cut_all(&audio, false).is_empty());
    let parts = cut_all(&audio, true);
    assert_eq!(parts.len(), 1, "{parts:?}");
    assert!(parts[0] >= 3_000, "{parts:?}");
}

#[test]
fn speech_without_a_pause_is_cut_at_its_quietest_moment_by_the_longest_part() {
    // 7.3 s of speech, a 250 ms dip (shorter than a pause), then speech again: the part reaches
    // its longest, and the cut falls in the dip.
    let audio = cat(&[speech(7_300), quiet(250), speech(4_000)]);
    let parts = cut_all(&audio, true);
    assert!(parts.len() >= 2, "{parts:?}");
    assert!(
        (7_300..=7_600).contains(&parts[0]),
        "cut in the dip: {parts:?}"
    );
    assert!(parts.iter().all(|p| *p <= MAX_PART_MS), "{parts:?}");
}

#[test]
fn no_speech_is_lost_between_parts() {
    let audio = cat(&[
        speech(4_000),
        quiet(800),
        speech(5_000),
        quiet(700),
        speech(3_600),
    ]);
    let mut c = Cutter::new(RATE);
    let mut parts = Vec::new();
    for piece in audio.chunks(777) {
        parts.extend(c.push(piece));
    }
    parts.extend(c.flush());
    // Each part is a stretch of the audio, in order, and only quiet is left out between them
    // (the silence of a pause beyond the pre-roll).
    let mut at = 0;
    for p in &parts {
        let off = (at..=audio.len() - p.len())
            .find(|&o| audio[o..o + p.len()] == p[..])
            .expect("a part is a stretch of the audio");
        assert!(
            audio[at..off].iter().all(|s| s.abs() < 0.05),
            "only quiet is left out before {off}"
        );
        at = off + p.len();
    }
    assert!(audio[at..].iter().all(|s| s.abs() < 0.05));
    assert_eq!(
        parts.len(),
        3,
        "{:?}",
        parts.iter().map(Vec::len).collect::<Vec<_>>()
    );
}

#[test]
fn a_steady_noise_becomes_the_floor_so_a_pause_is_still_heard() {
    // A fan at 0.02 (above the fixed floor) under the speech and in the pause.
    let fan = |len_ms: u32| -> Vec<f32> {
        (0..ms(len_ms))
            .map(|n| 0.02 * (std::f32::consts::TAU * 50.0 * n as f32 / RATE as f32).sin())
            .collect()
    };
    let lead = fan(5_000);
    let talk: Vec<f32> = speech(4_000)
        .iter()
        .zip(fan(4_000))
        .map(|(a, b)| a + b)
        .collect();
    let audio = cat(&[lead, talk.clone(), fan(1_000), talk]);
    let parts = cut_all(&audio, true);
    assert_eq!(parts.len(), 2, "{parts:?}");
}

#[test]
fn flush_gives_the_open_part_only_when_it_holds_speech() {
    let mut c = Cutter::new(RATE);
    assert!(c.push(&quiet(500)).is_empty());
    assert_eq!(c.flush(), None);
    assert!(c.push(&speech(800)).is_empty());
    let part = c.flush().expect("speech is flushed");
    assert!(part.len() >= ms(800));
    assert_eq!(c.flush(), None, "the cutter is empty again");
}

#[test]
fn join_trims_and_spaces_the_parts() {
    assert_eq!(
        join([" hello there", "", "  ", "أهلا  يا\nعمر "]),
        "hello there أهلا يا عمر"
    );
    assert_eq!(join(Vec::<&str>::new()), "");
}

fn seg(text: &str, t0_ms: i64, t1_ms: i64) -> Segment {
    Segment {
        i: 0,
        t0_ms,
        t1_ms,
        text: text.to_owned(),
        p: 0.9,
        no_speech: 0.0,
    }
}

#[test]
fn the_filter_drops_only_whole_phrases_and_marks_the_rest() {
    assert_eq!(keep(&seg(" Thanks for watching!", 0, 2_000)), Keep::Drop);
    assert_eq!(keep(&seg(" ... ", 0, 2_000)), Keep::Drop);
    assert_eq!(
        keep(&seg("ok so thanks for watching the demo", 0, 4_000)),
        Keep::Low,
        "a sentence that contains a phrase is kept, marked"
    );
    assert_eq!(keep(&seg("a b c a b c a b c", 0, 9_000)), Keep::Low);
    assert_eq!(
        keep(&seg(" هنتقابل بكرة في الـ meeting", 0, 3_000)),
        Keep::Sure
    );
}

// ---- the session, with scripted helpers ----

/// What a scripted helper does once it has its audio.
#[derive(Clone)]
enum Script {
    /// Segments, then `done` with speech.
    Says(Vec<&'static str>),
    /// `done` with no speech.
    Silent,
    /// An error line.
    Fails,
    /// Ends before its audio.
    DiesEarly,
}

/// The helpers alive now and the most ever alive at once, and what each was fed.
#[derive(Default)]
struct World {
    alive: AtomicUsize,
    most: AtomicUsize,
    spawned: Mutex<Vec<Device>>,
    fed: Mutex<Vec<usize>>,
}

struct Fake {
    world: Arc<World>,
    script: Script,
    events: VecDeque<Event>,
    fed: bool,
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.world.alive.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Process for Fake {
    fn feed(&mut self, pcm16k: Vec<f32>) {
        assert!(!self.fed, "fed twice");
        self.fed = true;
        self.world.fed.lock().unwrap().push(pcm16k.len());
        match &self.script {
            Script::Says(texts) => {
                for (i, t) in texts.iter().enumerate() {
                    self.events.push_back(Event::Segment(Segment {
                        i: i as u32,
                        t0_ms: i as i64 * 2_000,
                        t1_ms: i as i64 * 2_000 + 2_000,
                        text: (*t).to_owned(),
                        p: 0.9,
                        no_speech: 0.0,
                    }));
                }
                self.events.push_back(Event::Done {
                    speech_ms: 2_000,
                    mean_p: 0.9,
                });
            }
            Script::Silent => self.events.push_back(Event::Done {
                speech_ms: 0,
                mean_p: 0.0,
            }),
            Script::Fails => self.events.push_back(Event::Error {
                code: "gpu".into(),
                msg: "out of memory".into(),
            }),
            Script::DiesEarly => {}
        }
        self.events.push_back(Event::Exited(Some(0)));
    }

    fn next_event(&mut self, _wait: Duration) -> Result<Event, RecvTimeoutError> {
        self.events.pop_front().ok_or(RecvTimeoutError::Timeout)
    }
}

/// A session whose n-th helper follows the n-th script; a `None` script refuses to start. The
/// pick is a GPU, the second spec the CPU.
fn session(scripts: Vec<Option<Script>>) -> (Session, Arc<World>) {
    let world = Arc::new(World::default());
    let w = world.clone();
    let mut scripts: VecDeque<Option<Script>> = scripts.into();
    let spawn: Spawn = Box::new(
        move |spec: &JobSpec| -> Result<Box<dyn Process>, RunError> {
            w.spawned.lock().unwrap().push(spec.device);
            let script = scripts.pop_front().flatten().ok_or(RunError::NotFound)?;
            let now = w.alive.fetch_add(1, Ordering::SeqCst) + 1;
            w.most.fetch_max(now, Ordering::SeqCst);
            let mut events = VecDeque::new();
            match script {
                Script::DiesEarly => events.push_back(Event::Exited(Some(3))),
                _ => events.push_back(Event::Ready { load_ms: 700 }),
            }
            Ok(Box::new(Fake {
                world: w.clone(),
                script,
                events,
                fed: false,
            }))
        },
    );
    let spec = |device| JobSpec {
        helper: "helper".into(),
        model: "model".into(),
        vad_model: "vad".into(),
        device,
        threads: 2,
        beam_size: None,
    };
    let s = Session::new(vec![spec(Device::Gpu(1)), spec(Device::Cpu)], 0.5, spawn);
    (s, world)
}

/// Ticks until the session finishes (at most 200 ticks).
fn run_out(s: &mut Session) {
    for _ in 0..200 {
        if s.finished() {
            return;
        }
        s.tick(Duration::ZERO);
    }
    panic!("the session did not finish: {} parts left", s.left());
}

#[test]
fn a_spare_loads_before_any_audio_and_parts_run_in_order_one_helper_at_a_time() {
    let (mut s, world) = session(vec![
        Some(Script::Says(vec![" مرحبا يا", " فريق"])),
        Some(Script::Says(vec![" the deploy is today"])),
        Some(Script::Says(vec![" تمام"])),
        Some(Script::Says(vec![])),
    ]);
    // The key press: a helper starts and loads before the first part exists.
    s.tick(Duration::ZERO);
    s.tick(Duration::ZERO);
    assert_eq!(world.alive.load(Ordering::SeqCst), 1);
    assert_eq!(s.stats().load_ms, Some(700));
    assert!(world.fed.lock().unwrap().is_empty());

    s.part(vec![0.1; 64_000]);
    s.part(vec![0.1; 32_000]);
    s.part(vec![0.1; 16_000]);
    assert_eq!(s.left(), 3);
    s.stop();
    run_out(&mut s);
    assert_eq!(s.text(), "مرحبا يا فريق the deploy is today تمام");
    assert_eq!(*world.fed.lock().unwrap(), [64_000, 32_000, 16_000]);
    assert_eq!(world.most.load(Ordering::SeqCst), 1, "one model at a time");
    assert_eq!(
        world.alive.load(Ordering::SeqCst),
        0,
        "no spare is left over"
    );
    assert_eq!(s.skipped(), 0);
    assert!(!s.uncertain());
    let st = s.stats();
    assert_eq!(
        st.parts.iter().map(|(a, _)| *a).collect::<Vec<_>>(),
        [4_000, 2_000, 1_000]
    );
    assert!(st.stop_to_done_ms.is_some());
}

#[test]
fn a_silent_part_and_an_invented_line_are_skipped_and_a_marked_one_is_kept() {
    let (mut s, _) = session(vec![
        Some(Script::Silent),
        Some(Script::Says(vec![" Thanks for watching!"])),
        Some(Script::Says(vec![" a b c a b c a b c"])),
        Some(Script::Says(vec![" done"])),
    ]);
    for _ in 0..4 {
        s.part(vec![0.1; 16_000]);
    }
    s.stop();
    run_out(&mut s);
    assert_eq!(s.text(), "a b c a b c a b c done");
    assert_eq!(s.skipped(), 2);
    assert!(s.uncertain());
}

#[test]
fn a_gpu_failure_runs_the_part_again_on_the_cpu() {
    let (mut s, world) = session(vec![
        Some(Script::Fails),
        Some(Script::Says(vec![" first"])),
        Some(Script::Says(vec![" second"])),
    ]);
    s.part(vec![0.1; 16_000]);
    s.part(vec![0.1; 8_000]);
    s.stop();
    run_out(&mut s);
    assert_eq!(s.text(), "first second");
    assert_eq!(
        *world.spawned.lock().unwrap(),
        [Device::Gpu(1), Device::Cpu, Device::Cpu]
    );
    assert_eq!(*world.fed.lock().unwrap(), [16_000, 16_000, 8_000]);
    assert_eq!(s.skipped(), 0);
}

#[test]
fn a_failure_on_the_cpu_skips_the_part_and_the_session_goes_on() {
    let (mut s, _) = session(vec![
        Some(Script::Fails),
        Some(Script::Fails),
        Some(Script::Says(vec![" after"])),
    ]);
    s.part(vec![0.1; 16_000]);
    s.part(vec![0.1; 16_000]);
    s.stop();
    run_out(&mut s);
    assert_eq!(s.text(), "after");
    assert_eq!(s.skipped(), 1);
    assert_eq!(s.failed(), None);
}

#[test]
fn a_helper_that_cannot_start_anywhere_fails_the_session() {
    let (mut s, world) = session(vec![None, None]);
    s.part(vec![0.1; 16_000]);
    s.stop();
    run_out(&mut s);
    assert!(s.failed().is_some());
    assert_eq!(s.text(), "");
    assert_eq!(world.spawned.lock().unwrap().len(), 2);
}

#[test]
fn a_spare_that_dies_before_its_audio_moves_to_the_cpu() {
    let (mut s, world) = session(vec![
        Some(Script::DiesEarly),
        Some(Script::Says(vec![" ok"])),
    ]);
    s.tick(Duration::ZERO);
    s.tick(Duration::ZERO);
    s.part(vec![0.1; 16_000]);
    s.stop();
    run_out(&mut s);
    assert_eq!(s.text(), "ok");
    assert_eq!(
        *world.spawned.lock().unwrap(),
        [Device::Gpu(1), Device::Cpu]
    );
}

#[test]
fn stopping_with_nothing_said_finishes_at_once_and_kills_the_spare() {
    let (mut s, world) = session(vec![Some(Script::Says(vec![]))]);
    s.tick(Duration::ZERO);
    assert_eq!(world.alive.load(Ordering::SeqCst), 1);
    s.stop();
    s.tick(Duration::ZERO);
    assert!(s.finished());
    assert_eq!(world.alive.load(Ordering::SeqCst), 0);
    assert_eq!(s.text(), "");
    // A part after stop is ignored.
    s.part(vec![0.1; 16_000]);
    assert_eq!(s.left(), 0);
}

#[test]
fn dropping_a_session_kills_its_helpers() {
    let (mut s, world) = session(vec![Some(Script::Says(vec![" x"]))]);
    s.tick(Duration::ZERO);
    assert_eq!(world.alive.load(Ordering::SeqCst), 1);
    drop(s);
    assert_eq!(world.alive.load(Ordering::SeqCst), 0);
}
