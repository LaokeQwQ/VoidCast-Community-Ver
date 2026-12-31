//! macOS 14.2+ system and application output. No device or tap opens on scan.
use super::*;
use std::ffi::{c_char, c_void, CString};
use std::ptr::NonNull;

const SYSTEM: &str = "macos:system";
const APP: &str = "macos:app:";
const FRAMES: usize = 8192;
const TIMEOUT: Duration = Duration::from_secs(60);
const STALLED: Duration = Duration::from_secs(3);

const UNSUPPORTED: Issue = Issue::translated(crate::msg::inputs::SYSTEM_APP_AUDIO_REQUIRE_MACOS_14);
const NO_APP: Issue = Issue::translated(crate::msg::inputs::START_PLAYBACK_APP_THEN_SCAN_AGAIN);
const POLICY: Issue = Issue::translated(crate::msg::inputs::BUILD_LACKS_SYSTEM_AUDIO_USAGE_DESCRIPTION);
const START: Issue = Issue::translated(crate::msg::inputs::NO_OUTPUT_AUDIO_START_PLAYBACK_ALLOW);
const FORMAT: Issue = Issue::translated(crate::msg::inputs::UNSUPPORTED_OUTPUT_FORMAT_CHECK_MAC_AUDIO);
const ROUTE: Issue = Issue::translated(crate::msg::inputs::APP_CLOSED_AUDIO_OUTPUT_CHANGED_SELECT);
const SCAN: Issue = Issue::translated(crate::msg::inputs::CANNOT_LIST_APPS_PLAYING_AUDIO_TRY);

#[repr(C)]
#[derive(Clone)]
struct Row {
    uid: [u8; 513],
    name: [u8; 513],
}

extern "C" {
    fn vc_output_scan(apps: u32, rows: *mut Row, capacity: u32) -> i32;
    fn vc_output_open(uid: *const c_char, error: *mut i32) -> *mut c_void;
    fn vc_output_read(
        context: *mut c_void,
        samples: *mut f32,
        capacity: u32,
        rate: *mut u32,
        age: *mut u64,
        gap: *mut u32,
    ) -> i32;
    fn vc_output_close(context: *mut c_void);
}

fn issue(code: i32) -> Issue {
    match code {
        -1 => UNSUPPORTED,
        -2 => NO_APP,
        -3 => POLICY,
        -5 => FORMAT,
        -6 => ROUTE,
        -7 => SCAN,
        _ => START,
    }
}

fn valid_route(backend: AudioInputBackend, id: &str) -> bool {
    backend.valid_device(id)
        && match backend {
            AudioInputBackend::SystemOutput => id == SYSTEM,
            AudioInputBackend::AppOutput => id
                .strip_prefix(APP)
                .is_some_and(|part| !part.is_empty() && part.trim() == part),
            _ => false,
        }
}

fn text(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|&b| b == 0)?;
    let value = std::str::from_utf8(&bytes[..end]).ok()?;
    AudioInputBackend::CoreAudio
        .valid_device(value)
        .then_some(value)
}

fn devices(backend: AudioInputBackend, rows: &[Row]) -> Devices {
    let mut labels = HashMap::<String, usize>::new();
    let mut entries = Vec::<AudioDevice>::new();
    for row in rows {
        let (Some(uid), Some(name)) = (text(&row.uid), text(&row.name)) else {
            continue;
        };
        if !valid_route(backend, uid) || entries.iter().any(|d| d.name == uid) {
            continue;
        }
        *labels.entry(name.to_lowercase()).or_default() += 1;
        entries.push(AudioDevice {
            backend,
            host: name.to_owned(),
            name: uid.to_owned(),
            label: name.to_owned(),
        });
    }
    for device in &mut entries {
        if labels[&device.label.to_lowercase()] > 1 {
            let id = device.name.strip_prefix(APP).unwrap_or(&device.name);
            let label = format!("{} ({id})", device.label);
            device.label = if label.len() > 512 {
                id.to_owned()
            } else {
                label
            };
            device.host.clone_from(&device.label);
        }
    }
    entries.sort_by_cached_key(|d| d.label.to_lowercase());
    Devices {
        skipped: rows.len() - entries.len(),
        entries,
    }
}

