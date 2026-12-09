//! Asking where and in which format to save a file: the format menu, then the Save dialog.
//!
//! A file with more than one offered format (`convert::offered`: audio, pictures) first shows the
//! small "Save as" menu in the window; the user's pick (`MediaCmd::SaveFormat`, sent by
//! `SaveFormatStore.pick`) opens the native Save dialog with that format's extension in the name.
//! Cancelling the menu or the dialog saves nothing. Every other file goes straight to the dialog.

use super::Engine;
use crate::support::save_as::{self, Pick};
use std::sync::Arc;

impl Engine {
    /// The menu's labels for `name`, or `None` when the file has only its original format.
    fn format_choices(name: &str) -> Option<Vec<String>> {
        let formats = convert::offered(name);
        (formats.len() > 1).then(|| formats.iter().map(|f| f.label().to_string()).collect())
    }

    /// The format to save `name` in: `Original` at once for a file with no choice, else the one
    /// picked in the menu (`None` when the menu is cancelled or replaced by a newer one).
    pub(crate) async fn pick_format(&self, name: &str) -> Option<convert::Format> {
        let Some(labels) = Self::format_choices(name) else {
            return Some(convert::Format::Original);
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        // Before the first wait: a newer menu drops this sender, which cancels the older ask.
        *self.save_pick.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        self.ui.save_format_menu(name.to_string(), labels);
        rx.await.ok().flatten()
    }

    /// The menu's answer (`MediaCmd::SaveFormat`): a label from the menu, or `""` for a cancel.
    pub(super) fn save_format_picked(&self, label: &str) {
        let waiting = self
            .save_pick
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(tx) = waiting {
            let _ = tx.send(convert::Format::from_label(label));
        }
    }

    /// Where and in which format to save `name`: the format menu when the file has a choice, then
    /// the Save dialog. `None` when either is cancelled.
    pub(super) async fn ask_save(self: &Arc<Self>, name: &str) -> Option<Pick> {
        let format = self.pick_format(name).await?;
        save_as::ask_in(name, format).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_is_offered_only_for_a_file_with_a_choice() {
        let labels = |n: &str| Engine::format_choices(n);
        assert_eq!(
            labels("AUD-1.m4a"),
            Some(vec!["Original".into(), "MP3".into(), "WAV".into()])
        );
        assert_eq!(
            labels("a.png"),
            Some(vec!["Original".into(), "JPG".into(), "WebP".into()])
        );
        assert_eq!(
            labels("a.gif"),
            Some(vec![
                "Original".into(),
                "PNG".into(),
                "JPG".into(),
                "WebP".into()
            ])
        );
        for none in ["clip.mp4", "report.docx", "bundle.zip", "noext"] {
            assert_eq!(labels(none), None, "{none}");
        }
    }
}
