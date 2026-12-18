# Stage 5: Initial Zoom Out Review: `docs/designs/ui-presets-phase0.md`

*   **Date:** 2026-12-17
*   **Target:** `docs/designs/ui-presets-phase0.md`, lines 1-712
*   **GoldfishContext:** `docs/egm/concepts_brief_ui_presets.md`, `docs/designs/theme-engine.md`,
    `crates/ironteams/ui/README.md`, `.claude/audits/ui-2026-12-17/report.md`
*   **Reviewers:** `egm-zoom-out` (zoom-out-standard), `egm-inventive-catalyst` (REVIEW). Both
    completed.

## Part A: Zoom Out (egm-zoom-out)

**Verdict:** Approve with changes. No Blockers. The objective and motivation are clear and the
design attacks the root cause. 6 Major, 5 Nit.

### Z1 (Major): Existing size tokens are not reconciled

`Space` is removed because "two spacing systems would otherwise remain", but three more sources
are not mentioned after line 34:

-   `Theme.radius` (`theme.slint:178`), runtime `in-out`, 24 readers in 17 files, several in sweep
    areas (`composer.slint`, `message_row.slint`, `dictation.slint`, `voice_recorder.slint`,
    molecules `dial_keys`, `drop_zone`, `loop_editor`).
-   `Theme.font-body/small/title/heading` (`theme.slint:191-194`), about 120 readers.
-   `SettingsMetrics` (`molecules/settings_kit.slint:27-41`): already a role global for Settings
    (`section-gap`, `row-pad-x`, `row-pad-y`, `row-min`, `control-gap`, `radius: 8px`), built on
    `Space`, exported at `app.slint:96`, read by `src/ui_tests/settings_layout.rs:164, 480`.

PR 9's planned `pad_settings_section` and `gap_settings_row` duplicate `SettingsMetrics`. After
Phase 0 the app would have `Metrics`, `SettingsMetrics`, `Theme.radius` and `Theme.font-*`.
**Fix:** state the fate of each: `Theme.radius` readers move to roles and the property is
deleted; `Theme.font-*` become aliases of text roles; `SettingsMetrics` aliases `Metrics` roles so
the kit and `settings_layout.rs` do not change; only `Space` is deleted.

### Z2 (Major): A separate `Metrics` global breaks the pattern, and the pop-out/share claim is wrong

`apply_look(t: &Theme<'_>, lk: &Look)` (`push.rs:110`) takes the `Theme` global; all callers pass
`&x.global::<Theme>()` (`push.rs:164`, `popout.rs:57, 503`, `share_window.rs:25, 66`). A separate
`Metrics` global needs a new signature and 5 call-site changes; `popout.rs` and `share_window.rs`
are missing from PR 2. `theme-engine.md:418` says non-colour properties "stay in `Theme` only".
**Fix:** put the roles on `Theme` (`in-out property <MetricTokens> metrics` plus aliases), or
justify a separate global, add the two files to PR 2 and add `Metrics` to rule 4 of
`check-ui-layers.sh`.

### Z3 (Major): The Rust `ShellSpec`/`Edge` model is YAGNI for Phase 0

Phase 0 has one value; `Edge::End` is never built. Rail widths and icons-only logic already live
in `AppsStore.rail-width` (`apps_store.slint:170-171`); top bar height is a constant. Readers depend
only on `Shell` outputs, so Release 3 can add a Rust input later without touching them.
**Fix:** Slint-only `Shell` (`rail-at-right: Theme.rtl`, `rail-width` from `AppsStore`,
`content-x`, `content-y`, `banner-height`). This also drops the 18-reader `rail-width` migration in
PR 10.

### Z4 (Major): The shell problem is partly misread; mirroring scope breaks CUJ 2

-   The 52 and 46 in the More-menu click test (`app.slint:697-699`) are the More menu's own offset
    from the right edge and top (`topbar.slint:480-481`), not the rail or top bar. Replacing them
    with `Shell` values breaks the test at rail width 68. The profile menu test (`app.slint:692`)
    uses the same 46.
