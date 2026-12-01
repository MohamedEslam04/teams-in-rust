//! A whole dictation against `stt-fake-helper`: audio cut at its pauses, each part resampled and
//! run by a spare helper, the texts joined. HOME and the temp folders point at an empty directory
//! for the whole run, and it stays empty: no audio and no text reach a file. This is the only
//! test of this binary, so changing the environment races with no other test.

use std::time::{Duration, Instant};

use stt::audio::to_16k;
use stt::dictation::{Cutter, Session, Spare};
use stt::runner::{Device, JobSpec};

const FAKE: &str = env!("CARGO_BIN_EXE_stt-fake-helper");
const RATE: u32 = 48_000;

fn samples(len_ms: u32) -> usize {
    RATE as usize * len_ms as usize / 1000
}

fn tone(len_ms: u32) -> Vec<f32> {
    (0..samples(len_ms))
        .map(|n| 0.3 * (std::f32::consts::TAU * 220.0 * n as f32 / RATE as f32).sin())
        .collect()
}

fn quiet(len_ms: u32) -> Vec<f32> {
    let mut x: u32 = 777;
    (0..samples(len_ms))
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((x >> 16) as f32 / 32_768.0 - 1.0) * 0.002
        })
        .collect()
}

#[test]
fn a_dictation_on_the_fake_helper_joins_its_parts_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("home");
    std::fs::create_dir(&empty).unwrap();
    for key in [
        "HOME",
        "TMPDIR",
        "TMP",
        "TEMP",
        "XDG_CACHE_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        // SAFETY: this binary has only this test, so no other thread reads the environment.
        unsafe { std::env::set_var(key, &empty) };
    }

    let spec = JobSpec {
        helper: FAKE.into(),
        // The fake reads its scenario from the model path.
        model: "stream".into(),
        vad_model: "".into(),
        device: Device::Cpu,
        threads: 2,
        beam_size: None,
    };
    let mut session = Session::new(vec![spec], 1.0, Box::new(Spare::start));
    let audio = [
        tone(4_000),
        quiet(1_000),
        tone(4_000),
        quiet(1_000),
        tone(2_000),
    ]
    .concat();
    let mut cutter = Cutter::new(RATE);
    // 100 ms at a time, as the recorder's drain gives it.
    for piece in audio.chunks(samples(100)) {
        for part in cutter.push(piece) {
            session.part(to_16k(&part, RATE));
        }
        session.tick(Duration::from_millis(2));
    }
    if let Some(part) = cutter.flush() {
        session.part(to_16k(&part, RATE));
    }
    session.stop();
    let limit = Instant::now() + Duration::from_secs(60);
    while !session.finished() {
        assert!(Instant::now() < limit, "{} parts left", session.left());
        session.tick(Duration::from_millis(50));
    }

    assert_eq!(session.failed(), None);
    // Each part gave the fake's two segments.
    let one = "hello there أهلا يا عمر";
    assert_eq!(session.text(), [one, one, one].join(" "));
    assert_eq!(session.skipped(), 0);
    let stats = session.stats();
    assert_eq!(stats.load_ms, Some(5));
    assert_eq!(stats.parts.len(), 3);
    assert!(stats.stop_to_done_ms.is_some());
    assert_eq!(
        std::fs::read_dir(&empty).unwrap().count(),
        0,
        "nothing was written"
    );
}
