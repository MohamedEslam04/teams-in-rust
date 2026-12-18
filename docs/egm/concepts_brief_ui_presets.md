# UI style presets for IronTeams

* **Author:** Mohamed Eslam
* **Date:** 2026-12-17

## Overview

IronTeams today lets the user change colours in detail: 12 built-in themes, custom themes with an OKLCH editor, a live preview, a contrast report, a one-line share format, and a theme per account and for calls. It does not let the user change the shape of the app: corner roundness, spacing, borders and shadows, type scale, or where things sit on screen. Message style (Bubbles, Flat, Compact), density, text size, fonts and app bar order exist, but each is a separate control.

The author's hypothesis is a second axis next to the colour theme, called a "style". A style covers the look (corners, spacing, borders vs shadows, type scale and weights, icon style, motion, menu/tooltip/dialog style) and a bounded set of layout choices: app bar position (side, top, icons only), composer shape (bottom bar or floating card, format toolbar always or on demand), pane widths and folding, header height (tall or slim), and chat list style (lines or cards, 1 or 2 preview lines). The user picks a preset (Teams default, Calm, Crisp, Compact, Cozy), and Customize opens about 15-25 grouped controls with a live preview. The user can save their own style and share it as one line. Styles are saved per device, optionally per account, and the call screen follows. Each preset suggests a colour theme, and styles and themes combine freely. Every preset must pass CI screenshot tests (Arabic and English, light and dark) and a contrast check before it ships. The first release is the framework, Customize, Teams (default) and Calm.

The target user is anyone who finds the Teams look cramped or noisy and wants a calmer or denser app without editing values by hand. The stated goal is that the default stays Teams-like while ready-made presets look better than Teams.

All seven review lenses agreed that the goal is reachable. They also agreed that the hypothesis as written cannot be built yet. The values a preset would change are almost all hard-coded today, the layout switches sit on a shell that is not mirrored for right-to-left and places overlays at fixed coordinates, and the quality gate described does not match what the CI screenshot tooling can check. The rest of this brief explains each finding and proposes a staged path.

## Analysis

### Reviewer status

| Reviewer | Lens | Status |
| --- | --- | --- |
| `egm-design` | Skeptical Architect Brainstormer | completed |
| `egm-codebase-details` | Codebase Reuse Brainstormer (plus observability) | completed |
| `egm-zoom-out` | Contrarian YAGNI Brainstormer | completed |
| `egm-comprehension` | UX & Ergonomics Brainstormer | completed |
| `egm-implementation-readiness` | Migration & Delivery Brainstormer | completed |
| `egm-structural` | Long-Term Maintenance Brainstormer | completed |
| `egm-inventive-catalyst` | Inventive Catalyst Brainstormer | completed |

Counts below come from the reviewers' greps over `crates/ironteams/ui`. They differ slightly by pattern (for example 554 to 574 radius literals); ranges are given where they disagree. I confirmed the two central claims directly: `Theme.compact` has zero readers under `crates/ironteams/ui`, and `set_radius` is never called from Rust (`push.rs:115` sets only `compact`).

### 1. A preset has almost nothing to change today (Blocker, raised by all seven lenses)

- `Theme.radius` (`crates/ironteams/ui/tokens/theme.slint:178`) is declared `in-out` with a default of 6px. It is never set from Rust: `apply_look` (`crates/ironteams/src/ui/settings/push.rs:110-123`) has no `set_radius`. It has 24 readers in 17 files, against about 555-575 `border-radius: Npx` literals in about 130 files.
- `Space` (`tokens/space.slint:3-11`) is a set of `out` constants. Its 42-44 uses are all in Settings, against about 1,550 padding and spacing literals.
- `Theme.font-*` (`theme.slint:191-194`) is read-only, computed from fixed sizes times `font-scale`. It has about 120 uses against about 1,150 `font-size` literals.
- There are 66 `drop-shadow-blur` literals in 44 files. Shadows use `Fixed.black-*` colours (`tokens/fixed.slint:18-31`), which are close to invisible on dark themes.
- `scripts/check-ui-layers.sh` rejects colour literals but not `px` values (`crates/ironteams/ui/README.md:35`).
- The UI audit (`.claude/audits/ui-2026-12-17/report.md`, sections K2 and 4.4) reaches the same result: about 4,000 shape, type and spacing values are hard-coded, and the audit's "cheapest path" is to tokenise the shared atoms first.

