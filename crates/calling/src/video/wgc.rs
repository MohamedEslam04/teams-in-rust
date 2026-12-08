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
use windows::core::{Interface, factory};

use super::share_rules::Target;
use super::win_capture::{Grab, Grabber};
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

/// A running Windows Graphics Capture of one window or monitor.
pub(crate) struct Wgc {
    target: Target,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    d3d: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// Kept for the session's life.
    _item: GraphicsCaptureItem,
    pool_size: SizeInt32,
    /// The CPU-readable copy of the last frame, and its size.
    staging: Option<(ID3D11Texture2D, (u32, u32))>,
    pixels: Vec<u8>,
    size: (u32, u32),
    origin: (i32, i32),
}

impl Wgc {
    /// Starts capturing `target`: a window, or a monitor (0, or one that is gone: the primary).
    pub(crate) fn open(target: Target) -> Result<Wgc, String> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err("not supported on this Windows".into());
        }
        let (device, context) = d3d_device()?;
        let dxgi: IDXGIDevice = device.cast().map_err(err("IDXGIDevice"))?;
        // SAFETY: a valid DXGI device of the device just made.
        let d3d: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .and_then(|i| i.cast())
            .map_err(err("CreateDirect3D11DeviceFromDXGIDevice"))?;
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(err("GraphicsCaptureItem"))?;
        let (item, origin) = match target {
            Target::Window(id) => {
                if !win_sources::alive(id) {
                    return Err("the window was closed".into());
                }
                let origin = win_sources::window_frame(id).map_or((0, 0), |f| f.0);
                // SAFETY: a window handle that was alive a moment ago; a closed one fails.
                let item: GraphicsCaptureItem =
                    unsafe { interop.CreateForWindow(win_sources::hwnd(id)) }
                        .map_err(err("CreateForWindow"))?;
                (item, origin)
            }
            Target::Screen(id) => {
                let m = win_sources::find_monitor(id, None)
                    .or_else(win_sources::primary)
                    .ok_or("no screen found")?;
                // SAFETY: a monitor handle Windows just listed; an unplugged one fails.
                let item: GraphicsCaptureItem =
                    unsafe { interop.CreateForMonitor(win_sources::hmonitor(m.handle)) }
                        .map_err(err("CreateForMonitor"))?;
                (item, m.origin)
            }
        };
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
        session.StartCapture().map_err(err("StartCapture"))?;
        Ok(Wgc {
            target,
            device,
            context,
            d3d,
            pool,
            session,
            _item: item,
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
        if let Target::Window(id) = self.target {
            if !win_sources::alive(id) {
                return Ok(Grab::Closed);
            }
            if win_sources::minimized(id) {
                return Ok(Grab::Same);
            }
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
        if let Target::Window(id) = self.target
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

    /// A new device, pool and session: what a lost device needs. The last picture is kept.
    fn reopen(&mut self) -> Result<(), String> {
        let fresh = Wgc::open(self.target)?;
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

    fn supported() -> bool {
        let yes = GraphicsCaptureSession::IsSupported().unwrap_or(false);
        if !yes {
            eprintln!("Windows Graphics Capture is not supported on this runner: skipped");
        }
        yes
    }

    #[test]
    fn the_main_screen_is_read() {
        if !supported() {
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

    #[test]
    fn a_window_is_read_until_it_is_closed() {
        if !supported() {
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