fn scan_hal(backend: AudioInputBackend) -> Result<Devices, Issue> {
    let apps = match backend {
        AudioInputBackend::SystemOutput => false,
        AudioInputBackend::AppOutput => true,
        _ => return Err(BACKEND_UNAVAILABLE),
    };
    let mut rows = vec![
        Row {
            uid: [0; 513],
            name: [0; 513]
        };
        if apps { 512 } else { 1 }
    ];
    // SAFETY: the C function writes at most capacity rows and retains no pointers.
    let n = unsafe { vc_output_scan(u32::from(apps), rows.as_mut_ptr(), rows.len() as u32) };
    if n < 0 || n as usize > rows.len() {
        return Err(issue(n));
    }
    let list = devices(backend, &rows[..n as usize]);
    if apps && list.entries.is_empty() {
        return Err(NO_APP);
    }
    Ok(list)
}

pub(super) fn scan(backend: AudioInputBackend) -> Result<Devices, Issue> {
    if backend != AudioInputBackend::AppOutput {
        return scan_hal(backend);
    }
    // A pending HAL permission dialog can also delay metadata queries.
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err(SCAN);
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    let reset = Reset;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("output-app-list".into())
        .spawn(move || {
            let result = scan_hal(backend);
            drop(reset);
            let _ = tx.send(result);
        })
        .map_err(|_| SCAN)?;
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| SCAN)?
}

struct Tap(NonNull<c_void>);

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: this is the sole owner. Native callbacks own separate storage.
        unsafe { vc_output_close(self.0.as_ptr()) };
    }
}

#[derive(Default)]
struct Block {
    rate: u32,
    age: u64,
    gap: u32,
}

pub(super) fn capture(
    source: &AudioInputSource,
    mailbox: &Mailbox,
    selection: &AtomicU32,
) -> Result<(), Issue> {
    if !source.valid() || !valid_route(source.backend, &source.device) {
        return Err(ROUTE);
    }
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let uid = CString::new(source.device.as_str()).map_err(|_| ROUTE)?;
    let mut error = 0;
    // SAFETY: native setup copies uid before returning; no Rust data is retained.
    let raw = unsafe { vc_output_open(uid.as_ptr(), &mut error) };
    let tap = Tap(NonNull::new(raw).ok_or_else(|| issue(error))?);
    stream(mailbox, selection, Instant::now, |samples, block| {
        // SAFETY: the tap lives through this call and capacity is in mono f32 frames.
        unsafe {
            vc_output_read(
                tap.0.as_ptr(),
                samples.as_mut_ptr(),
                samples.len() as u32,
                &mut block.rate,
                &mut block.age,
                &mut block.gap,
            )
        }
    })
}