So a Calm preset that changes corners, spacing and type today would reach Settings and a handful of atoms, and the rest of the app would keep its old values. Under the project's no-dead-controls rule, every Customize control must change the whole app, or at least every main screen. That makes the token work a prerequisite, not part of the feature.

### 2. Density is a dead control, and three things are called "Compact" (Blocker)

- `Theme.compact` is set (`crates/ironteams/src/backend/settings/look.rs:69`, `push.rs:115`) but has zero readers under `ui/`. README.md line 404 still lists density as a feature.
- `Density::Compact` (`crates/appearance/src/prefs.rs:24`), `MessageStyle::Compact` (`prefs.rs:34`) and the proposed "Compact" preset would all appear on the same Appearance page (`crates/ironteams/ui/pages/settings_pages.slint:1226, 1242`).
- In Arabic both existing "Compact" options share one translation ("مضغوطة"). "Message style" is "نمط الرسائل", and "نمط" is the obvious word for "Style", so the new control and "Message style" would read almost the same.

Two consequences follow. A style's spacing axis must replace density or make it work; it cannot sit beside it. And if density is made to work inside the style, users who chose `compact` will see the app change on upgrade, which breaks the promise that the Teams default does not change.

### 3. Layout switches sit on a shell that is not mirrored and uses fixed coordinates (Blocker)

- `app.slint` has no use of `Theme.rtl`, and `theme.slint:186-188` notes that Slint does not mirror layouts.
- Overlays and the call window place themselves at `x: AppsStore.rail-width; y: 48px` (`app.slint:1631-1725, 1745, 1751, 1803`). That is 11 overlays at a literal 48px, and 18 `rail-width` uses across 3 files. Engage hard-codes `x: 68px` (`app.slint:1652`), which is already wrong when the rail is 52px. The More-menu click test uses literal 52/46 px (`app.slint:697-699`).
- The rail is always the first child of a fixed `HorizontalLayout` under `AppTopBar` (`app.slint:762-780`). The chat header is fixed at 60px (`chat_pane_header.slint:91`).

A top app bar or a floating side panel would therefore misplace every overlay, in both languages. The shell needs one geometry source (content x/y/width/height, rail edge, top bar height) and must be mirrored before layout choices are offered. Several layout choices already exist in some form and need no new geometry:

| Area | Existing variant |
| --- | --- |
| App bar | icons only (`stores/apps_store.slint:164-171`) |
| Composer | format toolbar on demand (`organisms/composer.slint:84`, `composer_toolbar.slint:47`) |
| Chat list | 1 or 2 lines (`show-previews`, `src/ui/lists.rs:60`) |
| Sidebar | width 220-600, dragged (`app.slint:568, 845-854`) |
| Toasts | `square` mode (`message_toast.slint:93-196`) |

The missing variants are the app bar on top, the floating composer, folding the list to icons, the floating side panel, the slim header and card-style rows.

### 4. Slint compile size: values are cheap, component switches are not (Major)

`crates/ironteams/ui/README.md:37-65` ("Shared components") lists what makes Slint copy a component into every place that uses it: `drop-shadow-*` or `opacity` bound on the root, animations on the root, and a caller setting `padding`, `spacing` or `clip` at the use site. Plain bindings to global properties cost nothing.

The costly patterns are:

- `if style == floating: FloatingComposer {}` would double the code for `Composer`, the largest component. It is used at `app.slint:1079, 1214, 1774` plus the thread and pop-out boxes.
- An `if` also rebuilds its subtree when the value changes, so switching variants in a live preview would lose the draft text, focus and scroll position.
- UI tests find elements by `Component::id` (`ui/README.md:352`), so a second copy of an organism would duplicate the ids the tests depend on.

The lenses converge on five rules:

1. A preset picks values, never component trees.
2. Slint never sees a preset id. Atoms and molecules read only plain numeric tokens, with no ternaries and no arithmetic.
3. Each organism exists once. A layout variant changes geometry (margins, radius, orientation, elevation on a child), for example an `orientation` property on `AppRail`, not a twin component.
4. Derived values are computed in Rust, the way `derive()` already computes colours, and pushed as one ready-made struct.
5. CI records the size of the generated `.rs` file and fails when it grows past a budget (the design lens suggests 5%). Whether moving `Space` from `out` to `in-out` loses constant folding and grows the code is unknown, so measure it on the first PR.

### 5. The quality gate does not check what it claims (Blocker)

