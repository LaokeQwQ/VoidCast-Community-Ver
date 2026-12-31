//! Only explicit temperature sensors. An ACPI thermal *zone* is not a CPU.
use super::super::temperature;
use super::{Instant, LUID};
use std::ffi::c_void;
use std::mem::size_of;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::core::w;

// d3dkmthk.h. WDK bindings aren't enabled in the Studio package. All three
// calls are supplied by Windows; no vendor DLL or external tool is started.
#[repr(C)]
struct Open {
    luid: LUID,
    handle: u32,
}

#[repr(C)]
struct Request {
    handle: u32,
    kind: i32,
    data: *mut c_void,
    size: u32,
}

#[repr(C)]
#[derive(Default)]
struct Perf {
    physical_index: u32,
    padding: u32,
    clocks_and_bandwidth: [u64; 5],
    fan: u32,
    power: u32,
    deci_c: u32,
    power_state: u8,
}

#[link(name = "gdi32")]
extern "system" {
    fn D3DKMTOpenAdapterFromLuid(data: *mut Open) -> i32;
    fn D3DKMTQueryAdapterInfo(data: *const Request) -> i32;
    fn D3DKMTCloseAdapter(data: *const u32) -> i32;
}

pub(super) struct Gpu(u32);

impl Drop for Gpu {
    fn drop(&mut self) {
        // D3DKMT_CLOSEADAPTER is a single D3DKMT_HANDLE.
        unsafe { D3DKMTCloseAdapter(&self.0) };
    }
}

impl Gpu {
    pub(super) fn open(luid: LUID) -> Option<Self> {
        let mut open = Open { luid, handle: 0 };
        // SAFETY: fixed-size WDK structures, stack storage outlives each
        // synchronous query. Only the matching DXGI adapter is opened.
        if unsafe { D3DKMTOpenAdapterFromLuid(&mut open) } != 0 || open.handle == 0 {
            return None;
        }
        Some(Self(open.handle))
    }

    pub(super) fn linked(&self) -> bool {
        let mut count = 0u32;
        let request = Request {
            handle: self.0,
            kind: 30, // KMTQAITYPE_PHYSICALADAPTERCOUNT
            data: std::ptr::from_mut(&mut count).cast(),
            size: size_of::<u32>() as u32,
        };
        unsafe { D3DKMTQueryAdapterInfo(&request) == 0 && count > 1 }
    }

    pub(super) fn display_only(&self) -> bool {
        let mut flags = 0u32;
        let request = Request {
            handle: self.0,
            kind: 15, // KMTQAITYPE_ADAPTERTYPE, not the backing RENDER adapter
            data: std::ptr::from_mut(&mut flags).cast(),
            size: size_of::<u32>() as u32,
        };
        // D3DKMT_ADAPTERTYPE bits: RenderSupported, DisplaySupported.
        unsafe { D3DKMTQueryAdapterInfo(&request) == 0 && flags & 3 == 2 }
    }

    pub(super) fn read(&self) -> Option<f32> {
        let mut perf = Perf::default();
        let request = Request {
            handle: self.0,
            kind: 62, // KMTQAITYPE_ADAPTERPERFDATA, WDDM 2.4+
            data: std::ptr::from_mut(&mut perf).cast(),
            size: size_of::<Perf>() as u32,
        };
        if unsafe { D3DKMTQueryAdapterInfo(&request) } != 0 {
            return None;
        }
        temperature(perf.deci_c as f32 * 0.1)
    }
}

// https://www.alcpu.com/CoreTemp/developers.html — only the documented
// shared sensor prefix. No name, serial, voltage or clock details are read.
// Do not assume a provider is present or launch one.
#[repr(C)]
struct CoreTemp {
    unused: [u32; 384],
    cores: u32,
    packages: u32,
    degrees: [f32; 256],
    skip: [u8; 116],
    fahrenheit: u8,
    delta: u8,
}

#[link(name = "kernel32")]
extern "system" {
    fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
    fn MapViewOfFile(h: *mut c_void, access: u32, hi: u32, lo: u32, len: usize) -> *mut c_void;
    fn UnmapViewOfFile(address: *const c_void) -> i32;
}

