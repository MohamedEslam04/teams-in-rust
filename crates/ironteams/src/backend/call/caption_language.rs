//! Live captions' languages (More › Language and speech, while captions are on), as Teams has
//! them:
//! - **Spoken language**: the meeting's, one for everyone, which the recorder bot recognises
//!   speech in. Teams lets the organizer, whoever started the transcription, or anyone while the
//!   meeting is not transcribed change it (its `canChangeMeetingSpokenLanguage`).
//! - **Translate captions to**: our own captions translated (Teams Premium; the service may
//!   refuse it).
//!
//! The lists are the Teams web client's own (its calling settings `spokenLanguages` and
//! `subtitleLanguages`, read from its cached bundle; facts only), with English names. The choice
//! is remembered in `call-captions.json` in the config dir and goes with the next captions start.
//! The wire side is `calling::signaling::recorder` (`LanguageCommand`).

use super::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FILE: &str = "call-captions.json";

/// The meeting spoken languages Teams offers (BCP 47, lowercase), sorted by name.
pub const SPOKEN: &[(&str, &str)] = &[
    ("sq-al", "Albanian"),
    ("ar-sa", "Arabic (Saudi Arabia)"),
    ("ar-ae", "Arabic (United Arab Emirates)"),
    ("bg-bg", "Bulgarian"),
    ("ca-es", "Catalan"),
    ("zh-hk", "Chinese (Cantonese, Traditional)"),
    ("zh-cn", "Chinese (Simplified, China)"),
    ("zh-tw", "Chinese (Traditional, Taiwan)"),
    ("hr-hr", "Croatian"),
    ("cs-cz", "Czech"),
    ("da-dk", "Danish"),
    ("nl-be", "Dutch (Belgium)"),
    ("nl-nl", "Dutch (Netherlands)"),
    ("en-au", "English (Australia)"),
    ("en-ca", "English (Canada)"),
    ("en-in", "English (India)"),
    ("en-nz", "English (New Zealand)"),
    ("en-gb", "English (United Kingdom)"),
    ("en-us", "English (United States)"),
    ("et-ee", "Estonian"),
    ("fil-ph", "Filipino"),
    ("fi-fi", "Finnish"),
    ("fr-ca", "French (Canada)"),
    ("fr-fr", "French (France)"),
    ("de-de", "German (Germany)"),
    ("de-ch", "German (Switzerland)"),
    ("el-gr", "Greek"),
    ("he-il", "Hebrew"),
    ("hi-in", "Hindi"),
    ("hu-hu", "Hungarian"),
    ("is-is", "Icelandic"),
    ("id-id", "Indonesian"),
    ("it-it", "Italian"),
    ("ja-jp", "Japanese"),
    ("kk-kz", "Kazakh"),
    ("ko-kr", "Korean"),
    ("lv-lv", "Latvian"),
    ("lt-lt", "Lithuanian"),
    ("ms-my", "Malay"),
    ("mt-mt", "Maltese"),
    ("nb-no", "Norwegian (Bokmål)"),
    ("pl-pl", "Polish"),
    ("pt-br", "Portuguese (Brazil)"),
    ("pt-pt", "Portuguese (Portugal)"),
    ("ro-ro", "Romanian"),
    ("ru-ru", "Russian"),
    ("sr-rs", "Serbian"),
    ("sk-sk", "Slovak"),
    ("sl-si", "Slovenian"),
    ("es-mx", "Spanish (Mexico)"),
    ("es-es", "Spanish (Spain)"),
    ("sv-se", "Swedish"),
    ("th-th", "Thai"),
    ("tr-tr", "Turkish"),
    ("uk-ua", "Ukrainian"),
    ("vi-vn", "Vietnamese"),
    ("cy-gb", "Welsh"),
];

