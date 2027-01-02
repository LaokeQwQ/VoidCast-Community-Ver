//! The NDI sender never owns the live GPU. It receives at most one pending
//! frame and runs the vendor library in a separate process.
use super::*;
use crate::network;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Ipv4Addr;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;

mod flow;

struct Pending {
    image: Arc<RenderImage>,
    // None is an intentional heartbeat. Tag at offer, not completion:
    // the receiver may return in the middle of a UHD pipe write.
    rate_epoch: Option<u64>,
}

type Latest = Arc<Mutex<Option<Pending>>>;

const LEGACY_SIZE: [u32; 2] = crate::workspace::PROGRAM_SIZES[0];

// The stdin protocol is headerless. The process and sender must agree on
// one immutable size before the first byte, including when using an old helper.
fn frame_bytes(size: [u32; 2]) -> Option<usize> {
    crate::workspace::valid_ndi_size(size)
        .then(|| (size[0] * size[1] * 4) as usize)
}

// Keep a single 4K write from monopolizing the Windows child pipe while
// the helper is encoding. The protocol still carries exactly one BGRA frame:
// no extra header, no copies and no switching to a newer frame mid-write.
// The watchdog and rate meter surround the entire operation, not each chunk.
fn write_program_frame(out: &mut impl Write, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(windows)]
    if bytes.len() >= 16 * 1024 * 1024 {
        for part in bytes.chunks(4 * 1024 * 1024) {
            out.write_all(part)?;
        }
        return Ok(());
    }
    out.write_all(bytes)
}

fn confirmed_size(line: &str, size: [u32; 2]) -> bool {
    #[derive(serde::Deserialize)]
    struct Ready {
        ndi_available: bool,
        width: Option<u32>,
        height: Option<u32>,
    }
    frame_bytes(size).is_some()
        && serde_json::from_str::<Ready>(line).is_ok_and(|status| {
            status.ndi_available
                && match (status.width, status.height) {
                    (Some(w), Some(h)) => [w, h] == size,
                    (None, None) => size == LEGACY_SIZE,
                    _ => false,
                }
        })
}

fn status_stream(line: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Status {
        tx_status: Option<bool>,
    }
    serde_json::from_str::<Status>(line).is_ok_and(|s| s.tx_status == Some(true))
}

fn program_payload(frame: &RenderImage, size: [u32; 2]) -> Option<&[u8]> {
    let bytes = frame.as_bytes(0)?;
    let dimensions = frame.size(0);
    let actual = [u32::from(dimensions.width), u32::from(dimensions.height)];
    (actual == size && bytes.len() == frame_bytes(size)?).then_some(bytes)
}

