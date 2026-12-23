//! Initial sync, conversation history fetching and store writes.

use super::renames::team_key;
use super::sync_gate::{self, SNAPSHOT_REUSE};
use super::util::*;
use super::{Engine, PAGE, WINDOW_ROWS, Window};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use store::{ConvFilter, ConvKind, ConversationRow, HistoryGap, MessageRow, TeamRow, UserRow};
use teams_proto::model::Message;
use teams_proto::time::now_ms;

/// Shown when a chat opens from the cache because Teams did not answer.
const OPEN_OFFLINE: &str =
    "Couldn't refresh this chat. Showing saved messages; IronTeams will try again.";

/// Waits between the retries of [`Engine::retry_history`].
const HISTORY_RETRY: [std::time::Duration; 3] = [
    std::time::Duration::from_secs(5),
    std::time::Duration::from_secs(20),
    std::time::Duration::from_secs(60),
];

/// Whether reading again may work after `e` failed: no answer (`Error::is_transient`), a 500 (the
/// chat service fails on a read now and then), or an answer that broke off or did not parse.
/// Local to the reads of a chat: `is_transient` also decides what a send does, so it stays as it
/// is.
pub(super) fn read_may_work_again(e: &teams_proto::Error) -> bool {
    use teams_proto::Error;
    e.is_transient()
        || match e {
            Error::Status { status, .. } => *status == 500,
            Error::Http(h) => h.is_body() || h.is_decode(),
            Error::Json(_) => true,
            _ => false,
        }
}

/// The chat list is read this many chats per request, and a full sync follows the older pages up
/// to `CHAT_LIST_PAGES` requests or `CHAT_LIST_MAX` chats.
const CHAT_LIST_PAGE: u32 = 200;
const CHAT_LIST_PAGES: usize = 5;
const CHAT_LIST_MAX: usize = 1000;

/// How many untitled group chats of a Teams free account get their members read per sync.
const PERSONAL_MEMBER_READS: usize = 20;

/// How many pages [`Engine::fill_history_gaps`] reads per call.
const GAP_PAGES: usize = 4;

/// How a sync reads the team list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    /// As it is now (joins a request in flight).
    Fresh,
    /// The first sync of a run: also an answer up to 30 s old.
    AtStart,
    /// A push's sync: an answer up to [`SNAPSHOT_REUSE`] old that lists what the push is about.
    Pushed,
}

/// Where a channel sits: its team's id and name and its own name.
type ChannelPlace = (String, String, String);

/// The snapshot's chats by id and its channels' places by channel id.
fn snapshot_maps(
    snap: &teams_proto::csa::Snapshot,
) -> (
    HashMap<&str, &teams_proto::csa::ChatMeta>,
    HashMap<String, ChannelPlace>,
) {
    let meta = snap.chats.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut channel_info = HashMap::new();
    for t in &snap.teams {
        for ch in &t.channels {
            channel_info.insert(
                ch.id.clone(),
                (t.id.clone(), t.name.clone(), ch.name.clone()),
            );
        }
    }
    (meta, channel_info)
}

impl Engine {
    /// The team list for a sync (see [`Reads`]); empty when it cannot be read.
    async fn read_snapshot(&self, wanted: &[String], reads: Reads) -> teams_proto::csa::Snapshot {
        let read = match reads {
            Reads::Fresh => self.client.snapshot().await,
            Reads::AtStart => self.client.snapshot_recent().await,
            Reads::Pushed => match self.client.snapshot_within(SNAPSHOT_REUSE).await {
                Ok(s) if sync_gate::covers(&s, wanted) => Ok(s),
                // A new chat, team or channel: the answer read earlier is too old for it.
                Ok(_) => self.client.snapshot().await,
                Err(e) => Err(e),
            },
        };
        read.unwrap_or_default()
    }

    /// A Teams free account has no aggregator snapshot, so the chat list carries no member lists
    /// and an untitled group chat would stay "Group chat". Reads the members of each such chat
    /// once from its thread (the chat service answers for Teams free too; a refusal is only
    /// logged) and keeps them in `people.members`, where the title and the participants list read
    /// them. At most [`PERSONAL_MEMBER_READS`] threads per sync.
    async fn personal_group_members(&self, convs: &[teams_proto::model::Conversation]) {
        let todo: Vec<&str> = convs
            .iter()
            .filter(|c| c.kind == teams_proto::model::ConversationKind::Group)
            .filter(|c| c.topic.is_none())
            .map(|c| c.id.as_str())
            .filter(|id| self.members_known(id).is_none() && self.members_unasked(id))
            .take(PERSONAL_MEMBER_READS)
            .collect();
        for id in todo {
            match self.client.thread_members(id).await {
                Ok((members, _)) if !members.is_empty() => {
                    self.remember_group_members(id, members);
                }
                Ok(_) => tracing::debug!(chat = id, "personal group chat: no members listed"),
                Err(e) => {
                    tracing::debug!(chat = id, error = %e, "personal group chat: members not read")
                }
            }
        }
    }

    /// Fetches conversations, teams and names; writes them to the store. Reads the team list
    /// fresh: for the explicit syncs and the periodic one.
    pub async fn sync(self: &Arc<Self>) -> anyhow::Result<()> {
        self.sync_with(&[], Reads::Fresh).await
    }

    /// The first sync of a run: the team list it reads may be the one the management page read a
    /// moment ago at the same start, so the start sends one 750 KB request, not three.
    pub(super) async fn sync_at_start(self: &Arc<Self>) -> anyhow::Result<()> {
        self.sync_with(&[], Reads::AtStart).await
    }

    /// Reads the account's own saved-messages list (`48:saved`) once at the start and logs only
    /// how it answered: the number of messages, or the error. Nothing is stored or shown. It is
    /// the evidence for deciding whether the Saved view can follow the account's list, which is
    /// not offered to every tenant (the app keeps its own list until then).
    pub(super) async fn probe_saved_list(self: &Arc<Self>) {
        if self.client.is_personal() || self.offline_now_for_probe() {
            return;
        }
        match self.client.saved_messages().await {
            Ok(list) => tracing::info!(count = list.len(), "saved list probe: the account lists"),
            Err(err) => tracing::info!(%err, "saved list probe: the account refused"),
        }
    }

