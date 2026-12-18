# Stage 7: Critic Review — UI style presets, the Look release

*   **Target:** `docs/designs/ui-presets-release2.md`, FeatureRange lines 1-732
*   **GoldfishContext:** brief, `ui-presets-phase0.md`, `theme-engine.md`, `crates/ironteams/ui/README.md`
*   **Reviewers (uninterrupted, single pass):** `egm-design` and `egm-structural` (feature-spec-standard),
    `egm-style`
*   **Date:** 2026-12-18
*   **Result:** 3 Blockers (all from the design lens), many overlapping Majors. Overlaps across lenses
    are deduplicated in `consolidated_review_report_ui_presets_release2.md`.

## Design (egm-design, feature-spec-standard)

**Verdict: not ready. 3 Blockers, 13 Majors.** Claims checked against the worktree code.

### Blockers

1.  **Classic cannot be pixel-identical and pass the clamps and checks** (101-105, 121-125, 137-140, 368-378, 381-384, 518-521).
    *   Cross-axis step 4 adds a line when surface/background contrast is under 3:1 or a dark theme relies on a shadow, with no exemption for Classic (`Mixed`). Classic fails it: Dark `surface` #292929 on `bg` #141414 ≈ 1.25:1 (`appearance/src/tokens.rs:126-127`); Light #f0f0f0 on #ffffff ≈ 1.14:1 (`tokens.rs:181-182`). Classic gains lines (breaks Goal 6) or the "no report" test fails.
    *   Goal 10's 3:1 border check fails for Classic on the built-ins (Light #d1d1d1 on white ≈ 1.5:1, Dark #3d3d3d on #141414 ≈ 1.7:1; derived `border = step(0.18)`, `themes.rs:228`). `ResolvedStyle` has no colour output, so no style can fix it; it belongs to the theme axis.
    *   The 11 px text floor at scale 0.75 (`prefs.rs:149, 263`) contradicts Classic's 9 and 10 px text (`sidebar.slint:368`; `composer_importance`).
    *   The hit-target clamp uses the max font scale, so it always passes; at the minimum scale it would change Classic's padding.
    *   **Recommendation:** clamps and step 4 apply only to values that differ from Classic (or non-`Mixed` edges); move the 3:1 border check to the theme axis or give the resolver a colour output (brief 8.4); fix the clamp scale; add `resolve_style(Classic, every theme, every scale, both directions) == ROLES.classic`.
2.  **Mirroring by two `HorizontalLayout`s under `if Shell.rtl` breaks the design's own rules** (411-414 vs 432-433, Alternative K 624-631). The duplicated subtree is `app.slint` about 873-1300: Sidebar, both dividers, the conversation with `ChatPaneHeader`, `MessagePane` and the main `Composer`, and the split `ChatColumn`. It doubles that code (already a size exception, README 422-425), declares ids such as `list-split :=` twice, and direction changes live (`Theme.rtl` from `@tr`, `theme.slint:188`; `language::apply` on every change, `language.rs:8-10`; style shots switch language in one process), so a language switch rebuilds the conversation and loses focus, scroll and popups. Phase 0's mechanism alternatives (explicit `x` from `Shell`, `FlexboxLayout` row-reverse) are not weighed. **Recommendation:** one tree placed by computed `x`/`width` from `Shell`; add the mechanism alternatives.
3.  **No Risks & Mitigations section or Limits table** (1-732), required by the standard; Phase 0 had both. It must cover the Blockers, the Majors below and the build-size and CI-time ceiling.

### Majors

