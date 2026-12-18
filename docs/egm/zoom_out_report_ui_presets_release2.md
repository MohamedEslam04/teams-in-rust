# Stage 5: Initial Zoom Out Review — UI style presets, the Look release

*   **Target:** `docs/designs/ui-presets-release2.md` (1,215 lines, full file)
*   **GoldfishContext:** `docs/egm/concepts_brief_ui_presets.md`, `docs/designs/ui-presets-phase0.md`,
    `docs/designs/theme-engine.md`, `crates/ironteams/ui/README.md`
*   **Reviewers:** `egm-zoom-out` (zoom-out-standard), `egm-inventive-catalyst` (Mode: REVIEW)
*   **Date:** 2026-12-18
*   **Setup note:** `theme-engine.md` was untracked in the main checkout and missing from the worktree;
    the zoom-out reviewer read the main checkout's copy. It is now copied into the worktree for
    later stages.

## Zoom Out (egm-zoom-out)

**Verdict: pass with Major findings, no Blockers.** Overview and Problem state what and why; the
root problem (the user "can't find anything to change the UI with") is addressed. Heavy choices
that the author decided in Alternatives A-U are flagged as risk, not reopened.

1.  **Major. Resolver clamps contradict Goal 6 and the "empty report" tests** (lines 100-106,
    371-377, 381-385, 790-795). `FONT_SCALE_MIN` is 0.75 (`appearance/src/prefs.rs:7`); Classic's
    13 px body text gives 9.75 px, and Classic has 9 and 10 px roles. A "no text below 11 px at the
    smallest scale" clamp would alter or report on Classic. The hit-target formula uses the max
    font scale, but the worst case for a minimum is the smallest. Decide what each clamp applies
    to (unscaled role ≥ 11, exemption for Classic's fixed roles, or clamp only the delta a seed
    introduces).
2.  **Major. Two sources of truth for roles** (lines 338-344, 740-742, 770-776, 841-843). Phase 0
    rejected a parallel Rust size model; this adds `ROLES` plus a hand-written per-role conversion
    in `apply_look`. A new role becomes four edits, and the conversion edit is missing from
    Conventions. Generate the conversion and table skeleton from `types.slint`, or push values
    positionally, or at least list the fourth edit.
3.  **Major. Per-account `compact` collapses into a per-device style** (lines 119, 239-240,
    464-467, 133-135, 171-177, 642-648). `compact` is per account (`backend/lists.rs:198, 255,
    2252`). A multi-account user with different values sees one account change, against CUJ 1 and
    Goal 9; Alternative M rejects the same loss for previews. Keep Lines/Dense per account, or state
    the multi-account behaviour.
4.  **Major. The generic loader in A1 is under-specified** (lines 459-466, 751-760, 797-803).
    `ThemesFile::load_from` (`themes.rs:712-784`) has per-field domain checks; the shared part is
    read, parse or rename to `.bad`, return `LoadNote`, and `store.rs` already has `lenient`,
    `load_json` and `prefs_file!`. Extract only `read_object_or_bad`. A3 duplicates the custom-list
    CRUD (`add`, `rename`, `delete`, `reset`, `unique_name`, limit): share it or say why not.
5.  **Major. `ShellFrame` mostly carries constants; its mirror test is tautological** (lines
    246-247, 386-408, 658-664, 860-868). Real mirroring bugs live in Slint placement and are caught
    only by UI tests. `Shell.rtl` duplicates `Theme.rtl`. Confirm the Rust frame earns its place;
    at minimum read `Theme.rtl`, and keep a Rust function only for the list limits.
6.  **Major. Shell decisions Phase 0 handed over are missing** (lines 255-268, 409-424, 903-928;
    Phase 0 lines 505-538). The join-banner offset (only the apps host adds 40 px) is not decided
    per overlay; making it uniform is a visible English change. Audit O21 (row mirroring outside
    Settings) is not covered although Goal 4 and CUJ 3 promise Arabic correctness.
7.  **Major. Critical path and ordering are inconsistent** (lines 526-540 vs 964, 1078-1080).
    Layout waits for B2 and C8; C8 is in Track C behind Phase 0 PR 11; the diagram puts Customize
    after all layout choices. The first ship is gated by the whole sweep, the shell and L1-L5.
    State whether C8 depends on PR 11 or only on A2; let each layout choice add its control as it
    lands, so U1 and Calm do not wait on L1-L5. Alternative A's rejection is thin.
