# Ticket links: `AGH-123` opens the Linear issue

*   **Author:** Mohamed Eslam
*   **Status:** Approved
*   **Date:** 2026-12-17
*   **Brief:** `docs/egm/concepts_brief_ticket_links.md` (its "Decided after the review" section wins over the review text)
*   **Mockup:** the approved Claude artifact boards Main and SettingsTickets

--------------------------------------------------------------------------------

## Overview

People at work write Linear ticket ids such as `AGH-123` or `PRO-456` in chat as plain text. To
open the ticket, the reader copies the id, opens Linear and searches for it. IronTeams will show
those ids as links that open the Linear issue in the browser. The text on screen stays `AGH-123`.

IronTeams does not ask the user for anything. It learns which Linear workspace a prefix belongs to
from full Linear links that people in the user's own organization have already sent in chats, for
example `https://linear.app/acme/issue/AGH-12/fix-login`. Until a prefix has been learned, its ids
stay plain text. Messages already in Teams are not changed; ids the user sends from IronTeams go
out as real links (see "Sent messages").

## The Problem

- Ticket ids are the most common reference in work chats here (standups, PR handovers, review
  threads), and almost none of them are links. Each one costs a copy, a switch to Linear and a
  search.
- A link only appears when the writer pastes the full URL, which makes the message long and, in
  Arabic text, often breaks the line order.
- Making every `ABC-123` a link does not work: `UTF-8`, `SHA-256`, `ISO-27001` and `COVID-19` have
  the same shape, and the workspace part of the URL is different per company.
- A setting where the user types prefixes and workspaces is free text, which this project avoids
  for end users, and nobody keeps it up to date when a new team prefix appears.

The proposed solution: learn the prefix-to-workspace pairs from real Linear links, keep them per
account, and turn matching ids into links in message bubbles.

## Goals

1.  In a message bubble, an id whose prefix has been learned for this account shows as a link; a
    click opens `https://linear.app/<workspace>/issue/<PREFIX>-<number>` in the default browser.
    The visible text does not change.
2.  "Open link" and "Copy link" in the message menu work on a ticket link the same way as on any
    other link.
3.  A pair is learned only from a link of the exact form
    `https://linear.app/<workspace>/issue/<PREFIX>-<number>[/<title>]`, sent by the user or by a
    member of the user's own organization (not a guest, not an external person, not a bot).
4.  A prefix seen with two different workspaces in the same account is treated as unknown: its ids
    stay plain text.
5.  The learned pairs are kept per account, survive a restart and survive "Clear cache".
6.  Pairs are learned from new messages as they arrive and, once, from messages already in the
    account's cache, so the feature works on the first day without waiting for new links.
7.  When a new pair is learned, messages already on screen that contain that prefix turn into links
    without a restart.
8.  An id stays plain inside code (inline or block), inside an existing link, inside an @mention,
    and when it is part of a longer word (`XAGH-123`, `AGH-123abc`, `AGH-123` inside a URL path).
9.  An id inside an Arabic sentence shows as `AGH-123`, not `123-AGH`, checked by a screenshot
    test.
10. No network request is made to show a link. Learning a Linear link reuses the existing profile
    lookup (`resolve_standing`) for its sender only, at most once per person per session.
11. Lower-case and mixed-case ids (`agh-123`, `Agh-123`) of a learned prefix become links too; the
    link always uses the upper-case id.
12. Settings › Chats › Ticket links lists every learned pair (prefix, workspace, times seen) with a
    Remove action, and shows both workspaces of a conflicting prefix. A removed pair is never
    learned again from the same link.

## Non-Goals

-   A Linear API key, issue title, status, assignee or hover card.
-   Any change to the message text sent to or stored in Teams (superseded for the user's own
    messages, see "Sent messages" below: the words stay as typed, ids become links).
-   Ids in the chat list preview, notifications, search results, Saved, reply quotes or the
    composer (message bubbles only, see Open Questions).
-   A typed setting for prefixes or workspaces.
-   Jira, GitHub issues or any tracker other than Linear.
-   Giving the learned pairs to the MCP server: they are learned from every chat, including chats
    not shared with AI, so they would leak workspace names from those chats.
-   Unwrapping links rewritten by Safe Links or other link-protection services: such links do not
    teach (known gap).

## Open Questions

*   **Cold-start size.** How many distinct prefixes the author's cache teaches today (a probe
    before building; it decides whether the one-time cache scan is enough).

