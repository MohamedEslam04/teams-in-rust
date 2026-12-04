# API drift: problem reports, canary and baseline PRs (Phases 2 to 4)

*   **Author:** Mohamed Eslam
*   **Status:** Reviewed (revision 2; EGM review concluded 2026-12-04)
*   **Date:** 2026-12-04
*   **Predecessors:**
    *   [`docs/egm/concepts_brief_api_drift.md`](../egm/concepts_brief_api_drift.md):
        privacy rules and staging.
    *   [`docs/designs/api-drift.md`](api-drift.md): Phase 1, its glossary, and the
        §8 hand-off.
*   **Review:** the reports `docs/egm/*_api_drift_phases_2_4.md` (Stages 5 to 9),
    and the author decisions D1 to D7 in
    [`goldfish_review_report_api_drift_phases_2_4.md`](../egm/goldfish_review_report_api_drift_phases_2_4.md).

--------------------------------------------------------------------------------

## Changes from the brief and from the Phase 1 design

This design changes six earlier decisions on purpose. All of them are the
author's decisions.

| # | Earlier decision | This design | Reason |
| --- | --- | --- | --- |
| 1 | Brief and Phase 1 §8: the canary is a nightly GitHub Actions job | A systemd user timer on the maintainer's machine (§4) | A personal refresh token lasts a day at most (`crates/teams-proto/src/personal.rs`). Storing the account's browser profile in GitHub secrets would hand over the whole account. |
| 2 | Brief and Phase 1 §8: a GitHub App opens the baseline PRs | `scripts/drift-pr.sh`, run by the maintainer with their own `gh` login (§5) | A PR opened with the maintainer's login runs CI. A second App would be one more credential to protect. |
| 3 | Brief privacy rule 2: each report carries the last 10 to 20 steps as event codes | Drift reports carry no event codes. Rule 2 carries over to the crash-report design (D1). | The report's endpoint and path already name the broken call. A sequence of actions tied to an install id is a behavioural fingerprint. The call sites in the first draft did not exist in the code. |
| 4 | Brief Phase 4: crash reports through the same Worker | Crash reports move to a separate follow-up design, which must meet the requirements listed under Future Improvements (D2) | Caught panics also fire the hook. Panic locations can contain the builder's home folder. The hook's opt-in and its `data_dir` are undefined. A lock in the hook can deadlock. Crashes need their own budget. |
| 5 | Phase 1 §6: the OpenAPI generator exists only inside a test, and CI hands out the regenerated file as an artifact | The generator is a library function. `ironteams-cli drift export` writes `api/openapi.json` together with the baselines. The CI artifact stays as a documented fallback (D7). | Every baseline PR used to start with a red CI run and needed a second push. That happened with PR #192. |
| 6 | Draft decision: one Durable Object per issue key, plus a global `Budget` | One global SQLite-backed Durable Object (D4) | Expected volume is a few reports a day. One object handles them in order, keeps the same no-duplicates guarantee, and needs no slot logic between objects. |

Privacy rules 1, 3, 4, 5, 6 and 7 of the brief are kept as written.

## Overview

Phase 1 is in `dev`.

*   Every endpoint IronTeams reads as JSON is declared once
    (`crates/teams-proto/src/endpoints.rs`).
*   The app compares each response with a committed baseline (`api/baselines/`).
    It writes a `warn` line and a local `events.jsonl` entry when a field it reads
    is missing in 3 responses in a row.
*   A nightly job compares the public web client's build with `CLIENT_VERSION`.

Nothing leaves the maintainer's machine. The maintainer sees a break only on
their own two accounts, and only when they read the log.

This design covers three phases:

1.  **Phase 2, problem reports.** Users opt in. An installed app then sends a
    small typed report when it confirms a breaking change. A Cloudflare Worker
    checks it and opens or updates one GitHub issue for each endpoint, kind of
    change and path. The user needs no GitHub account. Every field of a report
    comes from a closed set. No message, name or response value is ever in it.
2.  **Phase 3, canary.** A dedicated Teams free account ("IronTeams Canary",
    created 2026-12-04) runs functional checks of the core consumer paths, from a
    timer on the maintainer's machine. It is report-only for 21 days. After that,
    it may open issues through the maintainer's `gh`.
3.  **Phase 4, scripted baseline PRs.** One script exports the baselines and the
    OpenAPI file, then opens a reviewed PR. Crash reports get their own design
    (change 4).

## The Problem

Phase 1 detects a break on the machine where it happens and tells no one. Four
gaps remain in scope:

*   **One sensor.**
    *   Only the maintainer's two installs report anything, and only into a local
        file.
    *   A tenant on another rollout ring, or a consumer account in another
        region, can be broken for days before the maintainer sees it.
    *   The brief decided that the **first** report opens an issue.
*   **No channel without GitHub.**
    *   Users have no reason to hold a GitHub account.
    *   An app cannot hold a GitHub token: anyone can extract it from the binary.
*   **Rarely loaded endpoints.**
    *   Some endpoints were never loaded during the first capture on 2026-12-04:
        AMS upload and the Substrate people search.
    *   Phase 1 needs 3 responses in a row to confirm a break.
    *   The canary covers AMS. People search is not part of the consumer
        checklist, so it stays without a canary.
*   **Baseline PRs take manual steps.**
    *   Exporting, opening a PR and copying the regenerated `api/openapi.json`
        from a CI artifact are separate manual steps.
    *   A PR opened by a workflow with `GITHUB_TOKEN` does not run CI.

**What makes this hard:**

*   **The Worker is a public endpoint.**
    *   Anyone can send it a well-formed forged report, and a first report opens
        a public issue.
    *   Nothing secret can live in the app, so the Worker cannot tell a real
        install from a script.
*   **A report becomes public.** A leak in a public issue is permanent. So a report
    is built only from allowed fields; it is never redacted from free text
    (brief rule 1).
*   **The canary account cannot keep a session in CI.** The personal-account
    client is a single-page app, and its refresh token lasts a day at most
    (`personal.rs`). The app renews the session with a browser profile per
    account, and that profile *is* the account.
*   **One maintainer, and CI is the only build.**

## Goals

### Phase 2

*   **G1. Opt-in reports, off by default.**
    *   Nothing is sent until the user turns on "Send problem reports" in
        Settings > Privacy. Turning it off stops sending at the next attempt.
    *   Nothing is sent in demo mode or in tests (`update_check::network_allowed`).
    *   *Measured:* backend tests for the default, the off state and demo mode.
*   **G2. A report is a fixed, typed structure, and every field comes from a
    closed set:**

    | Field | Values |
    | --- | --- |
    | `v` | `1` |
    | `install` | 32 lowercase hex characters, new each month |
    | `app_version` | the app's semver |
    | `os` | `linux`, `windows` or `macos` |
    | `account_kind` | `work` or `personal` |
    | `endpoint` | a registry id that has a baseline |
    | `path` | one of that endpoint's `reads` or `enums` paths |
    | `change` | `missing`, `kind_changed` or `unknown_enum_value` |
    | `from`, `to` | kind names, for `kind_changed` only |

    *   A report never holds:
        *   text, response values or `ms-cv`;
        *   a host;
        *   event codes (change 3);
        *   a log line.
    *   The install id links one install's reports within a calendar month. This
        is the only link between reports.
    *   *Measured:* the contract fixtures (§2) and the Worker's exact checks.
