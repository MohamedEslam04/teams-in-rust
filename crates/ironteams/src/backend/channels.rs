//! Channel posts like Teams (plan 8.4), files attached from the cloud (8.7) and structured
//! Adaptive Cards (8.8).
//!
//! The Posts tab shows each post as a card like Teams: the post and a summary of its replies
//! ("3 replies from Sara, Omar and others"). The summary (or the Reply field under the card)
//! opens the thread in a panel at the right, which fetches the whole thread. Replies come from
//! the store, which holds the thread once it was opened or came in live. Everything else reuses
//! the chat code: replies go through the outbox like any message.
//!
//! Scrolling to the top of the posts reads older pages of the channel's history from the server
//! (`older_posts`); a page holds replies too, so the next page ends at its oldest message. "Jump to
//! first" (`jump_to_first_post`) reads the whole history back with the chat jump's loop and lands
//! in a window around the first post (docs/designs/conversation-navigation.md).

use super::Engine;
use super::outbox::row_from_outbox;
use super::page_fetch::{Fetched, JumpKind, JumpLog, Outcome, Walk, WalkEnd};
use super::people::NavRetry;
use super::render::MsgMarks;
use super::util::{day_label, post_time, same_day};
use crate::data::{MsgData, Pixels, color_for, initials};
use crate::lists_data::{
    CardCellData, CardChoiceData, CardInputData, CardRowData, PostData, PostThreadData, ReplierData,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use store::{MessageRow, OutboxState};
use teams_proto::cards::bold_each_line;
use teams_proto::chat_card::{
    BANNER_THEMES, Band, InputKind, Kind, Row, Tone, rows_for_attachments,
};
use teams_proto::delivery::{Announcement as Banner, Delivery, Importance};

/// People whose photos the replies summary shows.
const REPLIERS_SHOWN: usize = 3;
/// Pages of history read at most for one scroll to the top, while the pages only hold replies
/// to posts that are already stored.
const OLDER_TRIES: usize = 5;
/// Posts whose threads are fetched when a channel opens, so their cards show the replies.
const PREFETCH_POSTS: usize = 12;
/// Key of the "See new posts at top" choice in the store's key/value table.
const KV_NEWEST_TOP: &str = "posts_newest_top";

/// Commands of the Posts tab (`ChannelStore.command(name, argument)`).
#[derive(Debug, Clone, PartialEq)]
pub enum ChannelCmd {
    /// Open a post's thread in the panel.
    Thread(String),
    CloseThread,
    /// Post id, the importance chosen in the thread's box ("high", "urgent" or "" for standard)
    /// and the reply text.
    Reply(String, String, String),
    Follow(String, bool),
    /// A message id of a post or a reply (from the message menu).
    FollowMessage(String),
    /// `true`: newest posts on top.
    Order(bool),
    Announce(Announcement),
    /// "Jump to first": the channel's first post, reading its whole history.
    JumpFirst,
    /// Show only the posts one person started: "" every post, "me" mine, otherwise their MRI.
    FilterAuthor(String),
}

/// What the composer sends for "Announcement".
#[derive(Debug, Clone, PartialEq)]
pub struct Announcement {
    pub subject: String,
    pub headline: String,
    pub theme: String,
    pub text: String,
}

impl ChannelCmd {
    pub fn parse(name: &str, arg: &str) -> Option<ChannelCmd> {
        let a = arg.split_once('\t').map_or(arg, |(a, _)| a);
        Some(match name {
            "thread" => ChannelCmd::Thread(a.into()),
            "close-thread" => ChannelCmd::CloseThread,
            "reply" => {
                let mut p = arg.splitn(3, '\t');
                ChannelCmd::Reply(
                    p.next()?.into(),
                    p.next().unwrap_or_default().into(),
                    p.next().unwrap_or_default().into(),
                )
            }
            "follow" => ChannelCmd::Follow(a.into(), true),
            "unfollow" => ChannelCmd::Follow(a.into(), false),
            "follow-msg" => ChannelCmd::FollowMessage(a.into()),
            "order" => ChannelCmd::Order(a == "top"),
            "jump-first" => ChannelCmd::JumpFirst,
            "filter-author" => ChannelCmd::FilterAuthor(a.into()),
            "announce" => {
                let mut p = arg.splitn(4, '\t');
                ChannelCmd::Announce(Announcement {
                    subject: p.next()?.into(),
                    headline: p.next()?.into(),
                    theme: p.next()?.into(),
                    text: p.next()?.into(),
                })
            }
            _ => return None,
        })
    }
}

/// The mention box of the thread panel's composer (`PeopleStore` `mention-query` / `mention-pick`
/// name it): what is picked there goes only into the thread's replies.
pub(crate) const THREAD_BOX: &str = "thread";

/// The chat the thread panel's message box writes to: the post's thread,
/// `<channel>;messageid=<root>`. While that box is in use it is `View.compose_to` (as a second
/// chat's box is), so its chips, pasted images, app cards, GIFs, voice messages, video clips, Loop
/// paragraphs, dictation and schedule go to the thread, and `send_from` sends it.
pub(super) fn thread_box_conv(channel: &str, root: &str) -> String {
    format!("{channel};messageid={root}")
}

/// Whether a message box's chat is the thread panel's box: the split pane and the pop-out window
/// show whole chats, never a thread.
pub(super) fn is_thread_box(conv: &str) -> bool {
    conv.contains(";messageid=")
}

/// The chat (or channel) a message box's chat is in: the channel of a thread.
pub(super) fn box_chat(conv: &str) -> &str {
    conv.split(";messageid=").next().unwrap_or(conv)
}

/// Engine state of the Posts tab.
#[derive(Default)]
pub(super) struct State {
    /// The thread open in the panel: the channel and the root post.
    thread: Option<(String, String)>,
    /// Channels whose first post was read: scrolling up asks the server for nothing more.
    history_start: HashSet<String>,
    /// Threads followed or unfollowed in this session (Teams does not tell us at start).
    followed: HashMap<String, bool>,
    newest_top: Option<bool>,
    /// Rows of a window around an older post came in on the side the view's top is on (newer
    /// posts with the newest on top, older ones without): this post, at the view's top, stays
    /// where it is (`keep_post_in_view`).
    keep: Option<String>,
    /// The author filter of the Posts tab and the channel it was set in: it ends when another
    /// channel is shown.
    author_filter: Option<(String, String)>,
}

fn tone(t: Tone) -> &'static str {
    match t {
        Tone::Default => "default",
        Tone::Dark => "dark",
        Tone::Light => "light",
        Tone::Accent => "accent",
        Tone::Good => "good",
        Tone::Warning => "warning",
        Tone::Attention => "attention",
    }
}

fn band(b: Band) -> &'static str {
    match b {
        Band::None => "",
        Band::Emphasis => "emphasis",
        Band::Good => "good",
        Band::Attention => "attention",
        Band::Warning => "warning",
        Band::Accent => "accent",
    }
}

fn kind(k: Kind) -> &'static str {
    match k {
        Kind::Text => "text",
        Kind::Fact => "fact",
        Kind::Columns => "columns",
        Kind::Image => "image",
        Kind::Actions => "actions",
        Kind::Banner => "banner",
        Kind::Input => "input",
    }
}

