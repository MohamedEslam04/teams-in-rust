//! The diagnostic text against real files in a temporary directory.

use super::*;
use crate::db::{Status, Stored, StoredSegment};
use crate::runner::Device;
use crate::speed::{Choice, Pick};

const SECRET: &str = "كلمة سرية في الرسالة SECRET-WORDS";
const OBJECT_ID: &str = "0-wus-d1-secretobjectid";

fn stored(id: &str, status: Status, audio_ms: i64, wall_ms: i64) -> Stored {
    Stored {
        object_id: id.into(),
        status,
        model: pins::MODEL.name.into(),
        helper_version: pins::HELPER_VERSION.into(),
        created_ms: 1_700_000_000_000,
        audio_ms,
        speech_ms: audio_ms / 2,
        mean_p: 0.75,
        wall_ms,
        engine: crate::db::ENGINE_WHISPER.into(),
        segments: vec![StoredSegment {
            idx: 0,
            t0_ms: 0,
            t1_ms: 2500,
            text: SECRET.into(),
            p: 0.875,
            no_speech: 0.0625,
            low: false,
        }],
    }
}

fn choice() -> Choice {
    Choice {
        helper_version: pins::HELPER_VERSION.into(),
        model_sha256: pins::MODEL.sha256.into(),
        short: Pick {
            build: Build::Cpu,
            device: Device::Cpu,
        },
        long: Pick {
            build: Build::Vulkan,
            device: Device::Gpu(1),
        },
        secs_per_30s: 12.5,
        gpu_failures: 2,
        gpu_off: false,
    }
}

#[test]
fn an_empty_data_dir_says_nothing_is_installed() {
    let d = tempfile::tempdir().unwrap();
    let text = bundle_text(d.path(), None);
    assert!(text.contains("helper builds installed: none"), "{text}");
    assert!(text.contains("not installed"), "{text}");
    assert!(text.contains("no stored choice"), "{text}");
    assert!(text.contains("transcripts: no account"), "{text}");
}

#[test]
fn a_missing_transcripts_file_means_none_stored_and_is_not_created() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("transcripts.sqlite");
    let text = bundle_text(d.path(), Some(&path));
    assert!(text.contains("transcripts: none stored"), "{text}");
    assert!(!path.exists());
}

#[test]
fn installed_files_and_the_choice_are_listed() {
    let d = tempfile::tempdir().unwrap();
    let tools = d.path().join(TOOLS_DIR).join("ironteams-whisper-1.9.6-1");
    std::fs::create_dir_all(tools.join("cpu")).unwrap();
    std::fs::create_dir_all(tools.join("vulkan")).unwrap();
    let models = d.path().join(MODELS_DIR);
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(models.join(pins::MODEL.name), b"12345").unwrap();
    speed::save_choice(&models, &choice()).unwrap();

    let text = bundle_text(d.path(), None);
    assert!(
        text.contains("helper builds installed (1.9.6-1): cpu, vulkan"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "model: {} (5 bytes, expected 874188075)",
            pins::MODEL.name
        )),
        "{text}"
    );
    assert!(
        text.contains("speed test: 12.5 s per 30 s message"),
        "{text}"
    );
    assert!(text.contains("short messages: cpu build on cpu"), "{text}");
    assert!(
        text.contains("long messages: vulkan build on gpu 1"),
        "{text}"
    );
    assert!(
        text.contains("gpu off: no (failures in a row: 2)"),
        "{text}"
    );
}

#[test]
fn a_gpu_that_is_off_is_reported() {
    let d = tempfile::tempdir().unwrap();
    let models = d.path().join(MODELS_DIR);
    std::fs::create_dir_all(&models).unwrap();
    let mut c = choice();
    c.gpu_off = true;
    speed::save_choice(&models, &c).unwrap();
    let text = bundle_text(d.path(), None);
    assert!(text.contains("gpu off: yes"), "{text}");
}

#[test]
fn counts_and_the_median_come_from_the_transcripts_file() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("transcripts.sqlite");
    let db = TranscriptDb::open_rw(&path).unwrap();
    db.put(&stored("a", Status::Done, 30_000, 12_000)).unwrap();
    db.put(&stored("b", Status::Done, 30_000, 16_000)).unwrap();
    db.put(&stored("c", Status::Done, 30_000, 20_000)).unwrap();
    db.put(&stored("d", Status::NoSpeech, 4_000, 900)).unwrap();
    drop(db);

    let text = bundle_text(d.path(), Some(&path));
    assert!(text.contains("transcripts: done 3, no speech 1"), "{text}");
    // The four per-30 s times are 12000, 16000, 20000 and 6750 ms: the median is 14000 ms.
    assert!(
        text.contains("median job time: 14.0 s per 30 s of audio"),
        "{text}"
    );
}

#[test]
fn no_transcript_text_and_no_object_id_appear() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("transcripts.sqlite");
    let db = TranscriptDb::open_rw(&path).unwrap();
    db.put(&stored(OBJECT_ID, Status::Done, 30_000, 12_000))
        .unwrap();
    drop(db);

    let text = bundle_text(d.path(), Some(&path));
    assert!(text.contains("done 1"), "{text}");
    assert!(!text.contains("SECRET"), "{text}");
    assert!(!text.contains("كلمة"), "{text}");
    assert!(!text.contains("secretobjectid"), "{text}");
}

#[test]
fn transcripts_are_counted_per_engine() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("transcripts.sqlite");
    let db = TranscriptDb::open_rw(&path).unwrap();
    db.put(&stored("a", Status::Done, 30_000, 12_000)).unwrap();
    db.put(&stored("b", Status::Done, 30_000, 16_000)).unwrap();
    let mut cloud = stored("c", Status::Done, 30_000, 2_000);
    cloud.engine = crate::db::ENGINE_ELEVENLABS.into();
    db.put(&cloud).unwrap();
    drop(db);

    let text = bundle_text(d.path(), Some(&path));
    assert!(
        text.contains("transcripts by engine: elevenlabs 1, whisper 2"),
        "{text}"
    );
}
