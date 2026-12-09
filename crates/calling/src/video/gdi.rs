//! Windows: a screen or a window read through GDI, in-process, so sharing needs no GStreamer or
//! any other runtime. The first way tried for a screen, and the fallback for a window where
//! Windows Graphics Capture is missing (`super::share_rules::methods`).
//!
//! A screen: `BitBlt` of its part of the desktop's device context into a bitmap, the cursor drawn
//! on top as Windows shows it, `GetDIBits` for the BGRA pixels. Its place on the virtual desktop
//! is looked up again every second, so a display change (resolution, a monitor moved) is
//! followed, and a monitor that was unplugged gives way to the primary one. A window:
//! `PrintWindow` with `PW_RENDERFULLCONTENT` (so a covered window is read too, on Windows 8.1 and
//! later), cut to the part Windows draws. GDI handles belong to the thread that made them: the
//! capture thread (`super::win_capture`) makes, uses and frees them all. That thread is
//! per-monitor DPI aware, so a scaled display is read at its real resolution and the cursor lands
//! where it is on any monitor, negative coordinates included.
//!
//! UNVERIFIED on a real Windows machine: CI's windows-latest runner reads frames in the tests.

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HICON, ICONINFO,
    PW_RENDERFULLCONTENT,
};

use super::screencast::CaptureNotice;
use super::win_capture::{Grab, Grabber};
use super::win_sources::{self, Monitor};

/// Grabs between two looks at where the shared monitor is (about a second at 15 a second).
const LOOK_EVERY: u32 = 15;

/// A bitmap of one size to copy pixels into, and the device contexts around it.
struct Surface {
    desktop: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    /// What `memory` held before `bitmap`, put back before `bitmap` is read or freed.
    previous: HGDIOBJ,
    size: (u32, u32),
}

impl Surface {
    fn open(size: (u32, u32)) -> Result<Surface, String> {
        let (w, h) = (size.0 as i32, size.1 as i32);
        if w <= 0 || h <= 0 {
            return Err(format!("nothing to read ({w}x{h})"));
        }
        // SAFETY: every handle is checked before use; `Drop` frees the ones that were made.
        unsafe {
            let mut s = Surface {
                desktop: GetDC(None),
                memory: HDC::default(),
                bitmap: HBITMAP::default(),
                previous: HGDIOBJ::default(),
                size,
            };
            if s.desktop.is_invalid() {
                return Err("no device context for the screen".into());
            }
            s.memory = CreateCompatibleDC(Some(s.desktop));
            if s.memory.is_invalid() {
                return Err("no memory device context".into());
            }
            s.bitmap = CreateCompatibleBitmap(s.desktop, w, h);
            if s.bitmap.is_invalid() {
                return Err(format!("no {w}x{h} bitmap"));
            }
            s.previous = SelectObject(s.memory, s.bitmap.into());
            Ok(s)
        }
    }

    /// Copies the desktop's pixels from `origin` (virtual desktop coordinates) into the bitmap.
    /// Fails while Windows shows its secure desktop (a UAC prompt, the lock screen).
    fn copy_screen(&self, origin: (i32, i32)) -> Result<(), String> {
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        // SAFETY: the handles are valid for `self`'s life.
        unsafe {
            BitBlt(
                self.memory,
                0,
                0,
                w,
                h,
                Some(self.desktop),
                origin.0,
                origin.1,
                // No CAPTUREBLT: it makes the pointer flicker on the sharer's screen, and with the
                // desktop composited (Windows 8 and later) layered windows are in the copy anyway.
                SRCCOPY,
            )
        }
        .map_err(|e| format!("BitBlt: {e}"))
    }