#[derive(Default)]
pub(super) struct Cpu {
    last: Option<[u32; 256]>,
    changed: Option<Instant>,
}

impl Cpu {
    pub(super) fn read(&mut self) -> Option<f32> {
        let Some((values, top)) = shared_cores() else {
            *self = Self::default();
            return None;
        };
        self.observe(values, top, Instant::now())
    }

    // No timestamp in the provider's layout. Require liveness before showing
    // a reading, and expire the entire sensor set if it stops changing.
    fn observe(&mut self, values: [u32; 256], top: f32, now: Instant) -> Option<f32> {
        if self.last.replace(values).is_some_and(|old| old != values) {
            self.changed = Some(now);
        }
        self.changed
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(15))
            .then_some(top)
    }
}

fn shared_cores() -> Option<([u32; 256], f32)> {
    const READ: u32 = 4;
    // SAFETY: map only the fixed-size prefix, read with volatile loads (no
    // references to concurrently updated data), and never retain the mapping
    // across samples. Thus we cannot keep an exited producer's area alive.
    unsafe {
        let mapping = OpenFileMappingW(READ, 0, w!("CoreTempMappingObjectEx").as_ptr());
        if mapping.is_null() {
            return None;
        }
        let p = MapViewOfFile(mapping, READ, 0, 0, size_of::<CoreTemp>()).cast::<CoreTemp>();
        let _ = CloseHandle(HANDLE(mapping));
        if p.is_null() {
            return None;
        }
        let header = || {
            (
                (&raw const (*p).cores).read_volatile(),
                (&raw const (*p).packages).read_volatile(),
                (&raw const (*p).fahrenheit).read_volatile(),
                (&raw const (*p).delta).read_volatile(),
            )
        };
        let first = header();
        let degrees = (&raw const (*p).degrees).read_volatile();
        let stable = first == header();
        UnmapViewOfFile(p.cast());
        if !stable {
            return None;
        }
        parse(first, degrees)
    }
}

fn parse(
    (cores, packages, fahrenheit, delta): (u32, u32, u8, u8),
    degrees: [f32; 256],
) -> Option<([u32; 256], f32)> {
    let count = cores.checked_mul(packages)? as usize;
    if count == 0 || packages > 128 || fahrenheit > 1 || delta != 0 {
        return None;
    }
    let mut values = [0; 256];
    let mut top = None::<f32>;
    for (i, &v) in degrees.get(..count)?.iter().enumerate() {
        let c = if fahrenheit != 0 { (v - 32.) / 1.8 } else { v };
        if let Some(valid) = temperature(c) {
            values[i] = valid.to_bits();
            top = Some(top.unwrap_or(valid).max(valid));
        }
    }
    Some((values, top?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_units_follow_the_sensor_interfaces() {
        assert_eq!(size_of::<Perf>(), 64);
        assert_eq!(std::mem::offset_of!(Perf, deci_c), 56);
        assert_eq!(std::mem::offset_of!(CoreTemp, fahrenheit), 2684);
        let mut degrees = [0.; 256];
        degrees[..3].copy_from_slice(&[50., 80., 90.]);
        assert_eq!(parse((2, 1, 0, 0), degrees).unwrap().1, 80.);
        assert_eq!(parse((1, 1, 1, 0), degrees).unwrap().1, 10.);
        assert!(parse((2, 1, 0, 1), degrees).is_none());
        assert!(parse((129, 2, 0, 0), degrees).is_none());
        assert!(parse((u32::MAX, 2, 0, 0), degrees).is_none());
    }

    #[test]
    fn stale_temperature_is_not_replayed() {
        let mut sensor = Cpu::default();
        let t = Instant::now();
        assert_eq!(sensor.observe([1; 256], 40., t), None);
        assert_eq!(
            sensor.observe([1; 256], 40., t + Duration::from_secs(1)),
            None
        );
        assert_eq!(
            sensor.observe([2; 256], 45., t + Duration::from_secs(2)),
            Some(45.)
        );
        assert_eq!(
            sensor.observe([2; 256], 45., t + Duration::from_secs(18)),
            None
        );
    }
}
