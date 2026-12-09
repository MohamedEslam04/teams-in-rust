//! What `read_attachment` hands to the AI for a file of a message, from the bytes the gateway
//! fetched: a picture file as a picture, a PDF (or a document Graph converts to PDF) as pictures
//! of its pages, a spreadsheet or CSV as text rows, a text or code file as its text, a video as
//! pictures of its moments and its sound ([`video`]). Pure: no network, no policy. The readers are
//! the desktop app's file viewer's (`preview`).

pub mod video;

use super::attachments::{PreparedImage, prepare_image};
use crate::gateway::{FileFailure, FileWay, Prepared};
use teams_proto::model::FileRef;

/// The most pages of a PDF or document one call returns, from the page asked for.
pub const MAX_PAGES: u32 = 4;
/// The width a page is drawn at before it is prepared like any picture (at most
/// [`super::attachments::MAX_SIDE`] on its long side).
const PAGE_WIDTH: u32 = 1200;
/// The most characters of text (a text file, a sheet) one call returns.
pub const MAX_TEXT: usize = 60_000;

/// A file's content for the AI.
#[derive(Debug)]
pub enum FileContent {
    /// A picture file.
    Image(PreparedImage),
    /// Pages `first..first + pages.len()` (from 1) of a document of `count` pages.
    Pages {
        first: u32,
        count: u32,
        pages: Vec<PreparedImage>,
    },
    /// Text; `cut` when the file had more than [`MAX_TEXT`] characters or a sheet was cut.
    Text { text: String, cut: bool },
    /// A video: its facts and the pictures of some of its moments.
    Video(video::Video),
}

/// What a file is, from its type (or the extension of its name), before anything is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Picture,
    Pdf,
    /// A document Graph converts to PDF (Word, PowerPoint, RTF, ...).
    Document,
    Sheet,
    Csv,
    Text,
    /// An MP4 or MOV video.
    Video,
    /// Nothing known: read, then told apart by its first bytes.
    Unknown,
}

const PICTURES: &[&str] = &["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp"];
const TEXTS: &[&str] = &[
    "txt",
    "text",
    "md",
    "markdown",
    "log",
    "json",
    "jsonl",
    "ndjson",
    "xml",
    "yaml",
    "yml",
    "toml",
    "ini",
    "cfg",
    "conf",
    "env",
    "properties",
    "html",
    "htm",
    "css",
    "scss",
    "less",
    "js",
    "mjs",
    "cjs",
    "ts",
    "tsx",
    "jsx",
    "vue",
    "svelte",
    "rs",
    "py",
    "rb",
    "php",
    "java",
    "kt",
    "kts",
    "go",
    "c",
    "h",
    "cc",
    "cpp",
    "hpp",
    "cs",
    "swift",
    "m",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "bat",
    "cmd",
    "sql",
    "graphql",
    "gql",
    "proto",
    "gradle",
    "tf",
    "hcl",
    "lua",
    "pl",
    "r",
    "dart",
    "scala",
    "ex",
    "exs",
    "erl",
    "hs",
    "clj",
    "svg",
    "vtt",
    "srt",
    "ics",
    "vcf",
    "diff",
    "patch",
    "lock",
    "dockerfile",
    "makefile",
    "gitignore",
    "editorconfig",
    "rst",
    "tex",
    "blade",
];
/// Videos in an MP4 or QuickTime file: read ([`video`]).
const VIDEOS: &[&str] = &["mp4", "m4v", "mov", "qt", "3gp", "3g2"];
/// Kinds of files nothing here can read: refused before any download, with a reason.
const AUDIO: &[&str] = &[
    "mp3", "m4a", "aac", "wav", "ogg", "oga", "opus", "flac", "wma", "amr",
];
const OTHER_VIDEOS: &[&str] = &[
    "avi", "mkv", "webm", "wmv", "flv", "mpg", "mpeg", "ts", "mts", "m2ts", "ogv",
];
const ARCHIVES: &[&str] = &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst"];
const PROGRAMS: &[&str] = &[
    "exe", "msi", "dll", "so", "dylib", "bin", "apk", "aab", "ipa", "dmg", "pkg", "deb", "rpm",
    "appimage", "jar", "iso", "img",
];
const UNDECODABLE_PICTURES: &[&str] = &[
    "heic", "heif", "avif", "psd", "ai", "eps", "raw", "cr2", "nef",
];

/// The file's extension, lowercase: its type as Teams gives it, else the end of its name.
fn extension(f: &FileRef) -> String {
    let t = f.file_type.trim().trim_start_matches('.');
    if !t.is_empty() && t.len() <= 12 && t.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return t.to_ascii_lowercase();
    }
    match f.name.trim().rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        // `Dockerfile`, `Makefile`: the name is the kind.
        _ => f.name.trim().to_ascii_lowercase(),
    }
}

