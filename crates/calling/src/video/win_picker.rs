//! Windows: Windows' own share picker (`GraphicsCapturePicker`), the system dialog with live
//! pictures of every screen and window, as the desktop's portal dialog is on Linux. What the user
//! picks comes back as a `GraphicsCaptureItem`, read with Windows Graphics Capture
//! (`super::wgc::Wgc::open_picked`).
//!
//! A desktop app must tell the picker which window it belongs to (`IInitializeWithWindow`): one
//! of this app's windows ([`super::win_sources::own_window`]). The picker runs on a thread of its
//! own in a single-threaded apartment, which handles its window messages while the dialog is up,
//! so neither Slint's event loop nor the async runtime waits on it. The item is agile, so the
//! capture thread can use it.
//!
//! Where the picker does not exist (Windows before 10 1903) or failed to open once, [`usable`]
//! is false and the app lists the screens and windows itself (`super::win_sources::list`).
//!
//! UNVERIFIED on a real Windows machine: the dialog cannot be driven on CI, so only the parts
//! around it are tested there (the item path through `CreateForMonitor` and `CreateForWindow`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::Graphics::Capture::{
    GraphicsCaptureItem, GraphicsCapturePicker, GraphicsCaptureSession,
};
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize};
use windows::Win32::UI::Shell::IInitializeWithWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};
use windows::core::Interface;

use super::win_sources;

/// The picker failed to open once in this run: the app's own list is used from then on.
static BROKEN: AtomicBool = AtomicBool::new(false);

/// `AsyncStatus::Started`: the dialog is still up.
const STARTED: i32 = 0;
/// `AsyncStatus::Canceled`: the operation was called off (not the user's Cancel, which completes
/// with no item).
const CANCELED: i32 = 2;

/// Whether Windows' own share picker can be used: Windows Graphics Capture exists here and the
/// picker has not failed to open in this run.
pub(crate) fn usable() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    !BROKEN.load(Ordering::Relaxed)
        && *SUPPORTED.get_or_init(|| GraphicsCaptureSession::IsSupported().unwrap_or(false))
}

/// The picker did not open: the app's own list is used from now on.
pub(crate) fn failed() {
    BROKEN.store(true, Ordering::Relaxed);
}

/// Shows Windows' share picker and waits for the user. `Ok(None)` when they cancelled; an error
/// when it could not be shown.
pub(crate) async fn pick() -> Result<Option<GraphicsCaptureItem>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("ironteams-share-picker".into())
        .spawn(move || {
            let _ = tx.send(pick_here());
        })
        .map_err(|e| format!("picker thread not started: {e}"))?;
    rx.await
        .map_err(|_| "the picker's thread ended".to_owned())?
}

/// The picker on this thread: a single-threaded apartment whose messages are handled until the
/// user is done.
fn pick_here() -> Result<Option<GraphicsCaptureItem>, String> {
    // SAFETY: joins this new thread to a single-threaded apartment. It is not left before the
    // thread ends: the item handed out was made here.
    let _ = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) };
    let owner = win_sources::own_window().ok_or("no window of this app to show the picker over")?;
    let picker = GraphicsCapturePicker::new().map_err(|e| format!("GraphicsCapturePicker: {e}"))?;
    let init: IInitializeWithWindow = picker
        .cast()
        .map_err(|e| format!("IInitializeWithWindow: {e}"))?;
    // SAFETY: a window of this process, alive a moment ago.
    unsafe { init.Initialize(win_sources::hwnd(owner)) }
        .map_err(|e| format!("IInitializeWithWindow::Initialize: {e}"))?;
    let op = picker
        .PickSingleItemAsync()
        .map_err(|e| format!("PickSingleItemAsync: {e}"))?;
    tracing::info!("the system share picker is open");
    let status = loop {
        let status = op.Status().map_err(|e| format!("Status: {e}"))?.0;
        if status != STARTED {
            break status;
        }
        let mut msg = MSG::default();
        // SAFETY: this thread's own message queue.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    if status == CANCELED {
        return Ok(None);
    }
    match op.GetResults() {
        Ok(item) => Ok(Some(item)),
        // The user's Cancel: the operation completes with no item.
        Err(e) if e.code().is_ok() => Ok(None),
        Err(e) => Err(format!("PickSingleItemAsync: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picker_that_failed_to_open_is_not_used_again() {
        // Whatever the runner supports, after a failure the app's own list is used.
        failed();
        assert!(!usable());
        BROKEN.store(false, Ordering::Relaxed);
        assert_eq!(
            usable(),
            GraphicsCaptureSession::IsSupported().unwrap_or(false)
        );
    }
}
