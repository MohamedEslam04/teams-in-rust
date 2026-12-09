//! The decisions of the Windows screen and window capture that need no Windows API, so they are
//! tested on every system: which windows the Share picker lists and how screens are numbered, the
//! order the capture methods are tried in, when a picture counts as black, when the frame rate
//! goes down or back up, and when a failing capture is opened again.

use std::time::{Duration, Instant};

/// What a Windows capture reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Only Windows reads the ids; the tests elsewhere only name targets.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum Target {
    /// A monitor, by its `HMONITOR` value; 0 is the primary monitor.
    Screen(u64),
    /// A top-level window, by its `HWND` value.
    Window(u64),
}

/// A way to read pixels on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    /// `BitBlt` of the screen, or `PrintWindow` of a window.
    Gdi,
    /// Windows Graphics Capture (Windows 10 1903 and later), through Direct3D 11.
    Wgc,
    /// GStreamer's `d3d11screencapturesrc` (Desktop Duplication), when GStreamer is installed.
    GstD3d11,
}

impl Method {
    /// The method's name in logs and in the error that lists what was tried.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Method::Gdi => "GDI",
            Method::Wgc => "WGC",
            Method::GstD3d11 => "GStreamer",
        }
    }
}

/// The methods tried for `target`, first to last, until one reads a first picture. A screen:
/// GDI first (it works on every Windows and needs no graphics driver support), then Windows
/// Graphics Capture, then GStreamer's Desktop Duplication source if GStreamer is installed. A
/// window: Windows Graphics Capture first, as it reads a window that other windows cover, then
/// GDI's `PrintWindow` (older Windows).
pub(crate) fn methods(target: Target) -> &'static [Method] {
    match target {
        Target::Screen(_) => &[Method::Gdi, Method::Wgc, Method::GstD3d11],
        Target::Window(_) => &[Method::Wgc, Method::Gdi],
    }
}

/// What every method that was tried said, for the log and the error when none worked.
pub(crate) fn attempts_text(attempts: &[(Method, String)]) -> String {
    attempts
        .iter()
        .map(|(m, why)| format!("{}: {why}", m.name()))
        .collect::<Vec<_>>()
        .join("; ")
}

/// What Windows says about a top-level window, for [`listable`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WindowFacts {
    pub visible: bool,
    /// Hidden by the desktop compositor (another virtual desktop, a suspended Store app).
    pub cloaked: bool,
    /// `WS_EX_TOOLWINDOW`: palettes and floating toolbars, not in the taskbar.
    pub tool: bool,
    /// `WS_EX_APPWINDOW`: in the taskbar even as a tool window.
    pub app_window: bool,
    /// `WS_EX_NOACTIVATE`: overlays and notifications that never take focus.
    pub no_activate: bool,
    /// Owned by another window (a dialog of an app; the app itself is listed).
    pub owned: bool,
    /// The desktop's own window (Program Manager).
    pub shell: bool,
    /// One of this app's own windows.
    pub ours: bool,
    pub minimized: bool,
    /// Its outer size in pixels.
    pub size: (i32, i32),
    pub title: String,
}

/// Whether the Share picker lists a window: the windows the taskbar and Alt+Tab show, other
/// than this app's own. A minimized window is listed (sharing restores it); a window with no
/// size or no title is not.
pub(crate) fn listable(w: &WindowFacts) -> bool {
    w.visible
        && !w.cloaked
        && (!w.tool || w.app_window)
        && !w.no_activate
        && !w.owned
        && !w.shell
        && !w.ours
        && !w.title.trim().is_empty()
        && (w.minimized || (w.size.0 > 1 && w.size.1 > 1))
}

/// The app's name for the picker from its program's path: the file name without `.exe`
/// (`C:\Windows\notepad.exe` is `notepad`).
pub(crate) fn app_name(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match file.len().checked_sub(4) {
        Some(stem) if file.is_char_boundary(stem) && file[stem..].eq_ignore_ascii_case(".exe") => {
            file[..stem].to_owned()
        }
        _ => file.to_owned(),
    }
}

/// The number each screen is shown with (1, 2, ...): left to right, then top to bottom, by the
/// top-left corner of each (`origins`, in the order given).
pub(crate) fn screen_numbers(origins: &[(i32, i32)]) -> Vec<u32> {
    let mut order: Vec<usize> = (0..origins.len()).collect();
    order.sort_by_key(|&i| origins[i]);
    let mut numbers = vec![0; origins.len()];
    for (n, i) in order.into_iter().enumerate() {
        numbers[i] = n as u32 + 1;
    }
    numbers
}

