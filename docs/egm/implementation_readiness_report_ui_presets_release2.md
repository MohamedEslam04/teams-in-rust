# Stage 9: Implementation Readiness Test — UI style presets, the Look release

*   **Target:** `docs/designs/ui-presets-release2.md`, DetailedRange lines 733-1215
*   **GoldfishContext:** brief, `ui-presets-phase0.md`, `theme-engine.md`, `crates/ironteams/ui/README.md`
*   **Reviewers (uninterrupted, single pass):** `egm-implementation-readiness` and `egm-codebase-details`
    (implementation-readiness-standard), `egm-style`
*   **Date:** 2026-12-18. Run alongside Stage 8 at the user's request (it does not read Stage 8's report).
*   **Verdict:** NOT READY. 5 Blockers.

## Implementation Readiness (egm-implementation-readiness)

**Verdict: NOT READY. 4 Blockers, 12 Majors, 6 phasing/test gaps.** Paths checked against the worktree; most exist and the Create targets are new.

### Blockers

1.  **No numbers for the layout values** (764-783, 862-867, 972-974, 1023-1032, 1038-1060): slim header and slim top band, Narrow/Medium/Wide (default, min, max), `top_apps` width, floating margin and elevation, row height/margin/avatar for lines, dense and cards. Only Classic is known (60, 48, 320 within 220-600, rows 32/40/56). The 480 px at 1024 px test cannot be written. Add a ShellFrame constants table to A2 and a size-role table to L1-L4.
2.  **The trial has no Rust plumbing** (836-843, 1097-1103). `look()` builds `Look` from `Local` via `look_changed`; nothing says how an unsaved trial `StyleChoice` reaches `look()`/`resolve_look`, whether `last_look` equality is reused, or how `popout_apply_look`, `share_window::apply_look` and `desktop_call::apply_look` get a trial. Name the type and field that carry it and the function that builds the trial `Look`.
3.  **U1 has no Slint data contract** (1080-1134): no struct or store for preset tiles, current seeds and choices, status ("Calm (changed)"), seconds left, ignored keys, "Use <theme> too"; `stores/settings_store.slint` (or a new store) and `push.rs` not listed; `look-*` argument format undefined; `install.rs` "wires callbacks" that are not defined.
4.  **Calm goldens do not match the CI gate** (1157-1170; Goal 10). `ui-compare.yml` compares base and head and runs only `style_light_to_png` and `style_dark_to_png` by exact name. Where the 48 pictures live, how later PRs compare against them, and how a "preset parameter" fits exact-name invocation are undefined. Decide the mechanism and add the workflow lines to U3.

### Majors

1.  **A1 `load_lenient<T>(path, fields)` not implementable as written** (751-760): `ThemesFile::load_from` (`themes.rs:712-784`) has per-field `from_value` with filters, per-entry validation (prefix, duplicates, `check_name`, `MAX_CUSTOM`) and `LoadNote` in `themes.rs`. Give the trait or closure signature, `LoadNote`'s home and re-export; add a test.
2.  **A2 slot, cap and surface values not decided** (770-775). The catalogue holds text roles only today; other roles arrive with Phase 0 PRs 4-11. No rule for a role added by another PR; A2 runs against an almost empty table. State the slot and cap rules and who owns the rows.
3.  **A2 clamp mechanics undefined** (777-783). Which tokens pair with each `Surface` (content or nav)? The signature takes one `RegionSet` while section 2 says content and nav. Which text and pad roles pair for hit targets? What does a clamp change, and how is it recorded?
4.  **A5 signatures unspecified** (830-843). `resolve_look(appearance, themes, account, portal, high_contrast, now_min)` and `st::look(local, portal, account, now_min)` lack `StylesFile`, font scale, reduced motion and direction; callers and tests not named; `ResolvedLook` derives `PartialEq`, so `ResolvedStyle` needs comparable `Sizes` and `Clamp`.
5.  **No Rust source for direction** (778, 891-892, 916-917). `Theme.rtl` is computed in Slint from `@tr` (`theme.slint:186-188`). Name the function that supplies `rtl` to Rust and the trigger that re-applies the look on a language change.
6.  **B1 `Shell` API only partly named; `apply_look` cannot reach it** (862-892). `bar-x`, `content-height`, `top-apps-width` missing or renamed; `overlay-x/-y/-width` as single values cannot serve +4 px flyouts and right-edge menus ("helpers" are functions; no signatures). `apply_look(t: &Theme, lk)` takes only `Theme`; setting `Shell` needs a signature change for the pop-out, share-window and desktop-call callers; do pop-outs even have `Shell`? List each overlay with its literal, its `Shell` expression and its signature.
7.  **B1 includes a visible change; 68 vs 52 unresolved** (860, 876-877, 1206). Split the Engage fix or fix the heading. `icons-only` depends on `window-width` and `auto-collapse` in Slint (`apps_store.slint:165-171`) while `bar_size` comes from Rust: who decides when auto collapse fires?
8.  **B2 mirroring scope incomplete** (903-927): `app_rail.slint`, `app_top_bar.slint`, `chat_pane_header.slint`, `composer.slint` are not touched although none reads `Theme.rtl`; the rectangle test does not cover the inside of the rail, the top bar or the header. List them or put them out of Goal 4's scope.
9.  **L3 `Shell.header-height` does not reach pop-out or call chat** (1030-1032). `ChatColumn` is used in the pop-out (`chat_window.slint:88`), split and call chat; pop-outs get only `Theme`; C8's README rule makes `Shell` shell-only. Use a `Theme` header-height role; say what slim does in the call chat.
10. **A4 share grammar given by one example** (820-828): seed letters and ranges, enum slugs, the theme split (`builtin:moss` has a colon), missing keys, "per-key fallbacks", out-of-range seeds.
11. **U2 omits chip wiring files** (1136-1152): `src/ui.rs:480` consumes `theme_chip`; the row field `theme-name`; `ThemeChipCard` (`molecules/cards.slint:223`); `row_fingerprint.rs`; `main.rs:1265` routes `theme-preview`. Add them and name the new preview command.
12. **L3 `window_state.rs` needs signatures** (1023-1025). `sidebar_width_to_save`/`_to_restore` hard-wire 320 and 220-600 (`window_state.rs:296-311`). How do the style's limits reach them, and does "the default" for save change with the list width?

