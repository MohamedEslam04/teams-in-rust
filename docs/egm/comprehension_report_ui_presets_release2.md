# Stage 6: Comprehension Test — UI style presets, the Look release

*   **Target:** `docs/designs/ui-presets-release2.md` (FeatureRange 1-732, DetailedRange 733-1215)
*   **Reviewer:** `egm-comprehension`, no document standard, no GoldfishContext (the document alone)
*   **Date:** 2026-12-18
*   **Result:** no Blockers; both ranges could be paraphrased; 15 Major and 11 Nit findings.

# FeatureRange (lines 1-732)

**What this proposes**
IronTeams is a Rust desktop Teams client with a Slint UI. Today users can change colours (themes) but not shape, spacing, lines, shadows, text proportions or window arrangement. The design adds a second axis, a "style" in code and "Look" on screen. A style is six stepped "seeds" (corners, spacing, edges, type ratio, weight, motion) plus six named choices (app bar side/top/icons, message box bar/floating, list width, header, chat list rows, message style). Ready-made presets ship (Classic and Calm), with Crisp, Dense and Cozy later. Look and layout ship together as one release, after Phase 0 (the earlier token work).

A pure Rust "resolver" turns a style, the theme, accessibility settings and direction into every size-role value and a shell frame. It clamps for hit targets (24 px), smallest text (11 px) and radius caps, and reports each clamp. A new Slint `Shell` global computes overlay positions and mirrors the layout for Arabic. Settings gets preset tiles and a Customize side sheet. Every change is applied to the real window as a trial with a 15-second Keep/Revert bar. A style can be saved, shared as an `ironteams-style:1:` text line and imported. It can be reset from the Appearance page, the command palette and `--reset-look`. It is stored in a new `styles.json` that older builds never touch. Classic must stay pixel-identical in English; Arabic Classic changes once because of mirroring.

**How the existing system works, per this document**
Settings › Appearance has colour themes, text size, message style (Bubbles/Flat/Compact) and app bar order. The layout variants are scattered: "Show app names", auto collapse, a dragged sidebar width, chat list previews and compact rows. On dev only text-size roles exist on `Theme`. Radius, padding and shadow roles come from Phase 0 PRs 4-11, which are still open, and Phase 0 leaves about 2,140 literals and the call screen unswept.

The shell is a vertical layout of top bar (48 px), optional join banner, and a horizontal layout of the rail (68 or 52 px) and a content area. The content area holds the list, a divider, the conversation, a second divider and the split chat column. Many overlays are placed with literal numbers (`x: rail-width; y: 48px`, `x: 68px`, `y: 60px`). `app.slint`, `AppRail`, `ChatPaneHeader` and `Composer` never read `Theme.rtl`, so nothing mirrors. Four stores hold appearance values: `appearance.json`, `rail.json`, `window-state.json` and per-account list options. `apply_look` pushes colours, text scale, high contrast, reduced motion and fonts to the windows. No Rust model of sizes exists.

# DetailedRange (lines 733-1215)

**What this proposes**
The work splits into PRs into `dev`, built and tested only in CI. Track A is Rust only: a lenient loader (A1), the style model, role catalogue and resolver (A2), `styles.json` with legacy migration and write-back (A3), the share line (A4), and delivering the resolved style to windows plus the catalogue test (A5). Track B creates the `Shell` global and moves overlays and hit tests onto it with no visible change (B1). It then mirrors the shell for Arabic as the one planned visual change (B2). Track C sweeps the remaining pages in seven area PRs (C1-C7) and adds `line` and `size` role kinds (C8).