*   **G3. The Worker checks every report again** (brief rule 4).
    *   It checks every field exactly against its closed set (§3).
    *   As a second layer, every string field except `install` and `app_version`
        is scanned for an email, a JWT, a GUID or a phone number anywhere inside
        it.
    *   *Measured:* Worker tests over every allowed value (no false positives)
        and over every embedded pattern (no misses).
*   **G4. One issue per (endpoint, change, path).**
    *   The first accepted report opens it, labelled `api-drift`.
    *   Later reports update its counts in the issue body. The body is edited only
        when it changes, and at most once every 10 minutes.
    *   A report for a key whose issue was closed opens one linked regression
        issue (§3).
    *   *Measured:* Worker tests, plus one live test after deploy.
*   **G5. The user sees exactly what was sent.**
    *   "Reports sent" lists every report as it was sent, with its time and
        status, including reports that could not be delivered (`not_sent`).
    *   *Measured:* backend and UI tests.
*   **G6. Abuse is bounded:**

    | Bound | Value |
    | --- | --- |
    | Rate limit per install id | 10 a minute |
    | Rate limit per IP | 30 a minute (short-lived counters; the IP is never stored) |
    | New issues per day, regressions included | 10 |
    | Kill switch | `403 {"stop": true}` |

    *   Because of G2, a well-formed forged report can only target a real
        (endpoint, change, path) key.
    *   The daily cap bounds the number of forged issues.
    *   *Measured:* a Worker test for each limit.

### Phase 3

*   **G7. A canary on a dedicated account only.** It checks:
    *   token refresh;
    *   the chat list;
    *   sending to `48:notes` and polling the message back;
    *   AMS upload and download of a test object, with the object deleted;
    *   reading presence.

    It runs report-only for 21 days, then may open `canary` issues through
    `gh`. *Measured:* `runs.jsonl` per run, and a count of skipped and suspended
    days over the report-only period.

### Phase 4

*   **G8. Baseline updates arrive as reviewed PRs that pass CI on the first run.**
    *   `scripts/drift-pr.sh` exports the baselines and `api/openapi.json`, then
        opens the PR with the maintainer's `gh`.
    *   *Measured:* the first CI run of a script-opened PR is green when the CLI is
        current.

### Success metrics (first month after Phase 2 ships)

*   **Privacy:** no report holds a value outside the G2 table. The Worker's
    rejection counts by rule are reviewed weekly.
*   **False alarms:** at most one `api-drift` issue a week is labelled "false
    alarm" by the maintainer in triage.
*   **Speed:** on the maintainer's two installs, the time from the
    `events.jsonl` line of a confirmed break to the issue's creation is less than
    one day. A day on which the cap held a report is excluded.

## Non-Goals

*   **Reporting informational drift, outages, auth failures or status codes.**
    These stay in the local log.
*   **Sending log text,** even after redaction, or a diagnostics bundle.
*   **Authenticating installs.** There is no secret the app could hold. G2, G3 and
    G6 limit the damage instead.
*   **Crash reports** (change 4).
*   **A canary with the work account or the maintainer's personal account,** and
    storing any browser profile or cookies in GitHub.
*   **Canary checks for trouter, setting presence, people search or calls.**
    Personal accounts do not use them today.
*   **Accepting a baseline change without review,** including from the canary.

## Open Questions

*   **Q1. Gate 0 live result.**
    *   The code says a personal refresh token lasts a day at most.
    *   A 25-hour check in the app, started on 2026-12-04, shows whether the
        account's browser profile renews the session with no click, with one
        click, or not at all.
    *   PR E is blocked until this is answered: an unattended timer needs "no
        click".
*   **Q3. Enterprise baselines.**
    *   The canary covers consumer endpoints only.
    *   Enterprise baselines come only from the maintainer's export, because a
        report carries one path, not a full shape.
*   **Q4. Cloudflare free-plan limits** (requests, Durable Object storage and
    requests, rate-limit bindings) against the expected volume. Answer this with
    numbers before PR B.
*   **Q5. AMS test-object deletion.**
    *   `crates/teams-proto/src/ams.rs` has no delete call, and the registry has
        no delete endpoint.
    *   Find the delete call the web client uses, or reuse one fixed test object.
    *   PR E is blocked until this is answered.

## Glossary