    fn offline_now_for_probe(&self) -> bool {
        self.offline.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// A sync a push asks for: `conv` is the conversation it is about (none after a reconnect).
    /// One runs at a time and pushes that come meanwhile share one more run; the team list read
    /// within [`SNAPSHOT_REUSE`] is reused unless it lacks the conversation; a conversation that
    /// a fresh read does not list is not asked for again for a while (`sync_gate.rs`).
    pub(super) async fn sync_pushed(self: &Arc<Self>, conv: Option<&str>) {
        if !self
            .pushed_syncs
            .lock()
            .unwrap()
            .request(conv, std::time::Instant::now())
        {
            return;
        }
        loop {
            let wanted = self.pushed_syncs.lock().unwrap().take_wanted();
            if let Err(err) = self.sync_with(&wanted, Reads::Pushed).await {
                tracing::warn!(%err, "sync after a push failed");
            }
            for w in &wanted {
                let known = self
                    .store
                    .lock()
                    .unwrap()
                    .conversation(w)
                    .ok()
                    .flatten()
                    .is_some();
                if !known {
                    self.pushed_syncs
                        .lock()
                        .unwrap()
                        .note_unlisted(w, std::time::Instant::now());
                }
            }
            if !self.pushed_syncs.lock().unwrap().finished() {
                break;
            }
        }
    }

    /// A sync every [`sync_gate::PERIODIC_EVERY`] while the engine lives, so a rename, a new team
    /// or a removed channel that no push announced still arrives. Ends with the engine.
    pub(super) fn sync_periodically(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(sync_gate::PERIODIC_EVERY).await;
                let Some(e) = weak.upgrade() else { break };
                if !e.offline.load(std::sync::atomic::Ordering::Relaxed)
                    && let Err(err) = e.sync().await
                {
                    tracing::warn!(%err, "periodic sync failed");
                }
            }
        });
    }

    async fn sync_with(self: &Arc<Self>, wanted: &[String], reads: Reads) -> anyhow::Result<()> {
        self.view.lock().unwrap().last_sync_ms = now_ms();
        let personal = self.client.is_personal();
        // The reads kept back by an earlier run, and the forgetting since the last sync, saved.
        self.load_held_reads();
        self.flush_held_reads();
        let convs = if reads == Reads::Pushed {
            // A push's sync wants the newest chats, quickly: the first page.
            self.client.conversations(0, CHAT_LIST_PAGE).await?
        } else {
            self.client
                .conversations_paged(CHAT_LIST_PAGE, CHAT_LIST_PAGES, CHAT_LIST_MAX)
                .await?
        };
        let snap = self.read_snapshot(wanted, reads).await;
        self.remember_members(&snap.chats);
        self.lists_note_chats(&snap.chats);
        let (meta, channel_info) = snapshot_maps(&snap);

        if personal {
            self.personal_group_members(&convs).await;
        }

        // Resolve names we need for titles.
        let members = self.sync_members(&convs, &meta);
        let mut wanted: Vec<String> = members
            .values()
            .flatten()
            .filter(|m| *m != &self.me)
            .cloned()
            .collect();
        wanted.sort();
        wanted.dedup();
        let missing = self.store.lock().unwrap().users_missing_profile(&wanted)?;
        if !missing.is_empty()
            && let Ok(profiles) = self.client.profiles(&missing).await
        {
            let st = self.store.lock().unwrap();
            for p in profiles {
                st.upsert_user(&UserRow {
                    mri: p.mri,
                    display_name: p.display_name,
                    email: p.email,
                    avatar: None,
                    updated_ms: now_ms(),
                })?;
            }
        }

        self.store_sync_rows(&convs, &snap, &meta, &channel_info, &members, personal)?;
        // "Waiting on me" keeps each chat's last message (the store has no sender for it).
        self.waiting_note_sync(&convs, reads != Reads::Pushed);
        #[cfg(feature = "calls")]
        self.ui.direct_chats_changed();
        {
            let mut v = self.view.lock().unwrap();
            v.teams_order = snap.teams.iter().map(|t| t.id.clone()).collect();
        }
        self.mark(|d| {
            d.chats = true;
            d.teams = true;
        });
        // Sections, channel visibility and notification state come from other aggregator calls
        // (work only: a personal account has no chat aggregator).
        if !personal {
            let e = self.clone();
            tokio::spawn(async move {
                e.lists_refresh().await;
                e.lists_settle().await;
            });
        }
        // If a conversation is open, refresh its newest page.
        let cur = self.view.lock().unwrap().current.clone();
        if let Some(id) = cur {
            self.fetch_latest(&id).await;
            // A chat opened before the session was refreshed read nothing then; with the window
            // in focus its newest page is read here. Out of focus it waits for the focus
            // (`window_changed`): the messages were not seen yet.
            if self.focused.load(std::sync::atomic::Ordering::Relaxed) {
                self.read_open_chat(&id);
            }
        }
        // A read that did not go earlier is sent again now that the service answers.
        self.retry_held_reads();
        Ok(())
    }

    /// The members of each conversation: the aggregator snapshot's, else the ones read before
    /// (`members_known`: a thread read, a Teams free chat), else the two of a 1:1 chat's id.
    ///
    /// Read before [`Engine::store_sync_rows`] locks the store: `members_known` locks it too, and
    /// a second lock of the store on the thread that holds it never returns. 0.2.9 asked it inside
    /// that lock, so the first sync of a work account (its channels are never in the snapshot's
    /// chats) froze the async runtime: no members, no channel list, no team pictures.
    fn sync_members(
        &self,
        convs: &[teams_proto::model::Conversation],
        meta: &HashMap<&str, &teams_proto::csa::ChatMeta>,
    ) -> HashMap<String, Vec<String>> {
        convs
            .iter()
            .map(|c| {
                let members = meta
                    .get(c.id.as_str())
                    .map(|m| m.members.clone())
                    .or_else(|| self.members_known(&c.id))
                    .unwrap_or_else(|| one_on_one_members(&c.id));
                (c.id.clone(), members)
            })
            .collect()
    }

    /// Writes the synced teams and conversation rows, under one lock of the store. Nothing called
    /// here may lock the store again ([`Engine::sync_members`]).
    fn store_sync_rows(
        &self,
        convs: &[teams_proto::model::Conversation],
        snap: &teams_proto::csa::Snapshot,
        meta: &HashMap<&str, &teams_proto::csa::ChatMeta>,
        channel_info: &HashMap<String, ChannelPlace>,
        members: &HashMap<String, Vec<String>>,
        personal: bool,
    ) -> anyhow::Result<()> {
        // With the teams read, a channel they no longer list was deleted (or is in a team the
        // user left): it leaves the Teams view instead of showing as "Channel".
        let teams_known = !snap.teams.is_empty();
        // `snap` can be from before a rename that arrived live: its old name does not come back.
        let (renames, now) = (self.renames_now(), std::time::Instant::now());
        let team_now = |id: &str, name: &str| {
            let name = renames.pick(&team_key(id), &[Some(name)], now);
            name.unwrap_or_default().to_owned()
        };
        let mut st = self.store.lock().unwrap();
        for t in &snap.teams {
            st.upsert_team(&TeamRow {
                id: t.id.clone(),
                name: team_now(&t.id, &t.name),
            })?;
        }
        // Rows are collected and written in one transaction after the loop.
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        for c in convs {
            let Some(kind) = kind_from(c.kind) else {
                continue;
            };
            if meta.get(c.id.as_str()).is_some_and(|m| m.hidden) {
                continue;
            }
            if !channel_listed(kind, teams_known, channel_info.contains_key(&c.id)) {
                continue;
            }
            seen.insert(c.id.clone());
            let name_of = |mri: &str| st.user(mri).ok().flatten().map(|u| u.display_name);
            let members: &[String] = members.get(&c.id).map_or(&[], Vec::as_slice);
            // A chat of two (a chat with a Teams free user is a `19:uni01_…@thread.v2` thread) is
            // a 1:1 chat for the call buttons and the ring. A personal account has no calls.
            if !personal {
                let chat_meta = meta.get(c.id.as_str());
                let named = c.topic.is_some() || chat_meta.is_some_and(|m| m.title.is_some());
                let flagged = chat_meta.is_some_and(|m| m.is_one_on_one);
                super::util::note_direct_chat(
                    &c.id,
                    super::util::direct_peer_of(kind, named, flagged, members, &self.me),
                );
            }
            let others: Vec<String> = others_of(members, &self.me)
                .into_iter()
                .filter_map(|m| name_of(m))
                .collect();
            let others = if personal {
                super::account_gate::personal_title_names(others, c.last_message.as_ref(), &self.me)
            } else {
                others
            };
            let (team_id, team_name, channel_name) = channel_info
                .get(&c.id)
                .cloned()
                .map(|(a, b, cn)| {
                    let team = team_now(&a, &b);
                    (Some(a), Some(team), Some(cn))
                })
                .unwrap_or((None, None, None));
            // A channel is named by the snapshot, then by the team list kept from an earlier
            // read of the same answer (`listed`). A chat is named by its topic, which was read
            // just now, then by the snapshot, which a push's sync may have read minutes ago.
            let listed = self.channel_info(&c.id).map(|i| i.name);
            let chat_title = meta.get(c.id.as_str()).and_then(|m| m.title.clone());
            let title = match kind {
                ConvKind::Notes => format!("{} (You)", self.my_name),
                _ => stored_title(
                    kind,
                    &[renames.pick(
                        &c.id,
                        &[
                            channel_name.as_deref(),
                            listed.as_deref(),
                            c.topic.as_deref(),
                            chat_title.as_deref(),
                        ],
                        now,
                    )],
                    &others,
                ),
            };
            let last = c
                .last_message
                .as_ref()
                .filter(|m| m.is_chat_content() || m.message_type.starts_with("RichText"));
            let preview = last.map(|m| preview_of(m, &self.me)).unwrap_or_default();
            // A manual "Mark as unread" is kept here; the server horizon does not know it.
            let manual = st.unread_mark(&c.id)?;
            // "Mark as unread" from another Teams client arrives as the server bookmark.
            let manual = manual.or(c.unread_bookmark);
            // Read here while my status was not Available: the service does not know it yet.
            let read_ms = self
                .held_read_ms(&c.id, c.read_horizon_ms)
                .map_or(c.read_horizon_ms, |held| held.max(c.read_horizon_ms));
            let unread = manual.is_some()
                || last.is_some_and(|m| m.sender_mri != self.me && m.compose_ms > read_ms);
            let existing = st.conversation(&c.id)?;
            rows.push(ConversationRow {
                id: c.id.clone(),
                kind,
                title,
                team_id: team_id.or_else(|| existing.as_ref().and_then(|e| e.team_id.clone())),
                team_name: team_name
                    .or_else(|| existing.as_ref().and_then(|e| e.team_name.clone())),
                last_activity_ms: c.last_activity_ms,
                last_preview: preview,
                unread,
                favorite: false,
                read_horizon_ms: manual.unwrap_or(read_ms),
            });
        }
        st.upsert_conversations(&rows)?;
        if teams_known {
            for c in st.conversations(ConvFilter::Channels, 100_000)? {
                if !channel_info.contains_key(&c.id) {
                    st.delete_conversation(&c.id)?;
                }
            }
        }
        // Channels that had no recent activity still belong in the Teams view.
        let mut quiet = Vec::new();
        for (id, (tid, tname, cname)) in channel_info {
            if seen.contains(id) {
                continue;
            }
            let title = renames.pick(id, &[Some(cname)], now).unwrap_or_default();
            let tname = team_now(tid, tname);
            if let Some(kept) = st.conversation(id)? {
                // Renamed while the app was not running, or its team was.
                let titled = title.is_empty() || kept.title == title;
                if !titled || kept.team_name.as_ref() != Some(&tname) {
                    quiet.push(ConversationRow {
                        title: title.to_owned(),
                        team_name: Some(tname),
                        ..kept
                    });
                }
            } else {
                quiet.push(ConversationRow {
                    id: id.clone(),
                    kind: ConvKind::Channel,
                    title: title.to_owned(),
                    team_id: Some(tid.clone()),
                    team_name: Some(tname),
                    last_activity_ms: 0,
                    last_preview: String::new(),
                    unread: false,
                    favorite: false,
                    read_horizon_ms: 0,
                });
            }
        }
        st.upsert_conversations(&quiet)?;
        drop(st);
        // The open conversation may have a new name.
        self.mark(|d| d.header = true);
        Ok(())
    }

    /// [`Engine::sync`] without the network: writes the rows of `convs` and `snap` as the sync
    /// does once it has read them.
    #[cfg(test)]
    pub(crate) fn test_store_sync_rows(
        &self,
        convs: &[teams_proto::model::Conversation],
        snap: &teams_proto::csa::Snapshot,
    ) -> anyhow::Result<()> {
        let (meta, channel_info) = snapshot_maps(snap);
        let members = self.sync_members(convs, &meta);
        self.store_sync_rows(convs, snap, &meta, &channel_info, &members, false)
    }

    pub(super) async fn fetch_latest(self: &Arc<Self>, conv: &str) {
        match self.client.messages(conv, None, PAGE as u32).await {
            Ok(page) => {
                self.store_newest_page(conv, &page.messages);
                self.mark(|d| d.messages = true);
            }
            Err(err) => tracing::warn!(%err, "history fetch failed"),
        }
    }

    /// Stores a conversation's newest page. When more than a page arrived since the cache was
    /// last updated, the page lands above a hole: that is recorded first, so paging up reads it
    /// (see [`Engine::fill_history_gaps`]) instead of treating the cache as contiguous.
    ///
    /// The hole is measured from the newest message a previous page fetch stored (kept in the
    /// kv table), not from the newest cached one: a message pushed live after a long offline
    /// period is cached too and would otherwise make the page look contiguous.
    pub(super) fn store_newest_page(&self, conv: &str, msgs: &[Message]) {
        let marker_key = format!("newest_page:{conv}");
        let read_marker = |st: &store::Store| {
            st.get_kv(&marker_key)
                .ok()
                .flatten()
                .and_then(|v| v.parse::<i64>().ok())
        };
        {
            let st = self.store.lock().unwrap();
            // Only a full page can leave a hole, so the cache is not read for a short one.
            if msgs.len() >= PAGE {
                let cached_newest = st.latest_compose_ms(conv).ok().flatten();
                let (reference, trust_overlap) = gap_reference(cached_newest, read_marker(&st));
                let cached = |id: &str| trust_overlap && st.message(id).ok().flatten().is_some();
                if let Some((newer, older)) = gap_above_cache(reference, msgs, cached) {
                    tracing::info!(newer, older, "history gap above the cache recorded");
                    if let Err(err) = st.add_history_gap(conv, newer, older) {
                        tracing::warn!(%err, "recording a history gap failed");
                    }
                }
            }
        }
        self.store_messages(msgs, None);
        if let Some(newest) = newest_top_level(msgs) {
            let st = self.store.lock().unwrap();
            if read_marker(&st).is_none_or(|kept| newest > kept)
                && let Err(err) = st.set_kv(&marker_key, &newest.to_string())
            {
                tracing::warn!(%err, "recording the synced page edge failed");
            }
        }
    }

    /// Reads the holes in the cache that the rows of `range` reach into, each from its newer edge
    /// down (a few pages at most per call). Returns false when the network read failed, or when
    /// there is no network (demo mode): the window must not grow over a hole. A hole above the
    /// anchor of an anchored window that a call does not close stays a hole; the window stops at
    /// it ([`window_rows`]) and the next call reads on.
    pub(super) async fn fill_history_gaps(self: &Arc<Self>, conv: &str, range: GapRange) -> bool {
        for _ in 0..GAP_PAGES {
            let gap = {
                let st = self.store.lock().unwrap();
                let gaps = st.history_gaps(conv).unwrap_or_default();
                if gaps.is_empty() {
                    return true;
                }
                match range {
                    GapRange::Newest(rows) => {
                        let rows = st.messages_before(conv, None, rows);
                        let oldest = rows.ok().and_then(|r| r.first().map(|m| m.compose_ms));
                        oldest.and_then(|oldest| gap_to_fill(&gaps, oldest))
                    }
                    GapRange::Around {
                        anchor_ms,
                        before,
                        after,
                    } => {
                        let rows = st
                            .messages_around(conv, anchor_ms, before, after)
                            .unwrap_or_default();
                        match (rows.first(), rows.last()) {
                            (Some(first), Some(last)) => {
                                gap_in_window(&gaps, first.compose_ms, anchor_ms, last.compose_ms)
                            }
                            _ => None,
                        }
                    }
                }
            };
            let Some(gap) = gap else { return true };
            if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
                return false;
            }
            self.ui.loading_older(true);
            let page = self
                .client
                .messages(conv, Some(gap.newer_ms), PAGE as u32)
                .await;
            self.ui.loading_older(false);
            let page = match page {
                Ok(page) => page,
                Err(err) => {
                    tracing::warn!(%err, "reading a history gap failed");
                    return false;
                }
            };
            self.store_messages(&page.messages, None);
            let st = self.store.lock().unwrap();
            let done = match gap_step(&gap, &page.messages) {
                GapStep::Close => st.remove_history_gap(conv, gap.newer_ms),
                GapStep::Shrink(to) => st.shrink_history_gap(conv, gap.newer_ms, to),
            };
            if let Err(err) = done {
                tracing::warn!(%err, "updating a history gap failed");
                return false;
            }
        }
        true
    }

    pub(super) fn store_messages(&self, msgs: &[Message], parent: Option<&str>) {
        let mut st = self.store.lock().unwrap();
        let rows: Vec<_> = msgs
            .iter()
            .filter(|m| !m.message_type.starts_with("Control/"))
            .map(|m| row_from_message(m, parent))
            .collect();
        // One transaction for the page: the store lock is held for one commit, not one per row.
        if let Err(err) = st.upsert_messages(&rows) {
            tracing::warn!(%err, "storing messages failed");
        }
        for m in msgs {
            if m.message_type.starts_with("Control/") {
                continue;
            }
            if m.sender_mri == self.me
                && let Some(cmid) = &m.client_message_id
            {
                // History shows a message we sent: it no longer waits in the outbox.
                let _ = super::outbox::forget_outbox_item(&st, cmid);
                self.view.lock().unwrap().pending.retain(|(c, _)| c != cmid);
            }
        }
    }

    /// Reads the open chat `id` up to its newest message the store has, when it holds something
    /// unread: the chat turns read here at once and the position goes to the service in the
    /// background through [`Engine::send_read`] (so a status that is not Available keeps it
    /// back). A message that came while the window was out of focus, or a chat opened while the
    /// service did not answer, is read this way when the user is back at it. Nothing happens for
    /// a chat that is not the open one or that was marked unread on purpose while open.
    pub(super) fn read_open_chat(self: &Arc<Self>, id: &str) {
        {
            let v = self.view.lock().unwrap();
            if v.current.as_deref() != Some(id) || v.keep_unread.as_deref() == Some(id) {
                return;
            }
        }
        let (row, newest) = {
            let st = self.store.lock().unwrap();
            let row = st.conversation(id).ok().flatten();
            let newest = st
                .messages_before(id, None, 20)
                .unwrap_or_default()
                .into_iter()
                .find(|m| m.message_type.starts_with("RichText") || m.message_type == "Text");
            (row, newest)
        };
        let (Some(row), Some(newest)) = (row, newest) else {
            return;
        };
        let unseen = newest.sender_mri != self.me && newest.compose_ms > row.read_horizon_ms;
        if !(row.unread || unseen) {
            return;
        }
        let _ = self.store.lock().unwrap().mark_read(id, newest.compose_ms);
        self.mark(|d| {
            d.chats = true;
            d.teams = true;
        });
        let e = self.clone();
        let point = super::away_reads::read_point(
            id,
            &newest.id,
            newest.compose_ms,
            newest.client_message_id.clone(),
        );
        tokio::spawn(async move {
            if let Err(err) = e.send_read(&point.conversation_id, &point).await {
                tracing::debug!(%err, "mark read failed");
            }
        });
    }

    pub(super) async fn open(
        self: &Arc<Self>,
        id: String,
        title: Option<String>,
    ) -> anyhow::Result<()> {
        let started = std::time::Instant::now();
        let (row, cached) = {
            let st = self.store.lock().unwrap();
            let row = st.conversation(&id)?;
            let cached = !st.messages_before(&id, None, 1)?.is_empty();
            (row, cached)
        };
        let what = match row.as_ref().map(|c| c.kind) {
            Some(ConvKind::Channel) => "channel",
            _ => "chat",
        };
        // The read horizon before this open moves it: the "New messages" divider goes there.
        let kind = row.as_ref().map(|c| c.kind);
        let marker = row.filter(|c| c.unread).map(|c| c.read_horizon_ms);
        let open_at = self.cfg.lock().unwrap().open_chat_at;
        self.flush_draft();
        self.flush_chat_note();
        {
            let mut v = self.view.lock().unwrap();
            if v.current.as_deref() == Some(id.as_str()) && v.thread_root.is_none() && !v.not_member
            {
                // The same chat again: nothing to open, but what came while it was open and
                // unseen (a window out of focus) is read now.
                drop(v);
                self.read_open_chat(&id);
                return Ok(());
            }
            v.current = Some(id.clone());
            v.current_title = title.unwrap_or_default();
            v.thread_root = None;
            v.limit = PAGE;
            v.window = Window::Newest;
            v.older_done = false;
            v.reply_to = None;
            if v.editing.take().is_some() {
                self.ui.inline_edit(String::new(), String::new());
            }
            v.selected.clear();
            v.fresh.clear();
            v.forward = None;
            v.keep_unread = None;
            v.unread_marker = marker;
            v.open_at = open_at;
            v.opening = true;
            v.reads_deferred = !self.connected.load(std::sync::atomic::Ordering::Relaxed);
            v.loaded = false;
            v.not_member = false;
            v.at_bottom = true;
            v.new_count = 0;
        }
        self.ui.selection(false, 0);
        self.ui.new_count(0);
        self.ui.unavailable(String::new(), String::new());
        // The thread panel (and its message box) was the previous channel's.
        self.thread_panel_left();
        // Shows the chat's stored draft and reply target (or clears the reply bar).
        self.restore_draft(&id);
        // And its private note.
        self.restore_chat_note(&id);
        self.push_attachments();
        self.on_chat_opened(&id);
        // The header (title, avatar and member count) switches to this chat at once, from its
        // list row: left to the render tick, the members' answer showed this chat's count under
        // the previous chat's title.
        self.render_header();
        self.find_chat_opened(&id);
        self.scheduled_chat_opened();
        // The header and the posts the store has show at once (the next render tick); the
        // newest page is read behind a loading line.
        self.mark(|d| {
            d.header = true;
            d.messages = true;
            d.scroll = true;
            d.chats = true;
        });
        let offline = self.offline.load(std::sync::atomic::Ordering::Relaxed);
        self.ui.loading_latest(!offline);
        let fetched = self.newest_page(&id).await;
        if self.view.lock().unwrap().current.as_deref() == Some(id.as_str()) {
            self.ui.loading_latest(false);
        }
        let page = match fetched {
            Ok(p) => p,
            Err(e) if is_soft_deleted(&e.to_string()) => {
                self.store.lock().unwrap().delete_conversation(&id)?;
                self.mark(|d| {
                    d.chats = true;
                    d.teams = true;
                });
                anyhow::bail!("This conversation was deleted.");
            }
            // The session is not refreshed yet (a cache-first start): the saved messages stay on
            // screen without a note, and the sync that runs once online reads the newest page.
            Err(teams_proto::Error::NotReady) => {
                tracing::debug!("chat history waits for the session refresh, showing the cache");
                self.view.lock().unwrap().loaded = true;
                self.mark(|d| d.messages = true);
                return Ok(());
            }
            // No answer (a dropped connection, a suspend, no network): the saved messages are
            // already on screen, so say so quietly and try again instead of a red error.
            Err(e) if read_may_work_again(&e) => {
                tracing::warn!(err = %e, "chat history fetch failed, showing the cache");
                self.view.lock().unwrap().loaded = true;
                self.mark(|d| d.messages = true);
                self.ui.info(OPEN_OFFLINE.into());
                self.retry_history(id);
                return Ok(());
            }
            // Teams lists a meeting chat the user was invited to, but only a member can read it:
            // the pane says so (and drops the composer) instead of a red error.
            Err(e @ teams_proto::Error::NotMember { .. }) => {
                tracing::info!(err = %e, "not a member of the opened chat");
                self.view.lock().unwrap().not_member = true;
                self.view.lock().unwrap().loaded = true;
                self.ui
                    .unavailable(id.clone(), not_member_text(kind, &id).into());
                self.mark(|d| d.messages = true);
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        self.store_newest_page(&id, &page.messages);
        self.view.lock().unwrap().loaded = true;
        self.mark(|d| {
            d.messages = true;
            d.scroll = true;
            d.chats = true;
        });
        tracing::info!(
            cached,
            fetched = page.messages.len(),
            "{what} opened in {} ms",
            started.elapsed().as_millis()
        );
        // The read position goes to the server in the background: the posts never wait for it.
        if let Some(last) = page.messages.iter().rev().find(|m| m.is_chat_content()) {
            self.store.lock().unwrap().mark_read(&id, last.compose_ms)?;
            let (e, id, last) = (self.clone(), id.clone(), last.clone());
            tokio::spawn(async move {
                if let Err(err) = e.send_read(&id, &last).await {
                    tracing::debug!(%err, "mark read failed");
                }
            });
        }
        self.prefetch_threads(&id);
        Ok(())
    }

    /// The newest page of a chat's history (tests can make it fail).
    async fn newest_page(
        &self,
        id: &str,
    ) -> teams_proto::Result<teams_proto::chatsvc::HistoryPage> {
        #[cfg(test)]
        if let Some(e) = self.history_error.lock().unwrap().take() {
            return Err(e);
        }
        self.client.messages(id, None, PAGE as u32).await
    }

    /// Tests: the next newest-page read of an opened chat fails with `e`.
    #[cfg(test)]
    pub(crate) fn test_fail_history(&self, e: teams_proto::Error) {
        *self.history_error.lock().unwrap() = Some(e);
    }

    /// Fetches the open chat's newest page again after a fetch got no answer: a few times, further
    /// apart each time, and only while the chat is still open.
    fn retry_history(self: &Arc<Self>, id: String) {
        let e = self.clone();
        tokio::spawn(async move {
            for wait in HISTORY_RETRY {
                tokio::time::sleep(wait).await;
                if e.view.lock().unwrap().current.as_deref() != Some(id.as_str()) {
                    return;
                }
                match e.client.messages(&id, None, PAGE as u32).await {
                    Ok(page) => {
                        e.store_newest_page(&id, &page.messages);
                        e.mark(|d| {
                            d.messages = true;
                            d.scroll = true;
                        });
                        // The open that failed never read the chat.
                        e.read_open_chat(&id);
                        return;
                    }
                    Err(err) => tracing::warn!(%err, "chat history retry failed"),
                }
            }
        });
    }

    pub(super) async fn load_older(self: &Arc<Self>) -> anyhow::Result<()> {
        let (conv, thread, limit, done, window) = {
            let v = self.view.lock().unwrap();
            (
                v.current.clone(),
                v.thread_root.clone(),
                v.limit,
                v.older_done,
                v.window,
            )
        };
        let Some(conv) = conv else { return Ok(()) };
        if thread.is_some() {
            return Ok(());
        }
        // `done`: the server has nothing older than the oldest stored row (for a channel: its
        // first post was read). A window a jump left short of that row still takes the stored rows
        // above it.
        if window.is_anchored() {
            let done = done || self.history_started(&conv);
            return self.load_older_anchored(&conv, window, done).await;
        }
        // The list asks near the top, and now from 1.5 screens away: history that already ended
        // is not asked for again.
        if done {
            let stored_above = self
                .store
                .lock()
                .unwrap()
                .messages_before(&conv, None, limit + 1)?
                .len()
                > limit;
            if !stored_above {
                return Ok(());
            }
        }
        // A window reaching a hole in the cache reads it first (chats and channels alike).
        if !self
            .fill_history_gaps(&conv, GapRange::Newest(limit + PAGE))
            .await
        {
            return Ok(());
        }
        let (cached, is_channel) = {
            let st = self.store.lock().unwrap();
            let channel = st
                .conversation(&conv)?
                .is_some_and(|c| c.kind == ConvKind::Channel);
            (st.messages_before(&conv, None, limit + PAGE)?, channel)
        };
        if is_channel {
            // Nothing above what is shown, and the server has nothing older: nothing to do.
            if cached.len() <= limit && self.history_started(&conv) {
                return Ok(());
            }
            if cached.len() < limit + PAGE
                && let Some(oldest) = cached.first().map(|m| m.compose_ms)
            {
                self.ui.loading_older(true);
                self.older_posts(&conv, oldest).await;
                self.ui.loading_older(false);
            }
        } else if cached.len() < limit + PAGE && !done {
            let oldest = cached.first().map(|m| m.compose_ms);
            if let Some(oldest) = oldest {
                self.ui.loading_older(true);
                let page = self.client.messages(&conv, Some(oldest), PAGE as u32).await;
                self.ui.loading_older(false);
                if let Ok(page) = page {
                    if page.messages.is_empty() {
                        self.view.lock().unwrap().older_done = true;
                        return Ok(());
                    }
                    self.store_messages(&page.messages, None);
                }
            }
        }
        // The first row shown now stays where it is once the older rows are above it.
        let first = self
            .store
            .lock()
            .unwrap()
            .messages_before(&conv, None, limit)?
            .first()
            .map(|m| m.id.clone());
        {
            let mut v = self.view.lock().unwrap();
            v.limit = limit + PAGE;
            v.older_anchor = first;
        }
        self.mark(|d| d.messages = true);
        Ok(())
    }

    /// [`Self::load_older`] for a window anchored on a message: `PAGE` more rows above it from
    /// the store (holes in them read first), one page from the server when the store has nothing
    /// older and the server may have more (not `done`; a channel reads on past pages of replies
    /// only, `older_posts`), and the newest rows go past [`WINDOW_ROWS`]. The row that was first
    /// stays in place (in a Posts tab, the post at the view's top: with the newest posts on top
    /// the newest rows that go are above it).
    async fn load_older_anchored(
        self: &Arc<Self>,
        conv: &str,
        window: Window,
        done: bool,
    ) -> anyhow::Result<()> {
        let Window::Anchored {
            anchor_ms,
            before,
            after,
        } = window
        else {
            return Ok(());
        };
        let grown = Window::Anchored {
            anchor_ms,
            before: before + PAGE,
            after,
        };
        let range = GapRange::Around {
            anchor_ms,
            before: before + PAGE,
            after,
        };
        if !self.fill_history_gaps(conv, range).await {
            return Ok(());
        }
        let (mut rows, store_start) = {
            let st = self.store.lock().unwrap();
            let start = st.oldest_compose_ms(conv).ok().flatten();
            (window_rows(&st, conv, 0, grown), start)
        };
        let above = rows.iter().filter(|r| r.compose_ms < anchor_ms).count();
        let oldest_read = rows.first().map(|r| r.compose_ms);
        let offline = self.offline.load(std::sync::atomic::Ordering::Relaxed);
        let channel = self.is_channel(conv);
        // The store has nothing older than the window (no hole stopped it): the server's next page,
        // as the newest window reads it.
        if above < before + PAGE
            && !offline
            && !done
            && let Some(oldest) = oldest_read.filter(|ms| Some(*ms) == store_start)
        {
            self.ui.loading_older(true);
            if channel {
                self.older_posts(conv, oldest).await;
                self.ui.loading_older(false);
                rows = window_rows(&self.store.lock().unwrap(), conv, 0, grown);
            } else {
                let page = self.client.messages(conv, Some(oldest), PAGE as u32).await;
                self.ui.loading_older(false);
                match page {
                    Ok(page) if page.messages.is_empty() => {
                        self.view.lock().unwrap().older_done = true;
                    }
                    Ok(page) => {
                        self.store_messages(&page.messages, None);
                        rows = window_rows(&self.store.lock().unwrap(), conv, 0, grown);
                    }
                    Err(err) => tracing::warn!(%err, "reading older messages failed"),
                }
            }
        }
        let last_is_newest = self.is_newest_row(conv, rows.last());
        let times: Vec<i64> = rows.iter().map(|r| r.compose_ms).collect();
        let Some(next) = next_window(&times, anchor_ms, false, last_is_newest) else {
            return Ok(());
        };
        let keep = {
            let mut v = self.view.lock().unwrap();
            if v.current.as_deref() != Some(conv) || v.window != window || next.window == window {
                return Ok(());
            }
            // The row that was first stays where it is once the older rows are above it.
            v.older_anchor = v.shown_order.first().cloned();
            if next.window == Window::Newest {
                v.limit = next.limit;
            }
            v.window = next.window;
            channel.then(|| shown_top(&v, conv)).flatten()
        };
        if let Some(id) = keep {
            self.keep_post_in_view(id);
        }
        self.mark(|d| d.messages = true);
        Ok(())
    }

    /// The list of a window anchored on a message nears its newer end: `PAGE` more rows below it
    /// from the store (holes in them read first; the window stops at one that is still open), the
    /// oldest rows go past [`WINDOW_ROWS`] with the row at the top of the view kept in place, and
    /// once the rows reach the newest stored one the window is the newest window again.
    pub(super) async fn load_newer(self: &Arc<Self>) -> anyhow::Result<()> {
        let (conv, window) = {
            let v = self.view.lock().unwrap();
            (v.current.clone(), v.window)
        };
        let (
            Some(conv),
            Window::Anchored {
                anchor_ms,
                before,
                after,
            },
        ) = (conv, window)
        else {
            return Ok(());
        };
        let range = GapRange::Around {
            anchor_ms,
            before,
            after: after + PAGE,
        };
        // A hole left open (no network) is not crossed: `window_rows` stops at it.
        self.fill_history_gaps(&conv, range).await;
        let grown = Window::Anchored {
            anchor_ms,
            before,
            after: after + PAGE,
        };
        let rows = window_rows(&self.store.lock().unwrap(), &conv, 0, grown);
        let last_is_newest = self.is_newest_row(&conv, rows.last());
        let times: Vec<i64> = rows.iter().map(|r| r.compose_ms).collect();
        let Some(next) = next_window(&times, anchor_ms, true, last_is_newest) else {
            return Ok(());
        };
        let channel = self.is_channel(&conv);
        let keep = {
            let mut v = self.view.lock().unwrap();
            if v.current.as_deref() != Some(conv.as_str())
                || v.window != window
                || next.window == window
            {
                return Ok(());
            }
            if next.kept.start > 0 {
                // The oldest rows went: the row at the top of the view stays where it is (the
                // list keeps the row it shows there; this one when that is gone).
                v.older_anchor = rows.get(next.kept.start).map(|r| r.id.clone());
            }
            if next.window == Window::Newest {
                v.limit = next.limit;
            }
            v.window = next.window;
            // The Posts tab keeps the post at the view's top in place: the newer rows come in
            // above it with the newest posts on top, and the oldest go above it without.
            channel.then(|| shown_top(&v, &conv)).flatten()
        };
        if let Some(id) = keep {
            self.keep_post_in_view(id);
        }
        self.mark(|d| d.messages = true);
        Ok(())
    }

    /// The window a jump to the row composed at `anchor_ms` lands in: [`LAND_BEFORE`] rows above
    /// it and the rest of [`WINDOW_ROWS`] from it on, stopping at a hole in the cache; or, when
    /// that reaches the newest stored row, the newest window of those rows (the list follows the
    /// chat again once it is at the bottom). Returns the window and, for a newest one, its
    /// `limit`. A channel's Posts tab lands the same way (its rows are its posts).
    pub(super) fn landing_window(&self, conv: &str, anchor_ms: i64) -> (Window, usize) {
        let st = self.store.lock().unwrap();
        let target = Window::Anchored {
            anchor_ms,
            before: LAND_BEFORE,
            after: WINDOW_ROWS - LAND_BEFORE,
        };
        let rows = window_rows(&st, conv, 0, target);
        let newest = newest_row_id(&st, conv);
        let last_is_newest = rows.last().map(|r| &r.id) == newest.as_ref();
        let times: Vec<i64> = rows.iter().map(|r| r.compose_ms).collect();
        match next_window(&times, anchor_ms, true, last_is_newest) {
            Some(next) => (next.window, next.limit),
            None => (Window::Newest, PAGE),
        }
    }

    /// Whether `row` is the newest stored top-level row of `conv`.
    fn is_newest_row(&self, conv: &str, row: Option<&MessageRow>) -> bool {
        let newest = newest_row_id(&self.store.lock().unwrap(), conv);
        row.is_some_and(|r| Some(&r.id) == newest.as_ref())
    }
}

/// The row at the top of the open list `conv` as the list last reported it (`Cmd::RowsShown`).
fn shown_top(v: &super::View, conv: &str) -> Option<String> {
    match &v.shown {
        Some((c, top, _)) if c == conv && !top.is_empty() => Some(top.clone()),
        _ => None,
    }
}

/// How many rows above its target a jump's window holds (`Engine::landing_window`).
pub(super) const LAND_BEFORE: usize = 20;

/// The rows whose holes [`Engine::fill_history_gaps`] reads.
#[derive(Debug, Clone, Copy)]
pub(super) enum GapRange {
    /// The newest this many rows.
    Newest(usize),
    /// The rows of a window anchored on `anchor_ms` with this many rows on each side.
    Around {
        anchor_ms: i64,
        before: usize,
        after: usize,
    },
}

/// The id of the newest stored top-level row of `conv`.
fn newest_row_id(st: &store::Store, conv: &str) -> Option<String> {
    st.messages_before(conv, None, 1)
        .ok()
        .and_then(|mut r| r.pop())
        .map(|r| r.id)
}

/// The rows of `conv` a window shows, ascending: the newest `limit`, or for a window anchored on
/// a message the rows around it out to the first hole in the cache on each side ([`contiguous`]),
/// so rows on both sides of a hole are never drawn as neighbours.
pub(super) fn window_rows(
    st: &store::Store,
    conv: &str,
    limit: usize,
    window: Window,
) -> Vec<MessageRow> {
    match window {
        Window::Newest => st.messages_before(conv, None, limit).unwrap_or_default(),
        Window::Anchored {
            anchor_ms,
            before,
            after,
        } => {
            let mut rows = st
                .messages_around(conv, anchor_ms, before, after)
                .unwrap_or_default();
            let gaps = st.history_gaps(conv).unwrap_or_default();
            if !gaps.is_empty() {
                let times: Vec<i64> = rows.iter().map(|r| r.compose_ms).collect();
                let keep = contiguous(&times, &gaps, anchor_ms);
                rows.truncate(keep.end);
                rows.drain(..keep.start);
            }
            rows
        }
    }
}

/// What a window becomes after it read rows (their compose times `times`, ascending, without a
/// hole between them).
#[derive(Debug, PartialEq)]
struct Next {
    window: Window,
    /// The rows of `times` the window keeps.
    kept: Range<usize>,
    /// For a newest window: its `limit` (how many rows were kept).
    limit: usize,
}

/// The window that holds the rows read (`times`): at most [`WINDOW_ROWS`] of them, without the
/// oldest when it grew at its newer end (`grew_newer`) or the newest when it grew at its older
/// end, anchored on `anchor_ms` (or the nearest row kept). When the rows kept end with the newest
/// stored row (`last_is_newest`: the last row read is it, and it is kept) it is the newest window
/// again. `None` when nothing was read.
fn next_window(
    times: &[i64],
    anchor_ms: i64,
    grew_newer: bool,
    last_is_newest: bool,
) -> Option<Next> {
    let len = times.len();
    if len == 0 {
        return None;
    }
    let extra = len.saturating_sub(WINDOW_ROWS);
    let kept = if grew_newer {
        extra..len
    } else {
        0..len - extra
    };
    let limit = kept.len();
    if last_is_newest && kept.end == len {
        return Some(Next {
            window: Window::Newest,
            kept,
            limit,
        });
    }
    let rows = &times[kept.clone()];
    let anchor_ms = anchor_ms.clamp(rows[0], rows[rows.len() - 1]);
    let before = rows.partition_point(|&t| t < anchor_ms);
    Some(Next {
        window: Window::Anchored {
            anchor_ms,
            before,
            after: rows.len() - before,
        },
        kept,
        limit,
    })
}

/// The rows of an anchored window that can be shown together (`times`, their compose times,
/// ascending): from the anchor's row (the first at or after `anchor_ms`, else the last) out to
/// each side, up to the first hole in the cache (`gaps`) between two neighbouring rows.
fn contiguous(times: &[i64], gaps: &[HistoryGap], anchor_ms: i64) -> Range<usize> {
    if times.is_empty() {
        return 0..0;
    }
    let apart = |older: i64, newer: i64| {
        gaps.iter()
            .any(|g| older <= g.older_ms && g.newer_ms <= newer)
    };
    let pivot = times
        .partition_point(|&t| t < anchor_ms)
        .min(times.len() - 1);
    let mut lo = pivot;
    while lo > 0 && !apart(times[lo - 1], times[lo]) {
        lo -= 1;
    }
    let mut hi = pivot + 1;
    while hi < times.len() && !apart(times[hi - 1], times[hi]) {
        hi += 1;
    }
    lo..hi
}

/// The hole a window anchored on `anchor_ms` with rows from `oldest` to `newest` reaches into:
/// first one below the anchor (read from its newer edge down, the rows next to the anchor come
/// first), then one above it ([`gap_to_fill_after`]).
fn gap_in_window(
    gaps: &[HistoryGap],
    oldest: i64,
    anchor_ms: i64,
    newest: i64,
) -> Option<HistoryGap> {
    let below: Vec<HistoryGap> = gaps
        .iter()
        .filter(|g| g.newer_ms <= anchor_ms)
        .copied()
        .collect();
    gap_to_fill(&below, oldest).or_else(|| gap_to_fill_after(gaps, anchor_ms, newest))
}

/// The hole a window of cached rows from `anchor_ms` up to `through_ms` crosses (it has rows on
/// both sides of it): the oldest such, the first the window meets going newer.
fn gap_to_fill_after(gaps: &[HistoryGap], anchor_ms: i64, through_ms: i64) -> Option<HistoryGap> {
    gaps.iter()
        .filter(|g| g.older_ms >= anchor_ms && g.newer_ms <= through_ms)
        .min_by_key(|g| g.older_ms)
        .copied()
}

/// Whether a conversation belongs in the lists: a channel only while its team lists it (once
/// the teams were read).
fn channel_listed(kind: ConvKind, teams_known: bool, in_a_team: bool) -> bool {
    kind != ConvKind::Channel || !teams_known || in_a_team
}

/// What the conversation pane says for a chat whose messages the user may not read.
fn not_member_text(kind: Option<ConvKind>, id: &str) -> &'static str {
    if kind == Some(ConvKind::Meeting) || super::call::is_meeting_chat(id) {
        "You're not in this meeting chat yet. It becomes available after you join the meeting."
    } else {
        "You're no longer a member of this conversation."
    }
}

