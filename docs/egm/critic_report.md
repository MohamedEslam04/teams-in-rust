# Stage 7: Critic Review: `docs/designs/ui-presets-phase0.md` (FeatureRange 1-486)

*   **Date:** 2026-12-17
*   **Mode:** uninterrupted, single pass
*   **Reviewers:** `egm-design` (feature-spec-standard), `egm-structural` (feature-spec-standard),
    `egm-style`. All completed.

## Part A: Design critic (egm-design)

**Verdict: not ready.** 2 Blockers, 11 Majors, 7 Nits. Not verified: Slint 1.19 `FlexboxLayout`
`row-reverse` (not checked against sources by this reviewer).

### D-B1 (Blocker): The text-size premise is wrong
1,126 `font-size: Npx * Theme.font-scale` in 139 files; only 10 plain `font-size: Npx;` in 8
files (audit 4.1 agrees: about 1,133 uses of `Theme.font-scale`). (a) Keeping the multiplication
means `Metrics.text-x * Theme.font-scale` in 100+ atom/molecule sites, which line 229 forbids;
(b) the ratchet does not count expressions (309), so ~99% of font sizes are exempt; (c)
Alternative J's pros and cons are both false. **Fix:** push pre-scaled text roles from Rust
(`ui_metrics`), 10 unscaled sites get own roles or `px-ok`; or allow `role * Theme.font-scale` and
count any `Npx` inside a value expression. Rewrite the Text size paragraph and Alternative J.

### D-B2 (Blocker): The mirroring as specified cannot meet Goal 8 / CUJ 2
Only `AppRail` and `area` swap. `area` holds `HorizontalLayout { Sidebar, divider, conversation }`
(`app.slint:796-861`), not mirrored: Arabic gives [chat list | divider | conversation | rail].
Divider drag uses `self.mouse-x - self.pressed-x` (`:854`), wrong direction once moved. Call side
`ChatColumn` at `x: root.width - self.width` (`:1752`) covers a right-side rail; `CallMini` clamps
to the right edge (`:1803`); app-bar flyouts at `x: AppsStore.rail-width + 4px`
(`apps_rail.slint:289, 327, 360`); the top bar (profile, More, search dropdown) is not mentioned.
A half-mirrored shell would be locked in as the approved baseline. **Fix:** a table of every shell
child and edge-anchored overlay with its LTR and RTL x formula (list/conversation/split order,
divider sign, split pane, call side panel, `CallMini`, app-bar flyouts, top bar), and Arabic scenes
for them.

### Majors
- **D-M1** 52/46 are the More menu's offsets in the top bar (`topbar.slint:480-481`), not rail
  values; the profile-card click test (`app.slint:689-692`) uses 46 and `root.width - 8px`. Top bar
  publishes its anchors as `out` properties, or exclude from Goal 7.
- **D-M2** `content-y` would move overlays when the join banner shows: only `AppsHost` adds 40px
  today (`:1669`); `TeamsPage`, `LaterPage`, `EngageView`, `SettingsPage`, `CallWindow` sit at
  48px covering the banner (`:1632, 1645, 1653, 1683, 1745`). Who sets `banner-height` is not
  stated. Decide per overlay; add a banner scene.
- **D-M3** Phase 0 does not deliver the Overview promise: ~1,509 plain `width`/`height`/
  `min-height`/`border-width` literals stay (row heights, buttons 26-34, menu rows 30-44, header 60,
  top bar 48, `border-width: 1px` ~258). Calm's "one spacing step more, borders instead of shadows"
  would clip or cannot change. ~600 sizes passed as component properties (`text-size: 12px`,
  `in property <length> text-size: 13px`, `pad`/`corner`/`gap`) are not counted. Add height and
  border-width kinds and count any `Npx` in a length binding or declaration in token-clean files,
  or weaken the Overview and Goal 3.
