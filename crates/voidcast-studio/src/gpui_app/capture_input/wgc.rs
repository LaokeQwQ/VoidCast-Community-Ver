//! Windows Graphics Capture. Targets come exclusively from the foreground
//! system picker. No window enumeration, stored handle, hook or injection.
use super::{Feed, Issue, NO_FRAME, SIGNAL_LOST, Shape};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCapturePicker, GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice},
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
        },
        UI::Shell::IInitializeWithWindow,
    },
    core::{Error, Interface},
};

const UNAVAILABLE: Issue = Issue::translated(crate::msg::inputs::WINDOWS_GRAPHICS_CAPTURE_UNAVAILABLE_CHECK_OS);
const GPU_ERROR: Issue = Issue::translated(crate::msg::inputs::CAPTURE_TEXTURE_UNAVAILABLE_CHECK_D3D11_DEVICE);
const CLOSED: Issue = Issue::translated(crate::msg::inputs::SELECTED_WINDOW_CLOSED);
const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

pub(super) fn pick(
    window: &gpui::Window,
) -> Result<impl std::future::Future<Output = Result<Option<GraphicsCaptureItem>, Issue>>, Issue> {
    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        return Err(UNAVAILABLE);
    }
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window)
        .map_err(|_| UNAVAILABLE)?
        .as_raw()
    else {
        return Err(UNAVAILABLE);
    };
    let picker = GraphicsCapturePicker::new().map_err(|_| UNAVAILABLE)?;
    let owner: IInitializeWithWindow = picker.cast().map_err(|_| UNAVAILABLE)?;
    // SAFETY: the owning HWND belongs to this GPUI window on this same UI
    // thread. PickSingleItemAsync starts before we yield to its event loop.
    unsafe { owner.Initialize(HWND(raw.hwnd.get() as *mut _)) }.map_err(|_| UNAVAILABLE)?;
    let op = picker.PickSingleItemAsync().map_err(|_| UNAVAILABLE)?;
    Ok(async move {
        let selected = op.await;
        drop(picker);
        match selected {
            Ok(item) => Ok(Some(item)),
            // windows-rs represents successful null interface results this
            // way. User cancellation must not become a new capture request.
            Err(e) if e.code() == Error::empty().code() => Ok(None),
            Err(_) => Err(UNAVAILABLE),
        }
    })
}

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self, Issue> {
        // SAFETY: used only on a new capture worker. The guard is dropped
        // after its WinRT resources, on the same thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| UNAVAILABLE)?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn shape(size: SizeInt32) -> Result<Shape, Issue> {
    Shape::new(size.Width as u32, size.Height as u32)
}
struct Reader {
    dev: ID3D11Device,
    context: ID3D11DeviceContext,
    staging: Option<(Shape, ID3D11Texture2D)>,
}
struct Mapping<'a>(&'a ID3D11DeviceContext, &'a ID3D11Texture2D);
impl Drop for Mapping<'_> {
    fn drop(&mut self) {
        // SAFETY: one guard is created for each successful Map of subresource 0.
        unsafe { self.0.Unmap(self.1, 0) };
    }
}
impl Reader {
    fn new() -> Result<(Self, IDirect3DDevice), Issue> {
        let (mut dev, mut context) = (None, None);
        // SAFETY: valid out parameters, default adapter, no retained pointers.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut context),
            )
        }
        .map_err(|_| GPU_ERROR)?;
        let dev = dev.ok_or(GPU_ERROR)?;
        let context = context.ok_or(GPU_ERROR)?;
        let dxgi: IDXGIDevice = dev.cast().map_err(|_| GPU_ERROR)?;
        // SAFETY: DXGI and the WinRT surface pool share this D3D11 device.
        let device = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .and_then(|d| d.cast())
            .map_err(|_| GPU_ERROR)?;
        Ok((
            Self {
                dev,
                context,
                staging: None,
            },
            device,
        ))
    }
    fn read(
        &mut self,
        feed: &Feed,
        shape: Shape,
        texture: &ID3D11Texture2D,
    ) -> Result<Vec<u8>, Issue> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: GetDesc writes to the stack variable. Require exactly one
        // BGRA8 2-D image, never read undefined pixels beyond ContentSize.
        unsafe { texture.GetDesc(&mut desc) };
        if (desc.Width, desc.Height) != (shape.width, shape.height)
            || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
            || desc.SampleDesc.Count != 1
            || desc.SampleDesc.Quality != 0
            || desc.MipLevels != 1
            || desc.ArraySize != 1
        {
            return Err(GPU_ERROR);
        }
        if self.staging.as_ref().is_none_or(|(old, _)| *old != shape) {
            let spec = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                ..desc
            };
            let mut staging = None;
            // SAFETY: spec describes an uninitialized, CPU-readable staging
            // resource. The copy below populates it before the first Map.
            unsafe { self.dev.CreateTexture2D(&spec, None, Some(&mut staging)) }
                .map_err(|_| GPU_ERROR)?;
            self.staging = Some((shape, staging.ok_or(GPU_ERROR)?));
        }
        let staging = &self.staging.as_ref().ok_or(GPU_ERROR)?.1;
        let mut bytes = feed.buffer(shape);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: matching resource sizes and formats were checked above.
        // Only this worker accesses the immediate context and staging texture.
        unsafe {
            self.context.CopyResource(staging, texture);
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        }
        .map_err(|_| GPU_ERROR)?;
        let _mapped = Mapping(&self.context, staging);
        let pitch = mapped.RowPitch as usize;
        let row = shape.width as usize * 4;
        if mapped.pData.is_null()
            || pitch < row
            || pitch
                .checked_mul(shape.height as usize)
                .is_none_or(|n| n > isize::MAX as usize)
        {
            return Err(GPU_ERROR);
        }
        for (i, dst) in bytes.chunks_exact_mut(row).enumerate() {
            // SAFETY: Map is still held. RowPitch may include padding;
            // construct only the visible slice of this row, not the padding.
            let src = unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(i * pitch), row)
            };
            dst.copy_from_slice(src);
        }
        Ok(bytes)
    }
}

