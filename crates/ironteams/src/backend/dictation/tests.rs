//! When a dictation may start, where its text goes, what the user is told, and the text added to
//! a chat's stored draft when its box no longer shows it. No microphone and no helper: the
//! session itself is tested in `stt` (src/dictation/tests.rs, tests/dictation.rs).

use super::cloud::{Heard, finish, whisper_over};
use super::*;
use crate::backend::cloud_stt::tests::{ANSWER, KEY, NO_CREDITS, Server, reply};
use crate::backend::cloud_stt::{Cloud, HOSTS};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::sync::mpsc::RecvTimeoutError;
use store::ConvKind;
use stt::dictation::{Process, Spawn};
use stt::runner::{Device, Event, JobSpec, RunError, Segment};

const OPEN: &str = "48:notes";
const OTHER: &str = "19:other@thread.v2";
const SECOND: &str = "19:second@thread.v2";

#[test]
fn a_dictation_starts_only_with_speech_to_text_set_up_and_the_microphone_free() {
    let ok = Facts {
        installed: true,
        ..Facts::default()
    };
    assert_eq!(refuse(ok), None);
    assert_eq!(refuse(Facts::default()), Some(NOT_SET_UP));
    let with = |f: fn(&mut Facts)| {
        let mut facts = ok;
        f(&mut facts);
        refuse(facts)
    };
    assert_eq!(with(|f| f.in_call = true), Some(IN_CALL));
    assert_eq!(with(|f| f.recording_voice = true), Some(VOICE_BUSY));
    assert_eq!(with(|f| f.clip_open = true), Some(CLIP_BUSY));
    assert_eq!(with(|f| f.setup_running = true), Some(SETUP_BUSY));
}

#[test]
fn elevenlabs_with_a_key_lets_a_dictation_start_without_whisper() {
    let cloud = Facts {
        cloud_ready: true,
        ..Facts::default()
    };
    assert_eq!(refuse(cloud), None, "no Whisper needed");
    // The other refusals still hold.
    for (f, why) in [
        (
            Facts {
                in_call: true,
                ..cloud
            },
            IN_CALL,
        ),
        (
            Facts {
                recording_voice: true,
                ..cloud
            },
            VOICE_BUSY,
        ),
        (
            Facts {
                clip_open: true,
                ..cloud
            },
            CLIP_BUSY,
        ),
        (
            Facts {
                setup_running: true,
                ..cloud
            },
            SETUP_BUSY,
        ),
    ] {
        assert_eq!(refuse(f), Some(why));
    }
    // ElevenLabs cooling off, no Whisper: nothing to dictate with.
    assert_eq!(refuse(Facts::default()), Some(NOT_SET_UP));
}

fn bound(to: Option<&str>, target: &str, conv: &str) -> Bound {
    Bound {
        to: to.map(str::to_owned),
        target: target.into(),
        conv: conv.into(),
    }
}

#[test]
fn the_text_goes_in_at_the_cursor_only_in_its_own_box_showing_its_own_chat() {
    let main = bound(None, OPEN, OPEN);
    assert_eq!(route(&main, None, Some(OPEN), None), Route::Caret);
    // Another chat opened, or a thread of it: the chat's draft.
    assert_eq!(route(&main, None, Some(OTHER), None), Route::Draft);
    let thread = format!("{OPEN};messageid=1");
    assert_eq!(route(&main, None, Some(&thread), None), Route::Draft);
    // The split pane's box is in use now.
    assert_eq!(
        route(&main, Some(SECOND), Some(SECOND), Some(SECOND)),
        Route::Draft
    );

    let split = bound(Some(SECOND), SECOND, SECOND);
    assert_eq!(
        route(&split, Some(SECOND), Some(SECOND), Some(SECOND)),
        Route::Caret
    );
    // The open chat's box took the keys back, or the pane closed.
    assert_eq!(route(&split, None, Some(OPEN), Some(SECOND)), Route::Draft);
    assert_eq!(
        route(&split, Some(SECOND), Some(SECOND), None),
        Route::Draft
    );
}

