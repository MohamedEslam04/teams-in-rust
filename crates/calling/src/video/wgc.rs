//! Windows: a window or a monitor read with Windows Graphics Capture (Windows 10 1903 and
//! later), through Direct3D 11. It reads a window even while other windows cover it, so it is the
//! first way tried for a window, and the second for a screen (`super::share_rules::methods`).
//!
//! A free-threaded frame pool (no dispatcher queue needed) holds two frames; each read takes the
//! newest one waiting, copies it into a CPU-readable staging texture and from there into BGRA
//! rows. Nothing new waiting is [`Grab::Same`]: the capture thread sends the last frame again. A
//! window resized during the share gets a pool of its new size. The yellow border Windows draws
//! around what is captured is turned off where Windows allows it (Windows 11); elsewhere the
//! call fails and the border stays. A lost graphics device (driver update, GPU reset) fails the
//! reads, and the capture thread opens the whole capture again.
//!
//! UNVERIFIED on a real Windows machine: CI's windows-latest runner reads frames in the tests,
//! on whatever graphics device it has (the software one, WARP, when there is no GPU).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{IInspectable, Interface, factory};

use super::screencast::CaptureNotice;
use super::share_rules::Target;
use super::win_capture::{Grab, Grabber, pump_messages};
use super::win_sources;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// Frames the pool holds.
const BUFFERS: i32 = 2;

fn err(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// A Direct3D 11 device that can share textures with the capture: the graphics card's, else
/// Windows' software one (a machine or a CI runner with no GPU).
fn d3d_device() -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let mut last = String::from("no Direct3D 11 device");
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: out pointers to locals; no adapter (the default one for the driver type).
        let made = unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        match (made, device, context) {
            (Ok(()), Some(d), Some(c)) => return Ok((d, c)),
            (Err(e), _, _) => last = format!("D3D11CreateDevice: {e}"),
            _ => last = "D3D11CreateDevice gave no device".into(),
        }
    }
    Err(last)
}

/// What a capture reads, and how it learns that it went away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    /// A screen or window of the app's own list: a window is checked with `IsWindow`.
    Target(Target),
    /// What Windows' own share picker handed back: its `Closed` event says it went away, and so
    /// does `IsWindow` of the window found for it (`win_sources::window_for_item`), if any: a
    /// second sign that does not depend on the event reaching us.
    Picked { window: Option<u64> },
}

/// A running Windows Graphics Capture of one window or monitor.
pub(crate) struct Wgc {
    of: Of,
    item: GraphicsCaptureItem,
    /// Set by the item's `Closed` event (a picked item), and its registration.
    closed: Arc<AtomicBool>,
    closed_token: Option<i64>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    d3d: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    pool_size: SizeInt32,
    /// The CPU-readable copy of the last frame, and its size.
    staging: Option<(ID3D11Texture2D, (u32, u32))>,
    pixels: Vec<u8>,
    size: (u32, u32),
    origin: (i32, i32),
}

fn supported() -> Result<(), String> {
    if GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        Ok(())
    } else {
        Err("not supported on this Windows".into())
    }
}

/// The capture item for `target` (a window, or a monitor: 0, or one that is gone, is the
/// primary one) and its top-left corner on the virtual desktop.
pub(crate) fn item_for(target: Target) -> Result<(GraphicsCaptureItem, (i32, i32)), String> {
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(err("GraphicsCaptureItem"))?;
    match target {
        Target::Window(id) => {
            if !win_sources::alive(id) {
                return Err("the window was closed".into());
            }
            let origin = win_sources::window_frame(id).map_or((0, 0), |f| f.0);
            // SAFETY: a window handle that was alive a moment ago; a closed one fails.
            let item: GraphicsCaptureItem =
                unsafe { interop.CreateForWindow(win_sources::hwnd(id)) }
                    .map_err(err("CreateForWindow"))?;
            Ok((item, origin))
        }
        Target::Screen(id) => {
            let m = win_sources::find_monitor(id, None)
                .or_else(win_sources::primary)
                .ok_or("no screen found")?;
            // SAFETY: a monitor handle Windows just listed; an unplugged one fails.
            let item: GraphicsCaptureItem =
                unsafe { interop.CreateForMonitor(win_sources::hmonitor(m.handle)) }
                    .map_err(err("CreateForMonitor"))?;
            Ok((item, m.origin))
        }
    }
}

