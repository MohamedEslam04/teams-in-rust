# Stage 8: Intermediate Zoom Out Review: `docs/designs/ui-presets-phase0.md`

*   **Date:** 2026-12-17
*   **Reviewer:** `egm-zoom-out` (zoom-out-standard), with the stage 5-7 reports as context.
*   **Verdict:** not ready to revise yet. The objective is clear and the root problem is right, but
    the earlier fixes pull in different directions; adopting all of them roughly doubles Phase 0
    and ends "groundwork with no visible change". The author must make the decisions in Part 3
    first.

## Claims checked in the code

-   Text size: 1,126 scaled `font-size` sites in 139 files; 10 plain (call_reactions, call_mini,
    call_people, call_stage, composer_importance, `message_row:526`, `message_toast:156`,
    line_editor).
-   Mirroring incomplete: only `AppRail`/`area` swap (`app.slint:773-783`); list/divider/
    conversation in a plain `HorizontalLayout` (`:796-861`); divider drag sign (`:854`); side call
    panel `x: root.width - self.width` (`:1752`); `CallMini` clamp (`:1803`); rail flyouts
    (`apps_rail.slint:289, 327, 360`).
-   52/46 are the More menu's offsets (`topbar.slint:480-481`); the profile menu test (`:692`) uses 46.
-   Only AppsHost adds the 40px banner (`:1669`); Teams, Later, Engage, Settings, CallWindow sit at
    48px (`:1632, 1645, 1653, 1683, 1745`). A banner-aware `content-y` is a visible change.
-   Unused existing pieces: `AppsStore.window-width` fed without Rust (`app.slint:174-175`);
    `AppsStore.rail-width` single source (`apps_store.slint:171`); `SettingsMetrics`
    (`settings_kit.slint:27-41`); `Theme.radius` (24 readers); `apply_look(&Theme)` (`push.rs:110`);
    `Tokens` macro name table (`tokens.rs:21-33`); rule 4 checks `Theme.x` names
    (`check-ui-layers.sh:125-127`).
-   Uncounted sizes: 1,522 plain `width`/`height`/`min-*`/`max-*`/`border-width` literals in 148
    files; 282 `border-width` in 116 files. The critic's "about 600 property-passed sizes" did not
    reproduce: 59 `<length>` declarations with px defaults and 23 direct `text-size`/`pad`/`corner`/
    `gap: Npx` uses.
-   CI runs `check-ui-layers.sh` on every PR (`ci.yml:66`); all 7 `fix/ui-*` branches exist;
    ui-compare `paths` already include `crates/ironteams/ui/**` (`ui-compare.yml:30`).

## Part 1: The proposed fixes taken together

**Needed:** the text-size rewrite (D-B1/I1/Z6); deleting 52/46 (Z4/D-M1); fixing the Engage,
Arabic-gate and rollback contradictions (T-M1/T-M2/T-M9, S-M3); a fate table for `Theme.radius`,
`Theme.font-*`, `SettingsMetrics`, `Space` (Z1/D-M4); one cumulative size budget (D-M6); the guard
vs fix-branch relationship (I3/D-M5/S-M2); cheap doc additions (short Risks and Limits, Supersedes,
glossary, brief links).

**Adds complexity without need (leave out):** I4 golden-file Slint generator; D-M7 equivalence
checker or full `audit_shots` per PR; D-M8 benchmark as a stop criterion (colours already reach
every row through runtime bindings); D-M6's three budget numbers; T-M3 `px-ok` cap and T-M4
value-to-role lookup (reword instead); I3b report-only mode stacked on merge-base on a committed
baseline (pick one); D-M3 height/border-width kinds in Phase 0 (about 1,800 more sites, and
borderless elements have nothing to count: Release 2's Calm spec); section 7 logging and D-N6 (one
value set carries no information); Z5's split-role tracking process (one sentence instead).

**Conflicts:**
-   Text size: I1 (Rust pre-scales) vs Z6 (`role * Theme.font-scale` at sites) vs a simpler third
    option already in the code: the alias multiplies,
    `out property <length> text-row-title: v.text-row-title * Theme.font-scale`, like
    `Theme.font-body` (`theme.slint:191-194`).
-   Where roles live: Z2 (on `Theme`, same `apply_look`, rule 4 for free) vs the design's separate
    `Metrics` (name clash with `appearance::Metrics`, D-N1) vs D-N4.
-   Shell: Z3 + I2 fit together; D-B2 and D-M2 multiply scope and add visible changes.
-   Ratchet: the document (committed baseline, "fails when lower") vs D-M5 (after the waves) vs I3
    (merge base + report-only), which the PR 1 session was already told; document and code disagree.
-   Coverage (D-M7) vs CI-minute budget (D-M9).
-   Rejecting Alternative D vs precedent: theme-engine unified near-duplicate colours before its
    sweep (PR 1b, `theme-engine.md:1090-1095`), and waves 2 (M10) and 5 (C15) unify menus and
    headers anyway.

## Part 2: Is Phase 0 still the simplest path to Release 2?

Not as scoped. Release 2 needs runtime size values on the main screens, a literal guard, a size
budget and a zero-difference screenshot set. It does not need the shell geometry and Arabic
mirroring (a Release 3 prerequisite; the brief staged it at S7, after Calm), the Rust
`ShellSpec`/`Edge`, the Rust `Metrics`/`classic()` (no consumer until a second value set), or the
logging.

