//! Spreadsheets (xlsx, xlsm, xlsb, xls, ods) read with calamine into plain text cells.

use std::io::Cursor;

use calamine::{
    Data, ExcelDateTime, Range, Reader, SheetType, Sheets, Xls, XlsError, Xlsb, Xlsx,
    open_workbook_auto_from_rs, open_workbook_from_rs,
};

use crate::{Error, Result};

/// The most rows kept per sheet.
pub const MAX_ROWS: usize = 5000;
/// The most columns kept per sheet.
pub const MAX_COLS: usize = 200;

/// The sheets of an open spreadsheet file, in file order (hidden sheets included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
}

/// One sheet as text. `rows` is rectangular: every row has the same number of cells, up to the
/// last column that holds anything, and the cells are shown the way Excel shows the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
    /// More than `MAX_ROWS` rows or `MAX_COLS` columns held data, and the rest was cut.
    pub truncated: bool,
}

type Rs = Cursor<Vec<u8>>;

/// Opens a spreadsheet from its bytes. `ext` (lowercase, no dot) picks the reader; when that
/// reader cannot open the file (a misnamed file) every format is tried. A password-protected
/// file gives `Error::PasswordProtected`; anything unreadable gives `Error::Invalid`.
pub fn open_workbook(bytes: Vec<u8>, ext: &str) -> Result<Workbook> {
    let len = bytes.len();
    let started = std::time::Instant::now();
    let mut sheets = open_sheets(bytes, ext).inspect_err(|err| {
        tracing::warn!(%err, ext, bytes = len, "preview: could not open workbook");
    })?;
    let wb = read_all(&mut sheets)?;
    tracing::info!(
        sheets = wb.sheets.len(),
        ext,
        bytes = len,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "preview: opened workbook"
    );
    Ok(wb)
}

/// Picks the calamine reader for `ext`, falling back to format detection.
fn open_sheets(bytes: Vec<u8>, ext: &str) -> Result<Sheets<Rs>> {
    if is_encrypted_package(&bytes) {
        return Err(Error::PasswordProtected);
    }
    let cursor = Cursor::new(bytes);
    let direct = match ext {
        "xls" => open_workbook_from_rs::<Xls<Rs>, _>(cursor.clone())
            .map(Sheets::Xls)
            .map_err(calamine::Error::from),
        "xlsx" | "xlsm" => open_workbook_from_rs::<Xlsx<Rs>, _>(cursor.clone())
            .map(Sheets::Xlsx)
            .map_err(calamine::Error::from),
        "xlsb" => open_workbook_from_rs::<Xlsb<Rs>, _>(cursor.clone())
            .map(Sheets::Xlsb)
            .map_err(calamine::Error::from),
        "ods" => open_workbook_from_rs::<calamine::Ods<Rs>, _>(cursor.clone())
            .map(Sheets::Ods)
            .map_err(calamine::Error::from),
        _ => open_workbook_auto_from_rs(cursor.clone()),
    };
    match direct {
        Ok(sheets) => Ok(sheets),
        Err(e) if is_password(&e) => Err(Error::PasswordProtected),
        Err(_) => open_workbook_auto_from_rs(cursor).map_err(|_| Error::Invalid),
    }
}

/// True for the error calamine gives for a password-protected legacy `.xls`.
fn is_password(err: &calamine::Error) -> bool {
    matches!(err, calamine::Error::Xls(XlsError::Password))
}

/// True when the file is an OOXML package encrypted with a password (Excel wraps it in an
/// old-style compound file with an `EncryptedPackage` stream instead of a zip).
fn is_encrypted_package(bytes: &[u8]) -> bool {
    const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    if !bytes.starts_with(&OLE_MAGIC) {
        return false;
    }
    // Stream names in the compound file's directory are UTF-16LE.
    let needle: Vec<u8> = "EncryptedPackage"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    bytes.windows(needle.len()).any(|w| w == needle.as_slice())
}

/// Reads every worksheet (chart sheets and VBA modules are skipped).
fn read_all(sheets: &mut Sheets<Rs>) -> Result<Workbook> {
    let names: Vec<String> = sheets
        .sheets_metadata()
        .iter()
        .filter(|s| s.typ == SheetType::WorkSheet)
        .map(|s| s.name.clone())
        .collect();
    let mut out = Vec::with_capacity(names.len());
    let mut failed = 0usize;
    for name in &names {
        match sheets.worksheet_range(name) {
            Ok(range) => out.push(range_to_sheet(name, &range)),
            Err(err) if is_password(&err) => return Err(Error::PasswordProtected),
            Err(_) => failed += 1,
        }
    }
    if failed > 0 {
        tracing::warn!(failed, "preview: some sheets could not be read");
    }
    if out.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(Workbook { sheets: out })
}