- `scripts/ci/compare-shots.sh:66, 84` compares pixels against the base commit with zero tolerance. A picture with no base copy counts as new and fails the run. `.github/workflows/ui-compare.yml:199-209` lets any difference through once the PR has the `visual-change` label. This is a regression check, not a judgement of whether something "looks right".
- `theme_shots.rs:262-265, 274-315` draws in English only: 3 themes × 5 screens at 1280x800. Arabic exists only in `settings_shots` and `audit_shots`. `audit_shots` has about 410 scenes but runs only by hand or on `ci/shots-*` branches, and it records failures without failing the run (`audit_shots.rs:11-12`, `ui-shots.yml:8-11`).
- The `ui-compare.yml` path filter (`:29-35`) skips `crates/ironteams/src/ui/**` outside settings, so layout code changed in Rust would bypass the comparison.
- Each GUI test build takes about 14 minutes and 12 GB of swap, on 2 runners (`ui-compare.yml:8-9, 72-77`). The mocked clock is shared across the process, so each picture set runs in its own process (`:11-12`).
- The contrast check (`crates/appearance/src/themes.rs:352-452`) covers text colour pairs only. It cannot catch a borderless or shadow-only style whose cards vanish, because changing border width or shadow changes no colour pair.

The gate should be redefined in three parts:

1. The Teams preset must be pixel-identical to today. The existing zero-tolerance tooling can then prove that every token migration PR is a no-op, which is its main value.
2. Each other preset gets a committed golden set (about 5-8 screens × Arabic/English × light/dark = 20-32 pictures), approved by a person once.
3. Automatic checks replace "looks right": non-text contrast of 3:1 between surfaces and borders or focus rings (WCAG 1.4.11), hit targets of at least 24px (WCAG 2.5.8), smallest text of at least 11px at the lowest font scale, a focus ring present, and the existing overflow tests.

For Customize, this gate covers only the shipped presets. User combinations stay untested, so the promise that every preset looks right does not extend to what users build themselves. See the contradiction in 8.1.

### 6. Combinations cannot be tested as written (Major)

With all proposed switches, there are about 384 layout combinations (5 presets × app bar 3 × composer 2×2 × folding 2 × side panel 2 × header 2 × chat list 2×2). Multiplied by message style, density, direction and light/dark, that is about 9,200 states per theme, or about 110,000 across the built-in themes. A per-preset gate on full screens is about 120 pictures for five presets.

The way out is to test the two axes separately. Contrast is already checked per theme. Shape checks per preset need one neutral theme plus a resolver test across all themes (see 8.4). Layout choices are added one per PR, each with its own scenes and a measured size change. Run the full scene set on the default preset only, and a curated subset (in both languages and both modes) on the other presets.

### 7. Live preview cannot reuse the theme editor's preview (Blocker)

- A Slint global has one value per window (`docs/designs/theme-engine.md:342-344`), so a `Style` global cannot show an unsaved style in a corner of Settings.
- Colour preview works because components take a `c: Tokens` input. Length tokens in a global have no such input.
- `ThemePreview` (`organisms/theme_editor.slint:275-627`) is a hand-drawn copy of the app. Its own comment says "when those screens change, change this too" (`:263-267`). Copying every layout variant into it would create a second implementation that drifts.

Recommendation from three lenses: the preview is the real window. Changes apply for real while Customize stays open as a side sheet, with Keep and Revert, and an automatic revert after about 15 seconds if the user does not answer (the way display resolution changes work). Revert also on Cancel and on window close.

Reusable from the theme editor: the editor lifecycle in `crates/ironteams/src/ui/settings/themes.rs` (`Editor`, `push_editor` at `:102-175`, new/edit/import/save/cancel at `:209-379`) and the Import layer (`theme_editor.slint:788`).

### 8. Contradictions the hypothesis accepts, and how to resolve them

**8.1 User freedom vs guaranteed quality.** 15-25 free controls cannot all be covered by screenshots.

- Pattern: derive many values from a few seeds, then clamp and report.
- A style is about 6 quantized seeds: shape 0-4, spacing 0-2, edges (border, shadow or tonal), type ratio, weight contrast and motion scale. Add about 5 logical layout choices.
- A pure Rust function in `crates/appearance` turns the seeds into every length. It clamps the result to fixed rules (radius ≤ height/2, hit target ≥ 24px at any font scale, row height ≥ line height × font scale + padding, labels fit at font scale 2.0) and reports what it changed, the same way `adjust()` already handles colour contrast.
- Unit tests run every seed combination (a few hundred, in milliseconds, with no Slint). Screenshots become a regression net for the shipped presets plus a small pairwise set of extreme seed values.
- Cost: users get steps instead of free sliders, and a wrong rule silently clamps every style.

