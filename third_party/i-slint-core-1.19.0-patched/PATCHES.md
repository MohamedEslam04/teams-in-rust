# i-slint-core 1.19.0 and i-slint-compiler 1.19.0, patched for IronTeams

These are `i-slint-core` 1.19.0 and `i-slint-compiler` 1.19.0 from crates.io (Slint,
<https://github.com/slint-ui/slint>, commit `e436f546f71481d786cbc2a74316b1be1ef678c1`, paths
`internal/core` and `internal/compiler`), under their own license (`LICENSES/` in each crate:
GPL-3.0-only, or the Slint royalty-free or commercial licenses). The workspace's `Cargo.toml`
puts them in place of the crates.io copies with `[patch.crates-io]`. Everything here is the
published crate as it is, except the change below. The crates' own `Cargo.lock` and `.cargo-ok`
were left out; `.cargo_vcs_info.json` and `Cargo.toml.orig` are as published. This file covers
both crates (the compiler's copy is `third_party/i-slint-compiler-1.19.0-patched`).

## The change: `StyledText` says which link is under the pointer

Slint's `StyledText` sets the pointer cursor over a link and calls `link-clicked` on a click, but
it does not tell the app which link the pointer is on. IronTeams needs that to show a link's full
address before the click (a browser-style status pill) and to give a right click on one link a
menu for that link only (the message menu listed every link of the message).

Two callbacks are added to `StyledText`:

- `link-hovered(link: string)`: the link under the pointer changed. It is called with the link
  when the pointer moves onto one (or from one link to another), and with `""` when it moves onto
  plain text or leaves the element. A press or a release counts as a move.
- `link-right-clicked(link: string)`: the right button went down over the text, with the link
  under the pointer, or `""`.

Both need the `shared-parley` feature (the one that finds the link under the pointer, as for the
cursor); without it they are never called. The text item remembers the last link it reported
(`hovered_link`), so `link-hovered` is called on a change only, not on every move. The events are
reported before the selection and click handling, which are as before.

A method is added to the `StyledText` value as well: `link_text(url)` gives the words the first link
to `url` is written on, for the link menu's "Copy link text" (a `StyledText` is otherwise opaque to
the app). `crates/ironteams/src/ui/links.rs` calls it.

`StyledText::from_markdown` also widens each link to all of its words (`widen_links`): the parser
gives the address to the first style that ends inside the link, so only the bold word of
`[the **rollback** plan](…)` could be clicked or hovered.

`i-slint-core` (`items/text.rs`) fires them; `i-slint-compiler` (`builtin_elements.rs`) declares
them, so `.slint` files can bind them. The Rust code generator binds a native callback by its field
name, so the field names (`link_hovered`, `link_right_clicked`) and the `.slint` names must match.
IronTeams binds them in `crates/ironteams/ui/atoms/message_text.slint` and keeps the result in
`LinkStore` (`crates/ironteams/ui/stores/link_store.slint`). `crates/ironteams/src/ui_tests/link_hover.rs`
tests it through the testing backend.

