//! A key combination ("Ctrl+Alt+Shift+M"): read, written, shown per system, built from a key
//! press in Settings, and turned into what each backend takes.

use std::fmt;

/// The system the app runs on: it decides the modifier names and how Slint reports a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    Windows,
    Mac,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// The key a combination ends with: a letter, a digit or F1 to F12. Other keys are refused, so
/// every backend (RegisterHotKey, Carbon, XGrabKey, the portal) knows each one by the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// `b'A'..=b'Z'`.
    Letter(u8),
    /// `0..=9`.
    Digit(u8),
    /// `1..=12`.
    F(u8),
}

impl Key {
    /// "M", "5", "F5"; case is ignored.
    pub fn parse(text: &str) -> Option<Key> {
        let t = text.trim();
        let mut chars = t.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => {
                Some(Key::Letter(c.to_ascii_uppercase() as u8))
            }
            (Some(c), None) if c.is_ascii_digit() => Some(Key::Digit(c as u8 - b'0')),
            (Some('F' | 'f'), Some(_)) => {
                let n: u8 = t[1..].parse().ok()?;
                (1..=12).contains(&n).then_some(Key::F(n))
            }
            _ => None,
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Letter(c) => write!(f, "{}", *c as char),
            Key::Digit(d) => write!(f, "{d}"),
            Key::F(n) => write!(f, "F{n}"),
        }
    }
}

/// A key with the modifiers held. `sup` is the Windows key, Super on Linux and Cmd on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Combo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub sup: bool,
    pub key: Key,
}

impl Combo {
    /// Ctrl+Alt+Shift and a key: the shape of every default.
    pub const fn ctrl_alt_shift(key: Key) -> Combo {
        Combo {
            ctrl: true,
            alt: true,
            shift: true,
            sup: false,
            key,
        }
    }

    /// "Ctrl+Alt+Shift+M" (the saved form), also "control+option+cmd+m": modifiers in any order
    /// and case, then the key. `None` for anything else.
    pub fn parse(text: &str) -> Option<Combo> {
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let key = Key::parse(parts.pop()?)?;
        let mut c = Combo {
            ctrl: false,
            alt: false,
            shift: false,
            sup: false,
            key,
        };
        for p in parts {
            match p.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "alt" | "option" => c.alt = true,
                "shift" => c.shift = true,
                "super" | "win" | "cmd" | "command" | "meta" => c.sup = true,
                _ => return None,
            }
        }
        Some(c)
    }

    /// How many modifiers are held.
    pub fn modifiers(&self) -> usize {
        [self.ctrl, self.alt, self.shift, self.sup]
            .iter()
            .filter(|m| **m)
            .count()
    }

    /// The combination as the user reads it on `os`: Option and Cmd on macOS, Win on Windows.
    pub fn display(&self, os: Os) -> String {
        let (alt, sup) = match os {
            Os::Mac => ("Option", "Cmd"),
            Os::Windows => ("Alt", "Win"),
            Os::Linux => ("Alt", "Super"),
        };
        let mut out = String::new();
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, alt),
            (self.shift, "Shift"),
            (self.sup, sup),
        ] {
            if on {
                out.push_str(name);
                out.push('+');
            }
        }
        out.push_str(&self.key.to_string());
        out
    }

    /// The trigger the XDG GlobalShortcuts portal is asked for (the shortcuts specification:
    /// `CTRL`, `ALT`, `SHIFT`, `LOGO`, then the xkb key name, a letter in lower case). The desktop
    /// treats it as a suggestion only.
    pub fn portal_trigger(&self) -> String {
        let mut out = String::new();
        for (on, name) in [
            (self.ctrl, "CTRL+"),
            (self.alt, "ALT+"),
            (self.shift, "SHIFT+"),
            (self.sup, "LOGO+"),
        ] {
            if on {
                out.push_str(name);
            }
        }
        match self.key {
            Key::Letter(c) => out.push((c as char).to_ascii_lowercase()),
            other => out.push_str(&other.to_string()),
        }
        out
    }

    /// The hot key global-hotkey registers (Windows, macOS, X11).
    pub fn hotkey(&self) -> Option<global_hotkey::hotkey::HotKey> {
        self.to_string().parse().ok()
    }
}

/// "Ctrl+Alt+Shift+Super+M": the saved form, the same on every system.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
            (self.sup, "Super+"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        write!(f, "{}", self.key)
    }
}

