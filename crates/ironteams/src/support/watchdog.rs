//! Freeze watchdog. The UI thread (a Slint timer) and the async runtime (a task) each note a beat
//! every second; a thread of its own looks at both every second and writes to the log when one of
//! them has not beaten for more than [`STALL`] ("frozen"), every [`REPEAT`] while it stays so, and
//! once more when it beats again. A line every [`ALIVE`] says the watchdog itself still runs, so a
//! log that stops without a warning means the whole process (or the log) stopped, not one side.
//!
//! A side quiet for [`REPORT_AFTER`] is also a freeze worth a crash report
//! (docs/designs/crash-reports.md): the hook set with [`set_freeze_hook`] hears when that
//! begins and when the side runs again. The 5-second log warning stays as it is; it also fires
//! on short stalls of a loaded machine, which a report should not.
//!
//! Started by the UI thread (`ui::install_local`) and by the engine (`Engine::start_local`); not in
//! tests or demo mode.
//!
//! What froze the UI thread is the next question, so the work handed to it marks where it comes
//! from ([`doing`]: the source line, two atomic stores): the warnings of the UI side name the
//! work running and the last one that finished.

use std::panic::Location;
use std::sync::Once;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How often each side beats and the watchdog looks.
const BEAT: Duration = Duration::from_secs(1);
/// A side that has not beaten for longer than this is reported as frozen.
const STALL: Duration = Duration::from_secs(5);
/// How often a side that stays frozen is reported again.
const REPEAT: Duration = Duration::from_secs(30);
/// How often the watchdog says it is alive.
const ALIVE: Duration = Duration::from_secs(60);
/// A side that has not run for this long is a freeze for the crash reports.
const REPORT_AFTER: Duration = Duration::from_secs(20);

/// Which side froze.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    /// The UI event loop thread.
    Ui,
    /// The async runtime.
    Runtime,
}

/// What the freeze hook hears about one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Freeze {
    /// The side has not run for [`REPORT_AFTER`].
    Began,
    /// It runs again after `gap` without a beat. `slept`: the machine slept, or this thread was
    /// starved, during the freeze, so the gap says little.
    Ended { gap: Duration, slept: bool },
}

/// Called on the watchdog's thread: it may write a file, not wait long.
pub(crate) type FreezeHook = fn(Side, Freeze);

static FREEZE_HOOK: std::sync::OnceLock<FreezeHook> = std::sync::OnceLock::new();

/// Registers the freeze hook, once per process (the crash reports register theirs).
pub(crate) fn set_freeze_hook(hook: FreezeHook) {
    let _ = FREEZE_HOOK.set(hook);
}

/// The last beat of one side, in ms since [`EPOCH`] plus one (0: not started).
struct Beat {
    name: &'static str,
    last: AtomicU64,
}

static UI: Beat = Beat {
    name: "UI event loop",
    last: AtomicU64::new(0),
};
static RUNTIME: Beat = Beat {
    name: "async runtime",
    last: AtomicU64::new(0),
};
static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static MONITOR: Once = Once::new();

/// The UI thread's marks ([`doing`]).
static UI_MARKS: Marks = Marks::new();

/// Where the work running on a thread was handed to it, and where the last one that finished
/// was: source lines, so nothing is allocated while marking.
struct Marks {
    doing: AtomicPtr<Location<'static>>,
    done: AtomicPtr<Location<'static>>,
}

impl Marks {
    const fn new() -> Marks {
        Marks {
            doing: AtomicPtr::new(std::ptr::null_mut()),
            done: AtomicPtr::new(std::ptr::null_mut()),
        }
    }

    fn enter(&'static self, at: &'static Location<'static>) -> Doing {
        Doing {
            marks: self,
            at,
            before: self
                .doing
                .swap(std::ptr::from_ref(at).cast_mut(), Ordering::Relaxed),
        }
    }

    /// The work running now as the log shows it: `file:line`, or `-` for none marked.
    fn doing(&self) -> String {
        site(&self.doing)
    }

    /// The last marked work that finished, the same way.
    fn done(&self) -> String {
        site(&self.done)
    }
}

fn site(mark: &AtomicPtr<Location<'static>>) -> String {
    // SAFETY: only pointers made from `&'static Location` (or null) are ever stored.
    match unsafe { mark.load(Ordering::Relaxed).as_ref() } {
        Some(at) => format!("{}:{}", at.file(), at.line()),
        None => "-".into(),
    }
}

/// Marks the UI thread's work while the returned guard lives: `at` is where the work comes from.
/// Cheap enough for every closure the engine hands over (two atomic stores, no allocation).
pub(crate) fn doing(at: &'static Location<'static>) -> Doing {
    UI_MARKS.enter(at)
}