#[test]
fn the_user_hears_why_it_stopped_and_what_was_left_out() {
    let said = |text: &str| Outcome {
        text: text.into(),
        ..Outcome::default()
    };
    assert_eq!(
        notice(&said("مرحبا")),
        None,
        "the text went in: nothing to say"
    );
    assert_eq!(notice(&said("")).as_deref(), Some("No speech was heard."));
    assert_eq!(
        notice(&Outcome {
            skipped: 2,
            uncertain: true,
            ..said("hi")
        })
        .as_deref(),
        Some(
            "2 parts were skipped: no clear speech. Check the dictated text: some of it may be wrong."
        )
    );
    assert_eq!(
        notice(&Outcome {
            stop: Some(Stop::Limit),
            ..said("hi")
        })
        .as_deref(),
        Some("Dictation stops after 5 minutes.")
    );
    assert_eq!(
        notice(&Outcome {
            stop: Some(Stop::Call),
            failed: Some("the microphone could not be opened (busy)".into()),
            ..Outcome::default()
        })
        .as_deref(),
        Some(
            "Dictation stopped: a call started. Dictation failed: the microphone could not be opened (busy)."
        )
    );
    assert_eq!(
        notice(&Outcome {
            cancelled: true,
            ..Outcome::default()
        }),
        None,
        "Esc says nothing"
    );
}

fn conversation(id: &str, kind: ConvKind, title: &str) -> store::ConversationRow {
    store::ConversationRow {
        id: id.into(),
        kind,
        title: title.into(),
        team_id: None,
        team_name: None,
        last_activity_ms: 1,
        last_preview: String::new(),
        unread: false,
        favorite: false,
        read_horizon_ms: 0,
    }
}

/// An offline engine on an in-memory store, with Notes open.
fn engine() -> Arc<Engine> {
    i_slint_backend_testing::init_no_event_loop();
    let window = crate::AppWindow::new().unwrap();
    let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
    let store = store::Store::open_in_memory().unwrap();
    for (id, kind, title) in [
        (OPEN, ConvKind::Notes, "Notes"),
        (OTHER, ConvKind::Group, "Other"),
    ] {
        store
            .upsert_conversation(&conversation(id, kind, title))
            .unwrap();
    }
    let e = Engine::new(
        teams_proto::Client::offline("test").unwrap(),
        store,
        session::Config::default(),
        ui,
        "8:me".into(),
        "Me".into(),
    );
    e.offline.store(true, Ordering::Relaxed);
    e.view.lock().unwrap().current = Some(OPEN.into());
    e
}

#[tokio::test]
async fn after_a_chat_switch_the_text_is_added_to_the_draft_of_the_chat_it_was_said_in() {
    let e = engine();
    e.dispatch(crate::backend::Cmd::DraftEdited("before".into()));
    let b = e.dictation_bound().unwrap();
    assert_eq!(b, bound(None, OPEN, OPEN));
    // Another chat opens while the last part is transcribed.
    e.flush_draft();
    e.view.lock().unwrap().current = Some(OTHER.into());
    e.dictation_deliver(&b, " ثم قال hello ");
    assert_eq!(
        e.stored_draft(OPEN).map(|d| d.text).as_deref(),
        Some("before ثم قال hello")
    );
    assert!(
        e.stored_draft(OTHER).is_none(),
        "never into the chat now open"
    );
}

#[tokio::test]
async fn a_dictation_is_refused_until_speech_to_text_is_set_up() {
    let e = engine();
    e.dictation_cmd(DictationCmd::Toggle);
    assert!(!e.dictating());
    // Esc with nothing running does nothing.
    e.dictation_cmd(DictationCmd::Cancel);
    assert!(!e.dictating());
}

// ---- ElevenLabs: one upload at the stop, Whisper when it fails ----

const RATE: u32 = 48_000;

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

/// 4 s of speech, a 1 s pause and 2 s of speech: two parts for the cutter.
fn two_sentences() -> Heard {
    Heard {
        samples: [speech(4_000), quiet(1_000), speech(2_000)].concat(),
        rate: RATE,
    }
}

/// Every view the panel was given.
#[derive(Default)]
struct Panel(Mutex<Vec<DictationView>>);