/// Which top-level window (`candidates`: id, title, drawn size) an item of Windows' share picker
/// shows, from the item's name (`title`, a window's title) and size: the one window with that
/// title, else the one among them whose size is within 2 pixels of the item's. `None` when no
/// window or several fit (a screen's item, two windows alike): the item's own `Closed` event is
/// then the only sign it went away.
pub(crate) fn match_window(
    candidates: &[(u64, String, (u32, u32))],
    title: &str,
    size: (u32, u32),
) -> Option<u64> {
    if title.trim().is_empty() {
        return None;
    }
    let named: Vec<&(u64, String, (u32, u32))> =
        candidates.iter().filter(|(_, t, _)| t == title).collect();
    let close = |a: u32, b: u32| a.abs_diff(b) <= 2;
    match named.as_slice() {
        [only] => Some(only.0),
        [] => None,
        several => {
            let mut fit = several
                .iter()
                .filter(|(_, _, s)| close(s.0, size.0) && close(s.1, size.1));
            match (fit.next(), fit.next()) {
                (Some(one), None) => Some(one.0),
                _ => None,
            }
        }
    }
}

/// The brightest a pixel's colour channels may be and still count as black. Protected video and
/// the secure desktop come back pure black; a terminal's black is 12,12,12 and must not count.
const DARK: u8 = 4;
/// Lit samples allowed in a black picture, per thousand: a mouse pointer drawn on black.
const LIT_PER_MILLE: usize = 1;
/// Samples taken across each side of the picture, at most.
const SAMPLES_ACROSS: u32 = 128;

/// Whether a BGRA picture (`size`, rows top to bottom with no padding) is black or nearly: what
/// Windows hands back for protected video and the secure desktop. Cheap: it looks at an evenly
/// spread grid of at most 128 x 128 pixels, and a few lit ones (a mouse pointer) still count as
/// black. A buffer too short for `size` is not black.
pub(crate) fn looks_black(bgra: &[u8], size: (u32, u32)) -> bool {
    let (w, h) = (size.0 as usize, size.1 as usize);
    if w == 0 || h == 0 || bgra.len() < w * h * 4 {
        return false;
    }
    let step = |n: u32| (n / SAMPLES_ACROSS).max(1) as usize;
    let (sx, sy) = (step(size.0), step(size.1));
    let (mut samples, mut lit) = (0usize, 0usize);
    for row in bgra.chunks_exact(w * 4).step_by(sy) {
        for px in row.as_chunks::<4>().0.iter().step_by(sx) {
            samples += 1;
            if px[0] > DARK || px[1] > DARK || px[2] > DARK {
                lit += 1;
            }
        }
    }
    lit * 1000 <= samples * LIT_PER_MILLE
}

/// How long the picture must stay black before the user is told part of it can't be shared.
pub(crate) const BLACK_FOR: Duration = Duration::from_secs(3);

/// What [`BlackWatch::observe`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlackNews {
    /// The picture has been black for [`BLACK_FOR`]: say so, once.
    Hidden,
    /// It shows something again after [`BlackNews::Hidden`] was said.
    Shown,
}

/// Follows whether the shared picture stays black, to tell the user once and to take it back.
#[derive(Debug, Default)]
pub(crate) struct BlackWatch {
    since: Option<Instant>,
    told: bool,
}

impl BlackWatch {
    /// Takes whether the newest picture (read at `now`) [`looks_black`].
    pub(crate) fn observe(&mut self, black: bool, now: Instant) -> Option<BlackNews> {
        if !black {
            self.since = None;
            return std::mem::take(&mut self.told).then_some(BlackNews::Shown);
        }
        let since = *self.since.get_or_insert(now);
        if !self.told && now.saturating_duration_since(since) >= BLACK_FOR {
            self.told = true;
            return Some(BlackNews::Hidden);
        }
        None
    }
}

/// The fewest frames a second a slow capture is lowered to.
pub(crate) const MIN_FPS: u32 = 5;
/// How long the reading and converting times are averaged over before a decision.
const MEASURE_FOR: Duration = Duration::from_secs(2);
/// Too slow: the average takes more than this share of a frame's time, in percent.
const TOO_SLOW: u32 = 85;
/// Room to go up: the average would take less than this share of the faster rate's frame time.
const ROOM: u32 = 50;
/// Calm measures in a row before the rate goes back up.
const CALM_TO_RISE: u32 = 3;

