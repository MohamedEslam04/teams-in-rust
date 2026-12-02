//! UI-thread side of dictation in the message box: fills `DictationStore` (the panel above the
//! text) and wires its callbacks to `Cmd::Dictation`. The text itself goes in through
//! `UiHandle::insert_dictation` (src/ui.rs), next to the inline images.

use crate::backend::{Cmd, DictationCmd};
use crate::ui_api::{DictationView, UiHandle};
use crate::{AppWindow, DictationStore};
use slint::ComponentHandle;
use tokio::sync::mpsc::UnboundedSender;

impl UiHandle {
    /// What the dictation panel shows; `DictationView::default()` hides it.
    pub fn dictation(&self, v: DictationView) {
        self.run(move |w: AppWindow| {
            let s = w.global::<DictationStore>();
            s.set_state(v.state.into());
            s.set_phase(v.phase.into());
            s.set_progress(v.progress);
            s.set_elapsed_ms(v.elapsed_ms);
            s.set_level(v.level);
            s.set_preview(v.preview.into());
            s.set_uncertain(v.uncertain);
            s.set_left(v.left);
            // The pop-out window's box shows the same panel while it is the box in use.
            super::popout::mirror_dictation(&w);
        });
    }
}

/// Connects the store's callbacks to the engine.
pub fn wire(window: &AppWindow, tx: UnboundedSender<Cmd>) {
    let store = window.global::<DictationStore>();
    {
        let tx = tx.clone();
        store.on_toggle(move || {
            let _ = tx.send(Cmd::Dictation(DictationCmd::Toggle));
        });
    }
    store.on_cancel(move || {
        let _ = tx.send(Cmd::Dictation(DictationCmd::Cancel));
    });
}