- **D-M4** Parallel size systems remain: `Theme.radius` (24), `Theme.font-*` (~120),
  `SettingsMetrics` (radius 8, padding, row-min, content-max; read by `settings_layout.rs:164, 480`;
  arithmetic `SettingsMetrics.radius - 2px` at `settings_kit.slint:312, 501`). Map or alias them and
  forbid them in token-clean areas.
- **D-M5** Ratchet "never up" is unenforced (`--update` rewrites freely; `px-ok` unlimited) and
  coupled to the fix waves: every count change fails; wave files (`atoms/tooltip.slint`,
  `atoms/focus_ring.slint`, `stores/tip_store.slint`, `molecules/empty_state.slint`) start at zero;
  parallel `--update` conflicts. Land after the waves, warn-only until then, or compare with the
  merge base.
- **D-M6** No cumulative size cap: 5% per PR against a movable baseline compounds to ~55% over 9
  PRs; 5% of 196 MB is ~10 MB while the build needs 12 GB swap. Fixed Phase 0 total budget against
  the step-1 baseline, one recalibration in step 3, plus a per-PR cap.
- **D-M7** Zero-pixel proof covers much less than claimed: ~13 scenes at one size vs ~410 audit
  scenes the atom/molecule PRs affect. Add a mechanical equivalence check (substitute classic
  values back and diff against base) or run `audit_shots` on base and head for sweep PRs.
- **D-M8** Runtime claim unmeasured: ~3,300 constants become binding-tracked properties on every
  instance, including repeated rows. Measure row creation while scrolling and memory per
  `MessageRow` in the atoms PR; add to stop criteria.
- **D-M9** No Risks & Limits section; no CI-minute budget (brief acceptance criteria require one;
  a third picture process on both 14-minute runners; paths widen to `src/ui/**`); state the
  security position.
- **D-M10** Rollback statement wrong; use `theme-engine.md:839-841` wording.
- **D-M11** No role governance: no catalogue or review rule; 80-120 estimate unbacked; ~5 hand
  edits per role. Catalogue + review rule, generate Slint struct/defaults from Rust, or align with
  brief 8.1 seeds.

### Nits
- **D-N1** `apply_look` takes `&Theme<'_>` (`push.rs:110`) with 5 call sites; "no change of their
  own" (212-214) is inaccurate. Slint global `Metrics` generates `crate::Metrics`, clashing with
  `appearance::Metrics`.
- **D-N2** `compare-shots.sh:46-49, 84` fails on pictures new at head: the first PR needs the
  `visual-change` label; the third test run must be added to both jobs.
- **D-N3** "Rejected by author" without link (brief 392-398); C, D, F, H, I restate; G's "frame of
  lag" unbacked.
- **D-N4** Rule 4 should cover `Metrics.x` and `Shell.x`.
- **D-N5** Defaults test should read every alias, not only `v`.
- **D-N6** Brief section 14 asks for the active style in the problem report (`crates/diag`); a
  debug log line reaches it only if debug logs are included.
- **D-N7** Alternative H depends on the unverified `FlexboxLayout` claim; cite a source.

**Confirmed accurate:** `Theme.radius` never set from Rust; Engage `x: 68px` (`:1652`);
`AppsStore.rail-width` 52/68 (`apps_store.slint:171`); `app.slint` never reads `Theme.rtl`; 555
plain radius literals; 66 `drop-shadow-blur`, no offset literals; CI size step exists
(`ci.yml:246-249`); rules 1-4 exist, so rule 5 is right.

## Part B: Structural (egm-structural, feature-spec-standard)

Heading hierarchy, tables, fences and links are sound. 2 Blockers, 7 Majors, 9 Nits.

### S-B1 (Blocker): No Risks & Mitigations / Limits section
The standard requires one; theme-engine.md has `## Risks and Mitigations` (798) and `### Limits` (812). NFRs (474-483) cover build time, run time and rollback only. Risks are scattered (constant folding 250-253, size limit 106-108/328-329, fix-branch collision 111-112) or missing: role proliferation (80-120 roles, no cap or review rule, 202), `px-ok` abuse (318-319), baseline file as merge-conflict hotspot, Slint root `Rectangle` with explicit `x` regression, first-frame flash before `apply_look` (233-235).