**8.2 Runtime values vs compile size.**

- Pattern: segment by how often a component is drawn.
- Components drawn many times (atoms, rows) only read plain tokens. Structural switches are allowed only in components drawn once (`app.slint`, the shell, `ChatColumn`, `Composer`).
- Enforce this with lint rules and the generated-size budget before the first token PR. See section 4.

**8.3 Teams-like default vs "looks better than Teams".**

- Pattern: separate the problem in time.
- "Teams" becomes a literal style: today's values, frozen and pixel-identical.
- Accessibility and consistency fixes from the audit apply to every preset, not as style. These are C4 selected-row contrast, C5 mention visibility, C6/C10 contrast, C1 focus ring, L1 one tooltip, M10 one menu frame, C15 section headers and C19 dialog consolidation. They ship in PRs labelled `visual-change`, kept apart from the zero-diff token sweep.
- The zoom-out lens estimates that about 80% of the "better than Teams" gap is this audit list, and none of it needs presets.

**8.4 Separate axes vs presets that only look good with one theme.**

- A shadow-only or borderless style disappears on dark themes, and on derived themes where `surface = toward(bg, fg, 0.06)`.
- Pattern: an intermediary.
- `resolve_look(theme, style, accessibility)` computes the values that depend on both axes: separator colour, shadow alpha, and falling back to a border when surface and background contrast is under 3:1.
- A unit test runs every preset against all 12 built-in themes. The suggested theme stays a hint and is never applied automatically.

**8.5 Layout freedom vs RTL and accessibility.**

- Pattern: an intermediary plus inversion.
- Layout choices store logical edges only (start, end, top), never left or right.
- Rust computes a `ShellLayout` (positions, widths, fold state) from window width, direction, font scale and the choices. Slint only places things.
- Property tests check that nothing overlaps, the content keeps a minimum width, and nothing floats over the focused control (WCAG 2.4.11).
- Fix the existing mirroring gaps (audit M6, C14) first.

### 9. Overlap with existing settings, and precedence (Blocker for UX, Major for code)

Today's appearance values live in four stores:

- `message_style` and `density` in `appearance.json` (`prefs.rs:138-164`)
- app bar order, hidden entries and auto-collapse in `rail.json` (`crates/appearance/src/rail.rs:45-57`)
- sidebar width in `window-state.json` (`crates/session/src/window_state.rs:166`)
- chat-list previews per account in the store (`crates/ironteams/src/backend/lists.rs:157-196`)

Message style and the show-avatars/times/reactions switches reach Slint through `SettingsStore` strings (`push.rs:437-441`; `message_row.slint:330-331`), not through `apply_look`. The pop-out copies only spelling and dictation from `SettingsStore` (`src/ui/popout.rs:406-408`), so pop-out messages likely fall back to Bubbles with avatars shown. This is unverified on screen.

Proposed ownership:

| Value | Owner |
| --- | --- |
| Corners, spacing (replaces density), edges, type ratio, weights, motion | Style |
| Message style (reduced to Bubbles and Flat), icons-only app bar, header height, chat list rows and preview lines, format toolbar default | Style |
| Default and min/max sidebar width | Style |
| Sidebar width the user drags | Window state |
| App bar order and hidden entries | `rail.json` (content, not look) |
| Colours | Theme |
| Text size, Larger text, High contrast, Reduce motion | Accessibility, always wins |

Precedence, written once:

1. The style's type ratio is multiplied by the user's font scale and by Larger text. A preset never shrinks text someone needs.
2. Reduce motion overrides the style's motion.
3. High contrast may force borders.
4. Shadow colour stays a colour token; the style picks only the elevation level.

UX rule: picking a preset sets the controls it owns. Changing any of them afterwards shows "Calm (changed)" with "Go back to Calm" and "Save as my own". Picking a preset never silently overwrites the user's own changes: ask once.

Route every style value through `Look` (`look.rs:11`) and `apply_look`, so the main window, the pop-out (`push.rs:165`) and the share window (`share_window.rs:19-25`) all follow. Add the style to `ResolvedLook` (`crates/appearance/src/resolve.rs:79`), so the per-account override resolves theme and style together.

### 10. Storage, migration and downgrade (Blocker for readiness)

