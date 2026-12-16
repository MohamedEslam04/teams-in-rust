//! The camera, as raw I420 frames: a V4L2 device on Linux, behind the xdg-desktop-portal Camera
//! portal's consent; the portal's PipeWire remote when there is no V4L2 device (or in a Flatpak).
//!
//! Outside a Flatpak the portal (D-Bus, through `ashpd`) is only the consent gate: it asks the
//! user once, a refusal is a refusal, and once it allows the camera `gst-launch-1.0` opens the
//! V4L2 device itself (`v4l2src`): the one chosen in Settings or the picker, else the first
//! capture device found, else `/dev/video0`. The portal's PipeWire connection is restricted to
//! camera nodes, and on some KDE/WirePlumber setups it does not show the camera node at all
//! (`stream error: target not found`, even with the node named), so it is only the last resort
//! there ([`camera_sources`] lists the sources in order). In a Flatpak there is no
//! `/dev/video*`, and the portal's remote is the way: `pipewiresrc` on fd 0, as for the screen
//! ([`super::screencast`]), with the camera node looked up with `pw-dump` and named as
//! `target-object=<object.serial>` ([`pipewire_camera_target`]: the chosen device's node, else
//! the one with role Camera, else any `Video/Source`; node ids and serials are global), because
//! PipeWire 1.x otherwise connects to the default video target from session metadata the
//! restricted connection cannot see.
//!
//! A source counts as failed when `gst-launch-1.0` ends before its first frame, writes an
//! `ERROR:` line to stderr (it can then keep its pipes open for a long time) or delivers nothing
//! within [`FIRST_FRAME`]; it is killed and the next source is tried. The log says which source
//! was used. `decodebin` turns a camera's MJPEG into raw video, and GStreamer scales to a fixed
//! size and rate. A V4L2 camera is asked for the format chosen from what it offers
//! ([`choose_device_caps`]: MJPG 1280x720 at 30 frames a second, else the best 16:9 YUYV at 15 or
//! more), not for whatever the device was last set to; a picture that is not 16:9 is cropped to
//! 16:9 (no black borders). A camera another app holds ("busy") is tried again 3 times, 300 ms
//! apart ([`open_choice_with`]), because the pre-join preview may still be letting go of it.
//!
//! UNVERIFIED live: the V4L2-first order on the KDE machine that showed `target not found`, and
//! that `target-object` makes `pipewiresrc` connect on the portal's fd in a Flatpak (it does for
//! the screen share's `path=`).
//!
//! Runtime needs `gstreamer1-plugins-good` (`gstreamer1.0-plugins-good`) for V4L2 and a JPEG
//! decoder, and GStreamer's PipeWire plugin (`pipewire-gstreamer` on Fedora,
//! `gstreamer1.0-pipewire` on Debian/Ubuntu) for the portal pipeline.
//!
//! Windows and macOS read the system's default camera with GStreamer's own source (`mfvideosrc`,
//! `avfvideosrc`); runtime needs the GStreamer runtime installed (gstreamer.freedesktop.org).

use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

#[cfg(target_os = "linux")]
use ashpd::desktop::camera::Camera;
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::I420Frame;
use crate::Error;
use crate::Result;

/// Where the frames come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraSource {
    /// The Camera portal's PipeWire remote, and the camera node's `object.serial` when `pw-dump`
    /// found one ([`pipewire_camera_target`]).
    Portal(Option<u64>),
    /// A V4L2 device such as `/dev/video0`.
    V4l2(String),
    /// The system's default camera through its own GStreamer source (Windows, macOS).
    System,
    /// A camera GStreamer's device monitor listed: its source element and properties
    /// ([`SystemCamera::source`]; Windows, macOS).
    Device(Vec<String>),
}

/// Which camera to open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CameraChoice {
    /// The default camera: on Linux the first V4L2 device (outside a Flatpak) or the portal's
    /// camera, the system's default elsewhere.
    #[default]
    Default,
    /// This V4L2 device (Linux). With a Camera portal, only once it allowed the camera.
    V4l2(String),
    /// A camera the device monitor listed ([`SystemCamera::source`]; Windows, macOS).
    Device(Vec<String>),
}

/// A camera `gst-device-monitor-1.0` lists (Windows, macOS): its name, and the GStreamer source
/// with the properties that open it (`mfvideosrc device-path="..."`, `avfvideosrc device-index=1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemCamera {
    pub name: String,
    pub source: Vec<String>,
}

/// How the frames come out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraSettings {
    pub size: (u32, u32),
    pub fps: u32,
}

impl Default for CameraSettings {
    /// 640x360 at 15 frames a second: small enough for OpenH264 in real time on one core and for
    /// any `max-fs` a media server answers. Video clips use it; a call uses [`Self::call`].
    fn default() -> Self {
        CameraSettings {
            size: (640, 360),
            fps: 15,
        }
    }
}

impl CameraSettings {
    /// What a call sends: 1280x720 at 30 frames a second, as the web client does and as a webcam
    /// delivers natively (its MJPEG mode; scaling that down to 640x360 threw away three quarters
    /// of the picture). The media server's answer allows it (`max-fs=3600;max-mbps=108000;
    /// max-br=2000;max-fps=3000`, `docs/protocol-calls.md`). The encoder steps down on a machine
    /// that cannot keep up ([`super::h264::Governor`]).
    pub fn call() -> Self {
        CameraSettings {
            size: (1280, 720),
            fps: 30,
        }
    }
}

/// What a V4L2 camera is asked to deliver, chosen from the formats it offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCaps {
    /// Motion JPEG (decoded by `decodebin`); else raw YUYV.
    pub mjpeg: bool,
    pub size: (u32, u32),
    /// The lowest and highest frame rate accepted: one value asks for exactly that rate.
    pub fps: (u32, u32),
}

/// The caps to ask each V4L2 device for, by device path (`/dev/video0`).
pub type DeviceCapsMap = HashMap<String, DeviceCaps>;