/// Size of a card image before its pixels are known, then its real size capped for the card.
/// `dims` is the size of the picture decoded before: a card off screen has no pixels but keeps
/// the size it had.
fn image_size(px: &Option<Pixels>, dims: Option<(u32, u32)>) -> (f32, f32) {
    match px.as_ref().map(|p| (p.width(), p.height())).or(dims) {
        Some((w, h)) => {
            let (w, h) = (w as f32, h as f32);
            let scale = (360.0 / w.max(1.0)).min(240.0 / h.max(1.0)).min(1.0);
            (w * scale, h * scale)
        }
        None => (120.0, 80.0),
    }
}

/// Teams leaves out a deleted post that nobody answered; one with replies stays (as "deleted").
fn hidden_post(deleted: bool, replies: usize) -> bool {
    deleted && replies == 0
}

/// The people the replies summary names and shows: everyone who replied, the newest reply's
/// writer first, each once, at most `n`.
fn newest_repliers(replies: &[MessageRow], n: usize) -> Vec<&MessageRow> {
    let mut seen = HashSet::new();
    replies
        .iter()
        .rev()
        .filter(|r| seen.insert(r.sender_mri.as_str()))
        .take(n)
        .collect()
}

/// Whether a post written by `sender` shows under the author filter: "" shows every post, "me"
/// the ones I wrote, anything else the ones of that person (their MRI).
fn post_by(filter: &str, sender: &str, me: &str) -> bool {
    match filter {
        "" => true,
        "me" => sender == me,
        who => sender == who,
    }
}

/// The people of the filter's list: each author once, by name.
fn filter_authors(mut authors: Vec<(String, String)>) -> Vec<(String, String)> {
    authors.sort_by_cached_key(|(mri, name)| (name.to_lowercase(), mri.clone()));
    authors.dedup_by(|a, b| a.0 == b.0);
    authors
}

/// What an older page of a channel's history brought.
#[derive(Debug, PartialEq)]
struct OlderPage {
    /// Posts that were not stored yet (a page can overlap what is stored).
    new_posts: usize,
    /// Where the next older page ends: the page's oldest message, replies included.
    next_before: Option<i64>,
    /// The channel has nothing older.
    at_start: bool,
}

/// Reads an older page: `page` holds each message's id, whether it is a post (not a reply) and
/// its time; `known` the ids already stored; `more` whether the server has an older page.
fn older_page(page: &[(&str, bool, i64)], known: &HashSet<String>, more: bool) -> OlderPage {
    let mut seen = HashSet::new();
    OlderPage {
        new_posts: page
            .iter()
            .filter(|(id, post, _)| *post && !known.contains(*id) && seen.insert(*id))
            .count(),
        next_before: page.iter().map(|m| m.2).min(),
        at_start: page.is_empty() || !more,
    }
}

impl Engine {
    /// The drawn rows of the card of message `id` (`props` is the stored message extras), or
    /// none. What the user did to the card shows: the card a bot answered a button with, and
    /// the values of its inputs (`card_changes`). Pictures are decoded only for a row near the
    /// screen (`near`).
    pub(super) fn card_rows(
        self: &Arc<Self>,
        id: &str,
        props: &Value,
        headline: &str,
        near: bool,
    ) -> Vec<CardRowData> {
        let Some(raw) = props.get("c").and_then(Value::as_str) else {
            return Vec::new();
        };
        let Ok(stored) = serde_json::from_str::<Value>(raw) else {
            return Vec::new();
        };
        let changes = self.card_changes(id, raw);
        let attachments = changes.attachments.unwrap_or(stored);
        rows_for_attachments(&attachments, headline)
            .into_iter()
            .map(|r| self.card_row(r, near, &changes.values))
            .collect()
    }

    /// One row of a drawn card; `values` are the values the user gave the card's inputs.
    pub(super) fn card_row(
        self: &Arc<Self>,
        r: Row,
        near: bool,
        values: &HashMap<String, String>,
    ) -> CardRowData {
        let pixels = (near && r.kind == Kind::Image && !r.image.is_empty())
            .then(|| self.inline_image(&r.image))
            .flatten();
        let (image_w, image_h) = if r.kind == Kind::Image {
            image_size(&pixels, self.image_dims(&r.image))
        } else {
            (0.0, 0.0)
        };
        let input = r.input.as_ref().map(|i| {
            let value = values.get(&i.id).unwrap_or(&i.value);
            let on = i.selected(value);
            CardInputData {
                id: i.id.clone(),
                placeholder: i.placeholder.clone(),
                value: value.clone(),
                multi: i.multi,
                multiline: i.multiline,
                choices: i
                    .choices
                    .iter()
                    .zip(on.into_iter().chain(std::iter::repeat(false)))
                    .map(|(c, on)| CardChoiceData {
                        title: c.title.clone(),
                        on,
                    })
                    .collect(),
            }
        });
        CardRowData {
            kind: match r.input.as_ref().map(|i| i.kind) {
                Some(InputKind::Text) => "text-input",
                Some(InputKind::Choice) => "choice",
                Some(InputKind::Toggle) => "toggle",
                None => kind(r.kind),
            },
            // Markdown has no font weight, so bold text is marked up.
            // A bold span over several lines is closed on each line (`bold_each_line`).
            text: bold_each_line(
                &if r.bold && r.kind == Kind::Text && !r.text.contains("**") {
                    format!("**{}**", r.text)
                } else {
                    r.text
                },
            ),
            label: r.label,
            size: f32::from(r.size),
            bold: r.bold,
            subtle: r.subtle,
            tone: tone(r.tone),
            band: band(r.band),
            cells: r
                .cells
                .into_iter()
                .map(|c| CardCellData {
                    pixels: c
                        .image
                        .as_deref()
                        .filter(|_| near)
                        .and_then(|u| self.inline_image(u)),
                    pixels_dark: c
                        .image_dark
                        .as_deref()
                        .filter(|_| near)
                        .and_then(|u| self.inline_image(u)),
                    image_px: f32::from(c.image_px),
                    text: bold_each_line(&if c.bold && !c.text.contains("**") {
                        format!("**{}**", c.text)
                    } else {
                        c.text
                    }),
                    stretch: c.stretch,
                    size: f32::from(c.size),
                    bold: c.bold,
                    tone: tone(c.tone),
                })
                .collect(),
            buttons: r
                .buttons
                .into_iter()
                .map(|b| (b.title, b.url.unwrap_or_default(), b.action.is_some()))
                .collect(),
            input,
            pixels,
            image_w,
            image_h,
        }
    }

    pub(super) fn newest_top(&self) -> bool {
        let mut st = self.channels.lock().unwrap();
        *st.newest_top.get_or_insert_with(|| {
            self.store
                .lock()
                .unwrap()
                .get_kv(KV_NEWEST_TOP)
                .ok()
                .flatten()
                .as_deref()
                == Some("1")
        })
    }