### Phasing and test gaps

*   **P-1 (Major).** L1 and L4 remove "Show app names" and "Compact" before U1 provides replacements; a stable build in between has no way to set them. Move the removals into U1.
*   **P-2 (Major).** B1 is one large PR with no checkpoints; split per overlay group, or at least list each overlay.
*   **P-3 (Major).** "Mocked clock" for the 15 s trial: the seam for a `slint::Timer` (`push.rs:143`) is not defined.
*   **P-4 (Major).** Add `crates/appearance/**` to `ui-compare.yml` in A5, not U3.
*   **P-5 (Major).** L5 edits `settings_pages.slint` to move message style "(U1 places it)" before its source of truth exists.
*   **P-6 (Major).** Existing tests not listed: `ui_tests/settings.rs` (message_style "compact" at 2056, density fixture at 2124), `ui_tests/message_style.rs`, `audit_shots.rs:1119`; `ui/lists.rs:64`.

### Nits

*   "Dense lines" needs two msgid contexts (message style and list rows).
*   The `y: 60px` pane offsets (`app.slint:1213-1234`, `organisms/media.slint:161`) not explicitly in B1.
*   A3: the `backend/lists.rs` function is unnamed; the rail write-back needs a function in `appearance/src/rail.rs`, not listed.
*   C-table paths are bare names and a glob (`organisms/call_*`); no per-PR test list beyond zero difference.
*   `site/` is a directory, not a file list.
*   "Fix the stale comment" in `lib.rs` has no location or text.

## Codebase details (egm-codebase-details)

Checked and correct: `store.rs`, `ThemesFile::load_from`, `share.rs` (`check_name`, `clean_name`, `MAX_LEN`), `resolve.rs`, the stale `lib.rs` comment (10-12), `markdown::theme_chip`, `window_state.rs`, the `popout.rs` copy, `ui/settings/themes.rs`, `command.rs`, `install.rs`, `at_start.rs`, `--reset-theme`, the `list-menu`, flyouts, More and profile menus, the six `Composer` instances, `ListStore.compact`, "Show app names", the `.po` path, EGM.md paths, the C1-C7 file names and the 14 `call_*` organisms.

### Blocker

1.  **The "rail.json collapsed flag" does not exist** (801-803, 805-809, 815-818, 987-989). `RailPrefs` (`appearance/src/rail.rs:47-57`) has only `order`, `hidden`, `auto_collapse`. The manual collapse is `Apps.collapsed` (`backend/appstore/mod.rs:42`), default false, toggled in memory by `AppsCmd::RailCollapse` (`mod.rs:131-137`), never saved: icons only resets at every start. No legacy value to migrate; mapping `auto_collapse` to Icons changes behaviour; persisting Icons is new behaviour presented as "no change". L1's `ui/appstore.rs` only copies `d.collapsed` (`ui/appstore.rs:94`) from `backend/appstore/bar.rs:204`; the real change points (`backend/appstore/mod.rs`, `bar.rs`, `cmd.rs`) are not listed. The rail's own Collapse/Expand button (`apps_rail.slint:408-409`) would fight a style-owned Icons value. Rewrite the mapping against `auto_collapse` and decide the button's fate.

