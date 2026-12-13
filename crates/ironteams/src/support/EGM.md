# support

## Overview
Small shared helpers: turning failed-command errors into readable text (`error_text.rs`), the banner decision for pause, quiet hours, Focus and keyword alerts (`quiet.rs`), the microphone level meter's worker thread (`meter.rs`), the freeze watchdog (`watchdog.rs`), the folder and the format Save dialogs offer (`save_as.rs`), the composer's images between lines (`inline_images.rs`) and dictated text put in at the cursor (`dictation_text.rs`).

Files:
- `error_text.rs`: Turns failed-command errors and raw 'HTTP nnn' status lines into short banner sentences.
- `quiet.rs`: Pure banner decision (pause, quiet hours, Focus, keyword alerts), Arabic-aware keyword matching, and process-global Focus state with prefs persistence, and `persist_browser` (the browser chosen for Teams apps, written into `general.json`).
- `meter.rs`: `Probe`: opens a microphone and reads its level on a worker thread (the sound server can be slow), so the Slint timers of the call window's mic menu and Settings' mic test never block; one worker per probe, newest reading only.
- `save_as.rs`: Where "Save as" starts and in which format: `ask_in(name, format) -> Option<Pick {path, format}>` opens the native Save dialog for the format the user chose in the format menu (the name already with that format's extension via `convert::with_extension`, opening in `start_dir()`, one file type filter), keeps the chosen folder and answers `None` on cancel (and in demo mode and tests); the format comes back as chosen, unless the name was edited inside the dialog to another extension that means a format of the file (`convert::format_after_dialog`), because not every platform reports the picked file type. The format menu itself is `backend/save_choice.rs`. `write_as(path, bytes, format)` (blocking) converts, writes `<path>.part` and renames it, so a failure leaves no half-written file and says `CONVERT_FAILED` for a conversion; `dialog(name)` is the plain dialog for callers that go on themselves (the calendar save), with `remember(file)`/`remember_folder(dir)`. The last folder is one line in `<config>/last_save_folder`; a missing or deleted folder falls back to Downloads (`diag::default_output_dir`).
- `inline_images.rs`: The draft text of images placed between the composer's lines: an image is a line holding one Private Use marker (`U+100000` + slot, plane 16, so an icon font character alone on a line stays text); insertion at the cursor, cleaning and the `U+FFFC` placeholders the send fills with the uploaded images (docs/designs/composer-inline-images.md).
- `dictation_text.rs`: `insert(draft, caret, text) -> (String, usize)`: the trimmed text at the byte offset (clamped, moved back to a character boundary) with a space where it would touch a word on either side, and the offset after it; a cursor on an image line puts the text on its own line after the image; nothing is replaced (a selection stays). Empty text leaves the draft. Used by `UiHandle::insert_dictation` and the engine's draft fallback.
- `account_tag.rs`: Which account a window runs: `of(cfg, own_window)` is the `Tag` {text, guest}: the organization the active account works in (or the person's name for a personal account in its own tenant), `guest` when that organization is one it is a guest of, `None` with one usable account outside a window of its own; `set`/`get`/`is_guest` once per process (from `main`); `tagged(text, tag)` = "text · tag". Used by the window title ("IronTeams — tag", "IronTeams — tag (Guest)" for a guest, translated, `AppWindow.account-tag`/`account-guest`), the Linux tray title and the system and card notifications of `backend::banner`/`backend::cards`.
- `watchdog.rs`: Freeze watchdog: the UI thread and the async runtime beat every second; a thread of its own logs a warning when one has not beaten for over 5 s (again every 30 s, info once it runs again) and an "alive" line every 60 s. Beside each side's `Watch`, a `LongFreeze` tells the hook registered with `set_freeze_hook(fn(Side, Freeze))` (the crash reports') when a side has not run for `REPORT_AFTER` = 20 s (`Freeze::Began`) and when it runs again (`Freeze::Ended { gap, slept }`, `slept` when the 5 s sleep check fired during it; quiet time after a sleep counts from the wake-up). The hook is a plain fn so `support` never names `backend`. The UI side's work is marked with its source line (`doing(&'static Location)` / `#[track_caller] doing_here()`, a guard: two relaxed atomic stores, no allocation; `UiHandle::run`, the Settings command handler and the window state save timer mark theirs): its 5 s warning and a warning at the 20 s report name the work running (`doing`) and the last marked one that finished (`last_done`), in the local log only.