    /// Builds and pushes the post cards of the open channel, and the thread open in the panel.
    /// `rows` are the root posts and `out` their view data, in the same order. `land`: a jump
    /// landed on this post, which the list scrolls to.
    pub(super) fn render_posts(
        self: &Arc<Self>,
        conv: &str,
        rows: &[MessageRow],
        out: &[MsgData],
        land: Option<&str>,
    ) {
        let newest_top = self.newest_top();
        let (followed, filter) = {
            let mut st = self.channels.lock().unwrap();
            // The filter belongs to the channel it was set in.
            if st.author_filter.as_ref().is_some_and(|(c, _)| c != conv) {
                st.author_filter = None;
            }
            let filter = st.author_filter.as_ref().map(|(_, f)| f.clone());
            (st.followed.clone(), filter.unwrap_or_default())
        };
        let roots: Vec<&MessageRow> = rows
            .iter()
            .filter(|r| !r.message_type.starts_with("Control/"))
            .collect();
        let mut posts: Vec<(i64, PostData)> = Vec::with_capacity(roots.len());
        // Who wrote the posts loaded (before the filter), for the filter's list. I am not in it:
        // "My posts" is mine.
        let mut authors: Vec<(String, String)> = Vec::new();
        // Thread activity (renames, settings, archiving) is not a post: no card, no Reply.
        for (root, data) in roots
            .iter()
            .zip(out)
            .filter(|(r, _)| !r.message_type.starts_with("ThreadActivity/"))
        {
            let replies = {
                let st = self.store.lock().unwrap();
                let mut replies = st.thread_replies(&root.id, 500).unwrap_or_default();
                let target = format!("{conv};messageid={}", root.id);
                replies.extend(
                    st.outbox_for(&target)
                        .unwrap_or_default()
                        .iter()
                        .map(|i| row_from_outbox(i, &self.me, &self.my_name)),
                );
                replies
            };
            if hidden_post(root.deleted, replies.len()) {
                continue;
            }
            if root.sender_mri != self.me && !authors.iter().any(|(m, _)| *m == root.sender_mri) {
                authors.push((root.sender_mri.clone(), self.sender_name(root)));
            }
            // Filtered here, not hidden in the list: the list pages by the cards it holds.
            if !post_by(&filter, &root.sender_mri, &self.me) {
                continue;
            }
            // The card draws its own day divider; inside it the post shows who wrote it.
            let mut post = data.clone();
            post.day = String::new();
            post.show_header = true;
            post.time = post_time(root.compose_ms);
            let repliers = newest_repliers(&replies, REPLIERS_SHOWN)
                .into_iter()
                .map(|r| self.replier(r))
                .collect();
            posts.push((
                root.compose_ms,
                PostData {
                    post,
                    day: String::new(),
                    reply_count: replies.len() as i32,
                    repliers,
                    following: followed.get(&root.id).copied().unwrap_or(false),
                },
            ));
        }
        if newest_top {
            posts.reverse();
        }
        // A day divider above the first post of each day, in the order the cards are shown.
        let mut prev: Option<i64> = None;
        for (ms, p) in &mut posts {
            if prev.is_none_or(|before| !same_day(before, *ms)) {
                p.day = day_label(*ms);
            }
            prev = Some(*ms);
        }
        let land = land.and_then(|id| posts.iter().position(|(_, p)| p.post.id == id));
        // Rows of a window around an older post came in above the view: the post at its top
        // stays where it was (`keep`). Older posts were added above: the post that was first
        // stays where it was. With the newest posts on top they are added below, which moves
        // nothing. A jump's landing scrolls on its own.
        let keep = self.channels.lock().unwrap().keep.take();
        let anchor = if land.is_some() {
            None
        } else {
            let older = (!newest_top)
                .then(|| self.view.lock().unwrap().older_anchor.clone())
                .flatten();
            keep.or(older)
                .and_then(|id| posts.iter().position(|(_, p)| p.post.id == id))
        };
        let authors = filter_authors(authors);
        let filter_name = match filter.as_str() {
            "" | "me" => String::new(),
            who => authors
                .iter()
                .find(|(m, _)| m == who)
                .map(|(_, n)| n.clone())
                .or_else(|| {
                    let u = self.store.lock().unwrap().user(who).ok().flatten();
                    u.map(|u| u.display_name)
                })
                .unwrap_or_default(),
        };
        self.ui.post_filter(filter, filter_name, authors);
        self.ui.posts(
            posts.into_iter().map(|(_, p)| p).collect(),
            newest_top,
            anchor,
        );
        if let Some(i) = land {
            self.ui.posts_land(i);
        }
        self.render_post_thread(conv);
    }

    /// A chat is open: the Posts tab's author filter ends, so a channel opens unfiltered again.
    pub(super) fn clear_author_filter(&self) {
        self.channels.lock().unwrap().author_filter = None;
    }

    /// The name a message carries, or the directory's when it has none.
    fn sender_name(&self, r: &MessageRow) -> String {
        if r.sender_name.is_empty() {
            self.store
                .lock()
                .unwrap()
                .user(&r.sender_mri)
                .ok()
                .flatten()
                .map(|u| u.display_name)
                .unwrap_or_default()
        } else {
            r.sender_name.clone()
        }
    }

    /// Name and photo of someone who replied.
    fn replier(self: &Arc<Self>, r: &MessageRow) -> ReplierData {
        let name = self.sender_name(r);
        ReplierData {
            initials: initials(&name),
            color: color_for(&r.sender_mri),
            avatar: self.avatar(&r.sender_mri),
            name,
        }
    }

    /// Pushes the thread open in the panel: its post and the replies as chat rows (the ones
    /// still in the outbox last).
    fn render_post_thread(self: &Arc<Self>, conv: &str) {
        let root = match &self.channels.lock().unwrap().thread {
            Some((c, r)) if c == conv => r.clone(),
            _ => return,
        };
        let (post, replies, failed) = {
            let st = self.store.lock().unwrap();
            let Some(post) = st.message(&root).ok().flatten() else {
                return;
            };
            let mut replies = st.thread_replies(&root, 500).unwrap_or_default();
            let mut failed = HashSet::new();
            for item in st
                .outbox_for(&format!("{conv};messageid={root}"))
                .unwrap_or_default()
            {
                let row = row_from_outbox(&item, &self.me, &self.my_name);
                if item.state == OutboxState::Failed {
                    failed.insert(row.id.clone());
                }
                replies.push(row);
            }
            (post, replies, failed)
        };
        let thread = Some(root.clone());
        let marks = MsgMarks {
            failed: Some(&failed),
            ..MsgMarks::default()
        };
        let Some(mut post_data) = self
            .build_msgs(
                std::slice::from_ref(&post),
                false,
                &thread,
                &HashMap::new(),
                &marks,
            )
            .into_iter()
            .next()
        else {
            return;
        };
        post_data.day = String::new();
        post_data.show_header = true;
        post_data.time = post_time(post.compose_ms);
        let times: HashMap<&str, i64> = replies
            .iter()
            .map(|r| (r.id.as_str(), r.compose_ms))
            .collect();
        let mut reply_data = self.build_msgs(&replies, false, &thread, &HashMap::new(), &marks);
        for r in &mut reply_data {
            if let Some(ms) = times.get(r.id.as_str()) {
                r.time = post_time(*ms);
            }
        }
        // The first reply names its day only when the post is from another day.
        if let (Some(first), Some(r)) = (reply_data.first_mut(), replies.first())
            && same_day(post.compose_ms, r.compose_ms)
        {
            first.day = String::new();
        }
        self.ui.post_thread(PostThreadData {
            post: post_data,
            replies: reply_data,
        });
    }

    /// Fetches the threads of the newest posts of a channel in the background (the history page
    /// only holds some replies), so the post cards show them.
    pub(super) fn prefetch_threads(self: &Arc<Self>, conv: &str) {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let roots: Vec<String> = {
            let st = self.store.lock().unwrap();
            if !st
                .conversation(conv)
                .ok()
                .flatten()
                .is_some_and(|c| c.kind == store::ConvKind::Channel)
            {
                return;
            }
            st.messages_before(conv, None, PREFETCH_POSTS)
                .unwrap_or_default()
                .into_iter()
                .rev()
                .map(|r| r.id)
                .collect()
        };
        let (e, conv) = (self.clone(), conv.to_string());
        tokio::spawn(async move {
            for root in roots {
                // Stop when the user left the channel.
                if e.view.lock().unwrap().current.as_deref() != Some(conv.as_str()) {
                    break;
                }
                let thread = format!("{conv};messageid={root}");
                if let Ok(page) = e.client.messages(&thread, None, 50).await {
                    let replies: Vec<_> =
                        page.messages.into_iter().filter(|m| m.id != root).collect();
                    e.store_messages(&replies, Some(&root));
                    e.mark(|d| d.messages = true);
                }
            }
        });
    }