## Critical User Journeys (CUJs)

### CUJ 1: A ticket id in a colleague's message

*   **Given**: someone in the user's organization once sent
    `https://linear.app/acme/issue/AGH-12/fix-login` in any chat of this account.
*   **When**: a colleague writes "خلصت AGH-340 ومستني review" and the user opens the chat.
*   **Then**: `AGH-340` shows as a link inside the Arabic sentence, in left-to-right order; a click
    opens `https://linear.app/acme/issue/AGH-340` in the browser.

### CUJ 2: A prefix not learned yet

*   **Given**: no Linear link with the prefix `PRO` was ever seen in this account.
*   **When**: a message says "PRO-9 is blocked".
*   **Then**: `PRO-9` stays plain text. As soon as a colleague sends any `PRO` Linear link, `PRO-9`
    in that earlier message becomes a link without a restart.

### CUJ 3: An outside link does not redirect

*   **Given**: `AGH` is learned for workspace `acme`.
*   **When**: an external person or a guest sends `https://linear.app/other/issue/AGH-1`.
*   **Then**: nothing changes; `AGH` ids still open `acme`.

### CUJ 4: A real conflict inside the organization

*   **Given**: `AGH` is learned for `acme`.
*   **When**: a colleague sends a link with `AGH` under another workspace, `acme-labs`.
*   **Then**: `AGH` becomes unknown; its ids show as plain text. Settings › Chats › Ticket links
    shows `AGH` with both workspaces; removing `acme-labs` makes `AGH` ids links to `acme` again.

### CUJ 5: Things that look like ids

*   **Given**: `UTF` is not a learned prefix and `AGH` is.
*   **When**: a message contains `UTF-8`, `` `AGH-5` `` in inline code, and
    `https://github.com/x/y/pull/AGH-5`.
*   **Then**: none of them becomes a ticket link; the GitHub URL stays the link it already was.

### CUJ 6: Two accounts

*   **Given**: the work account learned `AGH` for `acme`; a personal account learned nothing.
*   **When**: `AGH-7` appears in a chat of the personal account.
*   **Then**: it stays plain text.

## Technical Plan (Architecture)

### Parts

```text
 message arrives (live.rs)            once per account (first start with the feature)
          |                                         |
          v                                         v
  backend/tickets.rs  <------ messages_containing(None, "linear.app/", 2000)
   - candidates(html) from render::tickets
   - sender check: me -> yes; 8:orgid -> Standing (people engine, resolve_standing)
   - TicketMap.learn(prefix, workspace) ; save to kv "tickets:<own MRI>"
   - revision += 1 when the answer for a prefix changes
          |
          | Arc<TicketMap> snapshot + revision
          v
  msg_memo.rs parse(html, props, &map)  ---- version() mixes map.revision()
   render::linkify(&mut rich)              (URLs, unchanged)
   render::tickets::linkify_tickets(&mut rich, &map)   (new, after URLs)
          |
          v
  bubble draws spans; Parsed.urls holds the ticket URL ("Open link", "Copy link")

  Settings > Chats > Ticket links  <-> backend/tickets.rs (list, remove)
```

### 1. Pure rules: `crates/render/src/tickets.rs` (new)

No I/O and no global state, so every rule is unit-tested.

- **Teaching link.** `candidates(rich: &RichText) -> Vec<(String, String)>` returns
  `(PREFIX, workspace)` for every link whose host is exactly `linear.app` (no subdomain, `https`
  only) and whose path is `/<workspace>/issue/<PREFIX>-<number>` with an optional `/<title>` and
  nothing else. `workspace` is `[a-z0-9-]{1,64}`; `PREFIX` is a letter followed by up to 9 letters
  or digits, stored upper case; `number` is 1 to 7 digits. Query strings and fragments are
  ignored. Links rewritten by link-protection services do not match (known gap).
- **The map.** `TicketMap { pairs: prefix -> [(workspace, count)], removed: set of (prefix,
  workspace), revision: u64 }`, serialized as JSON.
  - `learn(prefix, workspace)`: ignored when the pair is in `removed`; otherwise count + 1. At most
    200 prefixes and 5 workspaces per prefix; past that, new ones are ignored and logged.
  - `resolve(prefix) -> Option<&str>`: the workspace when exactly one non-removed workspace is
    known; `None` when none or two or more (a conflict stays plain).
  - `remove(prefix, workspace)`: drops the pair and adds it to `removed`.
  - `revision` changes only when `resolve` changes for some prefix, so a count going up does not
    re-parse every message.
