//! A screen or window from the xdg-desktop-portal ScreenCast dialog, as raw I420 frames.
//!
//! The portal (D-Bus, through `ashpd`) shows the desktop's own picker (on KDE Plasma, KWin's) and
//! hands back a PipeWire node and a file descriptor for a PipeWire connection restricted to it.
//! Reading PipeWire in-process needs libpipewire's development files at build time, so IronTeams
//! starts `gst-launch-1.0` instead: `pipewiresrc` reads the node through the portal's descriptor
//! (the child's stdin), GStreamer converts and scales to I420 at a fixed size and rate, and the
//! frames come back on the child's stdout. Runtime needs GStreamer's PipeWire plugin
//! (`pipewire-gstreamer` on Fedora, `gstreamer1.0-pipewire` on Debian/Ubuntu).
//!
//! Windows has no portal: Windows' own share picker (`GraphicsCapturePicker`, the system dialog
//! with live pictures of every screen and window, `super::win_picker`) chooses, and the item it
//! hands back is read in-process with Windows Graphics Capture (`super::win_capture`). Where that
//! picker is missing (Windows before 10 1903) or did not open ([`system_picker`] is false), the
//! app's own picker lists the screens and windows with pictures of them ([`sources`]) and shares
//! the one chosen ([`ShareKind::ThisScreen`], [`ShareKind::ThisWindow`]) through GDI, Windows
//! Graphics Capture or, for a screen, GStreamer's Desktop Duplication source if GStreamer is
//! installed ([`d3d11_gstreamer_args`]); with nothing listed, the main screen is shared.
//!
//! macOS has no portal either: GStreamer's own source captures the main screen (`avfvideosrc`,
//! [`native_gstreamer_args`]) with no picker. Runtime needs the GStreamer runtime installed
//! (gstreamer.freedesktop.org); without it starting a share fails with a message saying so.

use std::process::Stdio;

#[cfg(target_os = "linux")]
use ashpd::desktop::PersistMode;
#[cfg(target_os = "linux")]
use ashpd::desktop::Session;
#[cfg(target_os = "linux")]
use ashpd::desktop::screencast::{
    CursorMode, IsScreencastSession, Screencast, SelectSourcesOptions, SourceType, Stream,
};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::I420Frame;
use super::control_overlay::ShareArea;
#[cfg(target_os = "linux")]
use super::fit_within;
use crate::Error;
use crate::Result;

/// The size used when the portal names none.
#[cfg(target_os = "linux")]
const FALLBACK_SIZE: (u32, u32) = (1280, 720);

/// What the picker offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareKind {
    Screen,
    Window,
    /// Screens and windows; the desktop's dialog lets the user choose.
    Any,
    /// The screen the app's own picker listed with this id ([`ScreenSource::id`]); on a desktop
    /// whose own dialog chooses, a screen.
    ThisScreen(u64),
    /// The window the app's own picker listed with this id ([`WindowSource::id`]); on a desktop
    /// whose own dialog chooses, a window.
    ThisWindow(u64),
}

impl ShareKind {
    /// Whether it asks for a window rather than a screen (or either).
    pub fn window(self) -> bool {
        matches!(self, ShareKind::Window | ShareKind::ThisWindow(_))
    }
}

/// A small picture of a screen or window for the app's own picker: RGBA rows, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub size: (u32, u32),
    pub rgba: Vec<u8>,
}

/// A screen the app lists itself ([`sources`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenSource {
    pub id: u64,
    /// 1, 2, ... left to right, as the picker names it ("Screen 1").
    pub number: u32,
    /// In pixels.
    pub size: (u32, u32),
    /// The main (primary) screen.
    pub main: bool,
    /// What it shows now, when it could be read.
    pub picture: Option<Picture>,
}

/// A window the app lists itself ([`sources`]): the ones the taskbar shows, not this app's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSource {
    pub id: u64,
    pub title: String,
    /// The program's name (`notepad`), empty when it cannot be read.
    pub app: String,
    /// What it shows now; `None` when minimized, not responding or unreadable.
    pub picture: Option<Picture>,
}

