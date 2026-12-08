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
//! Windows has no portal and needs no GStreamer for the screen: the primary screen is read
//! in-process through GDI (`super::gdi`) with no picker, so a window share sends the whole screen.
//!
//! macOS has no portal either: GStreamer's own source captures the main screen (`avfvideosrc`,
//! [`native_gstreamer_args`]) with no picker. Runtime needs the GStreamer runtime installed
//! (gstreamer.freedesktop.org); without it starting a share fails with a message saying so.

#[cfg(not(windows))]
use std::process::Stdio;

#[cfg(target_os = "linux")]
use ashpd::desktop::PersistMode;
#[cfg(target_os = "linux")]
use ashpd::desktop::Session;
#[cfg(target_os = "linux")]
use ashpd::desktop::screencast::{
    CursorMode, IsScreencastSession, Screencast, SelectSourcesOptions, SourceType, Stream,
};
#[cfg(not(windows))]
use tokio::process::Child;
use tokio::sync::mpsc;
#[cfg(not(windows))]
use tokio::task::JoinHandle;

use super::I420Frame;
use super::control_overlay::ShareArea;
#[cfg(target_os = "linux")]
use super::fit_within;
#[cfg(not(windows))]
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
    source: Source,
    #[cfg(target_os = "linux")]
    session: Option<Session<Screencast>>,
}

/// What makes the frames.
enum Source {
    /// A `gst-launch-1.0` child and the task reading its stdout.
    #[cfg(not(windows))]
    Gst {
        child: Child,
        reader: JoinHandle<()>,
    },
    /// The thread reading the screen through GDI.
    #[cfg(windows)]
    Gdi(super::gdi::Capture),
}

impl ScreenCapture {
    /// The frames, for a consumer that outlives this borrow (an encoder task); `frames` is left
    /// closed.
    pub fn take_frames(&mut self) -> mpsc::Receiver<I420Frame> {
        std::mem::replace(&mut self.frames, mpsc::channel(1).1)
    }

    /// Stops the capture and ends the portal session (the desktop's "sharing" indicator goes).
    pub async fn stop(mut self) {
        match &mut self.source {
            #[cfg(not(windows))]
            Source::Gst { child, reader } => {
                reader.abort();
                let _ = child.kill().await;
            }
            #[cfg(windows)]
            Source::Gdi(capture) => capture.stop().await,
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
            #[cfg(not(windows))]
            Source::Gst { child, reader } => {
                reader.abort();
                let _ = child.start_kill();
            }
            // Dropping the capture stops its thread at the next frame.
            #[cfg(windows)]
            Source::Gdi(_) => {}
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
        ShareKind::Screen => SourceType::MONITOR,
        ShareKind::Window => SourceType::WINDOW,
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

/// Windows: starts reading the primary screen through GDI at once (there is no picker to cancel),
/// and returns once its first frame was read. A window share sends the whole screen too.
#[cfg(windows)]
pub async fn pick(kind: ShareKind, settings: CaptureSettings) -> Result<Option<ScreenCapture>> {
    if kind == ShareKind::Window {
        tracing::info!("no window picker on this system: sharing the whole screen");
    }
    let started = super::gdi::start(settings.max_size, settings.fps)
        .await
        .inspect_err(|e| tracing::warn!(%e, backend = "gdi", "screen capture did not start"))?;
    tracing::info!(
        backend = "gdi",
        screen = ?started.screen,
        size = ?started.size,
        fps = settings.fps,
        "screen capture started"
    );
    Ok(Some(ScreenCapture {
        frames: started.frames,
        size: started.size,
        // The primary screen is where the virtual desktop's 0,0 is.
        area: ShareArea {
            monitor: true,
            position: Some((0, 0)),
            size: started.screen,
        },
        source: Source::Gdi(started.capture),
    }))
}

/// macOS: starts capturing the main screen at once (there is no picker to cancel). A window
/// share sends the whole screen too.
#[cfg(not(any(target_os = "linux", windows)))]
pub async fn pick(kind: ShareKind, settings: CaptureSettings) -> Result<Option<ScreenCapture>> {
    if kind == ShareKind::Window {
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
/// on fd 1. UNVERIFIED on real hardware: only checked to build. (Windows reads the screen through
/// GDI instead, `super::gdi`.)
#[cfg(not(windows))]
pub fn native_gstreamer_args(size: (u32, u32), fps: u32) -> Vec<String> {
    let source: &[&str] = &[
        "avfvideosrc",
        "capture-screen=true",
        "capture-screen-cursor=true",
    ];
    let caps = format!(
        "video/x-raw,format=I420,width={},height={},framerate={fps}/1,pixel-aspect-ratio=1/1",
        size.0, size.1
    );
    let mut args: Vec<String> = vec!["-q".into()];
    args.extend(source.iter().map(|s| s.to_string()));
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
    }

    #[test]
    fn the_portal_pipeline_reads_the_node_through_fd_0() {
        let args = gstreamer_args(42, (1280, 720), 15);
        assert_eq!(args[..4], ["-q", "pipewiresrc", "fd=0", "path=42"]);
        assert_eq!(args.last().map(String::as_str), Some("sync=false"));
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
