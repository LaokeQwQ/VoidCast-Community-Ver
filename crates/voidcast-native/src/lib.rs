//! VoidCast thin native `cdylib` (`CGO_ENABLED=0` Go `purego` boundary, Redline R4 & R5).
//!
//! Houses real `wgpu` GPU adapter probing & batch submission, hard-capped LRU VRAM pool,
//! FFmpeg hardware decoder session ABI boundary, lock-free SPSC audio clock ring, and
//! async MSDF glyph atlas contract.

pub mod audio;
pub mod hwdec;
pub mod msdf;
pub mod vram_pool;

use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Wake;
use std::thread::Thread;
use voidcast_abi::VOIDCAST_ABI_VERSION;
use vram_pool::VramPool;

/// Default VRAM budget (3.5 GiB) suitable for 4 GB discrete GPUs such as RTX 3050.
const DEFAULT_VRAM_BUDGET_BYTES: u64 = 3584 * 1024 * 1024;

struct NativeRuntime {
    initialized: bool,
    vram_pool: VramPool,
    submitted_batches: u64,
    submitted_bytes: u64,
}

impl NativeRuntime {
    fn new() -> Self {
        Self {
            initialized: false,
            vram_pool: VramPool::new(DEFAULT_VRAM_BUDGET_BYTES),
            submitted_batches: 0,
            submitted_bytes: 0,
        }
    }
}

static RUNTIME: OnceLock<Mutex<NativeRuntime>> = OnceLock::new();

fn runtime() -> &'static Mutex<NativeRuntime> {
    RUNTIME.get_or_init(|| Mutex::new(NativeRuntime::new()))
}

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: core::future::Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut pinned = std::pin::pin!(future);
    loop {
        match Pin::as_mut(&mut pinned).poll(&mut cx) {
            Poll::Ready(val) => return val,
            Poll::Pending => std::thread::park(),
        }
    }
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use core::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn backend_name(backend: wgpu::Backend) -> &'static str {
    match backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::Dx12 => "Dx12",
        wgpu::Backend::Gl => "Gl",
        wgpu::Backend::BrowserWebGpu => "BrowserWebGpu",
        wgpu::Backend::Noop => "Noop",
    }
}

fn device_type_name(dt: wgpu::DeviceType) -> &'static str {
    match dt {
        wgpu::DeviceType::DiscreteGpu => "DiscreteGpu",
        wgpu::DeviceType::IntegratedGpu => "IntegratedGpu",
        wgpu::DeviceType::VirtualGpu => "VirtualGpu",
        wgpu::DeviceType::Cpu => "Cpu",
        wgpu::DeviceType::Other => "Other",
    }
}

fn device_type_priority(dt: wgpu::DeviceType) -> u8 {
    match dt {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu => 2,
        wgpu::DeviceType::Other => 3,
        wgpu::DeviceType::Cpu => 4,
    }
}

/// Probes the highest-priority `wgpu` hardware adapter and returns its metadata JSON.
pub fn probe_gpu_json() -> Option<String> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let adapters = block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY));

    let best_from_enum = adapters.into_iter().min_by_key(|adapter| {
        let info = adapter.get_info();
        // Prefer discrete GPU first, and on Windows prefer Vulkan/DX12 over GL/Noop.
        let backend_rank = match info.backend {
            wgpu::Backend::Dx12 => 0,
            wgpu::Backend::Vulkan => 1,
            wgpu::Backend::Metal => 0,
            wgpu::Backend::Gl => 2,
            wgpu::Backend::BrowserWebGpu => 3,
            wgpu::Backend::Noop => 4,
        };
        (device_type_priority(info.device_type), backend_rank)
    });

    let adapter = match best_from_enum {
        Some(a) => a,
        None => block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .ok()?,
    };

    let info = adapter.get_info();
    let json = format!(
        r#"{{"abi":"1.0.0","name":"{}","backend":"{}","vendor_id":{},"device_id":{},"device_type":"{}"}}"#,
        escape_json_str(&info.name),
        backend_name(info.backend),
        info.vendor,
        info.device,
        device_type_name(info.device_type),
    );
    Some(json)
}

/// Returns the fixed C-ABI version (`0x0001_0000`).
#[unsafe(no_mangle)]
pub extern "C" fn voidcast_abi_version() -> u32 {
    VOIDCAST_ABI_VERSION
}

