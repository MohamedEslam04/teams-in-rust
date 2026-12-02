//! Per-chat drafts: the unsent text and reply target are written to the store shortly after an
//! edit, and put back in the composer when the chat is opened again (also after a restart). The
//! split pane's and the pop-out window's boxes keep drafts of their own chats the same way: the
//! draft is that of the box in use (`View.compose_to`).

use super::Engine;
use crate::support::inline_images;
use std::sync::Arc;
use std::time::Duration;
use store::MessageRow;

/// How long the composer must be quiet before the draft is written to the database.
const DEBOUNCE: Duration = Duration::from_millis(500);

/// Plain-text quote of a message for the reply bar.
pub(super) fn reply_preview(r: &MessageRow) -> String {
    ::render::plain_text(&::render::parse_teams_html(&r.content_html))
        .chars()
        .take(120)
        .collect()
}

impl Engine {
    /// The text of the message box in use changed. Edits to a sent message and thread replies
    /// are not drafts.
    pub(super) fn draft_edited(self: &Arc<Self>, text: String) {
        self.prune_mentions(&text);
        let (conv, other) = {
            let v = self.view.lock().unwrap();
            // While a sent message is edited its editor reports its text too: never a draft.
            if v.editing.is_some() || (v.compose_to.is_none() && v.thread_root.is_some()) {
                return;
            }
            let Some(conv) = v.compose_conv() else {
                return;
            };
            let other = v.draft_dirty && v.draft_conv.as_deref() != Some(conv.as_str());
            (conv, other)
        };
        // Another box's text not written yet goes first, before this one takes its place.
        if other {
            self.flush_draft();
        }
        {
            let mut v = self.view.lock().unwrap();
            v.draft_conv = Some(conv);
            v.draft_text = text;
        }
        self.schedule_draft_save();
    }

    /// Puts `text` back in a message box (`to` as in `send_from`) when what was sent from it could
    /// not go out, and keeps it as the draft of its chat `conv`.
    pub(super) fn put_back_draft(self: &Arc<Self>, to: Option<&str>, conv: &str, text: String) {
        // The thread panel's box keeps its text in the panel only: it is no stored draft.
        if let Some(c) = to.filter(|c| super::channels::is_thread_box(c)) {
            self.ui.second_draft(c.to_owned(), text);
            return;
        }
        {
            let mut v = self.view.lock().unwrap();
            v.draft_conv = Some(conv.to_owned());
            v.draft_text = text.clone();
        }
        match to {
            Some(c) => self.ui.second_draft(c.to_owned(), text),
            None => self.ui.set_draft(text),
        }
        self.schedule_draft_save();
    }

    /// Marks the draft (text or reply target) as changed and writes it after a pause.
    pub(super) fn schedule_draft_save(self: &Arc<Self>) {
        let generation = {
            let mut v = self.view.lock().unwrap();
            if v.draft_conv.is_none() {
                return;
            }
            v.draft_dirty = true;
            v.draft_gen += 1;
            v.draft_gen
        };
        let e = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(DEBOUNCE).await;
            if e.view.lock().unwrap().draft_gen == generation {
                e.flush_draft();
            }
        });
    }

    /// Writes a changed draft to the store now. Empty text deletes it.
    pub(super) fn flush_draft(&self) {
        let (conv, text, reply) = {
            let mut v = self.view.lock().unwrap();
            if !v.draft_dirty {
                return;
            }
            v.draft_dirty = false;
            let Some(conv) = v.draft_conv.clone() else {
                return;
            };
            // The reply bar is the open chat's box's.
            let reply = (v.current.as_ref() == Some(&conv))
                .then(|| v.reply_to.as_ref().map(|r| r.id.clone()))
                .flatten();
            (conv, v.draft_text.clone(), reply)
        };
        let saved = self
            .store
            .lock()
            .unwrap()
            .set_draft(&conv, &text, reply.as_deref());
        if let Err(err) = saved {
            tracing::warn!(%err, "saving draft failed");
        }
        self.mark(|d| d.chats = true);
    }

    /// Forgets the draft of `conv` after its text was sent.
    pub(super) fn clear_draft(&self, conv: &str) {
        {
            let mut v = self.view.lock().unwrap();
            // A pending write of another chat's draft still happens.
            if v.draft_conv.as_deref().is_none_or(|c| c == conv) {
                v.draft_text.clear();
                v.draft_dirty = false;
                v.draft_gen += 1;
            }
        }
        if let Err(err) = self.store.lock().unwrap().set_draft(conv, "", None) {
            tracing::warn!(%err, "clearing draft failed");
        }
        self.mark(|d| d.chats = true);
    }

    /// The stored draft text of `conv`, without the lines of images that are no longer in memory.
    pub(super) fn stored_draft_text(&self, conv: &str) -> String {
        let draft = self.store.lock().unwrap().draft(conv).ok().flatten();
        let text = draft.map(|d| d.text).unwrap_or_default();
        let live = self.inline_slots(conv);
        inline_images::drop_dead(&text, |s| live.contains(&s))
    }

    /// Puts the stored draft of `conv` (the new current chat) in the composer.
    pub(super) fn restore_draft(&self, conv: &str) {
        let (draft, reply) = {
            let st = self.store.lock().unwrap();
            let draft = st.draft(conv).ok().flatten();
            let reply = draft
                .as_ref()
                .and_then(|d| d.reply_to.as_deref())
                .and_then(|id| st.message(id).ok().flatten());
            (draft, reply)
        };
        let text = draft.map(|d| d.text).unwrap_or_default();
        // The images placed in the text live in memory: after a restart their lines are dropped.
        let live = self.inline_slots(conv);
        let text = inline_images::drop_dead(&text, |s| live.contains(&s));
        {
            let mut v = self.view.lock().unwrap();
            v.draft_text = text.clone();
            v.draft_conv = Some(conv.to_owned());
            v.draft_dirty = false;
            v.reply_to = reply.clone();
        }
        self.ui.set_draft(text);
        match reply {
            Some(r) => self
                .ui
                .reply_bar(self.sender_display_name(&r), reply_preview(&r), false),
            None => self.ui.reply_bar(String::new(), String::new(), false),
        }
    }

    #[cfg(test)]
    pub(crate) fn stored_draft(&self, conv: &str) -> Option<store::Draft> {
        self.store.lock().unwrap().draft(conv).unwrap()
    }

    #[cfg(test)]
    pub(crate) fn latest_message_id(&self, conv: &str) -> Option<String> {
        let rows = self
            .store
            .lock()
            .unwrap()
            .messages_before(conv, None, 1)
            .unwrap();
        rows.last().map(|m| m.id.clone())
    }

    #[cfg(test)]
    pub(crate) fn reply_target_id(&self) -> Option<String> {
        self.view
            .lock()
            .unwrap()
            .reply_to
            .as_ref()
            .map(|r| r.id.clone())
    }
}