impl Wgc {
    /// Starts capturing `target` of the app's own list.
    pub(crate) fn open(target: Target) -> Result<Wgc, String> {
        supported()?;
        let (item, origin) = item_for(target)?;
        Wgc::start(Of::Target(target), item, origin)
    }

    /// Starts capturing what Windows' own share picker handed back. Its `Closed` event comes
    /// through the message queue of the thread the item was made on: that thread must read it
    /// (`win_capture::pump_messages`).
    pub(crate) fn open_picked(item: GraphicsCaptureItem) -> Result<Wgc, String> {
        supported()?;
        let size = item.Size().map_err(err("Size"))?;
        let name = item
            .DisplayName()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let window = win_sources::window_for_item(
            &name,
            (size.Width.max(0) as u32, size.Height.max(0) as u32),
        );
        // Whether it is a window, never its name: titles stay out of the logs.
        tracing::info!(window_found = window.is_some(), "capturing what was picked");
        let origin = window
            .and_then(win_sources::window_frame)
            .map_or((0, 0), |f| f.0);
        Wgc::start(Of::Picked { window }, item, origin)
    }

    fn start(of: Of, item: GraphicsCaptureItem, origin: (i32, i32)) -> Result<Wgc, String> {
        let (device, context) = d3d_device()?;
        let dxgi: IDXGIDevice = device.cast().map_err(err("IDXGIDevice"))?;
        // SAFETY: a valid DXGI device of the device just made.
        let d3d: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .and_then(|i| i.cast())
            .map_err(err("CreateDirect3D11DeviceFromDXGIDevice"))?;
        let pool_size = item.Size().map_err(err("Size"))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, FORMAT, BUFFERS, pool_size)
            .map_err(err("CreateFreeThreaded"))?;
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(err("CreateCaptureSession"))?;
        // Windows 11: no yellow border around what is shared. Older Windows has no such switch
        // (the call fails) and always draws it.
        if let Err(e) = session.SetIsBorderRequired(false) {
            tracing::debug!(%e, "the capture border stays");
        }
        // The pointer in the picture (on by default; the switch is Windows 10 2004 and later).
        let _ = session.SetIsCursorCaptureEnabled(true);
        let closed = Arc::new(AtomicBool::new(false));
        // A picked item has no handle to check: Windows says when it goes away.
        let closed_token = match of {
            Of::Picked { .. } => {
                let flag = closed.clone();
                let handler =
                    TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                        flag.store(true, Ordering::Relaxed);
                        Ok(())
                    });
                Some(item.Closed(&handler).map_err(err("Closed"))?)
            }
            Of::Target(_) => None,
        };
        session.StartCapture().map_err(err("StartCapture"))?;
        Ok(Wgc {
            of,
            item,
            closed,
            closed_token,
            device,
            context,
            d3d,
            pool,
            session,
            pool_size,
            staging: None,
            pixels: Vec::new(),
            size: (0, 0),
            origin,
        })
    }

    /// A staging texture for frames described by `desc`, made once per size.
    fn staging_for(&mut self, desc: &D3D11_TEXTURE2D_DESC) -> Result<ID3D11Texture2D, String> {
        let size = (desc.Width, desc.Height);
        if let Some((t, s)) = &self.staging
            && *s == size
        {
            return Ok(t.clone());
        }
        let wanted = D3D11_TEXTURE2D_DESC {
            MipLevels: 1,
            ArraySize: 1,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..*desc
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        // SAFETY: a description and an out pointer to a local.
        unsafe {
            self.device
                .CreateTexture2D(&wanted, None, Some(&mut texture))
        }
        .map_err(err("CreateTexture2D"))?;
        let texture = texture.ok_or("CreateTexture2D gave no texture")?;
        self.staging = Some((texture.clone(), size));
        Ok(texture)
    }
}

