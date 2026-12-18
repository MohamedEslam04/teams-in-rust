//! The share lines: the theme line `ironteams-theme:1:<name>:<8 colours>` and the style line
//! `ironteams-style:1:<name>:<key=value;…>`. Lines come from other people (the clipboard, a chat
//! message), so [`parse`] and [`parse_style`] are pure functions with hard limits and use nothing
//! from the line as a path, a font name or markup.

use crate::prefs::Rgb;
use crate::styles::{
    self, AppBar, Choices, Edges, Header, ListRows, ListWidth, MessageBox, Messages, Seeds,
    StyleChanges, StyleDef,
};
use crate::themes::{self, Base};

pub const PREFIX: &str = "ironteams-theme:";
/// The longest line [`parse`] reads, in Unicode scalar values.
pub const MAX_LEN: usize = 200;
/// The longest line [`parse`] reads, in bytes. Checked first, so a huge line is never walked.
pub const MAX_BYTES: usize = 800;
pub const STYLE_PREFIX: &str = "ironteams-style:";
/// The longest line [`parse_style`] reads, in Unicode scalar values. The longest line today is
/// about 160; the rest is room for keys a later version adds.
pub const STYLE_MAX_LEN: usize = 300;
/// The longest line [`parse_style`] reads, in bytes. Checked first, like [`MAX_BYTES`].
pub const STYLE_MAX_BYTES: usize = 1200;
/// The longest theme name, in Unicode scalar values.
pub const NAME_MAX: usize = 40;

/// Why a name is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
    Colon,
    /// A control character, or a format character that can hide or reorder text.
    Hidden,
}

/// Why a share line is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareError {
    TooLong,
    NotATheme,
    Version,
    Name(NameError),
    Colours,
    /// Not a style line (no `ironteams-style:` prefix).
    NotAStyle,
    /// The value part of a style line is not `key=value` pairs separated by `;`.
    BadKeys,
}

impl NameError {
    /// A stable code for the UI, which has the translated sentence for each.
    pub fn code(&self) -> &'static str {
        match self {
            NameError::Empty => "name-empty",
            NameError::TooLong => "name-too-long",
            NameError::Colon => "name-colon",
            NameError::Hidden => "name-hidden",
        }
    }
}

impl ShareError {
    /// A stable code for the UI, which has the translated sentence for each.
    pub fn code(&self) -> &'static str {
        match self {
            ShareError::TooLong => "too-long",
            ShareError::NotATheme => "not-a-theme",
            ShareError::Version => "version",
            ShareError::Name(e) => e.code(),
            ShareError::Colours => "colours",
            ShareError::NotAStyle => "not-a-style",
            ShareError::BadKeys => "bad-keys",
        }
    }
}

/// The share line for a theme: lower-case `#rrggbb` colours in base-colour order.
pub fn export(name: &str, base: &Base) -> String {
    let colours: Vec<String> = base.0.iter().map(|c| c.to_hex()).collect();
    format!("{PREFIX}1:{name}:{}", colours.join(","))
}

/// Reads a share line (surrounding white space is ignored). The length limits come first, before
/// anything else is looked at.
pub fn parse(line: &str) -> Result<(String, Base), ShareError> {
    let line = line.trim();
    if line.len() > MAX_BYTES || line.chars().count() > MAX_LEN {
        return Err(ShareError::TooLong);
    }
    let rest = line.strip_prefix(PREFIX).ok_or(ShareError::NotATheme)?;
    let (version, rest) = rest.split_once(':').unwrap_or((rest, ""));
    if version != "1" {
        return Err(ShareError::Version);
    }
    let (name, colours) = rest.rsplit_once(':').ok_or(ShareError::Colours)?;
    let name = check_name(name).map_err(ShareError::Name)?;
    let base = parse_colours(colours).ok_or(ShareError::Colours)?;
    Ok((name.to_string(), base))
}

/// A style line read by [`parse_style`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedStyle {
    pub name: String,
    /// The style, with the line's name and an empty id: the caller gives it one if it saves it.
    pub def: StyleDef,
    /// The keys this build does not know, later copies of a key, and a `th` that names no
    /// built-in theme (as `th=<value>`), each cleaned like a name, for the preview.
    pub ignored: Vec<String>,
    /// Each known key whose value was out of range or unknown, so it took Classic's value, with
    /// its value as written (cleaned like a name).
    pub fallbacks: Vec<(&'static str, String)>,
}

