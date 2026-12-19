//! Ticket links (docs/designs/ticket-links.md): which Linear workspace each ticket prefix (`AGH`)
//! belongs to, learned from the full Linear links people sent (`render::tickets`), per account,
//! kept as JSON in the store's key/value table (key `tickets:<own MRI>`, which "Clear cache"
//! leaves alone). The bubbles turn the ids of learned prefixes into links (`msg_memo::parse`).
//!
//! Who teaches: the user, and people of the user's own organization. A guest, an external person,
//! a Teams free user, a visitor and a bot never do, so one outside message cannot re-point every
//! link of a prefix. The map holds prefixes, workspace slugs and counts, never text or senders,
//! and is never given to the MCP server (it is learned from chats that are not shared with AI).

use super::Engine;
use super::outsider::Standing;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// Key prefix of the saved map; the account follows, so accounts never mix.
const KV_PREFIX: &str = "tickets:";
/// Key prefix of the mark that the cache was scanned once; the account follows.
const BACKFILL_PREFIX: &str = "tickets_backfill:";
/// What the first scan looks for in the cached messages.
const LINEAR: &str = "linear.app/";
/// Most cached messages the first scan reads.
const BACKFILL_SCAN: usize = 2000;
/// People looked up in one request while scanning.
const BACKFILL_BATCH: usize = 50;
/// How long a change waits for more before it is written.
const SAVE_DELAY: Duration = Duration::from_secs(2);

/// What the engine keeps of the learned map.
#[derive(Default)]
pub(super) struct State {
    /// The map; a build of the messages holds a snapshot of it.
    map: Arc<render::TicketMap>,
    loaded: bool,
    /// A write is waiting for `SAVE_DELAY` to pass.
    save_due: bool,
}

/// The map as saved.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    /// `(prefix, workspace, times seen)`.
    #[serde(default)]
    pairs: Vec<(String, String, u32)>,
    /// `(prefix, workspace)` the user removed.
    #[serde(default)]
    removed: Vec<(String, String)>,
}

impl Saved {
    fn of(parts: render::TicketParts) -> Self {
        Saved {
            pairs: parts.pairs,
            removed: parts.removed,
        }
    }

    fn into_parts(self) -> render::TicketParts {
        render::TicketParts {
            pairs: self.pairs,
            removed: self.removed,
        }
    }
}

/// Whether a sender may teach a prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Teacher {
    Yes,
    No,
    /// An organization person whose profile has not been read: ask (`resolve_standing`).
    AskProfile,
}

/// Who may teach: the user; a person of the organization (`8:orgid:`) whose profile says they are
/// no guest and names no other home tenant (a member's profile names none; a guest's and an
/// external person's do). Nobody else: a Teams free user (`8:live:`), a visitor
/// (`8:teamsvisitor:`), a bot (`28:`), whatever else.
fn teacher(me: &str, sender: &str, standing: Option<&Standing>) -> Teacher {
    if sender == me {
        return Teacher::Yes;
    }
    if !sender.starts_with("8:orgid:") {
        return Teacher::No;
    }
    match standing {
        None => Teacher::AskProfile,
        Some(s) if s.guest || s.tenant.is_some() => Teacher::No,
        Some(_) => Teacher::Yes,
    }
}

/// Whether `html` mentions a Linear address at all: the check that keeps every other message from
/// being parsed.
fn mentions_linear(html: &str) -> bool {
    html.as_bytes()
        .windows(LINEAR.len())
        .any(|w| w.eq_ignore_ascii_case(LINEAR.as_bytes()))
}

/// The `(PREFIX, workspace)` pairs the Linear links of a message teach.
fn candidates_of(html: &str) -> Vec<(String, String)> {
    if !mentions_linear(html) {
        return Vec::new();
    }
    let mut rich = render::parse_teams_html(html);
    // A typed address teaches as well as a pasted link.
    render::linkify(&mut rich);
    render::ticket_candidates(&rich)
}