- `AppearancePrefs` drops unknown fields on save (`prefs.rs:138-164, 240-243`; `store.rs:62-84`). Any style field put in `appearance.json` is deleted the first time an older build saves.
- `ThemesFile` (`themes.rs:742-789`) also saves only named fields.

The plan is to copy the `themes.json` pattern:

- A new `styles.json`, "kept apart so that builds without it never touch it" (`themes.rs:676-677`).
- Fields: `choice: Option<StyleChoice>`, where `None` means derive from today's prefs, like `choice_from_legacy` at `themes.rs:904-911`. `accounts: BTreeMap<label, id>`. `custom: Vec<StyleDef { id, name, base_preset, overrides }>`.
- Read each knob leniently (`store.rs:88-102`), and rename a corrupt file to `.bad` (`themes.rs:725-740`).
- Make the loader generic, not a copy-paste of `ThemesFile`.
- Keep writing `message_style` to `appearance.json` (like `legacy_theme`, `themes.rs:913-924`), so a downgrade keeps it.
- Density migration needs an explicit decision (see Key Decisions).

### 11. Share line format (Major)

- The theme line is `ironteams-theme:1:<name>:<8 hex>` (`crates/appearance/src/share.rs:1, 62-65`). It is capped at 200 characters and 800 bytes (`:10-12`, repeated in the chat chip at `markdown.rs:994-999`). It refuses any version other than `1` (`:76-78`, tested at `ui_tests/themes.rs:965`).
- At 15-25 knobs, a style would pass the cap. Moving to `ironteams-theme:2:` would tie the two axes together and be refused by older builds.

The proposal is a separate prefix, `ironteams-style:1:<name>:<preset>:<k=v;...>[:<theme>]`:

- It has its own length cap, about 400.
- Unknown keys are ignored and shown in the Import preview, so adding a knob needs no version bump. A bad value falls back per key.
- The suggested theme is a built-in id or an embedded theme line, never `custom:<uuid>`, which does not exist on the receiver's machine.
- Reuse `check_name`/`clean_name` and the control-character filter (`share.rs:102-161`), the chat chip, and `route_theme_preview` (`src/ui/settings/themes.rs:383-392`). One Import box accepts both prefixes (today `theme-import`, `themes.rs:249`).
- If the seed model in 8.1 is adopted, the line can be short and only needs type checks, for example `ironteams-style:1:<name>:s2d1e0t1w1m1:ab=start,cm=card`.

### 12. Recovery from a broken custom style (Blocker for UX)

Today the only ways to recover a theme are "Reset theme" in the command palette (Ctrl+Shift+P) and `--reset-theme` (`theme-engine.md:539-546`, `src/ui/settings/command.rs:84, 170`, `ThemesFile::reset` at `themes.rs:864-874`). Ordinary users will not find either. With layout choices, a style can hide the way back: for example an icons-only app bar plus folded panes plus a top bar that moves Settings.

Requirements:

- Settings stays reachable in the same place whatever the style, and the app bar can never be fully hidden.
- The Keep/Revert bar with automatic revert from section 7.
- A visible "Back to default" button on the Appearance page.
- "Reset style" in the command palette, plus `--reset-style` or `IRONTEAMS_RESET_STYLE=1` at start-up.
- Hard minimums enforced by the resolver (8.1), so a truly broken style is unlikely in the first place.

### 13. Words users will see (Major)

- Do not call the feature "Style" (it clashes with "Message style" in Arabic). Candidates are "Look" / "الشكل" for the feature and "Colours" / "الألوان" for themes.
- Drop the preset name "Compact", or rename the density option.
- Call "Teams default" "Classic" / "كلاسيكي" or "Default". "Teams" is also an app bar entry, which makes the label confusing.
- Show presets as picture tiles with one plain line each, for example "Calm: more space, softer corners, fewer lines". Arabic names should read naturally (هادئ، واضح، مريح), not as literal translations.
- Give each option label its own msgid with a context (pgettext): Arabic adjectives agree in gender with the setting (كثافة is feminine, نمط is masculine).
- Define the hypothesis terms before building:
  - "surfaces": say "Edges: lines or shadows"
  - "fold to icons": merge with the existing "Show app names" and "Auto collapse"
  - "floating card": a message box that floats above the chat
  - "format toolbar on demand": what triggers it
  - "pane widths": which panes, and whether set by dragging or by preset
  - "type scale": how it relates to Font size and Larger text
  - "icon style": what the options are
  - "motion": its relation to Accessibility > Animations
