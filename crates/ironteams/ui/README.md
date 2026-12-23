Docs synced to commit 931bf3b9 ("fix(settings): a radio row's focus ring clears its dot; the landing shot is taken once the opened page's rows exist", 2026-11-23)

# IronTeams UI (Slint)

`build.rs` compiles `app.slint`; everything else is imported from it. The files are grouped by
layer, from the smallest pieces up:

| Layer | Folder | Holds |
|---|---|---|
| tokens | `tokens/` | `Theme` (region colours, text sizes), `Fixed` (colours that do not follow the theme), `Motion`, shared structs (`types.slint`) |
| stores | `stores/` | globals Rust fills and listens to (`CallStore`, `DriveStore`, `FindStore`, `GlobalKeyStore`, …) and their structs |
| atoms | `atoms/` | the building blocks: buttons, fields, checks, avatars, pills, menus, the search box |
| molecules | `molecules/` | small composites of atoms (cards, pickers, a screen's own widgets) |
| organisms | `organisms/` | the parts of a screen (chat list, composer, call stage, OneDrive items, …) |
| pages | `pages/` | whole screens (Settings, Calendar, OneDrive, Search, the call window, …) |
| app | `app.slint` | the window: state, callbacks and wiring |

## Rules

`bash scripts/check-ui-layers.sh` checks rules 1 and 2, the region colours rule (see Theme regions) and rule 5; CI runs it in the clippy job.

1. **No upward imports.** A file imports only from its own layer or a lower one:
   `tokens`, `stores` ← `atoms` ← `molecules` ← `organisms` ← `pages` ← `app.slint`.
   When an organism needs something from a page, the shared piece moves down (a struct or global
   to `stores/`, a widget to an organism or lower).
2. **Colours live in `tokens/`.** No colour literal (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`) appears
   outside `tokens/`: use a `Theme` token (a theme colour), a `Fixed` colour (one that does not
   follow the theme: scrims, shadows, brand colours, the composer's palette, the always-dark call
   surfaces) or an atom variant. A new colour is a new `Fixed` property or a `Tokens` field.
3. **Use the atom, don't copy it.** A control that looks a little different is a new variant of
   the atom (an `enum` value), not a new component. Callback and property names that Rust binds
   (`src/ui/*.rs`) and the component and element names the UI tests look for
   (`src/ui_tests/`) are part of the contract: rename them only together with their users.

Rule 5 is a ratchet on the `px` and weight literals.

5. **Literals are counted, and only go down.** Outside `tokens/` and comments, a literal `Npx`
   (N above 0) or a font weight number in the value of `border-radius` (radius), `font-size`
   (text), `font-weight` (weight), `padding`, `padding-*` or `spacing` (pad), or `drop-shadow-blur`
   or `drop-shadow-offset-*` (elev) is counted per file and kind. A literal inside an expression
   counts too (`13px * Theme.font-scale`). `0px` and values with no literal (`self.height / 2`,
   `Theme.radius-card`) do not. A value that continues on the next line is counted on its first
   line only.
   - The check counts at your branch and at the merge base with `origin/dev` (`--base <rev>` picks
     another base) and fails when a file has more of any kind than at the base. A new file is
     compared with zero, a renamed file with its old path, a deleted file is ignored. A count that
     goes down needs no edit anywhere. The error names each literal of the file and kind with its
     line. CI checks out the whole history so the merge base is there; with no merge base the check
     says so and fails under CI.
   - `token-clean.txt` lists the files and folders (paths under `ui/`) that must have no literal
     at all. A sweep PR adds the area it cleaned.
   - A line that ends in `// px-ok: <reason>` is not counted (icon drawing geometry, for example).
     The check lists every `px-ok` line with its reason, so a reviewer sees them; one with no
     reason fails.
   - Use a size role of `Theme` (`tokens/theme.slint`) instead of a literal.
   - `scripts/test-check-ui-layers.sh` is the self-test of the counter, over the cases in
     `scripts/fixtures/ui-literals/`. CI runs it before the check.
   - Two more kinds are counted only in listed files (`line_files` and `size_files` in the
     script; docs/designs/ui-presets-release2.md, Technical Plan, section 7): `border-width`
     (line) in `atoms/menu.slint`, `atoms/dialog_frame.slint`, `molecules/cards.slint` and
     `organisms/` `message_row`, `composer` and `sidebar`, the files that draw a surface the edges
     seed covers; and `height`, `width`, `min-height` or `min-width` (size) in `organisms/`
     `chat_pane_header`, `chat_column`, `sidebar`, `app_rail` and `composer`. For these two kinds
     rule 5 is a ratchet only: a listed file's count may go down, never up; `token-clean.txt`
     keeps meaning the five kinds above, so a token-clean file may still have them; other files
     are not counted for them.

A length used in many places becomes a token when it earns it.

**Size budget.** The "Generated UI code size" step in `ci.yml` fails when the debug `app.rs` is
more than 10% larger than on dev when the size limit landed (the base size and its commit are
constants in the step). The budget is for the whole of the size-roles work, not per pull request:
a change that needs more edits the constants and says why in its description. It was 5% for
Phase 0 and became 10% for the Look release (C8, approved 2026-12-19), for the Track C sweeps.

## Shared components

Slint generates a component once and shares it, unless it has to copy (inline) the whole
component into every place that uses it. It copies a component when its root element:

- binds `opacity`, `visible`, `drop-shadow-*`, `inner-shadow-*`, `backdrop-blur` or
  `cache-rendering-hint`, or a percent `width` or `height`;
- has an `animate` on a built-in or public property (`animate background`, `animate opacity`,
  `animate transform-scale`, an `in` property), or `states` with transitions;
- is a `Flickable`;

and at every use that gives it children or sets `clip`, or a layout's `padding`, `spacing` or
`alignment` its root does not set (`i-slint-compiler`, `passes/inlining.rs`). A copy is cheap in
the app but not in the build: the generated Rust grows with every copy, and with it the memory and
time rustc needs for the GUI crate.

So a component used in many places keeps its root plain and draws on a child:

- **Only animated colours** (a hover fill, a border): the first child is a `Rectangle` with the
  fill, the border, the radius and the `animate` (`IconButton`, `Pill`, `Switch`, `SettingsRow`).
  The other children stay on the root.
- **An opacity or a scale too**: one child, `body := Rectangle { … }` (`fade` in `MessageRow`),
  holds the look and every visual child, so the opacity and the scale apply to all of it as they
  did on the root (`MenuItem`, `ButtonBody`, `RadioRow`, `Tile`).

The root keeps the size, the public properties and callbacks, and the `accessible-*` properties.
The child gets no `width`, `height`, `x` or `y`: it fills the root, and the root's preferred, min
and max sizes still come from the content. A caller that set a built-in colour on the root gets an
`in` property instead (`Tile`'s `fill`).

A layout choice of the style (`Theme.layout`: the floating message box, the slim header, list
cards) is a property on one organism, drawn on a child as above, never a second copy of the
organism or a binding on a widely used root.

**`Shell`** (`stores/shell.slint`) places the shell's parts and the main window's overlays. Only
the shell files and the overlays read it: `app.slint`, the rail, top bar and chat list organisms
(`app_rail`, `apps_rail`, `app_top_bar`, `topbar`, `sidebar`) and the profile menu overlay in
`pages/settings.slint`. Pop-outs and the share window have no shell, and other components get
their places from their parent.

## Theme regions

The window has three colour regions, each a full set of colours: the content area, the nav (the
rail, the sidebar, the chat list) and the call screen. A set is a `Tokens` struct
(`tokens/types.slint`: 49 colours from `bg` to `shimmer`, and `dark`), and `Theme` holds one per
region: `Theme.content`, `Theme.nav` and `Theme.call`. Rust sets all three, with the non-colour
properties (`font-scale`, `compact`, `high-contrast`, `reduced-motion`, `h24`, `font-code`, `font-ui`), through one
function, `apply_look` (`src/ui/settings/push.rs`), for the main window and each chat popout.
In the four built-in palettes the nav is the content set on the content's `panel`, and the call
screen is the content set.

- **The `c` input.** A component that draws colour declares `in property <Tokens> c:
  Theme.content;` (the nav set defaults to `Theme.nav`, the call set to `Theme.call`) and reads
  every colour from `root.c`. Inside such a component, every instance of another component that
  takes `c` gets `c: root.c`. Popups opened from the nav float over the content area and use
  `Theme.content`; menus and panels of the call screen use `Theme.call`.
- **Flat aliases.** `Theme.main` (`content.bg`), `Theme.dark` and one read-only alias per other
  token (`Theme.fg`, `Theme.panel`, `Theme.danger-hover`, …) stay for the organisms and pages
  outside the nav and the call screen. There is no `Theme.sidebar` or `Theme.card`: both are
  `Theme.panel`.
- **`Fixed`** (`tokens/fixed.slint`): named colours that do not follow the theme, such as
  `Fixed.black` for the video surface, the file-kind colours, the call buttons, the calendar
  slots, the composer's text and highlight colours and the accent choices.
- **The nav set and the call set** are lists at the top of `scripts/check-ui-layers.sh`
  (`nav_set`, `call_set`): the nav is `app_rail`, `apps_rail`, `sidebar`, `lists`,
  `chat_list_extras`, `communities_section` and `web_parity`; the call set is
  `pages/call_window.slint` and the `call_*` organisms with `share_window`, `desktop_call_window`,
  `video_effects` and `video_preview`.
- **Region colours rule** (rule 3 of the script): the files of an area named in `rule3_areas`
  may not read the flat colour aliases or `Theme.dark`; they read their `c` input. The names
  are read from `tokens/theme.slint`. Areas: `atoms` (with `tokens/motion.slint`), `molecules`,
  `nav`, `call`: the four are on, and the other organisms and the pages read the flat aliases.
  Every atom, `tokens/motion.slint`, every
  molecule, every nav component and every call component that reads a colour or instantiates a
  component with a `c` input takes `c` (an `in property <Tokens>`, default `Theme.content`,
  `Theme.nav` for the nav or `Theme.call` for the call set; `CallHeaderButtons`, drawn in the chat
  header, keeps `Theme.content`), reads its colours from `root.c` and passes `c: root.c` on. The popups of the sidebar and the menus and
  dialogs of the chat list float over the content area and read `Theme.content`.

## Size roles

The sizes of radius, text size, weight, padding and spacing, and shadow become named roles on
`Theme` (docs/designs/ui-presets-phase0.md). `SizeTokens` (`tokens/types.slint`) has one field per
role, `Theme.sizes` holds them with today's exact values, and `Theme` has one `out` alias per role
that components read (never `Theme.sizes`). A text role's alias multiplies by `Theme.font-scale`,
so it follows the Text size setting; a role named `text-fixed-<role>` does not. There are the
four text roles `text-body`, `text-small`, `text-title` and `text-heading` (`Theme.font-body`,
`font-small`, `font-title` and `font-heading` are aliases of them), and the roles the atoms read
(`radius-*`, `text-*`, `weight-*`, `pad-*`, `gap-*` and `elev-*`, named for the element) and the
roles the molecules, the message box, the chat header and messages, the Settings area, the rail,
top bar and chat list, and the dialog, menu and profile organisms read. `atoms/`, every molecule
except the `call_*` files, the message box files of `organisms/` (`composer*`, `dictation`,
`voice_recorder`), the chat header and message organisms (`chat_header`, `chat_pane_header`,
`chat_find_bar`, `message_pane`, `message_row`, `chat_column`, `chat_window`, `channel_posts`,
`reaction_card`, `message_toast`), the Settings files (`pages/settings*.slint`,
`organisms/theme_editor.slint`), the rail, top bar and chat list organisms (`app_rail`,
`apps_rail`, `app_top_bar`, `topbar`, `sidebar`, `lists`, `chat_list_extras`,
`communities_section`, `web_parity`) and the organisms `app_dialogs`, `teams_dialogs`,
`forward_dialog`, `chat_overlays`, `team_menu`, `profile_card`, `profile_modal` and
`profile_parts`, and the Calendar files (`pages/calendar`, `pages/no_calendar`,
`organisms/calendar_dialogs`, `calendar_event`, `calendar_form`, `meeting_card`,
`meeting_options`, `jump_date` and `remind`) are in `token-clean.txt`, so they have no counted
literal. So are the Teams page
and Storyline (`pages/teams_page`, `pages/storyline`) and the side-pane organisms
`channel_tabs`, `participants`, `new_chat`, `details_pane`, `chat_note`, `reader`, `shared_view`
and `media` (C2), the Apps pages (`pages/apps_flows`, `pages/apps_host`, `pages/apps_notes`,
`pages/apps_recaps`, `pages/apps_store_view`, `pages/apps_tasks`, C3), the Files files
(`pages/onedrive`, `organisms/drive_file_picker`, `drive_items`, `drive_nav`,
`drive_share_dialog` and `file_viewer`, C4), the Activity, Find, Later, Engage and palette
pages (`pages/activity`, `find`, `later`, `engage`, `palette`) with the organisms `shortcuts`,
`waiting` and `notice_banner` (C5), and the sign-in and AI access files (`pages/login`,
`organisms/sign_in_brand`, `organisms/ai_access`, C6). The call screen (`pages/call_window`, `pages/calls_page`, the
`organisms/call_*` files, `desktop_call_window`, `ongoing_call_strip`, `video_clip`,
`video_effects` and `video_preview`, C7) reads roles for radius, padding and spacing only; its text
sizes and weights stay literals, so these files are not in `token-clean.txt` and the ratchet keeps
the rest. A width that sits in a padding expression is a
`size-*` role
(`size-reader-column`). A radius of
half a thin bar's width stays an expression (`self.width / 2`), because a role holds whole
pixels. Rust sets `sizes` in every window (`apply_look` in `src/ui/settings/push.rs`) from the
style the user picked; Classic gives the defaults.

The surfaces the edges seed covers read a `line-*` role for `border-width` and `Theme.line(c)` for
`border-color` (`c` is the region's `Tokens`): `line-card` (the message cards in
`molecules/cards.slint`), `line-bubble` (the message bubbles, 0 px in Classic), `line-menu`
(`MenuFrame`, `MenuColumn`, the file card's menu), `line-dialog` (`DialogFrame`, `ModalDialog`),
`line-composer` (the message box) and `line-list-card` (a chat list card under "Chat list:
Cards", `organisms/sidebar.slint`). `Theme.line(c)` is `c.border`, as today, unless the
style's edges are `Lines` (`Theme.layout.line-fg-subtle`), when it is `c.fg-subtle`. The Forward
dialog and the "Settings and more" menu keep their literal 1 px line but take its colour from
`Theme.line` (PR U3). Other borders keep `border`. `ui_tests/look_a11y.rs` checks the colour on
the drawn window under Calm.

A role is added in the pull request that first reads it, in five edits:

1. the field and its comment in `tokens/types.slint`;
2. the default and the alias in `tokens/theme.slint`;
3. the row in `crates/appearance/src/roles.rs` (`ROLES`, in the field order of `SizeTokens`),
   with its kind, today's value, its slot on the clean scale (radius, pad and gap roles), its cap
   (a radius role: half its element's height, as `Cap::Px` or `Cap::Role`, or none when the
   height follows the content), its hit text role (a pad role of a control whose height is its
   text and this pad) and its surface (a line or shadow role of a surface the edges seed covers).
   The rules are in docs/designs/ui-presets-release2.md, Technical Plan, section 1;
4. the line in `size_tokens` in `src/ui/settings/push.rs`, the conversion from the resolved
   `Sizes` to `SizeTokens` (`radius_card: px(s, "radius-card")`; a `weight-*` role uses `num`);
5. the line in `size_tokens_read` beside it (`("radius-card", t.radius_card as i32)`).

A missing row (3) or line (5) fails the catalogue test (`src/ui_tests/style_roles.rs`, which also
checks each default against the row's Classic value). `size_tokens` is a struct literal without
`..`, so a missing line (4) fails to compile. The sentinel test in the same file sets each role
alone through `apply_look` and reads it back, so a line (4) or (5) that names the wrong field
fails.

## Atom catalog

Every atom draws each variant exactly as the copy it replaced. The old names are listed so a
search for them lands here.

### `atoms/button.slint`: `Button`, `FlexButton`, `ButtonVariant`

`Button` is as wide as its label (and icon); `FlexButton` is the same button sized by the
layout around it (its label width is only the preferred and minimum width). Properties:
`label`, `icon`, `enabled`, `primary`, `danger`, `active`, `chevron`, `tip`, `checkable`, and the
sizing overrides `base-width`, `pad`, `text-size`. Callback: `clicked()`. Out: `has-hover`.

| Variant | Was | Look |
|---|---|---|
| `dialog` | `TButton` (Teams dialogs) | 32px, bold, filled; `danger` red with a hover |
| `settings` | `SButton` | follows `Theme.font-body`, grows with the text |
| `toolbar` | `CalButton` (use `FlexButton`) | 28px; `active` marks an open menu; `danger` is a red outline |
| `kit` | `KitButton` (app screens) | optional icon and chevron, outlined, transparent |
| `command` | `CmdButton` (OneDrive command bar) | as `kit`, no outline |
| `accent-outline` | `CardBtn` (adaptive cards) | accent outline |
| `card` | `CardButton` (meeting cards) | 28px, small bold label |
| `flat` | `DialogButton` (OneDrive dialogs) | flat, bold only when primary |
| `toggle` | `ReaderButton` (Immersive Reader) | `active` fills it |
| `subtle` | `RowButton` (reminders) | small outlined label |
| `solid` | `HeldButton`, `RowButton` (call roster) | 26px, small bold label, filled |
| `action` | `CallAction` (call screens) | 34px text button |
| `call` | `CallButton` (call top bar) | icon over label, hover tooltip (`tip`) |

### `atoms/field.slint`: `Field`, `FieldVariant`

Properties: `label`, `placeholder`, `text` (in-out; a binding is the starting text), `multiline`,
`field-height`, `autofocus`, `input-type` (`InputType.password` hides what is typed). Callbacks: `edited(string)`, `accepted(string)` (Enter),
`committed(string)` (Enter or focus leaving). Function: `focus-input()`.

| Variant | Was |
|---|---|
| `dialog` | `TField` (Teams dialogs; `initial` became `text`) |
| `kit` | `KitField` (app screens' dialogs) |
| `settings` | `SField` (`initial` became `text`) |
| `bare` | `CalField` (calendar; no label, `placeholder` is the accessible name) |

### `atoms/check.slint`: `Check`, `CheckBox`, `Switch`

- `Check` (`CheckVariant.dialog` was `TCheck`, `.toolbar` was `CalCheck`): a box and its label;
  flips `checked` itself, then `toggled(bool)`.
- `CheckBox` (`.square` was `LoopCheck`, `.round` was `TaskCheck`, `.drive` was OneDrive's
  `CheckBox`): the box alone; its owner keeps the state, `toggled(bool)` asks for the other one.
- `Switch` (`.settings` was `SSwitch`, `.panel` was `FxSwitch`, `.row` was the call roster's
  `SwitchRow`, `.icon` was the pre-join `MicSwitch`): state in `checked` (was `on` on Settings);
  `settings` flips it itself, the others leave it to their owner. The `icon` variant's owner
  sets `width: self.natural-width`.
- `SwitchTrack`: the track and knob of a settings switch alone (no label, no click target, hidden
  from screen readers); `SettingsSwitchRow` is the switch it belongs to.

### `atoms/avatar.slint`: `Avatar`, `PresenceDot`, `GroupAvatar`, `GlyphAvatar`

`Avatar`: a photo or initials on `tone`, with an optional `presence` dot. `corner` squares it
(team pictures), `text-size`/`text-weight` size the initials, `tone-under-img` keeps the tone
behind the photo, `photo-label` names the photo. It replaced the hand-drawn circles of the
Seen-by list, the readers under a message (`ReaderAvatar` keeps its slide-in animation around
it), the chat list's channel and team pictures and the Teams page's team tiles.
`PresenceDot` is the availability dot. `GroupAvatar` draws a group chat's members (`[AvatarTile]`,
picked and placed by Rust: photo or initials on `tone`, at `x`/`y`/`w`/`h` fractions of `size`)
in one circle, `gap` apart, as Teams does; the chat list, the open chat's header and `ChatColumn`
(split pane, pop-out) use it while the tiles are known, else `GlyphAvatar`.

### `atoms/chip.slint`: `Pill`, `Badge`

- `Pill` (`.filter` was `Pill`, `.toggle` was `KitPill`; the toggle's owner sets
  `width: self.natural-width`; `a11y-label` replaces the label for screen readers when set).
- `Badge` (`.status` was `KitBadge`, tone "", ok, bad, warn; `.tag` was the Teams page's `Chip`,
  tone "", warn, accent).

### `atoms/menu.slint`: `MenuItem`, `MenuFrame`, `MenuColumn`

`MenuItem` variants: `plain` (chat list `MenuItem`), `dialog` (`TMenuItem`), `share`
(`ShareMenuItem`), `spell` (`SpellMenuRow`), `file` (`FileMenuItem`), `card` (`CardMenuRow`),
`format` (`FmtItem`; `hint` is its accessible name), `icon` (top bar `MenuItem`), `header`
(chat header `MenuItem`), `parity` (`PMenuItem`), `message` (message menu `MenuItem`),
`calendar` (`CalMenuItem`), `kit` (`KitMenuRow`), `drive` (OneDrive `MenuRow`), `list` (chat
list `MenuRow`). The row carries the accessible name; its texts are hidden from screen readers.
All variants share one look (padding, text size, check and chevron icons, hover fill, 0.4 when
disabled, mirrored when `Theme.rtl`); a variant picks the parts a row shows and its height, which
grows with the text size. `keys` shows a shortcut at the end; `active` draws the keyboard ring
(the menu moves it with the arrow keys); `open` keeps the fill while the row's submenu shows;
`hovered` tells the menu the pointer is on the row. `MenuSeparator` is the line between groups,
`MenuHeading` a muted line at the top of a menu. `MenuFrame` (`.parity` was `PMenuCard`, `.card`
was `CalCard`; both look the same now) is the card a menu sits on; `MenuColumn` (was
`KitMenuFrame`) also lays the rows out and fits their height.

### Other atoms

- `atoms/search_box.slint`: `SearchBox` (was the Teams page's and OneDrive's `SearchBox` and
  `KitSearch`; `clip-placeholder` elides the placeholder, as OneDrive did).
- `atoms/scrim.slint`: `Scrim` (`.clear` was `CalScrim`, `.dim` was the calendar's `Modal`).
- `atoms/dialog_frame.slint`: `DialogFrame` (OneDrive's titled panel) and `ModalDialog`
  (was the Teams `TFrame`: dims the window, centres the panel, shows an error band).
- `atoms/file_kind.slint`: `KindBadge` and `DriveLook` (a file kind's tag and colour).
- `atoms/radio_row.slint`: `RadioRow` (a radio choice of the call's camera and audio menus and the
  Video effects panel). `atoms/link_row.slint`: `LinkRow` (a menu row that opens more).
  `atoms/range_slider.slint`: `RangeSlider` (0 to 100; the call's speaker volume).
- `atoms/widgets.slint`: `Icon`, `IconButton`, `SectionHeader`, `ReactionChip`,
  `AddReactionChip`. `atoms/reaction_hover.slint`: the `ReactionHover` global.
- `atoms/tooltip.slint`: the app's one tooltip. A control puts a `TipSource` inside itself
  (`text`, `shortcut`, `hovered`, `focused`, `pressed`, `beside`); the window's single `TipLayer`
  (mounted once in `app.slint`) draws it from `TipStore` (`stores/tip_store.slint`). Never draw a
  tooltip of your own. `IconButton.tooltip`, `Button.tip` and `InfoTip` use it.
- `atoms/focus_ring.slint`: `FocusTarget` (a Tab stop: `ring` when Tab put the focus there,
  `activate` on Space or Enter, never focused by a click) and `FocusRing` (the 2px accent ring
  3px outside its parent). `IconButton`, `Pill`, `Check`, `Switch`, every `Button` and
  `ReactionChip` use them. Element ids the tests use: `FocusRing::ring`, `TipLayer::card`.

Disabled controls (`enabled: false` on `IconButton`, `Pill`, `Check`, `Switch`, `Button`,
`Field`) draw at 0.4 opacity (or a variant's own grey look), lose the hover look and the pointer
cursor, ignore clicks and keys and tell screen readers; a tooltip still shows, so it can say
why. `Field.error` draws the edge in the danger colour and the message under the box. Heights
grow with the text size (`max(token, text + padding)`).
- `atoms/heading.slint`: `Heading` (`.title` was Recaps' `Heading`, `.section` the App store's
  shelf title, `.group` the shortcut list's `Heading`, `.caption` the video effects' `Heading` and
  the call's More panel `SectionTitle`).
- `atoms/message_text.slint`: `MessageText`, the words of a chat message (a `StyledText` the mouse
  selects); inside a selection across messages (`MsgSelect`, `stores/msg_select_store.slint`) it
  is selected whole, and a link does not open when a drag ends on it. Use it for every text of a
  message (posts, tables and cards too): it reports the link under the pointer to `LinkStore`
  (`stores/link_store.slint`), which the link menu and the address pill read. A message's pictures
  (`ImageGrid` in `organisms/message_row.slint`) report a right click there too, for the picture
  menu.
- `atoms/link_pill.slint`: `LinkPill`, the full address of the link under the pointer, in the
  window's bottom start corner. Mounted once in `app.slint`.

## The Settings kit

`molecules/settings_kit.slint` builds every Settings page; `SettingsMetrics` holds the kit's sizes
(section gap, row padding, smallest row height, content width), exported to Rust for the UI tests.
Its gaps, paddings and radius read size roles of `Theme` (`pad-settings-row-x`, `gap-settings-section`
and so on); the old `Space` scale and `tokens/space.slint` are gone.

- `SettingsSections`: a page's column of sections, `SettingsMetrics.section-gap` apart.
- `SettingsSection` (`title`, `description`, `danger`): a heading over a card (`Theme.panel`, a
  border, rounded); `danger` draws the heading and border in `Theme.danger`.
- `SettingsRow` (`label`, `description`, `enabled`, `stacked`, `divider`): text on the start side,
  the children (the control) on the end side, mirrored for a right-to-left language; `stacked`
  puts the control under the text. A line above every row but the first of its card.
- `SettingsSwitchRow` (`label`, `description`, `checked`, `enabled`, `toggled(bool)`): the whole
  row is the switch: click target, hover tint, Tab focus with a ring, Space or Enter flips it,
  and it carries the accessible name and description (its texts are hidden from screen readers).
- `SettingsChoiceRow` (`options`, `value`, `picked(string)`): pills under the text (`SChoice`).
- `SettingsChoiceRow`'s pills (`SChoice`) list the first option on the start side, also in a
  right-to-left language (the row lists them backwards there; stacked, the first is on top).
- `SettingsButtonRow` (`button-label`, `primary`, `danger`, `button-enabled`, `clicked()`),
  `SPersonRow` (`name`, `action`, `act()`; the button reads "<action> <name>").
- `SettingsLinkRow` (`label`, `description`, `a11y-label`, `clicked()`): a row that goes somewhere,
  with a chevron on the end side; Find in Settings lists its results with it, in one card.
- `SettingsBlock` (free content in a card, stacked) and `SettingsNote` (a muted paragraph).
- `SRadio`: a radio row whose dot sits on the row's start edge, in line with the row labels.

Keyboard: a switch row, a link row, each pill, each radio row and a `settings` button are reached
with Tab and act on Space or Enter. A ring (`focus-ring`) shows only when Tab put the focus there,
never after a click.

Every row with a `label` answers Find in Settings: it reports where it is when its label is the
target, and is tinted (`Theme.selected`) for a moment after the page scrolls to it. Element ids
the tests use: `SettingsSection::card`, `SettingsRow::divider-line`, `SettingsSwitchRow::focus-ring`,
`SChoicePill::focus-ring`, `ButtonBody::focus-ring`.

## The window and the composer

`app.slint` declares what Rust binds (the `AppWindow` properties, callbacks and functions) and
composes the window from organisms; their state goes in through properties (`<=>` when they
write it) and callbacks:

- `AppKeys` (`organisms/app_keys.slint`): the keyboard shortcuts and Esc, around the content. A
  running dictation (`DictationStore.state` not `idle`) takes Esc (cancel) and Ctrl+Shift+S (stop)
  before anything else, wherever the focus is.
- `AppTopBar`, `AppRail`: the top bar and the app bar.
- `ChatPaneHeader`, `MessagePane`, `NoticeBanner`: the conversation's header, messages and notice.
  `MessagePane` ends with a button bar of constant height (44px, `bar-height`) in the layout flow:
  "↑ New messages" (chats), "↑ Jump to first" and "↓ Jump to newest", left to right. The bar is
  always there; buttons come and go inside it, and the list (and the Posts tab's `ChannelPosts`)
  ends above it, so a button is never over a message and the list's height never changes with
  the buttons. "Jump to first" sends `PeopleStore.command("jump-first", "")` in a chat and
  `ChannelStore.command("jump-first", "")` in the Posts tab, and hides once the first message
  (or post) shows at its end of the list (`at-first`). The Posts list reports its pinned state as
  `ChannelPosts.at-newest`, which decides "Jump to newest" there. The pane's loading line (with
  Stop, and the error line with Retry) serves the Posts tab too, below its "Post in channel" bar
  (above the button bar with the newest posts on top); `ChannelPosts` has no line of its own.
  Home, End and Ctrl+Home (keyboard in the pane) work in the Posts tab: `oldest-tick`, the scroll
  tick and `ChannelStore.command("jump-first", "")`. With `window-anchored` the Posts list is never
  pinned and calls `load-newer` within 1.5 screens of its newer end (at most once per 700 ms); it
  scrolls to `ChannelStore.land-index` when `land-tick` changes (a jump's landing).
- `organisms/desktop_call_window.slint`: the desktop call window (docs/designs/desktop-call-window.md),
  a second window like `ShareWindow` with globals of its own: it hosts `CallMini` (`hosted`), and
  Rust (src/ui/desktop_call/window.rs) copies what `CallMini` reads into the window's `CallStore`.
  `DesktopCallStore` says what it shows; the shared screen, the lobby and "Call ended" go in the
  tiles' place as `CallMini`'s children. `DesktopCallWindow` has no frame, is always on top, and is
  360x280 (360x100 for the bar, our own share on Linux).
- `organisms/chat_overlays.slint`: the message menu, Seen by, reaction picker, Forward,
  participants and person-card layers.
- `organisms/app_dialogs.slint`: the small dialogs over a scrim (leave, remove history, add a
  tab, leave a channel, reminders, section name, the OneDrive picker, and AI access: the
  overview, the first-time explainer, the explanation of "Can read and reply by itself", the
  connect dialog and the Team menu's bulk confirmation; the explainer and the bulk confirmation
  sit at z 51 and 50, over the Teams page that the Team menu also opens from, and the explanation
  at z 63, over the connect dialog that the explainer may open).
- `organisms/ai_access.slint`: AI access (docs/designs/mcp-access-control.md): `AiAccessStore`
  (the contract with the backend), `AiAccessChip` (the header badge "AI: Blocked / Can read / Can
  read and draft / Replies by itself", the last in the warning colour, greyed with its reason when
  paused), `AiAccessLevels` (the radio rows: three, and with `replies` the fourth, "Can read and
  reply by itself", for a chat that is not the notes, `AiAccessStore.can-reply`; a level the build
  does not know shows as "Unknown level", never as Blocked),
  `AiAttachmentsToggle` (a chat's "Let AI open images, files and voice messages" switch with its
  one-line warning, shown only above Blocked and never for a channel: in the popover, the chat
  list menu's AI view, the meeting control and, per chat row, the overview),
  `AiAccessMenu` (the popover), `AiAccessControl` (chip and popover, fed by properties so the
  pop-out window can use it), `AiAccessHeaderChip` (the main window's, fed by the store; in a
  channel's header it sets `channel`: a channel has the first three rows, and the levels, menu and
  control take `channel` to show the channel notes, where "Can read and draft" says the AI can
  draft replies and new posts and the user approves each one before it is sent),
  `AiMeetingAccess` (the full event view's control: the setting of a meeting is its Teams chat's, so
  it is the same chip set on `CalStore.peek.meeting-chat`, or the reason when the event has no chat;
  it asks for the chat's level with the `open-meeting` command and reads `meeting-id` and
  `meeting-level`, apart from `target-*` so it never moves the open chat's chip) and the
  `AiOverviewCard` (with "Undo last change" for the last bulk change while `can-undo-bulk`),
  `AiExplainerCard`, `AiReplyExplainerCard` (the first time "Can read and reply by itself" is
  picked, open while `reply-explainer-open`; its buttons and Escape send `auto-explainer-confirm`
  or `auto-explainer-cancel` and close it), `AiConnectCard` and `AiBulkCard` (the Team
  menu's "Let AI read all
  channels…": "Let AI read N channels of <team>?" with the names from `bulk-names`; its buttons
  send `team-channels-confirm` or `team-channels-cancel` and close it). **Everything is hidden when
  `AiAccessStore.available` is false** (the default, and what a build without the `mcp` feature
  shows): the chip in `ChatPaneHeader`, "AI access…" in the chat list's `ItemMenu`, the three
  palette entries (`hidden: !AiAccessStore.available`), "Let AI read all channels…" in
  `team_menu.slint` and the five layers in `app.slint` each test it; a new place that shows AI
  access must too. The pop-out window (`ChatWindow`) has
  stores of its own: it takes `ai-available`, `ai-level` and `ai-paused-text` and reports
  `ai-set-level(string)`, which Rust forwards; its split pane twin reads `SplitStore.ai-*`.

`Composer` keeps the text box, its keys and the popups' state; `ComposerToolbar`,
`ComposerAttachments`, `ImportanceTag` and `organisms/composer_popups.slint` (emoji suggestions,
the emoji panel, the "…" menu, the Attach menu) draw the rest. The same `Composer` is the open
chat's box, the split pane's and the pop-out window's box (each a child of `ChatColumn`, through
its `@children`) and the editor of a sent message (`inline-edit`). The pop-out (`ChatWindow`) has
globals of its own: Rust forwards its composer stores' callbacks to the main window's and copies
their state back (src/ui/popout.rs), and it has its own `ComposerAppsOverlay`. `stores/compose_store.slint` (`ComposeStore.in-use`: "main",
"split", "popout" or "thread", the channel thread panel's) says which box is in use: the box whose text box took the focus or whose
toolbar was pressed (`Composer.used`, which the owner turns into `ComposeStore.choose`). Only the
box in use (`Composer.in-use`) draws what the shared stores drive: the voice message and clip
recorders, the dictation panel, the Loop editor, the schedule banner, the @mention picker, the
chips and the images in the text; the engine writes the composer paths to its chat. The voice
recorder's bar covers the box under the reply it will be sent as (`ReplyBar`, also the one over
the text).

The channel thread panel's reply box (`ThreadPanel` in `organisms/channel_posts.slint`) is the
same `Composer` with `thread-box: true` and the full toolbar (the panel's width folds GIF and Loop
into "…"). Used, it is the box in use `"thread"` (`ComposeStore.choose("thread",
"<channel>;messageid=<root>")`), so the engine writes chips, pasted images, GIFs, apps, Loop, voice
messages, video clips, dictation and the schedule to the thread. It has its own draft
(`ChannelStore.thread-text`), importance (`thread-important`, `thread-urgent`) and @mention box
(`mention-box: "thread"`, `mention-conv`: the channel) whose picker it draws itself, above the box
inside the panel; `send` goes to `ChannelStore.command("reply", root TAB importance TAB text)`,
which the engine sends through the same path as every box (`send_from`). Opening another thread or
closing the panel drops its text, importance, chips, images and app cards and gives the box in use
back to the open chat's; a send time chosen in one box is dropped when the box in use moves to or
from the thread's. Esc calls `cancel-reply` (closes the thread). The panel is a column of its own:
the posts list takes the width it leaves (`ChannelPosts.posts-w`; below 760 px the panel takes
the whole tab), and its replies' view is never wider than the panel (`viewport-width`), while
`MessageRow` shrinks pictures and file cards to `max-bubble`.

Dictation (`organisms/dictation.slint`, src/ui/dictation.rs, backend/dictation.rs):
`DictationStore` (state `idle` | `starting` | `listening` | `finishing`, elapsed-ms, level,
preview, uncertain, left; `toggle`, `cancel`) and `DictationPanel`, drawn above the text of the
box in use while a dictation runs: the status in words ("Dictation status"), the time and the
microphone level while listening, the text understood so far ("Dictated text", read only), a
warning when some of it may be wrong, Stop and Cancel. The toolbar's dictation button (its own
icon, `icons/dictate.svg`) and Ctrl+Shift+S in the composer exist only while
`SettingsStore.dictation` is on; they always send `DictationStore.toggle`, and the engine opens
Settings > Speech to text when neither Whisper nor ElevenLabs is set up. The panel's status line
follows `DictationStore.phase` after the stop (uploading with `progress`, transcribing, or
Whisper's fallback). The text goes into the box from Rust once, when the
dictation ends. The pop-out window's composer has its own, unwired copies of these stores, so it
shows no dictation yet.

Two things stay larger than the plan's target on purpose: `app.slint` (about 1290 lines, roughly 410 of
them the property, callback and function declarations Rust binds by name) and `Composer` (the text box
and its key handling). Moving them would pass most of their state through new properties and put the
UI tests at risk, so the user accepted them as exceptions.

Element ids the UI tests use are `Component::id`: an element that moves into an organism is
found as `Organism::id` (for example `MessagePane::msg-list`).

## Not merged yet

Copies that keep their own component, because merging them would change how they look or
behave, or because they carry screen logic. Each has a name of its own:

- Chips with screen logic: Find's `SearchFilterChip` (with a clear button), the send menu's
  `QuickChip`, the video effects' `FilterChip`, Settings' `SChoicePill` and `DayChip`, `TChoice`.
- Tabs: the Teams page's `TabButton` and Recaps' `RecapsTabButton` (different sizes, and the
  Teams tab's label is a text for screen readers).
- Menu rows with their own behaviour: the profile menu's `StatusMenuRow` (keyboard focus,
  presence glyph), the call window's `TileMenuRow` (list items with a focus ring), the send
  menu's `SendOptionRow`, the chat list's `OptionRow`, the activity menu's `MenuEntry`.
- Screen pieces that only shared a name: `CalendarMoreMenu` and the top bar's `MoreMenu`,
  `CalendarShareDialog` and `DriveShareDialog`, the Teams dialogs' `MemberLine` and the Calls
  page's `PersonLine`, Viva Engage's `EngagePostCard` and the channel's `PostCard`.
- The desktop notification card's `CardButton` (`organisms/message_toast.slint`).