### Major

1.  **`&Accessibility` does not exist** (778-779). Real inputs: `AccessibilityPrefs` and the scalars `effective_font_scale`, `resolve_high_contrast`, `resolve_reduced_motion` that `Look` already carries. `RegionSet` exists (`themes.rs:203`).
2.  **`resolve_look` signature change unspecified** (832-838): 11 call sites in `resolve.rs` tests plus `backend/settings/look.rs:48`; `note_look` (`resolve.rs:172`) keys on theme only, so a style change logs as a repeat.
3.  **Direction comes from Slint** (779, 866-868, 916-917): `Theme.rtl` bound to `@tr` (`theme.slint:188`; `language.rs:9`). Bind `Shell.rtl` to `Theme.rtl` in Slint, or use `appearance::general::is_rtl(tag)` (`general.rs:47`) and rerun `look_changed` on language change (`command.rs:244-275` already does).
4.  **`apply_look` cannot set `Shell`** (840-843, 890-892, 916-917): it takes only `&Theme` and is shared by the main window, pop-out (`popout.rs:57`), share window (`share_window.rs:25`) and desktop call window (`desktop_call/window.rs:40`); once-per-run logging (`c.logged_fallbacks`) lives in `look_changed`. Set `Shell` and log in `look_changed`; keep `apply_look` for `Theme.sizes` and `Theme.layout`.
5.  **Rust `Shell.bar-size` vs Slint `icons-only`** (866-871): `rail-width: icons-only ? 52px : 68px`, `icons-only` depends on the live window width (`apps_store.slint:164-171`); Slint cannot import both ways. State how 68 and 52 both reach `rail-width` and how auto collapse works on resize.
6.  **Legacy `compact` crosses an unplanned boundary** (805-813): it lives in the engine store (`backend/lists.rs:161-176, 2252`); `backend::settings::look()` takes only the settings `Local` (`settings/prefs.rs:128`).
7.  **Files missing from the plan:** `backend/settings/prefs.rs` (`StylesFile` in `Local`, `save_styles`, `reset_look_files` like `reset_theme_files` at `:161`); `backend/settings.rs` (re-export); `ui/stores/settings_store.slint` (Look, sheet and trial state); `ui/pages/palette.slint:58` and `ui_tests/palette.rs:218` ("Reset theme" lives there, not in `command.rs`); chip path `ui.rs:474-492` → `Msg.theme-*` in `tokens/types.slint` → `ThemeChipCard` (`molecules/cards.slint:223`); `ui_tests.rs` `mod` lines for `shell`, `composer`, `popout`, `look`, `look_a11y`; L5 breaks `ui_tests/settings.rs:2050, 2124-2131` and `ui_tests/message_style.rs` (7 "compact" refs); `.po` strings at 3867 and 8343; `updater/EGM.md` and `backend/settings/EGM.md`.
8.  **Problem report goes to the wrong file** (854-856): `diag` is generic (`bundle.rs:96-100`) and has no `appearance` dependency. Follow the `mcp.txt`/`speech.txt`/`drift.txt` pattern: a `style.txt` section built at `main.rs:669-684` and `ui/settings/hooks.rs:276-279`, a README line (`bundle.rs:208-215`) and a test.
9.  **`ui-compare.yml` entry stale** (1160-1170): `crates/appearance/**` is already in the filter (`ui-compare.yml:38`, confirmed). The real change is new test processes: each picture set is its own `timeout 600 … --exact` step in two places (`:113-114`, `:190-191`); a preset parameter doubles work under the limit; file names (`style_shots.rs:9, 178`) carry no preset. Specify new test functions, steps and names.
10. **Role plumbing incomplete** (740-743, 841-849): each role also needs an assignment in the Rust→Slint conversion; Rust cannot list `SizeTokens` fields, so the catalogue test needs a stated mechanism (parse `types.slint`, or an accessor list); add a test that every role reaches the window.
11. **C8 not implementable as a property-name counter** (947-951): rule 5 counts by property name (`check-ui-layers.sh:198`); it cannot restrict `width`/`height` to "the elements the choices change". State the scoping rule.
12. **L3 sidebar plumbing** (1021-1031): `window_state.rs` constants (`:297-300`) and free functions tested directly (`:750-757`); `None`-equals-default loses a width equal to the old default when the style's default differs; clamping is already today's behaviour. Give the signature change.
13. **`ShareError` variants** (822-828): only `TooLong`, `NotATheme`, `Version`, `Name`, `Colours` (`share.rs:28-34`), each mapped to a translated sentence. New variants and the Import message are unstated.

### Nits

