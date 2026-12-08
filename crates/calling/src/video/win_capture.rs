//! Windows: the chosen screen or window, read in-process on a thread of its own
//! (`ironteams-screen-capture`) and sent as I420 frames of one fixed size.
//!
//! The thread tries the ways to read the target in order (`share_rules::methods`: GDI then
//! Windows Graphics Capture for a screen, the other way round for a window) until one reads a
//! first picture, and logs why each one before it failed. Then, every frame: it reads, scales the
//! picture into the frame size with black borders keeping its shape (`bgra::Scaler`, which also
//! follows a window resized during the share), and sends it. Along the way it
//! - sends the last frame again while nothing new comes (Windows Graphics Capture sends only
//!   changes; a minimized window sends none), so the other side keeps a picture;
//! - skips frames that cannot be read (a UAC prompt, the lock screen, a display mode change) and
//!   opens the capture again at the 3rd failure in a row, then ever more rarely;
//! - ends with [`CaptureNotice::WindowClosed`] when the shared window is closed;
//! - tells [`CaptureNotice::Hidden`] once when the picture has been black for 3 seconds (protected
//!   video), and [`CaptureNotice::Shown`] when it shows something again;
//! - lowers the frame rate (to 5 at the least) while reading and converting take most of a
//!   frame's time, and raises it again when there is room (`share_rules::FpsGovernor`).
//!
//! The thread is per-monitor DPI aware, so scaled displays are read at their real resolution,
//! and it joins the Windows Runtime's multithreaded apartment for Windows Graphics Capture; for
//! Windows' own share picker it joins a single-threaded one and shows the dialog itself, so the
//! picked item is this thread's. It reads its message queue every frame: Windows tells a picked
//! item's `Closed` event through it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};
use windows::Graphics::Capture::GraphicsCaptureItem;
use windows::Win32::System::WinRT::{
    RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

use super::I420Frame;
use super::bgra::Scaler;
use super::screencast::CaptureNotice;
use super::share_rules::{self, BlackNews, BlackWatch, FpsGovernor, Method, Target, attempts_text};

/// Frames buffered between the capture and its consumer; older ones are dropped, not queued.
const FRAME_QUEUE: usize = 2;
/// How long a way of reading waits for its first picture.
const FIRST_PICTURE: Duration = Duration::from_secs(2);
/// How long a minimized window is given to come back before it is read.
const RESTORE_WAIT: Duration = Duration::from_millis(300);

/// What a read gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Grab {
    /// A new picture is in [`Grabber::pixels`].
    New,
    /// Nothing new: the picture did not change, or the window is minimized.
    Same,
    /// The shared window was closed.
    Closed,
}

/// One way of reading a screen or a window. It lives on the capture thread.
pub(crate) trait Grabber {
    /// Reads the target as it is now.
    fn grab(&mut self) -> Result<Grab, String>;
    /// The last new picture: BGRA, rows top to bottom with no padding, [`Grabber::size`] large.
    fn pixels(&self) -> &[u8];
    fn size(&self) -> (u32, u32);
    /// Where the picture's top-left corner is on the virtual desktop.
    fn origin(&self) -> (i32, i32);
    /// Opens the capture again after reads kept failing (a display change, a lost graphics
    /// device).
    fn reopen(&mut self) -> Result<(), String>;
    /// News for the user since the last call (the shared screen went away).
    fn take_notice(&mut self) -> Option<CaptureNotice> {
        None
    }
    /// What the user is told when [`Grab::Closed`] ends the capture.
    fn closed_notice(&self) -> CaptureNotice {
        CaptureNotice::WindowClosed
    }
}

/// Opens `target` with `method` and waits for its first picture.
fn open(method: Method, target: Target) -> Result<Box<dyn Grabber>, String> {
    let g: Box<dyn Grabber> = match (method, target) {
        (Method::Gdi, Target::Screen(id)) => Box::new(super::gdi::ScreenGrabber::open(id)?),
        (Method::Gdi, Target::Window(id)) => Box::new(super::gdi::WindowGrabber::open(id)?),
        (Method::Wgc, target) => Box::new(super::wgc::Wgc::open(target)?),
        (Method::GstD3d11, _) => return Err("not read in-process".into()),
    };
    first_picture(g)
}