Phase 1 terms are defined in the [Phase 1 glossary](api-drift.md#glossary):
endpoint, shape, baseline, `always`, drift, MRI, chat service, CSA, AMS, trouter,
Substrate, `ms-cv`, `<data_dir>`, diagnostics bundle, Gate 0.

New terms:

*   **`reads`, `enums`**: the JSON paths a parser reads, declared per endpoint in
    the registry. They appear in `api/openapi.json` as `x-reads` and `x-enums`.
*   **Shape path**: a path in the `reads` syntax, for example
    `conversations[].lastMessage`. A collapsed map key is written `<key>`.
*   **Drift sink**: the callback that Phase 1's `drift::observe` calls for each
    *confirmed* breaking difference.
*   **Confirmed**: missing, or a changed kind, in N=3 responses in a row within
    one process (`CONFIRM_AFTER`).
*   **Install id**: 32 random hex characters, made once a month per install. It
    is not tied to any account.
*   **Kill switch**: the Worker's `403 {"stop": true}` answer. The app stops
    sending for the rest of the process.
*   **Report-only period**: the canary's first 21 days, counted from the first
    line of `runs.jsonl`.
*   **Personal account**: a Microsoft consumer account on Teams free (also
    called consumer in the code). **Work account**: a Microsoft 365 account.

## Critical User Journeys (CUJs)

### CUJ 1: A user's install sees a field disappear

*   **Given**:
    *   "Send problem reports" is on;
    *   the `conversation_list` baseline marks `conversations[].id` as `always`;
    *   that path is in `reads`.
*   **When**: three chat-list responses in a row arrive without it, so the drift
    sink is called.
*   **Then**:
    1.  The app builds one `ProblemReport` from the G2 fields and sends it.
    2.  It appends `{sent_at, status, report}` to its account's `sent.jsonl`.
    3.  The Worker accepts it with `202`.
    4.  The key (`conversation_list`, `missing`, `conversations[].id`) has no
        issue yet, so the Worker opens one, labelled `api-drift`.

### CUJ 2: A second install reports the same change

*   **Given**: the issue from CUJ 1 is open.
*   **When**: another install reports the same key.
*   **Then**: the Worker updates the counts. It edits the issue body at most once
    every 10 minutes, and only when the text changed. It opens no new issue and
    adds no comment.

### CUJ 3: The same change comes back after the issue was closed

*   **Given**: the maintainer closed the issue.
*   **When**: a report for the same key arrives.
*   **Then**: the Worker opens one new issue that links the closed one, using a
    slot of the daily budget. The key then points to the new issue. A recurring
    break is never treated as resolved.

### CUJ 4: Someone sends forged reports

*   **Given**: a script posts to the Worker URL.
*   **When**:
    *   a report has an unknown field;
    *   or a value outside its closed set;
    *   or an embedded email, JWT, GUID or phone number;
    *   or the sender is over a rate limit.
*   **Then**:
    *   The Worker answers `400` or `429` and opens nothing.
    *   A well-formed forged report for a real key is accepted. The cap of 10
        new issues a day bounds the damage, and the maintainer closes the issue.

### CUJ 5: The maintainer stops a bad release

*   **Given**: version 0.3.1 sends wrong reports.
*   **When**: the maintainer sets `MIN_APP_VERSION=0.3.2` (or
    `ACCEPT_REPORTS=false`) on the Worker.
*   **Then**: the next POST from 0.3.1 gets `403 {"stop": true}`, and that
    process sends nothing more.

### CUJ 6: The canary runs (Phase 3, sketch until Gate 0)

*   **Given**: the canary account is in IronTeams, named in `canary_account`,
    and the timer is installed.
*   **When**: the timer fires while the desktop session is running.
*   **Then**:
    *   `ironteams --canary <label>` renews the session and runs the read checks.
    *   It also runs the write checks if the last successful write run is more
        than 7 days old.
    *   It writes one line per check to `runs.jsonl`.
    *   If the sign-in shows any challenge, it writes `canary/suspended` and
        stops. Every later run refuses until the maintainer deletes that file.

### CUJ 7: The maintainer refreshes the baselines

*   **Given**: the maintainer used the app on both accounts for a few days.
*   **When**: they run `scripts/drift-pr.sh`.
*   **Then**:
    *   The script warns if the CLI was built from a commit older than
        `origin/dev`, or if it cannot tell.
    *   It exports the baselines and `api/openapi.json`.
    *   It opens a PR with `gh`, CI runs green, and the maintainer reviews and
        merges.

## Technical Plan (Architecture)

### Data flow

```text
 IronTeams (opted in), one process per account window
 ┌──────────────────────────────────────────────┐
 │ drift sink (confirmed breaking) ─▶ reports    │      Cloudflare Worker (TypeScript)
 │   build ProblemReport (G2 fields)             │ POST ┌──────────────────────────────┐
 │   send in background, retry 5xx/429/network ──┼────▶ │ /v1/report                   │
 │   reports/<account>/sent.jsonl ◀─ outcome     │ ◀────┤  exact checks + PII patterns │
 │   Settings > Privacy: switch, Reports sent    │ 202  │  rate limit (install, IP)    │
 │   stop on 403 {"stop":true}                   │ 400  │  Issues DO (SQLite):         │
 └──────────────────────────────────────────────┘ 403  │   key → issue, counts,       │
                                                   429  │   daily budget, edit schedule│
                                                        └──────────────┬───────────────┘
                                                                       │ GitHub App
                                                                       ▼ (issues only)
                                                              GitHub issues: api-drift

 Maintainer's machine
   systemd user timer ─▶ ironteams --canary <label> ─▶ runs.jsonl, drift files
                         after 21 days, 2 failed runs ─▶ scripts/canary-issue.sh ─▶ gh issue (canary)
   scripts/drift-pr.sh ─▶ ironteams-cli drift export (baselines + openapi.json) ─▶ gh pr create
```

### 1. Reports in the app (`crates/ironteams/src/backend/reports/`, new)

*   **Setting.**
    *   `GeneralPrefs.send_problem_reports: bool` (default `false`).
    *   It is wired like `beta_updates`: a `"problem-reports"` settings
        command, a store property, a push.
    *   It has its own "Problem reports" section on the Privacy page, outside
        the Teams-settings rows. That way it is never disabled, even offline.
*   **`ProblemReport`** (`report.rs`).
    *   A struct with exactly the G2 fields. It derives `Serialize` and
        `Deserialize`, with `deny_unknown_fields`.
    *   `os` comes from `std::env::consts::OS`.
    *   `change` comes from `teams_proto::drift::Change::name()`.
    *   For `kind_changed`, `from` and `to` are the kind names joined with
        `|`.
    *   `account_kind` is the `work` or `personal` value that `drift_store`
        already receives.
    *   Example:

        ```json
        {"v":1,"install":"3f9c0a…(32 hex)","app_version":"0.2.7","os":"linux",
         "account_kind":"work","endpoint":"conversation_list",
         "path":"conversations[].id","change":"missing"}
        ```

*   **Install id** (`install_id.rs`).
    *   Stored in `<data_dir>/reports/install-id-<YYYY-MM>`.
    *   It is created with `create_new`, so when two account windows reach a new
        month at the same time, exactly one wins and the other reads its file.
    *   Files from earlier months are deleted.
    *   The value is `teams_proto::client::new_epid()` with the hyphens removed.
    *   Mode 0600.
*   **Sender** (`sender.rs`).
    *   `drift_store`'s sink calls `reports::sender::on_drift(&event,
        account_kind)`. It sends one report per key per process.
    *   Just before each send, it re-reads the switch from the prefs file, so
        every account window follows the latest setting.
    *   Sending follows the `update_check.rs` pattern:
        *   `reqwest::Client::builder()` with the user agent and a 10-second
            timeout;
        *   `teams_proto::reqlog::Req::begin_str`;
        *   `.body(json)` with a `content-type` header.

        That satisfies the architecture test
        `every_http_request_goes_through_reqlog`.
    *   **Retries.** On 5xx, 429 or a network error, it retries at most 3 times
        inside the process, with backoff from `other_accounts::delay_after`.
        On other 4xx, it stops.
    *   **Kill switch.** On `403 {"stop": true}`, it stops sending for the rest
        of the process.
    *   The Worker URL is a constant. `IRONTEAMS_REPORTS_URL` (read through
        `compat::var`) overrides it.
    *   **Delivery is best effort.**
        *   There is no queue.
        *   A report that is never delivered is recorded as `not_sent`. The
            same break is detected again in a later session, after 3
            responses.
*   **Local record** (`sent_log.rs`).
    *   Stored in `<data_dir>/reports/<account>/sent.jsonl`, with the account
        folder named as in `drift_store`'s `dir_name()`.
    *   One line per report: `{"sent_at":"<ISO UTC>","status":<HTTP code or
        "not_sent">,"report":<exact JSON as sent>}`.
    *   Each line is written in one append call, mode 0600, and rotated to
        `.1` at 1 MiB, like `drift_store`'s `MAX_EVENTS_BYTES`.
    *   Only one process writes each file, so rotation cannot corrupt
        another process's write.
    *   The 0600 open helper moves from `drift_store.rs` to `backend/util.rs`,
        and both use it.
*   **"Reports sent" page.**
    *   It reads every `reports/*/sent.jsonl` and merges the entries, newest
        first.
    *   Each entry shows the time, the status (delivered, or `not_sent` marked
        differently) and the full report as formatted JSON.
    *   It shows the last 200 entries.

### 2. Shared contract between the app and the Worker

*   **Registry.** At build time the Worker imports `api/openapi.json`. Only
    operations with `x-observed: true` are reportable, and the valid paths of
    each are its `x-reads ∪ x-enums`.
*   **Deploy.** A change to `api/openapi.json` on `dev` redeploys the Worker
    automatically (§3), so the Worker does not lag behind a release built from
    `dev`.
*   **Report fixtures.**
    *   A unit test, `crates/ironteams/src/backend/reports/contract_tests.rs`,
        builds fixtures from the real `ProblemReport` type:
        *   one valid report per `change`;
        *   one invalid report per rule.
    *   It writes them to `target/api-regen/reports/fixtures/` and fails when the
        committed files under `api/reports/fixtures/` differ.
    *   The Worker tests load the same files. Every valid fixture must be
        accepted, and every invalid one rejected for the rule named in its file
        name.

### 3. The Worker (`worker/`, new, TypeScript)

*   **Routes.** `POST /v1/report` takes a JSON body of at most 4 KiB.
    Everything else answers `404`.
*   **Answers:**

    | Code | Meaning | What the app does |
    | --- | --- | --- |
    | `202` | Accepted. This includes a report held by the daily cap. | Records it. |
    | `400` | Invalid report. | Records it and does not retry. |
    | `403` | `{"stop": true}`: `ACCEPT_REPORTS=false`, or `app_version` below `MIN_APP_VERSION` (semver order, pre-releases lower). | Stops for the rest of the process. |
    | `429` | Rate limited. | Retries in the process, within its limit. |

*   **Checks, in order.**
    1.  Size, content type, and the JSON parse.
    2.  The exact field set: unknown or missing fields are rejected.
    3.  Exact values:
        *   `install` matches `^[0-9a-f]{32}$`;
        *   `app_version` matches
            `^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$`;
        *   `os`, `account_kind` and `change` are enum values;
        *   `from` and `to` are kind names, present only for
            `kind_changed`;
        *   `endpoint` has `x-observed: true`;
        *   `path` is in that endpoint's `x-reads ∪ x-enums`.
    4.  The PII patterns.
        *   The fields are every string except `install` and `app_version`.
        *   The patterns are matched anywhere inside the string:

            | Value | Pattern |
            | --- | --- |
            | Email | `[^\s@]+@[^\s@]+\.[^\s@]+` |
            | JWT | `eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+` |
            | GUID with hyphens | `[0-9a-fA-F]{8}-([0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}` |
            | Phone | `\+?\d[\d ()-]{7,}\d` |

        *   `install` and `app_version` are left out because their exact
            formats already allow no other content. A 32-hex id would also
            look like a GUID without hyphens.
    5.  The kill switch.
    6.  The rate limits: the `RL_INSTALL` binding (per install id) and the
        `RL_IP` binding (per IP; its counters are short-lived and the IP is
        never stored).
*   **Logging.** The Worker logs only the key and the answer code. Workers Logs
    and Logpush are not enabled.
*   **The `Issues` Durable Object** (one instance, SQLite-backed, D4).
    *   **Tables:**
        *   `keys(key, issue, gen, state, installs, versions, kinds,
            first_seen, last_day, last_edit, body_hash, pending)`. The
            installs column is a count of distinct ids, shown as "500+" past
            500.
        *   `budget(day, used)`.
    *   **Key:** `drift:<endpoint>:<change>:<path>`.
    *   **One request at a time:** a promise chain inside the object, so
        requests do not interleave while one of them awaits a GitHub call.
    *   **No issue yet.**
        1.  Take a slot from `budget`, which resets lazily when the UTC date
            changes.
        2.  Write `pending(gen, started_at)`.
        3.  Create the issue. Its body carries the hidden marker
            `<!-- drift-key: <key> gen: <n> -->`.
        4.  Record the issue number.
        5.  If the answer is lost or fails, the next attempt first lists recent
            issues with the `api-drift` label (sorted by creation time, read
            directly rather than through search) and adopts any issue whose
            body has the marker.
        6.  With no budget slot, keep the counts and answer `202`. The next
            report after the day changes opens the issue.
    *   **Issue open.**
        *   Update the counts.
        *   Edit the body only when its hash changed and the last edit is at
            least 10 minutes old.
        *   The edit answer returns `state`.
    *   **Issue closed.**
        1.  Seen from the edit answer, or from the stored state.
        2.  Open one regression issue that links the closed one, with a new
            budget slot, `gen + 1` and the same marker protocol.
        3.  Point the key at the new issue only after it is created.
*   **Issue format.**
    *   **Title:** `api-drift: <endpoint> <change> <path>`.
    *   **Body:** a table of method and path template (from `api/openapi.json`),
        change, account kinds seen, app versions, count of distinct installs,
        first seen and last seen (as days).
    *   **Also in the body:** the baseline schema at that path ("before"), the
        protocol notes link (`doc`) and the parser files (`x-parser`).
*   **GitHub access.**
    *   A GitHub App with Issues read and write on this repository only, and no
        webhook.
    *   The Worker signs a JWT with the App key (PKCS#8; `worker/README.md`
        gives the `openssl pkcs8` conversion from GitHub's PKCS#1 file) and
        gets an installation token.
    *   The token is cached in the object's memory and storage until 5 minutes
        before it expires.
    *   The secrets (`GITHUB_APP_ID`, `GITHUB_INSTALLATION_ID`,
        `GITHUB_APP_PRIVATE_KEY`) live in Worker secrets only. The maintainer
        keeps the original key offline for rotation.
*   **Build, test and deploy** (`.github/workflows/worker.yml`).
    *   **Triggers:** changes to `worker/**`, `api/openapi.json` or
        `api/reports/**`.
    *   **Test:** `npm ci`, `tsc --noEmit` and `vitest`.
    *   **Deploy:** on a push to `dev`, after the tests pass, `wrangler
        deploy` runs, using `CLOUDFLARE_API_TOKEN` and
        `CLOUDFLARE_ACCOUNT_ID`.
    *   **Shellcheck:** the same workflow runs `shellcheck` on
        `scripts/drift-pr.sh` and `scripts/canary-issue.sh` (paths
        `scripts/**`).
*   **Failure and recovery.**
    *   The single object is the one shared point of failure.
    *   Its state is durable, so it survives a restart.
    *   While it fails, the Worker answers `5xx`. Apps retry, then record
        `not_sent`, and the break is reported again in a later session.

### 4. Canary (Phase 3, sketch, blocked on Q1 and Q5)

*   **Mode.**
    *   `ironteams --canary <label> [--write]` is a start-up mode of the
        desktop binary, next to `--report-problem`.
    *   It runs only when the account found by label is personal
        (`Account::is_personal`) and is named in `canary_account`. Otherwise
        it exits with an error.
    *   The problem-report sender is never started in this mode.
*   **Session.**
    *   It renews the session with `fresh_sign_in::personal_client`, using the
        account's own browser profile.
    *   If the renewal needs any input or shows a challenge, it writes
        `<data_dir>/canary/suspended` and exits with an error. It never
        retries.
    *   Every later run refuses until the maintainer deletes the file.
*   **Checks** (`trait CanaryOps` in `canary.rs`, so the logic is testable with
    a fake):
    *   read checks, on every run:
        *   `refresh`;
        *   `chat_list`;
        *   `own_presence`.
    *   write checks:
        *   `notes_send`: send `canary <date>` to `48:notes` and poll until it
            appears, for 2 minutes at most;
        *   `ams_roundtrip`: upload a generated 1 KiB image, download it,
            compare the bytes and delete it (Q5).
        *   They run when the last *successful* write run in `runs.jsonl` is more
            than 7 days old, or when `--write` is given.
*   **Drift.**
    *   In canary mode, `drift::set_confirm_after(1)`, so one breaking
        response fails its check (`shape_breaking`).
    *   Confirmation then comes from the two-runs rule below.
    *   Shapes are stored through `drift_store::start(data_dir, label,
        "personal")` and `save_now()` at exit.
*   **Results.**
    *   One line per check in `<data_dir>/canary/runs.jsonl`: time, check, ok
        or an error class, and duration.
    *   The error classes are `http_4xx`, `http_5xx`, `timeout`, `auth`,
        `shape_breaking` and `mismatch`.
*   **Issues after the report-only period** (preserves the brief; the local `gh`
    is a deliberate choice).
    *   `scripts/canary-issue.sh` runs as the unit's `ExecStopPost`.
    *   For the first 21 days, counted from the first line of `runs.jsonl`, it
        opens nothing.
    *   After that, when the same check failed on its last two executions, it
        opens one issue with the maintainer's `gh`, unless one is already open
        for that check.
        *   Label `canary`.
        *   Title `canary: <check> <error class>`.
        *   The body holds only the check, the error class, dates and the app
            version.
*   **Timer** (`packaging/systemd/ironteams-canary.{service,timer}`).
    *   `OnCalendar=daily`, `RandomizedDelaySec=8h`, `Persistent=false`.
    *   `Requisite=graphical-session.target` and
        `PartOf=graphical-session.target`, so it runs only inside the desktop
        session and has a display.
    *   A run is skipped when the machine is off.

### 5. Baseline PRs and the OpenAPI generator (Phase 4)

*   **Generator.**
    *   The test's `document()` moves to `teams_proto::openapi::document(baselines:
        &[Baseline]) -> serde_json::Value`.
    *   `tests/openapi.rs` and `ironteams-cli` both call it.
    *   `ironteams-cli drift export --to <dir>/api/baselines` writes the
        baselines, then `<dir>/api/openapi.json` built from the files it just
        wrote, not from the baselines embedded in its binary.
*   **Build commit.**
    *   `crates/ironteams-cli/build.rs` (new) embeds `IRONTEAMS_GIT_SHA`, like
        `crates/ironteams/build.rs`.
    *   `ironteams-cli --version` prints the version and that commit, or
        `unknown`.
*   **`scripts/drift-pr.sh`.**
    1.  Read the commit from `ironteams-cli --version`.
        *   If it is `unknown`, or not found in the local repository, print
            "cannot tell whether the CLI is current".
        *   If it is not an ancestor of `origin/dev`, or `git diff --quiet
            <sha> origin/dev -- crates/teams-proto/src/endpoints.rs
            crates/teams-proto/src/drift crates/teams-proto/src/openapi.rs`
            fails, print "CLI is older than origin/dev: openapi.json may be
            stale".
        *   Ask before continuing.
    2.  Make a worktree of `origin/dev` in `mktemp -d`.
    3.  Run `drift export --to "$wt/api/baselines"`.
    4.  If nothing changed, stop.
    5.  Otherwise:
        1.  Commit to `feat/baselines-<YYYYMMDD-HHMM>`.
        2.  Push.
        3.  Run `gh pr create` into `dev`. The body lists the added and changed
            files.
        4.  Remove the worktree.
*   **Fallback (not part of the normal flow; in `api/README.md`).**
    *   If the CLI is stale or unavailable, CI's `check` job fails on the
        OpenAPI test.
    *   CI uploads `target/api-regen/` as the artifact `api-regen` (14 days).
    *   It holds `openapi.json`, plus `reports/fixtures/…` once PR A is
        merged.
    *   Run `gh run download <run> -n api-regen`, copy only `openapi.json` to
        `api/openapi.json`, commit and push.

### Rollout

*   **Phase 2.**
    1.  Land PRs A to C.
    2.  Deploy the Worker.
    3.  The maintainer's two installs opt in first, and are watched for 2
        weeks.
    4.  Then the release notes mention the switch.
*   **Phase 3.** PR E starts after Q1 shows that the renewal needs no click, and
    Q5 is answered. Report-only for 21 days. If Q1 shows a click is needed, the
    canary stays a manual `ironteams --canary` run.
*   **Phase 4.** PR D can land at any time. Crash reports wait for their own
    design.

## Alternatives Considered

### A: A GitHub token inside the app

*   **Pros:** no Worker to run.
*   **Cons:** anyone can extract the token and spam, close or edit issues.
*   **Reason for rejection:** an extractable write credential in a public
    binary ([brief, Alternatives Weighed](../egm/concepts_brief_api_drift.md#alternatives-weighed)).

### B: Reports only through the user's local `gh`

*   **Pros:** GitHub authenticates the sender.
*   **Cons:** it needs a GitHub account and `gh` on every user's machine.
*   **Reason for rejection:** it excludes the users the reports are for (brief).
    The maintainer's own canary uses `gh`, because the maintainer has it.

### C: Sending redacted log lines

*   **Pros:** more context per report.
*   **Cons:** regex redaction removes only known patterns, and a leak in a public
    issue is permanent.
*   **Reason for rejection:** it breaks brief rule 1 (an allowlist, not
    redaction).

### D: An issue only after several reports

*   **Pros:** fewer false issues.
*   **Cons:** with few users, a real break may never reach the threshold.
*   **Reason for rejection:** the first report opens the issue (brief). The
    daily cap limits forgery instead.

### E: Worker state in KV, or found with GitHub search

*   **Pros:** less code.
*   **Cons:**
    *   KV is eventually consistent, so two first reports within about a minute
        open two issues.
    *   GitHub search is limited to about 30 requests a minute and its index
        lags (GitHub REST documentation, 2026).
*   **Reason for rejection:** duplicate issues. A Durable Object handles its
    requests one at a time.

### F: One Durable Object per key, plus a `Budget` object

*   **Pros:** a fault in one key does not stop the others.
*   **Cons:** slot logic between objects. At a few reports a day the isolation
    buys nothing.
*   **Reason for rejection:** D4 (change 6).

### G: Worker in Rust (`workers-rs`)

*   **Pros:** the app and the Worker would share the `ProblemReport` type.
*   **Cons:** a wasm build in CI, and a smaller toolchain for Durable Object
    tests.
*   **Reason for rejection:** an author decision for TypeScript. The shared
    fixtures (§2) catch differences on every rule.

### H: Canary in GitHub Actions with a stored refresh token or browser profile

*   **Pros:** it runs whether or not the maintainer's machine is on.
*   **Cons:**
    *   The token lasts a day at most, so the maintainer would paste a new one
        every day.
    *   A browser profile is the whole account.
    *   Sign-ins from datacenter addresses are an assumed lockout risk.
*   **Reason for rejection:** change 1.

### I: No scheduled canary

*   **Pros:** no new mode.
*   **Cons:** AMS upload stays unchecked for days.
*   **Reason for rejection:** it leaves G7 unmet.

### J: Event codes in drift reports

*   **Pros:** it shows what the user did before the break.
*   **Cons:** a fingerprint tied to an install id, and little value when the
    endpoint and path already name the call.
*   **Reason for rejection:** D1 (change 3). The codes move to the crash design.

### K: Baseline PRs from a timer, or from the Worker through a second GitHub App

*   **Pros:** no manual step.
*   **Cons:**
    *   A timer depends on the machine being on.
    *   A report holds one path, not a shape, so it cannot rebuild a baseline.
    *   A forged report could propose a poisoned baseline.
*   **Reason for rejection:** change 2.

### L: The Microsoft 365 Developer Program sandbox

*   **Pros:** a test tenant for enterprise endpoints.
*   **Cons:** since 2024 it has been mostly limited to Visual Studio subscribers
    and partners (brief, 2026-12-04).
*   **Reason for rejection:** not available to this account.

### M: The work account or the maintainer's personal account as the canary

*   **Pros:** no new account.
*   **Cons:**
    *   company policy;
    *   lockout risk;
    *   losing the personal account is costly.
*   **Reason for rejection:** brief (Alternatives Weighed).

### N: Baseline updates by direct commit

*   **Pros:** no PR to review.
*   **Cons:** a breaking change would be accepted as truth with no review.
*   **Reason for rejection:** brief (Key Decisions).

### O: Report issues in a private repository

*   **Pros:** a leak or a forged issue would not be public.
*   **Cons:**
    *   Contributors and users cannot see known breaks.
    *   The brief makes the public issue the output.
*   **Reason for rejection:** not chosen. Switching later only means changing
    `REPO` and installing the same App, so it stays a cheap fallback if a privacy
    finding appears.

### P: A triage queue inside the Worker, GitHub Discussions, or proof of work

*   **Cons:**
    *   A queue needs storage and a review UI.
    *   Discussions do not support labels the same way.
    *   Proof of work costs every real install CPU and does not stop a script.
*   **Reason for rejection:** each is more machinery than the bound in G6 needs.

## Risks & Mitigations

| Risk | Impact | Mitigation | Phase |
| --- | --- | --- | --- |
| A well-formed forged report for a real key | A misleading public issue | Only (endpoint, change, path) keys with a baseline are valid; at most 10 new issues a day; per-install and per-IP rate limits; the maintainer closes it | 2 |
| Personal data in a report | A permanent public leak | Every field closed (G2); exact checks plus PII patterns in the Worker; contract fixtures in CI; "Reports sent" shows the user everything | 2 |
| GitHub App key or `CLOUDFLARE_API_TOKEN` leaks | Issue spam, or a Worker that logs IPs | Issues-only App on one repository; key only in Worker secrets; rotation in `worker/README.md` (revoke the key in the App settings, `wrangler secret put`, redeploy); the Cloudflare token is scoped to Workers edit | 2 |
| Worker, Durable Object or GitHub outage | Reports lost | Best-effort delivery: `not_sent` is recorded locally, and the break is reported again in a later session | 2 |
| GitHub secondary write limits | The App is suspended for a while | Edits at most once every 10 minutes per issue, only when the body changed; at most 10 creations a day | 2 |
| Free plan exhausted | The Worker stops | Q4 numbers before PR B; the kill switch | 2 |
| Endpoint renamed after a release | Older installs get `400` for that endpoint | Recorded as `400` on "Reports sent"; the break still appears in the local `events.jsonl`; accepted | 2 |
| Gate 0 fails (the renewal needs a click) | No unattended canary | The canary stays a manual run (Rollout) | 3 |
| Canary account locked by a challenge | Account lost | `suspended` file, no automatic retry, a dedicated account that can be replaced in minutes | 3 |
| Stale CLI writes a stale `openapi.json` | The baseline PR fails CI | Warning at script start; the CI test; the artifact fallback | 4 |

## Non-Functional Requirements

*   **Security & Privacy.** See the Risks table.
    *   The Worker stores no IP. Rate-limit counters are short-lived, and Workers
        Logs and Logpush are off.
    *   Cloudflare's own platform logs are outside this design's control.
*   **Performance.**
    *   A report is about 300 bytes, sent on a background task, at most once per
        key per process.
    *   `sent.jsonl` is capped at 2 × 1 MiB per account.
*   **Rollout & Rollback.**
    *   Reports are off by default.
    *   `ACCEPT_REPORTS=false` stops every running install at its next attempt.
    *   The canary timer is removed with `systemctl --user disable --now
        ironteams-canary.timer`.

## Additional Resources

*   [`docs/spikes/personal-auth.md`](../spikes/personal-auth.md): Gate 0, and the
    rule never to automate sign-in retries.
*   [Brief privacy rules](../egm/concepts_brief_api_drift.md#privacy-rules-for-problem-reports)
*   `crates/diag/src/redact.rs`: why redaction is not enough.
*   Commit `ec9cf3d7`: the personal sign-in through the Teams free redirect, with
    a one-day refresh token.

## Future Improvements

*   **Crash reports (a separate design, D2).** Requirements carried over:
    *   brief privacy rule 2: the last 10 to 20 event codes, placed at real call
        sites (`Cmd::SelectChat`, `Send`, `AttachImage`, … in
        `backend/mod.rs:167`);
    *   correct handling of caught panics, for example `drift::guarded`: remove
        the pending file in `logging::log_exit`, or another rule;
    *   safe cleaning of the source location: only `crates/…` paths; anything
        else becomes `<dependency>`; the Worker checks the same;
    *   an explicit opt-in mirror for the hook (the `LINK_PREVIEWS` pattern in
        `prefs.rs`) and a defined lifecycle for `data_dir`;
    *   no lock that can deadlock inside the hook;
    *   a daily budget separate from `api-drift`;
    *   weigh Sentry or GlitchTip.
*   **Enterprise baselines from reports:** only if a report carries the full
    shape of the changed object. This needs its own privacy review.
*   **Persisted drift counters** across sessions, for rarely loaded endpoints
    (from Phase 1).

## Open review findings (accepted, not fixed)

*   **IR-28.** `IRONTEAMS_REPORTS_URL` is honoured in release builds, like the
    other `IRONTEAMS_*` variables. `system.txt` shows its value.
*   **IR-30.** No ">4 KiB" fixture can be built from the type. The size limit is
    tested in the Worker only.
*   **IR-31.** Retries are counted per process and are not kept across restarts.
    A report can be sent again in each session in which the break is confirmed;
    the Worker deduplicates by key.
*   **IR-34.** A Worker-only PR also runs the full Rust CI, because `worker/**`
    is not in `ci.yml`'s `paths-ignore`. Accepted for now.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

### Delivery order

Each PR goes into `dev` and must be green on CI before the next one starts.
Repo rules apply: CI is the only build, branches are `feat/**`, and `dev` is
merged in before each push. PR D can land at any time.

1.  **PR A, report contract:** the types, the install id, the contract fixtures.
    Nothing is sent.
2.  **PR B, Worker:** `worker/`, its tests, `worker.yml`. The first deploy
    happens after the maintainer creates the Cloudflare account and the GitHub
    App.
3.  **PR C, sending in the app:** the setting, the sender, the local record,
    "Reports sent", and the documentation of what is sent.
4.  **PR D, generator and baseline script** (Phase 4).
5.  **PR E, canary** (Phase 3). Blocked on Q1 and Q5. Kept at sketch level here.

### PR A: report contract

1.  **`crates/ironteams/src/backend/reports/mod.rs`** (Create).
    *   Declares the modules.
    *   `#![cfg_attr(not(test), allow(dead_code))]` until PR C, because nothing
        calls these types yet.
2.  **`crates/ironteams/src/backend/reports/report.rs`** (Create).
    *   `ProblemReport` (G2) and `ProblemReport::from_drift(&DriftEvent,
        account_kind, install) -> ProblemReport`.
    *   Unit tests:
        *   each `Change` gives the right fields;
        *   `from` and `to` are present only for `kind_changed`;
        *   a round trip of the JSON;
        *   unknown fields are rejected.
3.  **`crates/ironteams/src/backend/reports/install_id.rs`** (Create).
    *   `current(data_dir, year_month) -> String`, using
        `install-id-<YYYY-MM>` with `create_new`, then a read.
    *   Earlier months' files are deleted.
    *   Unit tests with a tempdir: two calls in the same month give one id; a
        new month gives a new id.
4.  **`crates/ironteams/src/backend/util.rs`** (Modify) and
    **`crates/ironteams/src/backend/drift_store.rs`** (Modify): move the private
    0600 open helper into `util.rs`, and use it from `drift_store`.
5.  **`crates/ironteams/src/backend/mod.rs`** (Modify): `pub(crate) mod
    reports;`.
6.  **`crates/ironteams/src/backend/reports/contract_tests.rs`** (Create).
    *   A `#[cfg(test)]` module. It writes the fixtures to
        `target/api-regen/reports/fixtures/` (target directory as in
        `teams-proto/tests/openapi.rs`).
    *   It compares them with `api/reports/fixtures/`.
7.  **The fixture files** (Create, copied from the CI artifact on the first run):
    *   `api/reports/fixtures/valid/missing.json`
    *   `api/reports/fixtures/valid/kind_changed.json`
    *   `api/reports/fixtures/valid/unknown_enum_value.json`
    *   `api/reports/fixtures/invalid/extra_field.json`
    *   `api/reports/fixtures/invalid/missing_field.json`
    *   `api/reports/fixtures/invalid/bad_enum.json`
    *   `api/reports/fixtures/invalid/unknown_endpoint.json`
    *   `api/reports/fixtures/invalid/unobserved_endpoint.json`
    *   `api/reports/fixtures/invalid/path_not_in_reads.json`
    *   `api/reports/fixtures/invalid/bad_version.json`
    *   `api/reports/fixtures/invalid/bad_install.json`
    *   `api/reports/fixtures/invalid/from_without_kind_changed.json`
8.  **`crates/ironteams/src/backend/EGM.md`** (Modify): the `reports` module.

### PR B: Worker

9.  **`worker/package.json` and `worker/package-lock.json`** (Create).
    *   Dev dependencies: `wrangler`, `typescript`, `vitest` and
        `@cloudflare/vitest-pool-workers`, at the current versions when PR B is
        written, pinned by the lockfile.
    *   Node 22.
10. **`worker/wrangler.toml`** (Create).
    *   `main = "src/index.ts"`, and `compatibility_date` set to the date of
        PR B.
    *   The Durable Object `Issues`, with migration tag `v1` and
        `new_sqlite_classes = ["Issues"]`.
    *   Rate-limit bindings: `RL_INSTALL` (10 per 60 s) and `RL_IP` (30 per 60
        s).
    *   `[vars]`:
        *   `ACCEPT_REPORTS = "true"`
        *   `MIN_APP_VERSION = "0.0.0"`
        *   `NEW_ISSUES_PER_DAY = "10"`
        *   `REPO = "MohamedEslam04/teams-in-rust"`
11. **`worker/tsconfig.json`** (Create): strict, with `resolveJsonModule`
    (it imports `../api/openapi.json`).
12. **`worker/src/index.ts`** (Create): the route and the answer table of §3.
    It logs only the key and the answer code.
13. **`worker/src/validate.ts`** (Create): checks 1 to 3 and 5 of §3, as a pure
    function.
14. **`worker/src/patterns.ts`** (Create): the four PII patterns of §3,
    matched inside strings.
15. **`worker/src/registry.ts`** (Create).
    *   Builds `Map<operationId, {method, path, reads: Set, enums: Set,
        schema, doc, parser}>` from `api/openapi.json`.
    *   Includes only operations with `x-observed: true`.
16. **`worker/src/issues.ts`** (Create): the `Issues` Durable Object of §3.
17. **`worker/src/body.ts`** (Create): the issue title and body templates, with
    the marker.
18. **`worker/src/github.ts`** (Create).
    *   The App JWT (RS256, PKCS#8, WebCrypto) and the installation token.
    *   `createIssue`, `updateIssue` and `listRecentIssues(label)`.
    *   Creates the `api-drift` label when it is missing.
19. **The test files** (Create). They use Miniflare, with GitHub mocked by
    `fetchMock`, and fixtures loaded with `import.meta.glob`.
    *   `worker/test/validate.test.ts`: every fixture; every allowed string from
        `api/openapi.json` and every enum value passes the patterns.
    *   `worker/test/patterns.test.ts`: an email, a JWT, a GUID and a phone
        number embedded in otherwise valid strings are caught; valid semver
        versions, dotted paths and `["@odata.nextLink"]` are not.
    *   `worker/test/issues.test.ts`:
        *   two concurrent first reports give one issue;
        *   a lost create answer is recovered through the marker;
        *   the budget;
        *   the 10-minute edit rule;
        *   a closed issue gives one regression issue.
    *   `worker/test/routes.test.ts`: `202`, `400`, `403` (both reasons) and
        `429` (both bindings).
    *   `worker/test/github.test.ts`: token caching and label creation.
20. **`.github/workflows/worker.yml`** (Create).
    *   Triggers: `push` and `pull_request` on `worker/**`, `api/openapi.json`,
        `api/reports/**` and `scripts/**`.
    *   Job `test`: `actions/checkout@v7`, `actions/setup-node@v4` (Node 22),
        `npm ci`, `tsc --noEmit`, `vitest run`.
    *   Job `shellcheck`.
    *   Job `deploy`: on push to `dev`, after `test`, `wrangler deploy`.
21. **`worker/README.md`** (Create): covers
    *   creating the App (Issues read and write, this repository, no webhook);
    *   the PKCS#8 conversion;
    *   `wrangler secret put` for the three secrets;
    *   the two repository secrets;
    *   the kill-switch variables;
    *   key rotation.
22. **`.gitignore`** (Modify): add `worker/node_modules/` and `worker/.wrangler/`.

### PR C: sending in the app

23. **`crates/appearance/src/general.rs`** (Modify).
    *   Adds `#[serde(deserialize_with = "lenient")] pub send_problem_reports:
        bool`.
    *   Adds the field to `impl Default` (`false`) and to the
        `round_trip_and_corrupt_file` test literal.
    *   A test checks that an old prefs file loads with the switch off.
    *   **`crates/appearance/EGM.md`** (Modify).
24. **`crates/ironteams/src/backend/reports/sender.rs`** and
    **`sent_log.rs`** (Create). The behaviour of §1. Tests use a hand-written
    tokio `TcpListener` stub (no new dependency):
    *   off, or demo mode, sends nothing;
    *   on sends once;
    *   a retry on 5xx and 429;
    *   no retry on 400;
    *   a stop on 403;
    *   a `not_sent` line after the retries run out;
    *   rotation at 1 MiB.
25. **`crates/ironteams/src/backend/reports/mod.rs`** (Modify): remove the
    `dead_code` allow.
26. **`crates/ironteams/src/backend/drift_store.rs`** (Modify): the sink also
    calls `reports::sender::on_drift(event, account_kind)`.
27. **`crates/ironteams/src/ui/settings/command.rs`** (Modify): a
    `"problem-reports"` command next to `"beta-updates"` (around lines 932-938).
    It sets `c.local.general.send_problem_reports`, saves the prefs, pushes the
    local values and says "Saved".
28. **`crates/ironteams/src/ui/settings/push.rs`** (Modify).
    *   Pushes the switch next to line 416.
    *   Pushes `reports-sent` rows, read from every `reports/*/sent.jsonl`, at
        most 200.
29. **`crates/ironteams/ui/stores/settings_store.slint`** (Modify).
    *   `in-out property <bool> problem-reports` next to line 446.
    *   `in property <[ReportSentRow]> reports-sent`, where `ReportSentRow`
        is `{when: string, status: string, delivered: bool, json: string}`.
30. **`crates/ironteams/ui/pages/settings_pages.slint`** (Modify).
    *   **New section.** `PrivacyPage` gets a "Problem reports" section outside
        the Teams-settings loop:
        *   a switch row, "Send problem reports". Its description: "When a
            Microsoft service stops sending something IronTeams reads, send a
            short report. It has no message text, no names and no account
            identifiers. See exactly what was sent under Reports sent.";
        *   a "Reports sent" button.
    *   **Existing note.** "IronTeams sends no diagnostic data…" is kept when
        the switch is off. When it is on, the note says: "Problem reports are
        on. They go to the IronTeams issue tracker."
    *   **Inlining.** Visuals go in a child element, not on the root (the
        comment in `.github/workflows/ci.yml` above "Generated UI code size").
    *   **Colours** come from theme tokens only.
31. **`crates/ironteams/ui/pages/settings_reports_sent.slint`** (Create) and
    **`crates/ironteams/ui/pages/settings.slint`** (Modify).
    *   The page key is `"reports-sent"`. Its route goes into `settings.slint`
        next to the `privacy` branch (around line 200), with the import at the
        top.
    *   A back action returns to `privacy`.
    *   Rows show the time, the status (`not_sent` marked differently from
        delivered) and the JSON in a monospace block that uses a theme token.
    *   Empty state: "No reports sent".
32. **`crates/ironteams/src/backend/settings/index.rs`** (Modify): search entries
    for "problem reports" and "reports sent".
33. **`crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po`** (Modify): the
    Arabic strings for items 30 and 31.
34. **`crates/ironteams/src/ui_tests/settings.rs`** (Modify): a test for the
    switch command, and one for the "Reports sent" page with one delivered entry
    and one `not_sent` entry.
35. **`crates/diag/src/bundle.rs`** (Modify) and **`crates/diag/EGM.md`**
    (Modify): `IRONTEAMS_REPORTS_URL` joins the `system.txt` list of variables.
36. **`docs/privacy.md`** (Create): every field a report can hold, linking to
    the fixtures.
37. **The "no telemetry" texts** (Modify each). New wording: "IronTeams sends
    nothing unless you turn on problem reports in Settings > Privacy (see
    docs/privacy.md)."
    *   `README.md` (line 601)
    *   `site/index.html`
    *   `site/faq.html`
    *   `site/troubleshooting.html`
    *   the footers of `site/404.html`, `site/getting-started.html`,
        `site/install.html` and `site/platforms.html`
    *   `packaging/io.github.mohamedeslam04.ironteams.metainfo.xml` (lines
        17-18)
    *   `packaging/rpm/ironteams.spec` (lines 58-59)
    *   `crates/ironteams/src/sign_in_failure.rs` (comment at line 20)
38. **The EGM.md files** (Modify):
    *   `crates/ironteams/src/backend/settings/EGM.md`
    *   `crates/ironteams/src/ui/settings/EGM.md`
    *   `crates/ironteams/src/backend/EGM.md`

### PR D: generator and baseline script

39. **`crates/teams-proto/src/openapi.rs`** (Create) and
    **`crates/teams-proto/src/lib.rs`** (Modify).
    *   `pub mod openapi;` holds `document(baselines: &[Baseline]) -> Value`,
        moved unchanged from `tests/openapi.rs`.
    *   **`crates/teams-proto/tests/openapi.rs`** (Modify): calls it.
40. **`crates/teams-proto/src/endpoints.rs`** (Modify) and
    **`crates/teams-proto/tests/endpoints.rs`** (Modify).
    *   `EndpointSpec.parser: &'static [&'static str]` (default `&[]`), last in
        the macro's order of optional fields. The comment at line 166 is
        updated.
    *   It is filled for the export endpoints:

        | Endpoint | Parser files |
        | --- | --- |
        | `conversation_list` | `crates/teams-proto/src/model.rs` |
        | `message_list` | `crates/teams-proto/src/model.rs`, `crates/calling/src/history.rs` |
        | `csa_get_teams` | `crates/teams-proto/src/teams.rs` |
        | `presence_get` | `crates/teams-proto/src/presence.rs` |
        | `profile_fetch_short` | `crates/teams-proto/src/mt.rs` |
        | `trouter_allocate` | `crates/teams-proto/src/trouter.rs`, `crates/calling/src/ngc_trouter.rs` |
        | `people_search_substrate` | `crates/teams-proto/src/people.rs` |
        | `ams_create_object` | `crates/teams-proto/src/ams.rs` |

    *   The test checks that each file exists.
    *   The generator emits `x-parser`.
    *   `api/openapi.json` is regenerated.
41. **`crates/ironteams-cli/build.rs`** (Create) and
    **`crates/ironteams-cli/src/main.rs`** (Modify).
    *   `build.rs` embeds `IRONTEAMS_GIT_SHA`, like `crates/ironteams/build.rs`.
    *   `--version` prints `ironteams-cli <version> (<sha>)`.
42. **`crates/ironteams-cli/src/drift.rs`** (Modify): after writing the
    baselines, writes `<to>/../openapi.json` with
    `teams_proto::openapi::document` from the files it just wrote. It prints
    the path.
43. **`scripts/drift-pr.sh`** (Create): the flow of §5.
    *   `set -euo pipefail`, and shellcheck-clean.
    *   It needs `git`, `gh`, and `ironteams-cli` (from `IRONTEAMS_CLI` or
        `PATH`).
44. **`api/README.md`** (Modify): adds "Refreshing baselines" (the script) and
    "Fallback: CI artifact" (§5), and documents `x-parser`.
45. **`crates/teams-proto/EGM.md`** and **`crates/ironteams-cli/EGM.md`**
    (Modify).

### PR E: canary (sketch, blocked on Q1 and Q5)

To be detailed after Gate 0. Expected files:

*   **`crates/session/src/lib.rs`**: `Config.canary_account: Option<String>`.
    *   It gets `#[serde(default)]` and is added to `impl Default`.
    *   The `Config { … }` literals in tests switch to `..Default::default()`.
