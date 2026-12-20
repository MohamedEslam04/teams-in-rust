use super::*;
use crate::backend::Window;
use crate::backend::page_fetch::{JumpKind, JumpLog, Outcome, Walk, WalkEnd};
use crate::backend::sync::{GapRange, LAND_BEFORE};

impl Engine {
    // ---- 6.6 pinned messages -------------------------------------------------

    /// Fetches the chat's pins and resolves each to its sender and text from the store (or
    /// older history, a few pages at most).
    pub(in super::super) async fn refresh_pins(self: &Arc<Self>, conv: &str) {
        if !self.conv_kind(conv).is_some_and(is_chat)
            || self.offline.load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        let Ok(mut pins) = self.client.pinned(conv).await else {
            return;
        };
        sort_pins(&mut pins);
        let ids: Vec<String> = pins.iter().map(|p| p.message_id.clone()).collect();
        self.load_until_found(conv, &ids, PIN_PAGES).await;
        let data: Vec<PinnedData> = ids
            .iter()
            .map(|id| {
                let row = self.store.lock().unwrap().message(id).ok().flatten();
                match row {
                    Some(r) => PinnedData {
                        id: r.id.clone(),
                        sender: if r.sender_name.is_empty() {
                            self.name_of(&r.sender_mri)
                        } else {
                            r.sender_name.clone()
                        },
                        preview: pin_preview(&r),
                    },
                    None => PinnedData {
                        id: id.clone(),
                        sender: String::new(),
                        preview: "Pinned message".into(),
                    },
                }
            })
            .collect();
        self.people
            .lock()
            .unwrap()
            .pins
            .insert(conv.to_string(), data.clone());
        if self.current_chat().as_deref() == Some(conv) {
            self.ui.pinned(data);
        }
        // The message menu offers Unpin on pinned rows.
        self.mark(|d| d.messages = true);
    }

    /// The open chat's pins again, when another client (the phone, the AI helper) pinned or
    /// unpinned something since they were read: one cheap request, and the full read (which can
    /// load history to name each pin) only when the set changed.
    pub(in super::super) async fn poll_pins(self: &Arc<Self>, conv: &str) {
        if !self.conv_kind(conv).is_some_and(is_chat)
            || self.offline.load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        let Ok(pins) = self.client.pinned(conv).await else {
            return;
        };
        let mut now: Vec<&str> = pins.iter().map(|p| p.message_id.as_str()).collect();
        now.sort_unstable();
        let changed = {
            let p = self.people.lock().unwrap();
            let mut known: Vec<&str> = p
                .pins
                .get(conv)
                .map(|v| v.iter().map(|x| x.id.as_str()).collect())
                .unwrap_or_default();
            known.sort_unstable();
            known != now
        };
        if changed {
            self.refresh_pins(conv).await;
        }
    }

    /// Whether a message is pinned for everyone in its chat (as last read).
    pub(in super::super) fn is_pinned(&self, conv: &str, id: &str) -> bool {
        self.people
            .lock()
            .unwrap()
            .pins
            .get(conv)
            .is_some_and(|p| p.iter().any(|x| x.id == id))
    }

    /// Loads older history of `conv` until all `ids` are stored (at most `pages` pages).
    pub(super) async fn load_until_found(&self, conv: &str, ids: &[String], pages: usize) {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        for _ in 0..pages {
            let (missing, oldest) = {
                let st = self.store.lock().unwrap();
                let missing = ids.iter().any(|id| st.message(id).ok().flatten().is_none());
                // Each page ends before the oldest stored message (ending it before the newest
                // one read the same page again and again).
                (missing, st.oldest_compose_ms(conv).ok().flatten())
            };
            let Some(oldest) = oldest.filter(|_| missing) else {
                return;
            };
            let Ok(page) = self
                .client
                .messages(conv, Some(oldest), super::super::PAGE as u32)
                .await
            else {
                return;
            };
            if page.messages.is_empty() {
                return;
            }
            self.store_messages(&page.messages, None);
        }
    }

