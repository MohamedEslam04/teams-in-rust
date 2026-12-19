# UI style presets, Phase 0: size roles and a literal guard

*   **Author:** Mohamed Eslam
*   **Status:** Revised after review (2026-12-17)
*   **Date:** 2026-12-17
*   **Code figures measured at:** commit `4d8b86c7` (dev, "Merge pull request #339"). Line numbers
    are re-checked at the start of each PR, because the UI fix waves move them.
*   **Brief:** [concepts_brief_ui_presets.md](../egm/concepts_brief_ui_presets.md), and its
    [decisions after the review](../egm/concepts_brief_ui_presets.md#decided-after-the-review-2026-12-17-author)
*   **Review:** [consolidated_review_report.md](../egm/consolidated_review_report.md) (13 decisions,
    all taken by the author on 2026-12-17)
*   **Superseded in part by:** [ui-presets-release2.md](ui-presets-release2.md): Releases 2 and 3
    are one Look release, and shell geometry and Arabic mirroring are designed there (its
    section "Supersedes").

--------------------------------------------------------------------------------

## Overview

IronTeams is a desktop client for Microsoft Teams written in Rust, with its user interface in
Slint. The plan for UI style presets (see the brief) has three releases:

*   **Release 1 = Phase 0** (this design): groundwork with no visible change.
*   **Release 2**: a Customize panel and two presets, today's look (called `classic` in code; its
    name on screen is chosen in the Release 2 design) and Calm.
*   **Release 3**: layout choices (app bar position, message box shape, pane widths, header,
    chat list rows).

The brief's decisions placed the Arabic mirroring of the shell in Release 1. After the review,
the author moved it to its own track and design (see "Shell and Arabic mirroring (separate
design)"). Phase 0 is now a pure refactor.

Terms used throughout:

*   **Look**: the Rust value `Look` (`crates/ironteams/src/backend/settings/look.rs`) that holds
    what the appearance settings resolve to (colour sets, text size, high contrast and so on).
*   **apply_look**: the Rust function (`crates/ironteams/src/ui/settings/push.rs:110`) that copies
    a `Look` into a window's `Theme` global. It is called for the main window, each pop-out chat
    window and the share window (5 call sites). Phase 0 does not change it.
*   **Theme**: the Slint global in `crates/ironteams/ui/tokens/theme.slint`. It holds the colour
    sets (`content`, `nav`, `call`, each a `Tokens` struct with `out` aliases), the text scale
    (`font-scale`), the direction (`rtl`) and other look values.
*   **kind**: one of the five size kinds Phase 0 covers: radius (`border-radius`), text
    (`font-size`), weight (`font-weight`), pad (`padding*` and `spacing`) and elev
    (`drop-shadow-blur` and `drop-shadow-offset-*`).
*   **literal**: a number written in a component as the value of a property of one of the five
    kinds, as counted by the grammar in Technical Plan, section 4.
*   **role**: a named size on `Theme` that says what a value is for (`radius-card`,
    `text-row-title`), not how big it is.
*   **rail**: the narrow column of app icons at the side of the window
    (`organisms/app_rail.slint`), 68 px wide, or 52 px with icons only.
*   **Engage**: the Viva Engage page (`pages/engage.slint`), drawn as an overlay beside the rail.
*   **ratchet**: rule 5 of `scripts/check-ui-layers.sh`: a file's count of literals per kind may
    go down but not up.
*   **token-clean**: a file or folder listed in `crates/ironteams/ui/token-clean.txt`. It must have
    zero counted literals. Release 2 presets may promise to change only token-clean areas.
*   **waves**: the 7 UI fix branches cut from the UI audit's fix waves:
    `fix/ui-foundation-tooltips-focus` (wave 1), `fix/ui-message-menu` (wave 2),
    `fix/ui-link-targets` (wave 3), `fix/ui-message-surface-composer` (wave 4),
    `fix/ui-shell-chat-list` (wave 5), `fix/ui-dialogs-calendar` (wave 6a) and
    `fix/ui-pages-settings` (wave 6b). They edit the same `ui/` files as Phase 0.
*   **audit IDs** (M6, C14, C15, M10, O21, K2): items of the UI audit,
    `.claude/audits/ui-2026-12-17/report.md`.
*   **Calm**: the first preset other than today's look, planned for Release 2 (brief: larger
    corners, one spacing step more, borders instead of shadows).
*   **zero difference**: no differing pixel in the `ui-compare.yml` comparison of the head with
    the base commit, without the `visual-change` label (Technical Plan, section 6).

Phase 0 does three things, and the person using the app sees no change:

1.  The literals of the five kinds in the files of the main screens become reads of roles on
    `Theme`. Each role holds today's exact value as its Slint default. That is about 1,700 of the
    3,844 counted literals in `crates/ironteams/ui`.
2.  One guard stops new literals (the ratchet, compared with the merge base), and one cumulative
    budget limits how much the generated Slint code grows.
3.  The four size systems that exist today become one: `Theme.radius` and `Space` are deleted,
    `Theme.font-*` and `SettingsMetrics` read roles.

When Phase 0 is done, Release 2 can set role values from Rust, and every token-clean area
follows for the five kinds. Widths, heights and border widths are not roles in Phase 0 (see
Non-Goals).

## The Problem

*   **Presets would not reach most of the app.** `Theme.radius` (`tokens/theme.slint:178`) exists,
    but Rust never sets it, and it has 24 readers against 577 radius literals. `Space`
    (`tokens/space.slint`) is a set of constants read 42 times, all in Settings, against 1,619
    padding and spacing literals. Shadows are 66 separate `drop-shadow-blur` literals in 44
    files. A Calm preset built today would change Settings and a few small parts, and leave the
    rest as it is. That breaks the project rule that a control must change what it says it
    changes.