/// The keys of the style line, in table order (Technical Plan, section 6); `th` is last.
const STYLE_KEYS: [&str; 12] = [
    "sh", "sp", "ed", "mo", "nz", "ab", "mb", "lw", "hd", "lr", "ms", "th",
];
/// The theme key of the style line, and the prefix its value drops.
const THEME_KEY: &str = "th";
const BUILTIN_PREFIX: &str = "builtin:";

/// The style share line: every key in table order, so the line means the same thing to any build.
/// `theme` is a theme id; only a built-in theme is written, without `builtin:`.
pub fn export_style(
    name: &str,
    seeds: Seeds,
    normalize: bool,
    choices: Choices,
    theme: Option<&str>,
) -> String {
    let mut pairs = vec![
        format!("sh={}", seeds.shape),
        format!("sp={}", seeds.spacing),
        format!("ed={}", seeds.edges.slug()),
        format!("mo={}", seeds.motion),
        format!("nz={}", u8::from(normalize)),
        format!("ab={}", choices.app_bar.slug()),
        format!("mb={}", choices.message_box.slug()),
        format!("lw={}", choices.list_width.slug()),
        format!("hd={}", choices.header.slug()),
        format!("lr={}", choices.list_rows.slug()),
        format!("ms={}", choices.messages.slug()),
    ];
    if let Some(slug) = theme.and_then(builtin_theme_slug) {
        pairs.push(format!("{THEME_KEY}={slug}"));
    }
    format!("{STYLE_PREFIX}1:{name}:{}", pairs.join(";"))
}

/// The slug of a built-in theme id (`builtin:moss` gives `moss`); `None` for any other id.
fn builtin_theme_slug(id: &str) -> Option<&str> {
    let slug = id.strip_prefix(BUILTIN_PREFIX)?;
    themes::builtins()
        .iter()
        .any(|t| t.id == id)
        .then_some(slug)
}

/// Reads a style line (surrounding white space is ignored). The length limits come first, before
/// anything else is looked at. A missing key takes Classic's value; a bad value takes Classic's
/// value and is listed in `fallbacks`; an unknown key, a later copy of a key and a `th` that
/// names no built-in theme are listed in `ignored`.
pub fn parse_style(line: &str) -> Result<ParsedStyle, ShareError> {
    let line = line.trim();
    if line.len() > STYLE_MAX_BYTES || line.chars().count() > STYLE_MAX_LEN {
        return Err(ShareError::TooLong);
    }
    let rest = line
        .strip_prefix(STYLE_PREFIX)
        .ok_or(ShareError::NotAStyle)?;
    let (version, rest) = rest.split_once(':').unwrap_or((rest, ""));
    if version != "1" {
        return Err(ShareError::Version);
    }
    let (name, values) = rest.rsplit_once(':').ok_or(ShareError::BadKeys)?;
    let name = check_name(name).map_err(ShareError::Name)?.to_string();

    let mut pairs = Vec::new();
    for part in values.split(';').filter(|p| !p.trim().is_empty()) {
        let (key, value) = part.split_once('=').ok_or(ShareError::BadKeys)?;
        let key = key.trim();
        if key.is_empty() {
            return Err(ShareError::BadKeys);
        }
        pairs.push((key, value.trim()));
    }

    let mut changes = StyleChanges::default();
    let mut theme = None;
    let mut seen: Vec<&str> = Vec::new();
    let mut ignored = Vec::new();
    let mut fallbacks = Vec::new();
    for (key, value) in pairs {
        if seen.contains(&key) {
            note(&mut ignored, key);
            continue;
        }
        seen.push(key);
        let Some(&known) = STYLE_KEYS.iter().find(|&&k| k == key) else {
            note(&mut ignored, key);
            continue;
        };
        let parsed = match known {
            "sh" => set(&mut changes.shape, step(value, styles::SHAPE_MAX)),
            "sp" => set(&mut changes.spacing, step(value, styles::SPACING_MAX)),
            "ed" => set(&mut changes.edges, Edges::from_slug(value)),
            "mo" => set(&mut changes.motion, step(value, styles::MOTION_MAX)),
            "nz" => set(&mut changes.normalize, step(value, 1).map(|v| v == 1)),
            "ab" => set(&mut changes.app_bar, AppBar::from_slug(value)),
            "mb" => set(&mut changes.message_box, MessageBox::from_slug(value)),
            "lw" => set(&mut changes.list_width, ListWidth::from_slug(value)),
            "hd" => set(&mut changes.header, Header::from_slug(value)),
            "lr" => set(&mut changes.list_rows, ListRows::from_slug(value)),
            "ms" => set(&mut changes.messages, Messages::from_slug(value)),
            _ => {
                // `th`: a built-in theme, or ignored.
                let id = format!("{BUILTIN_PREFIX}{value}");
                if builtin_theme_slug(&id).is_some() {
                    theme = Some(id);
                } else {
                    note(&mut ignored, &format!("{THEME_KEY}={value}"));
                }
                true
            }
        };
        if !parsed {
            fallbacks.push((known, clean_name(value)));
        }
    }

    let def = StyleDef {
        id: String::new(),
        name: name.clone(),
        suggested_theme: theme,
        ..changes.apply(styles::classic())
    };
    Ok(ParsedStyle {
        name,
        def,
        ignored,
        fallbacks,
    })
}

