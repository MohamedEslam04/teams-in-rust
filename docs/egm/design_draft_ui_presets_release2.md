# UI style presets, Release 2: Look page, Customize, layout choices and the shell

*   **Author:** Mohamed Eslam
*   **Status:** Draft
*   **Date:** 2026-12-18
*   **Code figures measured at:** commit `bd75a1d3` (dev, "Merge pull request #363"), unless a
    figure names another commit. Line numbers are re-checked at the start of each PR.
*   **Brief:** [concepts_brief_ui_presets.md](concepts_brief_ui_presets.md)
*   **Builds on:** [UI style presets, Phase 0](../designs/ui-presets-phase0.md) and
    [Theme engine](../designs/theme-engine.md)

--------------------------------------------------------------------------------

## Overview

IronTeams is a desktop client for Microsoft Teams written in Rust, with its user interface in
Slint. Today the user can change the colours of the app in detail (themes, a custom theme
editor, a share line), but not its shape: corner roundness, spacing, lines or shadows, text
proportions, or where the main parts of the window sit. The user's words were that he "can't
find anything to change the UI with".

This design adds a second axis next to the colour theme, called a **style** in the code. A style
sets the look of the whole app and a bounded set of layout choices. The user picks a ready-made
preset or opens Customize, sees the change on the real window, and keeps it or lets it revert.

The brief planned three releases (Phase 0 tokens, then look, then layout). On 2026-12-18 the
author merged the last two: **this release ships look and layout together.** Phase 0 stays a
separate, earlier piece of work (PRs 4-11 in the main session), and this design starts where it
ends.

Terms used throughout:

*   **style**: the user's choice of look and layout, stored apart from the colour theme. Its name
    on screen is decided in this design (Open Questions).
*   **seed**: one of about six stepped values a style is made of (shape, spacing, edges, type
    ratio, weight contrast, motion). The user picks a step, never a pixel value.
*   **layout choice**: one of five bounded switches (app bar, message box, pane widths, header,
    chat list rows). Each has two or three named values.