fn sort_of(ext: &str) -> Sort {
    let fake_name = format!("f.{ext}");
    if PICTURES.contains(&ext) {
        Sort::Picture
    } else if VIDEOS.contains(&ext) {
        Sort::Video
    } else if ext == "pdf" {
        Sort::Pdf
    } else if preview::is_csv(&fake_name) {
        Sort::Csv
    } else if preview::is_sheet(&fake_name) {
        Sort::Sheet
    } else if TEXTS.contains(&ext) {
        // Before the documents: Markdown and HTML are read as text, not converted.
        Sort::Text
    } else if preview::can_convert(&fake_name) {
        Sort::Document
    } else {
        Sort::Unknown
    }
}

/// How the gateway reads file `f`, or why it does not (nothing is downloaded then).
pub fn way(f: &FileRef) -> Result<FileWay, String> {
    let ext = extension(f);
    let e = ext.as_str();
    if AUDIO.contains(&e) {
        return Err(format!(
            "IronTeams cannot give an audio file (.{e}) to AI. A Teams voice message opens with kind voice."
        ));
    }
    if OTHER_VIDEOS.contains(&e) {
        return Err(format!(
            "IronTeams opens MP4 and MOV videos only, so it cannot open this .{e} video. The user can open it in Teams."
        ));
    }
    if ARCHIVES.contains(&e) {
        return Err(format!(
            "IronTeams does not open archives (.{e}). Ask the user to open it and share the files inside."
        ));
    }
    if PROGRAMS.contains(&e) {
        return Err(format!(
            "IronTeams does not open programs or disk images (.{e})."
        ));
    }
    if UNDECODABLE_PICTURES.contains(&e) {
        return Err(format!(
            "IronTeams cannot read .{e} pictures yet. A PNG or JPEG of it can be opened."
        ));
    }
    Ok(match sort_of(e) {
        Sort::Document => FileWay::Pdf,
        Sort::Video => FileWay::Video,
        _ => FileWay::Bytes,
    })
}

/// What file `f` is, from its name and its `bytes`.
fn sort_for(ext: &str, bytes: &[u8]) -> Sort {
    match sort_of(ext) {
        // The bytes are the PDF Graph converted it to.
        Sort::Document => Sort::Pdf,
        Sort::Unknown => sniff(bytes),
        // A misnamed file: what its bytes are wins for pictures and PDFs.
        s => match sniff(bytes) {
            sniffed @ (Sort::Picture | Sort::Pdf) => sniffed,
            _ => s,
        },
    }
}

/// [`read`], and for a video also its sound when `sound` (for the transcript; the pictures of
/// later pages come without it).
pub fn open(
    f: &FileRef,
    bytes: Vec<u8>,
    page: u32,
    sound: bool,
) -> Result<Prepared<FileContent>, FileFailure> {
    if sort_for(&extension(f), &bytes) == Sort::Video {
        let (v, sound) = video::read(&bytes, page, sound)?;
        return Ok(Prepared {
            content: FileContent::Video(v),
            sound,
        });
    }
    read(f, bytes, page).map(|content| Prepared {
        content,
        sound: None,
    })
}

/// The content of file `f` from its `bytes` (as [`way`] had them read), its pages from `page`
/// (from 1) for a PDF or document, its moments from `page` for a video.
pub fn read(f: &FileRef, bytes: Vec<u8>, page: u32) -> Result<FileContent, FileFailure> {
    let ext = extension(f);
    match sort_for(&ext, &bytes) {
        Sort::Video => video::read(&bytes, page, false).map(|(v, _)| FileContent::Video(v)),
        Sort::Picture => prepare_image(&bytes)
            .map(FileContent::Image)
            .map_err(|e| failure(e.outcome(), e.text())),
        Sort::Pdf | Sort::Document => pdf_pages(bytes, page),
        Sort::Sheet => {
            let book = preview::open_workbook(bytes, &ext).map_err(preview_failure)?;
            let cut = book.sheets.iter().any(|s| s.truncated);
            let many = book.sheets.len() > 1;
            let text = book
                .sheets
                .iter()
                .map(|s| sheet_text(s, many))
                .collect::<Vec<_>>()
                .join("\n\n");
            Ok(text_content(text, cut))
        }
        Sort::Csv => {
            let sheet = preview::parse_csv(&bytes);
            Ok(text_content(sheet_text(&sheet, false), sheet.truncated))
        }
        Sort::Text => {
            if looks_binary(&bytes) {
                return Err(failure(
                    "unreadable",
                    "This file is not text, although its name says so.",
                ));
            }
            let text = preview::decode_text(&bytes);
            let text = if matches!(ext.as_str(), "json" | "jsonl" | "ndjson") {
                preview::pretty_json(&text).unwrap_or(text)
            } else {
                text
            };
            Ok(text_content(text, false))
        }
        Sort::Unknown => Err(failure(
            "unsupported",
            &if ext.is_empty() {
                "IronTeams cannot tell what kind of file this is, so it cannot open it.".to_string()
            } else {
                format!("IronTeams cannot open .{ext} files.")
            },
        )),
    }
}

