//! CoreAudio runs on the existing capture worker, including its queue's CFRunLoop.
use super::*;
use std::ffi::{c_void, CString};
use std::ptr::NonNull;

const MISSING_POLICY: Issue = Issue::translated(crate::msg::inputs::BUILD_LACKS_MICROPHONE_USAGE_DESCRIPTION_OPEN);
const PERMISSION: Issue = Issue::translated(crate::msg::inputs::ALLOW_VOIDCAST_SYSTEM_SETTINGS_PRIVACY_SECURITY);
const AUTHORIZE_FIRST: Issue = Issue::translated(crate::msg::inputs::START_INPUT_F8_FIRST_APPROVE_MICROPHONE);
const MISSING: Issue = Issue::translated(crate::msg::inputs::INPUT_DISCONNECTED_NAME_AMBIGUOUS_SCAN_SELECT);
const FORMAT: Issue = Issue::translated(crate::msg::inputs::CANNOT_OPEN_INPUT_CHECK_DEVICE_USE);

#[repr(C)]
#[derive(Clone)]
struct Device {
    id: u32,
    uid: [u8; 513],
    name: [u8; 513],
}

extern "C" {
    fn vc_audio_scan(rows: *mut Device, capacity: u32) -> i32;
    fn vc_audio_format(id: u32, rate: *mut u32, period: *mut u32);
    fn vc_audio_permission(request: i32) -> i32;
    fn vc_audio_open(id: u32, uid: *const std::ffi::c_char, rate: u32, frames: u32) -> *mut c_void;
    fn vc_audio_read(
        input: *mut c_void,
        samples: *mut f32,
        capacity: u32,
        age: *mut u64,
        gap: *mut u32,
    ) -> i32;
    fn vc_audio_close(input: *mut c_void);
}

struct Queue(NonNull<c_void>);
impl Drop for Queue {
    fn drop(&mut self) {
        // SAFETY: only this worker owns the queue. Disposal is synchronous.
        unsafe { vc_audio_close(self.0.as_ptr()) };
    }
}

fn text(value: &[u8]) -> Option<&str> {
    let end = value.iter().position(|&b| b == 0)?;
    let value = std::str::from_utf8(&value[..end]).ok()?;
    AudioInputBackend::CoreAudio
        .valid_device(value)
        .then_some(value)
}

fn unique(rows: &[Device]) -> Vec<(u32, AudioDevice)> {
    let mut labels = HashMap::<String, usize>::new();
    let mut ids = HashMap::<&str, usize>::new();
    let mut entries = Vec::new();
    for row in rows {
        let (Some(uid), Some(name)) = (text(&row.uid), text(&row.name)) else {
            continue;
        };
        if row.id != 0 {
            *ids.entry(uid).or_default() += 1;
            *labels.entry(name.to_lowercase()).or_default() += 1;
            entries.push((
                row.id,
                AudioDevice {
                    backend: AudioInputBackend::CoreAudio,
                    host: name.to_owned(),
                    label: name.to_owned(),
                    name: uid.to_owned(),
                },
            ));
        }
    }
    entries.retain(|(_, d)| ids[d.name.as_str()] == 1 && labels[&d.label.to_lowercase()] == 1);
    entries
}

fn devices() -> Result<Vec<Device>, Issue> {
    let mut rows = vec![
        Device {
            id: 0,
            uid: [0; 513],
            name: [0; 513]
        };
        256
    ];
    // SAFETY: native code receives the capacity of this initialized repr(C) array.
    let count = unsafe { vc_audio_scan(rows.as_mut_ptr(), rows.len() as u32) };
    if count < 0 || count as usize > rows.len() {
        return Err(UNAVAILABLE);
    }
    rows.truncate(count as usize);
    Ok(rows)
}

fn native_format(id: u32) -> (u32, u32) {
    let (mut rate, mut period) = (0, 0);
    // SAFETY: two local, writable u32 values. HAL does not retain them.
    unsafe { vc_audio_format(id, &mut rate, &mut period) };
    (rate, period)
}

