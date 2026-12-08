//! The file viewer (`ViewerStore`, `ui/organisms/file_viewer.slint`): one overlay over every view
//! that shows a PDF, an Office file as the PDF Graph makes of it, a picture or a text file. File
//! cards in chats and channels and the Files view open files here; the view underneath stays.
//!
//! The overlay comes up at once with "Opening …"; a failure says so in it, with a way to the
//! browser. A PDF is never drawn whole: the window reports which pages are on screen
//! (`ViewerCmd::ViewRange`) and one task per document draws those and one page on each side
//! (`page_window::plan`), newest report first, at the width they are shown at, while the bitmaps
//! of pages far away are dropped, so only a few pages are in memory. The downloaded bytes go to
//! the disk cache (`file_cache`) and then into the parsed document, never kept twice; closing
//! frees everything.

use super::*;
use crate::support::save_as;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long a zoom waits for its next step before the pages are drawn again.
const ZOOM_SETTLE: Duration = Duration::from_millis(150);
/// The viewer's size before the window says it: a picture is decoded to fit it.
const DEFAULT_PX: (u32, u32) = (1920, 1200);
/// What the viewer says when a file cannot be fetched or read.
const OPEN_FAILED: &str = "Couldn't open this file.";

/// What the viewer shows a file as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerKind {
    /// A PDF, or an Office file Graph converts to PDF: pages drawn as they come on screen.
    Pages,
    /// A picture, decoded to the viewer's size.
    Image,
    /// Plain text and code, in a monospace font.
    Text,
    /// Markdown, rendered.
    Markdown,
    /// A spreadsheet (read here, no conversion), CSV or TSV: a grid with a tab per sheet.
    Sheet,
    /// JSON, pretty-printed in a monospace font (as it is when it does not parse).
    Json,
}

impl ViewerKind {
    /// How the viewer shows `item`, or `None` when it cannot (the browser or the desktop app
    /// opens those).
    pub fn of(item: &DriveItem) -> Option<ViewerKind> {
        match Preview::of(item) {
            Preview::Pages => Some(ViewerKind::Pages),
            Preview::Image => Some(ViewerKind::Image),
            Preview::Text => Some(ViewerKind::Text),
            Preview::Markdown => Some(ViewerKind::Markdown),
            Preview::Sheet => Some(ViewerKind::Sheet),
            Preview::Json => Some(ViewerKind::Json),
            Preview::Browser | Preview::Player => None,
        }
    }

    /// The word `ViewerStore.kind` takes.
    pub fn as_str(self) -> &'static str {
        match self {
            ViewerKind::Pages => "pages",
            ViewerKind::Image => "image",
            ViewerKind::Text => "text",
            ViewerKind::Markdown => "markdown",
            ViewerKind::Sheet => "sheet",
            ViewerKind::Json => "json",
        }
    }

    /// The biggest file of this kind the viewer opens.
    pub fn max_bytes(self) -> u64 {
        match self {
            ViewerKind::Pages => MAX_OPEN_BYTES,
            ViewerKind::Image
            | ViewerKind::Text
            | ViewerKind::Markdown
            | ViewerKind::Sheet
            | ViewerKind::Json => MAX_PREVIEW_BYTES,
        }
    }
}

/// What the viewer asks the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewerCmd {
    /// The viewer was closed: everything it held goes.
    Close,
    /// Pages `first..=last` (from 0) are on screen, shown this many pixels wide.
    ViewRange(usize, usize, u32),
    /// The viewer is this many pixels wide and tall (a picture is decoded to fit).
    ViewSize(u32, u32),
    /// Save the file where the user chooses.
    Download,
    /// Open the file in the browser.
    Browser,
}

impl ViewerCmd {
    /// The commands `ViewerStore.command(name, argument)` sends; the page and size reports come
    /// from `src/ui/viewer.rs`.
    pub fn parse(name: &str, _arg: &str) -> Option<ViewerCmd> {
        Some(match name {
            "close" => ViewerCmd::Close,
            "download" => ViewerCmd::Download,
            "browser" => ViewerCmd::Browser,
            _ => return None,
        })
    }
}

