//! Windows: the screens and windows the Share picker lists, and finding them again while they
//! are shared (a screen by its handle, else by its device name after a display change).
//!
//! Ids are the raw `HMONITOR` and `HWND` values: they stay the same while the screen is plugged
//! in and the window is open, and the capture checks they still are. Window titles are shown to
//! the user only, never logged.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetShellWindow, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow,
    IsIconic, IsWindow, IsWindowVisible, MONITORINFOF_PRIMARY, SW_RESTORE, ShowWindow,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR};

use super::screencast::{Picture, ScreenSource, Sources, WindowSource};
use super::share_rules::{WindowFacts, app_name, listable, match_window, screen_numbers};

pub(crate) fn hwnd(id: u64) -> HWND {
    HWND(id as usize as *mut c_void)
}

pub(crate) fn hmonitor(id: u64) -> HMONITOR {
    HMONITOR(id as usize as *mut c_void)
}

/// A monitor as Windows describes it, in physical pixels (the calling thread must be per-monitor
/// DPI aware for that; the capture thread and [`list`] are).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Monitor {
    pub handle: u64,
    /// `\\.\DISPLAY1`: the same monitor after a display change gets a new handle but keeps it.
    pub device: String,
    /// Its top-left corner on the virtual desktop (negative left of or above the primary one).
    pub origin: (i32, i32),
    pub size: (u32, u32),
    pub primary: bool,
}

fn rect_size(r: &RECT) -> (u32, u32) {
    (
        u32::try_from(r.right - r.left).unwrap_or(0),
        u32::try_from(r.bottom - r.top).unwrap_or(0),
    )
}

/// Every monitor, in the order Windows enumerates them.
pub(crate) fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Vec` `monitors` passed, alive for the whole enumeration.
        let list = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a MONITORINFOEXW and its `cbSize` says so.
        let ok = unsafe { GetMonitorInfoW(m, (&raw mut info).cast::<MONITORINFO>()) };
        if ok.as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let name = &info.szDevice;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            list.push(Monitor {
                handle: m.0 as usize as u64,
                device: String::from_utf16_lossy(&name[..len]),
                origin: (r.left, r.top),
                size: rect_size(&r),
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        true.into()
    }
    let mut list: Vec<Monitor> = Vec::new();
    // SAFETY: the callback only touches `list` through the pointer, during the call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut list as isize));
    }
    list
}

/// The monitor `handle` names (0: the primary one), else the one with the same `device` name
/// (a display change gave it a new handle). `None` when it is gone.
pub(crate) fn find_monitor(handle: u64, device: Option<&str>) -> Option<Monitor> {
    let all = monitors();
    if handle == 0 {
        return all.into_iter().find(|m| m.primary);
    }
    let by_device = device.and_then(|d| all.iter().position(|m| m.device == d));
    match all.iter().position(|m| m.handle == handle).or(by_device) {
        Some(i) => all.into_iter().nth(i),
        None => None,
    }
}

/// The primary monitor (or the first one, if Windows names none).
pub(crate) fn primary() -> Option<Monitor> {
    let all = monitors();
    let i = all.iter().position(|m| m.primary).unwrap_or(0);
    all.into_iter().nth(i)
}

/// Whether window `id` still exists.
pub(crate) fn alive(id: u64) -> bool {
    // SAFETY: a plain query; any value is accepted.
    unsafe { IsWindow(Some(hwnd(id))).as_bool() }
}

/// Whether window `id` is minimized.
pub(crate) fn minimized(id: u64) -> bool {
    // SAFETY: a plain query.
    unsafe { IsIconic(hwnd(id)).as_bool() }
}

/// Restores window `id` when it is minimized, so there is something to share. Whether it was.
pub(crate) fn restore(id: u64) -> bool {
    if !minimized(id) {
        return false;
    }
    // SAFETY: a plain request to the window.
    unsafe {
        let _ = ShowWindow(hwnd(id), SW_RESTORE);
    }
    true
}

/// Window `id`'s outer rectangle: top-left corner and size.
pub(crate) fn window_rect(id: u64) -> Option<((i32, i32), (u32, u32))> {
    let mut r = RECT::default();
    // SAFETY: `r` is a RECT to write.
    unsafe { GetWindowRect(hwnd(id), &mut r) }.ok()?;
    Some(((r.left, r.top), rect_size(&r)))
}

/// The part of window `id` that is drawn (without the invisible resize borders of Windows 10 and
/// later), on the virtual desktop. Falls back to [`window_rect`].
pub(crate) fn window_frame(id: u64) -> Option<((i32, i32), (u32, u32))> {
    let mut r = RECT::default();
    // SAFETY: `r` is a RECT, the size given is its own.
    let got = unsafe {
        DwmGetWindowAttribute(
            hwnd(id),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut r).cast(),
            size_of::<RECT>() as u32,
        )
    };
    match got {
        Ok(()) if r.right > r.left && r.bottom > r.top => Some(((r.left, r.top), rect_size(&r))),
        _ => window_rect(id),
    }
}

/// The program path of process `pid`, if it can be read.
fn program_path(pid: u32) -> Option<String> {
    // SAFETY: the handle is closed once read; the buffer's length is passed with it.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let read = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        read.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// What Windows says about window `h`, and its process id.
fn facts(h: HWND, us: u32, shell: HWND) -> (WindowFacts, u32) {
    // SAFETY: plain queries about a window handle; buffers are passed with their sizes.
    unsafe {
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let mut cloaked = 0u32;
        let cloaked = DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0;
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&raw mut pid));
        let mut r = RECT::default();
        let size = match GetWindowRect(h, &mut r) {
            Ok(()) => (r.right - r.left, r.bottom - r.top),
            Err(_) => (0, 0),
        };
        let mut title = [0u16; 512];
        let n = GetWindowTextW(h, &mut title).clamp(0, title.len() as i32) as usize;
        let facts = WindowFacts {
            visible: IsWindowVisible(h).as_bool(),
            cloaked,
            tool: ex & WS_EX_TOOLWINDOW.0 != 0,
            app_window: ex & WS_EX_APPWINDOW.0 != 0,
            no_activate: ex & WS_EX_NOACTIVATE.0 != 0,
            owned: GetWindow(h, GW_OWNER).is_ok(),
            shell: h == shell,
            ours: pid == us,
            minimized: IsIconic(h).as_bool(),
            size,
            title: String::from_utf16_lossy(&title[..n]),
        };
        (facts, pid)
    }
}

/// The largest picture of a screen or window in the app's own picker.
const PICTURE: (u32, u32) = (240, 135);

/// `bgra` of `size` as a picture for the picker.
fn picture(bgra: &[u8], size: (u32, u32)) -> Option<Picture> {
    super::bgra::thumbnail(bgra, size, PICTURE).map(|(size, rgba)| Picture { size, rgba })
}

/// A picture of window `h` for the picker: none while it is minimized or not responding
/// (`PrintWindow` would wait for it).
fn window_picture(h: HWND) -> Option<Picture> {
    // SAFETY: plain queries.
    if unsafe { IsIconic(h).as_bool() || IsHungAppWindow(h).as_bool() } {
        return None;
    }
    let (size, bgra) = super::gdi::window_picture(h.0 as usize as u64).ok()??;
    picture(&bgra, size)
}

/// Every top-level window, as Windows lists them, front to back.
fn top_level() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Vec` `windows` passed, alive for the whole enumeration.
        unsafe { &mut *(data.0 as *mut Vec<HWND>) }.push(h);
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback only touches `all` through the pointer, during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&raw mut all as isize));
    }
    all
}

