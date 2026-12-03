//! Viva Engage communities: the feed of one community, with posting, replying and liking (plan
//! `plans/store-and-apps.md` S3.2).
//!
//! The UI sends `EngageStore.command(name, argument)`; [`EngageCmd::parse`] turns that into a
//! command and `Engine::engage_cmd` runs it, then pushes the whole view as one [`EngageData`].
//!
//! Reads are `Client::communities` (for the title) and `Client::community_feed`. Writes are
//! `Client::community_post`, `Client::community_reply` and `Client::engage_like`, all UNVERIFIED
//! (never sent live, see `teams_proto::engage`). Each write is optimistic: the post shows at once
//! (drawn as posting), a reply is counted at once, a like flips at once; when Engage refuses, the
//! change is taken back, a notice says why and the typed text goes back into its box. Storyline
//! posts (`Client::post_storyline`) stay blocked by plan T2.9 and are never called here.

use super::Engine;
use super::util::chat_time;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use teams_proto::engage::{Community, EngagePost};

/// Posts per page.
const PAGE: u32 = 20;

/// What the UI can ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum EngageCmd {
    /// Open a community and load its newest posts.
    Open(u64),
    /// Reload the open community's newest posts.
    Refresh,
    /// Load the page older than the oldest post shown.
    Older,
    /// Forget the open community.
    Close,
    /// Open a post's web page in the browser.
    OpenWeb(String),
    /// Post the text to the open community.
    Post(String),
    /// Reply the text to a post.
    Reply(u64, String),
    /// Like a post, or unlike one I like.
    Like(u64),
}

impl EngageCmd {
    /// The commands the UI sends as `(name, argument)`. A reply's argument is the post id, a
    /// unit separator (U+001F) and the text.
    pub fn parse(name: &str, arg: &str) -> Option<EngageCmd> {
        let text = |t: &str| Some(t.trim().to_string()).filter(|t| !t.is_empty());
        Some(match name {
            "open" => EngageCmd::Open(arg.parse().ok()?),
            "refresh" => EngageCmd::Refresh,
            "older" => EngageCmd::Older,
            "close" => EngageCmd::Close,
            "open-web" if arg.starts_with("https://") => EngageCmd::OpenWeb(arg.to_string()),
            "post" => EngageCmd::Post(text(arg)?),
            "reply" => {
                let (id, t) = arg.split_once('\u{1f}')?;
                EngageCmd::Reply(id.parse().ok()?, text(t)?)
            }
            "like" => EngageCmd::Like(arg.parse().ok()?),
            _ => return None,
        })
    }
}

/// One post row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PostData {
    pub id: String,
    pub sender: String,
    pub initials: String,
    pub time: String,
    pub text: String,
    pub likes: u32,
    pub replies: u32,
    pub attachments: u32,
    pub url: String,
    /// A reply whose original post is not among the loaded pages.
    pub reply: bool,
    /// I like it.
    pub liked: bool,
    /// Mine, still being posted.
    pub pending: bool,
}

/// What the Engage view shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngageData {
    pub community: String,
    pub title: String,
    pub posts: Vec<PostData>,
    pub more: bool,
    pub loading: bool,
    pub error: String,
    /// Why the last post, reply or like was taken back ("" when none was).
    pub notice: String,
}

/// The text of a post: the plain body, else the text of the rich one.
fn body_text(p: &EngagePost) -> String {
    let plain = p.text.trim();
    if !plain.is_empty() {
        return plain.to_string();
    }
    if p.rich.trim().is_empty() {
        return String::new();
    }
    render::plain_text(&render::parse_teams_html(&p.rich))
        .trim()
        .to_string()
}

/// The rows of the loaded posts, in feed order. A thread's replies are counted on its first post
/// (the larger of the loaded replies and what the thread says it holds) and not listed, except
/// replies whose first post is not loaded: those are listed so a page of replies is not blank.
pub(crate) fn rows(posts: &[EngagePost]) -> Vec<PostData> {
    let mut loaded_replies: HashMap<u64, u32> = HashMap::new();
    for p in posts.iter().filter(|p| p.replied_to_id.is_some()) {
        *loaded_replies.entry(p.thread_id).or_default() += 1;
    }
    let has_first = |thread: u64| {
        posts
            .iter()
            .any(|p| p.id == thread && p.replied_to_id.is_none())
    };
    posts
        .iter()
        .filter(|p| p.replied_to_id.is_none() || !has_first(p.thread_id))
        .map(|p| {
            let reply = p.replied_to_id.is_some();
            let sender = if p.sender_name.is_empty() {
                "Unknown sender".to_string()
            } else {
                p.sender_name.clone()
            };
            PostData {
                id: p.id.to_string(),
                initials: crate::data::initials(&sender),
                sender,
                time: chat_time(p.created_ms),
                text: body_text(p),
                likes: p.likes,
                replies: if reply {
                    0
                } else {
                    loaded_replies
                        .get(&p.thread_id)
                        .copied()
                        .unwrap_or(0)
                        .max(p.thread_messages.saturating_sub(1))
                },
                attachments: p.attachments,
                url: p.web_url.clone(),
                reply,
                liked: p.liked_by_me,
                pending: false,
            }
        })
        .collect()
}

