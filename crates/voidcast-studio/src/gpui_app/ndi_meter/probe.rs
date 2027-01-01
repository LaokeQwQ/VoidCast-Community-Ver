//! The NDI loopback owns its own helper. GPUI only exchanges cancellation and
//! a typed result; no SDK calls, child waits or pipe reads on the render thread.
use std::{
    io::Read,
    process::{Child, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(26);
const STEP: Duration = Duration::from_millis(25);
const MAX_REPORT: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::gpui_app) enum Fault {
    Timeout,
    Unavailable,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::gpui_app) struct Report {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub target_fps: u32,
    pub sent: u32,
    pub received: u32,
    pub missing: u32,
    pub repeats: u32,
    pub elapsed_ms: u64,
    pub send_fps: f64,
    pub receive_fps: f64,
    pub p95_ms: f64,
    pub raw_mbps: f64,
}

type Outcome = Result<Report, Fault>;

#[derive(Default)]
pub(in crate::gpui_app) struct Probe {
    active: Option<Running>,
    result: Option<Outcome>,
}

struct Running {
    since: Instant,
    // The only sender. Dropping the view also cancels the worker.
    keep_alive: Option<Sender<()>>,
    reply: Receiver<Outcome>,
}

impl Probe {
    pub fn start(&mut self, size: [u32; 2]) -> bool {
        if self.busy() {
            return false;
        }
        self.result = None;
        if !crate::workspace::valid_ndi_size(size) {
            self.result = Some(Err(Fault::Invalid));
            return false;
        }

        let since = Instant::now();
        let (keep_alive, stop) = mpsc::channel();
        let (tx, reply) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("ndi-test".into())
            .spawn(move || {
                let _ = tx.send(run(size, since, stop));
            });
        if worker.is_err() {
            self.result = Some(Err(Fault::Unavailable));
            return false;
        }
        self.active = Some(Running {
            since,
            keep_alive: Some(keep_alive),
            reply,
        });
        true
    }

    pub fn cancel(&mut self) {
        if let Some(job) = &mut self.active {
            job.keep_alive = None;
        }
    }

    pub fn clear(&mut self) {
        self.cancel();
        self.result = None;
    }

    pub fn poll(&mut self) {
        let Some(job) = &self.active else { return };
        let result = match job.reply.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(Fault::Unavailable),
            Ok(value) => value,
        };
        // Cancellation wins even if the worker raced us and posted a success.
        self.result = job.keep_alive.is_some().then_some(result);
        self.active = None;
    }

    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn outcome(&self) -> Option<Outcome> {
        self.result
    }

    pub fn elapsed(&self) -> Duration {
        self.active
            .as_ref()
            .map_or(Duration::ZERO, |job| job.since.elapsed())
    }
}

// Only the worker owns this handle. Reap on every early return, including
// failure to spawn the pipe reader. Never terminate an unrelated NDI session.
struct TestChild(Child);