// Allow the helper's 12 s SDK startup watchdog to report its own error first.
// Once ready, only the time spent writing a frame matters: periods with no
// output requested (such as priming the shared delay) are not a stall.
const START_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Traffic {
    Regular,
    Standby,
    Replacing,
    WaitingForWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Status {
    pub(super) connections: Option<u32>,
    pub(super) traffic: Traffic,
}

#[derive(Default)]
struct SendState {
    connections: flow::Connections,
    first_write: AtomicBool,
    rate: ndi_rate::Meter,
    writing: Mutex<Option<Instant>>,
    stopped: AtomicBool,
}

impl SendState {
    fn write_age(&self, now: Instant) -> Duration {
        self.writing
            .try_lock()
            .ok()
            .and_then(|since| *since)
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }

    fn stalled(&self, now: Instant) -> bool {
        self.write_age(now) >= WRITE_TIMEOUT
    }
}

pub(super) struct Sender {
    pub(super) session: u64,
    pub(super) size: [u32; 2],
    child: Option<Child>,
    frames: Latest,
    pace: flow::Pace,
    started: Instant,
    state: Arc<SendState>,
    wake: Option<mpsc::SyncSender<()>>,
    handshake: mpsc::Receiver<Result<(), String>>,
    pub(super) live: bool,
}

impl Sender {
    pub(super) fn start(ip: Ipv4Addr, size: [u32; 2]) -> Result<Self, String> {
        let [width, height] = size;
        if frame_bytes(size).is_none() {
            return Err(format!("Unsupported NDI Program size: {width}×{height}"));
        }
        let mut helper = network::helper().map_err(|e| e.to_string())?;
        helper
            .env("NDI_CONFIG_DIR", studio_dir().join("ndi"))
            .env("VOIDCAST_NDI_TX_STATUS", "1")
            .arg("--ndi-ip")
            .arg(ip.to_string())
            .arg("--config-dir")
            .arg(studio_dir().join("ndi"))
            .arg("--send-ndi");
        if size != LEGACY_SIZE {
            helper
                .arg(format!("--width={width}"))
                .arg(format!("--height={height}"));
        }
        let mut child = helper
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // SDK diagnostics are not protocol data. A verbose driver can fill
            // an undrained stderr pipe before emitting the ready handshake.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let frames: Latest = Arc::default();
        let latest = frames.clone();
        let (wake, wait) = mpsc::sync_channel(1);
        let (tx, handshake) = mpsc::channel();
        let stdout = child.stdout.take().ok_or("Missing NDI status channel")?;
        let mut stdin = child.stdin.take().ok_or("Missing NDI input channel")?;
        let state = Arc::new(SendState::default());
        let sender = Self {
            session: super::on_air::next_output_id(),
            size,
            child: Some(child),
            frames,
            pace: flow::Pace::default(),
            started: Instant::now(),
            state: state.clone(),
            wake: Some(wake),
            handshake,
            live: false,
        };
        let writer = move || {
            let mut line = String::new();
            let mut output = BufReader::new(stdout);
            let read = (&mut output).take(4096).read_line(&mut line);
            if !matches!(read, Ok(n) if n > 0) {
                let _ = tx.send(Err(
                    "NDI initialization failed. Check runtime and interface.".into(),
                ));
                return;
            }
            if !confirmed_size(&line, size) {
                let _ = tx.send(Err(format!(
                    "NDI helper did not confirm {width}×{height}; output stopped"
                )));
                return;
            }
            if status_stream(&line) {
                // Keep the *same* BufReader: the first receiver report may
                // already be buffered next to the handshake. Its reader owns
                // no frames and cannot delay the BGRA writer or GPUI.
                let feedback = state.clone();
                // If the OS refuses this optional thread the reporting
                // helper tolerates a closed stdout. No observations means
                // full cadence; do not stop the primary video path.
                let _ = thread::Builder::new()
                    .name("ndi-connections".into())
                    .spawn(move || {
                        flow::read_reports(output, |count| {
                            feedback.connections.observe(count, Instant::now())
                        });
                    });
            }
            if tx.send(Ok(())).is_err() {
                return;
            }
            let mut rate = state.rate.writer();
            while wait.recv().is_ok() {
                let Some(pending) = latest.lock().ok().and_then(|mut slot| slot.take()) else {
                    continue;
                };
                let Pending { image: frame, rate_epoch } = pending;
                if state.stopped.load(Ordering::Acquire) {
                    break;
                }
                let Some(bytes) = program_payload(&frame, size) else {
                    let _ = tx.send(Err(format!(
                        "Invalid NDI Program frame; expected {width}×{height} BGRA, output stopped"
                    )));
                    break;
                };
                if let Ok(mut writing) = state.writing.lock() {
                    *writing = Some(Instant::now());
                }
                let result = write_program_frame(&mut stdin, bytes);
                if let Ok(mut writing) = state.writing.lock() {
                    *writing = None;
                }
                if result.is_err() {
                    let _ = tx.send(Err("NDI output closed".into()));
                    break;
                }
                state.first_write.store(true, Ordering::Release);
                rate.frame(rate_epoch);
            }
        };
        thread::Builder::new()
            .name("ndi-program".into())
            .spawn(writer)
            .map_err(|e| e.to_string())?;
        Ok(sender)
    }

    pub(super) fn poll(&mut self) -> Result<(), String> {
        match self.handshake.try_recv() {
            Ok(Ok(())) => self.live = true,
            Ok(Err(e)) => return Err(e),
            Err(mpsc::TryRecvError::Disconnected) => return Err("NDI worker stopped".into()),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        // A delayed, frozen or idle desk may have no write in flight to see
        // a broken pipe. Never keep the output tally live after helper exit.
        if let Some(child) = self.child.as_mut() {
            if child.try_wait().map_err(|err| err.to_string())?.is_some() {
                self.child = None;
                self.live = false;
                return Err("NDI sender stopped".into());
            }
        }
        if !self.live {
            return if self.started.elapsed() >= START_TIMEOUT {
                Err("NDI initialization timed out".into())
            } else {
                Ok(())
            };
        }
        if self.state.stalled(Instant::now()) {
            return Err("NDI output timed out".into());
        }
        Ok(())
    }

    /// Unlike an ordinary Stop, do not give an in-progress write a grace
    /// period. Closing the queue alone cannot interrupt a blocked write_all.
    /// The helper is owned by this session; Drop reaps it off the UI thread.
    pub(super) fn emergency_cut(&mut self) {
        self.live = false;
        self.state.stopped.store(true, Ordering::Release);
        self.wake.take();
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
        }
    }

    // The helper can accept a stream before a delay queue has released
    // the first frame. Only a complete write counts as local submission.
    pub(super) fn submitted(&self) -> bool {
        self.live && self.state.first_write.load(Ordering::Acquire)
    }

    pub(super) fn status(&self) -> Status {
        self.status_at(Instant::now())
    }

    fn status_at(&self, now: Instant) -> Status {
        let feedback = self.state.connections.sample(now);
        let traffic = if self.state.write_age(now) >= Duration::from_millis(250) {
            Traffic::WaitingForWrite
        } else if feedback.standby && self.submitted() {
            Traffic::Standby
        } else if self.pace.crowded(now) {
            Traffic::Replacing
        } else {
            Traffic::Regular
        };
        Status {
            connections: feedback.count,
            traffic,
        }
    }

    // This is a hint, never a delivery decision. On the next tick, even
    // stale, ambiguous or contended feedback requests a fresh composition.
    pub(super) fn between_heartbeats(&self, now: Instant) -> bool {
        self.submitted() && !self.pace.heartbeat_due(now)
            && matches!(self.status_at(now).traffic, Traffic::Standby)
    }

    pub(super) fn fps(&self) -> Option<f32> {
        self.state.rate.fps(self.pace.rate_epoch)
    }

    pub(super) fn push(&mut self, frame: &Arc<RenderImage>) {
        self.push_at(frame, Instant::now());
    }

    fn push_at(&mut self, frame: &Arc<RenderImage>, now: Instant) {
        if !self.live {
            return;
        }
        let standby = self.state.connections.sample(now).standby;
        if !self.pace.allow(now, standby) {
            return;
        }
        let Ok(mut next) = self.frames.try_lock() else {
            if !standby {
                self.pace.record(now, false, true);
            }
            return;
        };
        let retired = next.replace(Pending {
            image: frame.clone(),
            rate_epoch: (!standby).then_some(self.pace.rate_epoch),
        });
        drop(next);
        self.pace.record(now, standby, retired.is_some());
        if let Some(wake) = &self.wake {
            let _ = wake.try_send(());
        }
        // The writer can take the new frame while the last UHD reference drops.
        drop(retired);
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        // A buffered wake can still be delivered after disconnect. Do not
        // transmit a final queued frame following an emergency cut.
        self.state.stopped.store(true, Ordering::Release);
        self.wake.take();
        if let Some(mut child) = self.child.take() {
            // Keep ownership on spawn failure, even if the OS refuses one
            // more thread. Never panic on an emergency cut.
            let (tx, rx) = mpsc::sync_channel::<Child>(1);
            let reaper = thread::Builder::new().name("ndi-stop".into()).spawn(move || {
                let Ok(mut child) = rx.recv() else { return; };
                for _ in 0..50 {
                    if child.try_wait().ok().flatten().is_some() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
            if reaper.is_ok() {
                match tx.send(child) {
                    Ok(()) => return,
                    Err(e) => child = e.0,
                }
            }
            if child.kill().is_ok() {
                let _ = child.wait();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_pipe_preserves_order_on_short_writes_and_stops_on_a_torn_frame() {
        const MIB: usize = 1024 * 1024;
        struct Sink<'a> {
            data: &'a [u8],
            pos: usize,
            stop: usize,
            errors: usize,
        }
        impl Write for Sink<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                #[cfg(windows)]
                assert!(bytes.len() <= 4 * MIB);
                if self.pos == self.stop {
                    self.errors += 1;
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                let n = bytes.len().min(513_931).min(self.stop - self.pos);
                assert_eq!(&bytes[..n], &self.data[self.pos..][..n]);
                self.pos += n;
                Ok(n)
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut data = vec![0u8; 17 * MIB + 32];
        for (index, block) in data.chunks_mut(4096).enumerate() {
            block[..8].copy_from_slice(&(index as u64).to_le_bytes());
        }
        let mut out = Sink { data: &data, pos: 0, stop: data.len(), errors: 0 };
        write_program_frame(&mut out, &data).unwrap();
        assert_eq!((out.pos, out.errors), (data.len(), 0));
        out.stop = 5 * MIB + 64;
        out.pos = 0;
        let err = write_program_frame(&mut out, &data).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
        assert_eq!((out.pos, out.errors), (out.stop, 1));
    }

    #[test]
    fn program_pipe_negotiates_only_the_approved_sizes() {
        let legacy = r#"{"message":"VoidCast Program","ndi_available":true}"#;
        assert!(confirmed_size(legacy, LEGACY_SIZE));
        assert!(!confirmed_size(legacy, [1280, 720]));
        for size in crate::workspace::PROGRAM_SIZES
            .into_iter()
            .chain([[1080, 1920], [1920, 720], [1366, 767], [640, 360], [8192, 1080]])
        {
            let [width, height] = size;
            let ready = serde_json::json!({
                "ndi_available": true, "width": width, "height": height,
            })
            .to_string();
            assert!(confirmed_size(&ready, size));
            assert!(!confirmed_size(&ready, [height, width]));
            assert_eq!(frame_bytes(size), Some((width * height * 4) as usize));
        }
        assert!(!confirmed_size(
            r#"{"ndi_available":true,"width":768}"#,
            LEGACY_SIZE
        ));
        assert!(!confirmed_size(r#"{"ndi_available":false}"#, LEGACY_SIZE));
        for size in [[0, 0], [1919, 720], [8192, 1081], [u32::MAX, u32::MAX]] {
            assert_eq!(frame_bytes(size), None);
        }
    }

    #[test]
    fn program_payload_rejects_a_size_change_even_for_equal_byte_counts() {
        let image = |w, h| {
            crate::gpu_preview::bgra_bytes_to_render_image(
                w,
                h,
                vec![0; frame_bytes(LEGACY_SIZE).unwrap()],
            )
            .unwrap()
        };
        let valid = image(768, 432);
        assert_eq!(
            program_payload(&valid, LEGACY_SIZE).unwrap().len(),
            768 * 432 * 4
        );
        assert!(program_payload(&valid, [1280, 720]).is_none());
        assert!(program_payload(&image(432, 768), LEGACY_SIZE).is_none());
        // ImageBuffer can retain excess backing bytes. Never send padding
        // down a headerless pipe: it would shift every subsequent frame.
        if let Some(padded) = crate::gpu_preview::bgra_bytes_to_render_image(
            768,
            432,
            vec![0; frame_bytes(LEGACY_SIZE).unwrap() + 4],
        ) {
            assert!(program_payload(&padded, LEGACY_SIZE).is_none());
        }
    }

    #[test]
    fn watchdog_counts_only_a_blocked_write() {
        let state = SendState::default();
        let start = Instant::now();
        assert!(!state.stalled(start + START_TIMEOUT));
        *state.writing.lock().unwrap() = Some(start);
        assert!(!state.stalled(start + Duration::from_millis(250)));
        assert!(state.stalled(start + WRITE_TIMEOUT));
        *state.writing.lock().unwrap() = None;
        assert!(!state.stalled(start + START_TIMEOUT));
    }

    #[test]
    fn handshake_and_failure_are_observed_even_without_released_frames() {
        let (tx, handshake) = mpsc::channel();
        let mut sender = Sender {
            session: 1,
            size: LEGACY_SIZE,
            child: None,
            started: Instant::now(),
            frames: Arc::default(),
            pace: flow::Pace::default(),
            state: Arc::default(),
            wake: None,
            handshake,
            live: false,
        };
        tx.send(Ok(())).unwrap();
        sender.poll().unwrap();
        assert!(sender.live);
        assert!(!sender.submitted());
        assert!(sender.frames.lock().unwrap().is_none());
        tx.send(Err("offline".into())).unwrap();
        assert_eq!(sender.poll().unwrap_err(), "offline");
    }

    #[test]
    fn idle_sender_detects_an_exited_helper_without_a_pending_write() {
        // Run an empty test filter in a child, never a real NDI process.
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let child = command.args(["--exact", "ndi-empty-fixture"])
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn().unwrap();
        let (_alive, handshake) = mpsc::channel();
        let mut sender = Sender {
            session: 2,
            size: LEGACY_SIZE,
            child: Some(child),
            started: Instant::now(),
            frames: Arc::default(),
            pace: flow::Pace::default(),
            state: Arc::default(),
            wake: None,
            handshake,
            live: true,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while sender.poll().is_ok() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!sender.live && sender.child.is_none());
    }

    #[test]
    fn emergency_cut_interrupts_the_helper_before_sender_drop() {
        const FIXTURE: &str = "VOIDCAST_TEST_NDI_BLOCKING_HELPER";
        if std::env::var_os(FIXTURE).is_some() {
            // Our own test subprocess; no network, device or SDK involved.
            let _ = std::io::stdin().read_exact(&mut [0; 1]);
            return;
        }
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command.arg("emergency_cut_interrupts_the_helper_before_sender_drop")
            .env(FIXTURE, "1")
            .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
            .spawn().unwrap();
        let _input = child.stdin.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let (_alive, handshake) = mpsc::channel();
        let mut sender = Sender {
            session: 4,
            size: LEGACY_SIZE,
            child: Some(child),
            started: Instant::now(),
            frames: Arc::default(),
            pace: flow::Pace::default(),
            state: Arc::default(),
            wake: Some(tx),
            handshake,
            live: true,
        };
        sender.emergency_cut();
        assert!(!sender.live);
        assert!(sender.state.stopped.load(Ordering::Acquire));
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if let Some(status) = sender.child.as_mut().unwrap().try_wait().unwrap() {
                assert!(!status.success());
                break;
            }
            assert!(Instant::now() < deadline, "the helper is still accepting frames");
            thread::sleep(Duration::from_millis(5));
        }
        sender.emergency_cut(); // already reaped
    }

    #[test]
    fn a_full_wake_slot_still_delivers_only_the_latest_frame() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (_alive, handshake) = mpsc::channel();
        let frames: Latest = Arc::default();
        let mut sender = Sender {
            session: 1,
            size: LEGACY_SIZE,
            child: None,
            started: Instant::now(),
            frames: frames.clone(),
            pace: flow::Pace::default(),
            state: Arc::default(),
            wake: Some(tx),
            handshake,
            live: true,
        };
        let image = |byte| {
            crate::gpu_preview::bgra_bytes_to_render_image(
                LEGACY_SIZE[0],
                LEGACY_SIZE[1],
                vec![byte; frame_bytes(LEGACY_SIZE).unwrap()],
            )
            .unwrap()
        };
        let first = image(1);
        let last = image(2);
        let retired = Arc::downgrade(&first);
        sender.push(&first);
        drop(first);
        assert_eq!(retired.strong_count(), 1);

        let held = frames.lock().unwrap();
        sender.push(&last); // Never block the desk on a busy writer.
        assert_eq!(Arc::strong_count(&last), 1);
        drop(held);
        sender.push(&last);
        assert_eq!(retired.strong_count(), 0);
        assert_eq!(Arc::strong_count(&last), 2);
        assert_eq!(rx.try_recv(), Ok(()));
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));
        let delivered = frames.lock().unwrap().take().unwrap();
        assert!(Arc::ptr_eq(&last, &delivered.image));
        assert_eq!(delivered.rate_epoch, Some(sender.pace.rate_epoch));

        sender.emergency_cut();
        sender.push(&last);
        assert!(frames.lock().unwrap().is_none());
        assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
    }

    #[test]
    fn optional_reports_share_the_handshake_buffer_and_preserve_legacy_helpers() {
        let mut input = BufReader::new(
            &b"{\"ndi_available\":true,\"tx_status\":true}\n{\"receivers\":1}\n"[..],
        );
        let mut line = String::new();
        (&mut input).take(4096).read_line(&mut line).unwrap();
        assert!(confirmed_size(&line, LEGACY_SIZE));
        assert!(status_stream(&line));
        let mut seen = Vec::new();
        flow::read_reports(input, |n| seen.push(n));
        assert_eq!(seen, [Some(1), None]);
        assert!(!status_stream(r#"{"ndi_available":true}"#));
        assert!(!status_stream(r#"{"tx_status":"true"}"#));
    }

    #[test]
    fn standby_does_not_pin_new_frames_and_the_first_subscriber_gets_the_latest() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (_alive, handshake) = mpsc::channel();
        let t = Instant::now();
        let size = [64, 64];
        let mut sender = Sender {
            session: 6,
            size,
            child: None,
            started: t,
            frames: Arc::default(),
            pace: flow::Pace::default(),
            state: Arc::default(),
            wake: Some(tx),
            handshake,
            live: true,
        };
        let image = |c| {
            crate::gpu_preview::bgra_bytes_to_render_image(64, 64, vec![c; 64 * 64 * 4]).unwrap()
        };
        let first = image(1);
        let newest = image(2);
        sender.state.connections.observe(Some(0), t);
        let at = t + Duration::from_millis(750);
        sender.state.connections.observe(Some(0), at);
        let previous = sender.pace.rate_epoch;
        sender.push_at(&first, at);
        assert_eq!(rx.try_recv(), Ok(()));
        let pending = sender.frames.lock().unwrap().take().unwrap();
        assert!(Arc::ptr_eq(&pending.image, &first));
        assert_eq!(pending.rate_epoch, None);
        assert_ne!(sender.pace.rate_epoch, previous);
        assert!(!sender.submitted());
        assert!(!sender.between_heartbeats(at));
        sender.state.first_write.store(true, Ordering::Release);
        assert_eq!(sender.status_at(at).traffic, Traffic::Standby);
        assert!(sender.between_heartbeats(at));
        assert!(sender.between_heartbeats(at + Duration::from_millis(249)));
        assert!(!sender.between_heartbeats(at + Duration::from_millis(250)));
        let next = at + Duration::from_millis(16);
        sender.push_at(&newest, next);
        assert!(sender.frames.lock().unwrap().is_none());
        assert_eq!(Arc::strong_count(&newest), 1);
        sender.state.connections.observe(Some(1), next);
        assert!(!sender.between_heartbeats(next));
        sender.push_at(&newest, next);
        assert_eq!(sender.status_at(next).connections, Some(1));
        assert_eq!(rx.try_recv(), Ok(()));
        let resumed = sender.frames.lock().unwrap().take().unwrap();
        assert!(Arc::ptr_eq(&resumed.image, &newest));
        assert_eq!(resumed.rate_epoch, Some(sender.pace.rate_epoch));
        *sender.state.writing.lock().unwrap() = Some(next);
        let delayed = next + Duration::from_millis(300);
        assert_eq!(sender.status_at(delayed).traffic, Traffic::WaitingForWrite);
        assert!(!sender.state.stalled(delayed));
        *sender.state.writing.lock().unwrap() = None;
        assert_eq!(sender.status_at(delayed).traffic, Traffic::Regular);
        sender.emergency_cut();
        assert!(!sender.submitted());
    }

    #[test]
    fn drop_revokes_pending_frame_and_closes_wake_channel() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (_, handshake) = mpsc::channel();
        let state = Arc::new(SendState::default());
        tx.try_send(()).unwrap();
        drop(Sender {
            session: 1,
            size: LEGACY_SIZE,
            child: None,
            started: Instant::now(),
            frames: Arc::default(),
            pace: flow::Pace::default(),
            state: state.clone(),
            wake: Some(tx),
            handshake,
            live: true,
        });
        assert!(rx.try_recv().is_ok());
        assert!(state.stopped.load(Ordering::Acquire));
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
}
