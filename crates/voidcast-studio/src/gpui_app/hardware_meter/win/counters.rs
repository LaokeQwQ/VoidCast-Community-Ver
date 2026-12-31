//! WDDM aggregate counters. Each GPU Engine instance is per PID. Add
//! simultaneous users of *one* engine, then select the busiest engine.
use super::{LUID, Snapshot};
use std::collections::HashMap;
use std::mem::size_of;
use windows::Win32::System::Performance::*;
use windows::core::{PCWSTR, w};

type Row = PDH_FMT_COUNTERVALUE_ITEM_W;

pub(super) struct Query {
    handle: PDH_HQUERY,
    engines: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
    warmed: bool,
    rows: Vec<Row>,
}

impl Drop for Query {
    fn drop(&mut self) {
        // Closing the query also releases both child counters.
        unsafe { PdhCloseQuery(self.handle) };
    }
}

impl Query {
    pub(super) fn open() -> Option<Self> {
        let mut handle = PDH_HQUERY::default();
        // SAFETY: local machine (no log or remote provider), static UTF-16
        // paths and caller-owned output handles. English names work on non-EN
        // Windows; no registry changes to enable missing providers.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) } != 0 {
            return None;
        }
        let add = |path: PCWSTR| {
            let mut counter = PDH_HCOUNTER::default();
            if unsafe { PdhAddEnglishCounterW(handle, path, 0, &mut counter) } != 0 {
                return PDH_HCOUNTER::default();
            }
            counter
        };
        let query = Self {
            handle,
            engines: add(w!("\\GPU Engine(*)\\Utilization Percentage")),
            memory: add(w!("\\GPU Adapter Memory(*)\\Dedicated Usage")),
            warmed: false,
            rows: Vec::new(),
        };
        (!query.engines.is_invalid() || !query.memory.is_invalid()).then_some(query)
    }

    fn visit(&mut self, counter: PDH_HCOUNTER, mut accept: impl FnMut(&str, f64)) {
        if counter.is_invalid() {
            return;
        }
        // Keep a reusable, aligned block for both the rows and their names.
        // On provider resize, ask again with an empty buffer; the size from
        // an initially non-empty PDH_MORE_DATA result can be unreliable.
        for _ in 0..3 {
            let mut bytes = (self.rows.len() * size_of::<Row>()) as u32;
            let mut count = 0;
            let buffer = (bytes != 0).then(|| self.rows.as_mut_ptr());
            // SAFETY: bytes is exactly the writable, aligned buffer length.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    counter,
                    PDH_FMT_DOUBLE,
                    &mut bytes,
                    &mut count,
                    buffer,
                )
            };
            if status == PDH_MORE_DATA {
                if buffer.is_some() {
                    self.rows.clear();
                    continue;
                }
                if bytes == 0 || bytes > 8 * 1024 * 1024 {
                    return;
                }
                self.rows
                    .resize((bytes as usize).div_ceil(size_of::<Row>()), Row::default());
                continue;
            }
            if status != 0 || count as usize > self.rows.len() {
                return;
            }
            for row in &self.rows[..count as usize] {
                if !matches!(
                    row.FmtValue.CStatus,
                    PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
                ) || row.szName.is_null()
                {
                    continue;
                }
                // SAFETY: on success PDH writes null-terminated instance
                // names into this buffer, and we requested PDH_FMT_DOUBLE.
                let Ok(name) = (unsafe { row.szName.to_string() }) else {
                    continue;
                };
                let value = unsafe { row.FmtValue.Anonymous.doubleValue };
                if value.is_finite() && value >= 0. {
                    accept(&name, value);
                }
            }
            return;
        }
    }

    pub(super) fn collect(&mut self, luid: LUID, total: u64, sample: &mut Snapshot) -> bool {
        if unsafe { PdhCollectQueryData(self.handle) } != 0 {
            return false;
        }
        if self.warmed {
            let mut engines = Engines::default();
            self.visit(self.engines, |name, pct| engines.add(name, luid, pct));
            sample.gpu_pct = engines.busiest();
        }
        self.warmed = true;
        if total > 0 {
            self.visit(self.memory, |name, bytes| {
                if matches!(on_card(name, luid), Some("")) && bytes <= total as f64 {
                    sample.vram = Some((bytes as u64, total));
                }
            });
        }
        true
    }
}

// pid_123_luid_0x00000000_0x00001234_phys_0_eng_1_engtype_3D
//          luid_0x00000000_0x00001234_phys_0
fn on_card(name: &str, luid: LUID) -> Option<&str> {
    let (_, id) = name.split_once("luid_0x")?;
    let (high, rest) = id.split_once("_0x")?;
    let (low, rest) = rest.split_once("_phys_0")?;
    (u32::from_str_radix(high, 16).ok()? == luid.HighPart as u32
        && u32::from_str_radix(low, 16).ok()? == luid.LowPart)
        .then_some(rest)
}

#[derive(Default)]
struct Engines(HashMap<u32, f64>);

impl Engines {
    fn add(&mut self, name: &str, luid: LUID, value: f64) {
        let id = on_card(name, luid)
            .and_then(|suffix| suffix.strip_prefix("_eng_"))
            .and_then(|rest| rest.split('_').next()?.parse().ok());
        if let Some(id) = id {
            *self.0.entry(id).or_default() += value;
        }
    }

    fn busiest(self) -> Option<f32> {
        self.0
            .into_values()
            .reduce(f64::max)
            .map(|pct| pct.min(100.) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_one_engine_across_processes_not_across_cards_or_engines() {
        let card = LUID {
            HighPart: -1,
            LowPart: 42,
        };
        let mut engines = Engines::default();
        engines.add(
            "pid_3_luid_0xffffffff_0x0000002a_phys_0_eng_6_engtype_3D",
            card,
            35.,
        );
        engines.add(
            "pid_4_luid_0xffffffff_0x0000002a_phys_0_eng_6_engtype_3D",
            card,
            25.,
        );
        engines.add(
            "pid_4_luid_0xffffffff_0x0000002a_phys_0_eng_2_engtype_Copy",
            card,
            50.,
        );
        engines.add(
            "pid_5_luid_0xffffffff_0x0000002b_phys_0_eng_0_engtype_3D",
            card,
            90.,
        );
        assert_eq!(engines.busiest(), Some(60.));
        assert_eq!(Engines::default().busiest(), None);
        assert_eq!(on_card("luid_0xFFFFFFFF_0x0000002A_phys_0", card), Some(""));
        assert_eq!(on_card("luid_0xffffffff_0x0000002a_phys_1", card), None);
        assert_eq!(on_card("luid_0x00000000_0x0000002a_phys_0", card), None);
    }
}
