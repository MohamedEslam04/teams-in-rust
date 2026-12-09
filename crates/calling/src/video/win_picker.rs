//! Windows: Windows' own share picker (`GraphicsCapturePicker`), the system dialog with live
//! pictures of every screen and window, as the desktop's portal dialog is on Linux. What the user
//! picks comes back as a `GraphicsCaptureItem`, read with Windows Graphics Capture
//! (`super::wgc::Wgc::open_picked`).
//!
//! A desktop app must tell the picker which window it belongs to (`IInitializeWithWindow`): one
//! of this app's windows ([`super::win_sources::own_window`]). The picker is shown from the
//! capture thread itself (`super::win_capture::start_picked`), in a single-threaded apartment
//! whose messages that thread handles while the dialog is up and for the whole share: Windows
//! tells the item's `Closed` event (the picked window closed) through the queue of the thread
//! that has the item, and a thread that does not read it never hears it. Neither Slint's event
//! loop nor the async runtime waits on the dialog.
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
use windows::Win32::UI::Shell::IInitializeWithWindow;
use windows::core::Interface;

use super::win_capture::pump_messages;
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

/// Shows Windows' share picker over one of this app's windows and waits for the user, handling
/// this thread's messages meanwhile. The thread must be in a single-threaded apartment and keep
/// reading its messages while it uses the item. `Ok(None)` when the user cancelled; an error when
/// the picker could not be shown.
pub(crate) fn pick_on_this_thread() -> Result<Option<GraphicsCaptureItem>, String> {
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
        pump_messages();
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
