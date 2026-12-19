//! The style model of the Look feature (docs/designs/ui-presets-release2.md, Technical Plan,
//! section 1): a style is four stepped seeds, `normalize` and six layout choices. Nothing here
//! reads a file or draws; [`crate::style_resolve::resolve_style`] turns a style into sizes.
//!
//! Every enum has one spelling, its slug (`dense`, `float`, …), used by the share line, the
//! `look-set` command and `styles.json` alike.

use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub const CLASSIC_ID: &str = "builtin:classic";
pub const CALM_ID: &str = "builtin:calm";

/// The highest step of each seed; every seed starts at 0.
pub const SHAPE_MAX: u8 = 4;
pub const SPACING_MAX: u8 = 2;
pub const MOTION_MAX: u8 = 2;

/// An enum whose variants each have a slug: `slug`, `from_slug` and `ALL` in variant order.
macro_rules! slug_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $variant:ident = $slug:literal,)+ }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$vm])* #[serde(rename = $slug)] $variant,)+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn slug(self) -> &'static str {
                match self {
                    $($name::$variant => $slug,)+
                }
            }

            pub fn from_slug(s: &str) -> Option<$name> {
                match s {
                    $($slug => Some($name::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

slug_enum! {
    /// How surfaces are told apart.
    Edges {
        /// As Classic draws them: lines on some surfaces, shadows on floating ones.
        Mixed = "mixed",
        /// A 1 px line on every surface Edges covers; shadows only on floating surfaces.
        Lines = "lines",
    }
}

slug_enum! {
    /// Where the app bar sits.
    AppBar {
        /// At the side, with names (today's app bar).
        Side = "side",
        /// Inside the top bar, at its start, icons only.
        Top = "top",
        /// At the side, icons only from the start.
        Icons = "icons",
    }
}

slug_enum! {
    /// The shape of the message box.
    MessageBox {
        Bar = "bar",
        Floating = "float",
    }
}

slug_enum! {
    /// The chat list's default width and drag limits.
    ListWidth {
        Narrow = "narrow",
        Medium = "medium",
        Wide = "wide",
    }
}

slug_enum! {
    /// The height of the chat headers.
    Header {
        Tall = "tall",
        Slim = "slim",
    }
}

slug_enum! {
    /// How the chat list draws its rows.
    ListRows {
        Lines = "lines",
        Cards = "cards",
    }
}

slug_enum! {
    /// The message style. `DenseLines` is the old Compact, renamed, unchanged on screen; it is
    /// still `compact` in `appearance.json`.
    Messages {
        Bubbles = "bubbles",
        Flat = "flat",
        DenseLines = "dense",
    }
}

/// The four stepped seeds. Classic is `{2, 1, Mixed, 1}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Seeds {
    /// `0..=SHAPE_MAX`: corner radii, from square to twice Classic's.
    pub shape: u8,
    /// `0..=SPACING_MAX`: padding and gaps.
    pub spacing: u8,
    pub edges: Edges,
    /// `0..=MOTION_MAX`: animation durations.
    pub motion: u8,
}

/// The six layout choices. Classic is `{Side, Bar, Medium, Tall, Lines, Bubbles}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Choices {
    pub app_bar: AppBar,
    pub message_box: MessageBox,
    pub list_width: ListWidth,
    pub header: Header,
    pub list_rows: ListRows,
    pub messages: Messages,
}

/// A style: a built-in preset or a custom style.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleDef {
    /// `builtin:<name>` or `custom:<uuid>`.
    pub id: String,
    pub name: String,
    pub seeds: Seeds,
    /// Snap every radius, pad and gap role to the clean scale before the seeds apply.
    #[serde(default)]
    pub normalize: bool,
    pub choices: Choices,
    /// A built-in theme id the preset tile offers ("Use Moss too"); never applied by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_theme: Option<String>,
}

/// The changes on top of a style: one value per share-line key except `th`. `None` keeps the
/// style's value; the default (all `None`) changes nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StyleChanges {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edges: Option<Edges>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalize: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_bar: Option<AppBar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_box: Option<MessageBox>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_width: Option<ListWidth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<Header>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_rows: Option<ListRows>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<Messages>,
}

impl StyleChanges {
    /// Nothing is changed.
    pub fn is_empty(&self) -> bool {
        *self == StyleChanges::default()
    }

