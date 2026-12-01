//! Unit tests of the pure parts: the line parser, the rules, the speed gate and choice, the
//! resampler, the thread count and the deadline. Nothing here starts a process (tests/runner.rs
//! does) and nothing needs the model.

use std::io::{self, Read};
use std::time::Duration;

use crate::audio::to_16k;
use crate::pins::{self, Build};
use crate::rules::{self, fold, is_hallucination, low, repeats, too_fast, warn};
use crate::runner::testing::{args, devices, events_from, parse_event};
use crate::runner::{Device, Event, JobSpec, RunError, Segment, deadline, threads_for};
use crate::speed::{
    self, Band, Choice, Gate, MachineFacts, Pick, Reason, SHORT_MAX_MS, Trial, band, load_choice,
    save_choice, stage1, stage2,
};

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

// threads and deadline

#[test]
fn threads_are_two_thirds_of_the_cores_between_one_and_eight() {
    assert_eq!(threads_for(0, false), 1);
    assert_eq!(threads_for(1, false), 1);
    assert_eq!(threads_for(2, false), 1);
    assert_eq!(threads_for(3, false), 2);
    assert_eq!(threads_for(12, false), 8);
    assert_eq!(threads_for(32, false), 8);
}

#[test]
fn threads_are_halved_in_a_call_but_never_below_one() {
    assert_eq!(threads_for(1, true), 1);
    assert_eq!(threads_for(2, true), 1);
    assert_eq!(threads_for(12, true), 4);
    assert_eq!(threads_for(32, true), 4);
}

#[test]
fn deadline_is_three_times_the_expected_time_plus_thirty_seconds() {
    // 30 s of audio at 0.5 s per second of audio: 30 * 0.5 * 3 + 30.
    assert_eq!(deadline(30_000, 0.5), Duration::from_secs(75));
    assert_eq!(deadline(0, 0.5), Duration::from_secs(30));
    assert_eq!(deadline(10_000, 0.0), Duration::from_secs(30));
}

#[test]
fn deadline_survives_a_nonsense_speed() {
    assert_eq!(deadline(10_000, f32::NAN), Duration::from_secs(30));
    assert_eq!(deadline(10_000, f32::INFINITY), Duration::from_secs(30));
    assert_eq!(deadline(10_000, -3.0), Duration::from_secs(30));
}

#[test]
fn the_helper_gets_the_arguments_of_the_protocol() {
    let mut spec = JobSpec {
        helper: "helper".into(),
        model: "m.bin".into(),
        vad_model: "v.bin".into(),
        device: Device::Cpu,
        threads: 6,
        beam_size: None,
    };
    assert_eq!(
        args(&spec),
        [
            "--model",
            "m.bin",
            "--vad-model",
            "v.bin",
            "--threads",
            "6",
            "--cpu",
            "--language",
            "ar"
        ]
    );
    spec.device = Device::Gpu(2);
    spec.beam_size = Some(5);
    spec.threads = 0;
    assert_eq!(
        args(&spec),
        [
            "--model",
            "m.bin",
            "--vad-model",
            "v.bin",
            "--threads",
            "1",
            "--device",
            "2",
            "--language",
            "ar",
            "--beam-size",
            "5"
        ]
    );
}

// resampling

#[test]
fn equal_rates_pass_through() {
    let x = vec![0.1, -0.2, 0.3];
    assert_eq!(to_16k(&x, 16_000), x);
}

#[test]
fn the_output_has_the_length_of_the_new_rate() {
    for (rate, len) in [(44_100_u32, 44_100_usize), (48_000, 96_000), (8_000, 8_000)] {
        let out = to_16k(&vec![0.0; len], rate);
        assert_eq!(out.len(), len * 16_000 / rate as usize, "{rate} Hz");
    }
}

