//! The send button's "Schedule message": the chat service keeps the message as a scheduled draft
//! and sends it at the chosen time (`teams_proto::scheduled`, from rusty-teams). UNVERIFIED live:
//! on 2026-11-19 the work account answered the drafts endpoints with 404 (no drafts thread) while
//! Teams web offered no "Schedule message"; Teams web offers it now, but the IronTeams calls were not
//! captured against it. A refused schedule puts the text back in the composer and says why.
//!
//! The open chat's waiting messages show at the bottom of the conversation as "Sending on <day>
//! at <time>" with Edit (back into the composer with the same time, the waiting copy cancelled)
//! and Delete. A bubble shows only once the account took the message (the POST answered); the
//! list read afterwards keeps it until the account lists it too. Every outcome is logged (never
//! the text) and every failure shows the red banner.

use super::Engine;
use super::mentions;
use crate::send_options::sending_label;
use crate::ui_api::ScheduledData;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use teams_proto::scheduled::ScheduledMessage;
use teams_proto::time::now_ms;

/// A chat opened again re-reads the account's scheduled list when the last read is this old.
const SCHEDULED_REREAD_MS: i64 = 15_000;

/// Whether the list read at `read_ms` (0 = never) is due for a new read at `now`.
fn scheduled_read_due(read_ms: i64, now: i64, max_age_ms: i64) -> bool {
    read_ms == 0 || now.saturating_sub(read_ms) > max_age_ms
}

/// Commands of the send options (`SendStore.command(name, argument)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduledCmd {
    /// Schedule the composer text for this time (ms since 1970). Argument: `<ms>\t<text>`.
    Schedule { at_ms: i64, text: String },
    /// A waiting message (by client message id) back into the composer, with its time chosen.
    Edit(String),
    /// Cancel a waiting message (by client message id).
    Delete(String),
}

impl ScheduledCmd {
    pub fn parse(name: &str, arg: &str) -> Option<Self> {
        Some(match name {
            "schedule" => {
                let (at, text) = arg.split_once('\t')?;
                ScheduledCmd::Schedule {
                    at_ms: at.parse().ok()?,
                    text: text.to_string(),
                }
            }
            "edit" if !arg.is_empty() => ScheduledCmd::Edit(arg.into()),
            "delete" if !arg.is_empty() => ScheduledCmd::Delete(arg.into()),
            _ => return None,
        })
    }
}

/// The waiting messages of `conv` (still in the future at `now`), soonest first.
pub(super) fn bubbles(list: &[ScheduledMessage], conv: &str, now: i64) -> Vec<ScheduledData> {
    let mut mine: Vec<&ScheduledMessage> = list
        .iter()
        .filter(|m| m.conversation_id == conv && m.send_at_ms > now)
        .collect();
    mine.sort_by_key(|m| m.send_at_ms);
    mine.into_iter()
        .map(|m| ScheduledData {
            id: m.client_message_id.clone(),
            label: sending_label(m.send_at_ms),
            text: ::render::plain_text(&::render::parse_teams_html(&m.html)),
        })
        .collect()
}

/// Why a failed read of the scheduled list is no news (no warning, no banner), when it is not: the
/// account has no drafts thread (404), its service does not have the feature (501 "feature not
/// flighted", or no request at all for a Teams free account), or the session is not refreshed yet.
fn quiet_list_failure(err: &anyhow::Error) -> Option<&'static str> {
    use teams_proto::Error;
    match err.downcast_ref::<Error>()? {
        Error::Status { status: 404, .. } => Some("no drafts thread"),
        Error::Status { status: 501, .. } | Error::NotForPersonal => {
            Some("the account's service has no scheduled messages")
        }
        Error::NotReady => Some("the session is not refreshed yet"),
        _ => None,
    }
}

impl Engine {
    pub(super) async fn scheduled_cmd(self: &Arc<Self>, c: ScheduledCmd) -> anyhow::Result<()> {
        let action = match &c {
            ScheduledCmd::Schedule { .. } => "schedule",
            ScheduledCmd::Edit(_) => "edit",
            ScheduledCmd::Delete(_) => "delete",
        };
        let done = match c {
            ScheduledCmd::Schedule { at_ms, text } => self.schedule(at_ms, text).await,
            ScheduledCmd::Edit(id) => self.edit_scheduled(&id).await,
            ScheduledCmd::Delete(id) => self.delete_scheduled(&id).await,
        };
        if let Err(err) = &done {
            // The error carries the HTTP status and the service's answer.
            tracing::warn!(action, %err, "scheduled message failed");
        }
        done
    }

