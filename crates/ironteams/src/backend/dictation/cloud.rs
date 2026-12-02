//! Dictation with ElevenLabs (docs/designs/elevenlabs-stt.md, "5. Dictation"; the session of
//! `dictation.rs` is the Whisper one).
//!
//! - **Listening only records.** No helper starts and no model loads: the recorder's samples are
//!   kept in memory ([`Heard`], at the recorder's rate, at most [`super::LIMIT`] of them) and
//!   never written to disk. The panel shows the time and the level as always.
//! - **One upload at the stop** ([`finish`]): the whole recording is resampled once, turned into
//!   16-bit PCM and sent with `Cloud::transcribe`; the panel shows "uploading" with the percent,
//!   then "transcribing". Esc sets the cancel flag: the request is dropped, nothing is inserted.
//! - **Fallback**: on a failure with Whisper installed, the kept audio goes through the Whisper
//!   session ([`whisper_over`]: `Cutter`, then `Session` on `Spare::start`); `notice` says why
//!   ElevenLabs was not used. Without Whisper only the reason is said, and the audio is dropped.
//!
//! [`finish`] and [`whisper_over`] take the upload, the panel and the session as arguments, so the
//! tests run them with no network and scripted helper processes.

use super::{Bound, Failure, Live, Outcome, Stop, TICK, millis};
use crate::backend::Engine;
use crate::backend::cloud_stt::Audio;
use crate::backend::speech_install::Layout;
use crate::ui_api::DictationView;
use appearance::GeneralPrefs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use stt::dictation::{Cutter, Session, Spare};
use tokio::runtime::Handle;

/// A recording shorter than this is not sent: there is nothing to hear.
const MIN_AUDIO_MS: u64 = 300;

/// What the microphone heard, kept in memory until the text is in.
#[derive(Debug, Default)]
pub(super) struct Heard {
    pub samples: Vec<f32>,
    pub rate: u32,
}

impl Heard {
    fn ms(&self) -> u64 {
        if self.rate == 0 {
            0
        } else {
            self.samples.len() as u64 * 1000 / u64::from(self.rate)
        }
    }
}

/// Where the panel's views go.
pub(super) type Panel<'a> = &'a (dyn Fn(DictationView) + Sync);

/// One upload: the 16 kHz samples, the cancel flag and the progress callback (percent); the text,
/// or why there is none.
pub(super) type Upload<'a> =
    &'a dyn Fn(&[i16], &AtomicBool, &(dyn Fn(u8) + Sync)) -> Result<String, Failure>;

/// The panel after the stop.
fn view(phase: &'static str, progress: i32) -> DictationView {
    DictationView {
        state: "finishing",
        phase,
        progress,
        ..DictationView::default()
    }
}

/// 16 kHz mono, as 16-bit samples.
fn to_pcm16(heard: &Heard) -> Vec<i16> {
    stt::audio::to_16k(&heard.samples, heard.rate)
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        .collect()
}

/// The stop: sends the recording and gives the session's outcome. `whisper` runs the fallback on
/// the kept audio; it gives `None` when Whisper is not installed.
pub(super) fn finish(
    heard: &Heard,
    cancel: &AtomicBool,
    panel: Panel<'_>,
    upload: Upload<'_>,
    whisper: &mut dyn FnMut(&Heard) -> Option<Outcome>,
) -> Outcome {
    let begun = Instant::now();
    let mut out = Outcome {
        elevenlabs: true,
        heard_ms: heard.ms(),
        ..Outcome::default()
    };
    // Too short to hold a word: the usual "No speech was heard.", nothing sent.
    if out.heard_ms < MIN_AUDIO_MS {
        return out;
    }
    let pcm = to_pcm16(heard);
    panel(view("uploading", 0));
    let sent_ms = AtomicU64::new(0);
    let progress = |p: u8| {
        if p >= 100 {
            let at = millis(begun.elapsed()).max(1);
            let _ = sent_ms.compare_exchange(0, at, Ordering::SeqCst, Ordering::SeqCst);
            panel(view("transcribing", 100));
        } else {
            panel(view("uploading", i32::from(p)));
        }
    };
    let result = upload(&pcm, cancel, &progress);
    drop(pcm);
    out.upload_ms = Some(sent_ms.load(Ordering::SeqCst)).filter(|ms| *ms > 0);
    match result {
        Ok(text) => out.text = stt::dictation::join([text.as_str()]),
        Err(Failure::Cancelled) => out.cancelled = true,
        Err(why) => {
            out.cloud = Some(why);
            if !cancel.load(Ordering::SeqCst) {
                panel(view("whisper", 0));
                if let Some(w) = whisper(heard) {
                    out.whisper_tried = true;
                    out.text = w.text;
                    out.uncertain = w.uncertain;
                    out.skipped = w.skipped;
                    out.failed = w.failed;
                    out.cancelled = w.cancelled;
                    out.stats = w.stats;
                }
            }
        }
    }
    if cancel.load(Ordering::SeqCst) {
        out.cancelled = true;
        out.text.clear();
    }
    out.text_ms = Some(millis(begun.elapsed()));
    out
}

