//! Putting dictated text into a message box's draft (backend/dictation.rs): one edit at the
//! cursor, with a space on each side where the text would otherwise touch a word.

use super::inline_images;

/// `draft` with `text` (trimmed) put at byte offset `caret` (clamped, and moved back to a
/// character boundary), and the offset just after the text. A space goes before it unless the
/// cursor is at the start or after white space, and after it unless the cursor is at the end or
/// before white space. A cursor on an image line (a line that is only its marker) puts the text on
/// a line of its own after the image, so the image stays a line of its own. Nothing is replaced:
/// a selection stays, and the text goes next to it.
pub(crate) fn insert(draft: &str, caret: usize, text: &str) -> (String, usize) {
    let text = text.trim();
    let mut at = caret.min(draft.len());
    while !draft.is_char_boundary(at) {
        at -= 1;
    }
    if text.is_empty() {
        return (draft.to_owned(), at);
    }
    let mut out = String::with_capacity(draft.len() + text.len() + 2);
    let line_start = draft[..at].rfind('\n').map_or(0, |i| i + 1);
    let line_end = draft[at..].find('\n').map_or(draft.len(), |i| at + i);
    if inline_images::slot_of_line(&draft[line_start..line_end]).is_some() {
        out.push_str(&draft[..line_end]);
        out.push('\n');
        out.push_str(text);
        let caret = out.len();
        out.push_str(&draft[line_end..]);
        return (out, caret);
    }
    let (before, after) = draft.split_at(at);
    out.push_str(before);
    if before
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
    {
        out.push(' ');
    }
    out.push_str(text);
    let caret = out.len();
    if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        out.push(' ');
    }
    out.push_str(after);
    (out, caret)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(draft: &str, caret: usize, text: &str) -> (String, usize) {
        insert(draft, caret, text)
    }

    #[test]
    fn an_empty_box_takes_the_text_as_it_is() {
        assert_eq!(
            put("", 0, "  مرحبا يا فريق "),
            ("مرحبا يا فريق".into(), "مرحبا يا فريق".len())
        );
        assert_eq!(put("", 0, "hello"), ("hello".into(), 5));
    }

    #[test]
    fn the_text_is_spaced_from_the_words_around_the_cursor() {
        // Between two words.
        assert_eq!(put("abcdef", 3, "X"), ("abc X def".into(), 5));
        // At the end, after a word; after a space.
        assert_eq!(put("hi", 2, "there"), ("hi there".into(), 8));
        assert_eq!(put("hi ", 3, "there"), ("hi there".into(), 8));
        // At the start, before a word; before a new line.
        assert_eq!(put("world", 0, "hello"), ("hello world".into(), 5));
        assert_eq!(put("a\nb", 1, "x"), ("a x\nb".into(), 3));
    }

    #[test]
    fn a_cursor_inside_a_character_moves_back_to_its_start() {
        // "م" is two bytes: offset 1 is inside it.
        let (text, caret) = put("مم", 1, "x");
        assert_eq!(text, "x مم");
        assert_eq!(caret, 1);
        // Past the end is the end.
        assert_eq!(put("ab", 99, "c"), ("ab c".into(), 4));
    }

    #[test]
    fn arabic_and_english_mix_keeps_both_scripts() {
        let (text, caret) = put("تمام", "تمام".len(), "the deploy بكرة");
        assert_eq!(text, "تمام the deploy بكرة");
        assert_eq!(caret, text.len());
    }

    #[test]
    fn on_an_image_line_the_text_goes_on_a_line_after_the_image() {
        let img = inline_images::marker(3);
        let draft = format!("ab\n{img}\ncd");
        // The cursor right after the marker, on the image's line.
        let at = draft.find(img).unwrap() + img.len_utf8();
        let (text, caret) = put(&draft, at, "said");
        assert_eq!(text, format!("ab\n{img}\nsaid\ncd"));
        assert_eq!(&text[..caret], format!("ab\n{img}\nsaid"));
        assert!(
            inline_images::has_images(&text),
            "the image is still a line"
        );
        // Before the marker, too.
        let (text, _) = put(&draft, 3, "said");
        assert_eq!(text, format!("ab\n{img}\nsaid\ncd"));
    }

    #[test]
    fn nothing_to_insert_leaves_the_draft() {
        assert_eq!(put("abc", 2, "   "), ("abc".into(), 2));
    }
}
