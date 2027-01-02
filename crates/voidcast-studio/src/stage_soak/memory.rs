//! Sample Studio itself, not the global load on a shared machine. No VRAM
//! estimate is substituted for a missing platform or adapter measurement.
use serde_json::{json, Value};
use std::collections::VecDeque;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

pub(super) const PERIOD_S: u64 = 10;
const WARM_S: u64 = 120;
const WINDOW: usize = 6;
const LIMIT: i64 = 256 * 1024 * 1024;
const RUN: u32 = 3;

pub(super) fn thresholds() -> Value {
    json!({
        "scope": "Studio PID only; excludes decoder subprocesses",
        "ram_source": "process resident set",
        "gpu_source": "DXGI CurrentUsage, local segment, node 0; may be shared on UMA; null if unknown",
        "period_s": PERIOD_S, "ignore_before_s": WARM_S,
        "baseline_and_recent_median_samples": WINDOW,
        "max_median_growth_bytes": LIMIT,
        "fail_after_consecutive_windows": RUN,
        "min_8h_coverage_percent": 95,
    })
}

#[derive(Default)]
struct Trend {
    first: Option<u64>,
    current: Option<u64>,
    peak: Option<u64>,
    count: u64,
    baseline: Option<u64>,
    window: VecDeque<u64>,
    delta: Option<i64>,
    run: u32,
    failed: bool,
}

impl Trend {
    fn record(&mut self, seconds: u64, value: Option<u64>) {
        self.current = value;
        self.delta = None;
        let Some(value) = value else {
            self.window.clear();
            self.run = 0;
            return;
        };
        self.count += 1;
        self.first.get_or_insert(value);
        self.peak = self.peak.max(Some(value));
        if seconds < WARM_S {
            return;
        }
        self.window.push_back(value);
        if self.window.len() < WINDOW {
            return;
        }
        let mut ordered: Vec<_> = self.window.iter().copied().collect();
        ordered.sort_unstable();
        let median = ordered[WINDOW / 2 - 1].midpoint(ordered[WINDOW / 2]);
        if let Some(base) = self.baseline {
            self.window.pop_front();
            let delta = median as i64 - base as i64;
            self.delta = Some(delta);
            self.run = if delta > LIMIT { self.run + 1 } else { 0 };
            self.failed |= self.run >= RUN;
        } else {
            self.baseline = Some(median);
            self.window.clear();
        }
    }

    fn sufficient(&self, elapsed_s: u64) -> bool {
        self.count * 100 >= (1 + elapsed_s / PERIOD_S) * 95 && self.baseline.is_some()
    }

    fn report(&self) -> Value {
        json!({
            "samples":self.count, "current_bytes":self.current, "initial_bytes":self.first,
            "peak_bytes":self.peak, "baseline_bytes":self.baseline,
            "recent_median_delta_bytes":self.delta,
            "delta_bytes":self.current.zip(self.first).map(|(a,b)| a as i64 - b as i64),
            "sustained_growth":self.failed,
        })
    }
}

pub(super) struct Memory {
    system: System,
    ram: Trend,
    gpu: Trend,
    #[cfg(windows)]
    name: String,
    #[cfg(windows)]
    adapter: Option<dxgi::Adapter>,
}

impl Memory {
    pub(super) fn new(_name: &str) -> Self {
        Self {
            system: System::new(),
            ram: Trend::default(),
            gpu: Trend::default(),
            #[cfg(windows)]
            name: _name.to_owned(),
            #[cfg(windows)]
            adapter: None,
        }
    }

    pub(super) fn sample(&mut self, seconds: u64) {
        let pid = Pid::from_u32(std::process::id());
        let n = self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            ProcessRefreshKind::new().with_memory(),
        );
        let rss = self
            .system
            .process(pid)
            .map(|p| p.memory())
            .filter(|b| n > 0 && *b > 0);
        self.ram.record(seconds, rss);
        #[cfg(windows)]
        let gpu = self
            .adapter
            .as_ref()
            .and_then(dxgi::Adapter::read)
            .or_else(|| {
                // A display change can invalidate a DXGI factory without losing
                // the renderer. Reacquire a unique match, never reuse an old value.
                self.adapter = dxgi::Adapter::open(&self.name);
                self.adapter.as_ref().and_then(dxgi::Adapter::read)
            });
        #[cfg(not(windows))]
        let gpu = None;
        self.gpu.record(seconds, gpu);
    }

    pub(super) fn sufficient(&self, elapsed_s: u64) -> bool {
        self.ram.sufficient(elapsed_s) && self.gpu.sufficient(elapsed_s)
    }

    pub(super) fn failures(&self, errors: &mut Vec<&'static str>) {
        if self.ram.failed {
            errors.push("rss_growth");
        }
        if self.gpu.failed {
            errors.push("gpu_local_growth");
        }
    }

    pub(super) fn report(&self) -> Value {
        json!({"rss": self.ram.report(), "gpu_local": self.gpu.report()})
    }
}