*   **preset**: a named style shipped with the app: Classic (today's look, frozen), Calm, and
    later Crisp, Dense and Cozy (working names).
*   **role**: a named size on the Slint `Theme` global (`radius-card`, `text-row-title`), added by
    Phase 0. Every role holds today's value as its default.
*   **resolver**: the pure Rust function that turns a style, the theme, the accessibility settings,
    the direction and the window size into every role value and the shell geometry.
*   **shell**: the frame of the main window: the app bar (rail), the top bar, the content area and
    the overlays drawn over it (Settings, Teams, Engage, the call window and so on).
*   **token-clean**: a file listed in `crates/ironteams/ui/token-clean.txt`, with no size literals
    left (Phase 0, rule 5 of `scripts/check-ui-layers.sh`).
*   **Keep/Revert bar**: a bar shown while a style change is on trial. It reverts by itself after
    15 seconds without an answer.

## The Problem

**For the user.**

*   Settings › Appearance offers colour themes, text size, message style (Bubbles, Flat, Compact)
    and app bar order. Nothing there changes the shape or the arrangement of the window.
*   Someone who finds the Teams look cramped or noisy has no way to get a calmer or denser app,
    short of editing a theme's colours.
*   The few layout variants that exist are scattered and named for their mechanism: "Show app
    names" and auto collapse for the app bar, a dragged sidebar width, "Show previews" for the
    chat list, the format toolbar button in the message box.

**In the code.**

*   **Most sizes cannot change yet.** On dev, `SizeTokens` on `Theme` holds the text roles only
    (PR #356). Radius, padding, spacing and shadow roles arrive with Phase 0 PRs 4-11, which are
    open. `token-clean.txt` is empty; the literal check reports 158 files with literals and 28
    `px-ok` lines.
*   **Phase 0 stops at the main screens.** It sweeps about 1,700 of 3,844 counted literals. About
    2,140 literals in 70 files (Activity, Calendar, Teams, Calls, Engage, Find, the apps pages)
    and the whole call screen stay as literals. A Corners control that changes the chat but not
    Calendar would be half dead, against the project rule that a control must change what it
    says it changes.
*   **Some of what a style needs is not a role at all.** Width, height and `border-width` were
    left out of Phase 0 (about 1,522 literals, 282 of them `border-width`). Calm's "lines instead
    of shadows" and the slim header need some of them.
*   **The shell cannot take layout choices.** `app.slint` never reads `Theme.rtl`, and Slint does
    not mirror layouts by itself. Overlays sit at `x: AppsStore.rail-width; y: 48px`, the rail is
    always the first child of a fixed `HorizontalLayout`, and the chat header is a fixed 60 px. A
    top app bar or a floating message box would put every overlay in the wrong place, in English
    and in Arabic.
*   **Nothing in Rust knows about sizes.** `apply_look` (`src/ui/settings/push.rs`) sets colours,
    text scale, high contrast, reduced motion, the clock and fonts. No Rust model of sizes or
    layout exists, so there is nothing to save, share or reset.
*   **Four stores already hold appearance values.** `appearance.json` (message style, and the
    `density` field kept only so old files load), `rail.json` (app bar order, hidden entries,
    auto collapse), `window-state.json` (dragged sidebar width) and the per-account store (chat
    list previews). A style has to say which of these it owns.
*   **The quality gate checks pixels, not quality.** `ui-compare.yml` proves a change is a no-op
    against the base. It cannot say whether a new preset looks right, and the contrast check
    covers text colours only, so a style whose cards lose their edges on a dark theme passes.

## Goals

1.  **A style model in Rust.** A style is six stepped seeds (shape 0-4, spacing 0-2, edges, type
    ratio 0-2, weight contrast 0-2, motion 0-2), a `normalize` flag, and six choices (app bar,
    message box, list width, header, chat list rows, message style). The middle step of every
    seed is Classic exactly. It lives in `crates/appearance`, with no Slint dependency, and
    presets are data.
2.  **One resolver.** A pure function turns style, theme, accessibility, direction and window size
    into every role value and the shell geometry. It clamps to fixed rules (hit target at least
    24 px at every text size, radius at most half the height, smallest text at least 11 px,
    content keeps a minimum width) and reports every value it changed. Unit tests run every seed
    and layout combination against every built-in theme, in Arabic and English.
3.  **The whole app follows the style.** Every page and organism outside the call screen is
    token-clean for the five Phase 0 kinds. The call screen follows shape and spacing only. The
    width, height and border roles a preset or layout choice needs become roles too.
4.  **The shell has one geometry source and mirrors for Arabic.** Overlays, flyouts, popups and
    drag handles read positions from it, never from literals. In Arabic, the rail, the chat list
    and the conversation sit in mirrored order, and drags move the right way.
5.  **Five layout choices and message style**, each value working in both directions:
    *   app bar: side, top (icons at the start of the top bar), icons only;
    *   message box: bottom bar, floating card (in every conversation: main, split, pop-out,
        channel thread);
    *   list width: narrow, medium, wide, which set the default and limits of the chat list
        width (the width the user drags stays the user's);
    *   header: tall, slim;
    *   chat list rows: lines, dense lines (today's per-account "compact"), cards;
    *   message style: bubbles, flat, dense lines (today's "Compact", renamed).
6.  **Two presets ship.** Classic is today's look, pixel-identical in English at every Text size
    setting. In Arabic, Classic changes once, by design: the shell mirrors (Goal 4). That change
    ships in its own PRs with the `visual-change` label and approved pictures, and Classic is
    pixel-identical in Arabic from then on. Calm is the first new preset, with golden screenshots
    approved once in Arabic and English, light and dark.
7.  **Customize on the real window.** Settings shows presets as picture tiles and a Customize
    panel with the seeds and layout choices, the most visible first. Every change applies to the
    real window at once, with the Keep/Revert bar. Cancel and closing the window revert too.
8.  **Save, share and recover.** The user can save a custom style, export it as one line of text
    and import one (also from a chip in chat, as themes do). "Back to default" is always visible
    on the Appearance page, and "Reset style" works from the command palette and at start-up.
    Settings stays reachable in the same place whatever the style.
9.  **Upgrade and downgrade are safe.** A user who never opens Customize sees no change after the
    update, whatever their old message style, density or rail settings, apart from the Arabic
    mirroring of Goal 4. A build without styles
    never touches the style file.
10. **The quality gate has three parts.** Classic shows zero pixel difference; each other preset
    has approved golden pictures; automatic checks pass for every preset on every built-in theme
    (3:1 non-text contrast for borders and focus rings, hit targets, smallest text, focus ring
    present, no overlap). The generated code stays within a measured size budget.

## Non-Goals

*   An icon style or a second icon set (87 of 99 icons have the stroke baked in).
*   Free-length sliders, typed pixel values or per-component style controls.
*   Separate controls for menus, tooltips and dialogs. They follow the shape and elevation roles.
*   A floating side panel, and folding the chat list to icons. Both were dropped in the brief's
    review as the most expensive in geometry.
*   A style per account, for look or layout. One style per device in this release; the theme
    per account already tells accounts apart.
*   A two-line chat list preview. Today a row has one preview line; previews on or off stays a
    per-account list option.
*   A preset that applies a colour theme by itself. A preset may suggest one; the user clicks to
    use it.
*   Changes to the colour theme share line (`ironteams-theme:1:`) or to the theme editor.
*   Moving app bar order or hidden entries into the style. They are content, not look.
*   A hand-drawn preview of the app for the style (as `ThemePreview` is for colours).
*   The Crisp, Dense and Cozy presets. They are data on top of this release and ship later, each
    with its own golden pictures.
*   Theming desktop notification cards (`--toast-host`).
*   Phase 0 PRs 4-11. They belong to the Phase 0 design and run in the main session; this design
    depends on them.

## Open Questions

*   **Calm's exact values and suggested theme.** The draft gives starting values (Technical Plan,
    section 2). They are fixed when the golden pictures are approved, not before.

## Critical User Journeys (CUJs)

### CUJ 1: A user updates and changes nothing (Goals 6, 9)

*   **Given**: A user on the current release, any theme, any Text size, any message style
    (including Compact), any app bar setting, any per-account list options, in English.
*   **When**: They update to the release with styles and never open Look.
*   **Then**: Every screen is pixel-identical. Settings › Appearance shows "Look: Classic". A user
    who had Compact sees "Message style: Dense lines" with the same rows.

### CUJ 2: Try Calm and keep it (Goals 6, 7)

*   **Given**: Default settings.
*   **When**: The user opens Settings › Appearance › Look and clicks the Calm tile.
*   **Then**: The whole window, every open pop-out and the share window change at once: larger
    corners, more space, lines instead of shadows, flat messages, slim header. The Keep/Revert
    bar shows a 15-second countdown. "Keep" saves; the tile shows Calm as active.

### CUJ 3: Try a layout and let it revert (Goals 4, 7, 8)

*   **Given**: Arabic, Classic.
*   **When**: The user opens Customize, picks "App bar: top", and does not answer the bar.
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
*   **Then**: The catalogue test fails and names the role that the Rust table does not know.

## Technical Plan (Architecture)

### Decisions taken by the author

*   **One release** with look and layout, after Phase 0 (2026-12-18). The shell geometry and
    mirroring are designed here.
*   **Seeds, not knobs.** About six stepped seeds plus choices; no free values.
*   **Hybrid seed model.** Seeds transform Classic's role table by default. A preset may set
    `normalize`, which first snaps every role to a clean scale and then applies the seeds.
*   **Whole app.** Every page follows the style; the call screen takes shape and spacing only.
*   **Five layout choices** from the brief's decision; no floating side panel, no folding.
*   **`styles.json`**, a separate file that older builds never touch.
*   **Message style moves into the style**, with three values: Bubbles, Flat, Dense lines (old
    Compact, renamed, unchanged on screen).
*   **Chat list rows** (lines, dense lines, cards) belong to the style. Previews, times and
    combined stay per-account list options. The per-account "compact" list option moves into the
    style as "dense lines", migrated from the active account.
*   **Share line `ironteams-style:1:`**, keyed, separate from the theme line.
*   **No per-account style** in this release.
*   **Names:** "Look" / "الشكل" for the feature, "Classic" / "كلاسيكي" for the default, "Calm" /
    "هادئ". Each label is its own msgid with context, for Arabic gender agreement.
*   **Suggested theme:** a button on the preset tile ("Use Moss too"), never applied by itself.
*   **Geometry split:** Rust computes the shell frame from the choices and the direction; Slint
    computes sizes from the window size.
*   **Top app bar** sits inside the top bar, at its start, icons only; entries that do not fit
    go into a "More apps" button.
*   **Floating message box** in every conversation (main, split, pop-out, channel thread); the
    inline edit box and the call chat keep the bar shape.
*   **Order:** three tracks in parallel (Rust model; shell; remaining sweep), then the layout
    choices, Customize and Calm.

### Facts from the code that shape the plan

*   **Shell tree** (`ui/app.slint`): a `VerticalLayout` holds `AppTopBar` (48 px), the optional
    `JoinBanner` (40 px) and a `HorizontalLayout` of `AppRail` (width `AppsStore.rail-width`,
    68 or 52 px) and the content `area`. Inside `area`, a `HorizontalLayout` holds the
    `Sidebar`, a 5 px divider, the conversation, a second divider and the split `ChatColumn`.
*   **Literal positions:** `TeamsPage`, `LaterPage`, `SettingsPage`, `AppsHost` and `CallWindow`
    sit at `x: rail-width; y: 48px` (`AppsHost` adds 40 px under the join banner). `EngageView`
    uses a literal `x: 68px`. `CallMini` clamps between `rail-width` and the right edge. The call
    side chat sits at `x: width - self.width`. `ProfileMenu` and `MoreMenu` use `y: 46px` and
    right-edge offsets; the `pointer-pressed` hit tests in `app.slint` repeat those numbers. The
    `AppsOverlays` flyouts use `x: rail-width + 4px`. The list menu in `sidebar.slint` uses
    `y: 48px`. Storyline, Shared, Recap and Details panes sit at `y: 60px` inside the
    conversation.
*   **Drags:** the list divider adds the pointer delta (`max(220, min(600, …))`); the split
    divider subtracts it. `src/window_state.rs` saves the sidebar width (default 320, 220-600);
    the split width is not saved.
*   **Direction:** `app.slint`, `AppRail`, `ChatPaneHeader` and `Composer` never read
    `Theme.rtl`. The top bar already swaps Back and Forward by `Theme.rtl` (PR #366).
*   **Composer** is used 6 times: main and channel (`app.slint`), split, call chat, pop-out
    (`chat_window.slint`), channel thread (`channel_posts.slint`) and inline edit
    (`message_row.slint`).
*   **Heights:** `ChatPaneHeader` is 60 px; `ChatColumn`'s header is 60 or 52 px.
*   **Chat list row:** `ChatItem` (`organisms/sidebar.slint`) is 32, 40 or 56 px tall from
    `ListStore.compact` and `show-previews`; the preview is one eliding `Text`.
*   **Look plumbing:** `Look` (`backend/settings/look.rs`) wraps `appearance::ResolvedLook`;
    `apply_look` (`src/ui/settings/push.rs`) sets the `Theme` global of the main window, each
    pop-out and the share window. `Motion` (`ui/tokens/motion.slint`) holds four durations and
    zeroes them under Reduce motion.
*   **Patterns to reuse:** `ThemesFile` load/save and `.bad` rename (`appearance/src/themes.rs`),
    the generic store macro (`appearance/src/store.rs`), `share.rs` name checks and control
    character filter, `ThemeChip` (`src/markdown.rs`), `route_theme_preview` and the editor
    lifecycle (`src/ui/settings/themes.rs`), `--reset-theme` (`main.rs`) and the list of flags a
    plain start allows (`updater/at_start.rs`).
*   **CI:** `ui-compare.yml` compares `ui/**` and `src/ui/**`; the "Generated UI code size" step
    in `ci.yml` holds `BASE_BYTES` 158,905,527 at `38ef4e18` with a 5% budget.
*   **Baseline:** #369, #367, #366 and `fix/ui-page-overflow` touch direction and widths but not
    the shell; they merge into dev before the shell track starts.

### Summary

```text
                      styles.json            themes.json   appearance.json  accessibility
                           │                      │              │               │
                           v                      v              v               v
   ┌────────────────────────────────────────────────────────────────────────────────────┐
   │ appearance::styles                                                                 │
   │  StyleChoice ─► StyleDef { seeds, normalize, choices }  (Classic, Calm, custom)    │
   │  resolve_style(def, theme kind + tokens, accessibility, rtl) ─► ResolvedStyle      │
   │     1 Classic role table  2 normalize?  3 seeds  4 cross-axis edges  5 clamps      │
   │     6 shell frame                                                                  │
   └───────────────────────────────────┬────────────────────────────────────────────────┘
                                       v
       Look { …, style: ResolvedStyle }  ──► apply_look(window)
                                       │
            ┌──────────────────────────┼─────────────────────────────┐
            v                          v                             v
   Theme.sizes (roles)        Shell global (frame)          Settings/List stores
   atoms … pages read         app.slint, overlays,          message style, list rows,
   aliases                    flyouts read edges/offsets    composer shape, header
```

### 1. The style model (`crates/appearance/src/styles.rs`)

**Types.**

*   `Seeds { shape: 0..=4, spacing: 0..=2, edges: Edges, type_ratio: 0..=2, weight: 0..=2,
    motion: 0..=2 }`. Classic is `{2, 1, Mixed, 1, 1, 1}`.
*   `Edges`: `Mixed` (as Classic draws them: lines on some surfaces, shadows on floating ones),
    `Lines`, `Shadows`, `Tonal` (no line, no shadow, surfaces told apart by colour).
*   `Choices { app_bar: Side | Top | Icons, message_box: Bar | Floating, list_width: Narrow |
    Medium | Wide, header: Tall | Slim, list_rows: Lines | Dense | Cards, messages: Bubbles |
    Flat | Dense }`. Classic is `{Side, Bar, Medium, Tall, Lines, Bubbles}`.
*   `StyleDef { id, name, seeds, normalize: bool, choices, suggested_theme: Option<String> }`.
    Ids: `builtin:classic`, `builtin:calm`, `custom:<uuid>`.
*   `StyleChoice`: the id of the active style, plus optional `Seeds`/`Choices` changes on top
    of it (so "Calm (changed)" needs no saved custom style).

**Presets** are a static slice, like `themes::builtins()`. Starting values for Calm, to be
confirmed at the golden review: shape 3, spacing 2, edges `Lines`, type ratio 1, weight 0,
motion 0, `normalize: true`, choices `{Side, Bar, Medium, Slim, Lines, Flat}`, suggested theme
`builtin:moss`.

**The role catalogue.** A Rust table, `ROLES: &[RoleSpec]`, with one entry per field of the
Slint `SizeTokens` struct: `name`, `kind` (radius, text, weight, pad, gap, elev, line, size),
`classic` (today's value), `slot` (its step on the clean scale, for `normalize`) and optional
`cap` (for example the height a radius must not exceed). A UI test builds a window, reads the
default `Theme.sizes` and compares it field by field with `classic`; a role in Slint that the
table lacks, or a value that differs, fails it (CUJ 7). This test, not the screenshots, is what
makes Classic exact for every role.

### 2. The resolver (`resolve_style`)

Inputs: the `StyleDef` with the user's changes, the theme's content and nav `Tokens` and kind,
the accessibility values (font scale, high contrast, reduced motion) and the direction. Output:
`ResolvedStyle { sizes: Sizes, motion: MotionScale, shell: ShellFrame, flags: StyleFlags,
report: Vec<Clamp> }`. It is pure and runs in microseconds.

1.  **Start** from the Classic value of every role.
2.  **Normalize** (only if set): each role takes its slot's value on the clean scale (radius
    steps 2, 4, 6, 8, 12, 16; pad steps 2, 4, 6, 8, 12, 16, 20, 24; text and weight are not
    normalized). The slot of each role is assigned once, in the catalogue.
3.  **Seeds**, each step a fixed table:
    *   shape: radius × {0, 0.5, 1, 1.5, 2}, then capped; pills and circles are shapes, not roles,
        and do not change;
    *   spacing: pad and gap × {0.75, 1, 1.25}, rounded to whole pixels;
    *   type ratio: each text role moves away from `text-body` by × {0.85, 1, 1.15} of its
        difference, so body text keeps its size and headings grow or shrink;
    *   weight: semibold and bold roles map to {500/600, 600/700, 700/800};
    *   motion: durations × {0.6, 1, 1.3} (calmer to livelier);
    *   edges: `Lines` sets the line roles of surfaces to 1 px and their elev roles to 0;
        `Shadows` does the reverse; `Tonal` sets both to 0; `Mixed` keeps Classic. Floating
        surfaces (menus, dialogs, toasts, the floating message box) always keep an elevation.
4.  **Cross-axis edges.** If the edges leave a surface with no line and its colour contrast with
    the background is under 3:1, or the theme is dark and the surface relies on a shadow, the
    resolver gives that surface a 1 px line and reports it.
5.  **Accessibility and clamps.**
    *   High contrast forces `Lines`. Reduce motion zeroes the durations (`Motion` already does).
    *   Text roles stay unscaled (the Slint aliases multiply by the font scale), but the clamp
        uses the smallest font scale: no text role below 11 px.
    *   Hit targets: the height of each control role pair (text × max font scale + 2 × pad) is
        at least 24 px.
    *   Radius never exceeds its cap.
    *   Every clamp is recorded in `report`.
6.  **Shell frame** (section 3).

**Tests** (unit, no Slint): every seed combination with and without `normalize` (5 × 3 × 4 × 3
× 3 × 3 × 2 = 3,240), against each of the 12 built-in themes, light and dark, at the smallest
and largest font scale. Each must pass the clamps without a report for the shipped presets, and
must never produce a value outside the clamp limits for any combination.

### 3. Shell geometry and Arabic mirroring

**Rust: the frame.** `ShellFrame` comes from the choices and the direction only:

*   `bar_edge`: start, end or top (start and end are logical; in Arabic, start is the right);
*   `bar_size`: 68, 52 or 0 px (0 when the bar is in the top bar);
*   `top_band`: the top bar height (48 px, or the slim value), and whether it holds the app
    entries;
*   `content_start` and `content_top`: where the content area begins on each axis;
*   `list_width_default`, `list_width_min`, `list_width_max` from the list width choice;
*   `header_height`: 60 or the slim value;
*   `rtl`.

Unit tests run every choice combination in both directions and check that the content never
starts under the bar, that the list limits leave at least 480 px for the conversation at
1024 px wide, and that the frame of Arabic is the mirror of English.

**Slint: a `Shell` global** (`ui/stores/shell.slint`) holds the frame fields set by
`apply_look`, plus the window size (set where `AppsStore.window-width` is set today). It
exposes ready values: `content-x`, `content-y`, `content-width`, `content-height`,
`overlay-x(width)` helpers as properties for each overlay kind, `bar-x`. These are bindings with
simple arithmetic; the shell is drawn once, so they do not grow the generated code per use.

**What moves to `Shell`:**

*   the root layout of `app.slint`: the rail is placed by `Shell.bar-x` instead of being the first
    child of a `HorizontalLayout`; in Arabic the list, divider and conversation are laid out in
    reverse order (two `HorizontalLayout` orders chosen by `if Shell.rtl`, both in `app.slint`,
    which is drawn once);
*   every overlay listed under "Facts" (Teams, Later, Engage, Settings, apps host, call window,
    call side chat, `CallMini` clamp, search catcher and dropdown, profile and More menus,
    `AppsOverlays` flyouts, list menu, toasts and incoming call), including the `Engage` 68 px;
*   the hit tests in `pointer-pressed` read the same `Shell` values as the popups they guard;
*   the divider drags multiply the delta by `Shell.dir` (+1 or -1), so dragging toward the
    conversation always widens the list;
*   the 60 px pane offsets read `Shell.header-height`.

`AppsStore.rail-width` stays and reads `Shell.bar-size` (one import direction: `apps_store`
imports `shell`). The UI tests that read `rail-width` keep working.

**Arabic Classic changes once.** The mirroring is a visible change in Arabic. It ships in its
own PRs with the `visual-change` label and approved Arabic pictures. English stays at zero
difference in the same PRs.

### 4. The layout choices

Each choice is a value on an existing organism, never a second copy of it, and never an `if`
on the root of a component drawn many times.

*   **App bar.** `Side` and `Icons` are today's rail (Icons is today's `rail-collapsed`; the
    "Show app names" setting becomes this choice). `Top`: `AppRail` gets an `orientation`
    property; the top bar reserves `Shell.top-apps-width` at its start for it. The resolver
    cannot know the window width, so Slint computes how many entries fit and puts the rest
    into a "More apps" button that opens the existing "View more apps" panel. Settings stays
    at the end of the top bar in every value (Goal 8).
*   **Message box.** `Composer` gets `floating: bool`. Floating draws the box on a child with a
    margin, the floating radius role and an elevation; the root keeps its size and bindings, so
    Slint does not copy it more. The message list gets bottom padding equal to the box height,
    so the last message is not hidden. Applied to the main, split, pop-out and channel thread
    instances; inline edit and call chat pass `false`.
*   **List width.** Sets the default and limits used by the divider drag and
    `window_state.rs`. A saved width outside the new limits is clamped, not discarded.
*   **Header.** `ChatPaneHeader` and `ChatColumn`'s header read `Shell.header-height`; slim
    moves the secondary line (status, member count) into the tooltip and keeps every button.
*   **Chat list rows.** `ListStore` gets `rows: lines | dense | cards` in place of `compact`.
    Cards draw each row on a child with a radius, a margin and the surface colour; heights come
    from size roles. Previews and times keep their per-account switches.
*   **Message style.** The existing `SettingsStore.message-style` string keeps its values for
    `bubbles` and `flat`; `compact` is shown as "Dense lines". The pop-out gets the value too
    (today it falls back to Bubbles; `src/ui/popout.rs` copies only spelling and dictation).

### 5. Storage, migration and downgrade (`styles.json`)

*   Fields: `choice: Option<StyleChoice>` and `custom: Vec<StyleDef>`. `None` means "derive from
    today's settings", the way `choice_from_legacy` works for themes.
*   Loader: one generic lenient loader shared with `ThemesFile` (moved out of `themes.rs`, not
    copied): a bad field resets only itself, a bad custom entry is skipped and noted, a file
    that does not parse is renamed `styles.json.bad`.
*   **Derive from legacy** (first start, and whenever `choice` is `None`): Classic, with
    `messages` from `appearance.json` `message_style` (Compact to Dense), `app_bar` from
    `rail.json` (collapsed to Icons, auto collapse kept), `list_rows` from the active account's
    `compact` list option. Nothing changes on screen.
*   **Writing back for downgrade:** every save also writes `message_style` to `appearance.json`,
    the rail collapsed flag to `rail.json` and the list `compact` option to the active account,
    so an older build shows the same.
*   `density` stays in `appearance.json`, read and ignored, as today.

### 6. Customize, preview and recovery

*   **Appearance › Look** (above Theme): preset tiles (a drawing of the shape, not a copy of the
    app), "Customize", "Back to default", and under the active tile "Use <theme> too" when the
    preset suggests a theme that is not active.
*   **Customize** is a side sheet over the right edge of the window (the left in Arabic), so the
    window stays visible. Groups: Shape (corners, edges), Space (spacing, list width, header),
    Layout (app bar, message box, chat list rows), Text (type ratio, weight, message style),
    and, under "More", motion and "Clean up sizes" (`normalize`). Each control is a picker of
    named steps with a one-line description; none is greyed out.
*   **Trial and Keep/Revert.** A change applies at once through `apply_look` as a trial. The bar
    counts 15 seconds; "Keep" saves, "Revert", the timeout, Cancel, closing Customize without
    Keep, or closing the window restore the saved style. Several changes in a row extend one
    trial.
*   **Changed presets.** A change on top of a preset shows "<Preset> (changed)" with "Go back to
    <Preset>" and "Save as my own". Picking another preset while changes are unsaved asks once.
*   **Recovery.** "Reset look" in the command palette, `--reset-look` at start (added to the
    flags a plain start allows in `updater/at_start.rs`), and `IRONTEAMS_RESET_LOOK=1`. Each sets
    `choice` to Classic and keeps custom styles.
*   **Share.** `ironteams-style:1:<name>:<seeds>:<choices>[:<theme id>]`, for example
    `ironteams-style:1:My calm:s3p2eLt1w0m0n1:ab=top;mb=float;lw=m;hd=slim;lr=lines;ms=flat:builtin:moss`.
    Cap 300 characters. Unknown keys are ignored and listed in the preview; a bad value falls
    back per key. The theme is a built-in id only. The same Import box and the same chat chip
    take both `ironteams-theme:` and `ironteams-style:` lines.

### 7. Sweep of the remaining pages and new roles

*   After Phase 0 PR 11, the remaining pages and organisms are swept with the Phase 0 rules (one
    area per PR, zero difference, the area added to `token-clean.txt`). The call screen gets
    radius, pad and gap roles only; its text and weights stay literals and stay on the ratchet.
*   The new kinds `line` (border widths of surfaces) and `size` (the heights and widths the
    choices change: header, rows, bar, floating box margin) are added to rule 5 of
    `scripts/check-ui-layers.sh` for the files this release touches, with the same counting
    grammar.
*   The generated code budget is measured again after the first page sweep and after the shell
    PR, and `BASE_BYTES` moves only with a reason in the PR body.

### 8. Quality gate

*   **Classic:** zero difference in English on `style_shots`, `theme_shots` and
    `settings_shots` in every PR except the Arabic mirroring PRs, plus the catalogue test.
*   **Calm:** `style_shots` gains a preset parameter; Calm's 12 screens × ar/en × light/dark = 48
    pictures are committed once as goldens and approved by a person.
*   **Layout choices:** each choice adds scenes to `style_shots` (top app bar, floating box,
    slim header, cards, dense lines) in both directions.
*   **Automatic checks** (unit tests on the resolver, plus a UI test per preset): non-text
    contrast of 3:1 for lines and focus rings against their backgrounds on all 12 themes, hit
    targets at least 24 px, no text under 11 px, a focus ring present, no overlap between the
    bar, the top bar, the content and open overlays.
*   **Logs:** once per run, a missing style id, a refused share line with its error code, an
    unreadable `styles.json` entry; a debug line in `apply_look` with the style and theme ids;
    the active style id in the problem report.

### 9. Order of work

```text
 Phase 0 PRs 4-11 (main session) ─────────────────────────────┐
                                                              v
 Track A: model, resolver, styles.json, share (Rust only) ─┐  Track C: sweep remaining pages
 Track B: Shell global + mirroring (app.slint, overlays) ──┤  + line/size roles
                                                           v  v
                           Layout choices (one per PR) ──► Customize + Keep/Revert ──► Calm
```

Track A touches no Slint file. Track B touches `app.slint`, `apps_rail.slint`, `topbar.slint`,
`sidebar.slint` (list menu), `settings.slint` (profile menu) and the drag handlers; Phase 0
touches `app.slint` only to delete the `Space` export, so A and B can start now. Track C waits
for Phase 0 PR 11. The layout choices wait for B; Customize waits for A and the first choice.

## Alternatives Considered

### Alternative A: Look first, layout in a later release (the brief's phasing)

*   **Pros**: A smaller first release that does not wait for the shell work. Each release gets a
    shorter review.
*   **Cons**: The user said he "can't find anything to change the UI with", and corners and
    spacing alone may not answer that. The style model, `styles.json` and the share line would be
    designed twice.
*   **Reason for Rejection**: Rejected by author: one release with look and layout, so the model
    is designed once and the first release gives a visible change.

### Alternative B: Shell geometry and Arabic mirroring in a separate design

*   **Pros**: Each document is shorter.
*   **Cons**: Layout is in this release, so the shell is on its critical path. Two designs and two
    reviews, with an interface between them (the frame fields) that could drift.
*   **Reason for Rejection**: Rejected by author: the shell is a section of this design.

### Alternative C: 15-25 separate knobs

*   **Pros**: Finer control for users who want one value changed.
*   **Cons**: Combinations cannot be tested; the share line grows past any short cap; the panel
    gets crowded; free values break the project rule of picking over typing.
*   **Reason for Rejection**: Rejected by author: about six stepped seeds plus choices, all
    combinations covered by unit tests.

### Alternative D: Seeds only transform Classic

*   **Pros**: Classic exact by construction; one seed changes one dimension; one code path.
*   **Cons**: Every preset inherits Classic's 23 radius values and other near-duplicates, so a
    preset cannot look cleaner than Classic in its proportions.
*   **Reason for Rejection**: Rejected by author in favour of the hybrid: transform by default,
    plus `normalize` for presets that should snap to a clean scale.

### Alternative E: Seeds produce a fixed scale, Classic a separate literal table

*   **Pros**: Consistent, clean presets.
*   **Cons**: Changing one seed on Classic switches every value to the scale at once, including
    ones the user did not touch, so "Classic with rounder corners" looks different everywhere.
*   **Reason for Rejection**: Rejected by author: the hybrid keeps Classic plus one change close to
    Classic, and still allows a clean preset.

### Alternative F: Style changes the main screens only

*   **Pros**: About 7-10 fewer sweep PRs; less generated code.
*   **Cons**: Corners would change the chat and not Calendar or Activity: a half-dead control
    against the project rule.
*   **Reason for Rejection**: Rejected by author: the whole app follows; the call screen takes
    shape and spacing only.

### Alternative G: Store the style in `appearance.json` or `themes.json`

*   **Pros**: No new file.
*   **Cons**: Both drop fields they do not know on save (`AppearancePrefs`, `ThemesFile`), so an
    older build would delete the style the first time it saves.
*   **Reason for Rejection**: Rejected by author: a separate `styles.json` that older builds never
    touch.

### Alternative H: Carry the style in the theme share line (`ironteams-theme:2:`)

*   **Pros**: One line shares colours and shape.
*   **Cons**: Older builds refuse any version other than 1; the 200-character cap is too small;
    it ties two separate axes together.
*   **Reason for Rejection**: Rejected by author: a separate `ironteams-style:1:` line with keyed
    values, the theme only as a built-in id.

### Alternative I: No sharing in this release

*   **Pros**: Smaller scope.
*   **Cons**: Drops a goal of the brief; the chip and Import already exist for themes and are
    cheap to extend.
*   **Reason for Rejection**: Rejected by author.

### Alternative J: A hand-drawn preview (as `ThemePreview` is for colours)

*   **Pros**: The user can see a style without changing the window.
*   **Cons**: Every layout choice would be drawn twice and drift (`theme_editor.slint` already
    warns about this); a Slint global holds one value per window, so the preview cannot show a
    different style from the window around it.
*   **Reason for Rejection**: Rejected by author: the preview is the real window with Keep/Revert.

### Alternative K: Layout choices as `if` branches or second copies of organisms

*   **Pros**: Each variant is simple to write.
*   **Cons**: Slint copies a component into each use, so a second `Composer` doubles the largest
    organism; an `if` rebuilds its subtree, losing the draft text, focus and scroll on every
    switch; UI tests find elements by id and would see duplicates.
*   **Reason for Rejection**: Rejected by author: one organism with geometry properties drawn on
    a child.

### Alternative L: Message style Bubbles and Flat only, old Compact as Flat plus tight spacing

*   **Pros**: One fewer value; no "Compact" name.
*   **Cons**: Spacing is app-wide, so users who had Compact would see the whole app tighten after
    the update. A hidden "message spacing" override avoids that but is a third value under
    another name.
*   **Reason for Rejection**: Rejected by author: three values, Compact renamed "Dense lines", no
    change on screen.

### Alternative M: The style owns chat list previews too, or adds a two-line preview

*   **Pros**: All list options in one place.
*   **Cons**: Previews are per account today; moving them to the device loses other accounts'
    settings. A two-line preview is new work in the busiest list component.
*   **Reason for Rejection**: Rejected by author: the style owns the row shape; previews and times
    stay per-account list options.

### Alternative N: A style per account

*   **Pros**: Tells accounts apart by shape as well as colour.
*   **Cons**: Switching accounts would change corners and spacing; layout per account would move
    controls. The theme per account already tells accounts apart.
*   **Reason for Rejection**: Rejected by author for this release; `styles.json` can add an
    account map later without a format change.

### Alternative O: Shell geometry all in Rust, or all in a Slint global

*   **Pros**: All in Rust: every rectangle covered by unit tests. All in Slint: no round trip.
*   **Cons**: All in Rust: a frame of lag on every resize and drag, and drag handlers that call
    Rust. All in Slint: overlap checks only in UI tests, about 14 minutes of CI each.
*   **Reason for Rejection**: Rejected by author: Rust computes the frame from choices and
    direction; Slint computes sizes from the window.

### Alternative P: Top app bar as its own row under the top bar

*   **Pros**: Room for every entry with its name.
*   **Cons**: Takes 44 px from every page; every overlay needs a new top offset.
*   **Reason for Rejection**: Rejected by author: icons at the start of the top bar, extras under
    "More apps".

### Alternative Q: Floating message box in the main window only

*   **Pros**: Fewer instances to change and test.
*   **Cons**: The pop-out and the channel thread would look different from the main window under
    the same style.
*   **Reason for Rejection**: Rejected by author: every conversation's message box floats; inline
    edit and call chat keep the bar.

### Alternative R: Strictly serial order of work

*   **Pros**: Fewer merge conflicts.
*   **Cons**: The Rust model and the shell could start now but would wait for the whole Phase 0
    sweep; the release takes much longer.
*   **Reason for Rejection**: Rejected by author: three parallel tracks, then the choices,
    Customize and Calm.

### Alternative S: A suggested theme applied by the preset, or no suggestion

*   **Pros**: Automatic: one click for the full look. None: fully separate axes.
*   **Cons**: Automatic changes the user's colours without asking. None: Calm may look worse with
    the default theme without a hint.
*   **Reason for Rejection**: Rejected by author: a "Use <theme> too" button on the tile.

### Alternative T: Redesign the default look once, with no preset engine

*   **Pros**: Cheaper; the audit's fixes cover much of the gap to "better than Teams".
*   **Cons**: Gives the user no choice, which is the stated goal; changes the look for everyone.
*   **Reason for Rejection**: Rejected by author: the audit fixes ship in the UI waves for every
    preset, and this release adds the choice on top.

### Alternative U: Golden pictures for every preset on all `audit_shots` scenes

*   **Pros**: The widest coverage.
*   **Cons**: About 410 scenes per preset and direction and mode, on a 14-minute GUI build.
*   **Reason for Rejection**: Rejected by author: the full set guards Classic only; Calm gets 48
    approved pictures, plus the resolver's unit tests.

--------------------------------------------------------------------------------

## Non-Functional Requirements

*   **Build size and time.** Every role read is a property binding. The "Generated UI code size"
    step in `ci.yml` (`BASE_BYTES` 158,905,527 at `38ef4e18`, budget 5%) stays the gate. It is
    measured again after the first page sweep (C1), after the shell (B1) and after the floating
    message box (L2); `BASE_BYTES` moves only with a reason in the PR body.
*   **Run time.** The resolver is pure and runs once per look change (microseconds). A trial
    re-applies the look to every window; no per-frame work is added. The shell's bindings are
    evaluated once per window, not per row.
*   **Security and privacy.** An imported style line is untrusted text: length cap, name checks
    and the control-character filter of `share.rs`; unknown keys are ignored; nothing is applied
    without a trial and nothing is saved without "Keep". A style line never carries a custom
    theme, a path or a URL.
*   **Rollout and rollback.** Every PR before U1 shows no new control. Track A, B1 and Track C are
    zero difference in English; B2 is the only planned Arabic change. A downgrade leaves
    `styles.json` untouched and finds its own values in `appearance.json`, `rail.json` and the
    list options (write-back, Technical Plan section 5).
*   **Observability.** Technical Plan section 8, "Logs".

--------------------------------------------------------------------------------

## Detailed Implementation Plan

### Conventions

*   Each `### PR` heading is one PR into `dev`. Nothing is built or tested on the developer
    machine; CI on `feat/**` and `fix/**` branches is the build.
*   Line numbers are at `bd75a1d3` and are re-checked at the start of each PR.
*   **Every PR that adds a size role** adds its row to the Rust catalogue
    (`crates/appearance/src/roles.rs`) in the same PR; the catalogue test fails otherwise. This
    applies to the Phase 0 PRs that land after A2 as well; the main session is told when A2
    merges.
*   **Prerequisites:** Phase 0 PR 3 (merged). Track C waits for Phase 0 PR 11. B1 waits for A2
    (it uses the `ShellFrame` type). The baseline PRs #366, #367, #369 and
    `fix/ui-page-overflow` are in dev before B1 starts.
*   Each PR body lists new roles (name, value, kind, readers) and any `px-ok` line.

### Track A: model, resolver, storage, share (Rust only, no Slint change)

#### PR A1: one lenient loader for preference files

##### `crates/appearance/src/store.rs` (Modify)
*   **Proposed Changes**: Add `load_lenient<T>(path, fields) -> (T, LoadNote)`: reads JSON, resets
    a bad field to its default, skips a bad list entry and notes it, renames an unparsable file to
    `<name>.bad`. Moved out of `ThemesFile::load_from`; behaviour unchanged.

##### `crates/appearance/src/themes.rs` (Modify)
*   **Proposed Changes**: `ThemesFile::load_from` calls `load_lenient`. Its existing tests must
    pass unchanged; that is the proof of no change.

#### PR A2: style model, role catalogue and resolver

##### `crates/appearance/src/styles.rs` (Create)
*   **Proposed Changes**: `Seeds`, `Edges`, `Choices` (with `AppBar`, `MessageBox`, `ListWidth`,
    `Header`, `ListRows`, `Messages`), `StyleDef`, `StyleChoice`, `builtins()` (Classic and
    Calm with the starting values of Technical Plan section 1), `find(file, id)`, slug
    conversions for every enum (used by the share line and the UI commands).

##### `crates/appearance/src/roles.rs` (Create)
*   **Proposed Changes**: `RoleKind` (radius, text, weight, pad, gap, elev, line, size),
    `RoleSpec { name, kind, classic, slot, cap, surface: Option<Surface> }` and the `ROLES` table
    with one row per field of the Slint `SizeTokens` at the time of the PR. `Surface` marks
    which roles belong to a surface (card, bubble, menu, dialog, toast, message box) for the
    edges seed; `floating` surfaces keep an elevation.

##### `crates/appearance/src/style_resolve.rs` (Create)
*   **Proposed Changes**: `resolve_style(def, choice, theme: &RegionSet, kind, access:
    &Accessibility, rtl) -> ResolvedStyle { sizes: Sizes, motion: MotionScale, shell:
    ShellFrame, flags: StyleFlags, report: Vec<Clamp> }`. `Sizes` is a map from role name to
    value (ordered as `ROLES`). Steps 1-6 of Technical Plan section 2; the step tables are
    constants with a comment each. `ShellFrame` as in section 3. `StyleFlags { composer_floating,
    header_slim, list_rows, messages }`.

##### `crates/appearance/src/lib.rs` (Modify)
*   **Proposed Changes**: Export the three modules. Fix the stale comment that says the theme
    engine is "not wired into the UI yet".

##### Tests in `crates/appearance` (inline `#[cfg(test)]` in the three files)
*   **Proposed Changes**: Classic resolves to `classic` for every role with an empty report; every
    seed combination with and without `normalize` stays within the clamp limits on all 12
    built-in themes at font scale min and max; Calm resolves with an empty report on all 12
    themes; edges `Tonal` on a dark theme falls back to a line and reports it; high contrast
    forces lines; `ShellFrame` of Arabic mirrors English for every choice; the list limits leave
    480 px for the conversation at 1024 px.

#### PR A3: `styles.json`, migration and write-back

##### `crates/appearance/src/styles_file.rs` (Create)
*   **Proposed Changes**: `StylesFile { choice: Option<StyleChoice>, custom: Vec<StyleDef> }` with
    `load_from` (via `load_lenient`), `save_to`, `add`, `rename`, `delete`, `reset` (choice to
    Classic, custom kept), `unique_name`. `from_legacy(message_style, rail_collapsed,
    list_compact) -> StyleChoice` (Technical Plan section 5).

##### `crates/ironteams/src/backend/settings/look.rs` (Modify)
*   **Proposed Changes**: Load `StylesFile` beside `ThemesFile`; when `choice` is `None`, derive
    it from `appearance.json`, `rail.json` and the active account's list options. On every
    style save, write back `message_style`, the rail collapsed flag and the list `compact`
    option.

##### `crates/ironteams/src/backend/lists.rs` (Modify)
*   **Proposed Changes**: Expose the active account's `compact` option to the legacy derivation
    and accept the write-back. The `compact` option stays in the stored JSON for downgrade.

##### `crates/ironteams/src/backend/settings/tests.rs` (Modify)
*   **Proposed Changes**: Old `appearance.json` with Compact and an old `rail.json` collapsed give
    Classic with Dense messages and Icons; a downgrade build's files load unchanged after a save;
    a corrupt `styles.json` becomes `.bad` and Classic applies.

#### PR A4: the style share line

##### `crates/appearance/src/share.rs` (Modify)
*   **Proposed Changes**: `STYLE_PREFIX = "ironteams-style:"`, cap 300 characters and 1,200
    bytes. `export_style(name, seeds, normalize, choices, theme: Option<&str>)` and
    `parse_style(line) -> Result<ParsedStyle, ShareError>` where `ParsedStyle` lists ignored keys
    and per-key fallbacks. Reuse `check_name`, `clean_name` and the control-character filter. The
    theme field accepts only `builtin:` ids. Tests: round trip, cap, unknown keys, bad values,
    a `custom:` theme refused, version other than 1 refused.

#### PR A5: the style reaches every window (no visible change)

##### `crates/appearance/src/resolve.rs` (Modify)
*   **Proposed Changes**: `ResolvedLook` gains `style: ResolvedStyle`; `resolve_look` calls
    `resolve_style` after the colours, with the content and nav sets.

##### `crates/ironteams/src/backend/settings/look.rs` (Modify)
*   **Proposed Changes**: `Look` carries the resolved style; equality includes it, so a style
    change re-applies the look.

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: `apply_look` sets `Theme.sizes` from `Sizes` (a conversion function
    beside `ui_tokens`, one assignment per role). Logs the style id and theme id at debug level,
    and each clamp and fallback once per run.

##### `crates/ironteams/src/ui_tests/style_roles.rs` (Create)
*   **Proposed Changes**: The catalogue test: build a window, read the default `Theme.sizes`,
    compare every field with `ROLES[..].classic`; a field missing from the table or a different
    value fails with the role's name. A second test applies Classic through `apply_look` and
    checks the window's `sizes` did not change.

##### `crates/ironteams/src/ui_tests.rs` (Modify)
*   **Proposed Changes**: Register `style_roles` (and later `shell`, `look`, `look_a11y`).

##### `crates/diag/src/bundle.rs` (Modify)
*   **Proposed Changes**: The problem report includes the active style id, whether it is changed,
    and the number of clamps.

### Track B: shell geometry and Arabic mirroring

#### PR B1: the `Shell` global (no visible change in English or Arabic)

##### `crates/ironteams/ui/stores/shell.slint` (Create)
*   **Proposed Changes**: `export global Shell`: `in` frame fields (`bar-edge`, `bar-size`,
    `top-band`, `top-apps`, `header-height`, `list-min`, `list-max`, `rtl`, `window-width`,
    `window-height`) and `out` values (`content-x`, `content-y`, `content-width`,
    `overlay-x`, `overlay-y`, `overlay-width`, `dir`). `rtl` stays `false` in B1, so nothing
    mirrors yet.

##### `crates/ironteams/ui/stores/apps_store.slint` (Modify)
*   **Proposed Changes**: `rail-width` reads `Shell.bar-size`; `apps_store` imports `shell` (one
    direction only). `icons-only` and auto collapse stay here.

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: Every overlay listed in Technical Plan section 3 reads `Shell` instead
    of `rail-width`, `48px`, `68px`, `60px` or right-edge literals; the `pointer-pressed` hit
    tests read the same values; `window-width` and `window-height` are set on `Shell`. Engage
    uses the bar size (the 16 px fix for icons only; `visual-change` for that one picture).

##### `crates/ironteams/ui/organisms/apps_rail.slint` (Modify)
*   **Proposed Changes**: The three `AppsOverlays` flyouts read `Shell.overlay-x` plus their
    offset.

##### `crates/ironteams/ui/organisms/topbar.slint` and `crates/ironteams/ui/pages/settings.slint` (Modify)
*   **Proposed Changes**: The More menu and the profile menu read their top from `Shell.top-band`
    and their edge offset from the same named values the hit tests use.

##### `crates/ironteams/ui/organisms/sidebar.slint` (Modify)
*   **Proposed Changes**: The list menu `PopupWindow` reads its offsets from `Shell`.

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: `apply_look` sets the `Shell` frame from `ResolvedStyle.shell` (with
    `rtl` forced to `false` until B2).

##### `crates/ironteams/src/ui_tests/shell.rs` (Create)
*   **Proposed Changes**: For each overlay, open it and check its rectangle starts at the content
    edge and under the top band, at 800 and 1280 px wide, rail wide and icons only. Replaces the
    numbers the hit tests used to repeat.

##### `crates/ironteams/src/ui_tests/app_bar.rs` and `appstore.rs` (Modify)
*   **Proposed Changes**: Read the bar size through `Shell` where they read `rail-width`; the
    expected values stay 68 and 52.

#### PR B2: Arabic mirroring of the shell (`visual-change`, Arabic only)

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: The root `HorizontalLayout` and the content `HorizontalLayout` are
    drawn in reverse order when `Shell.rtl` (two orders selected by `if`, in this file only,
    drawn once). The list divider and the split divider multiply the pointer delta by
    `Shell.dir`. The side call chat, `CallMini` clamp, toasts and incoming call card sit at the
    logical end. The details, storyline, shared and recap panes sit at the logical end.

##### `crates/ironteams/ui/organisms/apps_rail.slint`, `topbar.slint`, `sidebar.slint`, `pages/settings.slint` (Modify)
*   **Proposed Changes**: Flyouts, the More menu, the profile menu and the list menu open on the
    logical side.

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: Pass the real direction to `Shell.rtl`.

##### `crates/ironteams/src/ui_tests/shell.rs` (Modify)
*   **Proposed Changes**: Compare every shell rectangle in Arabic with the mirror of English
    (`x' = width - x - w`), for the rail, the list, the conversation, the dividers and every
    overlay; drag each divider toward the conversation in both directions and check the list
    widens.

##### `crates/ironteams/src/ui_tests/style_shots.rs` (Modify)
*   **Proposed Changes**: No scene change; the Arabic pictures change once and are approved with
    the label.

### Track C: the rest of the app (after Phase 0 PR 11)

Each PR follows the Phase 0 sweep rules: every counted literal of its files becomes a role with
today's value, the files join `token-clean.txt`, zero difference, roles listed in the body and
in `roles.rs`. Counts are this design's count at `bd75a1d3` (Phase 0's grammar, approximate).

| PR | Area | Files (literals) |
| --- | --- | --- |
| C1 | Calendar | `pages/calendar`, `pages/no_calendar`, `organisms/calendar_dialogs`, `calendar_event`, `calendar_form`, `meeting_card`, `meeting_options`, `jump_date`, `remind` (342) |
| C2 | Teams and chat side panes | `pages/teams_page`, `pages/storyline`, `organisms/channel_tabs`, `participants`, `new_chat`, `details_pane`, `chat_note`, `reader`, `shared_view`, `media` (340) |
| C3 | Apps pages | `pages/apps_flows`, `apps_host`, `apps_notes`, `apps_recaps`, `apps_store_view`, `apps_tasks` (330) |
| C4 | Files | `pages/onedrive`, `organisms/drive_file_picker`, `drive_items`, `drive_nav`, `drive_share_dialog`, `file_viewer` (185) |
| C5 | Activity, Find, Later, Engage, palette | `pages/activity`, `find`, `later`, `engage`, `palette`, `organisms/shortcuts`, `waiting`, `notice_banner` (243); `waiting.slint`'s 28 `px-ok` lines become roles |
| C6 | Sign-in and AI access | `pages/login`, `organisms/sign_in_brand`, `ai_access`, and the one literal in `app.slint` (141) |
| C7 | Call screen, shape and spacing only | `pages/call_window`, `pages/calls_page`, `organisms/call_*` (14 files), `desktop_call_window`, `ongoing_call_strip`, `share_window`, `video_clip`, `video_effects`, `video_preview` (radius, pad and gap of 479 counted; text, weight and elev stay literals). Not added to `token-clean.txt`; the ratchet keeps the rest. |

#### PR C8: `line` and `size` kinds

##### `scripts/check-ui-layers.sh` (Modify)
*   **Proposed Changes**: Rule 5 counts two more kinds in token-clean files only: `line`
    (`border-width`) and `size` (`height`, `width`, `min-height`, `min-width` of the elements the
    choices change: header, chat list rows, rail, floating message box). Other files are not
    counted for these kinds, so the ratchet does not grow by about 1,500 entries.

##### `scripts/test-check-ui-layers.sh` and `scripts/fixtures/ui-literals/` (Modify)
*   **Proposed Changes**: Fixtures for the two kinds in and out of token-clean files.

##### `crates/ironteams/ui/tokens/types.slint`, `tokens/theme.slint`, `crates/appearance/src/roles.rs` (Modify)
*   **Proposed Changes**: The line roles of every surface and the size roles of the choice
    elements, with today's values; the files that read them.

##### `crates/ironteams/ui/README.md` (Modify)
*   **Proposed Changes**: Rule 5's new kinds; the `Shell` rules (who may read it: shell files and
    overlays only); the rule that a layout choice is a property on one organism drawn on a child.

### Layout choices (after B2 and C8)

#### PR L1: app bar (side, top, icons)

##### `crates/ironteams/ui/organisms/app_rail.slint` (Modify)
*   **Proposed Changes**: `orientation` property; in `top` the entries lie in a row with icons
    only. Entries that do not fit `Shell.top-apps` go into a "More apps" button.

##### `crates/ironteams/ui/organisms/app_top_bar.slint` (Modify)
*   **Proposed Changes**: A start slot of `Shell.top-apps` width holds the rail in `top`; the
    search box keeps the middle; Settings and the profile stay at the end.

##### `crates/ironteams/ui/organisms/apps_rail.slint` (Modify)
*   **Proposed Changes**: "More apps" opens the existing "View more apps" panel under the top bar
    in `top`.

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: The side rail is drawn only when `Shell.bar-edge` is not top.

##### `crates/ironteams/ui/pages/settings_pages.slint` (Modify)
*   **Proposed Changes**: The "Show app names" switch goes (it is the Look app bar choice now);
    app bar order and hidden entries stay.

##### `crates/ironteams/src/ui/appstore.rs` (Modify)
*   **Proposed Changes**: The collapsed flag comes from the style; `rail.json` gets the
    write-back.

##### `crates/ironteams/src/ui_tests/app_bar.rs` and `style_shots.rs` (Modify)
*   **Proposed Changes**: Tests for top and icons in both directions (Settings reachable, no
    overlap at 800 px); new scene `appbar-top`, drawn in English and Arabic.

#### PR L2: floating message box

##### `crates/ironteams/ui/tokens/types.slint` and `tokens/theme.slint` (Modify)
*   **Proposed Changes**: `struct LayoutFlags { composer-floating: bool, header-slim: bool }` and
    `in-out property <LayoutFlags> layout` on `Theme`, so pop-outs get it through `apply_look`.

##### `crates/ironteams/ui/organisms/composer.slint` (Modify)
*   **Proposed Changes**: `in property <bool> floating`; the box is drawn on a child with margin,
    radius and elevation roles; the root stays plain.

##### `crates/ironteams/ui/organisms/message_pane.slint` (Modify)
*   **Proposed Changes**: Bottom padding equals the floating box height, so the last message
    stays visible.

##### `crates/ironteams/ui/app.slint`, `organisms/chat_window.slint`, `organisms/channel_posts.slint` (Modify)
*   **Proposed Changes**: The main, split, pop-out and thread composers pass
    `Theme.layout.composer-floating`; the call chat and `message_row.slint`'s inline edit pass
    nothing (false).

##### `crates/ironteams/src/ui/settings/push.rs` (Modify)
*   **Proposed Changes**: Set `Theme.layout` from `StyleFlags`.

##### `crates/ironteams/src/ui_tests/composer.rs` (Create) and `style_shots.rs` (Modify)
*   **Proposed Changes**: The draft text and focus survive a switch between bar and floating;
    the last message is not covered; scene `composer-floating` in both directions.

#### PR L3: list width and header

##### `crates/ironteams/src/window_state.rs` (Modify)
*   **Proposed Changes**: The default and limits of the sidebar width come from the style's list
    width; a saved width outside them is clamped, not discarded. Tests for each value.

##### `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: The divider clamp reads `Shell.list-min` and `Shell.list-max`.

##### `crates/ironteams/ui/organisms/chat_pane_header.slint` and `chat_column.slint` (Modify)
*   **Proposed Changes**: Height from `Shell.header-height`; in slim, the second line (status,
    member count) moves into the title's tooltip; every button stays.

##### `crates/ironteams/src/ui_tests/chat_header.rs` (Modify) and `style_shots.rs` (Modify)
*   **Proposed Changes**: Every header button is reachable and at least 24 px in slim; scene
    `header-slim`.

#### PR L4: chat list rows (lines, dense lines, cards)

##### `crates/ironteams/ui/organisms/lists.slint` (Modify)
*   **Proposed Changes**: `ListStore.rows` (`lines`, `dense`, `cards`) replaces `compact`.

##### `crates/ironteams/ui/organisms/sidebar.slint` (Modify)
*   **Proposed Changes**: `ChatItem` height and avatar from size roles per row kind; cards draw
    the row on a child with radius, margin and surface; the `…` menu loses its "Compact" item.

##### `crates/ironteams/ui/pages/settings_pages.slint` (Modify)
*   **Proposed Changes**: The chat list options lose "Compact"; previews and times stay.

##### `crates/ironteams/src/ui/lists.rs` (Modify)
*   **Proposed Changes**: `list_options` sets `rows` from the style and previews and times from
    the account.

##### `crates/ironteams/src/backend/lists.rs` (Modify)
*   **Proposed Changes**: The `compact` command is no longer sent by the UI; the stored option is
    kept and written back for downgrade (A3).

##### `crates/ironteams/src/ui_tests/lists.rs` and `list_parity.rs` (Modify), `style_shots.rs` (Modify)
*   **Proposed Changes**: Row heights per kind; hover buttons placed inside cards; scenes
    `list-dense` and `list-cards`.

#### PR L5: message style "Dense lines" and the pop-out

##### `crates/ironteams/ui/pages/settings_pages.slint` (Modify)
*   **Proposed Changes**: Message style moves into the Look section (U1 places it); until then
    its third option reads "Dense lines".

##### `crates/ironteams/src/ui/popout.rs` (Modify)
*   **Proposed Changes**: The pop-out copies message style and the show-avatars, times and
    reactions switches from `SettingsStore`, not only spelling and dictation.

##### `crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: "Dense lines" / "سطور متقاربة" with its own context.

##### `crates/ironteams/src/ui_tests/popout.rs` (Create)
*   **Proposed Changes**: A pop-out opened with Flat draws flat rows.

### The Look page, Customize and sharing

#### PR U1: Appearance › Look, Customize, Keep/Revert, recovery

##### `crates/ironteams/ui/pages/settings_pages.slint` (Modify)
*   **Proposed Changes**: A "Look" section above Theme: preset tiles, the status line ("Calm
    (changed)", "Go back to Calm", "Save as my own"), "Use <theme> too", "Customize", "Back to
    default", "Copy look", "Import". Message style moves here.

##### `crates/ironteams/ui/organisms/look_sheet.slint` (Create)
*   **Proposed Changes**: The Customize side sheet at the logical end of the window: groups
    Shape, Space, Layout, Text, More; each control a segmented picker of named steps with a
    one-line description in its tooltip; nothing greyed out. Reads only roles and `Shell`.

##### `crates/ironteams/ui/organisms/look_trial_bar.slint` (Create) and `crates/ironteams/ui/app.slint` (Modify)
*   **Proposed Changes**: The Keep/Revert bar with the seconds left, placed by `Shell` under the
    top bar; `app.slint` shows it during a trial (also for a trial started from a chat chip) and
    hosts the sheet.

##### `crates/ironteams/src/ui/settings/look.rs` (Create)
*   **Proposed Changes**: Commands `look-pick`, `look-set <key> <value>`, `look-keep`,
    `look-revert`, `look-save-as <name>`, `look-delete`, `look-rename`, `look-reset`,
    `look-copy`, `look-import <line>`, `look-use-theme`. A trial holds the saved choice and the
    trial choice; a 15-second timer on the UI event loop reverts; each new change restarts it;
    closing the sheet or the window without Keep reverts. Picking a preset over unsaved changes
    asks once.

##### `crates/ironteams/src/ui/settings/command.rs` (Modify)
*   **Proposed Changes**: Route the `look-*` commands; add "Reset look" beside "Reset theme" in
    the command palette list.

##### `crates/ironteams/src/ui/settings.rs` and `crates/ironteams/src/ui/settings/install.rs` (Modify)
*   **Proposed Changes**: Register the module and wire the sheet's callbacks.

##### `crates/ironteams/src/backend/settings/index.rs` (Modify)
*   **Proposed Changes**: Settings search finds Look, each control by name in both languages,
    and no longer finds "Compact" under the list options.

##### `crates/ironteams/src/main.rs` (Modify)
*   **Proposed Changes**: `--reset-look` and `IRONTEAMS_RESET_LOOK=1`: before the window opens,
    `StylesFile::reset`; logged like `--reset-theme`.

##### `crates/ironteams/src/updater/at_start.rs` (Modify)
*   **Proposed Changes**: `--reset-look` joins the flags a plain start allows.

##### `crates/ironteams/translations/ar/LC_MESSAGES/ironteams.po` (Modify)
*   **Proposed Changes**: Every Look label with its own msgid and context ("Look" / "الشكل",
    "Classic" / "كلاسيكي", "Calm" / "هادئ", each step name), reviewed for gender agreement.

##### `crates/ironteams/src/ui_tests/look.rs` (Create)
*   **Proposed Changes**: A pick applies to the main window and an open pop-out; the timer
    reverts after 15 s (mocked clock); Keep saves; Cancel and window close revert; "(changed)"
    appears after one change and "Go back" clears it; "Back to default" applies Classic; Settings
    stays reachable for every app bar value.

##### `crates/ironteams/src/ui_tests/settings_shots.rs` (Modify)
*   **Proposed Changes**: Scenes for the Look section and the open sheet, in both directions.

#### PR U2: share line, chip and import

##### `crates/ironteams/src/markdown.rs` (Modify)
*   **Proposed Changes**: `style_chip(plain)` beside `theme_chip`, same rules (whole message,
    trimmed, under the cap).

##### `crates/ironteams/ui/organisms/message_row.slint` (Modify)
*   **Proposed Changes**: The theme chip draws a look chip too: name, a small shape drawing,
    "Preview".

##### `crates/ironteams/src/ui/settings/themes.rs` (Modify)
*   **Proposed Changes**: The Import box and `route_theme_preview` accept both prefixes; a style
    line starts a trial with the Keep/Revert bar and a list of ignored keys.

##### `crates/ironteams/src/ui_tests/themes.rs` (Modify) and `look.rs` (Modify)
*   **Proposed Changes**: Import of a style line, of a line with unknown keys, of a malformed
    line (one sentence, nothing applied), and the chip's Preview.

#### PR U3: Calm, its pictures and the accessibility checks

##### `crates/appearance/src/styles.rs` (Modify)
*   **Proposed Changes**: Calm's final values, after the golden review.

##### `crates/ironteams/src/ui_tests/style_shots.rs` (Modify)
*   **Proposed Changes**: A preset parameter; the 12 screens drawn with Calm in both directions
    and both modes: 48 pictures, added with `visual-change` and approved once.

##### `crates/ironteams/src/ui_tests/look_a11y.rs` (Create)
*   **Proposed Changes**: For Classic and Calm on the 12 screens: every button and row at least
    24 px, the focus ring visible on the focused control, no text under 11 px, no overlap between
    the bar, the top band, the content and an open overlay.

##### `.github/workflows/ui-compare.yml` (Modify)
*   **Proposed Changes**: Add `crates/appearance/**` to the path filter, so a resolver change runs
    the comparison.

### Docs

##### `docs/designs/ui-presets-release2.md` (Create)
*   **Proposed Changes**: This design.

##### `docs/designs/README.md` (Modify)
*   **Proposed Changes**: A row for this design.

##### `docs/designs/ui-presets-phase0.md` and `docs/designs/theme-engine.md` (Modify)
*   **Proposed Changes**: One line each: the shell design and the layout, density and message
    style non-goals are now in this design.

##### `docs/egm/concepts_brief_ui_presets.md` (Modify)
*   **Proposed Changes**: A dated line under "Decided after the review": look and layout ship as
    one release (2026-12-18).

##### `README.md` and `site/` (Modify, at release)
*   **Proposed Changes**: The Look feature, the presets, sharing and `--reset-look`; bump the
    "Docs synced to commit" markers.

##### `crates/appearance/EGM.md`, `crates/ironteams/src/ui/settings/EGM.md`, `crates/ironteams/src/ui/EGM.md` (Modify)
*   **Proposed Changes**: The new modules, `Shell`, the trial and the commands.

### Verification Plan

*   **Compilation/Build**: CI `ci.yml` on each `feat/**` branch; never on the developer machine.
*   **Unit Tests**: `crates/appearance` tests (resolver over every combination and theme, frame
    mirroring, share line, `styles.json` load and migration); `backend/settings/tests.rs`;
    `window_state.rs` tests.
*   **UI Tests**: `style_roles`, `shell`, `look`, `look_a11y`, and the modified `app_bar`,
    `appstore`, `composer`, `lists`, `list_parity`, `popout`, `themes`, `chat_header` tests.
*   **Static Analysis**: `scripts/check-ui-layers.sh` rules 1-5 with the new kinds, and its
    self-test; `cargo clippy` in CI.
*   **Screenshots**: `ui-compare.yml` zero difference on `style_shots`, `theme_shots` and
    `settings_shots` for every PR except B2 (Arabic only), the Engage picture in B1, and the new
    scenes of L1-L4, U1 and U3, each approved once with `visual-change`.
*   **Size**: the debug `app.rs` within the budget after C1, B1 and L2.
*   **By hand after the release**: in Arabic and English, at Text size 100% and 150%: pick Calm,
    keep it, restart, check every main page; try each layout choice and let it revert; share a
    line between two machines; start with `--reset-look`.

--------------------------------------------------------------------------------

*Drafted with EGM*
