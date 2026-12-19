//! `styles.json`: the saved style choice and the custom styles of the Look feature
//! (docs/designs/ui-presets-release2.md, Technical Plan, section 5). A file of its own, so builds
//! without styles never touch it.
//!
//! `choice: None` means "derive from today's settings" ([`from_legacy`]): Classic with the
//! message style of `appearance.json`, so an upgrade changes nothing on screen.

use crate::prefs::MessageStyle;
use crate::share::{self, NameError};
use crate::store::{self, Error, LoadNote};
use crate::styles::{
    CLASSIC_ID, MOTION_MAX, Messages, SHAPE_MAX, SPACING_MAX, Seeds, StyleChanges, StyleChoice,
    StyleDef, builtins,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;
use uuid::Uuid;

pub const FILE_NAME: &str = "styles.json";
/// The most custom styles `styles.json` keeps, as for themes.
pub const MAX_CUSTOM: usize = 50;
const CUSTOM_PREFIX: &str = "custom:";

/// `styles.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StylesFile {
    /// `None` until the user picks: then the style is derived from `appearance.json`
    /// ([`from_legacy`]).
    pub choice: Option<StyleChoice>,
    pub custom: Vec<StyleDef>,
}

/// Why a style could not be added or renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleError {
    /// 50 custom styles already.
    Limit,
    Name(NameError),
    Unknown,
}

fn seeds_valid(s: &Seeds) -> bool {
    s.shape <= SHAPE_MAX && s.spacing <= SPACING_MAX && s.motion <= MOTION_MAX
}

fn changes_valid(c: &StyleChanges) -> bool {
    c.shape.is_none_or(|v| v <= SHAPE_MAX)
        && c.spacing.is_none_or(|v| v <= SPACING_MAX)
        && c.motion.is_none_or(|v| v <= MOTION_MAX)
}

impl StylesFile {
    /// Reads the file. A field of the wrong shape (or a seed past its last step) takes its
    /// default and a bad custom entry is skipped and counted; a file over 1 MiB or not a JSON
    /// object is renamed `.bad` first, so the styles in it are never overwritten. A missing file
    /// gives the defaults (`store::read_object_or_bad`).
    pub fn load_from(path: &Path) -> (StylesFile, LoadNote) {
        let (obj, mut note) = store::read_object_or_bad(path);
        let Some(obj) = obj else {
            return (StylesFile::default(), note);
        };
        let mut custom: Vec<StyleDef> = Vec::new();
        if let Some(Value::Array(items)) = obj.get("custom") {
            let mut seen = HashSet::new();
            for item in items {
                let entry = serde_json::from_value::<StyleDef>(item.clone())
                    .ok()
                    .filter(|d| {
                        d.id.starts_with(CUSTOM_PREFIX)
                            && !seen.contains(&d.id)
                            && seeds_valid(&d.seeds)
                    })
                    .and_then(|mut d| {
                        d.name = share::check_name(&d.name).ok()?.to_string();
                        Some(d)
                    });
                match entry {
                    Some(d) if custom.len() < MAX_CUSTOM => {
                        seen.insert(d.id.clone());
                        custom.push(d);
                    }
                    _ => note.skipped += 1,
                }
            }
        }
        let file = StylesFile {
            choice: obj
                .get("choice")
                .and_then(|v| serde_json::from_value::<StyleChoice>(v.clone()).ok())
                .filter(|c| changes_valid(&c.changes)),
            custom,
        };
        (file, note)
    }

    /// Saves atomically (temp file, then rename).
    pub fn save_to(&self, path: &Path) -> Result<(), Error> {
        store::save_json(path, self)
    }

    /// Adds a custom style with `style`'s seeds and choices and returns its id
    /// (`custom:<uuid>`). The name goes through [`StylesFile::unique_name`]; a suggested theme is
    /// not copied (it belongs to a preset tile).
    pub fn add(&mut self, name: &str, style: &StyleDef) -> Result<String, StyleError> {
        if self.custom.len() >= MAX_CUSTOM {
            return Err(StyleError::Limit);
        }
        let name = share::check_name(name).map_err(StyleError::Name)?;
        let name = self.unique_name(name, None);
        let id = format!("{CUSTOM_PREFIX}{}", Uuid::new_v4());
        self.custom.push(StyleDef {
            id: id.clone(),
            name,
            seeds: style.seeds,
            normalize: style.normalize,
            choices: style.choices,
            suggested_theme: None,
        });
        Ok(id)
    }