- **Ticket pass.** `linkify_tickets(rich: &mut RichText, map: &TicketMap)` runs after
  `render::linkify`, over the same blocks, and skips spans that are already links, mentions or
  code (the rule `linkify_spans` uses in `links.rs:184-216`). A match is `PREFIX-number` in any
  case, where the character before and after is not a letter, digit, `-`, `_`, `/` or `.` followed
  by a letter or digit (so `XAGH-1`, `AGH-1abc`, `v1.AGH-1` and ids inside paths stay plain;
  Arabic letters and punctuation count as boundaries). The span keeps the typed text and links to
  `https://linear.app/<workspace>/issue/<PREFIX>-<number>` with the prefix upper case.

### 2. Learning and storage: `crates/ironteams/src/backend/tickets.rs` (new)

- One `Tickets` service per account process, holding `Arc<RwLock<TicketMap>>`, loaded from kv key
  `tickets:<own MRI>` at start (the reminders pattern, `backend/remind.rs:24`). The key is not in
  the list `clear_cache` deletes (`cache_ops.rs:268`), so it survives Clear cache.
- **On arrival** (`live.rs`, where a message row is upserted, about line 172): only when the HTML
  contains `linear.app/`, parse it and call `observe(sender, candidates)`.
- **Sender check** in `observe`:
  - the user (`self.me`): learn;
  - `8:orgid:` sender: read `standing_of(mri)` from the people engine; if not asked yet, call
    `resolve_standing(&[mri])` (one batched profile lookup, once per person per session) and read
    it again. Learn only when the profile says not a guest and names no home tenant (a member's
    profile carries none, `mt.rs` test `parses_what_a_profile_says_about_a_guest`; the engine does
    not know the account's own tenant id, so a profile that names any tenant does not teach).
    If the lookup fails or the app is offline, the candidates are dropped; the next link from that
    person, or the next start's backfill, tries again;
  - anyone else (`8:live:`, `8:teamsvisitor:`, bots `28:`): never.
- **Backfill.** Once per account, kept as kv `tickets_backfill:<own MRI>` = `1`: after the first
  sync, read `messages_containing(None, "linear.app/", 2000)`, group candidates by sender, resolve
  the unknown senders in batches of 50, and learn oldest first. If the app quits during the
  backfill the flag is not set and the scan runs again next start. A message counted twice that
  way only raises its pair's "times seen" number; which workspace a prefix resolves to does not
  depend on counts.
- **Save.** After each change, write the JSON to kv (debounced 2 s).
- **Change notice.** When `revision` changes, the backend asks the open chat (and the pop-out chat
  windows) to redraw through the existing re-render path; `msg_memo::version` mixing the revision
  makes every cached row re-parse once.
- **Logs.** Debug line when a pair is learned, a conflict starts or ends, or a pair is removed
  (prefix and workspace slug only, no sender). These lines reach the problem report through the
  logs. The map itself is not added to the bundle: the bundle never opens the cache database
  (`crates/diag/src/bundle.rs`), where the map lives.

### 3. Rendering

- `msg_memo::parse` gets the current `TicketMap` snapshot and calls
  `render::tickets::linkify_tickets` after `render::linkify`; `version()` mixes `map.revision`,
  as `render.rs:1370` already mixes the mention colour.
- Ticket URLs land in `Parsed.urls`, so the message menu's "Open link" and "Copy link"
  (`message_menu.slint:134-147`) and meeting-link detection see them like typed links.
- **Right-to-left lines.** A ticket link span is drawn as one left-to-right run inside an Arabic
  line, the same way a URL link is. The implementation checks first whether URL links already keep
  their order in an Arabic line (`markdown.rs:460-490`, `direction_runs`); if they do, ticket spans
  follow the same path; if they do not, both get a per-span left-to-right hint. A screenshot test
  (`ui_tests/audit_shots.rs`) covers `خلصت AGH-340 ومستني review`.

### 4. Settings › Chats › Ticket links

- A section in the Chats settings page (`ui/pages/settings_pages.slint`) built from
  `settings_kit.slint` rows:
  - each prefix with its workspace and "seen N times", and a Remove button;
  - a conflicting prefix shows each of its workspaces as its own row with "Conflict: links are off
    until one is removed";
  - empty state: "No ticket links yet. They appear after someone in your organization sends a
    Linear link."
- No text input. The section is shown for work accounts; for a personal (Teams free) account it
  still works the same, since the sender check only learns from the user there.
- Arabic and English strings through `@tr`.

### Data flow per message, in order

1. Row stored (unchanged).
2. If the HTML contains `linear.app/`: candidates, sender check, maybe learn, maybe revision + 1.
3. Bubble parse: URL pass, then ticket pass with the current map.
4. If the revision changed: the open chat redraws; affected rows re-parse.

### Sent messages

Showing a link only inside IronTeams left people on Teams (desktop, phone, web) with plain
`AGH-123`. When the user sends from a message box, every id whose prefix the account's map
resolves (known, not in conflict, not removed) goes out as
`<a href="https://linear.app/<workspace>/issue/<ID-UPPERCASE>">` around the id as typed. It is the
same pass as the display one (`render::linkify_tickets_doc`, run by
`render::markdown_to_composer_html_with_tickets` right after the typed-address pass), so the same
ids are skipped: code, code blocks, existing links, mentions (they are placeholders until the
mention spans are put in) and parts of longer words or paths. It covers a new message, a reply, an
edit of the user's own message, a scheduled message and a notification card's quick reply, in chats
and channels. There is no setting. An id of an unknown prefix goes out as text, as before.
Editing a sent message shows such a link as the bare id again (`composer_source`), and sending the
edit links it anew. Out of scope: the MCP server's drafts (it is not given the map) and the
secondary boxes that send plain text (Forward's note, New chat's first message, the Activity
reply).

## Alternatives Considered

### Alternative A: Link every `ABC-123` to one configured workspace

*   **Pros**: Works from the first minute; one setting.
*   **Cons**: `UTF-8`, `SHA-256`, `ISO-27001` and `COVID-19` become links; the workspace has to be
    typed; a second workspace is impossible.
*   **Reason for Rejection**: Rejected by author: wrong links on common words, and a typed setting
    goes against the project's rule of pickers or learning over free text.

### Alternative B: Ask Linear's API for each id

*   **Pros**: Exact workspace, plus title and status for a hover card.
*   **Cons**: Needs a Linear API key stored in IronTeams, a network call per id, rate limits and an
    expired-key state.
*   **Reason for Rejection**: Rejected by author: no key and no network calls to show a link.

### Alternative C: A typed prefix-to-workspace table in Settings

*   **Pros**: Predictable from day one.
*   **Cons**: Free text; goes stale when a new team prefix appears.
*   **Reason for Rejection**: Rejected by author: learning replaces it; the Settings list is
    read-only with Remove.

### Alternative D: Learn from any chat, any sender

*   **Pros**: Learns fastest; no profile lookup.
*   **Cons**: One link from a guest or an external person re-points every id of that prefix
    (phishing path; Linear workspaces are free to create).
*   **Reason for Rejection**: Rejected by author: learn only from the user and from members of the
    user's organization.

### Alternative E: Only senders already known to be members, no lookups

*   **Pros**: Keeps "no network request" for learning too.
*   **Cons**: Most colleagues stay unknown for a long time, so links appear late or never.
*   **Reason for Rejection**: Rejected by author: reuse the existing `resolve_standing` lookup,
    once per person per session, only for senders of a Linear link.

### Alternative F: Conflict rules that pick a winner (majority, same conversation, last seen)

*   **Pros**: A conflicting prefix still links somewhere.
*   **Cons**: Can open the wrong workspace without warning; "last seen" lets one message flip every
    link.
*   **Reason for Rejection**: Rejected by author: a conflict stays plain text and shows in Settings,
    where removing one workspace ends it.

### Alternative G: One map per device instead of per account

*   **Pros**: A workspace learned at work also links in another account.
*   **Cons**: A work chat would teach a mapping used in a personal account or a guest tenant, where
    the same prefix can mean another company.
*   **Reason for Rejection**: Rejected by author: one map per account.

### Alternative H: No stored map, rebuild from the cache on every start

*   **Pros**: Self-healing; no stored state.
*   **Cons**: A scan and lookups on every start; "Clear cache" empties it; removals would be lost.
*   **Reason for Rejection**: Rejected in drafting: removals must persist, and a stored map makes
    the start cost zero.

### Alternative I: Learn only at render time (when a chat is opened)

*   **Pros**: No work on arrival.
*   **Cons**: Links from chats never opened never teach.
*   **Reason for Rejection**: Rejected in review: learning runs on arrival and in the one-time scan.

### Alternative J: Give the map to the MCP server

*   **Pros**: Claude could link ids in drafts.
*   **Cons**: The map is learned from chats not shared with AI, so it leaks workspace names; Claude
    already writes `[AGH-12](https://…)` links itself.
*   **Reason for Rejection**: Rejected in review: privacy boundary of `docs/designs/mcp-access-control.md`.

## Non-Functional Requirements

*   **Security & Privacy**: Learning is limited to the user and members of the user's
    organization, so a guest or an external person cannot re-point links. Only `https://linear.app`
    links teach. The map holds prefixes, workspace slugs and counts, never message text or senders.
    It stays in the account's cache database and is never given to the MCP server.
*   **Performance**: The ticket pass runs only inside the existing per-row parse, which is memoized;
    a map change re-parses each visible row once. Learning runs only for messages whose HTML holds
    `linear.app/`. The backfill reads at most 2,000 rows once per account. Profile lookups: at most
    one per sender per session, batched, only for senders of a Linear link.
*   **Rollout & Rollback**: No schema migration (kv rows only), so an older build ignores the keys
    and shows plain text. No setting switch: the feature is on, and the Settings list is the
    control.

## Detailed Implementation Plan

### Target Files to Create/Modify

#### 1. `crates/render/src/tickets.rs` (Create)

*   **Type / Scope**: Rust module, pure logic.
*   **Proposed Changes**:
    *   `pub fn candidates(rich: &RichText) -> Vec<(String, String)>`: teaching links as defined in
        the Technical Plan (host exactly `linear.app`, `https`, path
        `/<workspace>/issue/<PREFIX>-<n>[/<title>]`).
    *   `pub struct TicketMap` (`Serialize`, `Deserialize`, `Default`) with `learn`, `resolve`,
        `remove`, `rows() -> Vec<TicketRow { prefix, workspace, seen, conflict }>` and
        `revision()`; caps of 200 prefixes and 5 workspaces per prefix.
    *   `pub fn linkify_tickets(rich: &mut RichText, map: &TicketMap)`: walks the same block kinds
        as `linkify` (paragraphs, lists, quotes, table cells), skips link, mention and code spans,
        matches any case, applies the boundary rule, splits the span and sets its link.
    *   Unit tests in the same file: teaching link forms (with title, without, query, fragment,
        `http`, subdomain, extra path, bad workspace, prefix length); boundaries (`XAGH-1`,
        `AGH-1abc`, `v1.AGH-1`, `AGH-1` inside a URL, Arabic letter before and after, punctuation
        after); code, existing link and mention left alone; lower case links to upper case;
        conflict resolves to `None`; removed pair is not learned again; caps; revision changes
        only when a prefix's answer changes; JSON round trip.

#### 2. `crates/render/src/lib.rs` (Modify)

*   **Type / Scope**: Module list and re-exports.
*   **Proposed Changes**: `pub mod tickets;` and re-export `TicketMap`, `TicketRow`,
    `linkify_tickets`, `candidates as ticket_candidates`.

#### 3. `crates/ironteams/src/backend/tickets.rs` (Create)

*   **Type / Scope**: Backend service, per account.
*   **Proposed Changes**:
    *   `KV_PREFIX = "tickets:"`, `BACKFILL_PREFIX = "tickets_backfill:"`, both followed by the own
        MRI.
    *   `pub(super) struct State { map: Arc<TicketMap>, loaded: bool, save_due: Option<Instant> }`
        kept in the backend like `remind::State`.
    *   `load(&Backend)`: reads the kv JSON at start; a bad JSON starts empty and logs a warning.
    *   `observe(&Backend, sender: &str, html: &str)`: returns early unless `html` contains
        `linear.app/`; parses with `render::parse_teams_html`, gets candidates, runs the sender
        check (me; `8:orgid:` via `people` `standing_of` / `resolve_standing`; others never), learns,
        bumps the revision and schedules a save.
    *   `backfill(&Backend)`: runs once after the first sync when the backfill flag is absent, as
        described in the Technical Plan; sets the flag when done.
    *   `rows(&Backend) -> Vec<TicketRow>` and `remove(&Backend, prefix, workspace)` for Settings.
    *   `snapshot(&Backend) -> Arc<TicketMap>` for rendering.
    *   Tests with an in-memory store and a fake standing table: me teaches; member teaches; guest,
        external tenant, `8:live:`, visitor and bot do not; failed lookup drops and a later message
        teaches; backfill runs once and sets the flag; Clear cache keeps the map; remove persists.

#### 4. `crates/ironteams/src/backend/mod.rs` (Modify)

*   **Type / Scope**: Backend wiring.
*   **Proposed Changes**: `mod tickets;`, a `tickets: Mutex<tickets::State>` field next to
    `remind` (line ~536) and its default (line ~702); call `tickets::load` where reminders are
    loaded and `tickets::backfill` after the first sync; expose `TicketsCmd { Remove { prefix,
    workspace } }` like `RemindCmd`.

#### 5. `crates/ironteams/src/backend/live.rs` (Modify)

*   **Type / Scope**: Message arrival.
*   **Proposed Changes**: after `upsert_message` (around line 172), call
    `tickets::observe(self, &m.sender_mri, &m.content_html)` for new and edited messages, outside the
    store lock.

#### 6. `crates/ironteams/src/backend/msg_memo.rs` (Modify)

*   **Type / Scope**: Message parse.
*   **Proposed Changes**: `parse(html, props_json, tickets: &TicketMap)` calls
    `render::linkify_tickets(&mut rich, tickets)` right after `render::linkify(&mut rich)`, before
    `render::links(&rich)`, so ticket URLs are in `Parsed.urls`. Update the existing tests' calls;
    add one test that a learned id lands in `urls` and one that code stays plain.

#### 7. `crates/ironteams/src/backend/render.rs` (Modify)

*   **Type / Scope**: Row building.
*   **Proposed Changes**: at line ~1370, take `tickets::snapshot`, mix `map.revision()` into the
    version with the mention colour, and pass the map to `msg_memo::parse`.

#### 8. `crates/ironteams/src/ui_tests/message_ui.rs` (Modify)

*   **Type / Scope**: UI test helper.
*   **Proposed Changes**: the helper at line ~376 that builds a row "the way the app makes them"
    passes an empty `TicketMap` (or a given one), so existing UI tests keep compiling; add a test
    that a learned id renders as a link span and "Open link" offers its URL.

#### 9. `crates/ironteams/src/ui_tests/audit_shots.rs` (Modify)

*   **Type / Scope**: Screenshot test.
*   **Proposed Changes**: a shot of an Arabic message with `AGH-340` in the middle and one with
    `agh-12` at the end of a line; the test asserts the link's text order is left to right. If URL
    links in Arabic lines are found reversed, the same shot covers the URL fix in
    `crates/ironteams/src/markdown.rs` (`direction_runs`, around lines 460-490), made in the same
    PR.

#### 10. `crates/ironteams/ui/pages/settings_tickets.slint` (Create)

*   **Type / Scope**: Slint section.
*   **Proposed Changes**: `TicketLinksSection` built from `settings_kit.slint` rows, modeled on
    `settings_snippets.slint`: rows of prefix, workspace, "seen N times", conflict note and a Remove
    button; the empty-state text. Strings with `@tr`.

#### 11. `crates/ironteams/ui/pages/settings_pages.slint` (Modify)

*   **Type / Scope**: Settings Chats page.
*   **Proposed Changes**: import and place `TicketLinksSection` in the Chats page under the
    snippets section; properties `ticket-rows` and callback `remove-ticket(prefix, workspace)`.

#### 12. `crates/ironteams/src/ui/settings.rs` (Modify)

*   **Type / Scope**: Settings bridge.
*   **Proposed Changes**: fill `ticket-rows` from `tickets::rows` when the Chats page opens and when
    the revision changes; wire `remove-ticket` to `TicketsCmd::Remove`.

#### 13. `crates/ironteams/src/ui_tests/settings.rs` (Modify)

*   **Type / Scope**: UI test.
*   **Proposed Changes**: the section lists given rows, shows the conflict note, the empty state, and
    Remove calls back with the right pair.

#### 14. `crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po` (Modify)

*   **Type / Scope**: Arabic strings.
*   **Proposed Changes**: Egyptian Arabic for the section title, "seen N times", the conflict note,
    the empty state and Remove.

#### 15. `README.md` (Modify)

*   **Type / Scope**: Docs.
*   **Proposed Changes**: a Chat bullet "Ticket links" explaining learning, own-organization rule,
    conflicts and the Settings list; bump the "Docs synced to commit" marker on release.

#### 16. `crates/render/EGM.md` and `crates/ironteams/src/backend/EGM.md` (Modify)

*   **Type / Scope**: Module docs.
*   **Proposed Changes**: entries for `tickets.rs` in both crates: what it owns, its kv keys, and
    that the map is never given to the MCP server.

#### 17. `plans/beyond-teams.md` (Modify)

*   **Type / Scope**: Plan.
*   **Proposed Changes**: item B8 "Ticket links" with impact 3, effort 2, What, How, Done when and
    Status, pointing to the design.

### Staging

1.  **Probe** (no product code): count Linear links and distinct prefixes in the author's cache
    with a read-only `sqlite3` query on a copy of `cache.sqlite`; record the number in the PR.
2.  **PR 1**: files 1-2 (pure rules and tests).
3.  **PR 2**: files 3-9 and 14-17 (learning, storage, rendering, screenshot test, docs).
4.  **PR 3**: files 10-13 (Settings section). PR 2 is usable without it; conflicts stay plain until
    PR 3 lands.

### Verification Plan

*   **Compilation/Build**: CI `check` and `clippy` on the `feat/ticket-links*` branches (never a
    local cargo run on this machine).
*   **Unit Tests**: CI test job: the new tests in `render::tickets`, `backend::tickets`,
    `msg_memo`, and the UI tests in `message_ui.rs`, `settings.rs`, `audit_shots.rs`.
*   **Static Analysis & Linting**: CI `clippy` and `clippy-tests`, rustfmt.
*   **E2E / Live**: on a release or test build, in the work account: an existing chat with a past
    Linear link shows ids as links after the first start; a message from a colleague with `agh-N`
    is a link opening the right issue; a link sent by a guest changes nothing; Settings › Chats ›
    Ticket links lists the learned prefixes and Remove works across a restart.

## Decisions made while building

The design left these open; they are the choices the first implementation made.

*   **One pull request.** The three stages above are one branch (`feat/ticket-links`): the rules,
    the learning and rendering, and the Settings section.
*   **Own tenant.** The engine has no reliable id of the account's own tenant (the session's tenant
    can be `organizations`). A sender teaches only when their profile is no guest's and names no
    tenant; a profile that names one (an external person) never teaches. If a work tenant's member
    profiles turn out to carry the tenant id, members of that tenant would not teach until the
    own-tenant id is known.
