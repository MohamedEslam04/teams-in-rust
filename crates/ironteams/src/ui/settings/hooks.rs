use super::*;
use crate::backend::reports::crash;

/// Plays the test sound on an output (`None`: the default one), telling the meter the loudest
/// sample (0 to 1) of each buffer handed to the device, on the audio thread.
pub type PlaySound = Arc<dyn Fn(Option<String>, SpeakerMeter) -> Result<(), String> + Send + Sync>;

/// What the speaker's level bar hears while the test sound plays.
pub type SpeakerMeter = Box<dyn FnMut(f32) + Send>;

/// Puts text on the clipboard.
pub type CopyText = Box<dyn Fn(&str) -> Result<(), String>>;

/// Turns the autostart entry on or off, and says whether it is on.
pub struct Autostart {
    pub set: Box<dyn Fn(bool) -> Result<(), String>>,
    pub get: Box<dyn Fn() -> bool>,
}

impl Autostart {
    /// The desktop autostart entry (`tray::autostart`), in `$XDG_CONFIG_HOME/autostart`, or under
    /// `config_home` when given (tests). IronTeams starts with `--hidden` from it, which
    /// keeps the window in the tray when "Open in the background" is on.
    pub fn desktop(config_home: Option<std::path::PathBuf>) -> Autostart {
        let home = config_home.clone();
        Autostart {
            set: Box::new(move |on| {
                let exe = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.to_str().map(str::to_owned))
                    .unwrap_or_else(|| "IronTeams".into());
                let r = match (&home, on) {
                    (Some(h), true) => {
                        tray::autostart::enable_in(h, &exe, Some("--hidden")).map(|_| ())
                    }
                    (Some(h), false) => tray::autostart::disable_in(h),
                    (None, true) => tray::autostart::enable(&exe, Some("--hidden")).map(|_| ()),
                    (None, false) => tray::autostart::disable(),
                };
                r.map_err(|e| e.to_string())
            }),
            get: Box::new(move || match &config_home {
                Some(h) => tray::autostart::is_enabled_in(h),
                None => tray::autostart::is_enabled(),
            }),
        }
    }
}

/// Which sign-in "Add account" runs (Settings > Accounts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKind {
    /// A work or school account, with the device code.
    Work,
    /// A work or school account, in the browser (for an organization that refuses the code).
    WorkBrowser,
    /// A personal Microsoft account (Teams free), in the browser.
    Personal,
}

/// What a sign-in started by "Add account" reports, until it ends in `Added` or `Failed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddProgress {
    /// The code to enter at the address (the device code).
    Code {
        user_code: String,
        url: String,
    },
    /// The sign-in is in the browser; `url` opens the page again (empty: nothing to reopen).
    Browser {
        url: String,
    },
    /// Signed in: the account is being saved.
    Saving,
    /// The account is in the config with its token. `existed`: it was added before.
    Added {
        label: String,
        name: String,
        email: String,
        existed: bool,
    },
    Failed(String),
}

/// A running "Add account" sign-in: what it reports (read on the UI thread's timer) and how to
/// stop it.
pub struct AddSession {
    pub progress: std::sync::mpsc::Receiver<AddProgress>,
    pub cancel: Box<dyn Fn()>,
}

