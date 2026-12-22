use super::*;

/// Where files open (X1.6): the files IronTeams's viewer can show, and Word, Excel and
/// PowerPoint files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenFilesIn {
    Browser,
    Desktop,
    /// IronTeams's own viewer: how Office files opened before there was a choice. Saved as
    /// `kelma` before the rename, still read.
    #[default]
    #[serde(alias = "kelma")]
    IronTeams,
}

impl OpenFilesIn {
    pub fn slug(self) -> &'static str {
        match self {
            OpenFilesIn::Browser => "browser",
            OpenFilesIn::Desktop => "desktop",
            OpenFilesIn::IronTeams => "ironteams",
        }
    }

    pub fn from_slug(s: &str) -> Option<OpenFilesIn> {
        [
            OpenFilesIn::Browser,
            OpenFilesIn::Desktop,
            OpenFilesIn::IronTeams,
        ]
        .into_iter()
        .find(|o| o.slug() == s)
    }
}

/// Files and links preferences, in `files.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesPrefs {
    /// "Open files in" (the name is from when it only covered Office files; kept so saved
    /// choices still read).
    pub open_office_in: OpenFilesIn,
}

/// The saved "Open files in" choice, read from `files.json` in the config dir. The file is
/// tiny, so the open path reads it each time instead of keeping a copy that could go stale.
pub fn files_prefs() -> FilesPrefs {
    session::Paths::new()
        .map(|p| read_json(&p.config_dir.join(FILES_FILE)))
        .unwrap_or_default()
}

/// Calls preferences, in `calls.json`. `Default` is written by hand: the desktop call window is
/// on until switched off, also for a file saved before it existed (`serde(default)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallsPrefs {
    /// "Ask about call quality after calls".
    pub ask_feedback: call_feedback::Ask,
    /// The sound of an incoming call. A file saved without one gets the Default.
    pub ringtone: super::super::ringtone::RingtoneChoice,
    /// The sound file of the "Custom" ringtone.
    pub ringtone_file: Option<String>,
    /// "Keyboard shortcut to unmute": hold Ctrl+Space to talk while muted in a call. Off until
    /// switched on.
    pub push_to_talk: bool,
    /// "Ask me to confirm when I leave a meeting": Leave in a meeting asks once more. Off until
    /// switched on, as in Teams.
    pub confirm_leave: bool,
    /// "Show the call above other apps when you leave IronTeams": the
    /// desktop call window (`ui/desktop_call.rs`). On until switched off.
    pub desktop_window: bool,
    /// Where the user dragged that window to. `None` until then: it opens top right.
    pub desktop_window_place: Option<CallWindowPlace>,
}

/// A place of the desktop call window: its top-left corner in physical pixels of the whole
/// desktop, and the name of the monitor it lies on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallWindowPlace {
    pub monitor: String,
    pub x: i32,
    pub y: i32,
}

impl CallWindowPlace {
    /// The argument of the `desktop-call-place` command: "x y monitor". The name comes last: it
    /// may hold spaces.
    pub fn to_arg(&self) -> String {
        format!("{} {} {}", self.x, self.y, self.monitor)
    }

    /// Reads [`Self::to_arg`] back.
    pub fn from_arg(arg: &str) -> Option<Self> {
        let mut parts = arg.splitn(3, ' ');
        let x = parts.next()?.parse().ok()?;
        let y = parts.next()?.parse().ok()?;
        Some(CallWindowPlace {
            monitor: parts.next()?.to_string(),
            x,
            y,
        })
    }
}

impl Default for CallsPrefs {
    fn default() -> Self {
        CallsPrefs {
            ask_feedback: Default::default(),
            ringtone: Default::default(),
            ringtone_file: None,
            push_to_talk: false,
            confirm_leave: false,
            desktop_window: true,
            desktop_window_place: None,
        }
    }
}

/// The saved calls preferences, read from `calls.json` (the ringing path reads it each time, so
/// a change in Settings applies to the next call).
pub fn calls_prefs() -> CallsPrefs {
    session::Paths::new()
        .map(|p| read_json(&p.config_dir.join(CALLS_FILE)))
        .unwrap_or_default()
}

pub(super) static LINK_PREVIEWS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

/// Whether messages show a card for their links (Settings › Chats › Link previews).
pub fn link_previews() -> bool {
    LINK_PREVIEWS.load(Ordering::Relaxed)
}

/// Applies the saved choice to the message renderer.
pub fn set_link_previews(on: bool) {
    LINK_PREVIEWS.store(on, Ordering::Relaxed);
}