1.  **Geometry split inconsistent; auto collapse dropped** (43-44, 101-102, 246-247, 303-304, 348-349, 388-397, 423-424). Inputs disagree on window size. `icons-only = rail-collapsed || (auto-collapse && window-width < 800px)` (`apps_store.slint:164-171`) cannot be expressed by a Rust `bar_size`, and with `apps_store` importing `shell`, `Shell` cannot read it; `content-x` and overlays are wrong while auto collapsed. `Shell.rtl` arrives through `apply_look`, which `language::apply` does not call, and `look_changed` returns early when the look is unchanged (`push.rs:160`): the shell can be half-mirrored after a language switch. Keep window-dependent values in Slint; derive `Shell.rtl` from `Theme.rtl`.
2.  **The legacy source for the app bar does not exist** (435-436, 464-470). `rail.json` holds only `order`, `hidden`, `auto_collapse` (`rail.rs:47-57`); "collapsed" is in-memory engine state reset every start (`backend/appstore/mod.rs:42, 131-136`). Deriving Icons from it reads nothing; the write-back has no reader in older builds; making Icons persistent is an unstated behaviour change.
3.  **Fate of existing controls that write style-owned values** (236-240, 450-455): Appearance › Message style (`settings_pages.slint:1262-1263`), Settings › Chat list rows and the list's "… › Customize view" (`settings_pages.slint:282-298`), "Show app names" (`:1289-1290`), the rail's "Collapse the bar" (`apps_rail.slint:408`). Removed, or style edits with "(changed)" and a trial? Multi-account `compact` becomes device-wide after the first Keep; CUJ 1 fails for users whose accounts differ; unclear whether `choice` is written on first start. Add the ownership table the brief asked for.
4.  **Floating message box described two incompatible ways** (441-445). If the root keeps its layout place (`app.slint:1156-1157`), the list already ends above it and extra padding doubles the gap; if messages scroll under it, the root leaves the layout, needing an `if` (Alternative K). Specify which, including the 44 px jump-button bar (README 322-326), `TypingIndicator`, `SelectBar`, `OofNotice`.
5.  **Customize cannot show "the real window"** (126-128, 182-185, 475-482). `SettingsPage` covers everything right of the rail and below the top bar at z 60 (`app.slint:1766-1771`); from Settings › Appearance the user sees only the restyled Settings page. Say whether opening Customize closes Settings, and the z order and position of the sheet and bar.
6.  **Edges cannot reach every surface** (106-108, 365-367, 503-506). `line` and `size` roles only in touched files; 282 `border-width` literals in 116 files. Tonal removes swept shadows in Calendar but keeps literal borders: the half-dead control Alternative F rejects. Sweep every surface border or narrow Edges.
7.  **No projection for build size and CI time** (140, 289-290, 507-508, 514-517, 714-717). Phase 0's spike projected +5.0%/+5.5% for the whole UI, already over the 5% budget (README 61-64); this release adds more (sweep, line/size, Shell, floating box, rail orientation, cards) with only "measure again". 48 Calm pictures plus layout scenes at base and head on a 14-minute GUI build; the brief's acceptance criteria require CI-minute and size budgets to hold.
8.  **"Golden pictures" mechanism does not exist** (124-125, 137-138, 514-515). `ui-compare.yml` compares base and head; a picture with no base copy fails. State "base vs head after the first `visual-change` landing" or design a golden store.
9.  **Path hole in the Classic gate** (338-344, 512-513). `ui-compare.yml:34-40` excludes `crates/appearance/**` and `backend/settings/look.rs`; a resolver-only PR runs no screenshots, and the catalogue test does not check the resolver's output for Classic.
10. **Phase 0's handed-over requirements not addressed** (386-428 vs phase0 505-538): per-overlay join-banner offset (only `AppsHost` adds 40 px, `app.slint:1754`; the frame has one `content_top`); audit O21 row mirroring; the top bar's own row order (`app_top_bar.slint:134-183`), which CUJ 3 and "Settings at the end" depend on; a UI rectangle test in Arabic and English (the Rust frame test does not cover Slint placement); the mechanism alternatives.
11. **List limits can destroy the dragged width** (116-117, 446-447). `sidebar-width` is `in-out` and saved at close; clamping it during a 15 s Narrow trial mutates the stored width, Revert does not restore it, and closing during the trial saves it. Clamp only the derived `list-width` (as `app.slint:650` does); move the divider's accessible min/max/step (`app.slint:923-926`) to `Shell`.
12. **The weight seed may not render** (363). Linux loads only regular, semibold and bold (`main.rs:649-655`); 500 likely renders as 400 and 800 as 700, collapsing the contrast step 2 promises. Verify on all three platforms or restrict to loaded weights.
13. **Alternatives attributed to the author without links** (544-708); B and I give no trade-off as reason. Link the brief's decision block (brief 399).

### Nits

*   `Motion` has five durations (quick, fast, normal, enter, emphasis; `motion.slint:22-30`), not four (282-283).
*   "Reset style" vs "Reset look" (131, 213, 489).
*   Stale pointer at 33-34 (name decided at 243).
*   "12 built-in themes, light and dark" is redundant (each theme has a kind); high-contrast palettes missing from the matrix (382).
*   Goal 2 says "every seed and layout combination"; section 2 tests seeds only.
*   `ChatColumn`'s header is 60 or 52 px (`chat_column.slint:85`); one `Shell.header-height` changes the 52 px pop-out header under Classic (277, 448).
*   Slim header moves status into a tooltip (hover only); keep it in the accessible description (448-449).
*   Moving Engage's 68 px is a visible English change unless Phase 0's Engage PR lands first; state the dependency (417).
*   Undefined PR ids B1, B2, C1, L2, U1 in the NFRs (716-717, 725-726).
*   Unknown keys shown in the import preview are untrusted text: same length cap and control/bidi filter as names, plus a byte cap like `MAX_BYTES` (494-495).
*   Rust cannot list the fields of the generated `SizeTokens`; the hand-written conversion is another edit per role; consider generating from `types.slint` (338-344).
*   Slim values and Narrow/Medium/Wide limits not given; the 480 px test depends on them (391-396).
*   Whether gap, elev and line roles are normalized is not stated (354-356).
*   What the open Customize panel shows after the timeout (483-486).
*   A message style changed in an older build is overridden by `styles.json` on re-upgrade; say so (459-470).
*   No Supersedes section; `theme-engine.md:190-191` is superseded and not recorded.

