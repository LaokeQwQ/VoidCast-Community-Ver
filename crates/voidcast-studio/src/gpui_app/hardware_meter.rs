//! Opt-in desktop instruments. CPU and physical memory are already sampled for
//! preflight. The only other work on the UI thread is reading a cached sample.
use super::on_air::ResourceMetrics;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

#[cfg(target_os = "macos")]
use mac::Probe;
#[cfg(windows)]
use win::Probe;

const PERIOD: Duration = Duration::from_secs(1);
const MAX_AGE: Duration = Duration::from_secs(4);
const RESTART: Duration = Duration::from_secs(30);

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub(super) struct Snapshot {
    pub cpu_pct: Option<f32>,
    /// (Used, total), physical bytes. No swap or memory pressure estimates.
    pub ram: Option<(u64, u64)>,
    pub gpu_pct: Option<f32>,
    /// Dedicated adapter memory only. Do not equate an app budget with VRAM.
    pub vram: Option<(u64, u64)>,
    pub cpu_c: Option<f32>,
    pub gpu_c: Option<f32>,
}

fn percentage(value: f32) -> Option<f32> {
    (0.0..=100.0).contains(&value).then_some(value)
}

#[cfg(any(not(target_os = "macos"), test))]
fn temperature(value: f32) -> Option<f32> {
    // Fault / absent sensors routinely report 0, negative numbers or 255.
    (1.0..=150.0).contains(&value).then_some(value)
}

impl Snapshot {
    pub(super) fn with_system(mut self, data: ResourceMetrics) -> Self {
        if data.rates_ready {
            self.cpu_pct = percentage(data.cpu_percent);
        }
        if data.memory_total > 0 && data.memory_available <= data.memory_total {
            self.ram = Some((data.memory_total - data.memory_available, data.memory_total));
        }
        self
    }
}

type Cache = Arc<Mutex<Option<(Instant, Snapshot)>>>;

struct Sampler {
    adapter: String,
    stop: Arc<AtomicBool>,
    latest: Cache,
    thread: JoinHandle<()>,
}

impl Sampler {
    fn start(adapter: &str) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let latest = Cache::default();
        let publish = latest.clone();
        let name = adapter.to_owned();
        let thread = thread::Builder::new()
            .name("voidcast-hardware".into())
            .spawn(move || {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                let mut probe = Probe::new(&name);
                while !cancelled.load(Ordering::Acquire) {
                    // Timestamp *before* polling. A provider returning after a
                    // driver stall must not make an old sample look current.
                    let now = Instant::now();
                    let sample = probe.read();
                    if cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    if let Ok(mut slot) = publish.lock() {
                        *slot = Some((now, sample));
                    }
                    thread::park_timeout(PERIOD);
                }
            })
            .ok()?;
        Some(Self {
            adapter: adapter.to_owned(),
            stop,
            latest,
            thread,
        })
    }

    fn cancel(&self) {
        if !self.stop.swap(true, Ordering::AcqRel) {
            self.thread.thread().unpark();
        }
    }

    fn recent(&self) -> Option<Snapshot> {
        self.reading().map(|(_, data)| data)
    }

    fn reading(&self) -> Option<(Instant, Snapshot)> {
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        let (at, data) = (*self.latest.try_lock().ok()?)?;
        (at.elapsed() < MAX_AGE).then_some((at, data))
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        // Device APIs can stall. Never join or drop device handles on GPUI.
        self.cancel();
    }
}

#[derive(Default)]
pub(super) struct Meter {
    enabled: bool,
    worker: Option<Sampler>,
    retry: Option<Instant>,
}

impl Meter {
    pub(super) fn update(&mut self, enabled: bool, adapter: &str, accelerated: bool) {
        self.enabled = enabled;
        let adapter = if accelerated { adapter.trim() } else { "" };
        let needed = enabled && (!cfg!(target_os = "macos") || !adapter.is_empty());
        if let Some(worker) = &self.worker {
            if !needed || worker.adapter != adapter {
                worker.cancel();
            }
            // Even rapid toggles while a provider is blocked can never stack
            // workers. A cancelled sampler cannot resume or publish to a new one.
            if !worker.thread.is_finished() {
                return;
            }
            if !worker.stop.load(Ordering::Acquire) {
                self.retry = Some(Instant::now() + RESTART);
            }
            self.worker = None;
        }
        if !needed || self.retry.is_some_and(|until| until > Instant::now()) {
            return;
        }
        self.worker = Sampler::start(adapter);
        self.retry = self.worker.is_none().then(|| Instant::now() + RESTART);
    }