/// The chat service's answer for a deleted channel or chat.
fn is_soft_deleted(err: &str) -> bool {
    err.contains("SoftDeleted") || err.contains("soft-deleted")
}

/// The hole a freshly fetched newest page leaves above the cache, as `(newer_ms, older_ms)`: a
/// full page that shares no message with the cache and starts after the newest cached message
/// means more than a page arrived since the cache was last updated, so the messages in between
/// are missing. `cached_newest` is the newest cached top-level compose time (read before the
/// page is stored), `is_cached` tells whether a message id is already in the cache.
fn gap_above_cache(
    cached_newest: Option<i64>,
    page: &[Message],
    is_cached: impl Fn(&str) -> bool,
) -> Option<(i64, i64)> {
    let newest = cached_newest?;
    let oldest = page.iter().map(|m| m.compose_ms).min()?;
    (page.len() >= PAGE && oldest > newest && !page.iter().any(|m| is_cached(&m.id)))
        .then_some((oldest, newest))
}

/// What to measure a newest page against: `(compose time, whether a page message already in the
/// cache proves the history contiguous)`. `synced` is the newest top-level message a previous
/// page fetch stored. While it is at or below the cache's newest message, later cached messages
/// came from elsewhere (a live push), so they neither count as the end of the synced history nor
/// as an overlap. A marker ahead of the cache (the cache was trimmed) falls back to the cache.
fn gap_reference(cached_newest: Option<i64>, synced: Option<i64>) -> (Option<i64>, bool) {
    match (cached_newest, synced) {
        (Some(newest), Some(synced)) if synced <= newest => (Some(synced), false),
        _ => (cached_newest, true),
    }
}

