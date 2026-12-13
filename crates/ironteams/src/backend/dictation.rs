//! Dictation in the message box: Ctrl+Shift+S or the composer's dictation button starts it, the
//! same again stops it, Esc throws it away (docs/designs/speech-to-text.md, "Dictation"). Off
//! unless Settings > Speech to text turns it on (the UI shows neither the button nor the key).
//!
//! A session is one blocking task. It opens the microphone (`voice::Recorder`), reads the new
//! audio every [`TICK`] (`take_new`), cuts it at the user's pauses (`stt::dictation::Cutter`),
//! resamples each part to 16 kHz and runs it on a helper that loaded its model while the user was
//! speaking (`stt::dictation::Session`; the helper is unchanged). The panel shows the level, the
//! time and the text so far; the text goes into the message box once, when the user stops and the
//! last part is done. It is never sent.
//!
//! - One dictation at a time, bound to the box and chat it started in ([`Bound`]). Its text goes
//!   in at the cursor of that box while it is the box in use and still shows that chat; otherwise
//!   it is added to the end of that chat's draft ([`route`]), never to another chat. When the box
//!   stops showing the chat (another chat opened, the pane closed) the dictation stops as if the
//!   user had stopped it.
//! - The Whisper slot: while dictation runs no voice message transcript starts, and a running one
//!   stops and goes back to the front of the queue (`speech_hold_for_dictation`). The speed test
//!   and the download refuse to start, and dictation refuses while they run.
//! - The microphone: dictation is refused during a voice message recording or an open video clip
//!   recorder, and those are refused while it runs. A call does not stop it: the recorder opens
//!   the microphone next to the call's, the call is muted while it listens and unmuted when it
//!   stops (`Engine::call_mic_hold`/`call_mic_release`), and its helper gets the fewer threads of
//!   a job during a call.
//! - Privacy: the audio stays in memory (the recorder, the parts, the helpers' pipes) and is never
//!   written; the text is only in the panel, then in the draft. The log has timings and counts.
//! - At most [`LIMIT`]; then it stops by itself and says so.
//! - ElevenLabs (docs/designs/elevenlabs-stt.md, "5. Dictation"): with it chosen and a key saved,
//!   dictation does not need Whisper installed. Listening only records (the audio stays in
//!   memory); the stop sends the whole recording in one upload and the text comes back. If that
//!   fails and Whisper is installed, the kept audio goes through the session above instead. The
//!   cloud path is in `cloud.rs`.

use super::Engine;
use super::cloud_stt::Failure;
use super::speech_install::{self, Layout};
use crate::ui_api::DictationView;
use appearance::general::SttEngine;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use stt::dictation::{Cutter, Session, Spare, Stats};
use stt::pins::Build;
use stt::runner::{self, JobSpec};
use stt::speed;

mod cloud;

/// Commands of the composer's dictation button and keys (`DictationStore`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictationCmd {
    /// The button or Ctrl+Shift+S: start, or stop listening (the text goes in once the last part
    /// is done).
    Toggle,
    /// Esc: stop and throw away what was heard.
    Cancel,
}

/// The longest dictation.
const LIMIT: Duration = Duration::from_secs(5 * 60);
/// How often a session reads the microphone and draws the panel.
const TICK: Duration = Duration::from_millis(100);
/// How long a session waits for a transcript job it stopped to end before loading its model.
const HANDOVER: Duration = Duration::from_secs(5);
/// The speed a part's deadline assumes while no speed test has measured one (as in `speech`).
const UNMEASURED_SPEED: f32 = 4.0;

/// Why a voice message or a video clip cannot record now.
pub(super) const MIC_TAKEN: &str = "Dictation is using the microphone: stop it first.";
/// Said when a voice message or a dictation mutes the call.
pub(super) const CALL_MUTED: &str =
    "Your call is muted while you record. It unmutes when you finish.";