impl DeviceCaps {
    /// The GStreamer caps string placed right after the source: `image/jpeg,...` or raw `YUY2`.
    pub fn to_gst(&self) -> String {
        let rate = if self.fps.0 == self.fps.1 {
            format!("{}/1", self.fps.0)
        } else {
            format!("(fraction)[{}/1,{}/1]", self.fps.0, self.fps.1)
        };
        let (w, h) = self.size;
        if self.mjpeg {
            format!("image/jpeg,width={w},height={h},framerate={rate}")
        } else {
            format!("video/x-raw,format=YUY2,width={w},height={h},framerate={rate}")
        }
    }
}

/// MJPG at this size and rate is what a call asks of a camera that offers it.
const WANTED_MJPEG: (u32, u32) = (1280, 720);
/// The lowest rate a raw YUYV picture is accepted at.
const MIN_YUYV_FPS: u32 = 15;

/// What to ask a camera for, from its probed `formats` (four-character code and sizes):
/// MJPG 1280x720 at 30 frames a second when it offers it; otherwise its largest 16:9 YUYV size up
/// to 1280 wide, at 15 to 30 frames a second. `None` when neither exists: the device is then left
/// to negotiate on its own.
pub fn choose_device_caps<'a>(
    formats: impl IntoIterator<Item = (&'a str, &'a [(u32, u32)])>,
) -> Option<DeviceCaps> {
    let formats: Vec<_> = formats.into_iter().collect();
    let sizes = |code: &str| {
        formats
            .iter()
            .filter(|(c, _)| c.eq_ignore_ascii_case(code))
            .flat_map(|(_, s)| s.iter().copied())
            .collect::<Vec<_>>()
    };
    if sizes("MJPG").contains(&WANTED_MJPEG) {
        return Some(DeviceCaps {
            mjpeg: true,
            size: WANTED_MJPEG,
            fps: (30, 30),
        });
    }
    sizes("YUYV")
        .into_iter()
        .filter(|&(w, h)| w * 9 == h * 16 && w <= WANTED_MJPEG.0)
        .max_by_key(|&(w, h)| w * h)
        .map(|size| DeviceCaps {
            mjpeg: false,
            size,
            fps: (MIN_YUYV_FPS, 30),
        })
}

/// The crop (left, top, right, bottom, in pixels; all even) that makes a `source` picture the
/// shape of `target`, centred. All zero when it already is.
pub fn crop_to(source: (u32, u32), target: (u32, u32)) -> (u32, u32, u32, u32) {
    let (sw, sh) = (u64::from(source.0), u64::from(source.1));
    let (tw, th) = (u64::from(target.0), u64::from(target.1));
    if sw == 0 || sh == 0 || tw == 0 || th == 0 {
        return (0, 0, 0, 0);
    }
    let even = |v: u64| v & !1;
    if sw * th > sh * tw {
        // Wider than the target: cut the sides.
        let keep = even(sh * tw / th).min(sw);
        let cut = even((sw - keep) / 2) as u32;
        (cut, 0, cut, 0)
    } else if sw * th < sh * tw {
        // Taller: cut the top and bottom.
        let keep = even(sw * th / tw).min(sh);
        let cut = even((sh - keep) / 2) as u32;
        (0, cut, 0, cut)
    } else {
        (0, 0, 0, 0)
    }
}

/// `w:h` of `size` in lowest terms, for `aspectratiocrop`.
fn aspect(size: (u32, u32)) -> (u32, u32) {
    fn gcd(a: u32, b: u32) -> u32 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(size.0, size.1).max(1);
    (size.0 / g, size.1 / g)
}

/// How many times a busy camera is tried again, and how long to wait before each.
const BUSY_RETRIES: u32 = 3;
const BUSY_WAIT: Duration = Duration::from_millis(300);

