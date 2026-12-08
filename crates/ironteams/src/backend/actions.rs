//! Message menu actions: copy link, save, pin, mark as unread, forward and multi-select.

use super::mentions::{self, Entry};
use super::{Engine, ForwardState};
use crate::data::{ReactorData, RecipientData, color_for, initials};
use serde_json::Value;
use std::sync::Arc;
use store::{ConvFilter, ConvKind, MessageRow, SavedMessage, UserRow};
use teams_proto::mentions::MentionKind;
use teams_proto::time::now_ms;

/// Teams forwards at most this many messages in one request.
pub(super) const MAX_FORWARD: usize = 5;

/// Rows the forward dialog lists before the user narrows the search.
const RECIPIENT_LIMIT: usize = 40;

/// A recipient of a forward, as far as its mentions go.
struct Target {
    id: String,
    kind: ConvKind,
    team_id: Option<String>,
}

/// The picks of Forward's note that are real mentions in `target`; the others stay plain `@Name`
/// text there. A person means the same in every chat. Everyone is the group chat it was picked in,
/// so it becomes Everyone of each target that is a group chat (the 1:1 chat and the channel have
/// none). A channel is only mentioned in itself, a team and a tag (`tag_team`: the team that owns
/// it) in the channels of their team.
fn mentions_for(
    picked: &[Entry],
    target: &Target,
    tag_team: &dyn Fn(&str) -> Option<String>,
) -> Vec<Entry> {
    let in_channel = target.kind == ConvKind::Channel;
    picked
        .iter()
        .filter_map(|e| {
            let valid = match e.kind {
                MentionKind::Person => true,
                MentionKind::Everyone => target.kind == ConvKind::Group,
                MentionKind::Channel => in_channel && e.mri == target.id,
                MentionKind::Team => {
                    in_channel && target.team_id.as_deref() == Some(e.mri.as_str())
                }
                MentionKind::Tag => {
                    in_channel && target.team_id.is_some() && target.team_id == tag_team(&e.mri)
                }
            };
            valid.then(|| match e.kind {
                MentionKind::Everyone => Entry {
                    mri: target.id.clone(),
                    ..e.clone()
                },
                _ => e.clone(),
            })
        })
        .collect()
}

/// One forward request: the recipients that get this note with these mentions.
struct NoteGroup {
    targets: Vec<String>,
    /// `None` for a blank note.
    html: Option<String>,
    prepared: mentions::Prepared,
}

/// The note of a forward for each recipient (`mentions_for`; the span numbers count the mentions
/// valid there), with the recipients whose note comes out the same sharing one group (one request).
fn note_groups(
    note: &str,
    picked: &[Entry],
    targets: &[Target],
    tag_team: &dyn Fn(&str) -> Option<String>,
    to_html: impl Fn(&str) -> String,
) -> Vec<NoteGroup> {
    let mut groups: Vec<NoteGroup> = Vec::new();
    for t in targets {
        let (html, prepared) =
            mentions::html_with_mentions(note.trim(), &mentions_for(picked, t, tag_team), &to_html);
        match groups.iter_mut().find(|g| g.prepared == prepared) {
            Some(g) => g.targets.push(t.id.clone()),
            None => groups.push(NoteGroup {
                targets: vec![t.id.clone()],
                html: (!note.trim().is_empty()).then_some(html),
                prepared,
            }),
        }
    }
    groups
}

/// Link that opens a message in Teams ("Copy message link").
///
/// Chats use `context={"contextType":"chat"}`. Channel links also carry the thread root
/// (`parentMessageId`) and the message time, which equals the message id.
pub(super) fn message_link(
    conversation_id: &str,
    message_id: &str,
    parent_id: Option<&str>,
    is_channel: bool,
) -> String {
    let base = format!("https://teams.microsoft.com/l/message/{conversation_id}/{message_id}");
    if is_channel {
        let parent = parent_id.unwrap_or(message_id);
        format!(
            "{base}?parentMessageId={parent}&createdTime={message_id}\
             &context=%7B%22contextType%22%3A%22channel%22%7D"
        )
    } else {
        format!("{base}?context=%7B%22contextType%22%3A%22chat%22%7D")
    }
}

/// "Pin for everyone" on a channel post. UNVERIFIED: the web client reads pinned posts, but the
/// write call was never captured (docs/protocol.md, "Pin a post"), so nothing is sent and the
/// user is told.
fn pin_channel_post_unverified(_channel: &str, _post: &str) -> anyhow::Result<()> {
    anyhow::bail!(
        "Pinning channel posts is not available in IronTeams yet. Pin it in Teams on the web"
    )
}