/// What the cached messages teach, by sender, oldest first.
fn scan(rows: &[store::MessageRow]) -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for row in rows.iter().rev() {
        let pairs = candidates_of(&row.content_html);
        if pairs.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(sender, _)| *sender == row.sender_mri) {
            Some((_, all)) => all.extend(pairs),
            None => out.push((row.sender_mri.clone(), pairs)),
        }
    }
    out
}

impl Engine {
    fn tickets_key(&self) -> String {
        format!("{KV_PREFIX}{}", self.me)
    }

    fn tickets_backfill_key(&self) -> String {
        format!("{BACKFILL_PREFIX}{}", self.me)
    }

    /// Reads the saved map once. A map that cannot be read starts empty.
    pub(super) fn tickets_load(&self) {
        if self.tickets.lock().unwrap().loaded {
            return;
        }
        let saved = self
            .store
            .lock()
            .unwrap()
            .get_kv(&self.tickets_key())
            .ok()
            .flatten();
        let parts = match saved.as_deref().map(serde_json::from_str::<Saved>) {
            Some(Ok(saved)) => saved.into_parts(),
            Some(Err(err)) => {
                tracing::warn!(%err, "tickets: the saved map is unreadable, starting empty");
                render::TicketParts::default()
            }
            None => render::TicketParts::default(),
        };
        let mut st = self.tickets.lock().unwrap();
        if st.loaded {
            return;
        }
        st.loaded = true;
        st.map = Arc::new(render::TicketMap::from_parts(parts));
    }

    /// Loads the map and shows it in Settings. Called once at start, before the first message
    /// is drawn.
    pub(super) fn tickets_start(&self) {
        self.tickets_load();
        self.tickets_push();
    }

    /// The map as it is now, for drawing messages.
    pub(super) fn tickets_snapshot(&self) -> Arc<render::TicketMap> {
        self.tickets.lock().unwrap().map.clone()
    }

    /// The learned pairs, for the Settings list.
    pub(super) fn tickets_rows(&self) -> Vec<render::TicketRow> {
        self.tickets.lock().unwrap().map.rows()
    }

    fn tickets_push(&self) {
        self.ui.ticket_links(self.tickets_rows());
    }

    /// Writes the map now.
    fn tickets_save(&self) {
        let json = {
            let st = self.tickets.lock().unwrap();
            serde_json::to_string(&Saved::of(st.map.to_parts()))
        };
        let json = match json {
            Ok(json) => json,
            Err(err) => {
                tracing::warn!(%err, "tickets: saving the map failed");
                return;
            }
        };
        let result = self
            .store
            .lock()
            .unwrap()
            .set_kv(&self.tickets_key(), &json);
        if let Err(err) = result {
            tracing::warn!(%err, "tickets: saving the map failed");
        }
    }