/// The file open in the viewer.
pub(super) struct Shown {
    /// Which opening this is: what finishes for an older one is dropped.
    seq: u64,
    /// The file; only its name while a chat link resolves.
    item: DriveItem,
    /// The link the file came from (a chat file card), for Open in browser.
    link: Option<String>,
    /// The parsed PDF while pages are shown.
    doc: Option<Arc<preview::Document>>,
    /// The tallest page's height over its width (how big a page bitmap can get).
    tallest: f32,
    /// The pages that have a bitmap on screen, and the width it was drawn at.
    drawn: BTreeMap<usize, u32>,
    /// The newest report of the pages on screen: first, last, width, and when it came.
    want: Option<(usize, usize, u32, Instant)>,
    /// A task is drawing pages for this document.
    drawing: bool,
}

/// What the viewer shows of a text file: the start of it, decoded (UTF-8, or UTF-16 with a
/// byte order mark); JSON pretty-printed when it parses.
pub(super) fn text_of(kind: ViewerKind, bytes: &[u8]) -> String {
    let text = preview::decode_text(bytes);
    let text = match kind {
        ViewerKind::Json => preview::pretty_json(&text).unwrap_or(text),
        _ => text,
    };
    text.chars().take(MAX_TEXT_CHARS).collect()
}

/// A file name's extension, lowercase, without the dot.
fn extension_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The demo's file for `item` (no network): three pages, a picture, or a few lines.
fn demo_bytes(item: &DriveItem, kind: ViewerKind) -> Vec<u8> {
    match kind {
        ViewerKind::Pages => crate::demo::drive_pdf(&[(612, 792), (612, 792), (612, 792)]),
        // The demo has no spreadsheet file: a workbook opens as the demo's CSV.
        ViewerKind::Text | ViewerKind::Markdown | ViewerKind::Json | ViewerKind::Sheet => {
            crate::demo::drive_file_text(&item.name).into_bytes()
        }
        ViewerKind::Image => {
            let mut png = Vec::new();
            let _ = image::RgbaImage::from_pixel(320, 200, image::Rgba([70, 71, 199, 255]))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png);
            png
        }
    }
}

impl Engine {
    pub(in crate::backend) async fn file_viewer_cmd(self: &Arc<Self>, cmd: ViewerCmd) {
        match cmd {
            ViewerCmd::Close => self.file_viewer_close(),
            ViewerCmd::ViewRange(first, last, px) => self.file_viewer_view_range(first, last, px),
            ViewerCmd::ViewSize(w, h) => {
                self.drive.lock().unwrap().viewer_px = Some((w.max(1), h.max(1)));
            }
            ViewerCmd::Download => self.file_viewer_download().await,
            ViewerCmd::Browser => self.file_viewer_browser(),
        }
    }

    /// Brings the viewer up at once with "Opening <name>…", before anything is fetched, and
    /// returns the opening's number.
    fn file_viewer_begin(&self, name: &str, link: Option<String>) -> u64 {
        let seq = {
            let mut d = self.drive.lock().unwrap();
            d.viewer_seq += 1;
            let seq = d.viewer_seq;
            d.viewer = Some(Shown {
                seq,
                item: DriveItem {
                    name: name.to_owned(),
                    ..DriveItem::default()
                },
                link,
                doc: None,
                tallest: 1.0,
                drawn: BTreeMap::new(),
                want: None,
                drawing: false,
            });
            seq
        };
        self.ui.file_viewer(FileViewerData {
            seq,
            title: name.to_owned(),
            state: "loading",
            ..FileViewerData::default()
        });
        seq
    }

    /// Whether `seq` is still the opening on screen.
    fn file_viewer_current(&self, seq: u64) -> bool {
        let d = self.drive.lock().unwrap();
        d.viewer.as_ref().is_some_and(|s| s.seq == seq)
    }

    /// Opens a file of a drive in the viewer. The same file, already open there, stays as it is
    /// (a second click does not fetch it again).
    pub(super) async fn file_viewer_open(self: &Arc<Self>, item: DriveItem, link: Option<String>) {
        let held = {
            let d = self.drive.lock().unwrap();
            d.viewer.as_ref().is_some_and(|s| {
                !item.id.is_empty()
                    && s.item.id == item.id
                    && s.item.drive_id == item.drive_id
                    && s.item.modified_ms == item.modified_ms
            })
        };
        if held {
            return;
        }
        let seq = self.file_viewer_begin(&item.name, link);
        self.file_viewer_load(seq, item).await;
    }

