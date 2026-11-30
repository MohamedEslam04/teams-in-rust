//! Marking uncertain text (design section 6). Pure functions; nothing is hidden (D4), a marked
//! segment is only shown as a link that plays the message from the segment.

use std::sync::OnceLock;

use crate::runner::Segment;

/// A message whose `mean_p` is below this shows one warning. Zero never warns: the real value
/// comes from the D8 accuracy run (slice 7).
pub const MEAN_P_WARN: f32 = 0.0;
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

/// The folded text contains a folded line of `hallucinations.txt`.
pub fn is_hallucination(text: &str) -> bool {
    static FOLDED: OnceLock<Vec<String>> = OnceLock::new();
    let phrases = FOLDED.get_or_init(|| {
        PHRASES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(fold)
            .filter(|p| !p.is_empty())
            .collect()
    });
    let text = fold(text);
    phrases.iter().any(|p| text.contains(p.as_str()))
}

/// A segment is marked low-confidence when any rule holds.
pub fn low(seg: &Segment) -> bool {
    repeats(&seg.text) || too_fast(seg) || is_hallucination(&seg.text)
}

/// Whether a message's `mean_p` earns the one warning for the whole message.
pub fn warn(mean_p: f32) -> bool {
    mean_p < MEAN_P_WARN
}
