//! IronTeams global shortcuts: keys that work while another app is in front (docs/designs/
//! global-shortcuts.md).
//!
//! The pure part, compiled and tested on every system:
//! * [`Action`]: the five actions and their default keys (Ctrl+Alt+Shift with M, O, A, D, T).
//! * [`Combo`] ([`combo`]): a key combination, read and written as text, shown per system, built
//!   from a key press, and the rules a global one must follow ([`combo::check`]).
//! * [`Bindings`]: the key of every action, the defaults with the user's changes, no two alike.
//! * [`dispatch`]: what a press does given the call state (toggle the microphone, answer audio
//!   only, "No call"...).
//! * [`route`]: which backend this desktop gets.
//!
//! The backends: [`native`] (Windows RegisterHotKey, macOS Carbon hot keys, X11 XGrabKey, through
//! the `global-hotkey` crate) and, on Linux, [`portal`] (the XDG GlobalShortcuts portal, where the
//! desktop owns the keys). Both hand a press to a callback as an [`Action`]; the app runs it on its
//! UI thread.

pub mod combo;
pub mod dispatch;
pub mod native;
#[cfg(target_os = "linux")]
pub mod portal;

pub use combo::{Combo, Key, Os, Reject};
pub use dispatch::{CallView, Command, Notice, Outcome, Ring, dispatch};

use std::collections::BTreeMap;

/// What a global shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    /// Turn the microphone off or on in the call.
    Microphone,
    /// Turn the camera on or off in the call.
    Camera,
    /// Answer a ringing call with audio only.
    Answer,
    /// Decline a ringing call.
    Decline,
    /// Bring the IronTeams window to the front.
    Raise,
}

impl Action {
    /// Every action, in the order Settings lists them.
    pub const ALL: [Action; 5] = [
        Action::Microphone,
        Action::Camera,
        Action::Answer,
        Action::Decline,
        Action::Raise,
    ];

    /// The id in the saved file, the Settings rows and the portal.
    pub fn id(self) -> &'static str {
        match self {
            Action::Microphone => "microphone",
            Action::Camera => "camera",
            Action::Answer => "answer",
            Action::Decline => "decline",
            Action::Raise => "raise",
        }
    }

    pub fn from_id(id: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|a| a.id() == id)
    }

    /// Ctrl+Alt+Shift and a letter: none of IronTeams' window keys, and not a common app key.
    pub fn default_combo(self) -> Combo {
        let letter = match self {
            Action::Microphone => b'M',
            Action::Camera => b'O',
            Action::Answer => b'A',
            Action::Decline => b'D',
            Action::Raise => b'T',
        };
        Combo::ctrl_alt_shift(Key::Letter(letter))
    }

    /// An English description, for logs and for the portal when the app has no translated one.
    pub fn describe(self) -> &'static str {
        match self {
            Action::Microphone => "Turn the microphone on or off in a call",
            Action::Camera => "Turn the camera on or off in a call",
            Action::Answer => "Answer an incoming call (audio only)",
            Action::Decline => "Decline an incoming call",
            Action::Raise => "Bring IronTeams to the front",
        }
    }

    fn index(self) -> usize {
        Action::ALL
            .iter()
            .position(|a| *a == self)
            .expect("listed in ALL")
    }
}

/// The key of every action: the defaults with the user's changes. No two actions share a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bindings {
    combos: [Combo; 5],
}

impl Default for Bindings {
    fn default() -> Self {
        Bindings {
            combos: Action::ALL.map(Action::default_combo),
        }
    }
}

impl Bindings {
    /// The defaults with the saved changes (action id to combination text). A saved one that does
    /// not parse, breaks a rule or is another action's is ignored (a file edited by hand, a key
    /// the window took since). Saved keys may swap defaults (microphone on O, camera on M).
    pub fn from_saved(saved: &BTreeMap<String, String>, in_app: &[Combo], os: Os) -> Bindings {
        let wanted: Vec<Option<Combo>> = Action::ALL
            .iter()
            .map(|a| {
                let c = Combo::parse(saved.get(a.id())?)?;
                combo::check(&c, in_app, os).is_ok().then_some(c)
            })
            .collect();
        // The actions the user did not change keep their default first; then each changed one
        // takes its key if nobody has it yet, else falls back to its default.
        let mut got: Vec<Option<Combo>> = Action::ALL
            .iter()
            .zip(&wanted)
            .map(|(a, w)| w.is_none().then(|| a.default_combo()))
            .collect();
        for (i, w) in wanted.iter().enumerate() {
            if let Some(c) = w
                && !got.contains(&Some(*c))
            {
                got[i] = Some(*c);
            }
        }
        for (i, a) in Action::ALL.iter().enumerate() {
            if got[i].is_none() {
                if got.contains(&Some(a.default_combo())) {
                    // Nothing sensible is left for it: a hand-edited file. All defaults then.
                    return Bindings::default();
                }
                got[i] = Some(a.default_combo());
            }
        }
        let mut b = Bindings::default();
        for (i, c) in got.into_iter().enumerate() {
            b.combos[i] = c.expect("every action has a key by now");
        }
        b
    }