    /// A chat file card: the viewer comes up under the name the link carries (`name`, may be
    /// empty), then the link resolves to its drive item, which opens.
    pub(super) async fn file_viewer_open_link(self: &Arc<Self>, url: &str, name: &str) {
        let held = {
            let d = self.drive.lock().unwrap();
            d.viewer
                .as_ref()
                .is_some_and(|s| s.link.as_deref() == Some(url))
        };
        if held {
            return;
        }
        let seq = self.file_viewer_begin(name, Some(url.to_owned()));
        match browse::item_from_share(&self.client, url).await {
            Ok(item) if item.is_folder => {
                self.file_viewer_fail(seq, "This link is a folder. Open it in the browser.");
            }
            Ok(item) => self.file_viewer_load(seq, item).await,
            Err(err) => {
                tracing::info!(%err, "viewer: file card link not resolved");
                self.file_viewer_fail(seq, OPEN_FAILED);
            }
        }
    }

    /// Fetches the file (from the disk cache when it is there) and shows it.
    async fn file_viewer_load(self: &Arc<Self>, seq: u64, item: DriveItem) {
        {
            let mut d = self.drive.lock().unwrap();
            match d.viewer.as_mut() {
                Some(s) if s.seq == seq => s.item = item.clone(),
                _ => return,
            }
        }
        let Some(kind) = ViewerKind::of(&item) else {
            return self.file_viewer_fail(seq, "IronTeams can't show this kind of file.");
        };
        if item.size > kind.max_bytes() {
            tracing::info!(
                kind = kind.as_str(),
                size = item.size,
                "viewer: file too big"
            );
            return self.file_viewer_fail(seq, "This file is too big to show here.");
        }
        let started = Instant::now();
        let bytes = match self.file_viewer_bytes(&item, kind).await {
            Ok(b) => b,
            Err(err) => {
                tracing::warn!(%err, kind = kind.as_str(), "viewer: file not fetched");
                return self.file_viewer_fail(seq, OPEN_FAILED);
            }
        };
        if !self.file_viewer_current(seq) {
            return;
        }
        let len = bytes.len();
        let title = item.name.clone();
        let shown = match kind {
            ViewerKind::Pages => self.file_viewer_show_pages(seq, title, bytes).await,
            ViewerKind::Image => {
                let (w, h) = self.drive.lock().unwrap().viewer_px.unwrap_or(DEFAULT_PX);
                let decoded = tokio::task::spawn_blocking(move || {
                    crate::backend::util::decode_image(&bytes, w, h)
                })
                .await
                .ok()
                .flatten();
                match decoded {
                    Some(px) => self.file_viewer_ready(FileViewerData {
                        seq,
                        title,
                        state: "ready",
                        kind: kind.as_str(),
                        image: Some(px),
                        ..FileViewerData::default()
                    }),
                    None => {
                        self.file_viewer_fail(seq, "Couldn't show this picture.");
                        false
                    }
                }
            }
            ViewerKind::Sheet => {
                let csv = preview::is_csv(&item.name) || self.drive_offline();
                let ext = extension_of(&item.name);
                let read = tokio::task::spawn_blocking(move || {
                    if csv {
                        Ok(vec![preview::parse_csv(&bytes)])
                    } else {
                        preview::open_workbook(bytes, &ext).map(|w| w.sheets)
                    }
                })
                .await;
                match read {
                    Ok(Ok(sheets)) if !sheets.is_empty() => {
                        self.file_viewer_ready(FileViewerData {
                            seq,
                            title,
                            state: "ready",
                            kind: kind.as_str(),
                            sheets,
                            ..FileViewerData::default()
                        })
                    }
                    Ok(Err(preview::Error::PasswordProtected)) => {
                        self.file_viewer_fail(seq, "This file is protected with a password.");
                        false
                    }
                    _ => {
                        self.file_viewer_fail(seq, OPEN_FAILED);
                        false
                    }
                }
            }
            ViewerKind::Text | ViewerKind::Markdown | ViewerKind::Json => {
                let text = text_of(kind, &bytes);
                drop(bytes);
                let rtl = render::base_direction(&text) == render::Dir::Rtl;
                self.file_viewer_ready(FileViewerData {
                    seq,
                    title,
                    state: "ready",
                    kind: kind.as_str(),
                    text,
                    rtl,
                    ..FileViewerData::default()
                })
            }
        };
        if shown {
            tracing::info!(
                kind = kind.as_str(),
                bytes = len,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "viewer: file shown"
            );
        }
    }

