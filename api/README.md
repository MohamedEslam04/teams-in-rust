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

### Making or updating a baseline

1. Use a test build for a while with each account kind, loading the endpoints you care about.
   The app keeps the merged shapes it saw in `<data_dir>/drift/<account>/observed/`.
2. Run `ironteams-cli drift export` (it reads those files only and needs no sign-in). It writes
   `api/baselines/<id>.json` for the `export: true` endpoints and prints which files were added,
   changed or left unchanged.
3. Review the diff (no key may look like an id or a name) and commit it. CI checks every file:
   it must name a known `export: true` endpoint, no key may be id-like, and every `reads` path of
   the endpoint must exist in it.

## OpenAPI reference: `api/openapi.json`

A test in `crates/teams-proto/tests/openapi.rs` builds an OpenAPI 3.1 document from the endpoint
registry plus the baselines: one path per endpoint, `<region>` host parts as server variables,
`{x}` path segments as parameters, the baseline as the response schema (`always` becomes
`required`), and `x-first-observed`, `x-reads` and a link to `docs/protocol.md`. Endpoints
without a baseline get an empty schema and `x-observed: false`. Microsoft Graph is not
described again; see Microsoft's own description in `microsoftgraph/msgraph-metadata`.

Also in the file: `x-enums` (the values the app knows for a field it matches on), `tags` (the
area of the endpoint, the first word of its id) and, for an endpoint with a `doc` anchor, an
`externalDocs` link to that section of the protocol notes. A host such as
`<region>.ng.msg.teams.microsoft.com` is an operation `servers` entry with the variable `region`;
a `{region}` or `{geo}` in a path is a path parameter, because a server variable cannot fill a
path. Until a baseline is committed for an endpoint (they need a manual run with a work and a
personal account), its operation has `x-observed: false` and an empty response schema.

The test writes the document to `target/api-regen/openapi.json` and fails when the committed
`api/openapi.json` differs. Nobody needs a local build to update it: when the test fails in CI,
download the `target/api-regen/` artifact of the run and commit its `openapi.json`.

### Opening it in Postman

Postman imports OpenAPI 3.x directly: **Import**, choose `api/openapi.json` (or paste its raw
GitHub URL), and keep "Generate collection from imported APIs" on. Each endpoint becomes a
request; fill in the server variables (`region`) and the path parameters, and add your own
`Authorization` header, which the file does not hold.
