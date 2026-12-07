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

    /// Two steps. First, at once and without the network, what is known here: the members and
    /// tags fetched before and the directory search's answer for this query or its longest
    /// answered start; the picker opens with them and, when more are on their way, says so
    /// (`mention-loading`). Then, when something is missing, the network (the members, the tags,
    /// and the directory search after a short pause in typing), and the full list. A newer query
    /// drops an older one's answers.
    ///
    /// Who is offered is who can be mentioned now: a chat's or a meeting's current members (the
    /// directory search only for a channel, or a meeting whose members could not be read), and
    /// the directory only has people still in the organization. The people stored on this
    /// computer (who may have left it) are offered only offline or when the search failed.
    async fn mention_query_to(
        self: &Arc<Self>,
        q: String,
        card: Option<u32>,
    ) -> anyhow::Result<()> {
        let raw = q.clone();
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
        let latest = |e: &Self| e.people.lock().unwrap().mention_seq == seq;
        let online = !self.offline.load(std::sync::atomic::Ordering::Relaxed);
        let query = q.trim().to_owned();
        // The picker opening (`@` alone) reads the members again now and then, in the background:
        // whoever left or was removed meanwhile goes, whoever joined comes, and the open picker
        // is asked again.
        if online && query.is_empty() && self.mention_members_due(&conv) {
            let (e, again, reread) = (self.clone(), raw.clone(), conv.clone());
            tokio::spawn(async move {
                if e.mention_members_reread(&reread).await
                    && e.people.lock().unwrap().mention_seq == seq
                    && card.is_none()
                {
                    e.dispatch(crate::backend::Cmd::People(PeopleCmd::MentionQuery(again)));
                }
            });
        }

        // 1. What is known here.
        let (local, searchable, complete) = if conv == mentions::FORWARD_CONV {
            self.forward_candidates(false).await?
        } else {
            let row = self.store.lock().unwrap().conversation(&conv)?;
            let kind = row.as_ref().map_or(ConvKind::Group, |r| r.kind);
            let (list, complete, searchable) = self.conv_candidates(&conv, row, kind, false).await;
            (list, searchable, complete)
        };
        let wants_search = searchable && !query.is_empty() && online;
        let answered = if wants_search {
            self.mention_search_cached(&query)
        } else {
            None
        };
        let mut list = local;
        list.retain(|e| matches_query(&e.name, &query));
        if wants_search {
            let found = answered
                .clone()
                .or_else(|| self.mention_search_start(&query))
                .unwrap_or_default();
            add_people(&mut list, found, &query);
        } else if searchable && !query.is_empty() {
            // Offline: the people met before, the only ones known.
            add_people(&mut list, self.mention_people_stored(&query), &query);
        }
        list.truncate(MENTION_LIMIT);
        let pending = (online && !complete) || (wants_search && answered.is_none());
        if !latest(self) {
            return Ok(());
        }
        self.set_candidates_for(list, card, pending);
        if !pending {
            return Ok(());
        }

        // 2. The network.
        if wants_search && answered.is_none() && !cfg!(test) {
            tokio::time::sleep(MENTION_SEARCH_PAUSE).await;
            if !latest(self) {
                return Ok(());
            }
        }
        let (mut list, searchable) = if conv == mentions::FORWARD_CONV {
            let (list, searchable, _) = self.forward_candidates(true).await?;
            (list, searchable)
        } else {
            let row = self.store.lock().unwrap().conversation(&conv)?;
            let kind = row.as_ref().map_or(ConvKind::Group, |r| r.kind);
            let (list, _, searchable) = self.conv_candidates(&conv, row, kind, true).await;
            (list, searchable)
        };
        list.retain(|e| matches_query(&e.name, &query));
        // Members just read are offered instead of the whole directory; members that could not
        // be read leave the directory to it.
        let wants_search = searchable && !query.is_empty() && online;
        let mut search_failed = false;
        if wants_search {
            let found = match answered {
                Some(found) => found,
                None => match self.client.search_people(&self.me, &query).await {
                    Ok(found) => {
                        // Their names and addresses, for the picker's subtitles and the message.
                        {
                            let st = self.store.lock().unwrap();
                            for f in found.iter().filter(|f| !f.display_name.is_empty()) {
                                let _ = st.upsert_user(&UserRow {
                                    mri: f.mri.clone(),
                                    display_name: f.display_name.clone(),
                                    email: f.email.clone(),
                                    avatar: None,
                                    updated_ms: now_ms(),
                                });
                            }
                        }
                        let found: Vec<(String, String)> =
                            found.into_iter().map(|f| (f.mri, f.display_name)).collect();
                        self.mention_search_keep(&query, found.clone());
                        found
                    }
                    Err(err) => {
                        tracing::debug!(%err, "directory search for a mention");
                        search_failed = true;
                        Vec::new()
                    }
                },
            };
            // The directory's order first (the people it ranks first), then the stored ones.
            for (mri, name) in found {
                if list.len() >= MENTION_LIMIT {
                    break;
                }
                if !list.iter().any(|e| e.mri == mri) {
                    list.push(person_entry(&mri, name));
                }
            }
        }
        if search_failed {
            add_people(&mut list, self.mention_people_stored(&query), &query);
        }
        list.truncate(MENTION_LIMIT);
        if latest(self) {
            self.set_candidates_for(list, card, false);
        }
        Ok(())
    }

    /// The members of `conv` (a group or meeting chat) are due to be read again.
    fn mention_members_due(&self, conv: &str) -> bool {
        if conv == mentions::FORWARD_CONV || conv == mentions::NEW_CHAT_CONV {
            return false;
        }
        if !matches!(
            self.conv_kind(conv),
            Some(ConvKind::Group | ConvKind::Meeting | ConvKind::Channel)
        ) {
            return false;
        }
        let mut p = self.people.lock().unwrap();
        let now = std::time::Instant::now();
        let due = p
            .mention_members_read
            .get(conv)
            .is_none_or(|at| now.saturating_duration_since(*at) >= MENTION_MEMBERS_RECHECK);
        if due {
            p.mention_members_read.insert(conv.to_string(), now);
        }
        due
    }

    /// Reads the people and the apps of a group, meeting or channel again; true when they
    /// changed. A read that fails keeps what was known.
    async fn mention_members_reread(&self, conv: &str) -> bool {
        let Some(kind) = self.conv_kind(conv) else {
            return false;
        };
        let mut changed = false;
        let old_bots = self.people.lock().unwrap().mention_bots.remove(conv);
        let bots = self.mention_bots(conv, kind, true).await;
        changed |= old_bots.is_some() && old_bots != bots;
        if kind == ConvKind::Channel {
            let team = self
                .store
                .lock()
                .unwrap()
                .conversation(conv)
                .ok()
                .flatten()
                .and_then(|r| r.team_id);
            let old = self.people.lock().unwrap().channel_rosters.remove(conv);
            match self.channel_people(conv, team.as_deref(), true).await {
                Some(new) => changed |= old.as_ref() != Some(&new),
                None => {
                    if let Some(old) = old {
                        self.people
                            .lock()
                            .unwrap()
                            .channel_rosters
                            .insert(conv.to_string(), old);
                    }
                }
            }
            return changed;
        }
        let Ok((members, _)) = self.client.thread_members(conv).await else {
            return changed;
        };
        if members.is_empty() {
            return changed;
        }
        self.resolve_names(&members).await;
        let mut p = self.people.lock().unwrap();
        let map = if kind == ConvKind::Meeting {
            &mut p.meeting_members
        } else {
            &mut p.members
        };
        changed |= map.get(conv) != Some(&members);
        map.insert(conv.to_string(), members);
        changed
    }

    /// Every one of `mris` has a profile stored (a name to show).
    fn all_named(&self, mris: &[String]) -> bool {
        self.store
            .lock()
            .unwrap()
            .users_missing_profile(mris)
            .unwrap_or_default()
            .is_empty()
    }

    /// The people of a channel (read once, without bots): the roster of the channel's own thread
    /// when it has people (a private or shared channel), else of its team's; and whether the
    /// roster filled a page (more may follow, so the directory search still adds people). `None`
    /// when not read yet without `network`, or when no roster could be read.
    async fn channel_people(
        &self,
        conv: &str,
        team: Option<&str>,
        network: bool,
    ) -> Option<(Vec<String>, bool)> {
        if let Some(r) = self.people.lock().unwrap().channel_rosters.get(conv) {
            return Some(r.clone());
        }
        if !network || self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        // The General channel is the team's own thread.
        let threads: Vec<&str> = std::iter::once(conv)
            .chain(team.filter(|t| *t != conv))
            .collect();
        for thread in threads {
            match self.client.roster(thread).await {
                Ok(all) => {
                    let people: Vec<String> = all
                        .iter()
                        .filter(|m| !m.is_bot)
                        .map(|m| m.mri.clone())
                        .collect();
                    if people.is_empty() {
                        continue;
                    }
                    let found = (people, all.len() >= ROSTER_PAGE);
                    self.resolve_names(&found.0).await;
                    self.people
                        .lock()
                        .unwrap()
                        .channel_rosters
                        .insert(conv.to_string(), found.clone());
                    return Some(found);
                }
                Err(err) => tracing::debug!(%err, "channel roster for a mention"),
            }
        }
        None
    }

    /// The apps of a chat or channel whose bot can be mentioned there (read once), as (MRI, app
    /// name): not notify-only bots, in the scope of the place (`Team` for a channel, `GroupChat`
    /// for a chat). `None` when not read yet without `network`; a failed read lists none.
    async fn mention_bots(
        &self,
        conv: &str,
        kind: ConvKind,
        network: bool,
    ) -> Option<Vec<(String, String)>> {
        if let Some(b) = self.people.lock().unwrap().mention_bots.get(conv) {
            return Some(b.clone());
        }
        if !network || self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let (place, scope) = if kind == ConvKind::Channel {
            (app_store::bots::Place::Team(conv.to_owned()), "team")
        } else {
            (app_store::bots::Place::Chat(conv.to_owned()), "groupchat")
        };
        let bots = match app_store::bots::place_apps(&self.client, &place).await {
            Ok(apps) => mentionable_bots(&apps, scope),
            Err(err) => {
                tracing::debug!(%err, "apps of the place for a mention");
                Vec::new()
            }
        };
        self.people
            .lock()
            .unwrap()
            .mention_bots
            .insert(conv.to_string(), bots.clone());
        Some(bots)
    }

    /// The directory search's answer for `query`, while it is fresh.
    fn mention_search_cached(&self, query: &str) -> Option<Vec<(String, String)>> {
        let p = self.people.lock().unwrap();
        cached_answer(&p.mention_search, query, std::time::Instant::now())
    }

    /// The fresh answer of the longest start of `query` that was searched.
    fn mention_search_start(&self, query: &str) -> Option<Vec<(String, String)>> {
        let p = self.people.lock().unwrap();
        answered_start(&p.mention_search, query, std::time::Instant::now())
    }

    fn mention_search_keep(&self, query: &str, found: Vec<(String, String)>) {
        let mut p = self.people.lock().unwrap();
        keep_answer(
            &mut p.mention_search,
            query,
            found,
            std::time::Instant::now(),
        );
    }

    /// People in the store whose name matches `query` (people we have met: senders, members,
    /// profiles), not ourselves.
    fn mention_people_stored(&self, query: &str) -> Vec<(String, String)> {
        let Some(word) = query.split_whitespace().next() else {
            return Vec::new();
        };
        let found = self
            .store
            .lock()
            .unwrap()
            .users_named(word, MENTION_LOCAL_READ)
            .unwrap_or_default();
        found
            .into_iter()
            .filter(|(mri, _)| *mri != self.me)
            .collect()
    }

    /// The suggestions of one conversation: for a channel itself, its team and the team's tags; for
    /// a group chat Everyone and the members; for a 1:1 chat the other person; for notes
    /// ourselves; for a new chat the people in To:; and the apps of the chat or channel that can
    /// be mentioned there. Unfiltered. Without `network` only what was fetched before. The first
    /// flag is false when the network has more to add; the second is true when the directory
    /// search adds people (members that are not known, or a roster with more pages).
    async fn conv_candidates(
        self: &Arc<Self>,
        conv: &str,
        row: Option<store::ConversationRow>,
        kind: ConvKind,
        network: bool,
    ) -> (Vec<Entry>, bool, bool) {
        let mut list: Vec<Entry> = Vec::new();
        let mut complete = true;
        let mut directory = false;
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
                        let tags = if network {
                            Some(self.team_tags(team).await)
                        } else {
                            self.people.lock().unwrap().tags.get(team).cloned()
                        };
                        complete = tags.is_some();
                        list.extend(tags.unwrap_or_default().iter().map(|t| Entry {
                            mri: t.mri(),
                            name: t.name.clone(),
                            kind: MentionKind::Tag,
                        }));
                    }
                    // Its people: the members of a private channel, else of the team.
                    match self
                        .channel_people(conv, r.team_id.as_deref(), network)
                        .await
                    {
                        Some((people, more)) => {
                            directory = more;
                            if !network {
                                complete &= self.all_named(&people);
                            }
                            for m in people.iter().filter(|m| **m != self.me) {
                                list.push(person_entry(m, self.name_of(m)));
                            }
                        }
                        None => {
                            complete = false;
                            directory = true;
                        }
                    }
                } else {
                    directory = true;
                }
            }
            ConvKind::Notes => list.push(person_entry(&self.me, self.my_name.clone())),
            // New chat's first message: the chat does not exist yet (no row, so a group), and the
            // people it will have are the ones picked in To:.
            ConvKind::Group if conv == mentions::NEW_CHAT_CONV => {
                let to = self.people.lock().unwrap().new_chat.to.clone();
                list.extend(
                    to.iter()
                        .map(|x| person_entry(&x.mri, x.display_name.clone())),
                );
            }
            ConvKind::Group | ConvKind::OneOnOne => {
                let members = if network {
                    let members = self.ensure_members(conv).await;
                    self.resolve_names(&members).await;
                    members
                } else {
                    let known = self.members_known(conv);
                    let members = known.clone().unwrap_or_default();
                    // Members without a name yet are named by the network step.
                    let unnamed = !self
                        .store
                        .lock()
                        .unwrap()
                        .users_missing_profile(&members)
                        .unwrap_or_default()
                        .is_empty();
                    complete = known.is_some() && !unnamed;
                    members
                };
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
                    list.push(person_entry(&m, name));
                }
            }
            // A meeting chat: its members (read once), without ourselves.
            ConvKind::Meeting => {
                let known = self
                    .people
                    .lock()
                    .unwrap()
                    .meeting_members
                    .get(conv)
                    .cloned();
                let online = !self.offline.load(std::sync::atomic::Ordering::Relaxed);
                let members = match known {
                    Some(m) => m,
                    None if network && online => match self.client.thread_members(conv).await {
                        Ok((members, _)) if !members.is_empty() => {
                            self.people
                                .lock()
                                .unwrap()
                                .meeting_members
                                .insert(conv.to_string(), members.clone());
                            members
                        }
                        Ok(_) => Vec::new(),
                        Err(err) => {
                            tracing::debug!(%err, "meeting chat members for a mention");
                            Vec::new()
                        }
                    },
                    None => {
                        complete = false;
                        Vec::new()
                    }
                };
                if network {
                    self.resolve_names(&members).await;
                } else if complete {
                    complete = self
                        .store
                        .lock()
                        .unwrap()
                        .users_missing_profile(&members)
                        .unwrap_or_default()
                        .is_empty();
                }
                directory = members.is_empty();
                for m in members.iter().filter(|m| **m != self.me) {
                    list.push(person_entry(m, self.name_of(m)));
                }
            }
        }
        // The apps of the place that answer a mention.
        if matches!(
            kind,
            ConvKind::Channel | ConvKind::Group | ConvKind::Meeting
        ) && conv != mentions::NEW_CHAT_CONV
        {
            match self.mention_bots(conv, kind, network).await {
                Some(bots) => {
                    for (mri, name) in bots {
                        if !list.iter().any(|e| e.mri == mri) {
                            list.push(person_entry(&mri, name));
                        }
                    }
                }
                None => complete = false,
            }
        }
        (list, complete, directory)
    }

    /// Forward's note: the people of every recipient chosen in the dialog, each once, plus Everyone
    /// when one of them is a group chat (the send gives each recipient its own mentions,
    /// `forward_notes`). One recipient: what that conversation offers.
    /// The first flag is true when the directory search should add people (a channel or meeting is
    /// among the recipients); the second is false when, without `network`, the network has more.
    async fn forward_candidates(
        self: &Arc<Self>,
        network: bool,
    ) -> anyhow::Result<(Vec<Entry>, bool, bool)> {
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
        if rows.len() == 1 {
            let (id, row) = rows.remove(0);
            let kind = row.as_ref().map_or(ConvKind::Group, |r| r.kind);
            let (list, complete, directory) = self.conv_candidates(&id, row, kind, network).await;
            return Ok((list, directory, complete));
        }
        let mut list: Vec<Entry> = Vec::new();
        let mut any_search = false;
        let mut all_complete = true;
        for (id, row) in rows {
            let kind = row.as_ref().map_or(ConvKind::Group, |r| r.kind);
            let (found, complete, directory) = self.conv_candidates(&id, row, kind, network).await;
            any_search |= directory;
            all_complete &= complete;
            for e in found {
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
        Ok((list, any_search, all_complete))
    }

    /// Stores the candidate list and shows it: in the window's picker, or (`card`) in the reply
    /// box of that desktop card, which the card host draws.
    pub(super) fn set_candidates_for(
        self: &Arc<Self>,
        list: Vec<Entry>,
        card: Option<u32>,
        loading: bool,
    ) {
        // Two people with one name: each shows their address, so the right one is picked.
        let same_name = |e: &Entry| {
            list.iter()
                .filter(|x| x.kind == MentionKind::Person && x.name == e.name)
                .count()
                > 1
        };
        let subtitle = |e: &Entry| -> String {
            match e.kind {
                MentionKind::Everyone => "Everyone in this chat".into(),
                MentionKind::Team => "Team".into(),
                MentionKind::Channel => "Channel".into(),
                MentionKind::Tag => self.tag_subtitle(&e.mri),
                MentionKind::Person if is_bot_mri(&e.mri) => "App".into(),
                MentionKind::Person if same_name(e) => self
                    .store
                    .lock()
                    .unwrap()
                    .user(&e.mri)
                    .ok()
                    .flatten()
                    .and_then(|u| u.email)
                    .unwrap_or_default(),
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
            // A card's box shows no "Searching…": it gets each list as it comes.
            let _ = loading;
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
        self.ui.mention_items(data, loading);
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

/// A person suggestion.
fn person_entry(mri: &str, name: String) -> Entry {
    Entry {
        mri: mri.to_string(),
        name,
        kind: MentionKind::Person,
    }
}

/// Adds the people of `found` whose name matches `query` and who are not in `list` yet, up to
/// [`MENTION_LIMIT`].
fn add_people(list: &mut Vec<Entry>, found: Vec<(String, String)>, query: &str) {
    for (mri, name) in found {
        if list.len() >= MENTION_LIMIT {
            break;
        }
        if matches_query(&name, query) && !list.iter().any(|e| e.mri == mri) {
            list.push(person_entry(&mri, name));
        }
    }
}

/// The directory search's answers for @mention queries ([`State::mention_search`]).
pub(super) type SearchCache = HashMap<String, (std::time::Instant, Vec<(String, String)>)>;

/// The answer for `query` (any case) while younger than [`MENTION_SEARCH_TTL`].
pub(super) fn cached_answer(
    cache: &SearchCache,
    query: &str,
    now: std::time::Instant,
) -> Option<Vec<(String, String)>> {
    cache
        .get(&query.to_lowercase())
        .filter(|(at, _)| now.saturating_duration_since(*at) < MENTION_SEARCH_TTL)
        .map(|(_, found)| found.clone())
}

/// The fresh answer of the longest start of `query` that was searched, the query itself left out
/// (what typing one more letter shows before its own answer comes).
pub(super) fn answered_start(
    cache: &SearchCache,
    query: &str,
    now: std::time::Instant,
) -> Option<Vec<(String, String)>> {
    let key = query.to_lowercase();
    key.char_indices()
        .rev()
        .map(|(i, _)| &key[..i])
        .filter(|start| !start.is_empty())
        .find_map(|start| cached_answer(cache, start, now))
}

/// Keeps an answer, dropping the oldest past [`MENTION_SEARCH_KEEP`].
pub(super) fn keep_answer(
    cache: &mut SearchCache,
    query: &str,
    found: Vec<(String, String)>,
    now: std::time::Instant,
) {
    cache.insert(query.to_lowercase(), (now, found));
    while cache.len() > MENTION_SEARCH_KEEP {
        let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, (at, _))| *at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        cache.remove(&oldest);
    }
}

/// The bots of `apps` that can be mentioned in a place of `scope` (`team` or `groupchat`, any
/// case), as (MRI, app name): not notify-only ones, each once.
pub(super) fn mentionable_bots(
    apps: &[app_store::bots::PlaceApp],
    scope: &str,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for app in apps {
        for bot in &app.bots {
            let in_scope = bot.scopes.iter().any(|s| s.eq_ignore_ascii_case(scope));
            if in_scope && !bot.is_notification_only && !out.iter().any(|(m, _)| *m == bot.mri()) {
                out.push((bot.mri(), app.name.clone()));
            }
        }
    }
    out
}