    /// `def` with these changes on top; id, name and suggested theme stay `def`'s.
    pub fn apply(&self, def: &StyleDef) -> StyleDef {
        let (s, c) = (def.seeds, def.choices);
        StyleDef {
            seeds: Seeds {
                shape: self.shape.unwrap_or(s.shape),
                spacing: self.spacing.unwrap_or(s.spacing),
                edges: self.edges.unwrap_or(s.edges),
                motion: self.motion.unwrap_or(s.motion),
            },
            normalize: self.normalize.unwrap_or(def.normalize),
            choices: Choices {
                app_bar: self.app_bar.unwrap_or(c.app_bar),
                message_box: self.message_box.unwrap_or(c.message_box),
                list_width: self.list_width.unwrap_or(c.list_width),
                header: self.header.unwrap_or(c.header),
                list_rows: self.list_rows.unwrap_or(c.list_rows),
                messages: self.messages.unwrap_or(c.messages),
            },
            ..def.clone()
        }
    }
}

/// The active style and the changes on top of it, so "Calm (changed)" needs no saved custom
/// style.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleChoice {
    pub id: String,
    #[serde(default)]
    pub changes: StyleChanges,
}

static BUILTINS: LazyLock<Vec<StyleDef>> = LazyLock::new(|| {
    vec![
        StyleDef {
            id: CLASSIC_ID.to_owned(),
            name: "Classic".to_owned(),
            seeds: Seeds {
                shape: 2,
                spacing: 1,
                edges: Edges::Mixed,
                motion: 1,
            },
            normalize: false,
            choices: Choices {
                app_bar: AppBar::Side,
                message_box: MessageBox::Bar,
                list_width: ListWidth::Medium,
                header: Header::Tall,
                list_rows: ListRows::Lines,
                messages: Messages::Bubbles,
            },
            suggested_theme: None,
        },
        // Final values (U3): the Calm of the approved mockup (StylePresets), drawn by the
        // `style-calm-*` pictures of `ui_tests/style_shots.rs`.
        StyleDef {
            id: CALM_ID.to_owned(),
            name: "Calm".to_owned(),
            seeds: Seeds {
                shape: 3,
                spacing: 2,
                edges: Edges::Lines,
                motion: 0,
            },
            normalize: true,
            choices: Choices {
                app_bar: AppBar::Side,
                message_box: MessageBox::Bar,
                list_width: ListWidth::Medium,
                header: Header::Slim,
                list_rows: ListRows::Lines,
                messages: Messages::Flat,
            },
            suggested_theme: Some("builtin:moss".to_owned()),
        },
    ]
});

/// The built-in presets, Classic first.
pub fn builtins() -> &'static [StyleDef] {
    &BUILTINS
}

/// Classic, today's look.
pub fn classic() -> &'static StyleDef {
    &builtins()[0]
}