-   Rail flyouts in `organisms/apps_rail.slint:289, 327, 360` use `x: AppsStore.rail-width + 4px`
    and would still open from the left in Arabic.
-   Top-bar popups (More menu, profile menu, search dropdown at `app.slint:1730`) are outside the
    mirroring scope, so CUJ 2 ("nothing opens off screen") cannot hold.

**Fix:** drop 52/46 from Goal 7 and PR 10; define the shell boundary (rail + content, with or
without the top bar) and list top-bar popups as in or out; add the `apps_rail` flyouts to PR 11.

### Z5 (Major): Role rules contradict each other; no path for presets to fill 80-120 roles

"One kind of element wherever it appears" clashes with "exact number used today" where one kind
has different values today (audit M10: menu radius 6 or 8, rows 30/32/34/36/44; C15: section
headers 32/12 and 30/13, four left edges). Roles will split along today's inconsistencies and
become renamed literals; "share a role only when a preset should change them together" cannot be
applied without a preset model. **Fix:** state the Release 2 bridge: `classic` is a literal set
(like theme-engine's `literal` palettes), other presets are derived in Rust from a few seeds
(brief 8.1); group by element kind and name divergent values as explicit split roles listed for a
Release 2 `visual-change` merge; run the sweep after the fix waves' consolidation (M10, C15).

### Z6 (Major): "Never compute with a role" contradicts the text-size plan

Line 244 keeps `* Theme.font-scale`; atoms have 34 such expressions in 12 files
(`atoms/menu.slint:131, 145`). PR 3 would break the rule at once. Arithmetic on a global property
does not trigger inlining (`ui/README.md:37-51`), and no check enforces the rule. **Fix:** drop
the rule, narrow it to "no ternaries/branches on roles", or push pre-scaled text values.

### Z7 (Nit, arguably Major): Screenshot set does not reuse the Arabic scenes

`src/ui_tests/audit_shots.rs` already has a scene table with Arabic redraws at 1280x800
(`scene(name, ar, setup)` at `:771`, `scenes()` at `:779`), right-to-left fixtures, chat list,
message menu, calls and Settings. **Fix:** `style_shots` takes a named subset of
`audit_shots::scenes()` (made `pub(super)`) and adds light/dark.

### Z8 (Nit): Overlapping ratchet mechanisms

`--update` can raise counts, so "never up" depends on review. If `--update` only lowered counts,
`token-clean.txt` would be near redundant. `rule3_areas` already shows the pattern for areas
(`rule5_areas`). `crates/ironteams/ui/**` is already in ui-compare `paths` (line 30).

### Z9 (Nit): Each role is written in six or seven places

Field, `classic()`, unit-test table, `types.slint`, `metrics.slint` default, alias, `ui_metrics`.
The UI defaults test already pins Slint to `classic()`; drop the extra Rust test table.

### Z10 (Nit): Answered open question; one file in two PRs

The call-screen question is answered by the plan (no call files in PRs 3-9).
`molecules/settings_kit.slint` is in PR 4 (`molecules/*`) and PR 9.

### Z11 (Nit): Technical Plan dips into implementation detail

Exact Slint expressions and `app.slint` line numbers (lines 267-268, 274-275, 650-651, 678) will
drift when wave 1 edits `app.slint`. State rules in the Technical Plan; leave expressions and
lines to the detailed plan.

## Part B: Inventive Catalyst (egm-inventive-catalyst)

**Verdict:** four false compromises (Major), two minor (Nit). Not reported as false: the
Rust/Slint split by change frequency (Alternatives F/G) and exact-value role tokens over step
scales (Alternatives D/E).

### I1 (Major): The text-size trade-off rests on a false premise

The design says about 1,150 literal `font-size` values do not follow `Theme.font-scale`.
Grep `font-size:\s*[0-9.]+px\s*\*\s*Theme\.font-scale`: **1,126 matches in 139 files**; plain
`font-size: Npx;` only **10 in 8 files**. Consequences: (a) keeping the multiplication means about
1,126 sites of `Metrics.text-x * Theme.font-scale`, against the no-arithmetic rule; (b) read
literally, "expressions are not counted" lets every `13px * Theme.font-scale` escape the ratchet;
(c) the constant-folding risk does not apply to font sizes (already non-constant); it is limited
to about 2,200 radius, padding, spacing and shadow sites, which the atoms measurement should report
separately. **Fix:** `ui_metrics` pushes text roles pre-multiplied by `font_scale` (same f32 math,
identical pixels); components read `Metrics.text-*` with no arithmetic; the ~10 unscaled sites get
unscaled roles; the ratchet counts any `Npx` inside a value expression. Costs: defaults test at
scale 1.0; a role cannot mix scaled and unscaled sites; `v` rewritten on each scale change.

### I2 (Major): "The global never holds the window size" is a false either/or

`AppsStore.window-width` is already a global fed by the window without Rust (`app.slint:174-175`,
`changed width => AppsStore.window-width = root.width`). The design instead repeats the rail-side
ternary in 11 overlays, the call window, the side panel and CallMini, and the width arithmetic in
`list-width`/`chat-room`. The rail flyouts (`apps_rail.slint:289, 327, 360`) are not in PR 11.
**Fix:** `Shell` takes window width/height from `app.slint` and exports `content-x`,
`content-width`, `content-height` and `pure function beside-rail(w)`. Mirroring becomes one edit in
`shell_store.slint`. Costs: no feedback from `Shell` outputs into window size.

### I3 (Major): Guards landing early break the open fix branches

`ci.yml:66` runs `check-ui-layers.sh` on every PR and `fix/**` push. All 7 `fix/ui-*` branches are
open; wave 1's `atoms/tooltip.slint:151, 155` has `border-radius: 4px` and
`drop-shadow-blur: 8px`. Once PR 1 is in `dev`, wave 1 fails CI. A shared `literal-baseline.txt`
becomes a conflict hotspot across 7 waves and 9 sweep PRs, and wave growth eats the 5% budget.
**Fix:** (a) compare per-file counts with `git merge-base` instead of a committed baseline (no
"must update" rule; regrowth still impossible); (b) run the literal and size gates report-only
until the waves merge, record `generated-size.txt` and switch to failing in the first sweep PR.

### I4 (Major): Each role is hand-copied into about five places

Unlike theme-engine's fixed 49 `Tokens`, roles grow open-ended. **Fix:** one X-macro list in
`crates/appearance` (name, kind, classic value) generates the struct, `classic()` and a `NAMES`
table (precedent: `Tokens::NAMES`/`get`/`set`); `push.rs` uses it; a golden-file test renders the
Slint struct and global and compares with checked-in files (env flag to rewrite). Costs: macro
readability, regenerate on change.

### I5 (Nit): Overview and Goal 2 settle a question the brief left open

"A preset in Release 2 is a set of token values" pre-decides brief Decision 4 (seeds vs knobs).
**Fix:** declare `Metrics` the resolved output and `classic()` the literal baseline; record each
role's kind and step when created so a later `derive(seeds)` needs no second sweep.

### I6 (Nit): "Stop and revise" has no named fallback

**Fix:** write the fallback now: icon geometry stays `px-ok`; measure radius/padding growth
separately from text; take a second, larger sample (`message_row.slint`) before PR 4.

### Outside this lens

-   `Theme.radius` (24 readers) and `SettingsMetrics` (29 references, depends on `Space`, which
    PR 9 deletes) are not mentioned (same as Z1).
-   `theme.slint:186-188` is cited for "Slint does not mirror"; the comment is at line 188.

## Action taken during the review

PR 1 was already delegated to another session. It was told to keep the new gates report-only,
compare against the merge base, reuse `audit_shots` scenes, and to hold PR 2 until the review ends.