/// Lists `key` for the preview once, cleaned like a name; nothing when cleaning leaves nothing.
fn note(ignored: &mut Vec<String>, key: &str) {
    let key = clean_name(key);
    if !key.is_empty() && !ignored.contains(&key) {
        ignored.push(key);
    }
}

/// Stores a value that parsed; `false` when it did not (Classic's value stays).
fn set<T>(slot: &mut Option<T>, value: Option<T>) -> bool {
    if value.is_none() {
        return false;
    }
    *slot = value;
    true
}

/// A single digit from 0 to `max`.
fn step(s: &str, max: u8) -> Option<u8> {
    match s.as_bytes() {
        &[d @ b'0'..=b'9'] if d - b'0' <= max => Some(d - b'0'),
        _ => None,
    }
}

/// Exactly 8 colours, each `#` and 6 hex digits (any case).
fn parse_colours(s: &str) -> Option<Base> {
    let mut out = [Rgb::new(0, 0, 0); 8];
    let mut parts = s.split(',');
    for slot in &mut out {
        let p = parts.next()?;
        let digits = p.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *slot = Rgb::from_hex(digits)?;
    }
    parts.next().is_none().then_some(Base(out))
}

/// The name, trimmed, when it is allowed: 1 to 40 Unicode scalar values, no `:`, no control
/// character, and no format (Cf) character except the zero-width joiners U+200C and U+200D.
pub fn check_name(s: &str) -> Result<&str, NameError> {
    let s = s.trim();
    let len = s.chars().count();
    if len == 0 {
        return Err(NameError::Empty);
    }
    if len > NAME_MAX {
        return Err(NameError::TooLong);
    }
    if s.contains(':') {
        return Err(NameError::Colon);
    }
    if s.chars().any(|c| c.is_control() || is_hidden_format(c)) {
        return Err(NameError::Hidden);
    }
    Ok(s)
}

/// `s` without the characters a name may not hold (`:`, control and hidden format characters),
/// cut at [`NAME_MAX`]. Not trimmed, so a name can be typed word by word.
pub fn clean_name(s: &str) -> String {
    s.chars()
        .filter(|&c| c != ':' && !c.is_control() && !is_hidden_format(c))
        .take(NAME_MAX)
        .collect()
}

/// Unicode category Cf (Unicode 15.1), as ranges. A table here avoids a crate for one check.
const CF: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x2064),
    (0x2066, 0x206F),
    (0xFEFF, 0xFEFF),
    (0xFFF9, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0001, 0xE0001),
    (0xE0020, 0xE007F),
];

