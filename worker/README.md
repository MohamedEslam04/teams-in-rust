# ironteams-drift: the report Worker (API drift and crash reports)

A Cloudflare Worker that takes problem reports from installed IronTeams apps (opt-in, off by
default) and opens or updates one GitHub issue, labelled `api-drift`, per
(endpoint, change, path). Design: [`docs/designs/api-drift-phases-2-4.md`](../docs/designs/api-drift-phases-2-4.md) §3.

It also takes crash reports on a second route (see "Crash reports" below), kept apart from drift:
its own Durable Object instance, kill switch, budget and rate-limit keys.

*   `POST /v1/report`, a JSON body of at most 4 KiB. Everything else answers `404`.
*   `202` accepted (also when the daily cap holds the issue), `400` invalid, `403 {"stop": true}`
    kill switch, `429` rate limited, `503` the Issues object or GitHub failed.
*   Every field is checked exactly against its closed set, built at build time from
    `api/openapi.json` (only operations with `x-observed: true`), then scanned for an email, a JWT,
    a GUID or a phone number.
*   One global SQLite-backed Durable Object (`Issues`) keeps the key to issue map, the counts, the
    daily budget (`NEW_ISSUES_PER_DAY`) and the 10-minute edit schedule.
*   The Worker logs only the key and the answer code. Workers Logs (`[observability]`) is off.
    The IP is never stored: it only keys the short-lived `RL_IP` counter.

## Layout

| File | What it does |
| --- | --- |
| `src/index.ts` | The two routes, the answer table, the rate limits |
| `src/validate.ts` | Checks 1 to 5 (size, content type, parse, field set, exact values, PII, kill switch) |
| `src/patterns.ts` | The four PII patterns |
| `src/registry.ts` | The reportable endpoints from `api/openapi.json` |
| `src/issues.ts` | The `Issues` Durable Object, with a `Flavour` for drift and one for crashes |
| `src/crash/validate.ts` | The checks of `POST /v1/crash`: the wire contract, the closed lists, the kill switch |
| `src/crash/body.ts` | Crash key, title, labels, marker and body; the `facets` of a key; the `fixed-in-X` rules |
| `src/generated/sites.json` | Not committed: the panic site list, written by `scripts/crash-sites.sh` |
| `src/body.ts` | Issue title, body and the `<!-- drift-key: … gen: … -->` marker |
| `src/github.ts` | App JWT, installation token, issues and label calls |
| `test/` | Vitest in the Workers runtime; the contract fixtures come from `api/reports/fixtures/` and `api/crash/fixtures/` |

## Develop

```sh
cd worker
npm ci
../scripts/crash-sites.sh   # or `npm run sites`; `npm test` and `npm run typecheck` do it first
npx tsc --noEmit
npx vitest run
```

CI (`.github/workflows/worker.yml`) runs the same on every change to `worker/**`,
`api/openapi.json`, `api/reports/**`, `api/crash/**`, `crates/*/src/**` or `scripts/**`,
shellchecks the scripts, and on a push to `dev` deploys with `npx wrangler deploy`. The checkout
has the full history, because `scripts/crash-sites.sh` reads it (below).

## Crash reports (`POST /v1/crash`)

Design: [`docs/designs/crash-reports.md`](../docs/designs/crash-reports.md), "Wire contract" and
"The Worker". A report has only typed fields (kind `panic` or `freeze`, the file and line of a
panic, the side and duration bucket of a freeze, the names of the last commands, version, OS,
architecture, account kind, the monthly install id). The Worker refuses anything outside the
contract. The fixtures of the contract are in `api/crash/fixtures/`, one invalid file per rule
(see `api/README.md`).

*   A body of at most 4 KiB, `application/json`. `/v1/report` does not change.
*   `202 {"accepted": true}` counted; `400 {"error": "invalid", "rule": ...}`; `403 {"stop": true}`
    when `ACCEPT_CRASHES` is not `true` or `app_version` is below `MIN_CRASH_VERSION`;
    `429 {"error": "rate_limited"}` with `retry-after: 60`; `503 {"error": "unavailable"}`.
*   The same `Issues` class as drift, as a second instance (`idFromName("crash")`): own storage,
    own daily budget, no new class and no migration. Rate limits use the existing `RL_INSTALL` and
    `RL_IP` bindings with the keys `crash:<install>` and `crash:<ip>`, so a crash storm does not
    use up the counters of drift reports.
*   One issue per key: `crash:panic:<file>` (title `crash: panic in <file>`) or
    `crash:freeze:<ui|runtime>`. Labels `crash` and `crash:panic` or `crash:freeze`, created on
    first use. Repeats update the counts in the body at most every 10 minutes. A panic that did
    not end the run (`fatal: false`) only counts; it never opens an issue by itself.
*   A panic `site` must be in the site list, `dep:<crate>-<version>/<file>` for a listed
    package, `std:library/{core,alloc,std}/src/<file>`, or `<dependency>`. The list is not committed:
    `scripts/crash-sites.sh` writes `src/generated/sites.json` from every
    `crates/<crate>/src/**/*.rs` and `third_party/**.rs` path in the git history, plus every package of
    every `Cargo.lock` (it only grows), so CI and `deploy` need
    the full history, and a Worker deployed from `dev` knows every file of the next release.
*   The trail holds names from `api/crash/codes.json` (the commands the app logs at INFO). The
    app's contract test (PR 2) keeps that file in step with the Rust code.

### Marking a fix, closing

