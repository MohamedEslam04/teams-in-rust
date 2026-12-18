# Re-audit (Stages 7 and 9, the one allowed pass) — UI style presets, the Look release

*   **Target:** `docs/designs/ui-presets-release2.md` after the review fixes (1,700 lines;
    FeatureRange 1-1115, DetailedRange 1116-1700)
*   **Earlier reports:** [critic](critic_report_ui_presets_release2.md),
    [implementation readiness](implementation_readiness_report_ui_presets_release2.md),
    [consolidated](consolidated_review_report_ui_presets_release2.md),
    [resolution](goldfish_review_report_ui_presets_release2.md)
*   **Reviewers:** `egm-design` (feature-spec-standard), `egm-structural` with the style lens,
    `egm-implementation-readiness`, `egm-codebase-details` with the style lens
    (implementation-readiness-standard); Stages 7 and 9 run in parallel.
*   **Date:** 2026-12-18
*   **Result:** the 8 earlier Blockers are resolved. One new one-line Blocker (a menu item that
    does not exist). About 24 Majors remain, mostly specification gaps: overlay formulas, role
    names, the single-pane geometry, the Icons carrier, and the C8 scope. The re-audit cap is now
    reached.

## Re-audit, Stage 7: design (egm-design)

**Verdict: no Blockers left; 7 Majors before implementation.**