fn queue_format(source: &AudioInputSource, (native, period): (u32, u32)) -> (u32, u32) {
    // If a driver omits either property these are only AudioQueue conversion
    // settings. Neither fallback is written to the device or saved profile.
    let rate = match (source.sample_rate_hz, native) {
        (0, 0) => 48_000,
        (0, hz) => hz,
        (hz, _) => hz,
    };
    let frames = match (source.buffer_samples(rate), period) {
        (0, 0) => 512,
        (0, n) => n,
        (n, _) => n,
    };
    (rate, frames)
}

pub(super) fn scan(backend: AudioInputBackend) -> Result<Devices, Issue> {
    if backend != AudioInputBackend::CoreAudio {
        return Err(BACKEND_UNAVAILABLE);
    }
    let rows = devices()?;
    let entries: Vec<_> = unique(&rows)
        .into_iter()
        .map(|(id, mut d)| {
            let (rate, period) = native_format(id);
            if rate != 0 {
                d.label.push_str(&format!("  ·  {rate} Hz"));
            }
            if period != 0 {
                d.label.push_str(&format!("  ·  {period} samples"));
            }
            d
        })
        .collect();
    Ok(Devices {
        skipped: rows.len() - entries.len(),
        entries,
    })
}

fn authorize(
    mailbox: &Mailbox,
    may_prompt: bool,
    permission: impl Fn(bool) -> i32,
) -> Result<(), Issue> {
    let started = Instant::now();
    let mut request = may_prompt;
    while !mailbox.stop.load(Ordering::Acquire) {
        match permission(request) {
            1 => return Ok(()),
            0 if !may_prompt => return Err(AUTHORIZE_FIRST),
            0 if started.elapsed() < Duration::from_secs(60) => {
                request = false;
                thread::sleep(Duration::from_millis(50));
            }
            -2 => return Err(MISSING_POLICY),
            _ => return Err(PERMISSION),
        }
    }
    Err(DEVICE_FAILED)
}