## Interface
- `[error_text.rs:shown_error]` pub(crate) fn(&anyhow::Error) -> String; transient teams_proto::Error -> 'Couldn't reach Teams...', Status -> status_text, NotMember -> not-a-member banner, NotReady -> 'Still signing in to Teams...', else err.to_string()
- `[error_text.rs:plain_banner]` pub(crate) fn(&str) -> String; replaces ': HTTP ddd...' tail with a status sentence keeping text before the context word, else returns input unchanged
- `[quiet.rs:Incoming]` pub struct<'a> (Debug, Clone, Copy, Default): paused, routed, mentions_me, urgent, priority_sender, call, keyword: Option<&'a str>
- `[quiet.rs:Why]` pub enum: Paused | QuietHours | Focus | Routing
- `[quiet.rs:Decision]` pub enum<'a>: Show{keyword: Option<&'a str>} | Hidden(Why)
- `[quiet.rs:should_banner]` pub fn(&Incoming, NaiveDateTime, &GeneralPrefs, focus: bool) -> Decision; the one pure banner decision (called from live.rs per doc)
- `[quiet.rs:in_quiet_hours]` pub fn(NaiveDateTime, &QuietHoursPrefs) -> bool
- `[quiet.rs:focus_active]` pub fn(Option<i64>, now_ms) -> bool; true while end > now
- `[quiet.rs:focus_end]` pub fn(FocusDuration, now_local, now_ms) -> i64 end timestamp ms (FOCUS_FOREVER for Manual)
- `[quiet.rs:normalise]` pub fn(&str) -> String; lowercase, strips tashkeel/tatweel, unifies alef/yeh/teh-marbuta, collapses whitespace
- `[quiet.rs:keyword_hit]` pub fn<'a>(&str, &'a [String]) -> Option<&'a str>; first keyword matching as whole word/phrase
- `[quiet.rs:init_focus]` pub fn(&GeneralPrefs, now_ms); start-up init of global Focus state, drops ended focus
- `[quiet.rs:set_focus]` pub fn(Option<i64>); sets in-memory Focus end (caller persists)
- `[quiet.rs:focus_until]` pub fn(&GeneralPrefs) -> Option<i64>; in-memory value if initialised else prefs.focus_until_ms
- `[quiet.rs:focus_override]` pub fn() -> Option<Option<i64>>; Some(..) once init/set ran; used by Local::save_general
- `[quiet.rs:persist_focus]` pub fn(Option<i64>); loads general prefs from config dir, sets focus_until_ms, saves
- `[quiet.rs:load_prefs]` pub fn() -> GeneralPrefs; prefs as saved on disk, defaults if no config dir

- `[inline_images.rs:insert]` pub(crate) fn(&str, caret: usize, slot: u32) -> (String, usize); splits the line at the caret, the image line between, a line to type in after; returns the offset after the image
- `[inline_images.rs:drop_dead]` pub(crate) fn(&str, live: Fn(u32)->bool) -> String; drops image lines of slots `live` refuses and repeated ones, strips stray placeholders
- `[inline_images.rs:to_placeholders]` pub(crate) fn(&str) -> (String, Vec<u32>); image lines -> `U+FFFC` lines, slots in order
- `[inline_images.rs:fill_placeholders]` pub(crate) fn(&str, &[String]) -> String; k-th placeholder paragraph -> k-th block, leftover blocks appended, leftover placeholders removed
- `[inline_images.rs:edit_placeholders]` pub(crate) fn(&str, count: usize) -> (String, Vec<usize>); the `[image N]` lines of an edit (1 <= N <= count, each once) -> `U+FFFC` lines, with the picture index of each in order