/// The kept audio through a Whisper session: cut at the pauses as a live Whisper dictation would
/// (in the recorder's 100 ms pieces), each part resampled, then waits for every part. The panel
/// shows the text so far.
pub(super) fn whisper_over(
    heard: &Heard,
    mut session: Session,
    cancel: &AtomicBool,
    panel: Panel<'_>,
) -> Outcome {
    if heard.rate > 0 {
        let mut cutter = Cutter::new(heard.rate);
        let piece = (heard.rate / 10).max(1) as usize;
        for samples in heard.samples.chunks(piece) {
            for part in cutter.push(samples) {
                session.part(stt::audio::to_16k(&part, heard.rate));
            }
        }
        if let Some(part) = cutter.flush() {
            session.part(stt::audio::to_16k(&part, heard.rate));
        }
    }
    session.stop();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Outcome {
                cancelled: true,
                stats: session.stats().clone(),
                ..Outcome::default()
            };
        }
        session.tick(TICK);
        panel(DictationView {
            preview: session.text(),
            uncertain: session.uncertain(),
            left: i32::try_from(session.left()).unwrap_or(i32::MAX),
            ..view("whisper", 0)
        });
        if session.finished() {
            break;
        }
    }
    Outcome {
        text: session.text(),
        uncertain: session.uncertain(),
        skipped: session.skipped(),
        failed: session.failed().map(str::to_owned),
        stats: session.stats().clone(),
        ..Outcome::default()
    }
}

impl Engine {
    /// One ElevenLabs dictation (blocking): records until the user stops, then sends the
    /// recording. `layout` is Whisper's files when it is installed (the fallback).
    pub(super) fn dictation_cloud_session(
        self: &Arc<Self>,
        runtime: &Handle,
        layout: Option<Layout>,
        bound: &Bound,
        live: &Live,
    ) -> Outcome {
        let mic = crate::backend::voice_messages::chosen_devices().microphone;
        let recorder = match voice::Recorder::start(mic.as_deref()) {
            Ok(r) => r,
            Err(err) => {
                return Outcome {
                    elevenlabs: true,
                    failed: Some(format!("the microphone could not be opened ({err})")),
                    ..Outcome::default()
                };
            }
        };
        let Some((heard, stop)) = self.dictation_record(recorder, bound, live) else {
            return Outcome {
                elevenlabs: true,
                cancelled: true,
                ..Outcome::default()
            };
        };
        tracing::info!(
            ?stop,
            heard_ms = heard.ms(),
            "dictation: stopped listening (ElevenLabs)"
        );
        let panel = |v: DictationView| self.ui.dictation(v);
        let upload = |pcm: &[i16], cancel: &AtomicBool, progress: &(dyn Fn(u8) + Sync)| {
            runtime.block_on(self.dictation_upload(pcm, cancel, progress))
        };
        let mut whisper = |h: &Heard| self.dictation_whisper(layout.as_ref()?, live, h, &panel);
        let mut out = finish(&heard, &live.cancel, &panel, &upload, &mut whisper);
        out.stop = Some(stop);
        out
    }

