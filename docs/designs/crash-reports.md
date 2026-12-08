# Automatic problem reports from every install

*   **Author:** Mohamed Eslam
*   **Status:** Proposed
*   **Date:** 2026-12-08

--------------------------------------------------------------------------------

## Overview

IronTeams installs will report crashes, UI freezes and failures of core actions (sending a message, a call, signing in) to the maintainer automatically, for every account signed in on the install. Each report is a short record built only from fixed fields: what kind of problem, which place in IronTeams's own code, the app version, the operating system and the account kind. No log text, names, message text or account identifiers are sent automatically.

The existing Cloudflare Worker receives the reports on a new route, separate from API drift reports, and opens or updates one issue per distinct problem in the public repository `MohamedEslam04/teams-in-rust`. When the maintainer needs more detail for one issue, they ask for the log on the issue; an install that has that problem shows its user the exact redacted log text, and uploads it only if the user approves. Approved logs are kept in a private store for 30 days.

This design follows [`api-drift-phases-2-4.md`](api-drift-phases-2-4.md). It replaces only that design's decision row 4 and its "Crash reports (a separate design, D2)" item. Its goals G1 (opt-in, off by default) and G2 (typed fields only) stay in force for API drift reports.

## The Problem

The maintainer learns about failures on other people's computers only when someone files a GitHub issue by hand. Most people do not. They stop using the app, or they live with the bug. Releases go out for Linux, Windows and macOS to 50 to 500 installs, but the maintainer tests on two accounts on one Linux machine. Crashes on Windows or macOS, freezes on slow machines, and sign-in failures for account types the maintainer does not use are invisible.

Two partial mechanisms exist today, and neither closes the gap:

*   **"Report a problem"** (Settings > About) writes a redacted log bundle to the Downloads folder, and since PR #244 opens a prefilled GitHub issue. It needs the user to notice the problem, find the button, have a GitHub account and attach the file. Almost nobody does.
*   **API drift reports** are sent automatically, but only when Microsoft changes a field IronTeams reads, and only from installs whose user turned on "Send problem reports", which is off by default.

Meanwhile some detection already runs and is thrown away: the panic hook writes the panic to the local log (`crates/ironteams/src/logging.rs`), and the UI watchdog notices a stall after 5 seconds (`crates/ironteams/src/support/watchdog.rs`), but both only write a log line on the user's machine.

The obvious fix, uploading the log when something fails, is not acceptable. The log contains names of people, chats and meetings, and Microsoft error text that can include a user name or tenant. `diag::redact` removes tokens, emails, MRIs and GUIDs, but not names or free text. For work and guest accounts that data belongs to the employer or the host organisation, and the user cannot agree to its upload for them. IronTeams also promises, in the app, the docs, the README, the site and the package metadata, that reports carry "no message text, no names and no account identifiers". This design keeps that promise and still delivers the signal.

## Goals

*   **G1. Every install reports by default.** On a new install and after an update, reporting is on unless the user, an account exclusion or an organisation switch turns it off. The first run after installing or updating shows a notice that says what is sent and offers "Turn off". Sending does not wait for the notice to be answered.
*   **G2. Automatic reports contain only fixed fields.** Every field is a value from a closed set or a number: kind, event code, code site limited to `crates/…` paths, the last 10 to 20 event codes, a duration bucket for freezes, app version, operating system, account kind, install id. No field can carry log text, a name, a message, an error string or an account identifier. The Worker refuses any report that does not match the schema.
*   **G3. Slice 1 covers three problem kinds:**
    *   `panic`: an uncaught Rust panic. The hook writes a pending file; the next launch sends it before the UI starts, so a crash on startup is still reported.
    *   `freeze`: the UI thread did not respond for 20 seconds or more, as measured by the existing watchdog.
    *   `action_failed`: a named core action failed, at a fixed list of call sites: message send, call join or call drop, sign-in or token refresh. Failures during a known Microsoft outage are not reported.
*   **G4. One issue per distinct problem, not per occurrence.** A problem is identified by its kind and its stable event code or function name, without line number and without version. Repeats update a count, the list of versions, first seen and last seen in the issue body, at most once every 10 minutes. Each install sends a given problem at most once a day, and that limit survives restarts.
*   **G5. Fixed problems stay fixed.** The maintainer marks a fixed problem with a `fixed-in-X` label. Reports from versions older than X do not reopen it. A report from X or later reopens it as a regression. The install's "Reports sent" page shows "Fixed in X" for that problem and suggests updating.
*   **G6. The log is available on request, with the user's approval each time.** When a problem is first reported, the install keeps the redacted log tail on the device. The maintainer can request it on the issue. The next install with that problem shows its user the exact text and uploads it only on "Send". Uploaded logs go to a private store readable only by the maintainer and are deleted after 30 days, or earlier when the user deletes them from "Reports sent".
*   **G7. Control at three levels.** One switch for the install; a per-account exclusion so a work or guest account can be left out; and an organisation-wide off switch that an administrator can set with a file or an environment variable, which hides the switch and sends nothing.
*   **G8. Drift reports are not put at risk.** Crash reports use their own Worker route, their own storage, their own daily budget and their own kill switch. A flood of crash reports cannot stop API drift reports.
*   **G9. Every promise matches what is sent.** Every place that describes what IronTeams sends is rewritten in the same change, and a test fails if the old wording returns.

## Non-Goals

*   **Log text in automatic reports**, even redacted. The log leaves the device only through G6.
*   **Reporting every ERROR or WARN log line.** Only the fixed list of call sites in G3 reports.
*   **One comment per repeat** on the GitHub issue. Repeats change counts in the body.
*   **Native crashes** (a crash in C code, a killed process, out of memory). They leave no Rust panic. An "unclean exit" marker is a later slice.
*   **Stack sampling for freezes.** A freeze report says how long and what the last event codes were, not where the UI thread was stuck.
*   **Detecting Microsoft outages from reports.** G3 suppresses reports during a known outage; it does not detect outages.
*   **A third-party crash service** (Sentry, GlitchTip) in slice 1.
*   **Changing API drift reports.** Their opt-in switch, schema and route stay as they are.

## Open Questions

*   **Legal basis for default-on sending.** Sending starts before the user answers the notice, so the design cannot rely on consent. It relies on legitimate interest for data that identifies no person. This holds only if G2 is true in practice, in particular that the monthly install id plus version, OS and account kind cannot single out a person in a user base of 50 to 500. Needs a short written assessment and a named contact in `docs/privacy.md` before release.
*   **Panics inside tokio tasks.** Tokio catches a panic in a spawned task and the app keeps running. The panic hook still runs, so the plan reports it as a non-fatal panic. Whether non-fatal panics should open issues, or only count in the issue of the same site, is open.

## Critical User Journeys (CUJs)