/// Conversation id to send to for a message: a channel reply lives in its thread.
fn target_of(row: &MessageRow) -> String {
    match &row.parent_id {
        Some(root) => format!("{};messageid={root}", row.conversation_id),
        None => row.conversation_id.clone(),
    }
}

impl Engine {
    fn message_row(&self, id: &str) -> anyhow::Result<Option<MessageRow>> {
        Ok(self.store.lock().unwrap().message(id)?)
    }

    pub(super) fn is_channel(&self, conversation_id: &str) -> bool {
        self.store
            .lock()
            .unwrap()
            .conversation(conversation_id)
            .ok()
            .flatten()
            .is_some_and(|c| c.kind == ConvKind::Channel)
    }

    pub(super) fn copy_link(&self, id: &str) -> anyhow::Result<()> {
        let Some(row) = self.message_row(id)? else {
            return Ok(());
        };
        let link = message_link(
            &row.conversation_id,
            &row.id,
            row.parent_id.as_deref(),
            self.is_channel(&row.conversation_id),
        );
        arboard::Clipboard::new()?.set_text(link)?;
        self.ui.banner("Message link copied".into());
        Ok(())
    }

    /// Saves or unsaves a message: the local list is the source of truth for the Saved view,
    /// and the server flag is set as well (best effort, the list endpoint is not available
    /// for every tenant).
    pub(super) async fn toggle_save(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some(row) = self.message_row(id)? else {
            return Ok(());
        };
        let root = row.parent_id.clone().unwrap_or_else(|| row.id.clone());
        let was_saved = {
            let st = self.store.lock().unwrap();
            let was = st.is_saved(&row.conversation_id, &row.id)?;
            if was {
                st.unsave_message(&row.conversation_id, &row.id)?;
            } else {
                let preview: String =
                    render::plain_text(&render::parse_teams_html(&row.content_html))
                        .chars()
                        .take(200)
                        .collect();
                st.save_message(&SavedMessage {
                    conversation_id: row.conversation_id.clone(),
                    message_id: row.id.clone(),
                    root_id: root.clone(),
                    sender_name: row.sender_name.clone(),
                    preview,
                    saved_ms: now_ms(),
                })?;
            }
            was
        };
        self.mark(|d| d.messages = true);
        if let Err(err) = self
            .client
            .set_saved(&row.conversation_id, &root, &row.id, !was_saved)
            .await
        {
            tracing::warn!(%err, "saving the message on the server failed; kept locally");
        }
        Ok(())
    }

    pub(super) async fn pin(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some(row) = self.message_row(id)? else {
            return Ok(());
        };
        if self.is_channel(&row.conversation_id) {
            return pin_channel_post_unverified(&row.conversation_id, &row.id);
        }
        self.client
            .set_pinned(&row.conversation_id, &row.id, true)
            .await?;
        self.ui.banner("Message pinned for everyone".into());
        // The banner and the menu's Unpin follow.
        self.refresh_pins(&row.conversation_id).await;
        Ok(())
    }

    /// Message menu "Mark as unread": the chat turns unread from this message on (the bookmark is
    /// the message before it). The open chat keeps showing as unread until another is opened.
    pub(super) async fn mark_unread_from(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some(row) = self.message_row(id)? else {
            return Ok(());
        };
        let (previous, horizon) = {
            let st = self.store.lock().unwrap();
            match st.message_before(&row.conversation_id, row.compose_ms)? {
                Some(prev) => {
                    let ms = st.message(&prev)?.map_or(0, |m| m.compose_ms);
                    (prev, ms)
                }
                None => ("0".into(), 0),
            }
        };
        self.store
            .lock()
            .unwrap()
            .mark_unread(&row.conversation_id, horizon)?;
        self.view.lock().unwrap().keep_unread = Some(row.conversation_id.clone());
        self.mark(|d| {
            d.chats = true;
            d.teams = true;
        });
        self.client
            .mark_unread(&row.conversation_id, &previous, &now_ms().to_string())
            .await?;
        Ok(())
    }

    // ---- multi-select ----------------------------------------------------

    pub(super) fn select_begin(&self, id: &str) {
        self.view.lock().unwrap().selected = vec![id.to_string()];
        self.ui.selection(true, 1);
        self.mark(|d| d.messages = true);
    }

