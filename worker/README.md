# ironteams-drift: the API drift report Worker

A Cloudflare Worker that takes problem reports from installed IronTeams apps (opt-in, off by
default) and opens or updates one GitHub issue, labelled `api-drift`, per
(endpoint, change, path). Design: [`docs/designs/api-drift-phases-2-4.md`](../docs/designs/api-drift-phases-2-4.md) §3.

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
| `src/index.ts` | The route, the answer table, the rate limits |
| `src/validate.ts` | Checks 1 to 5 (size, content type, parse, field set, exact values, PII, kill switch) |
| `src/patterns.ts` | The four PII patterns |
| `src/registry.ts` | The reportable endpoints from `api/openapi.json` |
| `src/issues.ts` | The `Issues` Durable Object |
| `src/body.ts` | Issue title, body and the `<!-- drift-key: … gen: … -->` marker |
| `src/github.ts` | App JWT, installation token, issues and label calls |
| `test/` | Vitest in the Workers runtime; the contract fixtures come from `api/reports/fixtures/` |

## Develop

```sh
cd worker
npm ci
npx tsc --noEmit
npx vitest run
```

CI (`.github/workflows/worker.yml`) runs the same on every change to `worker/**`,
`api/openapi.json`, `api/reports/**` or `scripts/**`, shellchecks the drift scripts, and on a
push to `dev` deploys with `npx wrangler deploy`.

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

```sh
curl -i -X POST https://ironteams-drift.mohamedeslam0419.workers.dev/v1/report \
  -H 'content-type: application/json' --data @../api/reports/fixtures/valid/missing.json
```

`202` and one new `api-drift` issue. The same again: counted, no new issue. An invalid fixture
gives `400`. Close the test issues afterwards.
