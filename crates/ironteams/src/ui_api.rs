//! What the engine needs from the UI thread: the handle it updates the window through, and the
//! view data those updates carry.
//!
//! The engine (`backend`) depends on this module, never on `ui`. The handle's methods are
//! written next to the screens they fill (`impl UiHandle` blocks in `ui` and `ui/*.rs`).

use crate::AppWindow;
use crate::data::Pixels;
use slint::Weak;

/// Thread-safe handle the backend uses to update the window.
#[derive(Clone)]
pub struct UiHandle {
    pub(crate) weak: Weak<AppWindow>,
}

impl UiHandle {
    pub fn new(weak: Weak<AppWindow>) -> Self {
        UiHandle { weak }
    }

    /// Runs `f` on the UI thread. The freeze watchdog knows it by the line that called this
    /// (`support::watchdog::doing`) while it runs.
    #[track_caller]
    pub(crate) fn run(&self, f: impl FnOnce(AppWindow) + Send + 'static) {
        // Tests drive the window on their own thread without an event loop.
        #[cfg(test)]
        if let Some(w) = self.weak.upgrade() {
            return f(w);
        }
        let at = std::panic::Location::caller();
        let _ = self.weak.upgrade_in_event_loop(move |w| {
            let _doing = crate::support::watchdog::doing(at);
            f(w)
        });
    }
}

/// What the player shows: the message playing or paused, and where it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerView {
    pub key: String,
    pub playing: bool,
    pub position_ms: i32,
    pub loading_key: String,
    pub speed: f32,
}

/// What the recorder bar shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecorderView {
    /// "idle" | "starting" | "recording" | "paused" | "sending"
    pub state: &'static str,
    pub elapsed_ms: i32,
    pub levels: Vec<f32>,
    pub preview_playing: bool,
    pub preview_ms: i32,
    pub problem: String,
}

/// What the dictation panel in the message box shows (`backend/dictation.rs`).
#[derive(Debug, Clone, PartialEq)]
pub struct DictationView {
    /// "idle" | "starting" | "listening" | "finishing"
    pub state: &'static str,
    /// What the stop is waiting for: "listening", then with ElevenLabs "uploading" (`progress`)
    /// and "transcribing", or "whisper" (the fallback on this computer); empty before the stop
    /// with Whisper (`left` parts).
    pub phase: &'static str,
    /// The upload's percent while `phase` is "uploading".
    pub progress: i32,
    pub elapsed_ms: i32,
    /// The microphone's level, 0.0 to 1.0.
    pub level: f32,
    /// What was understood so far: shown in the panel, not yet in the box.
    pub preview: String,
    /// Some of it may be wrong (`stt::dictation::Keep::Low`).
    pub uncertain: bool,
    /// Parts still being turned into text.
    pub left: i32,
}

impl Default for DictationView {
    fn default() -> DictationView {
        DictationView {
            state: "idle",
            phase: "",
            progress: 0,
            elapsed_ms: 0,
            level: 0.0,
            preview: String::new(),
            uncertain: false,
            left: 0,
        }
    }
}

/// What Settings > Speech to text shows (`backend/speech_install.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpeechView {
    /// The headline: "Supported", "Not supported", "Downloading… 40%", "Ready"…
    pub status: String,
    /// What the headline means: the reason, the speed, the error.
    pub detail: String,
    /// The download's percent; -1 shows no bar.
    pub progress: i32,
    /// A download or a speed test runs.
    pub busy: bool,
    /// Every file is in place (the helper, the model and the VAD model).
    pub installed: bool,
    pub can_download: bool,
    pub transcript_count: i32,
    /// The engine in use: "whisper" or "elevenlabs" (ElevenLabs only while a key is saved).
    pub engine: String,
    /// An ElevenLabs key is in the system keyring. The key itself never reaches the page.
    pub key_saved: bool,
    /// The key's status line: "Key saved", or why a save or removal failed. Empty for none.
    pub key_status: String,
    /// The key is being written to, or removed from, the keyring.
    pub key_busy: bool,
    /// The first switch to ElevenLabs waits for the notice to be accepted.
    pub notice_needed: bool,
}

/// One picture: packed 8-bit RGB, `width * height * 3` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// What the recorder shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClipView {
    /// "idle" | "opening" | "ready" | "recording" | "stopping" | "recorded"
    pub state: &'static str,
    pub elapsed_ms: i32,
    pub limit_ms: i32,
    /// The live camera picture, or the take's first picture.
    pub picture: Option<Picture>,
    pub can_record: bool,
    pub problem: String,
}

/// One message as the card shows it.
pub struct Toast {
    pub conversation: String,
    /// Where a reply goes (the chat, or a channel message's thread).
    pub target: String,
    /// The message, for the quick reactions.
    pub message: String,
    pub title: String,
    /// "Name:" in a group chat, empty in a 1:1 chat.
    pub sender: String,
    pub text: String,
    pub initials: String,
    pub color: u32,
    pub avatar: Option<Pixels>,
    pub meeting: bool,
    pub can_reply: bool,
    pub can_mute: bool,
    pub rtl_title: bool,
    pub rtl_text: bool,
}

/// One bubble of the open chat: client message id, "Sending on …", the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledData {
    pub id: String,
    pub label: String,
    pub text: String,
}