```diff
--- a/items/text.rs
+++ b/items/text.rs
@@ -250,6 +250,12 @@
     pub vertical_alignment: Property<TextVerticalAlignment>,
     pub max_lines: Property<i32>,
     pub link_clicked: Callback<StringArg>,
+    /// IronTeams patch (PATCHES.md): the link under the mouse pointer changed; "" when the
+    /// pointer left the links (onto plain text, or off the element).
+    pub link_hovered: Callback<StringArg>,
+    /// IronTeams patch (PATCHES.md): the right button went down over the text, with the link
+    /// under the pointer, or "" when it was not on a link.
+    pub link_right_clicked: Callback<StringArg>,
     pub link_color: Property<Color>,
     pub selectable: Property<bool>,
     pub selection_background_color: Property<Color>,
@@ -264,6 +270,9 @@
     /// The unit of the mouse selection under way, if any.
     #[cfg_attr(not(feature = "shared-parley"), allow(dead_code))]
     mouse_selection: Cell<MouseSelection>,
+    /// IronTeams patch (PATCHES.md): the link `link_hovered` last reported, "" for none.
+    #[cfg_attr(not(feature = "shared-parley"), allow(dead_code))]
+    hovered_link: core::cell::RefCell<SharedString>,
 }
 
 /// What a mouse selection in a `StyledText` grows by: a press selects by character, a double
@@ -372,6 +381,23 @@
                 renderer.text_layout_cache(),
             )
         };
+        // IronTeams patch (PATCHES.md): report the link under the pointer when it changes, and
+        // the one under a right click, before the selection or the click handling below.
+        #[cfg(feature = "shared-parley")]
+        match event {
+            MouseEvent::Pressed { position, button: PointerEventButton::Right, .. } => {
+                let link: SharedString = find_link(position).unwrap_or_default().into();
+                self.hover_link(link.clone());
+                Self::FIELD_OFFSETS.link_right_clicked().apply_pin(self).call(&(link,));
+            }
+            MouseEvent::Moved { position, .. }
+            | MouseEvent::Pressed { position, .. }
+            | MouseEvent::Released { position, .. } => {
+                self.hover_link(find_link(position).unwrap_or_default().into());
+            }
+            MouseEvent::Exit => self.hover_link(SharedString::default()),
+            _ => {}
+        }
         #[cfg(feature = "shared-parley")]
         // The offsets come from the parley layout, so a renderer drawing another one (the
         // software renderer with a bitmap font) gets no mouse selection.
@@ -637,6 +663,17 @@
         self.cursor_position_byte_offset.set(crate::styled_text::raw_text_len(&self.text()) as i32);
     }
 
+    /// IronTeams patch (PATCHES.md): calls `link_hovered` when `link` is not the link it last
+    /// reported.
+    #[cfg(feature = "shared-parley")]
+    fn hover_link(self: Pin<&Self>, link: SharedString) {
+        if *self.hovered_link.borrow() == link {
+            return;
+        }
+        self.hovered_link.replace(link.clone());
+        Self::FIELD_OFFSETS.link_hovered().apply_pin(self).call(&(link,));
+    }
+
     /// Clears the selection, leaving the cursor where it is.
     pub fn clear_selection(self: Pin<&Self>) {
         self.anchor_position_byte_offset.set(self.cursor_position_byte_offset());
```

```diff
--- a/styled_text.rs
+++ b/styled_text.rs
@@ from_markdown @@
-        let (paragraphs, errors) = i_slint_common::styled_text::parse_interpolated::<
+        let (mut paragraphs, errors) = i_slint_common::styled_text::parse_interpolated::<
@@
         if errors.is_empty() {
+            for paragraph in paragraphs.iter_mut() {
+                widen_links(paragraph);
+            }
@@ and, after `impl StyledText`, the function `widen_links` (see the file) @@
@@ -64,6 +64,14 @@
             Err(StyledTextFromMarkdownError::new(errors))
         }
     }
+
+    /// IronTeams patch (PATCHES.md): the words of the first link to `url`, without their styling.
+    pub fn link_text(&self, url: &str) -> Option<&str> {
+        self.paragraphs.iter().find_map(|paragraph| {
+            let (range, _) = paragraph.links.iter().find(|(_, link)| link == url)?;
+            paragraph.text.get(range.clone())
+        })
+    }
 }
 
 /// The text without its markup: the paragraphs joined by `'\n'`, an empty one included.
```

```diff
--- a/builtin_elements.rs
+++ b/builtin_elements.rs
@@ -1285,6 +1285,10 @@
         in property <TextVerticalAlignment> vertical-alignment;
         /// A callback that's invoked when a link in the text is clicked. The parameter contains the clicked link as a string.
         callback link-clicked(link: string);
+        /// IronTeams patch (third_party/i-slint-core-1.19.0-patched/PATCHES.md): invoked when the link under the mouse pointer changes, with that link, or with "" when the pointer leaves the links.
+        callback link-hovered(link: string);
+        /// IronTeams patch: invoked when the right mouse button goes down over the text, with the link under the pointer, or with "" when it isn't on a link.
+        callback link-right-clicked(link: string);
         /// Whether the text can be selected with the mouse.
         /// Pressing and dragging selects, a double click selects a word and a triple click a paragraph.
         /// A click that doesn't drag still follows a link.
```

## Upgrading Slint

When the workspace moves past Slint 1.19.0:

1. Check whether upstream `StyledText` has a hover callback for links (or a property with the
   link under the pointer). If it does, switch `message_text.slint` to it, delete both
   directories and their `[patch.crates-io]` entries, and run `cargo update -p i-slint-core
   -p i-slint-compiler`.
2. Otherwise copy the new versions of both crates here as `third_party/<crate>-<version>-patched`,
   apply the diffs above (the one of `items/text.rs` goes next to the pointer-cursor code in
   `StyledTextItem::input_event`), update the paths in `[patch.crates-io]` and this file. A
   `[patch]` entry whose version no longer matches what `slint` asks for (`=1.19.0`) is ignored by
   Cargo with a warning, so check that `Cargo.lock` shows both crates without a `source`.
3. Keep `ui_tests::link_hover` green: it fails without the change.