/// How a loaded page joins the posts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    /// The newest page: replaces what is shown.
    Replace,
    /// An older page: added below.
    Append,
}

/// A write shown before Engage answered it, by the id it is shown under.
#[derive(Debug, Clone, PartialEq)]
enum Pending {
    Post(String),
    /// A reply to `root`; `bumped` when the root's thread statistics were counted up for it.
    Reply {
        root: u64,
        text: String,
        bumped: bool,
    },
}

/// A write Engage refused, with the text to put back in its box.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Undo {
    Post(String),
    /// The post replied to, and the text.
    Reply(u64, String),
}

/// A scripted feed for tests: the communities, and the answers to successive feed requests.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Fake {
    pub communities: Vec<Community>,
    pub pages: std::collections::VecDeque<Result<Vec<EngagePost>, String>>,
    /// `(community, older_than)` of every feed request made.
    pub requests: Vec<(u64, Option<u64>)>,
    /// The answers to successive posts and replies (`Ok(vec![])` when none is left).
    pub writes: std::collections::VecDeque<Result<Vec<EngagePost>, String>>,
    /// The answers to successive likes (`Ok` when none is left).
    pub likes: std::collections::VecDeque<Result<(), String>>,
    /// Every write sent: `post <community> <text>`, `reply <id> <text>`, `like <id>`,
    /// `unlike <id>`.
    pub sent: Vec<String>,
}

#[derive(Default)]
pub(crate) struct State {
    names: HashMap<u64, String>,
    community: Option<u64>,
    title: String,
    posts: Vec<EngagePost>,
    more: bool,
    loading: bool,
    error: String,
    /// Bumped by every load, so an answer to an earlier one is dropped.
    generation: u64,
    notice: String,
    /// Writes shown before Engage answered them (see [`Pending`]).
    pending: HashMap<u64, Pending>,
    /// The ids pending writes are shown under: counted down from `u64::MAX`, so they never
    /// meet a real id and never become the oldest post.
    last_temp: Option<u64>,
    /// Posts whose like or unlike is on its way.
    liking: HashSet<u64>,
    #[cfg(test)]
    pub(crate) fake: Option<Fake>,
}

impl State {
    /// Starts showing a community: its posts are cleared until the first page arrives.
    fn open(&mut self, id: u64) -> u64 {
        self.community = Some(id);
        self.title = self.names.get(&id).cloned().unwrap_or_default();
        self.posts.clear();
        self.more = false;
        self.forget_writes();
        self.begin()
    }

    /// Drops the writes still waiting for Engage: their answers belong to a community no
    /// longer shown, so they are neither drawn nor taken back.
    fn forget_writes(&mut self) {
        self.notice.clear();
        self.pending.clear();
        self.liking.clear();
    }

    /// Starts a load; returns its generation.
    fn begin(&mut self) -> u64 {
        self.generation += 1;
        self.loading = true;
        self.error.clear();
        self.generation
    }

    /// The id to ask for the next older page: the oldest post loaded.
    fn oldest(&self) -> Option<u64> {
        self.posts.iter().map(|p| p.id).min()
    }

    /// Takes a page or an error in. Returns false for the answer to a superseded load.
    fn apply(
        &mut self,
        generation: u64,
        mode: Mode,
        result: Result<Vec<EngagePost>, String>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.loading = false;
        match result {
            Ok(page) => {
                self.more = page.len() as u32 >= PAGE;
                match mode {
                    Mode::Replace => self.posts = page,
                    Mode::Append => {
                        for p in page {
                            if !self.posts.iter().any(|x| x.id == p.id) {
                                self.posts.push(p);
                            }
                        }
                    }
                }
            }
            Err(e) => self.error = e,
        }
        true
    }

