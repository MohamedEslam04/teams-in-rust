//! The call's chat beside the stage, engine side: the chat of the call that runs (a meeting's, a
//! group call's group chat, a 1:1 call's 1:1 chat) shows in the call window's panel through the
//! split view's path (`extras.rs`, `Second::Call`); while the panel is closed, the Chat button
//! counts the messages from others that came ([`UnreadBadge`]) and the newest shows as a toast.
//! Logs say which chat (a shortened id) and never a message's text.

use super::extras::Second;
use crate::backend::Engine;
use crate::backend::call::short_id;
use std::sync::Arc;

/// The newest messages the badge looks at.
const BADGE_ROWS: usize = 30;
/// A message composed this long before we joined still counts (the clocks may differ).
const SKEW_MS: i64 = 5_000;
/// A toast shows this much of the text.
const TOAST_CHARS: usize = 120;

/// One message, as the badge sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Arrival {
    pub id: String,
    /// We wrote it (on any device).
    pub mine: bool,
    pub at_ms: i64,
    /// A person's message: not an event ("joined the meeting", a recording), not deleted.
    pub chat: bool,
    pub name: String,
    pub html: String,
}

/// The Chat button's badge for the call's chat: messages from others that came since the panel
/// was last open (or since we joined), and the newest of them once for the toast.
#[derive(Debug, Clone, Default)]
pub(crate) struct UnreadBadge {
    conv: Option<String>,
    /// Messages composed after this count.
    since_ms: i64,
    /// The message the last toast showed.
    toasted: Option<String>,
}

impl UnreadBadge {
    /// The call's chat is `conv` (none: no call runs), joined at `joined_ms`: a new chat counts
    /// from then. True when it changed.
    pub fn watch(&mut self, conv: Option<&str>, joined_ms: i64) -> bool {
        if self.conv.as_deref() == conv {
            return false;
        }
        *self = UnreadBadge {
            conv: conv.map(str::to_owned),
            since_ms: joined_ms.saturating_sub(SKEW_MS),
            toasted: None,
        };
        true
    }

    /// The panel showed `rows` (oldest first): they are read.
    pub fn seen(&mut self, rows: &[Arrival]) {
        if let Some(newest) = rows.iter().map(|a| a.at_ms).max() {
            self.since_ms = self.since_ms.max(newest);
        }
    }

    /// How many of `rows` (oldest first) are unread, and the newest of them when no toast showed
    /// it yet.
    pub fn count(&mut self, rows: &[Arrival]) -> (usize, Option<Arrival>) {
        let fresh: Vec<&Arrival> = rows
            .iter()
            .filter(|a| a.chat && !a.mine && a.at_ms > self.since_ms)
            .collect();
        let newest = fresh
            .last()
            .copied()
            .filter(|a| self.toasted.as_deref() != Some(a.id.as_str()))
            .cloned();
        if let Some(a) = &newest {
            self.toasted = Some(a.id.clone());
        }
        (fresh.len(), newest)
    }
}

/// A chat id shortened for the log (`19:…NzQ1Mj`).
fn short_conv(conv: &str) -> String {
    short_id(conv.split('@').next().unwrap_or(conv))
}

/// The toast's line: the start of the message's text, on one line.
fn toast_text(html: &str) -> String {
    let text = ::render::plain_text(&::render::parse_teams_html(html)).replace('\n', " ");
    let text = text.trim();
    if text.chars().count() > TOAST_CHARS {
        let cut: String = text.chars().take(TOAST_CHARS).collect();
        format!("{}…", cut.trim_end())
    } else {
        text.to_owned()
    }
}

impl Engine {
    /// The newest messages of `conv`, as the badge sees them.
    fn arrivals(&self, conv: &str) -> Vec<Arrival> {
        let rows = self
            .store
            .lock()
            .unwrap()
            .messages_before(conv, None, BADGE_ROWS)
            .unwrap_or_default();
        rows.into_iter()
            .map(|r| Arrival {
                mine: r.sender_mri == self.me,
                chat: !r.deleted
                    && (r.message_type == "Text" || r.message_type.starts_with("RichText")),
                id: r.id,
                at_ms: r.compose_ms,
                name: r.sender_name,
                html: r.content_html,
            })
            .collect()
    }

    /// The call window's Chat button: shows the chat of the call that runs beside the stage.
    pub(super) async fn call_chat_open(self: &Arc<Self>, conv: &str) -> anyhow::Result<()> {
        let running = self.calls.running_chat().map(|(c, _)| c);
        if conv.is_empty() || running.as_deref() != Some(conv) {
            return Ok(());
        }
        tracing::info!(chat = %short_conv(conv), "call chat: panel opened");
        self.second_open(conv, Second::Call).await
    }