impl Panel {
    fn put(&self, v: DictationView) {
        self.0.lock().unwrap().push(v);
    }
    fn lines(&self) -> Vec<(&'static str, i32)> {
        let views = self.0.lock().unwrap();
        views.iter().map(|v| (v.phase, v.progress)).collect()
    }
}

type Sent = Result<String, Failure>;

#[test]
fn the_cloud_text_is_sent_once_as_16k_pcm_and_joined_like_a_dictation() {
    let panel = Panel::default();
    let cancel = AtomicBool::new(false);
    let seen = Mutex::new(Vec::new());
    let upload = |pcm: &[i16], _: &AtomicBool, progress: &(dyn Fn(u8) + Sync)| -> Sent {
        seen.lock().unwrap().push(pcm.len());
        progress(40);
        progress(100);
        Ok("  مرحبا   يا فريق\n the meeting ".into())
    };
    let heard = Heard {
        samples: vec![2.0; ms(1_000)],
        rate: RATE,
    };
    let out = finish(&heard, &cancel, &|v| panel.put(v), &upload, &mut |_| {
        panic!("no fallback after a good answer")
    });
    assert_eq!(out.text, "مرحبا يا فريق the meeting");
    assert!(out.elevenlabs && out.cloud.is_none() && !out.whisper_tried && !out.cancelled);
    assert_eq!(notice(&out), None, "the text went in: nothing to say");
    // One second at 16 kHz, one upload.
    assert_eq!(*seen.lock().unwrap(), [16_000]);
    // The panel: uploading with the percent, then transcribing.
    assert_eq!(
        panel.lines(),
        [("uploading", 0), ("uploading", 40), ("transcribing", 100)]
    );
    assert!(out.upload_ms.is_some() && out.text_ms.is_some());
}

#[test]
fn samples_beyond_full_scale_are_clamped_not_wrapped() {
    let cancel = AtomicBool::new(false);
    let got = Mutex::new(Vec::new());
    let upload = |pcm: &[i16], _: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent {
        *got.lock().unwrap() = pcm.to_vec();
        Ok("x".into())
    };
    let heard = Heard {
        samples: [vec![2.0; ms(500)], vec![-2.0; ms(500)]].concat(),
        rate: RATE,
    };
    finish(&heard, &cancel, &|_| {}, &upload, &mut |_| None);
    let pcm = got.lock().unwrap();
    // Away from the jump between the halves and from both ends.
    assert_eq!((pcm[4_000], pcm[12_000]), (i16::MAX, -i16::MAX));
}

#[test]
fn a_recording_too_short_to_hold_a_word_is_not_sent() {
    let cancel = AtomicBool::new(false);
    let upload =
        |_: &[i16], _: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent { panic!("nothing to send") };
    let heard = Heard {
        samples: vec![0.3; ms(100)],
        rate: RATE,
    };
    let out = finish(&heard, &cancel, &|_| {}, &upload, &mut |_| None);
    assert_eq!(notice(&out).as_deref(), Some("No speech was heard."));
}

/// What a scripted helper says to its part, and the sizes of the parts it was fed.
struct Fake {
    says: &'static str,
    fed: Arc<Mutex<Vec<usize>>>,
    events: VecDeque<Event>,
}

impl Process for Fake {
    fn feed(&mut self, pcm16k: Vec<f32>) {
        self.fed.lock().unwrap().push(pcm16k.len());
        self.events.push_back(Event::Segment(Segment {
            i: 0,
            t0_ms: 0,
            t1_ms: 2_000,
            text: self.says.to_owned(),
            p: 0.9,
            no_speech: 0.0,
        }));
        self.events.push_back(Event::Done {
            speech_ms: 2_000,
            mean_p: 0.9,
        });
        self.events.push_back(Event::Exited(Some(0)));
    }

    fn next_event(&mut self, _wait: Duration) -> Result<Event, RecvTimeoutError> {
        self.events.pop_front().ok_or(RecvTimeoutError::Timeout)
    }
}

