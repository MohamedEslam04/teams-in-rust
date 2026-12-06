use super::*;
use std::path::PathBuf;
use stt::pins::{HelperPin, Target};

/// A pin of `bytes` bytes; the tests never download it.
fn pin(name: &'static str, bytes: u64) -> Pin {
    Pin {
        name,
        url: "https://files.test/x",
        bytes,
        sha256: "00",
    }
}

const MODEL_BYTES: u64 = 4000;
const VAD_BYTES: u64 = 300;

fn model() -> Pin {
    pin("model.bin", MODEL_BYTES)
}

fn vad() -> Pin {
    pin("vad.bin", VAD_BYTES)
}

fn helper(build: Build, bytes: u64) -> HelperPin {
    HelperPin {
        target: Target::LinuxX64,
        build,
        pin: pin("helper.tar.xz", bytes),
    }
}

/// A file of `bytes` zero bytes, its folders made.
fn write(path: &Path, bytes: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create(path).unwrap().set_len(bytes).unwrap();
}

/// What a speed test on one CPU build decides: 12 s per 30 s.
fn choice() -> Choice {
    speed::stage2(&[Trial {
        build: Build::Cpu,
        device: Device::Cpu,
        audio_ms: 30_000,
        wall_ms: 12_000,
        load_ms: 500,
    }])
    .unwrap()
}

fn supported() -> Gate {
    speed::stage1(&facts(Vec::new(), u64::MAX, 0, true))
}

#[test]
fn the_files_go_to_shared_folders_of_the_data_dir() {
    let layout = Layout::new(PathBuf::from("/d"));
    assert_eq!(
        layout.helper(Build::Cpu),
        Path::new("/d/tools/ironteams-whisper-1.9.6-1/cpu").join(PROGRAM)
    );
    assert_eq!(
        layout.helper(Build::Vulkan),
        Path::new("/d/tools/ironteams-whisper-1.9.6-1/vulkan").join(PROGRAM)
    );
    assert_eq!(layout.models(), Path::new("/d/models/whisper"));
    assert_eq!(
        layout.model_file(&pins::MODEL),
        Path::new("/d/models/whisper/ggml-large-v3-turbo-q8_0.bin")
    );
    assert_eq!(
        layout.archive(Build::Metal),
        Path::new("/d/tools/.ironteams-whisper-1.9.6-1-metal.tar.xz")
    );
}

#[test]
fn an_empty_helper_list_is_not_available() {
    let gate = speed::stage1(&facts(Vec::new(), u64::MAX, 100, false));
    assert_eq!(gate, Gate::NotAvailable);
    let dir = tempfile::tempdir().unwrap();
    let files = Files::read(&Layout::new(dir.path().into()), &[], &model(), &vad());
    assert!(files.builds.is_empty() && !files.complete());
    assert_eq!(files.missing_bytes, MODEL_BYTES + VAD_BYTES);
    let status = status_of(&gate, &files, None);
    assert_eq!(status, SpeechStatus::NotAvailable);
    let v = view(&status, false, 0, &KeyView::default());
    assert_eq!(v.status, "Not available on this system yet");
    assert_eq!(v.detail, "");
    assert!(!v.can_download && !v.busy && !v.installed);
    assert_eq!(v.progress, -1);
}

#[test]
fn a_failed_gate_says_why_and_offers_no_download() {
    let gate = speed::stage1(&facts(vec!["avx2", "fma"], u64::MAX, 100, true));
    let status = status_of(&gate, &Files::default(), None);
    assert_eq!(
        status,
        SpeechStatus::NotSupported(
            "This computer's processor lacks AVX2, FMA, which the speech recognizer needs.".into()
        )
    );
    let v = view(&status, false, 0, &KeyView::default());
    assert_eq!(v.status, "Not supported");
    assert!(!v.can_download);

    // The free space must cover the missing files plus 10%.
    let short = speed::stage1(&facts(Vec::new(), 1000, 1000, true));
    assert_eq!(
        status_of(&short, &Files::default(), None),
        SpeechStatus::NotSupported(
            "Not enough free disk space: the download needs 2 KB and 1000 B is free.".into()
        )
    );
    let enough = speed::stage1(&facts(Vec::new(), 1100, 1000, true));
    assert_eq!(enough, Gate::Supported);
    // A missing instruction set wins over a finished install: the helper would not start.
    let layout_dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(layout_dir.path().into());
    let cpu = helper(Build::Cpu, 10);
    write(&layout.helper(Build::Cpu), 10);
    write(&layout.model_file(&model()), MODEL_BYTES);
    write(&layout.model_file(&vad()), VAD_BYTES);
    let files = Files::read(&layout, &[&cpu], &model(), &vad());
    assert!(files.complete());
    assert!(matches!(
        status_of(&gate, &files, Some(choice())),
        SpeechStatus::NotSupported(_)
    ));
}

