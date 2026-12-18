# Consolidated review: `docs/designs/ui-presets-phase0.md`

*   **Date:** 2026-12-17
*   **Mode:** consolidated (stages 5 → 6 → 7 → 8 → 9, no checkpoints)
*   **Stage reports:** [zoom_out_report.md](zoom_out_report.md),
    [comprehension_report.md](comprehension_report.md), [critic_report.md](critic_report.md),
    [intermediate_zoom_out_report.md](intermediate_zoom_out_report.md),
    [implementation_readiness_report.md](implementation_readiness_report.md)
*   **Failed reviewers:** none (10 reviewers ran).
*   **Verdict:** not ready. The goal and the root problem are right. One premise is false (text
    size), the Arabic mirroring is much larger than written, the plan has two compile errors, and
    several reviewers' fixes conflict. Stage 8's advice: make a few decisions first, then revise
    once, keeping Phase 0 a pure no-difference refactor.

## Prioritized tasks

### 🔴 Blockers

1.  **Text size premise is false.** 1,126 `font-size: Npx * Theme.font-scale` sites, 10 plain.
    Rewrite the Text size paragraph, the "never compute with a role" rule, Alternative J and what
    the ratchet counts. Options conflict (see Decision 5).
2.  **Arabic mirroring cannot meet Goal 8 / CUJ 2 as written.** Only rail and `area` swap; the
    list/divider/conversation order, divider drag sign, side call panel, `CallMini`, rail flyouts,
    top-bar popups and the banner offset are not handled. Fixing it inside Phase 0 adds scope and
    visible changes (Decision 1).
3.  **`Shell` ↔ `AppsStore` import cycle** (Slint rejects recursive imports) and an `in-out
    icons-only` with no writer.
4.  **`app.slint` exports missing from PR 2 and PR 9**: Rust cannot see new globals; deleting
    `space.slint` breaks `app.slint:97`.
5.  **No Risks & Limits section** (feature-spec standard).
6.  **"Rejected by author" without a source** for alternatives the brief left pending or never
    raised; several rejections restate the choice.

### 🟡 Majors

7.  Parallel size systems not reconciled: `Theme.radius` (24 readers), `Theme.font-*` (~120),
    `SettingsMetrics` (role set for Settings, read by UI tests), `Space` (Decision 8).
8.  Separate `Metrics` global breaks the `apply_look(&Theme)` pattern; `popout.rs` and
    `share_window.rs` missing; `crate::Metrics`/`crate::Edge` name clashes (Decision 4).
9.  Rust `Metrics`/`ShellSpec` models are YAGNI for Phase 0 (Decision 3).
10. The main unknown (code size and run time of global reads, 78 ternary-literal sites, ~3,300
    constants becoming bindings) is measured too late; no fallback named (Decision 6).
11. Guards vs the 7 open fix branches: a failing ratchet and a shared committed baseline break or
    conflict with every wave; the document disagrees with PR 1 already in progress (Decision 9).
12. Size budget: per PR against a movable baseline compounds; "whole sweep budget" undefined
    (Decision 10).
13. Overview promises more than the counted kinds deliver: ~1,522 width/height and 282
    border-width literals uncounted; Calm's "borders instead of shadows" not reachable
    (Decision 7).
14. Role rules contradict (one kind everywhere vs exact values that differ today); no catalogue,
    no review rule; ~5-7 hand copies per role; PR 2 must invent role names for atoms the waves
    are rewriting (Decisions 3, 11).
15. Zero-pixel proof is narrower than claimed (~13 scenes vs ~410 audit scenes); Goal 6 and
    section 5 lists differ (Decision 13).
16. Engage 16px move contradicts Goals 6/9, CUJ 1 and the NFR (Decision 12).
17. 52/46 in the More-menu click test are top-bar offsets, not rail values: remove from Goal 7.
18. Rollback statement wrong; use theme-engine's "reverted only after every PR that depends on it".
19. Run-time claim ("costs the same") contradicts the unmeasured open question.
20. Sweep file ownership: `settings_kit.slint` twice; `settings_widgets.slint` and 7 call molecules
    in PR 4; PR 8 atom remainder impossible; `theme_editor.slint` missing from PR 9.
21. PR 10 lacks an overlay list (6 elements, not 11), the rail/area Slint structure, Engage width,
    `SearchDropdown`, and the Rust test readers (`app_bar.rs`, `appstore.rs`).
22. `style_shots` not actionable: private helpers, no scene/state table, unstable Arabic names,
    real person's name in `theme_shots` fixtures, 600 s timeout, Settings › Appearance duplicated.
23. Rule 5 grammar and self-test cases undefined (ternaries, comments, multi-property lines,
    path base, folder matching, `--update` idempotence).
24. Verification: no UI test for `Shell` values or Arabic positions (precedent
    `right_to_left_mirrors_the_preview`); PR 11's "English zero difference" unenforced under
    `visual-change`.