    pub(super) async fn channel_cmd(self: &Arc<Self>, cmd: ChannelCmd) -> anyhow::Result<()> {
        match cmd {
            ChannelCmd::Thread(root) => self.open_post_thread(&root).await,
            ChannelCmd::CloseThread => {
                self.thread_panel_left();
                Ok(())
            }
            ChannelCmd::Reply(root, importance, text) => {
                self.reply_in_thread(&root, &importance, text).await
            }
            ChannelCmd::Follow(root, on) => self.follow_thread(&root, on).await,
            ChannelCmd::FollowMessage(id) => {
                let Some(row) = self.store.lock().unwrap().message(&id)? else {
                    return Ok(());
                };
                let root = row.parent_id.unwrap_or(row.id);
                let on = !self
                    .channels
                    .lock()
                    .unwrap()
                    .followed
                    .get(&root)
                    .copied()
                    .unwrap_or(false);
                self.follow_thread(&root, on).await
            }
            ChannelCmd::Order(top) => {
                self.channels.lock().unwrap().newest_top = Some(top);
                self.store
                    .lock()
                    .unwrap()
                    .set_kv(KV_NEWEST_TOP, if top { "1" } else { "0" })?;
                self.mark(|d| {
                    d.messages = true;
                    d.scroll = true;
                });
                Ok(())
            }
            ChannelCmd::Announce(a) => self.announce(a).await,
            ChannelCmd::JumpFirst => self.jump_to_first_post().await,
            ChannelCmd::FilterAuthor(who) => {
                let Some(conv) = self.view.lock().unwrap().current.clone() else {
                    return Ok(());
                };
                let who = if who == self.me { "me".into() } else { who };
                self.channels.lock().unwrap().author_filter =
                    (!who.is_empty()).then_some((conv, who));
                self.mark(|d| {
                    d.messages = true;
                    d.scroll = true;
                });
                Ok(())
            }
        }
    }

    /// The post at the view's top stays where it is when the next render brings rows of a window
    /// around an older post above it (`render_posts`).
    pub(super) fn keep_post_in_view(&self, id: String) {
        self.channels.lock().unwrap().keep = Some(id);
    }

    /// "Jump to first" in the Posts tab: reads the open channel's history back to its start with
    /// the chat jump's loop (`Engine::walk_back`, each page read with `Engine::fetch_page`), then
    /// lands on its first post in a window around it and highlights it. The loading line, Stop,
    /// the error line and Retry are the chat jump's.
    pub(super) async fn jump_to_first_post(self: &Arc<Self>) -> anyhow::Result<()> {
        let conv = self.view.lock().unwrap().current.clone();
        let Some(conv) = conv.filter(|c| self.is_channel(c)) else {
            return Ok(());
        };
        let offline = self.offline.load(std::sync::atomic::Ordering::Relaxed);
        let conv_ref = conv.as_str();
        self.jump_to_first_post_with(conv_ref, offline, move |before, seq| {
            self.fetch_page(conv_ref, before, seq)
        })
        .await
    }

    /// [`Self::jump_to_first_post`] with its pages from `fetch` (before, jump number), which tests
    /// script. Unlike `older_posts` it has no page limit: a page that holds only replies does not
    /// end it, only the start of the history does (or Stop, a newer jump, another chat, a page
    /// that still fails after its retries). Offline, or with the start already read, what is
    /// stored is all there is.
    pub(super) async fn jump_to_first_post_with<F, FF>(
        self: &Arc<Self>,
        conv: &str,
        offline: bool,
        mut fetch: F,
    ) -> anyhow::Result<()>
    where
        F: FnMut(i64, u64) -> FF,
        FF: Future<Output = Fetched>,
    {
        let seq = self.begin_nav();
        let log = JumpLog::start(JumpKind::PostsFirst, conv);
        let walk = if offline || self.history_started(conv) {
            let end = if self.nav_live(conv, seq) {
                WalkEnd::Done
            } else {
                WalkEnd::Stopped
            };
            Walk {
                end,
                ..Walk::default()
            }
        } else {
            self.walk_back(conv, seq, |before| fetch(before, seq), |_| false)
                .await
        };
        self.end_nav(seq);
        if !self.walk_ended(conv, seq, &walk, &log, NavRetry::PostsFirst) {
            return Ok(());
        }
        // The walk read to the start of the history: scrolling up asks the server for nothing
        // more, and "Jump to first" has nowhere to go once the first post shows (`push_at_first`).
        if self.history_started(conv) || (!offline && walk.pages > 0) {
            self.channels
                .lock()
                .unwrap()
                .history_start
                .insert(conv.to_string());
            let mut v = self.view.lock().unwrap();
            if v.current.as_deref() == Some(conv) {
                v.older_done = true;
            }
        }
        let found = self.land_on_first_post(conv, seq).await;
        if !found {
            self.ui.info("This channel has no posts yet".into());
        }
        log.end(&walk, Outcome::of_landing(found, self.nav_live(conv, seq)));
        Ok(())
    }

    /// Lands the jump numbered `seq` on the first post of `conv`, after reading the holes in the
    /// cache its window reaches into (a hole read there may hold an earlier post, so the post is
    /// looked up again). False when the channel has no post.
    async fn land_on_first_post(self: &Arc<Self>, conv: &str, seq: u64) -> bool {
        let Some((_, at)) = self.first_post(conv) else {
            return false;
        };
        self.fill_landing_gaps(conv, at).await;
        if !self.nav_live(conv, seq) {
            return true;
        }
        let Some((id, at)) = self.first_post(conv) else {
            return false;
        };
        self.land_on_row(conv, &id, at, true);
        true
    }

    /// The oldest stored post of `conv` that the Posts tab shows as a card (not thread activity,
    /// not a deleted post nobody answered; replies are no posts): its id and compose time.
    fn first_post(&self, conv: &str) -> Option<(String, i64)> {
        let st = self.store.lock().unwrap();
        let rows = st.messages_around(conv, i64::MIN, 0, super::PAGE).ok()?;
        rows.into_iter()
            .find(|r| {
                !r.message_type.starts_with("Control/")
                    && !r.message_type.starts_with("ThreadActivity/")
                    && !hidden_post(r.deleted, st.reply_count(&r.id).unwrap_or(0))
            })
            .map(|r| (r.id, r.compose_ms))
    }

    /// Opens a post's thread in the panel, fetching the replies that are not stored yet.
    async fn open_post_thread(self: &Arc<Self>, root: &str) -> anyhow::Result<()> {
        let Some(conv) = self.view.lock().unwrap().current.clone() else {
            return Ok(());
        };
        let old = self
            .channels
            .lock()
            .unwrap()
            .thread
            .replace((conv.clone(), root.to_string()));
        // Another thread: the box goes with the text the panel drops, and stays the one in use.
        let new = thread_box_conv(&conv, root);
        if let Some((c, r)) = old
            && thread_box_conv(&c, &r) != new
        {
            self.thread_box_gone(&thread_box_conv(&c, &r), Some(new));
        }
        self.mark(|d| d.messages = true);
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        let page = self
            .client
            .messages(&format!("{conv};messageid={root}"), None, 100)
            .await?;
        self.store_messages(
            &page
                .messages
                .into_iter()
                .filter(|m| m.id != root)
                .collect::<Vec<_>>(),
            Some(root),
        );
        self.mark(|d| d.messages = true);
        Ok(())
    }