/// The style with this id: a built-in first, then a custom style.
pub fn find<'a>(custom: &'a [StyleDef], id: &str) -> Option<&'a StyleDef> {
    builtins()
        .iter()
        .find(|d| d.id == id)
        .or_else(|| custom.iter().find(|d| d.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes;

    const NO_CUSTOM: &[StyleDef] = &[];

    fn assert_slugs<T: Copy + PartialEq + std::fmt::Debug>(
        all: &[T],
        slug: fn(T) -> &'static str,
        from: fn(&str) -> Option<T>,
    ) {
        for &v in all {
            assert_eq!(from(slug(v)), Some(v), "{v:?}");
        }
        assert_eq!(from("nope"), None);
    }

    #[test]
    fn every_enum_value_round_trips_through_its_slug() {
        assert_slugs(Edges::ALL, Edges::slug, Edges::from_slug);
        assert_slugs(AppBar::ALL, AppBar::slug, AppBar::from_slug);
        assert_slugs(MessageBox::ALL, MessageBox::slug, MessageBox::from_slug);
        assert_slugs(ListWidth::ALL, ListWidth::slug, ListWidth::from_slug);
        assert_slugs(Header::ALL, Header::slug, Header::from_slug);
        assert_slugs(ListRows::ALL, ListRows::slug, ListRows::from_slug);
        assert_slugs(Messages::ALL, Messages::slug, Messages::from_slug);
    }

    fn joined<T: Copy>(all: &[T], slug: fn(T) -> &'static str) -> String {
        all.iter().map(|&v| slug(v)).collect::<Vec<_>>().join(",")
    }

    #[test]
    fn slugs_are_the_share_line_values() {
        assert_eq!(joined(Edges::ALL, Edges::slug), "mixed,lines");
        assert_eq!(joined(AppBar::ALL, AppBar::slug), "side,top,icons");
        assert_eq!(joined(MessageBox::ALL, MessageBox::slug), "bar,float");
        assert_eq!(
            joined(ListWidth::ALL, ListWidth::slug),
            "narrow,medium,wide"
        );
        assert_eq!(joined(Header::ALL, Header::slug), "tall,slim");
        assert_eq!(joined(ListRows::ALL, ListRows::slug), "lines,cards");
        assert_eq!(joined(Messages::ALL, Messages::slug), "bubbles,flat,dense");
    }

    #[test]
    fn classic_and_calm_have_their_final_values() {
        let classic = classic();
        assert_eq!(classic.id, CLASSIC_ID);
        assert_eq!(
            classic.seeds,
            Seeds {
                shape: 2,
                spacing: 1,
                edges: Edges::Mixed,
                motion: 1
            }
        );
        assert!(!classic.normalize);
        assert_eq!(
            classic.choices,
            Choices {
                app_bar: AppBar::Side,
                message_box: MessageBox::Bar,
                list_width: ListWidth::Medium,
                header: Header::Tall,
                list_rows: ListRows::Lines,
                messages: Messages::Bubbles,
            }
        );
        assert_eq!(classic.suggested_theme, None);

        let calm = find(NO_CUSTOM, CALM_ID).unwrap();
        assert_eq!(
            calm.seeds,
            Seeds {
                shape: 3,
                spacing: 2,
                edges: Edges::Lines,
                motion: 0
            }
        );
        assert!(calm.normalize);
        assert_eq!(
            calm.choices,
            Choices {
                app_bar: AppBar::Side,
                message_box: MessageBox::Bar,
                list_width: ListWidth::Medium,
                header: Header::Slim,
                list_rows: ListRows::Lines,
                messages: Messages::Flat,
            }
        );
        assert_eq!(calm.suggested_theme.as_deref(), Some("builtin:moss"));
    }

    #[test]
    fn suggested_themes_are_built_in_themes() {
        for def in builtins() {
            if let Some(id) = &def.suggested_theme {
                assert!(
                    themes::builtins().iter().any(|t| &t.id == id),
                    "{}: {id}",
                    def.id
                );
            }
        }
    }

    #[test]
    fn find_looks_at_built_ins_then_custom_styles() {
        let mine = StyleDef {
            id: "custom:1".to_owned(),
            name: "Mine".to_owned(),
            ..classic().clone()
        };
        let custom = [mine.clone()];
        assert_eq!(find(&custom, CLASSIC_ID), Some(classic()));
        assert_eq!(find(&custom, "custom:1"), Some(&mine));
        assert_eq!(find(&custom, "custom:2"), None);
    }

    #[test]
    fn empty_changes_keep_the_style() {
        let changes = StyleChanges::default();
        assert!(changes.is_empty());
        for def in builtins() {
            assert_eq!(&changes.apply(def), def);
        }
    }

    #[test]
    fn each_change_sets_only_its_own_field() {
        let calm = find(NO_CUSTOM, CALM_ID).unwrap();
        let changes = StyleChanges {
            spacing: Some(0),
            header: Some(Header::Tall),
            ..StyleChanges::default()
        };
        assert!(!changes.is_empty());
        let got = changes.apply(calm);
        assert_eq!(got.seeds.spacing, 0);
        assert_eq!(got.choices.header, Header::Tall);
        let mut want = calm.clone();
        want.seeds.spacing = 0;
        want.choices.header = Header::Tall;
        assert_eq!(got, want);

        let all = StyleChanges {
            shape: Some(0),
            spacing: Some(2),
            edges: Some(Edges::Lines),
            motion: Some(2),
            normalize: Some(true),
            app_bar: Some(AppBar::Top),
            message_box: Some(MessageBox::Floating),
            list_width: Some(ListWidth::Wide),
            header: Some(Header::Slim),
            list_rows: Some(ListRows::Cards),
            messages: Some(Messages::DenseLines),
        };
        let got = all.apply(classic());
        assert_eq!(got.id, CLASSIC_ID);
        assert_eq!(
            (got.seeds, got.normalize, got.choices),
            (
                Seeds {
                    shape: 0,
                    spacing: 2,
                    edges: Edges::Lines,
                    motion: 2
                },
                true,
                Choices {
                    app_bar: AppBar::Top,
                    message_box: MessageBox::Floating,
                    list_width: ListWidth::Wide,
                    header: Header::Slim,
                    list_rows: ListRows::Cards,
                    messages: Messages::DenseLines,
                }
            )
        );
    }

    #[test]
    fn a_choice_round_trips_through_json_with_its_slugs() {
        let choice = StyleChoice {
            id: CALM_ID.to_owned(),
            changes: StyleChanges {
                message_box: Some(MessageBox::Floating),
                messages: Some(Messages::DenseLines),
                ..StyleChanges::default()
            },
        };
        let json = serde_json::to_value(&choice).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": CALM_ID,
                "changes": { "message_box": "float", "messages": "dense" },
            })
        );
        assert_eq!(serde_json::from_value::<StyleChoice>(json).unwrap(), choice);
        let def = find(NO_CUSTOM, CALM_ID).unwrap();
        let back: StyleDef = serde_json::from_value(serde_json::to_value(def).unwrap()).unwrap();
        assert_eq!(&back, def);
    }
}
