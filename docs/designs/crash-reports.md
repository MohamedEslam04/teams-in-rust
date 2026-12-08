# Crash reports from every install

*   **Author:** Mohamed Eslam
*   **Status:** Proposed
*   **Date:** 2026-12-08
*   **Revision:** Revision 2 after EGM review (2026-12-08)
*   **Predecessors:** [`api-drift-phases-2-4.md`](api-drift-phases-2-4.md): the report pipeline, its Worker and its "Crash reports (a separate design, D2)" requirements.
*   **Review:** the Stage 5 to 9 reports `docs/egm/*_crash_reports.md` and the author decisions D1 to D6 in [`consolidated_review_report_crash_reports.md`](../egm/consolidated_review_report_crash_reports.md).

--------------------------------------------------------------------------------

## Changes after review

| # | Revision 1 | Revision 2 | Source |
| --- | --- | --- | --- |
| 1 | Log on request: R2 store, tokens, `needs-log`, snapshots, log dialog, PR 4 | Removed. The issue body points people who hit the problem to Report a problem (PR #244). Future Improvements | D1 |
| 2 | Kinds `panic`, `freeze`, `action_failed`, with `possible-outage` and a teams-proto failure sink | Kinds `panic` and `freeze` only. Action failures in Future Improvements | D2 |
| 3 | Sending starts before the notice is answered; a `notice` field | Nothing is sent until the notice has been shown once; no `notice` field; the legal assessment gates PR 3 | D3, T9, T28 |
| 4 | Per-account exclusion and policy files | Only `IRONTEAMS_REPORTS=off`, per machine or session, which also stops API drift reports | D4 |
| 5 | Panic key by file in one place, by function in another | `crash:panic:<file>` everywhere, with risk rows | D5 |
| 6 | New `Crashes` Durable Object class and a copied sender | Second instance of a parameterised `Issues`; shared sender transport | D6 |
| 7 | `site` checked by a regular expression | `site` in a closed list generated from git history when the Worker is deployed, or `<dependency>` | T1 |
| 8 | `fatal` from `launch.json` | A clean-exit marker written just before `logging::log_exit` | T5 |
| 9 | Panics inside `drift::guarded` skipped | Every panic reported with `fatal`; a non-fatal panic never opens an issue by itself | T28 |
| 10 | No wire contract, start-up order, send pipeline or risks | Added | T2 to T4, T8, T13 |

## Overview

IronTeams will report to the maintainer when it panics, or when its UI thread or its async runtime does not run for 20 seconds or more. These are **crash reports**, a feature separate from **API drift reports** (the opt-in "Send problem reports" switch) and from **Report a problem** (the redacted bundle the user writes, reads and attaches by hand).

Crash reports are on by default, but nothing is sent until the install has shown a notice that says what is sent and how to turn it off. A report has only typed fields: the kind, the source file and line of a panic, the side and duration bucket of a freeze, the names of the last commands the user gave (never their content), the app version, OS, architecture, account kind and the monthly install id. No log text, panic message, names, message text or account identifiers.

The existing Cloudflare Worker receives them on a new route, `/v1/crash`, and keeps one issue per distinct problem in the public repository `MohamedEslam04/teams-in-rust`, through a second instance of the Durable Object that drift reports use.

## The Problem

The maintainer learns about failures on other computers only when someone files an issue by hand. Releases go to Linux, Windows and macOS for an estimated 50 to 500 installs; the maintainer tests on two accounts on one Linux machine. Panics on Windows or macOS and freezes on slower machines are seen only if a user reports them.

Two mechanisms exist and neither closes the gap. **Report a problem** (Settings > About) writes a redacted bundle and, since PR #244, opens a prefilled GitHub issue; it needs the user to notice the problem, have a GitHub account and attach the file. **API drift reports** cover only changes in Microsoft's answers, and only when the user turned them on. Detection already exists but stays on the device: the panic hook writes the panic to the local log (`logging.rs`), and the watchdog (`support/watchdog.rs`) logs a warning when a side has not run for more than 5 seconds.

Uploading the log is not acceptable. It contains names of people, chats and meetings, and Microsoft error text that can include a user or tenant name; `diag::redact` removes tokens, e-mail addresses, MRIs and GUIDs, not names or free text. For work and guest accounts that data belongs to the organisation.

This design changes the current promise. The app, `docs/privacy.md`, the README, the site and the package metadata say IronTeams "sends nothing unless you turn on problem reports". After this design crash reports are sent unless turned off. What is kept is the other half: reports hold no message text, no names and no account identifiers. PR 3 rewrites every place that states the promise (CR-G7).

## Goals

*   **CR-G1. On by default, told first.** Crash reports are on for new installs and after the update that adds them. Nothing is sent until the notice has been shown once; reports captured before that wait on the device. The notice offers "Turn off".
*   **CR-G2. Typed fields only.** Every field is an enum value, a number, a value from a list exported with the app (`site`, `trail`), or a value in a fixed format (`install`, `app_version`). No field can carry log text, a panic message, a name or an account identifier. The Worker refuses anything outside the wire contract.
*   **CR-G3. Two kinds in slice 1.** `panic`: a Rust panic, caught or not; the hook writes a pending file and the next start sends it, so a panic that ends the process is still reported. `freeze`: the UI thread or the async runtime did not run for 20 seconds or more.
*   **CR-G4. One issue per problem.** A panic is keyed by its file (`crash:panic:<site>`), a freeze by its side (`crash:freeze:ui`, `crash:freeze:runtime`); no line, no version. Repeats update counts in the body at most every 10 minutes. Each install sends a key at most once per UTC day, across restarts and account windows.
*   **CR-G5. Fixed problems stay closed.** With a `fixed-in-X` label on the closed issue, reports below X only count, and a report from X or later opens a linked regression issue. An issue closed as not planned only counts.
*   **CR-G6. Local off switches.** The Settings switch turns crash reports off for the install. `IRONTEAMS_REPORTS=off` in the environment turns off crash and API drift reports on that machine or session.
*   **CR-G7. The texts match what is sent.** PR 3 rewrites every text that describes what IronTeams sends, and a test fails if an old sentence returns or a required one is missing.
*   **CR-G8. Drift keeps its own counters.** Crash reports have their own Durable Object instance (storage, order, daily budget), their own kill switch (`ACCEPT_CRASHES`) and their own rate-limit keys (`crash:` prefix). They share the Worker script, the free-plan request quota and the GitHub App with drift.

**Success metrics** (first month after PR 3): crash issues opened, and the share closed as not planned (target under 25%); distinct installs that reported, from the issue bodies; no drift report answered `429` or `503` because of crash traffic (`wrangler tail` on release day).

## Non-Goals

*   **Log text in reports**, even redacted. People who hit a reported problem attach their own bundle through Report a problem.
*   **In slice 1:** failures of actions (send, call, sign-in, token refresh), per-account exclusion, policy files for administrators, and a third-party crash service (Sentry, GlitchTip). See Future Improvements.
*   **Native crashes** (C code, a killed process, out of memory): they leave no panic.
*   **Stack sampling for freezes.** A freeze report says which side, how long and the last commands.
*   **Changing API drift reports**, except that `IRONTEAMS_REPORTS=off` also stops them.

## Open Questions

*   **OQ1. Legal basis (blocks PR 3).** Default-on sending relies on legitimate interest (GDPR Art. 6(1)(f)) for data that should not identify a person, and the pending files and install id are information stored on the user's device (ePrivacy Directive Art. 5(3)). The author writes the assessment, including whether the install id plus version, OS, architecture, account kind and trail can single out a person in a user base of this size, and names a contact in `docs/privacy.md`. PR 3's promise test fails until both exist.
*   **OQ2. Trail length.** Decided 2026-12-08: 20 names (`TRAIL_LEN`). More context per report; the fingerprint concern is held by the public top-3-after-3-installs rule (Risks).
*   **OQ3. Test repository** for the staging Worker. Decided 2026-12-08: private `MohamedEslam04/ironteams-crash-test`, with the GitHub App installed on it.

## Glossary

*   **Key**: the identity of a problem, `crash:panic:<site>` or `crash:freeze:<side>`; one key, one open issue.
*   **Site**: the file of a panic as a path from the repository root (`crates/ironteams/src/backend/outbox.rs`), or `<dependency>` for any file outside `crates/`.
*   **Side**: `ui` (the Slint event loop thread) or `runtime` (the backend's tokio runtime).
*   **Trail**: the names of the last top-level commands (`Cmd` variants such as `SelectChat`, `Send`, `Calendar`), never their arguments.
*   **Pending file**: a report waiting on the device under `<data_dir>/crash/pending/<account>/`.
*   **Run**: one process from start to exit. **Clean exit**: a run that reached `logging::log_exit`.
*   **Flavour**: the settings that make one `Issues` instance handle drift or crash reports.
*   **Slice 1**: what this design delivers.

## Critical User Journeys (CUJs)

### CUJ 1: A panic on Windows reaches the maintainer

*   **Given**: A Windows user runs 0.3.0; the notice was shown at an earlier start; no issue exists.
*   **When**: IronTeams panics in `crates/ironteams/src/backend/outbox.rs` and closes. The user starts it again.
*   **Then**: In the background, without delaying the window, the install sends a `panic` report with that site, its line, `fatal: true`, the trail, `0.3.0`, `windows`, `x86_64`, `work`. An issue `crash: panic in crates/ironteams/src/backend/outbox.rs` opens with the labels `crash` and `crash:panic`. Reports sent shows the report as it was sent.

### CUJ 2: The same panic on 40 installs makes one issue

*   **Given**: The issue from CUJ 1.
*   **When**: 40 more installs on 0.3.0 and 0.3.1 panic in the same file over two days, some 10 times a day.
*   **Then**: One issue, showing 41 installs, both versions, the lines seen, the fatal count, first and last seen. Each install sent the key at most once per UTC day. No comments.

### CUJ 3: A user is told before anything leaves

*   **Given**: A user installs the update that adds crash reports.
*   **When**: The first start panics after the account was read, before the window appears. At the second start the notice appears; the user reads it and closes it.
*   **Then**: The pending panic is not sent at the first or second start; it is sent at the third. Had the user pressed "Turn off", the file would have been deleted and nothing sent.

### CUJ 4: A fixed panic does not come back as noise

*   **Given**: The panic was fixed in 0.3.2; the issue has `fixed-in-0.3.2` and is closed.
*   **When**: Installs on 0.3.1 report it; later one on 0.3.3 does.
*   **Then**: The 0.3.1 reports update the counts of the closed issue. The 0.3.3 report opens a new issue linking the closed one as a regression.

### CUJ 5: A long freeze is reported when it ends

*   **Given**: A slow macOS machine, notice shown.
*   **When**: The UI thread does not run for 2 minutes, then recovers.
*   **Then**: A pending file is written at 20 seconds; on recovery the report goes out with `side: ui`, `bucket: 1-5m` to the issue `crash: freeze of the UI thread`. Had the user killed the app while frozen, the next start would send it with `bucket: killed`.

### CUJ 6: Reports are off on one machine

*   **Given**: An administrator or the user sets `IRONTEAMS_REPORTS=off` in the environment IronTeams starts from (session profile, launcher, deployment tool).
*   **When**: IronTeams starts there.
*   **Then**: No crash or API drift report is sent, no notice appears, pending crash files are deleted, and Settings > Privacy shows "Reports are turned off on this computer" in place of both switches. Other machines are not affected.

### CUJ 7: A crash storm does not stop drift reports

*   **Given**: A bad release makes every install panic at start.
*   **When**: Hundreds of reports arrive within an hour.
*   **Then**: One issue opens and then only its counts change; the crash budget caps new issues at 10 a day. Crash requests use `crash:` rate-limit keys, so drift requests from the same installs and networks keep their own counters. The maintainer sets `ACCEPT_CRASHES` to `false`: installs keep their pending files and stop crash sending for the run; drift continues.

## Technical Plan (Architecture)

### Summary of decisions

| Question | Decision | Why |
| --- | --- | --- |
| What is sent | A typed `CrashReport`: enums, numbers, closed lists, fixed formats | Keeps "no message text, no names, no account identifiers"; the Worker can check every field |
| Kinds | `panic`, `freeze` | Bugs, not expected outcomes (D2) |
| Key | `crash:panic:<site>`, `crash:freeze:<side>` | Stable across commits and versions; finer keys need symbols (D5) |
| When sending may start | After the notice has been shown once | The user is told first (D3) |
| Worker | Route `/v1/crash`; `Issues` instance `idFromName("crash")` with the crash flavour | Separate storage and budget, one copy of the logic (D6) |
| App | Shared transport from `reports/sender.rs` with its own stop flag; own `SentLog` file | One HTTP path; a crash stop does not stop drift (D6, T16) |
| Off switches | Settings switch; `IRONTEAMS_REPORTS=off` (also stops drift) | Per install, per machine or session (D4) |
| Install id | The monthly id of `reports/install_id.rs` | No new identifier |

### Data flow

```text
 IronTeams process (one per account window)
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ panic hook ──► crash panic sink ──► pending/panic-<run>-<n>.json         │
 │ watchdog ≥20 s ──► freeze hook ──► pending/freeze-<side>-<run>.json      │
 │   side runs again ──► bucket written ──► send pipeline (that file)       │
 │ trail::log(&Cmd) ──► ring buffer of the last command names               │
 │ start of run ──► send pipeline (every pending file of this account)      │
 │ clean exit ──► pending/<run>.clean                                       │
 │                                                                          │
 │ send pipeline: gate (prefs file) ► build ► daily limit ► transport ──────┼──┐
 │ reports/<account>/crash.jsonl ◄── outcome (Reports sent)                 │  │
 └──────────────────────────────────────────────────────────────────────────┘  │
                                                          POST /v1/crash       │
 Cloudflare Worker                                                             ▼
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ /v1/report ─► validate ─► RL(install, ip) ─► Issues "global" (drift)     │
 │ /v1/crash  ─► validateCrash ─► RL("crash:"+install, "crash:"+ip)         │
 │               ─► Issues "crash" (crash flavour) ─► GitHub issue          │
 └──────────────────────────────────────────────────────────────────────────┘
```

### Capture on the device

*   **Panics.** The panic hook in `logging.rs` first calls a sink the crash module registers, then writes the log line as today. The sink does nothing until the account is bound (Start-up) or when reports are off. It takes the file and line of the panic location, turns `\` into `/`, keeps the path if it starts with `crates/` and otherwise uses `<dependency>`, reads the trail with `try_lock` (busy: empty trail), and writes one pending file with `std::fs::write`. No tracing call, no blocking lock, no `unwrap`; at most 5 panic files per run.
*   **Fatal or not.** Panic files are written with `fatal: true`. Just before `logging::log_exit` the run writes `<run>.clean`; when the file is sent, `fatal` becomes `false` if its run has that marker. So a panic tokio caught in a run that later ended cleanly is non-fatal, and every panic of a run that never reached `log_exit` is fatal.
*   **Freezes.** The watchdog keeps its 5-second log warning, which helps when reading a log but also fires on short stalls of a loaded machine; a report needs a stall the user notices as a hang, hence 20 seconds. A new per-side state calls a hook (registered by the crash module, so `support/` does not name `backend/`) once a side has not run for 20 seconds; the hook writes `freeze-<side>-<run>.json` without a bucket. When the side runs again, the hook writes the bucket (`20-60s`, `1-5m`, `over-5m`) and starts the send pipeline for that file on the backend runtime. If the watchdog's existing sleep check fired during the freeze, the bucket is `unknown`. A freeze file still pending at a later start gets `killed` if its run has no clean marker, otherwise `unknown`.
*   **Trail.** `trail::log` pushes the top-level variant name of every command it already logs at INFO into a 20-entry ring buffer. Commands it skips (typing, scrolling, drafts, search boxes) or logs at DEBUG never enter it, so it holds no typing cadence. The drift design left event codes out of drift reports because a sequence of actions tied to an install id is a behavioural fingerprint and the endpoint already names the problem; for a panic the file alone rarely shows how the user got there, so crash reports keep the trail within the limits in the Risks table. Names come from an exhaustive `match` without a `_` arm, so a new `Cmd` variant needs a decision; feature-gated variants are listed in `codes.json` in every build.

### Start-up and the gate

Each account window is its own process; all share `<data_dir>` and the preferences file. In `main()`:

1.  `logging::init` installs the panic hook (no sink yet).
2.  `crash::early_init(data_dir)` (not in demo mode): the run id (`<pid>-<start ms>`), `IRONTEAMS_REPORTS` through `compat::var`, registration of the panic sink and the watchdog hook.
3.  `crash::bind_account(...)` after `relaunch::apply_args` and the config read that sets the account tag: the account folder name (as `drift_store` names it), the account kind, and the hook flag = `SENDING` and not `IRONTEAMS_REPORTS=off` and `crash_reports` from the preferences file (initially off). A panic before this step is not captured.
4.  When the backend runtime exists, `crash::send_pending_at_start` runs on it: it keeps the runtime handle for freeze sends, deletes pending files older than 7 days in every account folder and day folders before today, and runs the pipeline for this account's folder only. It does not wait for sign-in and never blocks the UI thread.
5.  PR 3: the first window that starts with `crash_notice` below the current notice version shows the notice.

**Gate.** Before each send, off the runtime threads, the gate reads `GeneralPrefs` from the file, so a change in one window applies to every window at its next send:

| Condition | Result |
| --- | --- |
| `SENDING` false, demo mode or test build (`network_allowed()`), or this run's crash transport stopped | Wait (keep the file) |
| `IRONTEAMS_REPORTS=off`, or `crash_reports` false | Drop (delete the file) |
| `crash_notice` below `CRASH_NOTICE` | Wait |
| Otherwise | Send |

The gate is a pure function of these inputs, so tests run it without network. Each file read also refreshes the hook flag; so does Settings when it applies the preferences.

### The send pipeline

For one pending file: (1) gate; (2) build the `CrashReport`: `install` from `install_id::current`, and `fatal` or the freeze bucket from the clean marker; (3) daily limit: create `<data_dir>/crash/days/<UTC date>/<sha256(key)>` with `create_new`, and if it exists delete the pending file and stop; (4) send through the shared transport (10-second timeout, up to 3 retries for 429, 5xx and no answer); (5) apply the outcome:

| Answer | Pending file | Day file | Also |
| --- | --- | --- | --- |
| `202` | Deleted | Kept | Recorded |
| `400`, `404`, any other 4xx except 403 and 429 | Deleted | Kept | Recorded |
| `403 {"stop": true}` | Kept | Deleted | Crash sending stops for this run; drift unaffected |
| `429`, 5xx or no answer after retries | Kept | Deleted | Recorded as `not_sent`; the start pass ends |

Outcomes go to `reports/<account>/crash.jsonl`, a second `SentLog` file beside `sent.jsonl` (same rotation, mode 0600 and lock). Reports sent merges both files of every account folder, newest first.

**URL.** From the reports URL (`DEFAULT_URL` or `IRONTEAMS_REPORTS_URL`): a trailing `/v1/report` is replaced by `/v1/crash`; any other URL gets `/v1/crash` appended after a trailing `/` is removed. Tests: the default, `http://127.0.0.1:8787/v1/report`, and a bare host with and without `/`.

### Wire contract

All required: `v` (`1`), `install` (32 lowercase hex), `app_version` (semver), `os` (`linux`, `windows`, `macos`), `arch` (`x86_64`, `aarch64`), `account_kind` (`work`, `personal`, `guest`), `kind` (`panic`, `freeze`), `trail` (0 to 20 names from `commands`).

```text
{"v":1,"install":"0123456789abcdef0123456789abcdef","app_version":"0.3.0","os":"windows","arch":"x86_64","account_kind":"work","kind":"panic","site":"crates/ironteams/src/backend/outbox.rs","line":212,"fatal":true,"trail":["SelectChat","Send"]}
{"v":1,"install":"0123456789abcdef0123456789abcdef","app_version":"0.3.0","os":"macos","arch":"aarch64","account_kind":"personal","kind":"freeze","side":"ui","bucket":"1-5m","trail":["Calendar"]}
```

*   **Presence.** `site`, `line`, `fatal` are required for `panic` and absent for `freeze`; `side`, `bucket` are required for `freeze` and absent for `panic`. Never `null`, never `""`. `line` is an integer from 1 to 999999. `bucket` is `20-60s`, `1-5m`, `over-5m`, `killed` or `unknown`.
*   **`account_kind`.** `guest` when the account works in an organisation that is not its home (the existing account-tag rule), else `personal` for a Microsoft consumer account, else `work`.
*   **`api/crash/codes.json`.** `{"v": 1, "commands": [...]}`, array sorted, two-space indent, final newline. Committed and checked by the contract test.
*   **Site list (not committed).** At deploy and test time, `scripts/crash-sites.sh` writes `worker/src/generated/sites.json` (gitignored): every `crates/<crate>/src/**/*.rs` path that has ever existed in git history (`git log --all --name-only --diff-filter=A`, sorted, unique). The list only grows, so a deleted or renamed file keeps its entry and older installs are not refused, and a PR that adds a `.rs` file needs no extra commit. `<dependency>` is accepted without being listed. Worker unit tests use a small fixture list instead.
*   **Fixtures.** `api/crash/fixtures/valid/{panic,panic_dependency,freeze}.json`, and `api/crash/fixtures/invalid/<rule>.json` for each rule: `extra_field`, `missing_field`, `bad_type`, `bad_v`, `bad_install`, `bad_version`, `bad_enum`, `field_of_other_kind`, `bad_site`, `bad_line`, `bad_trail`. `too_large`, `content_type` and `not_json` are tested in the Worker without fixtures, as for drift.

Answers of `POST /v1/crash` (body at most 4 KiB, `application/json`):

| Status | Body | When |
| --- | --- | --- |
| `202` | `{"accepted": true}` | Counted |
| `400` | `{"error": "invalid", "rule": "<rule>"}` | A rule above |
| `403` | `{"stop": true}` | `ACCEPT_CRASHES` is not `true`, or `app_version` is below `MIN_CRASH_VERSION` |
| `429` | `{"error": "rate_limited"}`, `retry-after: 60` | `crash:<install>` or `crash:<ip>` over its limit |
| `503` | `{"error": "unavailable"}` | The Durable Object failed |

### The Worker

*   **Route.** `POST /v1/crash` beside `/v1/report`, which does not change. Rate limits use the existing `RL_INSTALL` and `RL_IP` bindings with the keys `crash:<install>` and `crash:<ip>`. `validateCrash` has the shape and check order of `validate` and reuses its install and version patterns and `compareSemver`.
*   **One class, two instances.** `Issues` takes a flavour: key, title, body, labels, marker prefix and budget variable. Drift keeps `idFromName("global")` and its RPC; crash calls `reportCrash` on `idFromName("crash")`. No new class, so no new `[[migrations]]` entry. Crash-only data (OS, architecture, lines, fatal and non-fatal counts, buckets, trail counts, `fixed_in`, `state_reason`) lives in a `facets` table (key, JSON) created with `CREATE TABLE IF NOT EXISTS` like the others, empty in the drift instance.
*   **Order for a crash report.**
    1.  Count installs (hashed, as today), versions, account kinds and facets.
    2.  No issue yet: a non-fatal panic only counts; anything else opens an issue within `NEW_CRASH_ISSUES_PER_DAY` (default 10), with the existing pending-marker recovery.
    3.  Issue closed: closed as `not_planned` (or `duplicate`), or `fixed_in` set and the version below it: count only. Otherwise (at or above `fixed_in`, or closed as completed without a `fixed-in-X` label): open a linked regression issue as drift does; a non-fatal panic only counts.
    4.  Otherwise edit the body when it changed and 10 minutes have passed. The PATCH answer gives state, `state_reason` and labels; the Worker stores them, `fixed_in` from the highest valid `fixed-in-<semver>` label. If the state is now closed, step 3 applies.
*   **Issue text.** Title `crash: panic in <site>`, `crash: freeze of the UI thread` or `crash: freeze of the async runtime`; labels `crash` and `crash:panic` or `crash:freeze`. Body: the marker `<!-- crash-key: KEY gen: N -->`; installs, versions, OS, architectures, account kinds, first and last seen; for panics the lines seen (up to 20) and fatal and non-fatal counts; for freezes a count per bucket; the 3 most common trails, shown only once 3 installs reported the key; how to mark a fix; and "If you have this problem, use Settings > About > Report a problem in IronTeams and link the new issue here." No text from any install.
*   **GitHub.** Same App and installation. `github.ts` takes labels per call instead of the `api-drift` constant, creates each missing label once, and returns state, `state_reason` and labels from the PATCH answer.

### In the app

*   **Preferences** (`GeneralPrefs`): `crash_reports: bool` (default `true`) and `crash_notice: u32` (default 0), both `lenient`. A missing field reads as its default, so existing installs start with reports on and the notice unshown; a field of the wrong type reads as `false` or 0, so a damaged file turns reports off and shows the notice again. `save_general` takes `crash_notice` from the file (the banner writes it), like `elevenlabs_notice`; `crash_reports` belongs to Settings.
*   **Notice** (PR 3). A `NoticeBanner` mode built like the "no browser found" mode: "IronTeams now sends short crash reports. They hold no message text, no names and no account identifiers, and name only the kind of account." with "Turn off", "Privacy settings" and the close button. `crash_notice` is written when the banner first appears. A transient banner may replace it; when that one closes, the notice returns until the user presses a button or closes it. "Turn off" sends the switch's Settings command.
*   **Settings > Privacy.** A "Crash reports" section with the switch "Send crash reports" and the field list. The "Problem reports" section (API drift) stays. With `IRONTEAMS_REPORTS=off`, both switches are replaced by "Reports are turned off on this computer (IRONTEAMS_REPORTS=off)."
*   **Reports sent.** Crash rows in words ("A crash in crates/ironteams/src/backend/outbox.rs; the app closed", "The UI stopped responding for 1 to 5 minutes") above the exact JSON.
*   **Drift.** The drift sender's `enabled` check also returns false with `IRONTEAMS_REPORTS=off`, the only change to API drift reports.

## Alternatives Considered

### Alternative A: Upload the redacted log with every report

*   **Pros**: Full context for every problem, no round trip.
*   **Cons**: The log keeps names of people, chats and meetings, panic messages and Microsoft error text; for work and guest accounts that is the organisation's data. Ends the "no names" promise.
*   **Reason for Rejection**: Rejected by author: full context on every report does not justify third-party personal data leaving every install by default; Report a problem covers the cases that need a log.

### Alternative B: Log on request with per-upload approval in slice 1

*   **Pros**: A log for one issue; the user sees the exact text first.
*   **Cons**: The same third-party data, approved by a user who does not own it. A private store with expiry, tokens, two routes, snapshots and a dialog: the largest part of revision 1, before any report shows the need.
*   **Reason for Rejection**: Rejected by author (D1): that infrastructure and the third-party data question cost more than a round trip through Report a problem, which already opens a prefilled issue.

### Alternative C: Report action failures in slice 1

*   **Pros**: Failures that are not panics (send, call, sign-in, token refresh) become visible by account type.
*   **Cons**: Many are expected outcomes: Conditional Access, DLP, a removed membership, the daily `invalid_grant` of personal accounts. Every call site needs its own classification, and outages need handling.
*   **Reason for Rejection**: Rejected by author for slice 1 (D2): more signal now, but without a chosen code list false-alarm issues cost more maintainer time than they save.

### Alternative D: Hold reports until the notice is answered

*   **Pros**: Nothing leaves before the user chose.
*   **Cons**: Users who ignore the banner never send, and the banner must stay until answered, which makes it an opt-in prompt.
*   **Reason for Rejection**: Rejected by author: an explicit choice is traded for losing reports from everyone who ignores the banner, while showing it once already tells the user before anything leaves.

### Alternative E: Ask at the next start after each crash

*   **Pros**: Per-report consent; the user sees each report first.
*   **Cons**: A dialog after every crash and long freeze, mostly dismissed; users who leave after a crash never answer.
*   **Reason for Rejection**: Rejected by author: per-report control is traded for interrupting a user who just lost work, and for losing reports from the users most likely to leave.

### Alternative F: Opt-in prompt on first run with "on" preselected

*   **Pros**: One screen that looks like consent.
*   **Cons**: A preselected box is not valid GDPR consent (CJEU, Planet49, C-673/17), so it adds a modal before first use with no legal advantage over legitimate interest.
*   **Reason for Rejection**: Rejected by author: a modal on first run, with no legal gain over a notice.

### Alternative G: Send immediately, before the notice (revision 1)

*   **Pros**: Start-up crashes in the first run after an update are reported at once.
*   **Cons**: Reports leave before the user is told, and a release-day crash storm is exactly when nobody has seen the notice.
*   **Reason for Rejection**: Rejected by author (D3): one start of delay on the first reports is worth telling every user before anything leaves.

### Alternative H: Turn on the existing "Send problem reports" by default

*   **Pros**: No new switch.
*   **Cons**: Installs that saved any setting since Phase 2 hold `"send_problem_reports": false`, so a new default reaches only some installs; drift would become default-on.
*   **Reason for Rejection**: Rejected in drafting: one switch is traded for two groups of installs that cannot be told apart.

### Alternative I: A separate `Crashes` Durable Object class

*   **Pros**: Crash logic changes without touching drift code.
*   **Cons**: Copies the serial chain, budget, marker recovery, edit interval and regression logic of `Issues`; needs a migration.
*   **Reason for Rejection**: Rejected by author (D6): code independence is traded for two copies of the same recovery logic; a second instance already separates storage and budget.

### Alternative J: The version or the line in the key

*   **Pros**: Finer issues, per release or per location.
*   **Cons**: Every release, or every edit above the line, reopens known problems as new issues and spends the budget on duplicates.
*   **Reason for Rejection**: Rejected by author: finer grouping is traded for duplicates on every release; versions and lines are listed in the issue.

### Alternative K: Sentry or GlitchTip

*   **Pros**: Grouping, release tracking, breadcrumbs and retention exist.
*   **Cons**: A third party holds the reports, or a server is run and paid for; the Sentry client sends free-text messages and breadcrumbs by default; issues live outside GitHub.
*   **Reason for Rejection**: Rejected by author for slice 1: better grouping is traded for a new processor and losing GitHub tracking, while the Worker already groups and counts.

## Risks & Mitigations

| Risk | Impact | Mitigation | PR |
| --- | --- | --- | --- |
| Unrelated panics in one file share an issue | Mixed causes in one issue | Lines and trails in the body; the maintainer splits by hand; function keys in Future Improvements | 1 |
| All panics outside `crates/` share `<dependency>` | One issue for every dependency and std panic | Lines and trails in the body; accepted for slice 1 | 1 |
| `fixed-in-X` for one panic hides a sibling in the same file below X, or files a new sibling at X or later as a regression | A missed or mislabelled panic | The regression issue links the closed one; the maintainer reads the lines seen | 1 |
| Forged report with a real site, or a high `app_version` against a fixed issue | A misleading issue or regression | Closed lists; 10 new issues a day; `crash:` rate limits; closing as not planned makes it count only | 1 |
| Personal data in a field | Permanent public leak | No free-text field; Rust types and Worker checks share the contract and fixtures; Reports sent shows each report | 1, 2 |
| Trail plus install id as a behavioural fingerprint (the drift design's argument) | One user's actions tracked | Coarse top-level names of logged commands only; the Worker keeps trail counts per key, not per install; public top 3 only after 3 installs; visible in Reports sent; OQ2 | 1, 2 |
| A panic inside the panic hook | Process abort | No `unwrap`, blocking lock or tracing in the sink; tested with a busy trail and an unwritable folder | 2 |
| A new `.rs` file not yet in the Worker's site list | Reports from a build with that file get `bad_site` until the Worker is redeployed | `worker.yml` runs on any change under `crates/*/src/**` and regenerates the list from git history at every deploy to `dev`; a release is always cut from `dev` after that deploy | 1 |
| Downgrade to a version without the fields, then upgrade | `crash_reports` reads on again | `crash_notice` is lost too, so nothing is sent until the notice is shown again | 2 |
| Pending files pile up (notice never shown, Worker stopped) | Disk use, stale reports | 5 panic files per run, deleted after 7 days | 2 |
| A run killed after a caught panic | `fatal: true` for a non-fatal panic | Accepted; it only affects whether that report may open the first issue | 2 |
| Crash storm exhausts the shared free-plan quota or GitHub limits | Drift fails too | Daily limit per install and key; 10-minute edits; 10 new issues a day; `ACCEPT_CRASHES` | 1 |
| Crash Durable Object or GitHub down | Reports not counted | Pending files stay and go at a later start within 7 days | 1, 2 |
| Legal assessment missing or negative | Sending cannot start | PR 3's promise test fails without it; capture stays off (`SENDING = false`) | 3 |

## Non-Functional Requirements

*   **Privacy.** Fields follow CR-G2, checked by the Rust types and by `validateCrash`. The Worker stores hashed install ids (to count installs) and counts per key, no IP address; rate-limit counters are short-lived. Cloudflare's own platform logs are outside this design's control.
*   **Security.** `/v1/crash` accepts only typed reports; a forged report can only name a listed file or command (Risks). The GitHub App key stays in Worker secrets.
*   **Performance.** The panic sink writes one small file; the freeze hook writes one file at 20 seconds and one at the end. Sending runs on the backend runtime with file access in `spawn_blocking`; only the notice touches the UI thread.
*   **Cost.** Requests a day are at most installs × keys hit that day: 500 × 10 = 5,000, inside the free plan's 100,000. The budget and the edit interval bound GitHub calls.
*   **Observability.** The Worker logs only the key and the answer code, as for drift. The maintainer watches `wrangler tail` on release day and the issue bodies afterwards. No stored counters in slice 1.
*   **Rollout and rollback.** The Worker ships first and is inert until an app sends. PR 2 ships with `SENDING = false` (nothing written or sent); PR 3 turns it on with the notice and the new texts. Without an app release: set `ACCEPT_CRASHES` to anything but `true` (installs stop for the run and keep their files) or raise `MIN_CRASH_VERSION`. Neither affects drift.

## Additional Resources

*   [`api-drift-phases-2-4.md`](api-drift-phases-2-4.md): the pipeline this design extends; its Future Improvements list the crash requirements.
*   [`docs/privacy.md`](../privacy.md): the promise PR 3 rewrites.
*   [`worker/README.md`](../../worker/README.md): deploy, secrets and kill switches.
*   PR #244 (merged into `dev` as `e67e9da2`): Report a problem opens a prefilled GitHub issue.

## Future Improvements

*   **Log on request** (D1): a log for one issue, uploaded after the user saw the exact text. Needs an answer to the third-party data question, a private store with expiry, single-use tokens, and a way to reach installs whose problem does not recur.
*   **Action failures** (D2): send, call join and drop, sign-in, token refresh. Many are expected outcomes (Conditional Access, DLP, a removed membership, the daily `invalid_grant` of personal accounts), so each needs a chosen list of codes and exclusions, and outage handling, before anything is sent.
*   **Per-account exclusion and policy files** (D4), if administrators or users ask.
*   **Function-level panic keys** (D5): release debug symbols in a private store, or a build-time line-to-function table.
*   **"Fixed in X" in Reports sent**, with an update offer.
*   **Unclean exits without a panic** (killed, out of memory, native crash): a run with no clean marker and no pending panic.
*   **Stored counters** (received, invalid by rule, held, rate-limited) behind a protected route.
*   **Sentry or GlitchTip**, if the volume outgrows the Worker.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

Three PRs, merged in order, each buildable alone. No local builds: CI verifies each PR (Rust `check`, `clippy`, `clippy-tests`, tests and UI pictures; Worker `tsc` and `vitest`).

### PR 1: Worker crash route (`feat/crash-worker`)

#### 1. `worker/src/index.ts` (Modify)

*   **Type / Scope**: Worker entry.
*   **Proposed Changes**: `POST /v1/crash`: size check, `validateCrash`, rate limits with `crash:` keys, `env.ISSUES.get(env.ISSUES.idFromName("crash")).reportCrash(report)`, answers as in the Wire contract. `/v1/report` unchanged.

#### 2. `worker/src/crash/validate.ts`, `worker/src/crash/body.ts` (Create), `worker/src/validate.ts` (Modify)

*   **Type / Scope**: Validation and issue text.
*   **Proposed Changes**: `validateCrash` and a `CrashRule` union whose names are the fixture names, with commands from `api/crash/codes.json` and sites from `worker/src/generated/sites.json`; `validate.ts` exports `INSTALL_RE` and `VERSION_RE`. `crashKey`, `crashTitle`, `crashMarker` and `crashBody` as in the Technical Plan, including the Report a problem sentence.

#### 3. `worker/src/issues.ts` (Modify)

*   **Type / Scope**: Durable Object.
*   **Proposed Changes**: A `Flavour` type; today's behaviour becomes the drift flavour. `reportCrash(r)` on the same chain; the `facets` table; the crash order in `handle`, with one `closedRule` used for the stored state and for the PATCH answer. Drift still opens a regression for any closed issue.

#### 4. `worker/src/github.ts` (Modify)

*   **Type / Scope**: GitHub client.
*   **Proposed Changes**: Remove `LABEL`; `createIssue(title, body, labels)`; `ensureLabel(name, color, description)` with a set of ready labels; `updateIssue` returns `{state, state_reason, labels}`; `IssueApi` to match.

#### 5. `worker/src/env.ts`, `worker/wrangler.toml`, `worker/tsconfig.json`, `.github/workflows/worker.yml`, `worker/README.md` (Modify)

*   **Type / Scope**: Configuration, CI, docs.
*   **Proposed Changes**: Vars `ACCEPT_CRASHES = "true"`, `MIN_CRASH_VERSION = "0.0.0-0"`, `NEW_CRASH_ISSUES_PER_DAY = "10"`; no new class or migration. `[env.staging]` with its own name, Durable Object binding, rate limits and `REPO` = the test repository (OQ3). `tsconfig.json` includes `../api/crash/codes.json`. `api/crash/**` and `crates/*/src/**` in both `paths` lists of `worker.yml`; its checkout uses `fetch-depth: 0` and runs `scripts/crash-sites.sh` before `tsc`, `vitest` and `wrangler deploy`; `worker/src/generated/` in `.gitignore`. New file `scripts/crash-sites.sh` (Create). README: the route and answers, kill switches, labels, `fixed-in-X`, `wrangler deploy --env staging`, `wrangler tail` on release day.

#### 6. `api/crash/codes.json`, `api/crash/fixtures/**` (Create), `api/README.md` (Modify)

*   **Type / Scope**: Shared contract.
*   **Proposed Changes**: First versions by hand, in the exact Wire contract format; PR 2's contract test regenerates them and fails on any difference. `api/README.md` describes `api/crash/`.

#### 7. Worker tests: `worker/test/crash-validate.test.ts`, `crash-issues.test.ts`, `crash-routes.test.ts` (Create); `github.test.ts`, `issues.test.ts`, `helpers.ts` (Modify)

*   **Type / Scope**: Vitest.
*   **Proposed Changes**: Every crash fixture accepted or refused with its rule; kill switch and minimum version; one issue for many reports; a non-fatal panic opens nothing; budget held; 10-minute edits; below `fixed-in-X` counts only, at or above opens a linked regression; not planned counts only; closed without label opens a regression; labels and `state_reason` from the PATCH answer; trails hidden below 3 installs; a full `crash:` rate-limit key leaves `/v1/report` at `202`. Drift tests adapted to the new `createIssue` and `FakeGitHub` signatures, otherwise unchanged.

### PR 2: Capture and send, switched off (`feat/crash-capture`)

#### 8. `crates/ironteams/src/backend/reports/crash/mod.rs` (Create), `crates/ironteams/src/backend/drift_store.rs` (Modify)

*   **Type / Scope**: Rust module.
*   **Proposed Changes**: `pub const SENDING: bool = false;` `early_init`, `bind_account`, `set_hook_on`, `send_pending_at_start`, `clean_exit`; the panic sink and freeze hook; pending files under `<data_dir>/crash/pending/<account>/`; the pure `gate`; the pipeline with day files under `<data_dir>/crash/days/` (outside `reports/`, so `read_all` cannot take it for an account folder); a `SentLog` for `crash.jsonl`. `drift_store::dir_name` becomes `pub(crate)` to name account folders the same way.

#### 9. `crates/ironteams/src/backend/reports/crash/report.rs` (Create)

*   **Type / Scope**: Rust types.
*   **Proposed Changes**: `CrashReport` (`deny_unknown_fields`, per-kind fields skipped when absent), `Kind`, `Side`, `Bucket`, `AccountKind`; `PendingReport` (local: run id, no `install`, optional bucket) with a test that it never serialises as a `CrashReport`; `site_from(path)`; `key()` equal to the Worker's `crashKey`.

#### 10. `crates/ironteams/src/backend/reports/crash/contract_tests.rs` (Create)

*   **Type / Scope**: Rust test.
*   **Proposed Changes**: Writes `codes.json` (commands from `trail::COMMANDS`) and the fixtures to `<target>/api-regen/crash/`, and fails when the committed files differ, as `reports/contract_tests.rs` does. Sites are not part of the committed contract (see `scripts/crash-sites.sh`, PR 1).

#### 11. `crates/ironteams/src/backend/reports/sender.rs`, `sent_log.rs`, `mod.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: A `Transport` (URL, retry delay, own `stopped` flag) holding `post`, `deliver` and `is_stop`, used by the drift `Sender` and by crash; `crash_url` and its tests; the drift `enabled` closure in `init` also checks `IRONTEAMS_REPORTS=off`. `SentLog::new` takes the file name; `Entry.report` becomes `SentReport { Drift(ProblemReport), Crash(CrashReport) }`, chosen by the file read; `read_all` reads both files per account folder; one `SentLog` static per file per process. `mod.rs` registers `crash`.

#### 12. `crates/ironteams/src/backend/trail.rs` (Modify)

*   **Type / Scope**: Rust.
*   **Proposed Changes**: `name(&Cmd) -> &'static str` (exhaustive, no `_`); `COMMANDS` including feature-gated names; the ring buffer, filled in `log` for commands `describe` logs at INFO; `recent()` with `try_lock`. `trail` stays private to `backend`, since only `backend::reports::crash` reads it, so `backend/mod.rs` does not change.

#### 13. `crates/ironteams/src/logging.rs`, `crates/ironteams/src/support/watchdog.rs` (Modify)

*   **Type / Scope**: Hooks.
*   **Proposed Changes**: `logging::set_panic_sink(fn(&PanicHookInfo))`; the hook calls the sink before the log line, which is still written when the sink cannot write (test). `watchdog::set_freeze_hook`; `REPORT_AFTER` = 20 s; per side a "reported" and a "slept during" flag beside `Watch`, so `look()` and its tests keep today's `Frozen`/`Back` sequence. Tests: start at 20 s and not at 19 s, end with the gap, the slept flag.

#### 14. `crates/ironteams/src/main.rs`, `crates/diag/src/bundle.rs` (Modify), `crates/ironteams/src/crash_test.rs` (Create)

*   **Type / Scope**: Start-up and diagnostics.
*   **Proposed Changes**: `crash::early_init` after `logging::log_start` (about line 724); `crash::bind_account` in the `relaunch::apply_args` block after `support::account_tag::set` (about 742), kind from `cfg.is_personal()` and `support::account_tag::is_guest()`; `rt.spawn(crash::send_pending_at_start())` after `rt.spawn(app_main(..))` (about 1319); `crash::clean_exit()` before `logging::log_exit()` (about 1356). `crash_test.rs`, compiled only with `debug_assertions`, reads `IRONTEAMS_TEST_CRASH` (`panic`, `panic-task`, `freeze`): a panic on the main thread, a panic in a tokio task, or a 25-second block of the UI thread. `system.txt` lists `IRONTEAMS_REPORTS` and `IRONTEAMS_TEST_CRASH`.

#### 15. `crates/appearance/src/general.rs`, `crates/ironteams/src/backend/settings/prefs.rs`, `crates/ironteams/src/ui/settings/push.rs` (Modify)

*   **Type / Scope**: Preferences.
*   **Proposed Changes**: The two fields, defaults and `lenient`; the `round_trip_and_corrupt_file` literal; tests for missing, wrong-type and old files (`"send_problem_reports": false` without `crash_reports` reads on). `save_general` takes `crash_notice` from the file. `apply_general` calls `crash::set_hook_on`. Reports sent rows accept `SentReport` (crash rows show their JSON; sentences in PR 3).

#### 16. Tests for PR 2 (in the files of items 8 to 13)

*   **Type / Scope**: Rust unit tests.
*   **Proposed Changes**: Serialisation and refusal of unknown fields; `site_from` for workspace, Windows, cargo-registry and `/rustc/` paths; keys; each gate row; the pipeline against a local `TcpListener` stub for each outcome row (files kept or deleted, day file rolled back, stop not affecting drift); the daily limit across two threads and a UTC date change; `fatal` with and without the clean marker; `killed` and `unknown`; the 5-file cap and 7-day cleanup; trail names only; `SENDING = false` writes and sends nothing; the URL rule.

### PR 3: Notice, settings and texts; sending on (`feat/crash-consent`)

Blocked until the author has written the legal assessment and the contact in `docs/privacy.md` (OQ1); item 20 enforces it.

#### 17. Notice: `crates/ironteams/src/ui/crash_notice.rs` (Create); `backend/reports/crash/mod.rs`, `src/ui.rs`, `ui/organisms/notice_banner.slint`, `ui/app.slint` (Modify)

*   **Type / Scope**: Rust and Slint.
*   **Proposed Changes**: `SENDING = true`; `CRASH_NOTICE: u32 = 1`. `crash_notice::show_if_due(&window)` once the window exists; it writes `crash_notice` when shown. `NoticeBanner` gets a `crash-notice` mode with two buttons and callbacks, wired in `app.slint` like `browser-help`. `transient()`, `undo_toast` and `ffmpeg_banner` clear the mode; when their banner closes and the notice was not acted on, it returns.

#### 18. Settings: `crates/ironteams/ui/pages/settings_pages.slint`, `ui/stores/settings_store.slint`, `ui/pages/settings_reports_sent.slint`, `src/ui/settings/command.rs`, `src/ui/settings/push.rs`, `src/backend/settings/index.rs`, `translations/ar/LC_MESSAGES/ironteams.po` (Modify)

*   **Type / Scope**: Slint, Rust, translations.
*   **Proposed Changes**: The "Crash reports" section (command `crash-reports`); store properties `crash-reports` and `reports-env-off`; the "Diagnostic data" note rewritten for both kinds; crash row sentences and the page description; search words (crash, freeze, telemetry, diagnostic, privacy); Arabic entries for every new string.

#### 19. Texts (Modify)

*   **Type / Scope**: Docs, site, packaging, a code comment.
*   **Proposed Changes**: "sends nothing unless you turn on problem reports" becomes "IronTeams sends crash reports unless you turn them off in Settings > Privacy. They hold no message text, no names and no account identifiers." in `README.md`, `site/index.html`, `install.html`, `getting-started.html`, `faq.html`, `platforms.html`, `404.html`, `troubleshooting.html`, `packaging/io.github.mohamedeslam04.ironteams.metainfo.xml`, `packaging/rpm/ironteams.spec` and `crates/ironteams/src/sign_in_failure.rs`. `docs/privacy.md`: the first paragraph; a "Crash reports" section with the field table and examples; "Anything about what you do in the app" replaced by what the trail holds; `IRONTEAMS_REPORTS`; the URL rule; the author's "Legal basis" and "Contact" sections.

#### 20. `crates/ironteams/src/backend/reports/crash/promise_tests.rs` (Create)

*   **Type / Scope**: Rust test.
*   **Proposed Changes**: Reads the item 19 files and `settings_pages.slint` at test time, removes `///` markers, decodes `&gt;`, collapses whitespace, and fails if any contains "sends nothing unless", "sends no diagnostic data" or "sends nothing about you"; if any item 19 file lacks "sends crash reports unless you turn them off"; or if `docs/privacy.md` lacks a row per `CrashReport` field, a `## Legal basis` heading or a `Contact:` line.

#### 21. `crates/ironteams/src/ui_tests/settings.rs` (Modify)

*   **Type / Scope**: UI tests.
*   **Proposed Changes**: The switch is on for a fresh home and an old `general.json`; turning it off saves; `IRONTEAMS_REPORTS=off` shows the line instead of both switches; the notice shows once, writes `crash_notice`, returns after a transient banner, and "Turn off" saves; a crash row shows its sentence.

### Documentation

#### 22. `docs/designs/README.md`, `docs/designs/api-drift-phases-2-4.md` (PR 1) and `EGM.md` files (each PR) (Modify)

*   **Type / Scope**: Design and folder docs.
*   **Proposed Changes**: The index row rewritten for revision 2; in the drift design, decision row 4 and the "Crash reports" Future Improvement marked "Superseded by crash-reports.md", with a note that `IRONTEAMS_REPORTS=off` also stops drift reports. EGM.md updates in the PR that changes each folder: `crates/ironteams/src/backend/EGM.md` (reports/crash, trail), `crates/ironteams/src/support/EGM.md` (freeze hook), `crates/ironteams/src/EGM.md` (logging sink, start-up, `crash_test.rs`), `crates/ironteams/src/ui/EGM.md` (notice), `crates/ironteams/src/backend/settings/EGM.md` and `crates/appearance/EGM.md` (prefs), `crates/diag/EGM.md` (env vars).

## Verification Plan

*   **Build**: CI `check` and `clippy` on `feat/**` branches (Linux). No local `cargo` (project rule: local builds run the machine out of memory).
*   **Unit tests**: CI runs items 7, 10, 13, 15, 16, 20 and 21; the contract test keeps `api/crash/` in step with the Rust types.
*   **Worker**: `worker.yml` runs `tsc --noEmit` and `vitest run`, and deploys on merge to `dev`.
*   **UI pictures**: the existing job renders the Privacy page, the notice and Reports sent for review.
*   **End to end, before PR 3 merges**: deploy `[env.staging]`; run the debug test build of PR 3's branch (CI `test-build.yml`) with `IRONTEAMS_REPORTS_URL` pointing at staging and each `IRONTEAMS_TEST_CRASH` value. Check: nothing sent before the notice was shown; one issue per key in the test repository; counts across two account windows; `fatal: false` for `panic-task` after a clean quit; `fixed-in-X` and not-planned behaviour; nothing sent with the switch off or `IRONTEAMS_REPORTS=off`; drift reports still answered `202`.
*   **After release**: `wrangler tail` on release day. Set `ACCEPT_CRASHES=false` if more than 10 crash issues open in one day, if an issue body shows a value that should not be there, or if a drift report is answered `429` or `503`.

--------------------------------------------------------------------------------

*Drafted with EGM*
