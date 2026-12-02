use super::*;
use crate::desktop_cards::protocol::MentionItem;

impl Engine {
    // ---- 6.1 @mentions -------------------------------------------------------

    /// An `@query` typed in a message box: the open chat's composer (`q` is the query), or another
    /// box naming the conversation it sends to ([`scoped_query`]; an empty conversation is the
    /// open chat; [`mentions::NEW_CHAT_CONV`]: the people picked in New chat's To: field;
    /// [`mentions::FORWARD_CONV`]: the people of the recipients chosen in Forward).
    pub(super) async fn mention_query(self: &Arc<Self>, q: String) -> anyhow::Result<()> {
        self.mention_query_to(q, None).await
    }

    /// [`Engine::mention_query`] for the reply box of a desktop card: the suggestions go to the
    /// card host (`card`) and not to the window's picker.
    pub(in super::super) async fn mention_query_for_card(
        self: &Arc<Self>,
        card: u32,
        conv: &str,
        query: &str,
    ) -> anyhow::Result<()> {
        let q = format!(
            "{}{MENTION_SEP}{conv}{MENTION_SEP}{query}",
            crate::desktop_cards::protocol::mention_box(card)
        );
        self.mention_query_to(q, Some(card)).await
    }

    async fn mention_query_to(
        self: &Arc<Self>,
        q: String,
        card: Option<u32>,
    ) -> anyhow::Result<()> {
        let (conv, q) = match scoped_query(&q) {
            Some((_, conv, query)) if !conv.is_empty() => (Some(conv.to_owned()), query.to_owned()),
            Some((_, _, query)) => (self.current_chat(), query.to_owned()),
            None => (self.current_chat(), q),
        };
        let Some(conv) = conv else {
            return Ok(());
        };
        let seq = {
            let mut p = self.people.lock().unwrap();
            p.mention_seq += 1;
            p.mention_seq
        };
        let person = |mri: &str, name: String| Entry {
            mri: mri.to_string(),
            name,
            kind: MentionKind::Person,
        };
        let (mut list, searchable) = if conv == mentions::FORWARD_CONV {
            self.forward_candidates().await?
        } else {
            let row = self.store.lock().unwrap().conversation(&conv)?;
            let kind = row.as_ref().map_or(ConvKind::Group, |r| r.kind);
            (
                self.conv_candidates(&conv, row, kind).await,
                matches!(kind, ConvKind::Channel | ConvKind::Meeting),
            )
        };
        list.retain(|e| matches_query(&e.name, &q));
        list.truncate(MENTION_LIMIT);
        let wants_search = searchable
            && !q.trim().is_empty()
            && !self.offline.load(std::sync::atomic::Ordering::Relaxed);
        // Loading the members waits on the network: a newer query may have answered meanwhile.
        if self.people.lock().unwrap().mention_seq != seq {
            return Ok(());
        }
        self.set_candidates_for(list.clone(), card);
        if wants_search && let Ok(found) = self.client.search_people(&self.me, q.trim()).await {
            let p = self.people.lock().unwrap();
            if p.mention_seq == seq {
                for f in found {
                    if list.len() >= MENTION_LIMIT {
                        break;
                    }
                    if !list.iter().any(|e| e.mri == f.mri) {
                        list.push(person(&f.mri, f.display_name));
                    }
                }
                drop(p);
                self.set_candidates_for(list, card);
            }
        }
        Ok(())
    }