/// Lowers the capture's frame rate when reading and converting a frame takes most of a frame's
/// time, so the share stays smooth instead of falling behind, and raises it again, towards the
/// rate asked for, once there is room. A decision every [`MEASURE_FOR`].
#[derive(Debug)]
pub(crate) struct FpsGovernor {
    wanted: u32,
    fps: u32,
    work: Duration,
    frames: u32,
    started: Option<Instant>,
    calm: u32,
}

impl FpsGovernor {
    pub(crate) fn new(fps: u32) -> FpsGovernor {
        let fps = fps.max(1);
        FpsGovernor {
            wanted: fps,
            fps,
            work: Duration::ZERO,
            frames: 0,
            started: None,
            calm: 0,
        }
    }

    pub(crate) fn fps(&self) -> u32 {
        self.fps
    }

    /// The frame rate one step down: two thirds, not below [`MIN_FPS`] (nor the rate asked for,
    /// when that is lower).
    fn lower(&self) -> u32 {
        (self.fps * 2 / 3).max(MIN_FPS.min(self.wanted))
    }

    /// The frame rate one step up: half again, not above the rate asked for.
    fn higher(&self) -> u32 {
        (self.fps * 3 / 2).max(self.fps + 1).min(self.wanted)
    }

    /// Takes how long one frame took to read and convert, at `now`. The new frame rate when it
    /// changes.
    pub(crate) fn record(&mut self, work: Duration, now: Instant) -> Option<u32> {
        let started = *self.started.get_or_insert(now);
        self.work += work;
        self.frames += 1;
        if now.saturating_duration_since(started) < MEASURE_FOR {
            return None;
        }
        let average = self.work / self.frames;
        self.work = Duration::ZERO;
        self.frames = 0;
        self.started = Some(now);
        let frame = |fps: u32| Duration::from_secs(1) / fps;
        let next = if average * 100 > frame(self.fps) * TOO_SLOW && self.fps > self.lower() {
            self.calm = 0;
            self.lower()
        } else if self.fps < self.wanted && average * 100 < frame(self.higher()) * ROOM {
            self.calm += 1;
            if self.calm < CALM_TO_RISE {
                return None;
            }
            self.calm = 0;
            self.higher()
        } else {
            self.calm = 0;
            return None;
        };
        (next != self.fps).then(|| {
            self.fps = next;
            next
        })
    }
}

