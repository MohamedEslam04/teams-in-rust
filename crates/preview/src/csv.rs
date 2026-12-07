//! A small RFC 4180 CSV reader for the spreadsheet viewer (no dependency).

use std::iter::Peekable;
use std::str::Chars;

use crate::sheet::{MAX_COLS, MAX_ROWS, Sheet, normalize};
use crate::text::decode_text;

/// Delimiters tried, in order of preference when counts tie.
const DELIMITERS: [char; 4] = [',', ';', '\t', '|'];

/// How much of the first line is looked at when guessing the delimiter.
const SNIFF_BYTES: usize = 8 * 1024;

/// Parses a CSV or TSV file into one sheet called `Sheet1`. The text is decoded with
/// [`decode_text`], the delimiter (`,` `;` tab or `|`) is guessed from the first line, quoted
/// fields may hold delimiters, doubled quotes and line breaks. At most `MAX_ROWS` rows and
/// `MAX_COLS` columns are kept (`truncated` says if something was cut); blank lines are skipped.
pub fn parse_csv(bytes: &[u8]) -> Sheet {
    let text = decode_text(bytes);
    let mut records = Records {
        chars: text.chars().peekable(),
        delimiter: sniff_delimiter(&text),
    };
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut truncated = false;
    while let Some(mut record) = records.next_record() {
        if rows.len() == MAX_ROWS {
            truncated = true;
            break;
        }
        if record.len() > MAX_COLS {
            record.truncate(MAX_COLS);
            truncated = true;
        }
        rows.push(record);
    }
    normalize(&mut rows);
    tracing::debug!(rows = rows.len(), truncated, "preview: parsed csv");
    Sheet {
        name: "Sheet1".into(),
        rows,
        truncated,
    }
}

/// The delimiter that appears most often (outside quotes) in the first line; `,` if none does.
fn sniff_delimiter(text: &str) -> char {
    let mut counts = [0usize; DELIMITERS.len()];
    let mut in_quotes = false;
    let head = text.char_indices().take_while(|(i, _)| *i < SNIFF_BYTES);
    for (_, c) in head {
        match c {
            '"' => in_quotes = !in_quotes,
            '\n' | '\r' if !in_quotes => break,
            c if !in_quotes => {
                if let Some(i) = DELIMITERS.iter().position(|d| *d == c) {
                    counts[i] += 1;
                }
            }
            _ => {}
        }
    }
    let (best, _) = counts.iter().enumerate().fold(
        (0, 0),
        |(bi, bc), (i, &c)| {
            if c > bc { (i, c) } else { (bi, bc) }
        },
    );
    DELIMITERS[best]
}

/// Reads records (rows of fields) one at a time.
struct Records<'a> {
    chars: Peekable<Chars<'a>>,
    delimiter: char,
}