### CUJ 1: A crash on a user's Windows machine reaches the maintainer

*   **Given**: A user on Windows runs IronTeams 0.3.0 with reporting on (the default). No issue exists for this problem.
*   **When**: IronTeams panics while opening a chat and closes. The user starts it again.
*   **Then**: Before the UI appears, the install sends a `panic` report with the code site `crates/ironteams/src/…::open_chat`, the last event codes, version 0.3.0, Windows, work account. Within a few minutes a new issue appears in `MohamedEslam04/teams-in-rust` with the label `crash`, count 1, versions 0.3.0. The user's "Reports sent" page shows the report exactly as it was sent.

### CUJ 2: The same crash on 40 installs makes one issue

*   **Given**: The issue from CUJ 1 exists.
*   **When**: 40 other installs, on 0.3.0 and 0.3.1, hit the same panic over two days; some of them crash 10 times.
*   **Then**: Still one issue. Its body shows about 40 installs, the versions 0.3.0 and 0.3.1, first seen and last seen. Each install sent the report at most once a day. No comments were added.

### CUJ 3: The maintainer asks for a log and a user approves it

*   **Given**: The issue from CUJ 2 does not show enough to find the cause.
*   **When**: The maintainer requests the log on the issue. The next day an install that has this problem in its saved snapshots reports it again.
*   **Then**: That install shows its user a dialog with the exact redacted log text it would send, and "Send" and "Don't send". The user reads it and presses "Send". The log goes to the private store. The issue says "A log was received" with no content. The maintainer reads it through the private store. 30 days later it is deleted.

### CUJ 4: A fixed crash does not come back as noise

*   **Given**: The maintainer fixed the crash in 0.3.2 and labelled the issue `fixed-in-0.3.2`, then closed it.
*   **When**: Installs still on 0.3.1 report the crash. Later one install on 0.3.3 reports it.
*   **Then**: Reports from 0.3.1 update the counts in the closed issue without reopening it, and those installs show "Fixed in 0.3.2" with a suggestion to update. The report from 0.3.3 reopens the issue as a regression.

### CUJ 5: A user excludes their work account

*   **Given**: A user has a personal Teams free account and a work account in the same install. The update to the version with this feature has just been installed.
*   **When**: The notice appears on first run. The user opens Settings > Privacy and excludes the work account.
*   **Then**: Problems in the personal account's window are reported; problems in the work account's window are not, and its "Reports sent" stays empty. Reports sent in the moments before the user excluded the account are listed in "Reports sent" so the user can see what left.

### CUJ 6: An organisation turns reporting off

*   **Given**: An administrator deploys IronTeams to 50 company machines.
*   **When**: They set the documented organisation switch (a file in the system configuration folder, or an environment variable) before the first run.
*   **Then**: No install sends anything, no notice is shown, and Settings > Privacy says reporting was turned off by the organisation.

### CUJ 7: A crash storm does not stop drift reports

*   **Given**: A bad release makes every install panic at startup.
*   **When**: Hundreds of reports arrive within an hour.
*   **Then**: The crash route opens one issue and then only updates counts; its own daily budget limits new issues. Drift reports, on their own route with their own budget, keep working. The maintainer can turn the crash route off with its kill switch without redeploying the app.

## Technical Plan (Architecture)

### Summary of decisions

| Question | Decision | Why |
| --- | --- | --- |
| What leaves the device automatically | A typed `CrashReport` with closed-set fields only | Keeps the existing promise; the Worker can validate every field |
| Where reports go | New Worker routes under `/v1/crash`, a new Durable Object class `Crashes`, issues in the public repository with label `crash` | Separate budget and kill switch from drift (G8); users can see known problems |
| Problem identity | `crash:<kind>:<code>` for freezes and action failures, `crash:panic:<file>` for panics (no line, no version) | Stable across commits and releases (G4) |
| Install id | The existing monthly id from `reports/install_id.rs` | No new identifier; it changes every month |
| Switch | New pref `crash_reports` (default on), separate from `send_problem_reports` | The old pref is already saved as `false` on most installs, so changing its default would reach only installs that never saved settings |
| Asking for a log | The maintainer adds the label `needs-log` to the issue | The Worker already reads the issue when it updates it, so no extra GitHub calls |
| Delivering the request | In the reply to the next report of the same problem | No extra traffic from installs that have no problem |
| Microsoft outages | The app does not report network errors, 429 or 5xx answers; the Worker adds `possible-outage` when one action-failure code comes from 5 or more installs within 15 minutes | Most outage noise never leaves the device, and the rest is marked instead of hidden |
| Organisation switch | `IRONTEAMS_REPORTS=off`, or a policy file in a fixed system folder | No system-wide config exists today; both are simple for administrators |

### Data flow

```text
 IronTeams process (one per account window)
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ panic hook ───► pending/<key>.json (std::fs only, no locks)              │
 │ watchdog Frozen ≥20 s ─► pending/freeze.json ; Back(gap) ─► report now   │
 │ outbox / call / sign-in / token refresh ─► crash::failed(code)           │
 │ trail::log(&Cmd) ─► ring buffer of the last 20 command names             │
 │                                                                          │
 │ crash::gate: pref on, account not excluded, no org switch, not demo      │
 │ crash::daily: send each key at most once a day (create_new day file)     │
 │ crash::snapshot: first time a key fires, save redacted log tail locally  │
 │ crash::sender ──POST /v1/crash──────────────────────────────┐            │
 │ crash.jsonl (Reports sent)  ◄── reply {accepted, fixed_in?, want_log?}   │
 │ log dialog (exact text, Send / Don't send) ──POST /v1/crash/log──┐       │
 └──────────────────────────────────────────────────────────────────┼───────┘
                                                                    │
 Cloudflare Worker                                                  ▼
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ /v1/report  ─► Issues DO (drift, unchanged)                              │
 │ /v1/crash   ─► validateCrash ─► rate limits ─► Crashes DO                │
 │                 Crashes DO: keys, seen, budget, outage window, log tokens│
 │                 ─► GitHub: create or update issue, label crash           │
 │ /v1/crash/log ─► token check ─► R2 bucket CRASH_LOGS (30-day lifecycle)  │
 │ DELETE /v1/crash/log/<id> ─► delete token check ─► R2 delete             │
 └──────────────────────────────────────────────────────────────────────────┘
```

### The report

`CrashReport` (Rust, `deny_unknown_fields`; mirrored in the Worker) has these fields:

