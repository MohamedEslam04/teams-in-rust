# Stage 8: Intermediate Zoom Out — UI style presets, the Look release

*   **Target:** `docs/designs/ui-presets-release2.md` (full, 1,215 lines; not edited since Stage 5)
*   **Audited:** `zoom_out_report_ui_presets_release2.md`, `comprehension_report_ui_presets_release2.md`,
    `critic_report_ui_presets_release2.md`
*   **Reviewer:** `egm-zoom-out` (zoom-out-standard)
*   **Date:** 2026-12-18

**Verdict:** the design solves the root problem and Context Sufficiency passes. The review stack
is about 60 distinct findings; about a third of the effort can be saved by removing things from the
design instead of adding mechanisms. 1 new Blocker, 9 Majors, 3 Nits, and a triage of earlier
findings. Alternatives A-U are not reopened except where a decision creates a Blocker.

Verified in code: no `read_object_or_bad` exists (`store.rs` has `load_json`, `lenient`,
`prefs_file!`); `rail.rs` has no "collapsed" field; `main.rs:649-655` loads only regular, semibold
and bold; `SizeTokens` on dev has 4 text roles; `app.slint` reads `rtl` in one unrelated place
(line 1492).

## A. New or under-weighted findings

1.  **Blocker. The share line mixes two grammars** (241, 492-496). Seeds are packed
    (`s3p2eLt1w0m0n1`), choices keyed (`ab=top;mb=float`). Packed seeds cannot have "unknown keys",
    which the design promises; `builtin:moss` puts `:` inside a `:`-delimited line. **Fix:** one
    `k=v;` grammar for everything (`sh=3;sp=2;ed=lines;…;ab=top;th=moss`), theme as a built-in slug.
    One parser, uniform unknown-key handling, no colon problem, an easy cap; no feature lost.
2.  **Major. Speculative seeds: `weight`, `type_ratio`, Edges `Shadows` and `Tonal`** (96, 321-327,
    357-370, 363). Neither preset moves `type_ratio`; `weight` maps to 500/800, which likely render
    as 400/700 (half-dead control); `type_ratio` is the seed that collides with the 11 px floor.
    **Fix:** ship Edges `Mixed | Lines` and the seeds shape, spacing, edges, motion; add the others
    with the first preset that needs them (the model is additive; the keyed share line ignores
    unknown keys). The text-floor contradiction largely disappears, cross-axis step 4 shrinks to
    nothing, the matrix halves (3,240 → 1,620), Customize's Text group holds only message style.
3.  **Major. Too much on one critical path; U1 is a monolith** (526-540, 1078-1135). Split U1:
    first the trial engine, Keep/Revert, recovery and Classic-only tiles; then the Customize sheet.
    Each layout choice adds its control when it lands; Calm waits only on its seeds and the sweep of
    its golden screens. Decouple Arabic mirroring (B2) from the style release (it is needed only for
    Arabic correctness and the top app bar). Put U2 (share) after Calm.
4.  **Major. The call screen sweep (C7, 479 literals) blocks nothing** (943). Make C7 non-blocking for
    Calm and Customize. Restore the brief's rule: a preset may claim only token-clean areas.
5.  **Major. `ShellFrame` fields are mostly constants; `bar_edge = end` is speculative** (390-397).
    The Rust mirror test is tautological. Keep Rust only for what earns it; enforce the minimum
    conversation width in Slint (`min(Shell.list-max, window - bar - 480)`); drop the 480 px at
    1024 px unit test (it cannot hold with a 600 px limit); derive `Shell.rtl` from `Theme.rtl`.
6.  **Major. Legacy migration sources partly missing; shrink the migration** (459-470, 119,
    238-240). `app_bar` derives as `Side` (collapsed is in-memory only); drop the `rail.json`
    write-back. `list_rows` = `Lines | Cards`; keep today's per-account "compact" as is. This removes
    the active-account migration, the `backend/lists.rs` change and its write-back, the "Compact"
    removal in L4, the settings search change and the `Dense` naming collision, and keeps CUJ 1 and
    Goal 9 true for multi-account users. Reject the three-way per-account legacy layer (heavier).