/// A session whose helpers say `texts` in turn, one part each, and the parts they were fed.
fn scripted(texts: Vec<&'static str>) -> (Session, Arc<Mutex<Vec<usize>>>) {
    let fed = Arc::new(Mutex::new(Vec::new()));
    let (f, mut texts) = (fed.clone(), VecDeque::from(texts));
    let spawn: Spawn = Box::new(move |_: &JobSpec| -> Result<Box<dyn Process>, RunError> {
        let says = texts.pop_front().ok_or(RunError::NotFound)?;
        Ok(Box::new(Fake {
            says,
            fed: f.clone(),
            events: VecDeque::from([Event::Ready { load_ms: 10 }]),
        }))
    });
    let spec = JobSpec {
        helper: "helper".into(),
        model: "model".into(),
        vad_model: "vad".into(),
        device: Device::Cpu,
        threads: 2,
        beam_size: None,
    };
    (Session::new(vec![spec], 0.5, spawn), fed)
}

#[test]
fn when_elevenlabs_fails_the_kept_audio_is_cut_and_run_on_whisper_and_the_notice_says_why() {
    let panel = Panel::default();
    let cancel = AtomicBool::new(false);
    let upload =
        |_: &[i16], _: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent { Err(Failure::NoCredit) };
    let (session, fed) = scripted(vec!["hello there", "second part"]);
    let mut session = Some(session);
    let heard = two_sentences();
    let out = finish(&heard, &cancel, &|v| panel.put(v), &upload, &mut |h| {
        Some(whisper_over(
            h,
            session.take().expect("one fallback"),
            &cancel,
            &|v| panel.put(v),
        ))
    });
    assert_eq!(out.text, "hello there second part");
    assert_eq!(out.cloud, Some(Failure::NoCredit));
    assert!(out.whisper_tried && out.failed.is_none() && !out.cancelled);
    // The two parts the cutter made, each resampled to 16 kHz, went to two helpers.
    let fed = fed.lock().unwrap();
    assert_eq!(fed.len(), 2, "{fed:?}");
    assert!(fed.iter().all(|n| *n > 16_000), "{fed:?}");
    assert_eq!(
        notice(&out).as_deref(),
        Some("ElevenLabs: No ElevenLabs credits left. Used Whisper on this computer instead.")
    );
    // The panel went from the upload to Whisper.
    let phases: Vec<_> = panel.lines().into_iter().map(|l| l.0).collect();
    assert_eq!(phases.first(), Some(&"uploading"));
    assert_eq!(phases.last(), Some(&"whisper"));
}

#[test]
fn without_whisper_a_failed_upload_gives_the_reason_and_no_text() {
    let cancel = AtomicBool::new(false);
    let upload =
        |_: &[i16], _: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent { Err(Failure::Offline) };
    let asked = AtomicBool::new(false);
    let out = finish(&two_sentences(), &cancel, &|_| {}, &upload, &mut |_| {
        asked.store(true, Ordering::SeqCst);
        None
    });
    assert!(asked.load(Ordering::SeqCst));
    assert!(out.text.is_empty() && !out.whisper_tried && !out.cancelled);
    assert_eq!(
        notice(&out),
        Some(format!("ElevenLabs: {}", Failure::Offline.text()))
    );
}

#[test]
fn a_whisper_fallback_that_fails_too_says_both() {
    let out = Outcome {
        cloud: Some(Failure::Busy),
        whisper_tried: true,
        failed: Some("no helper program is installed".into()),
        ..Outcome::default()
    };
    assert_eq!(
        notice(&out).as_deref(),
        Some(
            "ElevenLabs: ElevenLabs is busy (rate limit). Try again in a minute. Whisper failed too: no helper program is installed."
        )
    );
}

#[test]
fn esc_during_the_upload_drops_the_request_and_inserts_nothing() {
    let cancel = AtomicBool::new(false);
    let upload = |_: &[i16], cancel: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent {
        // The user pressed Esc; the client stops the request.
        cancel.store(true, Ordering::SeqCst);
        Err(Failure::Cancelled)
    };
    let out = finish(&two_sentences(), &cancel, &|_| {}, &upload, &mut |_| {
        panic!("Esc starts no fallback")
    });
    assert!(out.cancelled && out.text.is_empty() && out.cloud.is_none());
    assert_eq!(notice(&out), None, "Esc says nothing");
}