#[test]
fn a_constant_signal_stays_constant() {
    let out = to_16k(&vec![0.5; 44_100], 44_100);
    // Skip the edges, where the filter sees the padding.
    let middle = &out[1_000..out.len() - 1_000];
    assert!(
        middle.iter().all(|s| (s - 0.5).abs() < 0.02),
        "min {:?} max {:?}",
        middle.iter().copied().reduce(f32::min),
        middle.iter().copied().reduce(f32::max)
    );
}

#[test]
fn a_tone_keeps_its_amplitude() {
    // 1 kHz at 44.1 kHz is well inside the speech band.
    let tone: Vec<f32> = (0..44_100)
        .map(|n| (n as f32 * 2.0 * std::f32::consts::PI * 1_000.0 / 44_100.0).sin() * 0.5)
        .collect();
    let out = to_16k(&tone, 44_100);
    let peak = out[2_000..out.len() - 2_000]
        .iter()
        .fold(0.0_f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.5).abs() < 0.03, "peak {peak}");
}

#[test]
fn tiny_and_empty_input_do_not_panic() {
    assert_eq!(to_16k(&[], 44_100), Vec::<f32>::new());
    assert_eq!(to_16k(&[0.1; 3], 0), Vec::<f32>::new());
    assert_eq!(to_16k(&[0.1; 100], 44_100).len(), 100 * 16_000 / 44_100);
}

// the line parser