    /// A failed read of the list: an account without the drafts thread answers 404 (nothing is
    /// scheduled there); a Teams free account's service answers 501 "feature not flighted" (its
    /// client does not even send the request, `NotForPersonal`); a client that has no service
    /// host yet says so (`NotReady`) and the list is read again once the engine is online;
    /// anything else is logged and shown.
    fn scheduled_list_failed(&self, err: &anyhow::Error) {
        if let Some(why) = quiet_list_failure(err) {
            tracing::debug!(%err, "scheduled messages: {why}");
            return;
        }
        tracing::warn!(%err, "scheduled messages list failed");
        if !self.offline_now() {
            self.ui
                .banner(format!("Couldn't load the scheduled messages: {err}"));
        }
    }

    fn offline_now(&self) -> bool {
        self.offline.load(Ordering::Relaxed)
    }

    /// Tests: how many times the account's list was read.
    #[cfg(test)]
    pub(crate) fn test_scheduled_reads(&self) -> u32 {
        self.scheduled_reads.load(Ordering::Relaxed)
    }

    /// A chat was opened: its waiting messages show; the account's list is read once. A chat
    /// opened before the engine is online (a cache-first start, a dropped connection) leaves the
    /// read to [`Engine::chat_online_reads`]: the client may not know its service host yet.
    ///
    /// Messages scheduled elsewhere (the phone, the AI helper's own process) are only in the
    /// account's list, so a chat opened again later reads it again (at most once per
    /// [`SCHEDULED_REREAD_MS`]); until then the list of the first read stayed for the whole session.
    pub(super) fn scheduled_chat_opened(self: &Arc<Self>) {
        self.ui.schedule_choice(None);
        self.push_scheduled();
        if self.connected.load(Ordering::Relaxed) {
            self.load_scheduled(SCHEDULED_REREAD_MS);
        }
    }

    /// Reads the account's list, the first time this is called in the session (not in demo mode).
    pub(super) fn load_scheduled_once(self: &Arc<Self>) {
        self.load_scheduled(i64::MAX);
    }

    /// Reads the account's list when it was not read yet or its last read is older than `max_age_ms`.
    fn load_scheduled(self: &Arc<Self>, max_age_ms: i64) {
        let load = {
            let mut v = self.view.lock().unwrap();
            let now = now_ms();
            let due = scheduled_read_due(v.scheduled_read_ms, now, max_age_ms);
            if due {
                v.scheduled_read_ms = now;
            }
            due
        };
        if load && !self.offline_now() {
            let e = self.clone();
            tokio::spawn(async move {
                if let Err(err) = e.reload_scheduled().await {
                    e.scheduled_list_failed(&err);
                }
            });
        }
    }

    /// Reads the account's list. Messages scheduled here that it does not list yet (the service
    /// lists a new draft a moment after the POST) are kept.
    async fn reload_scheduled(self: &Arc<Self>) -> anyhow::Result<()> {
        #[cfg(test)]
        self.scheduled_reads.fetch_add(1, Ordering::Relaxed);
        let mut list = self.client.scheduled_messages().await?;
        let count = list.len();
        {
            let mut v = self.view.lock().unwrap();
            let now = now_ms();
            let unlisted: Vec<ScheduledMessage> = v
                .scheduled
                .iter()
                .filter(|m| m.id.is_empty() && m.send_at_ms > now)
                .filter(|m| {
                    !list
                        .iter()
                        .any(|x| x.client_message_id == m.client_message_id)
                })
                .cloned()
                .collect();
            list.extend(unlisted);
            v.scheduled = list;
        }
        tracing::info!(count, "scheduled messages listed");
        self.push_scheduled();
        Ok(())
    }

    pub(super) fn push_scheduled(&self) {
        let (list, conv, thread) = {
            let v = self.view.lock().unwrap();
            (
                v.scheduled.clone(),
                v.current.clone(),
                v.thread_root.is_some(),
            )
        };
        let items = match conv {
            Some(c) if !thread => bubbles(&list, &c, now_ms()),
            _ => Vec::new(),
        };
        self.ui.scheduled(items);
    }

