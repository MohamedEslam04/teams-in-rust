//! The file viewer's spreadsheet grid, as plain arithmetic (no UI): column names and how wide
//! each column is drawn, from the cells it holds.

/// How many rows are measured for the column widths (the rest follow the same shape).
const SAMPLE_ROWS: usize = 300;
/// Logical pixels per character of a cell, and the padding around its text.
const CHAR_W: f32 = 7.5;
const CELL_PAD: f32 = 16.0;
/// The narrowest and the widest column.
pub const MIN_COL_W: f32 = 56.0;
pub const MAX_COL_W: f32 = 320.0;

/// The spreadsheet name of column `i` (from 0): A ... Z, AA, AB ...
pub fn column_name(i: usize) -> String {
    let mut n = i + 1;
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push(b'A' + rem as u8);
        n = (n - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// How wide each column is drawn: as its longest cell among the first rows, within
/// [`MIN_COL_W`] and [`MAX_COL_W`]. `rows` is rectangular; the first row gives the count.
pub fn column_widths(rows: &[Vec<String>]) -> Vec<f32> {
    let cols = rows.first().map_or(0, Vec::len);
    (0..cols)
        .map(|c| {
            let chars = rows
                .iter()
                .take(SAMPLE_ROWS)
                .filter_map(|r| r.get(c))
                .map(|cell| cell.lines().map(|l| l.chars().count()).max().unwrap_or(0))
                .max()
                .unwrap_or(0);
            (chars as f32 * CHAR_W + CELL_PAD).clamp(MIN_COL_W, MAX_COL_W)
        })
        .collect()
}

/// How wide the row-number column is for `rows` rows: room for the longest number.
pub fn number_width(rows: usize) -> f32 {
    let digits = rows.max(1).to_string().len();
    (digits as f32 * 8.0 + CELL_PAD).max(40.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_named_like_a_spreadsheet() {
        let names: Vec<String> = [0, 1, 25, 26, 27, 51, 52, 701, 702]
            .into_iter()
            .map(column_name)
            .collect();
        assert_eq!(names, ["A", "B", "Z", "AA", "AB", "AZ", "BA", "ZZ", "AAA"]);
    }

    #[test]
    fn a_column_is_as_wide_as_its_longest_cell_within_limits() {
        let rows = vec![
            vec![
                "id".to_owned(),
                "x".repeat(20),
                "y".repeat(500),
                String::new(),
            ],
            vec![
                "12".to_owned(),
                "short".to_owned(),
                "z".to_owned(),
                String::new(),
            ],
        ];
        let w = column_widths(&rows);
        assert_eq!(w.len(), 4);
        assert_eq!(w[0], MIN_COL_W, "a narrow column keeps a minimum");
        assert_eq!(w[1], 20.0 * CHAR_W + CELL_PAD);
        assert_eq!(w[2], MAX_COL_W, "a long cell does not make a huge column");
        assert_eq!(w[3], MIN_COL_W);
        assert!(column_widths(&[]).is_empty());
    }

    #[test]
    fn a_cell_with_line_breaks_is_measured_by_its_longest_line() {
        let rows = vec![vec![format!("{}\n{}", "a".repeat(10), "b".repeat(12))]];
        assert_eq!(column_widths(&rows)[0], 12.0 * CHAR_W + CELL_PAD);
    }

    #[test]
    fn the_row_numbers_get_room_for_the_last_one() {
        assert_eq!(number_width(9), 40.0);
        assert_eq!(number_width(5000), 4.0 * 8.0 + CELL_PAD);
    }
}