/// What Settings does outside the window. `system()` has the real ones; tests record calls.
pub struct Hooks {
    pub autostart: Autostart,
    pub test_notification: Box<dyn Fn()>,
    pub open_url: Box<dyn Fn(&str)>,
    /// Puts text on the clipboard (Copy theme).
    pub copy_text: CopyText,
    /// Quits this process; `main` then starts IronTeams again (`relaunch`).
    pub restart: Box<dyn Fn()>,
    /// The account switch: quits this process, and `main` starts IronTeams again on the
    /// account `label[@tenant]` (already written to the config), opening the Teams link given
    /// with it (a notification of that account was clicked).
    pub relaunch: Box<dyn Fn(String, Option<String>)>,
    /// Whether the window `key` (`relaunch::window_key`: `label`, or `label@tenant` in a guest
    /// organization) is open in an IronTeams window of its own (another process,
    /// `instance::is_held`).
    pub window_open: Box<dyn Fn(&str) -> bool>,
    /// "Open in new window": starts IronTeams for the account `label[@tenant]` in a window of its
    /// own (`relaunch::open_window`), leaving this one and the config's active account alone.
    pub open_window: Box<dyn Fn(String) -> Result<(), String>>,
    /// Brings the window `key` forward (`instance::activate`); false when it does not answer.
    pub focus_window: Box<dyn Fn(&str) -> bool>,
    /// Runs after the tokens were removed: the app closes.
    pub signed_out: Box<dyn Fn()>,
    pub report_problem: Arc<dyn Fn() -> Result<String, String> + Send + Sync>,
    pub enumerate: Arc<dyn Fn() -> DeviceLists + Send + Sync>,
    pub test_sound: PlaySound,
    /// The Play buttons of the message sound and the ringtone: what to play, which choice, and
    /// the sound file of a Custom one.
    pub play_sound: Box<dyn Fn(SoundKind, RingtoneChoice, Option<String>)>,
    /// The "Choose a file…" buttons: asks for a sound file (`None`: cancelled). Blocks until the
    /// user answers, so the app calls it on a thread of its own.
    pub pick_sound_file: Arc<dyn Fn() -> Option<std::path::PathBuf> + Send + Sync>,
    pub mic_level: OpenMic,
    /// Asks for the latest release (blocking, runs on a thread). Only called when the user has
    /// turned the update check on, in copies that cannot update themselves.
    pub check_update: Arc<dyn Fn() -> Result<Release, String> + Send + Sync>,
    /// Self-updates: `Some` only in a Velopack install (`updater::system`).
    pub updates: Option<Arc<dyn updater::Source>>,
    /// Starts the real sign-in of "Add account" and returns what it reports (`crate::add_account`).
    pub add_account: Box<dyn Fn(AddKind) -> AddSession>,
    /// Quits so the updater can install a downloaded update ("Restart to update").
    pub quit: Box<dyn Fn()>,
}

pub struct SettingsEnv {
    /// Config, data and cache dirs (`IRONTEAMS_HOME` applies, as everywhere).
    pub paths: session::Paths,
    /// Where sign-out removes the tokens from.
    pub tokens: Arc<dyn session::TokenStore>,
    /// Read and watch the desktop portal for the system theme, accent and contrast.
    pub portal: bool,
    /// Run slow work (device lists, sign-out, reports) on threads. Off in tests: inline.
    pub background: bool,
    /// Apply the date and time format and "keep running on close" to the process-wide settings
    /// that the time helpers and the tray read. Off in tests, which share one process.
    pub apply_globals: bool,
    /// What the crash-loop guard found at this start.
    pub crash_loop: updater::guard::Verdict,
    /// `IRONTEAMS_REPORTS=off`: Privacy shows a line in place of the report switches.
    pub reports_off: bool,
    /// This window may show the crash reports notice: the build sends crash reports, it is not
    /// demo mode or a test build, and `IRONTEAMS_REPORTS=off` is not set.
    pub crash_notice: bool,
    /// The local time in minutes after midnight, for a theme schedule. Tests set the clock.
    pub now_min: Rc<dyn Fn() -> u16>,
    pub hooks: Hooks,
}

/// The local time in minutes after midnight: in the time zone of Settings > General when one is
/// set, else the computer's.
fn local_minute() -> u16 {
    use chrono::Timelike;
    let (h, m) = match appearance::formats::local_now() {
        Some(t) => (t.hour(), t.minute()),
        None => {
            let t = chrono::Local::now();
            (t.hour(), t.minute())
        }
    };
    (h * 60 + m) as u16
}

