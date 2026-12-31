//! Public IORegistry reads only. Device Utilization % is an optional driver
//! property; never substitute renderer occupancy or this process's Metal
//! allocation. In particular unified memory is *not* dedicated VRAM.
use super::{Snapshot, percentage};
use std::ffi::{CStr, c_char, c_void};
use std::ptr::null;

type Ref = *const c_void;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(class: *const c_char) -> Ref;
    fn IOServiceGetMatchingServices(port: u32, matching: Ref, iter: *mut u32) -> i32;
    fn IOIteratorNext(iter: u32) -> u32;
    fn IOIteratorIsValid(iter: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryCreateCFProperty(entry: u32, key: Ref, allocator: Ref, options: u32) -> Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    fn CFRelease(value: Ref);
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: Ref, kind: isize, result: *mut f64) -> u8;
}

struct Owned(Ref);
impl Owned {
    fn key(name: &CStr) -> Option<Self> {
        let key = unsafe { CFStringCreateWithCString(null(), name.as_ptr(), 0x0800_0100) };
        (!key.is_null()).then(|| Self(key))
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

struct Service(u32);
impl Drop for Service {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

impl Service {
    fn next(&self) -> Option<Self> {
        let handle = unsafe { IOIteratorNext(self.0) };
        (handle != 0).then(|| Self(handle))
    }

    fn sole_accelerator() -> Option<Self> {
        let mut iter = 0;
        // SAFETY: IOServiceGetMatchingServices consumes the dictionary even on
        // failure. Every non-zero iterator and service is owned until release.
        let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) };
        if matching.is_null()
            || unsafe { IOServiceGetMatchingServices(0, matching, &mut iter) } != 0
            || iter == 0
        {
            return None;
        }
        let iter = Self(iter);
        let card = iter.next()?;
        // Never attribute another accelerator's reading to our renderer on
        // dual-GPU Macs, or while an external card is being attached.
        if iter.next().is_some() || unsafe { IOIteratorIsValid(iter.0) } == 0 {
            return None;
        }
        Some(card)
    }
}

pub(super) struct Probe {
    statistics: Option<Owned>,
    utilization: Option<Owned>,
}

impl Probe {
    pub(super) fn new(_: &str) -> Self {
        Self {
            statistics: Owned::key(c"PerformanceStatistics"),
            utilization: Owned::key(c"Device Utilization %"),
        }
    }

    fn usage(&self) -> Option<f32> {
        let stats_key = self.statistics.as_ref()?;
        let usage_key = self.utilization.as_ref()?;
        let service = Service::sole_accelerator()?;
        // SAFETY: the snapshot is owned; the dictionary's value is borrowed
        // only until its release. Type-check both before CF-specific access.
        unsafe {
            let raw = IORegistryEntryCreateCFProperty(service.0, stats_key.0, null(), 0);
            if raw.is_null() {
                return None;
            }
            let stats = Owned(raw);
            if CFGetTypeID(stats.0) != CFDictionaryGetTypeID() {
                return None;
            }
            let value = CFDictionaryGetValue(stats.0, usage_key.0);
            if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
                return None;
            }
            let mut pct = 0.;
            // kCFNumberDoubleType
            if CFNumberGetValue(value, 13, &mut pct) == 0 {
                return None;
            }
            percentage(pct as f32)
        }
    }

    pub(super) fn read(&mut self) -> Snapshot {
        Snapshot {
            gpu_pct: self.usage(),
            ..Default::default()
        }
    }
}