/// [`doing`] for the caller's own line.
#[track_caller]
pub(crate) fn doing_here() -> Doing {
    doing(Location::caller())
}

/// The mark of one piece of work; when it ends, it is the last one done and the work around it
/// (if any) is marked again.
pub(crate) struct Doing {
    marks: &'static Marks,
    at: &'static Location<'static>,
    before: *mut Location<'static>,
}

impl Drop for Doing {
    fn drop(&mut self) {
        let m = self.marks;
        m.done
            .store(std::ptr::from_ref(self.at).cast_mut(), Ordering::Relaxed);
        m.doing.store(self.before, Ordering::Relaxed);
    }
}

fn now_ms() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

impl Beat {
    fn beat(&self) {
        self.last.store(now_ms(), Ordering::Relaxed);
    }
}

/// What the watchdog writes about one side at a look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    /// Frozen for this long (the first report, or a repeat).
    Frozen(Duration),
    /// Beats again after this long without a beat.
    Back(Duration),
}

/// One side as the watchdog follows it between looks.
#[derive(Debug, Default)]
struct Watch {
    /// While it is frozen: its last beat before the freeze and when it was last reported (ms).
    frozen: Option<(u64, u64)>,
    /// The look right after the last sleep (ms): quiet time counts from here at the earliest, so
    /// a stall of the whole machine (or process) is not reported as a freeze of this side: the
    /// watchdog's own thread did not run either, and the side's beat comes a look later.
    floor: u64,
}

impl Watch {
    /// The watchdog's look at `now` found that it slept.
    fn slept(&mut self, now: u64) {
        self.floor = now;
    }

    /// A look at `now` (ms) at a side whose last beat was at `last` (0: not started yet).
    fn look(&mut self, last: u64, now: u64) -> Option<Report> {
        if last == 0 {
            return None;
        }
        let quiet = Duration::from_millis(now.saturating_sub(last.max(self.floor)));
        if quiet <= STALL {
            return self
                .frozen
                .take()
                .map(|(from, _)| Report::Back(Duration::from_millis(last.saturating_sub(from))));
        }
        match self.frozen {
            Some((_, at)) if now.saturating_sub(at) < REPEAT.as_millis() as u64 => None,
            _ => {
                self.frozen = Some((last, now));
                Some(Report::Frozen(quiet))
            }
        }
    }
}

/// One side as the freeze reports follow it, beside its [`Watch`].
#[derive(Debug, Default)]
struct LongFreeze {
    /// While a freeze is reported: the side's last beat before it, and when its quiet time
    /// started counting (the later of that beat and [`Self::floor`]) (ms).
    from: Option<(u64, u64)>,
    /// A sleep of the machine (or of this thread) was seen while a freeze was reported.
    slept: bool,
    /// The look right after the last sleep (ms): quiet time counts from here at the earliest,
    /// so a suspend is not taken for a freeze.
    floor: u64,
}

impl LongFreeze {
    /// A look at `now` (ms) at a side whose last beat was at `last` (0: not started yet).
    fn look(&mut self, last: u64, now: u64) -> Option<Freeze> {
        if last == 0 {
            return None;
        }
        match self.from {
            Some((from, start)) if last > from => {
                self.from = None;
                Some(Freeze::Ended {
                    gap: Duration::from_millis(last.saturating_sub(start)),
                    slept: std::mem::take(&mut self.slept),
                })
            }
            Some(_) => None,
            None => {
                let start = last.max(self.floor);
                (now.saturating_sub(start) >= REPORT_AFTER.as_millis() as u64).then(|| {
                    self.from = Some((last, start));
                    Freeze::Began
                })
            }
        }
    }

    /// The watchdog's look at `now` found that it slept.
    fn slept(&mut self, now: u64) {
        self.floor = now;
        if self.from.is_some() {
            self.slept = true;
        }
    }
}

/// Beats from the UI thread. Call on the UI thread, with the event loop about to run.
pub(crate) fn start_ui() {
    if crate::external::suppressed() {
        return;
    }
    thread_local! {
        static TIMER: slint::Timer = slint::Timer::default();
    }
    UI.beat();
    TIMER.with(|t| t.start(slint::TimerMode::Repeated, BEAT, || UI.beat()));
    start_monitor();
}

/// Beats from the async runtime. Call inside the runtime.
pub(crate) fn start_runtime() {
    if crate::external::suppressed() {
        return;
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    RUNTIME.beat();
    rt.spawn(async {
        let mut every = tokio::time::interval(BEAT);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            RUNTIME.beat();
        }
    });
    start_monitor();
}

