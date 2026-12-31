//! Local, explicit, unsaved video inputs. One session owns the sole live layer
//! override. A new session never reuses a previous producer's mailbox.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
pub(super) mod audio;
mod audio_ui;
mod camera;
mod panel;
mod wgc;

mod issue;
use issue::Issue;

const START_FAILED: Issue = Issue::translated(crate::msg::inputs::CANNOT_START_CAPTURE_WORKER);
const SIGNAL_LOST: Issue = Issue::translated(crate::msg::inputs::SIGNAL_LOST_CHECK_SOURCE_PREVIEW_AGAIN);
const NO_FRAME: Issue = Issue::translated(crate::msg::inputs::NO_FIRST_FRAME_CHECK_DEVICE_WINDOW);
const UNSUPPORTED_SIZE: Issue = Issue::translated(crate::msg::inputs::FRAME_TOO_LARGE_RESIZE_WINDOW_CHOOSE);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    width: u32,
    height: u32,
}
impl Shape {
    fn new(width: u32, height: u32) -> Result<Self, Issue> {
        if (1..=4096).contains(&width)
            && (1..=4096).contains(&height)
            && width * height <= 4096 * 2304
        {
            Ok(Self { width, height })
        } else {
            Err(UNSUPPORTED_SIZE)
        }
    }
    fn bytes(self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

#[derive(Clone)]
struct Frame {
    shape: Shape,
    pixels: Arc<Vec<u8>>,
    time: Instant,
}

impl Frame {
    /// Low-cost sampling for the F8 monitor only. No full-size frame passes
    /// through GPUI's UI atlas, and program textures never use this thumbnail.
    fn thumbnail(&self) -> Option<Arc<RenderImage>> {
        let Shape {
            width: w,
            height: h,
        } = self.shape;
        let scale = (w as f64 / 192.).max(h as f64 / 108.).max(1.);
        let width = ((w as f64 / scale).round() as u32).max(1);
        let height = ((h as f64 / scale).round() as u32).max(1);
        let mut dst = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            let row = (y * h / height) * w;
            for x in 0..width {
                let pos = ((row + x * w / width) * 4) as usize;
                let color = &self.pixels[pos..pos + 4];
                let a = u16::from(color[3]);
                for v in &color[..3] {
                    dst.push(((u16::from(*v) * a + 127) / 255) as u8);
                }
                dst.push(color[3]);
            }
        }
        crate::gpu_preview::bgra_bytes_to_render_image(width, height, dst)
    }
    fn send_to(&self, gpu: &mut GpuPreviewPipeline, layer: usize) {
        gpu.set_live_input(Some((
            STAGE_LAYERS[layer],
            self.shape.width,
            self.shape.height,
            self.pixels.clone(),
        )));
    }
}

/// The UI never waits for GPU map, process I/O, or a producer's mutex.
/// At most one pending frame and one reusable buffer, even if minimized.
#[derive(Default)]
struct Feed {
    stop: AtomicBool,
    next: Mutex<Option<Frame>>,
    spare: Mutex<Option<Vec<u8>>>,
}
impl Feed {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn buffer(&self, shape: Shape) -> Vec<u8> {
        self.spare
            .try_lock()
            .ok()
            .and_then(|mut s| s.take())
            .filter(|buf| buf.len() == shape.bytes())
            .unwrap_or_else(|| vec![0; shape.bytes()])
    }
    fn recycle(&self, frame: Frame) {
        if let Ok(buf) = Arc::try_unwrap(frame.pixels) {
            if let Ok(mut spare) = self.spare.try_lock() {
                *spare = Some(buf);
            }
        }
    }
    fn publish(&self, shape: Shape, pixels: Vec<u8>) -> Result<(), Issue> {
        if self.stopped() || pixels.len() != shape.bytes() {
            return Err(SIGNAL_LOST);
        }
        let prev = self.next.lock().map_err(|_| SIGNAL_LOST)?.replace(Frame {
            shape,
            pixels: Arc::new(pixels),
            time: Instant::now(),
        });
        if let Some(old) = prev {
            self.recycle(old);
        }
        Ok(())
    }
    fn take(&self) -> Option<Frame> {
        self.next.try_lock().ok()?.take()
    }
}

enum Source {
    Window(windows::Graphics::Capture::GraphicsCaptureItem),
    Video(String, camera::Profile),
    Scan,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Window,
    Video,
    Scan,
}
impl Source {
    fn kind(&self) -> Kind {
        match self {
            Self::Window(_) => Kind::Window,
            Self::Video(..) => Kind::Video,
            Self::Scan => Kind::Scan,
        }
    }
}
type Finished = Result<camera::Devices, Issue>;
struct Session {
    feed: Arc<Feed>,
    status: mpsc::Receiver<Finished>,
    kind: Kind,
    started: Instant,
}
impl Session {
    fn spawn(source: Source) -> Result<Self, Issue> {
        let kind = source.kind();
        let feed = Arc::new(Feed::default());
        let producer = feed.clone();
        let (tx, status) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("stage-input".into())
            .spawn(move || {
                let result = match source {
                    Source::Window(item) => wgc::capture(item, &producer).and(Err(SIGNAL_LOST)),
                    Source::Video(name, profile) => {
                        camera::capture(&name, profile, &producer).and(Err(SIGNAL_LOST))
                    }
                    Source::Scan => camera::scan(&producer),
                };
                let _ = tx.send(result);
            })
            .map_err(|_| START_FAILED)?;
        Ok(Self {
            kind,
            feed,
            status,
            started: Instant::now(),
        })
    }
    fn done(&self) -> Option<Finished> {
        match self.status.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(SIGNAL_LOST)),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.feed.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Panel {
    run: Option<Session>,
    devices: Option<camera::Devices>,
    selected: usize,
    profile: camera::Profile,
    issue: Option<Issue>,
    layer: usize,
    last: Option<Frame>,
    last_thumb: Option<Instant>,
    attached: bool,
    picking: bool,
    serial: u64,
}

impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.picking || self.run.is_some()
    }