/// Converts a calamine range to a rectangular text sheet, placed where Excel shows it (a range
/// that starts at `C3` keeps its empty rows above and columns to the left).
fn range_to_sheet(name: &str, range: &Range<Data>) -> Sheet {
    let (row0, col0) = range
        .start()
        .map_or((0, 0), |(r, c)| (r as usize, c as usize));
    let mut rows: Vec<Vec<String>> = vec![Vec::new(); row0.min(MAX_ROWS)];
    let mut truncated = false;
    for (i, cells) in range.rows().enumerate() {
        if row0 + i >= MAX_ROWS {
            if cells.iter().any(|c| !matches!(c, Data::Empty)) {
                truncated = true;
                break;
            }
            continue;
        }
        let mut row = vec![String::new(); col0.min(MAX_COLS)];
        for (j, cell) in cells.iter().enumerate() {
            if col0 + j >= MAX_COLS {
                truncated |= !matches!(cell, Data::Empty);
            } else {
                row.push(cell_text(cell));
            }
        }
        rows.push(row);
    }
    normalize(&mut rows);
    Sheet {
        name: name.to_string(),
        rows,
        truncated,
    }
}

/// Makes `rows` rectangular up to the last column that holds text, and drops the empty rows at
/// the end.
pub(crate) fn normalize(rows: &mut Vec<Vec<String>>) {
    while rows.last().is_some_and(|r| r.iter().all(String::is_empty)) {
        rows.pop();
    }
    let width = rows
        .iter()
        .filter_map(|r| r.iter().rposition(|c| !c.is_empty()))
        .max()
        .map_or(0, |last| last + 1);
    for row in rows.iter_mut() {
        row.resize(width, String::new());
    }
}

/// The text Excel would show for a cell value.
fn cell_text(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::String(s) | Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => float_text(*f),
        Data::Bool(true) => "TRUE".into(),
        Data::Bool(false) => "FALSE".into(),
        Data::Error(e) => e.to_string(),
        Data::DateTime(dt) => date_text(dt),
    }
}

/// A float with up to 10 significant digits and no trailing zeros (`0.30000000000000004` is
/// `0.3`, `3.0` is `3`); very large and very small values use `1E-12` style.
fn float_text(f: f64) -> String {
    if f.is_nan() || f.is_infinite() {
        return "#NUM!".into();
    }
    if f == 0.0 {
        return "0".into();
    }
    let exp = f.abs().log10().floor() as i32;
    if !(-5..15).contains(&exp) {
        let s = format!("{f:.9e}");
        let (mantissa, exp) = s.split_once('e').unwrap_or((s.as_str(), "0"));
        let exp: i32 = exp.parse().unwrap_or(0);
        return format!("{}E{exp:+}", trim_zeros(mantissa));
    }
    let decimals = (9 - exp).max(0) as usize;
    trim_zeros(&format!("{f:.decimals$}")).to_string()
}