    /// Reads older pages of a channel's history from the server, before its oldest stored post
    /// (`oldest_post`), until a page brings a post that was not stored yet or the channel's start
    /// is reached. A page also holds replies, so the next one ends at the page's oldest message.
    pub(super) async fn older_posts(self: &Arc<Self>, conv: &str, oldest_post: i64) {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) || self.history_started(conv) {
            return;
        }
        // A page that fails for a moment is asked for again (`Engine::fetch_page`); a jump that
        // begins meanwhile, Stop or another channel ends the wait.
        let seq = self.nav_seq();
        let mut before = oldest_post;
        for _ in 0..OLDER_TRIES {
            let page = match self.fetch_page(conv, before, seq).await {
                Fetched::Page { page, .. } => page,
                Fetched::Stopped => return,
                Fetched::Failed { err, .. } => {
                    tracing::warn!(%err, "reading older posts failed");
                    return;
                }
            };
            let messages: Vec<_> = page
                .messages
                .iter()
                .filter(|m| !m.message_type.starts_with("Control/"))
                .collect();
            let known: HashSet<String> = {
                let st = self.store.lock().unwrap();
                messages
                    .iter()
                    .filter(|m| st.message(&m.id).ok().flatten().is_some())
                    .map(|m| m.id.clone())
                    .collect()
            };
            let ids: Vec<(&str, bool, i64)> = messages
                .iter()
                .map(|m| (m.id.as_str(), m.parent_id.is_none(), m.compose_ms))
                .collect();
            let step = older_page(&ids, &known, page.more);
            self.store_messages(&page.messages, None);
            if step.at_start {
                self.channels
                    .lock()
                    .unwrap()
                    .history_start
                    .insert(conv.to_string());
                return;
            }
            match step.next_before {
                Some(next) if step.new_posts == 0 && next < before => before = next,
                _ => return,
            }
        }
    }

    /// Whether the first post of a channel was read already.
    pub(super) fn history_started(&self, conv: &str) -> bool {
        self.channels.lock().unwrap().history_start.contains(conv)
    }

    /// The thread panel's composer: the text goes out as a reply in the post's thread through the
    /// send path of every message box (`send_from`, with the thread as the box's chat): the box's
    /// chips and pasted images, app cards, formatting, the importance chosen in it and the
    /// mentions picked in it ([`THREAD_BOX`]).
    async fn reply_in_thread(
        self: &Arc<Self>,
        root: &str,
        importance: &str,
        text: String,
    ) -> anyhow::Result<()> {
        let Some(conv) = self.view.lock().unwrap().current.clone() else {
            return Ok(());
        };
        self.view.lock().unwrap().importance =
            Importance::from_wire(Some(&Value::String(importance.into())));
        self.send_from(Some(thread_box_conv(&conv, root)), text, String::new())
            .await?;
        self.mark(|d| d.messages = true);
        Ok(())
    }

    /// The thread open in the panel, as its message box's chat ([`thread_box_conv`]).
    pub(super) fn thread_box_open(&self) -> Option<String> {
        let st = self.channels.lock().unwrap();
        st.thread.as_ref().map(|(c, r)| thread_box_conv(c, r))
    }

    /// The thread panel's box of `conv` went away (the panel showed another thread, or it
    /// closed): its chips, pasted images and app cards go with the text the panel drops, and the
    /// box in use is the open chat's again, or follows the panel to `next`.
    pub(super) fn thread_box_gone(self: &Arc<Self>, conv: &str, next: Option<String>) {
        let had = self.view.lock().unwrap().attachments.remove(conv).is_some();
        self.take_composer_cards(conv);
        self.second_box_gone(conv, next);
        if had {
            self.push_attachments();
        }
    }

    /// The thread panel closed, or another conversation opened (the panel was the previous
    /// one's): its box goes ([`Engine::thread_box_gone`]).
    pub(super) fn thread_panel_left(self: &Arc<Self>) {
        let old = self.channels.lock().unwrap().thread.take();
        if let Some((c, r)) = old {
            self.thread_box_gone(&thread_box_conv(&c, &r), None);
        }
    }

    async fn follow_thread(self: &Arc<Self>, root: &str, on: bool) -> anyhow::Result<()> {
        let Some(conv) = self.view.lock().unwrap().current.clone() else {
            return Ok(());
        };
        let was = self
            .channels
            .lock()
            .unwrap()
            .followed
            .insert(root.to_string(), on);
        self.mark(|d| d.messages = true);
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        if let Err(err) = self.client.set_thread_followed(&conv, root, on).await {
            let mut st = self.channels.lock().unwrap();
            match was {
                Some(w) => st.followed.insert(root.to_string(), w),
                None => st.followed.remove(root),
            };
            drop(st);
            self.mark(|d| d.messages = true);
            return Err(err.into());
        }
        self.ui.banner(
            if on {
                "You follow this thread"
            } else {
                "You no longer follow this thread"
            }
            .into(),
        );
        Ok(())
    }

    /// Sends an announcement post (a headline and a colored banner above the post).
    async fn announce(self: &Arc<Self>, a: Announcement) -> anyhow::Result<()> {
        let conv = self.view.lock().unwrap().current.clone();
        let Some(conv) = conv else {
            return Ok(());
        };
        if a.headline.trim().is_empty() {
            self.ui
                .banner("Type a headline for the announcement".into());
            return Ok(());
        }
        if a.text.trim().is_empty() {
            self.ui.banner("Write something under the headline".into());
            return Ok(());
        }
        self.ui.clear_subject();
        let html = render::text_to_teams_html(a.text.trim());
        let theme = BANNER_THEMES
            .iter()
            .find(|(n, _)| *n == a.theme)
            .map_or(0, |(_, i)| *i);
        let announcement = Banner::with_theme(a.headline.trim(), theme)?;
        let subject = a.subject.trim();
        self.client
            .send_message_delivery(
                &conv,
                &html,
                &self.my_name,
                (!subject.is_empty()).then_some(subject),
                &Delivery::Announcement(announcement),
            )
            .await?;
        self.fetch_latest(&conv).await;
        self.mark(|d| {
            d.messages = true;
            d.scroll = true;
        });
        Ok(())
    }

    // ---- attach cloud files (8.7) ----

    /// A file picked in the OneDrive picker ("Attach cloud files") is posted as a file card to the
    /// chat of the message box in use (the open chat, or the split pane's or pop-out's). In a chat
    /// the other members get access first.
    pub(super) async fn attach_cloud_file(
        self: &Arc<Self>,
        drive_id: &str,
        item_id: &str,
        name: &str,
    ) -> anyhow::Result<()> {
        // The chat of the message box the picker was opened from.
        let (target, conv) = {
            let v = self.view.lock().unwrap();
            (
                self.box_target_locked(&v, v.compose_to.as_deref()),
                v.compose_conv(),
            )
        };
        let Some(target) = target else {
            return Ok(());
        };
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            self.ui
                .banner(format!("Demo mode: {name} would be attached"));
            return Ok(());
        }
        self.ui.banner(format!("Attaching {name}…"));
        let cmid = teams_proto::time::now_ms().to_string();
        let sent = self
            .client
            .send_cloud_file_as(&target, drive_id, item_id, &self.my_name, &cmid)
            .await;
        self.ui.banner(String::new());
        sent?;
        // A thread's reply comes with its channel's newest page.
        if let Some(conv) = conv {
            self.fetch_latest(box_chat(&conv)).await;
        }
        self.mark(|d| {
            d.chats = true;
            d.messages = true;
            d.scroll = true;
        });
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn test_followed(&self, root: &str) -> Option<bool> {
        self.channels.lock().unwrap().followed.get(root).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deleted_post_shows_only_when_it_has_replies() {
        assert!(hidden_post(true, 0));
        assert!(!hidden_post(true, 2));
        assert!(!hidden_post(false, 0));
    }

    fn reply(id: &str, from: &str) -> MessageRow {
        MessageRow {
            id: id.into(),
            conversation_id: "19:c@thread.tacv2".into(),
            parent_id: Some("1".into()),
            sender_mri: from.into(),
            sender_name: from.to_uppercase(),
            compose_ms: id.parse().unwrap(),
            edited_ms: None,
            deleted: false,
            message_type: "RichText/Html".into(),
            content_html: String::new(),
            client_message_id: None,
            reactions_json: String::new(),
        }
    }

    #[test]
    fn the_summary_names_each_replier_once_the_newest_first() {
        let replies = [
            reply("10", "a"),
            reply("11", "b"),
            reply("12", "a"),
            reply("13", "c"),
            reply("14", "d"),
        ];
        let names = |n| -> Vec<String> {
            newest_repliers(&replies, n)
                .iter()
                .map(|r| r.sender_name.clone())
                .collect()
        };
        assert_eq!(names(3), ["D", "C", "A"]);
        assert_eq!(names(10), ["D", "C", "A", "B"]);
        assert!(newest_repliers(&[], 3).is_empty());
    }

    #[test]
    fn an_older_page_that_overlaps_the_stored_posts_brings_only_the_new_ones() {
        let known: HashSet<String> = ["300".to_string(), "310".to_string()].into();
        // Two stored posts, a reply to one of them, a new post (listed twice) and its reply.
        let page = [
            ("200", true, 200),
            ("205", false, 205),
            ("200", true, 200),
            ("300", true, 300),
            ("305", false, 305),
            ("310", true, 310),
        ];
        assert_eq!(
            older_page(&page, &known, true),
            OlderPage {
                new_posts: 1,
                next_before: Some(200),
                at_start: false
            }
        );
        // Only replies and stored posts: nothing new, the next page ends below this one.
        let replies = [("150", false, 150), ("300", true, 300)];
        assert_eq!(
            older_page(&replies, &known, true),
            OlderPage {
                new_posts: 0,
                next_before: Some(150),
                at_start: false
            }
        );
        // The server has nothing older: the start of the channel.
        assert!(older_page(&[], &known, false).at_start);
        assert!(older_page(&page, &known, false).at_start);
    }

    #[test]
    fn the_author_filter_keeps_the_posts_of_that_person() {
        let me = "8:orgid:me";
        let sara = "8:orgid:sara";
        assert!(post_by("", sara, me), "no filter: every post");
        assert!(post_by("", me, me));
        assert!(post_by("me", me, me));
        assert!(!post_by("me", sara, me));
        assert!(post_by(sara, sara, me));
        assert!(!post_by(sara, me, me));
        assert!(!post_by(sara, "8:orgid:omar", me));
    }

    #[test]
    fn the_filter_lists_each_author_once_by_name() {
        let list = |v: &[(&str, &str)]| {
            filter_authors(
                v.iter()
                    .map(|(m, n)| (m.to_string(), n.to_string()))
                    .collect(),
            )
        };
        assert_eq!(
            list(&[
                ("m2", "sara"),
                ("m1", "Omar"),
                ("m2", "sara"),
                ("m3", "Ahmed")
            ]),
            vec![
                ("m3".to_string(), "Ahmed".to_string()),
                ("m1".to_string(), "Omar".to_string()),
                ("m2".to_string(), "sara".to_string()),
            ]
        );
    }

    #[test]
    fn parses_commands() {
        assert_eq!(
            ChannelCmd::parse("thread", "1700"),
            Some(ChannelCmd::Thread("1700".into()))
        );
        assert_eq!(
            ChannelCmd::parse("close-thread", ""),
            Some(ChannelCmd::CloseThread)
        );
        assert_eq!(
            ChannelCmd::parse("reply", "1700\turgent\thello\tthere"),
            Some(ChannelCmd::Reply(
                "1700".into(),
                "urgent".into(),
                "hello\tthere".into()
            ))
        );
        assert_eq!(
            ChannelCmd::parse("unfollow", "1700"),
            Some(ChannelCmd::Follow("1700".into(), false))
        );
        assert_eq!(
            ChannelCmd::parse("order", "top"),
            Some(ChannelCmd::Order(true))
        );
        assert_eq!(
            ChannelCmd::parse("order", "bottom"),
            Some(ChannelCmd::Order(false))
        );
        // The text of an announcement may hold tabs: only the first three splits count.
        assert_eq!(
            ChannelCmd::parse("announce", "Subject\tBig news\tgreen\tline\twith tab"),
            Some(ChannelCmd::Announce(Announcement {
                subject: "Subject".into(),
                headline: "Big news".into(),
                theme: "green".into(),
                text: "line\twith tab".into(),
            }))
        );
        assert_eq!(
            ChannelCmd::parse("jump-first", ""),
            Some(ChannelCmd::JumpFirst)
        );
        assert_eq!(
            ChannelCmd::parse("filter-author", "me"),
            Some(ChannelCmd::FilterAuthor("me".into()))
        );
        assert_eq!(
            ChannelCmd::parse("filter-author", ""),
            Some(ChannelCmd::FilterAuthor("".into()))
        );
        assert_eq!(ChannelCmd::parse("announce", "only"), None);
        assert_eq!(ChannelCmd::parse("nope", ""), None);
    }

    #[test]
    fn card_enums_map_to_the_names_the_ui_uses() {
        assert_eq!(kind(Kind::Columns), "columns");
        assert_eq!(band(Band::None), "");
        assert_eq!(band(Band::Attention), "attention");
        assert_eq!(tone(Tone::Warning), "warning");
    }

    #[test]
    fn card_images_start_small_and_are_capped_when_decoded() {
        assert_eq!(image_size(&None, None), (120.0, 80.0));
        let big = Pixels::new(720, 480);
        let (w, h) = image_size(&Some(big), None);
        assert!(w <= 360.0 && h <= 240.0, "{w}x{h}");
    }

    #[test]
    fn a_card_image_without_pixels_keeps_the_size_it_was_decoded_at() {
        let shown = image_size(&Some(Pixels::new(720, 480)), None);
        assert_eq!(image_size(&None, Some((720, 480))), shown);
    }
}