#[test]
fn every_line_type_is_parsed() {
    assert_eq!(
        parse_event(r#"{"t":"ready","load_ms":640}"#),
        Some(Event::Ready { load_ms: 640 })
    );
    assert_eq!(
        parse_event(
            r#"{"t":"segment","i":3,"t0_ms":100,"t1_ms":4200,"text":"hi","p":0.5,"no_speech":0.25}"#
        ),
        Some(Event::Segment(Segment {
            i: 3,
            t0_ms: 100,
            t1_ms: 4200,
            text: "hi".into(),
            p: 0.5,
            no_speech: 0.25,
        }))
    );
    assert_eq!(
        parse_event(r#"{"t":"progress","pct":40}"#),
        Some(Event::Progress(40))
    );
    assert_eq!(
        parse_event(r#"{"t":"done","speech_ms":12300,"mean_p":0.75}"#),
        Some(Event::Done {
            speech_ms: 12300,
            mean_p: 0.75
        })
    );
    assert_eq!(
        parse_event(r#"{"t":"error","code":"model","msg":"no model"}"#),
        Some(Event::Error {
            code: "model".into(),
            msg: "no model".into()
        })
    );
}

#[test]
fn an_unknown_type_a_blank_line_and_garbage_are_skipped() {
    assert_eq!(parse_event(r#"{"t":"future","x":1}"#), None);
    assert_eq!(parse_event(r#"{"no_type":true}"#), None);
    assert_eq!(parse_event(""), None);
    assert_eq!(parse_event("  \r\n"), None);
    assert_eq!(parse_event("not json"), None);
    assert_eq!(parse_event(r#"{"t":"ready"}"#), None);
}

#[test]
fn a_windows_line_ending_is_harmless() {
    assert_eq!(
        parse_event("{\"t\":\"progress\",\"pct\":7}\r\n"),
        Some(Event::Progress(7))
    );
}

#[test]
fn a_segment_text_keeps_its_arabic_and_escapes() {
    let ev = parse_event(
        r#"{"t":"segment","i":0,"t0_ms":0,"t1_ms":1,"text":"أهلا \"يا\" عمر\n","p":0.1,"no_speech":0.0}"#,
    );
    let Some(Event::Segment(s)) = ev else {
        panic!("not a segment: {ev:?}");
    };
    assert_eq!(s.text, "أهلا \"يا\" عمر\n");
}

/// Hands out one byte per read, so every line, and every multi-byte character, arrives split.
struct Trickle<'a>(&'a [u8]);

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some((first, rest)) = self.0.split_first() else {
            return Ok(0);
        };
        if buf.is_empty() {
            return Ok(0);
        }
        buf[0] = *first;
        self.0 = rest;
        Ok(1)
    }
}

#[test]
fn a_line_split_inside_a_character_is_parsed_once_complete() {
    let text = concat!(
        "{\"t\":\"ready\",\"load_ms\":1}\n",
        "{\"t\":\"segment\",\"i\":0,\"t0_ms\":0,\"t1_ms\":2000,\"text\":\"أهلا يا عمر\",\"p\":0.5,\"no_speech\":0.0}\n",
        "{\"t\":\"future\"}\n",
        "{\"t\":\"done\",\"speech_ms\":2000,\"mean_p\":0.5}"
    );
    let events = events_from(Trickle(text.as_bytes()));
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[0], Event::Ready { load_ms: 1 });
    let Event::Segment(s) = &events[1] else {
        panic!("not a segment: {:?}", events[1]);
    };
    assert_eq!(s.text, "أهلا يا عمر");
    // The last line has no newline: it still counts at the end of the input.
    assert!(matches!(
        events[2],
        Event::Done {
            speech_ms: 2000,
            ..
        }
    ));
}

#[test]
fn bytes_that_are_not_utf8_do_not_stop_the_stream() {
    let mut bytes = b"{\"t\":\"progress\",\"pct\":1}\n".to_vec();
    bytes.extend_from_slice(b"\xff\xfe broken\n");
    bytes.extend_from_slice(b"{\"t\":\"progress\",\"pct\":2}\n");
    assert_eq!(
        events_from(Trickle(&bytes)),
        [Event::Progress(1), Event::Progress(2)]
    );
}

#[test]
fn list_devices_lines_become_gpus() {
    let out = concat!(
        "{\"t\":\"device\",\"i\":1,\"name\":\"RTX\",\"integrated\":false,\"mem_mb\":4096}\n",
        "{\"t\":\"device\",\"i\":2,\"name\":\"Intel\",\"integrated\":true,\"mem_mb\":512}\n",
        "{\"t\":\"done\"}\n"
    );
    let gpus = devices(out, Some(0)).unwrap();
    assert_eq!(gpus.len(), 2);
    assert_eq!(gpus[0].index, 1);
    assert_eq!(gpus[0].name, "RTX");
    assert!(!gpus[0].integrated);
    assert_eq!(gpus[0].mem_mb, 4096);
    assert!(gpus[1].integrated);
    assert_eq!(devices("{\"t\":\"done\"}\n", Some(0)).unwrap(), []);
}

#[test]
fn list_devices_reports_a_missing_gpu_runtime() {
    let out = "{\"t\":\"error\",\"code\":\"no-gpu-runtime\",\"msg\":\"vulkan-1.dll\"}\n";
    let Err(RunError::Protocol(msg)) = devices(out, Some(4)) else {
        panic!("expected a protocol error");
    };
    assert!(msg.contains("no-gpu-runtime"), "{msg}");
    // A bad exit code alone is an error too.
    assert!(devices("", Some(4)).is_err());
    assert!(devices("", None).is_err());
}

// the rules

#[test]
fn fold_removes_marks_and_unifies_letters() {
    assert_eq!(fold("Hello,   WORLD!"), "hello world");
    assert_eq!(fold("  spaced  out  "), "spaced out");
    assert_eq!(fold("أَهْلاً"), "اهلا");
    assert_eq!(fold("إلى"), "الى");
    assert_eq!(fold("آمين ٱلله"), "امين الله");
    assert_eq!(fold("مـــرحبا"), "مرحبا");
    assert_eq!(fold("شكرا، جزيلا؟"), "شكرا جزيلا");
    assert_eq!(fold("   "), "");
    assert_eq!(fold(""), "");
}

#[test]
fn a_three_word_sequence_three_times_in_a_row_repeats() {
    assert!(repeats("a b c a b c a b c"));
    assert!(repeats("so he said a b c a b c a b c ok then"));
    assert!(repeats("A b c, a B c! a b C"));
    assert!(repeats("نعم لا ربما نعم لا ربما نعم لا ربما"));
    // One word nine times is also a 3-word sequence three times.
    assert!(repeats("no no no no no no no no no"));
}

#[test]
fn ordinary_speech_does_not_repeat() {
    assert!(!repeats(""));
    assert!(!repeats("a b c a b c"));
    assert!(!repeats("a b c a b c a b d"));
    assert!(!repeats("وصلت البيت وعملت الغدا وبعدين نمت شوية"));
    // Two repeats of a sequence followed by something else.
    assert!(!repeats("a b c a b c x a b c"));
}

#[test]
fn too_many_characters_per_second_is_too_fast() {
    // 2 s of segment time: 50 characters is exactly 25 per second, which is allowed.
    assert!(!too_fast(&seg(&"a".repeat(50), 1_000, 3_000)));
    assert!(too_fast(&seg(&"a".repeat(51), 1_000, 3_000)));
    assert!(!too_fast(&seg("قصير", 0, 1_000)));
}

#[test]
fn a_zero_length_segment_is_measured_over_half_a_second() {
    // 0.5 s: 12 characters is 24 per second, 13 is 26.
    assert!(!too_fast(&seg(&"a".repeat(12), 5_000, 5_000)));
    assert!(too_fast(&seg(&"a".repeat(13), 5_000, 5_000)));
    // A backwards segment does not divide by a negative time.
    assert!(!too_fast(&seg(&"a".repeat(12), 5_000, 4_000)));
    assert!(too_fast(&seg(&"a".repeat(13), 5_000, 4_000)));
}

#[test]
fn known_closing_and_credit_lines_are_hallucinations() {
    assert!(is_hallucination("Thanks for watching!"));
    assert!(is_hallucination("  please SUBSCRIBE to the channel. "));
    assert!(is_hallucination("Subtitles by the Amara.org community"));
    assert!(is_hallucination("شكرا على المشاهدة"));
    assert!(is_hallucination("شُكْرًا عَلَى المُشَاهَدَةِ"));
    assert!(is_hallucination("ترجمة: نانسي قنقر"));
    assert!(is_hallucination("إلى اللقاء في الفيديو القادم"));
    // A phrase inside a longer segment counts too.
    assert!(is_hallucination("okay so, thanks for watching, bye"));
}

#[test]
fn ordinary_speech_is_not_a_hallucination() {
    assert!(!is_hallucination(""));
    assert!(!is_hallucination("   "));
    assert!(!is_hallucination("see you tomorrow at the meeting"));
    assert!(!is_hallucination("هنتقابل بكرة في الاجتماع"));
    assert!(!is_hallucination("شكرا"));
}

#[test]
fn only_a_whole_phrase_is_a_hallucination_line() {
    assert!(rules::is_hallucination_line("Thanks for watching!"));
    assert!(rules::is_hallucination_line(" شُكْرًا عَلَى المُشَاهَدَةِ "));
    // A sentence that only contains a phrase is speech: dictation keeps it.
    assert!(!rules::is_hallucination_line(
        "okay so, thanks for watching, bye"
    ));
    assert!(!rules::is_hallucination_line(
        "the transcription by the vendor is late"
    ));
    assert!(!rules::is_hallucination_line(""));
    assert!(!rules::is_hallucination_line("شكرا"));
}

#[test]
fn every_line_of_the_phrase_file_matches_itself() {
    let phrases: Vec<&str> = rules::PHRASES
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert!(
        (20..=40).contains(&phrases.len()),
        "{} phrases",
        phrases.len()
    );
    for p in phrases {
        assert!(is_hallucination(p), "{p:?} does not match itself");
        assert!(rules::is_hallucination_line(p), "{p:?} is not a line");
    }
}

#[test]
fn a_segment_is_low_when_any_rule_holds() {
    assert!(low(&seg("thanks for watching", 0, 5_000)));
    assert!(low(&seg("a b c a b c a b c", 0, 60_000)));
    assert!(low(&seg(&"a".repeat(200), 0, 2_000)));
    assert!(!low(&seg("هنتقابل بكرة في الاجتماع", 0, 3_000)));
    // Zero length segment, no rule: not low.
    assert!(!low(&seg("ok", 1_000, 1_000)));
}

#[test]
fn the_message_warning_fires_below_its_starting_threshold_only() {
    assert_eq!(crate::MEAN_P_WARN, 0.5);
    for p in [0.0, 0.1, 0.3, 0.499] {
        assert!(warn(p), "{p} is below the threshold");
    }
    for p in [0.5, 0.51, 0.8, 0.99, 1.0] {
        assert!(!warn(p), "{p} is not below the threshold");
    }
}

// the gate

fn facts() -> MachineFacts {
    MachineFacts {
        missing_instructions: Vec::new(),
        free_disk: 2_000_000_000,
        needed_disk: 1_000_000_000,
        helpers_pinned: true,
    }
}

#[test]
fn stage1_supports_a_machine_that_has_everything() {
    assert_eq!(stage1(&facts()), Gate::Supported);
    // Exactly enough disk is enough.
    let mut f = facts();
    f.free_disk = f.needed_disk;
    assert_eq!(stage1(&f), Gate::Supported);
}

#[test]
fn stage1_refuses_a_cpu_without_the_instructions() {
    let mut f = facts();
    f.missing_instructions = vec!["avx2", "bmi2"];
    assert_eq!(
        stage1(&f),
        Gate::NotSupported(Reason::Instructions(vec!["avx2", "bmi2"]))
    );
}

#[test]
fn stage1_refuses_too_little_disk() {
    let mut f = facts();
    f.free_disk = f.needed_disk - 1;
    assert_eq!(
        stage1(&f),
        Gate::NotSupported(Reason::Disk {
            free: 999_999_999,
            needed: 1_000_000_000
        })
    );
}

#[test]
fn stage1_says_not_available_without_a_published_helper() {
    let mut f = facts();
    f.helpers_pinned = false;
    assert_eq!(stage1(&f), Gate::NotAvailable);
}

#[test]
fn stage1_names_the_instructions_before_the_disk() {
    let mut f = facts();
    f.missing_instructions = vec!["fma"];
    f.free_disk = 0;
    assert_eq!(
        stage1(&f),
        Gate::NotSupported(Reason::Instructions(vec!["fma"]))
    );
}

#[test]
fn missing_instructions_runs_on_this_machine() {
    // The CI machines have AVX2, so nothing is missing; elsewhere the list is empty by rule.
    let m = speed::missing_instructions();
    assert!(
        m.iter()
            .all(|i| ["avx2", "fma", "f16c", "bmi2"].contains(i))
    );
}

// the speed test

fn trial(build: Build, device: Device, audio_ms: u64, wall_ms: u64) -> Trial {
    Trial {
        build,
        device,
        audio_ms,
        wall_ms,
        load_ms: 100,
    }
}

const SHORT: u64 = 5_000;
const LONG: u64 = 30_000;

#[test]
fn stage2_picks_the_fastest_build_separately_for_short_and_long_messages() {
    // The GPU wins on the long clip but its start-up loses on the short one.
    let trials = [
        trial(Build::Cpu, Device::Cpu, SHORT, 3_000),
        trial(Build::Vulkan, Device::Gpu(1), SHORT, 6_000),
        trial(Build::Cpu, Device::Cpu, LONG, 12_000),
        trial(Build::Vulkan, Device::Gpu(1), LONG, 5_000),
    ];
    let c = stage2(&trials).unwrap();
    assert_eq!(
        c.short,
        Pick {
            build: Build::Cpu,
            device: Device::Cpu
        }
    );
    assert_eq!(
        c.long,
        Pick {
            build: Build::Vulkan,
            device: Device::Gpu(1)
        }
    );
    assert!((c.secs_per_30s - 5.0).abs() < 1e-4, "{}", c.secs_per_30s);
    assert_eq!(c.helper_version, pins::HELPER_VERSION);
    assert_eq!(c.model_sha256, pins::MODEL.sha256);
    assert_eq!(c.gpu_failures, 0);
    assert!(!c.gpu_off);
}

#[test]
fn stage2_prefers_the_cpu_over_a_slower_integrated_gpu() {
    let trials = [
        trial(Build::Vulkan, Device::Gpu(2), SHORT, 9_000),
        trial(Build::Cpu, Device::Cpu, SHORT, 4_000),
        trial(Build::Vulkan, Device::Gpu(2), LONG, 25_000),
        trial(Build::Cpu, Device::Cpu, LONG, 14_000),
    ];
    let c = stage2(&trials).unwrap();
    assert_eq!(c.short.device, Device::Cpu);
    assert_eq!(c.long.device, Device::Cpu);
    assert_eq!(c.long.build, Build::Cpu);
}

#[test]
fn stage2_gives_a_tie_to_the_cpu() {
    let trials = [
        trial(Build::Vulkan, Device::Gpu(1), LONG, 10_000),
        trial(Build::Cpu, Device::Cpu, LONG, 10_000),
    ];
    assert_eq!(stage2(&trials).unwrap().long.device, Device::Cpu);
}

#[test]
fn stage2_uses_the_long_pick_for_short_messages_when_no_short_trial_ran() {
    let trials = [trial(Build::Metal, Device::Gpu(0), LONG, 6_000)];
    let c = stage2(&trials).unwrap();
    assert_eq!(c.short, c.long);
}

#[test]
fn stage2_needs_a_long_trial() {
    assert_eq!(stage2(&[]), None);
    assert_eq!(
        stage2(&[trial(Build::Cpu, Device::Cpu, SHORT, 3_000)]),
        None
    );
    // A trial that covered no audio is ignored.
    assert_eq!(stage2(&[trial(Build::Cpu, Device::Cpu, 0, 1)]), None);
}

#[test]
fn a_trial_at_the_short_limit_is_short() {
    let trials = [
        trial(Build::Cpu, Device::Cpu, SHORT_MAX_MS, 1),
        trial(Build::Cpu, Device::Cpu, LONG, 10_000),
        trial(Build::Vulkan, Device::Gpu(1), LONG, 20_000),
    ];
    let c = stage2(&trials).unwrap();
    assert_eq!(c.short.build, Build::Cpu);
}

#[test]
fn bands_change_just_after_16_and_40() {
    assert_eq!(band(0.0), Band::Usable);
    assert_eq!(band(16.0), Band::Usable);
    assert_eq!(band(16.1), Band::Slow);
    assert_eq!(band(40.0), Band::Slow);
    assert_eq!(band(40.1), Band::TooSlow);
    assert_eq!(band(f32::NAN), Band::TooSlow);
}

fn some_choice() -> Choice {
    stage2(&[trial(Build::Cpu, Device::Cpu, LONG, 12_000)]).unwrap()
}

#[test]
fn a_saved_choice_loads_again() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_choice(dir.path()), None);
    let mut c = some_choice();
    c.gpu_failures = 2;
    save_choice(dir.path(), &c).unwrap();
    assert_eq!(load_choice(dir.path()), Some(c));
    // The temporary file is gone after the rename.
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["choice.json"]);
}

#[test]
fn saving_replaces_the_old_choice() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = some_choice();
    save_choice(dir.path(), &c).unwrap();
    c.gpu_off = true;
    save_choice(dir.path(), &c).unwrap();
    assert!(load_choice(dir.path()).unwrap().gpu_off);
}

#[test]
fn load_choice_ignores_another_helper_version() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = some_choice();
    c.helper_version = "0.0.1-1".into();
    save_choice(dir.path(), &c).unwrap();
    assert_eq!(load_choice(dir.path()), None);
}

#[test]
fn load_choice_ignores_another_model() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = some_choice();
    c.model_sha256 = "0".repeat(64);
    save_choice(dir.path(), &c).unwrap();
    assert_eq!(load_choice(dir.path()), None);
}

