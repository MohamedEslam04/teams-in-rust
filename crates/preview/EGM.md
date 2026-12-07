# preview

## Overview
IronTeams file preview: renders PDF pages to RGBA bitmaps in pure Rust (`hayro`, no system library), converts Office and other documents to PDF through Microsoft Graph (via `onedrive` and `teams_proto`), and reads spreadsheets (`calamine`), CSV and text/JSON into plain data for the viewers. Rendering is CPU-bound and should run off the UI thread; `Document` is `Send + Sync` and pages render independently.

## Interface
- `Error {Invalid, PasswordProtected, Encrypted, NoPage{page, count}, BadWidth{width}, Unsupported(String), Io, Graph(teams_proto::Error)}` and `Result<T>` [lib.rs].
- Re-exports [lib.rs]: `CONVERTIBLE, can_convert, office_to_pdf, pdf_url` from `office`; `Document, MAX_SIDE, Rgba` from `pdf`; `Workbook, Sheet, open_workbook, MAX_ROWS, MAX_COLS` from `sheet`; `parse_csv` from `csv`; `decode_text, pretty_json` from `text`.
- `is_sheet(name)` (xlsx xlsm xlsb xls ods) and `is_csv(name)` (csv tsv), by lowercase extension [lib.rs].
- `Document::open(Vec<u8>)`, `open_path(&Path)`, `page_count() -> usize`, `page_size(page) -> Result<(f32, f32)>` (points), `render_page(page, width) -> Result<Rgba>` [pdf.rs].
- `Rgba {width, height, pixels}` with `to_png() -> Result<Vec<u8>>`; `MAX_SIDE = 8192` [pdf.rs].
- `CONVERTIBLE` extensions list, `can_convert(name)`, `pdf_url(drive_id, item_id)`, `office_to_pdf(client, drive_id, item_id, name) -> Result<Vec<u8>>` [office.rs].
- `open_workbook(bytes: Vec<u8>, ext: &str) -> Result<Workbook>`; `Workbook {sheets: Vec<Sheet>}`; `Sheet {name, rows: Vec<Vec<String>>, truncated}`; `MAX_ROWS = 5000`, `MAX_COLS = 200` [sheet.rs].
- `parse_csv(&[u8]) -> Sheet` (name `Sheet1`) [csv.rs].
- `decode_text(&[u8]) -> String`, `pretty_json(&str) -> Option<String>` [text.rs].

## Invariants
- Render width must be in `1..=MAX_SIDE`, else `Error::BadWidth`; height keeps the aspect ratio and is clamped to 8192 (the width is recomputed for very tall pages) [pdf.rs:render_page].
- Pages are 0-based; out of range gives `Error::NoPage` [pdf.rs:Document::page].
- Pages are drawn on opaque white; output is 8-bit non-premultiplied RGBA; crop box and rotation are applied [pdf.rs:render_page].
- Open errors map: password-protected to `PasswordProtected`, other decryption failures to `Encrypted`, invalid to `Invalid`; PDFs with an empty user password open [pdf.rs:Document::open].
- Known `hayro` limits: no blending or isolation groups, no knockout groups, no colour-key masking [lib.rs docs].
- `can_convert` and `office_to_pdf` accept only extensions in `CONVERTIBLE` (the extension is lowercased text after the last dot); anything else returns `Error::Unsupported` before any request [office.rs:office_to_pdf, extension].
- HTTP 406 from Graph maps to `Error::Unsupported`; other failures to `Error::Graph` [office.rs:conversion_error].
- `pdf_url` uses `/me/drive/items/{id}` when `drive_id` is empty; otherwise the `onedrive::ItemRef` URL plus `/content?format=pdf` [office.rs:pdf_url].
- Sheet rows are rectangular up to the last non-empty column, trailing empty rows are dropped, and a range that starts at `C3` keeps its empty rows/columns above and left; at most `MAX_ROWS` x `MAX_COLS` cells, `truncated` is set only when a non-empty cell was cut [sheet.rs:range_to_sheet, normalize].
- Cell text: strings as is, ints and whole floats without `.0`, floats to 10 significant digits with trailing zeros trimmed (`1E-12` style outside `1e-5..1e15`), `TRUE`/`FALSE`, error codes (`#DIV/0!`), dates `YYYY-MM-DD` (plus ` HH:MM`), time alone `HH:MM`, durations `H:MM:SS` [sheet.rs:cell_text].
- `open_workbook` tries the reader for `ext`, then every format (misnamed files open); a password-protected `.xls` or an OOXML file in an `EncryptedPackage` compound file gives `PasswordProtected`, anything else unreadable `Invalid`; chart sheets and VBA modules are skipped, hidden sheets kept [sheet.rs:open_sheets, is_encrypted_package, read_all].
- `Error::Invalid`, `PasswordProtected`, `Encrypted` messages are file-generic (shared by PDF and spreadsheets) [lib.rs].
- `parse_csv`: RFC 4180 (quotes, doubled quotes, line breaks inside quotes, CRLF/LF/CR), blank lines skipped, delimiter = most frequent of `, ; tab |` outside quotes in the first line (ties go to the earlier one) [csv.rs].
- `decode_text`: UTF-8 (BOM dropped), UTF-16 LE/BE with a BOM, else lossy UTF-8 [text.rs].
- `pretty_json` keeps key order (token re-indenter, not `serde_json::Value`, which sorts keys), 2-space indent, empty `{}`/`[]` compact, `None` for invalid JSON or input over 5 MB [text.rs].

## Side Effects
- Network: `GET <item url>/content?format=pdf` through `onedrive::api::graph_raw` with a `teams_proto::Client`; read-only for the file [office.rs:office_to_pdf].
- Disk: `Document::open_path` reads the file with `std::fs::read` [pdf.rs:open_path].
- No env vars or global state; logs through `tracing` (see Logging).

## Logging
- `tracing`, messages prefixed `preview:`. INFO: PDF opened (pages, bytes, `elapsed_ms`), Office-to-PDF conversion start/end (extension, bytes). WARN: PDF that cannot be opened (error text is fixed wording), conversion failed (HTTP status only), unreadable PDF file (io kind only). INFO also: workbook opened (sheets, extension, bytes, `elapsed_ms`). WARN also: workbook that cannot be opened, sheets that failed to read (count). DEBUG: each rendered page, PNG encodes, CSV parsed (rows, truncated).
- Privacy: no file names or paths; the extension and sizes only.

## Verification
- Run: `cargo test -p preview` (CI only on the dev machine). `sheet.rs` tests build a tiny xlsx with the `zip` dev-dependency and cover every `Data` variant of `cell_text`; `csv.rs` and `text.rs` have unit tests for quoting, delimiters, truncation, BOM/UTF-16 and JSON order/escapes.