## Structural (egm-structural, feature-spec-standard)

No Blockers; seven Majors to fix before the document meets the Feature Specification Standard.

1.  **Major. No "Risks and Mitigations" or "Limits" section** (712-729). Only Security and Rollout in NFRs. Uncollected risks: the `app.slint` root rewrite and mirroring (403-428); a trial leaking across pop-outs and the share window (483-486); a wrong clamp silently clamping every style; code growth from L2 and B1 (716-717); no cap on custom styles or `styles.json` size (theme-engine caps 50 custom themes). The 300-character share cap appears only at 494. Add a risk table and a Limits table.
2.  **Major. No "Supersedes" section** (the brief asks for one; Phase 0 has one). This design overrides theme-engine's Non-Goal "Layout, density, message style … Phase 2", Phase 0's Overview (Release 2 = Customize + presets, Release 3 = layout), Phase 0's Supersedes bullet on the shell, and the brief's three-release phasing.
3.  **Major. "Rejected by author" with no linked decision record** (551-707, every alternative). Restate the trade-off in each Reason line and link the decision (the brief's decision block, or this design's Decisions list). Alternatives I and N have almost no trade-off stated. No alternative is recorded for Customize as a side sheet (vs a page or dialog) or for the "More apps" overflow.
4.  **Major. Contradiction about the resolver's inputs.** Terms (43-44) and Goal 2 (102-103) say window size; section 2 (348-349), section 3 (388), section 4 (438-439) and Alternative O say it has none. Fix Terms and Goal 2 and move the "content keeps a minimum width" clamp (106) to the shell test or to Slint.
5.  **Major. Forward references undefined in the feature range.** NFRs use PR ids C1, B1, B2, L2, U1 (716-717, 725-726) that only the Detailed Implementation Plan defines; "UI waves" (700) and "main session" (29, 161) are undefined; "main session" points to a conversation, not a document.
6.  **Major. Open Questions incomplete and mis-pointed** (164-167). Line 33-34 points to Open Questions for the name (decided at 243-244); line 166 points to section 2 for Calm's values (they are in section 1). Missing values with no open question: slim header and slim top band (392, 396, 448), list limits (394, 446), card row margin and height (451-452), floating margin. The 480 px at 1024 px test (400-401) cannot be written without them.
7.  **Major. Goal-to-test traceability.** Goal 2 promises every seed AND layout combination on every theme in both languages; the tests (381-384) cover 3,240 seed combinations only, and the shell test (399-401) covers choices without themes. The cross-product is neither run nor excluded. No CUJ exercises Goal 3 (whole-app sweep), Goal 10 (the gate), or the floating box, cards, list width, slim header and dense lines.
8.  **Nit. Terminology drift.** "Reset style" (130) vs "Reset look" (213, 489); "pane widths" (41) vs "list width"; "Dense" is a future preset and two controls ("Dense lines" for messages and rows), the same-word collision the brief warned about; "Look" and "Customize" not in Terms.
9.  **Nit.** Lines 272-273 state as fact that PR #366 swaps Back/Forward, but the base is #363 and line 291 says #366 is not in dev yet.
10. **Nit.** Goal 1: "the middle step of every seed is Classic" — Edges has no middle step; say "Classic's value".
11. **Nit.** Non-Goal 147-148 says the floating side panel and folding "were dropped"; the brief says "deferred … not rejected" (brief 304).
12. **Nit. Share line defined only by example** (492-496): seed letters, order, choice keys and the colon in `builtin:moss` need a parse rule; theme-engine's "Share string" section is the model.
13. **Nit.** Layout-choice scenes (515-516): not said whether they are approved goldens.
14. **Nit.** Summary sits after Decisions and Facts (Phase 0 puts it first); the extra divider at line 710 splits NFRs from Alternatives.

## Style (egm-style)

No Blockers; 13 Major, 14 Nit, in three groups: contradictions between sections, claims beyond evidence, undefined terms.

