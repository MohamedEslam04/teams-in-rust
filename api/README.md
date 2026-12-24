# API reference and baselines

IronTeams talks to internal, undocumented Microsoft Teams endpoints. This folder holds what
the app knows about their answers, taken from real responses instead of written by hand. The
design is [`docs/designs/api-drift.md`](../docs/designs/api-drift.md).

It lives outside `docs/` on purpose: CI skips `docs/**` and `**/*.md`, but a change to a
baseline must rebuild and test the app.

## Baselines: `api/baselines/<endpoint id>.json`

A baseline is the shape of one endpoint's answers: the tree of field names and value kinds
(`null`, `bool`, `number`, `string`, `array`, `object`), merged over many real responses from
both a work and a personal account. It never holds a value. Object keys that are ids (MRIs
such as `8:orgid:…` or `19:…@thread.v2`, GUIDs, email addresses) are merged into one field
named `<key>`.

```json
{
  "endpoint": "conversation_list",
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
            "properties": { "always": false, "kinds": ["null", "object"] }
          }
        }
      }
    }
  }
}
```

- `always`: the field was present every time its parent object was.
- `first_observed`: changes only when the shape changes, so exporting an unchanged shape leaves
  the file as it is.
- Only endpoints marked `export: true` in `crates/teams-proto/src/endpoints.rs` get a baseline;
  tenant content (lists, Planner, OneNote, card data) never does.

`crates/teams-proto/build.rs` embeds every file here into the build. The running app compares
each answer with the baseline of the commit it was built from and writes a `warn` line when a
field that the app reads (the endpoint's `reads` list) and that the baseline marks `always` is
missing, or changed kind, in 3 answers in a row:

```text
drift endpoint=conversation_list kind=breaking path=conversations[].lastMessage change=missing
```

Any other difference (a new field, an optional field missing) is logged at `debug` level. A file
here that is not valid JSON fails the build with its name; an empty or missing folder is fine.

### Refreshing baselines

1. Use a test build for a while with each account kind, loading the endpoints you care about.
   The app keeps the merged shapes it saw in `<data_dir>/drift/<account>/observed/`.
2. Build `ironteams-cli` from a commit that is not older than `origin/dev` (CI's test build has
   one), then run `scripts/drift-pr.sh` from your checkout. It needs `git`, `gh` and
   `ironteams-cli` (set `IRONTEAMS_CLI`, or put it on `PATH`). It:
   - warns when `ironteams-cli --version` shows a commit that is older than `origin/dev` (for the
     files that decide the output), or none, and asks before it goes on;
   - makes a worktree of `origin/dev` in a temporary folder and runs
     `ironteams-cli drift export --to <worktree>/api/baselines` there. That writes
     `api/baselines/<id>.json` for the `export: true` endpoints and `api/openapi.json`, built from
     the baseline files it just wrote;
   - stops when nothing changed; otherwise commits to `feat/baselines-<date>-<time>`, pushes and
     opens a PR into `dev` with `gh`.
3. Review the PR (no key may look like an id or a name) and merge it. CI checks every file: it
   must name a known `export: true` endpoint, no key may be id-like, every `reads` path of the
   endpoint must exist in it, and `api/openapi.json` must be the file the generator writes.

To look at the result without a PR, run `ironteams-cli drift export` yourself (it reads files
only and needs no sign-in): it prints which baseline files were added, changed or left unchanged,
and the path of the `openapi.json` it wrote next to the baselines folder.

### Fallback: CI artifact

If the CLI is stale or not at hand, the OpenAPI test fails in CI (`check` job). CI then uploads
`target/api-regen/` as the artifact `api-regen`, kept for 14 days. Download it with
`gh run download <run> -n api-regen -D <folder>`, copy only `openapi.json` to `api/openapi.json`,
then commit and push. Do not copy anything else from the artifact (it can also hold test
fixtures that are committed by hand elsewhere).

## OpenAPI reference: `api/openapi.json`

`teams_proto::openapi::document` (`crates/teams-proto/src/openapi.rs`) builds an OpenAPI 3.1
document from the endpoint registry plus the baselines. `ironteams-cli drift export` calls it with
the baseline files it wrote, and `crates/teams-proto/tests/openapi.rs` calls it with the embedded
ones. The document has: one path per endpoint, `<region>` host parts as server variables,
`{x}` path segments as parameters, the baseline as the response schema (`always` becomes
`required`), and `x-first-observed`, `x-reads` and a link to `docs/protocol.md`. Endpoints
without a baseline get an empty schema and `x-observed: false`. Microsoft Graph is not
described again; see Microsoft's own description in `microsoftgraph/msgraph-metadata`.

Also in the file: `x-parser` (the source files that parse the answer, paths from the repository
root, only for an endpoint that lists them; the registry's `parser` field), `x-enums` (the values the app knows for a field it matches on), `tags` (the
area of the endpoint, the first word of its id) and, for an endpoint with a `doc` anchor, an
`externalDocs` link to that section of the protocol notes. A host such as
`<region>.ng.msg.teams.microsoft.com` is an operation `servers` entry with the variable `region`;
a `{region}` or `{geo}` in a path is a path parameter, because a server variable cannot fill a
path. Until a baseline is committed for an endpoint (they need a manual run with a work and a
personal account), its operation has `x-observed: false` and an empty response schema.

The test writes the document to `target/api-regen/openapi.json` and fails when the committed
`api/openapi.json` differs. `scripts/drift-pr.sh` commits the file together with the baselines; for
any other change that moves it (a new endpoint, `reads` or `parser`), see "Fallback: CI artifact".

### Opening it in Postman

Postman imports OpenAPI 3.x directly: **Import**, choose `api/openapi.json` (or paste its raw
GitHub URL), and keep "Generate collection from imported APIs" on. Each endpoint becomes a
request; fill in the server variables (`region`) and the path parameters, and add your own
`Authorization` header, which the file does not hold.

## Crash report contract: `api/crash/`

The contract of crash reports (`docs/designs/crash-reports.md`, "Wire contract"), shared by the
app and the Worker (`worker/`, route `POST /v1/crash`):

- `codes.json`: `{"v": 1, "commands": [...]}`. The names a report's `trail` may hold: the
  top-level `Cmd` variants that `backend/trail.rs` logs at INFO (feature-gated ones included),
  sorted, two-space indent, final newline.
- `fixtures/valid/{panic,panic_dependency,panic_crate,freeze}.json` and `fixtures/invalid/<rule>.json`, one
  file per rule the Worker refuses with (`extra_field`, `missing_field`, `bad_type`, `bad_v`,
  `bad_install`, `bad_version`, `bad_enum`, `field_of_other_kind`, `bad_site`, `bad_line`,
  `bad_trail`). The Worker's tests load them and expect each invalid one to be refused with the
  rule it is named after. Keys sorted, two-space indent, as in `api/reports/fixtures/`.

The panic `site` list is not here: `scripts/crash-sites.sh` writes it at deploy and test time from
the git history (`worker/src/generated/sites.json`, not committed).

The first versions were written by hand. The app's contract test (a later PR) regenerates all of
these from the Rust types and fails when the committed files differ, like the drift fixtures.