pub(super) fn capture(
    source: &AudioInputSource,
    mailbox: &Mailbox,
    selection: &AtomicU32,
    may_prompt: bool,
) -> Result<(), Issue> {
    if source.backend != AudioInputBackend::CoreAudio
        || !source.valid()
        || mailbox.stop.load(Ordering::Acquire)
    {
        return Err(DEVICE_FAILED);
    }
    let uid = CString::new(source.device.as_str()).map_err(|_| MISSING)?;
    // Resolve the stable UID again after authorization: the OS can recycle device IDs.
    let find = || {
        unique(&devices()?)
            .into_iter()
            .find(|(_, d)| d.name == source.device)
            .map(|(id, _)| id)
            .ok_or(MISSING)
    };
    find()?;
    // SAFETY: no pointers or references cross the asynchronous permission dialog.
    authorize(mailbox, may_prompt, |request| unsafe {
        vc_audio_permission(i32::from(request))
    })?;
    let id = find()?;
    if mailbox.stop.load(Ordering::Acquire) {
        return Ok(());
    }
    // Re-query after consent, not from stale discovery metadata.
    let (rate, frames) = queue_format(source, native_format(id));
    if !(1..=48_000).contains(&frames) {
        return Err(FORMAT);
    }
    let mut samples = vec![0f32; frames as usize];
    // SAFETY: the queue copies the NUL-terminated UID before returning.
    let raw = unsafe { vc_audio_open(id, uid.as_ptr(), rate, frames) };
    let input = Queue(NonNull::new(raw).ok_or(FORMAT)?);
    mailbox.set_stream_format(rate, frames);
    let mut analyzer = InputAnalyzer::new(rate, 1);
    let mut received = Instant::now();
    let mut poll = received;
    while !mailbox.stop.load(Ordering::Acquire) {
        let mut age = 0;
        let mut gap = 0;
        // SAFETY: read only pumps this worker's run loop. No Rust pointer is retained.
        let len = unsafe {
            vc_audio_read(
                input.0.as_ptr(),
                samples.as_mut_ptr(),
                frames,
                &mut age,
                &mut gap,
            )
        };
        let now = Instant::now();
        // Some drivers omit timestamps. Never replay their queue after a suspended worker.
        if now.saturating_duration_since(poll) >= SIGNAL_TTL
            || now.saturating_duration_since(received) >= Duration::from_secs(3)
        {
            return Err(DEVICE_FAILED);
        }
        poll = now;
        if len < 0 || len as usize > samples.len() {
            return Err(MISSING);
        }
        if len == 0 || Duration::from_nanos(age) >= SIGNAL_TTL {
            continue;
        }
        let captured = now
            .checked_sub(Duration::from_nanos(age))
            .ok_or(DEVICE_FAILED)?;
        if gap != 0 || now.saturating_duration_since(received) >= SIGNAL_TTL {
            analyzer.reset();
            mailbox.note_dropout();
        }
        let band = band_from_code(selection.load(Ordering::Acquire));
        if analyzer.selection() != band {
            analyzer.set_selection(band);
        }
        let features = analyzer.process(&mut samples[..len as usize], mailbox);
        mailbox.publish_at(features, captured, SIGNAL_TTL)?;
        received = captured;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: u32, uid: &str, name: &str) -> Device {
        let mut row = Device {
            id,
            uid: [0; 513],
            name: [0; 513],
        };
        row.uid[..uid.len()].copy_from_slice(uid.as_bytes());
        row.name[..name.len()].copy_from_slice(name.as_bytes());
        row
    }

    #[test]
    fn input_samples_follow_hal_until_the_operator_overrides_them() {
        let mut input: AudioInputSource =
            serde_json::from_str(r#"{"backend":"core_audio","host":"Deck","device":"USB"}"#)
                .unwrap();
        assert_eq!(queue_format(&input, (88_200, 128)), (88_200, 128));
        input.set_buffer_samples(256);
        assert_eq!(queue_format(&input, (44_100, 64)), (44_100, 256));
        input.set_input_rate(96_000);
        assert_eq!(queue_format(&input, (44_100, 64)), (96_000, 256));
        input.set_input_rate(0);
        input.set_buffer_samples(0);
        assert_eq!(queue_format(&input, (0, 0)), (48_000, 512));
        assert_eq!((input.sample_rate_hz, input.buffer_frames), (0, 0));
    }

    #[test]
    fn core_audio_routes_by_uid_and_skips_ambiguous_names() {
        let rows = [
            device(8, "usb:01", "Deck"),
            device(9, "usb:02", "deck"),
            device(3, "dupe", "Line A"),
            device(4, "dupe", "Line B"),
            device(0, "invalid", "Missing"),
            device(5, "bad\n", "Invalid"),
            device(7, "USB:mic=1", "调音台"),
        ];
        let rows = unique(&rows);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, 7);
        assert_eq!(rows[0].1.name, "USB:mic=1");
        assert_eq!(rows[0].1.label, "调音台");
    }

    #[test]
    fn core_audio_no_permission_dialog_on_pad_trigger_or_stop() {
        let mailbox = Mailbox::default();
        assert_eq!(
            authorize(&mailbox, false, |request| {
                assert!(!request);
                0
            }),
            Err(AUTHORIZE_FIRST)
        );
        assert_eq!(authorize(&mailbox, false, |_| 1), Ok(()));
        assert_eq!(authorize(&mailbox, true, |_| -2), Err(MISSING_POLICY));
        assert_eq!(authorize(&mailbox, true, |_| -1), Err(PERMISSION));
        mailbox.stop.store(true, Ordering::Release);
        assert_eq!(
            authorize(&mailbox, true, |_| panic!("stopped")),
            Err(DEVICE_FAILED)
        );
    }
}
