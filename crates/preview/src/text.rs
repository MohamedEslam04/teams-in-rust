//! Plain-text helpers for the viewers: decoding bytes to text and re-indenting JSON.

/// JSON larger than this is shown as it is (re-indenting a huge file would stall the viewer).
const MAX_JSON_BYTES: usize = 5 * 1024 * 1024;

/// Decodes the bytes of a text file: UTF-8 (a leading BOM is dropped), UTF-16 with a BOM
/// (little or big endian), otherwise UTF-8 with invalid sequences replaced by U+FFFD.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, u16::from_be_bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Decodes UTF-16 code units made from byte pairs by `unit` (a stray last byte is ignored).
fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = bytes.chunks_exact(2).map(|p| unit([p[0], p[1]]));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Re-indents JSON with two spaces, keeping the key order of the file. Returns `None` when
/// `text` is not valid JSON or is larger than 5 MB.
///
/// This is a token re-indenter rather than a `serde_json::Value` round trip, because `Value`
/// sorts the keys unless serde_json's `preserve_order` feature is on (and it is not).
pub fn pretty_json(text: &str) -> Option<String> {
    if text.len() > MAX_JSON_BYTES {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;

    let mut out = String::with_capacity(text.len() + text.len() / 2);
    let mut depth = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => copy_string(&mut chars, &mut out)?,
            '{' | '[' => {
                out.push(c);
                while chars.next_if(|w| w.is_whitespace()).is_some() {}
                let close = if c == '{' { '}' } else { ']' };
                if let Some(close) = chars.next_if_eq(&close) {
                    out.push(close);
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    Some(out)
}

/// Copies a string literal (the opening quote was already consumed) to `out`, escapes intact.
fn copy_string(chars: &mut impl Iterator<Item = char>, out: &mut String) -> Option<()> {
    out.push('"');
    loop {
        let c = chars.next()?;
        out.push(c);
        match c {
            '\\' => out.push(chars.next()?),
            '"' => return Some(()),
            _ => {}
        }
    }
}

/// Starts a new line indented by `depth` levels.
fn newline(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_utf8_and_strips_bom() {
        assert_eq!(decode_text(b"hello"), "hello");
        assert_eq!(decode_text(b"\xEF\xBB\xBFhello"), "hello");
        assert_eq!(decode_text("مرحبا".as_bytes()), "مرحبا");
    }

    #[test]
    fn decodes_utf16_both_endians() {
        let le: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("hi é".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("hi é".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(decode_text(&le), "hi é");
        assert_eq!(decode_text(&be), "hi é");
    }

    #[test]
    fn utf16_ignores_a_stray_byte_and_replaces_lone_surrogates() {
        assert_eq!(decode_text(&[0xFF, 0xFE, b'a', 0, b'b']), "a");
        assert_eq!(decode_text(&[0xFF, 0xFE, 0x00, 0xD8]), "\u{FFFD}");
    }

    #[test]
    fn invalid_utf8_is_replaced_not_dropped() {
        assert_eq!(decode_text(b"a\xFFb"), "a\u{FFFD}b");
    }

    #[test]
    fn json_keeps_key_order_and_indents() {
        let out = pretty_json(r#"{"b":1,"a":[1,2],"c":{"z":true,"y":null}}"#).unwrap();
        let expected = "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ],\n  \"c\": {\n    \"z\": true,\n    \"y\": null\n  }\n}";
        assert_eq!(out, expected);
    }

    #[test]
    fn json_empty_containers_stay_compact() {
        assert_eq!(pretty_json("{}").unwrap(), "{}");
        assert_eq!(pretty_json("[ ]").unwrap(), "[]");
        assert_eq!(
            pretty_json(r#"{"a": {}, "b": [ ]}"#).unwrap(),
            "{\n  \"a\": {},\n  \"b\": []\n}"
        );
    }

    #[test]
    fn json_strings_are_copied_verbatim() {
        let out = pretty_json(r#"{"k":"a\"b, {c}: [d]\\","e":"A"}"#).unwrap();
        assert!(out.contains(r#""a\"b, {c}: [d]\\""#), "{out}");
        assert!(out.contains(r#""A""#), "{out}");
        let again = pretty_json(&out).unwrap();
        assert_eq!(again, out);
    }

    #[test]
    fn json_handles_unicode_and_arabic() {
        let out = pretty_json(r#"{"اسم":"محمد","emoji":"😀"}"#).unwrap();
        assert_eq!(out, "{\n  \"اسم\": \"محمد\",\n  \"emoji\": \"😀\"\n}");
    }

    #[test]
    fn json_scalars_and_whitespace() {
        assert_eq!(pretty_json("  42 \n").unwrap(), "42");
        assert_eq!(pretty_json("\"x\"").unwrap(), "\"x\"");
        assert_eq!(
            pretty_json("[1, -2.5e3, false]").unwrap(),
            "[\n  1,\n  -2.5e3,\n  false\n]"
        );
    }

    #[test]
    fn invalid_json_is_none() {
        for bad in [
            "",
            "{",
            "{\"a\":}",
            "[1,]",
            "hello",
            "{'a':1}",
            "{\"a\":1} x",
        ] {
            assert_eq!(pretty_json(bad), None, "{bad}");
        }
    }

    #[test]
    fn huge_json_is_none() {
        let big = format!("[{}0]", "0,".repeat(MAX_JSON_BYTES / 2));
        assert!(big.len() > MAX_JSON_BYTES);
        assert_eq!(pretty_json(&big), None);
    }
}