    /// Renames a custom style and returns the name it got (a taken name gets a suffix).
    pub fn rename(&mut self, id: &str, name: &str) -> Result<String, StyleError> {
        if !self.custom.iter().any(|d| d.id == id) {
            return Err(StyleError::Unknown);
        }
        let name = share::check_name(name).map_err(StyleError::Name)?;
        let name = self.unique_name(name, Some(id));
        if let Some(def) = self.custom.iter_mut().find(|d| d.id == id) {
            def.name = name.clone();
        }
        Ok(name)
    }

    /// Deletes a custom style. A choice naming it stays; the resolver falls back to Classic.
    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.custom.len();
        self.custom.retain(|d| d.id != id);
        self.custom.len() != before
    }

    /// "Reset look": Classic with no changes. The custom styles stay.
    pub fn reset(&mut self) {
        self.choice = Some(StyleChoice {
            id: CLASSIC_ID.to_string(),
            changes: StyleChanges::default(),
        });
    }

    /// `wanted`, or when a built-in (any case) or another custom style than `except` has that
    /// name, `wanted` with " (2)", " (3)" and so on. The whole stays within 40 scalar values:
    /// the part before the suffix is cut.
    pub fn unique_name(&self, wanted: &str, except: Option<&str>) -> String {
        let taken = |name: &str| {
            let name = name.to_lowercase();
            builtins().iter().any(|d| d.name.to_lowercase() == name)
                || self
                    .custom
                    .iter()
                    .any(|d| Some(d.id.as_str()) != except && d.name.to_lowercase() == name)
        };
        if !taken(wanted) {
            return wanted.to_string();
        }
        let mut n = 2;
        loop {
            let suffix = format!(" ({n})");
            let keep = share::NAME_MAX.saturating_sub(suffix.chars().count());
            let candidate: String = wanted.chars().take(keep).chain(suffix.chars()).collect();
            if !taken(&candidate) {
                return candidate;
            }
            n += 1;
        }
    }
}

/// The style today's settings stand for, used while `choice` is `None`: Classic, with the
/// `appearance.json` message style as a change (Compact is Dense lines). Bubbles is Classic's
/// own, so it gives Classic with no change. Nothing changes on screen.
pub fn from_legacy(message_style: MessageStyle) -> StyleChoice {
    let messages = match message_style {
        MessageStyle::Bubbles => None,
        MessageStyle::Flat => Some(Messages::Flat),
        MessageStyle::Compact => Some(Messages::DenseLines),
    };
    StyleChoice {
        id: CLASSIC_ID.to_string(),
        changes: StyleChanges {
            messages,
            ..StyleChanges::default()
        },
    }
}