- Show the 5-6 most visible controls first (corners, spacing, edges, app bar, message box, chat list) and put the rest under "More".
- Hide controls that do not apply; never grey them out. The existing Accent row is already disabled with an explanation (`settings_pages.slint:1132-1143`), against the product rule.
- Use "This computer" / "هذا الجهاز" instead of "device" for the save scope.

### 14. Observability (Major)

`look_changed` logs each missing theme once (`push.rs:135-138`). Add once-per-run warnings for:

- a missing or fallback style id
- a refused style line, with its `ShareError` code
- an unreadable `styles.json` entry (`LoadNote`, `themes.rs:692-697`)

Add a debug line in `apply_look` naming the active style id and theme id, and include the active style in the problem report (`crates/diag`), so a bug report with mixed visuals can be traced.

### 15. Scope items with low value for a first release (Major to Nit)

- **Icon style.** 87 of 99 SVGs have the stroke width baked in, and there are 623 literal `@image-url` paths (audit 4.2). This is a large job on its own. All lenses that mentioned it recommend dropping it.
- **Separate menu/tooltip/dialog style.** After the audit consolidation (one `MenuFrame`/`MenuItem` in place of 14 row variants and 3 frames, one tooltip in place of 4), these follow the radius and elevation tokens, so no control of their own is needed.
- **Per-account style.** If layout changes per account, switching accounts moves the app bar and composer, which breaks muscle memory. At most, a later release could make the look per account but never the layout.
- **Call screen.** The call screen has its own theme today. It should take the shape tokens only.
- **`docs/designs/theme-engine.md:178-179, 188-189`.** These list per-component styling and layout, density and message style as non-goals or Phase 2. This feature should be a Phase 2 design that states which of those it supersedes, not an extension of the Phase 1 document.
- **Stale comment.** `crates/appearance/src/lib.rs:10-12` still says the theme engine is "not wired into the UI yet".

### Ideal Final Result

- A style is a few quantized seeds plus a few logical layout choices.
- One pure Rust function turns style, theme, accessibility, direction and window size into every length, the shell geometry and the colours that depend on both axes. It clamps to fixed rules and reports what it changed.
- Slint reads only ready-made values, has no preset ids and no conditionals on component roots, so the generated code size stays flat.
- Every combination is correct by construction, because unit tests cover the whole seed space. CI screenshots are a regression net: pixel-identical for the default, golden sets for each shipped preset in Arabic, English, light and dark.
- The live preview is the app itself.
- The style is shared through its own keyed one-line format.
- The shell reads one geometry source and is mirrored for RTL.

## Goals vs. Non-Goals

* **In-Scope Goals:**
  * Shape, spacing, type and elevation tokens set at runtime through `Look` and `apply_look`, read by the shared atoms (menu, button, chip, field, check, avatar, dialog_frame) and then by the chat row, bubble, composer, chat list and header.
  * A ratchet lint in `scripts/check-ui-layers.sh` whose baseline counts of radius, font-size, padding and shadow literals per file can only go down, plus a list of "style-clean" areas. A preset may claim only areas on that list.
  * A CI budget on generated Slint code size.
  * A pixel-identical Teams (default) preset, proved by an extended screenshot set in Arabic and English, light and dark.
  * Density either made real inside the style or removed. No second density control.
  * One style model in `crates/appearance` (module, no Slint dependency), stored in `styles.json`, with migration from `appearance.json` and `rail.json` and safe downgrade.
  * Presets as named data with stated token differences (for example Calm: larger corners, one spacing step more, borders instead of shadows, Flat messages).
  * A resolver that combines style, theme and accessibility, applies hard minimums, and has unit tests across all presets and all built-in themes.
  * Automatic accessibility checks per preset (non-text contrast, hit targets, minimum text, focus ring) and golden screenshots per preset.
  * Recovery: Back to default button, Reset style in the palette, a start-up reset flag, and Keep/Revert with automatic revert.
  * Teams (default) and Calm in the first release.
* **Out-of-Scope Non-Goals:**
  * Icon style or a second icon set.
  * Separate controls for menu, tooltip and dialog style (they follow the tokens after consolidation).
  * Free-length sliders or free-text values.
  * Copying the app into a hand-drawn preview for layout variants.
  * A preset that applies a colour theme by itself.
  * Layout that changes per account.
  * Component-tree switches (`if style == x`) in components drawn many times.
  * Changing the colour theme share format (`ironteams-theme:1:`).
  * Moving app bar order or hidden entries into the style.