/// The screens and windows to choose from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sources {
    pub screens: Vec<ScreenSource>,
    pub windows: Vec<WindowSource>,
}

/// Whether this system's Share picker may list the screens and windows itself ([`sources`]), when
/// the system's own picker is missing ([`system_picker`]).
pub const LISTS_SOURCES: bool = cfg!(windows);

/// Whether Share can share one window rather than the screen. macOS has no window picker here
/// ([`pick`] captures the main screen whatever was chosen), so the Share picker hides Window
/// there: a choice that shares the whole screen without saying so is a privacy risk.
pub const CAN_SHARE_WINDOW: bool = cfg!(any(target_os = "linux", windows));

/// The start of the error [`pick`] gives when Windows' own share picker did not open; the next
/// share lists the screens and windows in the app instead ([`system_picker`] is false from then).
pub const NO_SYSTEM_PICKER: &str = "the system share picker did not open";

/// Whether a share without a chosen source (`Screen`, `Window`, `Any`) opens the system's own
/// picker on Windows: it exists there (Windows 10 1903 and later) and has not failed to open.
/// False elsewhere (Linux's portal dialog is not this) and where the app lists sources itself.
pub fn system_picker() -> bool {
    #[cfg(windows)]
    {
        super::win_picker::usable()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The screens and windows the app's own Share picker lists, with a small picture of each, where
/// it lists them (Windows). `None` where the desktop's own dialog chooses (Linux's portal) or
/// only the main screen can be shared (macOS). It reads every screen and window once, so it
/// takes a moment: call it off the UI thread.
pub fn sources() -> Option<Sources> {
    #[cfg(windows)]
    {
        Some(super::win_sources::list())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Something a running capture tells the call while it goes on (Windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureNotice {
    /// The picture has been black for a few seconds: protected video, or a screen Windows
    /// keeps from being read. The share goes on.
    Hidden,
    /// It shows something again after [`CaptureNotice::Hidden`].
    Shown,
    /// The shared window was closed: the capture ends.
    WindowClosed,
    /// The shared screen was disconnected: the main screen is shared instead.
    ScreenGone,
    /// What was picked in the system's picker went away (a window closed, a screen unplugged):
    /// the capture ends.
    SourceClosed,
}

/// How the frames come out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaptureSettings {
    /// The largest size sent; the source is scaled down to fit, keeping its aspect ratio.
    pub max_size: (u32, u32),
    pub fps: u32,
}

impl Default for CaptureSettings {
    /// 720p at 15 frames a second: the media server's answer limits the sharing line to
    /// `max-fs=3600` macroblocks (1280x720; rusty-teams `teams_answer.sdp`), and 15 is the frame
    /// rate the web client asks a share for (`max-fps=1500`, hundredths).
    fn default() -> Self {
        CaptureSettings {
            max_size: (1280, 720),
            fps: 15,
        }
    }
}

impl CaptureSettings {
    /// "Optimize for motion and video": 540p at 30 frames a second, at the price of softer text.
    /// It stays inside the sharing line's `max-fs` and `max-mbps` (2040 macroblocks x 30 a second
    /// against 3600 x 15 now). UNVERIFIED: the web client's own sharing offer says `max-fps=1500`
    /// (15), the camera line's `max-fps=3000`.
    pub fn motion() -> Self {
        CaptureSettings {
            max_size: (960, 540),
            fps: 30,
        }
    }
}

/// A running capture. Dropping it stops the capture and closes the portal session.
pub struct ScreenCapture {
    pub frames: mpsc::Receiver<I420Frame>,
    /// The size of every frame.
    pub size: (u32, u32),
    /// What the chosen screen or window covers, as the portal described its stream.
    pub area: ShareArea,
    /// What the capture tells while it runs ([`ScreenCapture::take_notices`]); Windows only.
    notices: Option<mpsc::UnboundedReceiver<CaptureNotice>>,
    source: Source,
    #[cfg(target_os = "linux")]
    session: Option<Session<Screencast>>,
}

/// What makes the frames.
enum Source {
    /// A `gst-launch-1.0` child and the task reading its stdout.
    Gst {
        child: Child,
        reader: JoinHandle<()>,
    },
    /// The thread reading the screen or window in-process (GDI, Windows Graphics Capture).
    #[cfg(windows)]
    Native(super::win_capture::Capture),
}

impl ScreenCapture {
    /// The frames, for a consumer that outlives this borrow (an encoder task); `frames` is left
    /// closed.
    pub fn take_frames(&mut self) -> mpsc::Receiver<I420Frame> {
        std::mem::replace(&mut self.frames, mpsc::channel(1).1)
    }

    /// What the capture tells while it runs ([`CaptureNotice`]), for a consumer that outlives
    /// this borrow; `None` where captures tell nothing, and the second time.
    pub fn take_notices(&mut self) -> Option<mpsc::UnboundedReceiver<CaptureNotice>> {
        self.notices.take()
    }

    /// Stops the capture and ends the portal session (the desktop's "sharing" indicator goes).
    pub async fn stop(mut self) {
        match &mut self.source {
            Source::Gst { child, reader } => {
                reader.abort();
                let _ = child.kill().await;
            }
            #[cfg(windows)]
            Source::Native(capture) => capture.stop().await,
        }
        #[cfg(target_os = "linux")]
        if let Some(session) = self.session.take() {
            let _ = session.close().await;
        }
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        match &mut self.source {
            Source::Gst { child, reader } => {
                reader.abort();
                let _ = child.start_kill();
            }
            // Dropping the capture stops its thread at the next frame.
            #[cfg(windows)]
            Source::Native(_) => {}
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn portal_err(e: ashpd::Error) -> Error {
    Error::Media(format!("ScreenCast portal: {e}"))
}

/// Shows the desktop's picker and starts capturing what the user chose. `Ok(None)` when the user
/// cancelled the dialog.
#[cfg(target_os = "linux")]
pub async fn pick(kind: ShareKind, settings: CaptureSettings) -> Result<Option<ScreenCapture>> {
    super::portal::ensure_registered().await;
    let proxy = Screencast::new().await.map_err(portal_err)?;
    let session = proxy
        .create_session(Default::default())
        .await
        .map_err(portal_err)?;
    select_sources(&proxy, &session, kind).await?;
    let streams = match proxy
        .start(&session, None, Default::default())
        .await
        .map_err(portal_err)?
        .response()
    {
        Ok(s) => s,
        Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => {
            let _ = session.close().await;
            return Ok(None);
        }
        Err(e) => {
            let _ = session.close().await;
            return Err(portal_err(e));
        }
    };
    let Some(stream) = streams.streams().first() else {
        let _ = session.close().await;
        return Err(Error::Media("the portal started no stream".into()));
    };
    let mut capture = match capture_stream(&proxy, &session, stream, settings).await {
        Ok(c) => c,
        Err(e) => {
            let _ = session.close().await;
            return Err(e);
        }
    };
    capture.session = Some(session);
    Ok(Some(capture))
}

/// Asks the portal for one screen or window (`kind`), the cursor drawn into the picture.
#[cfg(target_os = "linux")]
pub(crate) async fn select_sources(
    proxy: &Screencast,
    session: &Session<impl IsScreencastSession>,
    kind: ShareKind,
) -> Result<()> {
    // Best effort: a portal that does not say what it offers is asked for what the user chose.
    let available = proxy.available_source_types().await.unwrap_or_default();
    let sources = sources_for(kind, available);
    if sources_for(kind, SourceType::empty()) != sources {
        tracing::info!(
            ?kind,
            ?available,
            "the portal does not offer the chosen source"
        );
    }
    proxy
        .select_sources(
            session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::EMBEDDED)
                .set_sources(sources)
                .set_multiple(false)
                .set_persist_mode(PersistMode::DoNot),
        )
        .await
        .map_err(portal_err)?;
    Ok(())
}

/// The portal source types to ask for `kind`. When the desktop offers none of them (an X11
/// session's portal backend may only know screens, or only windows) it is asked for whatever it
/// does offer, so the dialog still opens; one that names no types gets what was chosen.
#[cfg(target_os = "linux")]
fn sources_for(kind: ShareKind, available: SourceType) -> SourceType {
    let wanted = match kind {
        ShareKind::Screen | ShareKind::ThisScreen(_) => SourceType::MONITOR,
        ShareKind::Window | ShareKind::ThisWindow(_) => SourceType::WINDOW,
        ShareKind::Any => SourceType::MONITOR | SourceType::WINDOW,
    };
    let offered = wanted & available;
    if !offered.is_empty() {
        offered
    } else if !available.is_empty() {
        available
    } else {
        wanted
    }
}

/// The size the portal gave `stream`, or [`FALLBACK_SIZE`].
#[cfg(target_os = "linux")]
pub(crate) fn stream_size(stream: &Stream) -> (u32, u32) {
    stream
        .size()
        .and_then(|(w, h)| Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)))
        .filter(|(w, h)| *w > 0 && *h > 0)
        .unwrap_or(FALLBACK_SIZE)
}

/// Starts GStreamer on a stream the portal started; the caller keeps the session.
#[cfg(target_os = "linux")]
pub(crate) async fn capture_stream(
    proxy: &Screencast,
    session: &Session<impl IsScreencastSession>,
    stream: &Stream,
    settings: CaptureSettings,
) -> Result<ScreenCapture> {
    let node = stream.pipe_wire_node_id();
    let source = stream_size(stream);
    let fd = proxy
        .open_pipe_wire_remote(session, Default::default())
        .await
        .map_err(portal_err)?;
    let size = fit_within(source, settings.max_size);
    let area = ShareArea {
        monitor: stream.source_type() == Some(SourceType::MONITOR),
        position: stream.position(),
        size: source,
    };
    let capture = spawn_gstreamer(
        gstreamer_args(node, size, settings.fps),
        Stdio::from(fd),
        size,
        area,
    )?;
    tracing::info!(
        backend = "portal+pipewire",
        node,
        ?source,
        ?size,
        "screen capture started"
    );
    Ok(capture)
}

/// The `gst-launch-1.0` arguments reading PipeWire node `node` through fd 0 as I420 frames of
/// `size` at `fps` on fd 1.
pub fn gstreamer_args(node: u32, size: (u32, u32), fps: u32) -> Vec<String> {
    let caps = format!(
        "video/x-raw,format=I420,width={},height={},framerate={fps}/1,pixel-aspect-ratio=1/1",
        size.0, size.1
    );
    [
        "-q",
        "pipewiresrc",
        "fd=0",
        &format!("path={node}"),
        "do-timestamp=true",
        "always-copy=true",
        // A still screen sends no buffers; repeat the last one so the receiver keeps a picture.
        "keepalive-time=1000",
        "!",
        "videoconvert",
        "!",
        "videoscale",
        "add-borders=true",
        "!",
        "videorate",
        "drop-only=true",
        "!",
        &caps,
        "!",
        "fdsink",
        "fd=1",
        "sync=false",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Windows: with no source chosen (`Screen`, `Window`, `Any`) opens Windows' own share picker
/// ([`system_picker`]); `Ok(None)` when the user cancels it. A screen or window chosen in the
/// app's own list ([`sources`]), or the main screen where that list is empty, is shared at once.
/// Returns once the first frame was read. The ways to read a listed source are tried in order
/// (`share_rules::methods`); the error, when none worked, lists what each one said, and so does
/// the log at error level.
#[cfg(windows)]
pub async fn pick(kind: ShareKind, settings: CaptureSettings) -> Result<Option<ScreenCapture>> {
    use super::share_rules::Target;
    let target = match kind {
        ShareKind::ThisWindow(id) => Target::Window(id),
        ShareKind::ThisScreen(id) => Target::Screen(id),
        ShareKind::Screen | ShareKind::Window | ShareKind::Any if system_picker() => {
            return pick_with_system_picker(settings).await;
        }
        // The app listed no source to choose from: the main screen.
        ShareKind::Screen | ShareKind::Window | ShareKind::Any => Target::Screen(0),
    };
    pick_target(target, settings).await
}

/// Windows: shows Windows' own share picker and shares what the user picked there through
/// Windows Graphics Capture. `Ok(None)` when the user cancelled it. A picker that did not open
/// gives an error starting with [`NO_SYSTEM_PICKER`], and the app lists sources itself from then.
#[cfg(windows)]
async fn pick_with_system_picker(settings: CaptureSettings) -> Result<Option<ScreenCapture>> {
    use super::win_capture::Failure;
    match super::win_capture::start_picked(settings.max_size, settings.fps).await {
        Ok(Some(started)) => {
            tracing::info!(
                backend = started.method.name(),
                picker = "system",
                source = ?started.source,
                size = ?started.size,
                fps = settings.fps,
                "screen capture started"
            );
            Ok(Some(ScreenCapture {
                frames: started.frames,
                size: started.size,
                // Screen or window, the picker does not say.
                area: ShareArea {
                    monitor: false,
                    position: None,
                    size: started.source,
                },
                notices: Some(started.notices),
                source: Source::Native(started.capture),
            }))
        }
        Ok(None) => Ok(None),
        Err(Failure::NoPicker(e)) => {
            super::win_picker::failed();
            tracing::warn!(%e, "the system share picker did not open: the app lists sources instead");
            Err(Error::Media(format!("{NO_SYSTEM_PICKER}: {e}")))
        }
        Err(Failure::Tried(tried)) => {
            let said = super::share_rules::attempts_text(&tried);
            tracing::error!(attempts = %said, "what was picked could not be shared");
            Err(Error::Media(format!(
                "could not read what was picked (WGC): {said}"
            )))
        }
    }
}

/// Windows: shares `target` (a screen or window of the app's own list, or the main screen) with
/// the first way that reads it.
#[cfg(windows)]
async fn pick_target(
    target: super::share_rules::Target,
    settings: CaptureSettings,
) -> Result<Option<ScreenCapture>> {
    use super::share_rules::{Method, Target, attempts_text, methods};
    let window = matches!(target, Target::Window(_));
    let plan = methods(target);
    let in_process: Vec<Method> = plan
        .iter()
        .copied()
        .filter(|m| *m != Method::GstD3d11)
        .collect();
    let mut tried = match super::win_capture::start(
        target,
        in_process,
        settings.max_size,
        settings.fps,
    )
    .await
    {
        Ok(started) => {
            tracing::info!(
                backend = started.method.name(),
                window,
                source = ?started.source,
                size = ?started.size,
                fps = settings.fps,
                "screen capture started"
            );
            return Ok(Some(ScreenCapture {
                frames: started.frames,
                size: started.size,
                area: ShareArea {
                    monitor: !window,
                    position: Some(started.origin),
                    size: started.source,
                },
                notices: Some(started.notices),
                source: Source::Native(started.capture),
            }));
        }
        Err(tried) => tried,
    };
    if let (true, Target::Screen(id)) = (plan.contains(&Method::GstD3d11), target) {
        match gst_d3d11(id, settings).await {
            Ok(capture) => {
                tracing::info!(failed = %attempts_text(&tried), "screen capture fell back to GStreamer");
                return Ok(Some(capture));
            }
            Err(e) => tried.push((Method::GstD3d11, e)),
        }
    }
    let what = if window { "the window" } else { "the screen" };
    let names: Vec<&str> = tried.iter().map(|(m, _)| m.name()).collect();
    tracing::error!(
        attempts = %attempts_text(&tried),
        "{what} could not be shared: every capture method failed"
    );
    Err(Error::Media(format!(
        "could not read {what} ({}): {}",
        names.join(", "),
        attempts_text(&tried)
    )))
}

/// Windows, the last way to read a screen: GStreamer's `d3d11screencapturesrc` (Desktop
/// Duplication), when GStreamer 1.20 or newer is installed. What went wrong, in words for the
/// error that lists every way tried.
#[cfg(windows)]
async fn gst_d3d11(
    id: u64,
    settings: CaptureSettings,
) -> std::result::Result<ScreenCapture, String> {
    let monitor = super::win_sources::find_monitor(id, None).or_else(super::win_sources::primary);
    let (handle, source, origin) = match &monitor {
        Some(m) => (Some(m.handle), m.size, Some(m.origin)),
        None => (None, settings.max_size, None),
    };
    let size = super::fit_within(source, settings.max_size);
    let mut g = super::gst::spawn(
        d3d11_gstreamer_args(handle, size, settings.fps),
        Stdio::null(),
        size,
        "screen capture",
    )
    .map_err(|e| {
        // Said plainly: the GStreamer wording of the other systems would send the user to
        // install it, which Windows does not need.
        if e.to_string().contains("(GStreamer) not started") {
            "GStreamer is not installed".to_owned()
        } else {
            e.to_string()
        }
    })?;
    match super::gst::first_frame(&mut g.frames, &mut g.errors, GST_FIRST_FRAME).await {
        super::gst::Start::Frame => {}
        super::gst::Start::Slow => {
            tracing::warn!(
                backend = "d3d11screencapturesrc",
                "no frame yet: sharing anyway"
            );
        }
        super::gst::Start::Failed(said) => return Err(said),
    }
    tracing::info!(
        backend = "d3d11screencapturesrc",
        ?size,
        "screen capture started"
    );
    Ok(ScreenCapture {
        frames: g.frames,
        size,
        area: ShareArea {
            monitor: true,
            position: origin,
            size: source,
        },
        notices: None,
        source: Source::Gst {
            child: g.child,
            reader: g.reader,
        },
    })
}

/// How long the GStreamer fallback waits for its first frame (or its error) on Windows.
#[cfg(windows)]
const GST_FIRST_FRAME: std::time::Duration = std::time::Duration::from_secs(5);

/// macOS: starts capturing the main screen at once (there is no picker to cancel). A window
/// share sends the whole screen too.
#[cfg(not(any(target_os = "linux", windows)))]
pub async fn pick(kind: ShareKind, settings: CaptureSettings) -> Result<Option<ScreenCapture>> {
    if kind.window() {
        tracing::info!("no window picker on this system: sharing the whole screen");
    }
    // The screen's own size is not known before GStreamer runs, so the picture is scaled into
    // the largest size, black borders keeping its shape.
    let size = settings.max_size;
    let area = ShareArea {
        monitor: true,
        position: None,
        size,
    };
    let backend = "avfvideosrc";
    let mut g = super::gst::spawn(
        native_gstreamer_args(size, settings.fps),
        Stdio::null(),
        size,
        "screen capture",
    )?;
    // A pipeline that fails (a GStreamer without the capture plugin, a screen it cannot read)
    // used to start the share anyway and end it a moment later with nothing said: it is an error
    // with GStreamer's own words now.
    match super::gst::first_frame(&mut g.frames, &mut g.errors, NATIVE_FIRST_FRAME).await {
        super::gst::Start::Frame => {}
        super::gst::Start::Slow => {
            tracing::warn!(backend, "no frame yet: sharing anyway");
        }
        super::gst::Start::Failed(said) => {
            tracing::warn!(backend, %said, "screen capture did not start");
            return Err(Error::Media(format!(
                "GStreamer could not capture the screen ({backend}): {said}"
            )));
        }
    }
    tracing::info!(backend, ?size, "screen capture started");
    Ok(Some(ScreenCapture {
        frames: g.frames,
        size,
        area,
        notices: None,
        source: Source::Gst {
            child: g.child,
            reader: g.reader,
        },
    }))
}

/// How long a share started without a picker waits for its first frame (or GStreamer's error)
/// before going out anyway.
#[cfg(not(any(target_os = "linux", windows)))]
const NATIVE_FIRST_FRAME: std::time::Duration = std::time::Duration::from_secs(5);

/// The `gst-launch-1.0` arguments capturing the main screen with macOS's own source
/// (`avfvideosrc`, which needs the Screen Recording permission) as I420 frames of `size` at `fps`
/// on fd 1. UNVERIFIED on real hardware: only checked to build. (Windows reads the screen
/// in-process instead, `super::win_capture`.)
#[cfg(not(windows))]
pub fn native_gstreamer_args(size: (u32, u32), fps: u32) -> Vec<String> {
    screen_pipeline(
        &[
            "avfvideosrc",
            "capture-screen=true",
            "capture-screen-cursor=true",
        ]
        .map(str::to_owned),
        size,
        fps,
    )
}

/// The `gst-launch-1.0` arguments capturing a Windows monitor (`monitor`, an `HMONITOR` value;
/// `None` is the primary one) with Desktop Duplication (`d3d11screencapturesrc`, GStreamer 1.20
/// or newer) as I420 frames of `size` at `fps` on fd 1: the last way Windows tries to read a
/// screen. UNVERIFIED on real hardware: only checked to build.
pub fn d3d11_gstreamer_args(monitor: Option<u64>, size: (u32, u32), fps: u32) -> Vec<String> {
    let mut source = vec!["d3d11screencapturesrc".to_owned()];
    if let Some(handle) = monitor {
        source.push(format!("monitor-handle={handle}"));
    }
    source.push("show-cursor=true".into());
    screen_pipeline(&source, size, fps)
}

/// `source` (an element and its properties), then the conversion to I420 frames of `size` at
/// `fps` on fd 1, black borders keeping the picture's shape.
fn screen_pipeline(source: &[String], size: (u32, u32), fps: u32) -> Vec<String> {
    let caps = format!(
        "video/x-raw,format=I420,width={},height={},framerate={fps}/1,pixel-aspect-ratio=1/1",
        size.0, size.1
    );
    let mut args: Vec<String> = vec!["-q".into()];
    args.extend(source.iter().cloned());
    args.extend(
        [
            "!",
            "videoconvert",
            "!",
            "videoscale",
            "add-borders=true",
            "!",
            "videorate",
            "drop-only=true",
            "!",
            &caps,
            "!",
            "fdsink",
            "fd=1",
            "sync=false",
        ]
        .map(str::to_owned),
    );
    args
}

#[cfg(target_os = "linux")]
fn spawn_gstreamer(
    args: Vec<String>,
    stdin: Stdio,
    size: (u32, u32),
    area: ShareArea,
) -> Result<ScreenCapture> {
    let g = super::gst::spawn(args, stdin, size, "screen capture")?;
    Ok(ScreenCapture {
        frames: g.frames,
        size,
        area,
        notices: None,
        source: Source::Gst {
            child: g.child,
            reader: g.reader,
        },
        session: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_trades_size_for_frames_within_what_the_sharing_line_allows() {
        use crate::video::h264::EncoderSettings;
        let (c, e) = (CaptureSettings::default(), EncoderSettings::screen());
        assert_eq!((c.max_size, c.fps), ((1280, 720), 15));
        assert_eq!(e.fps, c.fps as f32);
        let (c, e) = (CaptureSettings::motion(), EncoderSettings::screen_motion());
        assert_eq!(c.fps, 30);
        assert!(c.max_size.0 < 1280 && c.max_size.1 < 720);
        assert_eq!(
            e.fps, c.fps as f32,
            "the encoder runs at the capture's rate"
        );
        assert!(e.screen && !e.bt601);
        assert_eq!(e.keyframe_interval, 2 * c.fps, "a keyframe every 2 s");
        // `max-mbps=135000` and `max-fs` (the web client's sharing line), in 16x16 macroblocks.
        let mbs = |(w, h): (u32, u32)| w.div_ceil(16) * h.div_ceil(16);
        assert!(mbs(c.max_size) * c.fps <= 135_000);
        assert!(mbs(c.max_size) <= 3600);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_portal_is_asked_for_a_source_it_offers() {
        let both = SourceType::MONITOR | SourceType::WINDOW;
        assert_eq!(sources_for(ShareKind::Screen, both), SourceType::MONITOR);
        assert_eq!(sources_for(ShareKind::Window, both), SourceType::WINDOW);
        assert_eq!(sources_for(ShareKind::Any, both), both);
        // Only screens on offer: a window share falls back to them instead of failing.
        assert_eq!(
            sources_for(ShareKind::Window, SourceType::MONITOR),
            SourceType::MONITOR
        );
        assert_eq!(
            sources_for(ShareKind::Any, SourceType::WINDOW),
            SourceType::WINDOW
        );
        // A portal that names no types gets what was chosen.
        assert_eq!(
            sources_for(ShareKind::Window, SourceType::empty()),
            SourceType::WINDOW
        );
        // A screen or window chosen from a list the app made asks the portal for that kind.
        assert_eq!(
            sources_for(ShareKind::ThisScreen(1), both),
            SourceType::MONITOR
        );
        assert_eq!(
            sources_for(ShareKind::ThisWindow(1), both),
            SourceType::WINDOW
        );
    }

    #[test]
    fn the_portal_pipeline_reads_the_node_through_fd_0() {
        let args = gstreamer_args(42, (1280, 720), 15);
        assert_eq!(args[..4], ["-q", "pipewiresrc", "fd=0", "path=42"]);
        assert_eq!(args.last().map(String::as_str), Some("sync=false"));
    }

    #[test]
    fn the_windows_fallback_pipeline_reads_the_chosen_monitor() {
        let args = d3d11_gstreamer_args(Some(65537), (1280, 720), 15);
        assert_eq!(
            args[..4],
            [
                "-q",
                "d3d11screencapturesrc",
                "monitor-handle=65537",
                "show-cursor=true"
            ]
        );
        assert!(args.contains(&"add-borders=true".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some("sync=false"));
        // No monitor known: GStreamer's default, the primary one.
        let args = d3d11_gstreamer_args(None, (1280, 720), 15);
        assert_eq!(
            args[..3],
            ["-q", "d3d11screencapturesrc", "show-cursor=true"]
        );
    }

    #[test]
    fn a_choice_from_the_app_s_own_list_is_a_screen_or_a_window() {
        assert!(ShareKind::ThisWindow(7).window());
        assert!(ShareKind::Window.window());
        assert!(!ShareKind::ThisScreen(7).window());
        assert!(!ShareKind::Any.window());
        // Only Windows lists them itself; elsewhere the desktop's dialog chooses.
        assert_eq!(LISTS_SOURCES, cfg!(windows));
        // macOS shares the whole screen whatever was picked, so it offers no Window.
        assert_eq!(CAN_SHARE_WINDOW, cfg!(any(target_os = "linux", windows)));
        if !cfg!(windows) {
            assert_eq!(sources(), None);
            assert!(!system_picker());
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn the_native_pipeline_scales_the_screen_into_the_frame_size() {
        let args = native_gstreamer_args((1280, 720), 15);
        assert_eq!(args[..2], ["-q", "avfvideosrc"]);
        assert!(args.contains(&"add-borders=true".to_owned()));
        assert!(
            args.iter()
                .any(|a| a.contains("format=I420,width=1280,height=720,framerate=15/1"))
        );
        assert_eq!(args.last().map(String::as_str), Some("sync=false"));
    }
}