/// "Jump to first" in the Posts tab and the window around the first post, on an engine whose
/// pages come from scripted fetches (docs/designs/conversation-navigation.md).
#[cfg(test)]
mod jump_tests {
    use super::*;
    use crate::backend::{Cmd, PAGE, PeopleCmd, WINDOW_ROWS, Window};
    use slint::{ComponentHandle, Model};
    use std::cell::RefCell;
    use std::ops::Range;
    use std::sync::atomic::Ordering;
    use store::{ConvKind, ConversationRow};
    use teams_proto::chatsvc::HistoryPage;
    use teams_proto::model::Message;

    const CH: &str = "19:alerts@thread.tacv2";

    fn message(v: serde_json::Value) -> Message {
        teams_proto::model::message_from_json(&v, CH).unwrap()
    }

    /// A post composed at `ms` (its id is its time).
    fn post(ms: i64) -> Message {
        message(serde_json::json!({
            "id": ms.to_string(),
            "messagetype": "RichText/Html",
            "content": "<p>alert</p>",
        }))
    }

    /// A reply composed at `ms` to the post composed at `root`.
    fn reply(ms: i64, root: i64) -> Message {
        message(serde_json::json!({
            "id": ms.to_string(),
            "messagetype": "RichText/Html",
            "content": "<p>ack</p>",
            "properties": {"parentMessageId": root.to_string()},
        }))
    }

