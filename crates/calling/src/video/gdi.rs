//! Windows: the primary screen, read in-process through GDI, so sharing needs no GStreamer or any
//! other runtime.
//!
//! A thread of its own copies the screen `fps` times a second: `BitBlt` of the desktop's device
//! context into a bitmap, the cursor drawn on top as Windows shows it, `GetDIBits` for the BGRA
//! pixels, and [`super::bgra::to_i420`] scales them into the frame size (black borders keep the
//! screen's shape when its resolution changes during a share). GDI handles belong to the thread
//! that made them, so that thread makes, uses and frees them all. The thread is per-monitor DPI
//! aware, so a scaled display is read at its real resolution.
//!
//! UNVERIFIED on a real Windows machine: CI's windows-latest runner grabs frames in the tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo,
    GetSystemMetrics, HICON, ICONINFO, SM_CXSCREEN, SM_CYSCREEN,
};

use super::I420Frame;
use crate::{Error, Result};

/// Frames buffered between the capture and its consumer; older ones are dropped, not queued.
const FRAME_QUEUE: usize = 2;

fn gdi_err(what: impl std::fmt::Display) -> Error {
    Error::Media(format!("could not read the screen (GDI): {what}"))
}

/// The primary screen's size in pixels, as this thread sees it.
fn primary_size() -> Result<(u32, u32)> {
    // SAFETY: plain queries with no pointers.
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    match (u32::try_from(w), u32::try_from(h)) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => Ok((w, h)),
        _ => Err(gdi_err(format!("the primary screen has no size ({w}x{h})"))),
    }
}

/// The primary screen's pixels, copied through GDI. It lives on the thread that opened it.
struct Screen {
    desktop: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    /// What `memory` held before `bitmap`, put back before `bitmap` is read or freed.
    previous: HGDIOBJ,
    size: (u32, u32),
    /// The last [`Screen::grab`]: BGRA, rows top to bottom.
    pixels: Vec<u8>,
}

impl Screen {
    fn open() -> Result<Screen> {
        let size = primary_size()?;
        let (w, h) = (size.0 as i32, size.1 as i32);
        // SAFETY: every handle is checked before use; `Drop` frees the ones that were made.
        unsafe {
            let mut s = Screen {
                desktop: GetDC(None),
                memory: HDC::default(),
                bitmap: HBITMAP::default(),
                previous: HGDIOBJ::default(),
                size,
                pixels: Vec::new(),
            };
            if s.desktop.is_invalid() {
                return Err(gdi_err("no device context for the screen"));
            }
            s.memory = CreateCompatibleDC(Some(s.desktop));
            if s.memory.is_invalid() {
                return Err(gdi_err("no memory device context"));
            }
            s.bitmap = CreateCompatibleBitmap(s.desktop, w, h);
            if s.bitmap.is_invalid() {
                return Err(gdi_err(format!("no {w}x{h} bitmap")));
            }
            s.previous = SelectObject(s.memory, s.bitmap.into());
            Ok(s)
        }
    }

    /// Copies the screen as it is now, the cursor included, into [`Screen::pixels`]. Fails while
    /// Windows shows its secure desktop (a UAC prompt, the lock screen).
    fn grab(&mut self) -> Result<()> {
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        // SAFETY: the handles are valid for `self`'s life; `pixels` is sized for the `h` rows of
        // `w` 32-bit pixels `info` describes.
        unsafe {
            BitBlt(
                self.memory,
                0,
                0,
                w,
                h,
                Some(self.desktop),
                0,
                0,
                // No CAPTUREBLT: it makes the pointer flicker on the sharer's screen, and with the
                // desktop composited (Windows 8 and later) layered windows are in the copy anyway.
                SRCCOPY,
            )
            .map_err(|e| gdi_err(format!("BitBlt: {e}")))?;
            self.draw_cursor();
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
            self.pixels
                .resize(self.size.0 as usize * self.size.1 as usize * 4, 0);
            // GetDIBits wants the bitmap out of every device context.
            SelectObject(self.memory, self.previous);
            let lines = GetDIBits(
                self.memory,
                self.bitmap,
                0,
                h as u32,
                Some(self.pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            SelectObject(self.memory, self.bitmap.into());
            if lines != h {
                return Err(gdi_err(format!("GetDIBits read {lines} of {h} rows")));
            }
        }
        Ok(())
    }

    /// Draws the mouse pointer where it is, as Windows shows it (the primary screen starts at
    /// 0,0). Best effort: a pointer that cannot be read is left out.
    ///
    /// # Safety
    /// `self.memory` must be a valid device context with `self.bitmap` selected.
    unsafe fn draw_cursor(&self) {
        let mut cursor = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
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
                // GetIconInfo hands over copies of the icon's bitmaps.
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
                cursor.ptScreenPos.x - hotspot.0,
                cursor.ptScreenPos.y - hotspot.1,
                icon,
                0,
                0,
                0,
                None,
                DI_NORMAL,
            );
        }
    }
}