    /// The file's bytes: the demo's offline, else the disk cache, else Graph (the file itself,
    /// or its PDF for an Office file), which then goes to the cache.
    async fn file_viewer_bytes(
        &self,
        item: &DriveItem,
        kind: ViewerKind,
    ) -> anyhow::Result<Vec<u8>> {
        if self.drive_offline() {
            return Ok(demo_bytes(item, kind));
        }
        let convert = kind == ViewerKind::Pages && FileKind::of(item) != FileKind::Pdf;
        let place = file_cache::place(
            item,
            if convert {
                file_cache::PDF
            } else {
                file_cache::FILE
            },
        );
        if let Some((dir, key)) = place.clone() {
            let hit = tokio::task::spawn_blocking(move || file_cache::read(&dir, &key))
                .await
                .ok()
                .flatten();
            if let Some(bytes) = hit {
                tracing::info!(bytes = bytes.len(), "viewer: file from the disk cache");
                return Ok(bytes);
            }
        }
        let bytes = if convert {
            preview::office_to_pdf(&self.client, &item.drive_id, &item.id, &item.name).await?
        } else {
            ops::download(&self.client, item).await?
        };
        let Some((dir, key)) = place else {
            return Ok(bytes);
        };
        // Written from the buffer that is then parsed: one copy in memory, not two.
        Ok(tokio::task::spawn_blocking(move || {
            file_cache::store(&dir, &key, &bytes);
            bytes
        })
        .await?)
    }

    /// Parses the PDF and shows its pages, each as a blank sheet of its own shape until the
    /// window says it is on screen. False when it could not be shown.
    async fn file_viewer_show_pages(
        self: &Arc<Self>,
        seq: u64,
        title: String,
        bytes: Vec<u8>,
    ) -> bool {
        let opened = tokio::task::spawn_blocking(move || {
            let doc = preview::Document::open(bytes)?;
            let aspects: Vec<f32> = (0..doc.page_count())
                .map(|p| doc.page_size(p).map_or(1.0, |(w, h)| h / w.max(1.0)))
                .collect();
            Ok::<_, preview::Error>((doc, aspects))
        })
        .await;
        let (doc, aspects) = match opened {
            Ok(Ok((doc, aspects))) if !aspects.is_empty() => (doc, aspects),
            Ok(Err(preview::Error::PasswordProtected)) => {
                self.file_viewer_fail(seq, "This PDF is protected with a password.");
                return false;
            }
            _ => {
                self.file_viewer_fail(seq, OPEN_FAILED);
                return false;
            }
        };
        let tallest = aspects.iter().copied().fold(0.1_f32, f32::max);
        {
            let mut d = self.drive.lock().unwrap();
            let Some(s) = d.viewer.as_mut().filter(|s| s.seq == seq) else {
                return false;
            };
            s.doc = Some(Arc::new(doc));
            s.tallest = tallest;
        }
        self.ui.file_viewer(FileViewerData {
            seq,
            title,
            state: "ready",
            kind: ViewerKind::Pages.as_str(),
            aspects,
            ..FileViewerData::default()
        });
        true
    }

    /// Shows `data` if its opening is still the one on screen.
    fn file_viewer_ready(&self, data: FileViewerData) -> bool {
        if !self.file_viewer_current(data.seq) {
            return false;
        }
        self.ui.file_viewer(data);
        true
    }

    /// Says in the viewer that the file cannot be shown; it offers the browser.
    fn file_viewer_fail(&self, seq: u64, message: &str) {
        let title = {
            let d = self.drive.lock().unwrap();
            match d.viewer.as_ref().filter(|s| s.seq == seq) {
                Some(s) => s.item.name.clone(),
                None => return,
            }
        };
        self.ui.file_viewer(FileViewerData {
            seq,
            title,
            state: "error",
            message: message.to_owned(),
            ..FileViewerData::default()
        });
    }

    fn file_viewer_close(&self) {
        {
            let mut d = self.drive.lock().unwrap();
            d.viewer = None;
            d.viewer_seq += 1;
        }
        self.ui.file_viewer_closed();
    }

    /// The window's report of the pages on screen: kept as the newest, and a drawing task starts
    /// unless one runs.
    fn file_viewer_view_range(self: &Arc<Self>, first: usize, last: usize, px: u32) {
        let seq = {
            let mut d = self.drive.lock().unwrap();
            let Some(s) = d.viewer.as_mut() else {
                return;
            };
            if s.doc.is_none() {
                return;
            }
            s.want = Some((first, last, px.max(1), Instant::now()));
            if std::mem::replace(&mut s.drawing, true) {
                return;
            }
            s.seq
        };
        let e = self.clone();
        tokio::spawn(async move { e.file_viewer_draw(seq).await });
    }

