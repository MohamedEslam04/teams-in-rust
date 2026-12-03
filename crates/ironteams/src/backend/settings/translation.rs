//! The Translation section of Settings: what Teams has (`languageAccountSettings` read through
//! `useraggregatesettings`, `teams_proto::translate::settings`), the rows it shows, and the write
//! each change makes (`translate::write_request`, a `PATCH`, sent through `SettingsCmd::Apply`).
//!
//! Three settings: the language messages are translated into, what to do with a message in
//! another language (ask, translate at once, never), and the languages that are never translated.

use super::*;
use teams_proto::translate::{self, Language, Mode, Settings, language_code};

/// What Teams has: the settings and the languages the translator knows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translation {
    pub settings: Settings,
    pub languages: Vec<Language>,
}

impl Translation {
    /// The name of a language given as the service's tag or a locale; the code when it is not a
    /// language the translator lists.
    pub fn name_of(&self, code: &str) -> String {
        let wanted = language_code(code);
        self.languages
            .iter()
            .find(|l| language_code(&l.code) == wanted)
            .map_or_else(|| code.to_owned(), |l| l.name.clone())
    }

    fn language_named(&self, name: &str) -> Option<&Language> {
        self.languages.iter().find(|l| l.name == name)
    }
}

/// What the section shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranslationRows {
    /// The language messages are translated into, by name; empty for the Teams display language.
    pub target: String,
    /// `ask`, `auto` or `never`.
    pub mode: &'static str,
    /// Every language the translator lists, by name.
    pub languages: Vec<String>,
    /// The languages that are never translated: `(code, name)`.
    pub never: Vec<(String, String)>,
}

pub fn translation_rows(t: &Translation) -> TranslationRows {
    let s = &t.settings;
    let target = match (&s.target_language, &s.display_language) {
        (Some(target), display) if display.as_ref() != Some(target) => t.name_of(target),
        _ => String::new(),
    };
    let mut languages: Vec<String> = t.languages.iter().map(|l| l.name.clone()).collect();
    languages.sort();
    languages.dedup();
    TranslationRows {
        target,
        mode: match s.effective_mode() {
            Mode::Suggest => "ask",
            Mode::Always => "auto",
            Mode::Never => "never",
        },
        languages,
        never: s
            .known_languages
            .iter()
            .map(|code| (code.clone(), t.name_of(code)))
            .collect(),
    }
}

/// The write one change makes, `None` when there is nothing to write: an unknown command or
/// language, or a target "Default" with no display language to put back. Commands (as the page
/// sends them): `translate-target` (a language name, empty for the default), `translate-mode`
/// (`ask`, `auto`, `never`), `translate-never-add` (a language name) and `translate-never-remove`
/// (a language code).
pub fn translation_write(
    middle_tier: &str,
    t: &Translation,
    command: &str,
    arg: &str,
) -> Option<PlannedRequest> {
    let s = &t.settings;
    let patch = match command {
        "translate-target" if arg.is_empty() => {
            translate::target_patch(s.display_language.as_deref()?)
        }
        "translate-target" => translate::target_patch(&t.language_named(arg)?.code),
        "translate-mode" => translate::behavior_patch(
            &s.preferences,
            match arg {
                "ask" => Mode::Suggest,
                "auto" => Mode::Always,
                "never" => Mode::Never,
                _ => return None,
            },
        ),
        "translate-never-add" => {
            let code = &t.language_named(arg)?.code;
            translate::authoring_patch(&s.with_never_translate(code))
        }
        "translate-never-remove" => translate::authoring_patch(&s.without_never_translate(arg)),
        _ => return None,
    };
    Some(translate::write_request(middle_tier, patch))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MT: &str = "https://mt.example/api/mt/emea";

    fn lang(code: &str, name: &str) -> Language {
        Language {
            code: code.into(),
            name: name.into(),
        }
    }

    fn account() -> Translation {
        Translation {
            settings: translate::parse_settings(&json!({
                "defaultDisplayLanguage": {"locale": "en-US"},
                "defaultTranslationLanguage": {"locale": "ar-EG"},
                "translationPreferences": {"translationBehavior": "Yes", "kept": true},
                "authoringLanguages": [{"locale": "en-US"}, {"locale": "de-DE"}],
            })),
            languages: vec![
                lang("fr", "French"),
                lang("ar", "Arabic"),
                lang("en", "English"),
                lang("de", "German"),
            ],
        }
    }

    #[test]
    fn the_rows_name_what_teams_has() {
        let r = translation_rows(&account());
        assert_eq!(r.target, "Arabic");
        assert_eq!(r.mode, "auto");
        assert_eq!(r.languages, ["Arabic", "English", "French", "German"]);
        assert_eq!(
            r.never,
            [
                ("en".into(), "English".into()),
                ("de".into(), "German".into())
            ]
        );
    }

    #[test]
    fn a_target_that_is_the_display_language_shows_as_the_default() {
        let mut t = account();
        t.settings.target_language = Some("en".into());
        assert_eq!(translation_rows(&t).target, "");
        t.settings.target_language = None;
        assert_eq!(translation_rows(&t).target, "");
    }

    #[test]
    fn an_account_that_never_chose_asks_and_a_language_the_list_lacks_keeps_its_code() {
        let t = Translation {
            settings: translate::parse_settings(&json!({"authoringLanguages": [{"locale": "xx"}]})),
            languages: Vec::new(),
        };
        let r = translation_rows(&t);
        assert_eq!(r.mode, "ask");
        assert_eq!(r.never, [("xx".into(), "xx".into())]);
    }

    fn body(command: &str, arg: &str) -> serde_json::Value {
        let r = translation_write(MT, &account(), command, arg).unwrap();
        assert_eq!(r.method, reqwest::Method::PATCH);
        assert_eq!(r.url, format!("{MT}/beta/users/languageAccountSettings"));
        r.body.unwrap()
    }

    #[test]
    fn the_target_is_written_by_the_languages_code() {
        assert_eq!(
            body("translate-target", "French"),
            json!({"defaultTranslationLanguage": {"locale": "fr"}})
        );
        // "Default" puts the Teams display language back.
        assert_eq!(
            body("translate-target", ""),
            json!({"defaultTranslationLanguage": {"locale": "en"}})
        );
        assert!(translation_write(MT, &account(), "translate-target", "Klingon").is_none());
    }

    #[test]
    fn the_mode_is_written_with_the_other_preferences() {
        assert_eq!(
            body("translate-mode", "never"),
            json!({"translationPreferences": {"translationBehavior": "No", "kept": true}})
        );
        assert_eq!(
            body("translate-mode", "ask")["translationPreferences"]["translationBehavior"],
            "Ask"
        );
        assert!(translation_write(MT, &account(), "translate-mode", "sometimes").is_none());
    }

    #[test]
    fn the_never_list_is_written_whole() {
        assert_eq!(
            body("translate-never-add", "French"),
            json!({"authoringLanguages": [{"locale": "en-US"}, {"locale": "de-DE"}, {"locale": "fr"}]})
        );
        assert_eq!(
            body("translate-never-remove", "de"),
            json!({"authoringLanguages": [{"locale": "en-US"}]})
        );
        assert!(translation_write(MT, &account(), "translate-never-add", "Klingon").is_none());
        assert!(translation_write(MT, &account(), "bogus", "").is_none());
    }
}