#[test]
fn load_choice_ignores_a_damaged_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("choice.json"), "{ not json").unwrap();
    assert_eq!(load_choice(dir.path()), None);
}

#[test]
fn the_stored_choice_uses_plain_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = some_choice();
    c.long = Pick {
        build: Build::Vulkan,
        device: Device::Gpu(1),
    };
    save_choice(dir.path(), &c).unwrap();
    let text = std::fs::read_to_string(dir.path().join("choice.json")).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["short"]["build"], "cpu");
    assert_eq!(json["short"]["device"], "cpu");
    assert_eq!(json["long"]["build"], "vulkan");
    assert_eq!(json["long"]["device"]["gpu"], 1);
}

// the pins

#[test]
fn the_pins_have_the_values_of_the_design() {
    assert_eq!(pins::MODEL.bytes, 874_188_075);
    assert_eq!(pins::MODEL.sha256.len(), 64);
    assert_eq!(pins::VAD_MODEL.bytes, 885_098);
    assert_eq!(pins::VAD_MODEL.sha256.len(), 64);
    assert!(pins::MODEL.url.starts_with("https://huggingface.co/"));
    assert!(pins::VAD_MODEL.url.starts_with("https://huggingface.co/"));
    assert_eq!(pins::HELPER_VERSION, "1.9.6-1");
}

