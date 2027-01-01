//! A 4K BGRA frame is ~32 MiB. On Windows the first store into each new
//! allocator page can cost more than the copy itself. Prepare the *empty*
//! destination while the GPU renders; this thread never sees any pixels.
use std::sync::{Mutex, OnceLock, mpsc};

type Request = (usize, mpsc::SyncSender<Vec<u8>>);

pub(super) struct Prepared {
    bytes: usize,
    receiver: mpsc::Receiver<Vec<u8>>,
}

#[derive(Default)]
pub(super) struct Pages {
    worker: OnceLock<Option<mpsc::SyncSender<Request>>>,
    // Receiver is not Sync. Exclusive access on the render thread means
    // get_mut suffices; there is no lock or wait on the hot path.
    late: Mutex<Option<Prepared>>,
}

pub(super) fn can_prepare(width: u32, height: u32) -> bool {
    let bytes = u64::from(width) * u64::from(height) * 4;
    cfg!(target_os = "windows") && (12 * 1024 * 1024..=40 * 1024 * 1024).contains(&bytes)
}

impl Pages {
    pub(super) fn request(&mut self, width: u32, height: u32) -> Option<Prepared> {
        let bytes = width as usize * height as usize * 4;
        // If the GPU outran the page worker last tick, reuse its request
        // instead of committing another 32 MiB. No pixels travel this way.
        // A grid change drops the spare, including a switch back to HD.
        if let Some(prepared) = self.late.get_mut().ok()?.take()
            && prepared.bytes == bytes
        {
            return Some(prepared);
        }
        // Keep thumbnails, ordinary HD and very large allocations on the
        // caller. Do not speculatively commit 8K buffers under memory pressure.
        if !can_prepare(width, height) {
            return None;
        }
        let worker = self.worker.get_or_init(start).as_ref()?;
        let (reply, receiver) = mpsc::sync_channel(1);
        worker.try_send((bytes, reply)).ok()?;
        Some(Prepared { bytes, receiver })
    }

    pub(super) fn claim(&mut self, prepared: Prepared) -> Option<Vec<u8>> {
        match prepared.receiver.try_recv() {
            Ok(empty) => Some(empty),
            Err(mpsc::TryRecvError::Empty) => {
                // One missed request in total, even for dual UHD draws.
                self.late.get_mut().ok()?.get_or_insert(prepared);
                None
            }
            Err(mpsc::TryRecvError::Disconnected) => None,
        }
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
                // Length stays zero. A late reply can supply spare capacity
                // on another tick, never pixels from a previous draw.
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
        let mut pages = Pages::default();
        assert!(pages.request(1920, 1080).is_none());
        assert!(pages.request(7680, 4320).is_none());
        assert!(pages.worker.get().is_none());
        if cfg!(target_os = "windows") {
            let buffer = pages
                .request(2560, 1440)
                .unwrap()
                .receiver
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap();
            assert!(buffer.is_empty() && buffer.capacity() >= 2560 * 1440 * 4);
        }
    }

    #[test]
    fn late_pages_follow_only_one_matching_request_and_never_carry_pixels() {
        let mut pages = Pages::default();
        let bytes = 2560 * 1440 * 4;
        let (tx, receiver) = mpsc::sync_channel(1);
        assert!(pages.claim(Prepared { bytes, receiver }).is_none());
        let (other, receiver) = mpsc::sync_channel(1);
        assert!(pages.claim(Prepared { bytes, receiver }).is_none());
        assert!(other.try_send(Vec::new()).is_err());
        tx.try_send(Vec::with_capacity(bytes)).unwrap();
        let next = pages.request(2560, 1440).unwrap();
        assert!(pages.worker.get().is_none());
        let empty = pages.claim(next).unwrap();
        assert!(empty.is_empty() && empty.capacity() >= bytes);

        let (tx, receiver) = mpsc::sync_channel(1);
        assert!(pages.claim(Prepared { bytes, receiver }).is_none());
        assert!(pages.request(1920, 1080).is_none());
        assert!(tx.try_send(Vec::new()).is_err());
        assert!(pages.late.get_mut().unwrap().is_none());
    }
}