/// What a file is from its first bytes: a picture, a PDF, a video, text, or unknown.
fn sniff(bytes: &[u8]) -> Sort {
    let starts = |magic: &[u8]| bytes.starts_with(magic);
    if starts(b"\x89PNG")
        || starts(&[0xFF, 0xD8, 0xFF])
        || starts(b"GIF8")
        // BMP: "BM", then four reserved zero bytes after the size (text can start with "BM").
        || (bytes.len() > 26 && starts(b"BM") && bytes[6..10] == [0, 0, 0, 0])
        || (bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
    {
        Sort::Picture
    } else if starts(b"%PDF") {
        Sort::Pdf
    } else if matches!(bytes.get(4..8), Some(b"ftyp"))
        // HEIF and AVIF pictures are `ftyp` files too.
        && !matches!(
            bytes.get(8..12),
            Some(b"heic" | b"heix" | b"mif1" | b"msf1" | b"avif" | b"avis")
        )
    {
        Sort::Video
    } else if !bytes.is_empty() && !looks_binary(bytes) {
        Sort::Text
    } else {
        Sort::Unknown
    }
}

/// A NUL byte in the first 8 KiB (and no UTF-16 mark): not a text file.
fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return false;
    }
    bytes.iter().take(8192).any(|&b| b == 0)
}

fn pdf_pages(bytes: Vec<u8>, page: u32) -> Result<FileContent, FileFailure> {
    let doc = preview::Document::open(bytes).map_err(preview_failure)?;
    let count = u32::try_from(doc.page_count()).unwrap_or(u32::MAX);
    if count == 0 {
        return Err(failure("unreadable", "This document has no pages."));
    }
    let first = page.max(1);
    if first > count {
        return Err(failure(
            "missing",
            &format!("This document has {count} pages; there is no page {first}."),
        ));
    }
    let last = count.min(first.saturating_add(MAX_PAGES - 1));
    let mut pages = Vec::new();
    for n in first..=last {
        let drawn = doc
            .render_page((n - 1) as usize, PAGE_WIDTH)
            .and_then(|rgba| rgba.to_png())
            .map_err(preview_failure)?;
        pages.push(prepare_image(&drawn).map_err(|e| failure(e.outcome(), e.text()))?);
    }
    Ok(FileContent::Pages {
        first,
        count,
        pages,
    })
}

/// A sheet as lines of cells apart (` | `), under its name when the file has several.
fn sheet_text(s: &preview::Sheet, named: bool) -> String {
    let mut out = String::new();
    if named {
        out.push_str(&format!("Sheet: {}\n", s.name));
    }
    for row in &s.rows {
        let cells: Vec<String> = row
            .iter()
            .map(|c| c.replace(['\r', '\n'], " ").trim().to_string())
            .collect();
        if cells.iter().all(String::is_empty) {
            continue;
        }
        out.push_str(&cells.join(" | "));
        out.push('\n');
    }
    out.trim_end().to_string()
}

fn text_content(text: String, cut: bool) -> FileContent {
    match text.char_indices().nth(MAX_TEXT) {
        Some((at, _)) => FileContent::Text {
            text: text[..at].to_string(),
            cut: true,
        },
        None => FileContent::Text { text, cut },
    }
}

fn failure(outcome: &'static str, text: &str) -> FileFailure {
    FileFailure {
        outcome,
        text: text.to_string(),
    }
}

fn preview_failure(e: preview::Error) -> FileFailure {
    let outcome = match e {
        preview::Error::Unsupported(_) => "unsupported",
        _ => "unreadable",
    };
    // The reader's own words ("this file is protected with a password"), never a path.
    let text = match e {
        preview::Error::Io(_) | preview::Error::Graph(_) => "The file could not be read.".into(),
        e => {
            let t = e.to_string();
            let mut c = t.chars();
            match c.next() {
                Some(first) => format!("{}{}.", first.to_uppercase(), c.as_str()),
                None => "The file could not be read.".into(),
            }
        }
    };
    failure(outcome, &text)
}