/// The compose time of the newest top-level message of a page (what the cache's own newest is
/// measured on): replies and control messages do not count.
fn newest_top_level(page: &[Message]) -> Option<i64> {
    page.iter()
        .filter(|m| m.parent_id.is_none() && !m.message_type.starts_with("Control/"))
        .map(|m| m.compose_ms)
        .max()
}

/// The gap a window of cached rows reaching down to `window_oldest` crosses: the newest gap
/// whose newer edge is above it. Rows below that edge cannot be shown before the gap is read.
fn gap_to_fill(gaps: &[HistoryGap], window_oldest: i64) -> Option<HistoryGap> {
    gaps.iter()
        .filter(|g| g.newer_ms > window_oldest)
        .max_by_key(|g| g.newer_ms)
        .copied()
}

/// What a page read from a gap's newer edge does to the gap.
#[derive(Debug, PartialEq)]
enum GapStep {
    /// The page reached (or passed) the older edge, or the server has nothing more: it is closed.
    Close,
    /// Messages down to this compose time are cached now; the gap's newer edge moves there.
    Shrink(i64),
}

fn gap_step(gap: &HistoryGap, page: &[Message]) -> GapStep {
    match page.iter().map(|m| m.compose_ms).min() {
        Some(oldest) if page.len() >= PAGE && oldest < gap.newer_ms && oldest > gap.older_ms => {
            GapStep::Shrink(oldest)
        }
        _ => GapStep::Close,
    }
}