    fn data(&self) -> EngageData {
        let mut posts = rows(&self.posts);
        for p in &mut posts {
            p.pending =
                p.id.parse()
                    .is_ok_and(|id: u64| self.pending.contains_key(&id));
        }
        EngageData {
            community: self.community.map(|c| c.to_string()).unwrap_or_default(),
            title: self.title.clone(),
            posts,
            more: self.more && self.error.is_empty(),
            loading: self.loading,
            error: self.error.clone(),
            notice: self.notice.clone(),
        }
    }

    /// A new id to show a pending write under.
    fn temp_id(&mut self) -> u64 {
        let id = self.last_temp.map_or(u64::MAX, |t| t - 1);
        self.last_temp = Some(id);
        id
    }

    /// A post of mine, not yet answered by Engage.
    fn temp_post(&mut self, me: &str, text: &str, root: Option<u64>) -> EngagePost {
        let id = self.temp_id();
        EngagePost {
            id,
            thread_id: root.unwrap_or(id),
            replied_to_id: root,
            sender_id: 0,
            sender_name: me.to_string(),
            created_ms: teams_proto::time::now_ms(),
            text: text.to_string(),
            rich: String::new(),
            likes: 0,
            attachments: 0,
            thread_messages: 0,
            web_url: String::new(),
            liked_by_me: false,
        }
    }

    /// Shows my post at the top of the open community at once. Returns the id it is shown
    /// under, or `None` with no community open.
    fn add_post(&mut self, me: &str, text: &str) -> Option<u64> {
        self.community?;
        self.notice.clear();
        let p = self.temp_post(me, text, None);
        let id = p.id;
        self.posts.insert(0, p);
        self.pending.insert(id, Pending::Post(text.to_string()));
        Some(id)
    }

    /// Counts my reply to the loaded post `root` at once. Returns the id it is shown under, or
    /// `None` when `root` is not a loaded post (or is still being posted).
    fn add_reply(&mut self, me: &str, root: u64, text: &str) -> Option<u64> {
        self.community?;
        if self.pending.contains_key(&root) {
            return None;
        }
        let first = self.posts.iter_mut().find(|p| p.id == root)?;
        let thread = first.thread_id;
        // The count is the larger of the loaded replies and the thread statistics: both go up.
        let bumped = first.thread_messages > 0;
        if bumped {
            first.thread_messages += 1;
        }
        self.notice.clear();
        let mut p = self.temp_post(me, text, Some(root));
        p.thread_id = thread;
        let id = p.id;
        self.posts.push(p);
        self.pending.insert(
            id,
            Pending::Reply {
                root,
                text: text.to_string(),
                bumped,
            },
        );
        Some(id)
    }

    /// Takes Engage's answer to the pending write `temp`: the post or reply it lists takes the
    /// pending one's place, or the change is taken back and a notice set. A refused write
    /// returns its text, to go back in its box.
    fn settle(&mut self, temp: u64, result: Result<Vec<EngagePost>, String>) -> Result<(), Undo> {
        let Some(pending) = self.pending.remove(&temp) else {
            return Ok(());
        };
        let at = self.posts.iter().position(|p| p.id == temp);
        if let Some(i) = at {
            self.posts.remove(i);
        }
        match (result, pending) {
            (Ok(answer), pending) => {
                let mut i = match pending {
                    Pending::Post(_) => 0,
                    Pending::Reply { .. } => at.unwrap_or(self.posts.len()),
                };
                for p in answer {
                    if !self.posts.iter().any(|x| x.id == p.id) {
                        self.posts.insert(i.min(self.posts.len()), p);
                        i += 1;
                    }
                }
                Ok(())
            }
            (Err(e), Pending::Post(text)) => {
                self.notice = format!("Couldn't post: {e}");
                Err(Undo::Post(text))
            }
            (Err(e), Pending::Reply { root, text, bumped }) => {
                if bumped && let Some(first) = self.posts.iter_mut().find(|p| p.id == root) {
                    first.thread_messages = first.thread_messages.saturating_sub(1);
                }
                self.notice = format!("Couldn't send the reply: {e}");
                Err(Undo::Reply(root, text))
            }
        }
    }

    /// Flips my like on a loaded post at once. Returns whether it is now a like (`true`) or an
    /// unlike, or `None` when there is nothing to flip (no such post, one still being posted,
    /// or a like already on its way).
    fn toggle_like(&mut self, id: u64) -> Option<bool> {
        self.community?;
        if self.pending.contains_key(&id) || self.liking.contains(&id) {
            return None;
        }
        let p = self.posts.iter_mut().find(|p| p.id == id)?;
        p.liked_by_me = !p.liked_by_me;
        p.likes = if p.liked_by_me {
            p.likes + 1
        } else {
            p.likes.saturating_sub(1)
        };
        self.notice.clear();
        self.liking.insert(id);
        Some(p.liked_by_me)
    }