**Earlier findings.**
*   Resolved: B2 (one tree, Alternatives V/W); B3 (1045-1071); M1 (`rtl` from `Theme.rtl`, `bar-size` from `AppsStore`); M2 (652-653, 600); M3 (606, 627-630, 808-809); M4 (607-612); M5 (668, 679-680); M6 (by narrowing); M8 (753-755); M9 (`ui-compare.yml:38-40`); M10 (554-565, 1080-1083); M11; M12 (Alternative X).
*   Mostly resolved: B1 (clamps and step 4 only on changed values, smallest scale, identity test); the leftovers are Majors 1 and 2.
*   Partly: M7 (a ceiling at 1052 but no projection of bytes or CI minutes; the brief's "budgets hold" becomes "raise it with a reason" (743-745) without a Supersedes line); M13 (trade-offs stated; "Decided while drafting" links only to this document).

**New findings**
1.  **Major. Goal 10's contrast check cannot hold for Calm** (186-191, 488-491, 514-515, 764-767, 1055). Calm's `Lines` adds lines in theme border colours under 3:1 on several themes; step 4 records them in `report`, yet the matrix asserts "Calm resolves with no clamp on any theme"; the brief's border gate is changed without a Supersedes line. Separate theme-limit notes from clamps; say whether the check fails or warns.
2.  **Major. The identity test skips high contrast and reduce motion** (509-511), the branch most likely to regress. Run identity with each on and off.
3.  **Major. `Shell` misses the narrow-window and split geometry** (520-559). `app.slint:646-657` (`single-pane` below 800 px, `chat-room`, `split-fits`, `split-width`) and `:1836` (side call width) read `AppsStore.rail-width`, which stays 68 under Top while `bar-size` is 0. `place()` mirrors inside `content-width` while the bar and overlays use window coordinates. Add them to `Shell`; test at 640 and 799 px.
4.  **Major. The Icons choice has no carrier** (520, 599-602). `ShellFrame` holds Side or Top only; Icons is the in-memory engine flag (`backend/appstore/mod.rs:42, 133`) that the Collapse button also toggles. How a trial sets it, and what Revert/Keep restore after a Collapse press during the trial, are unstated.
5.  **Major. C8's `line` scope** (736-742): counting `border-width` in every token-clean file means the 282 lines become roles or `px-ok`, contradicting "other borders stay as they are"; files already listed fail when C8 lands. Say which and the cost.
6.  **Major. Hit-target and cap clamps have no data** (434-443, 501-503): `RoleSpec` pairs no text role with a pad role; many controls have literal heights padding does not change; height roles exist in 5 files, so most radii have no cap.
7.  **Major. Goal 9 is stale** (184-185): "lines under high contrast if Open Questions is answered as proposed" — decided at 493-494.

**Nits.** Goal 6 overclaims (E changes an English picture; C7 and B2 later change Calm's approved pictures); the derived list width formula and floor with a saved width under `list-min`; the drag clamp at `app.slint:931` (220/600) not said to read `Shell`; closing during a trial saves with the trial style's default (615-616); spacing rounding rule and which roles `normalize` covers (476-482); order of top apps, Back/Forward and search under Top, and flyout direction (603, 553); z order of the sheet vs Teams, Calendar and apps overlays (667); the line colour for `Lines` bubbles (484-491); dev builds between U1b and L5 can store `messages` (releases unaffected); at the 640 px minimum Wide leaves about 267 px for the conversation.

## Re-audit, Stage 7: structural + style (egm-structural with the style lens)

**Earlier Majors.** Resolved: Risks/Limits (1045-1071); Supersedes (1073-1089); resolver inputs (56-58, 143-145, §2-3); pointers; PR ids and context terms (71-83, 778-788); share grammar and cap (697-729); slim and list values (586-597); Look/style naming (41-45) and "Reset look"; mirroring vs Alternative K (V, W at 1010-1028); Alternatives attribution (822-827); the "Dense" preset collision. Partly: pixel-identical claims (limit stated at 1067, 81-83; text size still overreaches, N1); Classic vs clamps (fix in at 491, 496; test text lags, N4/N7); unverified claims ("no per-frame work" remains, N8); Alternative U (fixed); term collisions ("Lines" and "choice" still overloaded). Open: no Alternatives entry for the side sheet and "More apps" (Decisions only, 316-320).

**New findings**
*   **Major N1.** "Every Text size" overclaims (147-148, 169-170, 749-751, 1067): the identity test runs at 0.75 and 2.0 with high contrast off; Classic under high contrast is untested.
*   **Major N2.** Goal 10 (186-191, 764-767) says every preset passes 3:1 for changed values; step 4 and the risk row (1055) say Calm's `Lines` is under 3:1 on several themes and only reported. Define what the check asserts or drop it from the pass list.
*   **Major N3.** Goal 9 (184) still says "if Open Questions is answered as proposed"; decided at 493.
*   **Major N4.** `list-fit` is floored at `list-min` (536); Wide's min 300 (593) leaves under 480 px for the conversation below about 853 px wide; the test covers 1024 px only (573-574).
*   **Minor N5.** Undefined resolver types (`RegionSet`, `StyleChanges`, `Sizes`, `MotionScale`, `LayoutFlags`, `Clamp`, 459-470); `StyleChoice` changes untyped (426); the signature takes `regions`/`kind` that Terms and Goal 2 do not list.
*   **Minor N6.** CUJ 7 (287-288) vs §1 (449-452): a forgotten conversion fails the build, or is caught by the sentinel test?
*   **Minor N7.** Accessibility test text (516) lacks "except Classic".
*   **Minor N8.** "No per-frame work is added" (1099) vs window-width bindings re-evaluating on resize; "cost is not measured" repeated at 472 and 1098.
*   **Minor N9.** Goal 10 "stays within the budget" vs "a PR over budget raises it" (743-745, 1052).
*   **Minor N10.** Problem sentence (122-124) says a floating box moves overlays; L2 keeps it in flow.
*   **Nit N11.** PR ids used before the table (447, 541, 553).
*   **Nit N12.** Share value `dense` vs Rust `DenseLines` vs stored `compact` (631-632).
*   **Nit N13.** "Summary" (386) is a diagram; the table at 586 has a "Value" header for choice rows.

## Re-audit, Stage 9: implementation readiness (egm-implementation-readiness)

**Verdict: NOT READY, 0 Blockers, 10 Majors.** The earlier Blockers are closed or nearly so.

**Earlier findings.**
*   Resolved: B1 layout numbers (small-card and row roles still missing, N5); B2 trial plumbing (`Local.style_trial` → `look()` → `resolve_look`); rail.json flag (mapping rewritten, `appstore/{mod,bar,cmd}.rs` listed); the loader; slot/cap/surface rules; A5 signatures (`resolve.rs:393, 489-683`); the direction source; 68 vs 52 (`bar-size` bound to `AppsStore.rail-width`, E its own PR); the A4 grammar; U2 chip files; `&Accessibility`; legacy compact (by decision); the problem report; `ui-compare.yml`; `ShareError`; P-1; P-5.
*   Partly: B3 Slint contract (N6); B4 Calm CI (N7); clamp mechanics (hit-target pairs, `Clamp` fields, one `RegionSet` vs "content and nav", 1158, 1228); Shell API (N3); mirroring scope (N4); the L3 header (N1); `window_state.rs` (call sites `:418`, `:575` and the source of the limits at save/restore not named); missing files (N9); role plumbing (N2); C8 scoping (N10); P-4 (the path filter is still in U3; L3 touches `window_state.rs`, U1a/L PRs touch `settings_shots.rs`); P-6 (`audit_shots.rs:1119`, `ui/lists.rs:64` not listed).
*   Open: P-2 (B1 still one PR); P-3 (the 15 s timer seam, line 1424).

**New findings**
*   **Major N1** (1541-1544, 618-624). The call chat is a `ChatColumn` with `closable: true` (`app.slint:1852`), like the split pane; a global `size-header-column` makes slim hit the call chat. Name an input (`slim-header` on `ChatColumn`) the call chat sets false.
*   **Major N2** (1123-1128, 1244). The tests must read each `SizeTokens` field back by name; Rust cannot reflect Slint structs. A read-back function is a fifth edit per role; state the kebab-to-snake mapping and the missing-key behaviour of the map-to-struct literal.
*   **Major N3** (1265-1270, 1286-1291, 538-541). No formulas for `content-x`, `content-y`, `content-width`, `overlay-x(w)`; window vs content coordinates unclear; `overlay-x(w)` cannot express right-edge menu offsets or the +4 px flyout in Arabic; "the named values the hit tests use" names none. Add a per-overlay table: literal, `Shell` expression, direction behaviour.
*   **Major N4** (1323-1325). "Rows follow the direction" in `app_rail.slint` and `app_top_bar.slint` has no mechanism (`if` copies barred by K and V). PR #366 already swaps Back/Forward.
*   **Major N5** (1559-1564, 595-597). Row size roles, small-card values, and the floating box's margin/radius/elevation role names are not given.
*   **Major N6** (1385-1387, 1449-1451, 1432-1438). `LookRow.steps` and `look-status` types undefined; no property or command opens the sheet or triggers "closing the sheet reverts"; the tile drawing has no input fields in `LookTile`.
*   **Major N7** (1607-1610). `draw(theme)` cannot apply Calm or prefix `style-calm-…`; give `draw(theme, preset)` and how Calm is applied (Keep or trial).
*   **Major N8** (1484-1487). "The collapsed state starts from the style on each style change" names no engine call; name the `AppsCmd` variant or setter that `look_changed` uses.
*   **Major N9** (1193-1197, 1395-1398, 1575-1581). `save_styles` (Keep → disk) not named. From U1a to L5 the old Settings message-style control writes `appearance.json` while the style owns `messages` and every Keep writes `message_style` back: define the source of truth in that window.
*   **Major N10** (741-742, 1360-1363, 791-792). Rule 5 counts `line` in all token-clean files while "other borders stay as they are"; C1-C7 may merge before C8 and then fail; "chat list rows of `sidebar.slint`" cannot be scoped by a file counter. Order C8 before the sweep and say how the other borders are handled.
*   **Nits.** `style_chip` return type; `StyleChanges` and `ParsedStyle` fields; C8 fixture directory names; the "survives a restart" test has no restart seam; keep `app_rail`/`apps_rail` and `topbar`/`app_top_bar` distinct.

## Re-audit, Stage 9: codebase + style (egm-codebase-details with the style lens)

Every new or changed path, symbol and line cite checked; Create targets absent as expected; cites hold (`resolve.rs:393, 489-683`, `look.rs:48`, `main.rs:683, 1265`, `hooks.rs:279`, `bundle.rs:214`, `ui-compare.yml:38`, `palette.slint:58`, `app.slint:850, 873, 1213-1234`, `.po` 3867/8343).

**Earlier findings.**
*   Resolved: the rail.json Blocker (L1 targets `backend/appstore/{mod,bar,cmd}.rs`, nothing in `rail.json`, Collapse stays a session toggle); `&Accessibility`; `resolve_look` and `note_look`; direction; `Shell` set in `look_changed`; `bar-size` vs `icons-only`; legacy compact; missing files; the problem report; CI steps and path filter (adds `theme_shots.rs`, `settings_shots.rs`, `window_state.rs`); role plumbing; `ShareError`; the B1 heading (Engage → E), "Dense lines" split, budget, `reset`, wording, More apps, log levels.
*   Partly: the screenshot exception list (N6); L3 `window_state` (N7); share-cap constants (N9); the mocked clock seam.
*   Open nits: "the main session is told" (1129); `#### PR` vs table rows (1120); "never on the developer machine" twice (1120, 1680); "both directions" for drags (1332); `plain_start` unnamed (1411); gender agreement reviewer (1420); "the named values the hit tests use" (1291); `lib.rs:10-12` location (1167).

**New findings**
1.  **Blocker (contradicts the code; one-line fix).** L4 (1560-1561) says the "… menu and its 'Compact' item stay"; there is no Compact item in `list-menu` (`sidebar.slint:1154-1182`: previews, times, combined, Muted, Meeting). Compact rows are the "Chat list rows" choice in Settings (`settings_pages.slint:293-297`).
2.  **Major.** A3 creates `styles_file.rs` but only A2 modifies `lib.rs`; `prefs.rs` needs `appearance::StylesFile` exported, so `lib.rs` belongs in A3.
3.  **Major.** L3 (1546-1547) changes the four `y: 60px` offsets but not `height: parent.height - 60px` (`app.slint:1215, 1222, 1229, 1235`): slim panes end 16 px short.
4.  **Major.** L1 (1484-1487) names no `AppsCmd` variant or sender from `look_changed` for the collapsed state (`mod.rs:42`, changed only by `RailCollapse`, `mod.rs:131`).
5.  **Major.** Conventions (1126-1129): the `Sizes`→`SizeTokens` conversion is created by A5; between A2 and A5 "a missing edit (4) fails to compile" is false and Phase 0 PRs have no edit (4) to make.
6.  **Major.** Picture exception list (1689-1692) omits U2 ("Copy look"/"Import" change the Appearance picture) and L2-L4 (rows added to the U1b sheet scene).
7.  **Major.** L3 (1529-1531): call sites `window_state.rs:418` (capture) and `:575` (restore), the source of the style limits at restore, and `ui_tests/window_state.rs` are not listed.
8.  **Nit.** A3 (1183-1185): the 1 MiB cap and `deferred::read_file` are new and untested by the existing tests.
9.  **Nit.** A4 (1213, 1627): new cap constants unnamed; theme caps `MAX_LEN` 200 (pub) and `MAX_BYTES` 800 (private) are hard-coded again in `markdown.rs:1317`; `theme_chip` reuse unstated.
10. **Nit.** `waiting.slint` has 23 `px-ok` lines, not 28 (C5, 1354).
11. **Nit.** `row_fingerprint.rs (Check)` is not a file action; `ui-presets-release2.md (Create)` exists; C8 fixture case names not given.
12. **Nit.** `ui.rs:479` is `:480`; the `style.txt` builder has no named function; name `testing::mock_elapsed_time` for the mocked clock.
13. **Nit.** "12 screens" vs the four layout scenes L1-L4 add: say those are drawn only for their own check.
14. **Nit.** "(Phase 0's grammar, approximate)" and "This design." are filler.


## Applied after the re-audit (2026-12-18)

The author chose to apply every residual Blocker and Major and the one-line Nits without another review (the cap is reached). Author decision: `Lines` edges draw in `fg-subtle`. Measured contrast: IronTeams Dark ≥4.59:1 and IronTeams Light ≥4.30:1 on their lowest pairs, so all 12 built-in themes pass Goal 10. Choices made while filling gaps:
*   `resolve_style` only picks `LineColour { Border, FgSubtle }`, sent as `Theme.layout.line-fg-subtle`;
*   `sidebar-width` defaults to 0 ("never dragged"), so the style's limits apply in Slint;
*   C8 runs before C1-C7, and its `line` and `size` kinds are a ratchet only in the listed files;
*   the `message_style` write-back moves to L5;
*   the path filter moves to A5;
*   the sheet labels the list choice "Chat list";
*   Alternatives Y, Z and AA are added.

Not applied: P-2 (B1 stays one PR; the per-overlay table covers the fallback) and M13 (links for "decided while drafting"). Both are accepted trade-offs. Design: 2,111 lines; `## Detailed Implementation Plan` at line 1392.