| Field | Values | Notes |
| --- | --- | --- |
| `v` | `1` | Schema version |
| `install` | 32 hex characters | The monthly install id |
| `app_version` | semver | `CARGO_PKG_VERSION` |
| `os` | `linux`, `windows`, `macos` | `std::env::consts::OS` |
| `arch` | `x86_64`, `aarch64` | `std::env::consts::ARCH` |
| `account_kind` | `work`, `personal`, `guest` | Guest when the window's tenant is not the account's home tenant |
| `kind` | `panic`, `freeze`, `action_failed` | |
| `code` | a name from the code list | For `panic` always `panic`; see below |
| `site` | `crates/<crate>/src/<path>.rs` or `<dependency>` | Panics only; empty otherwise. Any path that does not start with `crates/` becomes `<dependency>` |
| `line` | number | Panics only. Shown in the issue, not part of the key |
| `fatal` | `true`, `false` | Panics only: whether the process ended without a clean exit |
| `bucket` | `20-60s`, `1-5m`, `over-5m` | Freezes only |
| `trail` | up to 20 names from the `Cmd` variant list | Only variant names such as `SelectChat`, never their arguments |
| `notice` | number | The notice version the install had shown when it sent (0 = not yet shown) |

The panic message, the backtrace, error strings, HTTP bodies, chat ids and user names are never fields.

The code list for slice 1 (a closed set kept in one Rust file and exported for the Worker, the same way drift exports `api/openapi.json`):

| Code | Emitted at | Not emitted when |
| --- | --- | --- |
| `send.rejected` | `backend/outbox.rs`, the `Rejected` arm before `store.mark_failed` | `Outcome::Offline` (transient errors are requeued) |
| `call.join_failed` | `backend/call/live/join.rs`, the join `Err` branch | the error is a network error, 429 or 5xx; the video-refusal fallback |
| `call.dropped.408`, `call.dropped.410`, `call.dropped.4xx` | `backend/call/ending.rs`, `by_service` when the code is 400 or more | 5xx (Teams side); the user left |
| `signin.failed.<kind>` | `main.rs`, both `sign-in failed` sites, with `<kind>` from `sign_in_failure::describe` (`personal`, `blocked-device`, `blocked-browser`, `no-browser`, `closed`, `other`) | the user closed the window (`closed` is sent only after 3 in a row) |
| `token.refresh_rejected` | `teams-proto/src/auth.rs` and `client.rs` refresh failures, through a failure sink like `drift::set_sink` | network errors, 429, 5xx |
| `freeze.ui`, `freeze.runtime` | `support/watchdog.rs`, the `Frozen` and `Back` arms | stalls under 20 s; the machine slept |

### Capturing problems on the device

*   **Panics.** `logging::install_panic_hook` keeps writing the log line as today, then, only if the `CRASH_REPORTS` atomic flag is on, writes `reports/<account>/pending/panic-<n>.json` with `std::fs::write` (no tracing call, no mutex). At most 5 pending panics per run. A panic inside `drift::guarded` is skipped: `teams_proto::drift` sets a thread-local flag while its guarded body runs, and the hook reads it. At the next start a background thread (its own current-thread tokio runtime, started right after `logging::init` and before the UI) sets `fatal` from `launch.json`'s `unclean` flag, sends each pending file, and deletes it on a `202` or a `4xx`. Files that could not be sent stay for the next start; files older than 7 days are deleted.
*   **Freezes.** The watchdog's monitor thread calls `crash::freeze_started(side)` when a side has been silent for 20 seconds; this writes `pending/freeze.json`. On `Back(gap)` it deletes that file and sends a report with the bucket. If the app is killed while frozen, the next start sends the pending file with bucket `over-5m`.
*   **Action failures.** Each emit point calls `crash::failed(code)`, which returns at once and does the work on the backend runtime.
*   **Trail.** `trail::log(&Cmd)` also pushes the variant name into a 20-entry ring buffer behind a `Mutex` that is never held across I/O. The panic hook reads it with `try_lock` and sends an empty trail if the lock is busy.

### Gate, daily limit and snapshot

*   **Gate.** A report is built only when all hold: `CRASH_REPORTS` is on (mirror of `GeneralPrefs.crash_reports`, like `LINK_PREVIEWS`); the window's account label is not in `GeneralPrefs.crash_excluded`; the organisation switch is not set; `update_check::network_allowed()`.
*   **Daily limit.** Before sending, the app creates `reports/days/<YYYY-MM-DD>/<sha256(key)>` with `create_new`. If the file exists, another process of this install already sent that key today, and nothing is sent. Day folders older than today are deleted at start. The limit is per install, shared by all account windows.
*   **Snapshot.** The first time a key is sent from this install (no snapshot file exists), the app saves the last 400 lines of the current log, passed through `diag::redact`, to `reports/<account>/snapshots/<sha256(key)>.log`. At most 20 snapshots; older than 30 days are deleted at start. Nothing reads them except the log dialog.

### The Worker

*   **Routes.** `POST /v1/crash` (body up to 4 KiB), `POST /v1/crash/log` (body up to 64 KiB), `DELETE /v1/crash/log/<id>`. `/v1/report` and the `Issues` class do not change.
*   **Validation (`validateCrash`).** Exact field set, values from the closed sets above, `site` matches `^crates/[a-z0-9_-]+/src/[A-Za-z0-9_/]+\.rs$` or equals `<dependency>`, `code` is in the exported code list, `trail` names are in the exported `Cmd` list, `app_version` at or above `MIN_CRASH_VERSION`. `ACCEPT_CRASHES` set to anything but `true` answers `403 {"stop": true}`, which stops crash sending for the process and leaves drift alone.
*   **Rate limits.** The existing `RL_INSTALL` and `RL_IP` bindings, with the same keys.
*   **`Crashes` Durable Object** (one global instance, SQLite, migration tag `v2`). Tables: `keys` (as `Issues`, plus `fixed_in`, `lines` and `want_log`), `seen`, `budget` (its own `NEW_CRASH_ISSUES_PER_DAY`, default 10), `recent` (action-failure code, install hash, time; kept 15 minutes), `log_tokens` (token, key, expiry, used). It reuses the issue logic of `Issues`: one issue per key, body edits at most every 10 minutes and only when the body changed, distinct installs counted by hashed install id, versions capped at 20, a pending marker to recover a lost create.
*   **Issue content.** Title `crash: <kind> <code or site>`. Labels `crash` and `crash:<kind>`. Body: a hidden marker `<!-- crash-key: KEY gen: N -->`, a table of installs, versions, OS, account kinds, first and last seen, the lines seen for a panic, the fatal and non-fatal counts, the most common trails (top 3), and "Logs received: N". No free text from any install.
*   **`fixed-in-X`.** When the Worker reads the issue (on a body update), it stores `X` from a `fixed-in-X` label. A report from a version below `X` updates counts only and never reopens the closed issue; the reply carries `fixed_in: "X"`. A report from `X` or later on a closed issue opens a linked regression issue, as drift does today.
*   **`possible-outage`.** For `action_failed` reports, when 5 or more distinct installs send the same code within 15 minutes, the Worker adds the label `possible-outage` to that issue.
*   **Asking for a log.** When the issue has the label `needs-log` and fewer than 3 logs were received for it, the reply to the next report of that key carries `want_log: {token, expires}` (a random 32-byte token, valid 24 hours, single use, stored in `log_tokens`). After 3 logs the Worker removes `needs-log`.
*   **Receiving a log.** `POST /v1/crash/log` with the token and the text. The Worker checks the token, stores the text in the R2 bucket `CRASH_LOGS` under `<sha256(key)>/<uuid>.log`, marks the token used, bumps "Logs received", and answers `{id, delete_token}`. The bucket has a lifecycle rule that deletes objects after 30 days. The maintainer reads logs with `wrangler r2 object get`; there is no read route.
*   **Deleting a log.** `DELETE /v1/crash/log/<id>` with the delete token removes the object.
*   **GitHub.** Same App and installation as drift. `github.ts` takes the label and the user agent as parameters instead of constants.

