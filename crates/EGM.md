# IronTeams crates Blueprint

## System Overview
`crates/` holds every member of the Cargo workspace (`Cargo.toml`: `members = ["crates/*"]`, `exclude = ["spikes"]`, edition 2024). IronTeams is an unofficial native Microsoft Teams client in Rust. Two binaries sit on top of a set of library crates:

- `ironteams`: the Slint desktop app. Slint callbacks on the UI thread send `Cmd` values to a backend `Engine` running on a tokio runtime, and the engine pushes view data back through a `UiHandle`.
- `ironteams-cli`: a hand-parsed command-line client used to test the protocol live. It has no MCP server (that is the `mcp` crate, run as `ironteams --mcp-serve`).
- `mcp`: per-conversation AI access control: the policy, its state file, the refusal texts, and, behind its `server` feature, the gateway, the MCP tools and the access log. A library; the server runs as a flag mode of `ironteams`.

The libraries form layers. Lower crates never depend on higher ones (path dependencies in each `Cargo.toml`):

```mermaid
flowchart TD
  app[ironteams]
  cli[ironteams-cli]
  apps["apps (imported as app_store)"]
  proto[teams-proto]
  app --> mcp & proto & calendar & onedrive & preview & apps & store & session & appearance & render & emoji & voice & convert & devices & tray & hotkeys & webhost & diag & compat
  app --> waiting
  mcp -. feature server .-> waiting & appearance
  waiting --> calendar & proto
  render --> emoji
  app -. feature calls .-> calling
  cli --> proto & calendar & onedrive & preview & apps & session & appearance & render & devices & tray & webhost & diag & calling & compat
  mcp --> proto
  mcp -. feature server .-> session & calendar & render & transcribe
  app --> transcribe
  transcribe --> stt & voice & appearance & proto
  calendar --> proto
  onedrive --> proto
  apps --> proto
  preview --> proto
  preview --> onedrive
  calling --> proto
  calling --> compat
  calling -. feature devices, audio only .-> devices
  session --> proto
  session --> compat
  diag --> session
  diag --> compat
  voice --> devices
  convert --> voice
  voice --> compat
  appearance --> compat
  webhost --> compat
```