    pub fn get(&self, a: Action) -> Combo {
        self.combos[a.index()]
    }

    /// The action that has `c`.
    pub fn owner(&self, c: &Combo) -> Option<Action> {
        Action::ALL.into_iter().find(|a| self.get(*a) == *c)
    }

    /// The user changed `a`'s key.
    pub fn is_custom(&self, a: Action) -> bool {
        self.get(a) != a.default_combo()
    }

    pub fn customized(&self) -> bool {
        Action::ALL.into_iter().any(|a| self.is_custom(a))
    }

    /// Gives `a` the key `c`, unless a rule refuses it ([`Reject`]). Its own key again is
    /// accepted and changes nothing.
    pub fn rebind(&mut self, a: Action, c: Combo, in_app: &[Combo], os: Os) -> Result<(), Reject> {
        combo::check(&c, in_app, os)?;
        match self.owner(&c) {
            Some(owner) if owner != a => Err(Reject::Taken(owner)),
            _ => {
                self.combos[a.index()] = c;
                Ok(())
            }
        }
    }

    pub fn reset(&mut self, a: Action) {
        self.combos[a.index()] = a.default_combo();
    }

    pub fn reset_all(&mut self) {
        *self = Bindings::default();
    }

    /// The keys that differ from the default, by action id: what is saved.
    pub fn overrides(&self) -> BTreeMap<String, String> {
        Action::ALL
            .into_iter()
            .filter(|a| self.is_custom(*a))
            .map(|a| (a.id().to_owned(), self.get(a).to_string()))
            .collect()
    }
}

/// How this desktop can listen for keys while another app is in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Windows, macOS or an X11 session: IronTeams grabs the keys itself and the user picks them
    /// in Settings.
    Native,
    /// A Wayland session: the XDG GlobalShortcuts portal, where the desktop owns the keys. With
    /// `x11_fallback`, an X server (XWayland) is there to grab from when the portal is missing;
    /// those keys only reach IronTeams while an X11 app is in front.
    Portal { x11_fallback: bool },
    /// Nothing can: a Wayland session without XWayland, or no display at all.
    None,
}

/// The route for `os`; `wayland` and `x11` say whether `WAYLAND_DISPLAY` and `DISPLAY` are set.
pub fn route(os: Os, wayland: bool, x11: bool) -> Route {
    match os {
        Os::Windows | Os::Mac => Route::Native,
        Os::Linux if wayland => Route::Portal { x11_fallback: x11 },
        Os::Linux if x11 => Route::Native,
        Os::Linux => Route::None,
    }
}

/// [`route`] for this process.
pub fn current_route() -> Route {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    route(Os::current(), set("WAYLAND_DISPLAY"), set("DISPLAY"))
}

/// Whether the shortcuts are on before the user chose. Where IronTeams grabs the keys itself
/// nothing is asked, so they are on. Through the portal the desktop shows a confirmation dialog:
/// that waits until the user turns them on in Settings, so it never pops up at start.
pub fn on_by_default(route: Route) -> bool {
    matches!(route, Route::Native)
}