impl Records<'_> {
    /// The next non-blank record, or `None` at the end of the text.
    fn next_record(&mut self) -> Option<Vec<String>> {
        loop {
            let mut record = Vec::new();
            let mut field = String::new();
            let mut quoted = false; // the current field started with a quote
            let mut in_quotes = false;
            let mut seen = false; // anything but a line break was read for this record
            let mut ended = false;
            while let Some(c) = self.chars.next() {
                if in_quotes {
                    if c == '"' {
                        if self.chars.next_if_eq(&'"').is_some() {
                            field.push('"');
                        } else {
                            in_quotes = false;
                        }
                    } else {
                        field.push(c);
                    }
                    continue;
                }
                match c {
                    '"' if field.is_empty() && !quoted => {
                        in_quotes = true;
                        quoted = true;
                        seen = true;
                    }
                    '\r' | '\n' => {
                        if c == '\r' {
                            self.chars.next_if_eq(&'\n');
                        }
                        ended = true;
                        break;
                    }
                    c if c == self.delimiter => {
                        record.push(std::mem::take(&mut field));
                        quoted = false;
                        seen = true;
                    }
                    c => {
                        field.push(c);
                        seen = true;
                    }
                }
            }
            if seen {
                record.push(field);
                return Some(record);
            }
            if !ended {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(s: &str) -> Vec<Vec<String>> {
        parse_csv(s.as_bytes()).rows
    }

    fn row(cells: &[&str]) -> Vec<String> {
        cells.iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn plain_comma_file() {
        let sheet = parse_csv(b"a,b,c\n1,2,3\n");
        assert_eq!(sheet.name, "Sheet1");
        assert!(!sheet.truncated);
        assert_eq!(
            sheet.rows,
            vec![row(&["a", "b", "c"]), row(&["1", "2", "3"])]
        );
    }

    #[test]
    fn quotes_doubled_quotes_and_embedded_newlines() {
        let got = rows("name,note\n\"Smith, J\",\"said \"\"hi\"\"\nthen left\"\n");
        assert_eq!(
            got,
            vec![
                row(&["name", "note"]),
                row(&["Smith, J", "said \"hi\"\nthen left"])
            ]
        );
    }

    #[test]
    fn crlf_and_missing_final_newline() {
        assert_eq!(rows("a,b\r\nc,d"), vec![row(&["a", "b"]), row(&["c", "d"])]);
        assert_eq!(rows("a,b\rc,d\r"), vec![row(&["a", "b"]), row(&["c", "d"])]);
    }

    #[test]
    fn delimiter_is_sniffed() {
        assert_eq!(
            rows("a;b;c\n1;2;3"),
            vec![row(&["a", "b", "c"]), row(&["1", "2", "3"])]
        );
        assert_eq!(rows("a\tb\n1\t2"), vec![row(&["a", "b"]), row(&["1", "2"])]);
        assert_eq!(rows("a|b\n1|2"), vec![row(&["a", "b"]), row(&["1", "2"])]);
        // commas inside quotes do not vote
        assert_eq!(
            rows("\"a,b,c\";d\n1;2"),
            vec![row(&["a,b,c", "d"]), row(&["1", "2"])]
        );
        // no delimiter at all
        assert_eq!(rows("one\ntwo"), vec![row(&["one"]), row(&["two"])]);
    }

    #[test]
    fn blank_lines_are_skipped_but_empty_cells_are_kept() {
        assert_eq!(
            rows("a,b\n\n,\nc,\n\n\n"),
            vec![row(&["a", "b"]), row(&["", ""]), row(&["c", ""])]
        );
        // trailing rows with only empty cells are dropped
        assert_eq!(rows("a,b\n,\n,\n"), vec![row(&["a", "b"])]);
    }

    #[test]
    fn short_rows_are_padded_to_a_rectangle() {
        assert_eq!(
            rows("a,b,c\n1\n1,2,3"),
            vec![
                row(&["a", "b", "c"]),
                row(&["1", "", ""]),
                row(&["1", "2", "3"])
            ]
        );
    }

    #[test]
    fn quote_inside_an_unquoted_field_is_literal() {
        assert_eq!(rows("5\" pipe,x"), vec![row(&["5\" pipe", "x"])]);
    }

    #[test]
    fn bom_and_utf16_are_decoded() {
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("اسم,age\nمحمد,3".as_bytes());
        assert_eq!(
            parse_csv(&bom).rows,
            vec![row(&["اسم", "age"]), row(&["محمد", "3"])]
        );
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("x;y\n1;2".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(
            parse_csv(&utf16).rows,
            vec![row(&["x", "y"]), row(&["1", "2"])]
        );
    }

    #[test]
    fn empty_input_is_an_empty_sheet() {
        let sheet = parse_csv(b"");
        assert!(sheet.rows.is_empty());
        assert!(!sheet.truncated);
    }

    #[test]
    fn rows_are_capped() {
        let text = "x\n".repeat(MAX_ROWS + 10);
        let sheet = parse_csv(text.as_bytes());
        assert_eq!(sheet.rows.len(), MAX_ROWS);
        assert!(sheet.truncated);

        let exact = parse_csv("x\n".repeat(MAX_ROWS).as_bytes());
        assert_eq!(exact.rows.len(), MAX_ROWS);
        assert!(!exact.truncated);
    }

    #[test]
    fn columns_are_capped() {
        let line = vec!["1"; MAX_COLS + 5].join(",");
        let sheet = parse_csv(line.as_bytes());
        assert_eq!(sheet.rows[0].len(), MAX_COLS);
        assert!(sheet.truncated);
    }
}