fn stream(
    mailbox: &Mailbox,
    selection: &AtomicU32,
    mut clock: impl FnMut() -> Instant,
    mut read: impl FnMut(&mut [f32], &mut Block) -> i32,
) -> Result<(), Issue> {
    let mut samples = vec![0f32; FRAMES];
    let mut analyzer = None::<InputAnalyzer>;
    let mut rate = 0;
    let started = clock();
    let mut received = started;
    let mut previous = started;
    let mut dropped = false;
    while !mailbox.stop.load(Ordering::Acquire) {
        let mut block = Block::default();
        let len = read(&mut samples, &mut block);
        let now = clock();
        if mailbox.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if len < 0 {
            return Err(issue(len));
        }
        if len as usize > samples.len() {
            return Err(FORMAT);
        }
        if analyzer.is_none() {
            if now.saturating_duration_since(started) >= TIMEOUT {
                return Err(START);
            }
            if block.rate == 0 && len == 0 {
                thread::sleep(Duration::from_millis(12));
                continue;
            }
            if !(8_000..=192_000).contains(&block.rate) {
                return Err(FORMAT);
            }
            rate = block.rate;
            analyzer = Some(InputAnalyzer::new(rate, 1));
            received = now;
        } else if rate != block.rate || now.saturating_duration_since(previous) >= SIGNAL_TTL {
            return Err(ROUTE);
        }
        previous = now;
        let elapsed = now.saturating_duration_since(received);
        if elapsed >= STALLED {
            return Err(START);
        }
        if len == 0 {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        let age = Duration::from_nanos(block.age);
        if age >= SIGNAL_TTL {
            dropped = true;
            continue;
        }
        let captured = now.checked_sub(age).ok_or(ROUTE)?;
        let analyzer = analyzer.as_mut().ok_or(FORMAT)?;
        if dropped || block.gap != 0 || elapsed >= SIGNAL_TTL {
            analyzer.reset();
            mailbox.note_dropout();
            dropped = false;
        }
        let band = band_from_code(selection.load(Ordering::Acquire));
        if analyzer.selection() != band {
            analyzer.set_selection(band);
        }
        mailbox.set_stream_format(rate, len as u32);
        let features = analyzer.process(&mut samples[..len as usize], mailbox);
        mailbox.publish_at(features, captured, SIGNAL_TTL)?;
        received = captured;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, label: &str) -> Row {
        let mut value = Row {
            uid: [0; 513],
            name: [0; 513],
        };
        value.uid[..id.len()].copy_from_slice(id.as_bytes());
        value.name[..label.len()].copy_from_slice(label.as_bytes());
        value
    }

    #[test]
    fn software_output_never_falls_back_to_global() {
        use AudioInputBackend::{AppOutput, SystemOutput};
        let rows = [
            row(SYSTEM, "System output"),
            row("macos:app:org.example.one", "Mixer"),
            row("macos:app:org.example.two", "Mixer"),
            row("macos:app:org.example.one", "Duplicate"),
            row("macos:app:org.bad\n", "Bad"),
            row("macos:app:", "Empty"),
            row("12345", "PID"),
            row("macos:app:org.bad", "Bad\u{202e}"),
        ];
        let apps = devices(AppOutput, &rows);
        assert_eq!(apps.entries.len(), 2);
        assert_eq!(apps.skipped, rows.len() - 2);
        assert_ne!(apps.entries[0].host, apps.entries[1].host);
        assert!(apps.entries.iter().all(|d| d.name.starts_with(APP)));
        let system = devices(SystemOutput, &rows);
        assert_eq!(system.entries.len(), 1);
        assert_eq!(system.entries[0].name, SYSTEM);
        assert!(!valid_route(AppOutput, SYSTEM));
        assert!(!valid_route(SystemOutput, "macos:app:org.example.one"));
        assert_eq!(issue(-1), UNSUPPORTED);
        assert_eq!(issue(-3), POLICY);
    }

    #[test]
    fn output_worker_ignores_expired_blocks_and_resets_on_gap() {
        let mailbox = Mailbox::default();
        let band = AtomicU32::new(band_code(BandSelection::High));
        let mut steps = 0;
        let result = stream(&mailbox, &band, Instant::now, |pcm, block| {
            steps += 1;
            block.rate = 44_100;
            match steps {
                1 => pcm[..256].fill(0.6),
                2 => block.age = SIGNAL_TTL.as_nanos() as u64,
                3 => {
                    pcm[..256].fill(0.);
                    block.gap = 1;
                }
                _ => mailbox.stop.store(true, Ordering::Release),
            }
            256
        });
        assert_eq!(result, Ok(()));
        let signal = mailbox.latest.lock().unwrap().unwrap();
        assert_eq!(signal.features.frames_processed, 256);
        assert_eq!(signal.features.selected_level, 0.);
        assert_eq!(mailbox.dropouts.load(Ordering::Acquire), 1);
        assert_eq!(
            mailbox.format.load(Ordering::Acquire),
            (44_100_u64 << 32) | 256
        );
    }

    #[test]
    fn output_start_times_out_and_stopped_workers_do_not_read() {
        let mailbox = Mailbox::default();
        let band = AtomicU32::new(0);
        let mut t = Instant::now();
        assert_eq!(
            stream(
                &mailbox,
                &band,
                || {
                    t += TIMEOUT;
                    t
                },
                |_, _| 0
            ),
            Err(START)
        );
        assert_eq!(stream(&mailbox, &band, Instant::now, |_, _| -6), Err(ROUTE));
        assert_eq!(
            stream(&mailbox, &band, Instant::now, |_, _| 8193),
            Err(FORMAT)
        );
        mailbox.stop.store(true, Ordering::Release);
        assert_eq!(
            stream(&mailbox, &band, Instant::now, |_, _| panic!(
                "read after stop"
            )),
            Ok(())
        );
        assert!(mailbox.latest.lock().unwrap().is_none());
    }

    #[test]
    fn output_signal_loss_does_not_leave_stale_energy() {
        let mailbox = Mailbox::default();
        let band = AtomicU32::new(0);
        let mut t = Instant::now();
        let mut calls = 0;
        let result = stream(
            &mailbox,
            &band,
            || {
                t += Duration::from_millis(500);
                t
            },
            |_, block| {
                calls += 1;
                block.rate = 48_000;
                if calls == 1 {
                    128
                } else {
                    0
                }
            },
        );
        assert_eq!(result, Err(START));
        let signal = mailbox.latest.lock().unwrap().unwrap();
        assert!(t.saturating_duration_since(signal.captured) > signal.ttl);
    }
}
