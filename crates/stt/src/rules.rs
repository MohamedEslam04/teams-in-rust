//! Marking uncertain text (design section 6). Pure functions; nothing is hidden (D4), a marked
//! segment is only shown as a link that plays the message from the segment.

use std::sync::OnceLock;

use crate::runner::Segment;

// The warning threshold and its test live in the crate root, outside the `engine` feature, so a
// reader of stored transcripts (the MCP server, feature `db` only) applies the same rule.
pub use crate::{MEAN_P_WARN, warn};
/// More characters per second of segment time than this marks the segment (provisional).
pub const MAX_CHARS_PER_SEC: f32 = 25.0;
/// A sequence of this many words (provisional) ...
pub const REPEAT_WORDS: usize = 3;
/// ... repeated this many times in a row marks the segment (provisional).
pub const REPEAT_TIMES: usize = 3;

/// The shortest segment time a rate is measured over, so a zero-length segment does not divide by
/// zero.
const MIN_SECS: f32 = 0.5;

pub(crate) const PHRASES: &str = include_str!("hallucinations.txt");

/// Normal form for comparing text: lower case, Arabic diacritics and tatweel removed, the alef
/// forms unified, every other character that is not a letter or digit a space, spaces collapsed.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gap = true;
    for c in s.chars().flat_map(char::to_lowercase) {
        let c = match c {
            // Fathatan to sukun, the superscript alef, and tatweel.
            '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{0640}' => continue,
            '\u{0623}' | '\u{0625}' | '\u{0622}' | '\u{0671}' => '\u{0627}',
            c => c,
        };
        if c.is_alphanumeric() {
            out.push(c);
            gap = false;
        } else if !gap {
            out.push(' ');
            gap = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// The same `REPEAT_WORDS`-word sequence `REPEAT_TIMES` or more times in a row.
pub fn repeats(text: &str) -> bool {
    let folded = fold(text);
    let words: Vec<&str> = folded.split(' ').collect();
    let span = REPEAT_WORDS * REPEAT_TIMES;
    words.windows(span).any(|w| {
        let first = &w[..REPEAT_WORDS];
        w.chunks(REPEAT_WORDS).all(|c| c == first)
    })
}

/// More than `MAX_CHARS_PER_SEC` characters per second of segment time, the time being at least
/// half a second.
pub fn too_fast(seg: &Segment) -> bool {
    let secs = ((seg.t1_ms - seg.t0_ms) as f32 / 1000.0).max(MIN_SECS);
    seg.text.trim().chars().count() as f32 / secs > MAX_CHARS_PER_SEC
}

/// The folded lines of `hallucinations.txt`.
fn phrases() -> &'static [String] {
    static FOLDED: OnceLock<Vec<String>> = OnceLock::new();
    FOLDED.get_or_init(|| {
        PHRASES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(fold)
            .filter(|p| !p.is_empty())
            .collect()
    })
}

/// The folded text contains a folded line of `hallucinations.txt`.
pub fn is_hallucination(text: &str) -> bool {
    let text = fold(text);
    phrases().iter().any(|p| text.contains(p.as_str()))
}

/// The whole folded text is a folded line of `hallucinations.txt`. Dictation drops only such a
/// segment: a real sentence that merely contains a phrase stays (`is_hallucination` would match
/// it, which is fine for a mark but not for deleting what the user said).
pub fn is_hallucination_line(text: &str) -> bool {
    let text = fold(text);
    phrases().iter().any(|p| *p == text)
}

/// A segment is marked low-confidence when any rule holds.
pub fn low(seg: &Segment) -> bool {
    repeats(&seg.text) || too_fast(seg) || is_hallucination(&seg.text)
}
