//! The desktop call window on every workspace: once it is on screen, the system is asked to keep
//! it there whichever workspace (virtual desktop, Space) the user goes to. How depends on the
//! system: see [`linux`] for the desktops there, a tool window on Windows, `CanJoinAllSpaces` on
//! macOS. A failure is logged once per run and the window stays, on its own workspace.

#[cfg(target_os = "linux")]
mod linux;

use crate::DesktopCallWindow;
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The native window is made by the event loop, after `show()`: how often it is looked for.
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// How many times.
const LOOKS: u32 = 60;

/// Puts the window on every workspace, soon after `show()`. Returns at once.
pub(super) fn stick(win: &DesktopCallWindow) {
    // The testing backend has no native window.
    if !cfg!(test) {
        look(win.as_weak(), LOOKS);
    }
}

fn native(win: &DesktopCallWindow) -> Option<RawWindowHandle> {
    win.window()
        .with_winit_window(|w| w.window_handle().ok().map(|h| h.as_raw()))
        .flatten()
}

fn look(weak: slint::Weak<DesktopCallWindow>, left: u32) {
    // Closed meanwhile.
    let Some(win) = weak.upgrade() else {
        return;
    };
    if let Some(handle) = native(&win) {
        apply(handle, &win);
    } else if left > 0 {
        slint::Timer::single_shot(LOOK_EVERY, move || look(weak, left - 1));
    } else {
        failed("the native window did not appear");
    }
}

/// Says once per run that the window may stay on one workspace.
fn failed(why: impl std::fmt::Display) {
    static TOLD: AtomicBool = AtomicBool::new(false);
    if !TOLD.swap(true, Ordering::Relaxed) {
        tracing::warn!(%why, "desktop call window may show on one workspace only");
    }
}

#[cfg(target_os = "linux")]
fn apply(handle: RawWindowHandle, win: &DesktopCallWindow) {
    let id = match handle {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    };
    match id {
        Some(id) => linux::stick(id, win.get_caption().into()),
        None => failed("not an X11 window"),
    }
}

#[cfg(windows)]
fn apply(handle: RawWindowHandle, _win: &DesktopCallWindow) {
    match handle {
        RawWindowHandle::Win32(h) => tool_window(h.hwnd.get() as _),
        _ => failed("not a Win32 window"),
    }
}

/// The extended style of a window that virtual desktops leave alone: a tool window, which has no
/// taskbar button either.
#[cfg(any(windows, test))]
fn tool_style(style: u32) -> u32 {
    const WS_EX_TOOLWINDOW: u32 = 0x80;
    const WS_EX_APPWINDOW: u32 = 0x4_0000;
    (style | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW
}

#[cfg(windows)]
fn tool_window(hwnd: windows_sys::Win32::Foundation::HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
    };
    // SAFETY: `hwnd` is this process's live window (borrowed from winit just now) and this is the
    // thread that made it; the calls take no other pointer.
    let done = unsafe {
        let now = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let wanted = tool_style(now);
        if wanted == now {
            return;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted as _);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if done == 0 {
        failed(std::io::Error::last_os_error());
    }
}

#[cfg(target_os = "macos")]
fn apply(handle: RawWindowHandle, _win: &DesktopCallWindow) {
    use objc2_app_kit::{NSView, NSWindowCollectionBehavior as Behavior};
    let RawWindowHandle::AppKit(h) = handle else {
        return failed("not an AppKit window");
    };
    // SAFETY: winit's handle is its live `NSView`, borrowed on the main thread, where Slint runs.
    let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
    let Some(window) = view.window() else {
        return failed("the view has no window");
    };
    // AppKit refuses both at once.
    let behavior = window.collectionBehavior() - Behavior::MoveToActiveSpace;
    window.setCollectionBehavior(behavior | Behavior::CanJoinAllSpaces);
}

/// Called whenever the open window is filled (at least once a second in a call): winit writes the
/// Windows styles again, without ours, whenever one of its own window flags changes.
#[cfg(windows)]
pub(super) fn keep(win: &DesktopCallWindow) {
    if let Some(handle) = native(win) {
        apply(handle, win);
    }
}

#[cfg(not(windows))]
pub(super) fn keep(_win: &DesktopCallWindow) {}

#[cfg(test)]
mod tests {
    use super::tool_style;

    #[test]
    fn a_tool_window_has_no_app_window_style_and_keeps_the_others() {
        // Topmost and app window, as winit makes it.
        assert_eq!(tool_style(0x8 | 0x4_0000), 0x8 | 0x80);
        // Already one: nothing to write.
        assert_eq!(tool_style(0x8 | 0x80), 0x8 | 0x80);
    }
}