    /// Starts a jump, or stops the one in progress (a chat opens, Stop is pressed): a jump still
    /// reading older history stops before its next page, and its loading line goes, as does the
    /// error line of a jump that failed. Returns the jump's number.
    pub(in crate::backend) fn begin_nav(&self) -> u64 {
        let (seq, was_loading, had_failed) = {
            let mut p = self.people.lock().unwrap();
            p.nav_seq += 1;
            p.nav_retry = None;
            (
                p.nav_seq,
                std::mem::take(&mut p.nav_loading),
                p.nav_failed.take().is_some(),
            )
        };
        if was_loading {
            self.ui.loading_older(false);
            self.ui.loading_progress(0);
        }
        if had_failed {
            self.ui.nav_error(None);
        }
        seq
    }

    /// Whether the jump numbered `seq` in `conv` still stands: no newer jump began and the chat
    /// is still open.
    pub(in crate::backend) fn nav_live(&self, conv: &str, seq: u64) -> bool {
        let latest = self.people.lock().unwrap().nav_seq == seq;
        latest && self.current_chat().as_deref() == Some(conv)
    }

    /// The number of the latest jump, for a read that is no jump of its own but stops with one
    /// (a newer jump, Stop, another chat): the Posts tab's scroll-up read (`older_posts`).
    pub(in crate::backend) fn nav_seq(&self) -> u64 {
        self.people.lock().unwrap().nav_seq
    }

    /// The loading line of the jump numbered `seq`, with the count of messages read so far.
    pub(in crate::backend) fn nav_pill(&self, seq: u64, read: usize) {
        {
            let mut p = self.people.lock().unwrap();
            if p.nav_seq != seq {
                return;
            }
            p.nav_loading = true;
        }
        self.ui.loading_older(true);
        self.ui.loading_progress(read);
    }

    /// The jump numbered `seq` stopped reading: its loading line goes, unless a newer jump has
    /// taken it over.
    pub(in crate::backend) fn end_nav(&self, seq: u64) {
        let was_loading = {
            let mut p = self.people.lock().unwrap();
            p.nav_seq == seq && std::mem::take(&mut p.nav_loading)
        };
        if was_loading {
            self.ui.loading_older(false);
            self.ui.loading_progress(0);
        }
    }

    /// Pages the history of `conv` back to its first message for the jump numbered `seq`. There
    /// is no page limit: leaving the chat, Stop or a newer jump stops it. See [`Self::load_back`].
    pub(super) async fn load_to_start(&self, conv: &str, seq: u64) -> Walk {
        self.load_back(conv, seq, |_| false).await
    }