/// What Option (and Option with Shift) types on macOS' US layout for each letter, A to Z. With
/// Option held macOS reports the character it types, not the key ("Â" for Option+Shift+M).
/// The accents that are dead keys (E, I, N, U) type nothing and are left out.
const MAC_OPTION: &[(char, char)] = &[
    ('å', 'A'),
    ('∫', 'B'),
    ('ç', 'C'),
    ('∂', 'D'),
    ('ƒ', 'F'),
    ('©', 'G'),
    ('˙', 'H'),
    ('∆', 'J'),
    ('˚', 'K'),
    ('¬', 'L'),
    ('µ', 'M'),
    ('ø', 'O'),
    ('π', 'P'),
    ('œ', 'Q'),
    ('®', 'R'),
    ('ß', 'S'),
    ('†', 'T'),
    ('√', 'V'),
    ('∑', 'W'),
    ('≈', 'X'),
    ('¥', 'Y'),
    ('Ω', 'Z'),
    ('Å', 'A'),
    ('ı', 'B'),
    ('Ç', 'C'),
    ('Î', 'D'),
    ('Ï', 'F'),
    ('˝', 'G'),
    ('Ó', 'H'),
    ('Ô', 'J'),
    ('\u{F8FF}', 'K'),
    ('Ò', 'L'),
    ('Â', 'M'),
    ('Ø', 'O'),
    ('∏', 'P'),
    ('Œ', 'Q'),
    ('‰', 'R'),
    ('Í', 'S'),
    ('ˇ', 'T'),
    ('◊', 'V'),
    ('„', 'W'),
    ('˛', 'X'),
    ('Á', 'Y'),
    ('¸', 'Z'),
];

/// What a digit key types with Shift held on a US layout.
const SHIFTED_DIGITS: &[(char, u8)] = &[
    ('!', 1),
    ('@', 2),
    ('#', 3),
    ('$', 4),
    ('%', 5),
    ('^', 6),
    ('&', 7),
    ('*', 8),
    ('(', 9),
    (')', 0),
];

/// Why a combination is not taken for a global shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// Only a modifier is down so far: keep listening.
    Wait,
    /// Not a letter, a digit or F1 to F12.
    Unsupported,
    /// Fewer than two modifiers, or Shift alone: it would take a key other apps type with.
    TooFew,
    /// The system keeps it for itself (lock screen, terminal, app switcher...).
    System,
    /// IronTeams' own window uses it; a global grab would take it from the window.
    InApp,
    /// Another global shortcut has it.
    Taken(crate::Action),
}

impl Reject {
    /// The word the Settings page turns into a sentence.
    pub fn code(self) -> &'static str {
        match self {
            Reject::Wait => "wait",
            Reject::Unsupported => "unsupported",
            Reject::TooFew => "too-few",
            Reject::System => "system",
            Reject::InApp => "in-app",
            Reject::Taken(_) => "taken",
        }
    }
}

/// The combination of a key press in the Settings key-capture row.
///
/// `key` is the key's name: a character as Slint reports it, or "F1" to "F12". `ctrl`, `alt`,
/// `shift` and `meta` are Slint's modifier flags. On macOS Slint reports Cmd as `ctrl` and Control
/// as `meta`, and Option makes the key a special character; both are undone here.
pub fn from_event(
    key: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    os: Os,
) -> Result<Combo, Reject> {
    let (ctrl, sup) = match os {
        Os::Mac => (meta, ctrl),
        _ => (ctrl, meta),
    };
    let parsed = Key::parse(key).or_else(|| {
        let mut chars = key.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        if let Some((_, d)) = SHIFTED_DIGITS.iter().find(|(s, _)| *s == c) {
            return Some(Key::Digit(*d));
        }
        if os == Os::Mac && alt {
            return MAC_OPTION
                .iter()
                .find(|(typed, _)| *typed == c)
                .map(|(_, letter)| Key::Letter(*letter as u8));
        }
        None
    });
    let key = parsed.ok_or(Reject::Unsupported)?;
    Ok(Combo {
        ctrl,
        alt,
        shift,
        sup,
        key,
    })
}