    pub(super) fn toggle_select(&self, id: &str) {
        let count = {
            let mut v = self.view.lock().unwrap();
            if let Some(pos) = v.selected.iter().position(|s| s == id) {
                v.selected.remove(pos);
            } else if v.selected.len() < MAX_FORWARD {
                v.selected.push(id.to_string());
            } else {
                drop(v);
                self.ui.banner(format!(
                    "You can forward up to {MAX_FORWARD} messages at once"
                ));
                return;
            }
            v.selected.len()
        };
        self.ui.selection(true, count as i32);
        self.mark(|d| d.messages = true);
    }

    pub(super) fn select_cancel(&self) {
        self.view.lock().unwrap().selected.clear();
        self.ui.selection(false, 0);
        self.mark(|d| d.messages = true);
    }

    // ---- forward ---------------------------------------------------------

    /// Opens the forward state for one message, or for the ticked messages when `id` is `None`.
    pub(super) fn forward_begin(&self, id: Option<String>) -> anyhow::Result<()> {
        // A new dialog starts with a clean note: nothing picked in an earlier one.
        self.take_box_mentions(mentions::FORWARD_BOX);
        {
            let mut v = self.view.lock().unwrap();
            let ids = match id {
                Some(id) => vec![id],
                None => v.selected.clone(),
            };
            v.forward = Some(ForwardState {
                ids,
                ..Default::default()
            });
        }
        self.push_forward()
    }

    pub(super) fn forward_search(&self, query: String) -> anyhow::Result<()> {
        if let Some(f) = self.view.lock().unwrap().forward.as_mut() {
            f.query = query;
        }
        self.push_forward()
    }

    pub(super) fn forward_toggle(&self, id: &str) -> anyhow::Result<()> {
        if let Some(f) = self.view.lock().unwrap().forward.as_mut() {
            match f.picked.iter().position(|p| p == id) {
                Some(pos) => {
                    f.picked.remove(pos);
                }
                None => f.picked.push(id.to_string()),
            }
        }
        self.push_forward()
    }

    /// Sends the search results and the picked recipients to the dialog.
    fn push_forward(&self) -> anyhow::Result<()> {
        let Some((query, picked)) = self
            .view
            .lock()
            .unwrap()
            .forward
            .as_ref()
            .map(|f| (f.query.clone(), f.picked.clone()))
        else {
            return Ok(());
        };
        let (found, picked_rows) = {
            let st = self.store.lock().unwrap();
            let found = if query.trim().is_empty() {
                st.conversations(ConvFilter::All, RECIPIENT_LIMIT)?
            } else {
                st.search_conversations(query.trim(), RECIPIENT_LIMIT)?
            };
            let picked_rows = picked
                .iter()
                .filter_map(|id| st.conversation(id).ok().flatten())
                .collect::<Vec<_>>();
            (found, picked_rows)
        };
        let row = |c: store::ConversationRow| {
            let title = match (&c.kind, &c.team_name) {
                (ConvKind::Channel, Some(t)) => format!("{t} › {}", c.title),
                _ => c.title.clone(),
            };
            RecipientData {
                initials: initials(&c.title),
                color: color_for(&c.id),
                picked: picked.contains(&c.id),
                id: c.id,
                title,
            }
        };
        let results: Vec<RecipientData> = found
            .into_iter()
            // A channel nobody has posted in yet is not shown in the chat list either.
            .filter(|c| !(c.kind == ConvKind::Channel && c.last_activity_ms == 0))
            .map(row)
            .collect();
        self.ui
            .forward_results(results, picked_rows.into_iter().map(row).collect());
        Ok(())
    }

    /// The note of a forward for each group of recipients ([`note_groups`]): the mentions picked in
    /// the note's box ([`mentions::FORWARD_BOX`]), used up, each recipient getting the ones valid in
    /// its conversation.
    fn forward_notes(&self, note: &str, targets: &[String]) -> Vec<NoteGroup> {
        let picked = self.take_box_mentions(mentions::FORWARD_BOX);
        let targets: Vec<Target> = {
            let st = self.store.lock().unwrap();
            targets
                .iter()
                .map(|id| {
                    let row = st.conversation(id).ok().flatten();
                    Target {
                        id: id.clone(),
                        // A recipient the store does not know gets no Everyone or team mentions.
                        kind: row.as_ref().map_or(ConvKind::OneOnOne, |r| r.kind),
                        team_id: row.and_then(|r| r.team_id),
                    }
                })
                .collect()
        };
        let tag_team = |mri: &str| self.tag_team(mri);
        note_groups(
            note,
            &picked,
            &targets,
            &tag_team,
            render::text_to_teams_html,
        )
    }