Proposed narrower order:

0.  **Spike on today's dev, never merged:** replace the atoms' literals with reads of a global
    `in-out` property and let CI report `app.rs` size (optionally one row-creation number). Named
    fallback: if runtime reads cost too much, sweep to named compile-time constants (the `Space`
    pattern) and revisit how presets apply in Release 2.
1.  **Guards and screenshots after the waves merge:** one ratchet mechanism, `style_shots` as a
    subset of `audit_shots`, one cumulative budget.
2.  **Sweep with Slint-only roles:** today's values as defaults, text roles scaled in their alias,
    roles on `Theme` (or a non-clashing global), `Theme.radius`/`Theme.font-*` folded into roles,
    `SettingsMetrics` pointed at roles instead of `Space`, `Space` deleted. No Rust struct, no
    `ui_metrics`, no defaults test, no logging; Release 2 adds the Rust model when brief decision 4
    is settled, and readers do not change.
3.  **Shell and mirroring as a separate track with its own design,** after waves 5 and 2, covering
    D-B2's full table, the banner decision, top-bar popups and audit O21.

This removes about half of the earlier findings (Z2, Z3, Z9, I2, I4, D-B2, D-M2, D-M11, D-N1, D-N4,
D-N6, S-M4, banner and icons-only).

## Findings

1.  **Blocker:** shell mirroring cannot meet Goal 8 as specified, and fixing it inflates Phase 0
    (evidence above). Split it out (Decision 1).
2.  **Blocker:** the text-size premise is false; the three proposed fixes conflict; the simplest is
    the existing alias pattern.
3.  **Major:** the Rust `Metrics` and `ShellSpec` models are YAGNI for Phase 0 (about 7 files, a new
    `apply_look` signature, a type-name clash, copy-in-six-places, a defaults test; partly
    pre-decides brief decision 4).
4.  **Major:** the main unknown (code size and runtime of global reads) is measured too late; a
    spike on dev answers it now; "stop and revise" has no fallback.
5.  **Major:** the scope promise exceeds the counted kinds; narrow the Overview and Goal 3 to the
    five kinds; leave width/height/border to Release 2's Calm spec.
6.  **Major:** parallel size systems; reuse `SettingsMetrics` instead of new Settings roles; one
    line each for `Theme.radius` and `Theme.font-*`.
7.  **Major:** the guard mechanism differs between the document and the PR 1 in progress; pick one
    (after the waves with a committed baseline, or merge base with no file); drop "fails when lower
    and not updated".
8.  **Major:** several proposed fixes add machinery without need (Part 1 list); leave them out.
9.  **Nit:** rejecting Alternative D ignores precedent; reconsider after the waves merge.
10. **Nit:** the Engage 16px fix is a real bug fix inside a zero-difference PR; move it to its own
    small `visual-change` PR or the mirroring track.
11. **Nit:** the call-screen open question is answered by the plan; close it.

## Part 3: Decisions for the author

1.  Mirroring in Phase 0: (a) keep with the full shell table; (b) separate track and design after
    waves 2 and 5, parallel to the sweep; (c) defer to Release 3 prerequisites (brief S7).
    Reviewer recommends (b).
2.  Shell geometry if kept: (a) Slint-only `Shell` reading `AppsStore.window-width` with
    `beside-rail`; (b) Rust `ShellSpec` + Slint; (c) fix Engage and name the 48px only. Sub: top-bar
    popups in/out; banner in `content-y` for all overlays or today's behaviour; 52/46 out of Goal 7.
3.  Rust `Metrics` now or Release 2: (a) Slint-only roles now; (b) Rust model now with the `Tokens`
    macro pattern, no golden-file generator.
4.  Where roles live: (a) on `Theme`; (b) a separate, non-clashing global with rule 4 extended.
5.  Text size: (a) alias multiplies; (b) Rust pre-scales; (c) at each site with `Npx` in
    expressions counted. Plus the 10 unscaled sites: `px-ok`, unscaled roles, or scale them
    (visible).
6.  Measure first: (a) spike on dev now; (b) in PR 3. Plus the fallback if over budget.
7.  Kinds in scope: (a) five kinds, narrowed promise; (b) add height and border-width (~1,800 sites).
8.  Parallel systems: `Theme.radius` delete/alias; `Theme.font-*` roles/stay; `SettingsMetrics`
    stay (pointed away from `Space`) or fold; `Space` delete.
9.  Guards vs open fix branches: (a) after the waves, committed baseline, failing from the start;
    (b) merge base, no file; (c) report-only until the waves merge. Align PR 1 in progress.
10. Size budget: (a) one cumulative percentage set from the spike; (b) per-PR plus total.
11. Exact-value roles or unify first: (a) exact; (b) a unification `visual-change` PR after the
    waves (theme-engine PR 1b precedent).
12. Engage 16px: (a) declared visible change in Phase 0; (b) its own small PR or the mirroring track.
13. Zero-difference reach and CI cost: (a) `style_shots` subset of `audit_shots` with a stated
    coverage limit and CI-minute budget; (b) the area's audit scenes on each sweep PR.