The following are deferred until the prerequisites land, not rejected: app bar on top, floating composer, floating side panel, folding the chat list to icons, card-style chat rows, a full Customize panel, saving and sharing custom styles, per-account look, and the Crisp, Compact (renamed) and Cozy presets.

## Alternatives Weighed

None of these has been rejected by the author yet. Each is listed with the reviewers' reasoning so that `/egm-draft` can record the author's decision.

* **Full hypothesis in one release (framework + 15-25 Customize controls + layout switches + Teams + Calm).** Reviewers recommend against it. The tokens it needs do not exist yet (Analysis 1), the shell cannot take layout switches (3), and the gate cannot judge quality (5). Author decision pending.
* **One-time redesign of the default look, with no preset engine.** Reviewers note this is cheaper and must happen anyway: the audit's consolidation and accessibility items are about 80% of the gap to "better than Teams". It does not give users a choice, so on its own it does not meet the stated goal. Reviewers propose doing it first, as the base presets stand on. Author decision pending.
* **Phase 0 only: fix density, make `Theme.radius` real, ship Calm as a bundle of existing knobs plus radius and spacing, with no Customize and no layout changes.** The design lens estimates about a tenth of the cost, and it proves the pixel-identical gate and the preset gate. Its risk is that Calm visibly changes only the tokenised areas. Author decision pending.
* **Extend the theme share line to carry style (`ironteams-theme:2:`).** Reviewers recommend against it. Older builds refuse version 2 (`share.rs:76-78`), the 200-character cap is too small, and it ties the two axes together. The alternative is a separate `ironteams-style:1:` prefix.
* **Store the style in `appearance.json` or as fields in `themes.json`.** Reviewers recommend against it. Older builds drop unknown fields on save (`prefs.rs:240-243`, `themes.rs:787-789`). The alternative is a separate `styles.json`.
* **Live preview as a hand-drawn copy (like `ThemePreview`).** Reviewers recommend against it. It doubles every layout variant and drifts (`theme_editor.slint:263-267`), and a global cannot show two styles in one window. The alternative is applying the style to the real window with Keep/Revert.
* **Layout variants as `if` branches or second organisms.** Reviewers recommend against it because of compile-size inlining, lost draft and focus on switch, and duplicate test ids (Analysis 4). The alternative is one organism with geometry properties.
* **Many free length controls vs a few quantized seeds.** Reviewers recommend seeds and steps, so every combination can be tested in unit tests (Analysis 8.1). The cost is less fine control.
* **New crate for styles vs a module in `crates/appearance`.** Reviewers recommend a module beside themes, with built-in presets as data, as themes are.
* **Per-account style including layout.** Reviewers recommend against it because switching accounts would move controls. At most, look per account in a later release.
* **Screenshots for every preset on all 410 audit scenes.** Reviewers recommend against it because of CI time (about 14 minutes per GUI build on 2 runners). The alternative is the full set on the default only, and a curated 20-32 pictures per other preset.

## Key Decisions & Staging for Next Steps

### Author decisions carried forward (from the clarification gates)

- The style controls look and layout choices. Layout covers app bar position, composer shape, pane widths and folding, header, and chat list style.
- Control model: presets plus Customize with a live preview.
- Original presets with named qualities, not copies of other products.
- Style and colour theme are two separate axes, and each preset suggests a theme.
- Saved on the device, with an optional per-account choice.
- Mandatory CI screenshots and contrast checks per preset.
- First release: framework plus 2 presets (Teams default and Calm).

### Decisions the author must make before `/egm-draft` (raised by reviewers)

1. **Scope of the first release.** The options are:
   - (a) the full hypothesis;
   - (b) value-only presets with Customize limited to look knobs, and layout deferred;
   - (c) Phase 0: tokens, density fixed, Calm as a value bundle, no Customize.
   Reviewers lean towards (b) or (c).
2. **Layout choices in the first release.** Either only those that already exist or are single values (icons-only app bar, sidebar default width, 1 or 2 preview lines, format toolbar on demand, header height, row style), or all the proposed ones, which need the shell geometry and RTL mirroring work first.
3. **Density migration.** Either:
   - (a) users with `compact` get "no override" and see no change, which is logged; or
   - (b) density is made real in its own `visual-change` PR before the style work.