    /// Tests: [`Engine::forward_notes`] as (recipients, HTML, how many mentions) per request.
    #[cfg(test)]
    pub(crate) fn test_forward_notes(
        &self,
        note: &str,
        targets: &[&str],
    ) -> Vec<(Vec<String>, Option<String>, usize)> {
        let targets: Vec<String> = targets.iter().map(|t| t.to_string()).collect();
        self.forward_notes(note, &targets)
            .into_iter()
            .map(|g| (g.targets, g.html, g.prepared.mentions.len()))
            .collect()
    }

    pub(super) async fn forward_send(self: &Arc<Self>, note: &str) -> anyhow::Result<()> {
        let Some((ids, targets)) = self
            .view
            .lock()
            .unwrap()
            .forward
            .as_ref()
            .map(|f| (f.ids.clone(), f.picked.clone()))
        else {
            return Ok(());
        };
        if ids.is_empty() || targets.is_empty() {
            return Ok(());
        }
        // Oldest first, as they appear in the chat.
        let mut rows: Vec<MessageRow> = ids
            .iter()
            .filter_map(|id| self.message_row(id).ok().flatten())
            .collect();
        rows.sort_by_key(|r| r.compose_ms);
        let Some(first) = rows.first() else {
            return Ok(());
        };
        let source = target_of(first);
        let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
        let mut ok = 0;
        let mut failed: Option<anyhow::Error> = None;
        for group in self.forward_notes(note, &targets) {
            match self
                .client
                .forward_with_mentions(
                    &source,
                    &ids,
                    &group.targets,
                    group.html.as_deref(),
                    &self.my_name,
                    &group.prepared.mentions,
                )
                .await
            {
                Ok(results) => ok += results.iter().filter(|r| r.status / 100 == 2).count(),
                Err(e) => failed = Some(e.into()),
            }
        }
        if ok == 0
            && let Some(e) = failed
        {
            return Err(e);
        }
        {
            let mut v = self.view.lock().unwrap();
            v.forward = None;
            v.selected.clear();
        }
        self.ui.forward_done();
        self.mark(|d| d.messages = true);
        if ok == targets.len() {
            self.ui.info("Forwarded".to_string());
        } else {
            self.ui
                .banner(format!("Forwarded to {ok} of {} recipients", targets.len()));
        }
        Ok(())
    }

    // ---- reaction tooltip --------------------------------------------------

