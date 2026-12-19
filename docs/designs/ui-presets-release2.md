# UI style presets, Release 2: Look page, Customize, layout choices and the shell

*   **Author:** Mohamed Eslam
*   **Status:** Revised after EGM review (2026-12-18), re-audit applied
*   **Date:** 2026-12-18
*   **Code figures measured at:** commit `bd75a1d3` (dev, "Merge pull request #363"), unless a
    figure names another commit. Line numbers are re-checked at the start of each PR.
*   **Brief:** [concepts_brief_ui_presets.md](../egm/concepts_brief_ui_presets.md), and its
    [decisions after the review](../egm/concepts_brief_ui_presets.md#decided-after-the-review-2026-12-17-author)
*   **Review:** [consolidated_review_report_ui_presets_release2.md](../egm/consolidated_review_report_ui_presets_release2.md)
    (8 Blockers, 20 Majors; the fixes and the three choices M2, M3 and M4 were taken by the
    author on 2026-12-18), then the
    [re-audit](../egm/reaudit_report_ui_presets_release2.md) (1 Blocker, about 24 Majors, all
    applied; the line colour of `Lines` was decided by the author on 2026-12-18)
*   **Builds on:** [UI style presets, Phase 0](ui-presets-phase0.md) and
    [Theme engine](theme-engine.md)

--------------------------------------------------------------------------------

## Overview

IronTeams is a desktop client for Microsoft Teams written in Rust, with its user interface in
Slint. Today the user can change the colours of the app in detail (themes, a custom theme
editor, a share line), but not its shape: corner roundness, spacing, lines or shadows, or where
the main parts of the window sit. In the author's words, there is nothing "to change the UI
with".

This design adds a second axis next to the colour theme. On screen it is called **Look**; in the
code it is a **style**. A style sets the shape of the whole app and a bounded set of layout
choices. The user picks a ready-made preset or opens Customize, sees the change on the real
window, and keeps it or lets it revert.

The brief planned three releases (Phase 0 tokens, then look, then layout). On 2026-12-18 the
author combined the last two into one release, the **Look release**: look and layout are
designed together here. Inside it, the controls arrive PR by PR: first the Look section with
recovery, then the Customize sheet, then each layout choice together with its own control. No
build from `dev` loses a control on the way (Technical Plan, section 9). Phase 0 stays a
separate, earlier piece of work (PRs 4-11 in the main session), and this design starts where it
ends.

Terms used throughout:

*   **Look, style, `ResolvedStyle`**: one thing at three levels. "Look" is the name on screen
    (Settings › Appearance › Look, "Reset look"). "Style" is the name in the code (`styles.json`,
    `StyleDef`). `ResolvedStyle` is the value the resolver returns. The existing Rust struct
    `Look` (`backend/settings/look.rs`) is a different thing: everything a window's `Theme`
    global is set to. It gains a `style` field in this design.
*   **seed**: one of four stepped values a style is made of: shape (0-4), spacing (0-2), edges
    (`Mixed` or `Lines`) and motion (0-2). A style also has a `normalize` flag. The user picks a
    step, never a pixel value.
*   **layout choice**: one of five bounded choices (app bar, message box, list width, header,
    chat list rows). Each has two or three named values. Message style is a sixth choice of the
    style, not a layout choice.
*   **preset**: a named style shipped with the app: Classic (today's look, frozen), Calm, and
    later Crisp, Snug and Cozy (working names).
*   **role**: a named size on the Slint `Theme` global (`radius-card`, `text-row-title`), added by
    Phase 0. Every role holds today's value as its default.
*   **resolver**: the pure Rust function `resolve_style` that turns a style, the text size, high
    contrast and reduce motion into every role value, the layout flags and the shell choices. It
    takes no window size and no direction.
*   **shell**: the frame of the main window: the app bar, the top bar, the chat list, the
    conversation, the split pane and the overlays drawn over them (Settings, Teams, Engage, the
    call window and so on).
*   **app bar**: the column of app icons at the side of the window (`organisms/app_rail.slint`,
    "rail" in the code), or, with the Top choice, its icons at the start of the top bar.
*   **top bar**: the 48 px band at the top of the window (`AppTopBar`). Each "bar" in this
    design is the app bar, the top bar, the Keep/Revert bar or the message box's bar shape, and
    is named so each time.
*   **Customize**: the side sheet with the seeds and the layout choices (`look_sheet.slint`).
*   **Keep/Revert bar**: a bar shown while a style change is on trial. It reverts by itself after
    15 seconds without an answer.
*   **PR ids** (A2-A5, B1, B2, E, C1-C8, U1a, U1b, L1-L5, U3, U2): the PRs of this design, listed
    in Technical Plan, section 9, and defined in the Detailed Implementation Plan.

**Terms from earlier designs.** These come from [Phase 0](ui-presets-phase0.md) (see its Terms)
and the project's workflow:

*   **main session**: the line of work that implements Phase 0 PRs 4-11 and merges them into
    `dev`. This design's PRs coordinate with it on shared files.
*   **UI waves**: the 7 UI fix branches cut from the UI audit (Phase 0, Terms, "waves").
*   **the audit**, and audit ids such as O21: the UI audit of 2026-12-17,
    `.claude/audits/ui-2026-12-17/report.md`.
*   **`visual-change`**: the pull request label that lets `ui-compare.yml` accept differing
    pixels; a person approves the pictures.
*   **`*_shots`**: the picture tests. `style_shots`, `theme_shots` and `settings_shots` are drawn
    by `ui-compare.yml` at the base and the head; `audit_shots` (about 410 scenes) is drawn by
    hand and is not part of the gate.
*   **token-clean**: a file listed in `crates/ironteams/ui/token-clean.txt`; it must have no
    counted literals left.
*   **rule 5**: the literal ratchet of `scripts/check-ui-layers.sh`: a file's count of literals
    per kind may go down but not up.
*   **`px-ok`**: a comment that exempts one literal line from rule 5, with a reason.
*   **the five Phase 0 kinds**: radius (`border-radius`), text (`font-size`), weight
    (`font-weight`), pad (`padding*` and `spacing`) and elev (`drop-shadow-*`).
*   **zero difference**: no differing pixel in the `ui-compare.yml` comparison of the head with
    the base commit, without the `visual-change` label.

## The Problem

**For the user.**

*   Settings › Appearance offers colour themes, text size, message style (Bubbles, Flat, Compact)
    and app bar order. Nothing there changes the shape or the arrangement of the window.
*   Someone who finds the Teams look cramped or noisy has no way to get a calmer or denser app,
    short of editing a theme's colours.
*   The few layout variants that exist are scattered and named for their mechanism: "Show app
    names" and auto collapse for the app bar, a dragged sidebar width, "Show previews" and
    "Compact" for the chat list, the format toolbar button in the message box.

**In the code.**

*   **Most sizes cannot change yet.** On dev, `SizeTokens` on `Theme` holds the text roles only
    (PR #356). Radius, padding, spacing and shadow roles arrive with Phase 0 PRs 4-11, which are
    open. `token-clean.txt` is empty; the literal check reports 158 files with literals and 28
    `px-ok` lines.
*   **Phase 0 stops at the main screens.** It sweeps about 1,700 of 3,844 counted literals. About
    2,140 literals in 70 files (Activity, Calendar, Teams, Calls, Engage, Find, the apps pages)
    and the whole call screen stay as literals. A Corners control that changes the chat but not
    Calendar would change some screens and not others, against the project rule that a control
    changes what it says it changes.
*   **Some of what a style needs is not a role at all.** Width, height and `border-width` were
    left out of Phase 0 (about 1,522 literals, 282 of them `border-width` in 116 files). Calm's
    "lines instead of shadows" and the slim header need some of them.
*   **The shell cannot take layout choices.** `app.slint` never reads `Theme.rtl`, and Slint does
    not mirror layouts by itself. Overlays sit at `x: AppsStore.rail-width; y: 48px`, the app
    bar is always the first child of a fixed `HorizontalLayout`, and the chat header is a fixed
    60 px. A top app bar would put every overlay in the wrong place, and in Arabic the panes and
    overlays keep their English places.
*   **Nothing in Rust knows about sizes.** `apply_look` (`src/ui/settings/push.rs:110`) sets
    colours, text scale, high contrast, reduced motion, the clock and fonts. No Rust model of
    sizes or layout exists, so there is nothing to save, share or reset.
*   **Four stores already hold appearance values.** `appearance.json` (message style, and the
    `density` field kept only so old files load), `rail.json` (app bar order, hidden entries,
    auto collapse), `window-state.json` (dragged sidebar width) and the per-account store (chat
    list previews and compact rows). A style has to say which of these it owns.
*   **The quality gate checks pixels, not quality.** `ui-compare.yml` proves a change is a no-op
    against the base. It cannot say whether a new preset looks right, and the contrast check
    covers text colours only.

## Goals

1.  **A style model in Rust.** A style is four stepped seeds (shape 0-4, spacing 0-2, edges
    `Mixed` or `Lines`, motion 0-2), a `normalize` flag, and six choices (app bar, message box,
    list width, header, chat list rows, message style). Classic's step of every seed (the
    middle step of the three numbered seeds, and `Mixed` for edges) is Classic exactly. It
    lives in `crates/appearance`, with no Slint dependency, and presets are data.
2.  **One resolver.** A pure function turns the style, the text size, high contrast and reduce
    motion into every role value, the layout flags and the shell choices. It takes no window
    size and no direction. It clamps values that differ from Classic to fixed rules (hit target
    at least 24 px at the smallest text size, radius at most half the height, smallest text at
    least 11 px) and reports every value it changed. Classic resolves to today's role values at
    both ends of the Text size range (0.75 and 2.0), with high contrast and reduce motion each
    on and off. The resolver reads the text size only for the 11 px check, which never touches
    Classic, so the two ends stand for the whole range. Unit tests run every seed combination.
3.  **The whole app follows the style.** Every page and organism outside the call screen is
    token-clean for the five Phase 0 kinds. The call screen follows shape and spacing only. The
    width, height and border roles a preset or layout choice needs become roles too.
4.  **The shell has one geometry source and mirrors for Arabic.** The app bar, the chat list,
    the conversation, the split pane, and the overlays, flyouts, popups and drag handles of the
    shell read positions from it, never from literals. In Arabic they sit in mirrored order, and
    drags move the right way. The contents of the chat header and the message box, and row
    mirroring outside Settings (audit O21), are not part of this goal.
5.  **Five layout choices and message style**, each value working in both directions:
    *   app bar: side, top (icons at the start of the top bar), icons only;
    *   message box: bar, floating card (in every conversation: main, split, pop-out, channel
        thread);
    *   list width: narrow, medium, wide, which set the default and limits of the chat list
        width (the width the user drags stays the user's);
    *   header: tall, slim;
    *   chat list rows: lines, cards (today's per-account "compact" stays a per-account list
        option);
    *   message style: bubbles, flat, dense lines (today's "Compact", renamed).
6.  **Two presets ship.** Classic is today's look: zero difference in English in every picture
    the gate draws (1280x800, Text size 100%), apart from the Engage fix (PR E, one picture),
    and identical role values at both ends of the Text size range (the identity test). In
    Arabic, Classic changes once, by design: the shell mirrors (Goal 4). That change ships in
    its own PR with the `visual-change` label and approved pictures, and Classic is unchanged in
    Arabic from then on. Calm is the first new preset, with its pictures approved in U3 in
    Arabic and English, light and dark; C7 (its two call pictures) and B2 (its Arabic pictures,
    if B2 lands after U3) change them once more, each with the label.
7.  **Customize on the real window.** Settings shows presets as picture tiles; Customize is a
    side sheet with the seeds and layout choices, the most visible first. Every change applies
    to the real window at once, with the Keep/Revert bar. Closing the sheet or the window without
    "Keep" reverts too.
8.  **Save, share and recover.** The user can save a custom style, export it as one line of text
    and import one (also from a chip in chat, as themes do). "Back to default" is always visible
    on the Appearance page, and "Reset look" works from the command palette and at start-up.
    Settings stays reachable in the same place whatever the style.
9.  **Upgrade and downgrade are safe.** A user who never opens Customize sees no change after the
    update, whatever their old message style, per-account list options or app bar settings,
    apart from the Arabic mirroring of Goal 4. High contrast leaves Classic as today
    (section 2). A build without styles never touches the style file.
10. **The quality gate has three parts.** Classic shows zero difference and passes the identity
    test; Calm has approved pictures; automatic checks pass for every preset: hit targets,
    smallest text, focus ring present, no overlap, and 3:1 non-text contrast for the lines the
    `Lines` edges value draws. Those lines draw in the theme's `fg-subtle` colour, not
    `border` (author, 2026-12-18), and the check asserts that `fg-subtle` is at least 3:1
    against every background a line sits on, on each of the 12 built-in themes and the two
    high-contrast palettes; all of them pass today (Limits). Classic's own borders and
    surfaces, and lines drawn under `Mixed`, stay a theme-axis limit (Non-Goals). The
    generated code is measured against Phase 0's size budget, and a PR over it raises the
    budget with its reason (section 7).

## Non-Goals

*   An icon style or a second icon set (87 of 99 icons have the stroke baked in).
*   Free-length sliders, typed pixel values or per-component style controls.
*   Separate controls for menus, tooltips and dialogs. They follow the shape and elevation roles.
*   A floating side panel, and folding the chat list to icons. Both were deferred in the brief's
    review as the most expensive in geometry.
*   A style per account, for look or layout. One style per device in this release; the theme
    per account already tells accounts apart.
*   Moving the per-account chat list options into the style. Previews, times, combined and
    compact stay per-account list options, unchanged: previews, times and combined in the
    list's … menu (Customize view) and in Settings, compact in Settings › Chat list rows
    (`settings_pages.slint:293-297`).
*   A two-line chat list preview. Today a row has one preview line.
*   The seeds type ratio and weight contrast, and the edges values Shadows and Tonal. They are
    added with the first preset that needs them; the keyed share line ignores unknown keys, so
    older builds still read newer lines (Alternative X).
*   Classic's own border and surface contrast. Several built-in themes draw borders and surfaces
    under 3:1 against their background; that is the theme's colour, not the style's size. A fix
    belongs to the theme axis.
*   Mirroring the contents of the chat header and the message box, and row mirroring outside
    Settings (audit O21).
*   A preset that applies a colour theme by itself. A preset may suggest one; the user clicks to
    use it.
*   Changes to the colour theme share line (`ironteams-theme:1:`) or to the theme editor.
*   Moving app bar order or hidden entries into the style. They are content, not look.
*   A hand-drawn preview of the app for the style (as `ThemePreview` is for colours).
*   The Crisp, Snug and Cozy presets. They are data on top of this release and ship later, each
    with its own approved pictures.
*   Theming desktop notification cards (`--toast-host`).
*   Phase 0 PRs 4-11. They belong to the Phase 0 design and run in the main session; this design
    depends on them.

## Open Questions

*   **Calm's exact values and suggested theme.** The design gives starting values (Technical
    Plan, section 1, "Presets"). They are fixed when Calm's pictures are approved in U3, not
    before.

## Critical User Journeys (CUJs)

### CUJ 1: A user updates and changes nothing (Goals 6, 9)

*   **Given**: A user on the current release, any theme, any Text size, any message style
    (including Compact), any app bar setting, any per-account list options, in English.
*   **When**: They update to the release with styles and never open Look.
*   **Then**: Every screen outside Settings looks the same (zero difference in the gate's
    pictures). Settings › Appearance shows "Look: Classic". A user who had Compact messages sees
    "Message style: Dense lines" with the same rows. Accounts with compact chat list rows keep
    them.

### CUJ 2: Try Calm and keep it (Goals 6, 7)

*   **Given**: Default settings.
*   **When**: The user opens Settings › Appearance › Look and clicks the Calm tile.
*   **Then**: The whole window, every open pop-out, the share window and the desktop call window
    change at once: larger corners, more space, lines instead of shadows, flat messages, slim
    header. The Keep/Revert bar shows a 15-second countdown. "Keep" saves; the tile shows Calm
    as active.

### CUJ 3: Try a layout and let it revert (Goals 4, 7, 8)

*   **Given**: Arabic, Classic.
*   **When**: The user opens Customize, picks "App bar: top", and does not answer the Keep/Revert
    bar.
*   **Then**: The app entries move to the start (right) of the top bar; every overlay (Settings,
    Teams, Engage, apps, call window, flyouts, profile card) opens in the right place. After 15
    seconds the app bar goes back to the side and nothing is saved.

### CUJ 4: Change one seed on top of a preset (Goals 1, 7)

*   **Given**: Calm is active.
*   **When**: The user sets Corners one step rounder and keeps it.
*   **Then**: Only corners change. The tile reads "Calm (changed)", with "Go back to Calm" and
    "Save as my own". Saving asks for a name and stores a custom style.

### CUJ 5: Share and import a style (Goal 8)

*   **Given**: A custom style.
*   **When**: The user clicks "Copy look" and sends the line in a chat. A colleague on IronTeams
    clicks "Preview" on the chip.
*   **Then**: The colleague's window shows the style on trial with the Keep/Revert bar and the
    name. Keys the receiver does not know are listed as ignored. Nothing is saved until "Keep".

### CUJ 6: Recover from a broken look (Goal 8)

*   **Given**: A style the user cannot work with.
*   **When**: The user clicks "Back to default" on Appearance, or runs "Reset look" from the
    command palette, or starts the app with `--reset-look`.
*   **Then**: Classic applies. Custom styles are kept.

### CUJ 7: A developer adds a role (Goals 2, 3)

*   **Given**: A new component needs a radius.
*   **When**: The developer adds a role in `types.slint` and `theme.slint` and forgets the Rust
    catalogue.
*   **Then**: The catalogue test fails and names the role that the Rust table does not know. If
    the developer forgets the role's line in the conversion in `push.rs` instead, the build
    fails (from A5 on; the struct literal has no `..`). A forgotten line in the read-back
    function fails the catalogue test.

## Technical Plan (Architecture)

### Decisions taken by the author

*   **One Look release** with look and layout, after Phase 0 (2026-12-18). The shell geometry and
    mirroring are designed here. In the review (2026-12-18) the author added: the controls
    arrive PR by PR, each layout choice with its own control (section 9).
*   **Seeds, not knobs.** Four stepped seeds plus `normalize` and six choices; no free values.
    The review reduced the seeds from six to four (2026-12-18, Alternative X).
*   **Hybrid seed model.** Seeds transform Classic's role table by default. A preset may set
    `normalize`, which first snaps every role to a clean scale and then applies the seeds.
*   **Whole app.** Every page follows the style; the call screen takes shape and spacing only.
*   **Five layout choices** from the brief's decision; the floating side panel and folding are
    deferred.
*   **`styles.json`**, a separate file that older builds never touch.
*   **Message style moves into the style**, with three values: Bubbles, Flat, Dense lines (old
    Compact, renamed, unchanged on screen).
*   **Chat list rows** are `Lines` or `Cards` and belong to the style. Previews, times, combined
    and compact stay per-account list options (review, 2026-12-18).
*   **Share line `ironteams-style:1:`**, keyed, separate from the theme line.
*   **No per-account style** in this release.
*   **Names:** "Look" / "الشكل" for the feature, "Classic" / "كلاسيكي" for the default, "Calm" /
    "هادئ". Each label is its own msgid with context, for Arabic gender agreement.
*   **Suggested theme:** a button on the preset tile ("Use Moss too"), never applied by itself.
*   **Geometry split:** Rust sends the choices; Slint computes positions from the window size
    and the direction (review, 2026-12-18).
*   **Top app bar** sits inside the top bar, at its start, icons only.
*   **"More apps":** in the top app bar, entries that do not fit go into a "More apps" button,
    which opens the existing "View more apps" panel.
*   **Customize is a side sheet** over the chat view, not a Settings page, so the real window
    stays visible while the user changes it.
*   **Floating message box** in every conversation (main, split, pop-out, channel thread); the
    inline edit box and the call chat keep the bar shape.
*   **Order:** three tracks in parallel (Rust model; shell; remaining sweep). Calm waits only on
    what its own values use; Arabic mirroring, the call screen sweep and sharing do not block it
    (review, 2026-12-18).
*   **Line colour of `Lines`:** the lines that `Lines` adds draw in the theme's `fg-subtle`,
    not `border`, so the 3:1 check passes for real. The resolver only picks which existing
    token the line roles use; it computes no colour (re-audit, 2026-12-18).

### Facts from the code that shape the plan

*   **Shell tree** (`ui/app.slint`): a `VerticalLayout` holds `AppTopBar` (48 px), the optional
    `JoinBanner` (40 px) and a `HorizontalLayout` (`:850`) of `AppRail` (width
    `AppsStore.rail-width`, 68 or 52 px) and the content `area`. Inside `area`, a
    `HorizontalLayout` (`:873`) holds the `Sidebar`, a 5 px divider, the conversation, a second
    divider and the split `ChatColumn`.
*   **Literal positions:** `TeamsPage`, `LaterPage`, `SettingsPage`, `AppsHost` and `CallWindow`
    sit at `x: rail-width; y: 48px`. Only `AppsHost` adds the join banner's 40 px. `EngageView`
    uses a literal `x: 68px`. `CallMini` clamps between `rail-width` and the right edge. The call
    side chat sits at `x: width - self.width` (`:1836-1837`). `ProfileMenu`'s panel sits 8 px
    from the right edge and `MoreMenu`'s 52 px, both at `y: 46px` (`settings.slint:550-551`,
    `topbar.slint:484-485`); the profile flyouts open left of the panel (`settings.slint:971,
    1006`) and `hit-left` (`:502`) says where they start. The `pointer-pressed` hit tests in
    `app.slint` (`:766-779`) repeat those numbers. The three `AppsOverlays` flyouts use
    `x: rail-width + 4px` (`apps_rail.slint:319, 357, 390`). `sidebar.slint` has five popups
    placed by literals relative to their parent: `ch-menu`, `menu`, `item-menu`, `team-menu` and
    `list-menu` (`x: parent.width - 240px; y: 48px`). Toasts and the incoming call card sit
    20 px from the right and bottom edges (`app.slint:1921, 1924`). The Storyline, Shared, Recap
    and Details panes sit at `y: 60px` with `height: parent.height - 60px` inside the
    conversation (`app.slint:1212-1235`); Details also sits at `x: parent.width - self.width`.
    `media.slint:161` is the image viewer's own toolbar offset, not the chat header.
*   **Layers:** z values in use on the root of `app.slint` include 40 (Teams, Later), 41
    (Engage), 45 (call window), 50-51, 59-62, 64-66 (search), 70 (profile and More menus), 75-76
    and 80. 55 and 63 are free.
*   **Widths and drags:** `app.slint:650` derives the list width as
    `min(sidebar-width, max(220px, width - rail-width - 5px - 480px))`. Below
    `AppsStore.narrow-width` (800 px) `single-pane` shows one pane at a time (`:646-649`), and the
    list alone takes `width - rail-width` (`:882`). The split view's `chat-room`, `split-fits`
    and `split-width` (`:654-657`) and the call side chat's width (`:1836`) also subtract
    `AppsStore.rail-width`. The list divider adds the pointer delta (`max(220, min(600, …))`,
    `:931`) and its accessible min, max and step are literals (`:922-926`); the split divider
    subtracts it (`:1258`). `src/window_state.rs` saves the sidebar width (`SIDEBAR_DEFAULT`
    320, 220-600, `sidebar_width_to_save` and `sidebar_width_to_restore` at `:303-309`, called
    at `:418` in `capture` and at `:575` in the restore); the split width is not saved.
*   **File names:** `app_rail.slint` is `AppRail`, the bar of built-in entries; `apps_rail.slint`
    holds the pinned app entries and `AppsOverlays` (the flyouts). `app_top_bar.slint` is
    `AppTopBar`, the 48 px band, a `HorizontalLayout` at `:134`; `topbar.slint` holds the
    search box, Back and Forward, and the More menu.
*   **App bar state:** `rail.json` holds `order`, `hidden` and `auto_collapse`. The collapsed
    state is in memory only (`backend/appstore/mod.rs:42`, toggled at `:131-137`) and resets at
    every start. "Show app names" in Settings toggles that state.
*   **Direction:** `app.slint`, `AppRail`, `ChatPaneHeader` and `Composer` never read
    `Theme.rtl`. PR #366 (not in dev yet) makes the top bar swap Back and Forward by `Theme.rtl`.
*   **Composer** is used 7 times: main and channel (`app.slint`), split, call chat, pop-out
    (`chat_window.slint`), channel thread (`channel_posts.slint`) and inline edit
    (`message_row.slint`).
*   **Heights:** `ChatPaneHeader` is 60 px; `ChatColumn`'s header is 60 px with a close button
    and 52 px without (`chat_column.slint:85`).
*   **Chat list row:** `ChatItem` (`organisms/sidebar.slint`) is 32, 40 or 56 px tall from
    `ListStore.compact` and `show-previews`; the preview is one eliding `Text`.
*   **Look plumbing:** `Look` (`backend/settings/look.rs`) wraps `appearance::ResolvedLook`;
    `look()` calls `resolve_look` at `:48`. `look_changed` (`src/ui/settings/push.rs:127`) builds
    the `Look`, keeps the last one (`ui/settings.rs:139`) and calls `apply_look` (`push.rs:110`),
    which takes one window's `Theme` and is called for the main window, each pop-out, the share
    window and the desktop call window. `Motion` (`ui/tokens/motion.slint`) holds five durations
    and zeroes them under Reduce motion.
*   **Text and fonts:** the smallest font scale is 0.75 (`appearance/src/prefs.rs:7`). Only the
    regular, semibold and bold faces are loaded (`main.rs:649-655`).
*   **Patterns to reuse:** `ThemesFile` load and `.bad` rename, and `LoadNote`
    (`appearance/src/themes.rs:692`); `deferred::read_file` (`appearance/src/deferred.rs:157`);
    `share.rs` `check_name` (refuses `:` already), `clean_name` and the control-character filter;
    `ThemeChip` (`src/markdown.rs:1304`) and `ThemeChipCard` (`molecules/cards.slint:223`);
    `route_theme_preview` (`src/ui/settings/themes.rs:383`) and its route in `main.rs:1265`;
    `--reset-theme` (`main.rs:864`, skipped in demo mode) and `reset_theme_files`
    (`backend/settings/prefs.rs:158`); "Reset theme" in `ui/pages/palette.slint:58`; the list of
    flags a plain start allows (`updater/at_start.rs`); the `drift.txt` section of the problem
    report (`main.rs:683`, `ui/settings/hooks.rs:279`, `diag/src/bundle.rs:214`).
*   **CI:** `ui-compare.yml` runs on `ui/**`, `src/ui/**`, `style_shots.rs` and
    `crates/appearance/**` (`:38`), among others, and runs `style_light_to_png` and
    `style_dark_to_png` by exact name, each under a 600 s limit. The "Generated UI code size"
    step in `ci.yml` holds `BASE_BYTES` 158,905,527 at `38ef4e18` with a 10% budget (5% until
    C8 raised it for the Look release, approved 2026-12-19).
*   **Baseline:** #369, #367, #366 and `fix/ui-page-overflow` touch direction and widths but not
    the shell; they merge into dev before the shell track starts.

### Data flow

```text
           styles.json + trial      themes.json   appearance.json   accessibility
                    │                    │              │                 │
                    v                    v              v                 v
   ┌────────────────────────────────────────────────────────────────────────────────────┐
   │ appearance::resolve_look(…, styles, trial, font_scale, reduced_motion)             │
   │   colours as today, then                                                           │
   │   resolve_style(def, changes, font_scale, high_contrast, reduced_motion)           │
   │                 ─► ResolvedStyle { sizes, motion, shell, layout, report }          │
   │     1 Classic role table  2 normalize?  3 seeds  4 edges  5 accessibility, clamps  │
   │     6 shell choices                                                                │
   └───────────────────────────────────┬────────────────────────────────────────────────┘
                                       v
             Look { …, style: ResolvedStyle } ──► look_changed(main window)
                                       │
            ┌──────────────────────────┼──────────────────────────────┐
            v                          v                              v
   apply_look(each window)     Shell global (main window),    SettingsStore
   Theme.sizes (roles),        bar place, list limits;        message style, Look
   Theme.layout (flags),       Slint computes positions       section and sheet
   motion                      from window size and direction;
                               AppsCmd::RailCollapsed (Icons)
```

### 1. The style model (`crates/appearance/src/styles.rs`)

**Types.**

*   `Seeds { shape: 0..=4, spacing: 0..=2, edges: Edges, motion: 0..=2 }`. Classic is
    `{2, 1, Mixed, 1}`.
*   `Edges`: `Mixed` (as Classic draws them: lines on some surfaces, shadows on floating ones) or
    `Lines` (a 1 px line on every surface Edges covers; shadows only on floating surfaces).
*   `Choices { app_bar: Side | Top | Icons, message_box: Bar | Floating, list_width: Narrow |
    Medium | Wide, header: Tall | Slim, list_rows: Lines | Cards, messages: Bubbles | Flat |
    DenseLines }`. Classic is `{Side, Bar, Medium, Tall, Lines, Bubbles}`.
*   `StyleDef { id, name, seeds, normalize: bool, choices, suggested_theme: Option<String> }`.
    Ids: `builtin:classic`, `builtin:calm`, `custom:<uuid>`. `suggested_theme` holds a built-in
    theme id.
*   `StyleChanges`: one `Option` per share-line key except `th` (`shape`, `spacing`, `edges`,
    `motion`, `normalize`, `app_bar`, `message_box`, `list_width`, `header`, `list_rows`,
    `messages`); `None` keeps the style's value. Empty when nothing is changed.
*   `StyleChoice { id: String, changes: StyleChanges }`: the active style and the changes on top
    of it (so "Calm (changed)" needs no saved custom style).

**Presets** are a static slice, like `themes::builtins()`. Starting values for Calm, to be
confirmed at the picture review in U3: shape 3, spacing 2, edges `Lines`, motion 0,
`normalize: true`, choices `{Side, Bar, Medium, Slim, Lines, Flat}`, suggested theme
`builtin:moss`.

**The role catalogue** (`crates/appearance/src/roles.rs`). A Rust table, `ROLES: &[RoleSpec]`,
with one entry per field of the Slint `SizeTokens` struct: `name` (the Slint spelling,
`radius-card`), `kind` (radius, text, weight, pad, gap, elev, line, size), `classic` (today's
value), `slot` (its step on the clean scale, for `normalize`), `cap: Option<Cap>`,
`hit: Option<&'static str>` and `surface: Option<Surface>` (the surface the role belongs to, for
the edges seed).

*   **Slot rule:** the nearest step of the clean scale, rounding half up (5 px radius takes the
    6 px step).
*   **Cap rule:** a radius never exceeds half its element's height. `Cap::Role(name)` names a
    height role (`radius-list-card` is capped at half `size-card-row-compact`, the smallest card,
    section 4); `Cap::Px(n)` holds
    half of the element's literal height (a 32 px button's radius role gets `Cap::Px(16)`). The
    PR that adds a radius role records its element's height either way. An element whose height
    follows its content (a card, a bubble) gets `None`: it is taller than the largest radius a
    seed can give.
*   **Hit rule:** `hit` is set on a pad role whose control takes its height from its text and
    this pad on both sides (a menu item, a list row without a fixed height); it names that text
    role. Controls with a literal height (most buttons are `height: 32px`) do not change with
    spacing, so the resolver has nothing to clamp for them; `look_a11y` (U3) measures them on
    the drawn window.
*   **Who adds rows:** the PR that adds a role adds its row, with slot, cap, hit and surface.
    This holds for Phase 0 PRs that land after A2.

**Catalogue tests** (UI test `style_roles`, A5). Rust cannot list the fields of a Slint struct,
so A5 adds a read-back function beside the conversion in `push.rs`:
`size_tokens_read(&SizeTokens) -> Vec<(&'static str, i32)>`, one line per field, mapping the
Slint name to the Rust field (`("radius-card", t.radius_card)`: hyphens become underscores).
The first test reads `ui/tokens/types.slint`, lists the fields of `SizeTokens`, and compares
the names with `ROLES` and with the names `size_tokens_read` returns; a name missing from
either fails with its name (CUJ 7). It then builds a window, reads the default `Theme.sizes`
through `size_tokens_read` and compares every value with `classic`. The second test sets each
role in turn to a sentinel value through `apply_look` and reads it back the same way, so a role
the conversion drops or swaps fails. These tests, with the identity test of section 2, are what
make Classic exact for every role; the pictures cover only what they draw.

### 2. The resolver (`resolve_style`)

```rust
pub fn resolve_style(
    def: &StyleDef,
    changes: &StyleChanges,
    font_scale: f32,
    high_contrast: bool,
    reduced_motion: bool,
) -> ResolvedStyle
```

`ResolvedStyle { sizes: Sizes, motion: MotionScale, shell: ShellFrame, layout: LayoutFlags,
report: Vec<Clamp> }` derives `PartialEq`. The types:

*   `Sizes(Vec<i32>)`: one whole pixel value per `ROLES` row, in `ROLES` order;
    `Sizes::px(name) -> Option<i32>` looks one up by its Slint name.
*   `MotionScale(u16)`: a whole percentage (100 for Classic, 0 under reduce motion).
*   `ShellFrame { bar: BarPlace (Side | Top), bar_icons: bool, list_default, list_min,
    list_max }` (section 3).
*   `LayoutFlags { composer_floating, header_slim, list_cards, messages: Messages, line_colour:
    LineColour }`, with `LineColour { Border, FgSubtle }`.
*   `Clamp { role: &'static str, rule: ClampRule (HitTarget | Cap | SmallestText), from: i32,
    to: i32 }`.

Every value is whole, so equality is exact and `Look` equality (section 6) can skip a repeat.
The resolver has no colour input and no colour output: `line_colour` only names an existing
token.

1.  **Start** from the Classic value of every role.
2.  **Normalize** (only if set): each radius, pad and gap role takes its slot's value on the
    clean scale (radius steps 2, 4, 6, 8, 12, 16; pad and gap steps 2, 4, 6, 8, 12, 16, 20,
    24). Text, weight, elev, line and size roles are not normalized.
3.  **Seeds**, each step a fixed table:
    *   shape: radius × {0, 0.5, 1, 1.5, 2}; pills and circles are shapes, not roles, and do not
        change;
    *   spacing: pad and gap × {0.75, 1, 1.25}, rounded half up to whole pixels (7.5 becomes 8);
    *   motion: durations × {0.6, 1, 1.3} (0 is the shortest);
    *   edges: `Lines` sets the line role of each covered surface (cards, bubbles, menus,
        dialogs, the message box and list cards) to 1 px and its elev role to 0. Floating
        surfaces (menus, dialogs, toasts, the floating message box) keep their elevation.
        `Mixed` keeps Classic.
4.  **Edges stay visible.** `Lines` always draws the line, so no surface loses both its line and
    its shadow, and it sets `line_colour` to `FgSubtle`: the covered surfaces draw their line
    in the theme's `fg-subtle` (bubbles too). `Mixed` keeps `Border`, so Classic and every
    `Mixed` style draw today's colours. Other borders always use `border`. The contrast of
    `fg-subtle` is a property of the theme, checked by a test (below), not by the resolver.
5.  **Accessibility and clamps.**
    *   High contrast forces `Lines` (and so `FgSubtle`) for every style except Classic; Classic
        under high contrast stays as today (author, 2026-12-18). For this rule Classic is its
        seeds, `normalize` and every layout choice but the message style: a Classic user's old
        Flat or Compact messages (a `messages` change) stay Classic, so nothing changes on update
        (Goal 9; C8, author, 2026-12-19). Reduce motion zeroes the durations (`Motion` already
        does).
    *   Clamps apply only to roles whose value differs from Classic, so Classic is never
        clamped.
    *   Text roles stay unscaled (the Slint aliases multiply by the font scale). The clamp
        checks the smallest font scale (0.75): no changed text role below 11 px. No seed
        changes text in this release, so this clamp has no input yet.
    *   Hit targets: for each pad role with a `hit` text role, text × 0.75 + 2 × pad is at least
        24 px; a pad under that is raised to the smallest whole value that passes.
    *   Radius never exceeds its cap.
    *   Every clamp is recorded in `report`.
6.  **Shell choices** (section 3): the app bar place, `bar_icons` and the list width limits.

**Tests** (unit, no Slint).

*   **Identity:** `resolve_style(Classic, empty changes, …)` equals `ROLES.classic` with an empty
    report, `line_colour` `Border` and motion 100 (0 with reduce motion), at font scale 0.75 and
    2.0, with high contrast on and off and reduce motion on and off (8 runs). The resolver takes
    no theme and no direction, so this covers every theme, English and Arabic.
*   **Matrix:** every seed combination with and without `normalize` (5 × 3 × 2 × 3 × 2 = 180),
    at the smallest and largest font scale, with high contrast on and off. No combination
    produces a value outside the clamp limits; Calm resolves with no clamp.
*   **Line colour:** for each of the 12 built-in themes (`themes::theme_tokens`) and the two
    high-contrast palettes (`tokens::literal(kind, true, None)`), `fg-subtle` is at least 3:1
    against every background a line sits on: `bg`, `surface`, `selected`, `panel`,
    `bubble-mine` and `bubble-other` of the content set, and `bg`, `surface` and `selected` of
    the nav set. These are the `fg-subtle` pairs the theme engine already reports
    (`themes.rs:428-439, 451`); every derived built-in theme passes them (the two Aubergine
    themes after the engine's own adjustment), and the literal themes measure at least 4.30:1
    (Limits).
*   **Accessibility:** high contrast forces `Lines` for every style except Classic, and Classic
    under high contrast equals Classic; reduce motion gives zero durations.

### 3. Shell geometry and Arabic mirroring

**Rust: the choices only.** `ShellFrame { bar: BarPlace (Side | Top), bar_icons: bool,
list_default, list_min, list_max }` comes from the choices: `Side` and `Icons` give `Side`,
`Top` gives `Top`, and `bar_icons` is true for `Icons` only. Whether the app bar is narrow at
this moment, the 480 px rule and the direction depend on the window width, the Collapse button
and the language, which change without a Rust call, so Slint computes them. Rust sets the
`Shell` global in `look_changed`, which holds the main window. `apply_look` keeps taking only a
window's `Theme`; pop-outs and the share window have no shell.

**The Icons carrier.** Icons is today's in-memory collapsed state of the engine
(`backend/appstore/mod.rs:42`), which the Collapse/Expand button flips (`RailCollapse`,
`:131-137`). L1 adds `AppsCmd::RailCollapsed(bool)`, which sets that state instead of flipping
it. `look_changed` sends `Cmd::Apps(AppsCmd::RailCollapsed(shell.bar_icons))` through its
engine sender (`Ctl.tx`) on the first look and whenever `bar_icons` differs from the last
applied look's. A Collapse press during a trial changes only the session state: "Keep" leaves
`bar_icons` as it is, so nothing is sent and the press stays; "Revert" (or the timeout) sends
the saved style's value only if the trial changed `bar_icons`, so a trial of Icons reverts to
the saved bar and a trial of anything else keeps the press.

**Slint: a `Shell` global** (`ui/stores/shell.slint`). It imports `apps_store`; `apps_store`
does not import `shell`, so the import goes one way.

*   `in` (from Rust, defaults are Classic): `bar-top` (bool), `list-default` (320 px),
    `list-min` (220 px), `list-max` (600 px).
*   Named values: `top-band` 48 px, `divider` 5 px, `room` 480 px (the conversation's minimum),
    `list-floor` 220 px, `menu-top` 46 px, `profile-inset` 8 px, `more-inset` 52 px,
    `more-width` 260 px, `corner-inset` 20 px, `fly-gap` 4 px. These are the values the hit
    tests read; none is a style value.
*   Bindings: `rtl` (bound to `Theme.rtl`, so a live language change mirrors with no Rust call);
    `mirror` (false in B1, `rtl` from B2); `dir` (`mirror ? -1 : 1`); `window-width`
    (`AppsStore.window-width`, which stays the one window width property); `bar-size`
    (`bar-top ? 0 : AppsStore.rail-width`, so `icons-only` and auto collapse keep working);
    `content-width` (`window-width - bar-size`); `content-x` (`mirror ? 0 : bar-size`, the
    window x of the content's left edge); `content-y` (`top-band`); `bar-x`
    (`mirror ? window-width - bar-size : 0`); `single-pane`
    (`window-width < AppsStore.narrow-width`); `list-fit`
    (`max(list-floor, content-width - divider - room)`).
*   Pure functions. Positions come in two coordinate systems: **content** coordinates, measured
    inside `area`, which itself sits at `content-x`; and **window** coordinates, for overlays at
    the root of `app.slint`. A logical `x` is measured from the start edge (left in English,
    right in Arabic).
    *   `start-in(box-w, x, w)`: `mirror ? box-w - x - w : x`. The physical x of a box of width
        `w` at logical `x` inside a box of width `box-w`.
    *   `place(x, w)`: `start-in(content-width, x, w)`, in content coordinates.
    *   `win-x(x, w)`: `content-x + place(x, w)`, the window x of a content-logical `x`.
    *   `end-x(inset, w)`: `start-in(window-width, window-width - inset - w, w)`, the window x of
        a box `inset` from the window's logical end edge.
    *   `before(x, w, child-w, gap)`: `mirror ? x + w + gap : x - child-w - gap`, a child on
        the logical start side of a box at `x` of width `w` (the profile flyouts).
    *   `list-want(user-w)`: `user-w > 0 ? clamp(user-w, list-min, list-max) : list-default`.
    *   `list-width(user-w)`: `min(list-want(user-w), list-fit)`.
    *   `chat-room(list-w)`: `content-width - list-w - divider`.
    *   `split-fits(list-w)`: `!single-pane && chat-room(list-w) >= 360px + divider + 300px`.
    *   `split-width(list-w, saved)`: `max(300px, min(saved > 0 ? saved : (chat-room(list-w) -
        divider) / 2, chat-room(list-w) - divider - 360px))`.
    *   Panes in content coordinates: `list-x(list-w)` is `place(0, list-w)`,
        `list-divider-x(list-w)` is `place(list-w, divider)`, `split-x(split-w)` is
        `place(content-width - split-w, split-w)`, `split-divider-x(split-w)` is
        `place(content-width - split-w - divider, divider)`, and the conversation takes the
        room between them through `place`.

**The 480 px rule.** The derived list width is `list-width(sidebar-width)`. Its floor is
`list-floor` (220 px) for every list width value, not the value's own `list-min`: in a narrow
window the list may be narrower than the style's minimum so the conversation keeps 480 px. Two
panes show from 800 px on, where `content-width` is at least 800 - 68 = 732 px, more than
220 + 5 + 480 = 705 px, so the conversation keeps 480 px at every two-pane width for every list
width value, Wide included. Below 800 px one pane shows at a time and takes the whole
`content-width` (`app.slint:882`), so the rule does not apply there.

**What moves to `Shell`:**

*   **The root layout of `app.slint`, as one tree.** The app bar, the list, the two dividers,
    the conversation and the split keep their single instances. They are placed by `x` and
    `width` bindings from `Shell` in place of the two `HorizontalLayout`s (`:850`, `:873`): the
    app bar at `Shell.bar-x`, `area` at `Shell.content-x` with `Shell.content-width`, the panes
    inside `area` through the pane functions. A language switch changes bindings only: no
    subtree is copied or rebuilt, so focus, scroll and open popups survive.
*   **The narrow-window and split geometry.** `single-pane`, `list-width`, `chat-room`,
    `split-fits` and `split-width` (`app.slint:646-657`) and the list-only width (`:882`) call
    `Shell`, so they subtract `Shell.bar-size` (0 under Top) instead of
    `AppsStore.rail-width`. `split-fits` stays an `out` property of the window, which Rust
    reads.
*   **Every overlay**, as the table below gives it. The join banner offset stays per overlay:
    only the apps host adds the banner's 40 px, as today, so English stays at zero difference.
*   The hit tests in `pointer-pressed` read the same `Shell` values as the popups they guard.
*   The divider drags multiply the delta by `Shell.dir`, so dragging toward the conversation
    always widens the list. The list drag sets `sidebar-width` to
    `clamp(Shell.list-want(sidebar-width) + dir × delta, list-min, list-max)` (`:931`), so a
    first drag starts from the style's default; the accessible min, max and step read
    `Shell.list-min`, `Shell.list-max` and 20 px, and the accessible value reads the derived
    `list-width` (`:922-926`).

**Overlays and popups** (B1 makes each read `Shell`; B2 turns on `mirror`):

| Overlay (where) | Today | With `Shell` | In Arabic (B2) |
| --- | --- | --- | --- |
| Teams, Later, Settings pages (`app.slint:1716, 1729, 1767`) | `x: rail-width; y: 48px; width: width - rail-width` | `x: Shell.content-x; y: Shell.content-y; width: Shell.content-width` | `content-x` is 0; the bar is on the right |
| Apps host (`:1753`) | as the pages, `y` plus 40 px with the join banner | as the pages, banner kept | as the pages |
| Engage (`:1737`) | `x: 68px; width: width - 68px` | unchanged in B1; as the pages in E | as the pages |
| Call window (`:1830`) | `x: rail-width`, `width: width - rail-width` unless fullscreen | `Shell.content-x`, `Shell.content-width` unless fullscreen | as the pages |
| Call side chat (`:1836-1837`) | `width: max(320px, min(side-width, width - rail-width - 360px))`; `x: width - self.width` | `width: max(320px, min(CallStore.side-width, Shell.content-width - 360px))`; `x: Shell.win-x(Shell.content-width - self.width, self.width)` | at the left edge |
| `CallMini` (`:1888`) | `x: clamp(width - w - 16px + mini-dx, rail-width, width - w)`; `y` from 48 px | `x: clamp(Shell.end-x(16px, self.width) + mini-dx, Shell.content-x, Shell.content-x + Shell.content-width - self.width)`; `y` from `Shell.content-y` | starts bottom left; `mini-dx` stays a pointer offset, not multiplied by `dir` |
| Search catcher and dropdown (`:1806-1816`) | `y: 48px`; dropdown `x: max(8px, min(box-x, width - w - 8px)); y: 44px` | `y: Shell.top-band`; dropdown `y: Shell.top-band - 4px`, `x` unchanged | `box-x` is the search box's own place, so it follows the box |
| Profile menu panel (`settings.slint:550-551`) | `x: width - w - 8px; y: 46px` | `x: Shell.end-x(Shell.profile-inset, self.width); y: Shell.menu-top` | 8 px from the left edge |
| Profile flyouts (`settings.slint:971, 1006`) | `panel.x - self.width - gap` (the second, two widths) | `Shell.before(panel.x, panel.width, self.width, gap)` (the second, before the first) | open right of the panel |
| Profile hit test (`app.slint:769`, `settings.slint:502`) | `x < profile-left \|\| x > width - 8px \|\| y < 46px …` | `ProfileMenu` exports `hit-x` and `hit-w` (panel and open flyouts) in place of `hit-left`; the test is `x < profile-hit-x \|\| x > profile-hit-x + profile-hit-w \|\| y < Shell.menu-top …` | follows the panel |
| More menu panel (`topbar.slint:484-485`) and hit test (`app.slint:776`) | panel `x: width - w - 52px; y: 46px`; test `x < width - 312px \|\| x > width - 52px` | panel `x: Shell.end-x(Shell.more-inset, self.width); y: Shell.menu-top`; test `x < Shell.end-x(Shell.more-inset, Shell.more-width) \|\| x > Shell.end-x(…) + Shell.more-width` | 52 px from the left edge |
| `AppsOverlays` flyouts (`apps_rail.slint:319, 357, 390`) | `x: rail-width + 4px` | `x: Shell.win-x(Shell.fly-gap, self.width)`; under Top (L1) the flyout opens below the top bar, `y` from `Shell.top-band + Shell.fly-gap` | 4 px left of the app bar |
| `sidebar.slint` popups (`:101-102, 190-191, 507-508, 1068-1069, 1154-1158`) | `x: parent.width - 200px`, `0px`, `parent.width - 190px`, `parent.width - 250px`, `parent.width - 240px` | `x: Shell.start-in(parent.width, <today's x>, self.width)`; `y` unchanged (it is relative to the row or the list header, not the shell) | mirrored inside the list |
| Details pane (`app.slint:1233`) | `x: parent.width - self.width` | `x: Shell.start-in(parent.width, parent.width - self.width, self.width)` | at the left of the conversation |
| Toasts, incoming call (`:1921, 1924`) | `x: width - w - 20px` | `x: Shell.end-x(Shell.corner-inset, self.width)` | bottom left |
| Keep/Revert bar (U1a, new) | none | `x: Shell.win-x(8px, self.width); y: Shell.top-band + 8px; z: 63` | at the right, under the top bar |
| Customize sheet (U1b, new) | none | `x: Shell.win-x(Shell.content-width - self.width, self.width); y: Shell.content-y; z: 55` | at the left |

**Rows of the bars.** `app_rail.slint` and `apps_rail.slint` are columns: their entries keep
their top-to-bottom order in both directions. In B2 only their active-entry indicator
(`app_rail.slint:55`, `apps_rail.slint:95`) and the unread badge (`app_rail.slint:75`) are
placed with `Shell.start-in`. `app_top_bar.slint` is a row: B2 turns its `HorizontalLayout`
(`:134`) into three slots, start (logo, Back and Forward, search), a stretch, and end
("Reconnecting…", Focus, the update chips, More, the profile picture). Each slot and each item
in it gets `x: Shell.start-in(<parent width>, <logical offset>, self.width)`, where the logical
offset is the sum of the widths before it, from the start for the start slot and from the end
for the end slot; an item behind an `if` adds a named width that is 0 while it is hidden. Back
and Forward swap inside `NavButtons` by `Theme.rtl`, as PR #366 already does. No `if` copy
(Alternatives K and V).

**Not mirrored by this release:** the contents of `chat_pane_header.slint` and
`composer.slint`, and row mirroring outside Settings (audit O21).

`AppsStore.rail-width` stays (68 or 52 px), so the UI tests that read it keep working.

**Arabic Classic changes once.** The mirroring is a visible change in Arabic. It ships in B2 with
the `visual-change` label and approved Arabic pictures. English stays at zero difference in the
same PR.

**Tests** (UI, `ui_tests/shell.rs`): every shell rectangle (app bar, list, conversation,
dividers, split, each overlay of the table) in Arabic is the mirror of English
(`x' = width - x - w`), at 800 and 1280 px wide, with the app bar wide and icons only; at 640
and 799 px wide one pane shows and fills `content-width`, for the side app bar and (from L1)
the top one; at 800 and 1024 px wide the conversation keeps 480 px for every list width value;
the split pane shows only when `split-fits`; dragging each divider toward the conversation
widens the list in English and in Arabic. There is no Rust mirror test: the Rust frame has no
direction.

### 4. The layout choices

Each choice is a value on an existing organism, never a second copy of it, and never an `if`
on the root of a component drawn many times. Each lands in its own PR with its control (section
9).

**Starting values.** All are starting values, confirmed on the pictures of the PR that adds
them.

| Choice or part | Roles and starting values | Notes |
| --- | --- | --- |
| Header, tall | `size-header-pane` 60 px, `size-header-column` 60 px, `size-header-column-plain` 52 px | Today (`chat_pane_header.slint:122`, `chat_column.slint:85`). |
| Header, slim | the same three roles at 44 px | The call chat keeps 60 px (`slim-header: false`). |
| Top bar | 48 px (`Shell.top-band`) | No slim value: "Header: slim" changes the chat headers only. |
| List width, Narrow | default 260 px, limits 220-360 px | |
| List width, Medium | default 320 px, limits 220-600 px | Today. |
| List width, Wide | default 400 px, limits 300-600 px | In a narrow window the 480 px rule may take the list under 300 px (section 3). |
| Top app bar (`Shell.top-apps`) | entries × 40 px, at most 40% of the top bar | The rest go under "More apps". |
| Floating message box | `pad-composer-float` 12 px (margin), `radius-composer-float` 8 px (Classic's `radius-card`), `elev-composer-float` (Classic's `elev-menu`), `line-composer` | Read only when the box floats. |
| Chat list rows, Lines | `size-row` 40 px, `size-row-preview` 56 px, `size-row-compact` 32 px; `size-row-avatar` 32 px, `size-row-avatar-compact` 20 px | Today (`sidebar.slint:283-286`). Compact stays per account. |
| Chat list rows, Cards | `size-card-row` 48 px, `size-card-row-preview` 64 px, `size-card-row-compact` 32 px; `pad-list-card` 6 px and `pad-list-card-compact` 3 px (margins); `radius-list-card` 8 px; `line-list-card` 1 px; avatars as for Lines | Small cards (compact on) use the `-compact` roles. The line draws in `fg-subtle` under `Lines`; under `Mixed` it draws in `border`, like Classic's other cards (a theme-axis limit, as for Classic). |

*   **App bar (L1).** `Side` is today's app bar with names. `Icons` is the app bar with icons
    only from the start; a persisted Icons value is new behaviour (today icons only lasts until
    the next start). It is carried by `AppsCmd::RailCollapsed` (section 3, "The Icons
    carrier"). The app bar's own Collapse/Expand button stays a session toggle on top of the
    style, and auto collapse stays in `rail.json` and `AppsStore`. `Top`: `AppRail` gets an
    `orientation` property, and the top bar reserves `Shell.top-apps` at its start for it. The
    resolver does not know the window width, so Slint computes how many entries fit and puts
    the rest into "More apps". Under Top the start slot holds, from the logical start, the
    logo, the app entries and "More apps", Back and Forward, then the search box; the end slot
    is unchanged. Settings stays at the end of the top bar in every value (Goal 8). The "Show
    app names" switch is replaced by this choice.
*   **Message box (L2).** `Composer` gets `floating: bool`. Floating draws the box as a card in
    the normal flow: a child with the margin, radius, elevation and line roles of the table
    above. The root keeps its size and bindings, so Slint does not copy it more. There is no
    overlay, so the message list needs no extra padding, and the jump-to-latest bar,
    `TypingIndicator`, `SelectBar` and `OofNotice` keep their order above the box. Applied to
    the main, split, pop-out and channel thread instances; inline edit and call chat pass
    `false`.
*   **List width (L3).** Sets `Shell.list-default`, `list-min` and `list-max`. The window's
    `sidebar-width` becomes the width the user dragged, `0px` while they never did (today its
    default is 320 px), and the shown width is `Shell.list-width(sidebar-width)` (section 3).
    So the style's default applies until the user drags, a dragged width is clamped to the
    style's limits when shown but kept as dragged, and a trial never changes what is saved.
    `window_state.rs` needs no style value: `sidebar_width_to_save(w)` saves `None` for `0` and
    the width otherwise, clamped to 220-600 px; `sidebar_width_to_restore(saved)` keeps
    clamping to 220-600 px (the union of every list width value's limits). A width saved by an
    older build loads as the user's width; `None` loads as "not dragged".
*   **Header (L3).** The heights are the three header roles of the table, on `Theme`, which
    reaches pop-outs. Slim moves the secondary line (status, member count) into the title's
    tooltip, keeps it in the accessible description, and keeps every button. The four pane
    offsets and heights at `app.slint:1212-1235` (`y: 60px`, `height: parent.height - 60px`)
    read `size-header-pane`, so the panes fill the room under a slim header. `ChatColumn` gets
    `in property <bool> slim-header: true`; the call chat (`app.slint:1834`) sets it false and
    keeps today's 60 px header.
*   **Chat list rows (L4).** `Lines` or `Cards`, read from `Theme.layout.list-cards`. Cards draw
    each row on a child with a radius, a margin, a line and the surface colour; heights and the
    avatar come from the row roles of the table. Previews, times and combined keep their
    per-account switches in the list's … menu and in Settings, and compact keeps its switch in
    Settings › Chat list rows, all unchanged. An account with compact on under Cards gets small
    cards: still cards, with compact's 32 px height, small avatar and tighter margin (author,
    2026-12-18), so the Look choice stays visible. On the sheet the choice is labelled "Chat
    list" (Lines, Cards), so it does not share the name of Settings' per-account "Chat list
    rows" (Comfortable, Compact).
*   **Message style (L5).** One value, three spellings: "Dense lines" on screen,
    `Messages::DenseLines` in Rust, `dense` in the share line, and `compact` in
    `appearance.json` and `SettingsStore.message-style` (kept so older builds read it). From
    L5 on the style owns the value; before L5, `appearance.json` does (section 5). The pop-out
    gets it too: today it likely falls back to Bubbles (unverified; `src/ui/popout.rs` copies
    only spelling and dictation).

### 5. Storage, migration and downgrade (`styles.json`)

*   **Fields:** `choice: Option<StyleChoice>` and `custom: Vec<StyleDef>`. `None` means "derive
    from today's settings", the way `choice_from_legacy` works for themes.
*   **Reading:** `store.rs` gains `read_object_or_bad(path) -> (Option<Map>, LoadNote)`, which
    reads the file with `deferred::read_file`, returns its JSON object, and renames a file that
    is not a JSON object to `<name>.bad`. `LoadNote` moves to `store.rs` and is re-exported from
    `themes.rs`. `ThemesFile` and `StylesFile` both call it and keep their own per-field and
    per-entry checks: a bad field resets only itself, a bad custom entry is skipped and noted.
    The custom-list operations stay per file (themes check built-in theme names, styles check
    built-in style names). A file over 1 MiB is not read and is renamed `.bad`.
*   **Where it lives in memory:** `Local` (`backend/settings/prefs.rs:128`) gains
    `styles: StylesFile` and `style_trial: Option<StyleChoice>`. The trial is never saved.
    `Local::save_styles(&mut self)`, beside `save_themes` (`:202`), writes `styles.json`; "Keep"
    and the custom-style commands call it. `look()` keeps its signature and passes both to
    `resolve_look`, which uses the trial when set, else `choice`, else the legacy derivation.
*   **Derive from legacy** (first start, and whenever `choice` is `None`): Classic, with
    `messages` from `appearance.json` `message_style` (Compact to Dense lines). `app_bar` is
    `Side`: the collapsed state is not saved today, so there is nothing to read. `list_rows` is
    `Lines`. Nothing changes on screen.
*   **Message style before and after L5.** Until L5, `appearance.json` `message_style` is the
    one source: the Settings control writes it, `SettingsStore.message-style` is filled from it
    (`push.rs:446`), the `messages` of a saved choice is not read, and `save_styles` writes only
    `styles.json`. L5 moves the control into the sheet and makes the style the source; from
    then on `save_styles` also writes `message_style` to `appearance.json`, so an older build
    shows the same messages. A dev build that saved a choice between U1b and L5 gets that
    choice's `messages` after L5; releases are not affected, because the Look release is cut
    after U3, which comes after L5.
*   **Writing back for downgrade:** only `message_style`, from L5 on. The style never writes
    `rail.json` or the per-account list options.
*   `density` stays in `appearance.json`, read and ignored, as today.
*   **Recovery on disk:** `reset_look_files(dir)` (in `prefs.rs`, beside `reset_theme_files`)
    sets `choice` to Classic and keeps the custom styles.

### 6. Customize, preview and recovery

*   **Appearance › Look** (above Theme): preset tiles (a drawing of the shape, not a copy of the
    app), "Customize", "Back to default", and under the active tile "Use <theme> too" when the
    preset suggests a theme that is not active.
*   **Customize** is a side sheet at the logical end of the window (the left in Arabic), over the
    content area, at z 55: above the Teams and Later pages (40), Engage (41), the call window
    (45) and the apps host, below Settings (60), the app bar flyouts (61), the Keep/Revert bar
    (63) and the menus (70). Opening it closes Settings, so the real window shows behind it.
    `SettingsStore.look-sheet-open` (bool) shows it; "Customize" sets it and closes Settings.
    Every way of closing it (its close button, Esc, opening Settings) sends `look-sheet-close`,
    which clears `look-sheet-open` and, when a trial is on, reverts it as `look-revert` does.
    Groups: Shape
    (corners, edges), Space (spacing, list width, header), Layout (app bar, message box, chat
    list rows), Text (messages), and, under "More", motion and "Clean up sizes" (`normalize`). A
    group shows only the controls that have landed (section 9). Each control is a picker of
    named steps with a one-line description; none is greyed out. Under high contrast, Edges
    shows one sentence instead of the picker: "High contrast draws lines with every look except
    Classic". Under Reduce
    motion, Motion shows "Animations are off in Accessibility".
*   **Trial and Keep/Revert.** A change sets `Local.style_trial` and runs `look_changed`, so every
    window (main, pop-outs, the share window, the desktop call window) gets the trial the normal
    way, and the existing `Look` equality skips a change that resolves to the same values. The
    Keep/Revert bar sits under the top bar at the logical start, above the overlays (z 63, above
    Settings at 60), so a trial started from the Look section or from a chat chip shows it. The
    bar counts 15 seconds on a `slint::Timer`; the UI tests advance it with
    `testing::mock_elapsed_time`, as other timer tests do. "Keep" saves the trial as `choice`
    (`save_styles`) and clears the trial. "Revert", the timeout, closing the sheet without
    "Keep", or closing the window clear the trial. Several changes in a row restart the count on
    one trial.
*   **Changed presets.** A change on top of a preset shows "<Preset> (changed)" with "Go back to
    <Preset>" and "Save as my own". Picking another preset while changes are unsaved asks once.
*   **Recovery.** "Back to default" on the Look section; "Reset look" in the command palette,
    beside "Reset theme"; `--reset-look` at start, handled like `--reset-theme` (skipped in demo
    mode) and added to the flags a plain start allows in `updater/at_start.rs`. Each sets
    `choice` to Classic and keeps custom styles.
*   **Data to Slint.** `SettingsStore` (`ui/stores/settings_store.slint`) gains:
    *   `look-tiles: [LookTile]`, with `LookTile { id: string, name: string, active: bool,
        custom: bool, shape: int, spacing: int, lines: bool, bar: string, floating: bool,
        cards: bool }`. The tile draws a small fixed picture from these: corners of
        2 px × `shape`, gaps of 4 px + 2 px × `spacing`, lines or a shadow, the app bar at the
        side, on top or narrow (`bar` is `side`, `top` or `icons`), a floating box, row lines or
        cards. It is a drawing, not the app's roles.
    *   `look-status: string` (the active name as shown, "Calm" or "Calm (changed)", built and
        translated in Rust), `look-changed: bool`, `look-trial-seconds: int` (0 when no trial).
    *   `look-values: [LookRow]`, with `LookRow { key: string, label: string, value: string,
        steps: [LookStep], note: string }` and `LookStep { v: string, l: string, d: string }`
        (the value slug, its label and its one-line description). `key` is a share-line key;
        `note` replaces the picker when it is not empty (the high contrast and reduce motion
        sentences).
    *   `look-sheet-open: bool`, `look-ignored-keys: [string]` and `look-suggest-theme: string`
        (the theme's name, empty when none).

    Commands go through the existing `SettingsStore.command`: `look-pick <id>`,
    `look-set <key>=<value>` (the share-line keys below), `look-keep`, `look-revert`,
    `look-sheet-close`, `look-save-as <name>`, `look-delete`, `look-rename`, `look-reset`,
    `look-copy`, `look-import <line>`, `look-use-theme`.

**Share line.** `ironteams-style:1:<name>:<key=value;…>`, for example
`ironteams-style:1:My calm:sh=3;sp=2;ed=lines;mo=0;nz=1;hd=slim;ms=flat;th=moss`.

| Key | Field | Values | Classic |
| --- | --- | --- | --- |
| `sh` | shape | `0`-`4` | `2` |
| `sp` | spacing | `0`-`2` | `1` |
| `ed` | edges | `mixed`, `lines` | `mixed` |
| `mo` | motion | `0`-`2` | `1` |
| `nz` | normalize | `0`, `1` | `0` |
| `ab` | app bar | `side`, `top`, `icons` | `side` |
| `mb` | message box | `bar`, `float` | `bar` |
| `lw` | list width | `narrow`, `medium`, `wide` | `medium` |
| `hd` | header | `tall`, `slim` | `tall` |
| `lr` | chat list rows | `lines`, `cards` | `lines` |
| `ms` | message style | `bubbles`, `flat`, `dense` | `bubbles` |
| `th` | suggested theme | a built-in theme slug, without `builtin:` (`moss`) | none |

*   A missing key takes Classic's value. An out-of-range or unknown value takes Classic's value
    and is listed in the preview. An unknown key is ignored and listed, after the
    control-character filter and `clean_name`, so a listed key cannot carry odd text. A `th` that
    names no built-in theme is ignored and listed.
*   The name passes `check_name`, which already refuses `:`.
*   Errors: the existing `TooLong`, `Version` and `Name`, plus two new `ShareError` variants:
    `NotAStyle` ("This is not an IronTeams look line.") and `BadKeys` ("This look line is
    damaged; its values cannot be read."), for a value part that is not `key=value` pairs
    separated by `;`.
*   Cap: 300 characters and 1,200 bytes, as `pub const STYLE_MAX_LEN` and `STYLE_MAX_BYTES` in
    `share.rs`, which `parse_style` and the chat chip check both read. The theme line's caps
    become shared the same way: `MAX_BYTES` (800) turns `pub` beside `MAX_LEN` (200), and
    `theme_chip` reads both instead of repeating 800 and 200 (`markdown.rs:1317`). The longest
    valid line today, with a 40-character name and every key at
    its longest value, is about 160 characters (about 200 bytes with an Arabic name); the rest is
    room for keys a later version adds.
*   The same Import box and the same chat chip take both `ironteams-theme:` and
    `ironteams-style:` lines.

### 7. Sweep of the remaining pages and new roles

*   After Phase 0 PR 11, the remaining pages and organisms are swept with the Phase 0 rules (one
    area per PR, zero difference, the area added to `token-clean.txt`). The call screen gets
    radius, pad and gap roles only; its text and weights stay literals and stay on the ratchet.
*   **New kinds (C8).** Rule 5 counts two more kinds, each only in a listed set of files:
    *   `line` (`border-width`) in the files that draw a surface Edges covers:
        `atoms/menu.slint`, `atoms/dialog_frame.slint`, `molecules/cards.slint`,
        `organisms/message_row.slint`, `organisms/composer.slint` and `organisms/sidebar.slint`;
    *   `size` (`height`, `width`, `min-height`, `min-width`) in `chat_pane_header.slint`,
        `chat_column.slint`, `sidebar.slint` (the whole file: a file counter cannot scope the
        chat list rows), `app_rail.slint` and `composer.slint`.

    For these two kinds rule 5 is a ratchet only: a listed file's count may go down, never up,
    and "token-clean" (no counted literal left) keeps meaning the five Phase 0 kinds. So no file
    fails when C8 lands, and files outside the lists are not counted at all (the ratchet does
    not grow by about 1,500 entries). C8 lands right after Phase 0 PR 11 and before C1-C7, so
    every later PR meets the rule from its start.
*   **Line roles** exist for the surfaces Edges covers: `line-card`, `line-bubble`, `line-menu`,
    `line-dialog` and `line-composer` (C8), and `line-list-card` (L4). C8 turns the
    `border-width` lines of those surfaces into these roles with today's values, and adds a
    `border-width: Theme.line-bubble` (0 px) where a covered surface has no border today. The
    other `border-width` lines of the listed files (about 20 lines in the six files at
    `bd75a1d3`, minus the converted ones) stay literals on the ratchet, and the other 260 or so
    `border-width` lines of the app stay as they are. Covered surfaces pick their colour with
    `Theme.line(c)`, a pure function: `c.fg-subtle` when `Theme.layout.line-fg-subtle`, else
    `c.border`.
*   **Size roles** come with the PR that needs them: the header roles in L3, the row and card
    roles in L4, the floating box roles in L2. The other `size` lines of the listed files (about
    54 at `bd75a1d3`) stay literals on the ratchet.
*   **Budget.** Phase 0's base stays: `BASE_BYTES` in `ci.yml`, with the budget raised from 5% to
    10% in C8 for the Look release (approved 2026-12-19; Phase 0's sweep had used about 79% of
    the 5%). C1, B1 and L2 measure
    the generated code. A PR that goes over the budget raises it in `ci.yml` and gives the reason
    in its body (Risks and Mitigations). At Phase 0's own rate (+5.0-5.5% for about 1,700
    literals), Track C's about 2,140 literals project to roughly +6-7% more, so the budget is
    expected to be raised at least once during C1-C6; the shell and the choices are not
    projected and are measured in B1 and L2.

### 8. Quality gate

*   **Classic:** zero difference in English on `style_shots`, `theme_shots` and
    `settings_shots` in every PR, except the pictures listed under Verification Plan
    ("Screenshots"). The identity test (section 2) covers both ends of the Text size range with
    high contrast and reduce motion on and off, and the catalogue tests (section 1) cover every
    role; other Text sizes are covered by that argument, not by pictures (Limits).
*   **Calm's pictures.** There is no picture store: the "golden" pictures are the base of every
    later comparison, once the PR that adds them lands with `visual-change` and a person
    approves them. U3 adds the test functions `style_calm_light_to_png` and
    `style_calm_dark_to_png`, which draw Calm on the 12 `style_shots` screens (`rail-wide`,
    `header-1to1`, `message-menu`, `dialog-forward`, `call`, `call-panel`, `more-menu`,
    `settings-appearance`, `rail-icons`, `list-no-previews`, `messages-flat`, `format-toolbar`)
    in English and Arabic: 48 pictures named `style-calm-<screen>-1280x800[-ar]-<light|dark>.png`.
    The existing `draw(theme)` of `style_shots.rs` becomes `draw(theme, preset: Option<&str>)`:
    with `Some("builtin:calm")` it applies Calm after the theme in each scene, with `look-pick`
    and `look-keep` (a kept choice, so no Keep/Revert bar in the picture), draws only the 12
    screens above, and names the files `style-calm-…`; `None` is today's run.
    `ui-compare.yml` gets two steps in each of its two jobs (base and head), each under the
    600 s limit, so a run takes at most 40 minutes more.
*   **Layout choices:** each choice adds scenes to `style_shots` (`appbar-top`,
    `composer-floating`, `header-slim`, `list-cards`) in both directions. They are drawn with
    Classic only, for their own check; the Calm run does not draw them.
*   **Automatic checks** (unit tests on the resolver, plus a UI test per preset): hit targets at
    least 24 px, no changed text under 11 px, a focus ring present, no overlap between the app
    bar, the top bar, the content and open overlays, and 3:1 non-text contrast for the lines
    `Lines` draws, in `fg-subtle` (the line colour test of section 2). Classic's own
    `border` and surface colours are not checked (Limits).
*   **Logs:** at `warn`, once per run, a missing style id and an unreadable `styles.json` entry;
    at `info`, a refused share line with its error code, and each clamp once per run; at `debug`,
    a line from `look_changed` with the style and theme ids. `note_look` keys on the theme id and
    the style id, so a style change logs at `info` and a repeat at `debug`. The problem report
    gets a `style.txt` section.

### 9. Order of work

**The PRs** (each defined in Detailed Implementation Plan):

| Id | Content |
| --- | --- |
| A2-A5 | Track A, Rust only: the model and resolver, `styles.json`, the share line, the style reaching every window. (A1 of the first draft is part of A3.) |
| B1, B2 | Track B: the `Shell` global; the Arabic mirroring of the shell. |
| E | Engage placed by `Shell` (one picture). |
| C1-C8 | Track C: the sweep of the remaining pages; the `line` and `size` kinds. |
| U1a | The Look section, the trial and the Keep/Revert bar, recovery, the Classic tile. |
| U1b | The Customize sheet with the seeds, Calm's tile, custom styles. |
| L1-L5 | The app bar, message box, list width and header, chat list rows and message style, each with its control. |
| U3 | Calm's final values, its pictures and the accessibility checks. |
| U2 | The share line in chat and Import. |

```text
 Phase 0 PRs 4-11 (main session) ───► C8: line, size kinds ─┬───────────────────────┐
                                     C1-C7: rest of the app ◄┘ (not on Calm's path) │
                                                                                    v
 A2 ─► A3 ─► A5 ─┬─► U1a ─► U1b ─┬─► L3: list width, header ─┬───────────────────► U3: Calm ─► U2: share
 B1: Shell ──────┘               │   L5: message style ───────┘
                                 ├─► L2: message box, L4: chat list rows (any order)
 B2: Arabic mirroring ───────────┴─► L1: app bar

 A4: share line (after A2)        E: Engage (after B1)
```

*   **Track A** touches no Slint file. **B1** touches `app.slint`, `apps_rail.slint`,
    `topbar.slint`, `sidebar.slint`, `settings.slint` (profile menu) and the drag handlers;
    Phase 0 touches `app.slint` only to delete the `Space` export, so A and B can start now.
    **Track C** waits for Phase 0 PR 11; C8 comes first, then C1-C7.
*   **U1a** waits for A5 and B1 (the Keep/Revert bar is placed by `Shell`). **U1b** waits for
    U1a.
*   **Each layout PR** waits for U1b and B1, adds its control to the sheet, and removes the
    control it replaces in the same PR, so no build loses a control. L1 also waits for B2 (the
    top app bar sits at the logical start). L2 and L4 also wait for C8 (`line-composer`,
    `Theme.line` and the line flag). Each L PR also waits for the Phase 0 PR that sweeps its
    files.
*   **Calm (U3)** waits only on what its values use: A, U1a, U1b, the sweep of its 12 screens
    (Phase 0 PRs 4-11), C8 (the line roles for `Lines`), L3 (slim header) and L5 (flat messages
    owned by the style). B2, C1-C7, E, L1, L2 and L4 do not block it. Calm's `call` and
    `call-panel` pictures show the call screen with Classic's shape until C7 lands; C7 then
    changes those pictures with `visual-change`. If B2 lands after U3, B2's approved pictures
    include Calm's Arabic ones.
*   **U2** comes after Calm.

## Alternatives Considered

Each alternative says where it was decided: in the brief's
[decisions after the review](../egm/concepts_brief_ui_presets.md#decided-after-the-review-2026-12-17-author),
in this design's [Decisions taken by the author](#decisions-taken-by-the-author) while drafting
on 2026-12-18, or in the
[review](../egm/consolidated_review_report_ui_presets_release2.md) of 2026-12-18 (finding ids
in brackets), or after the [re-audit](../egm/reaudit_report_ui_presets_release2.md).

### Alternative A: Look first, layout in a later release (the brief's phasing)

*   **Pros**: A smaller first release that does not wait for the shell work. Each release gets a
    shorter review.
*   **Cons**: Corners and spacing alone may not answer the author's request ("can't find
    anything to change the UI with"). The style model, `styles.json` and the share line would be
    designed twice.
*   **Reason for Rejection**: The model, the file and the share line are designed once, and the
    release gives a visible change; the cost is a longer design and a release that includes the
    shell. Inside the release the controls arrive PR by PR, so no PR waits for all of it.
    Decided while drafting ("One Look release"); the PR-by-PR order was added in the review [M3].

### Alternative B: Shell geometry and Arabic mirroring in a separate design

*   **Pros**: Each document is shorter.
*   **Cons**: Layout is in this release, so the shell is on its critical path. Two designs and two
    reviews, with an interface between them (the frame fields) that could drift.
*   **Reason for Rejection**: A longer document and one review cost less than an interface
    between two designs that could drift. Decided while drafting ("One Look release": the shell
    is designed here).

### Alternative C: 15-25 separate knobs

*   **Pros**: Finer control for users who want one value changed.
*   **Cons**: Combinations cannot be tested; the share line grows past any short cap; the panel
    gets crowded; free values break the project rule of picking over typing.
*   **Reason for Rejection**: A few stepped seeds plus choices, all combinations covered by unit
    tests, at the cost of finer control. Decided while drafting ("Seeds, not knobs").

### Alternative D: Seeds only transform Classic

*   **Pros**: Classic exact by construction; one seed changes one dimension; one code path.
*   **Cons**: Every preset inherits Classic's 23 radius values and other near-duplicates, so a
    preset cannot look cleaner than Classic in its proportions.
*   **Reason for Rejection**: The hybrid keeps this as the default and adds `normalize` for
    presets that should snap to a clean scale. Decided while drafting ("Hybrid seed model").

### Alternative E: Seeds produce a fixed scale, Classic a separate literal table

*   **Pros**: Consistent, clean presets.
*   **Cons**: Changing one seed on Classic switches every value to the scale at once, including
    ones the user did not touch, so "Classic with rounder corners" looks different everywhere.
*   **Reason for Rejection**: The hybrid keeps Classic plus one change close to Classic, and still
    allows a clean preset. Decided while drafting ("Hybrid seed model").

### Alternative F: Style changes the main screens only

*   **Pros**: About 7-10 fewer sweep PRs; less generated code.
*   **Cons**: Corners would change the chat and not Calendar or Activity, against the rule that a
    control changes what it says it changes.
*   **Reason for Rejection**: The whole app follows, at the cost of Track C; the call screen takes
    shape and spacing only. Decided while drafting ("Whole app").

### Alternative G: Store the style in `appearance.json` or `themes.json`

*   **Pros**: No new file.
*   **Cons**: Both drop fields they do not know on save (`AppearancePrefs`, `ThemesFile`), so an
    older build would delete the style the first time it saves.
*   **Reason for Rejection**: A separate `styles.json` that older builds never touch, at the cost
    of one more file. Decided while drafting ("`styles.json`").

### Alternative H: Carry the style in the theme share line (`ironteams-theme:2:`)

*   **Pros**: One line shares colours and shape.
*   **Cons**: Older builds refuse any version other than 1; the 200-character cap is too small;
    it ties two separate axes together.
*   **Reason for Rejection**: A separate `ironteams-style:1:` line with keyed values, the theme
    only as a built-in slug, at the cost of two lines to share a full look. Decided while
    drafting ("Share line").

### Alternative I: No sharing in this release

*   **Pros**: Smaller scope.
*   **Cons**: Drops a goal of the brief; the chip and Import already exist for themes and are
    cheap to extend.
*   **Reason for Rejection**: Sharing costs one PR (U2) on top of existing code, and it comes
    after Calm, so it does not delay the presets. Decided in the brief (Goals) and kept while
    drafting; its place in the order was set in the review [M3].

### Alternative J: A hand-drawn preview (as `ThemePreview` is for colours)

*   **Pros**: The user can see a style without changing the window.
*   **Cons**: Every layout choice would be drawn twice and drift (`theme_editor.slint` already
    warns about this); a Slint global holds one value per window, so the preview cannot show a
    different style from the window around it.
*   **Reason for Rejection**: The preview is the real window with Keep/Revert, at the cost of a
    trial that changes the user's window. Decided in the brief ("Live preview").

### Alternative K: Layout choices as `if` branches or second copies of organisms

*   **Pros**: Each variant is simple to write.
*   **Cons**: Slint copies a component into each use, so a second `Composer` doubles the largest
    organism; an `if` rebuilds its subtree, losing the draft text, focus and scroll on every
    switch; UI tests find elements by id and would see duplicates.
*   **Reason for Rejection**: One organism with geometry properties drawn on a child, at the cost
    of properties on each organism. Decided while drafting.

### Alternative L: Message style Bubbles and Flat only, old Compact as Flat plus tight spacing

*   **Pros**: One fewer value; no "Compact" name.
*   **Cons**: Spacing is app-wide, so users who had Compact would see the whole app tighten after
    the update. A hidden "message spacing" override avoids that but is a third value under
    another name.
*   **Reason for Rejection**: Three values, Compact renamed "Dense lines", no change on screen.
    Decided while drafting ("Message style moves into the style").

### Alternative M: The style owns all chat list options, or adds a two-line preview

*   **Pros**: All list options in one place.
*   **Cons**: Previews and compact are per account today; moving them to the device loses other
    accounts' settings and breaks CUJ 1 for users with several accounts. A two-line preview is
    new work in the busiest list component.
*   **Reason for Rejection**: The style owns the row shape (`Lines` or `Cards`); previews, times,
    combined and compact stay per-account list options. Decided while drafting, and narrowed in
    the review [M2] (compact stays per account).

### Alternative N: A style per account

*   **Pros**: Tells accounts apart by shape as well as colour.
*   **Cons**: Switching accounts would change corners and spacing; layout per account would move
    controls. The theme per account already tells accounts apart.
*   **Reason for Rejection**: One style per device keeps controls where the user left them; the
    cost is no shape difference between accounts. `styles.json` can add an account map later
    without a format change. Decided while drafting ("No per-account style").

### Alternative O: Shell geometry all in Rust, or all in a Slint global

*   **Pros**: All in Rust: every rectangle covered by unit tests. All in Slint: no Rust call.
*   **Cons**: All in Rust: a Rust call on every resize, drag and language change, and drag
    handlers that call Rust. All in Slint: the choices and their limits would have no Rust
    model to save, share and test.
*   **Reason for Rejection**: Rust sends the choices and the list limits; Slint computes positions
    from the window size and the direction, tested by the UI rectangle test. Decided while
    drafting, and moved further to Slint in the review [M1].

### Alternative P: Top app bar as its own row under the top bar

*   **Pros**: Room for every entry with its name.
*   **Cons**: Takes 44 px from every page; every overlay needs a new top offset.
*   **Reason for Rejection**: Icons at the start of the top bar, extras under "More apps", at the
    cost of the entries' names. Decided while drafting ("Top app bar", "More apps").

### Alternative Q: Floating message box in the main window only

*   **Pros**: Fewer instances to change and test.
*   **Cons**: The pop-out and the channel thread would look different from the main window under
    the same style.
*   **Reason for Rejection**: Every conversation's message box floats; inline edit and call chat
    keep the bar shape. Decided while drafting ("Floating message box").

### Alternative R: Strictly serial order of work

*   **Pros**: Fewer merge conflicts.
*   **Cons**: The Rust model and the shell could start now but would wait for the whole Phase 0
    sweep; Calm would wait for every layout choice, the call screen and Arabic mirroring.
*   **Reason for Rejection**: Three parallel tracks; each layout choice lands with its control;
    Calm waits only on what its values use. The cost is more coordination on shared files.
    Decided while drafting ("Order") and changed in the review [M3].

### Alternative S: A suggested theme applied by the preset, or no suggestion

*   **Pros**: Automatic: one click for the full look. None: fully separate axes.
*   **Cons**: Automatic changes the user's colours without asking. None: Calm may look worse with
    the default theme without a hint.
*   **Reason for Rejection**: A "Use <theme> too" button on the tile, at the cost of one more
    click. Decided while drafting ("Suggested theme").

### Alternative T: Redesign the default look once, with no preset engine

*   **Pros**: Cheaper; the audit's fixes cover much of the gap to "better than Teams".
*   **Cons**: Gives the user no choice, which is the stated goal; changes the look for everyone.
*   **Reason for Rejection**: The audit fixes ship in the UI waves for every preset, and this
    release adds the choice on top. Decided in the brief and Phase 0 (its Alternative B).

### Alternative U: Approved pictures for every preset on all `audit_shots` scenes

*   **Pros**: The widest coverage.
*   **Cons**: About 410 scenes per preset and direction and mode, on a 14-minute GUI build.
*   **Reason for Rejection**: The full set guards Classic only; Calm gets 48 approved pictures,
    plus the resolver's unit tests. Decided in the brief ("Quality gate") and while drafting.

### Alternative V: Two layout orders under `if Shell.rtl`

The first draft's mirroring: the root and content `HorizontalLayout`s drawn in reverse order
when the direction is right to left, selected by `if`.

*   **Pros**: Each order is a plain `HorizontalLayout`, with no position arithmetic.
*   **Cons**: It copies the largest subtree (the `Sidebar`, the conversation and the split) and
    declares each id twice. The language switches live, so a switch rebuilds the conversation
    and loses focus, scroll and open popups. It contradicts Alternative K.
*   **Reason for Rejection**: One tree whose panes are placed by `x`/`width` bindings from
    `Shell`, at the cost of the arithmetic in `Shell`. Decided in the review [R2].

### Alternative W: `FlexboxLayout` with `row-reverse`

*   **Pros**: The layout engine mirrors the row; no position arithmetic.
*   **Cons**: Not verified on Slint 1.19's software renderer, which draws the picture tests; a
    new layout type at the root of the window, whose generated code is not measured.
*   **Reason for Rejection**: Position bindings use only what the app already uses. Worth a new
    look if `row-reverse` is verified on the software renderer. Decided in the review [R2].

### Alternative X: All six seeds now

The first draft's seeds: shape, spacing, edges (`Mixed`, `Lines`, `Shadows`, `Tonal`), type
ratio, weight contrast and motion.

*   **Pros**: The model is complete once; the share line carries every seed from the start; a
    later preset needs no model change.
*   **Cons**: No shipped preset uses type ratio, weight contrast, `Shadows` or `Tonal`. Weights
    500 and 800 likely render as 400 and 700, because only the regular, semibold and bold faces
    are loaded (`main.rs:649-655`). Type ratio drives the 11 px conflict with Classic. `Shadows`
    and `Tonal` need colour input and a contrast fallback. The test matrix is 18 times larger.
*   **Reason for Rejection**: Four seeds now; the others are added with the first preset that
    needs them. The keyed share line ignores unknown keys, so an older build reads a newer line.
    The cost is a model change later. Decided by the author in the review [M4].

### Alternative Y: Customize as a page of Settings

*   **Pros**: One more Settings page, with the existing page frame, search and back button; no
    new layer in the shell.
*   **Cons**: Settings covers the content area, so the user changes the look without seeing the
    chat list, the conversation or the message box change; the trial would be judged on a
    Settings page.
*   **Reason for Rejection**: A side sheet over the content leaves the real window in sight, at
    the cost of a new layer (z 55) and its own close path. Decided while drafting ("Customize is
    a side sheet").

### Alternative Z: The top app bar shows every entry (scrolling or wrapping)

*   **Pros**: No "More apps" step; every entry is one click away.
*   **Cons**: A scrolling strip hides entries without saying so; wrapping makes the top bar
    taller than 48 px and moves every overlay's top.
*   **Reason for Rejection**: Entries that do not fit go into "More apps", which opens the
    existing "View more apps" panel, at the cost of one more click for those entries. Decided
    while drafting ("More apps").

### Alternative AA: Lines in the theme's `border` colour, or a colour the resolver computes

*   **Pros**: `border`: the lines look like Classic's other borders. Computed: a line colour
    tuned per theme, at exactly 3:1.
*   **Cons**: `border` is under 3:1 on several built-in themes (IronTeams Dark about 1.2-1.7:1), so
    Calm's lines would fail Goal 10 and only be reported. A computed colour makes the resolver
    read colours and adds a token the theme editor does not show.
*   **Reason for Rejection**: Lines draw in the existing `fg-subtle`, which the theme engine
    already keeps at 3:1 against the same backgrounds; the resolver only picks the token. The
    cost is lines darker (or lighter) than Classic's borders. Decided by the author after the
    re-audit (2026-12-18).

## Risks and Mitigations

| Risk | Mitigation |
| --- | --- |
| The root layout rewrite (B1, B2) breaks a pane, a drag or a popup. | B1 is zero difference in English and Arabic, with the `shell.rs` rectangle test. B2 alone changes Arabic, with the mirror test, the drag test and approved pictures. Panes keep single instances (Alternative V). |
| A trial leaks: a window keeps the trial after "Revert", or a trial is saved. | The trial is one field, `Local.style_trial`, set and cleared only through `look_changed`, which every window already follows. Nothing is saved without "Keep"; closing the window clears it. The `look` UI test checks an open pop-out. |
| A wrong step table or clamp changes every style, Classic included. | Clamps apply only to values that differ from Classic, and `Mixed` keeps `border`. The identity test runs Classic at both ends of the text size range with high contrast and reduce motion each on and off; the matrix test runs every combination. |
| The generated code grows over the budget. Phase 0 projected +5.0-5.5% for its own sweep against 5%, and Track C projects to roughly +6-7% more (section 7), plus the shell and the choices. | C1, B1 and L2 measure. A PR over the budget raises it in `ci.yml` with the reason in its body. The hard ceiling is CI itself: the GUI test build needs about 14 minutes and 12 GB of swap, and each picture step has 600 s. Choices are properties on one organism drawn on a child. |
| Per-account rows meet a device choice: compact on one account, Cards in the style. | Small cards (section 4, chat list rows); an L4 test for compact under `Lines` and `Cards`. |
| A release cut from `dev` between U1b and U3 shows Calm with its starting values, before its pictures, and before L3 and L5 if they have not landed. | The Look release is cut after U3. A build in between loses nothing: Back to default and Reset look work from U1a on. |
| Calm's lines vanish on a theme: the theme's `border` is under 3:1 on several built-in themes. | `Lines` draws in `fg-subtle`, not `border` (author, 2026-12-18). The line colour test (section 2) asserts 3:1 for `fg-subtle` against every background a line sits on, on all 12 built-in themes and both high-contrast palettes; all pass today (the literal IronTeams themes measure at least 4.30:1). A custom theme kept with "Keep my colours" may be lower (Limits). |
| Layout PRs and the Phase 0 sweep edit the same files (`sidebar.slint`, `composer.slint`, `app.slint`). | Each L PR starts after the Phase 0 PR that sweeps its files; Phase 0 touches `app.slint` only to delete the `Space` export. |

### Limits

| Limit | Behaviour at the limit |
| --- | --- |
| Custom styles | 50, as for themes. "Save as my own" past 50 says so and saves nothing. |
| `styles.json` | Read up to 1 MiB. A larger file, or one that is not a JSON object, is renamed `.bad`, and Classic applies. |
| Share line | 300 characters and 1,200 bytes. Name up to 40 characters, no `:`. |
| Seeds | Four, plus `normalize`. Edges is `Mixed` or `Lines` only. |
| Classic's own contrast | Borders and surfaces stay under 3:1 on several built-in themes (Dark surface about 1.25:1, Light about 1.14:1, borders about 1.5-1.7:1). A style changes sizes, not colours. |
| Pixel proof | Pictures at 1280x800 and Text size 100%. Other text sizes are covered by the identity test at the two ends of the range only. |
| Lines on literal themes | IronTeams Dark and Light are reported, never adjusted. Their `fg-subtle` measures, at `bd75a1d3`: Dark 6.55:1 on `bg`, 5.17:1 on `surface`, lowest 4.59:1 (`bubble-mine`); Light 5.10:1 on `bg`, 4.47:1 on `surface`, lowest 4.30:1 (`selected`, `bubble-mine`). Both pass, so Goal 10's check covers all 12 built-in themes. |
| Lines on custom themes | A custom theme saved with "Keep my colours" is not adjusted, so its `fg-subtle` may be under 3:1; the theme's contrast report already says so. The check covers the built-in themes only. |
| List width in a narrow window | The list may be narrower than the value's `list-min` (down to 220 px) so the conversation keeps 480 px (section 3). |
| Calm on the call screen | Classic's shape until C7 lands. |
| Downgrade, then upgrade | A message style changed in an older build is replaced by the one in `styles.json` after the upgrade. |
| Mirroring | The shell only; not the contents of the chat header and the message box, nor rows outside Settings (O21). |
| Trial | One at a time, 15 seconds, never saved; a restart during a trial starts with the saved style. |

## Supersedes

*   `theme-engine.md`, Non-Goals (`:190-191`): "Layout, density, message style (bubbles or flat
    lines) and sidebar sections. Those are Phase 2." Layout and message style are in this
    design. Density stays removed (brief decision); sidebar sections stay out.
*   `ui-presets-phase0.md`, Overview: the plan of three releases, with look in Release 2 and
    layout in Release 3. They are one Look release.
*   `ui-presets-phase0.md`, the Non-Goals bullet on shell geometry and Arabic mirroring, and its
    section "Shell and Arabic mirroring (separate design)": this design is that design. Its
    handover list is answered in Technical Plan, section 3 (join banner per overlay, O21 as a
    Non-Goal, one import direction, the rectangle test).
*   The brief's phasing ("Decided after the review", "Phasing"): Releases 2 and 3 are combined,
    as the brief's 2026-12-18 line records.
*   The brief's contrast gate: "3:1 between surfaces and borders or focus rings" (`:99`, and
    "3:1 contrast on borders" at `:396`), and the resolver that computes a separator colour
    and falls back to a border under 3:1 (`:146`). This design does not check Classic's
    `border` or surfaces (a theme-axis limit); it checks the lines `Lines` draws, which draw in
    the theme's `fg-subtle`. The resolver computes no colour; it only picks the token.
*   The brief's "CI-minute and generated-size budgets hold" (`:387`) and Phase 0's Goal 5
    (one budget the generated code stays within): in this release a PR over the size budget
    raises it in `ci.yml` with its reason, and the picture steps keep their 600 s limit each.
*   The first draft of this design (Status: Proposed, 2026-12-18): its six seeds, the share line
    with packed seeds, moving compact into the style with its write-back, the app bar's
    write-back, the direction sent from Rust, the two layout orders, the shared lenient loader,
    the "golden" picture wording and U1 as one PR are withdrawn.

## Non-Functional Requirements

*   **Build size and time.** Every role read is a property binding. Phase 0's "Generated UI code
    size" step in `ci.yml` (`BASE_BYTES` 158,905,527 at `38ef4e18`, budget 10% from C8) stays the gate. It
    is measured again after the first page sweep (C1), after the shell (B1) and after the
    floating message box (L2); a PR over the budget raises it with a reason in its body (Risks
    and Mitigations).
*   **Run time.** The resolver is pure and runs once per look change. A trial re-applies the
    look to every window, as a theme change does. The `Shell` bindings are in the main window
    only, not per row, and re-evaluate when the window width, the app bar width or the language
    changes, as today's width bindings in `app.slint` do. Neither cost is measured.
*   **Security and privacy.** An imported style line is untrusted text: length cap, name checks,
    the control-character filter of `share.rs`, and `clean_name` on listed keys; unknown keys
    are ignored. Nothing is applied without a trial and nothing is saved without "Keep". A style
    line never carries a custom theme, a path or a URL.
*   **Rollout and rollback.** Tracks A, B1 and C show no new control and are zero difference in
    English. U1a adds the Look section with the Classic tile and "Back to default"; U1b adds
    Customize; each L PR adds its control and removes the one it replaces in the same PR, so no
    build from `dev` loses a control. B2 is the only planned Arabic change, and E changes one
    picture. The Look release is cut after U3. A downgrade leaves `styles.json` untouched and
    finds the message style in `appearance.json` (write-back, Technical Plan, section 5).
*   **Observability.** Technical Plan, section 8, "Logs".

--------------------------------------------------------------------------------

## Detailed Implementation Plan

### Conventions

*   Each `#### PR` heading, and each row of the Track C table, is one PR into `dev`. Nothing is
    built or tested on the developer machine; CI on `feat/**` and `fix/**` branches is the
    build.
*   Line numbers are at `bd75a1d3` and are re-checked at the start of each PR.
*   **A new size role is five edits:** (1) the field in `ui/tokens/types.slint`; (2) the default
    and the alias in `ui/tokens/theme.slint`; (3) the row in `crates/appearance/src/roles.rs`,
    with slot, cap, hit and surface (Technical Plan, section 1); (4) the line in the conversion
    from `Sizes` to `SizeTokens` in `src/ui/settings/push.rs`; (5) the line in
    `size_tokens_read` beside it. A missing (3) or (5) fails the catalogue test; the conversion
    is a struct literal without `..`, so a missing (4) fails to compile; the sentinel test
    catches a wrong (4) or (5). Edits (4) and (5) exist from A5 on, which creates the
    conversion and the read-back with one line for every role present then; a Phase 0 PR that
    lands between A2 and A5 makes edits (1)-(3) only. A2 writes this rule into
    `crates/ironteams/ui/README.md`, which the Phase 0 PRs follow, and A5 updates it to five
    edits.
*   **A PR that adds a control** adds it to the Look section or the Customize sheet and removes
    the control it replaces in the same PR, with the Settings search entry and the translation.
*   **Prerequisites:** Phase 0 PR 3 (merged). Track C waits for Phase 0 PR 11. B1 needs nothing
    from Track A: `Shell`'s `in` properties default to Classic. The baseline PRs #366, #367, #369
    and `fix/ui-page-overflow` are in dev before B1 starts. The other waits are in Technical
    Plan, section 9.
*   Each PR body lists new roles (name, value, kind, readers) and any `px-ok` line.
*   Paths below are under `crates/ironteams/` unless they start with `crates/`, `scripts/`,
    `docs/`, `site/` or `.github/`.

### Track A: model, resolver, storage, share (Rust only, no Slint change)

#### PR A2: style model, role catalogue and resolver

##### `crates/appearance/src/styles.rs` (Create)
*   **Proposed Changes**: `Seeds`, `Edges`, `Choices` (with `AppBar`, `MessageBox`, `ListWidth`,
    `Header`, `ListRows`, `Messages`), `StyleDef`, `StyleChanges` (one `Option` per share-line
    key except `th`) with `apply(&StyleDef) -> StyleDef`, `StyleChoice { id, changes }`,
    `builtins()` (Classic and Calm with the starting values of Technical Plan, section 1),
    `find(custom: &[StyleDef], id)`, slug conversions for every enum (used by the share line and
    the `look-set` command).

##### `crates/appearance/src/roles.rs` (Create)
*   **Proposed Changes**: `RoleKind` (radius, text, weight, pad, gap, elev, line, size),
    `Cap { Role(&'static str), Px(u16) }`, `RoleSpec { name, kind, classic, slot,
    cap: Option<Cap>, hit: Option<&'static str>, surface: Option<Surface> }` and the `ROLES`
    table with one row per field of the Slint `SizeTokens` at the time of the PR. `Surface`
    marks the surfaces Edges covers (card, bubble, menu, dialog, message box, list card) and
    which are floating.

##### `crates/appearance/src/style_resolve.rs` (Create)
*   **Proposed Changes**: `resolve_style(def, changes: &StyleChanges, font_scale,
    high_contrast, reduced_motion) -> ResolvedStyle { sizes: Sizes, motion: MotionScale, shell:
    ShellFrame, layout: LayoutFlags, report: Vec<Clamp> }`, deriving `PartialEq`, with the types
    of Technical Plan, section 2 (`Sizes(Vec<i32>)` in `ROLES` order with `px(name)`,
    `MotionScale(u16)`, `ShellFrame { bar, bar_icons, list_default, list_min, list_max }`,
    `LayoutFlags { composer_floating, header_slim, list_cards, messages, line_colour }`,
    `LineColour`, `Clamp`, `ClampRule`). Steps 1-6 of section 2; the step tables are constants
    with a comment each.

##### `crates/appearance/src/lib.rs` (Modify)
*   **Proposed Changes**: Export the three modules. Fix the stale comment (`lib.rs:10-12`) that
    says the theme engine is "not wired into the UI yet".

##### Tests in `crates/appearance` (inline `#[cfg(test)]` in the three files)
*   **Proposed Changes**: The identity test (8 runs), the matrix test (180 combinations × two
    font scales × high contrast on and off), the line colour test (12 built-in themes and the
    two high-contrast palettes) and the accessibility tests of Technical Plan, section 2; the
    list limits of each list width value match the table of section 4.

##### `crates/ironteams/ui/README.md` (Modify)
*   **Proposed Changes**: The role edit rule of Conventions, for the Phase 0 PRs that land after
    A2.

#### PR A3: `styles.json`, the shared reader and migration

##### `crates/appearance/src/store.rs` (Modify)
*   **Proposed Changes**: `read_object_or_bad(path) -> (Option<Map>, LoadNote)`, using
    `deferred::read_file`: the JSON object of the file, `None` for a missing file, and a file
    over 1 MiB or not a JSON object renamed `<name>.bad`. `LoadNote` moves here. Tests for what
    is new: a file of exactly 1 MiB is read, one byte more is renamed `.bad`, and a missing file
    gives `None` with no note.

##### `crates/appearance/src/themes.rs` (Modify)
*   **Proposed Changes**: `ThemesFile::load_from` calls `read_object_or_bad` and keeps its own
    field and entry checks; `LoadNote` is re-exported from here. Its existing tests pass
    unchanged; that is the proof of no change.

##### `crates/appearance/src/styles_file.rs` (Create)
*   **Proposed Changes**: `StylesFile { choice: Option<StyleChoice>, custom: Vec<StyleDef> }` with
    `load_from` (via `read_object_or_bad`), `save_to`, `add` (limit 50), `rename`, `delete`,
    `reset` (choice to Classic, custom kept), `unique_name`. `from_legacy(message_style) ->
    StyleChoice` (Technical Plan, section 5).

##### `crates/appearance/src/lib.rs` (Modify)
*   **Proposed Changes**: `pub mod styles_file;` and `pub use styles_file::StylesFile`, so
    `backend/settings/prefs.rs` can name it.

##### `crates/ironteams/src/backend/settings/prefs.rs` (Modify)
*   **Proposed Changes**: `Local` gains `styles: StylesFile` and `style_trial:
    Option<StyleChoice>`; `load_styles(dir)` beside `load_themes` (`:145`), logging what the
    loader dropped; `Local::save_styles(&mut self)` beside `save_themes` (`:202`), which writes
    `styles.json` only (the `message_style` write-back comes in L5); `reset_look_files(dir)`
    beside `reset_theme_files`.

##### `crates/ironteams/src/backend/settings.rs` (Modify)
*   **Proposed Changes**: Re-export `reset_look_files`, as `reset_theme_files` is.

##### `crates/ironteams/src/backend/settings/tests.rs` (Modify)
*   **Proposed Changes**: An old `appearance.json` with Compact gives Classic with Dense lines
    messages; a downgrade build's files load unchanged after `save_styles`; a corrupt
    `styles.json` becomes `.bad` and Classic applies; a trial is never written.

##### `crates/ironteams/src/backend/settings/EGM.md` (Modify)
*   **Proposed Changes**: `styles.json`, the trial field and `reset_look_files`.

#### PR A4: the style share line

##### `crates/appearance/src/share.rs` (Modify)
*   **Proposed Changes**: `STYLE_PREFIX = "ironteams-style:"`, `pub const STYLE_MAX_LEN: usize
    = 300` and `pub const STYLE_MAX_BYTES: usize = 1200`; `MAX_BYTES` (800) becomes `pub` beside
    `MAX_LEN`. `export_style(name, seeds, normalize, choices, theme: Option<&str>)` and
    `parse_style(line) -> Result<ParsedStyle, ShareError>` with `ParsedStyle { name: String,
    def: StyleDef, ignored: Vec<String>, fallbacks: Vec<(&'static str, String)> }` (the unknown
    keys and bad `th`, already cleaned; each key that fell back to Classic with its raw value),
    with the key table and rules of Technical Plan, section 6. New
    `ShareError` variants `NotAStyle` and `BadKeys`, each with a code for the UI. Reuse
    `check_name`, `clean_name` and the control-character filter. Tests: round trip, cap, a
    missing key, unknown keys, out-of-range values, a `th` that names no built-in theme, a
    version other than 1, a value part that is not `key=value` pairs.

#### PR A5: the style reaches every window (no visible change)

##### `crates/appearance/src/resolve.rs` (Modify)
*   **Proposed Changes**: `resolve_look(appearance, themes, account, portal, high_contrast,
    now_min, styles: &StylesFile, trial: Option<&StyleChoice>, font_scale: f32, reduced_motion:
    bool)`; `ResolvedLook` gains `style: ResolvedStyle`; `resolve_style` runs after the colours
    and takes no colour. `note_look` keys on the theme id and the style id. Update every test
    call site in this file (the helper at `:393` and the calls at `:489-683`).

##### `crates/ironteams/src/backend/settings/look.rs` (Modify)
*   **Proposed Changes**: `look()` keeps its signature and passes `local.styles`,
    `local.style_trial`, the font scale and reduced motion to `resolve_look` (`:48`). `Look`
    gains `style: ResolvedStyle`; its equality includes it, so a style change re-applies the
    look and a repeat does not.

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: `apply_look` sets `Theme.sizes` from `Sizes` through
    `size_tokens(&Sizes) -> SizeTokens` beside `ui_tokens`: a struct literal without `..`, one
    line per role, `radius_card: px(s, "radius-card")`. `px` calls `Sizes::px` and expects the
    name: a name `ROLES` lacks panics on the first `apply_look`, which every UI test runs, so CI
    names it; the catalogue test keeps `ROLES` and `SizeTokens` equal, so a release cannot reach
    it. Beside it, `size_tokens_read(&SizeTokens) -> Vec<(&'static str, i32)>`, one line per
    field, for the tests (Technical Plan, section 1). Logs per Technical Plan, section 8.

##### `crates/ironteams/ui/README.md` (Modify)
*   **Proposed Changes**: The role edit rule becomes five edits (Conventions).

##### `crates/ironteams/src/ui_tests/style_roles.rs` (Create)
*   **Proposed Changes**: The catalogue test and the sentinel test of Technical Plan, section 1,
    reading values through `size_tokens_read`. A third test applies Classic through
    `apply_look` and checks the window's `sizes` did not change.

##### `crates/ironteams/src/ui_tests.rs` (Modify)
*   **Proposed Changes**: `mod style_roles;`. Each later PR adds the mod line of the test file it
    creates (`shell`, `composer`, `popout`, `look`, `look_a11y`).

##### `crates/ironteams/src/main.rs`, `crates/ironteams/src/ui/settings/hooks.rs` (Modify)
*   **Proposed Changes**: A `style.txt` section of the problem report beside `drift.txt`
    (`main.rs:683`, `hooks.rs:279`), built by `backend::settings::style_bundle_text(config_dir)
    -> String` (new, in `backend/settings/look.rs`): it loads `styles.json`, resolves the saved
    choice with the saved accessibility settings, and writes the active style id, whether it is
    changed, and the number of clamps.

##### `crates/diag/src/bundle.rs` (Modify)
*   **Proposed Changes**: The `style.txt` line in the bundle's README text (beside `:214`) and its
    test.

##### `.github/workflows/ui-compare.yml` (Modify)
*   **Proposed Changes**: The path filter (`:38`) gains `theme_shots.rs`, `settings_shots.rs`
    and `src/window_state.rs`, before any later PR changes them (U1a changes
    `settings_shots.rs`, L3 `window_state.rs`); `crates/appearance/**` is already in it.

### Track B: shell geometry and Arabic mirroring

#### PR B1: the `Shell` global (no visible change in English or Arabic)

##### `crates/ironteams/ui/stores/shell.slint` (Create)
*   **Proposed Changes**: `export global Shell` as in Technical Plan, section 3: `in` properties
    `bar-top`, `list-default`, `list-min`, `list-max` (Classic defaults); the named values
    (`top-band`, `divider`, `room`, `list-floor`, `menu-top`, `profile-inset`, `more-inset`,
    `more-width`, `corner-inset`, `fly-gap`); bindings `rtl`, `mirror` (false in B1), `dir`,
    `window-width`, `bar-size`, `content-width`, `content-x`, `content-y`, `bar-x`,
    `single-pane`, `list-fit`; pure functions `start-in`, `place`, `win-x`, `end-x`, `before`,
    `list-want`, `list-width`, `chat-room`, `split-fits`, `split-width` and the pane functions.
    Imports `apps_store`.

##### `crates/ironteams/ui/tokens/types.slint` and `ui/tokens/theme.slint` (Modify)
*   **Proposed Changes**: `struct LayoutFlags { composer-floating: bool, header-slim: bool,
    list-cards: bool, line-fg-subtle: bool }` and `in-out property <LayoutFlags> layout` on
    `Theme`, with Classic's values and no reader yet, so pop-outs get it through `apply_look`
    and each later PR (C8 for `line-fg-subtle`, L2-L4 for the others) adds only its readers and
    its Rust setter.

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: The root and content `HorizontalLayout`s (`:850`, `:873`) become one
    tree placed by `Shell`. `single-pane`, `list-width`, `chat-room`, `split-fits` and
    `split-width` (`:646-657`) and the list-only width (`:882`) call `Shell`. Every overlay of
    the table in Technical Plan, section 3 that lives in `app.slint` reads `Shell` as the table
    says (pages, apps host, call window, call side chat at `:1836-1837`, `CallMini`, search
    catcher and dropdown, toasts, incoming call, Details pane); the `pointer-pressed` hit tests
    (`:766-779`) read `Shell.menu-top`, `profile-inset`, `more-inset`, `more-width` and the
    profile menu's `hit-x` and `hit-w`; the list divider's drag and accessible min, max, step and
    value read `Shell` (`:922-931`). Engage keeps its 68 px until E.

##### `crates/ironteams/ui/organisms/apps_rail.slint` (Modify)
*   **Proposed Changes**: The three `AppsOverlays` flyouts (`:319, 357, 390`) read
    `x: Shell.win-x(Shell.fly-gap, self.width)`.

##### `crates/ironteams/ui/organisms/topbar.slint` and `ui/pages/settings.slint` (Modify)
*   **Proposed Changes**: The More menu panel (`topbar.slint:484-485`) reads
    `x: Shell.end-x(Shell.more-inset, self.width); y: Shell.menu-top`. The profile menu panel
    (`settings.slint:550-551`) reads `x: Shell.end-x(Shell.profile-inset, self.width);
    y: Shell.menu-top`; its flyouts (`:971, 1006`) read `Shell.before(…)`; `hit-left` (`:502`)
    becomes `out` properties `hit-x` and `hit-w`, covering the panel and its open flyouts.

##### `crates/ironteams/ui/organisms/sidebar.slint` (Modify)
*   **Proposed Changes**: The five popups (`ch-menu`, `menu`, `item-menu`, `team-menu`,
    `list-menu`) read `x: Shell.start-in(parent.width, <today's x>, self.width)`; their `y`
    stays.

##### `crates/ironteams/src/ui_tests/shell.rs` (Create)
*   **Proposed Changes**: For each pane and each overlay of the table, open it and check its
    rectangle against the table's expression, at 800 and 1280 px wide, with the app bar wide
    and icons only; at 640 and 799 px one pane shows and fills `content-width`; at 800 and
    1024 px the conversation keeps 480 px for each list width value (set through `Shell`'s `in`
    properties); the split shows only when `split-fits`; a press just outside each menu panel
    closes it and one inside does not. The UI tests that read `AppsStore.rail-width`
    (`app_bar.rs`, `appstore.rs`) are not changed.

#### PR E: Engage placed by `Shell` (`visual-change`, one picture)

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: `EngageView` reads `Shell.content-x` instead of `68px`, so it moves
    16 px when the app bar is icons only. This is Phase 0's "Outside Phase 0" Engage fix; if that
    PR has merged before B1, B1 moves Engage to `Shell` at zero difference and E is dropped.

#### PR B2: Arabic mirroring of the shell (`visual-change`, Arabic only)

##### `crates/ironteams/ui/stores/shell.slint` (Modify)
*   **Proposed Changes**: `mirror` becomes `rtl`. Nothing else changes in the tree: the app
    bar, the panes, the dividers, every overlay of the table and the Details pane sit at their
    logical side through bindings already in place.

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: The list divider and the split divider multiply the pointer delta by
    `Shell.dir`.

##### `crates/ironteams/ui/organisms/app_rail.slint` and `ui/organisms/apps_rail.slint` (Modify)
*   **Proposed Changes**: The active-entry indicator (`app_rail.slint:55`,
    `apps_rail.slint:95`) and the unread badge (`app_rail.slint:75`) are placed with
    `Shell.start-in`. The entries keep their top-to-bottom order.

##### `crates/ironteams/ui/organisms/app_top_bar.slint` (Modify)
*   **Proposed Changes**: The `HorizontalLayout` (`:134`) becomes the start and end slots of
    Technical Plan, section 3 ("Rows of the bars"), each item placed by `Shell.start-in` from
    its logical offset; an item behind an `if` adds a named width that is 0 while hidden. The
    contents of `chat_pane_header.slint` and `composer.slint` are out of scope.

The flyouts, the More menu, the profile menu and the five list popups need no change here:
they read `Shell` since B1 and turn with `mirror`.

##### `crates/ironteams/src/ui_tests/shell.rs` (Modify)
*   **Proposed Changes**: Compare every shell rectangle in Arabic with the mirror of English
    (`x' = width - x - w`); drag each divider toward the conversation in English and in Arabic
    and check the list widens; the top bar's items are in mirrored order. The PR body gives the
    count of generated sub-components of `app.rs` before and after, to show no subtree was
    copied.

##### `crates/ironteams/src/ui_tests/style_shots.rs` (Modify)
*   **Proposed Changes**: No scene change; the Arabic pictures change once and are approved with
    the label.

### Track C: the rest of the app (after Phase 0 PR 11)

Each PR follows the Phase 0 sweep rules: every counted literal of its files becomes a role with
today's value, the files join `token-clean.txt`, zero difference, roles listed in the body and
in `roles.rs`. Counts use Phase 0's counting rules at `bd75a1d3`.
Files are under `crates/ironteams/ui/` and end in `.slint`.

| PR | Area | Files (literals) |
| --- | --- | --- |
| C1 | Calendar | `pages/calendar`, `pages/no_calendar`, `organisms/calendar_dialogs`, `organisms/calendar_event`, `organisms/calendar_form`, `organisms/meeting_card`, `organisms/meeting_options`, `organisms/jump_date`, `organisms/remind` (342) |
| C2 | Teams and chat side panes | `pages/teams_page`, `pages/storyline`, `organisms/channel_tabs`, `organisms/participants`, `organisms/new_chat`, `organisms/details_pane`, `organisms/chat_note`, `organisms/reader`, `organisms/shared_view`, `organisms/media` (340) |
| C3 | Apps pages | `pages/apps_flows`, `pages/apps_host`, `pages/apps_notes`, `pages/apps_recaps`, `pages/apps_store_view`, `pages/apps_tasks` (330) |
| C4 | Files | `pages/onedrive`, `organisms/drive_file_picker`, `organisms/drive_items`, `organisms/drive_nav`, `organisms/drive_share_dialog`, `organisms/file_viewer` (185) |
| C5 | Activity, Find, Later, Engage, palette | `pages/activity`, `pages/find`, `pages/later`, `pages/engage`, `pages/palette`, `organisms/shortcuts`, `organisms/waiting`, `organisms/notice_banner` (243); `waiting.slint`'s 23 `px-ok` lines become roles |
| C6 | Sign-in and AI access | `pages/login`, `organisms/sign_in_brand`, `organisms/ai_access`, and the one literal in `app.slint` (141) |
| C7 | Call screen, shape and spacing only | `pages/call_window`, `pages/calls_page`, the 14 files `organisms/call_*.slint`, `organisms/desktop_call_window`, `organisms/ongoing_call_strip`, `organisms/share_window`, `organisms/video_clip`, `organisms/video_effects`, `organisms/video_preview` (radius, pad and gap of 479 counted; text, weight and elev stay literals). Not added to `token-clean.txt`; the ratchet keeps the rest. Changes Calm's `call` and `call-panel` pictures if U3 has landed (`visual-change`). |

#### PR C8: `line` and `size` kinds

C8 lands right after Phase 0 PR 11 and before C1-C7 (Technical Plan, sections 7 and 9).

##### `scripts/check-ui-layers.sh` (Modify)
*   **Proposed Changes**: Rule 5 counts `line` (`border-width`) and `size` (`height`, `width`,
    `min-height`, `min-width`), each only in its listed files of Technical Plan, section 7, as a
    ratchet only: the count of a listed file may go down, never up, and token-clean keeps
    meaning the five Phase 0 kinds. Other files are not counted for these kinds. The baseline
    records today's counts, so no file fails when C8 lands.

##### `scripts/test-check-ui-layers.sh` and `scripts/fixtures/ui-literals/` (Modify)
*   **Proposed Changes**: New fixture cases `line-listed-up` (a listed file gains a
    `border-width` literal: fails), `line-listed-down` (passes), `line-unlisted` (not counted),
    `size-listed-up`, `size-listed-down`, `size-unlisted`, and `line-token-clean` (a token-clean
    listed file with a `border-width` literal passes, because token-clean covers the five
    Phase 0 kinds only).

##### `crates/ironteams/ui/tokens/types.slint`, `ui/tokens/theme.slint`, `crates/appearance/src/roles.rs`, `src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: `line-card`, `line-bubble`, `line-menu`, `line-dialog` and
    `line-composer` with today's values (five edits each); `Theme.line(c: Tokens) -> color`;
    `apply_look` sets `Theme.layout.line-fg-subtle` from `LayoutFlags.line_colour`.

##### `crates/ironteams/ui/atoms/menu.slint`, `atoms/dialog_frame.slint`, `molecules/cards.slint`, `organisms/message_row.slint`, `organisms/composer.slint` (Modify)
*   **Proposed Changes**: Each covered surface reads its line role for `border-width` and
    `Theme.line(c)` for `border-color`; a bubble gets `border-width: Theme.line-bubble` (0 px
    under Classic). Zero difference.

##### `crates/ironteams/ui/README.md` (Modify)
*   **Proposed Changes**: Rule 5's new kinds and their file list; the `Shell` rules (who may read
    it: shell files and overlays only); the rule that a layout choice is a property on one
    organism drawn on a child.

### The Look section, Customize and the layout choices

#### PR U1a: the Look section, the trial and recovery

##### `crates/ironteams/ui/pages/settings_pages.slint` (Modify)
*   **Proposed Changes**: A "Look" section above Theme with the Classic tile, the status line and
    "Back to default".

##### `crates/ironteams/ui/stores/settings_store.slint` (Modify)
*   **Proposed Changes**: `look-tiles: [LookTile]`, `look-status: string`, `look-changed: bool`
    and `look-trial-seconds: int`, with `LookTile` as in Technical Plan, section 6 (all its
    fields, filled for the Classic tile).

##### `crates/ironteams/ui/organisms/look_trial_bar.slint` (Create) and `ui/app.slint` (Modify)
*   **Proposed Changes**: The Keep/Revert bar with the seconds left, at
    `x: Shell.win-x(8px, self.width); y: Shell.top-band + 8px; z: 63` (above Settings at 60);
    `app.slint` shows it while `look-trial-seconds` is above 0.

##### `crates/ironteams/src/ui/settings/look.rs` (Create)
*   **Proposed Changes**: Commands `look-pick`, `look-set`, `look-keep`, `look-revert`,
    `look-reset`. A change sets `Local.style_trial` and calls `look_changed`; a
    `slint::Timer` of one second counts `look-trial-seconds` down from 15 and reverts at 0; each
    new change restarts it. Keep calls `Local::save_styles`. The trial is never written, so
    closing the window without Keep leaves the saved style for the next start. Fills the
    `look-*` properties.

##### `crates/ironteams/src/ui/settings/command.rs`, `src/ui/settings.rs`, `src/ui/settings/install.rs` (Modify)
*   **Proposed Changes**: Route the `look-*` commands; register the module.

##### `crates/ironteams/ui/pages/palette.slint` and `src/ui_tests/palette.rs` (Modify)
*   **Proposed Changes**: "Reset look" beside "Reset theme" (`palette.slint:58`); the palette test
    that lists the first labels is updated.

##### `crates/ironteams/src/main.rs` (Modify)
*   **Proposed Changes**: `--reset-look`: before the window opens, `reset_look_files`, skipped in
    demo mode and logged like `--reset-theme`.

##### `crates/ironteams/src/updater/at_start.rs` and `src/updater/EGM.md` (Modify)
*   **Proposed Changes**: `--reset-look` joins the flags `plain_start` allows (`at_start.rs:26`)
    and its test (`:154`).

##### `crates/ironteams/src/backend/settings/index.rs` (Modify)
*   **Proposed Changes**: Settings search finds Look, Back to default and Reset look in both
    languages.

##### `crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: "Look" / "الشكل", "Classic" / "كلاسيكي", "Back to default", "Reset
    look", "Keep", "Revert", each with its own msgid and context; the author checks the Arabic
    for gender agreement with "الشكل" in the PR.

##### `crates/ironteams/src/ui_tests/look.rs` (Create)
*   **Proposed Changes**: A `look-set` trial applies to the main window and an open pop-out; the
    timer reverts after 15 s (`testing::mock_elapsed_time`, as in `ui_tests.rs:682`); Keep saves
    and survives a restart (the `restart` helper of `ui_tests/themes.rs:37`); a restart during a
    trial starts with the saved style; "Back to default" and "Reset look" apply Classic.

##### `crates/ironteams/src/ui_tests/settings_shots.rs` (Modify)
*   **Proposed Changes**: The Appearance pictures change (the Look section), in both directions.

#### PR U1b: Customize, Calm's tile and custom styles

##### `crates/ironteams/ui/organisms/look_sheet.slint` (Create) and `ui/app.slint` (Modify)
*   **Proposed Changes**: The Customize side sheet at the logical end, over the content area,
    hosted by `app.slint` at the place and z of the table in Technical Plan, section 3, shown
    while `SettingsStore.look-sheet-open`. Groups as in section 6; U1b fills Shape (corners,
    edges), Space (spacing) and More (motion, "Clean up sizes"); a group without controls is not
    shown. Each control is a segmented picker drawn from a `LookRow`, or its `note` when set:
    under high contrast, Edges shows "High contrast draws lines with every look except
    Classic"; under Reduce motion, Motion shows "Animations are off in Accessibility". The close
    button and Esc send `look-sheet-close`. Reads only roles and `Shell`.

##### `crates/ironteams/ui/tokens/theme.slint`, `ui/tokens/motion.slint` (Modify)
*   **Proposed Changes**: `Theme.motion-pct` (100 by default); `Motion` multiplies its five
    durations by it.

##### `crates/ironteams/ui/pages/settings_pages.slint` (Modify)
*   **Proposed Changes**: The Calm tile, "Customize" (sets `look-sheet-open` and closes
    Settings), the status line ("Calm (changed)", "Go back to Calm", "Save as my own"), "Use
    <theme> too", and the custom styles with rename and delete. Opening Settings while the
    sheet is open sends `look-sheet-close` first.

##### `crates/ironteams/ui/stores/settings_store.slint` (Modify)
*   **Proposed Changes**: `look-values: [LookRow]` and `LookStep` as in Technical Plan,
    section 6, `look-sheet-open: bool` and `look-suggest-theme: string`.

##### `crates/ironteams/src/ui/settings/look.rs` and `src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: Commands `look-save-as`, `look-delete`, `look-rename`,
    `look-use-theme` and `look-sheet-close` (clears `look-sheet-open`; during a trial, reverts as
    `look-revert`); picking a preset over unsaved changes asks once. `apply_look` sets
    `Theme.motion-pct`.

##### `crates/ironteams/src/backend/settings/index.rs`, `translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: Customize, Calm / "هادئ", each seed and step name, the two sentences.

##### `crates/ironteams/src/ui_tests/look.rs` and `settings_shots.rs` (Modify)
*   **Proposed Changes**: "(changed)" appears after one change and "Go back" clears it; Save as
    my own asks for a name; the sentences replace the pickers under high contrast and Reduce
    motion; the sheet opens over the content with Settings closed; closing it during a trial
    reverts and after Keep does not. A `settings_shots` scene for the open sheet, in both
    directions.

#### PR L1: app bar (side, top, icons)

##### `crates/ironteams/ui/organisms/app_rail.slint` (Modify)
*   **Proposed Changes**: `orientation` property; in `top` the entries lie in a row with icons
    only. Entries that do not fit `Shell.top-apps` go into a "More apps" button.

##### `crates/ironteams/ui/organisms/app_top_bar.slint` (Modify)
*   **Proposed Changes**: In `top`, the start slot holds, from the logical start, the logo, the
    app bar (`Shell.top-apps` wide, with "More apps"), Back and Forward, then the search box;
    the end slot is unchanged, with Settings and the profile at the end.

##### `crates/ironteams/ui/organisms/apps_rail.slint` (Modify)
*   **Proposed Changes**: "More apps" opens the existing "View more apps" panel under the top bar
    in `top`: `x: Shell.win-x(Shell.fly-gap, self.width)`, `y` from `Shell.top-band +
    Shell.fly-gap`.

##### `crates/ironteams/ui/stores/shell.slint` and `ui/app.slint` (Modify)
*   **Proposed Changes**: `top-apps` (Technical Plan, section 4); the side app bar is drawn only
    when `Shell.bar-top` is false (its `width` is `Shell.bar-size`, 0 under Top, so it is not an
    `if` and keeps its state).

##### `crates/ironteams/src/backend/appstore/mod.rs`, `bar.rs`, `cmd.rs` (Modify)
*   **Proposed Changes**: `AppsCmd::RailCollapsed(bool)` in `cmd.rs`, handled in `mod.rs` beside
    `RailCollapse` (`:131`): it sets `collapsed` and calls `apps_push_rail` (`bar.rs:276`). The
    Collapse/Expand button still sends `RailCollapse` and flips it for the session. Nothing is
    written to `rail.json`.

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: `look_changed` sets `Shell.bar-top` from `ResolvedStyle.shell`, and
    sends `Cmd::Apps(AppsCmd::RailCollapsed(shell.bar_icons))` through `Ctl.tx` on the first
    look and whenever `bar_icons` differs from `Ctl.last_look`'s (Technical Plan, section 3,
    "The Icons carrier").

##### `crates/ironteams/ui/organisms/look_sheet.slint`, `ui/pages/settings_pages.slint` (Modify)
*   **Proposed Changes**: The App bar control in the Layout group; the "Show app names" switch is
    removed from Settings (auto collapse, order and hidden entries stay).

##### `crates/ironteams/src/backend/settings/index.rs`, `translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: The App bar control and its steps; "Show app names" no longer found.

##### `crates/ironteams/src/ui_tests/app_bar.rs`, `settings.rs`, `style_shots.rs`, `settings_shots.rs` (Modify)
*   **Proposed Changes**: Top and icons in both directions (Settings reachable, no overlap at
    800 px; one pane at 640 and 799 px under Top); Icons survives a restart (the `restart`
    helper of `ui_tests/themes.rs:37`); the Collapse button still toggles; a Collapse press
    during a trial of Icons is undone by Revert and kept by Keep, and a press during a trial of
    something else survives Revert; new scene `appbar-top`, drawn in English and Arabic; the App
    bar section picture changes. `ui_tests/appstore.rs:299-301` (`rail-collapse`) is
    unchanged.

#### PR L2: floating message box

##### `crates/ironteams/ui/organisms/composer.slint` (Modify)
*   **Proposed Changes**: `in property <bool> floating`; the box is drawn on a child with
    `pad-composer-float`, `radius-composer-float`, `elev-composer-float` and `line-composer`
    (Technical Plan, section 4); the root stays plain. No overlay.

##### `crates/ironteams/ui/tokens/types.slint`, `ui/tokens/theme.slint`, `crates/appearance/src/roles.rs`, `src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: The roles `pad-composer-float` (12 px), `radius-composer-float` (8 px,
    `cap: None`) and `elev-composer-float` (Classic's `elev-menu`), five edits each.

##### `crates/ironteams/ui/app.slint`, `ui/organisms/chat_window.slint`, `ui/organisms/channel_posts.slint` (Modify)
*   **Proposed Changes**: The main, split, pop-out and thread composers pass
    `Theme.layout.composer-floating`; the call chat and `message_row.slint`'s inline edit pass
    nothing (false). The jump-to-latest bar, `TypingIndicator`, `SelectBar` and `OofNotice` keep
    their order above the box.

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: Set `Theme.layout.composer-floating`.

##### `crates/ironteams/ui/organisms/look_sheet.slint`, `src/backend/settings/index.rs`, `translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: The Message box control in the Layout group.

##### `crates/ironteams/src/ui_tests/composer.rs` (Create) and `style_shots.rs` (Modify)
*   **Proposed Changes**: The draft text and focus survive a switch between bar and floating;
    the last message is not covered; scene `composer-floating` in both directions.

#### PR L3: list width and header

##### `crates/ironteams/src/window_state.rs` (Modify)
*   **Proposed Changes**: `sidebar_width_to_save(w)` (`:303`) returns `None` for `0` (never
    dragged) and the width clamped to 220-600 px otherwise; `sidebar_width_to_restore` (`:309`)
    is unchanged. The call sites stay as they are: `capture` (`:418`) saves
    `w.get_sidebar_width()`, and the restore (`:575`) sets it only when a width was saved, so a
    window with nothing saved keeps `0` and shows the style's default. No style value is read
    here (Technical Plan, section 4). The unit tests at `:750-757` change for `0` and for a
    dragged 320.

##### `crates/ironteams/src/ui_tests/window_state.rs` (Modify)
*   **Proposed Changes**: A window that was never dragged saves nothing, under any list width
    value and during a trial of Narrow; a dragged width survives a style change and a restart;
    a width saved by an older build loads as the user's width.

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: `look_changed` sets `Shell.list-default`, `list-min` and `list-max`;
    `apply_look` sets `Theme.layout.header-slim` and the three header roles.

##### `crates/ironteams/ui/tokens/types.slint`, `ui/tokens/theme.slint`, `crates/appearance/src/roles.rs` (Modify)
*   **Proposed Changes**: The roles `size-header-pane`, `size-header-column` and
    `size-header-column-plain` (five edits each, values in Technical Plan, section 4).

##### `crates/ironteams/ui/organisms/chat_pane_header.slint` and `chat_column.slint` (Modify)
*   **Proposed Changes**: Heights from the header roles; in slim, the secondary line moves into
    the title's tooltip and stays in the accessible description; every button stays.
    `ChatColumn` gets `in property <bool> slim-header: true`; with a close button its header is
    `root.slim-header ? Theme.size-header-column : 60px` (the 60 px literal stays on the `size`
    ratchet: the call chat keeps today's header), and without one
    `Theme.size-header-column-plain`.

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: The four pane offsets and heights (`:1212-1235`, `y: 60px` and
    `height: parent.height - 60px`) read `Theme.size-header-pane`. The call chat
    (`:1834`) passes `slim-header: false`. `sidebar-width` (`:642`) defaults to `0px` (never
    dragged), so B1's `Shell.list-width(sidebar-width)` shows the style's default until the
    user drags.

##### `crates/ironteams/ui/organisms/look_sheet.slint`, `src/backend/settings/index.rs`, `translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: The List width and Header controls in the Space group.

##### `crates/ironteams/src/ui_tests/chat_header.rs` and `style_shots.rs` (Modify)
*   **Proposed Changes**: Every header button is reachable and at least 24 px in slim; the
    Storyline, Shared, Recap and Details panes start right under a slim header and reach the
    bottom; the call chat keeps 60 px under slim; scene `header-slim`.

#### PR L4: chat list rows (lines, cards)

##### `crates/ironteams/ui/organisms/sidebar.slint` (Modify)
*   **Proposed Changes**: `ChatItem` height and avatar (`:283-286`) from the row roles of
    Technical Plan, section 4, per row kind; cards draw the row on a child with
    `radius-list-card`, the `pad-list-card` margin, `line-list-card` in `Theme.line(c)` and the
    surface colour. `ListStore.compact`, its Settings control "Chat list rows"
    (`settings_pages.slint:293-297`) and the … menu stay as they are; `ui/lists.rs:64`, which
    sets `compact` per account, is unchanged.

##### `crates/ironteams/ui/tokens/types.slint`, `ui/tokens/theme.slint`, `crates/appearance/src/roles.rs`, `src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: The row and card roles of Technical Plan, section 4 (`size-row`,
    `size-row-preview`, `size-row-compact`, `size-row-avatar`, `size-row-avatar-compact`,
    `size-card-row`, `size-card-row-preview`, `size-card-row-compact`, `pad-list-card`,
    `pad-list-card-compact`, `radius-list-card` with `Cap::Role("size-card-row-compact")`,
    `line-list-card`), five edits each; `apply_look` sets `Theme.layout.list-cards`.

##### `crates/ironteams/ui/organisms/look_sheet.slint`, `src/backend/settings/index.rs`, `translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: The "Chat list" control (Lines, Cards) in the Layout group.

##### `crates/ironteams/src/ui_tests/lists.rs`, `list_parity.rs`, `style_shots.rs`, `settings_shots.rs` (Modify)
*   **Proposed Changes**: Row heights per kind; compact under Lines and under Cards (small cards, Technical Plan section 4); hover buttons placed inside cards; scene `list-cards`.

#### PR L5: message style in the style, and the pop-out

##### `crates/ironteams/ui/pages/settings_pages.slint` and `ui/organisms/look_sheet.slint` (Modify)
*   **Proposed Changes**: Message style moves from the Messages section of Settings to the Text
    group of the sheet as "Messages"; its third value reads "Dense lines".

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: `SettingsStore.message-style` comes from the style (`compact` for Dense
    lines) instead of `appearance.json` (`push.rs:446`); the style becomes the source of the
    message style (Technical Plan, section 5).

##### `crates/ironteams/src/backend/settings/prefs.rs` and `src/ui/settings/command.rs` (Modify)
*   **Proposed Changes**: `Local::save_styles` also writes `message_style` to `appearance.json`
    (the downgrade write-back). The old `message-style` command (`command.rs:212-219`) is
    removed with its control.

##### `crates/ironteams/src/ui/popout.rs` (Modify)
*   **Proposed Changes**: The pop-out copies message style and the show-avatars, times and
    reactions switches from `SettingsStore`, not only spelling and dictation.

##### `crates/ironteams/src/backend/settings/index.rs` (Modify)
*   **Proposed Changes**: Settings search finds Messages under Look.

##### `crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: "Dense lines" / "سطور متقاربة" with its own context; the message style
    description at `:3867`, which names Compact, is rewritten. The chat list "Compact" string
    (`:8343`) stays.

##### `crates/ironteams/src/ui_tests/popout.rs` (Create), `message_style.rs`, `settings.rs`, `settings_shots.rs` (Modify)
*   **Proposed Changes**: A pop-out opened with Flat draws flat rows; the message style tests
    drive the sheet control; the Messages section picture changes. In `ui_tests/settings.rs`,
    `the_appearance_page_sets_the_message_style_and_keeps_it` (`:2033-2059`) drives the sheet and
    checks both `styles.json` and the `appearance.json` write-back;
    `the_message_density_setting_is_gone_and_an_old_saved_value_is_ignored` (`:2118-2124`)
    keeps its fixture and also checks that the legacy derivation gives Flat. `audit_shots.rs`
    (`:1112-1120`) sets `SettingsStore.message-style` directly and needs no change.

### Calm and sharing

#### PR U3: Calm, its pictures and the accessibility checks

##### `crates/appearance/src/styles.rs` (Modify)
*   **Proposed Changes**: Calm's final values, after the picture review.

##### `crates/ironteams/src/ui_tests/style_shots.rs` (Modify)
*   **Proposed Changes**: `draw(theme)` becomes `draw(theme, preset: Option<&str>)` (Technical
    Plan, section 8); `style_light_to_png` and `style_dark_to_png` pass `None`.
    `style_calm_light_to_png` and `style_calm_dark_to_png` pass `Some("builtin:calm")`: the 12
    screens drawn with Calm in both directions, 48 pictures named
    `style-calm-<screen>-1280x800[-ar]-<light|dark>.png`, added with `visual-change` and
    approved in this PR.

##### `.github/workflows/ui-compare.yml` (Modify)
*   **Proposed Changes**: Two steps in each of the two jobs, beside `style_light_to_png` and
    `style_dark_to_png`, with the same 600 s limit. (The path filter was extended in A5.)

##### `crates/ironteams/src/ui_tests/look_a11y.rs` (Create)
*   **Proposed Changes**: For Classic and Calm on the 12 screens: every button and row at least
    24 px (this measures the controls with a literal height, which the resolver does not clamp),
    the focus ring visible on the focused control, no text under 11 px, no overlap between the
    app bar, the top band, the content and an open overlay; under Calm the covered surfaces draw
    their line in `fg-subtle`.

#### PR U2: share line, chip and Import

##### `crates/ironteams/src/markdown.rs` (Modify)
*   **Proposed Changes**: `style_chip(plain) -> Option<StyleChip>` with `StyleChip { name:
    String, line: String }`, beside `theme_chip`, same rules (whole message, trimmed, under
    `share::STYLE_MAX_LEN` and `STYLE_MAX_BYTES`). `theme_chip` reads `share::MAX_LEN` and
    `MAX_BYTES` instead of 200 and 800 (`:1317`). `row_fingerprint.rs` needs no change: the chip
    is derived from the message text, which the fingerprint already covers; if a `MsgData`
    field is added, it is added there too (its destructure has no `..`).

##### `crates/ironteams/src/ui.rs` and `ui/tokens/types.slint` (Modify)
*   **Proposed Changes**: `Msg` gains `style-name` and `style-line` beside the `theme-*` fields;
    `ui.rs` fills them as it fills the theme chip (`:480`).

##### `crates/ironteams/ui/molecules/cards.slint` and `ui/organisms/message_row.slint` (Modify)
*   **Proposed Changes**: A look chip beside `ThemeChipCard`: name, a small shape drawing,
    "Preview"; `message_row.slint` shows it as it shows the theme chip (`:802`).

##### `crates/ironteams/src/main.rs` and `src/ui/settings/themes.rs` (Modify)
*   **Proposed Changes**: A `style-preview` route beside `theme-preview` (`main.rs:1265`). The
    Import box and `route_theme_preview` accept both prefixes; a style line starts a trial with
    the Keep/Revert bar and fills `look-ignored-keys`.

##### `crates/ironteams/ui/stores/settings_store.slint`, `ui/pages/settings_pages.slint`, `src/ui/settings/look.rs` (Modify)
*   **Proposed Changes**: `look-ignored-keys`; "Copy look" and "Import" in the Look section;
    commands `look-copy` and `look-import`.

##### `crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: "Copy look", the chip's label, and the sentences of `NotAStyle` and
    `BadKeys`.

##### `crates/ironteams/src/ui_tests/themes.rs` and `look.rs` (Modify)
*   **Proposed Changes**: Import of a style line, of a line with unknown keys, of a malformed line
    (one sentence, nothing applied), and the chip's Preview.

### Docs

##### `docs/designs/ui-presets-release2.md` (Modify)
*   **Proposed Changes**: Status set to Implemented, with the PR numbers, when U2 merges.

##### `docs/designs/README.md` and `docs/egm/concepts_brief_ui_presets.md` (Modify)
*   **Proposed Changes**: The README row and the brief's 2026-12-18 line were added with the
    draft; the README row's summary is brought in line with this revision.

##### `docs/designs/ui-presets-phase0.md` and `docs/designs/theme-engine.md` (Modify)
*   **Proposed Changes**: One line each pointing to this design, per "Supersedes".

##### `README.md`, `site/troubleshooting.html` (Modify, at release)
*   **Proposed Changes**: The Look feature, the presets, sharing, and `--reset-look` beside
    `--reset-theme`; bump the "Docs synced to commit" markers.

##### `crates/appearance/EGM.md`, `crates/ironteams/src/ui/settings/EGM.md`, `crates/ironteams/src/ui/EGM.md` (Modify)
*   **Proposed Changes**: The new modules, `Shell`, the trial and the commands.

### Verification Plan

*   **Compilation/Build**: CI `ci.yml` on each `feat/**` branch (Conventions).
*   **Unit Tests**: `crates/appearance` tests (identity, matrix and accessibility tests of the
    resolver, share line, `styles.json` load and migration, `read_object_or_bad`);
    `backend/settings/tests.rs`; `window_state.rs` tests.
*   **UI Tests**: `style_roles`, `shell`, `look`, `look_a11y`, `composer`, `popout`, and the
    modified `app_bar`, `lists`, `list_parity`, `chat_header`, `message_style`, `settings`,
    `palette`, `themes` and `window_state` tests.
*   **Static Analysis**: `scripts/check-ui-layers.sh` rules 1-5 with the new kinds, and its
    self-test with the C8 fixture cases; `cargo clippy` in CI.
*   **Screenshots**: `ui-compare.yml` zero difference on `style_shots`, `theme_shots` and
    `settings_shots` for every PR except: B2 (Arabic only), E (the Engage picture), the Settings
    pictures of U1a, U1b, L1, L4, L5 and U2 ("Copy look" and "Import" on the Appearance page),
    the open-sheet scene of U1b each time L1-L5 add a row to the sheet, C7 for Calm's two call
    pictures, and the new scenes of L1-L4 and U3, each approved with `visual-change`.
*   **Size**: the debug `app.rs` within the budget after C1, B1 and L2.
*   **By hand after the release**: in Arabic and English, at Text size 100% and 150%: pick Calm,
    keep it, restart, check every main page; try each layout choice and let it revert; switch the
    language with a pop-out open; share a line between two machines; start with `--reset-look`.

--------------------------------------------------------------------------------

*Drafted with EGM*