    /// The suggestions of one conversation: for a channel itself, its team and the team's tags; for
    /// a group chat Everyone and the members; for a 1:1 chat the other person; for notes
    /// ourselves; for a new chat the people in To:. Unfiltered.
    async fn conv_candidates(
        self: &Arc<Self>,
        conv: &str,
        row: Option<store::ConversationRow>,
        kind: ConvKind,
    ) -> Vec<Entry> {
        let mut list: Vec<Entry> = Vec::new();
        let person = |mri: &str, name: String| Entry {
            mri: mri.to_string(),
            name,
            kind: MentionKind::Person,
        };
        match kind {
            ConvKind::Channel => {
                if let Some(r) = &row {
                    list.push(Entry {
                        mri: conv.to_string(),
                        name: r.title.clone(),
                        kind: MentionKind::Channel,
                    });
                    if let (Some(team), Some(name)) = (&r.team_id, &r.team_name) {
                        list.push(Entry {
                            mri: team.clone(),
                            name: name.clone(),
                            kind: MentionKind::Team,
                        });
                    }
                    // @tags: the team's groups of people, mentioned as `tag:<id>`.
                    if let Some(team) = &r.team_id {
                        list.extend(self.team_tags(team).await.iter().map(|t| Entry {
                            mri: t.mri(),
                            name: t.name.clone(),
                            kind: MentionKind::Tag,
                        }));
                    }
                }
            }
            ConvKind::Notes => list.push(person(&self.me, self.my_name.clone())),
            // New chat's first message: the chat does not exist yet (no row, so a group), and the
            // people it will have are the ones picked in To:.
            ConvKind::Group if conv == mentions::NEW_CHAT_CONV => {
                let to = self.people.lock().unwrap().new_chat.to.clone();
                list.extend(to.iter().map(|x| person(&x.mri, x.display_name.clone())));
            }
            ConvKind::Group | ConvKind::OneOnOne => {
                let members = self.ensure_members(conv).await;
                self.resolve_names(&members).await;
                if kind == ConvKind::Group {
                    list.push(Entry {
                        mri: conv.to_string(),
                        name: "Everyone".into(),
                        kind: MentionKind::Everyone,
                    });
                }
                for m in members {
                    // In a 1:1 chat only the other person is worth mentioning.
                    if kind == ConvKind::OneOnOne && m == self.me {
                        continue;
                    }
                    let name = if m == self.me {
                        self.my_name.clone()
                    } else {
                        self.name_of(&m)
                    };
                    list.push(person(&m, name));
                }
            }
            ConvKind::Meeting => {}
        }
        list
    }

    /// Forward's note: the people of every recipient chosen in the dialog, each once, plus Everyone
    /// when one of them is a group chat (the send gives each recipient its own mentions,
    /// `forward_notes`). One recipient: what that conversation offers.
    /// The flag is true when the directory search should add people (a channel or meeting is among
    /// the recipients).
    async fn forward_candidates(self: &Arc<Self>) -> anyhow::Result<(Vec<Entry>, bool)> {
        let picked = self
            .view
            .lock()
            .unwrap()
            .forward
            .as_ref()
            .map(|f| f.picked.clone())
            .unwrap_or_default();
        let mut rows = Vec::new();
        for id in &picked {
            let row = self.store.lock().unwrap().conversation(id)?;
            rows.push((id.clone(), row));
        }
        let searchable = |k: ConvKind| matches!(k, ConvKind::Channel | ConvKind::Meeting);
        if rows.len() == 1 {
            let (id, row) = rows.remove(0);
            let kind = row.as_ref().map_or(ConvKind::Group, |r| r.kind);
            return Ok((self.conv_candidates(&id, row, kind).await, searchable(kind)));
        }
        let mut list: Vec<Entry> = Vec::new();
        let mut any_search = false;
        for (id, row) in rows {
            let kind = row.as_ref().map_or(ConvKind::Group, |r| r.kind);
            any_search |= searchable(kind);
            for e in self.conv_candidates(&id, row, kind).await {
                let fresh = match e.kind {
                    MentionKind::Person => !list.iter().any(|x| x.mri == e.mri),
                    MentionKind::Everyone => !list.iter().any(|x| x.kind == MentionKind::Everyone),
                    _ => false,
                };
                if fresh {
                    list.push(e);
                }
            }
        }
        Ok((list, any_search))
    }