- `[meter.rs:Probe::poll]` pub(crate) fn(&mut self, Option<&str>, FnOnce(Option<&str>)->Result<Reader,String>+Send) -> Reading{level,failed}; never blocks; starts a worker for the mic when none is alive; another mic abandons the old worker and its slot
- `[meter.rs:Probe::stop]` pub(crate) fn(&mut self); the worker closes the mic and ends
- `[watchdog.rs:start_ui]` pub(crate) fn(); on the UI thread (called from `ui::install_local`): a repeated 1 s Slint timer beats; starts the monitor thread once
- `[watchdog.rs:start_runtime]` pub(crate) fn(); inside the runtime (called from `Engine::start_local`): a 1 s interval task beats; starts the monitor thread once
- `[watchdog.rs:set_freeze_hook]` pub(crate) fn(fn(Side, Freeze)); once per process (`backend::reports::crash::early_init`); called on the watchdog thread
- `[watchdog.rs:doing]` pub(crate) fn(&'static Location<'static>) -> Doing; marks the UI thread's work until the guard drops (nested marks restore the outer one); `[watchdog.rs:doing_here]` the same for the caller's line

## Invariants
- `[meter.rs:Probe]` At most one worker thread alive per probe: while one is opening or winding down, `poll` starts nothing and returns an empty Reading; a failed open is reported once
- `[quiet.rs:should_banner]` Evaluation order is fixed: paused > quiet hours > Focus filter > routing; pause and quiet hours beat keyword hits and Focus exceptions
- `[quiet.rs:should_banner]` In Focus only mentions_me/urgent/priority_sender/call/keyword pass; a message still needs routed (or call, or keyword) to Show, so a mention in a muted chat is Hidden(Routing)
- `[quiet.rs:should_banner]` Show carries keyword only when routed is false and not a call; routed or call messages yield Show{keyword: None}
- `[quiet.rs:in_quiet_hours]` start/end clamped to <=1439; disabled or start==end means no window
- `[quiet.rs:in_quiet_hours]` end<=start window runs over midnight and belongs to the start day (on(day) && minute>=start, or on(day+6) && minute<end, days indexed mod 7 from Monday); same-day window is half-open [start,end)
- `[quiet.rs:focus_active]` Focus is on only while end > now strictly; the end instant itself is over
- `[quiet.rs:focus_end]` Tomorrow = next local day 09:00 (fallback +24h), computed as now_ms plus local wall-clock delta; Manual = FOCUS_FOREVER
- `[quiet.rs:keyword_hit]` Matching on normalised text with alphanumeric word boundaries; blank keywords never match; Arabic prefixed forms (article, wa-) are different words
- `[quiet.rs:FOCUS]` Static Mutex<Option<Option<i64>>>: outer None = not initialised (tests, CLI) so saved pref decides; inner None = Focus off; lock poisoning recovered via into_inner
- `[quiet.rs:init_focus]` Saved focus_until_ms already in the past is dropped at start
- `[quiet.rs:focus_override]` Exists so Local::save_general never undoes a tray Focus change; None when app state uninitialised
- `[error_text.rs:plain_banner]` Only rewrites when text contains ': HTTP ' followed by exactly 3 digits; otherwise returns text unchanged; the original text is logged at warn through `teams_proto::logsafe::text` (sanitised)
- `[watchdog.rs:start_ui]` `[watchdog.rs:start_runtime]` No-ops in tests and demo mode (`external::suppressed`)
- `[watchdog.rs:monitor]` A look more than 5 s after the previous one (suspend, starved thread) reports nothing

## Side Effects
- `[quiet.rs:FOCUS]` process-global static Mutex holding Focus mode end time, written by init_focus/set_focus
- `[quiet.rs:persist_focus]` disk: reads then rewrites general prefs file (appearance::general::FILE_NAME) in session::Paths config_dir; read-modify-write of whole prefs
- `[quiet.rs:persist_focus]` logs tracing::warn on save failure; silently returns if Paths::new fails
- `[quiet.rs:load_prefs]` disk read of the general prefs file via session::Paths config_dir
- `[error_text.rs:plain_banner]` tracing::warn logging of the sanitised error text (`teams_proto::logsafe::text`) when a raw HTTP status is cut out

## Verification
- Run: `cargo test -p ironteams`