    /// Reads the microphone into memory until the user stops (or the limit, a call, the box
    /// going); `None` when Esc threw it away.
    fn dictation_record(
        &self,
        recorder: voice::Recorder,
        bound: &Bound,
        live: &Live,
    ) -> Option<(Heard, Stop)> {
        let mut recorder = Some(recorder);
        let mut heard = Heard::default();
        loop {
            if live.cancel.load(Ordering::SeqCst) {
                return None;
            }
            let mut level = 0.0;
            let mut elapsed = Duration::ZERO;
            let mut stopped = None;
            if let Some(rec) = recorder.take() {
                elapsed = rec.elapsed();
                let why = self.dictation_stop(elapsed, bound, live);
                // Stopping closes the microphone; what it heard last still counts.
                let fresh = if why.is_some() {
                    rec.finish().unwrap_or_default()
                } else {
                    let fresh = rec.take_new();
                    recorder = Some(rec);
                    fresh
                };
                level = voice::peaks(&fresh, 1).first().copied().unwrap_or(0.0);
                if fresh.sample_rate > 0 {
                    heard.rate = fresh.sample_rate;
                }
                heard.samples.extend_from_slice(&fresh.samples);
                stopped = why;
            }
            if let Some(why) = stopped {
                return Some((heard, why));
            }
            self.ui.dictation(DictationView {
                state: "listening",
                phase: "listening",
                elapsed_ms: i32::try_from(elapsed.as_millis()).unwrap_or(i32::MAX),
                level,
                ..DictationView::default()
            });
            std::thread::sleep(TICK);
        }
    }

    /// The fallback: the kept audio on this computer's Whisper. `None` when it is not installed.
    fn dictation_whisper(
        &self,
        layout: Option<&Layout>,
        live: &Live,
        heard: &Heard,
        panel: Panel<'_>,
    ) -> Option<Outcome> {
        let layout = layout?;
        self.speech_hold_for_dictation();
        let (specs, speed) = match Self::dictation_specs(layout) {
            Ok(x) => x,
            Err(why) => {
                return Some(Outcome {
                    failed: Some(why),
                    ..Outcome::default()
                });
            }
        };
        self.dictation_handover(live);
        let session = Session::new(specs, speed, Box::new(Spare::start));
        Some(whisper_over(heard, session, &live.cancel, panel))
    }

    /// Sends `pcm` (16 kHz mono) to ElevenLabs with the saved key, on the saved host (found and
    /// saved first when there is none); the text, or why there is none.
    async fn dictation_upload(
        self: &Arc<Self>,
        pcm: &[i16],
        cancel: &AtomicBool,
        progress: &(dyn Fn(u8) + Sync),
    ) -> Result<String, Failure> {
        let Some(key) = self.stt_key().await else {
            return Err(Failure::BadKey);
        };
        let cloud = self.cloud();
        let host = match self.dictation_host() {
            Some(h) => h,
            None => {
                let found = cloud.find_host(&key).await?;
                self.dictation_save_host(&found);
                found
            }
        };
        let answer = cloud
            .transcribe(&key, &host, Audio::Pcm16(pcm), cancel, progress)
            .await?;
        if answer.host != host {
            self.dictation_save_host(&answer.host);
        }
        Ok(answer.text)
    }

    /// The host `general.json` names for the key, if one was found before.
    fn dictation_host(&self) -> Option<String> {
        let path = self.stt_prefs_path()?;
        GeneralPrefs::load_from(&path)
            .elevenlabs_host
            .filter(|h| !h.is_empty())
    }

    fn dictation_save_host(&self, host: &str) {
        let Some(path) = self.stt_prefs_path() else {
            return;
        };
        let mut prefs = GeneralPrefs::load_from(&path);
        prefs.elevenlabs_host = Some(host.to_owned());
        if let Err(err) = prefs.save_to(&path) {
            tracing::warn!(%err, "dictation: could not save the ElevenLabs host");
        }
    }
}