const NOT_SET_UP: &str = "Set up speech to text first: Settings > Speech to text.";
const VOICE_BUSY: &str = "A voice message is being recorded: send or delete it first.";
const CLIP_BUSY: &str = "The video clip recorder has the microphone: close it first.";
const SETUP_BUSY: &str = "Wait for the speech download or the speed test to finish.";

/// What decides whether a dictation may start.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Facts {
    pub installed: bool,
    /// ElevenLabs is the engine (a key is saved) and not cooling off after a failure.
    pub cloud_ready: bool,
    pub recording_voice: bool,
    pub clip_open: bool,
    /// A download or the speed test runs.
    pub setup_running: bool,
}

/// Why a dictation cannot start, as the notice says it; `None` when it can.
pub(super) fn refuse(f: Facts) -> Option<&'static str> {
    if !(f.installed || f.cloud_ready) {
        Some(NOT_SET_UP)
    } else if f.recording_voice {
        Some(VOICE_BUSY)
    } else if f.clip_open {
        Some(CLIP_BUSY)
    } else if f.setup_running {
        Some(SETUP_BUSY)
    } else {
        None
    }
}

/// The message box a dictation started in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bound {
    /// `None`: the open chat's box; `Some(chat)`: the box of that chat in the split pane, the
    /// pop-out window or the call window's chat panel, or the channel thread panel's box of that
    /// thread (`View.compose_to`).
    pub to: Option<String>,
    /// Where that box sent then (`box_target_locked`): the chat, or the open thread.
    pub target: String,
    /// The chat whose draft the text belongs to.
    pub conv: String,
}

/// How the text reaches the draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Route {
    /// In at the cursor of the box (`UiHandle::insert_dictation`).
    Caret,
    /// At the end of the chat's draft, stored and shown by a box that holds that chat.
    Draft,
}

/// The cursor is used only in the box the dictation started in, while it is the box in use
/// (`in_use`, as `View.compose_to`) and sends where it did (`target_now`). A second chat's box
/// takes it at its cursor only in the main window's split pane or the call window's chat panel
/// (`with_caret`, the chat that box shows): the pop-out has no dictation yet.
pub(super) fn route(
    bound: &Bound,
    in_use: Option<&str>,
    target_now: Option<&str>,
    with_caret: Option<&str>,
) -> Route {
    let same_box = bound.to.as_deref() == in_use && target_now == Some(bound.target.as_str());
    let caret_here = match &bound.to {
        None => true,
        Some(c) => with_caret == Some(c.as_str()),
    };
    if same_box && caret_here {
        Route::Caret
    } else {
        Route::Draft
    }
}

/// Why a session stopped listening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    /// The button or Ctrl+Shift+S.
    User,
    Limit,
    /// Its box no longer shows the chat.
    BoxGone,
    /// The microphone stopped (unplugged): what was heard so far is kept.
    MicLost,
}

/// How a session ended.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub text: String,
    pub uncertain: bool,
    pub skipped: u32,
    pub failed: Option<String>,
    pub cancelled: bool,
    pub stop: Option<Stop>,
    pub stats: Stats,
    /// How long the microphone listened.
    pub heard_ms: u64,
    /// ElevenLabs was the engine of this dictation.
    pub elevenlabs: bool,
    /// Why ElevenLabs gave no text (`Cancelled` is `cancelled`, not this).
    pub cloud: Option<Failure>,
    /// After that failure the kept audio went through Whisper.
    pub whisper_tried: bool,
    /// From the stop to the end of the upload, then to the text.
    pub upload_ms: Option<u64>,
    pub text_ms: Option<u64>,
}