#[cfg(windows)]
mod dxgi {
    use windows::core::Interface;
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter3, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_ERROR_NOT_FOUND, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    };

    // Virtual displays can have the same DXGI description *and* mirror
    // CurrentUsage from the backing GPU. Exclude their display-only LUIDs
    // before testing uniqueness. Same read-only WDDM interface as Studio's
    // desktop meter, without spinning up its sampler or temperature probes.
    #[repr(C)]
    struct Open {
        luid: windows::Win32::Foundation::LUID,
        handle: u32,
    }

    #[repr(C)]
    struct Request {
        handle: u32,
        kind: i32,
        data: *mut std::ffi::c_void,
        size: u32,
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn D3DKMTOpenAdapterFromLuid(data: *mut Open) -> i32;
        fn D3DKMTQueryAdapterInfo(data: *const Request) -> i32;
        fn D3DKMTCloseAdapter(data: *const u32) -> i32;
    }

    fn render_node(luid: windows::Win32::Foundation::LUID) -> bool {
        let mut open = Open { luid, handle: 0 };
        // SAFETY: fixed-layout d3dkmthk structures; the query writes one
        // u32 to a live stack slot. No handle survives this function.
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) } != 0 || open.handle == 0 {
            return false;
        }
        let info = |kind| {
            let mut value = 0_u32;
            let request = Request {
                handle: open.handle,
                kind,
                data: std::ptr::from_mut(&mut value).cast(),
                size: std::mem::size_of::<u32>() as u32,
            };
            (unsafe { D3DKMTQueryAdapterInfo(&request) } == 0).then_some(value)
        };
        let flags = info(15); // KMTQAITYPE_ADAPTERTYPE: bit 0 = RenderSupported
        let count = info(30); // KMTQAITYPE_PHYSICALADAPTERCOUNT
        unsafe { D3DKMTCloseAdapter(&open.handle) };
        // QueryVideoMemoryInfo uses node 0; do not guess for a linked group.
        flags.is_some_and(|bits| bits & 1 != 0) && count == Some(1)
    }

    pub(super) struct Adapter {
        factory: IDXGIFactory1,
        device: IDXGIAdapter3,
    }

    impl Adapter {
        pub(super) fn open(name: &str) -> Option<Self> {
            // SAFETY: read-only DXGI calls; all owned COM handles stay on
            // this thread. Attach only to a unique, active hardware match.
            let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
            let mut selected = None;
            for i in 0.. {
                let device = match unsafe { factory.EnumAdapters1(i) } {
                    Ok(device) => device,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(_) => return None,
                };
                let desc = unsafe { device.GetDesc1().ok()? };
                let description = String::from_utf16_lossy(&desc.Description);
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
                    || !description
                        .trim_end_matches('\0')
                        .trim()
                        .eq_ignore_ascii_case(name.trim())
                    || !render_node(desc.AdapterLuid)
                {
                    continue;
                }
                let candidate = Self {
                    factory: factory.clone(),
                    device: device.cast().ok()?,
                };
                if candidate.read().is_some() && selected.replace(candidate).is_some() {
                    return None;
                }
            }
            selected
        }

        pub(super) fn read(&self) -> Option<u64> {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            // SAFETY: info is a valid writable output; no handles escape.
            unsafe {
                if !self.factory.IsCurrent().as_bool() {
                    return None;
                }
                self.device
                    .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
                    .ok()?;
            }
            (info.CurrentUsage > 0).then_some(info.CurrentUsage)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warmup_and_one_peak_do_not_fail_a_stable_run() {
        let mut t = Trend::default();
        t.record(0, Some(20));
        for i in 0..24 {
            t.record(
                WARM_S + PERIOD_S * i,
                Some(if i == 10 { 1_000_000_000 } else { 200 }),
            );
        }
        assert_eq!(t.baseline, Some(200));
        assert_eq!(t.delta, Some(0));
        assert!(!t.failed);
        assert!(!t.sufficient(28_800));
    }

    #[test]
    fn sustained_growth_is_latched_and_unknown_is_not_zero() {
        let mut t = Trend::default();
        for i in 0..24 {
            t.record(
                WARM_S + PERIOD_S * i,
                Some(if i < 6 { 200 } else { 1_000_000_000 }),
            );
        }
        t.record(400, None);
        assert_eq!(t.current, None);
        assert_eq!(t.delta, None);
        assert!(t.failed);
    }
}