/// The languages Teams translates captions to (its subtitle codes), sorted by name.
pub const TRANSLATIONS: &[(&str, &str)] = &[
    ("ar", "Arabic"),
    ("zh-Hans", "Chinese (Simplified)"),
    ("zh-Hant", "Chinese (Traditional)"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("en", "English"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("fr-ca", "French (Canada)"),
    ("de", "German"),
    ("el", "Greek"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hu", "Hungarian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("nb", "Norwegian"),
    ("pl", "Polish"),
    ("pt", "Portuguese (Brazil)"),
    ("pt-pt", "Portuguese (Portugal)"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sk", "Slovak"),
    ("es", "Spanish"),
    ("sv", "Swedish"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("vi", "Vietnamese"),
];

/// The first row of the translation picker.
pub const NO_TRANSLATION: &str = "Don't translate";

pub const NOT_ALLOWED: &str = "While the meeting is transcribed, only the organizer or whoever \
     started the transcription can change its spoken language.";

/// What the user chose, kept for the next captions start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptionPrefs {
    /// A code of [`SPOKEN`]; empty: the meeting's own (the service's default).
    pub spoken_language: String,
    /// A code of [`TRANSLATIONS`]; empty: no translation.
    pub translation: String,
}

impl CaptionPrefs {
    /// From `dir` (the config dir); defaults when the file is missing or broken, and an unknown
    /// code is dropped.
    pub fn load(dir: &Path) -> Self {
        let mut p: CaptionPrefs = crate::backend::settings::read_json(&dir.join(FILE));
        if spoken_index(&p.spoken_language).is_none() {
            p.spoken_language.clear();
        }
        if translation_index(&p.translation) == 0 {
            p.translation.clear();
        }
        p
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        Ok(crate::backend::settings::write_json(
            &dir.join(FILE),
            &serde_json::to_value(self)?,
        )?)
    }

    /// The saved choice, from the config dir (none in tests).
    pub(super) fn saved() -> Self {
        #[cfg(not(test))]
        if let Ok(p) = session::Paths::new() {
            return Self::load(&p.config_dir);
        }
        Self::default()
    }

    /// Keeps the choice in the config dir (not in tests).
    fn keep(&self) {
        #[cfg(not(test))]
        if let Ok(p) = session::Paths::new()
            && let Err(e) = self.save(&p.config_dir)
        {
            tracing::warn!(%e, "captions: language choice not saved");
        }
    }
}

/// Where `code` is in [`SPOKEN`] (any case).
pub fn spoken_index(code: &str) -> Option<usize> {
    SPOKEN
        .iter()
        .position(|(c, _)| c.eq_ignore_ascii_case(code))
}

/// The spoken language picked at `i`.
pub fn spoken_code(i: usize) -> Option<&'static str> {
    SPOKEN.get(i).map(|(c, _)| *c)
}

/// The name of a spoken language; the code itself when Teams' list does not have it.
pub fn spoken_name(code: &str) -> String {
    spoken_index(code).map_or_else(|| code.to_owned(), |i| SPOKEN[i].1.to_owned())
}

/// The translation picker's row of `code`: 0 is "Don't translate" (also for an unknown code).
pub fn translation_index(code: &str) -> usize {
    TRANSLATIONS
        .iter()
        .position(|(c, _)| c.eq_ignore_ascii_case(code))
        .map_or(0, |i| i + 1)
}

/// The translation picked at row `i`: `Some(None)` for "Don't translate", `None` past the list.
pub fn translation_code(i: usize) -> Option<Option<&'static str>> {
    match i {
        0 => Some(None),
        i => TRANSLATIONS.get(i - 1).map(|(c, _)| Some(*c)),
    }
}

/// The spoken languages' names, in picker order.
pub fn spoken_names() -> Vec<String> {
    SPOKEN.iter().map(|(_, n)| (*n).to_owned()).collect()
}

/// The translation picker's rows: "Don't translate", then the languages.
pub fn translation_names() -> Vec<String> {
    std::iter::once(NO_TRANSLATION)
        .chain(TRANSLATIONS.iter().map(|(_, n)| *n))
        .map(str::to_owned)
        .collect()
}

/// What the captions strip says about its languages: the spoken one (empty when unknown), and
/// the translation when there is one.
pub fn label(spoken: &str, translation: &str) -> String {
    let spoken = (!spoken.is_empty()).then(|| spoken_name(spoken));
    let translated = TRANSLATIONS
        .iter()
        .find(|(c, _)| c.eq_ignore_ascii_case(translation))
        .map(|(_, n)| *n);
    match (spoken, translated) {
        (Some(s), Some(t)) => format!("Spoken language: {s} · Translated to {t}"),
        (Some(s), None) => format!("Spoken language: {s}"),
        (None, Some(t)) => format!("Translated to {t}"),
        (None, None) => String::new(),
    }
}

/// Teams' rule for changing the meeting's spoken language: anyone while it is not transcribed,
/// else its organizer or whoever started the transcription.
pub fn may_change_spoken(transcribing: bool, organizer: bool, started_transcription: bool) -> bool {
    !transcribing || organizer || started_transcription
}

impl CallModel {
    /// The spoken language the captions run in: the meeting's as the bot says, else our choice.
    pub(super) fn caption_language(&self) -> &str {
        if self.meeting_language.is_empty() {
            &self.caption_prefs.spoken_language
        } else {
            &self.meeting_language
        }
    }

    /// We may change the meeting's spoken language now ([`may_change_spoken`]).
    pub(super) fn may_change_spoken(&self) -> bool {
        let organizer = Moderate::EndForAll.allowed(self.meeting_role());
        may_change_spoken(self.transcribing, organizer, self.started_transcription)
    }

    /// "Spoken language" picked `code` while captions are on: kept, and the control that sends
    /// it. Refused (the error says why) when Teams' rule does not allow it; nothing when it is
    /// the language already.
    pub(super) fn pick_caption_language(&mut self, code: &str) -> Option<Control> {
        if !self.phase.active() || !self.captions || self.caption_language() == code {
            return None;
        }
        if !self.may_change_spoken() {
            self.error = NOT_ALLOWED.into();
            return None;
        }
        self.caption_prefs.spoken_language = code.to_owned();
        self.caption_prefs.keep();
        tracing::info!(language = code, "captions: spoken language set");
        Some(Control::CaptionLanguage {
            code: code.to_owned(),
            apply: true,
        })
    }

    /// "Translate captions to" picked `code` (`None`: off): kept, and the control that sends it
    /// while captions are on.
    pub(super) fn pick_caption_translation(&mut self, code: Option<&str>) -> Option<Control> {
        let code = code.unwrap_or_default();
        if self.caption_prefs.translation == code {
            return None;
        }
        self.caption_prefs.translation = code.to_owned();
        self.caption_prefs.keep();
        tracing::info!(
            language = if code.is_empty() { "off" } else { code },
            "captions: translation set"
        );
        (self.phase.active() && self.captions)
            .then(|| Control::CaptionTranslation((!code.is_empty()).then(|| code.to_owned())))
    }

    /// What goes to the bot before our captions start: the spoken language for its invitation
    /// (not sent as a change: the meeting may already run in another), and our translation.
    pub(super) fn caption_language_controls(&self) -> Vec<Control> {
        let mut out = vec![Control::CaptionLanguage {
            code: self.caption_prefs.spoken_language.clone(),
            apply: false,
        }];
        if !self.caption_prefs.translation.is_empty() {
            out.push(Control::CaptionTranslation(Some(
                self.caption_prefs.translation.clone(),
            )));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_are_sorted_by_name_with_unique_codes() {
        for list in [SPOKEN, TRANSLATIONS] {
            assert!(list.windows(2).all(|w| w[0].1 < w[1].1), "sorted by name");
            let mut codes: Vec<&str> = list.iter().map(|(c, _)| *c).collect();
            codes.sort_unstable();
            codes.dedup();
            assert_eq!(codes.len(), list.len(), "unique codes");
        }
        assert_eq!(SPOKEN.len(), 57);
        assert_eq!(TRANSLATIONS.len(), 31);
        assert!(SPOKEN.iter().all(|(c, _)| *c == c.to_lowercase()));
    }

    #[test]
    fn a_spoken_language_maps_both_ways_and_unknown_codes_show_as_is() {
        let i = spoken_index("AR-SA").unwrap();
        assert_eq!(spoken_code(i), Some("ar-sa"));
        assert_eq!(spoken_name("ar-sa"), "Arabic (Saudi Arabia)");
        assert_eq!(spoken_name("xx-yy"), "xx-yy");
        assert_eq!(spoken_index(""), None);
        assert_eq!(spoken_code(SPOKEN.len()), None);
        assert_eq!(spoken_names().len(), SPOKEN.len());
    }

    #[test]
    fn the_translation_picker_starts_with_off() {
        assert_eq!(translation_index(""), 0);
        assert_eq!(translation_index("nope"), 0);
        let fr = translation_index("fr");
        assert_eq!(translation_code(fr), Some(Some("fr")));
        assert_eq!(translation_code(0), Some(None));
        assert_eq!(translation_code(TRANSLATIONS.len() + 1), None);
        let names = translation_names();
        assert_eq!(names[0], NO_TRANSLATION);
        assert_eq!(names[fr], "French");
    }

    #[test]
    fn the_strip_names_the_spoken_language_and_the_translation() {
        assert_eq!(label("", ""), "");
        assert_eq!(label("ar-sa", ""), "Spoken language: Arabic (Saudi Arabia)");
        assert_eq!(
            label("en-us", "fr"),
            "Spoken language: English (United States) · Translated to French"
        );
        assert_eq!(label("", "zh-Hans"), "Translated to Chinese (Simplified)");
    }

    #[test]
    fn only_the_organizer_or_the_transcriber_may_change_a_transcribed_meetings_language() {
        assert!(may_change_spoken(false, false, false));
        assert!(!may_change_spoken(true, false, false));
        assert!(may_change_spoken(true, true, false));
        assert!(may_change_spoken(true, false, true));
    }

    fn connected() -> CallModel {
        CallModel {
            phase: Phase::Connected,
            captions: true,
            ..Default::default()
        }
    }

    #[test]
    fn picking_the_spoken_language_follows_teams_rule_and_shows_the_meetings() {
        let mut m = connected();
        assert_eq!(
            m.pick_caption_language("ar-sa"),
            Some(Control::CaptionLanguage {
                code: "ar-sa".into(),
                apply: true
            })
        );
        assert_eq!(m.caption_language(), "ar-sa");
        assert_eq!(m.pick_caption_language("ar-sa"), None, "already that one");
        // The bot's own word wins for what is shown.
        m.meeting_language = "en-us".into();
        assert_eq!(m.caption_language(), "en-us");
        m.transcribing = true;
        assert_eq!(m.pick_caption_language("fr-fr"), None);
        assert_eq!(m.error, NOT_ALLOWED);
        m.started_transcription = true;
        assert!(m.pick_caption_language("fr-fr").is_some(), "we started it");
        m.captions = false;
        assert_eq!(m.pick_caption_language("de-de"), None, "captions are off");
    }

    #[test]
    fn a_translation_is_kept_and_goes_before_the_next_captions_start() {
        let mut m = CallModel::default();
        assert_eq!(m.pick_caption_translation(Some("fr")), None, "no call");
        assert_eq!(
            m.caption_language_controls(),
            [
                Control::CaptionLanguage {
                    code: String::new(),
                    apply: false
                },
                Control::CaptionTranslation(Some("fr".into())),
            ]
        );
        let mut m = CallModel {
            caption_prefs: m.caption_prefs,
            ..connected()
        };
        assert_eq!(m.pick_caption_translation(Some("fr")), None, "unchanged");
        assert_eq!(
            m.pick_caption_translation(None),
            Some(Control::CaptionTranslation(None))
        );
        assert_eq!(m.caption_language_controls().len(), 1, "no translation");
    }

    #[test]
    fn the_choice_is_kept_in_the_config_dir_and_bad_codes_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(CaptionPrefs::load(dir.path()), CaptionPrefs::default());
        let p = CaptionPrefs {
            spoken_language: "ar-sa".into(),
            translation: "fr".into(),
        };
        p.save(dir.path()).unwrap();
        assert_eq!(CaptionPrefs::load(dir.path()), p);
        std::fs::write(
            dir.path().join(FILE),
            r#"{"spoken_language": "xx", "translation": "yy"}"#,
        )
        .unwrap();
        assert_eq!(CaptionPrefs::load(dir.path()), CaptionPrefs::default());
    }
}