    fn posts(ms: Range<i64>) -> Vec<Message> {
        ms.map(post).collect()
    }

    fn page(messages: Vec<Message>, more: bool) -> Fetched {
        Fetched::Page {
            page: HistoryPage { messages, more },
            retries: 0,
        }
    }

    /// A page that still failed after its retries.
    fn failed() -> Fetched {
        Fetched::Failed {
            err: teams_proto::Error::status("messages", 503, ""),
            attempts: 4,
        }
    }

    /// The pages of a long alerts channel before its newest page (posts 5000..5060): a page of
    /// replies only on the way, then the start at post 4700. 310 posts in all.
    fn the_whole_history() -> Vec<(i64, Fetched)> {
        vec![
            (5000, page(posts(4940..5000), true)),
            // Replies only: the oldest stored post stays, the next page ends before the replies.
            (
                4940,
                page((4890..4940).map(|ms| reply(ms, 4950)).collect(), true),
            ),
            (4890, page(posts(4830..4890), true)),
            (4830, page(posts(4770..4830), true)),
            (4770, page(posts(4710..4770), true)),
            (4710, page(posts(4700..4710), false)),
        ]
    }

    struct Channel {
        app: crate::AppWindow,
        e: Arc<Engine>,
        rt: tokio::runtime::Runtime,
    }

    /// The alerts channel open on its Posts tab, with its newest page (posts 5000..5060) stored.
    /// The engine has no network: the pages of a jump come from its script.
    fn open() -> Channel {
        let app = crate::ui_tests::new_window();
        let ui = crate::ui_api::UiHandle::new(app.as_weak());
        let store = store::Store::open_in_memory().unwrap();
        store
            .upsert_conversation(&ConversationRow {
                id: CH.into(),
                kind: ConvKind::Channel,
                title: "Alerts".into(),
                team_id: Some("team".into()),
                team_name: Some("Ops".into()),
                last_activity_ms: 1,
                last_preview: String::new(),
                unread: false,
                favorite: false,
                read_horizon_ms: 0,
            })
            .unwrap();
        let e = Engine::new(
            teams_proto::Client::offline("test").unwrap(),
            store,
            session::Config::default(),
            ui,
            "8:me".into(),
            "Me".into(),
        );
        e.offline.store(true, Ordering::Relaxed);
        e.store_messages(&posts(5000..5060), None);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let c = Channel { app, e, rt };
        c.run(Cmd::SelectChannel(CH.into(), "Ops › Alerts".into()));
        c
    }

    /// [`open`], then "Jump to first" read the whole history and landed on post 4700.
    fn jumped() -> Channel {
        let c = open();
        c.jump(the_whole_history(), None);
        assert_eq!(c.post_ids()[0], "4700");
        c
    }

    impl Channel {
        fn run(&self, cmd: Cmd) {
            self.rt.block_on(async {
                self.e.clone().handle(cmd).await;
                self.e.render_dirty();
            });
        }

        /// Runs the Posts jump with its pages from `script` (the `before` each must be asked
        /// with, and the answer); returns the `before`s asked. At `stop_at` the user presses Stop
        /// while that page is read.
        fn jump(&self, script: Vec<(i64, Fetched)>, stop_at: Option<i64>) -> Vec<i64> {
            let script = RefCell::new(script.into_iter());
            let asked = RefCell::new(vec![]);
            self.rt.block_on(async {
                self.e
                    .jump_to_first_post_with(CH, false, |before, _seq| {
                        asked.borrow_mut().push(before);
                        let (expected, answer) = script
                            .borrow_mut()
                            .next()
                            .unwrap_or_else(|| panic!("no page scripted before {before}"));
                        assert_eq!(before, expected, "the page asked for");
                        if stop_at == Some(before) {
                            // What Stop on the loading line does (`PeopleCmd::NavStop`).
                            self.e.begin_nav();
                        }
                        std::future::ready(answer)
                    })
                    .await
                    .unwrap();
                self.e.render_dirty();
            });
            asked.into_inner()
        }

        fn cs(&self) -> crate::ChannelStore<'_> {
            self.app.global::<crate::ChannelStore>()
        }

        /// The ids of the post cards, in the order the list shows them.
        fn post_ids(&self) -> Vec<String> {
            self.cs()
                .get_posts()
                .iter()
                .map(|p| p.post.id.to_string())
                .collect()
        }

        fn flashed(&self) -> Vec<String> {
            self.cs()
                .get_posts()
                .iter()
                .filter(|p| p.post.flash)
                .map(|p| p.post.id.to_string())
                .collect()
        }

        /// Where the list was told to land, and how often.
        fn land(&self) -> (i32, i32) {
            (self.cs().get_land_index(), self.cs().get_land_tick())
        }

        fn window(&self) -> Window {
            self.e.view.lock().unwrap().window
        }

        /// Every stored post of the channel, oldest first.
        fn all_posts(&self) -> Vec<String> {
            let rows = self
                .e
                .store
                .lock()
                .unwrap()
                .messages_before(CH, None, usize::MAX);
            rows.unwrap().into_iter().map(|r| r.id).collect()
        }