const TARGETS: [pins::Target; 4] = [
    pins::Target::LinuxX64,
    pins::Target::WindowsX64,
    pins::Target::MacArm64,
    pins::Target::MacX64,
];

#[test]
fn every_helper_pin_is_well_formed() {
    let prefix = format!(
        "https://github.com/MohamedEslam04/teams-in-rust/releases/download/whisper-helper-v{}/",
        pins::HELPER_VERSION
    );
    assert_eq!(pins::HELPERS.len(), 7);
    for h in pins::HELPERS {
        let p = &h.pin;
        assert_eq!(p.sha256.len(), 64, "{}", p.name);
        assert!(
            p.sha256
                .bytes()
                .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')),
            "{}",
            p.name
        );
        assert!(p.bytes > 0, "{}", p.name);
        assert_eq!(p.url, format!("{prefix}{}", p.name));
        assert!(
            p.name
                .starts_with(&format!("ironteams-whisper-{}-", pins::HELPER_VERSION))
                && p.name.ends_with(".tar.xz"),
            "{}",
            p.name
        );
    }
}

#[test]
fn every_target_has_a_cpu_helper_and_no_pin_is_listed_twice() {
    for t in TARGETS {
        // Apple Silicon is published as Metal only; every other target has a CPU build.
        let want = if t == pins::Target::MacArm64 {
            Build::Metal
        } else {
            Build::Cpu
        };
        assert!(
            pins::helpers_for(t).any(|h| h.build == want),
            "{t:?} has no {want:?} helper"
        );
        for h in pins::helpers_for(t) {
            let same = pins::helpers_for(t).filter(|o| o.build == h.build).count();
            assert_eq!(same, 1, "{t:?} lists {:?} twice", h.build);
        }
    }
}

#[test]
fn build_names_are_lower_case() {
    assert_eq!(serde_json::to_string(&Build::Vulkan).unwrap(), "\"vulkan\"");
    assert_eq!(serde_json::to_string(&Build::Cpu).unwrap(), "\"cpu\"");
    assert_eq!(serde_json::to_string(&Build::Metal).unwrap(), "\"metal\"");
}
