# ironteams-cli

## Overview
Command-line client for IronTeams, used for protocol testing and live checks against the Teams / Microsoft Graph backends (`Cargo.toml`: "Command-line client for IronTeams (protocol testing)", `publish = false`). It is a single binary crate: `src/main.rs` (`#[tokio::main] async fn main`) dispatches on the first CLI argument to inline commands or to one module per command family. Arguments are parsed by hand (no clap). Most commands call `connect(&paths)`, which loads the config, resumes the stored session and persists the refreshed one.

The CLI has no MCP server. It moved to the [`mcp`](../mcp/EGM.md) crate and runs as `ironteams --mcp-serve`; the `ironteams-cli mcp` command (with `allow`, `deny`, `status` and `setup`) no longer exists and fails like any unknown command.

## Interface
Top-level commands handled in `[src/main.rs:main]`:
- Session and diagnostics: `login`, `logout`, `diag [--log F] [--out P]`, `audiences`, `tail` (live trouter event stream).
- Chat reads: `chats [n]`, `teams`, `activity [n]`, `read <conv> [n]`, `raw <conv> [n]`, `csa-raw <conv>`, `img <ams url>`, `ams-meta <host> <object id>...`, `gifs [query]`, `saved`, `pins <chat>`, `people <query>`, `card [mri]`, `horizons <conv>`.
- Chat writes: `send`, `schedule <conv> <minutes> <text> | list | cancel <id>`, `reply`, `edit`, `forward`, `delete`, `react`, `unreact`, `post <channel> <subject> <text>`, `send-image`, `send-file`, and the state actions `save|unsave|pin|unpin|unread|clear-unread|mute|unmute|hide|unhide`.
- Presence: `presence [mri...] | set <availability> | reset | note [text] | idle | remove-endpoint | endpoint <availability> [activity]`.
- Calendar: `calendar [days]` (counts only) and `[src/main.rs:calendar_check]` checks (`calendars`, `rooms`, `mailbox`, `categories`, `schedule`, `timezones`, `proposals`, `permissions [--dry-run ...]`, `probe-graph`, `probe-outlook`, `worklocation`, `detail`, `ics`, `write-check`, `calendar-check`, `tester`).
- Delegated command families (each module exposes a `run`, some also `offline`/`is_offline`):
  - `[src/accounts.rs]` `accounts [tenants|use|add|remove|org]`.
  - `[src/drift.rs]` `drift export [--to <dir>]` (default `api/baselines`; offline, no sign-in): merges `<data_dir>/drift/*/observed/*.json` of every account (the files the app's `drift_store` saves), keeps the endpoints whose registry entry has `export: true`, and writes `<dir>/<id>.json` in the baseline format (`always` and kinds, no counts). A file whose shape is unchanged is not rewritten, so its `first_observed` stays; a changed or new one gets today's date. Prints one `added|changed|unchanged` line per file and a count line; files that are not observed shapes and endpoints without `export: true` are listed as `skipped`. Then it reads every `*.json` baseline in `<dir>` back (a file that is not a baseline, or whose name is not its endpoint id, is an error) and writes `<dir>/../openapi.json` (`api/openapi.json` by default) with `teams_proto::openapi::render`, so the reference comes from the baselines just written and not from the ones embedded in the binary; the last line printed is `openapi   <path>`. Only the observed files are merged, not the existing baseline: review the diff before committing. `scripts/drift-pr.sh` runs the command in a worktree of `origin/dev` and opens the PR.
  - `[src/team.rs]` `team ...`: teams, channels, tags, members, join codes, communities, `sandbox`, `probe`, `raw`.
  - `[src/drive.rs]` `drive ...`: `ls`, `search`, `recent`, `new`, `mkdir`, `rm`, `bin`, `shape`, `selftest`, `purge`, and others.
  - `[src/store.rs]` `store ...`: app bar, Store, bots, messaging-extension queries.
  - `[src/call.rs]` `call <probe|meetings|history|join|listen|dial>`.
  - `[src/settings.rs]` `settings` (including offline `settings quiet`).
  - `[src/search.rs]` `search <query> [--kind ...] [--page N]`.
  - `[src/find.rs]` `find ...`.
  - `[src/web.rs]` `web <url>`.
  - `[src/devices.rs]` `devices`.
  - `[src/chatx.rs]` `translate` and `preview`.
  - `[src/appcard.rs]` `appcard`, `[src/delivery.rs]` `deliver`, `[src/images.rs]` `images`, `[src/preview_file.rs]` `preview-file`.
  - `[src/apps.rs]` `tasks`, `flows`, `onenote`, `lists`.
  - `[src/appearance.rs]` `appearance [show|watch]`, `[src/tray.rs]` `tray-demo`, `[src/tester.rs]` `calendar tester ...`.
  - `[src/spike.rs]` `spike personal-login [--client office|azcli] [--out FILE]`: the Gate 0 personal-account spike (device code on `/consumers`, `authz/consumer`, five consumer conversations); no session, keyring or config access (docs/spikes/personal-auth.md).
- `--version` (first argument, handled before tracing and `Paths`): prints `ironteams-cli <CARGO_PKG_VERSION> (<sha>)`; `<sha>` is `IRONTEAMS_GIT_SHA` embedded by `build.rs` (the env var when set, else `git rev-parse --short=8 HEAD`, else `unknown`). `scripts/drift-pr.sh` reads it to warn about a CLI older than `origin/dev`.
- Environment: `IRONTEAMS_LOG` (tracing filter directive, read via `compat::var`), `IRONTEAMS_SANDBOX_FILE` (sandbox ids file used by `team` and `find`), `IRONTEAMS_SHOW` (extra JSON keys whose string values `team`/`store` shape printing may show).
- Unknown or missing commands print a usage text to stdout and exit successfully; that fallback usage is a subset of the real command list.

## Invariants
- `[src/main.rs:connect]` fails with "not signed in: run `ironteams-cli login`" when no stored session exists, and always persists the refreshed session right after `Client::resume`.
- `[src/main.rs:main]` for most delegated commands the result is captured first, `session::persist` runs, then the result is returned; a persist error takes precedence. `team` treats a persist failure as a warning only. The non-numeric `calendar` checks and `audiences` skip persist if an earlier step failed.
- `[src/main.rs:main]` `settings` and `preview-file`/`drive` offline variants (`is_offline`) are matched before the connecting arms and run without a session; `drift` is matched with the other session-free commands (`accounts`, `web`) and reads files only.
- Live write commands are scoped to the user's own data: `[src/appcard.rs:notes_only]` allows `appcard send` only to `48:notes`; `[src/delivery.rs:require_channel]` limits `deliver announce` to channel ids (`@thread.tacv2`); `[src/team.rs:raw]` refuses paths that name no sandbox id; `[src/team.rs:run]` `storyline` always refuses; `[src/drive.rs:purge]` only accepts `ironteams-test-*` folders; `[src/tester.rs]` only touches the meeting subject `ironteams test meeting`.
- `[src/settings.rs:plan_set]` and `[src/store.rs:run]`: `settings set` needs `--dry-run` or `--apply` (sends only with `--apply`); store install/uninstall/update/pin/unpin/move only print the request.
- `[src/spike.rs]` never prints or writes a token: output goes through `scrub`, the skypetoken is sent only to hosts passing `chat_host_allowed` (exact `msgapi.teams.live.com` or `teams.live.com/api/chatsvc/consumer`), its HTTP client follows no redirects, and each request is sent once.
- `[src/call.rs:dial]` refuses emergency numbers (`calling::emergency::is_emergency_number`) before placing a call.
- `[src/find.rs]`, `[src/team.rs:shape]`, `[src/drive.rs:shape]`, `[src/store.rs:shape]`, `[src/settings.rs:shape]` print counts, keys and enum-like values only; other strings are shown as lengths or redacted. They are thin callers of the `teams_proto::drift::shape::Printer` (`text`, `value`, `inline`), which holds the formats; `search --shape` prints counts of the search answer and has no shape printer.
- `[src/accounts.rs:run]` `add` saves the config only after sign-in succeeds; `remove` forgets keyring tokens before editing the config.
- `[src/main.rs:main]` startup order: `teams_proto::client::install_crypto_provider()` (installs the ring TLS provider, since `reqwest` has `default-features = false`), tracing init (stderr), `compat::migrate_legacy_dirs()`, `Paths::new()`, then dispatch.

## Side Effects
- Network: Teams chat service, CSA, middle tier, Graph, Outlook, SharePoint/OneDrive, trouter websocket, calling services, Power Automate, translation and URL-preview services (all through `teams_proto::Client` and the workspace crates).
- Writes to the live account (chat messages, reactions, read/pin/mute state, presence, calendar events and calendars, team and channel changes, OneDrive items, call state) when the corresponding command is run; remote test data is created and removed by `drive selftest`/`purge`, `calendar write-check`/`calendar-check`, and `calendar tester`.
- Disk, drift: `drift export` reads `<data_dir>/drift/*/observed/*.json` and writes `<dir>/<id>.json` (default `api/baselines/`, relative to the working directory) and `<dir>/../openapi.json`.
- Keyring and disk: stored refresh tokens and sessions (`session::persist`, `session::delete_refresh_token`), config file (`login`, `accounts`), `IRONTEAMS_SANDBOX_FILE` (written by `team sandbox create`), downloaded images and files (`images`, `preview-file`, `call --out/--dump`), autostart entry (`tray-demo autostart`), the diagnostic bundle (`diag`).
- Local hardware and UI: audio devices and cameras (`devices`, `call`), the system tray (`tray-demo`), a web host window (`web`), desktop portal reads (`appearance`).
- Process: `tokio::spawn` for trouter (`tail`, `call`), Ctrl+C handling, stdout for results and stderr for tracing and warnings.

## Verification
- Run: `cargo test -p ironteams-cli`

Docs synced to commit c7516012 ("Merge fix/release-0.1.9: version 0.1.9", 2026-11-24)