    /// Draws the pages the newest report wants, one at a time, until none is left; drops the
    /// bitmaps of pages far away on the way.
    async fn file_viewer_draw(self: Arc<Self>, seq: u64) {
        loop {
            let (doc, px, dropped, next, wait) = {
                let mut d = self.drive.lock().unwrap();
                let Some(s) = d.viewer.as_mut().filter(|s| s.seq == seq) else {
                    return;
                };
                let (Some(doc), Some((first, last, px, at))) = (s.doc.clone(), s.want) else {
                    s.drawing = false;
                    return;
                };
                let drawn: Vec<(usize, u32)> = s.drawn.iter().map(|(&p, &w)| (p, w)).collect();
                let keep = page_window::keep_for(px, s.tallest);
                let plan = page_window::plan(first, last, doc.page_count(), &drawn, px, keep);
                for p in &plan.drop {
                    s.drawn.remove(p);
                }
                let next = plan.render.first().copied();
                if next.is_none() {
                    s.drawing = false;
                }
                // A zoom comes in steps: the pages are drawn again once it settles.
                let zooming = drawn
                    .iter()
                    .any(|&(_, w)| !page_window::close_enough(w, px));
                let wait = (zooming && at.elapsed() < ZOOM_SETTLE)
                    .then(|| ZOOM_SETTLE.saturating_sub(at.elapsed()));
                (doc, px, plan.drop, next, wait)
            };
            for p in dropped {
                self.ui.file_viewer_page(seq, p, None);
            }
            let Some(page) = next else {
                return;
            };
            if let Some(wait) = wait {
                tokio::time::sleep(wait).await;
                continue;
            }
            let started = Instant::now();
            let drawn = tokio::task::spawn_blocking(move || {
                doc.render_page(page, px)
                    .map(|r| Pixels::clone_from_slice(&r.pixels, r.width, r.height))
            })
            .await;
            let pixels = match drawn {
                Ok(Ok(p)) => Some(p),
                Ok(Err(err)) => {
                    tracing::warn!(%err, page, "viewer: page not drawn");
                    None
                }
                Err(_) => None,
            };
            {
                let mut d = self.drive.lock().unwrap();
                let Some(s) = d.viewer.as_mut().filter(|s| s.seq == seq) else {
                    return;
                };
                // A page that failed counts as drawn too, so it is not tried again and again.
                s.drawn.insert(page, px);
            }
            tracing::debug!(
                page,
                width = px,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "viewer: page drawn"
            );
            self.ui.file_viewer_page(seq, page, pixels);
        }
    }

    /// Asks where to save the open file, saves it and says so.
    async fn file_viewer_download(self: &Arc<Self>) {
        let open = {
            let d = self.drive.lock().unwrap();
            d.viewer.as_ref().map(|s| (s.seq, s.item.clone()))
        };
        let Some((seq, item)) = open else {
            return;
        };
        // Still resolving a chat link: nothing to save yet.
        if item.id.is_empty() {
            return;
        }
        if self.drive_offline() {
            self.ui
                .file_viewer_status(seq, "Demo mode: nothing is saved".into());
            return;
        }
        let Some(pick) = save_as::ask_format(&sanitize_file_name(&item.name)).await else {
            return;
        };
        let path = pick.path;
        self.ui
            .file_viewer_status(seq, format!("Downloading {}…", item.name));
        let saved = self.save_item_to(&item, path.clone(), pick.format).await;
        if let Err(err) = &saved {
            tracing::warn!(%err, "viewer: download failed");
            // The status line only says it failed; a conversion needs its own plain words.
            if err.to_string() == save_as::CONVERT_FAILED {
                self.ui.banner(save_as::CONVERT_FAILED.into());
            }
        }
        let current = self.file_viewer_current(seq);
        if saved.is_ok() {
            if current {
                self.ui
                    .file_viewer_status(seq, format!("Saved {}", item.name));
            }
            // The notice has the Open and Show in folder buttons.
            self.ui.saved_banner(path);
        } else if current {
            self.ui
                .file_viewer_status(seq, "Couldn't download this file".into());
        } else {
            self.ui.banner("Couldn't download this file".into());
        }
    }

    /// Opens the file's web address, else the link it came from.
    fn file_viewer_browser(&self) {
        let target = {
            let d = self.drive.lock().unwrap();
            d.viewer
                .as_ref()
                .map(|s| (s.seq, s.item.web_url.clone(), s.link.clone()))
        };
        let Some((seq, web, link)) = target else {
            return;
        };
        if web.starts_with("https://") {
            drive_open_web_url(&web);
        } else if let Some(link) = link {
            drive_open_web_url(&link);
        } else {
            self.ui
                .file_viewer_status(seq, "This file has no web address".into());
        }
    }

