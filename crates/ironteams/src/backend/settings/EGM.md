# backend/settings

## Overview
Settings data and Engine handling: preference structs with atomic JSON persistence, theme palettes, notification settings, account and org rows, settings page rows, and the "Find in Settings" index.

Files:
- `call_rules.rs`: Settings › Calls from Teams (`teams_proto::call_settings`): `CallRules` {Unread, Read(Box<CallRulesData{settings, me, names}>), Unavailable(why)} in `ServerData.calls` (read apart, a refusal is no page error), `call_change(parts)` (the page's `call-rule` command -> `Change`), `delegate_permission_label`, `greeting_languages`, `call_rules_error`; `Engine::read_call_rules` (names from the store, else `profiles`), `Engine::set_call_rule` (`SettingsCmd::CallRules`: settings_writes lock, people lookup, fresh read, `plan`, `send_planned`, INFO log of setting/value/outcome with people and numbers masked, notice, read-back).
- `oof.rs`: My out of office (automatic replies, `calendar::auto_replies`): `Oof` {Unread, Read(AutoReplies), Unavailable(why)} in `ServerData.oof` (read apart from the other reads, a refusal is no page error), `oof_error_text` (401/403 -> "set them in Outlook or Teams"), `oof_line` ("Out of office until ..."), `OofForm::replies(zone)` (the editor's text -> `AutoReplies`, times read in the user's zone), `mode_of`/`audience_of`. `SettingsCmd::SetAutoReplies` writes it and answers `UiHandle::settings_oof_done`.
- `accounts.rs`: Account/org row builders, ServerData (Teams-side settings snapshot), SettingsCmd enum, app-permission rows.
- `engine.rs`: impl Engine: runs SettingsCmd, reloads/reads Teams settings, sets presence/work location, license refresh, 10-min notification-prefs poller.
- `index.rs`: Settings page list, 'Find in Settings' keyword INDEX and find(), device list types and audio/camera row builders.
- `look.rs`: Theme palettes (dark/light/high-contrast) holding the full token set, accent mixing, Look resolution (content, nav and call regions, h24) from local prefs + portal, font-scale stepping, slug converters.
- `notifications.rs`: Global remembered notification settings/priority people, incoming message kind classification, banner decision (mute/pause/delivery/preview), work-location pin helpers.
- `prefs.rs`: Files/Calls prefs (`CallsPrefs`: feedback question, ringtone, `push_to_talk` ("Keyboard shortcut to unmute", off by default), `confirm_leave`, `desktop_window` (the desktop call window, on by default through a hand-written `Default`, so a file without the field reads as on), `desktop_window_place` (`CallWindowPlace` {monitor, x, y}, physical pixels: where that window was dragged to; `to_arg`/`from_arg` for the `desktop-call-place` command)), link-previews flag, atomic JSON read/write, Local struct loading and saving every local preference file (including `themes.json` and `styles.json`).
- `translation.rs`: The Translation section of Settings: `Translation {settings, languages}` (read by `Engine::read_translation` into `ServerData.translation`; `settings_reload` also hands the settings to `set_translate_settings` so message rows follow), `translation_rows` (target by name, `ask`/`auto`/`never`, the translator's languages, the never-translate list as `(code, name)`) and `translation_write(middle_tier, t, command, arg)` for the page's commands `translate-target`, `translate-mode`, `translate-never-add`, `translate-never-remove`, each a PATCH of `languageAccountSettings` that the UI sends as `SettingsCmd::Apply`.
- `rows.rs`: Pure builders of settings-page rows (toggles, notify, privacy, sound, meeting chat) from prefs/Teams settings, plus dry-run builders that clone settings, apply one change and return a PlannedRequest without sending.

## Interface
- `[accounts.rs:AccountRow]` pub struct {label,name,upn,active,personal,unread,theme} (theme: id from ThemesFile.accounts, "" for the app's)
- `[rows.rs:ToggleRow]` pub struct {key,label,hint: String; on,enabled: bool}; Debug/Clone/PartialEq/Eq
- `[accounts.rs:account_rows]` pub fn(&session::Config, &appearance::ThemesFile) -> Vec<AccountRow>; `upn` is the sign-in name or "" (a personal account has `personal` set instead of a placeholder name: the lists show a "Teams free" badge); syncs active on a clone; theme from themes.accounts
- `[rows.rs:toggle]` pub(super) fn toggle(key,label,hint:&str,on,enabled:bool)->ToggleRow
- `[accounts.rs:OrgRow]` pub struct {tenant,name,home,active}
- `[rows.rs:startup_rows]` pub fn startup_rows(&GeneralPrefs)->Vec<ToggleRow> (keys auto-start, open-in-background, keep-running)
- `[accounts.rs:org_rows]` pub fn(&Config, Option<&[Tenant]>) -> Vec<OrgRow>; live list else cached active-account orgs
- `[accounts.rs:entry_rows]` pub fn(&Config, Option<&[Tenant]>, &[other_accounts::Badge]) -> Vec<EntryRow>; "Accounts and orgs" as one flat list, as Teams shows it: per usable account in config order its home entry (a personal account's own entry with tenant `consumers`, or the work home organization; `tenant: None`/`org: ""` while a work account's organizations were never read) then its guest organizations by name (`guest`: "(Guest)" in the UI), plus an unnamed entry for a tenant it works in that the list lacks. The active account's organizations come from the live list (`invitation_redeemed` only), the others' from the config (`Account.orgs`). A personal account never lists its own tenant as an organization. `active` on the entry the window runs; `unread`: 0 there, `org_unread` for another organization of the active account, `account_unread` (live badge, else `last_unread`) on the entry another account would open on
- `[engine.rs:remember_orgs]` the organizations read by `settings_read` (`Client::tenants`) are saved into the config for this window's account (`set_account_orgs` under `update_config`), so every window lists them; for a personal account the read goes to `https://teams.live.com/api/mt/beta/users/tenants` with the Teams free middle-tier token: UNVERIFIED, a refusal only adds "Could not read your organizations." and keeps the saved list
- `[rows.rs:set_startup]` pub fn set_startup(&mut GeneralPrefs,key,on)->bool; false for unknown key
- `[accounts.rs:AppAsk]` pub struct {id,name,requested: Vec<DevicePermission>}
- `[rows.rs:a11y_rows]` pub fn a11y_rows(&AccessibilityPrefs)->Vec<ToggleRow> (7 toggles)
- `[accounts.rs:ServerData]` pub struct (Default) of Teams-side settings: notifications, privacy, blocked, priority, tenants, me_* presence fields, apps, oof, calls (CallRules), errors
- `[rows.rs:set_a11y_flag]` pub fn set_a11y_flag(&mut AccessibilityPrefs,key,on)->bool; false for unknown key
- `[accounts.rs:SettingsCmd]` pub enum: SetStatus, SetWorkLocation, SetStatusNote, CallRules(Change), ChangePhoto, RemovePhoto, SetOpenChatAt, Apply(PlannedRequest), Load, RefreshLicense, Redraw, LoadStorage, ApplyMediaLimit, DeleteUpdateBackups
- `[rows.rs:NOTIFY]` pub(super) const [(Kind,group,label);19] notification types in Teams order
- `[accounts.rs:permission_label]` pub fn(DevicePermission) -> &'static str
- `[rows.rs:delivery_slug]` pub fn delivery_slug(Delivery)->&'static str (banner|feed|off)
- `[accounts.rs:PermissionRow]` pub type (app id, name, Vec<(DevicePermission,bool)>)
- `[rows.rs:NotifyRow]` pub struct {key,label,group,value: String}; group set on first row of each group only
- `[accounts.rs:permission_rows]` pub fn(&[AppAsk], &Grants, &serde_json::Value) -> Vec<PermissionRow>; sorted by lowercase name, includes saved-only apps
- `[rows.rs:notify_rows]` pub fn notify_rows(Option<&NotificationSettings>)->Vec<NotifyRow>; value empty when unknown
- `[engine.rs:Engine::settings_cmd]` pub(in super::super) async fn(self: &Arc<Self>, SettingsCmd) -> Result<()>; entry point for settings commands
- `[rows.rs:privacy_label]` pub fn privacy_label(PrivacyFlag)->(label,hint)
- `[engine.rs:Engine::settings_reload]` pub(super) async fn(&Arc<Self>, remember: bool)
- `[rows.rs:privacy_rows]` pub fn privacy_rows(Option<&PrivacySettings>)->Vec<ToggleRow>; off+disabled when None
- `[engine.rs:Engine::start_notify_prefs]` pub(in super::super) fn; spawns 10-minute poller
- `[rows.rs:SOUND_SWITCHES]` pub(super) const &[(SoundField,label,hint)] 5 sound/preview switches
- `[engine.rs:Engine::display_name]` pub(super) fn(&self, mri) -> String; store name or MRI tail
- `[rows.rs:sound_rows]` pub fn sound_rows(Option<&NotificationSettings>)->Vec<ToggleRow>; on iff value eq_ignore_ascii_case "on"; disabled when None
- `[engine.rs:Engine::settings_read]` pub(super) async fn -> ServerData
- `[rows.rs:dry_run_sound]` pub fn dry_run_sound(chat_service:&str,&NotificationSettings,SoundField,on)->PlannedRequest
- `[engine.rs:Engine::set_my_presence]` pub(super) async fn(&SettingsCmd) -> Result<()>
- `[rows.rs:meeting_chat_slug]` pub fn meeting_chat_slug(Option<&NotificationSettings>)->&'static str ("" if unknown)
- `[engine.rs:Engine::refresh_license]` pub(super) async fn -> Result<()>
- `[rows.rs:dry_run_meeting_chat]` pub fn dry_run_meeting_chat(chat_service,&NotificationSettings,MeetingChatMode)->PlannedRequest
- `[index.rs:PAGES]` pub const [(&str,&str);15] settings pages (a `storage` page sits between `files` and `permissions`, followed by `speech`, Speech to text; the `shortcuts` page, Keyboard shortcuts, follows `accessibility`)
- `[rows.rs:dry_run_text]` pub fn dry_run_text(&PlannedRequest)->String (PlannedRequest::dry_run)
- `[index.rs:page_title]` pub fn(&str) -> &'static str; falls back to "Settings"
- `[rows.rs:dry_run_notify]` pub fn dry_run_notify(chat_service,&NotificationSettings,Kind,Delivery)->PlannedRequest
- `[index.rs:INDEX]` pub(super) const &[(page,label,keywords)]; covers the Privacy page's Send crash reports (crash freeze telemetry diagnostic privacy), Send problem reports and Reports sent (the `reports-sent` sub-page is not in `PAGES`), the Storage page (media cache limit, clear media cache, delete old update backups, clear all cached data) and the Speech to text page (Download, Remove speech to text, Run the speed test again, Delete transcripts; each with the words transcribe whisper speech voice) as well as the other pages
- `[rows.rs:dry_run_pause]` pub fn dry_run_pause(chat_service,&NotificationSettings,until:Option<String>)->PlannedRequest
- `[index.rs:Found]` pub struct {page,page_title,label}
- `[rows.rs:dry_run_privacy]` pub fn dry_run_privacy(chat_service,PrivacyFlag,on)->PlannedRequest via us::privacy_flag_request
- `[index.rs:find]` pub fn(&str) -> Vec<Found>; all words must match label+page title+keywords
- `[rows.rs:dry_run_remove]` pub fn dry_run_remove(middle_tier,ContactList,mri)->PlannedRequest via us::manage_request(Change::Remove)
- `[index.rs:DeviceLists]` pub struct (Default) {inputs,outputs,cameras,error}
- `[index.rs:DeviceRow]` pub type (id,name)
- `[index.rs:audio_rows]` pub fn(&[AudioDevice], all, chosen) -> Vec<DeviceRow>; hides raw ALSA hw ids unless all/chosen
- `[index.rs:camera_rows]` pub fn(&[Camera]) -> Vec<DeviceRow> (bus,name)
- `[look.rs:Look/look]` pub struct (Clone, PartialEq) {content, nav, call: appearance::Tokens, theme_id, accent_applies, schedule, report: appearance::Report, fallbacks: Vec<appearance::Fallback>, font_ui, font_code, font_scale, high_contrast, reduced_motion, h24, accent, style_id, style: appearance::ResolvedStyle} and fn(&Local, Option<&PortalSettings>, account: Option<&str>, now_min: u16) -> Look; the colours and the style come from `appearance::resolve_look(&local.appearance, &local.themes, account, portal, high_contrast, now_min, &local.styles, local.style_trial, font_scale, reduced_motion)` (equality includes the style, so a style change re-applies the look and a repeat does not) (the token values of the literal palettes are `appearance::tokens::{DARK, LIGHT, CONTRAST_DARK, CONTRAST_LIGHT}`), h24 from general.time_format == H24
- `[prefs.rs:Local.themes]` pub appearance::ThemesFile, loaded from `themes.json` in `Local::load` (`load_themes` logs skipped entries or a renamed `.bad` file once with tracing::warn)
- `[prefs.rs:Local::theme_choice]` pub fn(&self) -> appearance::ThemeChoice; themes.choice, or the old appearance.json theme mapped by `choice_from_legacy`
- `[prefs.rs:Local::save_themes]` pub fn(&mut self) -> anyhow::Result<()>; writes themes.json, then appearance.json with `theme` = `legacy_theme(theme_choice, themes)` (Light/Dark for a fixed theme of that kind, System for a pair)
- `[prefs.rs:reset_theme_files]` pub fn(dir: &Path, account: Option<&str>) -> anyhow::Result<()>; Local::load, ThemesFile::reset(account), save_themes; used by `--reset-theme` before any window opens
- `[prefs.rs:Local.styles]` pub appearance::StylesFile, loaded from `styles.json` in `Local::load` (`load_styles` logs skipped entries or a renamed `.bad` file once with tracing::warn); `choice: None` means the style is derived from `appearance.json` (`appearance::styles_file::from_legacy`); `look()` resolves it
- `[look.rs:style_bundle_text]` pub fn(config_dir: &Path) -> String; the `style.txt` section of the problem report: Local::load, appearance::pick_style of the saved choice (no trial), resolve_style with the saved accessibility settings and no portal; lines `style:` (id), `saved:` (yes, or no when derived from appearance.json), `changed:`, `clamps:` (count), and `missing:` for a style id that is gone; ids only, never a name
- `[prefs.rs:Local.style_trial]` pub Option<appearance::StyleChoice>, the style being tried; always `None` after `Local::load` and never written by any save
- `[prefs.rs:Local::save_styles]` pub fn(&mut self) -> anyhow::Result<()>; writes `styles.json`, then (from L5) the saved style's message style to `appearance.json` `message_style` through styles_file::to_legacy (Dense lines as `compact`) when it differs, for older builds; the trial is never written
- `[prefs.rs:reset_look_files]` pub fn(dir: &Path) -> anyhow::Result<()>; Local::load, StylesFile::reset (Classic, no changes, custom styles kept), save_styles; called by `main` for `--reset-look` (skipped in demo mode)
- `[look.rs:step_font_scale/FONT_STEP]` pub fn(f32,i32)->f32 and 0.05 step; plus pub slug fns switch_slug/switch_from_slug/date_slug/date_from_slug/time_slug/time_from_slug
- `[notifications.rs:remember_notification_settings/remember_priority_people/is_priority_person]` pub store/query of global settings; plus pub(in super::super) remembered_notification_settings

## Invariants
- `[engine.rs:Engine::settings_cmd Apply/SetStatus/SetWorkLocation/SetStatusNote]` writes take self.settings_writes lock one at a time, in order, because the settings bag is written whole
- `[rows.rs:set_startup]` key strings auto-start/open-in-background/keep-running must match startup_rows keys; unknown key returns false and leaves prefs untouched
- `[engine.rs:Engine::settings_reload]` settings_reads counter ticket (SeqCst); a read superseded by a newer one is dropped
- `[rows.rs:set_a11y_flag]` key strings must match a11y_rows keys (7 flags); unknown key returns false
- `[engine.rs:set_my_presence/refresh_license/Apply]` network commands bail with 'Not available offline.' when self.offline is set
- `[rows.rs:NOTIFY]` fixed length 19 array; order is Teams display order; notify_rows group header relies on consecutive same-group entries
- `[engine.rs:Engine::settings_read]` offline returns early with only local fields; sub-read failures become errors lines, not hard failures
- `[rows.rs:notify_rows]` group string emitted only when it differs from previous row's group
- `[engine.rs:start_notify_prefs]` polls every 600 s; read-only, no write
- `[rows.rs:privacy_rows]` with p=None all rows off and enabled=false
- `[notifications.rs:NOTIFY_SETTINGS/PRIORITY_PEOPLE]` std Mutex statics; lock poison recovered via into_inner; None settings means every message shows with preview
- `[rows.rs:sound_rows]` with n=None all rows off and enabled=false; Teams stores values as "On"/"Off" strings
- `[notifications.rs:banner_decision]` order: tray mute, then Teams pause (paused_until RFC3339 > now), then per-kind delivery; None delivery shows; preview from toastSettings/ShowPreviewInToasts default true
- `[rows.rs:dry_run_sound]` writes "On"/"Off" capitalized, matching Teams format
- `[notifications.rs:notifications_paused]` the only pause check quiet::should_banner relies on; uses Kind::ChatMessage and counts only Muted/Paused
- `[rows.rs:dry_run_notify]` current settings are cloned, not mutated: Teams keeps the old value
- `[notifications.rs:incoming_kind]` channel ids end in @thread.tacv2; mention of me beats other kinds; person mention only counts if mri == me
- `[rows.rs:dry_run_pause]` until=None ends the pause; dry-run builders never send
- `[prefs.rs:write_json]` atomic write through `appearance::deferred::write_file` (temp file .name.pid.tmp, fsync, rename; on the writer thread in the app, issue #287); `[prefs.rs:read_json]` reads through `appearance::deferred::read_file`, so a save not on disk yet is what it reads
- `[prefs.rs:Local::set_grant]` re-reads app-grants.json before change so Store-saved grants are kept (both write the whole file)
- `[prefs.rs:Local::save_general]` overrides focus_until_ms with quiet::focus_override() because tray may have changed Focus mode, and keeps browser_path as the file has it (the browser is chosen from the no-browser notice, not from Settings), and crash_notice likewise (the crash notice writes it; the crash_reports switch is Settings')

## Side Effects
- `[prefs.rs:write_json/Local::save_*]` creates config dir and writes/renames JSON prefs files (devices, files, calls, sounds, permissions, appearance, general, a11y)
- `[prefs.rs:read_json/files_prefs/calls_prefs/Local::load]` reads files.json/calls.json and other pref files from the config dir on each call
- `[engine.rs:Engine::settings_cmd Apply]` sends planned Teams settings write via client.send_planned, then re-reads settings
- `[call_rules.rs:Engine::set_call_rule]` people search for a typed name, a fresh call settings read, one middle-tier write (`callredirectionsettings`, `voicemailsettings` or `delegate`), then re-reads settings (UNVERIFIED live)
- `[engine.rs:Engine::set_my_presence]` network calls to set/reset presence, status note, and calendar::set_work_location
- `[engine.rs:Engine::settings_read]` parallel Teams network reads (properties, contacts, tenants, profiles, presence, installed apps)
- `[engine.rs:Engine::refresh_license]` client.refresh_all and session::persist (rotated token saved to disk)
- `[engine.rs:Engine::start_notify_prefs]` tokio::spawn infinite background polling task
- `[engine.rs:Engine::settings_cmd SetOpenChatAt]` mutates cfg under mutex and save_cfg to disk
- `[notifications.rs:NOTIFY_SETTINGS/PRIORITY_PEOPLE and prefs.rs:LINK_PREVIEWS]` process-global statics (Mutex/AtomicBool) written via remember_* / set_link_previews
- `[engine.rs:Engine::settings_cmd LoadStorage/ApplyMediaLimit/DeleteUpdateBackups]` LoadStorage reads cache sizes (cache_ops.rs:Engine::push_storage) and pushes ui.settings_storage; ApplyMediaLimit runs sweep_cache (deletes media files down to the configured budget) then pushes the sizes; DeleteUpdateBackups deletes the updater's backup-* folders under the data dir via cache::clear_backups, then shows a notice and the sizes
- `[engine.rs:Engine::settings_cmd]` pushes UI updates (ui.settings_notice/server/license/status_failed), marks dirty flags, calls push_calendar/remind_push/push_scheduled/push_calls_page

## Verification
- Run: `cargo test -p ironteams`