/// Whether a start failure says another app (or our own pre-join preview, still letting go) holds
/// the camera: V4L2's "Device '/dev/video0' is busy" (`EBUSY`, "Device or resource busy"), and
/// what GStreamer's Media Foundation and AVFoundation sources say on Windows and macOS.
pub fn is_busy(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "is busy",
        "resource busy",
        "in use",
        "being used",
        "already in use",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// Whether a start failure says the system did not let us use the camera (macOS's camera
/// permission, Windows' privacy switch, a V4L2 node we may not open).
pub fn is_not_allowed(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "not authorized",
        "not authorised",
        "authorization status",
        "access denied",
        "permission denied",
        "access is denied",
        "camera access refused",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// Whether GStreamer lacks an element the pipeline names.
fn missing_element(text: &str) -> bool {
    text.contains("no element") || text.contains("erroneous pipeline")
}

/// A running camera. Dropping it stops GStreamer (the camera light goes off).
pub struct CameraCapture {
    pub frames: mpsc::Receiver<I420Frame>,
    /// The size of every frame.
    pub size: (u32, u32),
    pub source: CameraSource,
    child: Child,
    reader: JoinHandle<()>,
}

impl CameraCapture {
    /// The frames, for a consumer that outlives this borrow; `frames` is left closed.
    pub fn take_frames(&mut self) -> mpsc::Receiver<I420Frame> {
        std::mem::replace(&mut self.frames, mpsc::channel(1).1)
    }

    pub async fn stop(mut self) {
        self.reader.abort();
        let _ = self.child.kill().await;
    }
}

impl Drop for CameraCapture {
    fn drop(&mut self) {
        self.reader.abort();
        let _ = self.child.start_kill();
    }
}

/// What the portal answered.
#[cfg(target_os = "linux")]
enum Portal {
    /// A PipeWire remote with the cameras.
    Remote(std::os::fd::OwnedFd),
    /// No camera (or no Camera portal): try V4L2.
    NoCamera(String),
}

#[cfg(target_os = "linux")]
async fn portal() -> Result<Portal> {
    super::portal::ensure_registered().await;
    let camera = match Camera::new().await {
        Ok(c) => c,
        Err(e) => return Ok(Portal::NoCamera(format!("no Camera portal: {e}"))),
    };
    match camera.is_present().await {
        Ok(true) => {}
        Ok(false) => return Ok(Portal::NoCamera("the portal sees no camera".into())),
        Err(e) => return Ok(Portal::NoCamera(format!("Camera portal: {e}"))),
    }
    let request = camera
        .request_access(Default::default())
        .await
        .map_err(|e| Error::Media(format!("Camera portal: {e}")))?;
    if let Err(e) = request.response() {
        // The user said no: no V4L2 behind their back.
        return Err(Error::Media(format!("camera access refused: {e}")));
    }
    let fd = camera
        .open_pipe_wire_remote(Default::default())
        .await
        .map_err(|e| Error::Media(format!("Camera portal: {e}")))?;
    Ok(Portal::Remote(fd))
}

/// How long a pipeline has to deliver its first frame before it counts as not started.
#[cfg(target_os = "linux")]
const FIRST_FRAME: Duration = Duration::from_secs(4);

/// Exists in a Flatpak sandbox.
#[cfg(target_os = "linux")]
const FLATPAK_INFO: &str = "/.flatpak-info";

/// `pw-dump`'s JSON on stdout, `None` when it is not installed, fails or hangs.
#[cfg(target_os = "linux")]
async fn pw_dump() -> Option<String> {
    let run = tokio::process::Command::new("pw-dump")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(Duration::from_secs(3), run).await {
        Ok(Ok(out)) if out.status.success() => {
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        }
        Ok(Ok(out)) => {
            tracing::info!(status = %out.status, "pw-dump failed: no camera node named");
            None
        }
        Ok(Err(e)) => {
            tracing::info!(%e, "no pw-dump: no camera node named");
            None
        }
        Err(_) => {
            tracing::info!("pw-dump timed out: no camera node named");
            None
        }
    }
}

/// The device path a PipeWire node reads (`api.v4l2.path`, else `object.path` as `v4l2:<path>`).
fn node_device(props: &serde_json::Value) -> Option<&str> {
    props["api.v4l2.path"]
        .as_str()
        .or_else(|| props["object.path"].as_str()?.strip_prefix("v4l2:"))
}

/// The `object.serial` of the camera node in `pw-dump`'s JSON: the node reading `device` (a
/// `/dev/videoN`) when it is given and found, else a `Video/Source` node with role `Camera`, else
/// any `Video/Source` node; the first of its kind. `None` when there is none (or the text is not
/// JSON).
pub fn pipewire_camera_target(pw_dump: &str, device: Option<&str>) -> Option<u64> {
    let objects: Vec<serde_json::Value> = serde_json::from_str(pw_dump).ok()?;
    let mut best: Option<(u8, u64)> = None;
    for object in &objects {
        if object["type"] != "PipeWire:Interface:Node" {
            continue;
        }
        let props = &object["info"]["props"];
        if !props["media.class"]
            .as_str()
            .is_some_and(|c| c.starts_with("Video/Source"))
        {
            continue;
        }
        let serial = &props["object.serial"];
        let Some(serial) = serial
            .as_u64()
            .or_else(|| serial.as_str().and_then(|s| s.parse().ok()))
        else {
            continue;
        };
        let rank = if device.is_some_and(|d| node_device(props) == Some(d)) {
            0
        } else if props["media.role"] == "Camera" {
            1
        } else {
            2
        };
        if best.is_none_or(|(r, _)| rank < r) {
            best = Some((rank, serial));
        }
    }
    best.map(|(_, serial)| serial)
}

/// The sources to try on Linux, in order. `chosen` is the V4L2 device picked in Settings or the
/// picker, `first` the first capture device found, `portal_granted` whether the Camera portal
/// allowed the camera (it has a PipeWire remote then).
///
/// Outside a Flatpak the V4L2 device comes first (`chosen`, else `first`, else `/dev/video0`; a
/// chosen device that does not open is followed by `first`) and the portal's remote only after
/// it. In a Flatpak, where `/dev/video*` is not visible, the portal's remote is the only source
/// once the camera is allowed; without the portal, V4L2 as outside.
pub fn camera_sources(
    flatpak: bool,
    chosen: Option<&str>,
    first: Option<&str>,
    portal_granted: bool,
) -> Vec<CameraSource> {
    if flatpak && portal_granted {
        return vec![CameraSource::Portal(None)];
    }
    let mut devices: Vec<&str> = chosen.into_iter().chain(first).collect();
    devices.dedup();
    if devices.is_empty() {
        devices.push("/dev/video0");
    }
    let mut sources: Vec<CameraSource> = devices
        .into_iter()
        .map(|d| CameraSource::V4l2(d.to_owned()))
        .collect();
    if portal_granted {
        sources.push(CameraSource::Portal(None));
    }
    sources
}

/// How a source's start went.
#[cfg(target_os = "linux")]
enum Start {
    /// The first frame came (and is dropped, the next one follows in 1/15 s).
    Frame,
    /// Nothing within [`FIRST_FRAME`], and no error either.
    Slow,
    /// `gst-launch-1.0` ended or reported an error; the reason for the log.
    Failed(String),
}

/// Waits for the first frame of the pipeline in `g`, its end, or an `ERROR:` line on its stderr.
#[cfg(target_os = "linux")]
async fn started(g: &mut super::gst::GstFrames) -> Start {
    tokio::select! {
        frame = g.frames.recv() => match frame {
            Some(_) => Start::Frame,
            None => Start::Failed("it ended before its first frame".into()),
        },
        Some(line) = g.errors.recv() => Start::Failed(line),
        () = tokio::time::sleep(FIRST_FRAME) => Start::Slow,
    }
}

/// Starts the default camera: on Linux V4L2 `v4l2_device` (default the first found, else
/// `/dev/video0`) or the portal, see [`open_choice`].
pub async fn open(v4l2_device: Option<&str>, settings: CameraSettings) -> Result<CameraCapture> {
    open_choice(&CameraChoice::Default, v4l2_device, settings).await
}

/// Starts the camera `choice` names. On Linux the Camera portal asks first either way (the user
/// answers; a refusal is an error, with no V4L2 behind their back); once it allows the camera the
/// sources of [`camera_sources`] are tried in order: outside a Flatpak the chosen V4L2 device,
/// else `v4l2_fallback` (the first one found; else `/dev/video0`) and the portal's PipeWire
/// remote last, in a Flatpak (no `/dev/video*`) the remote only. Without a portal camera, V4L2.
pub async fn open_choice(
    choice: &CameraChoice,
    v4l2_fallback: Option<&str>,
    settings: CameraSettings,
) -> Result<CameraCapture> {
    open_choice_with(choice, v4l2_fallback, settings, &DeviceCapsMap::new()).await
}

/// [`open_choice`], asking each V4L2 device for the caps in `caps` ([`choose_device_caps`]).
/// A camera that is busy is tried again [`BUSY_RETRIES`] times, [`BUSY_WAIT`] apart: the
/// pre-join preview that was just closed may not have let go of it yet.
pub async fn open_choice_with(
    choice: &CameraChoice,
    v4l2_fallback: Option<&str>,
    settings: CameraSettings,
    caps: &DeviceCapsMap,
) -> Result<CameraCapture> {
    retry_busy(
        || open_sources(choice, v4l2_fallback, settings, caps),
        BUSY_WAIT,
    )
    .await
}

/// Runs `open` and, while it fails because the camera is busy, again up to [`BUSY_RETRIES`] times
/// with `wait` before each.
async fn retry_busy<T, F, Fut>(mut open: F, wait: Duration) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut retries = 0;
    loop {
        match open().await {
            Err(Error::Media(why)) if is_busy(&why) && retries < BUSY_RETRIES => {
                retries += 1;
                tracing::info!(retries, "the camera is busy: trying again");
                tokio::time::sleep(wait).await;
            }
            r => return r,
        }
    }
}

/// How long a system camera (Windows, macOS) has to deliver its first frame: macOS asks for the
/// camera permission first, and the dialog waits for the user.
#[cfg(not(target_os = "linux"))]
const FIRST_FRAME_SYSTEM: Duration = Duration::from_secs(15);

/// The ways to build the pipeline for one source, in order: the device caps chosen, then the
/// device left to negotiate (cropped by `aspectratiocrop`), then black borders when GStreamer
/// lacks `aspectratiocrop`. Each step is taken only when the one before failed.
fn plans(device: Option<DeviceCaps>) -> Vec<(Option<DeviceCaps>, bool)> {
    let mut plans = Vec::new();
    if device.is_some() {
        plans.push((device, false));
    }
    plans.push((None, false));
    plans.push((None, true));
    plans
}

/// Whether `plan` is worth trying after the one before it failed with `failure`: the borders only
/// when an element is missing, and nothing after a busy camera.
fn try_next_plan(plan: &(Option<DeviceCaps>, bool), failure: &str) -> bool {
    !is_busy(failure) && (!plan.1 || missing_element(failure))
}

#[cfg(not(target_os = "linux"))]
async fn open_sources(
    choice: &CameraChoice,
    _v4l2_fallback: Option<&str>,
    settings: CameraSettings,
    _caps: &DeviceCapsMap,
) -> Result<CameraCapture> {
    let source = match choice {
        CameraChoice::Device(source) => CameraSource::Device(source.clone()),
        _ => CameraSource::System,
    };
    let mut failure = String::new();
    for plan in plans(None) {
        if !failure.is_empty() && !try_next_plan(&plan, &failure) {
            break;
        }
        let mut g = super::gst::spawn(
            gstreamer_args_with(
                &source,
                settings.size,
                settings.fps,
                plan.0.as_ref(),
                plan.1,
            ),
            Stdio::null(),
            settings.size,
            "camera capture",
        )?;
        // Started means the first frame came: a camera that is busy, or that the system did not
        // allow, fails here instead of showing as on.
        let said =
            match super::gst::first_frame(&mut g.frames, &mut g.errors, FIRST_FRAME_SYSTEM).await {
                super::gst::Start::Frame => {
                    tracing::info!(?source, size = ?settings.size, "camera started");
                    return Ok(CameraCapture {
                        frames: g.frames,
                        size: settings.size,
                        source,
                        child: g.child,
                        reader: g.reader,
                    });
                }
                super::gst::Start::Slow => format!("no frame within {FIRST_FRAME_SYSTEM:?}"),
                super::gst::Start::Failed(why) => why,
            };
        tracing::info!(?source, failure = %said, "the camera did not start");
        g.reader.abort();
        let _ = g.child.kill().await;
        failure = said;
    }
    Err(Error::Media(format!("camera did not start: {failure}")))
}

#[cfg(target_os = "linux")]
async fn open_sources(
    choice: &CameraChoice,
    v4l2_fallback: Option<&str>,
    settings: CameraSettings,
    caps: &DeviceCapsMap,
) -> Result<CameraCapture> {
    let chosen = match choice {
        CameraChoice::V4l2(d) => Some(d.as_str()),
        _ => None,
    };
    let (mut fd, why) = match portal().await? {
        Portal::Remote(fd) => (Some(fd), None),
        Portal::NoCamera(why) => (None, Some(why)),
    };
    if let Some(why) = &why {
        tracing::info!(%why, "camera from V4L2");
    }
    let flatpak = std::path::Path::new(FLATPAK_INFO).exists();
    let sources = camera_sources(flatpak, chosen, v4l2_fallback, fd.is_some());
    let count = sources.len();
    let mut failures = Vec::new();
    for (i, source) in sources.into_iter().enumerate() {
        let (source, portal_fd) = match source {
            CameraSource::Portal(_) => {
                let Some(fd) = fd.take() else { continue };
                // The chosen camera's node, when the portal's camera is named by its V4L2 device.
                let target = pw_dump()
                    .await
                    .and_then(|dump| pipewire_camera_target(&dump, chosen));
                (CameraSource::Portal(target), Some(fd))
            }
            source => (source, None),
        };
        let device = match &source {
            CameraSource::V4l2(path) => caps.get(path).cloned(),
            _ => None,
        };
        let last = i + 1 == count;
        let mut failure = String::new();
        let mut started_capture = None;
        for plan in plans(device) {
            if !failure.is_empty() && !try_next_plan(&plan, &failure) {
                break;
            }
            let args = gstreamer_args_with(
                &source,
                settings.size,
                settings.fps,
                plan.0.as_ref(),
                plan.1,
            );
            // Each pipeline reads its own copy of the portal's descriptor.
            let stdin = match &portal_fd {
                Some(fd) => Stdio::from(
                    fd.try_clone()
                        .map_err(|e| Error::Media(format!("camera: {e}")))?,
                ),
                None => Stdio::null(),
            };
            let mut g = super::gst::spawn(args, stdin, settings.size, "camera capture")?;
            failure = match started(&mut g).await {
                Start::Frame => String::new(),
                // The last source is kept when it is only slow: nothing else to try.
                Start::Slow if last => {
                    tracing::warn!(?source, "no camera frame yet");
                    String::new()
                }
                Start::Slow => format!("no frame within {FIRST_FRAME:?}"),
                Start::Failed(why) => why,
            };
            if failure.is_empty() {
                tracing::info!(
                    ?source,
                    size = ?settings.size,
                    fps = settings.fps,
                    capture = %plan.0.as_ref().map_or_else(|| "device default".to_owned(), DeviceCaps::to_gst),
                    "camera started"
                );
                started_capture = Some(CameraCapture {
                    frames: g.frames,
                    size: settings.size,
                    source: source.clone(),
                    child: g.child,
                    reader: g.reader,
                });
                break;
            }
            tracing::info!(?source, %failure, caps = ?plan.0, "the camera did not start");
            g.reader.abort();
            let _ = g.child.kill().await;
        }
        if let Some(capture) = started_capture {
            return Ok(capture);
        }
        failures.push(failure);
    }
    Err(Error::Media(format!(
        "camera did not start: {}",
        reported_failure(&failures)
    )))
}

/// Why a camera that did not start did not: another app holding the device (V4L2's "Device
/// '/dev/video0' is busy") over what the sources tried after it said (the portal's remote then
/// fails with "target not found", live 2026-11-26), else the last source's reason.
pub fn reported_failure(failures: &[String]) -> String {
    failures
        .iter()
        .find(|f| is_busy(f))
        .or(failures.last())
        .cloned()
        .unwrap_or_default()
}

/// The `gst-launch-1.0` arguments reading `source` as I420 frames of `size` at `fps` on fd 1,
/// the device left to negotiate and the picture cropped to the shape of `size`.
pub fn gstreamer_args(source: &CameraSource, size: (u32, u32), fps: u32) -> Vec<String> {
    gstreamer_args_with(source, size, fps, None, false)
}

/// [`gstreamer_args`] with the V4L2 caps to ask the device for (`device`, only for a
/// [`CameraSource::V4l2`]) and how a picture of another shape is fitted: with `device` given the
/// crop is computed from its size (`videocrop`); without it `aspectratiocrop` crops whatever the
/// device delivers; `borders` keeps the whole picture instead and adds black borders (only for a
/// GStreamer that lacks `aspectratiocrop`).
pub fn gstreamer_args_with(
    source: &CameraSource,
    size: (u32, u32),
    fps: u32,
    device: Option<&DeviceCaps>,
    borders: bool,
) -> Vec<String> {
    let device = device.filter(|_| matches!(source, CameraSource::V4l2(_)));
    // A device asked for a range of rates (raw YUYV, 15 to 30) may deliver less than `fps`, and
    // `videorate` only drops frames: the output then takes whatever rate comes, up to `fps`.
    let rate = if device.is_some_and(|d| d.fps.0 != d.fps.1) {
        format!("(fraction)[1/1,{fps}/1]")
    } else {
        format!("{fps}/1")
    };
    let caps = format!(
        "video/x-raw,format=I420,width={},height={},framerate={rate},pixel-aspect-ratio=1/1",
        size.0, size.1
    );
    let mut args: Vec<String> = vec!["-q".into()];
    match source {
        CameraSource::Portal(target) => {
            args.extend(["pipewiresrc", "fd=0"].map(String::from));
            if let Some(serial) = target {
                args.push(format!("target-object={serial}"));
            }
            args.extend(["do-timestamp=true", "always-copy=true"].map(String::from));
        }
        CameraSource::V4l2(device_path) => {
            args.extend(["v4l2src".into(), format!("device={device_path}")]);
            if let Some(device) = device {
                args.extend(["!".into(), device.to_gst()]);
            }
        }
        CameraSource::Device(source) => args.extend(source.iter().cloned()),
        CameraSource::System => args.push(
            if cfg!(windows) {
                "mfvideosrc"
            } else if cfg!(target_os = "macos") {
                "avfvideosrc"
            } else {
                "autovideosrc"
            }
            .into(),
        ),
    }
    args.extend(["!", "decodebin", "!", "videoconvert", "!"].map(str::to_owned));
    // With borders the whole picture goes on; otherwise it is cropped to the shape of `size`.
    if !borders {
        if let Some(device) = device {
            let (left, top, right, bottom) = crop_to(device.size, size);
            if (left, top, right, bottom) != (0, 0, 0, 0) {
                args.extend([
                    "videocrop".to_owned(),
                    format!("left={left}"),
                    format!("top={top}"),
                    format!("right={right}"),
                    format!("bottom={bottom}"),
                    "!".to_owned(),
                ]);
            }
        } else {
            let (n, d) = aspect(size);
            args.extend([
                "aspectratiocrop".to_owned(),
                format!("aspect-ratio={n}/{d}"),
                "!".to_owned(),
            ]);
        }
    }
    args.push("videoscale".into());
    if borders {
        args.push("add-borders=true".into());
    }
    args.extend(
        [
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

/// The cameras `gst-device-monitor-1.0 Video/Source` lists; empty when it is not installed.
/// Blocks while the monitor runs (well under a second).
pub fn system_cameras() -> Vec<SystemCamera> {
    let monitor = super::gst::gst_launch().with_file_name(if cfg!(windows) {
        "gst-device-monitor-1.0.exe"
    } else {
        "gst-device-monitor-1.0"
    });
    let mut command = std::process::Command::new(monitor);
    // No console window flashing up on Windows.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match command
        .arg("Video/Source")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) => parse_device_monitor(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => {
            tracing::info!(%e, "no GStreamer device monitor: only the default camera");
            Vec::new()
        }
    }
}

/// The cameras in `gst-device-monitor-1.0`'s listing: each device's `name :` line and the source
/// part of its `gst-launch-1.0 ... ! ...` line.
pub fn parse_device_monitor(text: &str) -> Vec<SystemCamera> {
    let mut cameras = Vec::new();
    let mut name: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with("Device found") {
            name = None;
        } else if let Some(n) = line
            .strip_prefix("name")
            .map(str::trim_start)
            .and_then(|r| r.strip_prefix(':'))
        {
            name.get_or_insert_with(|| n.trim().to_owned());
        } else if let Some(launch) = line.strip_prefix("gst-launch-1.0 ") {
            let source = split_launch(launch.split(" ! ").next().unwrap_or_default());
            if let Some(name) = name.take().filter(|_| !source.is_empty()) {
                cameras.push(SystemCamera { name, source });
            }
        }
    }
    cameras
}

/// A launch line's words: split at spaces outside double quotes, quotes and escapes kept as
/// `gst-launch-1.0` reads them.
fn split_launch(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in s.chars() {
        if escaped {
            word.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' => {
                word.push(c);
                escaped = true;
            }
            '"' => {
                word.push(c);
                quoted = !quoted;
            }
            ' ' if !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            _ => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_another_app_holds_is_reported_as_busy() {
        let busy = "ERROR: from element /GstPipeline:pipeline0/GstV4l2Src:v4l2src0: Device '/dev/video0' is busy".to_owned();
        let portal = "ERROR: from element /GstPipeline:pipeline0/GstPipeWireSrc:pipewiresrc0: stream error: target not found".to_owned();
        assert_eq!(reported_failure(&[busy.clone(), portal.clone()]), busy);
        assert_eq!(reported_failure(std::slice::from_ref(&portal)), portal);
        assert_eq!(reported_failure(&[]), "");
    }

    #[test]
    fn the_device_monitor_listing_gives_each_camera_and_its_source() {
        let text = r#"Probing devices...


Device found:

	name  : Integrated Camera
	class : Video/Source
	caps  : video/x-raw, format=NV12, width=1280, height=720, framerate=30/1
	properties:
		device.api = mediafoundation
		device.path = "\\?\usb#vid_04f2&pid_b6d9&mi_00#6&1a2b3c4d&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global"
	gst-launch-1.0 mfvideosrc device-path="\\\\\?\\usb\#vid_04f2\&pid_b6d9\&mi_00\#6\&1a2b3c4d\&0\&0000\#\{e5323777-f976-4f5b-9b55-b94699c46e44\}\\global" ! ...

Device found:

	name  : USB Camera
	class : Video/Source
	caps  : video/x-raw
	gst-launch-1.0 avfvideosrc device-index=1 ! ...
"#;
        let cams = parse_device_monitor(text);
        assert_eq!(cams.len(), 2);
        assert_eq!(cams[0].name, "Integrated Camera");
        assert_eq!(cams[0].source[0], "mfvideosrc");
        assert_eq!(cams[0].source.len(), 2, "the quoted path is one word");
        assert!(cams[0].source[1].starts_with("device-path=\""));
        assert_eq!(cams[1].name, "USB Camera");
        assert_eq!(cams[1].source, ["avfvideosrc", "device-index=1"]);
        assert!(parse_device_monitor("Probing devices...\n").is_empty());
    }

    #[test]
    fn a_call_captures_the_camera_at_720p30_and_a_clip_at_the_small_size() {
        let s = CameraSettings::call();
        assert_eq!((s.size, s.fps), ((1280, 720), 30));
        let args = gstreamer_args(&CameraSource::V4l2("/dev/video0".into()), s.size, s.fps);
        assert!(
            args.iter()
                .any(|a| a.contains("width=1280,height=720,framerate=30/1"))
        );
        let clip = CameraSettings::default();
        assert_eq!((clip.size, clip.fps), ((640, 360), 15));
    }

    #[test]
    fn a_listed_camera_is_read_with_its_own_source() {
        let source = CameraSource::Device(vec!["avfvideosrc".into(), "device-index=1".into()]);
        let args = gstreamer_args(&source, (640, 360), 15);
        assert_eq!(args[..3], ["-q", "avfvideosrc", "device-index=1"]);
        assert_eq!(args[3], "!");
        assert!(args.contains(&"decodebin".to_owned()));
    }

    #[test]
    fn the_portal_pipeline_reads_fd_0_and_names_the_camera_node() {
        let args = gstreamer_args(&CameraSource::Portal(Some(3014)), (640, 360), 15);
        assert_eq!(
            args[..4],
            ["-q", "pipewiresrc", "fd=0", "target-object=3014"]
        );
        assert!(!args.iter().any(|a| a.starts_with("path=")));
        assert!(
            args.iter()
                .any(|a| a.contains("width=640,height=360,framerate=15/1"))
        );
        assert_eq!(args.last().map(String::as_str), Some("sync=false"));
    }

    #[test]
    fn the_portal_pipeline_names_no_node_without_a_target() {
        let args = gstreamer_args(&CameraSource::Portal(None), (640, 360), 15);
        assert_eq!(
            args[..4],
            ["-q", "pipewiresrc", "fd=0", "do-timestamp=true"]
        );
        assert!(!args.iter().any(|a| a.contains("target-object")));
    }

    /// A trimmed `pw-dump`: an audio sink, a plain video source, the laptop's camera and a USB
    /// camera, with made-up serials.
    const PW_DUMP: &str = r#"[
      {"id": 1, "type": "PipeWire:Interface:Core", "info": {"props": {}}},
      {"id": 40, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Audio/Sink", "object.serial": 2001, "node.description": "Speakers"}}},
      {"id": 59, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Video/Source", "object.serial": 3020,
        "node.description": "Capture card"}}},
      {"id": 60, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Video/Source", "media.role": "Camera", "object.serial": 3014,
        "node.description": "Integrated Camera (V4L2)",
        "api.v4l2.path": "/dev/video0", "object.path": "v4l2:/dev/video0"}}},
      {"id": 62, "type": "PipeWire:Interface:Node", "info": {"props": {
        "media.class": "Video/Source", "media.role": "Camera", "object.serial": "3030",
        "node.description": "USB Camera (V4L2)", "object.path": "v4l2:/dev/video2"}}}
    ]"#;

    #[test]
    fn the_camera_node_is_the_one_with_role_camera() {
        assert_eq!(pipewire_camera_target(PW_DUMP, None), Some(3014));
    }

    #[test]
    fn the_chosen_devices_node_is_preferred() {
        assert_eq!(
            pipewire_camera_target(PW_DUMP, Some("/dev/video2")),
            Some(3030),
            "matched by object.path, with a string serial"
        );
        assert_eq!(
            pipewire_camera_target(PW_DUMP, Some("/dev/video0")),
            Some(3014)
        );
        assert_eq!(
            pipewire_camera_target(PW_DUMP, Some("/dev/video9")),
            Some(3014),
            "an unknown device falls back to the Camera node"
        );
    }

    #[test]
    fn a_video_source_without_the_camera_role_is_the_last_resort() {
        let dump = r#"[{"type": "PipeWire:Interface:Node", "info": {"props": {
            "media.class": "Video/Source", "object.serial": 7}}}]"#;
        assert_eq!(pipewire_camera_target(dump, None), Some(7));
    }

    #[test]
    fn no_camera_node_or_no_json_names_no_target() {
        let dump = r#"[{"type": "PipeWire:Interface:Node", "info": {"props": {
            "media.class": "Audio/Source", "object.serial": 9}}}]"#;
        assert_eq!(pipewire_camera_target(dump, None), None);
        assert_eq!(pipewire_camera_target("[]", Some("/dev/video0")), None);
        assert_eq!(pipewire_camera_target("pw-dump: not found", None), None);
    }

    #[test]
    fn outside_a_flatpak_v4l2_comes_first_and_the_portal_last() {
        let v4l2 = |d: &str| CameraSource::V4l2(d.into());
        assert_eq!(
            camera_sources(false, Some("/dev/video2"), Some("/dev/video0"), true),
            [
                v4l2("/dev/video2"),
                v4l2("/dev/video0"),
                CameraSource::Portal(None)
            ],
            "the chosen device, then the first one found"
        );
        assert_eq!(
            camera_sources(false, Some("/dev/video0"), Some("/dev/video0"), true),
            [v4l2("/dev/video0"), CameraSource::Portal(None)],
            "a device is not tried twice"
        );
        assert_eq!(
            camera_sources(false, None, Some("/dev/video1"), true),
            [v4l2("/dev/video1"), CameraSource::Portal(None)],
            "no choice: the first one found"
        );
        assert_eq!(
            camera_sources(false, None, None, true),
            [v4l2("/dev/video0"), CameraSource::Portal(None)],
            "nothing found: /dev/video0"
        );
    }

    #[test]
    fn without_the_portals_grant_there_is_no_portal_source() {
        assert_eq!(
            camera_sources(false, None, None, false),
            [CameraSource::V4l2("/dev/video0".into())]
        );
        assert_eq!(
            camera_sources(true, None, Some("/dev/video3"), false),
            [CameraSource::V4l2("/dev/video3".into())]
        );
    }

    #[test]
    fn in_a_flatpak_the_portal_is_the_source() {
        assert_eq!(
            camera_sources(true, Some("/dev/video2"), Some("/dev/video0"), true),
            [CameraSource::Portal(None)]
        );
    }

    #[test]
    fn the_v4l2_pipeline_names_the_device_and_decodes_mjpeg() {
        let args = gstreamer_args(&CameraSource::V4l2("/dev/video2".into()), (320, 180), 10);
        assert_eq!(args[1..3], ["v4l2src", "device=/dev/video2"]);
        assert!(args.contains(&"decodebin".to_owned()));
    }

    #[test]
    fn the_system_camera_uses_the_platform_source() {
        let args = gstreamer_args(&CameraSource::System, (640, 360), 15);
        let source = if cfg!(windows) {
            "mfvideosrc"
        } else if cfg!(target_os = "macos") {
            "avfvideosrc"
        } else {
            "autovideosrc"
        };
        assert_eq!(args[..2], ["-q", source]);
        assert!(args.contains(&"decodebin".to_owned()));
    }

    #[test]
    fn a_camera_with_mjpg_720p_is_asked_for_it_at_30_frames() {
        let any = [(640, 480), (1280, 720), (1920, 1080)];
        let yuyv = [(640, 360), (1280, 720)];
        let caps = choose_device_caps([("YUYV", &yuyv[..]), ("MJPG", &any[..])]).unwrap();
        assert_eq!(
            caps,
            DeviceCaps {
                mjpeg: true,
                size: (1280, 720),
                fps: (30, 30)
            }
        );
        assert_eq!(
            caps.to_gst(),
            "image/jpeg,width=1280,height=720,framerate=30/1"
        );
    }

    #[test]
    fn without_mjpg_720p_the_best_16_9_yuyv_is_asked_for_at_15_or_more() {
        let yuyv = [(640, 480), (640, 360), (960, 540), (1920, 1080), (320, 240)];
        let mjpg_small = [(640, 480)];
        let caps = choose_device_caps([("MJPG", &mjpg_small[..]), ("YUYV", &yuyv[..])]).unwrap();
        assert!(!caps.mjpeg);
        assert_eq!(caps.size, (960, 540), "16:9, up to 1280 wide, the largest");
        assert_eq!(caps.fps, (15, 30));
        assert_eq!(
            caps.to_gst(),
            "video/x-raw,format=YUY2,width=960,height=540,framerate=(fraction)[15/1,30/1]"
        );
    }

    #[test]
    fn a_camera_with_no_usable_format_is_left_to_negotiate() {
        let four_three = [(640, 480), (320, 240)];
        assert_eq!(choose_device_caps([("YUYV", &four_three[..])]), None);
        assert_eq!(choose_device_caps([("GREY", &[(640, 360)][..])]), None);
        assert_eq!(choose_device_caps([]), None);
    }

    #[test]
    fn a_picture_is_cropped_to_16_9_and_never_given_borders() {
        let target = (1280, 720);
        assert_eq!(crop_to((1920, 1080), target), (0, 0, 0, 0));
        assert_eq!(
            crop_to((640, 480), target),
            (0, 60, 0, 60),
            "4:3: top and bottom"
        );
        assert_eq!(crop_to((1280, 960), target), (0, 120, 0, 120));
        assert_eq!(
            crop_to((2560, 1080), target),
            (320, 0, 320, 0),
            "ultra-wide: the sides"
        );
        let (l, t, r, b) = crop_to((641, 481), target);
        assert!([l, t, r, b].iter().all(|v| v % 2 == 0), "even crops only");
        assert_eq!(crop_to((0, 0), target), (0, 0, 0, 0));
    }

    fn mjpg_720() -> DeviceCaps {
        DeviceCaps {
            mjpeg: true,
            size: (1280, 720),
            fps: (30, 30),
        }
    }

    #[test]
    fn the_v4l2_pipeline_asks_the_device_for_the_chosen_caps_and_crops_by_its_size() {
        let source = CameraSource::V4l2("/dev/video2".into());
        let mjpg = DeviceCaps {
            mjpeg: true,
            size: (1280, 720),
            fps: (30, 30),
        };
        let args = gstreamer_args_with(&source, (1280, 720), 30, Some(&mjpg), false);
        assert_eq!(
            args[1..5],
            [
                "v4l2src",
                "device=/dev/video2",
                "!",
                "image/jpeg,width=1280,height=720,framerate=30/1"
            ]
        );
        assert!(!args.iter().any(|a| a.starts_with("videocrop")));
        assert!(!args.contains(&"add-borders=true".to_owned()));

        let four_three = DeviceCaps {
            mjpeg: false,
            size: (640, 480),
            fps: (15, 30),
        };
        let args = gstreamer_args_with(&source, (1280, 720), 30, Some(&four_three), false);
        let at = args.iter().position(|a| a == "videocrop").unwrap();
        assert_eq!(
            args[at + 1..at + 5],
            ["left=0", "top=60", "right=0", "bottom=60"]
        );
        assert!(!args.contains(&"add-borders=true".to_owned()));
        assert!(
            args.iter()
                .any(|a| a.contains("framerate=(fraction)[1/1,30/1],pixel-aspect-ratio=1/1")),
            "a camera that may only manage 15 is not forced to 30"
        );
        let args = gstreamer_args_with(&source, (1280, 720), 30, Some(&mjpg_720()), false);
        assert!(
            args.iter()
                .any(|a| a.contains("framerate=30/1,pixel-aspect-ratio=1/1"))
        );
    }

    #[test]
    fn a_device_left_to_negotiate_is_cropped_by_aspect_and_borders_are_the_last_resort() {
        let source = CameraSource::Portal(Some(5));
        let args = gstreamer_args(&source, (1280, 720), 30);
        assert!(args.contains(&"aspectratiocrop".to_owned()));
        assert!(args.contains(&"aspect-ratio=16/9".to_owned()));
        assert!(!args.contains(&"add-borders=true".to_owned()));
        let args = gstreamer_args_with(&source, (1280, 720), 30, None, true);
        assert!(!args.contains(&"aspectratiocrop".to_owned()));
        assert!(args.contains(&"add-borders=true".to_owned()));
        // Device caps only mean something for a V4L2 source.
        let mjpg = DeviceCaps {
            mjpeg: true,
            size: (1280, 720),
            fps: (30, 30),
        };
        let args = gstreamer_args_with(&source, (1280, 720), 30, Some(&mjpg), false);
        assert!(!args.iter().any(|a| a.starts_with("image/jpeg")));
    }

    #[test]
    fn the_pipelines_are_tried_in_order_and_borders_only_for_a_missing_element() {
        let mjpg = DeviceCaps {
            mjpeg: true,
            size: (1280, 720),
            fps: (30, 30),
        };
        let with = plans(Some(mjpg.clone()));
        assert_eq!(with.len(), 3);
        assert_eq!(with[0], (Some(mjpg), false));
        assert_eq!(with[1], (None, false));
        assert_eq!(with[2], (None, true));
        assert_eq!(plans(None).len(), 2);
        let busy = "Device '/dev/video0' is busy";
        let not_negotiated = "ERROR: streaming stopped, reason not-negotiated (-4)";
        let no_element = "WARNING: erroneous pipeline: no element \"aspectratiocrop\"";
        assert!(try_next_plan(&with[1], not_negotiated));
        assert!(
            !try_next_plan(&with[1], busy),
            "a busy camera is not asked again"
        );
        assert!(!try_next_plan(&with[2], not_negotiated));
        assert!(try_next_plan(&with[2], no_element));
    }

    #[test]
    fn a_busy_or_refused_camera_is_told_from_any_systems_words() {
        for busy in [
            "ERROR: from element /GstPipeline:pipeline0/GstV4l2Src:v4l2src0: Device '/dev/video0' is busy",
            "Device or resource busy",
            "Failed to start capture: device is in use by another application",
        ] {
            assert!(is_busy(busy), "{busy}");
            assert!(!is_not_allowed(busy), "{busy}");
        }
        for refused in [
            "ERROR: from element /GstPipeline:pipeline0/GstAVFVideoSrc:avfvideosrc0: Device wasn't opened. Authorization status: 2",
            "Not authorized to capture video",
            "camera access refused: cancelled",
            "Access is denied.",
        ] {
            assert!(is_not_allowed(refused), "{refused}");
            assert!(!is_busy(refused), "{refused}");
        }
        assert!(!is_busy("stream error: target not found"));
        assert!(!is_not_allowed("stream error: target not found"));
    }

    #[tokio::test]
    async fn a_busy_camera_is_tried_again_three_times_and_nothing_else_is() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let busy = || Error::Media("camera did not start: Device '/dev/video0' is busy".into());
        let tries = AtomicU32::new(0);
        let r: Result<u32> = retry_busy(
            || async {
                match tries.fetch_add(1, Ordering::SeqCst) {
                    0..=1 => Err(busy()),
                    n => Ok(n),
                }
            },
            Duration::from_millis(1),
        )
        .await;
        assert_eq!(r.unwrap(), 2, "free on the third try");

        let tries = AtomicU32::new(0);
        let r: Result<()> = retry_busy(
            || async {
                tries.fetch_add(1, Ordering::SeqCst);
                Err(busy())
            },
            Duration::from_millis(1),
        )
        .await;
        assert!(r.is_err());
        assert_eq!(tries.load(Ordering::SeqCst), 1 + BUSY_RETRIES);

        let tries = AtomicU32::new(0);
        let r: Result<()> = retry_busy(
            || async {
                tries.fetch_add(1, Ordering::SeqCst);
                Err(Error::Media("stream error: target not found".into()))
            },
            Duration::from_millis(1),
        )
        .await;
        assert!(r.is_err());
        assert_eq!(
            tries.load(Ordering::SeqCst),
            1,
            "another failure is not retried"
        );
        assert_eq!(BUSY_WAIT, Duration::from_millis(300));
    }
}