        fn oldest_stored(&self) -> Option<i64> {
            self.e.store.lock().unwrap().oldest_compose_ms(CH).unwrap()
        }
    }

    #[test]
    fn the_posts_jump_reads_back_past_pages_of_replies_and_lands_on_the_first_post() {
        let c = open();
        let (_, ticks) = c.land();

        let asked = c.jump(the_whole_history(), None);

        assert_eq!(asked, [5000, 4940, 4890, 4830, 4770, 4710]);
        assert!(c.e.history_started(CH), "the start of the channel is known");
        let ids = c.post_ids();
        assert!(ids.len() <= WINDOW_ROWS, "{} posts held", ids.len());
        assert_eq!(ids[0], "4700", "the first post is the first card");
        assert!(
            ids.iter().all(|id| {
                let ms: i64 = id.parse().unwrap();
                !(4890..4940).contains(&ms)
            }),
            "replies are no posts"
        );
        assert!(
            !ids.contains(&"5059".to_string()),
            "the newest post is not loaded with it"
        );
        assert!(c.window().is_anchored(), "a window around the first post");
        assert!(c.app.get_window_anchored());
        assert_eq!(c.flashed(), ["4700"], "the first post is highlighted");
        assert_eq!(c.land(), (0, ticks + 1), "the list scrolls to its card");
        assert!(!c.app.get_loading_older(), "no loading line is left behind");
        assert_eq!(c.app.get_nav_error(), -1);
    }

    #[test]
    fn with_the_newest_posts_on_top_the_first_post_is_the_last_card_and_the_list_lands_there() {
        let c = open();
        c.run(Cmd::Channels(ChannelCmd::Order(true)));
        c.jump(the_whole_history(), None);
        let ids = c.post_ids();
        assert_eq!(ids.last().map(String::as_str), Some("4700"));
        assert_eq!(c.flashed(), ["4700"]);
        assert_eq!(c.land().0 as usize, ids.len() - 1);
    }

    #[test]
    fn a_failing_page_ends_the_posts_jump_with_the_error_line_and_running_it_again_goes_on() {
        let c = open();
        let asked = c.jump(
            vec![(5000, page(posts(4940..5000), true)), (4940, failed())],
            None,
        );
        assert_eq!(asked, [5000, 4940]);
        assert_eq!(
            c.app.get_nav_error(),
            60,
            "the error line says how many messages were read"
        );
        assert!(
            !c.app.get_loading_older(),
            "the loading line gave way to it"
        );
        assert!(!c.e.history_started(CH));
        assert!(!c.window().is_anchored(), "the list stays where it was");
        assert!(c.flashed().is_empty());
        assert_eq!(c.oldest_stored(), Some(4940), "the page read stays stored");

        // Again (Retry): from the oldest stored post, not from the newest.
        let asked = c.jump(vec![(4940, page(posts(4930..4940), false))], None);
        assert_eq!(asked, [4940]);
        assert_eq!(c.app.get_nav_error(), -1, "the error line went");
        assert_eq!(c.post_ids()[0], "4930");
        assert_eq!(c.flashed(), ["4930"]);
        assert!(c.e.history_started(CH));
    }

    #[test]
    fn retry_on_the_error_line_runs_the_posts_jump_again() {
        let c = open();
        c.jump(
            vec![(5000, page(posts(4940..5000), true)), (4940, failed())],
            None,
        );
        assert_eq!(c.app.get_nav_error(), 60);

        // The engine has no network now: the jump lands on what is stored.
        c.run(Cmd::People(PeopleCmd::NavRetry));

        assert_eq!(c.app.get_nav_error(), -1);
        assert_eq!(
            c.flashed(),
            ["4940"],
            "the Posts jump ran: its first stored post"
        );
        assert_eq!(c.post_ids()[0], "4940");
    }

    #[test]
    fn stop_ends_the_posts_jump_quietly_and_keeps_the_pages_read() {
        let c = open();
        let asked = c.jump(
            vec![
                (5000, page(posts(4940..5000), true)),
                (4940, page(posts(4880..4940), true)),
            ],
            Some(4940),
        );
        assert_eq!(asked, [5000, 4940], "nothing is asked after the stop");
        assert_eq!(c.app.get_nav_error(), -1, "no error line");
        assert!(!c.app.get_loading_older(), "the loading line went");
        assert!(c.flashed().is_empty(), "no landing");
        assert!(!c.window().is_anchored(), "the list stays where it was");
        assert!(!c.e.history_started(CH));
        assert_eq!(
            c.oldest_stored(),
            Some(4940),
            "the page read before the stop stays stored, the one after is dropped"
        );
    }

    #[test]
    fn newer_posts_slide_the_window_within_its_budget_back_to_the_newest_posts() {
        let c = jumped();
        let all = c.all_posts();
        assert_eq!(all.len(), 310);
        let mut start = 0;
        let mut steps = 0;
        while c.window().is_anchored() {
            c.run(Cmd::LoadNewer);
            steps += 1;
            assert!(steps < 20, "the window reaches the newest posts");
            let ids = c.post_ids();
            assert!(
                ids.len() <= WINDOW_ROWS,
                "step {steps}: {} posts",
                ids.len()
            );
            let at = all
                .iter()
                .position(|id| *id == ids[0])
                .expect("a stored post");
            assert_eq!(
                ids.as_slice(),
                &all[at..at + ids.len()],
                "step {steps}: a run of the channel's posts"
            );
            assert!(at >= start, "step {steps}: the window only moves newer");
            start = at;
        }
        assert!(steps > 1, "it took more than one step ({steps})");
        assert_eq!(c.post_ids().last().map(String::as_str), Some("5059"));
        assert!(!c.app.get_window_anchored());
    }

    #[test]
    fn the_post_at_the_top_of_the_view_stays_there_when_the_window_slides() {
        for newest_top in [true, false] {
            let c = jumped();
            c.run(Cmd::Channels(ChannelCmd::Order(newest_top)));
            let ids = c.post_ids();
            let top = ids[if newest_top { 0 } else { 100 }].clone();
            let below = ids[if newest_top { 3 } else { 103 }].clone();
            c.run(Cmd::RowsShown(top.clone(), below));
            let tick = c.cs().get_anchor_tick();

            c.run(Cmd::LoadNewer);

            let ids = c.post_ids();
            assert_eq!(
                c.cs().get_anchor_tick(),
                tick + 1,
                "newest on top: {newest_top}"
            );
            let i = c.cs().get_anchor_index() as usize;
            assert_eq!(
                ids[i], top,
                "newest on top: {newest_top}: the post at the top stays there"
            );
            if newest_top {
                assert_eq!(i, PAGE, "the newer posts came in above it");
            } else {
                assert!(i < 100, "the oldest posts above it went");
            }
        }
    }

    #[test]
    fn jump_to_newest_in_the_posts_tab_goes_back_to_the_newest_page_at_once() {
        let c = jumped();
        assert!(c.app.get_window_anchored());

        c.run(Cmd::JumpNewest);

        assert!(!c.window().is_anchored());
        assert!(!c.app.get_window_anchored());
        let ids = c.post_ids();
        assert_eq!(ids.len(), PAGE, "the newest page, nothing in between");
        assert_eq!(ids.last().map(String::as_str), Some("5059"));
    }

    #[test]
    fn at_first_holds_when_the_first_post_shows_at_its_end_of_the_list_in_either_order() {
        let c = open();
        let ids = c.post_ids();
        c.run(Cmd::RowsShown(ids[0].clone(), ids[4].clone()));
        assert!(
            !c.app.get_at_first(),
            "the newest page does not start the channel"
        );

        c.jump(the_whole_history(), None);
        let ids = c.post_ids();
        c.run(Cmd::RowsShown("4700".into(), ids[4].clone()));
        assert!(c.app.get_at_first(), "the first post is the top card");
        c.run(Cmd::RowsShown(ids[3].clone(), ids[8].clone()));
        assert!(!c.app.get_at_first(), "scrolled away from it");

        // With the newest posts on top the first post is the bottom card.
        c.run(Cmd::Channels(ChannelCmd::Order(true)));
        let ids = c.post_ids();
        let n = ids.len();
        c.run(Cmd::RowsShown(ids[n - 5].clone(), "4700".into()));
        assert!(c.app.get_at_first(), "the first post is the bottom card");
        c.run(Cmd::RowsShown(ids[n - 9].clone(), ids[n - 4].clone()));
        assert!(!c.app.get_at_first(), "scrolled away from it");
        c.run(Cmd::RowsShown(ids[n - 5].clone(), "4700".into()));
        assert!(c.app.get_at_first());

        c.run(Cmd::JumpNewest);
        assert!(!c.app.get_at_first(), "back at the newest page");
    }

    #[test]
    fn a_jump_in_a_channel_lands_in_a_window_around_its_target_like_a_chat() {
        let c = open();
        c.e.store_messages(&posts(4000..5000), None);
        assert_eq!(
            c.e.landing_window(CH, 4500).0,
            Window::Anchored {
                anchor_ms: 4500,
                before: 20,
                after: WINDOW_ROWS - 20,
            },
            "the rows around the target, not every post down to it from the newest"
        );
    }
}