    /// Stores the candidate list and shows it: in the window's picker, or (`card`) in the reply
    /// box of that desktop card, which the card host draws.
    pub(super) fn set_candidates_for(self: &Arc<Self>, list: Vec<Entry>, card: Option<u32>) {
        let subtitle = |e: &Entry| -> String {
            match e.kind {
                MentionKind::Everyone => "Everyone in this chat".into(),
                MentionKind::Team => "Team".into(),
                MentionKind::Channel => "Channel".into(),
                MentionKind::Tag => self.tag_subtitle(&e.mri),
                _ => String::new(),
            }
        };
        let kind = |e: &Entry| match e.kind {
            MentionKind::Everyone => "everyone",
            MentionKind::Team => "team",
            MentionKind::Channel => "channel",
            MentionKind::Tag => "tag",
            _ => "person",
        };
        if let Some(card) = card {
            let items = list
                .iter()
                .map(|e| MentionItem {
                    id: e.mri.clone(),
                    name: e.name.clone(),
                    subtitle: subtitle(e),
                    initials: crate::data::initials(&e.name),
                    color: crate::data::color_for(&e.mri),
                    kind: kind(e).into(),
                })
                .collect();
            self.people.lock().unwrap().candidates = list;
            crate::desktop_cards::client::mention_items(card, items);
            return;
        }
        let data: Vec<PersonData> = list
            .iter()
            .map(|e| PersonData {
                id: e.mri.clone(),
                name: e.name.clone(),
                subtitle: subtitle(e),
                avatar: matches!(e.kind, MentionKind::Person)
                    .then(|| self.avatar(&e.mri))
                    .flatten(),
                kind: kind(e),
                presence: String::new(),
            })
            .collect();
        self.people.lock().unwrap().candidates = list;
        self.ui.mention_items(data);
    }

    /// The tags of a team, fetched once (none offline or when the fetch fails).
    pub(super) async fn team_tags(&self, team: &str) -> Vec<Tag> {
        if let Some(t) = self.people.lock().unwrap().tags.get(team) {
            return t.clone();
        }
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Vec::new();
        }
        match self.client.tags(team).await {
            Ok(t) => {
                self.people
                    .lock()
                    .unwrap()
                    .tags
                    .insert(team.to_string(), t.clone());
                t
            }
            Err(e) => {
                tracing::debug!(error = %e, "team tags for mentions");
                Vec::new()
            }
        }
    }

    /// The team that owns a tag, among the tags fetched so far.
    pub(in super::super) fn tag_team(&self, mri: &str) -> Option<String> {
        let p = self.people.lock().unwrap();
        p.tags
            .iter()
            .find(|(_, t)| t.iter().any(|t| t.mri() == mri))
            .map(|(team, _)| team.clone())
    }

    /// "Tag · 3 people" under a tag in the mention picker.
    pub(super) fn tag_subtitle(&self, mri: &str) -> String {
        let count = self
            .people
            .lock()
            .unwrap()
            .tags
            .values()
            .flatten()
            .find(|t| t.mri() == mri)
            .map_or(0, |t| t.member_count);
        match count {
            0 => "Tag".into(),
            1 => "Tag · 1 person".into(),
            n => format!("Tag · {n} people"),
        }
    }

    /// A suggestion picked: kept for the box it was picked in ([`scoped_pick`]), else for the open
    /// chat's composer.
    pub(in super::super) fn mention_pick(&self, arg: &str) {
        let (mbox, id) = scoped_pick(arg).unwrap_or(("", arg));
        let mut p = self.people.lock().unwrap();
        let Some(e) = p.candidates.iter().find(|e| e.mri == id).cloned() else {
            return;
        };
        if mbox.is_empty() {
            p.entries.push(e);
        } else {
            p.box_entries.entry(mbox.to_owned()).or_default().push(e);
        }
    }

    /// The mentions picked in `mbox`, used up: its send turns their `@Name` into mentions
    /// ([`mentions::prepare`]).
    pub(in super::super) fn take_box_mentions(&self, mbox: &str) -> Vec<Entry> {
        self.people
            .lock()
            .unwrap()
            .box_entries
            .remove(mbox)
            .unwrap_or_default()
    }

    /// Drops picked mentions whose `@Name` is no longer in the composer text.
    pub(in super::super) fn prune_mentions(&self, text: &str) {
        let mut p = self.people.lock().unwrap();
        if p.entries.is_empty() {
            return;
        }
        let kept = mentions::prepare(text, &p.entries).mentions.len();
        if kept == 0 {
            p.entries.clear();
        }
    }

    /// Restores the picked mentions of a message that is being edited, and returns the text with
    /// `@` before each name.
    pub(in super::super) fn restore_edit_mentions(&self, row: &MessageRow, text: String) -> String {
        let props: Value = serde_json::from_str(&row.reactions_json).unwrap_or_else(|_| json!({}));
        let found = props
            .get("m")
            .map(|m| parse_mentions(Some(&json!({ "mentions": m }))))
            .unwrap_or_default();
        let (text, entries) = with_at_signs(&text, &found);
        self.people.lock().unwrap().entries = entries;
        text
    }
}