*   **Saving.** `TicketMap` has no serialization of its own (the `render` crate has no serde); it
    hands `TicketParts` to the engine, which writes the JSON. A change is written 2 s after the
    last one; Remove writes at once.
*   **Remove goes through `SettingsCmd`.** `SettingsCmd::RemoveTicketLink(prefix, workspace)`
    instead of a new `Cmd` variant: a new top-level command is a new name in the crash trail's
    closed list (`backend/trail.rs`, `api/crash/codes.json`).
*   **Scan not marked done offline.** The one-time cache scan sets its mark unless every lookup of
    a sender's profile failed (the app is offline); then it runs again at the next start.
*   **Both body models.** A message body is drawn from the display model, and from the richer
    model when it has headings, tables or colors (`markdown::upgrade_rich_people`): the id pass
    runs on both.
*   **No note after a ticket link.** A link whose words are the id of the Linear issue it opens
    gets no "(linear.app)" note after it (`markdown::link_note`); a link with other words keeps it.
*   **Right to left.** No per-span left-to-right hint is needed: `AGH-340` is letters then a
    number, so the number and the hyphen take the letters' direction (UAX #9, rule W7) and the id
    stays one run. `render::tickets` tests that with `unicode-bidi`; the audit pictures
    (`main-chat-ticket-links`) show it drawn.
*   **Settings layout.** Each pair is a `SettingsRow` (prefix, `linear.app/<workspace>`, seen
    count, Remove); a conflict is said in the row's text of each of its workspaces and by one
    warning line above the list, not by the mockup's strip under the row (a row is one unit in the
    settings kit). The empty state, title and description are the mockup's.
*   **Not done.** Cold-start size probe on the author's cache (a read-only `sqlite3` query on a copy
    of `cache.sqlite`): left to the author. Links that arrive through a sync (not live) after the
    one-time scan do not teach, as designed.