- **Protocol layer:** `teams-proto` owns sign-in, token minting and every Teams, Graph and Substrate request. It depends on no other workspace crate.
- **Feature services:** `calendar`, `onedrive`, `preview`, `apps` and `calling` each wrap one service family on top of `teams-proto`.
- **Access control:** without its `server` feature `mcp` depends on `teams-proto` only (`split_thread`, `conversation_kind`) and is pure logic: policy, state file (and the one-time move of the old allow list), refusal texts, connect text, the access-log reads and the bundle text. With `server` it adds `rmcp`, `schemars`, `session`, `calendar`, `render` and `tokio`, and holds the only owner of the Teams client (the gateway). It never depends on `store` or the GUI crate. `ironteams` depends on it (the server behind its own `mcp` feature, off by default); `ironteams-cli` does not.
- **Transcribing one voice message:** `transcribe` runs the engine the user chose in Settings (`Engine::{Whisper, ElevenLabs}`, `select`, `in_use`) on one recording: Whisper's install layout, build pick and job loop, and the ElevenLabs client. The desktop app's Transcribe queue and the MCP server's `transcribe_voice` share it. It depends on `stt`, `voice`, `appearance` and `teams-proto` and may never depend on `store`, `ironteams` or `slint` (`scripts/check-stt-layers.sh`).
- **Speech to text:** `stt` (the engine: the Whisper helper's protocol and runner, the 16 kHz resampler, pinned downloads, the uncertainty rules, the setup gate and speed test, and with feature `db` the transcripts SQLite database) depends on no workspace crate and may never depend on `teams-proto`, `store`, `session`, `voice`, `ironteams` or `slint`; `mcp` and `transcribe` may never depend on `store`. `scripts/check-stt-layers.sh` reads the three manifests in CI (`architecture_tests.rs` scans source text only). `ironteams` will depend on it from slice 5.
- **Local and platform crates:** `store` (SQLite), `session` (keyring and config; depends on `teams-proto` and `compat`), `appearance` (prefs and portal), `render` (pure HTML and Markdown), `emoji` (static table), `voice` (depends on `devices`), `devices`, `tray`, `hotkeys` (global shortcuts), `webhost`, `diag` (depends on `session`). `render` depends on `emoji` (Teams' emoticon catalog); `store`, `emoji`, `tray`, `hotkeys`, `devices` and `teams-proto` have no workspace dependencies.
- **Waiting on me:** `waiting` is the pure rule and working-hours clock of "Waiting on me" (`docs/designs/waiting-on-me.md`): which read but unanswered conversations wait on the user after two working hours. It depends on `calendar` (working hours) and `teams-proto` (the message model) only, no I/O; `ironteams` (the chip) and `mcp` with `server` (the `waiting_on_me` tool) both call it with their own data.
- **Saving in another format:** `convert` is pure functions over bytes: which formats a file name is offered (audio: Original, MP3, WAV; pictures: Original, PNG, JPG, WebP; anything else: Original only), the format a chosen path's extension means, and the conversion. It depends on `voice` (to read AAC-in-MP4, MP3 and Ogg Vorbis) and on `image`, `opus`, `ogg`, `hound` and `mp3lame-encoder`; no UI, files or network. Only `ironteams` uses it (`support/save_as.rs`).
- **`compat`:** reads `KELMA_*` env vars as a fallback and migrates old `kelma` data folders. `appearance`, `calling`, `session`, `diag`, `voice`, `webhost` and both binaries depend on it.
- **Binaries:** `ironteams` depends on every library (`calling` only through the `calls` feature). `ironteams-cli` depends on all of them except `store`, `emoji` and `voice`; `calling` is not optional there. The `apps` package is imported as `app_store` in both.

## Subdirectories & System Boundaries
- ironteams: [./ironteams/EGM.md](./ironteams/EGM.md) - Slint desktop app (binary). Build script, start-up, UI glue, backend engine, desktop cards, updater. `calls` feature (default) gates the `calling` dependency.
- mcp: [./mcp/EGM.md](./mcp/EGM.md) - per-conversation AI access control: `decide`, `canonical_key`, the `mcp-access.json` state file (atomic writer, fail-closed reader), the fixed refusal texts, and with `server` the gateway, MCP tools and access log.
- ironteams-cli: [./ironteams-cli/EGM.md](./ironteams-cli/EGM.md) - CLI for live protocol testing (binary). Commands make real writes to the signed-in account.
- teams-proto: [./teams-proto/EGM.md](./teams-proto/EGM.md) - Teams protocol client: `Client`, `Session`, token broker, trouter push loop, and request builders and parsers for chat, teams, media, people, search, settings and M365 apps.
- calling: [./calling/EGM.md](./calling/EGM.md) - native Teams calls: NGC signalling, trouter call pushes, TURN relay, WebRTC media (Opus, H.264, SCTP), audio I/O with echo cancellation, screen share, camera, effects, captions, history, voicemail.
- calendar: [./calendar/EGM.md](./calendar/EGM.md) - Outlook calendar over Graph: events, delta cache, scheduling, permissions, meet-now, ICS export.
- onedrive: [./onedrive/EGM.md](./onedrive/EGM.md) - OneDrive and SharePoint over Graph, plus the SharePoint REST recycle bin.
- preview: [./preview/EGM.md](./preview/EGM.md) - PDF page rendering (hayro) and Office-to-PDF conversion through Graph.
- apps: [./apps/EGM.md](./apps/EGM.md) - Teams apps: app bar, Store catalog, install requests, policy, grants, messaging-extension bots.
- store: [./store/EGM.md](./store/EGM.md) - SQLite cache: schema migrations, outbox, drafts, saved messages, history gaps, Arabic-aware FTS5 search.
- session: [./session/EGM.md](./session/EGM.md) - refresh tokens in the system keyring, `config.json`, accounts and tenants, window state.
- appearance: [./appearance/EGM.md](./appearance/EGM.md) - theme, accent, density, font scale, accessibility, snippets, language and formats, XDG desktop portal reader.
- render: [./render/EGM.md](./render/EGM.md) - pure text: Teams HTML to and from rich text, Markdown to Teams HTML, link detection, composer edits with undo. Sub-contract [./render/src/rich/EGM.md](./render/src/rich/EGM.md).
- emoji: [./emoji/EGM.md](./emoji/EGM.md) - generated static emoji table with search, shortcodes, autocomplete, skin tones, plus Teams' own emoticon catalog (`emoji::teams`).
- voice: [./voice/EGM.md](./voice/EGM.md) - voice messages: record, AAC-in-MP4 encode (ffmpeg or native), decode, waveform peaks, playback.
- devices: [./devices/EGM.md](./devices/EGM.md) - audio and camera enumeration, streams, level meter, loopback, device prefs.
- tray: [./tray/EGM.md](./tray/EGM.md) - StatusNotifierItem tray (Linux only), unread badge, launcher badge, screen-lock probe, input-idle probe (`idle::idle_for`, used for presence Away; Linux and Windows), autostart.
- hotkeys: [./hotkeys/EGM.md](./hotkeys/EGM.md) - global shortcuts: the five actions, their Ctrl+Alt+Shift defaults, clash rules and what a press does per call state; backends `global-hotkey` (Windows, macOS, X11) and the XDG GlobalShortcuts portal (Wayland).
- webhost: [./webhost/EGM.md](./webhost/EGM.md) - Chromium `--app` window driven over CDP, with an optional TeamsJS host shim for web apps.
- diag: [./diag/EGM.md](./diag/EGM.md) - local problem-report bundle (`.tar.gz`) with redaction. Nothing is uploaded.
- transcribe: [./transcribe/EGM.md](./transcribe/EGM.md) - one voice message through the speech-to-text engine of Settings (Whisper or ElevenLabs): the shared dispatch of the app's Transcribe button and the MCP server's `transcribe_voice`.
- stt: [./stt/EGM.md](./stt/EGM.md) - on-device speech-to-text engine: Whisper helper protocol and runner, 16 kHz resampling, pinned downloads, uncertainty rules, setup gate and speed test, plus the transcripts database (feature `db`). No workspace dependencies.
- waiting: [./waiting/EGM.md](./waiting/EGM.md) - "Waiting on me": the rule (read, not answered, a 1:1 chat or a mention by name, two working hours, seven days) and the working-hours clock (Outlook hours, else 09:00-17:00 on the local work week; quiet hours out), shared by the app's chip and the MCP tool.
- convert: [./convert/EGM.md](./convert/EGM.md) - the format a saved audio file or picture is written in: `offered`, `format_for`, `convert` (MP3, WAV, PNG, JPG, WebP).
- compat: [./compat/EGM.md](./compat/EGM.md) - `KELMA_*` env fallbacks and one-time migration of old `kelma` folders to `ironteams`.

## Global Invariants
- **Bearer tokens stay on their own host.** `teams-proto` attaches a token only to https URLs on that audience's own host. AMS and URL-preview downloads refuse non-service hosts. `calling` sends its IC3 bearer only to Microsoft calling hosts through `routed_url`. See `teams-proto/EGM.md` and `calling/EGM.md`.
- **Secrets never reach plain storage or logs.** Refresh tokens live only in the system keyring (`session`). The `store` kv table is unencrypted and must hold no secrets. `Debug` impls of token types never print token values (`teams-proto`). `diag` redacts identity fields before it writes a bundle.
- **Sends can be retried safely.** Message sends take a caller-chosen `client_message_id`, so a retry with the same id does not duplicate the message (`teams-proto`). `store` runs an outbox (queued, sending, failed), and `sending` rows reset to `queued` when the store opens. `calendar::create_event` fills a `transactionId`.
- **Writes are atomic and lenient.** Config and prefs files are written atomically and loaded leniently (`session`, `appearance`, `tray` autostart).
- **The `kelma` to `ironteams` rename is handled in one place.** `IRONTEAMS_*` env vars win over `KELMA_*`. Legacy folders and keyring entries migrate once, through `compat` and `session`.
- **Cargo features gate the heavy native parts.** `ironteams/calls` (default) gates `calling`. `calling` has `devices` (default, pulls in `devices` with only its `audio` feature), `aec`, `screen-share`, `camera` and `effects`. `devices` has its own `audio` and `cameras` features, both on by default. `ironteams/mcp` (which enables `mcp/server`) is off by default. The tray, Wayland desktop cards and remote control are Linux-only.

## Global Side Effects
- **Network:** Microsoft services only, all reached through `teams-proto` or crates built on it: chat service, middle tier, CSA, presence, AMS, Graph, Substrate, SharePoint, Outlook REST, trouter, NGC conversation service, TURN relays. One exception: `ironteams` talks to GitHub releases, through the `update_check` API call and through the `velopack` self-updater (delta or full package downloads in the background, applied only on "Restart to update" or when the app quits). Only Velopack installs (Setup.exe, .pkg, AppImage) update themselves.
- **Disk (per-user folders):** SQLite database (`store`), `config.json` and `window-state.json` (`session`), prefs JSON files (`appearance`), media cache and backups (`ironteams`), autostart entries (`tray`: XDG `.desktop` file, macOS LaunchAgent plist, Windows per-user Run registry value), AI access state `mcp-access.json` in the config dir (written by the app only) and the access log `mcp-audit.jsonl` in the data dir (`mcp`), report bundles (`diag`).
- **System:** keyring, D-Bus (portals incl. GlobalShortcuts, tray, notifications, screen saver, GNOME idle monitor), global key grabs (`hotkeys`: RegisterHotKey, Carbon hot keys, XGrabKey), Windows registry (autostart Run key) and `GetLastInputInfo` (idle time), audio and camera devices, V4L2.
- **Child processes:** `ffmpeg`, `gst-launch-1.0`, `pw-dump`, `fc-match`, `pactl` (`devices`, sink and source listing), Chromium, `taskkill` (Windows, `webhost` stops the browser process tree), and `ironteams` re-spawning its own executable (desktop-card host process, restart from Settings).
- **Live account writes:** messages, presence, calendar, OneDrive and teams. `ironteams-cli` commands do these against the real signed-in account.

## System Verification
- Run: `cargo test --workspace` (or `cargo test -p <crate>` for one crate; package names match folder names).

---
Docs synced to commit ec69f6fb ("Merge pull request #147 from MohamedEslam04/release/0.2.0-beta.3", 2026-11-30). All contracts under `crates/` were checked against this commit; start the next drift check from `git log ec69f6fb..HEAD`.
