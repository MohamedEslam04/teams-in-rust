# backend/people

## Overview
People and conversation features: `PeopleCmd` dispatch, new chat pane, add-people search, group management helpers, mention candidates and team tags, pinned messages and read receipts, with pure planning helpers in `pure.rs`.

Files:
- `commands.rs`: Engine::people_cmd dispatcher for PeopleCmd, chat-open reset/loader (also stops a running jump and drops a failed jump's error line), member/name/PersonData helpers, receipt-poll startup (paused while the main window is hidden)
- `members.rs`: Guest/standing lookup, add-people search/pick (optimistic, with the history choice), group_from_direct, leave group, profile card build and fill (profile_in)
- `group_edit.rs`: remove a person, group photo set/remove/read (`group_photo_px`, `group_photo_tiles`), roster read-back (`read_back_roster`, `read_back_topic`), `members_ui` / `presence_in_members` (the participants list's dots), pure `reconciled`, `hex_encode/hex_decode`; every change shows at once and rolls back with a banner when Teams refuses
- `mention_flow.rs`: @mention candidate query/picker state, team tags cache, mention pruning and edit-restore
- `model.rs`: PeopleCmd enum + parse, NewChat and people State structs, CardFacts, card fill/badge/facts helpers, CARD_FRESH
- `new_chat.rs`: New chat pane search/add/send, open_with chat planner/creator, `create_group` (shared by New chat and a call's group chat), `create_call_group` (the group chat a 1:1 call escalates into, `call/escalate.rs`), direct row ensure, quick_message, rename (optimistic, rolled back with a banner), push_members
- `pins_and_receipts.rs`: Pinned messages refresh/unpin/jump+flash, history jumps (to the first message, a date, or a quoted message: `begin_nav`, `load_to_start`, `load_back` over `Engine::walk_back`/`Engine::fetch_page` of `backend/page_fetch.rs`, `walk_ended`, `nav_retry`, `jump_to_first`, `jump_to_date`, `jump_to_quote`, `land_on_row` (an anchored window around the target, `Engine::landing_window`, holes in its range read first with `fill_landing_gaps`), pure `day_start`), read-receipt setting/horizons/receipt_marks, unread-mention check
- `pure.rs`: Pure (no I/O) helpers for people/chat: open-chat planning, name matching, mention re-insertion, pin sorting, read receipts (`receipt` for groups, `delivery_states` for 1:1), conv-kind check, pin preview.

## Interface
- `[model.rs:PeopleCmd]` pub enum of people UI commands (Mention*, NewChat*, Rename, Participants, Add*, `AddHistory(HistoryShare)` (UI "add-history" `none` | `all` | `days:N`), `Remove(mri)`, `GroupPhoto`, `GroupPhotoRemove`, Leave, Profile*, Org*, Pin*, Receipts, JumpFirst, JumpDate(String), QuoteJump(String), NavStop, NavRetry; UI names "jump-first", "jump-date", "quote-jump", "nav-stop" (Stop on a jump's loading line, Dismiss on its error line), "nav-retry" (Retry on the error line))
- `[pure.rs:Plan]` pub(in backend) enum {Notes, Direct(String), Existing(String), CreateGroup(Vec<String>), Unsupported}; Debug+PartialEq; outcome of picking people in To:
- `[model.rs:PeopleCmd::parse]` pub fn parse(name:&str,arg:&str)->Option<PeopleCmd>; maps kebab-case UI command names, receipts takes arg=="on", add-history takes `HistoryShare::parse`
- `[pure.rs:plan]` pub(in backend) fn plan(me:&str, picked:&[String], groups:&[(String,Vec<String>)]) -> Plan; 0 others=Notes, 1=Direct(one_on_one_id) or Unsupported, 2+=Existing/CreateGroup
- `[model.rs:State]` pub(in backend) Default struct of engine people state (members, candidates, entries, tags, seq counters, new_chat, pins, horizons, standing, profiles, org, jump/flash, `nav_seq`, `nav_loading`, `nav_failed: Option<usize>` (messages read when a jump's page failed) and `nav_retry: Option<NavRetry{First, Date(String), PostsFirst}>` for history jumps; `NavRetry` is pub(in backend))
- `[pure.rs:matches_query]` pub(in backend) fn matches_query(name:&str, query:&str) -> bool; every query word is a prefix of some alphanumeric-split word of name, case-insensitive
- `[commands.rs:Engine::people_cmd]` pub(in backend) async fn(self:&Arc<Self>, PeopleCmd)->anyhow::Result<()>; main command entry
- `[pure.rs:scoped_query, scoped_pick]` a message box other than the open chat's composer sends `mention-query` as `box TAB conversation TAB query` (empty conversation: the open chat) and `mention-pick` as `box TAB id`; its picks go to `State::box_entries[box]`, never to the composer's `entries`, and its send takes them with `Engine::take_box_mentions` (the channel thread panel's box is `channels::THREAD_BOX`)
- `[model.rs:PeopleCmd::MentionDrop]` `mention-drop` with a box name: forgets that box's picks (the UI sends it when the user empties the box or the box's conversation changes; New chat's picks also go on open/close and when a person leaves To:). A box asking about the conversation `mentions::NEW_CHAT_CONV` (`newchat:`) is offered the people picked in New chat's To: field; one asking about `mentions::FORWARD_CONV` (`forward:`, Forward's note once a recipient is chosen) is offered, from the recipients in `ForwardState::picked` (read by the engine, so the conversation id never carries a list): one recipient: what that conversation offers; several: the union of their people (each MRI once, `forward_candidates`) plus one Everyone when any is a group chat (the send rewrites it per group chat). Channel, team and tag are not offered for several recipients
- `[pure.rs:with_at_signs]` pub(in backend) fn with_at_signs(text:&str, mentions:&[Mention]) -> (String, Vec<Entry>); prefixes '@' to each mention's display name found in order, returns composer entries
- `[commands.rs:Engine::on_chat_opened]` pub(in backend) fn(&Arc<Self>, conv:&str); clears per-chat state, spawns members+tabs+pins load (`read_chat_extras`); `[commands.rs:Engine::chat_online_reads]` pub(crate) fn(&Arc<Self>); the engine is online: reads the scheduled list once and, for a chat opened while not connected (`View.reads_deferred`), runs `read_chat_extras` again
- `[pure.rs:sort_pins]` pub(in backend) fn sort_pins(pins:&mut [teams_proto::actions::PinnedMessage]); newest first by pinned_at
- `[commands.rs:Engine::remember_members]` pub(in backend) fn(&self,&[ChatMeta]); caches aggregator member lists
- `[pure.rs:ReceiptMark]` pub(in backend) struct {msg_id, state("sent"|"seen"), names(first three +N), readers:Vec<String>, compact:bool (an older message in a group: the row draws only an eye and the reader count)}; `ReceiptMark::plain(msg_id, state)` makes one with no names
- `[pure.rs:delivery_states]` pub(in backend) fn(horizons:&[Horizon], me, mine:&[(&str,i64)]) -> Vec<&'static str>; for my messages in a 1:1 chat (oldest first): the newest one the other person has read is "seen", ones before it "", ones after it "sent"; all "sent" when none is read
- `[commands.rs:Engine::start_people]` pub(in backend) fn(&Arc<Self>); sets receipts UI, spawns receipt poll loop unless offline
- `[pure.rs:receipt]` pub(in backend) fn receipt(horizons:&[Horizon], me, msg_id, msg_ms:i64, one_on_one:bool, name_of:impl Fn(&str)->String) -> (state, line, readers)
- `[commands.rs:Engine::members_known]` pub(in backend) fn(&self,conv)->Option<Vec<String>>; 1:1 derived from id, else cached
- `[pure.rs:is_chat]` pub(super) fn is_chat(kind:ConvKind) -> bool; true for OneOnOne, Group, Meeting
- `[commands.rs:Engine::push_group_header]` pub(in backend) fn(&self,conv); shows rename/participants controls and count
- `[pure.rs:pin_preview]` pub(super) fn pin_preview(r:&MessageRow) -> String; plain text of content_html, newlines to spaces, first 100 chars
- `[commands.rs:Engine::ensure_members]` pub(super) async; returns members, fetching Group roster via client.thread_members if unknown
- `[commands.rs:Engine::resolve_names]` pub(in backend) async; fetches+stores profiles for MRIs lacking a name
- `[commands.rs:Engine::person_data/member_data]` pub(super) PersonData builders for UI rows
- `[commands.rs:Engine::conv_kind]` pub(in backend) fn(&self, conv) -> Option<ConvKind>; store kind
- `[commands.rs:Engine::current_chat/name_of]` pub(super) small lookups (view.current, display name or "Someone")
- `[members.rs:Engine::standing_of]` pub(in backend) fn(&self,mri)->Option<Standing>
- `[members.rs:Engine::resolve_standing]` pub(in backend) async fn(&self,&[String])->bool; guest lookup once per session per orgid MRI
- `[members.rs:Engine::want_standing]` pub(in backend) fn(&Arc<Self>,Vec<String>); spawns lookup, marks chats+header dirty on guest
- `[members.rs:Engine::profile_in]` pub(in backend) async fn(&Arc<Self>,mri,modal:bool); builds and fills profile card/modal
- `[members.rs:Engine::add_query/add_pick/group_from_direct/leave/profile/card_photo]` pub(super) add-people, leave and card flows
- `[mention_flow.rs:Engine::prune_mentions]` pub(in backend) fn(&self,text); drops picked entries when none remain in text
- `[mention_flow.rs:Engine::restore_edit_mentions]` pub(in backend) fn(&self,&MessageRow,String)->String; restores entries and adds @ signs for an edit
- `[mention_flow.rs:Engine::mention_query/mention_query_for_card/set_candidates_for/team_tags/tag_subtitle/mention_pick]` mention picker flow; `mention_query_for_card(card, conv, query)` and `set_candidates_for(list, Some(card))` send the suggestions to that desktop card via `desktop_cards::client::mention_items` instead of the window picker
- `[mention_flow.rs:Engine::mention_query_to]` two steps: first, with no network, `conv_candidates(…, network: false)` / `forward_candidates(false)` (members and tags fetched before, names from the store) plus, when the directory search applies (`searchable_for`: a channel, or a meeting chat whose members are unknown) and a query is typed, the cached directory answer for the query or its longest answered start (`cached_answer`, `answered_start` over `State::mention_search`, `MENTION_SEARCH_TTL` 3 min, `MENTION_SEARCH_KEEP` 200); `Store::users_named` people (who may have left the organization) only offline or when the search failed; a meeting chat offers its members (`State::meeting_members`, `thread_members`, read once) and no directory once known; a channel offers its people (`channel_people`: `Client::roster` of the channel's own thread when it has people, a private or shared channel, else of its team's, bots left out, cached in `State::channel_rosters`; the directory search only when no roster could be read or it filled a `ROSTER_PAGE` of 100); a channel, group or meeting chat also offers its apps (`mention_bots`: `app_store::bots::place_apps` of the place, `mentionable_bots` keeps bots in scope `team`/`groupchat` that are not notify-only, mentioned as a person with their `28:` MRI, subtitle "App", cached in `State::mention_bots`); `@` alone re-reads a group's, meeting's or channel's members and apps every `MENTION_MEMBERS_RECHECK` (60 s, `mention_members_due`/`mention_members_reread`, in the background, asking again when they changed; a failed read keeps what was known); directory answers are stored as users (name, address); two people with one name show their address as subtitle; shown at once with `loading` (`UiHandle::mention_items(items, loading)` → `PeopleStore.mention-loading`, the picker opens and shows "Searching…") when online and the members/tags are not all known or the search is not cached. Then, only then: a `MENTION_SEARCH_PAUSE` (150 ms, skipped in tests) so a quicker keystroke replaces the search, the network candidates, `search_people` (answer kept by `keep_answer`), the stored people, `loading` false. `mention_seq` drops an older query's steps
- `[new_chat.rs:Engine::open_with]` pub(in backend) async fn(&Arc<Self>,&[String],group_name:&str,create:bool)->Result<String>; open or create chat via plan()
- `[new_chat.rs:Engine::create_call_group]` pub(in backend) async fn(&Arc<Self>, members: Vec<String>) -> Result<(id, title)>; a new group chat (no topic, title = first four names) listed but not opened; bails when the engine is offline (tests, demo)
- `[new_chat.rs:Engine::push_new_chat/groups/new_chat_query/new_chat_add/new_chat_send/quick_message/rename/push_members/ensure_direct_row]` pub(super) New chat and group management
- `[new_chat.rs:Engine::new_chat_seq_for_test]` cfg(test) only; excluded
- `[pins_and_receipts.rs:Engine::refresh_pins]` pub(in backend) async fn(&Arc<Self>,conv); fetch/resolve pins and push to UI
- `[pins_and_receipts.rs:Engine::is_pinned]` pub(in backend) fn(&self,conv,id)->bool
- `[pins_and_receipts.rs:Engine::jump_to_with/flash_row/clear_flash/take_jump]` pub(in backend) jump+highlight API; take_jump(&mut [MsgData])->Option<usize>
- `[pins_and_receipts.rs:Engine::receipts_enabled/receipt_marks/has_unread_mention]` pub(in backend) receipt setting, `receipt_marks(conv, rows) -> Vec<ReceiptMark>` (a group: a full mark for my newest message, and a `compact` one for each older sent message that someone has read, none for unread older ones and none for pending ones; a 1:1 chat: a mark for each sent message of mine whose `delivery_states` entry is non-empty, built with `ReceiptMark::plain`), unread-mention check (asks the store for `mention_candidates(conv, read_horizon_ms, me, 30)` instead of parsing full messages)
- `[pins_and_receipts.rs:Engine::refresh_horizons]` pub(in backend) async fn(&Arc<Self>, conv); also used from live.rs
- `[pins_and_receipts.rs:Engine::load_until_found/unpin/jump_to/set_receipts/receipts_apply]` pub(super) helpers; `load_until_found` returns at once when offline and pages by `oldest_compose_ms`
- `[pins_and_receipts.rs:Engine::begin_nav/nav_live/nav_pill/end_nav]` pub(in backend) jump bookkeeping, also used by `backend/page_fetch.rs` and the Posts jump (`backend/channels.rs:jump_to_first_post`); `nav_seq()` pub(in backend): the latest jump's number, for the Posts tab's scroll-up read (`older_posts`)
- `[pins_and_receipts.rs:Engine::walk_ended/fill_landing_gaps/land_on_row]` pub(in backend), shared with the Posts jump
- `[pins_and_receipts.rs:Engine::load_to_start/nav_retry/jump_to_first/jump_to_date/jump_to_quote]` pub(super) history-jump API; `load_to_start` returns a `page_fetch::Walk`; `load_back`, `first_row_from` (a bounded `Store::messages_around(conv, from_ms, 0, PAGE)` lookup, never the whole history), `land_from`, `jump_if_found` (the target by `Store::message`, a top-level row of the chat) are private; a jump to the first message whose walk reached the start sets `View.older_done`; `day_start(text, zone, now_ms)` reads `YYYY-MM-DD` or `days:N` in the Settings zone

## Invariants
- `[model.rs:State.seq/mention_seq/new_chat_seq]` separate sequence counters; a slow answer whose seq changed is dropped (add_query, mention_query, new_chat_query); open/close/add bump new_chat_seq
- `[pure.rs:plan]` self (`me`) is filtered out of picked before counting, so picking only yourself yields Plan::Notes
- `[model.rs:State.members]` member MRIs by chat include ourselves
- `[pure.rs:plan]` 1:1 id needs directory oids for both parties (oid_of_mri); a guest without one gives Plan::Unsupported
- `[model.rs:CARD_FRESH]` profile details older than 15 minutes are re-read; presence always re-read
- `[pure.rs:plan]` group matching compares rosters as BTreeSet excluding me; an existing group with exactly that roster is reused, never duplicated; CreateGroup members exclude me and are sorted
- `[members.rs:resolve_standing]` standing_asked set ensures one lookup per orgid MRI per session; excludes self and non-8:orgid: MRIs
- `[pure.rs:Plan::Direct]` the 1:1 chat id is deterministic and the chat only exists after the first message is sent
- `[members.rs:profile_in]` card_mri checked after async fetches; if another card opened, final card_details push skipped
- `[pure.rs:with_at_signs]` mentions are located in order via a moving cursor `at`; empty display names and names not found after the cursor are skipped (no entry emitted)
- `[members.rs:add_pick]` 1:1 chats take no members: delegates to group_from_direct; the history choice (`State::add_history`, reset to none each time the popover opens) becomes `shareHistoryTime` -1 / now minus N days / 0 through `Client::add_members`; the person shows in the list before the request and is taken out again (banner "Couldn't add …") when it fails; after success the roster is read back and the change forced in (`reconciled`)
- `[group_edit.rs:read_back_roster]` the answer right after a write can still be the old one: the change just made is forced into it, so a lagging read never undoes what Teams accepted; the name is never taken from the read-back; it also runs (with no change forced) when a live `ThreadActivity/AddMember|DeleteMember|MemberJoined|MemberLeft` arrives for a known chat (`live.rs`) and on opening a group chat whose members came from the snapshot cache (`commands.rs:read_chat_extras`)
- `[group_edit.rs:group_photo_px]` a group's own picture is a PNG thumbnail kept hex encoded in the KV table under `group_photo:<chat>` and decoded once per session (`State::group_photos`); `render.rs:group_tiles` draws it as one full tile; Teams' own picture is not read (no read request known)
- `[group_edit.rs:remove_person]` only in a group chat and never for our own MRI (our row has kind `self` and no Remove button)
- `[pure.rs:sort_pins]` relies on pinned_at being an ISO timestamp so lexicographic order equals time order
- `[commands.rs:on_chat_opened]` clears entries/candidates/add_results and closes card/participants before loading new chat; members, tabs, pins loaded concurrently via tokio::join!
- `[pure.rs:receipt]` 'sent' with empty line/readers until seen_by is non-empty; for one_on_one the state is 'seen' with an empty line and empty readers (only tests exercise that: `receipt_marks` calls `receipt(..., false, ..)` for groups and `delivery_states` for 1:1)
- `[model.rs:State.nav_seq]` `begin_nav` bumps it; a jump whose number is no longer the latest, or whose chat is no longer open, stops (`nav_live`); `on_chat_opened` and `NavStop` call `begin_nav()` to stop a running jump; jump-to-first has no page limit
- `[pins_and_receipts.rs:walk_ended]` a page that still fails after its retries (`page_fetch::fetch_with_retry`) ends the jump with the error line (`ui.nav_error(Some(read))`, `nav_failed`, `nav_retry`), never a banner, and only while the jump stands; a stopped jump shows nothing; `begin_nav` clears `nav_failed` and `nav_retry` (and the line); `NavRetry` runs the remembered jump again (`NavRetry::PostsFirst`: `jump_to_first_post`), which walks on from the oldest stored message
- `[new_chat.rs:open_with]` CreateGroup only when create==true, else bails; group created at first send/Chat press
- `[pure.rs:receipt]` the line lists the first three reader names plus ' +N' for the rest; the readers vec holds all names
- `[new_chat.rs:new_chat_send]` no-op when To: empty or text blank; resets new_chat before enqueue
- `[pure.rs:matches_query]` an empty/whitespace query matches everything (all() over no words)
- `[pins_and_receipts.rs:receipts_enabled]` enabled only if local KV RECEIPTS_KEY != "off" and server value (default true)
- `[pure.rs:pin_preview]` truncation is by chars (100), not bytes
- `[pins_and_receipts.rs:receipts_apply]` receipts only for 1:1 or Group with members <= RECEIPT_MAX_MEMBERS
- `[pins_and_receipts.rs:take_jump]` jump is consumed once (take); flash cleared by 3s timer or clear_flash, jump_to_with(fade=false) keeps flash

## Side Effects
- `[commands.rs:start_people]` spawns tokio task: read_receipts_enabled fetch then a loop waiting on `e.visible_tick(RECEIPT_POLL)` (20 s; paused while the main window is hidden, reads at once on show) and calling refresh_horizons
- `[commands.rs:on_chat_opened]` spawns tokio task loading members, channel tabs, pins; network calls
- `[commands.rs:people_cmd ProfileCopyEmail]` writes email to system clipboard via arboard and shows banner
- `[commands.rs:resolve_names]` network profiles fetch; upserts user rows into store
- `[members.rs:add_pick/leave]` network add_members/leave_thread; store delete_conversation/upsert_user
- `[members.rs:profile_in]` network profile_card, directory_details, get_presence, schedule/org reads; applies presence
- `[new_chat.rs:open_with]` network create_group_chat; upsert conversation row; opens chat
- `[new_chat.rs:create_call_group]` network create_group_chat; upsert conversation row and members; marks the chat list dirty; does not open the chat
- `[new_chat.rs:quick_message/new_chat_send]` enqueue outbox item and flush_outbox (network send)
- `[new_chat.rs:rename]` network rename_thread; store upsert_conversation
- `[pins_and_receipts.rs:load_back]` network `client.messages` pages back for a jump (through `Engine::fetch_page`, with retries and waits), storing messages and driving the loading line (`ui.loading_older`, `ui.loading_progress`); a failed walk sets `ui.nav_error`
- `[pins_and_receipts.rs:jump_to_first/jump_to_date]` log `jump started` and `jump ended` at info (`page_fetch::JumpLog`)
- `[pins_and_receipts.rs:set_receipts/jump_to_with/refresh_pins]` writes KV RECEIPTS_KEY; spawns 3s flash timer; network pinned/set_pinned/messages fetch storing messages; `set_receipts` also writes the account's `readReceiptsEnabled` (the Settings > Privacy request, one settings write at a time), reads it back and rolls the switch back with a banner when refused; offline it stays local; `note_receipts_server` is also called by Settings' read
- `[group_edit.rs, members.rs, new_chat.rs]` network add_members/remove_member/rename_thread/set_group_photo/remove_group_photo/thread_members; INFO log lines name the operation, the last characters of the chat id and the outcome, never names

## Verification
- Run: `cargo test -p ironteams`