## B. Audit of Stage 6 and 7 findings

### Required (keep, mostly cheap)

*   **Single-tree mirroring** (Stage 7 Blocker 2, inventive #1): one tree placed by `Shell`
    `x`/`width`; `FlexboxLayout` only if verified.
*   **Customize vs Settings z-order**: say that opening Customize closes Settings (or sits above it).
*   **List limits clamp only the derived width**, never the saved `sidebar-width`.
*   **Floating message box as an in-flow card** with margin and elevation (no padding loop, no `if`).
*   **Path filter `crates/appearance/**` moves from U3 to A2.** Clamps, the 3:1 check and step 4 apply
    only to values that differ from Classic; Classic is exempt by an identity test
    (`resolve_style(Classic) == ROLES.classic`). No colour output on `ResolvedStyle`, no retuning of
    theme borders: Classic's own border contrast is a theme-axis problem.
*   **State the resolver's inputs and where the 480 px rule lives** (text fix).
*   **Supersedes section and a short Risks and Limits table** (custom style cap like theme-engine's 50,
    `styles.json` size, share cap).
*   **Fix the B1 heading** (Engage 16 px is a visible change) and the Verification Plan.
*   **Loader:** extract only `read_object_or_bad`; reuse `store.rs`; A1 can merge into A3.
*   **Join-banner offset stays per overlay**, as today (zero English difference).

### Over-engineered or scope creep: do not do

*   Generating `SizeTokens`, defaults, aliases and the conversion with `build.rs` (changes a merged
    Phase 0 convention, adds a staleness check). Instead list the fourth edit (the `apply_look`
    conversion) in Conventions; the catalogue test catches misses. `normalize` and its `slot` column
    are the single biggest complexity driver, but the author chose the hybrid; flagged only.
*   A clamp-reason pipeline with per-picker notes. With fewer seeds, only two overrides are visible
    (High contrast forces Lines, Reduce motion zeroes motion): one static sentence each, or hide the
    picker.
*   Pausing the countdown on interaction: reject (a parked pointer never reverts; the 15 s revert is
    the brief's decision).
*   A golden-picture store: one sentence instead ("goldens are base vs head after the first
    `visual-change` landing"); fix Alternative U's claim that the full set guards Classic.
*   A build-size and CI-time projection study: require C1 and the shell PR to measure, and name the
    ceiling in the Risks table.
*   New Alternatives (side sheet vs page, "More apps", trade-offs for I and N, per-alternative
    links): one line each in the Decisions list.
*   Audit O21 (row mirroring outside Settings): a Non-Goal; scope Goal 4 to the shell.
*   Goal-to-test traceability for every CUJ: narrow Goal 2's wording to what the tests do; no
    layout × theme cross-product, no CUJ per layout choice.
*   Stage 6 #23-25 (sheet/top bar overlap, Cancel location, write-back for Top): PR details; #25
    vanishes with the `rail.json` write-back.

### Findings that point to a simpler design (adopt)

A2, A5, A6 above; Stage 5 #8 (fewer Edges values); Stage 7 design Major 2 (do not derive the app
bar); Stage 5 #3 (keep per-account rows); Stage 7 inventive #6 (in-flow card, Slint list clamp).

## C. Other points

*   **Nit.** Goal 2 and Terms still say the resolver takes window size; fix once at the source.
*   **Nit.** Each new role costs four edits (Slint field, alias, Rust row, conversion); keep `line`
    and `size` roles to the elements the choices change.
*   **Nit.** Keep the Phase 0, theme-engine and brief doc changes to one-line edits.

## Recommended simplifications, in priority order

1.  One keyed share grammar.
2.  Edges `Mixed | Lines`; seeds shape, spacing, edges, motion.
3.  Split U1; decouple Arabic mirroring and the call sweep from Calm; each layout choice adds its own
    control.
4.  Smaller Rust `ShellFrame`; `rtl` from `Theme.rtl`; 480 px enforced in Slint.
5.  Keep per-account chat list rows; drop the `rail.json` write-back.
6.  Classic exempt from clamps and checks by an identity test.
7.  In-flow floating card; single-tree mirroring.
