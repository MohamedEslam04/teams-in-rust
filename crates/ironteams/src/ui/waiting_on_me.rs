//! UI-thread side of "Waiting on me": fills the `WaitingStore` global (the chip next to Catch up
//! and its list, `ui/organisms/waiting.slint`).

use super::{UiHandle, model, rgb};
use crate::backend::WaitingData;
use crate::{AppWindow, WaitingRow, WaitingStore};
use slint::ComponentHandle;

/// One row of the list.
pub fn row(d: WaitingData) -> WaitingRow {
    WaitingRow {
        conversation_id: d.conversation_id.into(),
        message_id: d.message_id.into(),
        channel: d.channel,
        title: d.title.into(),
        sender: d.sender.into(),
        initials: d.initials.into(),
        color: rgb(d.color),
        mention: d.mention,
        hours: d.hours,
        minutes: d.minutes,
        text: d.text.into(),
    }
}

impl UiHandle {
    /// The chats waiting on my reply, the longest waiting first. An empty list hides the chip; a
    /// list left open (after the last Done) says nobody is waiting.
    pub fn waiting(&self, items: Vec<WaitingData>) {
        self.run(move |w: AppWindow| {
            w.global::<WaitingStore>()
                .set_items(model(items.into_iter().map(row).collect()));
        });
    }
}