/// The windows the picker lists ([`listable`]), front to back, with a picture of each when
/// `pictures`.
pub(crate) fn windows(pictures: bool) -> Vec<WindowSource> {
    // SAFETY: plain queries.
    let (us, shell) = unsafe { (GetCurrentProcessId(), GetShellWindow()) };
    top_level()
        .into_iter()
        .filter_map(|h| {
            let (f, pid) = facts(h, us, shell);
            listable(&f).then(|| WindowSource {
                id: h.0 as usize as u64,
                title: f.title.trim().to_owned(),
                app: program_path(pid).map(|p| app_name(&p)).unwrap_or_default(),
                picture: if pictures { window_picture(h) } else { None },
            })
        })
        .collect()
}

/// The window an item of Windows' share picker shows (`title` is the item's name, `size` its
/// size), when one visible window fits ([`match_window`]): its handle tells when it closes even
/// if the item's own `Closed` event does not come.
pub(crate) fn window_for_item(title: &str, size: (u32, u32)) -> Option<u64> {
    let candidates: Vec<(u64, String, (u32, u32))> = top_level()
        .into_iter()
        .filter_map(|h| {
            // SAFETY: plain queries; the buffer's length is passed with it.
            let title = unsafe {
                if !IsWindowVisible(h).as_bool() {
                    return None;
                }
                let mut buf = [0u16; 512];
                let n = GetWindowTextW(h, &mut buf).clamp(0, buf.len() as i32) as usize;
                String::from_utf16_lossy(&buf[..n])
            };
            let id = h.0 as usize as u64;
            let size = window_frame(id).map_or((0, 0), |f| f.1);
            Some((id, title, size))
        })
        .collect();
    match_window(&candidates, title, size)
}

/// A window of this app to show Windows' share picker over: the one in front when it is ours,
/// else the first visible one of ours with no owner.
pub(crate) fn own_window() -> Option<u64> {
    // SAFETY: plain queries.
    unsafe {
        let us = GetCurrentProcessId();
        let ours = |h: HWND| {
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&raw mut pid));
            pid == us
        };
        let front = GetForegroundWindow();
        if !front.is_invalid() && ours(front) {
            return Some(front.0 as usize as u64);
        }
        top_level()
            .into_iter()
            .find(|&h| ours(h) && IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err())
            .map(|h| h.0 as usize as u64)
    }
}

