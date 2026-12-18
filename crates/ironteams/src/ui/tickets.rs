//! UI-thread side of Settings › Chats › Ticket links: fills the `TicketLinkStore` global with the
//! learned prefix-to-workspace pairs and sends its Remove to the engine.

use super::{UiHandle, model};
use crate::backend::Cmd;
use crate::backend::settings::SettingsCmd;
use crate::{AppWindow, TicketLinkRow, TicketLinkStore};
use slint::ComponentHandle;
use tokio::sync::mpsc::UnboundedSender;

impl UiHandle {
    /// The learned pairs, by prefix.
    pub fn ticket_links(&self, rows: Vec<render::TicketRow>) {
        self.run(move |w: AppWindow| {
            let s = w.global::<TicketLinkStore>();
            s.set_conflicts(rows.iter().any(|r| r.conflict));
            s.set_rows(model(
                rows.into_iter()
                    .map(|r| TicketLinkRow {
                        prefix: r.prefix.into(),
                        workspace: r.workspace.into(),
                        seen: r.seen.to_string().into(),
                        conflict: r.conflict,
                    })
                    .collect(),
            ));
        });
    }
}

/// Connects Remove to the engine.
pub fn install(w: &AppWindow, tx: UnboundedSender<Cmd>) {
    w.global::<TicketLinkStore>()
        .on_remove(move |prefix, workspace| {
            let _ = tx.send(Cmd::Settings(SettingsCmd::RemoveTicketLink(
                prefix.to_string(),
                workspace.to_string(),
            )));
        });
}
