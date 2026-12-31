//! Match the renderer, not the primary display or the busiest GPU in the PC.
//! With duplicate model names the renderer cannot disambiguate by LUID, so we
//! leave the GPU fields empty instead of guessing.
use super::{Instant, RESTART, Snapshot};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
};

mod counters;
mod temperature;

pub(super) struct Probe<'a> {
    name: &'a str,
    gpu: Option<Adapter>,
    retry: Instant,
    cpu: temperature::Cpu,
}

impl<'a> Probe<'a> {
    pub(super) fn new(name: &'a str) -> Self {
        Self {
            name,
            gpu: None,
            retry: Instant::now(),
            cpu: Default::default(),
        }
    }

    pub(super) fn read(&mut self) -> Snapshot {
        let mut sample = Snapshot {
            cpu_c: self.cpu.read(),
            ..Default::default()
        };
        if self.name.is_empty() {
            return sample;
        }
        // DXGI invalidates the factory when adapters change (eGPU, driver
        // restart). Throw away the old LUID, counters and temperature handle.
        if self
            .gpu
            .as_ref()
            .is_some_and(|g| !unsafe { g.factory.IsCurrent() }.as_bool())
        {
            self.gpu = None;
            self.retry = Instant::now();
        }
        if self.gpu.is_none() && Instant::now() >= self.retry {
            self.gpu = Adapter::open(self.name);
            self.retry = Instant::now() + RESTART;
        }
        if let Some(gpu) = &mut self.gpu {
            gpu.sample(&mut sample);
        }
        sample
    }
}

struct Adapter {
    factory: IDXGIFactory1,
    luid: LUID,
    dedicated: u64,
    temperature: Option<temperature::Gpu>,
    query: Option<counters::Query>,
    retry: Instant,
}

impl Adapter {
    fn open(name: &str) -> Option<Self> {
        // SAFETY: documented DXGI enumeration only. COM handles stay on
        // this thread and are released by the windows bindings.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
        let mut found = None;
        for i in 0.. {
            let item = match unsafe { factory.EnumAdapters1(i) } {
                Ok(item) => item,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(_) => return None,
            };
            let desc = unsafe { item.GetDesc1().ok()? };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let end = desc.Description.iter().position(|&n| n == 0)?;
            let label = String::from_utf16_lossy(&desc.Description[..end]);
            if !label.trim().eq_ignore_ascii_case(name) {
                continue;
            }
            // Virtual outputs can appear as additional DXGI adapters with
            // exactly the physical GPU's name, IDs and dedicated capacity.
            let sensor = temperature::Gpu::open(desc.AdapterLuid);
            if sensor.as_ref().is_some_and(temperature::Gpu::display_only) {
                continue;
            }
            if sensor.as_ref().is_some_and(temperature::Gpu::linked) {
                // No physical index is exposed for a linked group. Do not
                // mix counters for physical index 0 with a group-wide total.
                return None;
            }
            if found.replace((desc, sensor)).is_some() {
                return None;
            }
        }
        let (desc, temperature) = found?;
        Some(Self {
            factory,
            luid: desc.AdapterLuid,
            dedicated: desc.DedicatedVideoMemory as u64,
            temperature,
            query: None,
            retry: Instant::now(),
        })
    }

    fn sample(&mut self, data: &mut Snapshot) {
        data.gpu_c = self.temperature.as_ref().and_then(temperature::Gpu::read);
        if self.query.is_none() && Instant::now() >= self.retry {
            self.query = counters::Query::open();
            self.retry = Instant::now() + RESTART;
        }
        if let Some(query) = &mut self.query {
            if !query.collect(self.luid, self.dedicated, data) {
                self.query = None;
                self.retry = Instant::now() + RESTART;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Duration};

    #[test]
    #[ignore = "read-only smoke test of the installed graphics driver"]
    fn installed_adapter() {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().unwrap() };
        let mut names = std::collections::HashSet::new();
        for index in 0.. {
            let Ok(a) = (unsafe { factory.EnumAdapters1(index) }) else {
                break;
            };
            let d = unsafe { a.GetDesc1().unwrap() };
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&d.Description);
            if !names.insert(name.clone()) {
                continue;
            }
            let mut probe = Probe::new(name.trim_end_matches('\0'));
            let _ = probe.read();
            thread::sleep(Duration::from_millis(1100));
            let sample = probe.read();
            eprintln!("Adapter #{index}: {sample:?}");
            if let Some(load) = sample.gpu_pct {
                assert!((0.0..=100.0).contains(&load));
            }
            if let Some((used, total)) = sample.vram {
                assert_eq!(total, d.DedicatedVideoMemory as u64);
                assert!(used <= total);
            }
        }
    }
}