#[test]
fn a_partial_install_offers_the_download() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path().into());
    let (cpu, vulkan) = (helper(Build::Cpu, 10), helper(Build::Vulkan, 20));
    write(&layout.helper(Build::Cpu), 10);
    write(&layout.model_file(&vad()), VAD_BYTES);
    // A model of the wrong size does not count.
    write(&layout.model_file(&model()), MODEL_BYTES / 2);
    let files = Files::read(&layout, &[&cpu, &vulkan], &model(), &vad());
    assert_eq!(files.builds, [Build::Cpu]);
    assert!(!files.model && files.vad_model && !files.complete());
    assert_eq!(files.missing_bytes, 20 + MODEL_BYTES);
    let status = status_of(&supported(), &files, None);
    assert_eq!(status, SpeechStatus::NotInstalled);
    let v = view(&status, files.complete(), 0, &KeyView::default());
    assert_eq!(v.status, "Supported");
    assert_eq!(v.detail, SUPPORTED_DETAIL);
    assert!(v.can_download && !v.installed && !v.busy);

    // The models without any helper build are not an install either.
    let no_helper = Files {
        builds: Vec::new(),
        model: true,
        vad_model: true,
        missing_bytes: 10,
    };
    assert!(!no_helper.complete());
}

#[test]
fn a_complete_install_needs_the_speed_test_until_choice_json_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path().into());
    let cpu = helper(Build::Cpu, 10);
    write(&layout.helper(Build::Cpu), 10);
    write(&layout.model_file(&model()), MODEL_BYTES);
    write(&layout.model_file(&vad()), VAD_BYTES);
    let files = Files::read(&layout, &[&cpu], &model(), &vad());
    assert!(files.complete());
    assert_eq!(files.missing_bytes, 0);

    let gate = speed::stage1(&facts(Vec::new(), 0, files.missing_bytes, true));
    assert_eq!(gate, Gate::Supported, "nothing left to download");
    let none = speed::load_choice(&layout.models());
    assert_eq!(status_of(&gate, &files, none), SpeechStatus::Testing);
    let v = view(&SpeechStatus::Testing, true, 0, &KeyView::default());
    assert_eq!(v.status, "Measuring the speed…");
    assert!(v.busy && v.installed && !v.can_download);

    speed::save_choice(&layout.models(), &choice()).unwrap();
    let stored = speed::load_choice(&layout.models());
    let status = status_of(&gate, &files, stored);
    assert_eq!(status, SpeechStatus::Ready(choice()));
    let v = view(&status, true, 3, &KeyView::default());
    assert_eq!(v.status, "Ready");
    assert_eq!(v.detail, "About 12 s per 30-second message (usable).");
    assert!(v.installed && !v.can_download && !v.busy);
    assert_eq!(v.transcript_count, 3);

    // An installed computer is past the disk gate: its own files filled the disk.
    let full = Gate::NotSupported(Reason::Disk {
        free: 0,
        needed: 10,
    });
    assert_eq!(
        status_of(&full, &files, Some(choice())),
        SpeechStatus::Ready(choice())
    );
}

#[test]
fn the_page_texts_follow_the_status() {
    let mb = 1_048_576;
    let v = view(
        &SpeechStatus::Downloading {
            done: 437 * mb,
            total: 874 * mb,
        },
        false,
        0,
        &KeyView::default(),
    );
    assert_eq!(v.status, "Downloading… 50%");
    assert_eq!(v.detail, "437.0 MB of 874.0 MB");
    assert_eq!(v.progress, 50);
    assert!(v.busy && !v.can_download);

    let slow = Choice {
        secs_per_30s: 25.4,
        gpu_off: true,
        ..choice()
    };
    assert_eq!(
        speed_text(&slow),
        "About 25 s per 30-second message (slow). The GPU stopped working, so the CPU is used. Run the speed test again to try the GPU."
    );
    let too_slow = Choice {
        secs_per_30s: 41.0,
        ..choice()
    };
    assert_eq!(
        speed_text(&too_slow),
        "About 41 s per 30-second message (too slow)."
    );

    // A failed download offers it again; a failed speed test of an install does not.
    let failed = SpeechStatus::Failed("Couldn't download.".into());
    let v = view(&failed, false, 0, &KeyView::default());
    assert_eq!(
        (v.status.as_str(), v.detail.as_str()),
        ("Setup failed", "Couldn't download.")
    );
    assert!(v.can_download);
    assert!(!view(&failed, true, 0, &KeyView::default()).can_download);
}

