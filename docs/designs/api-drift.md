# API reference, drift detection and problem reports

*   **Author:** Mohamed Eslam
*   **Status:** Proposed (revised after review)
*   **Date:** 2026-12-04
*   **Revision:** 2, after the EGM review in
    [`docs/egm/consolidated_review_report_api_drift.md`](../egm/consolidated_review_report_api_drift.md)

--------------------------------------------------------------------------------

## Overview

IronTeams calls many Microsoft hosts (a grep of the host strings in `crates/`
on 2026-12-04 finds more than 40). Only Microsoft Graph has a public API
description. The rest are private, undocumented APIs that Microsoft can change at
any time: the chat service, the CSA aggregator, AMS media, trouter, flightproxy
and call signaling, asyncgw, presence, Substrate, and the consumer chat service
`msgapi.teams.live.com`. The [Glossary](#glossary) explains these names.

This design adds a way to learn about such changes before users do, and an API
reference that matches what Microsoft actually sends. It is delivered in four
phases:

1.  **Phase 1, observed reference (detailed in this document).**
    *   A nightly job, with no sign-in, compares the official Teams web client
        build with the client version IronTeams sends.
    *   Every Microsoft endpoint that IronTeams reads as JSON through
        `Client::json` or `Client::json_as` is declared once, as a variant of an
        `Endpoint` enum.
    *   The app records the shape of those responses (field names and types,
        never values), merges many responses into one shape, and compares new
        responses with a committed baseline. Only a field the app reads that was
        always present and is now missing (or changed type) counts as breaking.
    *   An OpenAPI 3.1 file is generated from the endpoint registry plus the
        baselines. It opens in any OpenAPI viewer and imports into Postman.
2.  **Phase 2, problem reports.** Users who opt in send structured problem
    reports through a Cloudflare Worker, which opens or updates GitHub issues.
3.  **Phase 3, canary.** A scheduled job on a dedicated consumer Microsoft account
    checks the core consumer paths, after Gate 0.
4.  **Phase 4, automation.** Baseline updates arrive as PRs; crash reports reuse
    the Worker.

Phases 2 to 4 get their own design documents. This document fixes only the
hand-off point they attach to (see [Technical Plan §8](#8-hand-off-to-phases-2-to-4)).

## The Problem

When Microsoft changes a private API, IronTeams breaks. Today the maintainer
learns of a change only when a feature fails on their machine or a user reports
it. Three factors make this hard to see:

*   **Silent breakage.** `crates/teams-proto` parses responses by hand from
    `serde_json::Value` with `.get("x")` lookups and lenient defaults. When
    Microsoft removes or renames a field, parsing usually does not fail: the
    value becomes empty and a feature stops working with no error in the log.
    The request log (`crates/teams-proto/src/reqlog.rs`) catches failed status
    codes, not a successful response with a changed shape.
*   **No reference a person will read.** What is known about each service lives
    in prose (`docs/protocol.md` and `docs/protocol-calls.md`, about 2,400 lines
    on 2026-12-04), in test JSON spread across crates, and in the parsers. The
    maintainer, AI coding agents and outside contributors need a browsable
    reference.
*   **No test account.** There is no Microsoft 365 test tenant. The maintainer
    has a work account the company can close at any time and an unpaid personal
    account. Neither may be used by an automated job in a public repository.

The design makes the shapes Microsoft actually sends the reference, detects
differences in the running app, warns only when a field the app reads
disappears, and generates the human-readable reference from the same data.

## Goals

*   **G1. Every Microsoft endpoint read through `Client::json` or
    `Client::json_as` is declared once** in `crates/teams-proto/src/endpoints.rs`
    with a stable id, method, host pattern and path template. Measured: these two
    functions take an `Endpoint` instead of a free-text label, so a call without
    one does not compile; a test checks that ids are unique.
*   **G2. Response shapes are recorded and compared with committed baselines.**
    A shape is the tree of field names and value types, merged over many
    responses, with id-like object keys collapsed to `<key>` and no values.
    Measured: unit tests with real response samples, including optional fields,
    `null`, empty arrays and id-keyed maps.
*   **G3. Differences are classified.**
    *   *Breaking*: for an endpoint with a baseline, a field listed in its
        `reads` that the baseline marks as always present is missing, or has a
        different non-null type, in N consecutive responses whose parent object
        is present.
    *   *Informational*: any other difference.
    Status-code failures and auth failures are not drift; `reqlog` already logs
    them.
*   **G4. A generated OpenAPI 3.1 file** (`api/openapi.json`) describes every
    declared endpoint, produced from the registry plus the baselines by a test,
    and checked in CI to be up to date.
*   **G5. Early warning with no sign-in.** A nightly job compares the build
    version of the official web client (consumer and work, tracked separately)
    with `CLIENT_VERSION` and keeps one GitHub issue up to date. The issue closes
    when `CLIENT_VERSION` is updated to match.
*   **G6. No personal data leaves the machine in Phase 1.** Drift is written to
    the local log, local files and the diagnostics bundle only, and those hold no
    values.
*   **G7. Committed baselines hold no ids.** A CI test checks every file in
    `api/baselines/`.
*   **Success metrics (first month):** at most one false breaking warning per
    week on the maintainer's two accounts; a removed field that the app reads is
    reported within the first session that loads that endpoint N times; no
    baseline fails the G7 test.

## Non-Goals

*   **An `Endpoint` on every HTTP request.** Requests sent through
    `Client::request`, `request_as`, `request_raw_as`, `request_location`,
    `bytes` and direct `reqlog::Req` users keep their current signatures. They can
    be declared later if the reference needs them.
*   **Describing Microsoft Graph again.** Graph calls use `Endpoint::Graph(label)`,
    are never observed, and the OpenAPI file links to Microsoft's official
    description (the `microsoftgraph/msgraph-metadata` repository).
*   **A Postman collection or an AsyncAPI file.** Postman imports OpenAPI 3.x
    directly. Trouter events have no source of truth to generate from.
*   **Drift detection for trouter push events and consumer polling.**
*   **Drift inside JSON-encoded string properties** (for example
    `properties.cards`, `properties.mentions`): the shape records `string`.
*   **Contract tests that feed baselines to the parsers.** The parsers are lenient
    and rarely fail; see Future Improvements.
*   **Rewriting `teams-proto` parsing onto typed serde structs.**
*   **Replacing `docs/protocol.md` and `docs/protocol-calls.md`.** The generated
    reference links to them.
*   **Sending anything off the machine in Phase 1.**
*   **Detailed design of Phases 2 to 4**, including the Worker's validation and
    abuse limits and the seven privacy rules for reports (they are in the
    brainstorm brief, [`docs/egm/concepts_brief_api_drift.md`](../egm/concepts_brief_api_drift.md),
    and move to the Phase 2 design).
*   **Using the work account or the maintainer's personal account in any
    automated job.**

## Open Questions

*   **Q1. Gate 0 result.** Does the consumer browser sign-in give a refresh token
    that rotates and lasts, or a single-page-app token that expires after 24
    hours? Answered by one manual sign-in with a new consumer account. Blocks
    only Phase 3.
*   **Q2. N.** How many consecutive responses before a breaking difference
    counts. Starts at 3; revisited after the first month against the false-alarm
    budget.
*   **Q3. Web client version source.** Which public file of the web client holds
    the build version, and how it compares with `CLIENT_VERSION`
    (`49/25113001312`). Answered by the spike in PR 1 before its script is
    written.

## Glossary

*   **Endpoint**: one HTTP operation: a method plus a path template on a host.
*   **Shape**: the tree of field names and value types of a JSON response, with
    no values.
*   **Baseline**: a shape merged from many real responses, committed in
    `api/baselines/<id>.json`.
*   **`always`**: a baseline flag on a field: it was present every time its parent
    object was present.
*   **Drift**: a difference between a new response's shape and the baseline.
*   **MRI**: a Teams id with a type prefix, for example `8:orgid:…` (a user),
    `19:…@thread.v2` (a chat or channel), `28:…` (a bot), `48:notes` (the "notes
    to self" chat).
*   **Chat service**: `<region>.ng.msg.teams.microsoft.com` (work) or
    `msgapi.teams.live.com` (consumer): conversations and messages.
*   **CSA**: the chat service aggregator, which lists teams and channels.
*   **AMS**: the media service (`*.asm.skype.com`) for images and voice.
*   **Trouter**: the websocket service that pushes new messages and calls.
*   **Substrate**: the Microsoft 365 search and people service.
*   **`ms-cv`**: a correlation id Microsoft returns per request; a support case can
    search for it.
*   **`<data_dir>`**: the app's data directory (`~/.local/share/ironteams` on
    Linux), from `session::Paths`.
*   **Diagnostics bundle**: the `.tar.gz` written by "Report a problem"
    (`crates/diag`), redacted, never uploaded by the app.
*   **Gate 0**: the manual check in Q1. Phase 3 starts only if it passes.

## Critical User Journeys (CUJs)

### CUJ 1: Microsoft removes a field the app reads

*   **Given**: the maintainer runs IronTeams with the work account; the baseline
    for `chat_list` marks `lastMessage` as `always` (it was present in every
    captured chat-list response), and `lastMessage` is in `reads`.
*   **When**: Microsoft stops sending `lastMessage`, and 3 consecutive
    chat-list responses arrive without it while their `conversations[]` items
    are present.
*   **Then**: teams-proto writes one `warn` line naming the endpoint, the path and
    "breaking"; the app appends one line to its local `events.jsonl`; the next
    diagnostics bundle includes it; the parser's existing behaviour is unchanged;
    nothing leaves the machine.

### CUJ 2: Microsoft adds a field, or a field is missing on an empty chat

*   **Given**: the same setup.
*   **When**: responses include a new field, or a chat that has no messages
    arrives without `lastMessage` while other items have it.
*   **Then**: the new field is recorded as informational at `debug` level. The
    single item without `lastMessage` is not a difference: `lastMessage` is
    absent in one item, not in N consecutive responses.

### CUJ 3: Microsoft ships a new web client

*   **Given**: the nightly web-client job runs and `CLIENT_VERSION` is
    `49/25113001312`.
*   **When**: the consumer or work web client reports a newer build.
*   **Then**: the job creates or updates one GitHub issue with one line per host
    (old build, new build, first seen). When `CLIENT_VERSION` is updated to match
    both, the next run closes the issue. The job signs in to nothing.

### CUJ 4: A contributor looks up an endpoint

*   **Given**: a contributor wants to know what the chat-list call returns.
*   **When**: they open `api/openapi.json` in an OpenAPI viewer or import it
    into Postman.
*   **Then**: they see the method, server, path, the observed response schema,
    the date this shape was first observed, the fields IronTeams reads, and a
    link to the matching section of `docs/protocol.md`.

### CUJ 5: A pull request changes the registry or a baseline

*   **Given**: a PR adds an endpoint, edits `reads`, or commits a baseline.
*   **When**: CI runs.
*   **Then**: the privacy test fails if any baseline key looks like an id; the
    registry test fails if an id repeats or a `reads` path is not in the
    baseline; the OpenAPI test fails if `api/openapi.json` is out of date and
    uploads the regenerated file as a CI artifact.

## Technical Plan (Architecture)

### Data flow

```text
 IronTeams process (one per account window)
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ caller ─ Endpoint ─▶ Client::json / json_as ─▶ 2xx, parse to Value         │
 │                                                    │                     │
 │                                       drift::observe(endpoint, &value)   │
 │   endpoints.rs registry ─────────────────────────▶ │                     │
 │   baselines embedded at build time ──────────────▶ │                     │
 │                                                    ▼                     │
 │                 shape ─▶ merge ─▶ compare ─▶ N-in-a-row ─▶ tracing warn   │
 │                                                    │                     │
 │                                         event sink │ snapshot            │
 │ ironteams app: drift_store ◀───────────────────────┘                     │
 │   <data_dir>/drift/<account>/events.jsonl, observed/<id>.json             │
 │   diagnostics bundle section "drift.txt" (reads these files)              │
 └──────────────────────────────────────────────────────────────────────────┘
          │
          ▼
 ironteams-cli drift export ─▶ api/baselines/<id>.json (reviewed, committed)
          │
          ▼
 teams-proto test openapi ─▶ api/openapi.json (committed; CI fails if stale)
 teams-proto test baselines ─▶ privacy and registry checks

 Nightly, no sign-in: web-client-watch.yml ─▶ compare with CLIENT_VERSION
                                          ─▶ one GitHub issue (label web-client)
```

### 1. Endpoint registry (`crates/teams-proto/src/endpoints.rs`, new)

*   **Name.** The type is `Endpoint`, because `teams_proto::breakout_rooms::Op`
    already exists.
*   **Declaration.** One macro, `endpoints! { … }`, generates the enum,
    `Endpoint::ALL` and `spec()`, so they cannot fall out of step. Each entry
    gives:
    *   `id`: stable snake-case string, `<area>_<noun>` or `<area>_<verb>_<noun>`
        (`chat_list`, `message_send`). It is used in logs, file names and as the
        OpenAPI `operationId`.
    *   `method`: a local `HttpMethod` enum (`Get`, `Post`, `Put`, `Patch`,
        `Delete`), so specs can be `static`.
    *   `host`: a pattern such as `<region>.ng.msg.teams.microsoft.com`;
        `hosts` lists both the work and the consumer host when one endpoint has
        both.
    *   `path`: a template such as
        `/v1/users/ME/conversations/{conversation}/messages`.
    *   `reads`: the JSON paths the parser reads. Required (non-empty) only for
        endpoints with a baseline (author decision E3); empty otherwise.
    *   `enums`: for fields the app matches on, the values it knows (optional).
    *   `export`: true for the endpoints whose shapes may be committed as
        baselines (the core set, see §5).
    *   `doc`: an optional anchor in `docs/protocol.md` or
        `docs/protocol-calls.md`.
*   **Granularity rule.** One `Endpoint` per method plus path template. A
    next-page or continuation URL reuses the first page's endpoint. A function
    that sends to the work host or the consumer host with the same path is one
    endpoint with two hosts.
*   **Two label-only variants.** `Endpoint::Graph(&'static str)` for Microsoft
    Graph calls (never observed; the label keeps today's error text) and
    `Endpoint::Probe(&'static str)` for `ironteams-cli` probes of endpoints not
    yet declared (never observed). A test fails if `Endpoint::Probe` appears
    outside `crates/ironteams-cli`.
*   **Signatures.** `Client::json(&self, endpoint: Endpoint, method, url, body)`
    and `Client::json_as(&self, endpoint: Endpoint, aud, method, url, body)`. The
    `context: &'static str` parameter is removed; the error context becomes
    `endpoint.label()` (the `id`, or the label of `Graph`/`Probe`). Error text
    therefore changes from, for example, `chat list: …` to `chat_list: …`.
*   **Shared senders.** `PlannedRequest` gains a field `endpoint: Endpoint`, set by
    each builder (`property_write`, `chat_sections`, `translate`,
    `call_settings`, and `ironteams::backend::settings::rows`); `Client::send_planned` passes it on. In-file wrappers that
    forward a label to `json`/`json_as` (`engage_write`, `flow_get`,
    `team_archival`) take an `Endpoint` instead. Graph wrappers
    (`graph::graph_values`, `onedrive::api::graph`) keep their label parameter and
    pass `Endpoint::Graph(label)`, so their callers do not change.
*   **`reads` path syntax.** Segments separated by `.`; `[]` means every item of
    an array; `<key>` means every key of a collapsed map; a key containing `.`,
    `[`, `]`, `<`, `>` or `"` is quoted as `["@odata.nextLink"]`; a path starting
    with `[]` addresses a response whose root is an array.

### 2. Shape model (`crates/teams-proto/src/drift/shape.rs`, new)

*   A shape node holds a **set of kinds**: any of `null`, `bool`, `number`,
    `string`, `array`, `object`. A field that is a string in one response and
    `null` in another has kinds `{string, null}`.
*   An `array` node has an optional item node. An empty array adds no evidence
    about its items.
*   An `object` node maps keys to fields. Each field counts how many times its
    parent object was seen and how many times the field was present. A field is
    `always` when the two counts are equal.
*   **Merging.** Merging two shapes unions the kinds, merges array items and
    object fields recursively, and adds the counts. A baseline is the merge of
    many responses from both accounts (author decision: union across account
    kinds).
*   **Id-like keys.** `logsafe::is_id_like_key(key)` matches MRI prefixes (`8:`,
    `19:`, `28:`, `48:`), GUIDs, emails, and keys longer than 24 characters that
    contain digits. An object whose keys are more than half id-like is collapsed
    entirely to one `<key>` field; otherwise only the id-like keys are merged into
    `<key>`. If the baseline has `<key>` at a position, that position is always
    collapsed, so a map does not switch representation between responses.
*   Values are never kept. For `enums` fields, the value is checked against the
    known list in memory; only "known" or "unknown value" leaves the function.
*   **Baseline file format** (`api/baselines/chat_list.json`, illustrative):

    ```json
    {
      "endpoint": "chat_list",
      "first_observed": "2026-12-10",
      "shape": {
        "kinds": ["object"],
        "fields": {
          "conversations": {
            "always": true,
            "kinds": ["array"],
            "items": {
              "kinds": ["object"],
              "fields": {
                "id": { "always": true, "kinds": ["string"] },
                "lastMessage": { "always": true, "kinds": ["object"], "fields": { … } },
                "properties": { "always": false, "kinds": ["object", "null"] }
              }
            }
          },
          "_metadata": { "always": true, "kinds": ["object"], "fields": { … } }
        }
      }
    }
    ```

    The file holds `always` and kinds, not the raw counts. `first_observed`
    changes only when the shape changes, so re-exporting an unchanged shape
    leaves the file unchanged.

### 3. Observation and classification (`crates/teams-proto/src/drift/`, new)

*   **Hook point.** `Client::json` and `Client::json_as` call
    `drift::observe(endpoint, &value)` after their existing 2xx check and parse.
    `reqlog` is not changed. There is no second parse, so every response is
    observed (no sampling).
*   **Coverage.** Every endpoint read through those two functions. Presence is
    read with `request_as`; `presence.rs` calls `drift::observe` itself after its
    own parse, because presence is in the core set. Any other direct sender that
    joins the core set does the same.
*   **Early returns.** `observe` returns at once for `Endpoint::Graph`,
    `Endpoint::Probe`, when drift is disabled, and for a `Value::Null` (empty
    body).
*   **Classification**, per endpoint with a baseline:
    *   *Breaking*: a path in `reads` that is `always` in the baseline is absent
        while its parent object is present, or its kinds no longer include any of
        the baseline's non-null kinds; or an `enums` field has an unknown value.
    *   *Informational*: every other difference (a new field, a non-`always`
        field missing, a field not in `reads` missing or changed).
    *   An absent parent, an empty array or `null` is no evidence for the fields
        below it.
*   **N in a row.** A breaking difference counts after it appears in N
    consecutive responses of that endpoint (N = 3, Q2). A response without the
    difference resets its counter. Counters live in memory for the process. An
    endpoint loaded fewer than N times per session cannot confirm a difference;
    this is an accepted limitation (see Risks).
*   **Endpoints without a baseline.** Their merged shape is kept for export;
    nothing is classified.
*   **Output from teams-proto.** A counted breaking difference writes one `warn`
    line, once per process per (endpoint, path):
    `drift endpoint=chat_list kind=breaking path=conversations[].lastMessage change=missing`.
    Informational differences write `debug` lines. teams-proto writes no files
    and reads no environment variables (its crate rule).
*   **Interface for the app.**
    *   `drift::set_enabled(bool)`.
    *   `drift::set_sink(Box<dyn Fn(&DriftEvent) + Send + Sync>)`: called for each
        counted difference. `DriftEvent` holds the endpoint id, kind, path and
        change (`Missing`, `KindChanged { from, to }`, `Added`, `UnknownEnumValue`),
        never a value.
    *   `drift::snapshot() -> Vec<(Endpoint, Shape)>`: the merged shapes seen by
        this process.
*   `observe` runs under `catch_unwind`; a panic inside it is logged once and
    turns drift off for the process, so it can never fail the user's request.

### 4. Persistence in the app (`crates/ironteams/src/backend/drift_store.rs`, new)

*   At start-up the app reads `IRONTEAMS_DRIFT` through `compat::var` (`off`
    disables drift) and installs the sink.
*   Files live per account, because the app runs one process per account
    window and they share `<data_dir>`:
    `<data_dir>/drift/<account label>/events.jsonl` and
    `<data_dir>/drift/<account label>/observed/<id>.json`.
*   `events.jsonl`: one JSON object per counted difference
    (`ts`, `endpoint`, `kind`, `path`, `change`, `account_kind`), appended as
    whole lines; when it passes 1 MiB it is renamed to `events.jsonl.1`
    (replacing any older one). Mode 0600 on unix.
*   `observed/<id>.json`: every 10 minutes and at exit, on a blocking thread, the
    app merges `drift::snapshot()` into the existing file. The file keeps raw
    counts, so merges across sessions stay exact.
*   `drift_store::bundle_text(data_dir: &Path) -> String` reads these files from
    disk (event lines and the list of observed endpoints), so it works in the
    separate `--report-problem` process. It is added as `drift.txt` next to
    `mcp.txt` and `speech.txt`.

### 5. Baselines (`api/baselines/<id>.json`, outside `docs/`)

*   They live under `api/` because `ci.yml` skips `docs/**` and `**/*.md`; a
    baseline change must run CI.
*   **How they are made.** `ironteams-cli drift export` reads
    `<data_dir>/drift/*/observed/*.json` from every account, merges them, and
    writes `api/baselines/<id>.json` only for endpoints with `export: true`. It
    keeps `first_observed` when the shape is unchanged. The maintainer reviews the
    diff and commits it. The command reads files only and needs no sign-in.
*   **No seeding from test fixtures.** Several fixtures were built from schemas
    or are marked UNVERIFIED, so they would mark fields as present that Microsoft
    may never send.
*   **Core set for Phase 1** (`export: true`): chat list, conversation messages,
    message send, CSA teams list, people search (Substrate), presence read, MT
    profiles, AMS upload, trouter allocation. Tenant-content endpoints (lists,
    Planner, OneNote, card data) are never exported.
*   **Embedding.** `crates/teams-proto/build.rs` embeds every
    `api/baselines/*.json` (path from `CARGO_MANIFEST_DIR`, escaped for Windows),
    so the running app compares against the baselines of the commit it was built
    from. A missing or empty directory gives an empty table; a malformed file
    fails the build with its name. Baselines are parsed once, on first use.

### 6. Generated reference (`crates/teams-proto/tests/openapi.rs`, new)

*   A test builds the OpenAPI 3.1 document from `Endpoint::ALL` plus the embedded
    baselines and writes it as JSON with sorted keys to
    `target/api-regen/openapi.json`. It fails if the committed
    `api/openapi.json` differs. CI uploads `target/api-regen/` as an artifact
    when the test step fails, so the maintainer can commit the new file without
    building locally. No new crate and no YAML dependency.
*   **Mapping.** One path item per endpoint; `<region>` host parts become server
    variables; `{x}` path segments become path parameters; the baseline becomes
    the response schema (`always` → `required`, kinds → `type` array, `<key>` →
    `additionalProperties`); `x-first-observed`, `x-reads` and a link to the
    protocol notes are added. Endpoints without a baseline get an empty schema
    and `x-observed: false`.
*   `api/README.md` says how to import the file into Postman.

### 7. Web-client watch (`.github/workflows/web-client-watch.yml`, new)

*   Nightly and on manual dispatch. No sign-in; only `GH_TOKEN: ${{ github.token }}`
    with `issues: write`.
*   `scripts/ci/web-client-version.sh` prints one JSON line per host
    (`teams.live.com`, `teams.microsoft.com`): `{"host", "build", "status"}`,
    where `status` is `ok` or `extract_failed`. The build source and comparison
    rule come from the Q3 spike.
*   The workflow runs `gh label create web-client --force`, then finds the open
    issue with that label. If any host is newer than `CLIENT_VERSION`, or any
    extraction failed, it creates or edits the issue: one table row per host with
    old build, new build and first seen (kept in a hidden comment in the issue
    body). If every host matches, it closes the issue.

### 8. Hand-off to Phases 2 to 4

*   Phase 2 attaches to the `drift::set_sink` events and to `drift_store`'s
    files. A report's path comes from the registry's path template, never from a
    real URL. No report carries `ms-cv`, a value, or a host that names a tenant.
*   Phase 3's canary runs the same `Client`, so it is checked by the same code.
*   Phase 4 opens baseline PRs with a GitHub App (a PR opened with `GITHUB_TOKEN`
    does not run CI).

## Alternatives Considered

### Alternative A: OpenAPI generated from the serde types

*   **Pros**: Standard tooling (`schemars`, `utoipa`).
*   **Cons**: `crates/teams-proto/src` has only 2 `derive(Deserialize)`, both in
    `user_settings.rs`; parsing is hand-written over `serde_json::Value`; the
    structs hold values the app normalised, not the wire fields; lenient types
    never show a removed field.
*   **Reason for Rejection**: It needs a rewrite of the protocol crate and still
    does not detect drift (see
    [`docs/egm/brainstorm_findings_api_drift.md`](../egm/brainstorm_findings_api_drift.md), theme 1).

### Alternative B: Hand-written OpenAPI file

*   **Pros**: Full control over wording and examples.
*   **Cons**: A fourth copy next to the prose, the test JSON and the parsers.
*   **Reason for Rejection**: Rejected by author: it would drift.

### Alternative C: Endpoint identity by URL matching in `reqlog`

*   **Pros**: Small diff in one place.
*   **Cons**: Regional hosts and look-alike paths need careful patterns; an
    unregistered endpoint shows only at run time.
*   **Reason for Rejection**: Rejected by author in favour of an enum the compiler
    checks.

### Alternative D: Make the existing `context` strings unique

*   **Pros**: Text-only edits.
*   **Cons**: The compiler does not check strings; a copied name points two
    endpoints at one baseline.
*   **Reason for Rejection**: Rejected by author in favour of the enum.

### Alternative E: Read list discovered automatically in CI

*   **Pros**: Always matches the parsers.
*   **Cons**: Needs comparable parser output and synthetic values that pass the
    parsers' format checks (MRIs, ISO times, GUIDs).
*   **Reason for Rejection**: Rejected by author in favour of a hand-written
    `reads` list, limited to endpoints with a baseline.

### Alternative F: No read list (every missing field is breaking)

*   **Pros**: Nothing to maintain.
*   **Cons**: False alarms for fields the app never reads.
*   **Reason for Rejection**: Rejected by author: false alarms train the reader
    to ignore warnings.

### Alternative G: `Endpoint` on every HTTP request

*   **Pros**: A complete reference of every Microsoft call; one rule everywhere.
*   **Cons**: More than 100 files across 7 crates, label-only escape variants
    for non-API hosts, and a decision per shared sender, before any drift is
    detected.
*   **Reason for Rejection**: Rejected by author after review (decision E1): drift
    needs the endpoint only where JSON is decoded. Other requests can be declared
    later.

### Alternative H: JSON Schema as the stored baseline format

*   **Pros**: One format instead of a custom shape plus a conversion; `required`
    and `type` arrays already express `always` and nullable fields.
*   **Cons**: Raw counts for exact merging do not fit JSON Schema; the local
    observed files would still need a second format.
*   **Reason for Rejection**: The custom format keeps counts locally and is
    converted once, in the OpenAPI test. Revisit if the conversion grows.

### Alternative I: Record at run time, compare offline

*   **Pros**: No embedded baselines, no `build.rs`, no classification code in the
    desktop binary; comparison runs in `ironteams-cli` or CI.
*   **Cons**: No live `warn` line (CUJ 1); the maintainer learns of a change only
    when running a comparison.
*   **Reason for Rejection**: The live warning is the main value of Phase 1.

### Alternative J: Seed baselines from unit-test fixtures

*   **Pros**: Baselines exist on day one.
*   **Cons**: Several fixtures were built from schemas or are UNVERIFIED; they mark
    fields as present that Microsoft may never send, which causes false breaking
    warnings.
*   **Reason for Rejection**: Baselines come only from real captures.

### Alternative K: Postman collection and AsyncAPI file

*   **Pros**: A native Postman file; a trouter description.
*   **Cons**: Postman imports OpenAPI directly; trouter events have no source to
    generate from, so AsyncAPI would be hand-written.
*   **Reason for Rejection**: Rejected by author after review (decision E2).

### Alternatives for later phases

The brainstorm rejected these for Phases 2 to 4; they move to those designs: a
GitHub token inside the app (extractable from the binary), reports only through
the user's `gh` (most users have no GitHub account), sending redacted log lines
(regex redaction misses unknown patterns), the work or personal account for the
canary (company policy, lockout risk), relying on the Microsoft 365 Developer
Program (not available to this account), baseline updates by direct commit
(no review), and opening an issue only after many reports (few users today).

## Risks & Mitigations

| Risk | Impact | Mitigation | Phase |
| --- | --- | --- | --- |
| A tenant-specific or id-like key survives into a committed baseline | Private data in a public repository | `is_id_like_key` at extraction; export limited to `export: true` endpoints; tenant-content endpoints never exported; CI test over every baseline file; maintainer reviews the diff | 1 |
| False breaking warnings (optional fields, A/B tests per user or tenant) | The maintainer stops reading warnings | `always` from many merged responses; absent parent, empty array and `null` are no evidence; N in a row; only `reads` paths can break; weekly false-alarm budget in the success metrics | 1 |
| A forgotten `reads` entry | A real break is reported as informational | Test that every `reads` path exists in the baseline; PR template question; Alternative E as a future option | 1 |
| Rarely loaded endpoints never reach N in one session | Their breaks go unconfirmed | Accepted for Phase 1; revisit persisted counters if the first month shows misses | 1 |
| The web client changes its page layout | The watch reports nothing | `extract_failed` status keeps the issue open with that reason | 1 |
| GitHub disables scheduled workflows after 60 days without repository activity | The watch stops | The repository is active; the issue notes the last run date | 1 |
| JSON-encoded string properties and trouter push change silently | Breaks not detected | Listed as Non-Goals; candidates for a later phase | 1 |
| A bug in `observe` | User requests fail | `catch_unwind`; drift turns off for the process | 1 |

## Non-Functional Requirements

*   **Security & Privacy**: Phase 1 sends nothing off the machine; local files and
    the diagnostics section hold endpoint ids, paths and change kinds, never
    values or `ms-cv`.
*   **Performance**: `observe` walks a `Value` that is already parsed. Its cost is
    not measured yet; a benchmark on a large chat-list sample runs in CI with
    PR 3. File writes happen on a blocking thread every 10 minutes.
*   **Rollout & Rollback**: `IRONTEAMS_DRIFT=off` disables observation. Removing
    the hook does not require removing the registry.
*   **Build**: every check runs in CI; nobody needs a local build to update
    `api/openapi.json` (the CI artifact holds the regenerated file). Each
    baseline commit rebuilds `teams-proto` and the crates above it, which is why
    `first_observed` changes only with the shape.

--------------------------------------------------------------------------------

## Additional Resources

*   [`docs/egm/concepts_brief_api_drift.md`](../egm/concepts_brief_api_drift.md):
    brainstorm brief, including the privacy rules for Phase 2
*   [`docs/egm/brainstorm_findings_api_drift.md`](../egm/brainstorm_findings_api_drift.md)
*   [`docs/egm/consolidated_review_report_api_drift.md`](../egm/consolidated_review_report_api_drift.md)
*   [`docs/protocol.md`](../protocol.md), [`docs/protocol-calls.md`](../protocol-calls.md)
*   [`docs/spikes/personal-auth.md`](../spikes/personal-auth.md) (Gate 0 limits)
*   `microsoftgraph/msgraph-metadata` on GitHub (official Graph OpenAPI)

## Future Improvements

*   **Sentinel-value probing.** Build synthetic responses with a unique value per
    path, run each parser once, and find the sentinels in its `Debug` output.
    That would check `reads` automatically and give real contract tests.
*   **Persisted counters** across sessions, with ratio windows, for rarely loaded
    endpoints.
*   **URL check.** Match each request URL against its endpoint's template to catch
    a wrong `Endpoint` at a call site.
*   **Web client bundle diff.** Check that each registry host and path literal
    still appears in the web client bundle.
*   **`Endpoint` on the remaining request functions** for a complete reference.

--------------------------------------------------------------------------------

## Detailed Implementation Plan (Phase 1)

### Delivery order

Five PRs into `dev`, each green on CI before the next starts:

1.  **PR 1, web-client watch.** Independent of everything else. Starts with the
    Q3 spike.
2.  **PR 2, endpoint registry.** `endpoints.rs`, the new `json`/`json_as`
    signatures, and every caller, in one PR (a mechanical edit of about 50 files; one
    PR avoids editing each call site twice).
3.  **PR 3, drift core in teams-proto.** Shape, merge, compare, observe, the
    hook, `build.rs`, tests.
4.  **PR 4, app persistence and export.** `drift_store`, the diagnostics
    section, `ironteams-cli drift export`, the privacy and registry tests, the
    shared shape printer.
5.  **PR 5, first baselines and OpenAPI.** Baselines exported from real
    captures made with the PR 4 test build, the OpenAPI test and file, protocol
    anchors.

### Target Files to Create/Modify

#### PR 1

##### 1. `docs/spikes/web-client-version.md` (Create)

*   **Type / Scope**: spike record.
*   **Proposed Changes**: which public file of teams.live.com and
    teams.microsoft.com holds the build version, its format, and the comparison
    rule against `CLIENT_VERSION` (`49/25113001312`). Written before the script.

##### 2. `scripts/ci/web-client-version.sh` (Create)

*   **Type / Scope**: shell script.
*   **Proposed Changes**: `curl` the files named in the spike, extract the build
    per host, read `CLIENT_VERSION` from `crates/teams-proto/src/client_info.rs`,
    print one JSON line per host (`host`, `build`, `client_version`,
    `newer: bool`, `status: ok|extract_failed`). Always exits 0; the workflow
    reads the lines.

##### 3. `.github/workflows/web-client-watch.yml` (Create)

*   **Type / Scope**: scheduled workflow.
*   **Proposed Changes**: `schedule` (nightly) and `workflow_dispatch`;
    `permissions: { issues: write, contents: read }`; `GH_TOKEN: ${{ github.token }}`;
    steps: run the script; `gh label create web-client --force`;
    `gh issue list --label web-client --state open --json number,body`; create,
    edit or close the issue as in Technical Plan §7. Issue title: "Teams web
    client is newer than CLIENT_VERSION". First-seen dates are kept in a hidden
    `<!-- first-seen host=YYYY-MM-DD -->` comment and read back on the next run.

#### PR 2

##### 4. `crates/teams-proto/src/endpoints.rs` (Create)

*   **Type / Scope**: registry.
*   **Proposed Changes**: the `endpoints!` macro; `pub enum Endpoint` (derives
    `Clone, Copy, Debug, PartialEq, Eq, Hash`) with one variant per endpoint
    found at the call sites in items 7 and 8, plus `Graph(&'static str)` and
    `Probe(&'static str)`; `pub struct EndpointSpec { id, method: HttpMethod,
    hosts: &'static [&'static str], path, reads, enums, export: bool, doc:
    Option<&'static str> }`; `impl Endpoint { pub fn spec(self) -> Option<&'static
    EndpointSpec>; pub fn label(self) -> &'static str; pub const ALL: &[Endpoint] }`.
    `reads`, `enums` and `export` stay empty or false in PR 2; PR 5 fills them for
    the core set.

##### 5. `crates/teams-proto/src/lib.rs` (Modify)

*   **Proposed Changes**: `pub mod endpoints;`.

##### 6. `crates/teams-proto/src/client.rs` (Modify)

*   **Proposed Changes**: `json(&self, endpoint: Endpoint, method: Method, url:
    &str, body: Option<&Value>) -> Result<Value>` and `json_as(&self, endpoint:
    Endpoint, aud: &Audience, method: Method, url: &str, body: Option<&Value>) ->
    Result<Value>`; the error context is `endpoint.label()`. No other function
    changes.

##### 7. Callers in `teams-proto` (Modify)

*   **Proposed Changes**: replace the label with the endpoint at every
    `json`/`json_as` call. Files (from `rg '\.json(_as)?\(' crates/teams-proto/src`,
    re-run before starting): `actions.rs`, `activity.rs`, `ams.rs`, `card.rs`,
    `card_send.rs`, `channel_files.rs`, `channel_tabs.rs`, `chatsvc.rs`, `csa.rs`,
    `delivery.rs`, `engage.rs` (`engage_write` takes an `Endpoint`), `files.rs`,
    `gifs.rs`, `graph.rs` (`graph_values` and "group mail" pass
    `Endpoint::Graph`), `live_call.rs`, `mentions.rs`, `mt.rs`, `people.rs`,
    `posts.rs`, `recaps.rs`, `receipts.rs`, `scheduled.rs`, `sections.rs`,
    `tags.rs`, `teams.rs` (`team_archival` takes an `Endpoint`), `tenants.rs`,
    `threads.rs`, `translate.rs`, `trouter.rs`, `urlpreview.rs`,
    `user_settings.rs` (`PlannedRequest.endpoint`, `send_planned`),
    `video_clip.rs`, `views.rs`, `voice.rs`, `workflows.rs` (`flow_get` takes an
    `Endpoint`), and the `PlannedRequest` builders `property_write.rs`,
    `chat_sections.rs`, `call_settings.rs`. Unit tests in these files that match
    on the old error text are updated to the new ids.

##### 8. Callers in other crates (Modify)

*   **Proposed Changes**: same edit. Files: `crates/calendar/src/teams_meet.rs`;
    `crates/calling/src/history.rs`, `crates/calling/src/ngc_trouter.rs`,
    `crates/calling/src/voicemail.rs`; `crates/onedrive/src/api.rs` (`graph()`
    passes `Endpoint::Graph(context)`; callers unchanged);
    `crates/ironteams/src/backend/call/live/hub.rs`;
    `crates/ironteams/src/backend/settings/rows.rs` (builds `PlannedRequest`
    values, so it sets `endpoint`);
    `crates/ironteams-cli/src/call.rs`, `find.rs`, `main.rs`, `team.rs` (a
    declared endpoint where one exists, otherwise `Endpoint::Probe`).

##### 9. `crates/ironteams/src/architecture_tests.rs` (Modify)

*   **Proposed Changes**: new test `endpoint_probe_only_in_cli`: scans
    `crates/*/src` (as the existing tests do) and fails if `Endpoint::Probe`
    appears outside `crates/ironteams-cli`.

##### 10. `crates/teams-proto/tests/endpoints.rs` (Create)

*   **Proposed Changes**: ids are unique and snake-case; `reads` and `enums`
    paths parse under the syntax in §1; `doc` anchors exist in
    `docs/protocol.md` or `docs/protocol-calls.md` (they are skipped by CI path
    filters, so a renamed heading would otherwise break links silently).

#### PR 3

##### 11. `crates/teams-proto/src/logsafe.rs` (Modify)

*   **Proposed Changes**: `pub fn is_id_like_key(key: &str) -> bool`, reusing the
    existing segment rules where they match.

##### 12. `crates/teams-proto/src/drift/mod.rs` (Create)

*   **Proposed Changes**: `observe(endpoint: Endpoint, value: &Value)`,
    `set_enabled(bool)`, `set_sink(Box<dyn Fn(&DriftEvent) + Send + Sync>)`,
    `snapshot() -> Vec<(Endpoint, Shape)>`, `DriftEvent`, `Change`, `Kind`;
    state in a `static std::sync::Mutex<HashMap<Endpoint, EndpointState>>` (merged
    shape, N counters, warned paths); `catch_unwind` around the body.

##### 13. `crates/teams-proto/src/drift/shape.rs` (Create)

*   **Proposed Changes**: the node type of §2 (kind set, optional array item,
    object fields with `seen`/`present` counts); `shape_of(value: &Value) ->
    Shape`; `merge(&mut self, other: &Shape)`; key collapsing with the sticky
    rule; serde for the baseline format (without counts) and the local observed
    format (with counts); `to_text()` and `to_value()` printers for the CLI.

##### 14. `crates/teams-proto/src/drift/compare.rs` (Create)

*   **Proposed Changes**: `compare(spec: &EndpointSpec, baseline: &Shape, seen:
    &Shape, value: &Value) -> Vec<Diff>` implementing §3; the `value` is used only
    for `enums`.

##### 15. `crates/teams-proto/src/drift/baselines.rs` (Create)

*   **Proposed Changes**: `include!` of the file generated by `build.rs`;
    `pub fn baseline(endpoint: Endpoint) -> Option<&'static Shape>`, parsed once
    with `OnceLock`.

##### 16. `crates/teams-proto/build.rs` (Create)

*   **Proposed Changes**: reads `CARGO_MANIFEST_DIR/../../api/baselines/*.json`;
    writes `OUT_DIR/baselines.rs` with `pub static BASELINES: &[(&str, &str)] =
    &[("chat_list", include_str!(r"…")), …];` using escaped absolute paths;
    an empty table when the directory is missing or empty; panics naming the file
    when one is not valid JSON; prints `cargo:rerun-if-changed` for the
    directory.

##### 17. `crates/teams-proto/src/client.rs` and `src/presence.rs` (Modify)

*   **Proposed Changes**: `json` and `json_as` call `drift::observe` after a 2xx
    parse; `presence.rs` calls it after parsing the presence read.

##### 18. `crates/teams-proto/src/lib.rs` (Modify)

*   **Proposed Changes**: `pub mod drift;`.

##### 19. `crates/teams-proto/tests/drift.rs` (Create)

*   **Proposed Changes**: tests with expected results:
    *   `null` vs string merges into kinds `{string, null}`, no difference;
    *   an empty array adds no item evidence;
    *   an optional top-level field (present in some responses) is not `always`;
    *   an id-keyed map (MRI, GUID, email keys) collapses to `<key>`; sticky
        collapse with a baseline;
    *   a missing `always` `reads` field with its parent present counts after
        exactly N responses and resets on a good response;
    *   the same field missing because its parent is absent is not counted;
    *   a missing field not in `reads` is informational;
    *   `Graph`, `Probe`, disabled drift and `Value::Null` are ignored;
    *   the warning is written once per (endpoint, path);
    *   a panic inside `observe` disables drift and does not propagate.
*   A benchmark-style test logs the time of `observe` on a large synthetic
    chat-list value (no assertion; the number goes in the PR description).

##### 20. `crates/teams-proto/EGM.md` and `api/README.md` (Modify, Create)

*   **Proposed Changes**: document `endpoints`, `drift`, `build.rs`, and that
    teams-proto still writes no files; `api/README.md` explains baselines, export,
    the OpenAPI test and the Postman import.

#### PR 4

##### 21. `crates/ironteams/src/backend/drift_store.rs` (Create) and `crates/ironteams/src/backend/mod.rs` (Modify)

*   **Proposed Changes**: §4: read `IRONTEAMS_DRIFT`, `set_enabled`, install the
    sink, per-account directory from `session::window_account()`, `events.jsonl`
    appends and rotation, 10-minute and exit snapshot merges on a blocking thread,
    `bundle_text(data_dir: &Path) -> String`.

##### 22. `crates/ironteams/src/main.rs` and `crates/ironteams/src/ui/settings/hooks.rs` (Modify)

*   **Proposed Changes**: start `drift_store` after sign-in; add
    `("drift.txt", drift_store::bundle_text(&paths.data_dir))` to the sections
    passed to `diag::report_from_args_with` at both call sites
    (`main.rs` `report_problem`, `hooks.rs`).

##### 23. `crates/diag/src/bundle.rs` and `crates/diag/EGM.md` (Modify)

*   **Proposed Changes**: the README text that lists sections names `drift.txt`;
    the section-name tests include it; the `system.txt` list of `IRONTEAMS_*`
    variables includes `IRONTEAMS_DRIFT`; EGM.md interface line updated.

##### 24. `crates/ironteams-cli/src/drift.rs` (Create) and `crates/ironteams-cli/src/main.rs` (Modify)

*   **Proposed Changes**: `ironteams-cli drift export [--to api/baselines]`
    (§5): merges observed files from every account directory, writes only
    `export: true` endpoints, keeps `first_observed` when unchanged, prints added,
    changed and unchanged files. `mod drift;` and dispatch in the offline block
    of `main.rs` (no sign-in).

##### 25. `crates/ironteams-cli/src/drive.rs`, `find.rs`, `search.rs`, `settings.rs`, `store.rs`, `team.rs` (Modify)

*   **Proposed Changes**: replace their private shape functions with
    `teams_proto::drift::shape` printers, keeping each file's output format
    (`drive.rs` keeps returning a `Value`; the others print text). The
    `drive.rs` test `shape_keeps_structure_and_enums_but_no_data` stays and runs
    against the new printer.

##### 26. `crates/teams-proto/tests/baselines.rs` (Create)

*   **Proposed Changes**: for every file in `api/baselines/`: it names a known
    endpoint with `export: true`; no key is id-like and every key is `<key>` or
    matches `^[A-Za-z_@$][A-Za-z0-9_@$.:-]{0,63}$`; the endpoint's `reads` is
    non-empty and every `reads` path exists in the baseline. Runs on every change
    because `api/**` is not in `paths-ignore`.

##### 27. `.github/pull_request_template.md` (Create)

*   **Proposed Changes**: one checklist line: "If you changed a parser for an
    endpoint with a baseline, did you update its `reads` in
    `crates/teams-proto/src/endpoints.rs`?"

##### 28. `crates/ironteams/EGM.md`, `crates/ironteams-cli/EGM.md` (Modify)

*   **Proposed Changes**: document `drift_store` and the `drift export` command.

#### PR 5

##### 29. `api/baselines/*.json` (Create)

*   **Proposed Changes**: the core set of §5, exported with
    `ironteams-cli drift export` after the manual run described in the
    Verification Plan.

##### 30. `crates/teams-proto/src/endpoints.rs` (Modify)

*   **Proposed Changes**: `reads`, `enums`, `export: true` and `doc` for the core
    set.

##### 31. `crates/teams-proto/tests/openapi.rs` (Create) and `api/openapi.json` (Create)

*   **Proposed Changes**: §6; the committed file is the test's output.

##### 32. `.github/workflows/ci.yml` (Modify)

*   **Proposed Changes**: in job `check`, after the step "Run the tests", a step
    `actions/upload-artifact` with `if: failure()` and path `target/api-regen/`.
    The OpenAPI test runs inside the existing `cargo nextest run --workspace
    --profile ci` step and its memory fence; no new test step.

##### 33. `docs/protocol.md`, `docs/protocol-calls.md` (Modify)

*   **Proposed Changes**: a line at the top of `docs/protocol.md` pointing to
    `api/openapi.json`; explicit anchors for the sections the core set links to.

### Verification Plan

*   **CI per PR** (the maintainer's machine cannot build): `ci.yml` jobs `clippy`
    (four clippy steps), `check` (`cargo nextest run --workspace --profile ci` and
    `cargo test --workspace --doc`), `cargo fmt --all --check`, `cargo machete`
    and the layer scripts.
*   **PR 1**: dispatch `web-client-watch.yml` once; it creates the `web-client`
    label and issue (or closes it if versions match); dispatch again and check
    that it edits the same issue instead of opening a second.
*   **PR 2**: the workspace compiles; `tests/endpoints.rs` and
    `endpoint_probe_only_in_cli` pass; updated error-text tests pass.
*   **PR 3**: `tests/drift.rs` passes; the `observe` timing is recorded in the PR.
*   **PR 4**: `tests/baselines.rs` passes with an empty `api/baselines/`; diag
    tests pass with `drift.txt`.
*   **Manual, between PR 4 and PR 5**: download the PR 4 `test-build.yml`
    artifacts (`ironteams` and `ironteams-cli`); sign in with the work account and
    the personal account, one window each; use both for 24 hours, opening chats,
    sending a message, searching people and viewing presence so every core
    endpoint is loaded; check that `<data_dir>/drift/<account>/observed/` has a
    file per core endpoint; triage every breaking line in `events.jsonl` as an
    endpoint fix or a real Microsoft change; run `ironteams-cli drift export`
    and open PR 5 with the result.
*   **PR 5**: `tests/baselines.rs` and `tests/openapi.rs` pass; open
    `api/openapi.json` in an OpenAPI viewer and import it into Postman.
*   **First month**: the maintainer records each breaking warning in a GitHub
    issue with label `api-drift-triage` as "real change" or "false alarm";
    success is at most one false alarm per week.

--------------------------------------------------------------------------------

*Drafted with EGM*