    /// The panel closed: what it showed is read.
    pub(super) fn call_chat_close(self: &Arc<Self>) {
        let Some(conv) = self.media.lock().unwrap().call_chat.clone() else {
            self.ui.call_chat_close(false);
            return;
        };
        tracing::info!(chat = %short_conv(&conv), "call chat: panel closed");
        let rows = self.arrivals(&conv);
        self.media.lock().unwrap().call_badge.seen(&rows);
        self.second_close(Second::Call);
    }

    /// After a render: the panel's rows while it is open, else the Chat button's badge. A call
    /// that ended (or moved to another chat) takes its panel with it.
    pub(in crate::backend) fn render_call_chat(self: &Arc<Self>) {
        let running = self.calls.running_chat();
        let conv = running.as_ref().map(|(c, _)| c.clone());
        let joined = running.map_or(0, |(_, at)| at);
        let (gone, open) = {
            let mut media = self.media.lock().unwrap();
            let gone = media.call_chat.is_some() && media.call_chat != conv;
            media.call_badge.watch(conv.as_deref(), joined);
            (gone, media.call_chat.is_some())
        };
        if gone {
            self.second_close(Second::Call);
            self.ui.call_chat_close(true);
            return;
        }
        if open {
            self.render_second(Second::Call);
            return;
        }
        let Some(conv) = conv else {
            return;
        };
        let rows = self.arrivals(&conv);
        let (unread, newest) = self.media.lock().unwrap().call_badge.count(&rows);
        let toast = newest.map(|a| (a.name, toast_text(&a.html)));
        self.ui.call_chat_badge(unread, toast);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, at_ms: i64, mine: bool) -> Arrival {
        Arrival {
            id: id.into(),
            mine,
            at_ms,
            chat: true,
            name: "Ada".into(),
            html: "<p>hi</p>".into(),
        }
    }

    #[test]
    fn messages_from_others_since_we_joined_count_once_each_toast() {
        let mut b = UnreadBadge::default();
        assert!(b.watch(Some("19:a@thread.v2"), 100_000));
        assert!(!b.watch(Some("19:a@thread.v2"), 900_000), "the same chat");
        let mut rows = vec![msg("old", 10_000, false), msg("1", 99_000, false)];
        let (n, toast) = b.count(&rows);
        assert_eq!(n, 1, "only what came after joining (less the clock slack)");
        assert_eq!(toast.unwrap().id, "1");
        assert_eq!(b.count(&rows), (1, None), "the toast shows once");
        rows.push(msg("mine", 120_000, true));
        let mut event = msg("joined", 121_000, false);
        event.chat = false;
        rows.push(event);
        assert_eq!(b.count(&rows), (1, None), "ours and events do not count");
        rows.push(msg("2", 130_000, false));
        let (n, toast) = b.count(&rows);
        assert_eq!(n, 2);
        assert_eq!(toast.unwrap().id, "2");
    }

    #[test]
    fn what_the_panel_showed_is_read_and_a_new_call_starts_over() {
        let mut b = UnreadBadge::default();
        b.watch(Some("19:a@thread.v2"), 0);
        let rows = vec![msg("1", 50_000, false), msg("2", 60_000, false)];
        assert_eq!(b.count(&rows).0, 2);
        b.seen(&rows);
        assert_eq!(b.count(&rows), (0, None));
        let more = [rows.clone(), vec![msg("3", 70_000, false)]].concat();
        assert_eq!(b.count(&more).0, 1);
        assert!(b.watch(None, 0), "the call ended");
        assert!(b.watch(Some("19:b@thread.v2"), 200_000));
        assert_eq!(
            b.count(&more),
            (0, None),
            "the new call's chat counts from its join"
        );
    }

    #[test]
    fn the_toast_is_one_short_line_and_the_log_names_no_chat_in_full() {
        assert_eq!(toast_text("<p>Hello<br>there</p>"), "Hello there");
        let long = format!("<p>{}</p>", "a".repeat(300));
        let t = toast_text(&long);
        assert_eq!(t.chars().count(), TOAST_CHARS + 1);
        assert!(t.ends_with('…'));
        let short = short_conv("19:meeting_NzQ1MjExYzQt@thread.v2");
        assert!(!short.contains("thread.v2") && short.len() < 16, "{short}");
    }
}