    /// Takes Engage's answer to a like: a refused one is flipped back, with a notice.
    fn like_done(&mut self, id: u64, result: Result<(), String>) {
        if !self.liking.remove(&id) {
            return;
        }
        let Err(e) = result else { return };
        if let Some(p) = self.posts.iter_mut().find(|p| p.id == id) {
            p.liked_by_me = !p.liked_by_me;
            p.likes = if p.liked_by_me {
                p.likes + 1
            } else {
                p.likes.saturating_sub(1)
            };
        }
        self.notice = format!("Couldn't change the like: {e}");
    }
}

impl Engine {
    fn engage_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.engage.lock().unwrap())
    }

    fn engage_push(&self) {
        let d = self.engage_state(|s| s.data());
        self.ui.engage_store(d);
    }

    /// The communities (read only), for the title of the open one.
    async fn engage_fetch_names(&self) -> Result<Vec<Community>, String> {
        #[cfg(test)]
        if let Some(list) = self.engage_state(|s| s.fake.as_ref().map(|f| f.communities.clone())) {
            return Ok(list);
        }
        self.client.communities().await.map_err(|e| e.to_string())
    }

    /// One page of a community's feed (read only).
    async fn engage_fetch_page(
        &self,
        id: u64,
        older_than: Option<u64>,
    ) -> Result<Vec<EngagePost>, String> {
        #[cfg(test)]
        if let Some(r) = self.engage_state(|s| {
            s.fake.as_mut().map(|f| {
                f.requests.push((id, older_than));
                f.pages.pop_front().unwrap_or_else(|| Ok(vec![]))
            })
        }) {
            return r;
        }
        self.client
            .community_feed(id, PAGE, older_than)
            .await
            .map_err(|e| e.to_string())
    }

    /// Sends a post (`root` `None`) or a reply; answers with what Engage lists.
    async fn engage_send(
        &self,
        community: u64,
        root: Option<u64>,
        text: &str,
    ) -> Result<Vec<EngagePost>, String> {
        #[cfg(test)]
        if let Some(r) = self.engage_state(|s| {
            s.fake.as_mut().map(|f| {
                f.sent.push(match root {
                    Some(id) => format!("reply {id} {text}"),
                    None => format!("post {community} {text}"),
                });
                f.writes.pop_front().unwrap_or_else(|| Ok(vec![]))
            })
        }) {
            return r;
        }
        match root {
            Some(id) => self.client.community_reply(id, text).await,
            None => self.client.community_post(community, text).await,
        }
        .map_err(|e| e.to_string())
    }

    /// Sends a like or an unlike.
    async fn engage_send_like(&self, id: u64, like: bool) -> Result<(), String> {
        #[cfg(test)]
        if let Some(r) = self.engage_state(|s| {
            s.fake.as_mut().map(|f| {
                f.sent
                    .push(format!("{} {id}", if like { "like" } else { "unlike" }));
                f.likes.pop_front().unwrap_or(Ok(()))
            })
        }) {
            return r;
        }
        self.client
            .engage_like(id, like)
            .await
            .map_err(|e| e.to_string())
    }

    /// Runs a post or reply shown as pending under `temp`, and settles it.
    async fn engage_write(&self, temp: u64, community: u64, root: Option<u64>, text: &str) {
        self.engage_push();
        let result = self.engage_send(community, root, text).await;
        if let Err(err) = &result {
            tracing::warn!(%err, reply = root.is_some(), "community write failed");
        }
        if let Err(undo) = self.engage_state(|s| s.settle(temp, result)) {
            self.ui.engage_restore(undo);
        }
        self.engage_push();
    }

    /// Loads one page for the load that has `generation` and pushes the result.
    async fn engage_load(&self, generation: u64, id: u64, older_than: Option<u64>, mode: Mode) {
        self.engage_push();
        let result = self.engage_fetch_page(id, older_than).await;
        if let Err(err) = &result {
            tracing::warn!(%err, "community feed failed");
        }
        let result = result.map_err(|e| format!("Could not load the posts: {e}"));
        if self.engage_state(|s| s.apply(generation, mode, result)) {
            self.engage_push();
        }
    }

    pub(super) async fn engage_cmd(self: &Arc<Self>, c: EngageCmd) -> anyhow::Result<()> {
        match c {
            EngageCmd::Open(id) => {
                let known = self.engage_state(|s| s.names.contains_key(&id));
                let generation = self.engage_state(|s| s.open(id));
                self.engage_push();
                if !known && let Ok(list) = self.engage_fetch_names().await {
                    self.engage_state(|s| {
                        s.names = list.into_iter().map(|c| (c.id, c.name)).collect();
                        if s.community == Some(id) {
                            s.title = s.names.get(&id).cloned().unwrap_or_default();
                        }
                    });
                }
                self.engage_load(generation, id, None, Mode::Replace).await;
            }
            EngageCmd::Refresh => {
                if let Some((id, generation)) = self.engage_state(|s| {
                    let id = s.community?;
                    (!s.loading).then(|| (id, s.begin()))
                }) {
                    self.engage_load(generation, id, None, Mode::Replace).await;
                }
            }
            EngageCmd::Older => {
                if let Some((id, older, generation)) = self.engage_state(|s| {
                    let id = s.community?;
                    let older = s.oldest()?;
                    (!s.loading && s.more).then(|| (id, older, s.begin()))
                }) {
                    self.engage_load(generation, id, Some(older), Mode::Append)
                        .await;
                }
            }
            EngageCmd::Close => {
                self.engage_state(|s| {
                    s.community = None;
                    s.posts.clear();
                    s.more = false;
                    s.loading = false;
                    s.error.clear();
                    s.forget_writes();
                    s.generation += 1;
                });
                self.engage_push();
            }
            EngageCmd::OpenWeb(url) => {
                let _ = crate::external::open(url);
            }
            EngageCmd::Post(text) => {
                let me = self.my_name.clone();
                if let Some((community, temp)) = self.engage_state(|s| {
                    let c = s.community?;
                    Some((c, s.add_post(&me, &text)?))
                }) {
                    self.engage_write(temp, community, None, &text).await;
                }
            }
            EngageCmd::Reply(root, text) => {
                let me = self.my_name.clone();
                if let Some((community, temp)) = self.engage_state(|s| {
                    let c = s.community?;
                    Some((c, s.add_reply(&me, root, &text)?))
                }) {
                    self.engage_write(temp, community, Some(root), &text).await;
                }
            }
            EngageCmd::Like(id) => {
                if let Some(like) = self.engage_state(|s| s.toggle_like(id)) {
                    self.engage_push();
                    let result = self.engage_send_like(id, like).await;
                    if let Err(err) = &result {
                        tracing::warn!(%err, like, "community like failed");
                    }
                    self.engage_state(|s| s.like_done(id, result));
                    self.engage_push();
                }
            }
        }
        Ok(())
    }

    /// Scripts the feed for a test.
    #[cfg(test)]
    pub(crate) fn engage_script(&self, fake: Fake) {
        self.engage_state(|s| s.fake = Some(fake));
    }

    /// The writes the scripted feed has seen (tests), as [`Fake::sent`] lists them.
    #[cfg(test)]
    pub(crate) fn engage_sent(&self) -> Vec<String> {
        self.engage_state(|s| s.fake.as_ref().map(|f| f.sent.clone()).unwrap_or_default())
    }

    /// The `(community, older_than)` requests the scripted feed has seen (tests).
    #[cfg(test)]
    pub(crate) fn engage_requests(&self) -> Vec<(u64, Option<u64>)> {
        self.engage_state(|s| {
            s.fake
                .as_ref()
                .map(|f| f.requests.clone())
                .unwrap_or_default()
        })
    }
}