### In the app

*   **Prefs** (`crates/appearance/src/general.rs`): `crash_reports: bool` (serde default `true`), `crash_notice: u32` (the notice version the user has seen; 0 = never), `crash_excluded: Vec<String>` (account labels). The default `true` applies to every existing install, because no saved file has the field yet.
*   **Notice.** On start, if `crash_notice < CRASH_NOTICE` (1) and reporting is not turned off by the organisation, the main window shows a banner: what is sent, "Turn off", "Details" (opens Settings > Privacy), "OK". Any button sets `crash_notice`. Sending does not wait for it.
*   **Settings > Privacy.** A new section "Crash reports" with the switch, one row per account with "Don't report from this account", and the text "Turned off by your organisation" instead of the switch when the organisation switch is set. The existing "Send problem reports" (API drift) section stays as it is.
*   **Organisation switch.** `IRONTEAMS_REPORTS=off`, or a file `policy.json` containing `{"problem_reports": false}` in `/etc/ironteams/` (Linux), `%ProgramData%\IronTeams\` (Windows) or `/Library/Application Support/IronTeams/` (macOS). Either turns off crash reports and API drift reports and hides the notice.
*   **Reports sent.** Shows drift and crash reports together, newest first. Crash rows say in words what was sent ("A crash in crates/ironteams/src/backend/outbox.rs, sent with version 0.3.0"), with the exact JSON underneath, "Fixed in X, update to get the fix" when the reply said so, and for an uploaded log, "Delete the log I sent".
*   **Log dialog.** When a reply carries `want_log` and a snapshot for that key exists, the app shows a dialog with the full snapshot text in a scrollable box, the sentence "This text will be kept for 30 days and only the IronTeams maintainer can read it", and "Send" / "Don't send". Nothing is sent without "Send". If there is no snapshot, nothing happens.

## Alternatives Considered

### Alternative A: Upload the redacted log with every report

*   **Pros**: The maintainer sees the full context of every problem at once, with no round trip.
*   **Cons**: `diag::redact` removes tokens, emails, MRIs and GUIDs but not names of people, chats or meetings, panic messages, device names or Microsoft error text, which can include a user name or tenant. For work and guest accounts the data belongs to the employer or host organisation. It breaks the promise "no message text, no names and no account identifiers" in the app, docs, README, site and package metadata. The Worker refuses bodies over 4 KiB and its phone pattern matches every ISO timestamp, and GitHub cannot attach files, keep them for a limited time or erase them.
*   **Reason for Rejection**: Rejected by author: the redacted log leaves the device only when the maintainer asks for it on one issue and the user approves that one upload (G6).

### Alternative B: Issues in a separate private repository

*   **Pros**: Text from installs would not be public. Crash noise would not mix with feature work in the main tracker.
*   **Cons**: Needs a second App installation and a per-route repository setting. Users cannot see that their problem is already known, so they file duplicates by hand. With typed fields only there is no text to hide.
*   **Reason for Rejection**: Rejected by author: reports carry no free text, so the public repository is safe and lets users see known problems.

### Alternative C: The app version as part of the problem key

*   **Pros**: Each release gets its own issue, so it is clear which version a report came from.
*   **Cons**: Every release reopens every known problem as a new issue. With the daily limit of 10 new issues, one release would spend about three days of budget on duplicates while real new crashes wait.
*   **Reason for Rejection**: Rejected by author: the key is the kind plus a stable code or file. Versions are listed inside the issue, and `fixed-in-X` decides when a report means a regression.

### Alternative D: Report every ERROR (or WARN) log line

*   **Pros**: No new code at call sites; everything the log knows would be reported.
*   **Cons**: There are only 8 `error!` calls in 7 files, while the failures that matter are logged at `warn!` at about 716 call sites. A log line has no file and line to group on, and its text is free text.
*   **Reason for Rejection**: Rejected by author: a fixed list of typed codes at chosen call sites (the code list in the Technical Plan).

### Alternative E: Turn on the existing "Send problem reports" by default

*   **Pros**: No new pref, no new switch in Settings.
*   **Cons**: Prefs are saved as a whole struct, so every install that saved any setting since Phase 2 already holds `"send_problem_reports": false`. A new default would reach only installs that never saved settings, giving two groups that cannot be told apart. It would also change drift reports from opt-in to default-on, against G1 of the drift design.
*   **Reason for Rejection**: Rejected in drafting: a new pref `crash_reports` with default `true`, which no saved file contains yet, so it reaches every install.

### Alternative F: Sentry or GlitchTip

*   **Pros**: Grouping, release tracking, breadcrumbs, spike protection, retention and deletion exist already; the `sentry` crate integrates with `tracing`.
*   **Cons**: Sentry's hosted service means a third party holds the reports; GlitchTip means running and paying for a server. Neither removes the need for typed, text-free payloads, and the Sentry client sends free-text messages and breadcrumbs by default, which would have to be stripped. Issues would live outside GitHub, where the rest of the work is tracked.
*   **Reason for Rejection**: Rejected by author for slice 1: the existing Worker already does grouping, counting, budgets and GitHub issues. To be weighed again if the volume outgrows the Worker (Future Improvements).

### Alternative G: Encrypted log upload to R2 for every report ("lockbox")

*   **Pros**: Logs would be ready when the maintainer needs one, and nobody but the maintainer could read them.
*   **Cons**: The data still leaves the device without the user seeing it, which is the problem Alternative A has. It adds key management and a retention policy for data nobody may ever read.
*   **Reason for Rejection**: Rejected in brainstorm review: the log is uploaded only on request with per-upload approval.

### Alternative H: A daily check for log requests from every install

*   **Pros**: A requested log arrives faster, without waiting for the problem to happen again.
*   **Cons**: Every install contacts the Worker every day even when it has no problem, which is new traffic from every user and a new reason to explain in the privacy notice.
*   **Reason for Rejection**: Rejected by author: the request rides on the reply to the next report of the same problem.

### Alternative I: A comment command or an admin route to ask for a log

*   **Pros**: A comment like `/need-log` leaves a visible record; an admin route works without GitHub.
*   **Cons**: Reading comments needs a webhook or extra GitHub calls per report; an admin route needs a second secret to protect.
*   **Reason for Rejection**: Rejected by author: the `needs-log` label, which the Worker sees when it already reads the issue.

### Alternative J: A new install id per day, or one only for crash reports

*   **Pros**: A daily id links less; a separate id keeps drift and crash reports of one install apart.
*   **Cons**: A daily id counts an install that crashes every day as many installs. A separate id adds a second identifier file for little gain, since both ids change every month.
*   **Reason for Rejection**: Rejected by author: crash reports reuse the monthly id from `reports/install_id.rs`.

### Alternative K: Microsoft 365 service health to detect outages

*   **Pros**: Microsoft's own statement of an outage, not a guess.
*   **Cons**: Reading service health needs tenant admin rights, which most users do not have, and does not exist for Teams free accounts.
*   **Reason for Rejection**: Rejected by author: the app does not report network errors, 429 or 5xx, and the Worker labels a burst from 5 or more installs within 15 minutes as `possible-outage`.

--------------------------------------------------------------------------------

## Non-Functional Requirements

*   **Privacy.** Every automatic field is from a closed set or a number, checked twice: by `deny_unknown_fields` and the code lists in the app, and by `validateCrash` in the Worker. A field that cannot be validated is not added. Logs leave only through the log dialog. The Worker stores no IP address; rate-limit counters are short-lived. R2 objects are deleted after 30 days by a lifecycle rule. The legal basis (legitimate interest) must be written down in `docs/privacy.md` with a contact before the release that turns sending on.
*   **Security.** The public `/v1/crash` route accepts only text-free reports, so a forged report can only name a real code or a `crates/…` file; rate limits per install and per IP bound floods. The log route needs a single-use token that only the Worker hands out, in reply to a report of a problem the maintainer marked `needs-log`. The GitHub App key and the R2 bucket stay in the Worker's secrets and bindings; a leaked App key exposes issue writing only, and logs are not in GitHub.
*   **Performance.** No work happens on the UI thread: emit points only push a small value to the backend runtime. The panic hook writes one small file. The start-up sender runs on its own thread with a 10-second timeout and never delays the window. Snapshots read at most the last 400 lines of the log once per new key per install.
*   **Cost.** At 500 installs with dedup (one report per key per install per day) the Worker sees at most a few thousand requests a day, well inside the Workers free plan (100,000 requests a day) and the Durable Objects and R2 free tiers. The 10-new-issues-a-day budget and the 10-minute edit interval keep GitHub calls low.
*   **Observability.** The `Crashes` object keeps daily counters (received, held, invalid by rule, rate-limited, stopped, GitHub failed, logs received) for 30 days, so the maintainer can tell "no problems" from "reports are being refused".
*   **Rollout and rollback.** The Worker ships first and is inert until an app version sends. The app ships the capture code with sending off; the release that turns sending on carries the notice and the rewritten privacy texts. Rollback without an app release: set `ACCEPT_CRASHES` to anything but `true` (installs stop for the rest of their run), or raise `MIN_CRASH_VERSION`. Drift reports are unaffected by both.

--------------------------------------------------------------------------------

### Additional Resources

*   [`docs/designs/api-drift-phases-2-4.md`](api-drift-phases-2-4.md): the problem-report pipeline this design extends; its D2 requirements are this design's checklist.
*   [`docs/privacy.md`](../privacy.md): the privacy promise to rewrite.
*   `worker/README.md`: Worker deploy, secrets and kill switches.
*   PR #244: "Open an issue on GitHub" after Report a problem, the manual path that stays.

### Future Improvements

*   **Unclean exit without a panic** (killed process, out of memory, native crash): a report from `launch.json`'s `unclean` flag when no pending panic explains it.
*   **More action codes**: file upload, OneDrive, calendar writes, Workflows, after slice 1 shows the volume.
*   **Symbolicated panics**: upload debug symbols for each release to a private store so a panic site can be resolved to a function name, which gives a finer key than the file.
*   **Sentry or GlitchTip**, if the volume outgrows the Worker or grouping by file proves too coarse.
*   **"Fixed in X" as an in-app nudge**: offer the update from the Reports sent row.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

Four PRs, merged in order. PR 2 ships with sending switched off at compile time (`crash::SENDING = false`); PR 3 switches it on together with the notice and the rewritten privacy texts, so no release sends before users are told. No local builds: every PR is verified by CI (Rust `check`, `clippy`, `clippy-tests`, tests and UI pictures; Worker `tsc` and `vitest`).

### PR 1: Worker crash route (`feat/crash-worker`)

#### 1. `worker/src/index.ts` (Modify)

*   **Type / Scope**: TypeScript, Worker entry.
*   **Proposed Changes**: Dispatch `POST /v1/crash` to the crash handler, `POST /v1/crash/log` to the log upload handler, `DELETE /v1/crash/log/<id>` to the log delete handler. `/v1/report` stays exactly as it is. Each crash route checks its own declared size first (4 KiB for reports, 64 KiB for logs). Export the new Durable Object class `Crashes`.

#### 2. `worker/src/crash/validate.ts` (Create)

*   **Type / Scope**: TypeScript, validation.
*   **Proposed Changes**: `validateCrash(body, env): {ok: CrashReport} | {invalid: rule} | {stop: true}`. Exact field set of the Technical Plan's report table; `kind`, `os`, `arch`, `account_kind`, `bucket` from fixed lists; `code` and every `trail` name from `api/crash/codes.json`; `site` regex or `<dependency>`; `line` a positive integer under 1,000,000; `install` 32 lowercase hex; `app_version` semver at or above `MIN_CRASH_VERSION`; `ACCEPT_CRASHES !== "true"` gives `{stop: true}`. Runs the existing PII patterns from `patterns.ts` on `site` only.

#### 3. `worker/src/crash/crashes.ts` (Create)

*   **Type / Scope**: TypeScript, Durable Object `Crashes`.
*   **Proposed Changes**: SQLite tables `keys` (key, issue, gen, state, installs, versions JSON, oses JSON, kinds JSON, lines JSON, fatal, nonfatal, trails JSON top 3, first_seen, last_day, last_edit, body_hash, pending, prev, fixed_in, want_log, logs), `seen`, `budget`, `recent` (code, install hash, at), `log_tokens` (token hash, key, expires, used), `logs` (id, key, delete token hash, at), `counters` (day, name, count) for `received`, `held` (over budget), `invalid` (by rule), `rate_limited`, `stopped` (kill switch or version), `github_failed`, `logs_received`, kept 30 days. Counters are incremented by the route handler and the object, and read with `wrangler` (no public read route). `report(r)` mirrors `Issues.handle` (open or update one issue per key, 10-minute edit interval, own budget `NEW_CRASH_ISSUES_PER_DAY`), reads labels from the issue on each update to set `fixed_in` (from `fixed-in-X`) and `want_log` (from `needs-log`), never reopens for versions below `fixed_in`, opens a linked regression issue for `fixed_in` or later. Adds `possible-outage` when `recent` holds 5 or more distinct installs for one `action_failed` code within 15 minutes. Returns `{accepted: true, fixed_in?, want_log?: {token, expires}}`; a token is issued only when `want_log` is set and fewer than 3 logs were received, valid 24 hours, single use. `acceptLog(token, text)` and `deleteLog(id, deleteToken)` update `logs` and the "Logs received" count; after 3 logs it removes `needs-log`.

#### 4. `worker/src/crash/body.ts` (Create)

*   **Type / Scope**: TypeScript, issue text.
*   **Proposed Changes**: `crashKey(r)` = `crash:panic:<site>` or `crash:<kind>:<code>`; `crashTitle`; `crashBody(state)` with the hidden marker `<!-- crash-key: KEY gen: N -->`, the counts table, versions, OS and account kinds, lines seen, fatal and non-fatal counts, top 3 trails, "Logs received: N", and how to request a log (add `needs-log`) and mark a fix (`fixed-in-X`). No text from installs.

#### 5. `worker/src/crash/logs.ts` (Create)

*   **Type / Scope**: TypeScript, R2 access.
*   **Proposed Changes**: `putLog(env, keyHash, text): id` writes `CRASH_LOGS/<keyHash>/<uuid>.log` with `customMetadata` {key hash, received}; `deleteLog(env, id)`. No read function: the maintainer reads with `wrangler r2 object get`.

#### 6. `worker/src/github.ts` (Modify)

*   **Type / Scope**: TypeScript, GitHub client.
*   **Proposed Changes**: Replace the constant `api-drift` label and user agent with parameters, so `Issues` passes `api-drift` and `Crashes` passes `crash` and `crash:<kind>`. Add `getIssueLabels(issue)` (one GET, used only when the body is due for an update) and `removeLabel(issue, name)`. `ensureLabel` creates `crash`, `crash:panic`, `crash:freeze`, `crash:action_failed`, `needs-log`, `possible-outage`.

#### 7. `worker/src/env.ts` and `worker/wrangler.toml` (Modify)

*   **Type / Scope**: Configuration.
*   **Proposed Changes**: Add the `CRASHES` Durable Object binding, the `CRASH_LOGS` R2 binding (bucket `ironteams-crash-logs`), and vars `ACCEPT_CRASHES = "true"`, `MIN_CRASH_VERSION = "0.0.0-0"`, `NEW_CRASH_ISSUES_PER_DAY = "10"`. New `[[migrations]]` tag `v2` with `new_sqlite_classes = ["Crashes"]`.

#### 8. `api/crash/codes.json` and `api/crash/fixtures/*.json` (Create)

*   **Type / Scope**: Shared contract data.
*   **Proposed Changes**: Generated by the app's contract test in PR 2; PR 1 commits a first version by hand with the slice 1 codes and `Cmd` names, plus valid and invalid fixtures, so the Worker tests can run before PR 2.

#### 9. `worker/test/crash-validate.test.ts`, `worker/test/crash-issues.test.ts`, `worker/test/crash-routes.test.ts` (Create)

*   **Type / Scope**: Vitest.
*   **Proposed Changes**: Every fixture in `api/crash/fixtures/` (valid accepted, invalid refused with the right rule); kill switch and minimum version; one issue for many reports; daily budget held; 10-minute edits; `fixed-in-X` blocks reopen below X and opens a regression at X; `possible-outage` at 5 installs in 15 minutes and not at 4; `needs-log` gives a token, a used or expired token is refused, the 4th log is refused, delete works with its token only; each counter goes up for its case; drift `/v1/report` tests still pass unchanged.

#### 10. `worker/README.md` (Modify)

*   **Type / Scope**: Documentation.
*   **Proposed Changes**: The new routes and answers, the one-time setup (`wrangler r2 bucket create ironteams-crash-logs` and the 30-day lifecycle rule), how to read and delete a log, the crash kill switches, the labels, and how to read the daily counters.

### PR 2: Capture and send in the app, switched off (`feat/crash-capture`)

#### 11. `crates/ironteams/src/backend/reports/crash/mod.rs` (Create)

*   **Type / Scope**: Rust module.
*   **Proposed Changes**: `pub const SENDING: bool = false;` (set to `true` in PR 3). `init(data_dir, account_dir, account_label, account_kind)`; `failed(code: Code)`; `freeze_started(side)`, `freeze_ended(side, gap)`; `send_pending_at_start()` (spawns its own thread and current-thread runtime); `gate() -> bool` (SENDING, `CRASH_REPORTS`, not excluded, no organisation switch, `network_allowed()`); `daily_take(key) -> bool` (`create_new` on `reports/days/<date>/<sha256(key)>`, cleans old days at init); pending-file read, write and delete under `reports/<account>/pending/`.

#### 12. `crates/ironteams/src/backend/reports/crash/report.rs` (Create)

*   **Type / Scope**: Rust type.
*   **Proposed Changes**: `CrashReport` with the fields of the Technical Plan, `deny_unknown_fields`, `Kind`, `Bucket`, `AccountKind` enums; constructors `panic(site, line, fatal)`, `freeze(side, gap)`, `failed(code)`; `key()` matching the Worker's `crashKey`; `site_from(path)` returning the `crates/…` path or `<dependency>`.

#### 13. `crates/ironteams/src/backend/reports/crash/codes.rs` (Create)

*   **Type / Scope**: Rust closed list.
*   **Proposed Changes**: `enum Code` for every slice 1 code with `as_str()`; `CMD_NAMES: &[&str]` listing the `Cmd` variant names; a test that every `Cmd` variant has a name (via `trail::name(&Cmd)`) and that the list matches.

#### 14. `crates/ironteams/src/backend/reports/crash/sender.rs` (Create)

*   **Type / Scope**: Rust HTTP.
*   **Proposed Changes**: Like `reports/sender.rs`: URL `<reports base>/v1/crash` (same `IRONTEAMS_REPORTS_URL` base), `reqlog` client, 10-second timeout, retries for 429, 5xx and no answer, `403 {"stop": true}` stops crash sending for the process only. Parses the reply `{accepted, fixed_in?, want_log?}`; stores `fixed_in` in the sent log entry; hands `want_log` to `log_request` (PR 4; in PR 2 it is ignored).

#### 15. `crates/ironteams/src/backend/reports/sent_log.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: Make `SentLog` generic over the report type and file name, so crash reports use `reports/<account>/crash.jsonl` with the same rotation, mode 0600 and lock, and drift keeps `sent.jsonl`. Add an optional `fixed_in` and `log` (id, delete token) to the crash entry. `read_all` returns both kinds merged newest first.

#### 16. `crates/ironteams/src/backend/reports/crash/contract_tests.rs` (Create) and `crates/ironteams/src/backend/reports/mod.rs` (Modify)

*   **Type / Scope**: Rust tests and module wiring.
*   **Proposed Changes**: Write `api/crash/codes.json` and the fixtures from the real types into the CI artifact directory and fail when the committed files differ, as `reports/contract_tests.rs` does for drift. Register `mod crash`.

#### 17. `crates/ironteams/src/backend/trail.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: `pub(crate) fn name(cmd: &Cmd) -> &'static str` (variant name only); `trail::log` also pushes it into a 20-entry ring buffer; `recent() -> Vec<&'static str>` with `try_lock` for the panic hook.

#### 18. `crates/ironteams/src/logging.rs` (Modify)

*   **Type / Scope**: Rust panic hook.
*   **Proposed Changes**: After the existing log line, if `crash::CRASH_REPORTS` is on, `!teams_proto::drift::in_guard()`, and fewer than 5 pending files were written this run, write a `CrashReport::panic` (site and line from `info.location()`, trail from `trail::recent()`) with `std::fs::write` to the pending folder. No tracing call and no lock other than `try_lock` in this path.

#### 19. `crates/teams-proto/src/drift/mod.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: A thread-local `IN_GUARD` set around the body in `guarded`, and `pub fn in_guard() -> bool`.

#### 20. `crates/teams-proto/src/failures.rs` (Create), `crates/teams-proto/src/lib.rs`, `crates/teams-proto/src/auth.rs`, `crates/teams-proto/src/client.rs` (Modify)

*   **Type / Scope**: Rust sink.
*   **Proposed Changes**: `failures::set_sink(Box<dyn Fn(Failure) + Send + Sync>)` and `report(Failure::TokenRefreshRejected)`, called at the refresh-rejected sites in `auth.rs` and `client.rs` when the error is not a network error, 429 or 5xx. `ironteams` sets the sink in `crash::init` to call `crash::failed(Code::TokenRefreshRejected)`.

#### 21. `crates/ironteams/src/support/watchdog.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: In `monitor()`, call `crash::freeze_started(side)` once when a side has been silent for 20 seconds, and `crash::freeze_ended(side, gap)` on `Back(gap)` when the gap was 20 seconds or more. The sleep check stays as it is, so a sleeping machine reports nothing.

#### 22. `crates/ironteams/src/backend/outbox.rs`, `crates/ironteams/src/backend/call/live/join.rs`, `crates/ironteams/src/backend/call/ending.rs` (Modify)

*   **Type / Scope**: Rust emit points.
*   **Proposed Changes**: `crash::failed(Code::SendRejected)` in the `Rejected` arm before `mark_failed`; `crash::failed(Code::CallJoinFailed)` in the join `Err` branch unless the error is a network error, 429 or 5xx; `crash::failed(Code::CallDropped(408|410|4xx))` in `by_service` for codes from 400 to 499.

#### 23. `crates/ironteams/src/main.rs`, `crates/ironteams/src/sign_in_failure.rs` (Modify)

*   **Type / Scope**: Rust start-up and sign-in.
*   **Proposed Changes**: Call `crash::init` next to `start_drift_store()` (not inside it, so `IRONTEAMS_DRIFT=off` does not turn crash reports off), and `crash::send_pending_at_start()` right after `logging::init`. At both `sign-in failed` sites, `crash::failed(Code::SignInFailed(kind))` with `kind` from `sign_in_failure::describe`; `closed` only after 3 in a row (counter kept in `crash`). `sign_in_failure::Shown` gets a `kind_code()` returning the fixed name.

#### 24. `crates/ironteams/src/updater/guard.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: `pub fn previous_unclean() -> bool`, read once at start before the guard resets the flag, used to set `fatal` on pending panics.

#### 25. `crates/appearance/src/general.rs`, `crates/ironteams/src/backend/settings/prefs.rs` (Modify)

*   **Type / Scope**: Rust prefs.
*   **Proposed Changes**: `crash_reports: bool` (serde default `true`, `lenient`), `crash_notice: u32` (default 0), `crash_excluded: Vec<String>` (default empty). `prefs.rs`: `CRASH_REPORTS: AtomicBool` mirror with `set_crash_reports`, applied in `apply_general`; `save_general` keeps the three fields like the others.

#### 26. `crates/ironteams/src/policy.rs` (Create)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: `reports_off_by_organisation() -> bool`: true if `IRONTEAMS_REPORTS=off` or the platform `policy.json` has `"problem_reports": false`. Read once at start. Used by `crash::gate`, by the drift sender's `enabled` check, by the notice and by Settings.

#### 26a. `crates/ironteams/src/backend/reports/crash/snapshot.rs` (Create)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: On the first send of a key from this install, copy the last 400 lines of the current log through `diag::redact` to `reports/<account>/snapshots/<sha256(key)>.log`; keep at most 20; delete those older than 30 days at start.

#### 27. Tests for PR 2 (Create, inside the modules above)

*   **Type / Scope**: Rust unit tests.
*   **Proposed Changes**: Report serialisation and refusal of unknown fields; `site_from` for workspace, registry and absolute paths; keys; daily limit across two simulated processes (two threads, same folder); pending files written by a hook call and removed after a fake `202`; guarded panics skipped; gate off for each of the four reasons; trail names only; the start-up sender with a local `TcpListener` stub (as the drift sender tests do); `SENDING = false` sends nothing; snapshot redaction, the 20-file limit and 30-day cleanup (snapshots are taken even while `SENDING` is false, so they exist when PR 4 lands).

### PR 3: Turn on, with notice, settings and the new promise (`feat/crash-consent`)

#### 28. `crates/ironteams/src/backend/reports/crash/mod.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: `SENDING = true`; `CRASH_NOTICE: u32 = 1`.

#### 29. `crates/ironteams/src/ui.rs`, `crates/ironteams/ui/organisms/notice_banner.slint` (Modify)

*   **Type / Scope**: Rust and Slint.
*   **Proposed Changes**: At start, if `crash_notice < CRASH_NOTICE` and not off by organisation, show the banner "IronTeams now reports crashes and failures without your messages, names or account details." with "Turn off", "Details" and "OK". Any choice saves `crash_notice`; "Turn off" also saves `crash_reports = false`. The banner supports two extra actions if it has only one today.

#### 30. `crates/ironteams/ui/pages/settings_pages.slint`, `crates/ironteams/ui/stores/settings_store.slint`, `crates/ironteams/src/ui/settings/command.rs`, `crates/ironteams/src/ui/settings/push.rs` (Modify)

*   **Type / Scope**: Slint and Rust.
*   **Proposed Changes**: Privacy page section "Crash reports": switch "Report crashes and failures" (command `crash-reports`), one row per account with a switch "Report from this account" (command `crash-exclude` with the label), and when off by organisation a line "Turned off by your organisation" in place of the switches. Store properties `crash-reports`, `crash-org-off`, `crash-accounts` (`[SCrashAccount {label, name, on}]`). The "Diagnostic data" note at `settings_pages.slint:702-705` is rewritten to describe both kinds of reports.

#### 31. `crates/ironteams/ui/pages/settings_reports_sent.slint`, `crates/ironteams/src/ui/settings/push.rs` (Modify)

*   **Type / Scope**: Slint and Rust.
*   **Proposed Changes**: Rows carry a `kind` and a plain sentence ("A crash in crates/ironteams/src/backend/outbox.rs", "The window stopped responding for 1 to 5 minutes", "A message could not be sent"), `fixed-in`, and the exact JSON. The page description at line 68 covers both kinds.

#### 32. `crates/ironteams/src/backend/settings/index.rs` (Modify)

*   **Type / Scope**: Rust settings search.
*   **Proposed Changes**: Entries for "Crash reports" and "Report from this account", with words crash, freeze, failure, telemetry, diagnostic, privacy.

#### 33. Privacy texts (Modify)

*   **Type / Scope**: Documentation, site, packaging, translations.
*   **Proposed Changes**: Rewrite to say that crash and failure reports are on by default and carry no message text, names or account identifiers, that API drift reports stay opt-in, how to turn either off, and what the log request is: `docs/privacy.md` (also the legal basis and a contact), `README.md:668`, `site/index.html`, `site/install.html`, `site/getting-started.html`, `site/faq.html`, `site/platforms.html`, `site/404.html`, `site/troubleshooting.html`, `packaging/io.github.mohamedeslam04.ironteams.metainfo.xml`, `packaging/rpm/ironteams.spec`, `crates/ironteams/src/sign_in_failure.rs` (comment), `crates/diag/src/lib.rs` (comment), and the Arabic strings in `crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po`.

#### 34. `crates/ironteams/src/backend/reports/crash/promise_tests.rs` (Create)

*   **Type / Scope**: Rust test.
*   **Proposed Changes**: Reads the files listed in item 33 with `include_str!` and fails if any still contains "sends nothing about you", "sends no diagnostic data" or "It is off by default" about crash reports, or if `docs/privacy.md` lacks the field list of `CrashReport`.

#### 35. `crates/ironteams/src/ui_tests/settings.rs` (Modify)

*   **Type / Scope**: Rust UI tests.
*   **Proposed Changes**: The switch is on for a fresh home and for a `general.json` that has `"send_problem_reports": false` but no `crash_reports`; turning it off saves; excluding an account saves its label; the organisation switch shows the line and no switch; the notice shows once and each button saves `crash_notice`; Reports sent lists a crash row with its sentence and "Fixed in X".

### PR 4: The log on request (`feat/crash-log-request`)

Snapshots already exist on installs since PR 2 (item 26a); this PR adds the request, the dialog and the upload.

#### 37. `crates/ironteams/src/backend/reports/crash/log_request.rs` (Create)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: On a reply with `want_log` and an existing snapshot, ask the UI to show the dialog with the snapshot text. On "Send", `POST /v1/crash/log` with the token and the text (refused locally over 64 KiB: the oldest lines are cut first), and save the returned id and delete token in the crash entry. On "Don't send", nothing. A delete from Reports sent calls `DELETE /v1/crash/log/<id>`.

#### 38. `crates/ironteams/ui/dialogs/crash_log_dialog.slint` (Create), `crates/ironteams/ui/app.slint`, `crates/ironteams/src/ui.rs` (Modify)

*   **Type / Scope**: Slint and Rust.
*   **Proposed Changes**: A dialog with a read-only scrollable text box holding the full text, the sentence about 30 days and the maintainer, and "Send" / "Don't send". Opened only by `log_request`.

#### 39. `crates/ironteams/ui/pages/settings_reports_sent.slint`, `crates/ironteams/src/ui/settings/command.rs` (Modify)

*   **Type / Scope**: Slint and Rust.
*   **Proposed Changes**: "Delete the log I sent" on rows with a log (command `crash-log-delete`), and "Log deleted" after.

#### 40. Tests for PR 4

*   **Type / Scope**: Rust unit and UI tests.
*   **Proposed Changes**: No dialog without a snapshot; nothing uploaded on "Don't send"; upload with a stub server on "Send"; delete with its token; the dialog shows the exact text (UI test).

### Documentation for all PRs

#### 41. `docs/designs/crash-reports.md` (Create), `docs/designs/README.md`, `docs/designs/api-drift-phases-2-4.md` (Modify)

*   **Type / Scope**: Design docs.
*   **Proposed Changes**: This design saved as `crash-reports.md` and listed in the index; in the drift design, decision row 4 and the D2 item marked "Superseded by crash-reports.md", nothing else changed.

#### 42. `EGM.md` files of touched folders (Modify)

*   **Type / Scope**: Folder docs.
*   **Proposed Changes**: `crates/ironteams/src/backend/EGM.md` (reports/crash), `crates/ironteams/src/ui/settings/EGM.md` (new commands and push functions), `crates/ironteams/src/support/` and `crates/teams-proto/src/` EGM files for the watchdog hooks and the failure sink, in the PR that makes each change.

### Verification Plan

*   **Compilation/Build**: CI `check` and `clippy` on `feat/**` branches (Linux). No local `cargo` (the machine runs out of memory).
*   **Unit Tests**: CI `clippy-tests` and the test job: items 27, 34, 35 and 40; the contract test of item 16 keeps `api/crash/` in step with the Rust types.
*   **Worker**: `.github/workflows/worker.yml`: `npx tsc --noEmit` and `npx vitest run` (item 9); deploy on merge to `dev`.
*   **UI pictures**: the existing "Draw the UI pictures" job for the Privacy page, the notice banner, Reports sent and the log dialog.
*   **End to end, before the release that turns sending on**: a test build pointed at a staging Worker with `IRONTEAMS_REPORTS_URL`; a debug-only `IRONTEAMS_TEST_CRASH=panic|freeze|send` (compiled only with `debug_assertions`) triggers each kind; check one issue per kind in a test repository, counts across two account windows, `fixed-in-X` and `needs-log` round trips, the R2 object and its deletion, and that nothing is sent with the switch off, the account excluded, or `IRONTEAMS_REPORTS=off`.
*   **After release**: watch the Worker counters and the first day of issues; `ACCEPT_CRASHES=false` is the first response to any surprise.

--------------------------------------------------------------------------------

*Drafted with EGM*