### S-B2 (Blocker): "Rejected by author" without a source (380, 388, 399, 410, 418, 428, 438)
Brief marks B and C "Author decision pending" (brief 311-312); its "Decided after the review" block records only phasing. D, E, F, G are not in the brief's Alternatives Weighed; G is the brief's own suggestion (brief 153). Several rationales restate the decision (C 399, D 410, F 428). Fix: give the technical trade-off (D, E, F Cons already serve) or link the decision record.

### S-M1 (Major): Terminology and traceability gaps
No "Terms used throughout" block (theme-engine.md has one, 17-35). Undefined: `apply_look` (58), `Look` (166), rail (13), Engage (44, 282), More-menu (45), pop-out, share window (59-60), `Theme.rtl` (47), ratchet (68). The Overview never says Release 1 = Phase 0 (brief 394). CUJs have no Goal back-references; Goals 2, 5, 7 have no CUJ.

### S-M2 (Major): Section 6 contradicts Open Question 3 on start time (111-112 vs 360-362)
Step 1 creates baselines that every fix-wave PR would have to edit under the "fails when lower and not updated" rule (312-313); "touch none of their files" (361) is wrong for the baselines.

### S-M3 (Major): "Zero change except Goal 8" is false because of Engage
Goal 9 (86-87), CUJ 1 (120) and NFR (482) vs Engage moving 16px (282-284). Goal 6 (75) vs the mirroring exemption.

### S-M4 (Major): Goal 8 over-claims
"Popups open from the correct edge" (82-83) vs pointer-anchored popups keeping their placement and M6/C14 out of scope (292-295); CUJ 2's "a dialog" (125) not defined as shell-mirrored.

### S-M5 (Major): Size limit status inconsistent
Open Question (106-108) unknown; Goal 5 (73) "an agreed amount"; section 4 (328) and NFR (477-478) settled 5%.

### S-M6 (Major): Overview over-promises Release 2 readiness (29-30)
Tokenised kinds are radius, font-size, weight, padding/gap, shadow only. Calm needs borders instead of shadows (brief 288) and Release 2 covers surfaces and motion (brief 394). `border-width` (321 literals), motion, row heights, avatar and icon sizes are neither tokenised nor excluded in Non-Goals.

### S-M7 (Major): No Supersedes section
Brief 368-370 asks for one (theme-engine.md non-goals at 178-179, 188-189).

### Nits
- S-N1: mixed bullet markers (`-` vs `*`).
- S-N2: line 301 is ~140 characters, unwrapped.
- S-N3: Slint pseudo-code fence at 219-225 tagged `text`.
- S-N4: figures not pinned to a commit; 66 vs audit's 68 shadow literals; 555-575 vs 560 radius.
- S-N5: Alt J under "Reason for Rejection" says "Deferred"; relabel.
- S-N6: "Out of scope here" (465-470) is not an alternative.
- S-N7: no alternative for the ratchet design (existing pattern: `scripts/ui-hex-allowlist.txt` allowlist, or a lint in the Slint build).
- S-N8: Goal 6 (English only) vs section 5 (342) and PR 1 (299-300) requiring Arabic zero diff before mirroring.
- S-N9: the call screen has no step in section 6 and is not in Goal 3's list.

## Part C: Style (egm-style)

No Blockers. 14 Major, 27 Nit. Prose is dry and specific; problems are claims that contradict each other or outrun evidence, and unstable terms.