/// Combinations each system keeps for itself, by the saved form. Not a full list: the system's
/// own answer (another app has it) is shown per shortcut after registering. Combinations with
/// fewer than two modifiers are refused before this list is read.
fn system_combos(os: Os) -> &'static [&'static str] {
    match os {
        // Lock screen, terminal, show desktop, the text consoles (GNOME, KDE, Ubuntu).
        Os::Linux => &[
            "Ctrl+Alt+L",
            "Ctrl+Alt+T",
            "Ctrl+Alt+D",
            "Ctrl+Alt+F1",
            "Ctrl+Alt+F2",
            "Ctrl+Alt+F3",
            "Ctrl+Alt+F4",
            "Ctrl+Alt+F5",
            "Ctrl+Alt+F6",
            "Ctrl+Alt+F7",
        ],
        // Graphics driver reset, virtual desktops, the screenshot tool.
        Os::Windows => &[
            "Ctrl+Shift+Super+B",
            "Ctrl+Super+D",
            "Ctrl+Super+F4",
            "Shift+Super+S",
        ],
        // Screenshots, lock screen, full screen, hide the Dock.
        Os::Mac => &[
            "Shift+Super+3",
            "Shift+Super+4",
            "Shift+Super+5",
            "Ctrl+Super+Q",
            "Ctrl+Super+F",
            "Alt+Super+D",
        ],
    }
}

