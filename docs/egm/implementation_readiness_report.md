# Stage 9: Implementation Readiness Test: `docs/designs/ui-presets-phase0.md` (DetailedRange 487-712)

*   **Date:** 2026-12-17
*   **Mode:** uninterrupted, single pass
*   **Reviewers:** `egm-implementation-readiness`, `egm-codebase-details`
    (implementation-readiness-standard), `egm-style`. All completed.
*   **Verdict:** not ready. 3 distinct Blockers after deduplication.

## Part A: Implementation readiness (egm-implementation-readiness)

**Verdict: not ready.** 1 Blocker, 11 Majors, 7 Nits (earlier findings not repeated).

- **R-B1 (Blocker)** `Shell` ↔ `AppsStore` wiring cannot compile (604-607, 656-657): `AppsStore.rail-width` aliasing `Shell.rail-width` while `Shell` reads `icons-only` from `AppsStore` needs recursive imports, which Slint rejects; `AppsStore.rail-width` is an `in property` with its own binding (`apps_store.slint:171`). Pick one direction (e.g. `shell_store.slint` imports `AppsStore`); drop `in-out icons-only`; say whether `AppsStore.rail-width` stays.
- **R-M1** `app.slint` missing from PR 2 and PR 9: Rust sees only globals/types exported from `app.slint` (`:93-159`); PR 9 deleting `space.slint` breaks `app.slint:97`; exported `Edge` also clashes as `crate::Edge`.
- **R-M2** `apply_look` callers (`popout.rs:57, 503`, `share_window.rs:25, 66`) and the new signature are not given.
- **R-M3** `style_shots.rs` not actionable: `theme_shots.rs` helpers are private (only `color`, `message` are `pub(super)`); it has no Arabic switch, rail collapse, More menu, side call panel, Settings › Appearance, Flat, previews-off or toolbar; `audit_shots.rs` has most (`lang` closure 1687-1692, `TopBarStore.set_more_open` 1106, settings pages 1632, `ar` scenes) but private. No scene/state table; Arabic PNG names not fixed. "No real names" (506) vs `theme_shots` fixtures that use a real person's name (`theme_shots.rs:73, 168, 187`).
- **R-M4** PR 10 has no overlay list: `app.slint:1631-1725` holds 6 elements (Teams 1630, Later 1643, Engage 1651, AppsHost 1667, Settings 1681, full-width search scrim 1721), not 11; `SearchDropdown y: 44px` (1731) unaddressed; Engage `width: root.width - 68px` (1655) would leave a 16px gap.
- **R-M5** Rail/area restructure underspecified: inside `VerticalLayout` (762) under `JoinBanner` (771); needs `vertical-stretch`, rail height, area `x`/`width`, keep `area` id (read at 799-800).
- **R-M6** Rust readers of `AppsStore.rail-width` missing: `app_bar.rs:323-359`, `appstore.rs:298-302` (`get_rail_width()`), `app_bar.rs:38` (`x < 68.`).
- **R-M7** Files owned twice or not at all: PR 8's "atoms left after the waves" cannot exist after PR 3; `settings_kit.slint` in PR 4 and PR 9; PR 9 omits `organisms/theme_editor.slint`; no rule for files the waves add or rename.
- **R-M8** PR 2's role list undefined ("roles needed by PR 3") and contradicts line 201.
- **R-M9** Rule 5 grammar and self-test missing: ternaries, `states`/`animate`, `/* */` comments, several declarations per line, fractional px, columns for `spacing` and `drop-shadow-offset-*`, baseline path base, folder matching in `token-clean.txt`; no fixture cases, no check that first totals match the table.
- **R-M10** Size gate first run, file format, which `app.rs` (largest under `target/debug/build`), and PR 3's extrapolation method are unstated.
- **R-M11** Verification gaps: no UI test of `Shell` values (PR 10) or Arabic rail/overlay positions (PR 11); "English must show zero difference" in PR 11 is unenforced once `visual-change` is set (`ui-compare.yml:199-209`).
- Nits: `compare-shots.sh` has no prefix filter (drop the entry); path entries redundant; derives for `ShellSpec`/`Edge` (`Copy`); stale `crates/appearance/EGM.md:4` and EGM.md files for settings; Docs not assigned to a PR; Engage note misplaced; `style_shots` ~60 pictures vs the 600 s per-test timeout (`ui-compare.yml:93-94`).
- Already raised and still blocking: D-M11 (no role catalogue breaks the zero-decision rule in PRs 3-9).

## Part B: Codebase details (egm-codebase-details)

**Verdict: not ready.** 2 Blockers, 6 Majors, 10 Nits.

