//! UI-thread side of the file viewer (`organisms/file_viewer.slint`): fills `ViewerStore` from
//! the engine's `FileViewerData` and page bitmaps, and turns the view's scroll position into the
//! pages on screen (`page_window::on_screen`), which it reports to the engine (`ViewerCmd`) and
//! names in the page indicator.

use super::{UiHandle, img, styled};
use crate::backend::drive::FileViewerData;
use crate::backend::drive::{grid, page_window};
use crate::backend::{Cmd, ViewerCmd};
use crate::data::Pixels;
use crate::{AppWindow, ViewerCell, ViewerPage, ViewerRow, ViewerStore};
use slint::{
    ComponentHandle, Image, Model, ModelNotify, ModelRc, ModelTracker, SharedString, StyledText,
    VecModel,
};
use std::cell::RefCell;
use std::rc::Rc;

/// The pages of the document on screen.
#[derive(Default)]
struct Pages {
    /// The opening they belong to (`FileViewerData::seq`).
    seq: u64,
    model: Option<Rc<VecModel<ViewerPage>>>,
    aspects: Vec<f32>,
    tops: Vec<f32>,
    /// The last report sent to the engine: a scroll inside the same pages sends nothing.
    sent: Option<(usize, usize, u32)>,
}

thread_local! {
    static PAGES: RefCell<Pages> = RefCell::new(Pages::default());
    /// The sheets of the spreadsheet on screen (a tab shows another without the engine).
    static SHEETS: RefCell<Vec<Rc<preview::Sheet>>> = const { RefCell::new(Vec::new()) };
}

/// The rows of a sheet as the grid's model: a row's cells are made when the list shows it, so
/// a big sheet costs its text once, not a Slint model per cell.
struct SheetRows {
    sheet: Rc<preview::Sheet>,
    notify: ModelNotify,
}

impl Model for SheetRows {
    type Data = ViewerRow;

    fn row_count(&self) -> usize {
        self.sheet.rows.len()
    }