#[cfg(test)]
mod gap_tests {
    use super::*;

    fn msg(id: &str, ms: i64) -> Message {
        Message {
            id: id.into(),
            conversation_id: "c".into(),
            parent_id: None,
            sender_mri: "8:orgid:a".into(),
            sender_name: "A".into(),
            compose_ms: ms,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content: String::new(),
            client_message_id: None,
            reactions: vec![],
            files: vec![],
            subject: None,
            mentions: vec![],
            card: None,
            importance: Default::default(),
            announcement: None,
            language_stamp: None,
            acknowledged_by: Vec::new(),
            links: vec![],
        }
    }

    /// A full page of messages composed at `from..from + PAGE`.
    fn full_page(from: i64) -> Vec<Message> {
        (0..PAGE as i64)
            .map(|i| msg(&format!("m{}", from + i), from + i))
            .collect()
    }

    fn gap(newer_ms: i64, older_ms: i64) -> HistoryGap {
        HistoryGap { newer_ms, older_ms }
    }

    #[test]
    fn a_full_page_above_the_cache_that_shares_nothing_is_a_gap() {
        let page = full_page(1000);
        assert_eq!(
            gap_above_cache(Some(500), &page, |_| false),
            Some((1000, 500))
        );
    }

    #[test]
    fn a_live_pushed_message_does_not_hide_the_gap_above_the_last_synced_page() {
        // The last page fetch ended at 500; a live push at 900 was cached after it. The next
        // full newest page (which includes the pushed message) starts above 500.
        let mut page = full_page(1000);
        page[0] = msg("live", 900);
        let (reference, trust_overlap) = gap_reference(Some(900), Some(500));
        assert_eq!(reference, Some(500));
        assert!(!trust_overlap);
        let cached = |id: &str| id == "live";
        assert_eq!(
            gap_above_cache(reference, &page, |id| trust_overlap && cached(id)),
            Some((900, 500))
        );
        // Without the synced marker the push is taken for the cache's newest and the overlap
        // hides the hole.
        let (reference, trust_overlap) = gap_reference(Some(900), None);
        assert_eq!(reference, Some(900));
        assert!(trust_overlap);
        assert_eq!(
            gap_above_cache(reference, &page, |id| trust_overlap && cached(id)),
            None
        );
    }