- **C-B1 (Blocker)** PR 2 and PR 9 must edit `app.slint`: Rust sees only exports at `app.slint:93-97`; PR 2 needs `Metrics`, `Shell`, `MetricTokens`, `ShellSpecUi`, `Edge` exported; PR 9 deleting `space.slint` breaks `app.slint:97`.
- **C-B2 (Blocker)** PR 10 import cycle: `apps_store.slint` ↔ `shell_store.slint`; Slint 1.19 raises `Recursive import` (`i-slint-compiler-1.19.0/typeloader.rs:1623`); PR 2's `in-out icons-only` has no writer. Pick one direction: `Shell` imports `AppsStore` and binds `icons-only`, no alias, all readers move in PR 10; or move `rail-collapsed`, `auto-collapse`, `window-width`, `narrow-width` (`apps_store.slint:153, 167-170`) into `Shell`.
- **C-M1** `popout.rs` and `share_window.rs` must change (calls at `push.rs:164`, `popout.rs:57, 503`, `share_window.rs:25, 66`); reuse the generic-window pattern of `loop_compose::install_local<C>` (`loop_compose.rs:254-258`); extend `look_reaches_an_open_popout` (`ui_tests/settings.rs:1811-1826`) to check `Metrics.v`.
- **C-M2** `style_shots` cannot reuse private `theme_shots` helpers (`chat`, `messages`, `open_chat`, `in_call`, `calendar_day`, `warm_up`); name the state sources: `AppsStore.set_rail_collapsed(true)` (`app_bar.rs:356`), `SettingsStore.set_message_style` (`message_style.rs:16`), `language::apply` (`settings_shots.rs:132-137`), `audit_shots::look()`/`reset()`/`scenes()` (`audit_shots.rs:527-626, 771-779`). Settings › Appearance is already drawn by `settings_shots` (`:139-180`).
- **C-M3** PR 10: decide keep/remove of the alias; list `ui_tests/appstore.rs:298-302` and `app_bar.rs:323-359` (`get_rail_width()`).
- **C-M4** Sweep overlaps and gaps: `settings_kit.slint` in PR 4 and 9; `settings_widgets.slint` (~32 literals) in PR 4; 7 call molecules (~57 literals) swept while call organisms are not; PR 8 atom remainder impossible; PR 9 omits `organisms/theme_editor.slint` (~55 literals, imported by `pages/settings.slint:25`).
- **C-M5** PR 2's roles depend on atoms the waves are rewriting (wave 1 owns `widgets`, `chip`, `check`, `button`, `field`, `avatar`, new `tooltip`, `focus_ring`; wave 2 owns `menu.slint`). Ship PR 2 with no roles (or one seed) or wait for the waves.
- **C-M6** No test cases for rule 5 (78 ternary-literal sites in 29 files, e.g. `cond ? 4px : 6px`; `0px`; `self.height / 2`; comments; reasonless `px-ok`; multi-property lines like `app.slint:1745`; `ui/tokens/`; new/deleted files; `--update` idempotence; no script test harness exists) or for shell positions; precedent `ui_tests/themes.rs:520-559` (`right_to_left_mirrors_the_preview`) compares rectangles after `Theme.set_rtl(true)`.
- Nits: drop the conditional `compare-shots.sh` entry; `crates/ironteams/src/ui_tests.rs` path; use `ui_tests::new_window()` (`ui_tests.rs:134`); `ShellSpec`/`Edge` derives; `HorizontalLayout` spans 773-~862; Engage width `:1655`; README/design entries are stale "Create/Modify"; `src/ui/settings/**` path redundant; log place and set name; `generated-size.txt` bootstrap from existing `dev` runs; reuse `ThemePreview`'s `pure function mirror(x, w, total)` (`theme_editor.slint:286-289`); README rules numbering vs script rules; stale EGM.md files (`src/ui/settings/EGM.md:25`, `src/ui/EGM.md:160`, `crates/appearance/EGM.md`).
- Confirmed: 7 `fix/ui-*` branches; `theme_shots` ignored and `IRONTEAMS_SHOTS_DIR`; `mod theme_shots` at `ui_tests.rs:98`; stale `lib.rs:10-12`; `Look`/`look()`; `ui_tokens`/`apply_look`/`look_changed`; `popout_apply_look`; line refs; CI size step; atoms 18, molecules 41; no Rust reads `Space`.

## Part C: Style on the plan (egm-style)

No Blockers, 3 Majors.

- **P-M1** Line references (`app.slint:1631-1725, 1745, 1751, 1803, 1652, 697-699, 773-780, 576-580, 805`, `apps_store.slint:171`, `lib.rs:10-12`, `theme-engine.md:178-179, 188-189`) and file counts (628, 629, 632) have no commit anchor; the waves will move them. Add "measured at commit X, re-checked at PR start" or name elements instead.
- **P-M2** "A value cannot change by accident" (563-564) overstates: say "a change fails until the table is updated".
- **P-M3** "Each heading below is one PR" (489) vs "PRs 3-9" sharing a heading and "Docs"/"Verification Plan" not being PRs; "Steps" vs "PR" mixed.
- Nits: `compare-shots.sh` entry hedges itself (519-522); `generated-size.txt` first-run behaviour unstated (540-549); "debug log of the applied set" vague (587-589); "shapes" loose (621); extrapolation formula missing (628); "built or tested only in CI" (492-493); PR 11 heading lists an unchanged file (681).