#[test]
fn the_speed_test_runs_each_build_on_each_device() {
    assert_eq!(
        trial_plan(&[(Build::Cpu, vec![]), (Build::Vulkan, vec![1, 2])]),
        [
            (Build::Cpu, Device::Cpu),
            (Build::Vulkan, Device::Gpu(1)),
            (Build::Vulkan, Device::Gpu(2)),
        ]
    );
    // macOS arm64 has only the Metal build; it also runs on the CPU.
    assert_eq!(
        trial_plan(&[(Build::Metal, vec![0])]),
        [(Build::Metal, Device::Gpu(0)), (Build::Metal, Device::Cpu)]
    );
    assert_eq!(
        trial_plan(&[(Build::Cpu, vec![]), (Build::Metal, vec![0])]),
        [(Build::Cpu, Device::Cpu), (Build::Metal, Device::Gpu(0))]
    );
    // A GPU build that found no device runs nothing.
    assert!(trial_plan(&[(Build::Vulkan, vec![])]).is_empty());
}

#[test]
fn old_helper_folders_go_only_after_the_new_one_passes() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path().into());
    let tools = layout.tools();
    let old = tools.join("ironteams-whisper-1.0.0-1");
    write(&old.join("cpu").join(PROGRAM), 5);
    let ffmpeg = tools.join("ffmpeg-6.0.1").join("ffmpeg");
    write(&ffmpeg, 5);
    let target = layout.helper(Build::Cpu);
    let tmp = target.parent().unwrap().join(format!(".new-{PROGRAM}"));

    // It does not run: dropped, and the old version stays.
    write(&tmp, 5);
    assert!(!adopt_helper(&tmp, &target, &tools, |_| false).unwrap());
    assert!(!tmp.exists() && !target.exists());
    assert!(old.exists());

    // It runs: in place, and only then the old version goes.
    write(&tmp, 5);
    let checked = adopt_helper(&tmp, &target, &tools, |p| {
        assert_eq!(p, tmp, "checked before it is renamed");
        true
    });
    assert!(checked.unwrap());
    assert!(target.is_file() && !tmp.exists());
    assert!(!old.exists());
    assert!(ffmpeg.is_file(), "other tools stay");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }
}

#[test]
fn remove_deletes_the_helper_and_models_but_keeps_the_transcripts() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let layout = Layout::new(data.into());
    // Nothing installed yet: nothing to do.
    remove_files(&layout).unwrap();

    write(&layout.helper(Build::Cpu), 5);
    write(&layout.tools().join("ironteams-whisper-1.0.0-1/cpu/x"), 5);
    write(&layout.archive(Build::Vulkan).with_extension("xz.part"), 5);
    write(
        &layout.model_file(&pins::MODEL).with_extension("bin.part"),
        5,
    );
    write(&layout.model_file(&vad()), VAD_BYTES);
    speed::save_choice(&layout.models(), &choice()).unwrap();
    let ffmpeg = layout.tools().join("ffmpeg-6.0.1").join("ffmpeg");
    write(&ffmpeg, 5);
    let transcripts = data.join("transcripts-work.sqlite");
    write(&transcripts, 5);
    let media = data.join("models").join("other").join("keep");
    write(&media, 5);

    remove_files(&layout).unwrap();
    let left: Vec<String> = std::fs::read_dir(layout.tools())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["ffmpeg-6.0.1"]);
    assert!(!layout.models().exists(), "models and choice.json are gone");
    assert!(transcripts.is_file(), "transcripts stay");
    assert!(ffmpeg.is_file());
    assert!(media.is_file());
}

#[test]
fn deleting_transcripts_takes_the_wal_and_shm_files_too() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("transcripts.sqlite");
    for name in [
        "transcripts.sqlite",
        "transcripts.sqlite-wal",
        "transcripts.sqlite-shm",
        "transcripts-other.sqlite",
    ] {
        write(&dir.path().join(name), 5);
    }
    super::super::speech::delete_db_files(&db).unwrap();
    let left: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["transcripts-other.sqlite"]);
    // Again, with nothing there: fine.
    super::super::speech::delete_db_files(&db).unwrap();
}