#[cfg(test)]
mod tool_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, file_type: &str) -> FileRef {
        FileRef {
            name: name.into(),
            url: "https://contoso.sharepoint.com/sites/x/f".into(),
            file_type: file_type.into(),
        }
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::DynamicImage::new_rgb8(w, h);
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn the_way_a_file_is_read_comes_from_its_kind() {
        assert_eq!(way(&file("shot.png", "png")), Ok(FileWay::Bytes));
        assert_eq!(way(&file("plan.pdf", "pdf")), Ok(FileWay::Bytes));
        assert_eq!(way(&file("spec.docx", "docx")), Ok(FileWay::Pdf));
        assert_eq!(way(&file("deck.pptx", "")), Ok(FileWay::Pdf));
        assert_eq!(
            way(&file("notes.md", "md")),
            Ok(FileWay::Bytes),
            "Markdown is text"
        );
        assert_eq!(way(&file("data.xlsx", "xlsx")), Ok(FileWay::Bytes));
        assert_eq!(way(&file("Dockerfile", "")), Ok(FileWay::Bytes));
        assert_eq!(
            way(&file("mystery", "")),
            Ok(FileWay::Bytes),
            "sniffed after"
        );
        for name in ["call.mp4", "clip.MOV", "screen.m4v", "phone.3gp"] {
            assert_eq!(way(&file(name, "")), Ok(FileWay::Video), "{name}");
        }
        assert_eq!(way(&file("call", "mp4")), Ok(FileWay::Video));
        for (name, word) in [
            ("song.mp3", "audio file (.mp3)"),
            ("note.m4a", "audio file (.m4a)"),
            ("talk.webm", "MP4 and MOV videos only"),
            ("old.avi", "cannot open this .avi video"),
            ("logs.zip", "archives"),
            ("setup.exe", "programs"),
            ("photo.HEIC", "cannot read .heic"),
        ] {
            let e = way(&file(name, "")).unwrap_err();
            assert!(e.contains(word), "{name}: {e}");
        }
    }

    #[test]
    fn a_picture_file_is_read_as_a_picture_whatever_its_name() {
        for f in [
            file("shot.png", "png"),
            file("shot", ""),
            file("shot.txt", "txt"),
        ] {
            match read(&f, png(40, 30), 1).unwrap() {
                FileContent::Image(p) => assert_eq!((p.width, p.height), (40, 30)),
                other => panic!("{}: {other:?}", f.name),
            }
        }
    }

    #[test]
    fn text_and_code_files_are_read_as_text() {
        let FileContent::Text { text, cut } =
            read(&file("app.rs", "rs"), b"fn main() {}\n".to_vec(), 1).unwrap()
        else {
            panic!()
        };
        assert_eq!(text, "fn main() {}\n");
        assert!(!cut);
        let FileContent::Text { text, .. } =
            read(&file("a.json", "json"), br#"{"a":1}"#.to_vec(), 1).unwrap()
        else {
            panic!()
        };
        assert!(text.contains("\"a\": 1"), "{text}");
        // UTF-16 with its mark, as Windows tools write.
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("مرحبا".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let FileContent::Text { text, .. } = read(&file("a.txt", "txt"), utf16, 1).unwrap() else {
            panic!()
        };
        assert_eq!(text, "مرحبا");
    }

    #[test]
    fn a_long_text_is_cut_and_says_so() {
        let long = "x".repeat(MAX_TEXT + 10).into_bytes();
        let FileContent::Text { text, cut } = read(&file("a.log", "log"), long, 1).unwrap() else {
            panic!()
        };
        assert_eq!(text.chars().count(), MAX_TEXT);
        assert!(cut);
    }

    #[test]
    fn a_csv_becomes_rows_of_cells() {
        let FileContent::Text { text, .. } =
            read(&file("a.csv", "csv"), b"name,age\nSara,30\n".to_vec(), 1).unwrap()
        else {
            panic!()
        };
        assert_eq!(text, "name | age\nSara | 30");
    }

    #[test]
    fn binary_bytes_under_a_text_name_and_unknown_bytes_are_refused() {
        let e = read(&file("a.txt", "txt"), vec![0, 1, 2, 0, 5], 1).unwrap_err();
        assert_eq!(e.outcome, "unreadable");
        let e = read(&file("blob.qqq", "qqq"), vec![0, 1, 2, 0, 5], 1).unwrap_err();
        assert_eq!(e.text, "IronTeams cannot open .qqq files.");
    }

    #[test]
    fn bytes_that_are_no_pdf_are_unreadable_not_a_crash() {
        let e = read(&file("a.pdf", "pdf"), b"%PDF-1.7 not really".to_vec(), 1).unwrap_err();
        assert_eq!(e.outcome, "unreadable");
        assert!(e.text.ends_with('.'), "{}", e.text);
    }
}