    /// Pages the history of `conv` back from its oldest stored message, for the jump numbered
    /// `seq`, until `far_enough` holds for the oldest stored compose time or the history ends
    /// (`Engine::walk_back`, each page read with `Engine::fetch_page`, which asks again for a
    /// page that fails for a moment). The loading line counts the messages read. Offline, what is
    /// stored is all there is.
    async fn load_back(&self, conv: &str, seq: u64, far_enough: impl Fn(i64) -> bool) -> Walk {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            let end = if self.nav_live(conv, seq) {
                WalkEnd::Done
            } else {
                WalkEnd::Stopped
            };
            return Walk {
                end,
                ..Walk::default()
            };
        }
        self.walk_back(
            conv,
            seq,
            move |before| self.fetch_page(conv, before, seq),
            far_enough,
        )
        .await
    }

    /// After the walk of the jump numbered `seq`: true when it got far enough to land. A stopped
    /// jump ends quietly. A failed one turns the loading line into the error line, with the count
    /// read and Retry (which runs `retry`), unless the chat was left meanwhile.
    pub(in crate::backend) fn walk_ended(
        &self,
        conv: &str,
        seq: u64,
        walk: &Walk,
        log: &JumpLog,
        retry: NavRetry,
    ) -> bool {
        match walk.end {
            WalkEnd::Done => return true,
            WalkEnd::Stopped => log.end(walk, Outcome::Cancelled),
            WalkEnd::Failed => {
                if self.nav_live(conv, seq) {
                    {
                        let mut p = self.people.lock().unwrap();
                        p.nav_failed = Some(walk.read);
                        p.nav_retry = Some(retry);
                    }
                    self.ui.nav_error(Some(walk.read));
                }
                log.end(walk, Outcome::Failed);
            }
        }
        false
    }

    /// Retry on the error line: runs the failed jump again. Its walk starts from the oldest
    /// stored message, so it goes on from where the failed one stopped.
    pub(super) async fn nav_retry(self: &Arc<Self>) -> anyhow::Result<()> {
        let retry = self.people.lock().unwrap().nav_retry.clone();
        match retry {
            Some(NavRetry::First) => self.jump_to_first().await,
            Some(NavRetry::Date(day)) => self.jump_to_date(&day).await,
            Some(NavRetry::PostsFirst) => self.jump_to_first_post().await,
            None => Ok(()),
        }
    }

    /// The first row of `conv`'s list composed at or after `from_ms`: its id and compose time.
    /// Only the rows from there on are read (a page of them, so a meeting event the list leaves
    /// out is skipped as the list skips it), never the whole history.
    fn first_row_from(&self, conv: &str, from_ms: i64) -> anyhow::Result<Option<(String, i64)>> {
        let rows =
            self.store
                .lock()
                .unwrap()
                .messages_around(conv, from_ms, 0, super::super::PAGE)?;
        let (visible, _) = super::super::meeting_cards::visible_rows(&rows);
        Ok(visible.first().map(|r| (r.id.clone(), r.compose_ms)))
    }

    /// Reads the holes in the cache that the window of a jump to the row composed at `anchor_ms`
    /// reaches into (`Engine::landing_window`), as paging does.
    pub(in crate::backend) async fn fill_landing_gaps(
        self: &Arc<Self>,
        conv: &str,
        anchor_ms: i64,
    ) {
        let range = GapRange::Around {
            anchor_ms,
            before: LAND_BEFORE,
            after: super::super::WINDOW_ROWS - LAND_BEFORE,
        };
        self.fill_history_gaps(conv, range).await;
    }

    /// Lands the jump numbered `seq` on the first row of `conv` composed at or after `from_ms`,
    /// after reading the holes in the cache its window reaches into (a hole read there may hold
    /// an earlier row of that day, so the row is looked up again). False when no row is that new.
    async fn land_from(
        self: &Arc<Self>,
        conv: &str,
        seq: u64,
        from_ms: i64,
    ) -> anyhow::Result<bool> {
        let Some((_, at)) = self.first_row_from(conv, from_ms)? else {
            return Ok(false);
        };
        self.fill_landing_gaps(conv, at).await;
        if !self.nav_live(conv, seq) {
            return Ok(true);
        }
        let Some((id, at)) = self.first_row_from(conv, from_ms)? else {
            return Ok(false);
        };
        self.land_on_row(conv, &id, at, true);
        Ok(true)
    }

    /// "Jump to the first message": reads the open chat's history back to its start, then
    /// scrolls to its first message and highlights it.
    pub(super) async fn jump_to_first(self: &Arc<Self>) -> anyhow::Result<()> {
        let Some(conv) = self.current_chat() else {
            return Ok(());
        };
        let seq = self.begin_nav();
        let log = JumpLog::start(JumpKind::First, &conv);
        let walk = self.load_to_start(&conv, seq).await;
        self.end_nav(seq);
        if !self.walk_ended(&conv, seq, &walk, &log, NavRetry::First) {
            return Ok(());
        }
        // The walk reached the start of the history: the server has nothing older ("Jump to
        // first" has nowhere to go once the first row is at the top, `push_at_first`).
        {
            let mut v = self.view.lock().unwrap();
            if v.current.as_deref() == Some(conv.as_str()) {
                v.older_done = true;
            }
        }
        let found = self
            .land_from(&conv, seq, i64::MIN)
            .await
            .inspect_err(|_| log.end(&walk, Outcome::Failed))?;
        if !found {
            self.ui.info("This chat has no messages yet".into());
        }
        log.end(&walk, Outcome::of_landing(found, self.nav_live(&conv, seq)));
        Ok(())
    }

    /// "Jump to a date": reads the open chat's history back to the day `day` names
    /// (`YYYY-MM-DD`, or `days:N` for N days ago), then scrolls to the first message of that day
    /// or after it and highlights it.
    pub(super) async fn jump_to_date(self: &Arc<Self>, day: &str) -> anyhow::Result<()> {
        let Some(conv) = self.current_chat() else {
            return Ok(());
        };
        let Some(start) = day_start(day, appearance::formats::time_zone(), now_ms()) else {
            self.ui.banner("Type the date as YYYY-MM-DD".into());
            return Ok(());
        };
        let seq = self.begin_nav();
        let log = JumpLog::start(JumpKind::Date, &conv);
        let walk = self.load_back(&conv, seq, |oldest| oldest < start).await;
        self.end_nav(seq);
        if !self.walk_ended(&conv, seq, &walk, &log, NavRetry::Date(day.to_string())) {
            return Ok(());
        }
        let found = self
            .land_from(&conv, seq, start)
            .await
            .inspect_err(|_| log.end(&walk, Outcome::Failed))?;
        if !found {
            self.ui.info("No messages on or after that day".into());
        }
        log.end(&walk, Outcome::of_landing(found, self.nav_live(&conv, seq)));
        Ok(())
    }

    /// A click on a reply's quote: jumps to the quoted message, or says it is gone.
    pub(super) async fn jump_to_quote(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        if id.is_empty() || !self.jump_if_found(id, true).await? {
            self.ui.info("The original message is not available".into());
        }
        Ok(())
    }

    pub(super) async fn unpin(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some(conv) = self.current_chat() else {
            return Ok(());
        };
        self.client.set_pinned(&conv, id, false).await?;
        self.refresh_pins(&conv).await;
        self.ui.banner("Message unpinned".into());
        Ok(())
    }

    /// Scrolls the open chat to a message and highlights it, loading older history when it is
    /// not in the list yet.
    pub(super) async fn jump_to(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        self.jump_to_with(id, true).await
    }

    /// [`Self::jump_to`]; with `fade` false the highlight stays until [`Self::clear_flash`]
    /// (Find in chat keeps its current match marked).
    pub(in super::super) async fn jump_to_with(
        self: &Arc<Self>,
        id: &str,
        fade: bool,
    ) -> anyhow::Result<()> {
        if !self.jump_if_found(id, fade).await? {
            self.ui
                .banner("That message is no longer in the chat".into());
        }
        Ok(())
    }

    /// [`Self::jump_to_with`] without the notice: false when the message is not in the open chat
    /// (not even after reading a few older pages).
    async fn jump_if_found(self: &Arc<Self>, id: &str, fade: bool) -> anyhow::Result<bool> {
        let Some(conv) = self.current_chat() else {
            return Ok(true);
        };
        // A jump still reading older history for another one stops.
        self.begin_nav();
        self.load_until_found(&conv, &[id.to_string()], JUMP_PAGES)
            .await;
        // The message itself, not the rows down to it: a top-level row of this chat.
        let at = self
            .store
            .lock()
            .unwrap()
            .message(id)?
            .filter(|r| r.conversation_id == conv && r.parent_id.is_none())
            .map(|r| r.compose_ms);
        let Some(at) = at else {
            return Ok(false);
        };
        self.fill_landing_gaps(&conv, at).await;
        self.land_on_row(&conv, id, at, fade);
        Ok(true)
    }

    /// Scrolls the open list `conv` to its stored message `id`, composed at `anchor_ms`, and
    /// highlights it; with `fade` the highlight goes after 3 s (else [`Self::clear_flash`] takes
    /// it away). The list holds a window around the message (`Engine::landing_window`), not every
    /// row down to it from the newest one.
    pub(in crate::backend) fn land_on_row(
        self: &Arc<Self>,
        conv: &str,
        id: &str,
        anchor_ms: i64,
        fade: bool,
    ) {
        let (window, limit) = self.landing_window(conv, anchor_ms);
        {
            let mut v = self.view.lock().unwrap();
            v.thread_root = None;
            if window == Window::Newest {
                // A newest window the list already had keeps the older rows it held.
                v.limit = if v.window == Window::Newest {
                    v.limit.max(limit)
                } else {
                    limit
                };
            }
            v.window = window;
            v.at_bottom = false;
        }
        {
            let mut p = self.people.lock().unwrap();
            p.jump = Some(id.to_string());
            p.flash = Some(id.to_string());
        }
        self.mark(|d| {
            d.messages = true;
            d.scroll = true;
        });
        if !fade {
            return;
        }
        let e = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let mut p = e.people.lock().unwrap();
            if p.flash.as_deref() == Some(id.as_str()) {
                p.flash = None;
                drop(p);
                e.mark(|d| d.messages = true);
            }
        });
    }

    /// Marks a row of the open list as the jump target without loading anything (a thread reply
    /// that is already stored); the highlight stays until [`Self::clear_flash`].
    pub(in super::super) fn flash_row(&self, id: &str) {
        {
            let mut p = self.people.lock().unwrap();
            p.jump = Some(id.to_string());
            p.flash = Some(id.to_string());
        }
        self.mark(|d| {
            d.messages = true;
            d.scroll = true;
        });
    }

    pub(in super::super) fn clear_flash(&self) {
        let mut p = self.people.lock().unwrap();
        if p.flash.take().is_some() {
            drop(p);
            self.mark(|d| d.messages = true);
        }
    }

    /// Row index of a pending jump in `out`, which the render scrolls to; marks the flashed row.
    pub(in super::super) fn take_jump(&self, out: &mut [crate::data::MsgData]) -> Option<usize> {
        let mut p = self.people.lock().unwrap();
        if let Some(f) = p.flash.clone()
            && let Some(m) = out.iter_mut().find(|m| m.id == f)
        {
            m.flash = true;
        }
        let target = p.jump.take()?;
        out.iter().position(|m| m.id == target)
    }

    // ---- 6.7 read receipts ---------------------------------------------------

    pub(in super::super) fn receipts_enabled(&self) -> bool {
        let local_off = self
            .store
            .lock()
            .unwrap()
            .get_kv(RECEIPTS_KEY)
            .ok()
            .flatten()
            .as_deref()
            == Some("off");
        !local_off && self.people.lock().unwrap().receipts_server.unwrap_or(true)
    }

    /// The read receipts switch of the composer menu. The marks follow at once; the account's own
    /// `readReceiptsEnabled` (which also decides whether others see that we read) is written to
    /// Teams, and the switch goes back with a banner when Teams refuses. Offline the switch stays
    /// local, as before. The write is the one Settings > Privacy sends (`privacy_flag_request`).
    pub(super) async fn set_receipts(self: &Arc<Self>, on: bool) {
        let before = self
            .store
            .lock()
            .unwrap()
            .get_kv(RECEIPTS_KEY)
            .ok()
            .flatten();
        self.keep_receipts(if on { "on" } else { "off" });
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let req = teams_proto::user_settings::privacy_flag_request(
            &self.client.chat_service().await,
            teams_proto::user_settings::PrivacyFlag::ReadReceipts,
            on,
        );
        // One settings write at a time, in the order made (Settings does the same).
        let sent = {
            let _turn = self.settings_writes.lock().await;
            self.client.send_planned(&req).await
        };
        match sent {
            Ok(_) => {
                tracing::info!(op = "read receipts", on, "written");
                // Read back what Teams keeps; the marks follow it.
                if let Ok(server) = self.client.read_receipts_enabled().await {
                    self.note_receipts_server(server);
                    if server != on {
                        tracing::warn!(on, server, "read receipts read-back differs");
                    }
                }
            }
            Err(e) => {
                tracing::warn!(op = "read receipts", on, %e, "refused");
                self.keep_receipts(before.as_deref().unwrap_or("on"));
                self.ui
                    .banner(format!("Couldn't change read receipts: {e}"));
            }
        }
    }

    /// Keeps the local switch (`on` or `off`) and draws the marks again.
    fn keep_receipts(&self, value: &str) {
        let _ = self.store.lock().unwrap().set_kv(RECEIPTS_KEY, value);
        self.ui.receipts_on(self.receipts_enabled());
        self.mark(|d| d.messages = true);
    }

    /// The account's `readReceiptsEnabled`, as Teams (or Settings) just showed it.
    pub(in super::super) fn note_receipts_server(&self, on: bool) {
        self.people.lock().unwrap().receipts_server = Some(on);
        self.ui.receipts_on(self.receipts_enabled());
        self.mark(|d| d.messages = true);
    }

    /// Whether `conv` shows read receipts: a 1:1 chat or a small group.
    pub(super) fn receipts_apply(&self, conv: &str) -> bool {
        match self.conv_kind(conv) {
            Some(ConvKind::OneOnOne) => true,
            Some(ConvKind::Group) => self
                .members_known(conv)
                .is_some_and(|m| m.len() <= RECEIPT_MAX_MEMBERS),
            _ => false,
        }
    }

    pub(in super::super) async fn refresh_horizons(self: &Arc<Self>, conv: &str) {
        if !self.receipts_apply(conv)
            || !self.receipts_enabled()
            || self.offline.load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        if self.people.lock().unwrap().horizons_refused.contains(conv) {
            return;
        }
        let h = match self.client.consumption_horizons(conv).await {
            Ok(h) => h,
            Err(err) => {
                // No banner (the chat just shows no receipts); a refusal is not asked again.
                if horizons_refused(&err) {
                    tracing::debug!(%err, "read receipts: the service refuses this chat's horizons");
                    self.people
                        .lock()
                        .unwrap()
                        .horizons_refused
                        .insert(conv.to_string());
                }
                return;
            }
        };
        // A reader with no profile yet (a member added since the list was read) would show as
        // "Someone" under the message: their name is read first, only when the marks moved (not
        // on every poll) and only for the missing ones.
        let readers: Vec<String> = h
            .iter()
            .filter(|r| r.mri != self.me)
            .map(|r| r.mri.clone())
            .collect();
        let changed = {
            let mut p = self.people.lock().unwrap();
            let changed = p.horizons.get(conv) != Some(&h);
            p.horizons.insert(conv.to_string(), h);
            changed
        };
        if changed {
            self.resolve_names(&readers).await;
        }
        if changed && self.current_chat().as_deref() == Some(conv) {
            self.mark(|d| d.messages = true);
        }
    }

    /// The receipts of my messages in `conv`: in a group the newest message (with who has seen
    /// it) and a compact mark on each older one that someone has read, in a 1:1 chat the newest one they have read and the ones after it (see
    /// `delivery_states`). Empty when receipts are off or do not apply to this chat. A message
    /// that is still being sent has none.
    pub(in super::super) fn receipt_marks(
        &self,
        conv: &str,
        rows: &[&MessageRow],
    ) -> Vec<ReceiptMark> {
        if !self.receipts_enabled() || !self.receipts_apply(conv) {
            return Vec::new();
        }
        let mine: Vec<&MessageRow> = rows
            .iter()
            .copied()
            .filter(|r| r.sender_mri == self.me && super::super::util::system_text(r).is_none())
            .collect();
        let horizons = self
            .people
            .lock()
            .unwrap()
            .horizons
            .get(conv)
            .cloned()
            .unwrap_or_default();
        if self.conv_kind(conv) == Some(ConvKind::OneOnOne) {
            let sent: Vec<&MessageRow> = mine
                .into_iter()
                .filter(|r| !r.id.starts_with(PENDING_PREFIX))
                .collect();
            let ids: Vec<(&str, i64)> =
                sent.iter().map(|r| (r.id.as_str(), r.compose_ms)).collect();
            return sent
                .iter()
                .zip(delivery_states(&horizons, &self.me, &ids))
                .filter(|(_, state)| !state.is_empty())
                .map(|(r, state)| ReceiptMark::plain(&r.id, state))
                .collect();
        }
        let mut marks = Vec::new();
        // The newest keeps the full line (sent, or who saw it); the older ones that someone has
        // read get a compact mark, and the unread ones none.
        for (i, r) in mine.iter().enumerate() {
            if r.id.starts_with(PENDING_PREFIX) {
                continue;
            }
            let newest = i + 1 == mine.len();
            let (state, names, readers) =
                receipt(&horizons, &self.me, &r.id, r.compose_ms, false, |m| {
                    self.name_of(m)
                });
            if newest || !readers.is_empty() {
                marks.push(ReceiptMark {
                    msg_id: r.id.clone(),
                    state,
                    names,
                    readers,
                    compact: !newest,
                });
            }
        }
        marks
    }

    // ---- chat list marker ----------------------------------------------------

    /// True when an unread message of `conv` (newer than the read horizon) mentions me. Only
    /// the newest 30 messages count; the store narrows them to those that carry mentions, so
    /// the chat list does not load and parse a window of full messages per unread chat.
    pub(in super::super) fn has_unread_mention(&self, conv: &str, read_horizon_ms: i64) -> bool {
        let candidates = self
            .store
            .lock()
            .unwrap()
            .mention_candidates(conv, read_horizon_ms, &self.me, 30)
            .unwrap_or_default();
        candidates.iter().any(|props| {
            serde_json::from_str::<Value>(props).is_ok_and(|p| mentions::mentions_me(&p, &self.me))
        })
    }
}

