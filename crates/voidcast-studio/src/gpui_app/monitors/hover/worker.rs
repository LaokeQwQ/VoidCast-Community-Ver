//! A single cancellable sample. Player creation, sampling, and destruction
//! (including reaping the child) are never on the UI or output clock.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, TryRecvError},
};
use voidcast_native::media::{LocalMediaPlayer, MediaKind};

static BUSY: AtomicBool = AtomicBool::new(false);

struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

pub(in crate::gpui_app) struct Sample {
    cancel: Arc<AtomicBool>,
    frames: mpsc::Receiver<Arc<RenderImage>>,
    worker: std::thread::Thread,
}

impl Drop for Sample {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.worker.unpark();
    }
}

impl Sample {
    pub(in crate::gpui_app) fn busy() -> bool {
        BUSY.load(Ordering::Acquire)
    }

    pub(in crate::gpui_app) fn start(path: &str, range: (f32, f32)) -> Option<Self> {
        Self::launch(Path::new(path), Some(range))
    }

    /// The file shelf shares the single permit with every other hover source,
    /// even while a cancelled player is still shutting down on its worker.
    pub(in crate::gpui_app) fn poster(path: &Path) -> Option<Self> {
        Self::launch(path, None)
    }

    fn launch(path: &Path, range: Option<(f32, f32)>) -> Option<Self> {
        if BUSY.swap(true, Ordering::AcqRel) {
            return None;
        }
        let permit = Permit;
        let path = path.to_owned();
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = cancel.clone();
        let (send, frames) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("voidcast-hover".into())
            .spawn(move || {
                let _permit = permit;
                let done = || stopped.load(Ordering::Acquire);
                // Never follow a network share, reparse point or a file outside
                // the application's normal local media extension policy.
                let Some(file) = crate::smart_assist::portable::open_local_media(&path, &done)
                else {
                    return;
                };
                let Some(range) = range else {
                    let Some((w, h, bytes)) =
                        LocalMediaPlayer::first_frame_thumbnail(&path, &stopped)
                    else {
                        return;
                    };
                    if done() {
                        return;
                    }
                    if let Some(frame) = crate::gpu_preview::bgra_bytes_to_render_image(
                        w,
                        h,
                        Arc::unwrap_or_clone(bytes),
                    ) {
                        let _ = send.try_send(frame);
                    }
                    return;
                };
                let Ok(mut player) = LocalMediaPlayer::open_hover_at(&path, range, &stopped) else {
                    return;
                };
                drop(file);
                let start = Instant::now();
                let mut sent = start;
                while !done() && start.elapsed() < Duration::from_secs(5) {
                    if let Some((w, h, bytes)) = player.poll_latest_frame() {
                        if done() {
                            return;
                        }
                        let Some(image) = crate::gpu_preview::bgra_bytes_to_render_image(
                            w,
                            h,
                            Arc::unwrap_or_clone(bytes),
                        ) else {
                            return;
                        };
                        // One outstanding frame at most. If the desktop stops
                        // painting, release even this single optional decoder.
                        match send.try_send(image) {
                            Ok(()) => sent = Instant::now(),
                            Err(mpsc::TrySendError::Disconnected(_)) => return,
                            Err(mpsc::TrySendError::Full(_))
                                if sent.elapsed() >= Duration::from_millis(500) =>
                            {
                                return
                            }
                            Err(mpsc::TrySendError::Full(_)) => {}
                        }
                        if player.kind() == MediaKind::Image {
                            return;
                        }
                    }
                    std::thread::park_timeout(Duration::from_millis(42));
                }
            })
            .ok()?;
        Some(Self {
            cancel,
            frames,
            worker: worker.thread().clone(),
        })
    }

    pub(in crate::gpui_app) fn poll(&self) -> Result<Arc<RenderImage>, TryRecvError> {
        self.frames.try_recv()
    }
}