#[test]
fn esc_just_as_the_text_arrives_still_inserts_nothing() {
    let cancel = AtomicBool::new(false);
    let upload = |_: &[i16], cancel: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent {
        cancel.store(true, Ordering::SeqCst);
        Ok("late".into())
    };
    let out = finish(&two_sentences(), &cancel, &|_| {}, &upload, &mut |_| None);
    assert!(out.cancelled && out.text.is_empty());
}

#[test]
fn esc_while_whisper_runs_after_a_failure_inserts_nothing() {
    let cancel = AtomicBool::new(false);
    let upload =
        |_: &[i16], _: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent { Err(Failure::Server(500)) };
    let (session, _) = scripted(vec!["hello there", "second part"]);
    let mut session = Some(session);
    let out = finish(&two_sentences(), &cancel, &|_| {}, &upload, &mut |h| {
        cancel.store(true, Ordering::SeqCst);
        Some(whisper_over(h, session.take().unwrap(), &cancel, &|_| {}))
    });
    assert!(out.cancelled && out.text.is_empty());
    assert_eq!(notice(&out), None);
}

#[tokio::test]
async fn the_text_of_an_elevenlabs_dictation_goes_into_the_draft_of_the_chat_it_was_said_in() {
    let e = engine();
    e.dispatch(crate::backend::Cmd::DraftEdited("before".into()));
    let b = e.dictation_bound().unwrap();
    e.flush_draft();
    e.view.lock().unwrap().current = Some(OTHER.into());
    e.dictation.lock().unwrap().live = Some(Live::default());
    let cancel = AtomicBool::new(false);
    let upload = |_: &[i16], _: &AtomicBool, _: &(dyn Fn(u8) + Sync)| -> Sent {
        Ok("بعد ذلك hello".into())
    };
    let out = finish(&two_sentences(), &cancel, &|_| {}, &upload, &mut |_| None);
    e.dictation_end(&b, out);
    assert_eq!(
        e.stored_draft(OPEN).map(|d| d.text).as_deref(),
        Some("before بعد ذلك hello")
    );
    assert!(!e.dictating(), "the dictation is over");
}

#[tokio::test]
async fn the_engine_is_known_to_dictation_once_the_key_and_preferences_were_read() {
    let e = engine();
    assert_eq!(e.stt_engine_now(), None, "not read yet");
    e.stt_load().await;
    assert_eq!(e.stt_engine_now(), Some(SttEngine::Whisper));
}

#[tokio::test]
async fn the_upload_goes_to_the_saved_host_with_the_key_and_gives_the_text() {
    let server = Server::start(|_| reply("200 OK", ANSWER));
    let e = engine();
    e.test_set_cloud(Cloud::loopback(server.port));
    e.test_choose_elevenlabs(KEY, HOSTS[0]);
    assert_eq!(e.stt_engine_now(), Some(SttEngine::ElevenLabs));
    let cancel = AtomicBool::new(false);
    let seen = Mutex::new(Vec::new());
    let text = e
        .dictation_upload(&[100i16; 16_000], &cancel, &|p| {
            seen.lock().unwrap().push(p)
        })
        .await
        .unwrap();
    assert!(
        text.contains("response") && text.contains("Deploy"),
        "{text}"
    );
    assert_eq!(seen.lock().unwrap().last(), Some(&100));
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "no host search: the host was saved");
    assert_eq!(requests[0].path, "/v1/speech-to-text");
    assert_eq!(requests[0].host, HOSTS[0]);
}

#[tokio::test]
async fn out_of_credits_is_the_failure_and_the_next_dictation_goes_to_whisper() {
    let server = Server::start(|_| reply("402 Payment Required", NO_CREDITS));
    let e = engine();
    e.test_set_cloud(Cloud::loopback(server.port));
    e.test_choose_elevenlabs(KEY, HOSTS[0]);
    let cancel = AtomicBool::new(false);
    let got = e.dictation_upload(&[0i16; 16_000], &cancel, &|_| {}).await;
    assert_eq!(got, Err(Failure::NoCredit));
    // The cool-off is the shared client's: `cloud_ready` is off until it ends.
    assert_eq!(e.speech_cloud().cooling(), Some(Failure::NoCredit));
}