impl Drop for Screen {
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

/// The running capture thread. Dropping it asks the thread to stop; it ends at its next frame.
pub(crate) struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    /// Stops the thread and waits for it (at most a frame's time).
    pub(crate) async fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = tokio::task::spawn_blocking(move || thread.join()).await;
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Not joined here: a drop may run on the async runtime's thread.
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A capture that read its first frame.
pub(crate) struct Started {
    pub frames: mpsc::Receiver<I420Frame>,
    /// The primary screen's size.
    pub screen: (u32, u32),
    /// Every frame's size: the screen fitted within the largest size asked.
    pub size: (u32, u32),
    pub capture: Capture,
}

/// Starts capturing the primary screen at `fps`, scaled to fit `max_size`. Returns once the
/// first frame was read, or with the error that kept it from being read.
pub(crate) async fn start(max_size: (u32, u32), fps: u32) -> Result<Started> {
    let (tx, frames) = mpsc::channel(FRAME_QUEUE);
    let (ready_tx, ready) = oneshot::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread = std::thread::Builder::new()
        .name("ironteams-screen-capture".into())
        .spawn({
            let stop = stop.clone();
            move || run(max_size, fps, &tx, ready_tx, &stop)
        })
        .map_err(|e| Error::Media(format!("screen capture thread not started: {e}")))?;
    let capture = Capture {
        stop,
        thread: Some(thread),
    };
    match ready.await {
        Ok(Ok((screen, size))) => Ok(Started {
            frames,
            screen,
            size,
            capture,
        }),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(gdi_err("the capture thread ended")),
    }
}

/// The capture thread: says on `ready` whether the first grab worked, then sends a frame every
/// `1/fps` until `stop` or the receiver goes.
fn run(
    max_size: (u32, u32),
    fps: u32,
    tx: &mpsc::Sender<I420Frame>,
    ready: oneshot::Sender<Result<((u32, u32), (u32, u32))>>,
    stop: &AtomicBool,
) {
    // SAFETY: changes this thread's DPI awareness only. Before Windows 10 1607 it fails and the
    // screen is read at the size Windows scales it to for this process.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut screen = match Screen::open().and_then(|mut s| s.grab().map(|()| s)) {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let size = super::fit_within(screen.size, max_size);
    if ready.send(Ok((screen.size, size))).is_err() {
        return;
    }
    let interval = Duration::from_secs(1) / fps.max(1);
    let mut next = Instant::now();
    // Grabs failed in a row: logged at the 1st, 2nd, 4th... time.
    let mut failed = 0u64;
    // The first grab is still in `screen.pixels`.
    let mut grabbed = true;
    while !stop.load(Ordering::Relaxed) && !tx.is_closed() {
        if !grabbed {
            grabbed = grab_again(&mut screen, &mut failed);
        }
        if grabbed {
            let frame = super::bgra::to_i420(&screen.pixels, screen.size, size);
            // A full queue drops this frame: the consumer is behind, a newer one follows.
            if let Err(TrySendError::Closed(_)) = tx.try_send(frame) {
                return;
            }
        }
        grabbed = false;
        next += interval;
        let now = Instant::now();
        match next.checked_duration_since(now) {
            Some(wait) => std::thread::sleep(wait),
            // Behind (a slow grab): the next frame is due now, not a burst of missed ones.
            None => next = now,
        }
    }
}

/// Grabs the next frame into `screen` (opened again when the screen changed size). Whether it
/// worked; a failure is logged, not fatal: the secure desktop goes away again.
fn grab_again(screen: &mut Screen, failed: &mut u64) -> bool {
    let result = match primary_size() {
        Ok(size) if size != screen.size => {
            tracing::info!(from = ?screen.size, to = ?size, "the shared screen changed size");
            Screen::open().map(|s| *screen = s)
        }
        Ok(_) => Ok(()),
        Err(e) => Err(e),
    }
    .and_then(|()| screen.grab());
    match result {
        Ok(()) => {
            if *failed > 0 {
                tracing::info!(failed = *failed, "the screen is read again");
                *failed = 0;
            }
            true
        }
        Err(e) => {
            *failed += 1;
            if failed.is_power_of_two() {
                tracing::warn!(%e, failed = *failed, "the screen was not read");
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GitHub's windows-latest runners have an interactive desktop, so GDI can read it.
    #[test]
    fn the_primary_screen_is_read() {
        let mut screen = Screen::open().expect("the screen opens");
        screen.grab().expect("the screen is read");
        let (w, h) = screen.size;
        assert!(w > 0 && h > 0);
        assert_eq!(screen.pixels.len(), w as usize * h as usize * 4);
        // And again, into the same bitmap.
        screen.grab().expect("the screen is read twice");
    }

    #[tokio::test]
    async fn a_capture_sends_frames_of_the_screen_fitted_into_the_size() {
        let mut started = start((1280, 720), 15).await.expect("the capture starts");
        assert_eq!(
            started.size,
            super::super::fit_within(started.screen, (1280, 720))
        );
        for _ in 0..2 {
            let frame = tokio::time::timeout(Duration::from_secs(5), started.frames.recv())
                .await
                .expect("a frame within 5 s")
                .expect("the capture is running");
            assert_eq!(
                (frame.width, frame.height),
                (started.size.0 as usize, started.size.1 as usize)
            );
            assert_eq!(
                frame.data.len(),
                I420Frame::len_for(frame.width, frame.height)
            );
        }
        started.capture.stop().await;
        // The thread ended, and with it the sender.
        while started.frames.recv().await.is_some() {}
    }
}
