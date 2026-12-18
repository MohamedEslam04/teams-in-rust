# Consolidated review — UI style presets, the Look release

*   **Target:** `docs/designs/ui-presets-release2.md` (1,215 lines; FeatureRange 1-732,
    DetailedRange 733-1215)
*   **Mode:** uninterrupted, all stages (5 → 9; Stage 9 ran alongside Stage 8 at the user's request)
*   **Date:** 2026-12-18
*   **Stage reports:** [zoom_out](zoom_out_report_ui_presets_release2.md) ·
    [comprehension](comprehension_report_ui_presets_release2.md) ·
    [critic](critic_report_ui_presets_release2.md) ·
    [intermediate zoom out](intermediate_zoom_out_report_ui_presets_release2.md) ·
    [implementation readiness](implementation_readiness_report_ui_presets_release2.md)
*   **Failed reviewers:** none.

## Verdict

**Not ready.** The design answers the root problem, and every lens agreed on its direction: seeds
instead of knobs, the real window instead of a hand-drawn preview, a separate `styles.json`. But
8 Blockers stand.
*   3 are contradictions inside the design: Classic vs the clamps, mirroring vs Alternative K, and a
    legacy source that does not exist.
*   3 are missing specifics: the numbers, the trial plumbing, the goldens mechanism.
*   2 are missing structure: Risks/Limits/Supersedes, and the share grammar.

The Stage 8 audit found that about a third of the work should be removals, not added mechanisms.
The recommended fixes below follow that audit.

## 🔴 Blockers

| ID | Problem | Recommended fix |
| --- | --- | --- |
| R1 | **Classic cannot be exact under the clamps and checks.** The 11 px floor at font scale 0.75 breaks Classic's 13/10/9 px text. The hit-target clamp uses the max scale. Step 4 and the 3:1 border check fail on Classic's own themes (Dark surface ≈ 1.25:1, Light ≈ 1.14:1, borders ≈ 1.5-1.7:1). | Clamps and step 4 apply only to values that differ from Classic. Add a Rust identity test, `resolve_style(Classic, every theme, every scale, both directions) == ROLES.classic`. Run the hit-target clamp at the minimum scale. Border contrast belongs to the theme axis and is out of scope (say so). No colour output on `ResolvedStyle`. |
| R2 | **Mirroring by two `HorizontalLayout`s under `if Shell.rtl`.** This duplicates the largest subtree (Sidebar, conversation, split) and declares ids twice. The language switches live, so the switch rebuilds the conversation (focus, scroll, popups lost). It contradicts Alternative K. Phase 0's mechanism alternatives are not weighed. | One tree whose panes are placed by `x`/`width` from `Shell`. `FlexboxLayout` only if verified. Add the mechanism alternatives. |
| R3 | **No Risks & Mitigations, no Limits table, no Supersedes section** (all required by the standard; Phase 0 has them). | Add a short risk table (root layout rewrite, trial leaking across windows, a wrong clamp affecting every style, build growth). Add a Limits table: custom style cap (theme-engine caps 50), `styles.json` size, share cap. Add Supersedes: theme-engine's "layout, density, message style … Phase 2", Phase 0's Release 2/3 split and its shell bullet, the brief's phasing. |
| R4 | **No numbers for the layout values.** Missing: slim header and slim top band, Narrow/Medium/Wide (default, min, max), the `top-apps` width, the floating margin and elevation, and row height/margin/avatar for each row kind. The 480 px test cannot be written. | A constants table in the Technical Plan and a size-role table in each L PR. Mark every value as a starting value to confirm on the pictures. |
| R5 | **The trial has no plumbing.** Nothing says how an unsaved `StyleChoice` reaches `look()`/`resolve_look`, whether `last_look` equality is reused, or how pop-outs, the share window and the desktop call window get it. U1 has no Slint data contract (tiles, status, seconds left, ignored keys, "Use theme too") and no `look-*` argument format. | Name the field that carries the trial (for example `Local.style_trial`), the function that builds the trial `Look`, and the store (`settings_store.slint` fields). Define the command grammar. |
| R6 | **"Golden pictures" do not exist in CI.** `ui-compare.yml` compares base and head and runs `style_light_to_png`/`style_dark_to_png` by exact name under a 600 s limit. File names carry no preset. | One sentence: goldens are base vs head after the first `visual-change` landing. Add new test functions (`style_calm_light_to_png`, `…_dark_…`), new workflow steps and the file name `style-calm-<screen>-…`. No golden store. |
| R7 | **The app bar's legacy source does not exist.** `rail.json` has only `order`, `hidden`, `auto_collapse`. "Collapsed" is in-memory (`backend/appstore/mod.rs:42, 131-137`) and resets every start. | Derive `app_bar` as `Side` and drop the `rail.json` write-back. State that a persisted Icons value is new behaviour. Decide the rail's own Collapse button (keep it as a session toggle on top of the style). List `backend/appstore/{mod,bar,cmd}.rs`. |
| R8 | **The share line mixes two grammars.** Packed seeds (`s3p2eLt1…`) and keyed choices. Packed seeds cannot have "unknown keys". `builtin:moss` puts a `:` inside a `:`-delimited line. | One keyed grammar: `ironteams-style:1:<name>:sh=3;sp=2;ed=lines;…;ab=top;th=moss`, with the theme as a built-in slug. Add a key/value table, a missing-key rule (Classic's value), out-of-range handling, new `ShareError` variants, and a justified cap. |

## 🟡 Majors

| ID | Problem | Recommended fix |
| --- | --- | --- |
| M1 | **Resolver inputs and the shell split are inconsistent.** Terms and Goal 2 say window size; section 2 says none. The 480 px rule has no home (and cannot hold with 600 max). Auto collapse (`icons-only` depends on live width) cannot come from a Rust `bar_size`. `Shell.rtl` duplicates `Theme.rtl` and misses language changes. `apply_look` takes only `&Theme`. `bar_edge = end` is never produced. | The resolver takes no window size. Slint computes `min(list-max, window - bar - 480)` and keeps `icons-only`. `Shell.rtl` binds to `Theme.rtl` in Slint. Rust sends only the choices (edge, header kind, list kind). `Shell` is set in `look_changed`, not `apply_look`. Drop `end` and the tautological Rust mirror test. |
| M2 | **Per-account `compact` collapsed into one device value** (breaks CUJ 1 and Goal 9 for multi-account users). The engine store is not reachable from `look()`. | `list_rows` = `Lines \| Cards` in the style. Keep today's per-account "compact" as is. This drops the active-account migration, the `backend/lists.rs` change and write-back, the "Compact" removal in L4, and the Dense naming clash. |
| M3 | **Critical path too long; U1 a monolith.** L1 and L4 remove controls before U1 replaces them; L5 moves a control before its source exists. | Split U1 into (a) the trial engine, Keep/Revert, recovery and Classic-only tiles, and (b) the Customize sheet. Each layout choice adds its own control when it lands. Calm waits only on its seeds and the sweep of its screens. Decouple Arabic mirroring (B2) and the call sweep (C7) from Calm. U2 after Calm. |
| M4 | **Seed values no shipped preset uses.** Edges `Shadows`/`Tonal`, `type_ratio`, `weight`. `weight` 500/800 likely renders as 400/700 (only regular, semibold, bold are loaded, `main.rs:649-655`). `type_ratio` drives the 11 px conflict. | Ship Edges `Mixed \| Lines` and the seeds shape, spacing, edges, motion. Add the rest with the first preset that needs them (additive model, keyed share line). Matrix 3,240 → 1,620. |
| M5 | **A new role costs four edits.** The Slint field, the alias, the Rust row and the conversion; Conventions name only the row. Rust cannot list `SizeTokens` fields. No rule for `slot`/`cap`/`surface` of roles added by other PRs. | List the fourth edit. State the catalogue test mechanism (parse `types.slint`). Add a test that every role reaches the window. Give the slot rule (nearest step) and the cap rule, and say who owns rows. Do not generate code (changes the merged Phase 0 convention). |
| M6 | **A1 `load_lenient<T>(path, fields)` is under-specified.** `ThemesFile` has per-field and per-entry validation; `LoadNote` lives in `themes.rs`. | Extract only `read_object_or_bad(path) -> (Option<Map>, LoadNote)`, reusing `store.rs`. Move `LoadNote`. Merge A1 into A3. Say whether the custom-list CRUD is shared. |
| M7 | **The floating message box is described two incompatible ways** (overlay with padding vs in flow). | An in-flow card with margin and elevation, no overlay, no `if`. Handle the jump-button bar, `TypingIndicator`, `SelectBar`, `OofNotice`. |
| M8 | **Customize cannot show the real window.** `SettingsPage` covers everything at z 60. | Opening Customize closes Settings (or the sheet sits above the restored chat view). State the z order of the sheet and the bar. |
| M9 | **Edges cannot reach every surface; C8 is not implementable as written.** 282 `border-width` literals in 116 files. Rule 5 counts by property name and cannot pick "the elements the choices change". | With M4, Edges is `Mixed \| Lines` only: say which surfaces get line roles. Scope C8 by file (token-clean files count `border-width`; `width`/`height` only in a listed set), or `px-ok` elsewhere. |
| M10 | **Build size and CI ceiling.** Phase 0 projected +5.0-5.5% for the whole UI against a 5% budget; this release adds more; "the budget" is unnamed. | Name the budget (Phase 0's `BASE_BYTES`/5% or a new one) and who moves it. C1 and the shell PR measure. Put the ceiling in the Risks table. No projection study. |
| M11 | **List width.** A trial clamp mutates the saved `sidebar-width` (saved at close). `window_state.rs` hard-wires 320 and 220-600. `None`-equals-default loses a width. | Clamp only the derived `list-width`. Give `sidebar_width_to_save/_to_restore` signatures with the style's limits and the default rule. Move the divider's accessible min/max/step to `Shell`. |
| M12 | **Phase 0 handovers not addressed.** Join-banner offset per overlay, audit O21, the top bar's own row order, the B2 file scope (`app_rail`, `app_top_bar`, `chat_pane_header`, `composer`), a Slint rectangle test. | Keep the banner offset per overlay (zero English difference). O21 becomes a Non-Goal. Goal 4 is scoped to the shell. List the files that mirror, or state them as out of scope. |
| M13 | **Files missing from the plan:** `backend/settings/prefs.rs` and `settings.rs` (`StylesFile` in `Local`, `reset_look_files`); `ui/stores/settings_store.slint`; `ui/pages/palette.slint` and `ui_tests/palette.rs`; the chip path (`ui.rs`, `Msg.theme-*` in `types.slint`, `molecules/cards.slint`, `row_fingerprint.rs`, `main.rs` route); `ui_tests.rs` mod lines; `ui_tests/settings.rs`, `message_style.rs`, `audit_shots.rs`; the `.po` strings at 3867/8343; `updater/EGM.md`, `backend/settings/EGM.md`. The problem report goes to `diag` (generic): use a `style.txt` section like `drift.txt`. | Add each file with its rationale. |
| M14 | **`Shell.header-height` cannot reach the pop-out and call chat** (only `Theme` reaches them; `ChatColumn` is 60/52). | A `Theme` header-height role per header kind. State the call chat behaviour. |
| M15 | **Vocabulary.** "Style" vs "Look" vs `Look` (the Rust struct); "Reset style" vs "Reset look"; "Dense" used for a preset, a row kind and a message style; "bar" means four things; "Look" and "Customize" are not in Terms. | One Terms row: screen "Look", code "style", Rust `ResolvedStyle`. "Reset look" everywhere. Distinct names (with M2, rows lose "Dense"; message style keeps "Dense lines"). Rename the future "Dense" preset. |
| M16 | **Claims beyond evidence.** "Pixel-identical at every Text size" (pictures are 1280x800 at 100%); B1 "no visible change" with the Engage picture; the screenshot exception list misses L1, L4, L5; "microseconds" and "once per window" are unmeasured; the pop-out falls back to Bubbles is unverified; the side panel is called "dropped" where the brief says deferred. | Calibrate each claim. Move the Engage fix to its own PR (or rename B1). Complete the exception list. |
| M17 | **Accessibility vs no dead controls.** High contrast forces Lines and Reduce motion zeroes motion, so those pickers change nothing. | With M4, only these two remain. Show one static sentence under each picker, or hide it. No clamp-reason pipeline. |
| M18 | **Signatures.** `resolve_look` (11 test call sites plus `look.rs:48`), `st::look`, `&Accessibility` (not a type), `ResolvedStyle: PartialEq`, `note_look` keying on theme only. | Give the new signatures, the callers to update, and the equality and log keys. |
| M19 | **Alternatives.** Every entry reads "Rejected by author" with no link; B, I and N lack a trade-off; side sheet vs page and "More apps" are unrecorded. | Link the brief's decision block and this design's Decisions. Restate the trade-off in each reason. One line each for the missing decisions in Decisions (no new Alternatives). |
| M20 | **Pointers and undefined terms.** The name "decided in Open Questions"; Calm values "in section 2"; PR ids in NFRs before definition; "main session", "UI waves", "the audit", `visual-change`, `*_shots`, token-clean, `px-ok`, rule 5, "five Phase 0 kinds". | Fix the pointers. Add a short glossary that points to Phase 0's Terms. |

## 🟢 Nits (grouped)

*   **Cross-section drift:**
    *   `RoleSpec.surface` is missing in section 1.
    *   The `resolve_style` signature differs in three places.
    *   `StyleFlags` vs `LayoutFlags`.
    *   `top-apps` vs `top-apps-width`.
    *   `overlay-x(width)` is described "as properties".
    *   `Motion` has five durations, not four.
    *   "Composer used 6 times" lists seven.
*   **Wording:**
    *   "merged the last two" → "combined".
    *   "the user's words … he" → "the author's".
    *   "the switch goes" → "is removed".
    *   "half dead", "a frame of lag" and other colloquialisms.
    *   Drop the "Rejected by author:" prefix.
    *   "Both directions" means two things.
*   **Plan details:**
    *   C-table paths are bare names and a glob.
    *   `site/` is a directory.
    *   The design and brief doc entries are already done.
    *   The `ui-compare.yml` U3 entry is stale (`crates/appearance/**` is already at line 38).
    *   The path filter lacks `theme_shots.rs`, `settings_shots.rs` and `window_state.rs`.
    *   `IRONTEAMS_RESET_LOOK` has no precedent (demo mode?).
    *   Five right-anchored popups in `sidebar.slint`, only one covered.
    *   The log level is unstated.
    *   "Cancel" is tested but no Cancel control exists.
    *   The `MAX_BYTES` and chip caps should be shared constants.
    *   The `y: 60px` pane offsets, including `media.slint:161`.
    *   `AppsStore.window-width` would duplicate `Shell.window-width`.
*   **Small claims:**
    *   Line 273: "already swaps" (#366 is not in dev).
    *   Edges has no middle step.
    *   "12 themes, light and dark" is redundant; high contrast is missing from the matrix.
    *   Slim header status should stay in the accessible description.
    *   Unknown share keys need the name filter.
    *   A downgrade then upgrade overrides a message style changed in the older build.

## Declined findings (with reason)

| Finding | Source | Reason |
| --- | --- | --- |
| Generate `SizeTokens`, defaults, aliases and the conversion with `build.rs` | S5 inventive 2, S5 zoom 2 (option) | Changes Phase 0's merged convention and adds a staleness check; M5 covers the cost with a stated test mechanism. |
| Clamp-reason pipeline with per-picker notes and bar counts | S5 inventive 3 | After M4 only two overrides remain; M17's two static sentences are enough. |
| Pause the 15 s countdown on any interaction | S5 inventive 5 | A parked pointer would never revert; the 15 s revert is the brief's decision. |
| Build a golden-picture store | S7 design M8 | R6's base-vs-head sentence covers it. |
| Add `crates/appearance/**` to `ui-compare.yml` | S7 design M9, S9 readiness P-4 | Already present (`ui-compare.yml:38`, checked). Remove the stale U3 entry instead. |
| Per-account three-way legacy layer for `compact` | S5 inventive 4 | M2's simpler fix (rows `Lines \| Cards`, compact stays per account) removes the need. |
| Resolver colour output to fix Classic's border contrast | S7 design B1 option | Theme-axis problem; out of scope (R1). |
| A CUJ per layout choice, a layout × theme test cross-product | S7 structural 7 | Narrow Goal 2's wording to what the tests do instead. |
| Sheet/top bar overlap, Cancel location, write-back for Top | S6 23-25 | PR-level details; Top's write-back disappears with R7. |

## Traceability matrix

| Action | Stage 5 | Stage 6 | Stage 7 | Stage 8 | Stage 9 |
| --- | --- | --- | --- | --- | --- |
| R1 | ZO 1 | 3 | Design B1; Style 6 | A2 | — |
| R2 | IC 1 | 15 | Design B2; Style 7 | B (required) | Style 15 |
| R3 | — | — | Design B3; Struct 1, 2 | B (required) | — |
| R4 | ZO 9 | 2 | Struct 6; Style 10 | — | Readiness B1 |
| R5 | — | — | — | — | Readiness B2, B3; Codebase M7 (store) |
| R6 | — | — | Design M8; Style 13 | B | Readiness B4; Codebase M9 |
| R7 | — | 25 | Design M2 | A6 | Codebase B1 |
| R8 | — | 6 | Struct 12; Style 11 | A1 | Readiness M10; Codebase M13 |
| M1 | ZO 5 | 1, 5 | Design M1; Struct 4; Style 1 | A5 | Readiness M5, M6, M7; Codebase M3, M4, M5 |
| M2 | ZO 3; IC 4 | 4 | Design M3 | A6 | Codebase M6 |
| M3 | ZO 7 | 10, 13 | — | A3 | Readiness P-1, P-5 |
| M4 | ZO 8 | — | Design M12 | A2 | — |
| M5 | ZO 2; IC 2 | — | Design nit | C | Readiness M2; Codebase M10 |
| M6 | ZO 4 | — | — | B | Readiness M1; Codebase nits |
| M7 | IC 6 | — | Design M4 | B | — |
| M8 | — | 23 | Design M5 | B | — |
| M9 | — | — | Design M6 | — | Codebase M11; Style 5 |
| M10 | — | — | Design M7; Style nit | B | Style 4 |
| M11 | IC 6 | — | Design M11; Style nit | B | Readiness M12; Codebase M12 |
| M12 | ZO 6 | — | Design M10 | B | Readiness M8 |
| M13 | — | — | — | — | Readiness M11, P-6; Codebase M7, M8 |
| M14 | — | — | Design nit | — | Readiness M9 |
| M15 | ZO 11 | 8, 20 | Struct 8; Style 2, 19 | — | Style 2, 13 |
| M16 | ZO 12 | 11 | Style 4, 12, 13 | B | Readiness M7; Style 1, 3 |
| M17 | IC 3 | — | — | B | — |
| M18 | — | — | — | — | Readiness M4; Codebase M1, M2 |
| M19 | — | — | Design M13; Struct 3 | B | — |
| M20 | — | 7, 9, 21 | Struct 5, 6; Style 3, 8, 9 | C | Style 9 |

ZO = zoom out, IC = inventive catalyst. Stage 6 and 7 numbers refer to the findings in their reports.