/// Drops trailing zeros after a decimal point, and the point itself when nothing is left.
fn trim_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// Dates as `YYYY-MM-DD`, with `HH:MM` when there is a time; a time alone as `HH:MM`; durations
/// as `H:MM:SS` (hours can pass 24).
fn date_text(dt: &ExcelDateTime) -> String {
    let value = dt.as_f64();
    if dt.is_duration() {
        let total = (value * 86400.0).round() as i64;
        let (sign, total) = if total < 0 {
            ("-", -total)
        } else {
            ("", total)
        };
        return format!(
            "{sign}{}:{:02}:{:02}",
            total / 3600,
            total / 60 % 60,
            total % 60
        );
    }
    let (y, mo, d, h, mi, ..) = dt.to_ymd_hms_milli();
    if (0.0..1.0).contains(&value) {
        format!("{h:02}:{mi:02}")
    } else if h == 0 && mi == 0 {
        format!("{y:04}-{mo:02}-{d:02}")
    } else {
        format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}")
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use calamine::{CellErrorType, ExcelDateTimeType};
    use zip::CompressionMethod;
    use zip::write::SimpleFileOptions;

    use super::*;

    #[test]
    fn cell_text_for_every_variant() {
        assert_eq!(cell_text(&Data::Empty), "");
        assert_eq!(cell_text(&Data::String("héllo".into())), "héllo");
        assert_eq!(cell_text(&Data::Int(-42)), "-42");
        assert_eq!(cell_text(&Data::Float(3.0)), "3");
        assert_eq!(cell_text(&Data::Float(2.5)), "2.5");
        assert_eq!(cell_text(&Data::Bool(true)), "TRUE");
        assert_eq!(cell_text(&Data::Bool(false)), "FALSE");
        assert_eq!(cell_text(&Data::Error(CellErrorType::Div0)), "#DIV/0!");
        assert_eq!(cell_text(&Data::Error(CellErrorType::NA)), "#N/A");
        assert_eq!(
            cell_text(&Data::DateTimeIso("2024-03-05T10:00:00".into())),
            "2024-03-05T10:00:00"
        );
        assert_eq!(cell_text(&Data::DurationIso("PT1H".into())), "PT1H");
    }

    #[test]
    fn floats_are_trimmed() {
        assert_eq!(float_text(0.1 + 0.2), "0.3");
        assert_eq!(float_text(-0.0), "0");
        assert_eq!(float_text(1.0 / 3.0), "0.3333333333");
        assert_eq!(float_text(1234.5678901234), "1234.56789");
        assert_eq!(float_text(99999.99999999999), "100000");
        assert_eq!(float_text(123456789012.0), "123456789012");
        assert_eq!(float_text(-7.25), "-7.25");
        assert_eq!(float_text(1e-12), "1E-12");
        assert_eq!(float_text(1.5e20), "1.5E+20");
        assert_eq!(float_text(f64::NAN), "#NUM!");
        assert_eq!(float_text(f64::INFINITY), "#NUM!");
    }

    fn excel(value: f64, kind: ExcelDateTimeType) -> Data {
        Data::DateTime(ExcelDateTime::new(value, kind, false))
    }

    #[test]
    fn dates_times_and_durations() {
        // 45943 is 2025-10-13 in the 1900 system
        assert_eq!(
            cell_text(&excel(45943.0, ExcelDateTimeType::DateTime)),
            "2025-10-13"
        );
        assert_eq!(
            cell_text(&excel(45943.5, ExcelDateTimeType::DateTime)),
            "2025-10-13 12:00"
        );
        assert_eq!(
            cell_text(&excel(0.75, ExcelDateTimeType::DateTime)),
            "18:00"
        );
        assert_eq!(
            cell_text(&excel(1.5, ExcelDateTimeType::TimeDelta)),
            "36:00:00"
        );
        assert_eq!(
            cell_text(&excel(0.0104166667, ExcelDateTimeType::TimeDelta)),
            "0:15:00"
        );
    }

    #[test]
    fn range_is_rectangular_and_keeps_its_position() {
        let mut range: Range<Data> = Range::new((1, 2), (3, 3));
        range.set_value((1, 2), Data::String("a".into()));
        range.set_value((2, 3), Data::Float(2.0));
        let sheet = range_to_sheet("S", &range);
        assert_eq!(sheet.name, "S");
        assert!(!sheet.truncated);
        // the range starts at C2 (row 1, column 2): the row above and the columns left of it are
        // empty, and the width stops at the last used column (D)
        assert_eq!(
            sheet.rows,
            vec![
                vec!["", "", "", ""],
                vec!["", "", "a", ""],
                vec!["", "", "", "2"],
            ]
        );
    }

    #[test]
    fn trailing_empty_rows_and_columns_are_dropped() {
        let mut range: Range<Data> = Range::new((0, 0), (9, 9));
        range.set_value((0, 0), Data::Int(1));
        range.set_value((1, 1), Data::String(String::new()));
        let sheet = range_to_sheet("S", &range);
        assert_eq!(sheet.rows, vec![vec!["1"]]);
    }

    #[test]
    fn empty_range_is_an_empty_sheet() {
        let sheet = range_to_sheet("S", &Range::empty());
        assert!(sheet.rows.is_empty());
        assert!(!sheet.truncated);
    }

    #[test]
    fn rows_and_columns_are_capped() {
        let mut range: Range<Data> = Range::new((0, 0), (MAX_ROWS as u32 + 4, MAX_COLS as u32 + 4));
        range.set_value((0, 0), Data::Int(1));
        let sheet = range_to_sheet("S", &range);
        assert!(!sheet.truncated, "empty cells past the caps are not data");

        range.set_value((MAX_ROWS as u32 + 2, 0), Data::Int(2));
        let sheet = range_to_sheet("S", &range);
        assert!(sheet.truncated);
        assert_eq!(sheet.rows.len(), 1);

        let mut wide: Range<Data> = Range::new((0, 0), (0, MAX_COLS as u32 + 4));
        wide.set_value((0, MAX_COLS as u32 + 1), Data::Int(3));
        wide.set_value((0, 0), Data::Int(1));
        let sheet = range_to_sheet("S", &wide);
        assert!(sheet.truncated);
        assert_eq!(sheet.rows[0].len(), 1);

        let mut full: Range<Data> = Range::new((0, 0), (MAX_ROWS as u32 - 1, 0));
        full.set_value((MAX_ROWS as u32 - 1, 0), Data::Int(9));
        let sheet = range_to_sheet("S", &full);
        assert_eq!(sheet.rows.len(), MAX_ROWS);
        assert!(!sheet.truncated);
    }

    /// A minimal xlsx: sheet "Data" (inline strings, numbers, a bool, an error) and a hidden
    /// sheet "Later" whose data starts at C2.
    fn tiny_xlsx() -> Vec<u8> {
        const CT: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
        const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
        const WORKBOOK: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/><sheet name="Later" sheetId="2" state="hidden" r:id="rId2"/></sheets></workbook>"#;
        const WB_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#;
        const SHEET1: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Name</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c><c r="C1" t="inlineStr"><is><t>Price</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Apple</t></is></c><c r="B2"><v>3</v></c><c r="C2"><v>0.30000000000000004</v></c></row><row r="3"><c r="A3" t="b"><v>1</v></c><c r="B3" t="e"><v>#DIV/0!</v></c></row></sheetData></worksheet>"#;
        const SHEET2: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="2"><c r="C2" t="inlineStr"><is><t>x</t></is></c></row></sheetData></worksheet>"#;

        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (path, body) in [
            ("[Content_Types].xml", CT),
            ("_rels/.rels", ROOT_RELS),
            ("xl/workbook.xml", WORKBOOK),
            ("xl/_rels/workbook.xml.rels", WB_RELS),
            ("xl/worksheets/sheet1.xml", SHEET1),
            ("xl/worksheets/sheet2.xml", SHEET2),
        ] {
            w.start_file(path, opts).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn opens_a_real_xlsx() {
        let wb = open_workbook(tiny_xlsx(), "xlsx").unwrap();
        assert_eq!(wb.sheets.len(), 2);
        let data = &wb.sheets[0];
        assert_eq!(data.name, "Data");
        assert!(!data.truncated);
        assert_eq!(
            data.rows,
            vec![
                vec!["Name", "Qty", "Price"],
                vec!["Apple", "3", "0.3"],
                vec!["TRUE", "#DIV/0!", ""],
            ]
        );
        let later = &wb.sheets[1];
        assert_eq!(later.name, "Later");
        assert_eq!(later.rows, vec![vec!["", "", ""], vec!["", "", "x"]]);
    }

    #[test]
    fn a_misnamed_file_still_opens() {
        assert_eq!(open_workbook(tiny_xlsx(), "xls").unwrap().sheets.len(), 2);
        assert_eq!(open_workbook(tiny_xlsx(), "").unwrap().sheets.len(), 2);
    }

    #[test]
    fn garbage_is_invalid() {
        for ext in ["xlsx", "xls", "xlsb", "ods", "bin"] {
            let err = open_workbook(b"not a spreadsheet".to_vec(), ext).unwrap_err();
            assert!(matches!(err, Error::Invalid), "{ext}: {err}");
        }
        assert!(matches!(
            open_workbook(Vec::new(), "xlsx"),
            Err(Error::Invalid)
        ));
    }

    #[test]
    fn encrypted_package_is_password_protected() {
        let mut bytes = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        bytes.resize(600, 0);
        bytes.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
        bytes.resize(1200, 0);
        assert!(matches!(
            open_workbook(bytes, "xlsx"),
            Err(Error::PasswordProtected)
        ));
    }
}