    #[test]
    fn the_synced_marker_is_ignored_when_it_is_ahead_of_the_cache_or_nothing_is_cached() {
        // The cache lost messages since the marker was written: its own newest counts.
        assert_eq!(gap_reference(Some(400), Some(500)), (Some(400), true));
        // Nothing cached: the page starts the cache, whatever the marker says.
        assert_eq!(gap_reference(None, Some(500)), (None, true));
        // Marker and cache agree.
        assert_eq!(gap_reference(Some(500), Some(500)), (Some(500), false));
    }

    #[test]
    fn the_synced_marker_is_the_newest_top_level_message_of_the_page() {
        let mut page = full_page(1000);
        let mut reply = msg("reply", 5000);
        reply.parent_id = Some("m1000".into());
        page.push(reply);
        let mut control = msg("ctl", 6000);
        control.message_type = "Control/Typing".into();
        page.push(control);
        assert_eq!(newest_top_level(&page), Some(1000 + PAGE as i64 - 1));
        assert_eq!(newest_top_level(&[]), None);
    }
    #[test]
    fn no_gap_without_a_cache_a_short_page_or_an_overlap() {
        let page = full_page(1000);
        // Nothing cached: the page is the start of the cache.
        assert_eq!(gap_above_cache(None, &page, |_| false), None);
        // A short page is the whole history since the cache (or a young chat).
        assert_eq!(
            gap_above_cache(Some(500), &page[..PAGE - 1], |_| false),
            None
        );
        assert_eq!(gap_above_cache(Some(500), &[], |_| false), None);
        // The page shares a message with the cache: the history is contiguous.
        assert_eq!(gap_above_cache(Some(500), &page, |id| id == "m1030"), None);
        // The page starts inside what is cached.
        assert_eq!(gap_above_cache(Some(1010), &page, |_| false), None);
    }