impl Drop for TestChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn run(size: [u32; 2], since: Instant, stop: Receiver<()>) -> Outcome {
    let mut cmd = crate::network::helper().map_err(|_| Fault::Unavailable)?;
    if since.elapsed() >= TIMEOUT {
        return Err(Fault::Timeout);
    }
    if !matches!(stop.try_recv(), Err(TryRecvError::Empty)) {
        return Err(Fault::Unavailable);
    }
    let mut helper = TestChild(
        cmd.arg("--test-ndi")
            .arg("--width")
            .arg(size[0].to_string())
            .arg("--height")
            .arg(size[1].to_string())
            .env_remove("NDI_CONFIG_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Fault::Unavailable)?,
    );

    // Drain concurrently so a faulty helper cannot fill a pipe and defeat
    // the timeout. Do not block on EOF if the child hangs in SDK teardown.
    let stdout = helper.0.stdout.take().ok_or(Fault::Unavailable)?;
    let reader = thread::Builder::new()
        .name("ndi-test-report".into())
        .spawn(move || read_report(stdout, size))
        .map_err(|_| Fault::Unavailable)?;
    loop {
        let remaining = TIMEOUT.saturating_sub(since.elapsed());
        if remaining.is_zero() {
            return Err(Fault::Timeout);
        }
        if let Some(status) = helper.0.try_wait().map_err(|_| Fault::Unavailable)? {
            if !status.success() {
                return Err(Fault::Unavailable);
            }
            if reader.is_finished() {
                return reader.join().unwrap_or(Err(Fault::Unavailable));
            }
        }
        if !matches!(
            stop.recv_timeout(STEP.min(remaining)),
            Err(RecvTimeoutError::Timeout)
        ) {
            // EOF is the helper's stop signal. Give it a brief opportunity
            // to release the local receiver/sender before forced cleanup.
            drop(helper.0.stdin.take());
            let grace = Instant::now();
            while grace.elapsed() < Duration::from_millis(500)
                && since.elapsed() < TIMEOUT
                && matches!(helper.0.try_wait(), Ok(None))
            {
                thread::sleep(STEP);
            }
            return Err(Fault::Unavailable);
        }
    }
}

fn read_report(stdout: impl Read, size: [u32; 2]) -> Outcome {
    let mut bytes = Vec::new();
    stdout
        .take(MAX_REPORT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Fault::Unavailable)?;
    if bytes.len() > MAX_REPORT {
        return Err(Fault::Invalid);
    }
    let line = bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(&bytes);
    if !line.starts_with(b"{") || line.contains(&b'\r') || line.contains(&b'\n') {
        return Err(Fault::Invalid);
    }
    let r: Report = serde_json::from_slice(line).map_err(|_| Fault::Invalid)?;
    // Version 1 sends at most 360 frames in six seconds. The final SDK
    // call can outlast the window; count it in the elapsed time.
    if r.version != 1
        || [r.width, r.height] != size
        || r.target_fps != 60
        || !(2..=360).contains(&r.sent)
        || !(2..=r.sent).contains(&r.received)
        || r.missing != r.sent - r.received
        || !(6000..=19000).contains(&r.elapsed_ms)
        || !(0.0..=23000.0).contains(&r.p95_ms)
    {
        return Err(Fault::Invalid);
    }
    // Check the reported rates against unique frames in the measured window.
    // Raw BGRA throughput is not the compressed bitrate on the wire.
    let fps = |frames: u32| f64::from(frames) * 1000.0 / r.elapsed_ms as f64;
    let raw = fps(r.received) * f64::from(r.width) * f64::from(r.height) * 32.0 / 1_000_000.0;
    let close = |value: f64, expected: f64| {
        value > 0.0 && (value - expected).abs() <= 0.01_f64.max(expected * 0.001)
    };
    if r.send_fps > 60.0
        || !close(r.send_fps, fps(r.sent))
        || !close(r.receive_fps, fps(r.received))
        || r.receive_fps > r.send_fps
        || !close(r.raw_mbps, raw)
    {
        return Err(Fault::Invalid);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [u32; 2] = [1920, 1080];
    const VALID: &str = r#"{"version":1,"width":1920,"height":1080,"target_fps":60,"sent":360,"received":359,"missing":1,"repeats":3,"elapsed_ms":6000,"send_fps":60.0,"receive_fps":59.83,"p95_ms":20.41,"raw_mbps":3970.6}"#;

    #[test]
    fn rate_check_uses_unique_frames_not_repeats() {
        for terminator in ["", "\n", "\r\n"] {
            let report = read_report(format!("{VALID}{terminator}").as_bytes(), SIZE).unwrap();
            assert_eq!(
                (report.received, report.missing, report.repeats),
                (359, 1, 3)
            );
        }
        assert_eq!(
            read_report(VALID.as_bytes(), [1280, 720]),
            Err(Fault::Invalid)
        );
        for (field, value) in [
            ("version", 2),
            ("target_fps", 30),
            ("elapsed_ms", 0),
            ("sent", 361),
            ("received", 361),
            ("missing", 2),
            ("p95_ms", -1),
            ("raw_mbps", 400),
            ("send_fps", 70),
            ("receive_fps", 50),
            ("extra", 0),
        ] {
            let mut json: serde_json::Value = serde_json::from_str(VALID).unwrap();
            json[field] = value.into();
            assert_eq!(
                read_report(json.to_string().as_bytes(), SIZE),
                Err(Fault::Invalid),
                "{field}"
            );
        }
    }

    #[test]
    fn accepts_only_one_bounded_json_line() {
        for text in [
            String::new(),
            format!("{VALID}\n\n"),
            format!("{VALID}\n{VALID}"),
            format!("notice\n{VALID}"),
            format!("{VALID}{}", " ".repeat(MAX_REPORT)),
        ] {
            assert_eq!(read_report(text.as_bytes(), SIZE), Err(Fault::Invalid));
        }
    }

    #[test]
    #[ignore = "requires a staged voidcast-network helper and the NDI runtime"]
    fn staged_loopback_can_cancel_reap_and_restart() {
        fn drain(probe: &mut Probe, deadline: Duration) {
            let start = Instant::now();
            while probe.busy() {
                assert!(start.elapsed() < deadline);
                thread::sleep(STEP);
                probe.poll();
            }
        }
        let mut probe = Probe::default();
        let size = [1920, 1080];
        assert!(probe.start(size));
        thread::sleep(Duration::from_millis(400));
        probe.cancel();
        assert!(!probe.start(size));
        drain(&mut probe, Duration::from_secs(4));
        assert!(probe.outcome().is_none());

        assert!(probe.start(size));
        drain(&mut probe, TIMEOUT + Duration::from_secs(2));
        let report = probe.outcome().unwrap().unwrap();
        assert_eq!([report.width, report.height], size);
        assert!(report.received > 0);
        eprintln!("{report:?}");
        probe.clear();
        assert!(probe.outcome().is_none());
    }

    #[test]
    fn rejects_unsupported_sizes_before_launch() {
        let mut probe = Probe::default();
        for size in [[0, 0], [1919, 1080], [8192, 2160], [u32::MAX, 64]] {
            assert!(!probe.start(size));
            assert_eq!(probe.outcome(), Some(Err(Fault::Invalid)));
            assert!(!probe.busy());
        }
        probe.clear();
        assert_eq!(probe.outcome(), None);
        assert_eq!(probe.elapsed(), Duration::ZERO);
    }

    #[test]
    fn no_restart_until_reaped_and_no_late_results_after_cancel() {
        let (keep_alive, stop) = mpsc::channel();
        let (tx, reply) = mpsc::sync_channel(1);
        let mut probe = Probe {
            active: Some(Running {
                since: Instant::now(),
                keep_alive: Some(keep_alive),
                reply,
            }),
            result: None,
        };
        probe.poll();
        assert!(!probe.start(SIZE));
        probe.cancel();
        assert_eq!(stop.try_recv(), Err(TryRecvError::Disconnected));
        assert!(probe.busy());
        tx.send(read_report(VALID.as_bytes(), SIZE)).unwrap();
        probe.poll();
        assert!(!probe.busy());
        assert_eq!(probe.outcome(), None);
    }
}
