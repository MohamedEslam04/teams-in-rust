# Ticket links (AGH-123 opens Linear)

* **Author:** Mohamed Eslam
* **Date:** 2026-12-17
* **Inputs:** one Goldfish brainstorm over five concepts (this brief and
  [waiting on me](concepts_brief_waiting_on_me.md), [my day](concepts_brief_my_day.md),
  [global shortcuts](concepts_brief_global_shortcuts.md),
  [meeting summaries](concepts_brief_meeting_summaries.md)); code under `crates/render`,
  `crates/ironteams/src/backend`, `crates/store`.

## Reviewer status

| Reviewer | Lens | Status |
| --- | --- | --- |
| `egm-design` | Architecture and design | completed |
| `egm-codebase-details` | Code accuracy and reuse | completed |
| `egm-zoom-out` | Scope and simplicity | completed |
| `egm-comprehension` | Naive reader and end user | completed |
| `egm-implementation-readiness` | Buildability, rollout | completed |
| `egm-structural` | Crate structure and maintenance | completed |
| `egm-inventive-catalyst` | Contradictions and transforms | completed |

## Overview

People write ticket ids such as `AGH-123` or `PRO-456` in chat text without a link. IronTeams
would show those ids as links that open the Linear issue in the browser. The visible text stays
`AGH-123`.

The hypothesis under review: the link target is learned from real
`linear.app/<workspace>/issue/<PREFIX>-<n>` links seen in chats. No typing, no Linear API key, no
issue status or hover card. A prefix never seen in such a link stays plain text. The change is
display-only and local; nothing changes in Teams.

All seven lenses agree this is the smallest and safest of the five concepts and can ship first.
Learning from real links is also what keeps `UTF-8`, `SHA-256`, `ISO-27001` and `COVID-19` from
turning into links. The open points are about staleness, trust, where the map lives, and what the
user sees before a prefix is learned.

## Analysis

File references are to `/data/personal_projects/teams-in-rust`.

### Major

**1. Messages already drawn will not update when a prefix is learned.** (design, codebase-details,
structural, zoom-out)
- Parsed bodies are memoized in `crates/ironteams/src/backend/msg_memo.rs:41-48` (2,000 rows), keyed
  by a hash of the HTML, reactions, edit mark and delete flag. The learned map is not part of that
  key, so rows stay plain until edited or evicted.
- Precedent for the fix: `render.rs:1370` already XORs the mention colour into the version. Mix a
  "learned map revision" number into the key the same way, or clear the memo when the map changes.

**2. The learned map is a trust boundary.** (design, structural, comprehension,
implementation-readiness, inventive-catalyst)
- Under "learn from any chat", one message containing `linear.app/evil/issue/AGH-1` from a guest or
  external chat re-points every later AGH link. Linear workspaces are free to create, so this is a
  phishing path as well as a source of "my links go to the wrong place" reports.
- Short prefixes (ENG, PRO, OPS, DEV, WEB) are shared across companies.
- Agreed rules: learn only from the exact host `linear.app`; learn only from the
  `/<workspace>/issue/<PREFIX>-<n>` form (with or without a trailing title slug); cap the map size.
- Not agreed: what happens when one prefix is seen with two workspaces. See "Where the reviewers
  disagree".

**3. Per account, not global.** (structural, design, codebase-details, inventive-catalyst)
- Each account and tenant already has its own cache database (`cache-<label>[-<tenant>].sqlite`).
  A guest tenant or a personal account may use a different Linear workspace under the same prefix.
- The store's `kv` table is per account and survives "Clear cache" unless the key is listed in
  `kv_keys` (`crates/store/src/lib.rs:1318-1366`). Reminders already use this pattern
  (`remind:<own MRI>`, `backend/remind.rs:24`). No schema migration is needed, which keeps rollback
  safe (`migrations.rs:176-184` makes older binaries refuse a newer schema).

**4. Cold start looks like a bug.** (comprehension, zoom-out, implementation-readiness)
- Right after install nothing links. Later `AGH-12` links while `PRO-9` does not, because nobody
  pasted a PRO link yet. The user cannot tell "not learned yet" from "broken".
- Mitigations raised: a bounded backfill scan of the cache at first use
  (`Store::messages_containing(None, "linear.app/", N)`, `crates/store/src/lib.rs:607-633`, a LIKE
  scan, not the FTS tokenizer); learning from Linear's issue cards that are already drawn; giving
  the user's own sent links more weight.
- Probe before building: count how many distinct prefixes the author's cache teaches today.

**5. Which surfaces get links.** (codebase-details, design)
- Only message bubbles go through `render::linkify` (`msg_memo.rs:73`, `markdown.rs:850-857` and
  `:1043`, `render/src/rich/mod.rs:128`). Chat-list previews, notifications, search snippets, Saved
  and reply quotes use other text paths. The brief must say "message bubbles" or list every surface.
- A ticket link enters `Parsed.urls`, so "Open link" and "Copy link" in the message menu work for
  free (`message_menu.slint:134-147`).

**6. Matching rules.** (comprehension, codebase-details, design)
- `linkify_spans` (`crates/render/src/links.rs:184-216`) already skips existing links, mentions and
  code. A draft Claude wrote as `[AGH-123](https://…)` is therefore left alone.
- `find_urls` only finds `http(s)://` and `www.`; a ticket pass is a new function, not an addition
  to `find_urls` (the composer uses it too).
- Needed: a word boundary rule like `links.rs:168-170` (`XAGH-123`, `AGH-123abc`, an id inside a URL
  path stay plain), Arabic letters and punctuation count as boundaries, and a case rule. Design
  suggests uppercase only; comprehension notes lowercase `agh-123` is common in this chat style.