    #[test]
    fn the_window_picks_the_newest_gap_it_reaches_into() {
        let gaps = [gap(900, 700), gap(300, 100)];
        // Rows end above both gaps: nothing to read.
        assert_eq!(gap_to_fill(&gaps, 950), None);
        // Down to the newer edge exactly is not across it.
        assert_eq!(gap_to_fill(&gaps, 900), None);
        // Rows reach below the newest gap's newer edge, whatever lies beneath.
        assert_eq!(gap_to_fill(&gaps, 800), Some(gap(900, 700)));
        assert_eq!(gap_to_fill(&gaps, 50), Some(gap(900, 700)));
        // With only the older gap left it is the one.
        assert_eq!(gap_to_fill(&gaps[1..], 250), Some(gap(300, 100)));
        assert_eq!(gap_to_fill(&[], 0), None);
    }

    #[test]
    fn a_page_inside_the_gap_shrinks_it() {
        let page = full_page(800);
        assert_eq!(gap_step(&gap(900, 700), &page), GapStep::Shrink(800));
        assert_eq!(gap_step(&gap(2000, 700), &page), GapStep::Shrink(800));
    }

    #[test]
    fn a_page_that_reaches_the_older_edge_or_ends_the_history_closes_it() {
        // The page's oldest message is at or below the older edge.
        assert_eq!(gap_step(&gap(2000, 830), &full_page(800)), GapStep::Close);
        assert_eq!(gap_step(&gap(2000, 800), &full_page(800)), GapStep::Close);
        // A short or empty page: the server has nothing older.
        assert_eq!(
            gap_step(&gap(2000, 10), &full_page(800)[..5]),
            GapStep::Close
        );
        assert_eq!(gap_step(&gap(2000, 10), &[]), GapStep::Close);
        // A page that does not go below the anchor cannot loop forever.
        assert_eq!(gap_step(&gap(800, 10), &full_page(800)), GapStep::Close);
    }

    #[test]
    fn a_window_growing_newer_meets_the_oldest_hole_above_its_anchor() {
        let gaps = [gap(900, 700), gap(500, 300)];
        assert_eq!(gap_to_fill_after(&gaps, 100, 1000), Some(gap(500, 300)));
        assert_eq!(gap_to_fill_after(&gaps, 100, 600), Some(gap(500, 300)));
        // Rows on both sides of a hole: its edges are rows, so they count.
        assert_eq!(gap_to_fill_after(&gaps, 300, 500), Some(gap(500, 300)));
        // The rows end below the hole's newer edge: not across it yet.
        assert_eq!(gap_to_fill_after(&gaps, 100, 450), None);
        // A hole below the anchor is not this side's.
        assert_eq!(gap_to_fill_after(&gaps, 400, 1000), Some(gap(900, 700)));
        assert_eq!(gap_to_fill_after(&gaps, 950, 2000), None);
        assert_eq!(gap_to_fill_after(&[], 0, 1000), None);
    }

    #[test]
    fn a_window_reads_the_hole_below_its_anchor_before_the_one_above() {
        let gaps = [gap(900, 700), gap(200, 100)];
        assert_eq!(gap_in_window(&gaps, 50, 500, 1000), Some(gap(200, 100)));
        // Nothing below reached: the hole above.
        assert_eq!(gap_in_window(&gaps, 250, 500, 1000), Some(gap(900, 700)));
        // Neither reached.
        assert_eq!(gap_in_window(&gaps, 250, 500, 800), None);
        // A hole whose newer edge is the anchor's row is below it.
        assert_eq!(gap_in_window(&gaps, 50, 200, 300), Some(gap(200, 100)));
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    fn gap(newer_ms: i64, older_ms: i64) -> HistoryGap {
        HistoryGap { newer_ms, older_ms }
    }

    /// Compose times of `n` rows, 10 ms apart from 0.
    fn times(n: usize) -> Vec<i64> {
        (0..n as i64).map(|i| i * 10).collect()
    }

    fn anchored(anchor_ms: i64, before: usize, after: usize) -> Window {
        Window::Anchored {
            anchor_ms,
            before,
            after,
        }
    }

    #[test]
    fn an_anchored_window_never_holds_more_than_its_budget() {
        for n in [1, 59, 60, 239, 240, 241, 300, 480, 2000] {
            let t = times(n);
            for grew_newer in [true, false] {
                for anchor in [i64::MIN, 0, t[n / 2], t[n - 1], i64::MAX] {
                    let next = next_window(&t, anchor, grew_newer, false).unwrap();
                    assert!(next.kept.len() <= WINDOW_ROWS, "{n} rows kept {next:?}");
                    assert_eq!(next.kept.len(), n.min(WINDOW_ROWS));
                    let Window::Anchored { before, after, .. } = next.window else {
                        panic!("the newest row was not read: {next:?}");
                    };
                    assert_eq!(
                        before + after,
                        next.kept.len(),
                        "the window holds exactly the rows kept ({n}, {anchor})"
                    );
                }
            }
        }
    }

    #[test]
    fn growing_newer_drops_the_oldest_rows_and_the_anchor_follows_when_its_row_goes() {
        let t = times(300);
        // The anchor's row (row 100) is kept: it stays, with the rows kept above it.
        let next = next_window(&t, 1000, true, false).unwrap();
        assert_eq!(next.kept, 60..300);
        assert_eq!(next.window, anchored(1000, 40, 200));
        // The anchor's row went: the window starts at the oldest row kept.
        let next = next_window(&t, 0, true, false).unwrap();
        assert_eq!(next.kept, 60..300);
        assert_eq!(next.window, anchored(600, 0, 240));
    }

    #[test]
    fn growing_older_drops_the_newest_rows() {
        let t = times(300);
        let next = next_window(&t, 2000, false, false).unwrap();
        assert_eq!(next.kept, 0..240);
        assert_eq!(next.window, anchored(2000, 200, 40));
        // The anchor's row went: the window ends at the newest row kept.
        let next = next_window(&t, 2900, false, false).unwrap();
        assert_eq!(next.window, anchored(2390, 239, 1));
        // Under the budget nothing goes.
        let next = next_window(&times(100), 500, false, false).unwrap();
        assert_eq!(next.kept, 0..100);
        assert_eq!(next.window, anchored(500, 50, 50));
    }

    #[test]
    fn a_window_whose_rows_reach_the_newest_row_is_the_newest_window_again() {
        let next = next_window(&times(100), 0, true, true).unwrap();
        assert_eq!(next.window, Window::Newest);
        assert_eq!((next.kept, next.limit), (0..100, 100));
        // Over the budget: the newest rows stay, within it.
        let next = next_window(&times(300), 0, true, true).unwrap();
        assert_eq!(next.window, Window::Newest);
        assert_eq!((next.kept, next.limit), (60..300, 240));
        // Grown older past the budget, the newest row went again: still anchored.
        let next = next_window(&times(300), 1000, false, true).unwrap();
        assert!(next.window.is_anchored(), "{next:?}");
        // Grown older within the budget, still down to the newest row.
        let next = next_window(&times(100), 500, false, true).unwrap();
        assert_eq!(next.window, Window::Newest);
    }

    #[test]
    fn nothing_read_is_no_window() {
        assert_eq!(next_window(&[], 0, true, true), None);
        assert_eq!(next_window(&[], 0, false, false), None);
    }

    #[test]
    fn a_window_stops_at_the_first_hole_on_each_side_of_its_anchor() {
        let t = [10, 20, 30, 40, 50, 60];
        // A hole between the rows at 30 and 40 (its edges are those rows).
        let gaps = [gap(40, 30)];
        assert_eq!(contiguous(&t, &gaps, 10), 0..3);
        assert_eq!(contiguous(&t, &gaps, 30), 0..3);
        assert_eq!(contiguous(&t, &gaps, 50), 3..6);
        // An anchor between rows: its row is the first after it.
        assert_eq!(contiguous(&t, &gaps, 35), 3..6);
        // Newer than every row: the newest row is the anchor's.
        assert_eq!(contiguous(&t, &gaps, 100), 3..6);
        // A hole whose edges lie between two rows still parts them.
        assert_eq!(contiguous(&t, &[gap(38, 33)], 10), 0..3);
        // Two holes: the rows between them.
        assert_eq!(contiguous(&t, &[gap(30, 20), gap(50, 40)], 30), 2..4);
        // No hole among the rows: all of them.
        assert_eq!(contiguous(&t, &[], 30), 0..6);
        assert_eq!(contiguous(&t, &[gap(100, 70)], 30), 0..6);
        assert_eq!(contiguous(&t, &[gap(5, 1)], 30), 0..6);
        assert_eq!(contiguous(&[], &gaps, 30), 0..0);
    }
}

#[cfg(test)]
mod deleted_tests {
    use super::*;