1.  **Major. Resolver defined with a window-size input, then specified without one** (43-44, 102-105, 348-351, 388-401, 437). The 480 px at 1024 px test cannot hold with a 600 px list maximum plus the rail. Make Terms and Goal 2 match section 2; name the owner of the minimum-width clamp.
2.  **Major. Two names for the feature, two spellings for recovery** (22, 33-34, 130-131, 213-214, 243, 489-492). "Style" in code, "Look" on screen; "Reset style" vs "Reset look"/`--reset-look`/`IRONTEAMS_RESET_LOOK`; `Look` is also the Rust struct (`Look { …, style: ResolvedStyle }`, line 308). Add one Terms row mapping UI name, code name and Rust type; one spelling for command, flag and variable.
3.  **Major. Broken cross-references** (33-34 → Open Questions; 166 → section 2 instead of section 1).
4.  **Major. "Pixel-identical" claimed beyond the evidence** (90-91, 121-122, 176-177, 512-513). The proof covers 48 `style_shots` plus `theme_shots` and `settings_shots` at 1280x800 and 100% text; about 410 `audit_shots` scenes are not compared. Say what is drawn, or name the mechanism for other sizes.
5.  **Major. The catalogue test is credited with more than it checks** (342-343). It shows the Rust table equals the Slint defaults, not that `resolve_style` at Classic's seeds returns them. Name the resolver identity test.
6.  **Major. Clamps conflict with Classic** (99-100, 372-376, 382-384). Classic has 9 px text roles; type ratio 0.85/1.15 moves `text-small` below 11. Say whether the floor applies to Classic and fixed roles; split the "never outside limits" test from "shipped presets report nothing".
7.  **Major. Alternative K stated too broadly; the shell contradicts it** (627-629, 411-417). The README says components are copied only under listed conditions. Section 3's two `HorizontalLayout` orders under `if Shell.rtl` are two instances of the largest subtree plus a rebuild on switch; "drawn once" does not answer that. Calibrate line 627; state the cost or use one layout with reversed placement.
8.  **Major. Undefined PR labels in NFRs** (717, 725-727): C1, B1, B2, L2, U1.
9.  **Major. Undefined context terms** (29, 161-162, 698-701): "main session", "the audit", "the UI waves"; "better than Teams" has no source.
10. **Major. Slim header has no value and unclear scope** (394-396, 421, 448-449): chat header (60), top bar (48), or both.
11. **Major. Share-line grammar not decodable** (241, 492-496): seed keys and choice keys undefined; "keyed" vs a packed seed string; the 300-character cap is unjustified (brief said about 400); missing-key fallback unstated.
12. **Major. Claims the brief left unverified** (148-149, 455-456, 718-720, 726-728): pop-out "falls back to Bubbles" (brief: "likely … unverified"); side panel and folding "dropped … most expensive" (brief: "deferred, not rejected"); "microseconds", "no per-frame work", "once per window" (Phase 0: runtime cost not measured); an older build "shows the same" (only the three mapped values); write-back for Top, Floating and Cards (468-470) unstated.
13. **Major. Alternative U contradicts the gate** (703-708 vs 512-513): "the full set guards Classic" — `audit_shots` is not compared on PRs; "410 scenes per preset and direction and mode" is ambiguous.
14. **Nit.** Line 273 "already swaps … (PR #366)" while #366 is not in dev.
15. **Nit.** "Composer is used 6 times" lists seven; "channel" vs "channel thread" unclear.
16. **Nit.** "The author merged the last two" reads as a git merge.
17. **Nit.** "The user's words … he" collides with the app user; write "the author's words".
18. **Nit.** "A floating message box would put every overlay in the wrong place" is overbroad; narrow to the top app bar.
19. **Nit. Collisions:** "Dense" (preset, row value, message value); "Lines" (seed value, row value, "dense lines"); "bar" (app bar, top bar, bottom bar, Keep/Revert bar; `bar_edge`, `bar_size`); "choice" (`Choices`, the five layout choices, `StyleChoice`). Add a short glossary.
20. **Nit.** "About six seeds" vague; Edges has no middle step; `normalize` is a flag, not a seed.
21. **Nit.** "Every seed and layout combination … in Arabic and English" is not what sections 2-3 test; "12 themes, light and dark" — 12 or 24 runs?
22. **Nit.** "Several changes extend one trial": does the 15 s timer restart?
23. **Nit.** `bar_edge` has `end`, which no choice produces.
24. **Nit.** "A saved width outside the limits is clamped" vs "the dragged width stays the user's".
25. **Nit.** The size budget is stated three times; the Decisions block repeats Alternatives.
26. **Nit.** Drop the "Rejected by author:" prefix (the heading says it); tighten colloquial wording ("half dead", "a frame of lag", "gets crowded", "cheap to extend", "much longer", "looks different everywhere", "scattered", "the right way", "forgets").
27. **Nit. Smaller points:** "never carries … a URL" broader than the checks; Logs sentence is a fragment; "Slint does not copy it more" unverified until L2; "44 px" unsourced; "three parts" followed by four items; `overlay-x(width)` as properties is contradictory and `Shell.dir` is not listed; "its own PRs" vs one B2 PR; NFR "time" gives no CI minutes; Phase 0's whole-UI projection was +5.5% against a 5% budget.