impl Grabber for Wgc {
    fn grab(&mut self) -> Result<Grab, String> {
        match self.of {
            Of::Target(Target::Window(id)) => {
                if !win_sources::alive(id) {
                    return Ok(Grab::Closed);
                }
                if win_sources::minimized(id) {
                    return Ok(Grab::Same);
                }
            }
            Of::Picked { window } => {
                pump_messages();
                if self.closed.load(Ordering::Relaxed)
                    || window.is_some_and(|id| !win_sources::alive(id))
                {
                    return Ok(Grab::Closed);
                }
                // Minimized, it sends no frames: the last one goes again.
                if window.is_some_and(win_sources::minimized) {
                    return Ok(Grab::Same);
                }
            }
            Of::Target(Target::Screen(_)) => {}
        }
        // The newest frame: older ones still waiting are skipped.
        let mut newest = None;
        loop {
            match self.pool.TryGetNextFrame() {
                Ok(f) => {
                    if let Some(old) = newest.replace(f) {
                        let _ = old.Close();
                    }
                }
                // No frame waiting comes back as an empty (null) answer.
                Err(e) if e.code().is_ok() => break,
                Err(e) => return Err(format!("TryGetNextFrame: {e}")),
            }
        }
        let Some(frame) = newest else {
            return Ok(Grab::Same);
        };
        let content = frame.ContentSize().map_err(err("ContentSize"))?;
        // SAFETY: the frame's surface is a Direct3D 11 texture of the pool's device.
        let texture: ID3D11Texture2D = frame
            .Surface()
            .and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>())
            .and_then(|a| unsafe { a.GetInterface() })
            .map_err(err("frame surface"))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: writes the description into a local.
        unsafe { texture.GetDesc(&mut desc) };
        let staging = self.staging_for(&desc)?;
        // The picture inside the texture: a resized window's frame is still the old size.
        let w = (content.Width.max(1) as u32).min(desc.Width);
        let h = (content.Height.max(1) as u32).min(desc.Height);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures belong to `device`, have the same size and format, and the
        // mapping is read within its `RowPitch` x `h` bytes, then unmapped.
        unsafe {
            self.context.CopyResource(&staging, &texture);
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(err("Map"))?;
            let pitch = mapped.RowPitch as usize;
            let row = w as usize * 4;
            self.pixels.clear();
            self.pixels.reserve(row * h as usize);
            for y in 0..h as usize {
                let src = std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(y * pitch), row);
                self.pixels.extend_from_slice(src);
            }
            self.context.Unmap(&staging, 0);
        }
        let _ = frame.Close();
        self.size = (w, h);
        if let Of::Target(Target::Window(id)) | Of::Picked { window: Some(id) } = self.of
            && let Some(f) = win_sources::window_frame(id)
        {
            self.origin = f.0;
        }
        // A window resized: the pool follows, the next frames come at its new size.
        if content != self.pool_size && content.Width > 0 && content.Height > 0 {
            self.pool
                .Recreate(&self.d3d, FORMAT, BUFFERS, content)
                .map_err(err("Recreate"))?;
            self.pool_size = content;
        }
        Ok(Grab::New)
    }

    fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn origin(&self) -> (i32, i32) {
        self.origin
    }

    fn closed_notice(&self) -> CaptureNotice {
        match self.of {
            Of::Picked { .. } => CaptureNotice::SourceClosed,
            Of::Target(_) => CaptureNotice::WindowClosed,
        }
    }

    /// A new device, pool and session: what a lost device needs. The last picture is kept.
    fn reopen(&mut self) -> Result<(), String> {
        let fresh = match self.of {
            Of::Target(target) => Wgc::open(target)?,
            Of::Picked { window } => {
                if self.closed.load(Ordering::Relaxed)
                    || window.is_some_and(|id| !win_sources::alive(id))
                {
                    return Err("what was picked went away".into());
                }
                Wgc::start(self.of, self.item.clone(), self.origin)?
            }
        };
        let pixels = std::mem::take(&mut self.pixels);
        let size = self.size;
        *self = fresh;
        self.pixels = pixels;
        self.size = size;
        Ok(())
    }
}

