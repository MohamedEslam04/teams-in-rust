# Stage 6: Comprehension Test: `docs/designs/ui-presets-phase0.md`

*   **Date:** 2026-12-17
*   **Reviewer:** `egm-comprehension` (direct, no document standard, no GoldfishContext)
*   **FeatureRange:** lines 1-486. **DetailedRange:** lines 487-712.

## Paraphrase of FeatureRange

The team plans "UI style presets" in three releases: Release 2 adds a Customize panel and two presets (today's look, `classic`, and Calm); Release 3 adds layout choices. Neither is possible today because the Slint UI has about 4,000 hard-coded radius, font-size, padding, spacing and shadow numbers, and the shell (rail, top bar, overlays) is positioned with fixed coordinates and does not mirror for Arabic.

Phase 0 is invisible groundwork: (a) move those numbers into named role tokens (`Metrics`) that Rust sets at startup to exactly today's values, so no pixel changes; (b) add CI guards: a per-file ratchet that counts hard-coded numbers and can only go down, a "token-clean" list that must have zero, a cap on generated-code size (+5% over a recorded baseline), and screenshot comparisons proving each PR changes nothing; (c) add one `Shell` place that computes where the rail, top bar and content area are, then make the shell and its overlays mirror in Arabic as one `visual-change` PR whose Arabic screenshots a person approves once. Rust owns the rarely changing facts (`Metrics`, `ShellSpec` with logical start/end edges); Slint computes the actual positions so window resize never calls Rust. The `Space` global is folded into role tokens and deleted. The Text size setting is left as it is. Presets, `styles.json`, the share line and layout choices are out of scope.

How the existing system works, per this document: numbers are written inline in about 4,000 places in `crates/ironteams/ui`; `Theme.radius` exists but Rust never sets it; `Space` is used only in Settings; `Theme.font-*` is read about 120 times against about 1,150 literal font sizes; `scripts/check-ui-layers.sh` blocks colour literals but allows any `px`; `apply_look` pushes a `Look` (colour tokens) into the main window, pop-outs and the share window; `app.slint` places 11 overlays and the call window at `x: AppsStore.rail-width; y: 48px`, Engage at 68px, and the More-menu click test uses 52 and 46; the shell never reads `Theme.rtl` and Slint does not mirror layouts by itself; about 196 MB of Rust is generated from Slint, so the build is slow and memory-hungry, and binding certain properties on a component's root makes the compiler copy the component into each use site.

## Paraphrase of DetailedRange

Eleven sequential PRs into `dev`. PR 1 adds `style_shots.rs` (an extended screenshot test), registers it, wires it into `ui-compare.yml`, adds rule 5 to `check-ui-layers.sh` with `--update`, plus `literal-baseline.txt`, an empty `token-clean.txt` and `generated-size.txt`, the 5% size check in `ci.yml`, and README docs; no app change. PR 2 adds `Metrics` and `ShellSpec` in `crates/appearance`, `Look` fields, `ui_metrics`/`ui_shell` in `push.rs`, `apply_look` setting the new globals, the Slint `MetricTokens`/`Edge`/`ShellSpecUi` types and the `Metrics` and `Shell` globals, and a test that Slint defaults equal `classic()`; nothing reads the globals yet. PRs 3-9 sweep one area per PR (atoms, molecules, rail/top bar/chat list, header/messages, composer, menus/tooltips/dialogs, Settings), replacing literals with roles carrying today's exact values, running `--update`, adding the area to `token-clean.txt`, requiring zero screenshot diff and staying under the size cap; PR 3 measures size growth; PR 9 deletes `space.slint`. PR 10 makes `app.slint`, the rail files and `AppsStore` read positions from `Shell` instead of 48/68/52/46 (zero diff except Engage moving 16px when the rail is icons-only). PR 11 binds `rail-at-right` to the logical edge and `Theme.rtl` and flips overlay `x` formulas, labelled `visual-change`, Arabic diff only. Docs are registered afterwards. Verification is CI only, plus a manual post-release check.

## Findings

No Blockers.

### Major

1.  **Unstated "project rule"** (lines 36-37, 397-398): "a control must change what it says it changes" is not stated, linked or sourced, yet it is the sole reason a full sweep is needed instead of Alternative C.
2.  **Reasoning relies on unlinked documents**: "brief's precedence rule 1" (247), "brief, Analysis 1, 3 and 5" (379), "as the brief suggested" (435), "the brief suggests 5%" (106), "the stated goal" (386), "UI audit items M6 and C14" (49, 294-295), "UI fix waves" and waves 2, 5, 6b (97-99, 294-295; only named as branches at 490-492). Alternatives A, B, C, F, G are rejected with "Rejected by author" (380, 388, 399, 428, 438): authority, not reasoning, for a reader without the brief.
3.  **Undefined components and code concepts**: `Look` (167), `apply_look` (59), `Tokens`, `ui_tokens`, `Theme`, `Theme.rtl`, `Theme.font-scale`, "the Arabic catalogue" (264), Engage, More menu, CallMini, side call panel, join banner, AppRail/AppsStore, "the share window" (screen share or share-to-chat?), Bubbles and Flat, Message density (99), Text size setting, Calm (13, 38, 393), Keep/Revert bar, `styles.json`, style share line, Reset style (91-93, 467-468).
4.  **The compiler-copy rule is vague** (50-52, 230-231): which root properties trigger copying is not stated, so "a plain global read is safe" and the ban on computing with roles (229) cannot be checked; line 250 says constant-folding loss is unknown.
5.  **"No computing with roles" contradicts the font-scale rule** (229 vs 243-246); why the ban is limited to atoms and molecules, and what organisms may do, is unexplained.
6.  **"Nothing visible changes except Arabic" is contradicted** by the Engage 16px move (282-284, 299-300, 665-667), which is not reflected in Goals 6/9, CUJ 1 or the Verification Plan ("zero difference for PRs 2-10", 708-709).
7.  **Size budget is ambiguous**: per PR (477) or cumulative; a PR may raise the baseline on purpose (328); "budget for the whole sweep" (253) is undefined; the extrapolation method "growth per 100 replaced uses" (628) is not given.
8.  **The screenshot gate is narrower than the claim**: a handful of screens at 1280x800, light/dark, but the sweep covers tooltips, all menus and dialogs, all Settings pages (only Appearance is shot), `channel_posts`, `profile_*`, `dictation`; CUJ 1 claims "any theme"; hover/focus states and most overlays are not covered.
9.  **Goal 7 has no enforcement** (79-81): the ratchet does not count `x`/`y`/`width`; `52`/`46` are not even `px` values; "46" is never explained.
10. **CI-gate conflict with the seven UI fix branches** (360-361, 489-492): a failing ratchet, size cap and shared `literal-baseline.txt` would fail or conflict with the in-flight branches; not addressed.
11. **`icons-only` ownership is inconsistent**: `Shell` has `in-out icons-only` (605) but PR 10 says `Shell` reads it from `AppsStore` while `AppsStore.rail-width` aliases `Shell.rail-width` (656); section 2 does not list it (269-274); "one PR at a time" (272) vs all readers moving in PR 10.

### Nit

12. "Slint", "global", `in-out`, `out property` not introduced; the double equality at 267 needs a sentence.
13. "Ratchet", "token-clean list" and "rule 5" (304) are not defined; rules 1-4 not described; an "exception list" (417-418) appears nowhere else.
14. Goal 4 omits weight and `drop-shadow-offset` (68-69) that section 3 counts (306-309).
15. Elevation naming: `elev_menu`/`elev_dialog` (182) vs `elev_menu_blur`/`elev_menu_y` (205-206).
16. Counts do not reconcile: "about 4,000" (18, 42) vs table total about 3,650 (188-194); "555-575" (35) vs "about 560" (190).
17. Unsupported figures: "about 9%" (409), "about a tenth of the work" (396), "a global read costs the same as `Theme.radius`" (479).
18. "The mocked clock is per process" (336) unexplained; `elev` used before "elevation" is introduced.
19. Open question on the call screen (109-110) unresolved while Goal 6 shoots the call screen and PR 10 moves the call window.
20. `banner-height` "40px when shown" (270): who sets it and where 40 comes from under the no-literals rule (646).
21. `ui-diff` artifact (683), "overlays that open from the rail side" and `CallMini`'s clamp (678-679) undefined; whether pointer-anchored popups mirror (295) unstated.
22. Cross-section inconsistencies: section 5 says PR 1 adds `style_shots.rs` "alone" (341) but PR 1 also adds the ratchet; the paths filter lists three additions (338-340) vs four (516-517); whether `crates/ironteams/ui/` is already covered is unstated; log names `classic`/`rail_edge` (366-367) map to no field.
23. `app.slint` line numbers (1631-1803, 576-580, 697-699, 773-805) will shift after the fix branches merge; only file lists are flagged for recheck (636-637).
24. "`docs/designs/ui-presets-phase0.md` (Create, at finalization)" (688) already exists; `theme-engine.md :178-179, :188-189` referenced without saying what it is.
25. "No file on disk changes format" (483): say "no user file".
26. PR 11 heading "style_shots.rs (no change) and PR label" (681) is awkward and lists no file edit.