impl SettingsEnv {
    /// The real environment of the app.
    pub fn system() -> Option<SettingsEnv> {
        let paths = session::Paths::new().ok()?;
        let report_paths = session::Paths::new().ok()?;
        let (open_dir, focus_dir) = (paths.data_dir.clone(), paths.data_dir.clone());
        Some(SettingsEnv {
            paths,
            tokens: Arc::new(session::SystemKeyring),
            portal: true,
            background: true,
            apply_globals: true,
            crash_loop: updater::guard::verdict(),
            reports_off: crash::env_off(),
            crash_notice: crash::SENDING
                && crate::update_check::network_allowed()
                && !crash::env_off(),
            now_min: Rc::new(local_minute),
            hooks: Hooks {
                autostart: Autostart::desktop(None),
                test_notification: Box::new(|| {
                    // A Teams card when the cards are on, like the notifications it stands for.
                    std::thread::spawn(|| {
                        use crate::desktop_cards::{client, protocol};
                        let cards = crate::support::quiet::load_prefs().notification_style
                            == appearance::NotificationStyle::Cards;
                        let card = protocol::Card {
                            id: client::next_id(),
                            title: "IronTeams".into(),
                            text: "This is a test notification.".into(),
                            initials: "IT".into(),
                            color: 0x5b5fc7,
                            ..protocol::Card::default()
                        };
                        if cards && client::show(card, Box::new(|_| {})) {
                            return;
                        }
                        let _ = notify_rust::Notification::new()
                            .appname("IronTeams")
                            .summary("IronTeams")
                            .body("This is a test notification.")
                            .show();
                    });
                }),
                open_url: Box::new(|u| {
                    let _ = crate::external::open(u);
                }),
                copy_text: Box::new(|t| {
                    arboard::Clipboard::new()
                        .and_then(|mut c| c.set_text(t.to_string()))
                        .map_err(|e| e.to_string())
                }),
                // `main` starts the new process after the full shutdown (`relaunch`).
                // A window of its own restarts on its account, still in a window of its own.
                restart: Box::new(|| {
                    crate::relaunch::request(crate::relaunch::Relaunch {
                        account: crate::relaunch::own_window_arg()
                            .or_else(|| session::window_account().map(str::to_owned)),
                        window: session::window_account().is_some(),
                        ..crate::relaunch::Relaunch::default()
                    });
                    let _ = slint::quit_event_loop();
                }),
                relaunch: Box::new(|account, open| {
                    crate::relaunch::request(crate::relaunch::Relaunch {
                        hidden: false,
                        account: Some(account),
                        open,
                        // A window of its own stays one after a switch in it.
                        window: session::window_account().is_some(),
                    });
                    let _ = slint::quit_event_loop();
                }),
                window_open: Box::new(move |key| {
                    crate::instance::is_held(&crate::instance::account_dir(&open_dir, key))
                }),
                open_window: Box::new(|account| {
                    crate::relaunch::open_window(&account).map_err(|e| e.to_string())
                }),
                focus_window: Box::new(move |key| {
                    crate::instance::activate(&crate::instance::account_dir(&focus_dir, key))
                        .inspect_err(|e| tracing::warn!(error = %e, "window: no answer"))
                        .is_ok()
                }),
                signed_out: Box::new(|| {
                    let _ = slint::quit_event_loop();
                }),
                report_problem: Arc::new(move || {
                    let mcp_section =
                        mcp::bundle_text(&report_paths.config_dir, &report_paths.data_dir, 50);
                    let transcripts = report_paths
                        .load_config()
                        .ok()
                        .map(|c| report_paths.transcripts_path_for(&c));
                    let speech_section =
                        stt::summary::bundle_text(&report_paths.data_dir, transcripts.as_deref());
                    diag::report_from_args_with(
                        &report_paths,
                        env!("CARGO_PKG_VERSION"),
                        &[],
                        &[
                            ("mcp.txt", mcp_section),
                            ("speech.txt", speech_section),
                            (
                                "drift.txt",
                                crate::backend::drift_store::bundle_text(&report_paths.data_dir),
                            ),
                            (
                                "style.txt",
                                crate::backend::settings::style_bundle_text(
                                    &report_paths.config_dir,
                                ),
                            ),
                        ],
                    )
                    .map(|p| p.display().to_string())
                    .map_err(|e| e.to_string())
                }),
                enumerate: Arc::new(|| {
                    let mut l = DeviceLists::default();
                    let mut errs = vec![];
                    match devices::audio_inputs() {
                        Ok(v) => l.inputs = v,
                        Err(e) => errs.push(e.to_string()),
                    }
                    match devices::audio_outputs() {
                        Ok(v) => l.outputs = v,
                        Err(e) => errs.push(e.to_string()),
                    }
                    match devices::cameras() {
                        Ok(v) => l.cameras = v,
                        Err(e) => errs.push(e.to_string()),
                    }
                    l.error = (!errs.is_empty()).then(|| errs.join("; "));
                    l
                }),
                test_sound: Arc::new(|out, meter| {
                    devices::test_sound_metered(out.as_deref(), meter).map_err(|e| e.to_string())
                }),
                play_sound: Box::new(|kind, choice, file| {
                    sounds::preview(kind, choice, file.as_deref());
                }),
                pick_sound_file: Arc::new(|| {
                    rfd::FileDialog::new()
                        .set_title("Choose a sound")
                        .add_filter("Sound files", &["wav", "mp3", "m4a", "aac"])
                        .pick_file()
                }),
                mic_level: Arc::new(|input| {
                    let s = devices::mic_level(input).map_err(|e| e.to_string())?;
                    Ok(Box::new(move || s.latest().map(|l| l.peak)) as MicPoll)
                }),
                check_update: Arc::new(update_check::fetch_latest),
                updates: updater::system(),
                add_account: Box::new(crate::add_account::start),
                quit: Box::new(|| {
                    let _ = slint::quit_event_loop();
                }),
            },
        })
    }
}