    /// The viewer's state, for tests: the opening on screen, its pages with a bitmap, and the
    /// file's name.
    #[cfg(test)]
    pub(crate) fn file_viewer_for_test(&self) -> Option<(u64, Vec<usize>, String)> {
        let d = self.drive.lock().unwrap();
        d.viewer.as_ref().map(|s| {
            (
                s.seq,
                s.drawn.keys().copied().collect(),
                s.item.name.clone(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> DriveItem {
        DriveItem {
            name: name.into(),
            ..DriveItem::default()
        }
    }

    #[test]
    fn the_viewer_shows_pdfs_office_files_pictures_and_text() {
        let k = |n: &str| ViewerKind::of(&named(n));
        assert_eq!(k("a.pdf"), Some(ViewerKind::Pages));
        assert_eq!(k("a.docx"), Some(ViewerKind::Pages), "as Graph's PDF");
        assert_eq!(k("a.PPTX"), Some(ViewerKind::Pages));
        for pic in ["a.png", "a.jpg", "a.jpeg", "a.gif", "a.webp", "a.bmp"] {
            assert_eq!(k(pic), Some(ViewerKind::Image), "{pic}");
        }
        for text in ["a.txt", "a.rs", "a.log", "a.yaml"] {
            assert_eq!(k(text), Some(ViewerKind::Text), "{text}");
        }
        for sheet in ["a.xlsx", "a.XLS", "a.ods", "a.csv", "a.tsv"] {
            assert_eq!(k(sheet), Some(ViewerKind::Sheet), "{sheet}");
        }
        assert_eq!(k("a.json"), Some(ViewerKind::Json));
        assert_eq!(k("a.md"), Some(ViewerKind::Markdown));
        for other in ["a.zip", "a.mp4", "a.mp3", "a.heic", "README"] {
            assert_eq!(k(other), None, "{other}");
        }
        assert_eq!(ViewerKind::Pages.max_bytes(), MAX_OPEN_BYTES);
        assert_eq!(ViewerKind::Image.max_bytes(), MAX_PREVIEW_BYTES);
    }

    #[test]
    fn a_text_file_is_cut_to_what_the_viewer_shows() {
        let t = |b: &[u8]| text_of(ViewerKind::Text, b);
        let big = "a".repeat(MAX_TEXT_CHARS + 50);
        assert_eq!(t(big.as_bytes()).chars().count(), MAX_TEXT_CHARS);
        assert_eq!(t("مرحبا".as_bytes()), "مرحبا");
        assert_eq!(t(b"a\xffb"), "a\u{fffd}b", "a bad byte does not stop it");
        // UTF-16 with its byte order mark (Windows Notepad's "Unicode").
        assert_eq!(t(&[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
    }

    #[test]
    fn json_is_pretty_printed_or_shown_as_it_is() {
        let pretty = text_of(ViewerKind::Json, br#"{"b":1,"a":[1,2]}"#);
        assert!(pretty.contains('\n'), "{pretty}");
        assert!(
            pretty.find("\"b\"") < pretty.find("\"a\""),
            "the key order stays"
        );
        assert_eq!(text_of(ViewerKind::Json, b"{not json"), "{not json");
        assert_eq!(
            text_of(ViewerKind::Text, br#"{"b":1}"#),
            r#"{"b":1}"#,
            "only JSON"
        );
    }

    #[test]
    fn the_store_commands_parse() {
        assert_eq!(ViewerCmd::parse("close", ""), Some(ViewerCmd::Close));
        assert_eq!(ViewerCmd::parse("download", ""), Some(ViewerCmd::Download));
        assert_eq!(ViewerCmd::parse("browser", ""), Some(ViewerCmd::Browser));
        assert_eq!(ViewerCmd::parse("zoom", "2"), None);
    }

    #[test]
    fn the_demo_has_a_file_of_every_kind() {
        let pdf = demo_bytes(&named("a.pdf"), ViewerKind::Pages);
        assert_eq!(preview::Document::open(pdf).unwrap().page_count(), 3);
        let png = demo_bytes(&named("a.png"), ViewerKind::Image);
        assert!(crate::backend::util::decode_image(&png, 100, 100).is_some());
        let md = demo_bytes(&named("Meeting notes.md"), ViewerKind::Markdown);
        assert!(
            String::from_utf8(md)
                .unwrap()
                .starts_with("# Meeting notes")
        );
    }
}