25. Self-containment: no Terms section; `Look`, `apply_look`, Engage, rail, ratchet, waves,
    audit IDs, Calm undefined; brief and audit not linked; Release 1 = Phase 0 not said.
26. No Supersedes section (brief asks for one against theme-engine non-goals).
27. Claims that outrun evidence: compiler-copy rule, "zero hard-coded numbers" with an uncapped
    `px-ok`, error naming "the token to use", "about 9%", "a tenth of the work", "80-120 roles".

### 🟢 Nits

28. Mixed bullet markers; long line 301; `text` fence for Slint pseudo-code; Alt J labelled as
    rejection; "Out of scope here" under Alternatives; no alternative for the ratchet design.
29. Counts not pinned to a commit and not reconciled (4,000 vs 3,650; 66 vs 68; 555-575 vs 560);
    line numbers will drift after the waves.
30. Answered open question (call screen); `banner-height` source; `ui-diff` undefined;
    elevation naming; Goal 4 vs section 3 kinds; stale "Create/Modify" for the design and README;
    stale EGM.md files; logging place and set name; `compare-shots.sh` conditional entry; path
    filter redundancies; derives for new types.

## Decisions the author must make before revising (from stage 8)

1.  Mirroring in Phase 0: keep with a full shell table / separate track and design after waves 2
    and 5 / defer to Release 3 prerequisites.
2.  Shell geometry if kept: Slint-only `Shell` (window size from `app.slint`, `beside-rail`) /
    Rust `ShellSpec` + Slint / only fix Engage and name the 48px.
3.  Rust `Metrics` model now or in Release 2.
4.  Roles on `Theme` or a separate non-clashing global.
5.  Text size: alias multiplies by `font-scale` (existing `Theme.font-body` pattern) / Rust
    pre-scales / multiply at each site.
6.  Spike on dev first (measure size and run time) or measure in PR 3; fallback if over budget.
7.  Kinds in scope: five kinds with a narrowed promise / add height and border-width.
8.  Fate of `Theme.radius`, `Theme.font-*`, `SettingsMetrics`, `Space`.
9.  Guards vs open fix branches: after the waves / merge-base comparison / report-only until then.
10. Size budget: one cumulative percentage / per PR plus total.
11. Exact-value roles or a unification `visual-change` PR first (theme-engine PR 1b precedent).
12. Engage 16px: declared change in Phase 0 / its own small PR.
13. Proof reach: `style_shots` subset of `audit_shots` with stated limits / area audit scenes per PR.

## Traceability matrix

| Task | Raw findings |
| --- | --- |
| 1 | I1, Z6, D-B1, T-M6, comprehension 5, stage 8 finding 2 |
| 2 | D-B2, Z4, I2, S-M4, D-M2, stage 8 finding 1 |
| 3 | R-B1, C-B2, comprehension 11 |
| 4 | R-M1, C-B1 |
| 5 | S-B1, D-M9 |
| 6 | S-B2, D-N3, T-N21, comprehension 2 |
| 7 | Z1, D-M4, I (outside lens), stage 8 finding 6 |
| 8 | Z2, D-N1, D-N4, R-M2, C-M1 |
| 9 | Z3, stage 8 finding 3 |
| 10 | I6, D-M8, T-M8, stage 8 finding 4 |
| 11 | I3, D-M5, S-M2, T-M10, comprehension 10, stage 8 finding 7 |
| 12 | D-M6, comprehension 7, T-N13, T-N24 |
| 13 | D-M3, S-M6, T-N5, stage 8 finding 5 |
| 14 | Z5, D-M11, T-M5, I4, I5, Z9, R-M8, C-M5 |
| 15 | D-M7, T-M12, comprehension 8, Z7 |
| 16 | S-M3, T-M1, comprehension 6, stage 8 finding 10 |
| 17 | Z4, D-M1, comprehension 9 |
| 18 | T-M9, D-M10 |
| 19 | T-M8, D-M8 |
| 20 | C-M4, R-M7, Z10 |
| 21 | R-M4, R-M5, R-M6, C-M3 |
| 22 | R-M3, C-M2, Z7 |
| 23 | R-M9, C-M6 |
| 24 | R-M11, C-M6 |
| 25 | comprehension 2-3, S-M1, T-M14, T-M11, T-N1 |
| 26 | S-M7 |
| 27 | comprehension 4, T-M3, T-M4, T-M7, T-M13, T-N11 |
| 28 | S-N1 to S-N3, S-N5 to S-N7, T-N17 |
| 29 | S-N4, T-N3, T-N25, P-M1 |
| 30 | Z10, comprehension 12-26, D-N5, D-N6, R nits, C nits, P nits |

## Work already adjusted during the review

PR 1 was already being built by another session. It was told: new gates report-only, compare
against the merge base, `style_shots` built on `audit_shots` scenes with invented names only,
stable Arabic PNG names, split under the 600 s timeout, `visual-change` label on PR 1 itself.
PR 2 is on hold (3 commits on `feat/ui-metrics-model`, no PR) until the decisions above.