    async fn schedule(self: &Arc<Self>, at_ms: i64, text: String) -> anyhow::Result<()> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Ok(());
        }
        // The chat of the message box in use (a second chat's box schedules for its chat).
        let (conv, to, thread) = {
            let v = self.view.lock().unwrap();
            let to = v.compose_to.clone();
            let thread = to.is_none() && v.thread_root.is_some();
            (v.compose_conv(), to, thread)
        };
        let Some(conv) = conv else { return Ok(()) };
        let refuse = |why: &str| {
            // The text goes back to the box, so nothing typed is lost.
            self.put_back_draft(to.as_deref(), &conv, text.clone());
            anyhow::anyhow!("{why}")
        };
        if thread {
            return Err(refuse("Replies can't be scheduled"));
        }
        if at_ms <= now_ms() {
            return Err(refuse("Pick a time in the future"));
        }
        // The thread panel's box schedules a reply in its thread (`innerThreadId` is
        // `<channel>;messageid=<root>`), with the mentions picked in it.
        let prepared = if to.as_deref().is_some_and(super::channels::is_thread_box) {
            mentions::prepare(&text, &self.take_box_mentions(super::channels::THREAD_BOX))
        } else {
            let mut p = self.people.lock().unwrap();
            let prepared = mentions::prepare(&text, &p.entries);
            p.entries.clear();
            prepared
        };
        let html = mentions::finish(
            &::render::markdown_to_composer_html_with_tickets(
                &prepared.text,
                &self.tickets_snapshot(),
            ),
            &prepared,
        );
        let cmid = if self.offline_now() {
            now_ms().to_string()
        } else {
            match self
                .client
                .schedule_message(&conv, &html, &self.my_name, at_ms)
                .await
            {
                Ok(cmid) => cmid,
                Err(err) => {
                    // The time stays chosen too, so Send tries again.
                    self.ui.schedule_choice(Some(at_ms));
                    return Err(refuse(&format!("Couldn't schedule the message: {err}")));
                }
            }
        };
        tracing::info!(at_ms, "message scheduled");
        self.clear_draft(&conv);
        // The answer has no id: it is filled in by the next read of the list.
        self.view.lock().unwrap().scheduled.push(ScheduledMessage {
            id: String::new(),
            conversation_id: conv,
            send_at_ms: at_ms,
            html,
            client_message_id: cmid,
        });
        self.push_scheduled();
        if !self.offline_now()
            && let Err(err) = self.reload_scheduled().await
        {
            self.scheduled_list_failed(&err);
        }
        Ok(())
    }

    fn find_scheduled(&self, cmid: &str) -> anyhow::Result<ScheduledMessage> {
        self.view
            .lock()
            .unwrap()
            .scheduled
            .iter()
            .find(|m| m.client_message_id == cmid)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("That message was already sent"))
    }

    /// Takes the waiting message out of the list and cancels it on the account. Its server id is
    /// looked up first when it was scheduled here and not listed since.
    async fn take_scheduled(self: &Arc<Self>, cmid: &str) -> anyhow::Result<ScheduledMessage> {
        let mut m = self.find_scheduled(cmid)?;
        if !self.offline_now() {
            if m.id.is_empty() {
                self.reload_scheduled().await?;
                m = self.find_scheduled(cmid)?;
            }
            if m.id.is_empty() {
                anyhow::bail!("the account doesn't list it yet, try again in a moment");
            }
            self.client.cancel_scheduled(&m.id).await?;
        }
        self.view
            .lock()
            .unwrap()
            .scheduled
            .retain(|x| x.client_message_id != cmid);
        self.push_scheduled();
        Ok(m)
    }

    async fn delete_scheduled(self: &Arc<Self>, cmid: &str) -> anyhow::Result<()> {
        self.take_scheduled(cmid)
            .await
            .map_err(|e| anyhow::anyhow!("Couldn't delete the scheduled message: {e}"))?;
        tracing::info!("scheduled message cancelled");
        Ok(())
    }

    /// Edit: the waiting copy is cancelled and its text goes back to the composer with its time
    /// chosen again, so Send schedules it anew. The text stays as the chat's draft meanwhile.
    async fn edit_scheduled(self: &Arc<Self>, cmid: &str) -> anyhow::Result<()> {
        let m = self
            .take_scheduled(cmid)
            .await
            .map_err(|e| anyhow::anyhow!("Couldn't edit the scheduled message: {e}"))?;
        tracing::info!("scheduled message back in the composer");
        let text = ::render::plain_text(&::render::parse_teams_html(&m.html));
        // The bubble is the open chat's: its own box takes the text.
        let current = self.view.lock().unwrap().current.clone();
        if let Some(conv) = current {
            self.put_back_draft(None, &conv, text);
        }
        self.ui.schedule_choice(Some(m.send_at_ms));
        self.ui.focus();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn test_scheduled(&self) -> Vec<ScheduledMessage> {
        self.view.lock().unwrap().scheduled.clone()
    }

    /// As if the account's list had just been read.
    #[cfg(test)]
    pub(crate) fn test_set_scheduled(&self, list: Vec<ScheduledMessage>) {
        self.view.lock().unwrap().scheduled = list;
        self.push_scheduled();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(cmid: &str, conv: &str, at: i64) -> ScheduledMessage {
        ScheduledMessage {
            id: format!("d{cmid}"),
            conversation_id: conv.into(),
            send_at_ms: at,
            html: format!("<p>text {cmid}</p>"),
            client_message_id: cmid.into(),
        }
    }

    #[test]
    fn parses_the_send_option_commands() {
        assert_eq!(
            ScheduledCmd::parse("schedule", "1800000000000\thello\tthere"),
            Some(ScheduledCmd::Schedule {
                at_ms: 1_800_000_000_000,
                text: "hello\tthere".into()
            })
        );
        assert_eq!(ScheduledCmd::parse("schedule", "soon\thi"), None);
        assert_eq!(ScheduledCmd::parse("schedule", "123"), None);
        assert_eq!(
            ScheduledCmd::parse("edit", "c1"),
            Some(ScheduledCmd::Edit("c1".into()))
        );
        assert_eq!(
            ScheduledCmd::parse("delete", "c1"),
            Some(ScheduledCmd::Delete("c1".into()))
        );
        assert_eq!(ScheduledCmd::parse("delete", ""), None);
    }

    #[test]
    fn a_list_the_service_does_not_have_is_no_warning_and_no_banner() {
        use teams_proto::Error;
        let quiet = |e: Error| quiet_list_failure(&anyhow::Error::from(e)).is_some();
        // Seen live on a Teams free account: 501 "feature not flighted".
        assert!(quiet(Error::status(
            "draft_list",
            501,
            r#"{"errorCode":0,"message":"feature not flighted. Should proxy to chat service."}"#
        )));
        assert!(quiet(Error::NotForPersonal));
        assert!(quiet(Error::status("draft_list", 404, "")));
        assert!(quiet(Error::NotReady));
        // Anything else is still shown.
        assert!(!quiet(Error::status("draft_list", 500, "")));
        assert!(!quiet(Error::status("draft_list", 403, "")));
        assert!(quiet_list_failure(&anyhow::anyhow!("no route")).is_none());
    }

    #[test]
    fn a_list_read_a_while_ago_is_read_again_when_a_chat_opens() {
        // Never read: due for any age limit, including the once-per-session one.
        assert!(scheduled_read_due(0, 1_000, i64::MAX));
        // Just read: not again; once per session never again.
        assert!(!scheduled_read_due(1_000, 2_000, SCHEDULED_REREAD_MS));
        assert!(!scheduled_read_due(1_000, 9_000_000, i64::MAX));
        // Read a while ago: a chat opened now reads it again (a message scheduled from the
        // phone or the AI helper since).
        assert!(scheduled_read_due(
            1_000,
            1_000 + 15_001,
            SCHEDULED_REREAD_MS
        ));
    }

    #[test]
    fn bubbles_are_the_open_chats_future_messages_soonest_first() {
        let list = vec![
            waiting("late", "19:a", 3_000),
            waiting("other", "19:b", 2_000),
            waiting("soon", "19:a", 2_000),
            waiting("past", "19:a", 500),
        ];
        let b = bubbles(&list, "19:a", 1_000);
        let ids: Vec<_> = b.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["soon", "late"]);
        assert_eq!(b[0].text, "text soon");
        assert!(b[0].label.starts_with("Sending on "));
    }
}