struct Captured(Direct3D11CaptureFrame);
impl Drop for Captured {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}
impl Captured {
    fn texture(&self) -> Result<ID3D11Texture2D, Issue> {
        let access: IDirect3DDxgiInterfaceAccess = self
            .0
            .Surface()
            .and_then(|s| s.cast())
            .map_err(|_| GPU_ERROR)?;
        // SAFETY: ask only for the matching D3D11 texture interface, and
        // release it before closing its frame or recreating the frame pool.
        unsafe { access.GetInterface() }.map_err(|_| GPU_ERROR)
    }
}

fn newest(pool: &Direct3D11CaptureFramePool) -> Result<Option<Captured>, Issue> {
    let mut last = None;
    // Drain up to the configured two buffers, never chase a fast producer.
    for _ in 0..2 {
        match pool.TryGetNextFrame() {
            Ok(frame) => last = Some(Captured(frame)),
            Err(e) if e.code() == Error::empty().code() => break,
            Err(_) => return Err(SIGNAL_LOST),
        }
    }
    Ok(last)
}

pub(super) fn capture(item: GraphicsCaptureItem, feed: &Feed) -> Result<(), Issue> {
    let _apartment = Apartment::enter()?;
    capture_window(item, feed)
}
fn capture_window(item: GraphicsCaptureItem, feed: &Feed) -> Result<(), Issue> {
    if feed.stopped() {
        return Ok(());
    }
    let (mut reader, device) = Reader::new()?;
    let size = item.Size().map_err(|_| CLOSED)?;
    let mut current = shape(size)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, 2, size)
        .map_err(|_| UNAVAILABLE)?;
    let result = (|| {
        let session = pool.CreateCaptureSession(&item).map_err(|_| UNAVAILABLE)?;
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        let token = item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Ordering::Release);
            Ok(())
        }));
        let result = (|| {
            if token.is_err() {
                return Err(CLOSED);
            }
            // Keep the OS recording indicator. Older versions may not have
            // cursor/secondary-window settings; never override system consent.
            let _ = session.SetIsCursorCaptureEnabled(false);
            let _ = session.SetIncludeSecondaryWindows(false);
            if feed.stopped() {
                return Ok(());
            }
            session.StartCapture().map_err(|_| UNAVAILABLE)?;
            let start = Instant::now();
            let mut got_first = false;
            while !feed.stopped() {
                if closed.load(Ordering::Acquire) {
                    return Err(CLOSED);
                }
                if !got_first && start.elapsed() > Duration::from_secs(10) {
                    return Err(NO_FRAME);
                }
                let tick = Instant::now();
                // Check the current item even with no frames queued. A
                // compositor visual can change size without ever reporting
                // that size on the old pool's ContentSize.
                let size = item.Size().map_err(|_| CLOSED)?;
                if size.Width == 0 || size.Height == 0 {
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                }
                let next = shape(size)?;
                if next != current {
                    // Never hold a frame while recreating the pool.
                    pool.Recreate(&device, FORMAT, 2, size)
                        .map_err(|_| GPU_ERROR)?;
                    current = next;
                    continue;
                }
                let Some(frame) = newest(&pool)? else {
                    std::thread::sleep(Duration::from_millis(12));
                    continue;
                };
                if frame.0.ContentSize().map_err(|_| SIGNAL_LOST)? != size {
                    // A resize raced Size() or an old present. Never read
                    // clipped pixels or undefined borders from that frame.
                    drop(frame);
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }
                let bytes = reader.read(feed, current, &frame.texture()?)?;
                drop(frame);
                if closed.load(Ordering::Acquire) {
                    return Err(CLOSED);
                }
                feed.publish(current, bytes)?;
                got_first = true;
                std::thread::sleep(Duration::from_nanos(33_333_333).saturating_sub(tick.elapsed()));
            }
            Ok(())
        })();
        if let Ok(token) = token {
            let _ = item.RemoveClosed(token);
        }
        let _ = session.Close();
        result
    })();
    let _ = pool.Close();
    let _ = device.Close();
    result
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negative_sizes_do_not_wrap_into_allocations() {
        assert_eq!(
            shape(SizeInt32 {
                Width: -1,
                Height: 99
            }),
            Err(super::super::UNSUPPORTED_SIZE)
        );
    }

    #[test]
    #[ignore = "requires Windows Graphics Capture and D3D11, no window or desktop is captured"]
    fn d3d11_private_texture_exact_pitch_resize_and_pool() {
        let _com = Apartment::enter().unwrap();
        let (mut reader, device) = Reader::new().unwrap();
        assert!(GraphicsCaptureSession::IsSupported().unwrap());
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            FORMAT,
            2,
            SizeInt32 {
                Width: 127,
                Height: 61,
            },
        )
        .unwrap();
        assert!(newest(&pool).unwrap().is_none());
        let feed = Feed::default();
        for (w, h) in [(127, 61), (127, 61), (1920, 1080), (43, 373), (3840, 2160)] {
            let dims = Shape::new(w, h).unwrap();
            pool.Recreate(
                &device,
                FORMAT,
                2,
                SizeInt32 {
                    Width: w as i32,
                    Height: h as i32,
                },
            )
            .unwrap();
            let data = (0..dims.bytes())
                .map(|i| (i % 251) as u8)
                .collect::<Vec<_>>();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: data.as_ptr().cast(),
                SysMemPitch: w * 4,
                SysMemSlicePitch: 0,
            };
            let mut texture = None;
            unsafe {
                reader
                    .dev
                    .CreateTexture2D(&desc, Some(&init), Some(&mut texture))
            }
            .unwrap();
            let source = texture.unwrap();
            assert!(
                reader
                    .read(&feed, Shape::new(w + 1, h).unwrap(), &source)
                    .is_err()
            );
            assert_eq!(reader.read(&feed, dims, &source).unwrap(), data);
        }
        pool.Close().unwrap();
        device.Close().unwrap();
    }
}