/// The start of the day `text` names, as Unix ms in `zone` (the system zone for none):
/// `YYYY-MM-DD`, or `days:N` for the day N days before `now_ms`'s day. `None` when it is
/// neither, or out of range.
fn day_start(text: &str, zone: Option<appearance::formats::Tz>, now_ms: i64) -> Option<i64> {
    use appearance::formats::{local_in, offset_ms_in};
    let text = text.trim();
    let date = match text.strip_prefix("days:") {
        Some(n) => {
            let n: u32 = n.trim().parse().ok()?;
            let today = local_in(zone, now_ms)?.date();
            today.checked_sub_signed(chrono::TimeDelta::try_days(i64::from(n))?)?
        }
        None => chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?,
    };
    let wall = date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis();
    // Local midnight is the wall clock less the zone's offset; the offset is read again at the
    // first answer, which only differs when the offset changes that night.
    let first = wall - offset_ms_in(zone, wall);
    Some(wall - offset_ms_in(zone, first))
}

#[cfg(test)]
mod day_tests {
    use super::day_start;
    use appearance::formats::Tz;

    fn zone(name: &str) -> Option<Tz> {
        Some(name.parse().unwrap())
    }

    #[test]
    fn a_typed_day_starts_at_local_midnight() {
        assert_eq!(
            day_start("2026-03-15", zone("UTC"), 0),
            Some(1_773_532_800_000)
        );
        // Cairo is two hours ahead in March: its midnight is 22:00 UTC the day before.
        assert_eq!(
            day_start(" 2026-03-15 ", zone("Africa/Cairo"), 0),
            Some(1_773_525_600_000)
        );
    }

    #[test]
    fn days_ago_count_back_from_today() {
        // 2026-11-22 15:30 UTC.
        let now = 1_795_361_400_000;
        assert_eq!(
            day_start("days:1", zone("UTC"), now),
            Some(1_795_219_200_000)
        );
        assert_eq!(
            day_start("days:7", zone("UTC"), now),
            Some(1_794_700_800_000)
        );
    }

    #[test]
    fn anything_else_is_not_a_day() {
        for text in [
            "",
            "15/03/2026",
            "2026-02-30",
            "days:",
            "days:-1",
            "days:x",
            "yesterday",
        ] {
            assert_eq!(day_start(text, zone("UTC"), 0), None, "{text:?}");
        }
    }
}
