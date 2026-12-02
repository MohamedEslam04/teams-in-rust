//! UI-thread side of voice messages: fills `VoiceStore` (the player in chat rows) and
//! `VoiceRecStore` (the recorder in the composer), and wires their callbacks to `Cmd::Voice`; a
//! row's Transcribe and Cancel go to `Cmd::Speech`.

use super::{MESSAGES, UiHandle, model};
use crate::backend::{Cmd, SpeechCmd, VoiceCmd};
use crate::ui_api::{PlayerView, RecorderView};
use crate::{AppWindow, VoiceRecStore, VoiceStore};
use slint::{ComponentHandle, Model};
use std::{cell::RefCell, collections::HashSet};
use tokio::sync::mpsc::UnboundedSender;

thread_local! {
    /// The voice messages whose reader picked Teams' transcript over Whisper's (D7c), by key. In
    /// memory only: a row drawn again keeps the pick, a restart forgets it.
    static TEAMS_PICKED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

/// The reader picked Teams' transcript of `key`.
pub(super) fn teams_picked(key: &str) -> bool {
    TEAMS_PICKED.with(|p| p.borrow().contains(key))
}

/// Wires what the UI thread answers by itself: the switch between a message's two transcripts.
pub fn wire_local(window: &AppWindow) {
    window.global::<VoiceStore>().on_pick_text(|key, teams| {
        TEAMS_PICKED.with(|p| {
            let mut p = p.borrow_mut();
            if teams {
                p.insert(key.to_string());
            } else {
                p.remove(key.as_str());
            }
        });
        // The rows showing the message take the pick now; a row built later reads the set.
        MESSAGES.with(|cell| {
            let cell = cell.borrow();
            let Some(rows) = cell.as_ref() else { return };
            for row in rows.iter() {
                for (j, mut v) in row.voices.iter().enumerate() {
                    if v.key == key && v.show_teams != teams {
                        v.show_teams = teams;
                        row.voices.set_row_data(j, v);
                    }
                }
            }
        });
    });
}

impl UiHandle {
    pub fn voice_player(&self, v: PlayerView) {
        self.run(move |w: AppWindow| {
            let s = w.global::<VoiceStore>();
            s.set_key(v.key.into());
            s.set_playing(v.playing);
            s.set_position_ms(v.position_ms);
            s.set_loading_key(v.loading_key.into());
            s.set_speed(v.speed);
        });
    }

    /// Speech to text is installed: the rows offer Transcribe instead of "Set up transcription".
    pub fn speech_installed(&self, installed: bool) {
        self.run(move |w: AppWindow| {
            w.global::<VoiceStore>().set_stt_installed(installed);
            super::popout::mirror(&w);
        });
    }

    /// ElevenLabs is the chosen engine and a key is saved: the rows offer Transcribe without
    /// Whisper, and "Transcribe again with ElevenLabs" under a Whisper text.
    pub fn speech_cloud(&self, cloud: bool) {
        self.run(move |w: AppWindow| {
            w.global::<VoiceStore>().set_stt_cloud(cloud);
        });
    }

    pub fn voice_recorder(&self, v: RecorderView) {
        self.run(move |w: AppWindow| {
            let s = w.global::<VoiceRecStore>();
            s.set_state(v.state.into());
            s.set_elapsed_ms(v.elapsed_ms);
            s.set_levels(model(v.levels));
            s.set_preview_playing(v.preview_playing);
            s.set_preview_ms(v.preview_ms);
            s.set_problem(v.problem.into());
            // The pop-out's box draws the recorder while it is the box in use.
            super::popout::mirror(&w);
        });
    }
}

/// Connects the two stores' callbacks to the backend.
pub fn wire(window: &AppWindow, tx: UnboundedSender<Cmd>) {
    let player = window.global::<VoiceStore>();
    {
        let tx = tx.clone();
        player.on_transcribe(move |key, url| {
            let _ = tx.send(Cmd::Speech(SpeechCmd::Transcribe {
                key: key.into(),
                url: url.into(),
            }));
        });
    }
    {
        let tx = tx.clone();
        player.on_transcribe_again(move |key, url| {
            let _ = tx.send(Cmd::Speech(SpeechCmd::TranscribeAgain {
                key: key.into(),
                url: url.into(),
            }));
        });
    }
    {
        let tx = tx.clone();
        player.on_cancel_transcribe(move |key| {
            let _ = tx.send(Cmd::Speech(SpeechCmd::CancelJob { key: key.into() }));
        });
    }
    let send = move |c: VoiceCmd| {
        let _ = tx.send(Cmd::Voice(c));
    };
    {
        let send = send.clone();
        player.on_toggle(move |key, url| send(VoiceCmd::Toggle(key.into(), url.into())));
    }
    {
        let send = send.clone();
        player.on_seek(move |key, url, f| send(VoiceCmd::Seek(key.into(), url.into(), f)));
    }
    {
        let send = send.clone();
        player.on_cycle_speed(move || send(VoiceCmd::CycleSpeed));
    }
    let rec = window.global::<VoiceRecStore>();
    let on = |f: fn() -> VoiceCmd| {
        let send = send.clone();
        move || send(f())
    };
    rec.on_start(on(|| VoiceCmd::RecordStart));
    rec.on_pause(on(|| VoiceCmd::RecordPause));
    rec.on_resume(on(|| VoiceCmd::RecordResume));
    rec.on_discard(on(|| VoiceCmd::RecordDiscard));
    rec.on_send(on(|| VoiceCmd::RecordSend));
    rec.on_preview_toggle(on(|| VoiceCmd::PreviewToggle));
    {
        let send = send.clone();
        rec.on_preview_seek(move |f| send(VoiceCmd::PreviewSeek(f)));
    }
}