/// Waits for `g`'s first picture.
fn first_picture(mut g: Box<dyn Grabber>) -> Result<Box<dyn Grabber>, String> {
    let deadline = Instant::now() + FIRST_PICTURE;
    loop {
        match g.grab()? {
            Grab::New => return Ok(g),
            Grab::Closed => return Err("the window was closed".into()),
            Grab::Same if Instant::now() >= deadline => {
                return Err(format!("no picture within {} s", FIRST_PICTURE.as_secs()));
            }
            Grab::Same => {
                pump_messages();
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    }
}

/// Handles the messages waiting for this thread. Windows tells a capture item's `Closed` event
/// through the message queue of the thread the item was made on (the share picker's dialog
/// too): a thread that never reads its queue never hears that a picked window closed.
pub(crate) fn pump_messages() {
    let mut msg = MSG::default();
    // SAFETY: this thread's own message queue.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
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

/// What the thread opened.
#[derive(Debug, Clone, Copy)]
struct Opened {
    method: Method,
    source: (u32, u32),
    size: (u32, u32),
    origin: (i32, i32),
}

/// A capture that read its first picture.
pub(crate) struct Started {
    pub frames: mpsc::Receiver<I420Frame>,
    pub notices: mpsc::UnboundedReceiver<CaptureNotice>,
    /// The way that read it.
    pub method: Method,
    /// The screen's or window's size when it started.
    pub source: (u32, u32),
    /// Its top-left corner on the virtual desktop.
    pub origin: (i32, i32),
    /// Every frame's size: the source fitted within the largest size asked.
    pub size: (u32, u32),
    pub capture: Capture,
}

/// What the capture thread reads.
enum What {
    /// A screen or window of the app's own list (or the main screen), with the ways to try.
    Target(Target, Vec<Method>),
    /// An item like the ones Windows' own share picker hands back, made elsewhere (the tests):
    /// Windows Graphics Capture only.
    #[cfg_attr(not(test), allow(dead_code))]
    Picked(GraphicsCaptureItem),
    /// Windows' own share picker, shown from this thread so the item it hands back is this
    /// thread's and its `Closed` event comes here; then the item, as `Picked`.
    Pick,
}

/// Why a capture did not start.
#[derive(Debug)]
pub(crate) enum Failure {
    /// Windows' own share picker did not open: what went wrong.
    NoPicker(String),
    /// Every way of reading it failed: what each one said.
    Tried(Vec<(Method, String)>),
}

/// What the capture thread says once it read a first picture, or could not.
enum Ready {
    Opened(Opened),
    /// The user cancelled Windows' share picker.
    Cancelled,
    Failed(Failure),
}

/// Starts capturing `target` at `fps`, scaled to fit `max_size`, with the first of `methods`
/// that reads a picture. Returns once one did, or with what each one said.
pub(crate) async fn start(
    target: Target,
    methods: Vec<Method>,
    max_size: (u32, u32),
    fps: u32,
) -> Result<Started, Vec<(Method, String)>> {
    match spawn(What::Target(target, methods), max_size, fps).await {
        Ok(Some(started)) => Ok(started),
        Ok(None) => Err(Vec::new()),
        Err(Failure::Tried(tried)) => Err(tried),
        Err(Failure::NoPicker(e)) => Err(vec![(Method::Wgc, e)]),
    }
}

/// Shows Windows' own share picker on the capture thread and captures what the user picked, as
/// [`start`] does. `Ok(None)` when they cancelled. Only Windows Graphics Capture can read a
/// picked item: there is no window or monitor handle for the other ways.
pub(crate) async fn start_picked(
    max_size: (u32, u32),
    fps: u32,
) -> Result<Option<Started>, Failure> {
    spawn(What::Pick, max_size, fps).await
}

/// Captures `item` (made by the caller, as the picker would), as [`start_picked`] does.
#[cfg(test)]
pub(crate) async fn start_item(
    item: GraphicsCaptureItem,
    max_size: (u32, u32),
    fps: u32,
) -> Result<Option<Started>, Failure> {
    spawn(What::Picked(item), max_size, fps).await
}

async fn spawn(what: What, max_size: (u32, u32), fps: u32) -> Result<Option<Started>, Failure> {
    let (tx, frames) = mpsc::channel(FRAME_QUEUE);
    let (notice_tx, notices) = mpsc::unbounded_channel();
    let (ready_tx, ready) = oneshot::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let first = match &what {
        What::Target(_, methods) => methods.first().copied().unwrap_or(Method::Gdi),
        What::Picked(_) | What::Pick => Method::Wgc,
    };
    let thread = std::thread::Builder::new()
        .name("ironteams-screen-capture".into())
        .spawn({
            let stop = stop.clone();
            move || {
                let link = Link {
                    frames: tx,
                    notices: notice_tx,
                    stop,
                };
                run(what, max_size, fps, ready_tx, &link);
            }
        })
        .map_err(|e| Failure::Tried(vec![(first, format!("capture thread not started: {e}"))]))?;
    let capture = Capture {
        stop,
        thread: Some(thread),
    };
    match ready.await {
        Ok(Ready::Opened(o)) => Ok(Some(Started {
            frames,
            notices,
            method: o.method,
            source: o.source,
            origin: o.origin,
            size: o.size,
            capture,
        })),
        Ok(Ready::Cancelled) => Ok(None),
        Ok(Ready::Failed(f)) => Err(f),
        Err(_) => Err(Failure::Tried(vec![(
            first,
            "the capture thread ended".into(),
        )])),
    }
}

/// What the thread sends on and listens to.
struct Link {
    frames: mpsc::Sender<I420Frame>,
    notices: mpsc::UnboundedSender<CaptureNotice>,
    stop: Arc<AtomicBool>,
}

impl Link {
    fn running(&self) -> bool {
        !self.stop.load(Ordering::Relaxed) && !self.frames.is_closed()
    }

    fn tell(&self, notice: CaptureNotice) {
        // Nobody listening (a test, a share being stopped) is fine.
        let _ = self.notices.send(notice);
    }
}

/// This thread's place in the Windows Runtime, left when the thread ends.
struct WinRt(bool);

impl WinRt {
    /// Joins the multithreaded apartment, or a single-threaded one of its own (`sta`: the share
    /// picker's dialog wants one, and this thread handles its messages).
    fn join(sta: bool) -> WinRt {
        let kind = if sta {
            RO_INIT_SINGLETHREADED
        } else {
            RO_INIT_MULTITHREADED
        };
        // SAFETY: joins this thread's apartment; a thread already in one keeps it.
        WinRt(unsafe { RoInitialize(kind) }.is_ok())
    }
}

impl Drop for WinRt {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful RoInitialize of this thread.
            unsafe { RoUninitialize() };
        }
    }
}

/// The capture thread: opens `what` with the first way that works, says on `ready` what it
/// opened or what every way said, then sends frames until stopped.
fn run(what: What, max_size: (u32, u32), fps: u32, ready: oneshot::Sender<Ready>, link: &Link) {
    // SAFETY: changes this thread's DPI awareness only. Before Windows 10 1607 it fails and the
    // screen is read at the size Windows scales it to for this process.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let _winrt = WinRt::join(matches!(what, What::Pick));
    let mut tried = Vec::new();
    let item = match what {
        What::Target(target, methods) => {
            let opened = open_target(target, &methods, &mut tried);
            return opened_then_send(opened, tried, max_size, fps, ready, link);
        }
        What::Picked(item) => item,
        What::Pick => match super::win_picker::pick_on_this_thread() {
            Ok(Some(item)) => item,
            Ok(None) => {
                tracing::info!("the system share picker was cancelled");
                let _ = ready.send(Ready::Cancelled);
                return;
            }
            Err(e) => {
                let _ = ready.send(Ready::Failed(Failure::NoPicker(e)));
                return;
            }
        },
    };
    let opened = match super::wgc::Wgc::open_picked(item).and_then(|g| first_picture(Box::new(g))) {
        Ok(g) => Some((Method::Wgc, g)),
        Err(e) => {
            tracing::warn!(method = "WGC", %e, "the picked item could not be read");
            tried.push((Method::Wgc, e));
            None
        }
    };
    opened_then_send(opened, tried, max_size, fps, ready, link);
}

/// Says on `ready` what was opened (or what every way said), then sends frames until stopped.
fn opened_then_send(
    opened: Option<(Method, Box<dyn Grabber>)>,
    tried: Vec<(Method, String)>,
    max_size: (u32, u32),
    fps: u32,
    ready: oneshot::Sender<Ready>,
    link: &Link,
) {
    let Some((method, grabber)) = opened else {
        let _ = ready.send(Ready::Failed(Failure::Tried(tried)));
        return;
    };
    if !tried.is_empty() {
        tracing::info!(
            method = method.name(),
            failed = %attempts_text(&tried),
            "screen capture fell back"
        );
    }
    let source = grabber.size();
    let opened = Opened {
        method,
        source,
        size: super::fit_within(source, max_size),
        origin: grabber.origin(),
    };
    if ready.send(Ready::Opened(opened)).is_err() {
        return;
    }
    send_frames(grabber, opened, fps, link);
}

/// Opens `target` with the first of `methods` that reads a picture; what the others said goes
/// to `tried`. A minimized window is restored first.
fn open_target(
    target: Target,
    methods: &[Method],
    tried: &mut Vec<(Method, String)>,
) -> Option<(Method, Box<dyn Grabber>)> {
    if let Target::Window(id) = target
        && super::win_sources::restore(id)
    {
        tracing::info!("the shared window was minimized: restored");
        std::thread::sleep(RESTORE_WAIT);
    }
    for &method in methods {
        match open(method, target) {
            Ok(g) => return Some((method, g)),
            Err(e) => {
                tracing::warn!(method = method.name(), %e, "screen capture method failed");
                tried.push((method, e));
            }
        }
    }
    None
}

/// Reads and sends a frame every `1/fps` (lowered while the capture is slow) until stopped. The
/// first picture is already in `g`.
fn send_frames(mut g: Box<dyn Grabber>, opened: Opened, fps: u32, link: &Link) {
    let method = opened.method.name();
    let mut scaler = Scaler::default();
    let mut governor = FpsGovernor::new(fps);
    let mut black = BlackWatch::default();
    let mut interval = Duration::from_secs(1) / governor.fps();
    let mut next = Instant::now();
    let mut last: Option<I420Frame> = None;
    // Reads failed in a row: logged at the 1st, 2nd, 4th... time.
    let mut failed = 0u64;
    let mut fresh = true;
    while link.running() {
        // Windows' notes for this thread first: a picked item's `Closed` event among them.
        pump_messages();
        let started = Instant::now();
        let grab = if std::mem::take(&mut fresh) {
            Ok(Grab::New)
        } else {
            g.grab()
        };
        if let Some(notice) = g.take_notice() {
            link.tell(notice);
        }
        let frame = match grab {
            Ok(Grab::New) => {
                if failed > 0 {
                    tracing::info!(failed, method, "the shared picture is read again");
                    failed = 0;
                }
                let frame = scaler.convert(g.pixels(), g.size(), opened.size);
                let now = Instant::now();
                match black.observe(share_rules::looks_black(g.pixels(), g.size()), now) {
                    Some(BlackNews::Hidden) => {
                        tracing::info!(method, "the shared picture has been black for 3 s");
                        link.tell(CaptureNotice::Hidden);
                    }
                    Some(BlackNews::Shown) => {
                        tracing::info!(method, "the shared picture shows again");
                        link.tell(CaptureNotice::Shown);
                    }
                    None => {}
                }
                if let Some(fps) = governor.record(now - started, now) {
                    tracing::info!(
                        fps,
                        method,
                        took_ms = (now - started).as_millis() as u64,
                        "the share's frame rate changed to fit how long a frame takes to read"
                    );
                    interval = Duration::from_secs(1) / fps;
                }
                last = Some(frame.clone());
                Some(frame)
            }
            // Nothing new: the last frame again, so the picture stays and a keyframe can follow.
            Ok(Grab::Same) => last.clone(),
            Ok(Grab::Closed) => {
                tracing::info!(method, "what was shared went away: the share ends");
                link.tell(g.closed_notice());
                return;
            }
            Err(e) => {
                failed += 1;
                if failed.is_power_of_two() {
                    tracing::warn!(%e, failed, method, "the shared picture was not read");
                }
                if share_rules::reopen_now(failed) {
                    match g.reopen() {
                        Ok(()) => tracing::info!(failed, method, "screen capture opened again"),
                        Err(e) => {
                            tracing::warn!(%e, failed, method, "screen capture not opened again");
                        }
                    }
                }
                None
            }
        };
        // A full queue drops this frame: the consumer is behind, a newer one follows.
        if let Some(frame) = frame
            && let Err(TrySendError::Closed(_)) = link.frames.try_send(frame)
        {
            return;
        }
        next += interval;
        let now = Instant::now();
        match next.checked_duration_since(now) {
            Some(wait) => std::thread::sleep(wait),
            // Behind (a slow read): the next frame is due now, not a burst of missed ones.
            None => next = now,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::win_sources::test_window::TestWindow;
    use super::*;

    async fn frame(started: &mut Started) -> I420Frame {
        tokio::time::timeout(Duration::from_secs(5), started.frames.recv())
            .await
            .expect("a frame within 5 s")
            .expect("the capture is running")
    }

    // GitHub's windows-latest runners have an interactive desktop.
    #[tokio::test]
    async fn a_screen_capture_sends_frames_of_the_screen_fitted_into_the_size() {
        let mut started = start(Target::Screen(0), vec![Method::Gdi], (1280, 720), 15)
            .await
            .expect("the capture starts");
        assert_eq!(started.method, Method::Gdi);
        assert_eq!(
            started.size,
            super::super::fit_within(started.source, (1280, 720))
        );
        for _ in 0..2 {
            let f = frame(&mut started).await;
            assert_eq!(
                (f.width, f.height),
                (started.size.0 as usize, started.size.1 as usize)
            );
            assert_eq!(f.data.len(), I420Frame::len_for(f.width, f.height));
        }
        started.capture.stop().await;
        // The thread ended, and with it the sender.
        while started.frames.recv().await.is_some() {}
    }

    #[tokio::test]
    async fn a_window_is_shared_until_it_is_closed_and_then_the_share_says_so() {
        let mut window = TestWindow::open();
        // The window's ways in order; a runner without Windows Graphics Capture uses GDI.
        let methods = share_rules::methods(Target::Window(window.id)).to_vec();
        let mut started = start(Target::Window(window.id), methods, (1280, 720), 15)
            .await
            .expect("the capture starts");
        let f = frame(&mut started).await;
        assert_eq!(
            (f.width, f.height),
            (started.size.0 as usize, started.size.1 as usize)
        );
        window.close();
        let said = tokio::time::timeout(Duration::from_secs(5), started.notices.recv())
            .await
            .expect("a notice within 5 s");
        assert_eq!(said, Some(CaptureNotice::WindowClosed));
        // The frames end with it.
        while tokio::time::timeout(Duration::from_secs(5), started.frames.recv())
            .await
            .expect("the frames end")
            .is_some()
        {}
    }

    /// What the system picker hands back goes through the same loop; its end is a picked item's.
    #[tokio::test]
    async fn a_picked_item_is_shared_and_ends_with_what_the_user_is_told() {
        if !windows::Graphics::Capture::GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            eprintln!("Windows Graphics Capture is not supported on this runner: skipped");
            return;
        }
        let mut window = TestWindow::open();
        let (item, _) = super::super::wgc::item_for(Target::Window(window.id)).expect("an item");
        let mut started = start_item(item, (1280, 720), 15)
            .await
            .expect("the capture starts")
            .expect("nothing to cancel");
        assert_eq!(started.method, Method::Wgc);
        let f = frame(&mut started).await;
        assert_eq!(
            (f.width, f.height),
            (started.size.0 as usize, started.size.1 as usize)
        );
        window.close();
        let said = tokio::time::timeout(Duration::from_secs(5), started.notices.recv())
            .await
            .expect("a notice within 5 s");
        assert_eq!(said, Some(CaptureNotice::SourceClosed));
    }

    #[tokio::test]
    async fn a_closed_window_cannot_be_shared_and_every_way_says_why() {
        let mut window = TestWindow::open();
        let id = window.id;
        window.close();
        let tried = match start(
            Target::Window(id),
            vec![Method::Wgc, Method::Gdi],
            (1280, 720),
            15,
        )
        .await
        {
            Ok(_) => panic!("a closed window was shared"),
            Err(tried) => tried,
        };
        assert_eq!(
            tried.iter().map(|(m, _)| *m).collect::<Vec<_>>(),
            [Method::Wgc, Method::Gdi]
        );
    }
}