    #[test]
    fn a_channel_its_team_no_longer_lists_is_dropped() {
        assert!(channel_listed(ConvKind::Channel, true, true));
        assert!(!channel_listed(ConvKind::Channel, true, false));
        // Without the teams (the read failed) nothing is dropped.
        assert!(channel_listed(ConvKind::Channel, false, false));
        assert!(channel_listed(ConvKind::Group, true, false));
    }

    #[test]
    fn the_not_member_note_names_the_kind_of_chat() {
        let meeting =
            "You're not in this meeting chat yet. It becomes available after you join the meeting.";
        assert_eq!(
            not_member_text(Some(ConvKind::Meeting), "19:x@thread.v2"),
            meeting
        );
        assert_eq!(not_member_text(None, "19:meeting_abc@thread.v2"), meeting);
        let other = "You're no longer a member of this conversation.";
        assert_eq!(
            not_member_text(Some(ConvKind::Group), "19:x@thread.v2"),
            other
        );
        assert_eq!(not_member_text(None, "19:x@thread.v2"), other);
    }

    #[test]
    fn the_soft_deleted_answer_is_recognised() {
        let e = r#"messages: HTTP 404: {"errorCode":404,"message":"{\"subCode\":\"SoftDeleted\",\"details\":\"Thread was not found as it is soft-deleted.\"}"}"#;
        assert!(is_soft_deleted(e));
        assert!(!is_soft_deleted("messages: HTTP 404: not found"));
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;
    use std::time::Duration;

    const CHAT: &str = "19:a_b@unq.gbl.spaces";

    /// An engine with one unread 1:1 chat holding a message from someone else at 300, no network.
    /// The test's status is Busy, so the read it sends is kept back (`away_reads`) and the test
    /// can see it without a service. Each test has its own MRI: the presence is shared by every
    /// engine of the process.
    fn engine(me: &str) -> Arc<Engine> {
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        let store = store::Store::open_in_memory().unwrap();
        store
            .upsert_conversation(&ConversationRow {
                id: CHAT.into(),
                kind: ConvKind::OneOnOne,
                title: "T".into(),
                team_id: None,
                team_name: None,
                last_activity_ms: 300,
                last_preview: String::new(),
                unread: true,
                favorite: false,
                read_horizon_ms: 100,
            })
            .unwrap();
        store
            .upsert_message(&MessageRow {
                id: "300".into(),
                conversation_id: CHAT.into(),
                parent_id: None,
                sender_mri: "8:orgid:other".into(),
                sender_name: "Other".into(),
                compose_ms: 300,
                edited_ms: None,
                deleted: false,
                message_type: "RichText/Html".into(),
                content_html: "<p>hi</p>".into(),
                client_message_id: None,
                reactions_json: "{}".into(),
            })
            .unwrap();
        let client = teams_proto::Client::offline("test").unwrap();
        let e = Engine::new(
            client,
            store,
            session::Config::default(),
            ui,
            me.into(),
            "Me".into(),
        );
        e.test_set_presence(me, "Busy");
        e.view.lock().unwrap().current = Some(CHAT.into());
        e
    }

    fn unread(e: &Engine) -> bool {
        e.store
            .lock()
            .unwrap()
            .conversation(CHAT)
            .unwrap()
            .unwrap()
            .unread
    }

    #[tokio::test]
    async fn a_chat_opened_while_the_service_did_not_answer_is_read_when_it_loads() {
        let e = engine("8:orgid:retry-read");
        e.test_fail_history(teams_proto::Error::NotReady);
        e.view.lock().unwrap().current = None;
        e.open(CHAT.into(), None).await.unwrap();
        // The cache is shown and nothing was read: the page did not arrive.
        assert!(unread(&e));
        // The page arrives later (a retry or the sync once online): storing it reads the chat.
        e.read_open_chat(CHAT);
        settle().await;
        assert!(!unread(&e));
    }

    #[test]
    fn a_500_and_a_broken_answer_are_worth_reading_again_but_a_refusal_is_not() {
        use teams_proto::Error;
        assert!(read_may_work_again(&Error::status("messages", 500, "")));
        assert!(read_may_work_again(&Error::status("messages", 503, "")));
        assert!(read_may_work_again(&Error::NotReady));
        assert!(read_may_work_again(&Error::Json(
            serde_json::from_str::<serde_json::Value>("{").unwrap_err()
        )));
        for refused in [400, 401, 403, 404] {
            assert!(!read_may_work_again(&Error::status(
                "messages", refused, ""
            )));
        }
        assert!(!read_may_work_again(&Error::NotMember {
            context: "messages"
        }));
        // The send path keeps its own rule: a 500 is no retry there.
        assert!(!Error::status("messages", 500, "").is_transient());
    }

    /// Answers one request with `reply`, then closes: what a read sees of a broken answer.
    async fn reqwest_error_for(reply: &'static str) -> teams_proto::Error {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // Building a client installs the TLS provider reqwest needs.
        let _client = teams_proto::Client::offline("test").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            let _ = sock.write_all(reply.as_bytes()).await;
        });
        let resp = reqwest::get(format!("http://{addr}/")).await.unwrap();
        resp.json::<serde_json::Value>().await.unwrap_err().into()
    }

    #[tokio::test]
    async fn an_answer_that_does_not_parse_or_breaks_off_is_worth_reading_again() {
        let decode = reqwest_error_for("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc").await;
        assert!(read_may_work_again(&decode), "{decode}");
        let cut = reqwest_error_for("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc").await;
        assert!(read_may_work_again(&cut), "{cut}");
    }

    #[tokio::test]
    async fn a_500_on_the_newest_page_shows_the_cache_and_reads_again_not_a_blank_chat() {
        let e = engine("8:orgid:read-500");
        e.view.lock().unwrap().current = None;
        e.test_fail_history(teams_proto::Error::status("messages", 500, "boom"));
        // No error to show: it is handled like a missing connection (the cache stays, retried).
        e.open(CHAT.into(), None).await.unwrap();
        assert!(e.view.lock().unwrap().loaded);
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn the_window_back_in_focus_reads_the_open_chat() {
        let e = engine("8:orgid:focus-gain");
        e.focused.store(false, std::sync::atomic::Ordering::Relaxed);
        e.window_changed();
        settle().await;
        assert!(unread(&e), "out of focus: still unread");

        e.focused.store(true, std::sync::atomic::Ordering::Relaxed);
        e.window_changed();
        settle().await;
        assert!(!unread(&e), "back in focus: the chat is read");
        let row = e.store.lock().unwrap().conversation(CHAT).unwrap().unwrap();
        assert_eq!(row.read_horizon_ms, 300);
        // The position went through `send_read` (kept back here: the status is Busy).
        assert_eq!(e.held_read_ms(CHAT, 0), Some(300));
    }

    #[tokio::test]
    async fn a_chat_marked_unread_while_open_stays_unread_on_focus() {
        let e = engine("8:orgid:focus-keep");
        e.view.lock().unwrap().keep_unread = Some(CHAT.into());
        e.window_changed();
        settle().await;
        assert!(unread(&e));
    }

    #[tokio::test]
    async fn clicking_the_open_chat_again_reads_it() {
        let e = engine("8:orgid:focus-click");
        e.open(CHAT.into(), None).await.unwrap();
        settle().await;
        assert!(!unread(&e));
        assert_eq!(e.held_read_ms(CHAT, 0), Some(300));
    }
}