    /// Who acknowledged my urgent message, by name: the stored `k` list, or the `acks` entry that
    /// messages stored before it was split from the reactions still carry in `r`. `""` for none.
    pub(super) fn acked_names(self: &Arc<Self>, props: &Value) -> String {
        let users = props
            .get("k")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
            .or_else(|| {
                props
                    .get("r")?
                    .as_array()?
                    .iter()
                    .find(|x| x.get("key").and_then(Value::as_str) == Some("acks"))?
                    .get("users")?
                    .as_array()
            });
        users
            .map(|u| {
                self.reactor_people(u)
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    }

    /// The people who reacted, for the chip's hover card: name, initials, colour and photo. Names
    /// not cached yet are fetched in the background and the messages re-render when they arrive.
    pub(super) fn reactor_people(self: &Arc<Self>, users: &[Value]) -> Vec<ReactorData> {
        let mris: Vec<&str> = users.iter().filter_map(Value::as_str).collect();
        let (people, missing) = crate::reactions::reactors(
            &mris,
            &self.me,
            &self.my_name,
            |mri| {
                self.store
                    .lock()
                    .unwrap()
                    .user(mri)
                    .ok()
                    .flatten()
                    .map(|u| u.display_name)
            },
            |mri| self.avatar(mri),
        );
        self.fetch_names(missing);
        people
    }

    /// Tests: `fetch_names`, and how many names are marked as asked for.
    #[cfg(test)]
    pub(crate) fn test_fetch_names(self: &Arc<Self>, mris: Vec<String>) {
        self.fetch_names(mris);
    }

    #[cfg(test)]
    pub(crate) fn test_asked_names(&self) -> usize {
        self.name_requests.lock().unwrap().len()
    }

    pub(super) fn fetch_names(self: &Arc<Self>, mris: Vec<String>) {
        let todo: Vec<String> = {
            let mut asked = self.name_requests.lock().unwrap();
            mris.into_iter()
                .filter(|m| asked.insert(m.clone()))
                .collect()
        };
        if todo.is_empty() || self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let e = self.clone();
        tokio::spawn(async move {
            let profiles = match e.client.profiles(&todo).await {
                Ok(profiles) => profiles,
                Err(teams_proto::Error::NotReady) => {
                    // Before the first refresh (a cache-first start): the next draw asks again,
                    // instead of the names staying unknown for the whole run.
                    let mut asked = e.name_requests.lock().unwrap();
                    for mri in &todo {
                        asked.remove(mri);
                    }
                    return;
                }
                Err(_) => return,
            };
            {
                let st = e.store.lock().unwrap();
                for p in profiles {
                    let _ = st.upsert_user(&UserRow {
                        avatar: st.user(&p.mri).ok().flatten().and_then(|u| u.avatar),
                        mri: p.mri,
                        display_name: p.display_name,
                        email: p.email,
                        updated_ms: now_ms(),
                    });
                }
            }
            e.mark(|d| d.messages = true);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(mri: &str, name: &str, kind: MentionKind) -> Entry {
        Entry {
            mri: mri.into(),
            name: name.into(),
            kind,
        }
    }

    fn target(id: &str, kind: ConvKind, team: Option<&str>) -> Target {
        Target {
            id: id.into(),
            kind,
            team_id: team.map(str::to_string),
        }
    }

    const GROUP: &str = "19:group@thread.v2";
    const GROUP2: &str = "19:group2@thread.v2";
    const DM: &str = "19:a_b@unq.gbl.spaces";
    const GENERAL: &str = "19:general@thread.tacv2";
    const TECH: &str = "19:tech@thread.tacv2";
    const OTHER_CHANNEL: &str = "19:other@thread.tacv2";

    fn tag_team(tag: &str) -> Option<String> {
        (tag == "tag:t1").then(|| "19:team1@thread.tacv2".to_string())
    }

    /// The mris `mentions_for` keeps of one pick in each kind of target.
    fn kept(pick: Entry) -> [(&'static str, Vec<String>); 6] {
        let picked = [pick];
        let team = Some("19:team1@thread.tacv2");
        let of = |t: Target| -> Vec<String> {
            mentions_for(&picked, &t, &tag_team)
                .into_iter()
                .map(|e| e.mri)
                .collect()
        };
        [
            ("group", of(target(GROUP, ConvKind::Group, None))),
            ("other group", of(target(GROUP2, ConvKind::Group, None))),
            ("1:1", of(target(DM, ConvKind::OneOnOne, None))),
            ("general", of(target(GENERAL, ConvKind::Channel, team))),
            ("tech", of(target(TECH, ConvKind::Channel, team))),
            (
                "other team",
                of(target(
                    OTHER_CHANNEL,
                    ConvKind::Channel,
                    Some("19:team2@thread.tacv2"),
                )),
            ),
        ]
    }

    fn mris(ms: [&str; 6]) -> Vec<Vec<String>> {
        ms.iter()
            .map(|m| {
                if m.is_empty() {
                    vec![]
                } else {
                    vec![m.to_string()]
                }
            })
            .collect()
    }

    fn check(pick: Entry, expected: [&str; 6]) {
        let got: Vec<Vec<String>> = kept(pick).into_iter().map(|(_, v)| v).collect();
        assert_eq!(got, mris(expected));
    }

    #[test]
    fn a_person_is_mentioned_in_every_target() {
        let sara = entry("8:orgid:a", "Sara", MentionKind::Person);
        check(sara, ["8:orgid:a"; 6]);
    }

    #[test]
    fn everyone_becomes_the_everyone_of_each_group_chat_only() {
        let everyone = entry(GROUP, "Everyone", MentionKind::Everyone);
        // The mri is rewritten to the target's own chat id; 1:1 chats and channels get plain text.
        check(everyone, [GROUP, GROUP2, "", "", "", ""]);
    }

    #[test]
    fn a_channel_is_mentioned_only_in_itself() {
        let general = entry(GENERAL, "General", MentionKind::Channel);
        check(general, ["", "", "", GENERAL, "", ""]);
    }

    #[test]
    fn a_team_is_mentioned_in_the_channels_of_that_team() {
        let team = entry("19:team1@thread.tacv2", "Contoso", MentionKind::Team);
        check(
            team,
            [
                "",
                "",
                "",
                "19:team1@thread.tacv2",
                "19:team1@thread.tacv2",
                "",
            ],
        );
    }

    #[test]
    fn a_tag_is_mentioned_in_the_channels_of_its_team() {
        let tag = entry("tag:t1", "Leads", MentionKind::Tag);
        check(tag, ["", "", "", "tag:t1", "tag:t1", ""]);
        // A tag whose team is not known is never a real mention.
        let lost = entry("tag:gone", "Lost", MentionKind::Tag);
        check(lost, [""; 6]);
    }

    #[test]
    fn each_target_gets_its_own_note_with_its_own_numbering() {
        let picked = [
            entry("8:orgid:a", "Sara", MentionKind::Person),
            entry(GROUP, "Everyone", MentionKind::Everyone),
        ];
        let targets = [
            target(GROUP, ConvKind::Group, None),
            target(DM, ConvKind::OneOnOne, None),
            target(GROUP2, ConvKind::Group, None),
        ];
        let groups = note_groups(
            "@Everyone and @Sara <hi>",
            &picked,
            &targets,
            &tag_team,
            render::text_to_teams_html,
        );
        assert_eq!(groups.len(), 3, "each group chat has its own Everyone");
        let both = &groups[0];
        assert_eq!(both.targets, [GROUP]);
        assert_eq!(both.prepared.mentions.len(), 2);
        assert_eq!(both.prepared.mentions[0].mri, GROUP);
        assert_eq!(groups[2].prepared.mentions[0].mri, GROUP2);
        let html = both.html.as_deref().unwrap();
        assert!(html.contains(r#"itemid="0">Everyone</span>"#), "{html}");
        assert!(html.contains(r#"itemid="1">Sara</span>"#), "{html}");
        let dm = &groups[1];
        assert_eq!(dm.targets, [DM]);
        assert_eq!(dm.prepared.mentions.len(), 1);
        assert_eq!(dm.prepared.mentions[0].item_id, 0, "renumbered");
        assert_eq!(dm.prepared.mentions[0].mri, "8:orgid:a");
        let html = dm.html.as_deref().unwrap();
        assert!(html.contains(r#"itemid="0">Sara</span>"#), "{html}");
        assert!(html.contains("@Everyone"), "plain text: {html}");
        assert!(!html.contains("<hi>"), "escaped: {html}");
        assert_eq!(html.matches("itemid=").count(), 1, "{html}");
    }

    #[test]
    fn a_blank_note_has_no_html_and_one_group() {
        let targets = [
            target(GROUP, ConvKind::Group, None),
            target(DM, ConvKind::OneOnOne, None),
        ];
        let groups = note_groups("  ", &[], &targets, &tag_team, str::to_string);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].html.is_none());
        assert_eq!(groups[0].targets.len(), 2);
    }

    #[test]
    fn chat_link_has_the_chat_context() {
        assert_eq!(
            message_link("19:abc@thread.v2", "1731234567890", None, false),
            "https://teams.microsoft.com/l/message/19:abc@thread.v2/1731234567890\
             ?context=%7B%22contextType%22%3A%22chat%22%7D"
        );
    }

    #[test]
    fn channel_link_carries_the_thread_root_and_time() {
        let top = message_link("19:c@thread.tacv2", "100", None, true);
        assert!(top.contains("/19:c@thread.tacv2/100?"));
        assert!(top.contains("parentMessageId=100&createdTime=100"));
        let reply = message_link("19:c@thread.tacv2", "250", Some("100"), true);
        assert!(reply.contains("parentMessageId=100&createdTime=250"));
        assert!(reply.contains("channel"));
    }

    #[test]
    fn channel_reply_targets_its_thread() {
        let mut row = MessageRow {
            id: "250".into(),
            conversation_id: "19:c@thread.tacv2".into(),
            parent_id: Some("100".into()),
            sender_mri: String::new(),
            sender_name: String::new(),
            compose_ms: 0,
            edited_ms: None,
            deleted: false,
            message_type: String::new(),
            content_html: String::new(),
            client_message_id: None,
            reactions_json: String::new(),
        };
        assert_eq!(target_of(&row), "19:c@thread.tacv2;messageid=100");
        row.parent_id = None;
        assert_eq!(target_of(&row), "19:c@thread.tacv2");
    }
}