*   `route_theme_preview` forwards to `theme-import`; the prefix handling belongs in that arm (`themes.rs:249-265`).
*   `MAX_BYTES` is private and `theme_chip` hard-codes 800 and 200 (`markdown.rs:1317`); export and reuse constants.
*   `StylesFile` CRUD copies `ThemesFile` (`themes.rs:793-901`); `store::lenient` vs a new `load_lenient` invites confusion; `LoadNote` lives in `themes.rs:692`; `std::fs::read` vs `deferred::read_file`.
*   `sidebar.slint` has five right-anchored `PopupWindow`s; only `list-menu` is covered.
*   `chat_column.slint:85` uses `closable ? 60px : 52px`.
*   `IRONTEAMS_RESET_LOOK` has no precedent; say whether demo mode (`main.rs:865`) skips the reset.
*   Fixtures in `scripts/fixtures/ui-literals/` are one directory per case (`head/`, `base/`, `expect`).
*   Docs entries for the design and the brief line are already done; theme-engine already points to Phase 0.
*   The path filter lacks `theme_shots.rs`, `settings_shots.rs`, `src/window_state.rs` (matters for L3).
*   `AppsStore.window-width` already exists; `Shell.window-width` would be a second source.

## Style (egm-style), DetailedRange

No Blockers; 6 Major, 20 Nit. Mostly dry and direct.

1.  **Major. B1 heading overclaims** (860, 877, 1206): "no visible change" while it carries the Engage 16 px `visual-change`. Calibrate the heading; note that Phase 0 had moved this fix to its own PR.
2.  **Major. "Dense lines" names two choices** (1038, 1041, 1060 vs 1062, 1065, 1073): chat list rows (`list-dense`) and message style; enums `list_rows: Dense` and `messages: Dense` collide; line 818 adds "Dense messages" and "Compact" without saying which of the two old Compacts. Distinct on-screen names, one code name each.
3.  **Major. Screenshot exception list outruns the plan** (1203-1207): L1 (removes "Show app names"), L4 (removes "Compact") and L5 (renames to "Dense lines") change `settings_shots` and possibly `settings-appearance`/`more-menu`; they are not in the exception list.
4.  **Major. Unnamed size budget** (1208): no number, base or owner; whether Phase 0's `BASE_BYTES`/5% still applies or is reset is unclear; Track C adds about as many literals as Phase 0.
5.  **Major. C8 file set** (945-951 vs 503-506): "token-clean files only" vs "the files this release touches"; what happens to token-clean files that already hold `border-width` literals.
6.  **Major. `reset` ambiguous** (801): `Some(Classic)` or `None` (which derives from legacy and can be non-Classic)? `--reset-look` and "Back to default" depend on it.
7.  **Nit.** "Each `### PR` heading" — PR headings are `####`; C1-C7 are table rows (737).
8.  **Nit.** "Line numbers are at `bd75a1d3`" — the range cites no lines (739).
9.  **Nit.** "The main session is told when A2 merges" — no actor; why the baseline PRs matter is not said in the range; "Phase 0 PR 3 (merged)" without a PR number (740-746).
10. **Nit.** `Surface` used for the enum and its members; `floating` undefined in the range (774-775).
11. **Nit.** "Both directions" means languages in most places and drag direction at 921.
12. **Nit.** `StyleFlags` (four fields) vs `LayoutFlags` (two): say that `list_rows` and `messages` take other routes (998, 1014-1015 vs 782-783).
13. **Nit.** "Look chip", `style_chip`, "style line", `look-*` acting on `StylesFile`: one Conventions line "code says style, screen says Look" (1097-1103, 1139-1148).
14. **Nit.** "Cancel" is tested but no Cancel control exists (1103, 1131).
15. **Nit.** "Two orders selected by `if` … drawn once": say only one branch is instantiated (906-908).
16. **Nit.** "The same named values the hit tests use" names none; "the numbers the hit tests used to repeat": `app.slint` or `ui_tests`? (884-885, 896).
17. **Nit.** C7's 479: all five kinds or only the three swept? (943).
18. **Nit.** "Resolver over every combination and theme" broader than the A2 tests (1198-1200).
19. **Nit.** `composer` and `popout` tests listed as "modified" but created; `shell`, `look` not marked new (1201-1202).
20. **Nit.** The brief line (1184-1186) is already done.
21. **Nit.** The design lists itself with a filler description (1174-1175).
22. **Nit.** "Never on the developer machine" repeated (1195-1197 and 737-738).
23. **Nit.** "The switch goes" → "is removed"; "its third option reads 'Dense lines'" → renamed from "Compact" until U1; "More apps" vs "View more apps" (970, 983, 1065-1066).
24. **Nit.** Log level for clamps and fallbacks unstated (841-842).
25. **Nit.** "The flags a plain start allows": name the check in `at_start.rs` (1120-1121).
26. **Nit.** "Reviewed for gender agreement": who? (1124-1125).