**7. Right-to-left.** (codebase-details, inventive-catalyst, design, zoom-out)
- The renderer strips bidi isolate characters (`crates/render/src/lib.rs:147-152`) and
  `direction_runs` decides direction per line (`markdown.rs:460-490`). Inside Arabic text
  `AGH-123` can show as `123-AGH`. Making it a link does not fix that; the link span has to be laid
  out as one left-to-right run, checked with a UI screenshot test (`ui_tests/audit_shots.rs`).

### Minor

- Tenants that rewrite links (Safe Links) percent-encode the Linear URL; no unwrapping exists in the
  crates, so those links will not teach. State it as a known gap.
- Observability: log at debug when a prefix is learned or changes (prefix and workspace slug only),
  and include the learned list in the diagnostic bundle so a wrong mapping can be found.
- The map must stay UI-only. It is learned from every chat including Blocked ones; giving it to the
  MCP server would leak workspace names from unshared chats (`mcp-access-control.md:44`). Claude
  already writes ticket links in drafts itself, so no MCP work is needed.

### Contradiction and transform

No setup vs. the right workspace: the hypothesis resolves most of it by learning. The remaining
contradiction is "learn from anyone" vs. "do not let anyone redirect my links". Transforms raised:
segment the map by account; weigh evidence (count per prefix and workspace, the user's own sent
links count most); on a tie, prefer the workspace seen in the same conversation; offer a one-time
menu choice instead of a typed setting.

**Ideal Final Result:** `AGH-123` becomes a link the first time anyone in that account has posted
any AGH link, with zero network calls, zero settings, and no way for one outside message to change
where it points.

### Where the reviewers disagree

- **Conflict rule for one prefix with two workspaces.** Structural and implementation-readiness:
  treat it as unknown and leave it plain (plain beats a wrong link). Design: majority by evidence
  count, user's own links weighted. Inventive-catalyst: workspace seen in the same conversation,
  then most recent. Zoom-out: last seen wins, since two workspaces are rare.
- **Where the map lives.** Four lenses: per account in `kv`. Zoom-out and implementation-readiness:
  one per-device config file (like `snippets.json`), because a Linear workspace is not tied to a
  Teams account; implementation-readiness notes the privacy point that a work chat would then teach
  a mapping used in a personal account.
- **Prefixes never seen.** Inventive-catalyst proposes a right-click item "Open in Linear
  (<workspace>)" on an unknown ticket-shaped token when at least one workspace is learned;
  comprehension asks for a read-only list in Settings with a Remove action. Zoom-out would add
  neither.

## Goals vs. Non-Goals

* **In-Scope Goals:**
  * Ticket ids in message bubbles render as links to the learned Linear workspace; visible text
    stays the id.
  * Learning only from `linear.app/<workspace>/issue/<PREFIX>-<n>` links, at arrival and once from
    the cache.
  * Map kept per account (pending the decision below), surviving restarts and Clear cache.
  * Already-drawn messages update when a prefix is learned.
  * Ids in code, existing links, mentions and inside other words stay plain.
  * Correct display inside Arabic sentences, checked by a screenshot test.
* **Out-of-Scope Non-Goals:**
  * Linear API key, issue title, status or hover card.
  * Any change to messages in Teams, or to what others see.
  * Typed prefix or workspace settings.
  * Jira or other trackers.
  * Exposing the map to the MCP server.

## Alternatives Weighed

* **Link any `ABC-123` pattern to one configured workspace.** Rejected in review: links `UTF-8`,
  `SHA-256`, `COVID-19`; needs a typed setting.
* **Linear API lookup per id.** Rejected by author: needs a key and network calls.
* **A typed prefix-to-workspace table in Settings.** Rejected: project rule prefers learning or
  pickers over free text.
* **One global map for all accounts.** Rejected by four lenses: wrong links across tenants. Open
  against the per-device option.
* **Last seen wins on conflict.** Open; weakest against the hijack case.
* **Learning at render time only.** Rejected in review: misses chats not opened.
* **Rebuild the map from the cache on every start, no stored map.** Open; self-heals, but loses
  everything after Clear cache.
* **Menu choice for unknown prefixes.** Open, later slice.

## Key Decisions & Staging for Next Steps

### Carried forward from the author

1. Learned from real Linear links; unseen prefix stays plain. *Flag: define host, link form and
   conflict rule.*
2. No API key, no status, display-only, local. *Kept.*

### Must be decided before `/egm:egm-draft`

- Conflict rule for one prefix with two workspaces (plain, majority, same conversation, last seen).
- Map per account (`kv`, key like `ticket_map:<mri>`) or per device.
- Whose messages teach: anyone's, only people in the tenant, or the user's own weighted higher.
- Case rule (uppercase only or any case).
- Which surfaces show links (bubbles only, or previews and search too).
- Whether there is any user-visible list of learned prefixes.

### Staging

- **Probe (no product code):** count Linear links and distinct prefixes in the author's cache;
  check whether any tenant rewrites links.
- **PR 1:** pure `crates/render/src/tickets.rs`: `learn(&RichText)` and a ticket pass that takes the
  map as a parameter (no global state), with unit tests for boundaries, code, existing links and
  conflict rule.
- **PR 2:** app wiring: learning at arrival (`backend/live.rs:170-188`), one backfill scan, storage,
  memo key revision, Arabic screenshot test.
- **PR 3:** docs (README Features, `crates/render/EGM.md`).

### Decided after the review (2026-12-17, author)

- Learn the prefix-to-workspace map only from links sent by people in the user's own organization (not guests, not external people).
- A prefix seen with two different workspaces stays plain text.
- One map per account.