/// A save not on disk yet is what the file holds (`appearance::deferred`).
pub(crate) fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    appearance::deferred::read_file(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Writes JSON atomically (temp file in the same directory, fsynced, then rename); in the app on
/// the writer thread, so Settings never waits for the disk (`appearance::deferred`, issue #287).
pub(crate) fn write_json(path: &Path, value: &serde_json::Value) -> std::io::Result<()> {
    let mut body = serde_json::to_vec_pretty(value)?;
    body.push(b'\n');
    appearance::deferred::write_file(path, body)
}

/// Every local preference, loaded from and saved to one config directory.
#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub dir: PathBuf,
    pub appearance: AppearancePrefs,
    pub general: GeneralPrefs,
    pub a11y: AccessibilityPrefs,
    pub rail: appearance::RailPrefs,
    pub devices: DevicePrefs,
    pub files: FilesPrefs,
    pub calls: CallsPrefs,
    /// `prayer.json`: Settings › General › Prayer times.
    pub prayer: super::super::prayer::PrayerPrefs,
    pub sounds: super::super::sounds::SoundPrefs,
    pub grants: Grants,
    /// `themes.json`: the theme choice, the account and call themes, the fonts and the custom
    /// themes.
    pub themes: appearance::ThemesFile,
    /// `styles.json`: the style choice and the custom styles of the Look section, which `look()`
    /// resolves.
    pub styles: appearance::StylesFile,
    /// A style being tried for a few seconds. Never saved: `save_styles` writes `styles` only,
    /// so a restart during a trial starts with the saved style.
    pub style_trial: Option<appearance::StyleChoice>,
}

/// Reads `themes.json` from `dir`, logging once what the loader had to drop.
fn load_themes(dir: &Path) -> appearance::ThemesFile {
    let (themes, note) =
        appearance::ThemesFile::load_from(&dir.join(appearance::themes::FILE_NAME));
    if note.skipped > 0 || note.renamed_bad {
        tracing::warn!(
            skipped = note.skipped,
            renamed_bad = note.renamed_bad,
            "settings: themes.json had entries that could not be read"
        );
    }
    themes
}

/// Reads `styles.json` from `dir`, logging once what the loader had to drop.
fn load_styles(dir: &Path) -> appearance::StylesFile {
    let (styles, note) =
        appearance::StylesFile::load_from(&dir.join(appearance::styles_file::FILE_NAME));
    if note.skipped > 0 || note.renamed_bad {
        tracing::warn!(
            skipped = note.skipped,
            renamed_bad = note.renamed_bad,
            "settings: styles.json had entries that could not be read"
        );
    }
    styles
}

/// "Reset look" on the files in `dir`, before any window opens (`--reset-look`): Classic with no
/// changes in `styles.json`. Custom styles stay.
pub fn reset_look_files(dir: &Path) -> anyhow::Result<()> {
    let mut local = Local::load(dir);
    local.styles.reset();
    local.save_styles()
}

/// "Reset theme" on the files in `dir`, before any window opens (`--reset-theme`): the default
/// choice, no theme for `account`, the call theme as the app's and no fonts, in `themes.json`;
/// `appearance.json`'s old theme field follows the default choice. Custom themes stay.
pub fn reset_theme_files(dir: &Path, account: Option<&str>) -> anyhow::Result<()> {
    let mut local = Local::load(dir);
    local.themes.reset(account);
    local.save_themes()
}

impl Local {
    /// Loads everything from `dir` (the app config dir). Missing or broken files give defaults.
    pub fn load(dir: &Path) -> Local {
        let grants_path = dir.join(PERMISSIONS_FILE);
        let perms: serde_json::Value = if grants_path.exists() {
            read_json(&grants_path)
        } else {
            read_json(&dir.join(LEGACY_PERMISSIONS_FILE))
        };
        Local {
            dir: dir.to_path_buf(),
            appearance: AppearancePrefs::load_from(&dir.join(appearance::prefs::FILE_NAME)),
            general: GeneralPrefs::load_from(&dir.join(appearance::general::FILE_NAME)),
            a11y: AccessibilityPrefs::load_from(&dir.join(appearance::accessibility::FILE_NAME)),
            rail: appearance::RailPrefs::load_from(&dir.join(appearance::rail::FILE_NAME)),
            devices: read_json(&dir.join(DEVICES_FILE)),
            files: read_json(&dir.join(FILES_FILE)),
            calls: read_json(&dir.join(CALLS_FILE)),
            prayer: read_json(&dir.join(super::super::prayer::FILE)),
            sounds: read_json(&dir.join(super::super::sounds::SOUNDS_FILE)),
            grants: Grants::from_json(&perms),
            themes: load_themes(dir),
            styles: load_styles(dir),
            style_trial: None,
        }
    }

    /// The app's theme choice: `themes.json`'s, or the old `appearance.json` theme before one was
    /// picked.
    pub fn theme_choice(&self) -> appearance::ThemeChoice {
        self.themes
            .choice
            .clone()
            .unwrap_or_else(|| appearance::themes::choice_from_legacy(self.appearance.theme))
    }

    /// Saves `themes.json`, then `appearance.json` with its old theme field written from the kind
    /// of the app choice, so a build without themes still opens light or dark as it should.
    pub fn save_themes(&mut self) -> anyhow::Result<()> {
        self.themes
            .save_to(&self.dir.join(appearance::themes::FILE_NAME))?;
        self.appearance.theme =
            appearance::themes::legacy_theme(&self.theme_choice(), &self.themes);
        self.save_appearance()
    }