    fn row_data(&self, row: usize) -> Option<ViewerRow> {
        let cells = self.sheet.rows.get(row)?;
        Some(ViewerRow {
            num: row as i32 + 1,
            cells: ModelRc::new(VecModel::from(
                cells
                    .iter()
                    // A cell is one line in the grid.
                    .map(|c| ViewerCell {
                        text: if c.contains('\n') {
                            c.replace(['\r', '\n'], " ").into()
                        } else {
                            c.as_str().into()
                        },
                        rtl: render::base_direction(c) == render::Dir::Rtl,
                    })
                    .collect::<Vec<_>>(),
            )),
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// Shows sheet `i` of the open spreadsheet in the grid.
fn show_sheet(w: &AppWindow, i: usize) {
    let Some(sheet) = SHEETS.with(|cell| cell.borrow().get(i).cloned()) else {
        return;
    };
    let s = w.global::<ViewerStore>();
    let widths = grid::column_widths(&sheet.rows);
    let number = grid::number_width(sheet.rows.len());
    s.set_sheet(i as i32);
    s.set_columns(ModelRc::new(VecModel::from(
        (0..widths.len())
            .map(|c| SharedString::from(grid::column_name(c)))
            .collect::<Vec<_>>(),
    )));
    s.set_grid_width(number + widths.iter().sum::<f32>());
    s.set_widths(ModelRc::new(VecModel::from(widths)));
    s.set_num_width(number);
    s.set_truncated(sheet.truncated);
    s.set_rows(ModelRc::new(SheetRows {
        sheet,
        notify: ModelNotify::default(),
    }));
}

/// Empties the grid.
fn clear_sheets(w: &AppWindow) {
    SHEETS.with(|cell| cell.borrow_mut().clear());
    let s = w.global::<ViewerStore>();
    s.set_sheet_names(ModelRc::default());
    s.set_rows(ModelRc::default());
    s.set_columns(ModelRc::default());
    s.set_widths(ModelRc::default());
    s.set_truncated(false);
}

/// Shows `d`: "Opening …", the file, or what went wrong.
pub(crate) fn set(w: &AppWindow, d: FileViewerData) {
    let s = w.global::<ViewerStore>();
    s.set_open(true);
    s.set_title(d.title.as_str().into());
    s.set_state(d.state.into());
    s.set_kind(d.kind.into());
    s.set_message(d.message.into());
    let (image, _) = img(&d.image);
    s.set_image(image);
    s.set_body(if d.kind == "markdown" {
        styled(&d.text)
    } else {
        StyledText::default()
    });
    s.set_rtl(d.rtl);
    s.set_text(d.text.into());
    if d.state == "loading" {
        s.set_status(Default::default());
    }
    let tops = page_window::tops(&d.aspects);
    let rows: Vec<ViewerPage> = tops
        .iter()
        .zip(&d.aspects)
        .map(|(&top, &aspect)| ViewerPage {
            aspect,
            top,
            image: Image::default(),
            ready: false,
        })
        .collect();
    let model = Rc::new(VecModel::from(rows));
    s.set_pages(ModelRc::from(model.clone()));
    s.set_total(d.aspects.iter().sum());
    s.set_current_page(if d.aspects.is_empty() { 0 } else { 1 });
    PAGES.with(|cell| {
        *cell.borrow_mut() = Pages {
            seq: d.seq,
            model: Some(model),
            aspects: d.aspects,
            tops,
            sent: None,
        };
    });
    clear_sheets(w);
    if !d.sheets.is_empty() {
        s.set_sheet_names(ModelRc::new(VecModel::from(
            d.sheets
                .iter()
                .map(|sh| SharedString::from(sh.name.as_str()))
                .collect::<Vec<_>>(),
        )));
        SHEETS.with(|cell| *cell.borrow_mut() = d.sheets.into_iter().map(Rc::new).collect());
        show_sheet(w, 0);
    }
}

/// A page's bitmap came (or went: `None` shows the blank sheet again).
fn set_page(seq: u64, page: usize, pixels: Option<Pixels>) {
    PAGES.with(|cell| {
        let p = cell.borrow();
        if p.seq != seq {
            return;
        }
        let Some(model) = &p.model else {
            return;
        };
        if let Some(mut row) = model.row_data(page) {
            let (image, ready) = img(&pixels);
            row.image = image;
            row.ready = ready;
            model.set_row_data(page, row);
        }
    });
}

/// The viewer is closed: its file, pictures and page bitmaps go.
fn close(w: &AppWindow) {
    let s = w.global::<ViewerStore>();
    s.set_open(false);
    s.set_state(Default::default());
    s.set_kind(Default::default());
    s.set_image(Image::default());
    s.set_text(Default::default());
    s.set_body(StyledText::default());
    s.set_status(Default::default());
    s.set_pages(ModelRc::default());
    PAGES.with(|cell| *cell.borrow_mut() = Pages::default());
    clear_sheets(w);
}

/// Where the view is scrolled to, from the window: sets the page indicator and returns the
/// report for the engine when the pages on screen or their width changed.
fn scrolled(w: &AppWindow, scroll_y: f32, view_h: f32, page_w: f32) -> Option<ViewerCmd> {
    let s = w.global::<ViewerStore>();
    let scale = w.window().scale_factor();
    PAGES.with(|cell| {
        let mut p = cell.borrow_mut();
        let on = page_window::on_screen(
            &p.tops,
            &p.aspects,
            page_w,
            s.get_page_gap(),
            s.get_page_pad(),
            scroll_y,
            view_h,
        )?;
        s.set_current_page(on.current as i32 + 1);
        let report = (on.first, on.last, page_window::render_width(page_w, scale));
        if p.sent == Some(report) {
            return None;
        }
        p.sent = Some(report);
        Some(ViewerCmd::ViewRange(report.0, report.1, report.2))
    })
}

impl UiHandle {
    /// Opens the viewer or changes what it shows.
    pub fn file_viewer(&self, d: FileViewerData) {
        self.run(move |w| set(&w, d));
    }

    /// A page bitmap of opening `seq` came (`Some`) or was dropped (`None`).
    pub fn file_viewer_page(&self, seq: u64, page: usize, pixels: Option<Pixels>) {
        self.run(move |_| set_page(seq, page, pixels));
    }

    /// The line at the bottom of the viewer (a download's progress).
    pub fn file_viewer_status(&self, seq: u64, text: String) {
        self.run(move |w| {
            if PAGES.with(|cell| cell.borrow().seq) == seq {
                w.global::<ViewerStore>().set_status(text.into());
            }
        });
    }

    pub fn file_viewer_closed(&self) {
        self.run(move |w| close(&w));
    }
}

/// Connects the store to the engine: `command` (close, download, browser), and the scroll and
/// size reports, which carry logical pixels and leave as screen pixels.
pub fn wire(window: &AppWindow, send: impl Fn(Cmd) + Clone + 'static) {
    let s = window.global::<ViewerStore>();
    {
        let send = send.clone();
        s.on_command(move |name, arg| {
            if let Some(c) = ViewerCmd::parse(&name, &arg) {
                send(Cmd::Viewer(c));
            }
        });
    }
    {
        let send = send.clone();
        let weak = window.as_weak();
        s.on_scrolled(move |scroll_y, view_h, page_w| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            if let Some(c) = scrolled(&w, scroll_y, view_h, page_w) {
                send(Cmd::Viewer(c));
            }
        });
    }
    {
        let weak = window.as_weak();
        s.on_pick_sheet(move |i| {
            if let Some(w) = weak.upgrade() {
                show_sheet(&w, usize::try_from(i).unwrap_or(0));
            }
        });
    }
    let weak = window.as_weak();
    s.on_resized(move |width, height| {
        let Some(w) = weak.upgrade() else {
            return;
        };
        let scale = w.window().scale_factor();
        let px = |v: f32| (v * scale).round().max(1.0) as u32;
        send(Cmd::Viewer(ViewerCmd::ViewSize(px(width), px(height))));
    });
}