/// The `appearance.json` message style that stands for `messages` (Dense lines is still
/// `compact` there), written back on every save so an older build shows the same messages.
pub fn to_legacy(messages: Messages) -> MessageStyle {
    match messages {
        Messages::Bubbles => MessageStyle::Bubbles,
        Messages::Flat => MessageStyle::Flat,
        Messages::DenseLines => MessageStyle::Compact,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::styles::{AppBar, CALM_ID, Edges, Header, MessageBox, classic, find};
    use serde_json::json;

    const NO_CUSTOM: &[StyleDef] = &[];

    fn calm() -> &'static StyleDef {
        find(NO_CUSTOM, CALM_ID).unwrap()
    }

    fn load(value: &Value) -> (StylesFile, LoadNote, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        let (file, note) = StylesFile::load_from(&path);
        (file, note, dir)
    }

    fn custom_json(id: &str, name: &str) -> Value {
        let mut v = serde_json::to_value(calm()).unwrap();
        v["id"] = json!(id);
        v["name"] = json!(name);
        v
    }

    #[test]
    fn the_file_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut file = StylesFile::default();
        let id = file.add("Quiet", calm()).unwrap();
        file.choice = Some(StyleChoice {
            id: id.clone(),
            changes: StyleChanges {
                message_box: Some(MessageBox::Floating),
                ..StyleChanges::default()
            },
        });
        file.save_to(&path).unwrap();
        let (loaded, note) = StylesFile::load_from(&path);
        assert_eq!(loaded, file);
        assert_eq!(note, LoadNote::default());
        // Enum values are written as their slugs.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"float\""), "{text}");
    }

    #[test]
    fn a_missing_file_gives_no_choice_and_no_custom_styles() {
        let dir = tempfile::tempdir().unwrap();
        let (file, note) = StylesFile::load_from(&dir.path().join(FILE_NAME));
        assert_eq!(file, StylesFile::default());
        assert_eq!(file.choice, None);
        assert_eq!(note, LoadNote::default());
    }

    #[test]
    fn a_file_that_is_not_an_object_is_renamed_and_the_defaults_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, b"{ not json").unwrap();
        let (file, note) = StylesFile::load_from(&path);
        assert_eq!(file, StylesFile::default());
        assert!(note.renamed_bad);
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(dir.path().join("styles.json.bad")).unwrap(),
            b"{ not json"
        );
    }

    #[test]
    fn custom_entries_need_a_custom_id_a_valid_name_a_new_id_and_seeds_in_range() {
        let mut far = custom_json("custom:e", "Far");
        far["seeds"]["shape"] = json!(SHAPE_MAX + 1);
        let (file, note, _dir) = load(&json!({"custom": [
            custom_json("builtin:calm", "Not allowed"),
            custom_json("custom:a", "A"),
            custom_json("custom:a", "Again"),
            custom_json("custom:b", "has: colon"),
            custom_json("custom:c", ""),
            {"id": "custom:d", "name": 5},
            far,
            custom_json("custom:f", "  Padded "),
        ]}));
        let names: Vec<&str> = file.custom.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["A", "Padded"]);
        assert_eq!(note.skipped, 6);
        assert!(!note.renamed_bad);
    }

    #[test]
    fn only_the_first_50_custom_styles_load() {
        let items: Vec<Value> = (0..51)
            .map(|i| custom_json(&format!("custom:{i}"), &format!("Style {i}")))
            .collect();
        let (file, note, _dir) = load(&json!({"custom": items}));
        assert_eq!(file.custom.len(), MAX_CUSTOM);
        assert_eq!(file.custom.last().unwrap().id, "custom:49");
        assert_eq!(note.skipped, 1);
    }

    #[test]
    fn a_bad_choice_resets_only_the_choice() {
        let custom = [custom_json("custom:a", "A")];
        for choice in [
            json!("builtin:calm"),
            json!({"id": CALM_ID, "changes": {"messages": "cozy"}}),
            json!({"id": CALM_ID, "changes": {"spacing": SPACING_MAX + 1}}),
            json!({"id": CALM_ID, "changes": {"motion": MOTION_MAX + 1}}),
        ] {
            let (file, note, _dir) = load(&json!({"choice": choice, "custom": custom}));
            assert_eq!(file.choice, None, "{choice}");
            assert_eq!(file.custom.len(), 1);
            assert_eq!(note, LoadNote::default());
        }
        let (file, _, _dir) = load(&json!({"choice": {"id": CALM_ID}, "custom": 4}));
        assert_eq!(
            file.choice,
            Some(StyleChoice {
                id: CALM_ID.to_string(),
                changes: StyleChanges::default(),
            })
        );
        assert!(file.custom.is_empty());
    }

    #[test]
    fn add_copies_the_style_with_a_custom_uuid_id() {
        let mut file = StylesFile::default();
        let id = file.add("Mine", calm()).unwrap();
        assert!(id.starts_with("custom:"));
        assert_eq!(id.len(), "custom:".len() + 36);
        let def = &file.custom[0];
        assert_eq!(
            (def.name.as_str(), def.seeds, def.normalize, def.choices),
            ("Mine", calm().seeds, calm().normalize, calm().choices)
        );
        assert_eq!(def.suggested_theme, None);
    }

    #[test]
    fn add_refuses_a_bad_name_and_the_51st_style() {
        let mut file = StylesFile::default();
        assert_eq!(
            file.add("a:b", classic()),
            Err(StyleError::Name(NameError::Colon))
        );
        for i in 0..MAX_CUSTOM {
            file.add(&format!("S{i}"), classic()).unwrap();
        }
        assert_eq!(file.add("One more", classic()), Err(StyleError::Limit));
        assert_eq!(file.custom.len(), MAX_CUSTOM);
    }

    #[test]
    fn names_stay_unique_against_built_ins_and_custom_styles() {
        let mut file = StylesFile::default();
        let a = file.add("classic", classic()).unwrap();
        assert_eq!(file.custom[0].name, "classic (2)");
        let b = file.add("Classic (2)", classic()).unwrap();
        assert_eq!(file.custom[1].name, "Classic (2) (2)");
        // Renaming to its own name keeps it.
        assert_eq!(file.rename(&a, "classic (2)").unwrap(), "classic (2)");
        assert_eq!(file.rename(&b, "CALM").unwrap(), "CALM (2)");
        let long = "x".repeat(share::NAME_MAX);
        assert_eq!(file.unique_name(&long, None), long);
        file.add(&long, classic()).unwrap();
        let next = file.unique_name(&long, None);
        assert_eq!(next.chars().count(), share::NAME_MAX);
        assert!(next.ends_with(" (2)"));
    }

    #[test]
    fn rename_and_delete_know_only_custom_styles() {
        let mut file = StylesFile::default();
        let id = file.add("Mine", classic()).unwrap();
        assert_eq!(file.rename(CLASSIC_ID, "X"), Err(StyleError::Unknown));
        assert_eq!(
            file.rename(&id, " "),
            Err(StyleError::Name(NameError::Empty))
        );
        assert_eq!(file.rename(&id, "Ours").unwrap(), "Ours");
        assert!(!file.delete(CLASSIC_ID));
        file.choice = Some(StyleChoice {
            id: id.clone(),
            changes: StyleChanges::default(),
        });
        assert!(file.delete(&id));
        assert!(!file.delete(&id));
        assert!(file.custom.is_empty());
        assert_eq!(
            file.choice.as_ref().map(|c| c.id.as_str()),
            Some(id.as_str()),
            "the choice stays; the resolver falls back"
        );
    }

    #[test]
    fn reset_picks_classic_and_keeps_the_custom_styles() {
        let mut file = StylesFile::default();
        file.add("Mine", calm()).unwrap();
        file.choice = Some(StyleChoice {
            id: CALM_ID.to_string(),
            changes: StyleChanges {
                app_bar: Some(AppBar::Top),
                edges: Some(Edges::Mixed),
                header: Some(Header::Tall),
                ..StyleChanges::default()
            },
        });
        file.reset();
        assert_eq!(
            file.choice,
            Some(StyleChoice {
                id: CLASSIC_ID.to_string(),
                changes: StyleChanges::default(),
            })
        );
        assert_eq!(file.custom.len(), 1);
    }

    #[test]
    fn the_legacy_message_style_gives_classic_with_the_same_messages() {
        for (legacy, messages) in [
            (MessageStyle::Bubbles, Messages::Bubbles),
            (MessageStyle::Flat, Messages::Flat),
            (MessageStyle::Compact, Messages::DenseLines),
        ] {
            let choice = from_legacy(legacy);
            assert_eq!(choice.id, CLASSIC_ID);
            let style = choice.changes.apply(classic());
            assert_eq!(style.choices.messages, messages, "{legacy:?}");
            // Only the message style can differ from Classic.
            let mut want = classic().clone();
            want.choices.messages = messages;
            assert_eq!(style, want);
        }
        assert!(
            from_legacy(MessageStyle::Bubbles).changes.is_empty(),
            "Bubbles is plain Classic"
        );
    }

    #[test]
    fn the_message_style_goes_back_to_appearance_json_unchanged() {
        for legacy in [
            MessageStyle::Bubbles,
            MessageStyle::Flat,
            MessageStyle::Compact,
        ] {
            let style = from_legacy(legacy).changes.apply(classic());
            assert_eq!(to_legacy(style.choices.messages), legacy);
        }
        assert_eq!(to_legacy(Messages::DenseLines).slug(), "compact");
    }
}