    /// Saves `styles.json`, then writes the saved style's message style back to
    /// `appearance.json` when it differs from the one there, so an older build shows the same
    /// messages. The style owns the message style; the trial is never written.
    pub fn save_styles(&mut self) -> anyhow::Result<()> {
        self.styles
            .save_to(&self.dir.join(appearance::styles_file::FILE_NAME))?;
        let (def, changes) =
            appearance::pick_style(&self.styles, None, &self.appearance, &mut Vec::new());
        let legacy = appearance::styles_file::to_legacy(changes.apply(def).choices.messages);
        if legacy == self.appearance.message_style {
            return Ok(());
        }
        self.appearance.message_style = legacy;
        self.save_appearance()
    }

    pub fn save_appearance(&self) -> anyhow::Result<()> {
        Ok(self
            .appearance
            .save_to(&self.dir.join(appearance::prefs::FILE_NAME))?)
    }

    pub fn save_general(&self) -> anyhow::Result<()> {
        // Focus mode can be switched from the tray; this copy of the preferences may be older.
        let mut general = self.general.clone();
        if let Some(until) = crate::support::quiet::focus_override() {
            general.focus_until_ms = until;
        }
        // The browser is chosen from a banner, not from Settings: the file is the truth.
        let path = self.dir.join(appearance::general::FILE_NAME);
        let on_disk = appearance::GeneralPrefs::load_from(&path);
        general.browser_path = on_disk.browser_path;
        // The speech-to-text engine choice is the engine's (`backend/speech_key.rs`): the file is
        // the truth for it too, so this copy never undoes it.
        general.stt_engine = on_disk.stt_engine;
        general.elevenlabs_host = on_disk.elevenlabs_host;
        general.elevenlabs_notice = on_disk.elevenlabs_notice;
        // The crash reports notice writes when it was shown; the switch is Settings'.
        general.crash_notice = on_disk.crash_notice;
        Ok(general.save_to(&path)?)
    }

    pub fn save_a11y(&self) -> anyhow::Result<()> {
        Ok(self
            .a11y
            .save_to(&self.dir.join(appearance::accessibility::FILE_NAME))?)
    }

    pub fn save_rail(&self) -> anyhow::Result<()> {
        Ok(self
            .rail
            .save_to(&self.dir.join(appearance::rail::FILE_NAME))?)
    }

    pub fn save_devices(&self) -> anyhow::Result<()> {
        Ok(write_json(
            &self.dir.join(DEVICES_FILE),
            &serde_json::to_value(&self.devices)?,
        )?)
    }

    pub fn save_files(&self) -> anyhow::Result<()> {
        Ok(write_json(
            &self.dir.join(FILES_FILE),
            &serde_json::to_value(self.files)?,
        )?)
    }

    pub fn save_calls(&self) -> anyhow::Result<()> {
        Ok(write_json(
            &self.dir.join(CALLS_FILE),
            &serde_json::to_value(&self.calls)?,
        )?)
    }

    pub fn save_prayer(&self) -> anyhow::Result<()> {
        Ok(write_json(
            &self.dir.join(super::super::prayer::FILE),
            &serde_json::to_value(&self.prayer)?,
        )?)
    }

    pub fn save_sounds(&self) -> anyhow::Result<()> {
        Ok(write_json(
            &self.dir.join(super::super::sounds::SOUNDS_FILE),
            &serde_json::to_value(&self.sounds)?,
        )?)
    }

    pub fn save_grants(&self) -> anyhow::Result<()> {
        Ok(write_json(
            &self.dir.join(PERMISSIONS_FILE),
            &self.grants.to_json(),
        )?)
    }

    /// Changes one grant and saves. Reads `app-grants.json` again first, so a switch the Store
    /// saved since Settings loaded the file is kept (both write the whole file).
    pub fn set_grant(
        &mut self,
        app_id: &str,
        p: DevicePermission,
        allowed: bool,
    ) -> anyhow::Result<()> {
        let path = self.dir.join(PERMISSIONS_FILE);
        if path.exists() {
            let v: serde_json::Value = read_json(&path);
            if !v.is_null() {
                self.grants = Grants::from_json(&v);
            }
        }
        self.grants.set(app_id, p, allowed);
        self.save_grants()
    }
}

#[cfg(test)]
mod crash_prefs_tests {
    use super::*;

    #[test]
    fn a_settings_save_keeps_the_crash_notice_and_saves_the_switch() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Settings loaded its copy before the notice was shown.
        let mut stale = Local::load(dir);
        assert!(stale.general.crash_reports, "on for a fresh home");
        assert_eq!(stale.general.crash_notice, 0);
        // The notice then wrote that it was shown.
        let mut shown = Local::load(dir).general;
        shown.crash_notice = 1;
        shown
            .save_to(&dir.join(appearance::general::FILE_NAME))
            .unwrap();
        // Turning the switch off from the stale copy keeps the notice as shown.
        stale.general.crash_reports = false;
        stale.save_general().unwrap();
        let saved = Local::load(dir).general;
        assert!(!saved.crash_reports, "the switch is Settings'");
        assert_eq!(saved.crash_notice, 1);
    }
}