8.  **Major. Seed values no shipped preset uses** (lines 321-336, 357-370, 381-385). Classic and
    Calm never use `Edges::Shadows` or `Tonal`; `Tonal` is the main reason for the cross-axis step.
    Consider `Mixed | Lines` now and the rest with the first preset that needs them, or name the
    CUJ that needs `Tonal`.
9.  **Nit. Altitude drops** (lines 357-367, 492-494, 321-331, 255-268). Multiplier tables, Calm's
    values and a full share line are stated as fixed while Open Questions says they are decided at
    the golden review. Slim header and slim top-band values are never stated.
10. **Nit. "Small shape drawing" on tiles and chips** (lines 157, 475-476, 1143-1144) is close to
    the rejected hand-drawn preview. Say it is static art for built-ins, text for custom and
    imported styles.
11. **Nit. Naming drift** (line 130 vs 213-214, 489, 1105-1106): "Reset style" vs "Reset look".
12. **Nit. "Pixel-identical at every Text size" outruns the gate** (lines 121-122, 171-177, 512):
    `style_shots` runs at one window size and 100% text; the catalogue test covers roles only.
    Restate the coverage limit.

Reuse confirmed: `ResolvedLook` extended, `check_name`/`clean_name` (`share.rs:102, 122`),
`ThemeChip`, `route_theme_preview`, `--reset-theme`, `Motion`, the size budget. Checked: 3,240
combinations, 2,140 remaining literals, `SizeTokens`/`Theme.sizes` present.

## Inventive Catalyst (egm-inventive-catalyst, REVIEW)

No false compromise detected in seeds vs knobs, the real-window preview, `styles.json` or the
Rust/Slint geometry split. Six places still accept a removable trade-off:

1.  **Major. Mirroring by two `HorizontalLayout` orders under `if Shell.rtl`** (lines 411-414,
    906-910). The content layout holds the whole `Sidebar` (about 35 bindings,
    `app.slint:879-914`), the conversation and the split `ChatColumn`; both branches duplicate the
    heaviest subtree, which Alternative K and `ui/README.md` reject. Phase 0 handed the
    `FlexboxLayout`/`row-reverse` option to this design and it was dropped. **Resolution:** one copy
    of each pane placed by `Shell` bindings (`content-x`, `dir`), or `FlexboxLayout` reversed if
    Slint 1.19 allows; a test that counts sub-components or size before and after B2.
    **Liabilities:** hand-written min/max and clamps; Tab order to test; `FlexboxLayout` may behave
    differently.
2.  **Major. Roles declared in several hand-kept places, synced by a test** (lines 338-344,
    740-742, 841-842, 956-958, CUJ 7). **Resolution:** `ROLES` as the single source; generate
    `SizeTokens`, defaults, aliases and the conversion (build.rs or a checked-in xtask output).
    **Liabilities:** generated file can go stale (needs an up-to-date check); rule 4 must read it;
    per-role comments move into the table; changes the merged Phase 0 convention (main session must
    agree).
3.  **Major. "Accessibility wins" vs "no dead controls"** (lines 371-378, 478-482, 522-524, 843).
    Forced lines, zero motion and clamps are only logged; the user sees a picker that changes
    nothing. **Resolution:** `Clamp` carries a reason and the owning seed; Customize shows a
    one-line note under the picker or hides a fully overridden one; the Keep/Revert bar can say
    "2 values adjusted for your text size"; assertable in `look_a11y`. **Liabilities:** msgids and
    Arabic agreement; more sheet state; noisy at large font scales; report must be deterministic.
4.  **Major. Per-account `compact` collapsed into one device value** (lines 463-469, 133-136,
    171-177, 642-648). **Resolution:** a per-account legacy layer: explicit style value wins,
    else that account's stored `compact`, else Classic; "Back to default" clears it.
    **Liabilities:** three-way precedence and its tests; a removal condition for the legacy layer;
    write-back only to the active account must be documented.
5.  **Nit. Fixed 15 s countdown restarted only by changes** (lines 483-486, CUJ 3). A reader who
    explores for 20 s loses the trial. **Resolution:** any interaction with the sheet or bar pauses
    or restarts the countdown; full length after a layout-moving choice. **Liabilities:** a pointer
    parked over the sheet never reverts; mocked-clock tests; definitions for screen readers.
6.  **Nit. Floating box as an overlay with fed-back padding; static list max** (lines 441-447,
    395-401, 1005-1008). **Resolution:** the floating card stays in the layout flow (margin,
    elevation), so overlap cannot happen; the list width clamps at runtime to
    `min(Shell.list-max, window - bar - 480)`. **Liabilities:** no "messages under the box" effect;
    saved and shown widths can differ.