*   **Text sizes are literals too, although they follow the Text size setting.** Of 1,171 counted
    text literals, about 1,130 are written `Npx * Theme.font-scale` (1,126 in 139 files by the
    review's pattern), so they follow Settings › Accessibility › Text size, and 10 are plain
    `Npx`. `Theme.font-*` (`theme.slint:191-194`) is read 122 times. A preset cannot change a
    text size written at the site.
*   **Four size systems overlap.** `Theme.radius`, `Theme.font-*`, `SettingsMetrics`
    (`molecules/settings_kit.slint:27-41`, read by `ui_tests/settings_layout.rs`) and `Space`
    each hold some sizes. A preset would have to change all four, and new code can pick any.
*   **Nothing stops new literals.** `scripts/check-ui-layers.sh` refuses colour literals outside
    `ui/tokens/` but accepts any `px` value. Every new screen adds to the count.
*   **The generated code is large, and the change could grow it.** The UI already generates about
    196 MB of Rust, and the GUI test build needs about 14 minutes and 12 GB of swap (brief,
    Analysis 4 and 5). A value the compiler folds today becomes a property binding when it reads
    a role. How much that grows the code is not known yet (Technical Plan, section 0).

## Goals

1.  **Size roles on `Theme`.** Each of the five kinds has named roles on the existing `Theme`
    global: a `sizes` struct property whose Slint defaults are today's exact values, plus one
    `out` alias per role. No Rust code sets them in Phase 0.
2.  **The main screens read roles.** Atoms, molecules (except the call molecules), the rail, the
    top bar, the chat list, the chat header, message rows and bubbles, the message box, dialogs,
    organism menus and Settings read their radius, text size, weight, padding and spacing, and
    shadow from roles. Each of those files has zero counted literals and is on the token-clean
    list. This covers the five kinds only.
3.  **One size system.** `Theme.radius` is deleted, `Theme.font-*` are aliases of text roles,
    `SettingsMetrics` reads roles instead of `Space`, and `Space` is deleted.
4.  **No new literals.** CI counts literals per file and kind and fails when a file has more than
    at the merge base. A token-clean file must have none. The error names the file, the line and
    the kind, and points to the roles in `ui/tokens/theme.slint`.
5.  **Generated code size stays within one budget.** The debug `app.rs` may grow at most a fixed
    percentage over its size on dev after the waves merge (measured in PR 2), for the whole of
    Phase 0. The percentage is set from the spike (provisional: 10%).
6.  **Nothing changes for the user.** Every Phase 0 PR shows zero difference on the `style_shots`,
    `theme_shots` and `settings_shots` pictures, in Arabic and English, light and dark. Every
    text size keeps its value at every Text size setting. No new setting, no changed default.

## Non-Goals

*   Presets, the Customize panel, the Keep/Revert bar, `styles.json`, the style share line, the
    preview, recovery commands such as Reset style, and seeds versus separate controls (brief
    decision 4). These are Release 2.
*   A Rust model of the sizes (`Metrics`, `classic()`) and setting roles from `apply_look`.
    Release 2 adds them once brief decision 4 is settled. Readers do not change then, because
    they read alias names.
*   Layout choices: app bar on top, floating message box, folding panes, slim header, card-style
    chat rows. These are Release 3.
*   Shell geometry and Arabic mirroring of the shell. They have their own design (see "Shell and
    Arabic mirroring (separate design)").
*   Width, height, `min-*`, `max-*`, `border-width` and icon sizes. The review counted about
    1,522 such plain literals in 148 files, 282 of them `border-width` in 116 files. Which of them
    Calm needs (for example borders instead of shadows) is decided in the Release 2 spec of Calm.
*   The call screen: `pages/call_window.slint`, the call organisms and the 7 call molecules
    (`molecules/call_*.slint`). The brief gives the call screen shape tokens in Release 2. Its
    literals stay on the ratchet.
*   The other pages and organisms (Activity, Calendar, Teams, Calls, Engage, Find, the apps
    pages and so on): about 2,140 literals in 70 files. They stay on the ratchet with their
    current counts and are swept when Release 2 needs them.
*   Any change to colours or themes, or to the theme share line.
*   Accessibility and consistency fixes from the UI audit (focus ring, contrast, one tooltip, one
    menu frame). These are in the waves.
*   Removing Message density (author decision of 2026-12-17, branch `fix/ui-pages-settings`).
*   The Engage width fix (16 px when the rail is icons only). It ships as its own small
    `visual-change` PR, outside Phase 0 (Detailed Implementation Plan, "Outside Phase 0").
*   Making near-equal values equal (for example 5 px and 6 px radius). See Open Questions.

## Open Questions

*   **Unify near-equal values after the waves?** Wave 2 (M10, one menu frame) and wave 5 (C15,
    one section header) already make some values equal. After the waves merge, recount the
    distinct values per kind and decide whether a unification PR with the `visual-change` label
    is worth it, as theme-engine did for colours (`theme-engine.md`, "Colour unification
    (PR 1b)"). This is a question, not a commitment. Roles keep exact values either way.

Answered during the review: the call screen is not swept in Phase 0 (Non-Goals). Answered by
the spike (Technical Plan, section 0): runtime roles, budget 5%.

## Critical User Journeys (CUJs)

### CUJ 1: A user updates (Goal 6)

*   **Given**: A user on the current release, in Arabic or English, any theme, light or dark, any
    Text size setting.
*   **When**: They update to a build that contains any Phase 0 PR.
*   **Then**: Every screen looks the same, pixel for pixel. Settings has no new controls.

### CUJ 2: A developer adds a component with a literal radius (Goals 4 and 5)

*   **Given**: A branch, after the waves merge, that adds `border-radius: 8px;` to a token-clean
    file, or a new radius literal to any other file.
*   **When**: CI runs `scripts/check-ui-layers.sh`.
*   **Then**: The check fails, names the file, the line and the kind, and points to the roles in
    `ui/tokens/theme.slint` (or to `// px-ok: <reason>` for drawing geometry).

### CUJ 3: A developer moves an area to roles (Goals 1, 2, 5 and 6)

*   **Given**: A sweep PR that replaces the literals of one area with roles holding today's values.
*   **When**: CI runs the screenshot comparison, the literal check and the size step.
*   **Then**: Zero difference in Arabic and English, the area's literal count is zero, the area is
    on the token-clean list, and the generated size is within the budget.

### CUJ 4: Release 2 changes one role (Goal 2)

*   **Given**: Phase 0 is done, and a Release 2 build sets `Theme.sizes` with `radius-card` at
    12 px.
*   **When**: The user opens any token-clean screen.
*   **Then**: Every card there has a 12 px radius, with no edit to any component.

## Technical Plan (Architecture)

### Summary

Phase 0 changes only Slint files, CI and tests. No Rust code in the app changes.

*   `ui/tokens/types.slint` gets `struct SizeTokens`, one field per role.
*   `Theme` gets `in-out property <SizeTokens> sizes`, whose default is today's values, and one
    `out` alias per role, the pattern of `content: Tokens` (`theme.slint:8` and its aliases).
    Text aliases multiply by `font-scale`, like `Theme.font-body` does today.
*   Components read the aliases in place of literals.
*   The ratchet (rule 5 of `scripts/check-ui-layers.sh`) and one size budget in `ci.yml` guard the
    result. `style_shots` proves each step changes no pixel on the screens it draws.

```text
 ui/tokens/types.slint             ui/tokens/theme.slint (global Theme)
 ┌────────────────────────┐        ┌────────────────────────────────────────────┐
 │ struct SizeTokens      │───────▶│ in-out sizes: SizeTokens = today's values  │
 │  radius-* text-*       │        │ out radius-card: sizes.radius-card         │◀── atoms,
 │  weight-* pad-* gap-*  │        │ out text-row-title: sizes.… * font-scale   │    molecules,
 │  elev-*                │        │ out font-body: text-body  (existing names) │    organisms,
 └────────────────────────┘        └────────────────────────────────────────────┘    Settings
                                          ▲                     ▲
          Release 2 only: apply_look ─────┘                     └── SettingsMetrics.* (aliases)
          sets `sizes` from a Rust model
```

### 0. Measurement spike (the gate)

The main unknown is how much the generated code grows when constants become reads of global
properties. A spike answers it before any sweep PR.

*   **Branch:** `feat/ui-tokens-spike`, cut from dev, never merged. Ran on 2026-12-17 at
    `099a42ff` (result below).
*   **Change:** every counted literal in `ui/atoms/` (114 at `4d8b86c7`) becomes a read of a
    `Theme` alias of a `sizes` struct field, as in section 1, with today's values.
*   **Reported:** the size of the debug `app.rs` at the base and at the spike head (as the
    existing "Generated UI code size" step of `ci.yml` prints it), the growth in bytes and
    percent, the growth per replaced literal, and a projection: growth per literal times the
    about 1,700 literals Phase 0 sweeps (and times 3,844, for the whole UI, as information for
    Release 2).
*   **Must show:** zero difference in `ui-compare`.
*   **Decision:** if the projection fits the budget, Phase 0 goes ahead as written, and the
    budget number is fixed from the result. If it does not fit, the **fallback** applies: roles
    become named compile-time constants on `Theme` (`out property <length> radius-card: 4px;`),
    the pattern of `Space`, which the compiler folds, with the same names. The sweep then goes
    ahead unchanged at the call sites, and the Release 2 design revisits how presets apply their
    values.

**Result (2026-12-17, `099a42ff`, CI green).** 118 literals in 14 atoms (radius 37, text 39,
padding and spacing 38, shadow 4) became reads of 69 roles on `Theme`. The debug `app.rs` grew
from 153,196,419 to 153,457,388 bytes (+260,969, +0.17%) and from 1,691,688 to 1,696,095 lines;
sub-components stayed at 3,445, so nothing new was copied into its callers. `ui-compare`: 118
identical of 118. Per replaced literal: about 2,212 bytes, an upper bound that includes the
one-off struct, its defaults and the aliases. Projection: +7.6 MB (+5.0%) for the 3,433 counted
non-weight literals of the whole UI, +8.5 MB (+5.5%) with weights. The about 1,700 literals of
Phase 0 come to about +2.5%. Atoms are generated once; a literal in an organism that Slint
copies into each caller may cost more, so the first organism PR (PR 6) measures again. The
spike passed: Phase 0 goes ahead with runtime roles, and the fallback is not needed. Run-time
cost was not measured (test timings came from different runners and are not comparable).

### 1. Size roles on `Theme`

**Model.** A role names what a value is for: `radius-card`, `radius-chip`, `text-row-title`,
`text-caption`, `weight-row-title`, `pad-dialog`, `gap-row`, `elev-menu`. Each role holds the
exact value used today, so no pixel changes, including the rare values (3, 5, 7, 9, 11, 13 and
15 px radius, 9 and 17 px text).

**Kinds and counts today.** Totals: rule 5 of PR #348 at `4d8b86c7`. Distinct values and most
used: plain `kind: Npx` bindings at the same commit, outside `ui/tokens/`.

| Kind | Counted literals | Distinct values | Most used |
| --- | --- | --- | --- |
| radius (`border-radius`) | 577 | 23 | 4 (286), 6 (102), 8 (56) |
| text (`font-size`) | 1,171 | 17 | 13 (399), 12 (362), 11 (148), 14 (101) |
| weight (`font-weight`) | 411 (about 323 plain, the rest in ternaries) | 3 | 600 (173), 700 (147), 800 (3) |
| pad (`padding*`, `spacing`) | 1,619 | 29 | 8 (363), 6 (222), 12 (220), 10 (196) |
| elev (`drop-shadow-*`) | 66 | 8 | 16 (24), 12 (22), 8 (9) |

**Slint side.**

```slint
// ui/tokens/types.slint
export struct SizeTokens {
    // Cards: message cards, link previews, file cards.
    radius-card: length,
    // The title line of a chat list row. Unscaled: the alias multiplies by font-scale.
    text-row-title: length,
    // The importance badge in the message box. Not scaled today, so not scaled here.
    text-fixed-importance: length,
    weight-row-title: int,
    // ...
}

// ui/tokens/theme.slint, inside `export global Theme`
in-out property <SizeTokens> sizes: {
    radius-card: 8px, text-row-title: 13px, text-fixed-importance: 11px, weight-row-title: 600,
};
out property <length> radius-card: sizes.radius-card;
out property <length> text-row-title: sizes.text-row-title * font-scale;
out property <length> text-fixed-importance: sizes.text-fixed-importance;
out property <int> weight-row-title: sizes.weight-row-title;
```

Components read the aliases (`Theme.radius-card`), never `Theme.sizes` directly. Rule 4 of
`check-ui-layers.sh` already checks that every `Theme.x` read names a declared property, so a
misspelt role fails in CI. Slint generates `crate::SizeTokens` for the property; no other type
of that name exists in the crate. The first draft's `crate::Metrics` and `crate::Edge` clashes
do not arise.

**Naming rules.**

*   `<kind>-<role>`, with kind one of `radius`, `text`, `weight`, `pad`, `gap`, `elev`. `pad` is
    padding; `gap` is `spacing`.
*   A text role whose value does not follow the Text size setting is named `text-fixed-<role>`,
    and its alias does not multiply.
*   `elev-<role>` holds the `drop-shadow-blur` value. No offset literal is counted today; one that
    appears gets `elev-<role>-y` (or `-x`).
*   A pill or circle keeps `border-radius: self.height / 2` (or `self.width / 2`). That is a shape
    rule, not a size, and the ratchet does not count it.
*   A call site reads a role without adding a literal to it. Where a site computes a size from a
    literal today (`SettingsMetrics.radius - 2px` at `settings_kit.slint:312, 501`), the computed
    value becomes its own role. An expression with other inputs (`max(Theme.pad-row, root.inset)`)
    may read a role as one of them.

**Role governance.**

*   The `SizeTokens` struct is the catalogue: one field per role, grouped by kind, each with a
    one-line comment that names the kind of element it is for.
*   One kind of element per role. Two elements share a role only when a preset should always
    change them together.
*   When elements of one kind use different values today, each value gets its own explicit split
    role, named for what differs (for example `radius-menu` and `radius-menu-message`), never one
    role chosen by a ternary.
*   A role is added in the sweep PR that first needs it. There is no list written in advance.
*   A sweep PR lists its new roles in the PR body (name, value, element kind, files that read it).
    The reviewer checks the list against the catalogue for duplicates.

A new role is three edits in two files: the field in `types.slint`, the default and the alias in
`theme.slint`.

**Generated code.** Replacing a literal with a read of a `Theme` alias does not change which
components Slint copies into their users. Per `crates/ironteams/ui/README.md:37-65`, copying
depends on which properties are bound on a component's root and at its use sites, not on
whether the bound value is a literal or a property read. The sweep replaces values only and moves
no binding between a root and a child. Whether the bindings themselves grow the code is what the
spike measures.

### 2. Text size and the Text size setting

Today, about 1,130 text literals are written `font-size: Npx * Theme.font-scale` and follow the
Text size setting. 10 are plain and do not:

| File and line | Value | In Phase 0 |
| --- | --- | --- |
| `molecules/line_editor.slint:102` (property default) | 14 px | swept, PR 5 |
| `organisms/composer_importance.slint:24` | 11 px | swept, PR 8 |
| `organisms/composer_importance.slint:37` | 10 px | swept, PR 8 |
| `organisms/message_row.slint:526` | 12 px | swept, PR 7 |
| `organisms/message_toast.slint:156` | 16 px | swept, PR 7 |
| `molecules/call_reactions.slint:49` and `:90` | 24 px, 36 px | call screen, not swept |
| `organisms/call_mini.slint:113` | 12 px | call screen, not swept |
| `organisms/call_people.slint:72` | 18 px | call screen, not swept |
| `organisms/call_stage.slint:217` | 26 px | call screen, not swept |

*   A scaled site becomes a read of a text role whose alias multiplies by `font-scale`, as
    `Theme.font-body` does (`theme.slint:191-194`). `font-size: 13px * Theme.font-scale` becomes
    `font-size: Theme.text-row-title`. The call site has no arithmetic, and the value is the same
    at every text size.
*   A plain site becomes a read of a `text-fixed-<role>`, whose alias does not multiply.
*   The ratchet counts `13px * Theme.font-scale` as one text literal, so scaled sites are not
    exempt.

So nothing changes for any Text size setting. Making the 10 plain sites follow the setting is a
visible change (Alternative J).

### 3. One size system

| Today | Phase 0 | When |
| --- | --- | --- |
| `Theme.radius` (6 px, `in-out`, never set from Rust, 24 readers in 17 files) | Each reader moves to a role with the value 6 px, named for its element. The property is deleted. | Readers in swept files: their sweep PR. The rest and the deletion: PR 11. |
| `Theme.font-body`, `-small`, `-title`, `-heading` (122 reads in 15 files; `ui_tests/themes.rs:818` reads `font-small`) | Aliases of text roles: `out property <length> font-body: text-body;`. Readers do not change. | PR 3 |
| `SettingsMetrics` (`settings_kit.slint:27-41`; read by `ui_tests/settings_layout.rs:164, 480`) | Stays as the Settings view of the sizes. Its properties read roles instead of `Space` (`page-pad: Theme.pad-settings-page;`). `content-max` (a width) and `row-min` (a height) stay as they are. `settings_kit` and `settings_layout.rs` keep their API. | PR 10 |
| `Space` (`tokens/space.slint`, 7 `out` constants, 42 reads in Settings) | Every read moves to a role or to `SettingsMetrics`. `space.slint` is deleted, with its export at `app.slint:97`. | PR 10 |

### 4. Literal ratchet (rule 5 of `scripts/check-ui-layers.sh`)

**State today.** PR #348 (open, branch `feat/ui-tokens-guards`) adds rule 5 in an interim form:
it compares counts with a committed `crates/ironteams/ui/literal-baseline.txt`, rewritten by
`--update`, and only reports differences (exit 0). `token-clean.txt` (empty) is enforced. Its
message names `ui/tokens/metrics.slint`, which this revision no longer creates.

**Final form (PR 2, after the waves merge).**

*   **One mechanism.** The check counts literals per file and kind at the head and at the merge
    base (`git merge-base HEAD origin/dev`, or `--base <rev>`), and fails when a file's count of
    any kind is higher at the head. There is no committed baseline file: `literal-baseline.txt`
    and `--update` are removed. A count that goes down needs no edit anywhere.
*   **Files.** A new file is compared with zero. A file Git reports as renamed is compared with
    its old path. A deleted file is ignored.
*   **When it fails.** Only after the 7 waves are merged into dev. Until then it stays report-only,
    so no wave has to edit a count or a shared file.
*   **Token-clean list.** `crates/ironteams/ui/token-clean.txt`: one path relative to
    `crates/ironteams/ui/` per line; a line ending in `/` covers every `.slint` file below it;
    `#` starts a comment. Every file it covers must have zero counted literals of every kind.
*   **Escape.** A line ending in `// px-ok: <reason>` is not counted (for example icon drawing
    geometry). An empty reason fails. Every `px-ok` line is printed with its reason in each run,
    so the reviewer sees them.
*   **Message.** `literal: organisms/lists.slint:212: border-radius: 4px is a literal; read a size
    role of Theme (ui/tokens/theme.slint) or end the line with // px-ok: <reason>`. It does not
    name one role, because several roles can hold 4 px.

**Counting grammar.**

1.  **Files:** every `.slint` file under `crates/ironteams/ui/` except `ui/tokens/`.
2.  **Comments** are removed first: `//` to the end of the line, and `/* ... */`, also across
    lines.
3.  **A counted binding** is a property name of one of the kinds followed by `:`, as a binding or
    as the default of a property declaration (`in property <length> font-size: 14px;`):
    `border-radius` (radius), `font-size` (text), `font-weight` (weight), `padding`,
    `padding-left`, `-right`, `-top`, `-bottom` and `spacing` (pad), `drop-shadow-blur`,
    `drop-shadow-offset-x` and `-y` (elev). Its value is the text after `:` up to the first `;` or
    `}` on the same line. Several bindings on one line are each counted.
4.  **In the value**, every `Npx` with N > 0 (whole or decimal) counts once, inside ternaries and
    arithmetic too: `cond ? 4px : 6px` counts 2, `13px * Theme.font-scale` counts 1. For weight,
    every bare whole number counts: `cond ? 700 : 600` counts 2.
5.  **Not counted:** `0px`; a value with no number (`self.height / 2`, `Theme.radius-card`); a
    `px-ok` line with a reason; any other property (`width`, `height`, `x`, `y`, `border-width`,
    `min-*`, `max-*`). `states` and `animate` blocks are counted like any other binding.
6.  **Limit:** a value that continues on the next line is counted on its first line only.

**Self-test.** No test harness for the script exists today. PR 2 adds
`scripts/test-check-ui-layers.sh`, which runs the counter over fixtures in
`scripts/fixtures/ui-literals/` and compares the result with expected counts. CI runs it next to
the check.

| Case | Expected |
| --- | --- |
| `border-radius: 4px;` | radius 1 |
| `border-radius: 0px;` / `border-radius: self.height / 2;` | 0 |
| `border-radius: cond ? 4px : 6px;` | radius 2 |
| `font-size: 13px * Theme.font-scale;` | text 1 |
| `in property <length> font-size: 14px;` | text 1 |
| `font-weight: cond ? 700 : 600;` | weight 2 |
| `padding: 6px; spacing: 4px; border-radius: 2px;` on one line | pad 2, radius 1 |
| `padding-left: 0.5px;` | pad 1 |
| `drop-shadow-blur: 12px; drop-shadow-offset-y: 2px;` | elev 2 |
| `// border-radius: 4px;`, and `/* padding: 8px; */` on one line and across lines | 0 |
| `width: 40px; border-width: 1px;` | 0 |
| `border-radius: 4px; // px-ok: icon geometry` | 0, listed with its reason |
| `border-radius: 4px; // px-ok:` (no reason) | fails |
| a literal in a file under `tokens/` | 0 |
| merge base 2, head 3 (same file) | fails |
| merge base 3, head 2 | passes, no file edited |
| new file with one literal | fails |
| renamed file, same count | passes |
| `atoms/` in `token-clean.txt`, a literal in `atoms/x.slint` | fails |

### 5. Generated code size budget

*   **One budget for the whole of Phase 0**, not per PR: the debug `app.rs` (the newest under
    `target/debug/build`, as the existing "Generated UI code size" step of `ci.yml` finds it)
    may be at most B% larger than its size on dev when PR 2 lands, after the waves.
*   **B = 5%**, set from the spike (projection for Phase 0 about 2.5%, for the whole UI about
    5.5%), checked again with the first organism PR (PR 6). It is a constant in the `ci.yml` step, with the
    base size in bytes and the commit it was measured at.
*   The step prints the size, the base and the share of the budget used, and fails above the
    budget.
*   A PR that needs more changes B in `ci.yml` and says why in its body. There is no movable
    baseline, so the growth of several PRs adds up against one number.
*   The budget stays after Phase 0 until the Release 2 design replaces it.

### 6. Screenshot proof and its reach

*   **`style_shots`** (PR #348, `crates/ironteams/src/ui_tests/style_shots.rs`) draws 12 screens:
    `rail-wide` (the chat view with the rail, top bar, a group chat header, the chat list and
    bubbles), `rail-icons`, `list-no-previews`, `header-1to1`, `messages-flat`, `format-toolbar`,
    `message-menu`, `dialog-forward`, `call`, `call-panel`, `more-menu` and
    `settings-appearance`. Each is drawn in English and Arabic, light and dark, at 1280x800: 48
    pictures. Most screens are `audit_shots` scenes, with its invented names.
*   Two test functions, `style_light_to_png` and `style_dark_to_png`, each run in a process of its
    own (the mocked clock is per process, and each fits the workflow's per-test time limit). File
    names: `style-<screen>-1280x800[-ar]-<light|dark>.png`.
*   `ui-compare.yml` compares these pictures, `theme_shots` and `settings_shots` between the base
    and the head with zero tolerance. A Phase 0 PR must show zero difference without the
    `visual-change` label. Nothing mirrors in Phase 0, so Arabic is held to zero difference too.
*   **Coverage limit.** The proof covers what these pictures show, at one window size and at Text
    size 100%. `audit_shots` has about 410 scenes; most of them (other pages, Calendar, most
    dialogs, hover and focus states, larger text) are not compared on Phase 0 PRs. For a swept
    literal outside the pictures, the evidence is the mechanical replacement with a role of the
    same value and the review of the role list in the PR body.
*   **CI minutes.** `style_shots` adds two picture processes, at the base and at the head, to each
    `ui-compare` run, on top of the existing GUI test build (about 14 minutes on 2 runners). PR 2
    records their run time from the PR #348 runs. No separate CI-minute budget is set here.

### 7. Order of work

0.  Spike on `feat/ui-tokens-spike` (never merged). Gate for steps 2 onwards.
1.  PR 1 (#348): style pictures and the literal report, report-only. Can merge before the waves.
2.  After the 7 waves are merged: PR 2, the guards fail (merge-base ratchet, size budget).
3.  PR 3: `SizeTokens` on `Theme`, `Theme.font-*` as aliases.
4.  PRs 4-10: the sweep, one area per PR.
5.  PR 11: the remaining `Theme.radius` readers, and its deletion.

PRs 4-11 depend on PR 3 and can otherwise land in any order. PR 4 goes first among the sweep PRs
so that molecules can read the roles the atoms introduce. The Engage fix and the shell design
are separate tracks.

## Shell and Arabic mirroring (separate design)

The shell (the rail, the top bar, the content area and the overlays placed over it) uses fixed
positions and does not mirror for Arabic: `app.slint` never reads `Theme.rtl`, and Slint does not
mirror layouts by itself (`theme.slint:186-188`). The review found the first draft's plan too
small for the problem, so this work moves to its own design, written after wave 2 (`M6`, message
menu) and wave 5 (`C14`, rail) merge, and run in parallel with the sweep. That design must cover:

*   The order of the chat list, the divider and the conversation (the `HorizontalLayout` at
    `app.slint:797`), not only the rail and `area` (`app.slint:774`).
*   The sign of the divider drag (`app.slint:855`) and of the split pane drag (`app.slint:1182`).
*   The split pane.
*   The side call panel at `x: root.width - self.width` (`app.slint:1753`), which would cover a
    rail on the right.
*   The `CallMini` clamp (`app.slint:1804`), which clamps between the rail and the right edge.
*   The rail flyouts at `x: AppsStore.rail-width + 4px` (`organisms/apps_rail.slint:289, 327,
    360`).
*   The top-bar popups: the profile card, the More menu and the search dropdown.
*   The join banner offset: only the apps host adds the banner's 40 px (`app.slint:1670`); the
    Teams, Later, Engage and Settings overlays and the call window sit at 48 px. Moving them all
    is a visible change, so the design decides per overlay.
*   52 px and 46 px in the More-menu click test (`app.slint:698-700`) are the More menu's own
    offsets (`organisms/topbar.slint:480-481`), not rail values. The profile card test
    (`app.slint:690-693`) uses 46 px too.
*   The import direction between a shell global and `AppsStore` (`stores/apps_store.slint:171`
    holds `rail-width`). Slint rejects recursive imports, so only one may import the other.
*   The Rust readers of `AppsStore.rail-width` in the UI tests (`ui_tests/app_bar.rs`,
    `ui_tests/appstore.rs`).
*   Row mirroring outside Settings (audit O21).
*   A UI test that compares element rectangles in Arabic and English, like
    `right_to_left_mirrors_the_preview` (`ui_tests/themes.rs:521`).

The alternatives the first draft weighed for this work (shell positions in Slint only, in Rust
only, or with `FlexboxLayout` and `row-reverse`) move to that design.

## Alternatives Considered

Each alternative says where it was decided: in the brief's
[decisions after the review](../egm/concepts_brief_ui_presets.md#decided-after-the-review-2026-12-17-author),
while drafting this design on 2026-12-17, or in the
[review](../egm/consolidated_review_report.md#decisions-the-author-must-make-before-revising-from-stage-8)
of 2026-12-17.

### Alternative A: The full presets plan in one release

Framework, a Customize panel with 15-25 controls, layout choices, and the two presets together.

*   **Pros**: Users get presets in one step.
*   **Cons**: The values a preset would change are literals, the shell cannot take layout choices,
    and the screenshot gate cannot judge whether a preset looks right (brief, Analysis 1, 3, 5).
*   **Decided**: in the brief (phasing into three releases).

### Alternative B: Redesign the default look once, with no preset engine

*   **Pros**: Less work. The brief's zoom-out lens estimates that about 80% of the gap to "better
    than Teams" is the UI audit list, which needs no presets.
*   **Cons**: Gives users no choice, which is the stated goal.
*   **Decided**: while drafting (the brief left it pending). Not a replacement: the audit fixes
    ship in the waves anyway, and Phase 0 builds on them.

### Alternative C: A smaller Phase 0 that ships Calm

Make `Theme.radius` real, use the existing `Space` steps, and ship Calm as a bundle of radius,
spacing and existing settings, with no sweep.

*   **Pros**: Much less work (the brief's design lens estimates a tenth), and users see a preset
    early.
*   **Cons**: Calm would reach the 24 `Theme.radius` readers and the 42 `Space` reads, and none of
    the 3,844 literals. Most screens would keep the old look, against the rule that a control
    changes what it says.
*   **Decided**: while drafting (the brief left it pending).

### Alternative D: Make near-equal values equal first, then use a few steps per kind

Change rare values (for example 5, 7 and 9 px radius) to the nearest common value in
`visual-change` PRs, then use 5-7 fixed steps per kind.

*   **Pros**: Fewer roles. Precedent: theme-engine unified near-duplicate colours before its sweep
    (PR 1b).
*   **Cons**: Every unification PR changes pixels and needs its pictures reviewed, before any sweep
    can start. Waves 2 and 5 already make some values equal, so a recount after them is cheaper.
*   **Decided**: in the review (decision 11: exact values now). Reconsidered after the waves (Open
    Questions).

### Alternative E: A few steps per kind, and rare values stay literals

*   **Pros**: Fastest, and no pixel changes.
*   **Cons**: A preset could not reach the rare values, and the `px-ok` lines would become the new
    home of literals.
*   **Decided**: while drafting.

### Alternative F: A Rust size model in Phase 0

`appearance::Metrics` with `classic()`, a `Look` field, a conversion next to `ui_tokens`, and
`apply_look` setting a separate Slint global (the first draft).

*   **Pros**: The Release 2 path from Rust to Slint exists from the start.
*   **Cons**: One value set has no consumer. It adds about 7 files, a changed `apply_look` and its
    5 call sites, a defaults test, and Rust type-name clashes (`crate::Metrics`, `crate::Edge`).
    It also fixes the shape of the model before brief decision 4 (seeds or separate controls).
*   **Decided**: in the review (decision 3). Release 2 adds the model; readers do not change.

### Alternative G: Roles in a separate Slint global

*   **Pros**: `Theme` stays about colours.
*   **Cons**: Rule 4 of `check-ui-layers.sh` checks only `Theme` and `Fixed` names and would need
    extending. The global's generated Rust name can clash with a future Rust type. `Theme`
    already has the struct-and-alias pattern and is already exported.
*   **Decided**: in the review (decision 4).

### Alternative H: Scale text roles in Rust, or at each call site

*   **Pros**: Rust pre-scaling keeps Slint free of arithmetic. Scaling at the site keeps each
    alias a plain copy.
*   **Cons**: Pre-scaling needs the Rust model (Alternative F) and a Rust round trip on every
    Text size change. Scaling at the site keeps `* Theme.font-scale` at about 1,130 sites,
    arithmetic in atoms and molecules, and a ratchet that must count inside those expressions.
    The alias pattern (`Theme.font-body`) already exists.
*   **Decided**: in the review (decision 5).

### Alternative I: Keep `Space` as a step scale next to the roles

*   **Pros**: Settings keeps working unchanged.
*   **Cons**: Two spacing systems: a preset would have to change both, and new code could pick
    either.
*   **Decided**: while drafting, and confirmed in the review (decision 8). `SettingsMetrics` keeps
    the Settings view.

### Alternative J (deferred, not rejected): Make every text size follow the Text size setting

*   **Pros**: The 10 plain sites (5 of them in the call screen) would follow the setting like the
    other text.
*   **Cons**: A visible change at those sites for every user whose Text size is not 100%, which
    Goal 6 rules out.
*   **Decided**: in the review (decision 5). Deferred to Release 2 or a `visual-change` PR of its
    own.

### Alternative K: A committed literal baseline file

The form PR #348 uses for now: `literal-baseline.txt`, rewritten by `--update`, failing when a
count is higher or lower than its line.

*   **Pros**: Needs no second checkout, and the counts are readable in the repository.
*   **Cons**: Every branch that touches a UI file edits the same file, so parallel branches
    conflict. "Fails when lower" makes every cleanup edit it too.
*   **Decided**: in the review (decision 9). Kept only as the report-only interim until PR 2.

### Alternative L: An allowlist file or a lint inside the Slint build

An allowlist of literal lines (like `scripts/ui-hex-allowlist.txt` for colours), or a check run
by the Slint compiler.

*   **Pros**: An allowlist names each allowed literal; a compiler lint sees parsed values.
*   **Cons**: An allowlist of 3,844 lines moves with every edit around a literal. A compiler lint
    needs a build step or a patched compiler, and would run on every local build; rule 5 runs in
    the existing script.
*   **Decided**: while revising after the review.

### Alternative M: Each sweep PR draws its area's `audit_shots` scenes

*   **Pros**: Much wider pixel proof than 48 pictures.
*   **Cons**: About 410 scenes at the base and the head on 2 runners, on every sweep PR.
*   **Decided**: in the review (decision 13). `style_shots` with a stated coverage limit instead.

### Alternative N: A size limit per PR against a baseline each PR moves

*   **Pros**: Each PR sees its own growth.
*   **Cons**: Growth adds up unbounded: 5% per PR over 9 PRs is about 55%.
*   **Decided**: in the review (decision 10). One cumulative budget.

### Alternative O: The Engage fix inside Phase 0

*   **Pros**: One PR less.
*   **Cons**: A visible change inside a refactor that promises none.
*   **Decided**: in the review (decision 12). Its own small `visual-change` PR.

### Alternative P: Arabic mirroring of the shell in Phase 0

*   **Pros**: Arabic users get a mirrored shell in Release 1, as the brief's phasing said.
*   **Cons**: Mirroring only the rail and `area` gives a half-mirrored shell, and the full list
    (see "Shell and Arabic mirroring") adds visible changes and depends on waves 2 and 5.
*   **Decided**: in the review (decision 1). Its own track and design.

## Risks and Mitigations

| Risk | Mitigation |
| --- | --- |
| Role reads grow the generated code beyond what CI can build. | The spike measures it before any sweep PR; the fallback (compile-time constants with the same names) is named; one cumulative budget. |
| A sweep PR changes pixels outside the pictures. | Roles hold exact values; replacement is mechanical; the PR body lists each role with its value; `theme_shots` and `settings_shots` also run. |
| Roles multiply or overlap. | The catalogue rule, split roles named for what differs, and the role list in each PR body. |
| The waves add, split or rename files. | The inclusion rule (Detailed Implementation Plan, "Conventions"); each PR's file list is re-checked against dev when it starts; the gates fail only after the waves merge. |
| The counter miscounts (ternaries, comments, several bindings on a line). | The counting grammar and the self-test fixtures, run in CI. |
| `px-ok` becomes a way around the check. | A reason is required; every `px-ok` line is printed in each run for the reviewer. |
| Text sizes change at a non-default Text size. | The alias multiplies by `font-scale` exactly as the call site did; a UI test in PR 3 compares an alias with `font-body` at two scales. |
| The merge-base comparison is not available (shallow checkout, local run). | The CI checkout fetches the base; `--base <rev>` for local runs; without a base the check says so and fails in CI. |
| Phase 0 and the shell design both edit `app.slint`. | Phase 0 does not edit `app.slint` except deleting the `Space` export at `:97`. |

### Limits

| Limit | Behaviour at the limit |
| --- | --- |
| Kinds counted | Five. Width, height, `min-*`, `max-*` and `border-width` are not counted or swept. |
| Swept files | The main screens (about 1,700 literals). About 2,140 literals in 70 files stay on the ratchet. |
| Call screen | Not swept; its literals stay on the ratchet. |
| Pixel proof | 48 `style_shots` pictures plus `theme_shots` and `settings_shots`, at 1280x800 and Text size 100%. |
| `px-ok` | Not capped. Listed in every run. |
| Shapes (`self.height / 2`) | Not counted; not roles. |
| A value on several lines | Counted on its first line only. |
| Size budget | Measured on the debug `app.rs` only. |

## Supersedes

*   `theme-engine.md`, Non-Goals (`:178-179`): "Styling individual widgets beyond the token set.
    There is no per-component style language." Phase 0 extends the token set with size roles.
    A per-component style language stays a non-goal.
*   `theme-engine.md`, Non-Goals (`:188-189`): "Layout, density, message style ... Those are
    Phase 2." Phase 0 does not supersede this line; the Release 2 and Release 3 designs will.
*   The brief's phasing (decisions after the review): the Arabic mirroring of the shell leaves
    Release 1 for its own design.
*   The first draft of this design (Status: Proposed): its Rust `Metrics` and `ShellSpec` models,
    the `Metrics` and `Shell` globals, the logging section and PRs 10-11 (shell) are withdrawn.

## Non-Functional Requirements

*   **Build time and memory.** The generated `app.rs` is about 196 MB, and the GUI test build
    needs about 14 minutes and 12 GB of swap. The cumulative budget (Technical Plan, section 5)
    bounds the growth of the whole of Phase 0.
*   **Run time.** Each role read becomes a property binding in place of a folded constant. The
    cost of that per element and per created row is not measured; the spike measures code size
    only (a row-creation number is optional). Colours already reach every row through such
    bindings (stage 8 review). The fallback removes the bindings if the cost proves high.
*   **Security.** Phase 0 reads no input, writes no file and adds no setting.
*   **Observability.** One value set carries no information to log. Release 2 logs the active
    style (brief, Analysis 14).
*   **Rollout and rollback.** The PRs land in the order of Technical Plan, section 7. A PR can be
    reverted only after every PR that builds on it (all sweep PRs build on PR 3). No file on disk
    changes format, so a downgrade needs nothing.

--------------------------------------------------------------------------------

## Detailed Implementation Plan

### Conventions

*   Each `### PR n` heading below is one PR into `dev`. The spike, "Outside Phase 0", "Docs" and
    the Verification Plan are not PRs of Phase 0.
*   Nothing is built or tested on the developer machine. CI on `feat/**` branches is the build.
*   Line numbers are at `4d8b86c7` and are re-checked at the start of each PR.
*   **Every sweep file belongs to exactly one PR** (the table under "PRs 4-10").
*   **Inclusion rule for files the waves add or rename:**
    *   A new file in `atoms/` joins PR 4 (for example `atoms/tooltip.slint`,
        `atoms/focus_ring.slint`).
    *   A new file in `molecules/` joins PR 5 (for example `molecules/empty_state.slint`), unless
        its name starts with `call_` (not swept) or `settings_` (PR 10).
    *   A file split off or renamed from a listed file belongs to the PR of the file it came from.
    *   A new store (`stores/tip_store.slint`) joins PR 4 if it has counted literals.
    *   Any other new organism or page is not swept in Phase 0 and stays on the ratchet, unless a
        sweep PR names it in its body.

### Spike (never merged): `feat/ui-tokens-spike`

*   **Proposed Changes**: As in Technical Plan, section 0. The result (sizes, growth per literal,
    projection, chosen path, budget number) is written into this design's Open Questions and the
    PR 2 body.

### PR 1 (#348, open): style pictures and the literal report

*   **State**: Built on `feat/ui-tokens-guards`; `crates/ironteams/src/ui_tests/style_shots.rs`,
    `audit_shots.rs` (visibility and invented names), `ui_tests.rs`, `ui-compare.yml`, `ci.yml`
    (the size step prints the size of this build's `app.rs`), `check-ui-layers.sh` rule 5
    report-only, `literal-baseline.txt`, `token-clean.txt`, `ui/README.md`. Carries the
    `visual-change` label, because the base has no `style-*` pictures yet.
*   **Proposed Changes**: None needed to merge. Its rule 5 message names
    `ui/tokens/metrics.slint`; PR 2 rewrites it (or PR #348 before it merges).

### PR 2: the guards fail (after the waves)

#### `scripts/check-ui-layers.sh` (Modify)

*   **Proposed Changes**: Rule 5 in its final form (Technical Plan, section 4): counts at the head
    and at the merge base (`--base <rev>` to override), renames followed, multi-line comments
    removed, empty `px-ok` reasons fail, failing instead of report-only, the new message.
    Remove `--update` and the baseline handling. Update the header comment.

#### `crates/ironteams/ui/literal-baseline.txt` (Delete)

#### `scripts/test-check-ui-layers.sh` and `scripts/fixtures/ui-literals/` (Create)

*   **Proposed Changes**: The self-test of Technical Plan, section 4, one fixture file per case
    group, with expected counts.

#### `.github/workflows/ci.yml` (Modify)

*   **Proposed Changes**: The checkout of the job that runs `check-ui-layers.sh` (`ci.yml:79`)
    fetches the merge base; run the self-test before the check. The "Generated UI code size" step
    fails above the budget: constants for the base size, its commit and B (Technical Plan,
    section 5), measured on dev after the waves.

#### `crates/ironteams/ui/README.md` (Modify)

*   **Proposed Changes**: Rule 5 in its final form, the token-clean list, `px-ok`, the size budget.

### PR 3: `SizeTokens` on `Theme`, `Theme.font-*` as aliases

#### `crates/ironteams/ui/tokens/types.slint` (Modify)

*   **Proposed Changes**: `export struct SizeTokens` with the four text roles behind
    `Theme.font-*`: `text-body` (13 px), `text-small` (11 px), `text-title` (20 px) and
    `text-heading` (15 px). Sweep PRs add the rest.

#### `crates/ironteams/ui/tokens/theme.slint` (Modify)

*   **Proposed Changes**: `in-out property <SizeTokens> sizes` with those defaults, the aliases
    `text-body` and so on (multiplied by `font-scale`), and `font-body`, `font-small`,
    `font-title`, `font-heading` (`:191-194`) as aliases of them.

#### `crates/ironteams/src/ui_tests/themes.rs` (Modify)

*   **Proposed Changes**: A test that sets `font-scale` to 1.0 and 1.5 and checks that
    `Theme.text-body` equals `13px * font-scale` and `font-body` equals `text-body`.

#### `crates/ironteams/ui/app.slint`

*   **Proposed Changes**: None. `Theme` is already exported (`:93`); no Rust code sets `sizes` in
    Phase 0.

#### `docs/designs/theme-engine.md` (Modify)

*   **Proposed Changes**: One line under its Non-Goals (`:178-179`) pointing to this design for
    size roles.

### PRs 4-10: the sweep, one area per PR

Each PR, for its files:

*   replaces every counted literal with a role read, adding roles (field and comment in
    `types.slint`, default and alias in `theme.slint`) with today's exact value;
*   moves the files' `Theme.radius` reads to roles;
*   keeps `self.height / 2` shapes;
*   adds its files to `token-clean.txt` (a folder line where it covers a whole folder);
*   shows zero difference in `ui-compare` and stays within the size budget;
*   lists in its body the new roles (name, value, element kind, files) and any new `px-ok` line.

| PR | Area | Files (literals at `4d8b86c7`) |
| --- | --- | --- |
| 4 | Atoms | All of `atoms/` (18 files, 114): `avatar`, `button`, `check`, `chip`, `colour_picker`, `dialog_frame`, `field`, `file_kind`, `heading`, `link_row`, `menu`, `message_text`, `radio_row`, `range_slider`, `reaction_hover`, `scrim`, `search_box`, `widgets`. Folder line `atoms/`. |
| 5 | Molecules | `molecules/` except the 7 `call_*.slint`, `settings_kit` and `settings_widgets` (32 files, 290): `apps_kit`, `background_tile`, `calendar_widgets`, `card_view`, `cards`, `code_block`, `date_time_field`, `delivery_mark`, `dial_keys`, `drop_zone`, `emoji_grid`, `gif_picker`, `info_tip`, `level_meter`, `line_editor`, `loop_editor`, `mention_input`, `mention_picker`, `message_menu`, `message_table`, `oof_notice`, `people`, `person_picker`, `pinned_banner`, `reaction_picker`, `save_format_menu`, `seen_by`, `select_bar`, `snippet_picker`, `spelling`, `teams_widgets`, `voice_player`. |
| 6 | Rail, top bar, chat list | `organisms/`: `app_rail`, `apps_rail`, `app_top_bar`, `topbar`, `sidebar`, `lists`, `chat_list_extras`, `communities_section`, `web_parity` (9 files, 249). |
| 7 | Chat header, messages | `organisms/`: `chat_header`, `chat_pane_header`, `chat_find_bar`, `message_pane`, `message_row`, `chat_column`, `chat_window`, `channel_posts`, `reaction_card`, `message_toast` (10 files, 302). |
| 8 | Message box | `organisms/`: `composer`, `composer_apps`, `composer_attachments`, `composer_format`, `composer_importance`, `composer_popups`, `composer_send`, `composer_toolbar`, `dictation`, `voice_recorder` (10 files, 282). |
| 9 | Dialogs, organism menus, profile | `organisms/`: `app_dialogs`, `teams_dialogs`, `forward_dialog`, `chat_overlays`, `team_menu`, `profile_card`, `profile_modal`, `profile_parts` (8 files, 238). Menu and tooltip atoms are in PR 4, the message menu molecule in PR 5. |
| 10 | Settings | `pages/settings`, `settings_pages`, `settings_reports_sent`, `settings_snippets`, `settings_shortcuts`, `molecules/settings_kit`, `molecules/settings_widgets`, `organisms/theme_editor` (8 files, 225). Also: `SettingsMetrics` reads roles; every `Space` read moves; delete `tokens/space.slint` and its export at `app.slint:97`; update `ui/README.md:212`. |

Not swept in Phase 0: the call screen (`pages/call_window.slint`, `organisms/call_*.slint`,
`desktop_call_window`, `share_window`, `video_*`, `ongoing_call_strip`, `molecules/call_*.slint`)
and the other pages and organisms.

### PR 11: the last `Theme.radius` readers

#### The 11 remaining reading files (Modify)

*   **Proposed Changes**: `organisms/call_audio_menu`, `call_camera_menu`, `call_keypad`,
    `call_stage` (2), `call_top_bar` (4), `call_transfer`, `video_clip`, `video_preview`,
    `pages/engage` (3) and `pages/storyline` (2) read 6 px roles named for their elements. Their
    other literals stay; they are not added to the token-clean list.

#### `crates/ironteams/ui/tokens/theme.slint` (Modify)

*   **Proposed Changes**: Delete `in-out property <length> radius` (`:178`). Rule 4 then fails on
    any reader left.

### Outside Phase 0: Engage width (`visual-change`)

#### `crates/ironteams/ui/app.slint` (Modify)

*   **Proposed Changes**: Engage (`:1653`, `:1656`) uses `AppsStore.rail-width` in place of
    `68px`. Visible only with the rail icons only (16 px). Lands after wave 5, with the
    `visual-change` label and one approved picture.

### Docs

*   `docs/designs/ui-presets-phase0.md`: this revision. Updated with the spike result.
*   `docs/designs/README.md`: the row for this design describes the revised scope.
*   `docs/designs/theme-engine.md`: PR 3.

### Verification Plan

*   **Compilation/Build**: CI `ci.yml` on each `feat/**` branch, never on the developer machine.
*   **Static analysis**: `scripts/check-ui-layers.sh` rules 1-5, and its self-test from PR 2.
*   **Unit and UI tests**: the font-scale test (PR 3); `ui_tests/settings_layout.rs` unchanged and
    green (PR 10); the existing UI tests that read `Theme`.
*   **Screenshots**: `ui-compare.yml` with zero difference on `style_shots`, `theme_shots` and
    `settings_shots`, in Arabic and English, for PRs 2-11.
*   **Size**: the debug `app.rs` within the budget of `ci.yml`, from PR 2 on.
*   **By hand after the release**: open the app in Arabic and English at Text size 100% and 150%,
    and compare the main screens with the previous release.