    /// Draws the mouse pointer where it is, as Windows shows it, in a bitmap whose top-left
    /// corner is at `origin` on the virtual desktop. Best effort: a pointer that cannot be read
    /// is left out.
    fn draw_cursor(&self, origin: (i32, i32)) {
        let mut cursor = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `memory` is a valid device context with `bitmap` selected; the icon's bitmaps
        // GetIconInfo hands over are freed here.
        unsafe {
            if GetCursorInfo(&mut cursor).is_err()
                || cursor.flags.0 & CURSOR_SHOWING.0 == 0
                || cursor.hCursor.is_invalid()
            {
                return;
            }
            let icon = HICON::from(cursor.hCursor);
            let mut info = ICONINFO::default();
            let hotspot = if GetIconInfo(icon, &mut info).is_ok() {
                for b in [info.hbmMask, info.hbmColor] {
                    if !b.is_invalid() {
                        let _ = DeleteObject(b.into());
                    }
                }
                (info.xHotspot as i32, info.yHotspot as i32)
            } else {
                (0, 0)
            };
            let _ = DrawIconEx(
                self.memory,
                cursor.ptScreenPos.x - origin.0 - hotspot.0,
                cursor.ptScreenPos.y - origin.1 - hotspot.1,
                icon,
                0,
                0,
                0,
                None,
                DI_NORMAL,
            );
        }
    }