    pub(super) fn report_reading(&self) -> Option<(Instant, Snapshot)> {
        if !self.enabled {
            return None;
        }
        self.worker.as_ref()?.reading()
    }

    pub(super) fn snapshot(&self, resources: ResourceMetrics) -> Snapshot {
        if !self.enabled {
            return Snapshot::default();
        }
        self.worker
            .as_ref()
            .and_then(Sampler::recent)
            .unwrap_or_default()
            .with_system(resources)
    }
}

// Unsupported desktops still have the existing CPU/RAM counters. On Linux,
// accept only unambiguous CPU package/die labels from the existing dependency.
#[cfg(not(any(windows, target_os = "macos")))]
struct Probe;

#[cfg(not(any(windows, target_os = "macos")))]
impl Probe {
    fn new(_: &str) -> Self {
        Self
    }

    fn read(&mut self) -> Snapshot {
        let sensors = sysinfo::Components::new_with_refreshed_list();
        let cpu_c = sensors
            .iter()
            .filter_map(|sensor| {
                let name = sensor.label();
                let package = (name.starts_with("coretemp") && name.contains("Package id "))
                    || (name.starts_with("k10temp") && name.ends_with("Tdie"));
                package.then(|| temperature(sensor.temperature())).flatten()
            })
            .reduce(f32::max);
        Snapshot {
            cpu_c,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_never_starts_or_exposes_a_sample() {
        let mut meter = Meter::default();
        meter.update(false, "Adapter", true);
        let mut resources = ResourceMetrics::default();
        resources.rates_ready = true;
        resources.cpu_percent = 15.;
        resources.memory_total = 100;
        resources.memory_available = 25;
        assert!(meter.worker.is_none());
        assert_eq!(meter.snapshot(resources), Snapshot::default());
        let shown = Snapshot::default().with_system(resources);
        assert_eq!(shown.cpu_pct, Some(15.));
        assert_eq!(shown.ram, Some((75, 100)));
        assert_eq!(shown.vram, None);
        resources.rates_ready = false;
        resources.memory_available = 101;
        assert_eq!(
            Snapshot::default().with_system(resources),
            Snapshot::default()
        );
        assert_eq!(percentage(0.), Some(0.));
        assert_eq!(temperature(0.), None);
        assert_eq!(temperature(f32::NAN), None);
        assert_eq!(temperature(255.), None);
    }

    #[test]
    fn stale_busy_or_cancelled_samplers_publish_nothing() {
        let latest = Cache::default();
        let worker = Sampler {
            adapter: "Card A".into(),
            stop: Arc::new(AtomicBool::new(false)),
            latest: latest.clone(),
            thread: thread::spawn(|| {}),
        };
        let sample = Snapshot {
            gpu_pct: Some(43.),
            ..Default::default()
        };
        *latest.lock().unwrap() = Some((Instant::now() - MAX_AGE, sample));
        assert!(worker.recent().is_none());
        {
            let mut slot = latest.lock().unwrap();
            *slot = Some((Instant::now(), sample));
            assert!(worker.recent().is_none());
        }
        assert_eq!(worker.recent(), Some(sample));
        worker.cancel();
        assert!(worker.recent().is_none());
    }

    #[test]
    fn adapter_change_and_rapid_toggle_do_not_stack_samplers() {
        let (send, receive) = std::sync::mpsc::channel::<()>();
        let stopped = Arc::new(AtomicBool::new(false));
        let mut meter = Meter {
            worker: Some(Sampler {
                adapter: "A".into(),
                stop: stopped.clone(),
                latest: Cache::default(),
                thread: thread::spawn(move || {
                    let _ = receive.recv();
                }),
            }),
            ..Default::default()
        };
        meter.update(true, "A", true);
        assert!(!stopped.load(Ordering::Acquire));
        meter.update(true, "B", true);
        assert!(stopped.load(Ordering::Acquire));
        meter.update(false, "B", true);
        meter.update(true, "A", true);
        assert!(Arc::ptr_eq(&stopped, &meter.worker.as_ref().unwrap().stop));
        drop(send);
    }
}
