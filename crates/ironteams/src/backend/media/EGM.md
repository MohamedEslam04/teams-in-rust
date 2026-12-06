# backend/media

## Overview
Engine message-menu extras for chat media, including a second chat next to the open one: a pop-out window, the main window's split pane or the call window's chat panel (`extras.rs`, `call_chat.rs`). The main media engine is `../media.rs`.

Files:
- `extras.rs`: Engine message-menu extras: second chat in the pop-out window or the split pane (open/render/send/close), Share to Outlook draft, and Report this message (unverified, always refuses). The second chat's message box is the full composer: it sends through `Engine::send_from(Some(conv))` and, while it is the box in use (`Cmd::ComposeTo`), every composer path writes to its chat. `split_conv()`, `popout_conv()` and `call_chat_conv()` say which chat each shows (dictation follows its box with them: the split pane's and the call panel's take the words at their cursor).
- `call_chat.rs`: The call window's chat panel (Teams' in-meeting chat): `MediaCmd::CallChat(conv)` opens the running call's chat (`CallManager::running_chat`; any other chat is ignored) as `Second::Call`, `CallChatClose` closes it and marks what it showed as read; `render_call_chat` (run by `render_dirty` with the messages) renders the panel while open, else counts the Chat button's badge (`UnreadBadge`: messages from others, not events or deleted ones, composed after the join less 5 s or after the newest one the panel showed; the newest unread one once as a toast, `toast_text` cut to 120 characters) over the chat's newest 30 messages, and closes the panel when the call ended or moved to another chat. INFO logs `call chat: panel opened/closed` with the chat id shortened (`short_conv`), never a message's text.

## Interface
- `[extras.rs:outlook_draft]` pub(super) fn(sender,place,when,subject,html:&str)->(String,String): HTML-escapes sender/place/when, falls back to "Message from {sender}" for blank subject, prefixes body with a byline paragraph
- `[extras.rs:Second]` pub(super) enum { PopOut, Split, Call }: where a second chat shows (own window, the main window's split pane, the call window's chat panel)
- `[call_chat.rs:UnreadBadge]` pub(crate) struct: `watch(conv, joined_ms) -> bool` (a new chat starts over), `seen(rows)`, `count(rows) -> (usize, Option<Arrival>)`; `[call_chat.rs:Engine::render_call_chat]` pub(in crate::backend) fn(self:&Arc<Self>)
- `[extras.rs:Engine::second_open]` pub(super) async fn(self:&Arc<Self>, conv:&str, to:Second)->anyhow::Result<()>: opens chat in own window or the split pane; channels refused with banner; fetches first page if no local messages and online
- `[extras.rs:Engine::popout_is_open]` pub(in crate::backend) fn(&self)->bool: true when media.popout is Some
- `[extras.rs:Engine::render_popout]` pub(in crate::backend) fn(self:&Arc<Self>): pushes newest <=200 stored messages plus queued outbox rows to the pop-out window
- `[extras.rs:Engine::render_split]` pub(in crate::backend) fn(self:&Arc<Self>): the same for the split pane (media.split)
- `[extras.rs:Engine::render_second_headers]` pub(in crate::backend) fn(self:&Arc<Self>): pushes each second chat's header (`render::header_data`: photo or initials, kind, a 1:1 chat's person and presence) through ui.split_header and ui.popout_header; run when a second chat opens and by `render_dirty` whenever the header, the chat list or the messages changed
- `[extras.rs:Engine::second_rows]` fn(&self,conv)->Vec<MessageRow>: a second chat's rows = newest stored + `view.pending` (sent, waiting for the echo) + outbox, less copies whose server message is stored; `[extras.rs:Engine::second_shows]` true when pop-out/split/call panel shows the chat or it is the running call's chat: `live.rs:on_message` then marks messages even though another chat is open, so the panel and the Chat badge redraw
- `[extras.rs:Engine::popout_send]` pub(super) async fn(self:&Arc<Self>, conv:&str, importance:&str, text:&str)->anyhow::Result<()>: sets the next message's importance ("high" Important, "urgent" Urgent, else Standard) and sends through `send_from(Some(conv), text, "")` (text, that chat's chips, inline images, mentions and app cards; never a reply or an edit)
- `[extras.rs:Engine::second_close]` pub(super) fn(self:&Arc<Self>, to:Second): takes media.popout / media.split, gives the box in use back to the open chat when it was that chat's (`second_box_gone(conv, None)`), and for the split pane calls ui.split_close
- `[extras.rs:Engine::share_to_outlook]` pub(super) async fn(self:&Arc<Self>, id:&str)->anyhow::Result<()>: creates an Outlook mail draft from a message and opens the web link; nothing is sent
- `[extras.rs:Engine::report_message]` pub(super) async fn(self:&Arc<Self>, id:&str)->anyhow::Result<()>: always returns an error (not available yet)

## Invariants
- `[extras.rs:POPOUT_ROWS]` const 200: pop-out window and split pane show at most the newest 200 messages
- `[extras.rs:Engine::second_open]` only non-Channel conversations may be popped out or split; Channel kind returns early with a banner and sets no state
- `[extras.rs:Engine::second_open]` media.popout (media.split) is set before ui.popout_open (ui.split_open) and the render; the network fetch only happens when the store has no messages and offline is false
- `[extras.rs:Engine::render_popout]` / `render_split` no-op when media.popout / media.split is None; store errors are swallowed (unwrap_or_default); build_msgs gets default MsgMarks and empty maps
- `[extras.rs:Engine::popout_send]` empty conv id is a silent no-op; empty text with no chips or cards sends nothing; sends go through the outbox like the open chat's box, and never to the open chat
- `[extras.rs:Engine::second_open]` when the slot showed another chat, a box in use for that chat now writes to the new one (`second_box_gone(old, Some(conv))`), and the new chat's stored draft (without dead image lines) goes into the box (`ui.second_draft`) when it is not empty
- `[extras.rs:Engine::share_to_outlook]` unknown message id returns Ok(()) silently; offline shows a banner and returns Ok without calling the API
- `[extras.rs:Engine::share_to_outlook]` post subject is read from key "s" of reactions_json; missing/invalid JSON gives empty subject
- `[extras.rs:Engine::share_to_outlook]` link is only opened externally if it starts with "https://"; otherwise reports saved to Drafts folder
- `[extras.rs:report_message_unverified]` UNVERIFIED: Teams report call never captured (docs/protocol.md), so it always bails and nothing is sent
- `[extras.rs:escape]` escapes & < > " only (applied to sender, place, when, not to the message html)
- `[extras.rs:Engine::*]` store and media are std Mutexes locked briefly via lock().unwrap(); locks are not held across .await (dropped before client calls)

## Side Effects
- `[extras.rs:Engine::second_open]` sets media.popout or media.split state; calls ui.popout_open or ui.split_open and ui.banner; network client.messages page fetch; store_newest_page writes to the store (records a history gap when a full page lands above a hole, calls store_messages, then keeps the newest message time in kv key `newest_page:<conv>`; sync.rs); marks dirty messages flag
- `[extras.rs:Engine::render_popout]` / `render_split` push message models to the UI via ui.popout_messages / ui.split_messages; reads store
- `[extras.rs:Engine::popout_send]` enqueues outbox items (store write), clears the chat's stored draft, and triggers flush_outbox (network send)
- `[extras.rs:Engine::share_to_outlook]` network call client.create_mail_draft; opens a URL in the system browser via crate::external::open; ui.info/ui.banner notifications

## Verification
- Run: `cargo test -p ironteams`