4. **Seeds vs free knobs.** Is a style about 6 quantized seeds plus about 5 layout choices, or 15-25 separate knobs?
5. **User-facing names.** The feature name ("Look" / "الشكل" or another), the Teams default name ("Classic" or "Default"), and a replacement for the "Compact" preset.
6. **Message style.** Reduce it to Bubbles and Flat and let spacing cover "Compact", or keep three options.
7. **Per-account scope.** Look only, never layout? Does the call screen take the shape tokens only?
8. **Suggested theme.** Confirm that it is a one-click button ("Use Moss too") and never applied automatically.
9. **What "looks right" means.** Accept the three-part gate (pixel-identical default, approved goldens per preset, automatic accessibility checks) in place of "every preset passes screenshots".

### Proposed PR staging (to be confirmed in `/egm-draft`)

1. **S0. Baseline and guards, no visual change.**
   - Add `style_shots.rs`: rail, top bar, chat list, chat header, composer with format toolbar, message menu, dialog, call and Settings > Appearance, each in Arabic/English and light/dark, all in one test function.
   - Widen the `ui-compare.yml` paths.
   - Add the generated-size budget and the literal ratchet lint.
2. **S1. Style model in `crates/appearance`.** Presets as data, the resolver with clamps and full-space unit tests, `styles.json` with migration and downgrade safety, the share-line parse and export. Pure Rust.
3. **S2a-n. Token sweep, area by area.** Atoms first, then chat row, bubble, composer, list and header. Values stay as today and are set from `apply_look`. Zero diff each time, and each swept area is added to the style-clean list.
4. **S3. Density and message style folded into the style** (per decisions 3 and 6), and the pop-out `SettingsStore` gap fixed.
5. **S4. Consolidation and accessibility fixes from the audit** (C1, C4, C5, C15, C19, L1, M10), labelled `visual-change` and applied to every preset.
6. **S5. Settings "Look" section with the Teams preset only**, Back to default, Reset style in the palette and the start-up flag. Zero diff.
7. **S6. Calm preset** with golden pictures and accessibility checks. Customize with look knobs, previewed on the real window with Keep/Revert.
8. **S7. Shell geometry source and RTL mirroring** for the shell and overlays (audit M6, C14).
9. **S8a-e. One layout choice per PR**, each with its scenes and a measured size change.
10. **S9. Style share line and Import; per-account look; call screen shape tokens.**

The design document should follow `theme-engine.md`'s section headings and add:

- a Supersedes section (theme-engine.md non-goals at `:178-179` and `:188-189`)
- a table of who owns each knob
- a token inventory (compile-time vs runtime, literal counts per area)
- a variant registry (enum, values, owning organism, screenshot scenes, how a value is removed)
- resolution and precedence
- the preview strategy
- storage, migration, share format and versions
- the build-size budget
- the CI matrix
- the migration plan per area
- alternatives

Acceptance criteria to carry forward:

- Zero pixel difference for the default style on the S0 set, including users with compact density.
- Old `appearance.json` and `rail.json` load unchanged, and a downgrade leaves `styles.json` untouched.
- The share line round-trips, enforces length limits and ignores unknown keys with a preview.
- CI-minute and generated-size budgets hold.
- Reset works from outside Settings.
- The accessibility checks beyond colour pass for every shipped preset.
- Applying a preset never changes the colour theme without the user's click.

### Decided after the review (2026-12-17, author)

- **Phasing.** Release 1 = Phase 0: move hard-coded radius, font-size and spacing values into tokens, add a check that refuses new raw values, and mirror the shell for right-to-left; the default look does not change. Release 2 = Customize + Teams (default) + Calm, look only (shape, spacing, surfaces, type, motion, menus and tooltips). Release 3 = the layout choices (app bar, composer, panes, header, chat list).
- **Live preview** = the real window with a Keep / Revert bar that reverts by itself after 15 seconds without an answer; no hand-drawn preview copy.
- **Quality gate** = three parts: the default stays pixel-identical; each preset has golden screenshots approved once (Arabic and English, light and dark); automatic checks for 3:1 contrast on borders and focus rings, hit targets of at least 24 px and a minimum text size.
- **Icon style** is dropped from presets (the stroke is baked into 87 of 99 icons); icon size stays a control.
- **Message density** is removed now (dead control, UI fix wave 6b); spacing becomes a Customize control in release 2.
- **2026-12-18 (author, in `/egm:egm-draft`).** Look and layout ship as one release, not Releases 2 and 3; the shell geometry and mirroring are designed in it; one look per device (no per-account choice); the style owns the chat list row shape only (previews stay per account); names "Look" / "الشكل" and "Classic" / "كلاسيكي". See [ui-presets-release2.md](../designs/ui-presets-release2.md).