    /// Writes the map soon: a burst of links is one write.
    fn tickets_save_soon(self: &Arc<Self>) {
        let first = {
            let mut st = self.tickets.lock().unwrap();
            !std::mem::replace(&mut st.save_due, true)
        };
        if !first {
            return;
        }
        let e = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SAVE_DELAY).await;
            e.tickets.lock().unwrap().save_due = false;
            e.tickets_save();
        });
    }

    /// An answer changed (a prefix got its workspace, a conflict began or ended): the messages
    /// are drawn again and Settings lists the pairs.
    fn tickets_changed(&self) {
        self.mark(|d| d.messages = true);
        self.tickets_push();
    }

    /// A message arrived or was edited: when it holds Linear links, learns from them if its
    /// sender may teach. Does no work for any other message.
    pub(super) fn tickets_observe(self: &Arc<Self>, sender: &str, html: &str) {
        let pairs = candidates_of(html);
        if pairs.is_empty() {
            return;
        }
        let e = self.clone();
        let sender = sender.to_owned();
        tokio::spawn(async move { e.tickets_learn_from(&sender, pairs).await });
    }

    /// Learns `pairs` when `sender` may teach. An organization person whose profile has not been
    /// read is looked up once per session (`resolve_standing`); when that fails, the pairs are
    /// dropped and the next link from them, or the next start's scan, tries again.
    async fn tickets_learn_from(self: &Arc<Self>, sender: &str, pairs: Vec<(String, String)>) {
        let verdict = teacher(&self.me, sender, self.standing_of(sender).as_ref());
        let yes = match verdict {
            Teacher::Yes => true,
            Teacher::No => false,
            Teacher::AskProfile => {
                self.resolve_standing(&[sender.to_owned()]).await;
                teacher(&self.me, sender, self.standing_of(sender).as_ref()) == Teacher::Yes
            }
        };
        if yes {
            self.tickets_learn(pairs);
        }
    }

    /// Counts the pairs in the map, and writes and shows what changed.
    pub(super) fn tickets_learn(self: &Arc<Self>, pairs: Vec<(String, String)>) {
        self.tickets_load();
        let (counted, answers_changed) = {
            let mut st = self.tickets.lock().unwrap();
            let map = Arc::make_mut(&mut st.map);
            let start = map.revision();
            let mut counted = false;
            for (prefix, workspace) in &pairs {
                let before = map.revision();
                counted |= map.learn(prefix, workspace);
                if map.revision() != before {
                    if map.resolve(prefix).is_some() {
                        tracing::debug!(%prefix, %workspace, "tickets: learned a pair");
                    } else {
                        tracing::debug!(%prefix, "tickets: a prefix has two workspaces, its ids stay plain");
                    }
                }
            }
            (counted, map.revision() != start)
        };
        if counted {
            self.tickets_save_soon();
        }
        if answers_changed {
            self.tickets_changed();
        }
    }

    /// Removes a learned pair (Settings › Chats › Ticket links): it is never learned again from
    /// the same link. Written at once, so it holds after a restart.
    pub(super) fn tickets_remove(self: &Arc<Self>, prefix: &str, workspace: &str) {
        self.tickets_load();
        let removed = {
            let mut st = self.tickets.lock().unwrap();
            Arc::make_mut(&mut st.map).remove(prefix, workspace)
        };
        if removed {
            tracing::debug!(%prefix, %workspace, "tickets: a pair was removed");
            self.tickets_save();
            self.tickets_changed();
        }
    }

    /// Once per account, after the first sync: learns from the Linear links already in the cache,
    /// so the feature works on the first day. The scan is marked done in the key/value table;
    /// when it could not look up the people who sent the links (offline), it is not, and runs
    /// again at the next start.
    pub(super) async fn tickets_backfill(self: &Arc<Self>) {
        self.tickets_load();
        let flag = self.tickets_backfill_key();
        let done = self
            .store
            .lock()
            .unwrap()
            .get_kv(&flag)
            .ok()
            .flatten()
            .is_some();
        if done {
            return;
        }
        let found = self
            .store
            .lock()
            .unwrap()
            .messages_containing(None, LINEAR, BACKFILL_SCAN);
        let rows = match found {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(%err, "tickets: reading the cache failed");
                return;
            }
        };
        let Ok(by_sender) = tokio::task::spawn_blocking(move || scan(&rows)).await else {
            return;
        };
        // The people of the organization whose profile has not been read: one batched lookup per
        // fifty, once per person per session.
        let todo: Vec<String> = by_sender
            .iter()
            .map(|(sender, _)| sender.clone())
            .filter(|s| s.starts_with("8:orgid:") && *s != self.me && self.standing_of(s).is_none())
            .collect();
        for chunk in todo.chunks(BACKFILL_BATCH) {
            self.resolve_standing(chunk).await;
        }
        let unresolved = todo
            .iter()
            .filter(|s| self.standing_of(s).is_none())
            .count();
        let mut pairs = Vec::new();
        for (sender, found) in by_sender {
            if teacher(&self.me, &sender, self.standing_of(&sender).as_ref()) == Teacher::Yes {
                pairs.extend(found);
            }
        }
        let scanned = pairs.len();
        self.tickets_learn(pairs);
        // Not a lookup that failed for everybody: that is offline, and the scan is not done.
        if unresolved < todo.len() || todo.is_empty() {
            self.tickets_save();
            let result = self.store.lock().unwrap().set_kv(&flag, "1");
            if let Err(err) = result {
                tracing::warn!(%err, "tickets: marking the scan done failed");
            }
            tracing::debug!(scanned, "tickets: scanned the cache");
        } else {
            tracing::debug!("tickets: the scan waits for a connection");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{MessageRow, Store};

    const ME: &str = "8:orgid:00000000-0000-0000-0000-00000000000a";
    const COLLEAGUE: &str = "8:orgid:00000000-0000-0000-0000-00000000000b";
    const GUEST: &str = "8:orgid:00000000-0000-0000-0000-00000000000c";
    const OTHER_TENANT: &str = "8:orgid:00000000-0000-0000-0000-00000000000d";
    const NOT_ASKED: &str = "8:orgid:00000000-0000-0000-0000-00000000000e";

    fn member() -> Standing {
        Standing::default()
    }

    // ---- who may teach ----

    #[test]
    fn the_user_and_members_of_the_organization_teach() {
        assert_eq!(teacher(ME, ME, None), Teacher::Yes);
        assert_eq!(teacher(ME, COLLEAGUE, Some(&member())), Teacher::Yes);
    }

    #[test]
    fn guests_and_other_tenants_do_not() {
        let guest = Standing {
            guest: true,
            tenant: None,
        };
        let other = Standing {
            guest: false,
            tenant: Some("tenant-2".into()),
        };
        assert_eq!(teacher(ME, GUEST, Some(&guest)), Teacher::No);
        assert_eq!(teacher(ME, OTHER_TENANT, Some(&other)), Teacher::No);
    }

    #[test]
    fn teams_free_users_visitors_and_bots_never_teach() {
        for sender in [
            "8:live:.cid.0123456789abcdef",
            "8:teamsvisitor:abc",
            "28:bot-id",
            "19:chat@thread.v2",
            "",
        ] {
            assert_eq!(
                teacher(ME, sender, Some(&member())),
                Teacher::No,
                "{sender}"
            );
            assert_eq!(teacher(ME, sender, None), Teacher::No, "{sender}");
        }
    }

    #[test]
    fn a_member_nobody_has_looked_up_is_asked_about() {
        assert_eq!(teacher(ME, COLLEAGUE, None), Teacher::AskProfile);
    }

    #[test]
    fn only_a_message_with_a_linear_address_is_read() {
        assert!(!mentions_linear("<p>AGH-12 and https://example.com</p>"));
        assert!(mentions_linear(
            "<a href=\"https://linear.app/x/issue/A-1\">x</a>"
        ));
        assert!(mentions_linear("HTTPS://LINEAR.APP/x/issue/A-1"));
        assert!(candidates_of("<p>https://example.com</p>").is_empty());
        assert_eq!(
            candidates_of("<p>see https://linear.app/acme/issue/AGH-12/fix</p>"),
            vec![("AGH".to_string(), "acme".to_string())]
        );
    }

    // ---- the engine ----

    fn row(id: &str, sender: &str, html: &str, ms: i64) -> MessageRow {
        MessageRow {
            id: id.into(),
            conversation_id: "19:a@thread.v2".into(),
            parent_id: None,
            sender_mri: sender.into(),
            sender_name: "X".into(),
            compose_ms: ms,
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content_html: html.into(),
            client_message_id: None,
            reactions_json: "{}".into(),
        }
    }

    fn link(workspace: &str, id: &str) -> String {
        format!("<p><a href=\"https://linear.app/{workspace}/issue/{id}\">x</a></p>")
    }

    fn engine_with(store: Store) -> Arc<Engine> {
        // The testing platform is set once per thread.
        thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
        INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
        let window = crate::AppWindow::new().unwrap();
        let ui = crate::ui_api::UiHandle::new(slint::ComponentHandle::as_weak(&window));
        // The window outlives the test, so what the engine shows reaches it.
        std::mem::forget(window);
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store,
            session::Config::default(),
            ui,
            ME.into(),
            "Me".into(),
        );
        // Nobody is asked about: no request leaves the test.
        e.offline.store(true, std::sync::atomic::Ordering::Relaxed);
        e
    }

    fn engine() -> Arc<Engine> {
        engine_with(Store::open_in_memory().unwrap())
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn pair(prefix: &str, workspace: &str) -> Vec<(String, String)> {
        vec![(prefix.to_string(), workspace.to_string())]
    }

    fn resolved(e: &Engine, prefix: &str) -> Option<String> {
        e.tickets_snapshot().resolve(prefix).map(str::to_owned)
    }

    #[test]
    fn my_own_link_teaches() {
        let (e, rt) = (engine(), runtime());
        rt.block_on(e.tickets_learn_from(ME, pair("AGH", "acme")));
        assert_eq!(resolved(&e, "AGH").as_deref(), Some("acme"));
    }

    #[test]
    fn a_colleague_teaches_but_a_guest_an_outsider_and_a_free_user_do_not() {
        let (e, rt) = (engine(), runtime());
        e.test_set_standing(COLLEAGUE, member());
        e.test_set_standing(
            GUEST,
            Standing {
                guest: true,
                tenant: None,
            },
        );
        e.test_set_standing(
            OTHER_TENANT,
            Standing {
                guest: false,
                tenant: Some("tenant-2".into()),
            },
        );
        rt.block_on(async {
            for sender in [
                GUEST,
                OTHER_TENANT,
                "8:live:.cid.0123456789abcdef",
                "8:teamsvisitor:abc",
                "28:bot",
            ] {
                e.tickets_learn_from(sender, pair("AGH", "evil")).await;
            }
        });
        assert_eq!(resolved(&e, "AGH"), None, "none of them taught");
        rt.block_on(e.tickets_learn_from(COLLEAGUE, pair("AGH", "acme")));
        assert_eq!(resolved(&e, "AGH").as_deref(), Some("acme"));
        // Later outside links change nothing.
        rt.block_on(e.tickets_learn_from(GUEST, pair("AGH", "evil")));
        assert_eq!(resolved(&e, "AGH").as_deref(), Some("acme"));
    }

    #[test]
    fn a_lookup_that_fails_drops_the_link_and_a_later_message_teaches() {
        let (e, rt) = (engine(), runtime());
        // The app is offline: the colleague's profile cannot be read.
        rt.block_on(e.tickets_learn_from(NOT_ASKED, pair("AGH", "acme")));
        assert_eq!(resolved(&e, "AGH"), None);
        // The profile is known by the next link (read in the meantime).
        e.test_set_standing(NOT_ASKED, member());
        rt.block_on(e.tickets_learn_from(NOT_ASKED, pair("AGH", "acme")));
        assert_eq!(resolved(&e, "AGH").as_deref(), Some("acme"));
    }

    #[test]
    fn two_workspaces_in_the_organization_are_a_conflict_until_one_is_removed() {
        let (e, rt) = (engine(), runtime());
        rt.block_on(async {
            e.tickets_learn_from(ME, pair("AGH", "acme")).await;
            e.tickets_learn_from(ME, pair("AGH", "acme-labs")).await;
        });
        assert_eq!(resolved(&e, "AGH"), None);
        assert_eq!(e.tickets_rows().len(), 2);
        assert!(e.tickets_rows().iter().all(|r| r.conflict));
        rt.block_on(async { e.tickets_remove("AGH", "acme-labs") });
        assert_eq!(resolved(&e, "AGH").as_deref(), Some("acme"));
    }

    #[test]
    fn the_map_and_a_removal_survive_a_restart() {
        let (e, rt) = (engine(), runtime());
        rt.block_on(async {
            e.tickets_learn_from(ME, pair("AGH", "acme")).await;
            e.tickets_learn_from(ME, pair("OPS", "acme")).await;
            e.tickets_remove("OPS", "acme");
        });
        e.tickets_save();
        let kept = e
            .store
            .lock()
            .unwrap()
            .get_kv(&e.tickets_key())
            .unwrap()
            .expect("the map is saved");
        let store = Store::open_in_memory().unwrap();
        store.set_kv(&format!("{KV_PREFIX}{ME}"), &kept).unwrap();
        let again = engine_with(store);
        again.tickets_load();
        assert_eq!(resolved(&again, "AGH").as_deref(), Some("acme"));
        assert_eq!(
            resolved(&again, "OPS"),
            None,
            "a removed pair stays removed"
        );
        // And it is not learned again from the same link.
        rt.block_on(again.tickets_learn_from(ME, pair("OPS", "acme")));
        assert_eq!(resolved(&again, "OPS"), None);
    }

    #[test]
    fn an_unreadable_saved_map_starts_empty() {
        let store = Store::open_in_memory().unwrap();
        store
            .set_kv(&format!("{KV_PREFIX}{ME}"), "{not json")
            .unwrap();
        let e = engine_with(store);
        e.tickets_load();
        assert!(e.tickets_rows().is_empty());
    }

    #[test]
    fn clearing_the_cache_keeps_the_map() {
        let (e, rt) = (engine(), runtime());
        rt.block_on(e.tickets_learn_from(ME, pair("AGH", "acme")));
        e.tickets_save();
        e.store.lock().unwrap().clear_cache(&[]).unwrap();
        assert!(
            e.store
                .lock()
                .unwrap()
                .get_kv(&e.tickets_key())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_new_answer_changes_the_revision_and_a_count_does_not() {
        let (e, rt) = (engine(), runtime());
        rt.block_on(e.tickets_learn_from(ME, pair("AGH", "acme")));
        let first = e.tickets_snapshot().revision();
        assert_ne!(first, 0);
        rt.block_on(e.tickets_learn_from(ME, pair("AGH", "acme")));
        assert_eq!(e.tickets_snapshot().revision(), first);
    }

    #[test]
    fn the_first_scan_learns_from_the_cache_once() {
        let (e, rt) = (engine(), runtime());
        e.test_set_standing(COLLEAGUE, member());
        e.test_set_standing(
            GUEST,
            Standing {
                guest: true,
                tenant: None,
            },
        );
        {
            let st = e.store.lock().unwrap();
            st.upsert_message(&row("1", ME, &link("acme", "AGH-1"), 1))
                .unwrap();
            st.upsert_message(&row("2", COLLEAGUE, &link("acme", "CPS-2/title"), 2))
                .unwrap();
            st.upsert_message(&row("3", GUEST, &link("evil", "PRO-3"), 3))
                .unwrap();
            st.upsert_message(&row("4", COLLEAGUE, "<p>no link, AGH-9</p>", 4))
                .unwrap();
        }
        rt.block_on(e.tickets_backfill());
        assert_eq!(resolved(&e, "AGH").as_deref(), Some("acme"));
        assert_eq!(resolved(&e, "CPS").as_deref(), Some("acme"));
        assert_eq!(resolved(&e, "PRO"), None, "a guest's link does not teach");
        let flag = format!("{BACKFILL_PREFIX}{ME}");
        assert_eq!(
            e.store.lock().unwrap().get_kv(&flag).unwrap().as_deref(),
            Some("1")
        );
        // Once: a second run counts nothing again.
        let seen = e.tickets_rows();
        rt.block_on(e.tickets_backfill());
        assert_eq!(e.tickets_rows(), seen);
    }

    #[test]
    fn the_scan_waits_when_the_senders_cannot_be_looked_up() {
        let (e, rt) = (engine(), runtime());
        {
            let st = e.store.lock().unwrap();
            st.upsert_message(&row("1", NOT_ASKED, &link("acme", "AGH-1"), 1))
                .unwrap();
        }
        rt.block_on(e.tickets_backfill());
        assert_eq!(resolved(&e, "AGH"), None);
        let flag = format!("{BACKFILL_PREFIX}{ME}");
        assert!(
            e.store.lock().unwrap().get_kv(&flag).unwrap().is_none(),
            "it runs again at the next start"
        );
    }

    #[test]
    fn a_message_that_arrives_with_a_linear_link_teaches() {
        let (e, rt) = (engine(), runtime());
        rt.block_on(async {
            e.tickets_observe(ME, &link("acme", "AGH-5"));
            e.tickets_observe(ME, "<p>AGH-5 and no link</p>");
            // The spawned task runs when this one yields.
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
        });
        assert_eq!(resolved(&e, "AGH").as_deref(), Some("acme"));
    }
}