/// Whether `c` may be a global shortcut at all, before the other global shortcuts are looked at.
/// `in_app` is every combination IronTeams' window uses now.
pub fn check(c: &Combo, in_app: &[Combo], os: Os) -> Result<(), Reject> {
    if c.modifiers() < 2 || !(c.ctrl || c.alt || c.sup) {
        return Err(Reject::TooFew);
    }
    if system_combos(os)
        .iter()
        .filter_map(|s| Combo::parse(s))
        .any(|s| s == *c)
    {
        return Err(Reject::System);
    }
    if in_app.contains(c) {
        return Err(Reject::InApp);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        Combo::parse(text).unwrap_or_else(|| panic!("{text} parses"))
    }

    #[test]
    fn reads_and_writes_the_same_text() {
        for text in [
            "Ctrl+Alt+Shift+M",
            "Ctrl+Alt+F5",
            "Alt+Shift+7",
            "Ctrl+Super+K",
            "Ctrl+Alt+Shift+Super+F12",
        ] {
            assert_eq!(combo(text).to_string(), text);
        }
        // Case, spaces, other names and the order of the modifiers are forgiven.
        assert_eq!(
            combo(" shift + control + alt + m ").to_string(),
            "Ctrl+Alt+Shift+M"
        );
        assert_eq!(combo("option+cmd+o").to_string(), "Alt+Super+O");
        assert_eq!(combo("Win+Ctrl+f1").to_string(), "Ctrl+Super+F1");
        for bad in [
            "",
            "Ctrl+",
            "Ctrl+Alt",
            "Ctrl+MM",
            "Banana+M",
            "Ctrl+F13",
            "Ctrl+F0",
            "Ctrl+,",
            "Ctrl+Space",
        ] {
            assert_eq!(Combo::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn each_system_shows_its_own_modifier_names() {
        let c = combo("Ctrl+Alt+Shift+Super+M");
        assert_eq!(c.display(Os::Linux), "Ctrl+Alt+Shift+Super+M");
        assert_eq!(c.display(Os::Windows), "Ctrl+Alt+Shift+Win+M");
        assert_eq!(c.display(Os::Mac), "Ctrl+Option+Shift+Cmd+M");
        assert_eq!(
            combo("Ctrl+Alt+Shift+T").display(Os::Mac),
            "Ctrl+Option+Shift+T"
        );
    }

    #[test]
    fn the_portal_is_asked_for_the_specifications_names() {
        assert_eq!(
            combo("Ctrl+Alt+Shift+M").portal_trigger(),
            "CTRL+ALT+SHIFT+m"
        );
        assert_eq!(combo("Alt+Super+F5").portal_trigger(), "ALT+LOGO+F5");
        assert_eq!(combo("Ctrl+Shift+3").portal_trigger(), "CTRL+SHIFT+3");
    }

    #[test]
    fn every_combination_becomes_a_hot_key() {
        use global_hotkey::hotkey::{Code, Modifiers};
        let h = combo("Ctrl+Alt+Shift+M").hotkey().expect("a hot key");
        assert_eq!(h.key, Code::KeyM);
        assert_eq!(
            h.mods,
            Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT
        );
        let h = combo("Alt+Super+F12").hotkey().expect("a hot key");
        assert_eq!(h.key, Code::F12);
        assert_eq!(h.mods, Modifiers::ALT | Modifiers::META);
        assert_eq!(
            combo("Ctrl+Alt+0").hotkey().expect("a hot key").key,
            Code::Digit0
        );
        // Different combinations are different hot keys (the id is what comes back on a press).
        assert_ne!(
            combo("Ctrl+Alt+Shift+M").hotkey().map(|h| h.id()),
            combo("Ctrl+Alt+M").hotkey().map(|h| h.id())
        );
    }

    #[test]
    fn a_key_press_becomes_a_combination() {
        assert_eq!(
            from_event("M", true, true, true, false, Os::Linux),
            Ok(combo("Ctrl+Alt+Shift+M"))
        );
        assert_eq!(
            from_event("m", true, true, false, false, Os::Windows),
            Ok(combo("Ctrl+Alt+M"))
        );
        assert_eq!(
            from_event("F5", false, true, true, false, Os::Linux),
            Ok(combo("Alt+Shift+F5"))
        );
        // Shift on a digit types its symbol; the digit is meant.
        assert_eq!(
            from_event("#", true, true, true, false, Os::Linux),
            Ok(combo("Ctrl+Alt+Shift+3"))
        );
        // Super is Slint's meta on Linux and Windows.
        assert_eq!(
            from_event("k", true, false, false, true, Os::Windows),
            Ok(combo("Ctrl+Super+K"))
        );
        for bad in ["", ",", "MM", "\u{1b}", "é"] {
            assert_eq!(
                from_event(bad, true, true, false, false, Os::Linux),
                Err(Reject::Unsupported),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn on_macos_cmd_control_and_option_are_undone() {
        // Slint on macOS: `ctrl` is Cmd, `meta` is Control.
        assert_eq!(
            from_event("m", true, false, false, false, Os::Mac),
            Ok(combo("Super+M"))
        );
        assert_eq!(
            from_event("m", false, false, false, true, Os::Mac),
            Ok(combo("Ctrl+M"))
        );
        // Control+Option+Shift+M types "Â": the key is M.
        assert_eq!(
            from_event("Â", false, true, true, true, Os::Mac),
            Ok(combo("Ctrl+Alt+Shift+M"))
        );
        assert_eq!(
            from_event("†", false, true, false, true, Os::Mac),
            Ok(combo("Ctrl+Alt+T"))
        );
        // Only with Option, and only on macOS.
        assert_eq!(
            from_event("Â", true, true, true, false, Os::Linux),
            Err(Reject::Unsupported)
        );
        // Every letter maps back to one letter with and without Shift.
        for (typed, letter) in MAC_OPTION {
            assert!(letter.is_ascii_uppercase(), "{typed}");
            assert_eq!(
                from_event(&typed.to_string(), false, true, false, true, Os::Mac).map(|c| c.key),
                Ok(Key::Letter(*letter as u8))
            );
        }
    }

    #[test]
    fn a_global_combination_needs_two_modifiers_and_not_shift_alone() {
        let none: &[Combo] = &[];
        assert_eq!(check(&combo("Ctrl+Alt+Shift+M"), none, Os::Linux), Ok(()));
        assert_eq!(check(&combo("Ctrl+Alt+M"), none, Os::Linux), Ok(()));
        assert_eq!(check(&combo("Alt+Shift+F4"), none, Os::Windows), Ok(()));
        for bad in ["M", "Ctrl+M", "Alt+F4", "Shift+M", "Super+M"] {
            assert_eq!(
                check(&combo(bad), none, Os::Linux),
                Err(Reject::TooFew),
                "{bad}"
            );
        }
    }

    #[test]
    fn system_and_in_window_combinations_are_refused() {
        let none: &[Combo] = &[];
        assert_eq!(
            check(&combo("Ctrl+Alt+T"), none, Os::Linux),
            Err(Reject::System)
        );
        assert_eq!(
            check(&combo("Ctrl+Alt+L"), none, Os::Linux),
            Err(Reject::System)
        );
        // Each system has its own list.
        assert_eq!(check(&combo("Ctrl+Alt+T"), none, Os::Windows), Ok(()));
        assert_eq!(
            check(&combo("Shift+Super+4"), none, Os::Mac),
            Err(Reject::System)
        );
        // The window's keys: Ctrl+Alt+Shift+C is inline code in the composer.
        let in_app = [combo("Ctrl+Alt+Shift+C"), combo("Ctrl+Alt+E")];
        assert_eq!(
            check(&combo("Ctrl+Alt+Shift+C"), &in_app, Os::Linux),
            Err(Reject::InApp)
        );
        assert_eq!(
            check(&combo("Ctrl+Alt+Shift+M"), &in_app, Os::Linux),
            Ok(())
        );
        for s in system_combos(Os::Linux)
            .iter()
            .chain(system_combos(Os::Windows))
            .chain(system_combos(Os::Mac))
        {
            assert!(Combo::parse(s).is_some(), "{s} parses");
        }
    }
}