impl Drop for Wgc {
    fn drop(&mut self) {
        if let Some(token) = self.closed_token.take() {
            let _ = self.item.RemoveClosed(token);
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::super::win_sources::test_window::TestWindow;
    use super::*;

    /// Reads `g` until a picture comes (a capture's first frame takes a moment).
    fn first_picture(g: &mut Wgc) -> Grab {
        for _ in 0..100 {
            match g.grab().expect("a read") {
                Grab::Same => std::thread::sleep(std::time::Duration::from_millis(20)),
                other => return other,
            }
        }
        Grab::Same
    }

    fn runner_supports_it() -> bool {
        let yes = GraphicsCaptureSession::IsSupported().unwrap_or(false);
        if !yes {
            eprintln!("Windows Graphics Capture is not supported on this runner: skipped");
        }
        yes
    }

    #[test]
    fn the_main_screen_is_read() {
        if !runner_supports_it() {
            return;
        }
        let mut g = Wgc::open(Target::Screen(0)).expect("the capture opens");
        assert_eq!(first_picture(&mut g), Grab::New);
        let (w, h) = g.size();
        assert!(w > 0 && h > 0);
        assert_eq!(g.pixels().len(), w as usize * h as usize * 4);
        g.reopen().expect("opened again");
        assert_eq!(g.size(), (w, h), "the last picture is kept");
    }

    /// What the system picker hands back is an item like these: a screen's is read the same way.
    #[test]
    fn a_picked_screen_is_read() {
        if !runner_supports_it() {
            return;
        }
        let (item, _) = item_for(Target::Screen(0)).expect("an item for the main screen");
        let mut g = Wgc::open_picked(item).expect("the capture opens");
        assert_eq!(first_picture(&mut g), Grab::New);
        assert!(g.size().0 > 0 && g.size().1 > 0);
        assert_eq!(g.closed_notice(), CaptureNotice::SourceClosed);
        g.reopen().expect("opened again from the same item");
        assert_eq!(first_picture(&mut g), Grab::New);
    }

    /// A picked window has no handle to check: its item's `Closed` event ends the capture.
    #[test]
    fn a_picked_window_is_read_until_its_item_says_it_closed() {
        if !runner_supports_it() {
            return;
        }
        let mut window = TestWindow::open();
        let (item, _) = item_for(Target::Window(window.id)).expect("an item for the window");
        let mut g = Wgc::open_picked(item).expect("the capture opens");
        assert_eq!(first_picture(&mut g), Grab::New);
        // The item was made on this thread, which reads its messages in `grab`: the window was
        // found for it too.
        assert!(matches!(g.of, Of::Picked { window: Some(id) } if id == window.id));
        window.close();
        let mut closed = false;
        for _ in 0..100 {
            if g.grab() == Ok(Grab::Closed) {
                closed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(closed, "the share saw the window close");
        // Whether Windows' own `Closed` event came too, with this thread reading its messages
        // (the window's handle said so in any case).
        eprintln!(
            "the item's Closed event came: {}",
            g.closed.load(Ordering::Relaxed)
        );
        assert!(g.reopen().is_err());
    }

    #[test]
    fn a_window_is_read_until_it_is_closed() {
        if !runner_supports_it() {
            return;
        }
        let mut window = TestWindow::open();
        let mut g = Wgc::open(Target::Window(window.id)).expect("the capture opens");
        assert_eq!(first_picture(&mut g), Grab::New);
        let (w, h) = g.size();
        assert!(w > 100 && h > 100, "{w}x{h}");
        window.close();
        assert_eq!(g.grab(), Ok(Grab::Closed));
        assert!(Wgc::open(Target::Window(window.id)).is_err());
    }
}
