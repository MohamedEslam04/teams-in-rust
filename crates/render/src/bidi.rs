//! Keeps English runs readable inside right-to-left lines.
//!
//! In an Arabic line, the Unicode bidi algorithm places the neutral characters next to an
//! English run (`(`, `:`, `-`, `/`, `,`) by the line's direction, so `(text, number, file)` or
//! `AGH-12162: https://...` comes out scrambled in Teams. Wrapping each English run of a
//! right-to-left block in the invisible isolate marks U+2066 (left-to-right isolate) and
//! U+2069 (pop directional isolate) makes the browser lay the run out on its own, left to
//! right, as one piece in the Arabic line. Left-to-right blocks are left alone.

use crate::rich::{RichBlock, RichDoc, RichList};
use crate::{Dir, Span, text_direction};
use unicode_bidi::BidiClass;

/// LEFT-TO-RIGHT ISOLATE.
pub const LRI: char = '\u{2066}';
/// POP DIRECTIONAL ISOLATE.
pub const PDI: char = '\u{2069}';

/// Isolates the English runs of every right-to-left paragraph, heading, quote, list item and
/// table cell of `doc` (see the module docs). Code blocks are left as typed.
pub fn isolate_ltr_runs(doc: &mut RichDoc) {
    for b in &mut doc.blocks {
        match b {
            RichBlock::Paragraph(spans)
            | RichBlock::Quote(spans)
            | RichBlock::Heading { spans, .. } => isolate_spans(spans),
            RichBlock::List(l) => isolate_list(l),
            RichBlock::Table(t) => t
                .rows
                .iter_mut()
                .flatten()
                .for_each(|c| isolate_spans(&mut c.spans)),
            RichBlock::Code { .. } | RichBlock::Rule | RichBlock::Image { .. } => {}
        }
    }
}

fn isolate_list(l: &mut RichList) {
    for item in &mut l.items {
        isolate_spans(&mut item.spans);
        item.children.iter_mut().for_each(isolate_list);
    }
}

/// Isolates the English runs of one block's spans when the block reads right to left. A run
/// may cross spans (`the **judge** service`): its marks then sit in different spans, which
/// the browser still reads as one isolate.
fn isolate_spans(spans: &mut [Span]) {
    let text: String = spans.iter().map(|s| s.text.as_str()).collect();
    if text_direction(&text) != Some(Dir::Rtl) {
        return;
    }
    let runs = ltr_runs(&text);
    if runs.is_empty() {
        return;
    }
    // Every mark as (byte offset in `text`, mark), applied from the end so earlier offsets
    // stay valid.
    let mut marks: Vec<(usize, char)> = runs
        .iter()
        .flat_map(|&(start, end)| [(start, LRI), (end, PDI)])
        .collect();
    marks.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let bounds: Vec<(usize, usize)> = spans
        .iter()
        .scan(0, |at, s| {
            let start = *at;
            *at += s.text.len();
            Some((start, *at))
        })
        .collect();
    for (pos, mark) in marks {
        // An opening mark goes into the span the run starts in, a closing one into the span
        // it ends in, so a whole link keeps both marks inside its text.
        let found = bounds.iter().position(|&(s, e)| {
            if mark == LRI {
                s <= pos && pos < e
            } else {
                s < pos && pos <= e
            }
        });
        if let Some(i) = found {
            spans[i].text.insert(pos - bounds[i].0, mark);
        }
    }
}

/// The byte ranges of the English runs of `text`: from a left-to-right letter to the last
/// left-to-right letter or digit before a right-to-left letter or a line break. Spaces and
/// punctuation inside a run stay in it (`text, number`); at its edges they stay outside, so
/// brackets and commas around it follow the Arabic line. A run of digits alone is not one: the
/// bidi algorithm already keeps numbers in order. Private-use characters (the placeholders of
/// mentions) neither start nor end a run.
pub(crate) fn ltr_runs(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut run: Option<(usize, usize)> = None;
    for (i, c) in text.char_indices() {
        let end = i + c.len_utf8();
        if ('\u{E000}'..='\u{F8FF}').contains(&c) {
            continue;
        }
        match unicode_bidi::bidi_class(c) {
            BidiClass::L => match &mut run {
                Some((_, last)) => *last = end,
                None => run = Some((i, end)),
            },
            BidiClass::EN | BidiClass::AN => {
                if let Some((_, last)) = &mut run {
                    *last = end;
                }
            }
            BidiClass::R | BidiClass::AL | BidiClass::B | BidiClass::S => {
                out.extend(run.take());
            }
            _ if c == '\n' => out.extend(run.take()),
            _ => {}
        }
    }
    out.extend(run);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(text: &str) -> Vec<&str> {
        ltr_runs(text)
            .into_iter()
            .map(|(s, e)| &text[s..e])
            .collect()
    }

    fn para(text: &str) -> Vec<Span> {
        vec![Span {
            text: text.into(),
            style: Default::default(),
            link: None,
            mention: None,
        }]
    }

    #[test]
    fn english_runs_keep_their_inner_punctuation_and_leave_the_edges() {
        assert_eq!(
            runs("يقدر يضيف ticket fields بتاعته (text, number, date, file)، يقفلها"),
            ["ticket fields", "text, number, date, file"]
        );
        assert_eq!(
            runs("AGH-12162: https://linear.app/velents/issue/AGH-12162 جاهز"),
            ["AGH-12162: https://linear.app/velents/issue/AGH-12162"]
        );
        assert_eq!(runs("عندي 3 تيكتس"), Vec::<&str>::new());
        assert_eq!(runs("one\nاتنين two"), ["one", "two"]);
    }

    #[test]
    fn a_right_to_left_line_gets_its_english_runs_isolated() {
        let mut spans = para("الـ judge service بترجع 503");
        isolate_spans(&mut spans);
        assert_eq!(
            spans[0].text,
            format!("الـ {LRI}judge service{PDI} بترجع 503")
        );
        assert_eq!(
            crate::strip_bidi_controls(&spans[0].text),
            "الـ judge service بترجع 503"
        );
    }

    #[test]
    fn a_left_to_right_line_is_left_alone() {
        let mut spans = para("PR (main): https://x.y — تمام");
        isolate_spans(&mut spans);
        assert_eq!(spans[0].text, "PR (main): https://x.y — تمام");
    }

    #[test]
    fn a_run_across_spans_puts_each_mark_in_its_own_span() {
        let mut spans = para("شوف ");
        spans.push(Span {
            text: "AGH-1".into(),
            style: Default::default(),
            link: Some("https://l/AGH-1".into()),
            mention: None,
        });
        spans.extend(para(" and more بكرة"));
        isolate_spans(&mut spans);
        assert_eq!(spans[0].text, "شوف ");
        assert_eq!(spans[1].text, format!("{LRI}AGH-1"));
        assert_eq!(spans[2].text, format!(" and more{PDI} بكرة"));
    }

    #[test]
    fn mention_placeholders_neither_start_nor_end_a_run() {
        assert_eq!(runs("شكرا \u{E000}0\u{E001} على الـ fix"), ["fix"]);
    }
}