/// What the user is told when a session ends: why it stopped early, what went wrong or was left
/// out. `None` when the text simply went in.
pub(super) fn notice(o: &Outcome) -> Option<String> {
    if o.cancelled {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    if o.stop == Some(Stop::Limit) {
        lines.push("Dictation stops after 5 minutes.".into());
    }
    if o.stop == Some(Stop::MicLost) {
        lines.push(voice::MIC_STOPPED.into());
    }
    if let Some(f) = o.cloud {
        lines.push(match (o.whisper_tried, &o.failed) {
            (false, _) => f.text().to_owned(),
            (true, None) => super::speech::fallback_note(f),
            (true, Some(why)) => format!("{} Whisper failed too: {why}.", f.text()),
        });
    }
    // With a reason for ElevenLabs' failure and no Whisper text, the reason is all there is to say.
    let reason_only = o.cloud.is_some() && (!o.whisper_tried || o.failed.is_some());
    if !reason_only {
        if let Some(why) = &o.failed {
            lines.push(format!("Dictation failed: {why}."));
        } else if o.text.is_empty() {
            lines.push("No speech was heard.".into());
        } else {
            match o.skipped {
                0 => {}
                1 => lines.push("1 part was skipped: no clear speech.".into()),
                n => lines.push(format!("{n} parts were skipped: no clear speech.")),
            }
            if o.uncertain {
                lines.push("Check the dictated text: some of it may be wrong.".into());
            }
        }
    }
    (!lines.is_empty()).then(|| lines.join(" "))
}

/// The engine's dictation state (`Engine.dictation`).
#[derive(Default)]
pub(super) struct State {
    live: Option<Live>,
}

/// The running session's signals.
#[derive(Clone, Default)]
struct Live {
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

#[cfg(feature = "calls")]
fn in_call(e: &Engine) -> bool {
    e.calls.in_call()
}

#[cfg(not(feature = "calls"))]
fn in_call(_: &Engine) -> bool {
    false
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl Engine {
    /// Run inline (`dispatch`): only flags change, and a Cancel right after a Toggle sees it.
    pub(super) fn dictation_cmd(self: &Arc<Self>, c: DictationCmd) {
        match c {
            DictationCmd::Toggle => self.dictation_toggle(),
            DictationCmd::Cancel => self.dictation_cancel(),
        }
    }

    /// A dictation runs: from the key press until its text is in.
    pub(super) fn dictating(&self) -> bool {
        self.dictation.lock().unwrap().live.is_some()
    }

    /// Quitting: what was heard is thrown away and the helpers are killed.
    pub(super) fn dictation_quit(&self) {
        self.dictation_cancel();
    }

    fn dictation_cancel(&self) {
        if let Some(live) = &self.dictation.lock().unwrap().live {
            live.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn dictation_toggle(self: &Arc<Self>) {
        if let Some(live) = &self.dictation.lock().unwrap().live {
            live.stop.store(true, Ordering::SeqCst);
            return;
        }
        // Which engine dictates is known once the key and the preferences were read (the first
        // use of the run reads them off the async threads).
        match self.stt_engine_now() {
            Some(engine) => self.dictation_start(engine),
            None => {
                let e = self.clone();
                tokio::spawn(async move {
                    let engine = e.stt_engine().await;
                    e.dictation_start(engine);
                });
            }
        }
    }

    fn dictation_start(self: &Arc<Self>, engine: SttEngine) {
        let cloud_ready =
            engine == SttEngine::ElevenLabs && self.speech_cloud().cooling().is_none();
        let facts = Facts {
            installed: self.speech_installed(),
            cloud_ready,
            recording_voice: self.voice_recording(),
            clip_open: self.clip_busy(),
            setup_running: speech_install::setup_running(),
        };
        if let Some(why) = refuse(facts) {
            self.ui.info(why.into());
            if why == NOT_SET_UP {
                // The button and the key lead to where it is set up.
                self.ui.show_settings("speech");
            }
            return;
        }
        let Some(bound) = self.dictation_bound() else {
            return;
        };
        // Whisper's files: needed for a Whisper dictation and for the fallback.
        let layout = self.speech_layout().filter(|_| facts.installed);
        if !cloud_ready && layout.is_none() {
            return;
        }
        let live = Live::default();
        {
            let mut st = self.dictation.lock().unwrap();
            if st.live.is_some() {
                return;
            }
            st.live = Some(live.clone());
        }
        if !cloud_ready {
            self.speech_hold_for_dictation();
        }
        self.call_mic_hold();
        self.ui.dictation(DictationView {
            state: "starting",
            ..DictationView::default()
        });
        tracing::info!(
            second_box = bound.to.is_some(),
            elevenlabs = cloud_ready,
            "dictation: starting"
        );
        let e = self.clone();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let outcome = match (cloud_ready, layout) {
                (true, layout) => e.dictation_cloud_session(&runtime, layout, &bound, &live),
                (false, Some(layout)) => e.dictation_session(&layout, &bound, &live),
                (false, None) => Outcome::default(),
            };
            e.dictation_end(&bound, outcome);
        });
    }

    /// The message box in use now, where a dictation started now goes.
    pub(crate) fn dictation_bound(&self) -> Option<Bound> {
        let v = self.view.lock().unwrap();
        let to = v.compose_to.clone();
        let target = self.box_target_locked(&v, to.as_deref())?;
        let conv = v.compose_conv()?;
        Some(Bound { to, target, conv })
    }

    /// The box a dictation started in still shows its chat.
    fn dictation_box_shows(&self, bound: &Bound) -> bool {
        match &bound.to {
            None => {
                let v = self.view.lock().unwrap();
                self.box_target_locked(&v, None).as_deref() == Some(bound.target.as_str())
            }
            Some(c) => {
                self.split_conv().as_deref() == Some(c.as_str())
                    || self.popout_conv().as_deref() == Some(c.as_str())
                    || self.call_chat_conv().as_deref() == Some(c.as_str())
                    || self.thread_box_open().as_deref() == Some(c.as_str())
            }
        }
    }

    /// Why the session should stop listening now, if it should.
    fn dictation_stop(&self, heard: Duration, bound: &Bound, live: &Live) -> Option<Stop> {
        if live.stop.load(Ordering::SeqCst) {
            Some(Stop::User)
        } else if heard >= LIMIT {
            Some(Stop::Limit)
        } else if !self.dictation_box_shows(bound) {
            Some(Stop::BoxGone)
        } else {
            None
        }
    }

    /// The helper's specs (the pick, then the CPU) and its speed, for a session on `layout`.
    fn dictation_specs(&self, layout: &Layout) -> Result<(Vec<JobSpec>, f32), String> {
        let builds: Vec<Build> = [Build::Cpu, Build::Vulkan, Build::Metal]
            .into_iter()
            .filter(|b| layout.helper(*b).is_file())
            .collect();
        let choice = speed::load_choice(&layout.models());
        // A session loads the model once for minutes of speech: the pick for long audio.
        let Some(plan) = super::speech::plan(choice.as_ref(), u64::MAX, &builds) else {
            return Err("no helper program is installed".into());
        };
        let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
        // During a call the helper leaves the call its share of the CPU.
        let threads = runner::threads_for(logical, in_call(self));
        let speed = choice
            .as_ref()
            .map_or(UNMEASURED_SPEED, |c| c.secs_per_30s / 30.0);
        tracing::info!(threads, pick = ?plan.first, "dictation: the helper starts");
        let specs = std::iter::once(plan.first)
            .chain(plan.retry)
            .map(|p| super::speech::spec(layout, p, threads))
            .collect();
        Ok((specs, speed))
    }

    /// A transcript job told to stop ends before a second model loads.
    fn dictation_handover(&self, live: &Live) {
        let handover = Instant::now() + HANDOVER;
        while self.speech_job_running()
            && Instant::now() < handover
            && !live.cancel.load(Ordering::SeqCst)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// One session, from the model load to the last part's text (blocking).
    fn dictation_session(self: &Arc<Self>, layout: &Layout, bound: &Bound, live: &Live) -> Outcome {
        let failed = |why: String| Outcome {
            failed: Some(why),
            ..Outcome::default()
        };
        let (specs, speed) = match self.dictation_specs(layout) {
            Ok(x) => x,
            Err(why) => return failed(why),
        };
        self.dictation_handover(live);
        let mut session = Session::new(specs, speed, Box::new(Spare::start));
        // The model loads while the microphone opens.
        session.tick(Duration::ZERO);
        let prefs = super::voice_messages::chosen_devices();
        let recorder = match voice::Recorder::start(
            prefs.microphone.as_deref(),
            voice::denoise_wanted(&prefs),
        ) {
            Ok(r) => r,
            Err(err) => return failed(format!("the microphone could not be opened ({err})")),
        };
        self.dictation_listen(session, recorder, bound, live)
    }

    /// Reads the microphone into the session until the user stops, then waits for the last part.
    fn dictation_listen(
        &self,
        mut session: Session,
        recorder: voice::Recorder,
        bound: &Bound,
        live: &Live,
    ) -> Outcome {
        let mut recorder = Some(recorder);
        let mut cutter: Option<(Cutter, u32)> = None;
        let mut stop = None;
        let mut heard = Duration::ZERO;
        loop {
            if live.cancel.load(Ordering::SeqCst) {
                return Outcome {
                    cancelled: true,
                    stats: session.stats().clone(),
                    heard_ms: millis(heard),
                    ..Outcome::default()
                };
            }
            let mut level = 0.0;
            if let Some(rec) = recorder.take() {
                heard = rec.elapsed();
                let why = self
                    .dictation_stop(heard, bound, live)
                    .or_else(|| rec.failed().then_some(Stop::MicLost));
                // Stopping closes the microphone; what it heard last still counts.
                let fresh = if why.is_some() {
                    let last = rec.finish().unwrap_or_default();
                    self.call_mic_release();
                    last
                } else {
                    let fresh = rec.take_new();
                    recorder = Some(rec);
                    fresh
                };
                level = voice::peaks(&fresh, 1).first().copied().unwrap_or(0.0);
                if cutter.is_none() && fresh.sample_rate > 0 {
                    cutter = Some((Cutter::new(fresh.sample_rate), fresh.sample_rate));
                }
                if let Some((c, rate)) = cutter.as_mut() {
                    for part in c.push(&fresh.samples) {
                        session.part(stt::audio::to_16k(&part, *rate));
                    }
                    if why.is_some()
                        && let Some(part) = c.flush()
                    {
                        session.part(stt::audio::to_16k(&part, *rate));
                    }
                }
                if let Some(why) = why {
                    tracing::info!(
                        ?why,
                        heard_ms = millis(heard),
                        "dictation: stopped listening"
                    );
                    session.stop();
                    stop = Some(why);
                }
            }
            session.tick(TICK);
            self.ui.dictation(DictationView {
                state: if recorder.is_some() {
                    "listening"
                } else {
                    "finishing"
                },
                phase: if recorder.is_some() { "listening" } else { "" },
                progress: 0,
                elapsed_ms: i32::try_from(heard.as_millis()).unwrap_or(i32::MAX),
                level,
                preview: session.text(),
                uncertain: session.uncertain(),
                left: i32::try_from(session.left()).unwrap_or(i32::MAX),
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
            cancelled: false,
            stop,
            stats: session.stats().clone(),
            heard_ms: millis(heard),
            ..Outcome::default()
        }
    }

    /// A session ended (blocking): the text goes in, the user hears what went wrong, and the
    /// Whisper slot is free again.
    fn dictation_end(self: &Arc<Self>, bound: &Bound, o: Outcome) {
        // Cancelled or failed before the stop: the call gets its microphone back here.
        self.call_mic_release();
        let st = &o.stats;
        tracing::info!(
            engine = if o.elevenlabs { "elevenlabs" } else { "whisper" },
            cloud_failure = ?o.cloud,
            whisper_fallback = o.whisper_tried,
            upload_ms = ?o.upload_ms,
            stop_to_text_ms = ?o.text_ms,
            cancelled = o.cancelled,
            stop = ?o.stop,
            heard_ms = o.heard_ms,
            load_ms = ?st.load_ms,
            parts = st.parts.len(),
            part_audio_and_work_ms = ?st.parts,
            stop_to_done_ms = ?st.stop_to_done_ms,
            skipped = o.skipped,
            failed = o.failed.is_some(),
            "dictation: ended"
        );
        if !o.cancelled && !o.text.is_empty() {
            self.dictation_deliver(bound, &o.text);
        }
        if let Some(n) = notice(&o) {
            self.ui.info(n);
        }
        self.dictation.lock().unwrap().live = None;
        self.ui.dictation(DictationView::default());
        self.speech_release_from_dictation();
    }

    /// Puts `text` where the dictation of `bound` belongs ([`route`]).
    pub(crate) fn dictation_deliver(&self, bound: &Bound, text: &str) {
        // The thread panel's box: its text is the panel's only (no stored draft), so the words go
        // into it while the panel shows that thread, at its cursor or, while another box is in
        // use, at its end (`UiHandle::insert_dictation`).
        if let Some(c) = bound
            .to
            .as_deref()
            .filter(|c| super::channels::is_thread_box(c))
        {
            if self.thread_box_open().as_deref() == Some(c) {
                self.ui.insert_dictation(text.to_owned(), bound.to.clone());
            }
            return;
        }
        // The second boxes that take the words at their cursor: the split pane's and the call
        // window's chat panel's.
        let with_caret = [self.split_conv(), self.call_chat_conv()]
            .into_iter()
            .flatten()
            .find(|c| bound.to.as_deref() == Some(c.as_str()));
        let r = {
            let v = self.view.lock().unwrap();
            let target_now = self.box_target_locked(&v, bound.to.as_deref());
            route(
                bound,
                v.compose_to.as_deref(),
                target_now.as_deref(),
                with_caret.as_deref(),
            )
        };
        match r {
            Route::Caret => self.ui.insert_dictation(text.to_owned(), bound.to.clone()),
            Route::Draft => self.dictation_to_draft(&bound.conv, text),
        }
    }

    /// Adds `text` to the end of the draft of `conv`: stored, and put in a box that shows that
    /// chat.
    fn dictation_to_draft(&self, conv: &str, text: &str) {
        // A box's text not written yet goes first, so the text is added to the newest draft.
        self.flush_draft();
        let (old, reply) = match self.store.lock().unwrap().draft(conv) {
            Ok(Some(d)) => (d.text, d.reply_to),
            Ok(None) => (String::new(), None),
            Err(err) => {
                tracing::warn!(%err, "dictation: could not read the draft");
                (String::new(), None)
            }
        };
        let (new, _) = crate::support::dictation_text::insert(&old, old.len(), text);
        let saved = self
            .store
            .lock()
            .unwrap()
            .set_draft(conv, &new, reply.as_deref());
        if let Err(err) = saved {
            tracing::warn!(%err, "dictation: could not save the draft");
        }
        let main = {
            let mut v = self.view.lock().unwrap();
            if v.draft_conv.as_deref() == Some(conv) {
                v.draft_text = new.clone();
            }
            v.current.as_deref() == Some(conv) && v.thread_root.is_none() && v.editing.is_none()
        };
        if main {
            self.ui.set_draft(new.clone());
        }
        if self.split_conv().as_deref() == Some(conv)
            || self.popout_conv().as_deref() == Some(conv)
            || self.call_chat_conv().as_deref() == Some(conv)
        {
            self.ui.second_draft(conv.to_owned(), new);
        }
        self.mark(|d| d.chats = true);
    }
}

#[cfg(test)]
mod tests;