*   **`crates/ironteams/src/canary.rs`**: the mode, `CanaryOps` and the checks.
    `main.rs` gets `mod canary;` and dispatches the mode before
    `single_instance`.
*   **`crates/ironteams/src/main.rs`**: `start_drift_store` becomes
    `pub(crate)`.
*   **`crates/teams-proto/src/drift/mod.rs`**: `set_confirm_after`.
*   **Q5:** `crates/teams-proto/src/ams.rs`, `endpoints.rs` and
    `api/openapi.json` for the AMS delete.
*   **`packaging/systemd/ironteams-canary.service`** and **`.timer`**, and
    **`scripts/canary-issue.sh`**.
*   **`docs/canary.md`**: setup, suspension, report-only, and what to do on an
    "unusual sign-in" email.
*   **The EGM.md files** of `session`, `teams-proto`, and `ironteams/src`.

### Verification Plan

*   **CI per PR.** `ci.yml` covers clippy, check (nextest and doctests), fmt,
    machete and the layer scripts. `worker.yml` covers PR B and every change to
    `api/openapi.json`, `api/reports/**` or `scripts/**`.
*   **PR A.** The unit tests and the contract test pass. The fixtures are
    committed from the first CI artifact.
*   **PR B.** Vitest passes. By hand, after the accounts exist:
    1.  Dispatch or push the deploy.
    2.  `curl` a valid fixture: one issue opens.
    3.  The same `curl` again: the issue is counted, with no new issue.
    4.  An invalid fixture: `400`.
    5.  `ACCEPT_REPORTS=false`: `403 {"stop":true}`.
    6.  Close the issue, then the valid fixture again: one regression issue
        opens.
    7.  Close the test issues.
*   **PR C.**
    *   Backend and UI tests pass.
    *   Live:
        1.  Build a `ci/build-drift-test` branch whose `presence_get` baseline
            marks a fake `reads` path `always`.
        2.  Run its test build with reports on.
        3.  One report appears under "Reports sent", and one issue opens.
        4.  Delete the branch.
*   **PR D.**
    *   `tests/openapi.rs` passes, using the library function.
    *   `ironteams-cli --version` shows the commit.
    *   A script run with an unchanged export opens nothing. A changed export
        opens a PR whose first CI run is green.
    *   A stale or unknown CLI shows its warning.
*   **PR E.**
    *   Unit tests with a fake `CanaryOps`.
    *   A manual `ironteams --canary canary --write` writes five lines.
    *   Then 21 days of report-only, counting skipped and suspended days.
*   **First month after Phase 2.** The maintainer labels each `api-drift` issue
    in triage. The success metrics in Goals apply.