#[cfg(test)]
pub(crate) fn fake_post(id: u64, thread: u64, replied_to: Option<u64>, text: &str) -> EngagePost {
    EngagePost {
        id,
        thread_id: thread,
        replied_to_id: replied_to,
        sender_id: 7,
        sender_name: "Sara Example".into(),
        created_ms: 1_700_000_000_000 + id as i64,
        text: text.into(),
        rich: String::new(),
        likes: 0,
        attachments: 0,
        thread_messages: 0,
        web_url: format!("https://example.test/posts/{id}"),
        liked_by_me: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_read_and_write_commands() {
        assert_eq!(EngageCmd::parse("open", "42"), Some(EngageCmd::Open(42)));
        assert_eq!(EngageCmd::parse("open", "x"), None);
        assert_eq!(EngageCmd::parse("older", ""), Some(EngageCmd::Older));
        assert_eq!(EngageCmd::parse("refresh", ""), Some(EngageCmd::Refresh));
        assert_eq!(
            EngageCmd::parse("open-web", "https://example.test/p"),
            Some(EngageCmd::OpenWeb("https://example.test/p".into()))
        );
        assert_eq!(EngageCmd::parse("open-web", "file:///etc/passwd"), None);
        assert_eq!(EngageCmd::parse("open-web", "javascript:alert(1)"), None);
        // Writes: a post, a reply (post id, unit separator, text) and a like.
        assert_eq!(
            EngageCmd::parse("post", "  Hello all  "),
            Some(EngageCmd::Post("Hello all".into()))
        );
        assert_eq!(EngageCmd::parse("post", " \n "), None, "nothing to post");
        assert_eq!(
            EngageCmd::parse("reply", "10\u{1f}Thanks!"),
            Some(EngageCmd::Reply(10, "Thanks!".into()))
        );
        assert_eq!(EngageCmd::parse("reply", "10\u{1f} "), None);
        assert_eq!(EngageCmd::parse("reply", "x\u{1f}hi"), None);
        assert_eq!(EngageCmd::parse("reply", "hi"), None);
        assert_eq!(EngageCmd::parse("like", "10"), Some(EngageCmd::Like(10)));
        assert_eq!(EngageCmd::parse("like", ""), None);
        // Nothing else writes: no storyline posts, no deletes.
        for write in ["react", "storyline", "delete", "send"] {
            assert_eq!(EngageCmd::parse(write, "1"), None, "{write} must not parse");
        }
    }

    #[test]
    fn replies_are_counted_on_their_first_post_and_not_listed() {
        let mut first = fake_post(10, 10, None, "Hello");
        first.likes = 4;
        first.attachments = 2;
        let posts = vec![
            fake_post(12, 10, Some(10), "second reply"),
            fake_post(11, 10, Some(10), "first reply"),
            first,
            fake_post(9, 9, None, "Other"),
        ];
        let r = rows(&posts);
        assert_eq!(
            r.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["10", "9"]
        );
        assert_eq!(r[0].replies, 2);
        assert_eq!((r[0].likes, r[0].attachments), (4, 2));
        assert_eq!(r[1].replies, 0);
        assert_eq!(r[0].sender, "Sara Example");
        assert_eq!(r[0].initials, "SE");
        assert!(!r[0].reply);
    }

    #[test]
    fn the_thread_statistics_count_replies_that_are_not_loaded() {
        let mut first = fake_post(10, 10, None, "Hello");
        first.thread_messages = 6;
        let r = rows(&[first]);
        assert_eq!(r[0].replies, 5);
        // The larger of the two counts wins.
        let mut first = fake_post(10, 10, None, "Hello");
        first.thread_messages = 2;
        let r = rows(&[
            fake_post(11, 10, Some(10), "a"),
            fake_post(12, 10, Some(10), "b"),
            first,
        ]);
        assert_eq!(r[0].replies, 2);
    }

    #[test]
    fn a_reply_without_its_first_post_is_listed_as_a_reply() {
        let r = rows(&[
            fake_post(11, 10, Some(10), "orphan"),
            fake_post(5, 5, None, "x"),
        ]);
        assert_eq!(r.len(), 2);
        assert!(r[0].reply);
        assert_eq!(r[0].replies, 0);
        assert!(!r[1].reply);
    }

    #[test]
    fn a_post_without_a_known_sender_says_so() {
        let mut p = fake_post(1, 1, None, "hi");
        p.sender_name.clear();
        let r = rows(&[p]);
        assert_eq!(r[0].sender, "Unknown sender");
    }

    #[test]
    fn the_body_is_plain_text_else_the_text_of_the_rich_body() {
        let mut p = fake_post(1, 1, None, "  plain  ");
        p.rich = "<b>rich</b>".into();
        assert_eq!(body_text(&p), "plain");
        p.text.clear();
        assert_eq!(body_text(&p), "rich");
        p.rich.clear();
        assert_eq!(body_text(&p), "");
        p.rich = "<p>one</p><p>two <a href=\"https://example.test\">link</a></p>".into();
        assert!(body_text(&p).contains("one") && body_text(&p).contains("two link"));
    }

    fn page(from: u64, n: u64) -> Vec<EngagePost> {
        (from..from + n)
            .rev()
            .map(|i| fake_post(i, i, None, "p"))
            .collect()
    }

    #[test]
    fn state_pages_in_older_posts_without_duplicates() {
        let mut s = State::default();
        let g = s.open(1);
        assert!(s.loading && s.posts.is_empty());
        assert!(s.apply(g, Mode::Replace, Ok(page(100, 20))));
        assert!(s.more && !s.loading);
        assert_eq!(s.oldest(), Some(100));
        let g = s.begin();
        // One post of the new page is already shown.
        let mut older = page(80, 20);
        older.push(fake_post(100, 100, None, "p"));
        assert!(s.apply(g, Mode::Append, Ok(older)));
        assert_eq!(s.posts.len(), 40);
        assert_eq!(s.oldest(), Some(80));
        let g = s.begin();
        assert!(s.apply(g, Mode::Append, Ok(page(70, 3))));
        assert!(!s.more, "a short page is the last one");
    }

    #[test]
    fn a_stale_answer_is_dropped_and_an_error_keeps_the_posts() {
        let mut s = State::default();
        let first = s.open(1);
        let second = s.open(2);
        assert!(!s.apply(first, Mode::Replace, Ok(page(1, 3))));
        assert!(s.posts.is_empty() && s.loading);
        assert!(s.apply(second, Mode::Replace, Ok(page(10, 3))));
        let g = s.begin();
        assert!(s.apply(g, Mode::Replace, Err("offline".into())));
        assert_eq!(s.posts.len(), 3);
        assert_eq!(s.data().error, "offline");
        assert!(!s.data().more, "no pager next to an error");
        let g = s.begin();
        assert!(s.error.is_empty(), "a new load clears the error");
        assert!(s.apply(g, Mode::Replace, Ok(page(10, 5))));
        assert_eq!(s.posts.len(), 5);
    }

    #[test]
    fn a_post_shows_at_once_and_is_replaced_by_the_one_engage_answers() {
        let mut s = State::default();
        let g = s.open(1);
        assert!(s.apply(g, Mode::Replace, Ok(page(10, 2))));
        let temp = s.add_post("Me", "Hello all").unwrap();
        let d = s.data();
        assert_eq!(d.posts.len(), 3);
        assert_eq!(d.posts[0].text, "Hello all");
        assert_eq!(d.posts[0].sender, "Me");
        assert!(d.posts[0].pending, "drawn as posting");
        assert!(!d.posts[1].pending);
        let mut real = fake_post(50, 50, None, "Hello all");
        real.sender_name = "Me".into();
        assert!(s.settle(temp, Ok(vec![real])).is_ok());
        let d = s.data();
        assert_eq!(
            d.posts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["50", "11", "10"]
        );
        assert!(d.posts.iter().all(|p| !p.pending));
        assert_eq!(
            s.oldest(),
            Some(10),
            "the pager still starts below the real posts"
        );
    }

    #[test]
    fn a_failed_post_is_taken_back_with_a_notice() {
        let mut s = State::default();
        let g = s.open(1);
        assert!(s.apply(g, Mode::Replace, Ok(page(10, 2))));
        let temp = s.add_post("Me", "Hello all").unwrap();
        assert_eq!(
            s.settle(temp, Err("403".into())),
            Err(Undo::Post("Hello all".into()))
        );
        let d = s.data();
        assert_eq!(d.posts.len(), 2, "the post is gone again");
        assert_eq!(d.notice, "Couldn't post: 403");
        // The next write clears the notice.
        s.add_post("Me", "again").unwrap();
        assert_eq!(s.data().notice, "");
    }

    #[test]
    fn nothing_is_posted_without_an_open_community() {
        let mut s = State::default();
        assert_eq!(s.add_post("Me", "hi"), None);
        assert_eq!(s.add_reply("Me", 10, "hi"), None);
        assert_eq!(s.toggle_like(10), None);
    }

    #[test]
    fn a_reply_counts_at_once_and_a_failed_one_is_taken_back() {
        let mut s = State::default();
        let g = s.open(1);
        let mut first = fake_post(10, 10, None, "Hello");
        first.thread_messages = 6;
        assert!(s.apply(
            g,
            Mode::Replace,
            Ok(vec![first, fake_post(9, 9, None, "x")])
        ));
        assert_eq!(s.data().posts[0].replies, 5);
        let temp = s.add_reply("Me", 10, "Thanks").unwrap();
        let d = s.data();
        assert_eq!(d.posts.len(), 2, "a reply is counted, not listed");
        assert_eq!(d.posts[0].replies, 6);
        assert_eq!(
            s.settle(temp, Err("offline".into())),
            Err(Undo::Reply(10, "Thanks".into()))
        );
        assert_eq!(s.data().posts[0].replies, 5);
        assert_eq!(s.data().notice, "Couldn't send the reply: offline");
        // Succeeds: the reply Engage answers takes the pending one's place.
        let temp = s.add_reply("Me", 10, "Thanks").unwrap();
        assert!(
            s.settle(temp, Ok(vec![fake_post(60, 10, Some(10), "Thanks")]))
                .is_ok()
        );
        assert_eq!(s.data().posts[0].replies, 6);
        assert!(s.posts.iter().any(|p| p.id == 60));
        // A thread without statistics counts its loaded replies.
        let mut s = State::default();
        let g = s.open(1);
        assert!(s.apply(g, Mode::Replace, Ok(vec![fake_post(10, 10, None, "Hello")])));
        s.add_reply("Me", 10, "one").unwrap();
        assert_eq!(s.data().posts[0].replies, 1);
        // Not a loaded post: nothing to reply to.
        assert_eq!(s.add_reply("Me", 99, "hi"), None);
    }

    #[test]
    fn answers_to_writes_in_a_community_no_longer_shown_are_dropped() {
        let mut s = State::default();
        let g = s.open(1);
        assert!(s.apply(g, Mode::Replace, Ok(page(10, 2))));
        let temp = s.add_post("Me", "for one").unwrap();
        assert_eq!(s.toggle_like(10), Some(true));
        let g = s.open(2);
        assert!(s.apply(g, Mode::Replace, Ok(page(30, 2))));
        assert!(
            s.settle(temp, Ok(vec![fake_post(50, 50, None, "for one")]))
                .is_ok()
        );
        s.like_done(10, Err("gone".into()));
        let d = s.data();
        assert_eq!(
            d.posts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["31", "30"]
        );
        assert_eq!(d.notice, "");
    }

    #[test]
    fn a_like_shows_at_once_and_flips_back_when_it_fails() {
        let mut s = State::default();
        let g = s.open(1);
        let mut p = fake_post(10, 10, None, "Hello");
        p.likes = 2;
        assert!(s.apply(g, Mode::Replace, Ok(vec![p])));
        assert_eq!(s.toggle_like(10), Some(true));
        assert_eq!(
            (s.data().posts[0].likes, s.data().posts[0].liked),
            (3, true)
        );
        // One change at a time per post.
        assert_eq!(s.toggle_like(10), None);
        s.like_done(10, Err("429".into()));
        assert_eq!(
            (s.data().posts[0].likes, s.data().posts[0].liked),
            (2, false)
        );
        assert_eq!(s.data().notice, "Couldn't change the like: 429");
        assert_eq!(s.toggle_like(10), Some(true));
        s.like_done(10, Ok(()));
        assert_eq!(s.toggle_like(10), Some(false), "now an unlike");
        assert_eq!(s.data().posts[0].likes, 2);
        // A post still being posted cannot be liked yet.
        let temp = s.add_post("Me", "new").unwrap();
        assert_eq!(s.toggle_like(temp), None);
    }

    /// Live, read only: lists the communities and loads one feed page and one older page. Only
    /// counts are printed. Run by hand:
    /// `cargo test -p IronTeams engage_live -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs the signed-in account"]
    async fn engage_live() {
        let paths = session::Paths::new().unwrap();
        let cfg = paths.load_config().unwrap();
        let mut sess = None;
        for _ in 0..4 {
            match session::stored_session(&cfg) {
                Ok(s) => {
                    sess = s;
                    break;
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_secs(5)).await,
            }
        }
        let client = teams_proto::Client::resume(sess.expect("signed in"))
            .await
            .unwrap();
        // Two GETs only: the communities and one feed page.
        let list = client.communities().await.unwrap();
        println!("communities: {}", list.len());
        let Some(first) = list.first() else { return };
        let posts = client.community_feed(first.id, PAGE, None).await.unwrap();
        let roots = posts.iter().filter(|p| p.replied_to_id.is_none()).count();
        println!(
            "posts: {}, first posts: {roots}, replies: {}, with sender name: {}, with plain body: {}, rich only: {}, with thread stats: {}",
            posts.len(),
            posts.len() - roots,
            posts.iter().filter(|p| !p.sender_name.is_empty()).count(),
            posts.iter().filter(|p| !p.text.trim().is_empty()).count(),
            posts
                .iter()
                .filter(|p| p.text.trim().is_empty() && !p.rich.trim().is_empty())
                .count(),
            posts.iter().filter(|p| p.thread_messages > 0).count(),
        );
        let r = rows(&posts);
        println!(
            "rows: {}, with replies: {}, with text: {}",
            r.len(),
            r.iter().filter(|p| p.replies > 0).count(),
            r.iter().filter(|p| !p.text.is_empty()).count()
        );
    }
}