/// Whether a capture whose reads failed `failed` times in a row is opened again now: at the
/// 3rd failure, then the 6th, 12th, 24th... A lock screen can last hours, and opening the
/// capture on every frame would only churn.
pub(crate) fn reopen_now(failed: u64) -> bool {
    failed >= 3 && failed.is_multiple_of(3) && (failed / 3).is_power_of_two()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_tries_gdi_then_wgc_then_gstreamer_and_a_window_wgc_then_gdi() {
        assert_eq!(
            methods(Target::Screen(0)),
            [Method::Gdi, Method::Wgc, Method::GstD3d11]
        );
        assert_eq!(methods(Target::Window(7)), [Method::Wgc, Method::Gdi]);
        assert_eq!(
            attempts_text(&[
                (Method::Gdi, "BitBlt: access denied".into()),
                (Method::Wgc, "not supported".into()),
            ]),
            "GDI: BitBlt: access denied; WGC: not supported"
        );
    }

    fn app(title: &str) -> WindowFacts {
        WindowFacts {
            visible: true,
            size: (800, 600),
            title: title.into(),
            ..WindowFacts::default()
        }
    }

    #[test]
    fn the_picker_lists_the_windows_alt_tab_shows() {
        assert!(listable(&app("Report.docx - Word")));
        // Minimized: listed, sharing restores it (its rectangle is a tiny one off screen).
        assert!(listable(&WindowFacts {
            minimized: true,
            size: (0, 0),
            ..app("Notepad")
        }));
        // A tool window that asks for a taskbar button is an app window.
        assert!(listable(&WindowFacts {
            tool: true,
            app_window: true,
            ..app("Player")
        }));
    }

    #[test]
    fn hidden_tool_owned_shell_own_untitled_and_empty_windows_are_left_out() {
        let skipped = [
            WindowFacts {
                visible: false,
                ..app("a")
            },
            WindowFacts {
                cloaked: true,
                ..app("Settings")
            },
            WindowFacts {
                tool: true,
                ..app("Palette")
            },
            WindowFacts {
                no_activate: true,
                ..app("Overlay")
            },
            WindowFacts {
                owned: true,
                ..app("Save As")
            },
            WindowFacts {
                shell: true,
                ..app("Program Manager")
            },
            WindowFacts {
                ours: true,
                ..app("IronTeams")
            },
            app("  "),
            WindowFacts {
                size: (0, 0),
                ..app("Zero")
            },
            WindowFacts {
                size: (1, 400),
                ..app("Line")
            },
        ];
        for w in skipped {
            assert!(!listable(&w), "{w:?}");
        }
    }

    #[test]
    fn the_app_is_named_after_its_program() {
        assert_eq!(app_name(r"C:\Windows\System32\notepad.exe"), "notepad");
        assert_eq!(app_name(r"C:\Program Files\App\Code.EXE"), "Code");
        assert_eq!(app_name("C:/tools/run"), "run");
        assert_eq!(app_name(".exe"), "");
        assert_eq!(app_name(""), "");
        // Not cut inside a character.
        assert_eq!(app_name("x€€"), "x€€");
    }

    #[test]
    fn screens_are_numbered_left_to_right_then_top_to_bottom() {
        // The primary, one to its left (negative x) and one above it: the left one first, then
        // the upper of the two at x 0.
        assert_eq!(screen_numbers(&[(0, 0), (-1920, 0), (0, -1080)]), [3, 1, 2]);
        assert_eq!(screen_numbers(&[(0, 0)]), [1]);
        assert!(screen_numbers(&[]).is_empty());
    }

    #[test]
    fn a_picked_window_is_found_by_its_title_and_then_its_size() {
        let windows = vec![
            (1, "Budget.xlsx - Excel".to_owned(), (1200, 800)),
            (2, "New Tab - Edge".to_owned(), (1000, 700)),
            (3, "New Tab - Edge".to_owned(), (1600, 900)),
        ];
        assert_eq!(
            match_window(&windows, "Budget.xlsx - Excel", (1, 1)),
            Some(1)
        );
        // Two windows with that title: the one of the item's size, give or take 2 pixels.
        assert_eq!(
            match_window(&windows, "New Tab - Edge", (1601, 898)),
            Some(3)
        );
        assert_eq!(match_window(&windows, "New Tab - Edge", (800, 600)), None);
        // A screen's name, or nothing to go by.
        assert_eq!(
            match_window(&windows, "Generic PnP Monitor", (1920, 1080)),
            None
        );
        assert_eq!(match_window(&windows, " ", (1200, 800)), None);
        // Two alike in both: neither.
        let twins = vec![(4, "x".to_owned(), (10, 10)), (5, "x".to_owned(), (10, 10))];
        assert_eq!(match_window(&twins, "x", (10, 10)), None);
    }

    /// A `w` x `h` BGRA picture of one colour, with `lit` white pixels at the start.
    fn picture(w: u32, h: u32, bgr: [u8; 3], lit: usize) -> Vec<u8> {
        let mut out = [bgr[0], bgr[1], bgr[2], 255].repeat((w * h) as usize);
        for px in out.as_chunks_mut::<4>().0.iter_mut().take(lit) {
            *px = [255; 4];
        }
        out
    }

    #[test]
    fn a_black_or_nearly_black_picture_looks_black() {
        assert!(looks_black(
            &picture(1920, 1080, [0, 0, 0], 0),
            (1920, 1080)
        ));
        assert!(looks_black(&picture(64, 64, [2, 4, 1], 0), (64, 64)));
        // A pointer on black: one lit sample in a 64x64 grid is still black.
        assert!(looks_black(&picture(64, 64, [0, 0, 0], 1), (64, 64)));
    }

    #[test]
    fn a_dark_picture_with_content_does_not() {
        // A dark theme's grey is not black, nor an empty terminal (Windows' console black).
        assert!(!looks_black(&picture(64, 64, [32, 32, 32], 0), (64, 64)));
        assert!(!looks_black(&picture(64, 64, [12, 12, 12], 0), (64, 64)));
        // A few dozen lit pixels in a 64x64 picture are content.
        assert!(!looks_black(&picture(64, 64, [0, 0, 0], 40), (64, 64)));
        // A bright red one.
        assert!(!looks_black(&picture(8, 8, [0, 0, 255], 0), (8, 8)));
        // Nothing to look at, or less than the size says.
        assert!(!looks_black(&[], (0, 0)));
        assert!(!looks_black(&[0; 12], (2, 2)));
    }

    #[test]
    fn text_on_black_is_seen_between_the_samples() {
        // One lit row in every eight, as lines of text: the samples land on enough of them.
        let (w, h) = (1920u32, 1080u32);
        let mut p = picture(w, h, [0, 0, 0], 0);
        for (y, row) in p.chunks_exact_mut(w as usize * 4).enumerate() {
            if y % 8 == 0 {
                row.fill(200);
            }
        }
        assert!(!looks_black(&p, (w, h)));
    }

    #[test]
    fn black_is_told_once_after_three_seconds_and_taken_back_when_it_shows_again() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut w = BlackWatch::default();
        assert_eq!(w.observe(true, at(0)), None);
        assert_eq!(w.observe(true, at(2_900)), None);
        assert_eq!(w.observe(true, at(3_000)), Some(BlackNews::Hidden));
        assert_eq!(w.observe(true, at(9_000)), None, "only once");
        assert_eq!(w.observe(false, at(9_100)), Some(BlackNews::Shown));
        assert_eq!(w.observe(false, at(9_200)), None);
        // A short black moment (a video cut) says nothing.
        assert_eq!(w.observe(true, at(10_000)), None);
        assert_eq!(w.observe(false, at(11_000)), None);
        // The count starts again after a picture that shows something.
        assert_eq!(w.observe(true, at(12_000)), None);
        assert_eq!(w.observe(true, at(14_000)), None);
        assert_eq!(w.observe(true, at(15_000)), Some(BlackNews::Hidden));
    }

    /// Feeds `governor` `seconds` of frames at its rate, each taking `work`, from `*t`.
    fn run(g: &mut FpsGovernor, t: &mut Instant, work: Duration, seconds: u64) -> Vec<u32> {
        let mut changes = Vec::new();
        let end = *t + Duration::from_secs(seconds);
        while *t < end {
            if let Some(fps) = g.record(work, *t) {
                changes.push(fps);
            }
            *t += Duration::from_secs(1) / g.fps();
        }
        changes
    }

    #[test]
    fn a_fast_capture_keeps_its_rate() {
        let (mut g, mut t) = (FpsGovernor::new(15), Instant::now());
        assert!(run(&mut g, &mut t, Duration::from_millis(10), 30).is_empty());
        assert_eq!(g.fps(), 15);
    }

    #[test]
    fn a_slow_capture_steps_down_to_the_floor_and_no_further() {
        let (mut g, mut t) = (FpsGovernor::new(30), Instant::now());
        // 60 ms a frame: too slow for 30 (33 ms), 20 (50 ms); 13 (77 ms) holds... then 300 ms.
        assert_eq!(run(&mut g, &mut t, Duration::from_millis(60), 10), [20, 13]);
        assert_eq!(
            run(&mut g, &mut t, Duration::from_millis(300), 20),
            [8, MIN_FPS]
        );
        assert!(run(&mut g, &mut t, Duration::from_millis(300), 20).is_empty());
        assert_eq!(g.fps(), MIN_FPS);
    }

    #[test]
    fn once_there_is_room_the_rate_climbs_back_to_what_was_asked() {
        let (mut g, mut t) = (FpsGovernor::new(15), Instant::now());
        assert_eq!(run(&mut g, &mut t, Duration::from_millis(70), 3), [10]);
        // Fast again: up after three calm measures (6 s), never past 15.
        let ups = run(&mut g, &mut t, Duration::from_millis(5), 30);
        assert_eq!(ups, [15]);
        assert_eq!(g.fps(), 15);
        // A capture asked for less than the floor stays there.
        let (mut g, mut t) = (FpsGovernor::new(2), Instant::now());
        assert!(run(&mut g, &mut t, Duration::from_millis(900), 20).is_empty());
    }

    #[test]
    fn a_failing_capture_is_reopened_ever_more_rarely() {
        let reopened: Vec<u64> = (1..=100).filter(|&n| reopen_now(n)).collect();
        assert_eq!(reopened, [3, 6, 12, 24, 48, 96]);
    }
}