### Major
- **T-M1** "Zero pixel difference" / "nothing changes" contradicts the Engage fix (75-76, 86-87, 120, 148, 282-284, 299-300, 482). Say "zero difference on the screenshot set" and list Engage as a second exception.
- **T-M2** The Arabic gate is described three ways (75-85, 141, 341-342). State once: zero diff before mirroring, changes in it, zero diff after.
- **T-M3** "No hard-coded numbers left" vs the uncapped `// px-ok` escape, uncounted `0px` and `self.height / 2` (66-71, 318-319), while Alternative E is rejected for creating an exception list (417-419). Say "zero counted literals"; cap `px-ok` or drop the E reason.
- **T-M4** Goal 4 and CUJ 3 promise the error names "the token to use"; the sample message cannot (several roles fit 4px) (70-71, 133-135, 320-321).
- **T-M5** Naming rules contradicted by examples: "(mechanical)" vs a judgment rule; `elev_menu` vs `elev_menu_blur`/`elev_menu_y` (182, 196-198, 205-206).
- **T-M6** "Never compute with a role" vs keeping `* Theme.font-scale` (228-229 vs 242-246).
- **T-M7** "A global read does not make Slint copy a component" outruns `ui/README.md:37-65`, which lists root-bound `drop-shadow-*`, `opacity`, caller `padding`/`spacing` as triggers; elevation roles sit on those roots. Say "replacing a literal with a global read does not change which components are copied".
- **T-M8** NFR "costs the same" (479-480) contradicts the unmeasured constant-folding question (106-108, 250-253).
- **T-M9** "Any PR can be reverted on its own" (482-483) is false: steps depend on each other. Use theme-engine.md's "reverted only after every PR that depends on it".
- **T-M10** "Steps 1-2 touch none of the fix-wave files" (360-361) is contradicted: step 2 edits `push.rs`, which density removal also touches.
- **T-M11** "Wave 6b removes Message density" and "7 UI fix branches now running" are stated as fact; the audit lists 6 proposed branches with 6a/6b optional and K1 density "not in a wave" (96-99, 111, 360, 388-389). Cite and define the waves. *(Coordinator note: the 7 branches exist and the author decided density removal on 2026-12-17 after the audit; the fix is to define the waves and cite that decision, not to weaken the claim.)*
- **T-M12** Screenshot coverage is narrower than the shell PR's zero-difference claim (75-78, 299-300, 333-337); Goal 6 and section 5 lists differ.
- **T-M13** Uncalibrated figures: "about 9% of corner radii" (408), "about a tenth of the work" (396, brief estimate stated as fact).
- **T-M14** Unstable terms: tokens / roles / metrics / values; Rust `Metrics`, Slint `Metrics` and existing `SettingsMetrics` share a name; colour `Tokens` exists. Add "Terms used throughout"; pick one noun.

### Nit
N1 Release 1 not named as Phase 0; "Phase 0" collides with theme-engine's phases (12-13). N2 "Neither can be built" absolute vs Alt C (17). N3 4,000 vs 3,650 (16, 42). N4 "sees no new feature" omits Goal 8 and Engage (20). N5 "every main screen" vs token-clean list (29-30). N6 vague "much bigger" title (50). N7 audit IDs without a link (49, 294-295). N8 "an agreed amount" (72-74). N9 open questions without owner/trigger; Q3 is a decision. N10 "25+" not a count (193). N11 "80-120 roles" no basis (201). N12 share window via `apply_look` unsupported (214). N13 circular budget sentence (252-253). N14 "tests their rules in Rust" also true of the chosen design (264, 421-429). N15 "18 readers one PR at a time" vs single step (273). N16 "newer" and undefined `w` (288-290). N17 line 301 too long. N18 "rule 5" unverifiable from docs (304). N19 "first PR adds style_shots.rs alone" vs step 1 bundling (341). N20 "existing theme line" and debug log in problem report unverified (366). N21 "the reviewers estimate" has no referent; mixed rejection labels; J says "Deferred". N22 "a frame of lag" speculative (436-437). N23 preview already decided in brief (467-469). N24 NFR "stops a sweep PR" overstates (477-478). N25 no commit hash for figures. N26 CUJs lack goal references. N27 define `classic` once (done).