    /// The bitmap's pixels into `out`: BGRA, rows top to bottom, no padding.
    fn read(&self, out: &mut Vec<u8>) -> Result<(), String> {
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative: rows top to bottom.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        out.resize(self.size.0 as usize * self.size.1 as usize * 4, 0);
        // SAFETY: `out` holds the `h` rows of `w` 32-bit pixels `info` describes.
        let lines = unsafe {
            // GetDIBits wants the bitmap out of every device context.
            SelectObject(self.memory, self.previous);
            let lines = GetDIBits(
                self.memory,
                self.bitmap,
                0,
                h as u32,
                Some(out.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            SelectObject(self.memory, self.bitmap.into());
            lines
        };
        if lines != h {
            return Err(format!("GetDIBits read {lines} of {h} rows"));
        }
        Ok(())
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: only the handles `open` made are freed, each once.
        unsafe {
            if !self.memory.is_invalid() {
                if !self.previous.is_invalid() {
                    SelectObject(self.memory, self.previous);
                }
                let _ = DeleteDC(self.memory);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.desktop.is_invalid() {
                ReleaseDC(None, self.desktop);
            }
        }
    }
}

/// One picture of the desktop's rectangle at `origin` of `size` (no pointer), as BGRA: a monitor's
/// picture for the Share picker.
pub(crate) fn screen_picture(origin: (i32, i32), size: (u32, u32)) -> Result<Vec<u8>, String> {
    let surface = Surface::open(size)?;
    surface.copy_screen(origin)?;
    let mut pixels = Vec::new();
    surface.read(&mut pixels)?;
    Ok(pixels)
}

/// One picture of window `id` as BGRA and its size: a window's picture for the Share picker.
/// `None` when the window is minimized (nothing drawn to show).
pub(crate) fn window_picture(id: u64) -> Result<Option<((u32, u32), Vec<u8>)>, String> {
    let mut g = WindowGrabber::open(id)?;
    match g.grab()? {
        Grab::New => Ok(Some((g.size, std::mem::take(&mut g.pixels)))),
        Grab::Same => Ok(None),
        Grab::Closed => Err("the window was closed".into()),
    }
}

/// A monitor read with `BitBlt`.
pub(crate) struct ScreenGrabber {
    monitor: Monitor,
    surface: Surface,
    pixels: Vec<u8>,
    /// Grabs since the monitor's place was last looked up.
    since_look: u32,
    notice: Option<CaptureNotice>,
}

impl ScreenGrabber {
    /// Opens monitor `id` (0: the primary one). One that is gone gives way to the primary one,
    /// with [`CaptureNotice::ScreenGone`].
    pub(crate) fn open(id: u64) -> Result<ScreenGrabber, String> {
        let (monitor, notice) = match win_sources::find_monitor(id, None) {
            Some(m) => (m, None),
            None => {
                tracing::info!("the chosen screen is gone: sharing the main screen");
                let m = win_sources::primary().ok_or("no screen found")?;
                (m, Some(CaptureNotice::ScreenGone))
            }
        };
        Ok(ScreenGrabber {
            surface: Surface::open(monitor.size)?,
            monitor,
            pixels: Vec::new(),
            since_look: 0,
            notice,
        })
    }

    /// Looks up where the shared monitor is now, and follows a change of place or size. Gone:
    /// the primary monitor takes its place.
    fn follow(&mut self) -> Result<(), String> {
        let now = match win_sources::find_monitor(
            self.monitor.handle,
            Some(self.monitor.device.as_str()),
        ) {
            Some(m) => m,
            None => {
                tracing::info!("the shared screen was disconnected: sharing the main screen");
                self.notice = Some(CaptureNotice::ScreenGone);
                win_sources::primary().ok_or("no screen found")?
            }
        };
        if now.size != self.monitor.size {
            tracing::info!(from = ?self.monitor.size, to = ?now.size, "the shared screen changed size");
            self.surface = Surface::open(now.size)?;
        }
        self.monitor = now;
        Ok(())
    }
}

impl Grabber for ScreenGrabber {
    fn grab(&mut self) -> Result<Grab, String> {
        self.since_look += 1;
        if self.since_look >= LOOK_EVERY {
            self.since_look = 0;
            self.follow()?;
        }
        self.surface.copy_screen(self.monitor.origin)?;
        self.surface.draw_cursor(self.monitor.origin);
        self.surface.read(&mut self.pixels)?;
        Ok(Grab::New)
    }

    fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    fn size(&self) -> (u32, u32) {
        self.surface.size
    }

    fn origin(&self) -> (i32, i32) {
        self.monitor.origin
    }

    fn reopen(&mut self) -> Result<(), String> {
        self.follow()?;
        self.surface = Surface::open(self.monitor.size)?;
        Ok(())
    }

    fn take_notice(&mut self) -> Option<CaptureNotice> {
        self.notice.take()
    }
}

/// A window read with `PrintWindow`.
pub(crate) struct WindowGrabber {
    id: u64,
    surface: Option<Surface>,
    /// The whole window as `PrintWindow` drew it, before it is cut to `pixels`.
    whole: Vec<u8>,
    pixels: Vec<u8>,
    size: (u32, u32),
    origin: (i32, i32),
}

impl WindowGrabber {
    pub(crate) fn open(id: u64) -> Result<WindowGrabber, String> {
        if !win_sources::alive(id) {
            return Err("the window was closed".into());
        }
        Ok(WindowGrabber {
            id,
            surface: None,
            whole: Vec::new(),
            pixels: Vec::new(),
            size: (0, 0),
            origin: (0, 0),
        })
    }
}

/// The rectangle of `part` (top-left corner and size, on the virtual desktop) inside `whole`, as
/// `(x, y, width, height)` from `whole`'s corner, clamped inside it.
fn inside(
    whole: ((i32, i32), (u32, u32)),
    part: ((i32, i32), (u32, u32)),
) -> (usize, usize, usize, usize) {
    let ((wx, wy), (ww, wh)) = whole;
    let ((px, py), (pw, ph)) = part;
    let x = (px - wx).clamp(0, ww as i32) as u32;
    let y = (py - wy).clamp(0, wh as i32) as u32;
    let w = pw.min(ww - x);
    let h = ph.min(wh - y);
    (x as usize, y as usize, w as usize, h as usize)
}

impl Grabber for WindowGrabber {
    fn grab(&mut self) -> Result<Grab, String> {
        if !win_sources::alive(self.id) {
            return Ok(Grab::Closed);
        }
        if win_sources::minimized(self.id) {
            return Ok(Grab::Same);
        }
        let whole = win_sources::window_rect(self.id).ok_or("no window rectangle")?;
        let frame = win_sources::window_frame(self.id).unwrap_or(whole);
        if self.surface.as_ref().map(|s| s.size) != Some(whole.1) {
            self.surface = Some(Surface::open(whole.1)?);
        }
        let surface = self.surface.as_ref().ok_or("no bitmap")?;
        // SAFETY: a valid window handle (checked above; a window closing meanwhile only makes
        // the call fail) and the surface's own device context.
        let drawn = unsafe {
            PrintWindow(
                win_sources::hwnd(self.id),
                surface.memory,
                PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT),
            )
        };
        if !drawn.as_bool() {
            return Err("PrintWindow drew nothing".into());
        }
        surface.draw_cursor(whole.0);
        surface.read(&mut self.whole)?;
        let (x, y, w, h) = inside(whole, frame);
        if w == 0 || h == 0 {
            return Err("the window has no size".into());
        }
        let stride = whole.1.0 as usize * 4;
        self.pixels.clear();
        for row in self.whole.chunks_exact(stride).skip(y).take(h) {
            self.pixels.extend_from_slice(&row[x * 4..(x + w) * 4]);
        }
        self.size = (w as u32, h as u32);
        self.origin = frame.0;
        Ok(Grab::New)
    }

    fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn origin(&self) -> (i32, i32) {
        self.origin
    }

    fn reopen(&mut self) -> Result<(), String> {
        self.surface = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::win_sources::test_window::TestWindow;
    use super::*;

    #[test]
    fn the_drawn_part_of_a_window_is_cut_from_the_whole() {
        // Windows 10's invisible borders: 7 px left, right and bottom.
        assert_eq!(
            inside(((100, 100), (654, 407)), ((107, 100), (640, 400))),
            (7, 0, 640, 400)
        );
        // A frame said to reach past the window is cut at its edge.
        assert_eq!(
            inside(((-10, -10), (100, 100)), ((-20, 0), (200, 50))),
            (0, 10, 100, 50)
        );
    }

    // GitHub's windows-latest runners have an interactive desktop, so GDI can read it.
    #[test]
    fn the_primary_screen_is_read() {
        let mut screen = ScreenGrabber::open(0).expect("the screen opens");
        assert!(screen.take_notice().is_none());
        assert!(matches!(screen.grab(), Ok(Grab::New)));
        let (w, h) = screen.size();
        assert!(w > 0 && h > 0);
        assert_eq!(screen.pixels().len(), w as usize * h as usize * 4);
        // And again, into the same bitmap, and after opening it again.
        assert!(matches!(screen.grab(), Ok(Grab::New)));
        screen.reopen().expect("opened again");
        assert!(matches!(screen.grab(), Ok(Grab::New)));
    }

    #[test]
    fn every_screen_is_read_and_a_gone_one_gives_way_to_the_main_one() {
        for m in win_sources::monitors() {
            let mut screen = ScreenGrabber::open(m.handle).expect("the screen opens");
            assert!(matches!(screen.grab(), Ok(Grab::New)), "{m:?}");
            assert_eq!((screen.size(), screen.origin()), (m.size, m.origin));
        }
        let mut gone = ScreenGrabber::open(1).expect("the main screen instead");
        assert_eq!(gone.take_notice(), Some(CaptureNotice::ScreenGone));
        assert_eq!(gone.take_notice(), None, "said once");
        let main = win_sources::primary().unwrap();
        assert_eq!(gone.origin(), main.origin);
    }

    #[test]
    fn a_window_is_read_until_it_is_closed() {
        let mut window = TestWindow::open();
        let mut g = WindowGrabber::open(window.id).expect("the window opens");
        // Its first paint may take a moment.
        let mut read = false;
        for _ in 0..50 {
            if matches!(g.grab(), Ok(Grab::New)) {
                read = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(read, "the window was read");
        let (w, h) = g.size();
        assert!(w > 100 && h > 100, "{w}x{h}");
        assert_eq!(g.pixels().len(), w as usize * h as usize * 4);
        window.close();
        assert!(matches!(g.grab(), Ok(Grab::Closed)));
        assert!(WindowGrabber::open(window.id).is_err());
    }
}