fn start_monitor() {
    MONITOR.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("ironteams-watchdog".into())
            .spawn(monitor);
        if let Err(err) = spawned {
            tracing::warn!(%err, "watchdog not started");
        }
    });
}

fn monitor() {
    let (mut ui, mut runtime) = (Watch::default(), Watch::default());
    let (mut ui_long, mut runtime_long) = (LongFreeze::default(), LongFreeze::default());
    let mut looked = now_ms();
    let mut alive = looked;
    loop {
        std::thread::sleep(BEAT);
        let now = now_ms();
        // The machine slept (suspend) or this thread was starved: both sides missed their beats
        // for the same reason, so this look says nothing; the next one does.
        let gap = Duration::from_millis(now.saturating_sub(looked));
        let slept = gap > STALL;
        looked = now;
        if slept {
            ui.slept(now);
            runtime.slept(now);
            ui_long.slept(now);
            runtime_long.slept(now);
            tracing::info!(
                "watchdog: this thread did not run for {} s (the machine was suspended or out of memory)",
                gap.as_secs()
            );
            continue;
        }
        for (side, long) in [(Side::Ui, &mut ui_long), (Side::Runtime, &mut runtime_long)] {
            let beat = if side == Side::Ui { &UI } else { &RUNTIME };
            let Some(freeze) = long.look(beat.last.load(Ordering::Relaxed), now) else {
                continue;
            };
            // The local log says what the UI thread was running; the report stays as it is.
            if side == Side::Ui && freeze == Freeze::Began {
                tracing::warn!(
                    doing = %UI_MARKS.doing(),
                    last_done = %UI_MARKS.done(),
                    "watchdog: the UI event loop is frozen for a report"
                );
            }
            if let Some(hook) = FREEZE_HOOK.get() {
                hook(side, freeze);
            }
        }
        for (beat, watch) in [(&UI, &mut ui), (&RUNTIME, &mut runtime)] {
            match watch.look(beat.last.load(Ordering::Relaxed), now) {
                Some(Report::Frozen(quiet)) if std::ptr::eq(beat, &UI) => tracing::warn!(
                    side = beat.name,
                    silent_s = quiet.as_secs(),
                    doing = %UI_MARKS.doing(),
                    last_done = %UI_MARKS.done(),
                    "watchdog: the {} has not run for {} s (frozen?)",
                    beat.name,
                    quiet.as_secs()
                ),
                Some(Report::Frozen(quiet)) => tracing::warn!(
                    side = beat.name,
                    silent_s = quiet.as_secs(),
                    "watchdog: the {} has not run for {} s (frozen?)",
                    beat.name,
                    quiet.as_secs()
                ),
                Some(Report::Back(gap)) => tracing::info!(
                    side = beat.name,
                    gap_s = gap.as_secs(),
                    "watchdog: the {} runs again after {} s",
                    beat.name,
                    gap.as_secs()
                ),
                None => {}
            }
        }
        if now.saturating_sub(alive) >= ALIVE.as_millis() as u64 {
            alive = now;
            let age = |b: &Beat| match b.last.load(Ordering::Relaxed) {
                0 => -1,
                last => now.saturating_sub(last) as i64,
            };
            tracing::info!(
                ui_ms = age(&UI),
                runtime_ms = age(&RUNTIME),
                "watchdog: alive (ms since the last beat; -1: not started)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1000;

    #[test]
    fn a_mark_names_the_work_running_and_the_last_one_done() {
        static M: Marks = Marks::new();
        let at = |line: u32| format!("{}:{line}", file!());
        assert_eq!((M.doing(), M.done()), ("-".into(), "-".into()));
        let outer_line = line!() + 1;
        let outer = M.enter(Location::caller());
        assert_eq!(M.doing(), at(outer_line));
        let inner_line = line!() + 1;
        let inner = M.enter(Location::caller());
        assert_eq!(M.doing(), at(inner_line));
        drop(inner);
        assert_eq!(M.done(), at(inner_line));
        assert_eq!(M.doing(), at(outer_line), "the outer work is marked again");
        drop(outer);
        assert_eq!(M.doing(), "-");
        assert_eq!(M.done(), at(outer_line));
    }

    #[test]
    fn a_side_not_started_is_never_reported() {
        let mut w = Watch::default();
        assert_eq!(w.look(0, 600 * S), None);
    }

    #[test]
    fn a_side_that_beats_is_quiet() {
        let mut w = Watch::default();
        for t in 1..100 {
            assert_eq!(w.look(t * S, t * S + 900), None);
        }
    }

    #[test]
    fn a_stall_of_the_whole_machine_is_not_a_freeze_of_a_side() {
        let mut w = Watch::default();
        let last = 10 * S;
        // The watchdog thread woke after 80 s, found it had slept, and the side beats a look later.
        let woke = last + 80 * S;
        w.slept(woke);
        assert_eq!(
            w.look(last, woke + S),
            None,
            "the quiet time counts from the wake-up, not from the last beat"
        );
        assert_eq!(w.look(woke + S, woke + 2 * S), None);
    }

    #[test]
    fn a_side_that_stays_frozen_after_a_stall_is_still_reported() {
        let mut w = Watch::default();
        let last = 10 * S;
        let woke = last + 80 * S;
        w.slept(woke);
        assert_eq!(
            w.look(last, woke + 6 * S),
            Some(Report::Frozen(Duration::from_secs(6)))
        );
    }

    #[test]
    fn a_frozen_side_is_reported_past_five_seconds_then_every_thirty_and_once_back() {
        let mut w = Watch::default();
        let last = 10 * S;
        assert_eq!(
            w.look(last, last + 5 * S),
            None,
            "five seconds is not yet frozen"
        );
        assert_eq!(
            w.look(last, last + 6 * S),
            Some(Report::Frozen(Duration::from_secs(6)))
        );
        assert_eq!(w.look(last, last + 7 * S), None, "reported once");
        assert_eq!(w.look(last, last + 35 * S), None);
        assert_eq!(
            w.look(last, last + 36 * S),
            Some(Report::Frozen(Duration::from_secs(36))),
            "and again thirty seconds later"
        );
        let beat = last + 40 * S;
        assert_eq!(
            w.look(beat, beat + 500),
            Some(Report::Back(Duration::from_secs(40))),
            "back, after forty seconds without a beat"
        );
        assert_eq!(w.look(beat + S, beat + S + 500), None, "back is said once");
    }

    #[test]
    fn a_freeze_report_begins_at_twenty_seconds_not_nineteen() {
        let mut f = LongFreeze::default();
        let last = 10 * S;
        assert_eq!(f.look(last, last + 5 * S), None);
        assert_eq!(
            f.look(last, last + 19 * S),
            None,
            "nineteen is not yet a freeze"
        );
        assert_eq!(f.look(last, last + 20 * S), Some(Freeze::Began));
        assert_eq!(f.look(last, last + 21 * S), None, "it begins once");
        assert_eq!(f.look(last, last + 300 * S), None);
    }

    #[test]
    fn a_freeze_report_ends_with_the_gap_when_the_side_runs_again() {
        let mut f = LongFreeze::default();
        let last = 10 * S;
        assert_eq!(f.look(last, last + 20 * S), Some(Freeze::Began));
        let beat = last + 120 * S;
        assert_eq!(
            f.look(beat, beat + 500),
            Some(Freeze::Ended {
                gap: Duration::from_secs(120),
                slept: false
            })
        );
        assert_eq!(f.look(beat + S, beat + S + 500), None, "it ends once");
    }

    #[test]
    fn a_short_stall_and_a_side_not_started_are_no_freeze() {
        let mut f = LongFreeze::default();
        assert_eq!(f.look(0, 600 * S), None);
        let last = 10 * S;
        assert_eq!(f.look(last, last + 8 * S), None);
        assert_eq!(
            f.look(last + 9 * S, last + 9 * S + 500),
            None,
            "no end without a begin"
        );
    }

    #[test]
    fn a_sleep_during_a_freeze_marks_it_and_a_suspend_is_no_freeze() {
        let mut f = LongFreeze::default();
        let last = 10 * S;
        assert_eq!(f.look(last, last + 20 * S), Some(Freeze::Began));
        f.slept(last + 600 * S);
        let beat = last + 601 * S;
        assert_eq!(
            f.look(beat, beat + 500),
            Some(Freeze::Ended {
                gap: Duration::from_secs(601),
                slept: true
            })
        );
        // A suspend of an hour: both sides missed their beats; after it the quiet time counts
        // from the wake-up, so the first look after it is no freeze.
        let mut f = LongFreeze::default();
        let last = 10 * S;
        let woke = last + 3600 * S;
        f.slept(woke);
        assert_eq!(f.look(last, woke + S), None);
        assert_eq!(f.look(last, woke + 19 * S), None);
        assert_eq!(
            f.look(last, woke + 20 * S),
            Some(Freeze::Began),
            "still quiet twenty seconds after waking"
        );
        let beat = woke + 30 * S;
        assert_eq!(
            f.look(beat, beat + 500),
            Some(Freeze::Ended {
                gap: Duration::from_secs(30),
                slept: false
            }),
            "the hour asleep is not part of the freeze"
        );
    }
}