/// The screens and windows for the app's own Share picker, with a picture of each. The screens
/// are numbered left to right and listed in that order; their sizes are in physical pixels
/// whatever the scaling. Reads every screen and window once: call it off the UI thread.
pub(crate) fn list() -> Sources {
    // SAFETY: changes this thread's DPI awareness for the enumeration only, then puts it back.
    let before =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let found = monitors();
    let pictures: Vec<Option<Picture>> = found
        .iter()
        .map(|m| {
            super::gdi::screen_picture(m.origin, m.size)
                .ok()
                .and_then(|bgra| picture(&bgra, m.size))
        })
        .collect();
    let windows = windows(true);
    if !before.is_invalid() {
        // SAFETY: as above.
        unsafe {
            SetThreadDpiAwarenessContext(before);
        }
    }
    let numbers = screen_numbers(&found.iter().map(|m| m.origin).collect::<Vec<_>>());
    let mut screens: Vec<ScreenSource> = found
        .iter()
        .zip(numbers)
        .zip(pictures)
        .map(|((m, number), picture)| ScreenSource {
            id: m.handle,
            number,
            size: m.size,
            main: m.primary,
            picture,
        })
        .collect();
    screens.sort_by_key(|s| s.number);
    Sources { screens, windows }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GitHub's windows-latest runners have a desktop with at least one monitor.
    #[test]
    fn the_screens_are_listed_with_one_main_screen() {
        let s = list();
        assert!(!s.screens.is_empty());
        assert_eq!(s.screens.iter().filter(|s| s.main).count(), 1);
        for (i, screen) in s.screens.iter().enumerate() {
            assert_eq!(screen.number, i as u32 + 1);
            assert!(screen.size.0 > 0 && screen.size.1 > 0);
        }
        let main = s.screens.iter().find(|s| s.main).unwrap();
        // A picture of it for the picker, no larger than the picker shows.
        let picture = main.picture.as_ref().expect("a picture of the main screen");
        assert!(picture.size.0 <= PICTURE.0 && picture.size.1 <= PICTURE.1);
        assert_eq!(
            picture.rgba.len(),
            (picture.size.0 * picture.size.1 * 4) as usize
        );
        assert_eq!(find_monitor(0, None).map(|m| m.handle), Some(main.id));
        assert_eq!(find_monitor(main.id, None).map(|m| m.handle), Some(main.id));
        // A monitor whose handle changed is found by its device name; one that is gone is not.
        let device = primary().unwrap().device;
        assert_eq!(
            find_monitor(1, Some(&device)).map(|m| m.handle),
            Some(main.id)
        );
        assert_eq!(find_monitor(1, Some("\\\\.\\NOPE")), None);
    }

    #[test]
    fn a_window_of_this_app_is_never_listed() {
        let mut w = test_window::TestWindow::open();
        assert!(alive(w.id));
        assert!(!minimized(w.id));
        assert!(!windows(false).iter().any(|s| s.id == w.id));
        // It is ours, so Windows' share picker can be shown over it.
        assert!(own_window().is_some());
        let (_, (width, height)) = window_rect(w.id).expect("its rectangle");
        assert!(width > 0 && height > 0);
        assert!(window_frame(w.id).is_some());
        // An item of the share picker named after it finds it (each test window's title is its
        // own).
        let (_, size) = window_frame(w.id).unwrap();
        assert_eq!(window_for_item(&w.title, size), Some(w.id));
        w.close();
        assert!(!alive(w.id));
        assert_eq!(window_for_item(&w.title, size), None);
    }
}

/// A window of the test process to share in the tests.
#[cfg(test)]
pub(crate) mod test_window {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::Duration;

    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        TranslateMessage, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };
    use windows::core::{HSTRING, w};

    /// A plain 640x400 window, open until [`TestWindow::close`] or a drop. Its messages are
    /// handled on a thread of its own, as an app's are: `PrintWindow` waits for the window to
    /// paint, and Windows Graphics Capture for it to be drawn.
    pub(crate) struct TestWindow {
        pub id: u64,
        /// "IronTeams capture test PID-N": no two test windows share it, also when nextest runs
        /// each test in a process of its own.
        pub title: String,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestWindow {
        pub(crate) fn open() -> TestWindow {
            static COUNT: AtomicU32 = AtomicU32::new(0);
            let title = format!(
                "IronTeams capture test {}-{}",
                std::process::id(),
                COUNT.fetch_add(1, Ordering::Relaxed)
            );
            let name = HSTRING::from(title.as_str());
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn({
                let stop = stop.clone();
                move || {
                    // SAFETY: a window of the predefined STATIC class, made, served and destroyed
                    // on this thread.
                    unsafe {
                        let h = CreateWindowExW(
                            WINDOW_EX_STYLE(0),
                            w!("STATIC"),
                            &name,
                            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                            100,
                            100,
                            640,
                            400,
                            None,
                            None,
                            None,
                            None,
                        )
                        .expect("a test window");
                        tx.send(h.0 as usize as u64).unwrap();
                        let mut msg = MSG::default();
                        while !stop.load(Ordering::Relaxed) {
                            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        let _ = DestroyWindow(h);
                    }
                }
            });
            TestWindow {
                id: rx.recv().expect("the window was made"),
                title,
                stop,
                thread: Some(thread),
            }
        }

        /// Destroys the window, as a user closing it would.
        pub(crate) fn close(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            self.close();
        }
    }
}
