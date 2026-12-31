//! A 4K BGRA frame is ~32 MiB. On Windows the first store into each new
//! allocator page can cost more than the copy itself. Prepare the *empty*
//! destination while the GPU renders; this thread never sees any pixels.
use std::sync::{OnceLock, mpsc};

type Request = (usize, mpsc::SyncSender<Vec<u8>>);

#[derive(Default)]
pub(super) struct Pages(OnceLock<Option<mpsc::SyncSender<Request>>>);

impl Pages {
    pub(super) fn request(&self, width: u32, height: u32) -> Option<mpsc::Receiver<Vec<u8>>> {
        let bytes = width as usize * height as usize * 4;
        // Keep thumbnails, ordinary HD and very large allocations on the
        // caller. Do not speculatively commit 8K buffers under memory pressure.
        if !cfg!(target_os = "windows") || !(12 * 1024 * 1024..=40 * 1024 * 1024).contains(&bytes) {
            return None;
        }
        let worker = self.0.get_or_init(start).as_ref()?;
        let (reply, receiver) = mpsc::sync_channel(1);
        worker.try_send((bytes, reply)).ok()?;
        Some(receiver)
    }
}

fn start() -> Option<mpsc::SyncSender<Request>> {
    // At most one pending request behind the active one (same-size TAKE).
    // Dropping the renderer closes the queue, so no idle global worker remains.
    let (tx, rx) = mpsc::sync_channel::<Request>(1);
    std::thread::Builder::new()
        .name("stage-readback-pages".into())
        .spawn(move || {
            while let Ok((bytes, reply)) = rx.recv() {
                let mut buffer = Vec::new();
                if buffer.try_reserve_exact(bytes).is_err() {
                    continue;
                }
                for page in buffer.spare_capacity_mut()[..bytes].chunks_mut(4096) {
                    page[0].write(0);
                }
                // Length remains zero. A late reply is dropped, never waited
                // on, and can never be used for a different frame.
                let _ = reply.try_send(buffer);
            }
        })
        .ok()
        .map(|_| tx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_is_bounded_and_never_supplies_pixels() {
        let pages = Pages::default();
        assert!(pages.request(1920, 1080).is_none());
        assert!(pages.request(7680, 4320).is_none());
        assert!(pages.0.get().is_none());
        if cfg!(target_os = "windows") {
            let buffer = pages
                .request(2560, 1440)
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            assert!(buffer.is_empty() && buffer.capacity() >= 2560 * 1440 * 4);
        }
    }
}