*   Add the label `fixed-in-<version>` (for example `fixed-in-0.3.2`) and close the issue. Reports
    below that version only update the counts; a report from that version or later opens a new
    issue linked to the closed one as a regression. The highest valid label counts.
*   Close it as not planned (or a duplicate): every later report only counts.
*   Closed as completed without a label: the next fatal report opens a regression issue.
*   The Worker learns the labels and the reason from the answer of its own next body edit (at most
    every 10 minutes while reports arrive), not from a separate request.

### Kill switches and limits

| Variable | Default | Effect |
| --- | --- | --- |
| `ACCEPT_CRASHES` | `"true"` | Anything else answers `403 {"stop": true}`: installs keep their pending files and stop crash sending for the run. Drift is not affected |
| `MIN_CRASH_VERSION` | `"0.0.0-0"` | Apps below it get `403 {"stop": true}` |
| `NEW_CRASH_ISSUES_PER_DAY` | `"10"` | New crash issues per UTC day, regressions included |

### Staging

`[env.staging]` in `wrangler.toml` is a separate Worker (`ironteams-drift-staging`) with its own
Durable Object, rate limits and `REPO` (a test repository, `MohamedEslam04/ironteams-crash-test`,
with the GitHub App installed on it). Nothing is inherited, so set its secrets too:

```sh
npx wrangler secret put GITHUB_APP_ID --env staging       # and the other two
npx wrangler deploy --env staging
```

Point a test build at it with `IRONTEAMS_REPORTS_URL=https://ironteams-drift-staging.<account>.workers.dev/v1/report`.

### Release day

`npx wrangler tail` (or the dashboard) shows one line per request: the key and the answer code.
Set `ACCEPT_CRASHES` to anything but `true` if more than 10 crash issues open in one day, if an
issue body shows a value that should not be there, or if a drift report is answered `429` or
`503`.

## Set up (once)

### 1. The GitHub App

1.  GitHub > Settings > Developer settings > GitHub Apps > New GitHub App.
2.  Repository permissions: **Issues: Read and write**. Nothing else. Untick **Webhook > Active**.
3.  Create it, note the **App ID**, and generate a private key (a `.pem` file).
4.  Install the App on `MohamedEslam04/teams-in-rust` only. The installation id is the number at
    the end of the installation's settings URL.

### 2. Convert the key to PKCS#8

GitHub hands out a PKCS#1 key (`BEGIN RSA PRIVATE KEY`). WebCrypto needs PKCS#8
(`BEGIN PRIVATE KEY`):

```sh
openssl pkcs8 -topk8 -inform PEM -outform PEM -nocrypt -in app.private-key.pem -out app.pkcs8.pem
```

Keep the original `.pem` offline for rotation. Do not commit either file.

### 3. Worker secrets

```sh
cd worker
npx wrangler secret put GITHUB_APP_ID
npx wrangler secret put GITHUB_INSTALLATION_ID
npx wrangler secret put GITHUB_APP_PRIVATE_KEY < app.pkcs8.pem
```

The secrets live only in the Worker, never in `wrangler.toml`.

### 4. Repository secrets (for the deploy job)

*   `CLOUDFLARE_API_TOKEN`: an API token scoped to **Workers Scripts: Edit** on the account.
*   `CLOUDFLARE_ACCOUNT_ID`: the account id.

## Kill switch and limits (`[vars]` in `wrangler.toml`)

| Variable | Default | Effect |
| --- | --- | --- |
| `ACCEPT_REPORTS` | `"true"` | Anything else answers `403 {"stop": true}`: every app stops sending for the rest of its process |
| `MIN_APP_VERSION` | `"0.0.0-0"` | Apps below it (semver order, pre-releases lower) get `403 {"stop": true}`. `0.0.0-0` is the lowest version, so nothing is stopped |
| `NEW_ISSUES_PER_DAY` | `"10"` | New issues per UTC day, regressions included. Past it, reports are counted and answered `202`; the issue opens after the date changes |
| `REPO` | `"MohamedEslam04/teams-in-rust"` | Where the issues go |

Change a variable in `wrangler.toml` and push to `dev` (the deploy job redeploys), or for an
emergency stop edit it in the Cloudflare dashboard (Workers > ironteams-drift > Settings >
Variables), which takes effect at once. The next deploy from `dev` sets the file's values again.

The rate limits are the `RL_INSTALL` (10 a minute per install id) and `RL_IP` (30 a minute per IP)
bindings. If the account has no rate-limit bindings, remove the two `[[ratelimits]]` blocks: the
Worker then skips those checks.

## Rotate the App key

1.  In the App's settings, generate a new private key.
2.  Convert it (step 2) and `npx wrangler secret put GITHUB_APP_PRIVATE_KEY < app.pkcs8.pem`.
3.  Redeploy (`npx wrangler deploy`, or re-run the deploy job).
4.  Delete the old key in the App's settings. The cached installation token expires within an
    hour on its own.

If the Cloudflare token leaks, roll it in the Cloudflare dashboard and update the repository
secret.

## Check it live

For crash reports, post a valid fixture to `/v1/crash` the same way (staging first):
`--data @../api/crash/fixtures/valid/panic.json` opens `crash: panic in ...outbox.rs`.

```sh
curl -i -X POST https://ironteams-drift.mohamedeslam0419.workers.dev/v1/report \
  -H 'content-type: application/json' --data @../api/reports/fixtures/valid/missing.json
```

`202` and one new `api-drift` issue. The same again: counted, no new issue. An invalid fixture
gives `400`. Close the test issues afterwards.