/// A Cf character other than U+200C and U+200D, which Arabic and Persian words need.
fn is_hidden_format(c: char) -> bool {
    let v = u32::from(c);
    if v == 0x200C || v == 0x200D {
        return false;
    }
    CF.iter().any(|&(lo, hi)| (lo..=hi).contains(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = "ironteams-theme:1:Night shift:#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8,#d93f3f";

    fn sample() -> Base {
        Base([
            Rgb::new(0x1d, 0x2b, 0x45),
            Rgb::new(0xe6, 0xec, 0xf5),
            Rgb::new(0x2f, 0x4a, 0x75),
            Rgb::new(0xff, 0xff, 0xff),
            Rgb::new(0x1c, 0x24, 0x30),
            Rgb::new(0x2f, 0x6f, 0xd6),
            Rgb::new(0x1f, 0x57, 0xb8),
            Rgb::new(0xd9, 0x3f, 0x3f),
        ])
    }

    /// A line with `name` and the sample colours.
    fn with_name(name: &str) -> String {
        format!("{PREFIX}1:{name}:#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8,#d93f3f")
    }

    #[test]
    fn export_is_the_documented_line() {
        assert_eq!(export("Night shift", &sample()), LINE);
    }

    #[test]
    fn export_then_parse_round_trips() {
        for name in ["Night shift", "ليل", "Dusk (2)", "a"] {
            let line = export(name, &sample());
            assert_eq!(parse(&line), Ok((name.to_string(), sample())), "{name}");
        }
    }

    #[test]
    fn clean_name_drops_colons_and_hidden_characters_and_cuts() {
        assert_eq!(clean_name("My: th\u{202e}eme\n "), "My theme ");
        assert_eq!(clean_name("زوجي\u{200d}"), "زوجي\u{200d}");
        assert_eq!(clean_name(&"a".repeat(60)).chars().count(), NAME_MAX);
    }

    #[test]
    fn export_is_lower_case() {
        let line = export("x", &Base([Rgb::new(0xAB, 0xCD, 0xEF); 8]));
        assert!(!line.contains(|c: char| c.is_ascii_uppercase()), "{line}");
        assert!(line.contains("#abcdef,#abcdef"));
    }

    #[test]
    fn parse_accepts_upper_case_hex_and_white_space() {
        let line = format!(
            "  \n{PREFIX}1:Night shift:#1D2B45,#E6ECF5,#2F4A75,#FFFFFF,#1C2430,#2F6FD6,#1F57B8,#D93F3F\t "
        );
        assert_eq!(parse(&line), Ok(("Night shift".to_string(), sample())));
    }

    #[test]
    fn a_line_over_200_scalar_values_is_refused_first() {
        // 200 scalar values pass the length check (this one fails on its version instead).
        let at_limit = format!("{PREFIX}2:{}", "é".repeat(MAX_LEN - PREFIX.len() - 2));
        assert_eq!(at_limit.chars().count(), MAX_LEN);
        assert_eq!(parse(&at_limit), Err(ShareError::Version));
        // 201 do not, whatever else is wrong with the line.
        let over = format!("{at_limit}é");
        assert_eq!(over.chars().count(), MAX_LEN + 1);
        assert_eq!(parse(&over), Err(ShareError::TooLong));
        // A real line with a long tail.
        let tail = format!("{LINE}{}", " x".repeat(100));
        assert_eq!(parse(&tail), Err(ShareError::TooLong));
    }

    #[test]
    fn a_huge_line_is_refused_before_anything_else() {
        assert_eq!(parse(&"#".repeat(10_000)), Err(ShareError::TooLong));
        assert_eq!(parse(&"😀".repeat(5_000)), Err(ShareError::TooLong));
    }

    #[test]
    fn a_wrong_prefix_or_version_is_refused() {
        assert_eq!(
            parse(&LINE.replace("ironteams-theme", "foo")),
            Err(ShareError::NotATheme)
        );
        assert_eq!(parse(""), Err(ShareError::NotATheme));
        assert_eq!(
            parse(&LINE.replace("theme:1:", "theme:2:")),
            Err(ShareError::Version)
        );
        assert_eq!(
            parse(&LINE.replace("theme:1:", "theme:11:")),
            Err(ShareError::Version)
        );
    }

    #[test]
    fn names_are_checked() {
        use NameError::*;
        let long = "a".repeat(41);
        let cases = [
            ("", Empty),
            ("   ", Empty),
            (long.as_str(), TooLong),
            ("a:b", Colon),
            ("a\u{7}b", Hidden),
            ("a\u{202e}b", Hidden),
        ];
        for (name, want) in cases {
            assert_eq!(
                parse(&with_name(name)),
                Err(ShareError::Name(want)),
                "{name:?}"
            );
        }
        assert_eq!(
            parse(&with_name("a\u{200b}b")),
            Err(ShareError::Name(Hidden))
        );
        // 40 is allowed; surrounding white space is not part of the name.
        let forty = "b".repeat(40);
        assert_eq!(parse(&with_name(&forty)).unwrap().0, forty);
        assert_eq!(parse(&with_name("  Night ")).unwrap().0, "Night");
    }

    #[test]
    fn zero_width_joiners_are_allowed() {
        let name = "می\u{200c}خواهم \u{200d}x";
        assert_eq!(parse(&with_name(name)).unwrap().0, name);
        assert_eq!(check_name("a\u{200c}b"), Ok("a\u{200c}b"));
        assert_eq!(check_name("a\u{200d}b"), Ok("a\u{200d}b"));
    }

    #[test]
    fn every_listed_format_character_is_hidden() {
        for &(lo, hi) in CF {
            for v in [lo, hi] {
                let c = char::from_u32(v).unwrap();
                if v == 0x200c || v == 0x200d {
                    continue;
                }
                assert_eq!(
                    check_name(&format!("a{c}b")),
                    Err(NameError::Hidden),
                    "U+{v:04X}"
                );
            }
        }
    }

    #[test]
    fn colours_must_be_exactly_eight_hash_hex() {
        let seven = "ironteams-theme:1:n:#1d2b45,#e6ecf5,#2f4a75,#ffffff,#1c2430,#2f6fd6,#1f57b8";
        let nine = format!("{LINE},#000000");
        let bad_digit = LINE.replace("#d93f3f", "#12345g");
        let no_hash = LINE.replace("#d93f3f", "d93f3f");
        let short = LINE.replace("#d93f3f", "#d93f3");
        for line in [seven.to_string(), nine, bad_digit, no_hash, short] {
            assert_eq!(parse(&line), Err(ShareError::Colours), "{line}");
        }
        assert_eq!(
            parse("ironteams-theme:1:onlyname"),
            Err(ShareError::Colours)
        );
        assert_eq!(parse("ironteams-theme:1"), Err(ShareError::Colours));
    }

    #[test]
    fn every_code_is_distinct() {
        let all = [
            ShareError::TooLong,
            ShareError::NotATheme,
            ShareError::Version,
            ShareError::Name(NameError::Empty),
            ShareError::Name(NameError::TooLong),
            ShareError::Name(NameError::Colon),
            ShareError::Name(NameError::Hidden),
            ShareError::Colours,
            ShareError::NotAStyle,
            ShareError::BadKeys,
        ];
        let codes: std::collections::BTreeSet<&str> = all.iter().map(|e| e.code()).collect();
        assert_eq!(codes.len(), all.len());
        assert_eq!(ShareError::TooLong.code(), "too-long");
        assert_eq!(ShareError::Name(NameError::Hidden).code(), "name-hidden");
        assert_eq!(ShareError::NotAStyle.code(), "not-a-style");
        assert_eq!(ShareError::BadKeys.code(), "bad-keys");
    }

    // The style line.

    const CALM_LINE: &str = "ironteams-style:1:My calm:sh=3;sp=2;ed=lines;mo=0;nz=1;ab=side;mb=bar;lw=medium;hd=slim;lr=lines;ms=flat;th=moss";

    fn calm() -> &'static StyleDef {
        styles::builtins()
            .iter()
            .find(|d| d.id == styles::CALM_ID)
            .unwrap()
    }

    /// `def` as [`parse_style`] gives it: the line's name, no id.
    fn as_parsed(def: &StyleDef, name: &str) -> StyleDef {
        StyleDef {
            id: String::new(),
            name: name.to_string(),
            ..def.clone()
        }
    }

    fn export_def(name: &str, def: &StyleDef) -> String {
        export_style(
            name,
            def.seeds,
            def.normalize,
            def.choices,
            def.suggested_theme.as_deref(),
        )
    }

    /// A line named `Plain` with this value part.
    fn style_line(values: &str) -> String {
        format!("{STYLE_PREFIX}1:Plain:{values}")
    }

    fn parsed(values: &str) -> ParsedStyle {
        parse_style(&style_line(values)).unwrap_or_else(|e| panic!("{values}: {e:?}"))
    }

    #[test]
    fn export_style_writes_every_key_in_table_order() {
        assert_eq!(export_def("My calm", calm()), CALM_LINE);
        let classic = export_def("Classic", styles::classic());
        assert_eq!(
            classic,
            "ironteams-style:1:Classic:sh=2;sp=1;ed=mixed;mo=1;nz=0;ab=side;mb=bar;lw=medium;hd=tall;lr=lines;ms=bubbles"
        );
        let keys: Vec<&str> = CALM_LINE
            .rsplit_once(':')
            .unwrap()
            .1
            .split(';')
            .map(|p| p.split_once('=').unwrap().0)
            .collect();
        assert_eq!(keys, STYLE_KEYS);
    }

    #[test]
    fn export_style_writes_only_a_built_in_theme() {
        let c = styles::classic();
        let with = |theme| export_style("x", c.seeds, c.normalize, c.choices, theme);
        assert!(with(Some("builtin:moss")).ends_with(";ms=bubbles;th=moss"));
        assert!(with(Some("builtin:aubergine-night")).ends_with(";th=aubergine-night"));
        for theme in [
            None,
            Some("custom:1234"),
            Some("builtin:nope"),
            Some("moss"),
        ] {
            assert!(with(theme).ends_with(";ms=bubbles"), "{theme:?}");
        }
    }

    #[test]
    fn export_style_then_parse_style_round_trips() {
        for def in styles::builtins() {
            for name in ["My calm", "هادي", "Dusk (2)", "a"] {
                let got = parse_style(&export_def(name, def)).unwrap();
                assert_eq!(got.name, name);
                assert_eq!(got.def, as_parsed(def, name));
                assert!(got.ignored.is_empty() && got.fallbacks.is_empty());
            }
        }
        // Every value of every key.
        let mut defs = Vec::new();
        let c = styles::classic();
        for shape in 0..=styles::SHAPE_MAX {
            defs.push(StyleChanges {
                shape: Some(shape),
                ..Default::default()
            });
        }
        for spacing in 0..=styles::SPACING_MAX {
            defs.push(StyleChanges {
                spacing: Some(spacing),
                ..Default::default()
            });
        }
        for motion in 0..=styles::MOTION_MAX {
            defs.push(StyleChanges {
                motion: Some(motion),
                ..Default::default()
            });
        }
        for normalize in [false, true] {
            defs.push(StyleChanges {
                normalize: Some(normalize),
                ..Default::default()
            });
        }
        for &v in Edges::ALL {
            defs.push(StyleChanges {
                edges: Some(v),
                ..Default::default()
            });
        }
        for &v in AppBar::ALL {
            defs.push(StyleChanges {
                app_bar: Some(v),
                ..Default::default()
            });
        }
        for &v in MessageBox::ALL {
            defs.push(StyleChanges {
                message_box: Some(v),
                ..Default::default()
            });
        }
        for &v in ListWidth::ALL {
            defs.push(StyleChanges {
                list_width: Some(v),
                ..Default::default()
            });
        }
        for &v in Header::ALL {
            defs.push(StyleChanges {
                header: Some(v),
                ..Default::default()
            });
        }
        for &v in ListRows::ALL {
            defs.push(StyleChanges {
                list_rows: Some(v),
                ..Default::default()
            });
        }
        for &v in Messages::ALL {
            defs.push(StyleChanges {
                messages: Some(v),
                ..Default::default()
            });
        }
        for changes in defs {
            let def = changes.apply(c);
            let got = parse_style(&export_def("x", &def)).unwrap();
            assert_eq!(got.def, as_parsed(&def, "x"), "{changes:?}");
        }
        for theme in themes::builtins() {
            let def = StyleDef {
                suggested_theme: Some(theme.id.clone()),
                ..c.clone()
            };
            let got = parse_style(&export_def("x", &def)).unwrap();
            assert_eq!(got.def.suggested_theme.as_deref(), Some(theme.id.as_str()));
            assert!(got.ignored.is_empty());
        }
    }

    #[test]
    fn the_documented_example_is_calm() {
        let line = "ironteams-style:1:My calm:sh=3;sp=2;ed=lines;mo=0;nz=1;hd=slim;ms=flat;th=moss";
        let got = parse_style(line).unwrap();
        assert_eq!(got.def, as_parsed(calm(), "My calm"));
        assert!(got.ignored.is_empty() && got.fallbacks.is_empty());
    }

    #[test]
    fn each_key_sets_its_own_field_and_a_missing_key_takes_classic() {
        let c = styles::classic();
        assert_eq!(parsed("").def, as_parsed(c, "Plain"));
        let cases = [
            (
                "sh=0",
                StyleChanges {
                    shape: Some(0),
                    ..Default::default()
                },
            ),
            (
                "sh=4",
                StyleChanges {
                    shape: Some(4),
                    ..Default::default()
                },
            ),
            (
                "sp=0",
                StyleChanges {
                    spacing: Some(0),
                    ..Default::default()
                },
            ),
            (
                "sp=2",
                StyleChanges {
                    spacing: Some(2),
                    ..Default::default()
                },
            ),
            (
                "ed=lines",
                StyleChanges {
                    edges: Some(Edges::Lines),
                    ..Default::default()
                },
            ),
            (
                "mo=0",
                StyleChanges {
                    motion: Some(0),
                    ..Default::default()
                },
            ),
            (
                "mo=2",
                StyleChanges {
                    motion: Some(2),
                    ..Default::default()
                },
            ),
            (
                "nz=1",
                StyleChanges {
                    normalize: Some(true),
                    ..Default::default()
                },
            ),
            (
                "ab=top",
                StyleChanges {
                    app_bar: Some(AppBar::Top),
                    ..Default::default()
                },
            ),
            (
                "ab=icons",
                StyleChanges {
                    app_bar: Some(AppBar::Icons),
                    ..Default::default()
                },
            ),
            (
                "mb=float",
                StyleChanges {
                    message_box: Some(MessageBox::Floating),
                    ..Default::default()
                },
            ),
            (
                "lw=narrow",
                StyleChanges {
                    list_width: Some(ListWidth::Narrow),
                    ..Default::default()
                },
            ),
            (
                "lw=wide",
                StyleChanges {
                    list_width: Some(ListWidth::Wide),
                    ..Default::default()
                },
            ),
            (
                "hd=slim",
                StyleChanges {
                    header: Some(Header::Slim),
                    ..Default::default()
                },
            ),
            (
                "lr=cards",
                StyleChanges {
                    list_rows: Some(ListRows::Cards),
                    ..Default::default()
                },
            ),
            (
                "ms=flat",
                StyleChanges {
                    messages: Some(Messages::Flat),
                    ..Default::default()
                },
            ),
            (
                "ms=dense",
                StyleChanges {
                    messages: Some(Messages::DenseLines),
                    ..Default::default()
                },
            ),
        ];
        for (values, changes) in cases {
            let got = parsed(values);
            assert_eq!(got.def, as_parsed(&changes.apply(c), "Plain"), "{values}");
            assert!(
                got.ignored.is_empty() && got.fallbacks.is_empty(),
                "{values}"
            );
        }
        let got = parsed("th=glacier");
        assert_eq!(got.def.suggested_theme.as_deref(), Some("builtin:glacier"));
        assert_eq!(got.def.seeds, c.seeds);
    }

    #[test]
    fn out_of_range_and_unknown_values_take_classic_and_are_listed() {
        let got = parsed("sh=5;sp=3;ed=dots;mo=9;nz=2;ab=bottom;mb=;lw=03;hd=+1;lr=-1;ms=compact");
        assert_eq!(got.def, as_parsed(styles::classic(), "Plain"));
        assert_eq!(
            got.fallbacks,
            [
                ("sh", "5"),
                ("sp", "3"),
                ("ed", "dots"),
                ("mo", "9"),
                ("nz", "2"),
                ("ab", "bottom"),
                ("mb", ""),
                ("lw", "03"),
                ("hd", "+1"),
                ("lr", "-1"),
                ("ms", "compact"),
            ]
            .map(|(k, v)| (k, v.to_string()))
        );
        assert!(got.ignored.is_empty());
        // Numbers are a single digit: no sign, no leading zero, no other spelling.
        for v in ["+1", "01", "1.0", " ", "١"] {
            let got = parsed(&format!("sh={v}"));
            assert_eq!(got.def.seeds.shape, 2, "{v:?}");
            assert_eq!(got.fallbacks.len(), 1, "{v:?}");
        }
        // A listed value is cleaned like a name.
        assert_eq!(
            parsed("ed=li\u{202e}nes\u{7}").fallbacks,
            [("ed", "lines".to_string())]
        );
        // Good keys beside a bad one still apply.
        let got = parsed("sh=9;sp=0");
        assert_eq!((got.def.seeds.shape, got.def.seeds.spacing), (2, 0));
    }

    #[test]
    fn unknown_keys_are_ignored_and_listed_cleaned() {
        let got = parsed("zz=1;sh=0;Sh=4;x\u{202e}y\u{7}=2;new-key=anything;zz=2");
        assert_eq!(got.def.seeds.shape, 0);
        assert_eq!(got.ignored, ["zz", "Sh", "xy", "new-key"]);
        assert!(got.fallbacks.is_empty());
        // A key that cleans to nothing is not listed; a long one is cut.
        assert!(parsed("\u{202e}=1").ignored.is_empty());
        let long = "k".repeat(60);
        assert_eq!(
            parsed(&format!("{long}=1")).ignored,
            [long[..NAME_MAX].to_string()]
        );
    }

    #[test]
    fn a_repeated_key_keeps_its_first_value() {
        let got = parsed("sh=0;sh=4;ms=flat;ms=dense");
        assert_eq!(got.def.seeds.shape, 0);
        assert_eq!(got.def.choices.messages, Messages::Flat);
        assert_eq!(got.ignored, ["sh", "ms"]);
        // A bad first value still wins: the key falls back to Classic.
        let got = parsed("sh=9;sh=0");
        assert_eq!(got.def.seeds.shape, 2);
        assert_eq!(got.fallbacks, [("sh", "9".to_string())]);
        assert_eq!(got.ignored, ["sh"]);
    }

    #[test]
    fn a_theme_that_is_not_built_in_is_ignored_and_listed() {
        for (value, listed) in [
            ("nope", "th=nope"),
            ("", "th="),
            ("custom", "th=custom"),
            ("Moss", "th=Moss"),
        ] {
            let got = parsed(&format!("sh=0;th={value}"));
            assert_eq!(got.def.suggested_theme, None, "{value:?}");
            assert_eq!(got.def.seeds.shape, 0);
            assert_eq!(got.ignored, [listed], "{value:?}");
            assert!(got.fallbacks.is_empty());
        }
    }

    #[test]
    fn white_space_and_empty_pairs_are_allowed() {
        let line = format!("  \n{STYLE_PREFIX}1: Plain : sh = 0 ;; ms=flat;\t ");
        let got = parse_style(&line).unwrap();
        assert_eq!(got.name, "Plain");
        assert_eq!(got.def.seeds.shape, 0);
        assert_eq!(got.def.choices.messages, Messages::Flat);
    }

    #[test]
    fn a_wrong_style_prefix_or_version_is_refused() {
        let theme_line = with_name("Night shift");
        for line in [
            "",
            "hello",
            theme_line.as_str(),
            "ironteams-styles:1:x:sh=1",
        ] {
            assert_eq!(parse_style(line), Err(ShareError::NotAStyle), "{line}");
        }
        assert_eq!(parse(CALM_LINE), Err(ShareError::NotATheme));
        for version in ["2", "11", "0", "", "1.0", "v1"] {
            let line = CALM_LINE.replace("style:1:", &format!("style:{version}:"));
            assert_eq!(parse_style(&line), Err(ShareError::Version), "{line}");
        }
        assert_eq!(parse_style("ironteams-style:"), Err(ShareError::Version));
    }

    #[test]
    fn a_value_part_that_is_not_key_value_pairs_is_refused() {
        for values in ["sh", "sh=3;sp", "=3", "sh=3; =1", "sh 3"] {
            assert_eq!(
                parse_style(&style_line(values)),
                Err(ShareError::BadKeys),
                "{values}"
            );
        }
        // No value part at all.
        assert_eq!(
            parse_style("ironteams-style:1:Plain"),
            Err(ShareError::BadKeys)
        );
        assert_eq!(parse_style("ironteams-style:1"), Err(ShareError::BadKeys));
    }

    #[test]
    fn style_names_are_checked() {
        let at = |name: &str| parse_style(&format!("{STYLE_PREFIX}1:{name}:sh=0"));
        assert_eq!(at(""), Err(ShareError::Name(NameError::Empty)));
        assert_eq!(
            at(&"a".repeat(41)),
            Err(ShareError::Name(NameError::TooLong))
        );
        assert_eq!(at("a:b"), Err(ShareError::Name(NameError::Colon)));
        assert_eq!(at("a\u{202e}b"), Err(ShareError::Name(NameError::Hidden)));
        assert_eq!(at("a;b=c").unwrap().name, "a;b=c");
    }

    #[test]
    fn a_style_line_over_300_scalar_values_is_refused_first() {
        // 300 scalar values pass the length check (this one fails on its version instead).
        let at_limit = format!(
            "{STYLE_PREFIX}2:{}",
            "é".repeat(STYLE_MAX_LEN - STYLE_PREFIX.len() - 2)
        );
        assert_eq!(at_limit.chars().count(), STYLE_MAX_LEN);
        assert_eq!(parse_style(&at_limit), Err(ShareError::Version));
        let over = format!("{at_limit}é");
        assert_eq!(parse_style(&over), Err(ShareError::TooLong));
        // A real line with a long tail of unknown keys.
        let tail = format!("{CALM_LINE}{}", ";zz=1".repeat(40));
        assert_eq!(parse_style(&tail), Err(ShareError::TooLong));
        // A huge line, in bytes or in scalar values.
        assert_eq!(parse_style(&"=".repeat(10_000)), Err(ShareError::TooLong));
        assert_eq!(
            parse_style(&"😀".repeat(STYLE_MAX_BYTES)),
            Err(ShareError::TooLong)
        );
    }

    #[test]
    fn the_longest_line_today_fits_with_room_to_spare() {
        let longest_theme = themes::builtins()
            .iter()
            .map(|t| t.id.as_str())
            .max_by_key(|id| id.len())
            .unwrap();
        let def = StyleDef {
            seeds: Seeds {
                shape: 4,
                spacing: 2,
                edges: Edges::Mixed,
                motion: 2,
            },
            normalize: true,
            choices: Choices {
                app_bar: AppBar::Icons,
                message_box: MessageBox::Floating,
                list_width: ListWidth::Medium,
                header: Header::Tall,
                list_rows: ListRows::Lines,
                messages: Messages::Bubbles,
            },
            suggested_theme: Some(longest_theme.to_string()),
            ..styles::classic().clone()
        };
        let name = "ع".repeat(NAME_MAX);
        let line = export_def(&name, &def);
        assert!(line.chars().count() <= 200, "{}", line.chars().count());
        assert!(line.len() <= STYLE_MAX_BYTES / 2, "{}", line.len());
        assert_eq!(parse_style(&line).unwrap().def, as_parsed(&def, &name));
    }
}
