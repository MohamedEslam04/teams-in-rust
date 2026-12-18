# Goldfish Annotated Review Report

**Status: resolved** (2026-12-18): 26 fixes applied, M2/M3/M4 decided by the author, 2 contests kept; re-audit in [reaudit_report_ui_presets_release2.md](reaudit_report_ui_presets_release2.md).

**Target:** `docs/designs/ui-presets-release2.md` (full file)
**Findings list:** [consolidated_review_report_ui_presets_release2.md](consolidated_review_report_ui_presets_release2.md)
(IDs below match it; reviewer personas and stage sources are in its traceability matrix.)

Summary: 28 findings (8 Blocker, 20 Major) → **26 PROPOSE FIX, 0 ESCALATE, 2 CONTEST (partial)**;
Nits DECLINED except those folded into the fixes below. Three fixes reverse decisions the author
took on 2026-12-18 and need the author's choice before they are applied: **M2, M3, M4**.

## Prioritized Findings & AI Suggestions

### [R1] [`egm-design`, `egm-zoom-out`, `egm-style`] - Severity: Blocker
*   **Affected Scope:** Goals 2, 6, 10; Technical Plan §2 steps 4-5 and tests
*   **Discrepancy:** Classic cannot be exact under the 11 px floor (scale 0.75), the max-scale hit
    target, step 4 and the 3:1 border check (Classic's own themes fail them).
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Justification:*** Verified (`prefs.rs` min scale 0.75; `tokens.rs` surface/border colours).
*   ***Proposed Edit:*** §2: "Clamps and step 4 apply only to roles whose value differs from Classic";
    hit-target clamp at the **minimum** font scale; new test
    `resolve_style(Classic, every theme, min/max scale, both directions) == ROLES.classic`; Goal 10's
    3:1 check applies to values a preset changes; Classic's own border contrast is a theme-axis
    limit, stated in Limits and Non-Goals.

### [R2] [`egm-design`, `egm-inventive-catalyst`, `egm-style`] - Severity: Blocker
*   **Affected Scope:** §3 "What moves to `Shell`"; PR B2; Alternatives
*   **Discrepancy:** Two `HorizontalLayout` orders under `if Shell.rtl` duplicate the largest subtree
    and rebuild it on a live language switch; contradicts Alternative K.
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Proposed Edit:*** One tree: list, dividers, conversation and split are placed by `x`/`width`
    bindings from `Shell` (`list-x`, `conversation-x`, …), the same values overlays read. New
    Alternative V "Two layout orders under `if`" and W "`FlexboxLayout` row-reverse" (unverified on
    Slint 1.19's software renderer), both rejected with reasons. B2 test counts sub-components before
    and after.

### [R3] [`egm-design`, `egm-structural`] - Severity: Blocker
*   **Discrepancy:** No Risks & Mitigations, Limits or Supersedes.
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Proposed Edit:*** Add "Risks and Mitigations" (root layout rewrite; trial leaking across
    windows; a wrong clamp affecting every style; build growth over budget; per-account rows),
    "Limits" (50 custom styles, `styles.json` read cap, share cap 300 chars / 1,200 bytes, Classic's
    own border contrast, pictures at 1280x800 and 100% text), and "Supersedes" (theme-engine
    Non-Goal on layout/density/message style; Phase 0's Release 2/3 split and shell bullet; the
    brief's phasing).

### [R4] [`egm-implementation-readiness`, `egm-comprehension`, `egm-structural`] - Severity: Blocker
*   **Discrepancy:** No numbers for slim header/top band, list widths, `top-apps`, floating margin,
    row sizes.
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Proposed Edit:*** A "Starting values" table in §4 (confirmed on the pictures): header tall 60 /
    slim 44; top band 48 (no slim top band: "header: slim" changes the chat header only); list
    Narrow 260 (220-360), Medium 320 (220-600, today), Wide 400 (300-600); top-apps = entries × 40 px
    up to 40% of the top bar; floating margin 12 px, radius = card radius, elevation = menu
    elevation; rows Lines 40/56 (today), Cards 64 with 6 px margin and 32 px avatar.

### [R5] [`egm-implementation-readiness`, `egm-codebase-details`] - Severity: Blocker
*   **Discrepancy:** No path for an unsaved trial into `look()`; no Slint data contract for U1.
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Proposed Edit:*** `backend/settings` `Local` gains `styles: StylesFile` and
    `style_trial: Option<StyleChoice>`; `look()` uses the trial when set; `look_changed` and its
    equality are reused, so every window (pop-out, share, desktop call) gets the trial the normal
    way. `SettingsStore` gains `look-tiles: [LookTile]`, `look-status`, `look-changed`,
    `look-values: [LookRow]`, `look-trial-seconds`, `look-ignored-keys`, `look-suggest-theme`.
    Commands are `look-set` with `key=value` (the share-line keys of R8). Files added to U1.

### [R6] [`egm-design`, `egm-implementation-readiness`, `egm-codebase-details`] - Severity: Blocker
*   **Discrepancy:** No golden mechanism in CI.
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Proposed Edit:*** "Goldens" = base vs head after the first `visual-change` landing (no store).
    U3 adds `style_calm_light_to_png` and `style_calm_dark_to_png`, file names
    `style-calm-<screen>-1280x800[-ar]-<mode>.png`, and two steps in each of the two places in
    `ui-compare.yml`; the 12 screens are listed.

### [R7] [`egm-codebase-details`, `egm-design`] - Severity: Blocker
*   **Discrepancy:** "rail.json collapsed" does not exist; collapse is in memory and resets.
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Proposed Edit:*** Legacy `app_bar` = `Side`; no `rail.json` write-back; the rail's
    Collapse/Expand button stays a session toggle on top of the style (as today); auto collapse stays
    in `rail.json` and Slint. "Show app names" becomes the app bar choice in U1. A persisted "Icons"
    value is stated as new behaviour. Files `backend/appstore/{mod,bar,cmd}.rs` added to L1.

### [R8] [`egm-zoom-out` (Stage 8), `egm-comprehension`, `egm-structural`, `egm-style`, `egm-codebase-details`] - Severity: Blocker
*   **Discrepancy:** Two grammars in the share line; `:` in `builtin:moss`.
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Proposed Edit:*** `ironteams-style:1:<name>:<k=v;…>`; a key table (`sh`, `sp`, `ed`, `mo`,
    `nz`, `ab`, `mb`, `lw`, `hd`, `lr`, `ms`, `th`) with values; a missing key takes Classic's
    value; an out-of-range or unknown value falls back to Classic and is listed; `th` is a built-in
    slug without `builtin:`; names may not contain `:` (`check_name` refuses it); new `ShareError`
    variants `NotAStyle` and `BadKeys` with one sentence each; cap 300 because the longest valid line
    with a 40-character name is about 140.

### [M1] - Severity: Major — PROPOSE FIX
Resolver takes no window size (fix Terms, Goal 2); Slint computes the list max as
`min(list-max, window - bar - 480)` and keeps `icons-only`; `Shell.rtl` is bound to `Theme.rtl` in
Slint; Rust sends only the choices; `Shell` is set in `look_changed`; drop `bar_edge = end` and the
Rust mirror test (the Slint rectangle test stays).

### [M2] - Severity: Major — PROPOSE FIX (**reverses an author decision**)
Chat list rows in the style become `Lines | Cards`; today's per-account "compact" stays where it is.
Removes the active-account migration, the `backend/lists.rs` change and write-back, L4's "Compact"
removal and the Dense name clash. **Needs the author's choice.**

### [M3] - Severity: Major — PROPOSE FIX (**changes the agreed order**)
Split U1 into U1a (trial engine, Keep/Revert, recovery, Classic tile) and U1b (Customize sheet);
each layout PR adds its own control and removes the old one in the same PR; Calm waits only on its
seeds and its screens' sweep; B2 and C7 do not block Calm; U2 after Calm. **Needs the author's
choice.**

### [M4] - Severity: Major — PROPOSE FIX (**reverses an author decision**)
Seeds become shape, spacing, edges (`Mixed | Lines`), motion, plus `normalize`; `type_ratio`,
`weight`, `Shadows` and `Tonal` are added with the first preset that needs them (the keyed share line
ignores unknown keys). Matrix 3,240 → 180 combinations (5 × 3 × 2 × 3 × 2). **Needs the author's
choice.**

### [M5] — PROPOSE FIX
Conventions list four edits per role; the catalogue test parses `types.slint` for field names and
compares them with `ROLES`; a second test sets each role to a sentinel through `apply_look` and reads
it back from the window; slot rule = nearest step (round half up); cap = half of the role's
element height role where one exists; rows are added by whoever adds the role.

### [M6] — PROPOSE FIX
A1 extracts only `read_object_or_bad(path) -> (Option<Map>, LoadNote)` into `store.rs` (reusing
`deferred::read_file`); `LoadNote` moves there and is re-exported from `themes.rs`; A1 merges into
A3; custom-list CRUD stays per file (themes check built-in theme names).

### [M7] — PROPOSE FIX
Floating = an in-flow card (margin, radius, elevation on a child); no overlay, no extra padding;
the jump bar, typing indicator, select bar and out-of-office notice keep their order above it.

### [M8] — PROPOSE FIX
"Customize" closes Settings and opens the sheet over the chat view; the trial bar sits under the
top bar at the logical start, above overlays (z above Settings).

### [M9] — PROPOSE FIX
With M4, Edges is `Mixed | Lines`: line roles for cards, bubbles, menus, dialogs, the message box
and list cards only. C8 counts `border-width` in token-clean files and `width`/`height` only in a
listed file set (`chat_pane_header`, `chat_column`, `sidebar` rows, `app_rail`, `composer`).

### [M10] — PROPOSE FIX
Budget stays Phase 0's (`BASE_BYTES`, 5%); C1, B1 and L2 measure; a PR over budget raises it in
`ci.yml` with the reason; the ceiling and Phase 0's +5.5% projection go in Risks.

### [M11] — PROPOSE FIX
Clamp only the derived `list-width`; `sidebar_width_to_save(width, default)` and
`_to_restore(saved, min, max)` take the style's values; save `None` only when equal to the current
style's default; the divider's accessible min/max/step read `Shell`.

### [M12] — PROPOSE FIX
Join-banner offset stays per overlay (only the apps host adds it); audit O21 → Non-Goal; Goal 4
scoped to the shell; B2 lists `app_rail.slint`, `app_top_bar.slint` (row order) and states that
`chat_pane_header`/`composer` contents are out of scope.

### [M13] — PROPOSE FIX
Add the missing files with rationale: `backend/settings/prefs.rs`, `backend/settings.rs`,
`ui/stores/settings_store.slint`, `ui/pages/palette.slint`, `ui_tests/palette.rs`, the chip path
(`ui.rs`, `tokens/types.slint` `Msg` fields, `molecules/cards.slint`, `row_fingerprint.rs`,
`main.rs` route `style-preview`), `ui_tests.rs` mod lines, `ui_tests/settings.rs`,
`ui_tests/message_style.rs`, `audit_shots.rs`, the two `.po` strings, `updater/EGM.md`,
`backend/settings/EGM.md`; problem report as a `style.txt` section (`main.rs`, `ui/settings/hooks.rs`,
`diag/src/bundle.rs` README line and test).

### [M14] — PROPOSE FIX
Header heights are `Theme` size roles (`size-header-pane`, `size-header-column`, each with a slim
value); the call chat keeps its header (slim does not apply).

### [M15] — PROPOSE FIX
Terms: "Look" (screen) = "style" (code) = `ResolvedStyle` (resolved value); "Reset look" everywhere;
"bar" qualified each time; the future "Dense" preset renamed "Snug".

### [M16] — PROPOSE FIX
Calibrate "pixel-identical" to the drawn pictures; move the Engage fix to its own PR "E" (outside B1);
exception list gains L1, L4, L5 Settings pictures; "microseconds"/"once per window" → "not
measured"; pop-out fallback → "likely (unverified)"; side panel and folding → "deferred".

### [M17] — PROPOSE FIX
Under High contrast, Edges shows one sentence ("High contrast always draws lines") instead of the
picker; under Reduce motion, Motion shows "Animations are off in Accessibility". No pipeline.

### [M18] — PROPOSE FIX
`resolve_look(…, styles: &StylesFile, trial: Option<&StyleChoice>, font_scale, reduced_motion)`;
`resolve_style(def, changes, regions: &RegionSet, kind, font_scale, high_contrast, reduced_motion)`;
callers listed; `ResolvedStyle: PartialEq` with integer pixel values (no floats); `note_look` keys
on theme and style ids.

### [M19] — PROPOSE FIX
Reasons link the Decisions list and the brief's decision block; B, I, N state their trade-off;
Decisions gain one line each for the side sheet and "More apps".

### [M20] — PROPOSE FIX
Fix the two pointers; a "Terms from earlier designs" paragraph (main session, UI waves, audit,
`visual-change`, `*_shots`, token-clean, `px-ok`, rule 5, the five Phase 0 kinds); PR ids defined
before NFRs.

### [S7 design M9 / S9 readiness P-4] - Severity: Major — CONTEST
"Add `crates/appearance/**` to `ui-compare.yml`": already present at `.github/workflows/ui-compare.yml:38`
(a file the reviewers could read). Fix instead: remove the stale U3 entry.

### [S5 inventive 2 / S5 zoom 2 option] - Severity: Major — CONTEST (partial)
"Generate `SizeTokens` from Rust": the merged Phase 0 convention (`ui-presets-phase0.md`, Technical
Plan §1, "a new role is three edits in two files") keeps Slint as the source; M5 covers the cost.

### Nits — DECLINE, except those folded into the fixes above
(Motion has five durations; "Composer used 6 times"; colloquial wording; drop "Rejected by
author:" prefixes; C-table full paths; `site/` file list; done doc entries; demo-mode reset;
sidebar popups; log level — folded into the edit pass where they touch a fixed section.)