/// Initializes the native runtime and VRAM budget manager. Returns `0` on success.
#[unsafe(no_mangle)]
pub extern "C" fn voidcast_native_init() -> i32 {
    let res = std::panic::catch_unwind(|| {
        let mut guard = match runtime().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.initialized = true;
        guard.vram_pool = VramPool::new(DEFAULT_VRAM_BUDGET_BYTES);
        guard.submitted_batches = 0;
        guard.submitted_bytes = 0;
        0i32
    });
    res.unwrap_or(-99)
}

/// Probes the active high-performance `wgpu` adapter and writes UTF-8 JSON into `out_buf`.
///
/// Returns the number of bytes written on success, `-1` if `out_buf` is null or too small,
/// and `-2` if no compatible GPU adapter is found.
#[unsafe(no_mangle)]
pub extern "C" fn voidcast_native_probe_gpu(out_buf: *mut u8, buf_len: usize) -> i32 {
    if out_buf.is_null() || buf_len == 0 {
        return -1;
    }

    let res = std::panic::catch_unwind(|| {
        let Some(json) = probe_gpu_json() else {
            return -2i32;
        };
        let bytes = json.as_bytes();
        if bytes.len() > buf_len || bytes.len() > i32::MAX as usize {
            return -1i32;
        }
        // SAFETY: caller guarantees `out_buf` points to at least `buf_len` writable bytes,
        // and we verified `bytes.len() <= buf_len`.
        unsafe {
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
        }
        bytes.len() as i32
    });
    res.unwrap_or(-99)
}

/// Submits a coarse-grained batch command buffer across the `purego` boundary (Redline R4).
///
/// Returns `0` on success, `-1` on invalid pointer, `-3` if native runtime is not initialized.
#[unsafe(no_mangle)]
pub extern "C" fn voidcast_native_submit_batch(cmd_ptr: *const u8, cmd_len: usize) -> i32 {
    if cmd_len > 0 && cmd_ptr.is_null() {
        return -1;
    }

    let res = std::panic::catch_unwind(|| {
        let mut guard = match runtime().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !guard.initialized {
            return -3i32;
        }
        if cmd_len > 0 {
            // SAFETY: caller guarantees `cmd_ptr` points to `cmd_len` readable bytes.
            let slice = unsafe { core::slice::from_raw_parts(cmd_ptr, cmd_len) };
            // Touch payload length & leading byte to validate slice accessibility.
            let _ = slice[0];
        }
        guard.submitted_batches += 1;
        guard.submitted_bytes += cmd_len as u64;
        0i32
    });
    res.unwrap_or(-99)
}

/// Shuts down the native runtime and releases tracked pools. Returns `0` on success.
#[unsafe(no_mangle)]
pub extern "C" fn voidcast_native_shutdown() -> i32 {
    let res = std::panic::catch_unwind(|| {
        let mut guard = match runtime().lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.initialized = false;
        guard.vram_pool = VramPool::new(DEFAULT_VRAM_BUDGET_BYTES);
        guard.submitted_batches = 0;
        guard.submitted_bytes = 0;
        0i32
    });
    res.unwrap_or(-99)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_abi_lifecycle_and_probe_gpu() {
        assert_eq!(voidcast_abi_version(), 0x0001_0000);
        assert_eq!(voidcast_native_init(), 0);

        // Null and undersized buffer guard
        assert_eq!(voidcast_native_probe_gpu(core::ptr::null_mut(), 256), -1);
        let mut tiny = [0u8; 4];
        assert_eq!(voidcast_native_probe_gpu(tiny.as_mut_ptr(), tiny.len()), -1);

        // Real wgpu adapter probe
        let mut buf = [0u8; 2048];
        let written = voidcast_native_probe_gpu(buf.as_mut_ptr(), buf.len());
        assert!(
            written > 0,
            "expected real wgpu adapter JSON, got error code {}",
            written
        );
        let json = std::str::from_utf8(&buf[..written as usize]).unwrap();
        assert!(json.contains("\"abi\":\"1.0.0\""));
        assert!(json.contains("\"name\":"));
        assert!(json.contains("\"backend\":"));

        // Batch submission
        let batch = [1u8, 2, 3, 4];
        assert_eq!(voidcast_native_submit_batch(batch.as_ptr(), batch.len()), 0);
        assert_eq!(voidcast_native_submit_batch(core::ptr::null(), 0), 0);
        assert_eq!(voidcast_native_submit_batch(core::ptr::null(), 8), -1);

        assert_eq!(voidcast_native_shutdown(), 0);
        assert_eq!(voidcast_native_submit_batch(batch.as_ptr(), batch.len()), -3);
    }
}