/// What became of one action's key when it was registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// It works; the text is the key as the desktop shows it (portal) or as IronTeams does.
    Active(String),
    /// Another app holds the key.
    Taken,
    /// The desktop gave it no key (the portal: the user left it out, or the desktop has none
    /// to give).
    NotBound,
    /// Registering failed for another reason (logged).
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        Combo::parse(text).unwrap_or_else(|| panic!("{text} parses"))
    }

    #[test]
    fn every_default_is_allowed_unique_and_ctrl_alt_shift() {
        let b = Bindings::default();
        let none: &[Combo] = &[];
        for (a, text) in Action::ALL.into_iter().zip([
            "Ctrl+Alt+Shift+M",
            "Ctrl+Alt+Shift+O",
            "Ctrl+Alt+Shift+A",
            "Ctrl+Alt+Shift+D",
            "Ctrl+Alt+Shift+T",
        ]) {
            assert_eq!(a.default_combo().to_string(), text);
            for os in [Os::Linux, Os::Windows, Os::Mac] {
                assert_eq!(combo::check(&a.default_combo(), none, os), Ok(()), "{a:?}");
            }
            assert_eq!(b.owner(&a.default_combo()), Some(a));
            assert_eq!(Action::from_id(a.id()), Some(a));
        }
        assert!(!b.customized());
        assert!(b.overrides().is_empty());
        assert_eq!(Action::from_id("mute"), None);
    }

    #[test]
    fn a_rebind_refuses_another_actions_key_and_keeps_the_rest() {
        let none: &[Combo] = &[];
        let mut b = Bindings::default();
        assert_eq!(
            b.rebind(Action::Camera, combo("Ctrl+Alt+Shift+M"), none, Os::Linux),
            Err(Reject::Taken(Action::Microphone))
        );
        assert_eq!(
            b.rebind(Action::Camera, combo("Ctrl+M"), none, Os::Linux),
            Err(Reject::TooFew)
        );
        assert_eq!(b, Bindings::default(), "a refused key changes nothing");
        // Its own key again is fine.
        assert_eq!(
            b.rebind(Action::Camera, combo("Ctrl+Alt+Shift+O"), none, Os::Linux),
            Ok(())
        );
        assert_eq!(
            b.rebind(Action::Camera, combo("Ctrl+Alt+V"), none, Os::Linux),
            Ok(())
        );
        assert!(b.is_custom(Action::Camera));
        assert_eq!(b.owner(&combo("Ctrl+Alt+V")), Some(Action::Camera));
        assert_eq!(
            b.owner(&combo("Ctrl+Alt+Shift+O")),
            None,
            "the old key is free"
        );
        let saved = b.overrides();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved["camera"], "Ctrl+Alt+V");
        b.reset(Action::Camera);
        assert_eq!(b, Bindings::default());
    }

    #[test]
    fn saved_changes_load_back_and_bad_ones_are_ignored() {
        let none: &[Combo] = &[];
        let mut saved = BTreeMap::new();
        // A swap: each takes the other's key, which only works applied together.
        saved.insert("microphone".into(), "Ctrl+Alt+Shift+O".into());
        saved.insert("camera".into(), "Ctrl+Alt+Shift+M".into());
        saved.insert("raise".into(), "Ctrl+M".into()); // too few modifiers
        saved.insert("answer".into(), "banana".into());
        saved.insert("mute".into(), "Ctrl+Alt+Shift+X".into()); // no such action
        let b = Bindings::from_saved(&saved, none, Os::Linux);
        assert_eq!(b.get(Action::Microphone), combo("Ctrl+Alt+Shift+O"));
        assert_eq!(b.get(Action::Camera), combo("Ctrl+Alt+Shift+M"));
        assert_eq!(b.get(Action::Raise), Action::Raise.default_combo());
        assert_eq!(b.get(Action::Answer), Action::Answer.default_combo());
        // Two saved actions on one key: one of them wins, the other keeps its default.
        let mut both = BTreeMap::new();
        both.insert("answer".into(), "Ctrl+Alt+K".into());
        both.insert("decline".into(), "Ctrl+Alt+K".into());
        let b = Bindings::from_saved(&both, none, Os::Linux);
        let on_k = [Action::Answer, Action::Decline]
            .into_iter()
            .filter(|a| b.get(*a) == combo("Ctrl+Alt+K"))
            .count();
        assert_eq!(on_k, 1);
        // A key the window took since is dropped.
        let window = [combo("Ctrl+Alt+Shift+O")];
        let b = Bindings::from_saved(&saved, &window, Os::Linux);
        assert_eq!(
            b.get(Action::Microphone),
            Action::Microphone.default_combo()
        );
    }

    #[test]
    fn each_desktop_gets_its_route() {
        assert_eq!(route(Os::Windows, false, false), Route::Native);
        assert_eq!(route(Os::Mac, false, false), Route::Native);
        assert_eq!(route(Os::Linux, false, true), Route::Native);
        assert_eq!(
            route(Os::Linux, true, true),
            Route::Portal { x11_fallback: true }
        );
        assert_eq!(
            route(Os::Linux, true, false),
            Route::Portal {
                x11_fallback: false
            }
        );
        assert_eq!(route(Os::Linux, false, false), Route::None);
        // Nothing pops up at start: the portal's dialog waits for the user's switch.
        assert!(on_by_default(Route::Native));
        assert!(!on_by_default(Route::Portal { x11_fallback: true }));
        assert!(!on_by_default(Route::None));
    }
}