After B2 and C8 come five layout PRs (L1 app bar, L2 floating composer, L3 list width and header, L4 list rows, L5 Dense-lines message style and pop-out). Then come U1 (Look section, Customize sheet, trial bar, `look-*` commands, `--reset-look`), U2 (share chip and import) and U3 (Calm's final values, 48 golden pictures, accessibility tests, a CI path filter). Docs updates and a verification plan close the section.

**How the existing system works, per this document**
The relevant existing code includes `ThemesFile::load_from` with its tests, the settings `look.rs` and `push.rs`, and `share.rs` with `theme_chip`. It also has `window_state.rs`, the `AppsStore` (`rail-width`, `icons-only`) and `ListStore.compact`. The pop-out copies only spelling and dictation from `SettingsStore`. The overlay and drag code is in `app.slint`, `apps_rail.slint`, `topbar.slint` and `sidebar.slint`. The existing Settings has a "Show app names" switch and a "Compact" list option.

# Findings

## Major

1.  **Resolver inputs (lines 43-44, 102-103 vs 349-350, 436).** The resolver is said to take window size and to keep a minimum content width, but section 2 lists no window size, line 436 says it "cannot know the window width", and line 389 says the frame comes from choices and direction only. The A2 test (480 px left at 1024 px) cannot hold with Classic's 220-600 limits and a 68 px rail (600 leaves about 350 px). Where the 480 px rule is enforced, and the Narrow/Medium/Wide numbers, are not given.
2.  **Missing values (lines 392, 394, 396, 449, 1030-1032).** Not given: the slim header and top-band values; Narrow/Medium/Wide widths and limits; the smallest and largest font scale; the Shadows elevation ("the reverse", line 366); gap, elev, line and size slot scales for `normalize` (only radius and pad, line 355). Unclear whether "slim" applies to the top band or only to the chat header.
3.  **Hit-target clamp (lines 375-377 vs 103-104).** Uses the max font scale for a minimum height; the minimum scale is the binding case. "Control role pair" is undefined.
4.  **Per-account compact vs Goal 9 (lines 38, 119, 238-240, 466-467, 1054-1056).** Only the active account's `compact` is migrated; other accounts change without the user opening Look, against CUJ 1 and Goal 9. Behaviour on account switch is not stated. Alternative M argues against this for previews.
5.  **Who decides 68 vs 52 (lines 391-393, 423, 435, 466, 871).** `bar_size` comes from choices only, but auto collapse is window-width driven and stays in `AppsStore`. The `Icons` value is never described in Goal 5 and reads like the `top` bar, also "icons only". `bar_edge = end` is never produced by any choice.
6.  **Share line grammar (lines 492-496).** Shown only by example. Seed letters (`p`, `e`/`L`, `t`, `w`, `m`, `n`), key codes (`ab`, `mb`, `lw`, `hd`, `lr`, `ms`) and value slugs are not decoded. `builtin:moss` contains `:` in a `:`-delimited line; colons in names are not addressed.
7.  **Dangling reference (lines 33-34, 164-167, 243).** The style's on-screen name is said to be "decided in Open Questions", which holds only Calm's values; the name is decided at line 243.
8.  **Vocabulary drift (lines 5, 33, 130-131, 281, 489, 876).** "Style" in code, "Look" on screen; Goal 8 "Reset style" vs "Reset look"; `look-*` commands vs `style` file and share line; `Look` is already a Rust struct and `apply_look` means colours.
9.  **"Five Phase 0 kinds" never listed (lines 71-72, 106-107, 330).** The catalogue has eight kinds (line 339), two new; the count does not reconcile with line 943. "Rule 5", "token-clean", "ratchet", "`px-ok`" and "counting grammar" are Phase 0 terms not defined here.
10. **"No new control before U1" vs removed controls (lines 725, 984-986, 1041-1048, 1064-1066).** L1 removes "Show app names", L4 removes "Compact", L5 relabels a message option; their replacements arrive in U1. Whether dev is released in between is not said.
11. **B1 heading wrong (lines 726, 860, 876-877, 1206).** B1 says no visible change, but changes the Engage picture ("the 16 px fix", unexplained); line 1205-1207 lists it as an exception.
12. **Legacy-derived label (lines 176-177 vs 487-488).** CUJ 1 shows "Look: Classic" for a user whose derived style differs from Classic; section 6's rule would show "Classic (changed)".
13. **Ordering (lines 291-292, 536-540, 745-746, 964).** "A and B can start now" conflicts with the baseline PRs that must merge first; "layout waits for B" conflicts with "after B2 and C8", and C8 waits for Phase 0 PR 11.
14. **Two names for similar files (lines 951, 1000-1011, 1157-1163).** `apps_rail.slint`/`topbar.slint` vs `app_rail.slint`/`app_top_bar.slint`, `AppRail`/`AppTopBar`: whether they differ is not said.
15. **`if Shell.rtl` vs Alternative K (lines 413-414, 624-631).** Alternative K rejects `if` branches for losing draft, focus and scroll; whether direction changes at runtime, and what is lost then, is not said.

## Nit

16. Line 166 points to "Technical Plan, section 2" for Calm's values; they are in section 1.
17. Lines 381-384: "each" (combination or preset?) is unclear; the A2 test expects a Tonal-on-dark report; "12 built-in themes, light and dark" is ambiguous; the "12 screens" of the goldens are never listed.
18. `RoleSpec` lacks `surface` in section 1 but has it in A2; the `resolve_style` signature differs across lines 303, 349 and 778-779; `MotionScale` and `RegionSet` are undefined.
19. `Shell.top-apps-width` / `top-apps` / `top_band` drift; `overlay-x(width)` described "as properties" (Slint properties take no arguments).
20. "Dense lines" names both a message style and a chat list row kind (`Dense` in both enums).
21. Undefined terms: "main session"; the `visual-change` label; `style_shots`/`theme_shots`/`settings_shots`/`audit_shots`; "golden pictures"; "chip"; "split", "pop-out", "channel thread"; "the audit", "UI waves"; "the flags a plain start allows" and why the updater is involved; "More apps" vs "View more apps"; "drawn once" and "copies a component into each use" before Alternative K.
22. Mixed PR numbering (Phase 0 plan numbers vs GitHub numbers); which GitHub PR is "PR 3"; 1,522 literals not placed against 3,844; Track C counts sum to about 2,060, not 2,140.
23. With the app bar on top, the Customize sheet at the logical end and the Keep/Revert bar under the top bar may overlap Settings and the profile; not addressed.
24. The "Cancel" that reverts a trial is never located; whether "Back to default" runs as a trial is unspecified.
25. Write-back to `rail.json` when `app_bar` is `Top` is not stated.
26. "The author merged the last two" (lines 26-28) reads like a git merge.