    pub(super) fn monitoring_only(&self) -> bool {
        self.busy() && !self.attached
    }

    fn start(&mut self, source: Source) {
        if self.busy() {
            return;
        }
        self.issue = None;
        if source.kind() == Kind::Scan {
            self.devices = None;
            self.selected = 0;
        }
        match Session::spawn(source) {
            Ok(task) => self.run = Some(task),
            Err(issue) => self.issue = Some(issue),
        }
    }
    fn end_pick(&mut self, serial: u64) -> bool {
        if !self.picking || serial != self.serial {
            return false;
        }
        self.picking = false;
        true
    }
    pub(super) fn stop(&mut self, gpu: &mut GpuPreviewPipeline) {
        self.picking = false;
        self.serial = self.serial.wrapping_add(1);
        self.run = None;
        self.last = None;
        self.last_thumb = None;
        self.issue = None;
        gpu.set_input_monitor(None);
        if std::mem::take(&mut self.attached) {
            gpu.set_live_input(None);
        }
    }

    fn switch_layer(&mut self, gpu: &mut GpuPreviewPipeline) -> bool {
        if self.attached {
            self.attached = false;
            gpu.set_live_input(None);
            return true;
        }
        let Some(frame) = self.last.as_ref() else {
            return false;
        };
        let Some(run) = self.run.as_ref() else {
            return false;
        };
        if run.kind == Kind::Scan
            || run.feed.stopped()
            || (run.kind == Kind::Video && frame.time.elapsed() >= Duration::from_secs(1))
        {
            return false;
        }
        frame.send_to(gpu, self.layer);
        self.attached = true;
        true
    }
    fn poll(&mut self, gpu: &mut GpuPreviewPipeline, visible: bool) -> Option<Issue> {
        let run = self.run.as_ref()?;
        let finished = run.done().or_else(|| {
            if run.kind != Kind::Scan
                && self.last.is_none()
                && run.started.elapsed() >= Duration::from_secs(12)
            {
                Some(Err(NO_FRAME))
            } else {
                None
            }
        });
        if let Some(result) = finished {
            self.stop(gpu);
            match result {
                Ok(devices) => self.devices = Some(devices),
                Err(issue) => {
                    self.issue = Some(issue);
                    return Some(issue);
                }
            }
            return None;
        }
        if let Some(frame) = run.feed.take() {
            if self.attached {
                frame.send_to(gpu, self.layer);
            }
            if let Some(old) = self.last.replace(frame) {
                run.feed.recycle(old);
            }
        }
        // A static application window may legitimately not issue any new
        // presents. A video device is different: its clock must keep moving.
        if run.kind == Kind::Video
            && self
                .last
                .as_ref()
                .is_some_and(|f| f.time.elapsed() > Duration::from_secs(3))
        {
            self.stop(gpu);
            self.issue = Some(SIGNAL_LOST);
            return Some(SIGNAL_LOST);
        }
        if visible
            && self
                .last_thumb
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
        {
            if let Some(current) = self
                .last
                .as_ref()
                .filter(|f| self.last_thumb.is_none_or(|t| f.time > t))
            {
                gpu.set_input_monitor(current.thumbnail());
                self.last_thumb = Some(Instant::now());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_limit_latest_wins_and_reuses_only_exclusive_buffers() {
        assert!(Shape::new(0, 200).is_err());
        assert!(Shape::new(u32::MAX, u32::MAX).is_err());
        assert!(Shape::new(4096, 4096).is_err());
        assert!(Shape::new(2160, 3840).is_ok());
        let shape = Shape::new(3, 2).unwrap();
        let feed = Feed::default();
        assert_eq!(feed.publish(shape, vec![1; 23]), Err(SIGNAL_LOST));
        feed.publish(shape, vec![4; 24]).unwrap();
        feed.publish(shape, vec![5; 24]).unwrap();
        let next = feed.take().unwrap();
        assert_eq!(next.pixels[0], 5);
        assert!(feed.take().is_none());
        let reused = feed.buffer(shape);
        assert_eq!(reused, [4; 24]);
        let held = next.clone();
        feed.recycle(next);
        assert_eq!(feed.buffer(shape), [0; 24]);
        assert!(held.thumbnail().is_some());
        feed.stop.store(true, Ordering::Release);
        assert_eq!(feed.publish(shape, vec![0; 24]), Err(SIGNAL_LOST));
    }
    #[test]
    fn permission_cannot_reappear_and_lost_worker_restores_original_layer() {
        let mut gpu = GpuPreviewPipeline::new();
        let mut panel = Panel {
            picking: true,
            ..Default::default()
        };
        let serial = panel.serial;
        panel.stop(&mut gpu);
        panel.picking = true;
        assert!(!panel.end_pick(serial));
        assert!(panel.end_pick(panel.serial));
        let (tx, status) = mpsc::channel();
        let feed = Arc::new(Feed::default());
        panel.run = Some(Session {
            feed: feed.clone(),
            status,
            kind: Kind::Window,
            started: Instant::now(),
        });
        assert!(panel.monitoring_only());
        let shape = Shape::new(4, 2).unwrap();
        feed.publish(shape, vec![255; 32]).unwrap();
        panel.poll(&mut gpu, true);
        assert!(gpu.input_monitor.is_some());
        assert_eq!(gpu.live_input_layer(), None);
        assert!(panel.switch_layer(&mut gpu));
        assert_eq!(gpu.live_input_layer(), Some(STAGE_LAYERS[0]));
        assert!(!panel.monitoring_only());
        feed.publish(shape, vec![11; 32]).unwrap();
        drop(tx);
        assert_eq!(panel.poll(&mut gpu, true), Some(SIGNAL_LOST));
        assert!(feed.stopped());
        assert!(!panel.busy());
        assert_eq!(gpu.live_input_layer(), None);
        assert!(gpu.input_monitor.is_none());
    }
}
