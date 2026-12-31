//! Drop-Oldest Cross-Process SHM Preview Consumer (Redline R9).
//!
//! Lock-free reader matching `voidcast_abi::ShmRingHeader`. Slow UI consumers
//! skip intermediate frames when overwritten by `voidcastd` / `voidcast-native`,
//! never blocking or backpressuring the stage output pipeline.

use core::sync::atomic::{fence, Ordering};
use std::fmt;
use voidcast_abi::ShmRingHeader;

/// Metadata describing a consumed preview frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewFrameMeta {
    pub write_seq: u64,
    pub slot_index: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixel_format: u32,
    pub byte_len: usize,
    pub skipped_frames: u64,
}

/// Errors emitted by the lock-free SHM preview consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewError {
    InvalidHeader,
    BufferTooSmall,
    UnalignedHeader,
    InvalidSlotIndex,
}

impl fmt::Display for PreviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader => write!(f, "invalid SHM ring layout or version"),
            Self::BufferTooSmall => write!(f, "SHM backing region smaller than declared ring"),
            Self::UnalignedHeader => write!(f, "SHM base pointer not 8-byte aligned"),
            Self::InvalidSlotIndex => write!(f, "SHM active_slot exceeds slot_count"),
        }
    }
}

impl std::error::Error for PreviewError {}

/// Aligned backing buffer for in-process / IPC SHM ring slices (64-byte header + N frame slots).
#[repr(C, align(8))]
pub struct AlignedShmStorage {
    // Align the allocation, not just the Vec descriptor. Keep the ABI length
    // separate so any tail padding is never counted as part of the mapping.
    words: Vec<u64>,
    byte_len: usize,
}

impl AlignedShmStorage {
    /// Allocates an 8-byte aligned SHM ring buffer initialized with `header`.
    pub fn new(header: ShmRingHeader) -> Result<Self, PreviewError> {
        if !header.is_valid() {
            return Err(PreviewError::InvalidHeader);
        }
        if header.active_slot >= header.slot_count {
            return Err(PreviewError::InvalidSlotIndex);
        }
        let byte_len = header.checked_ring_byte_len().ok_or(PreviewError::BufferTooSmall)?;
        let word_len = byte_len.div_ceil(core::mem::size_of::<u64>());
        let mut words = Vec::<u64>::new();
        words.try_reserve_exact(word_len).map_err(|_| PreviewError::BufferTooSmall)?;
        words.resize(word_len, 0);
        unsafe {
            core::ptr::write(words.as_mut_ptr().cast::<ShmRingHeader>(), header);
        }
        Ok(Self { words, byte_len })
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.words.as_ptr().cast()
    }

    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.words.as_mut_ptr().cast()
    }

    pub fn len(&self) -> usize {
        self.byte_len
    }

    pub fn is_empty(&self) -> bool {
        self.byte_len == 0
    }
}

/// Non-blocking Drop-Oldest consumer reading from a `ShmRingHeader`-prefixed ring.
#[derive(Debug, Default)]
pub struct ShmPreviewConsumer {
    last_seen_seq: u64,
    frames_consumed: u64,
    frames_dropped_by_producer: u64,
    torn_retries: u64,
    // Keep the previous published frame intact if all bounded attempts fail.
    scratch: Vec<u8>,
}

impl ShmPreviewConsumer {
    pub const fn new() -> Self {
        Self {
            last_seen_seq: 0,
            frames_consumed: 0,
            frames_dropped_by_producer: 0,
            torn_retries: 0,
            scratch: Vec::new(),
        }
    }

    pub const fn last_seen_seq(&self) -> u64 {
        self.last_seen_seq
    }

    pub const fn frames_consumed(&self) -> u64 {
        self.frames_consumed
    }

    pub const fn frames_dropped_by_producer(&self) -> u64 {
        self.frames_dropped_by_producer
    }

    pub const fn torn_retries(&self) -> u64 {
        self.torn_retries
    }

    /// Polls the latest frame from an aligned SHM ring buffer without ever blocking the producer.
    ///
    /// Returns:
    /// - `Ok(None)` when no new frame has been published since `last_seen_seq`, or if the producer
    ///   lapped the consumer across bounded retries (Drop-Oldest skips cleanly).
    /// - `Ok(Some(meta))` after copying the latest frame bytes into `out_frame` (reusing capacity).
    ///
    /// # Safety
    /// `shm_base` must point to a valid mapped region of at least `shm_byte_len` bytes
    /// valid for reads throughout this call, with immutable geometry and an
    /// atomically published slot and sequence. The producer must not mutate
    /// the bytes being copied. Use a new consumer on a new producer generation.
    pub unsafe fn poll_latest_raw(
        &mut self,
        shm_base: *const u8,
        shm_byte_len: usize,
        out_frame: &mut Vec<u8>,
    ) -> Result<Option<PreviewFrameMeta>, PreviewError> {
        let header_size = core::mem::size_of::<ShmRingHeader>();
        if shm_base.is_null() || shm_byte_len < header_size {
            return Err(PreviewError::BufferTooSmall);
        }
        if !(shm_base as usize).is_multiple_of(core::mem::align_of::<ShmRingHeader>()) {
            return Err(PreviewError::UnalignedHeader);
        }

        let hdr_ptr = shm_base as *const ShmRingHeader;
        // Copy only immutable geometry. A volatile whole-header read would
        // race the atomic stores to active_slot and write_seq.
        let hdr_copy = unsafe {
            ShmRingHeader {
                magic: (*hdr_ptr).magic,
                version: (*hdr_ptr).version,
                slot_count: (*hdr_ptr).slot_count,
                width: (*hdr_ptr).width,
                height: (*hdr_ptr).height,
                stride: (*hdr_ptr).stride,
                pixel_format: (*hdr_ptr).pixel_format,
                ..Default::default()
            }
        };
        if !hdr_copy.is_valid() {
            return Err(PreviewError::InvalidHeader);
        }
        let slot_len = hdr_copy.checked_slot_byte_len().ok_or(PreviewError::BufferTooSmall)?;
        let required = hdr_copy.checked_ring_byte_len().ok_or(PreviewError::BufferTooSmall)?;
        if shm_byte_len < required {
            return Err(PreviewError::BufferTooSmall);
        }

        // Bounded non-blocking attempts (max 3) to grab an un-lapped slot
        for _ in 0..3 {
            let seq_before = unsafe { ShmRingHeader::atomic_load_write_seq(hdr_ptr) };
            if seq_before <= self.last_seen_seq {
                return Ok(None);
            }

            let active_slot = unsafe { ShmRingHeader::atomic_load_active_slot(hdr_ptr) };
            if active_slot >= hdr_copy.slot_count {
                return Err(PreviewError::InvalidSlotIndex);
            }

            // The checked total length and slot index above bound this offset.
            let slot_offset = header_size + active_slot as usize * slot_len;
            if self.scratch.len() < slot_len {
                self.scratch.try_reserve_exact(slot_len - self.scratch.len())
                    .map_err(|_| PreviewError::BufferTooSmall)?;
            }
            self.scratch.resize(slot_len, 0);
            unsafe {
                core::ptr::copy_nonoverlapping(
                    shm_base.add(slot_offset),
                    self.scratch.as_mut_ptr(),
                    slot_len,
                );
            }

            fence(Ordering::Acquire);
            let seq_after = unsafe { ShmRingHeader::atomic_load_write_seq(hdr_ptr) };
            let slot_after = unsafe { ShmRingHeader::atomic_load_active_slot(hdr_ptr) };
            if seq_after != seq_before || slot_after != active_slot {
                self.torn_retries = self.torn_retries.saturating_add(1);
                continue;
            }
            core::mem::swap(out_frame, &mut self.scratch);

            let skipped = if self.last_seen_seq == 0 {
                seq_before.saturating_sub(1)
            } else {
                seq_before.saturating_sub(self.last_seen_seq.saturating_add(1))
            };
            self.frames_dropped_by_producer =
                self.frames_dropped_by_producer.saturating_add(skipped);
            self.last_seen_seq = seq_before;
            self.frames_consumed = self.frames_consumed.saturating_add(1);

            return Ok(Some(PreviewFrameMeta {
                write_seq: seq_before,
                slot_index: active_slot,
                width: hdr_copy.width,
                height: hdr_copy.height,
                stride: hdr_copy.stride,
                pixel_format: hdr_copy.pixel_format,
                byte_len: slot_len,
                skipped_frames: skipped,
            }));
        }

        Ok(None)
    }

    /// Safe wrapper over [`AlignedShmStorage`].
    pub fn poll_latest(
        &mut self,
        storage: &AlignedShmStorage,
        out_frame: &mut Vec<u8>,
    ) -> Result<Option<PreviewFrameMeta>, PreviewError> {
        unsafe { self.poll_latest_raw(storage.as_ptr(), storage.len(), out_frame) }
    }
}

/// Test/simulation producer helper matching `voidcastd` Drop-Oldest write protocol.
pub fn write_drop_oldest_frame(storage: &mut AlignedShmStorage, seq: u64, payload: &[u8]) {
    let header_size = core::mem::size_of::<ShmRingHeader>();
    let total_len = storage.len();
    let base = storage.as_mut_ptr();
    let hdr_ptr = base as *mut ShmRingHeader;
    let (next_slot, slot_len) = unsafe {
        let hdr = &*hdr_ptr;
        assert!(hdr.is_valid(), "invalid ShmRingHeader in storage");
        let slot_len = hdr.checked_slot_byte_len().expect("slot byte length overflow");
        if seq <= hdr.write_seq || payload.len() < slot_len {
            return;
        }
        ((hdr.active_slot + 1) % hdr.slot_count, slot_len)
    };
    let slot_offset = (next_slot as usize)
        .checked_mul(slot_len)
        .and_then(|off| header_size.checked_add(off))
        .expect("slot offset overflow");
    assert!(
        slot_offset
            .checked_add(slot_len)
            .is_some_and(|end| end <= total_len),
        "slot write exceeds backing storage"
    );

    unsafe {
        core::ptr::copy_nonoverlapping(payload.as_ptr(), base.add(slot_offset), slot_len);
        fence(Ordering::Release);
        ShmRingHeader::atomic_store_active_slot(hdr_ptr, next_slot);
        ShmRingHeader::atomic_store_write_seq(hdr_ptr, seq);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidcast_abi::PIXEL_FORMAT_BGRA8_UNORM;

    #[test]
    fn consumer_polls_latest_and_drops_intermediate_frames_without_backpressure() {
        let hdr = ShmRingHeader {
            width: 4,
            height: 2,
            stride: 16,
            slot_count: 3,
            pixel_format: PIXEL_FORMAT_BGRA8_UNORM,
            ..Default::default()
        };
        let mut shm = AlignedShmStorage::new(hdr).unwrap();
        let mut consumer = ShmPreviewConsumer::new();
        let mut buf = Vec::with_capacity(32);

        // No frame published yet
        assert_eq!(consumer.poll_latest(&shm, &mut buf).unwrap(), None);

        // Producer publishes frame 1
        write_drop_oldest_frame(&mut shm, 1, &[0x11; 32]);
        let meta1 = consumer.poll_latest(&shm, &mut buf).unwrap().unwrap();
        assert_eq!(meta1.write_seq, 1);
        assert_eq!(meta1.skipped_frames, 0);
        assert_eq!(buf, vec![0x11; 32]);

        // Polling again without new publish returns None
        assert_eq!(consumer.poll_latest(&shm, &mut buf).unwrap(), None);

        // Slow consumer pauses while producer overwrites ring 10 times (frames 2..=11)
        for seq in 2..=11 {
            write_drop_oldest_frame(&mut shm, seq, &[seq as u8; 32]);
        }

        // Consumer picks up only latest frame 11; 9 intermediate frames skipped cleanly
        let meta11 = consumer.poll_latest(&shm, &mut buf).unwrap().unwrap();
        assert_eq!(meta11.write_seq, 11);
        assert_eq!(meta11.skipped_frames, 9);
        assert_eq!(buf, vec![11u8; 32]);
        assert_eq!(consumer.frames_consumed(), 2);
        assert_eq!(consumer.frames_dropped_by_producer(), 9);
    }

    #[test]
    fn planar_frames_preserve_uv_and_slot_boundaries() {
        use voidcast_abi::{PIXEL_FORMAT_NV12, PIXEL_FORMAT_P010};

        for (pixel_format, stride) in [(PIXEL_FORMAT_NV12, 8), (PIXEL_FORMAT_P010, 16)] {
            let hdr = ShmRingHeader {
                width: 5, height: 3, stride, pixel_format, ..Default::default()
            };
            let mut shm = AlignedShmStorage::new(hdr).unwrap();
            let slot_bytes = stride as usize * 5;
            assert_eq!(shm.len(), 64 + 3 * slot_bytes);
            assert_eq!(shm.as_ptr() as usize % 8, 0);
            let mut consumer = ShmPreviewConsumer::new();
            let mut buf = Vec::new();
            for seq in 1..=5 {
                let mut frame = vec![seq as u8; slot_bytes];
                frame[stride as usize * 3..].fill(0xb0 + seq as u8);
                write_drop_oldest_frame(&mut shm, seq, &frame);
                let meta = consumer.poll_latest(&shm, &mut buf).unwrap().unwrap();
                assert_eq!(meta.write_seq, seq);
                assert_eq!(meta.byte_len, frame.len());
                assert_eq!(buf, frame);
            }
            let truncated = unsafe {
                consumer.poll_latest_raw(shm.as_ptr(), shm.len() - 1, &mut buf)
            };
            assert_eq!(truncated, Err(PreviewError::BufferTooSmall));
        }
    }

    #[test]
    fn no_incomplete_or_regressed_preview_is_published() {
        let hdr = ShmRingHeader { width: 1, height: 1, stride: 4, ..Default::default() };
        let mut shm = AlignedShmStorage::new(hdr).unwrap();
        let mut consumer = ShmPreviewConsumer::new();
        let mut frame = Vec::new();
        write_drop_oldest_frame(&mut shm, 21, &[1, 2, 3, 4]);
        consumer.poll_latest(&shm, &mut frame).unwrap().unwrap();
        write_drop_oldest_frame(&mut shm, 22, &[0, 0]);
        assert_eq!(consumer.poll_latest(&shm, &mut frame), Ok(None));
        unsafe {
            ShmRingHeader::atomic_store_write_seq(shm.as_mut_ptr().cast(), 20);
        }
        assert_eq!(consumer.poll_latest(&shm, &mut frame), Ok(None));
        assert_eq!(consumer.last_seen_seq(), 21);
        assert_eq!(frame, [1, 2, 3, 4]);
    }

    #[test]
    fn consumer_rejects_invalid_header() {
        #[repr(C, align(8))]
        struct AlignedBad([u8; 128]);
        let bad_bytes = AlignedBad([0u8; 128]);
        let mut consumer = ShmPreviewConsumer::new();
        let mut out = Vec::new();
        let res = unsafe {
            consumer.poll_latest_raw(bad_bytes.0.as_ptr(), bad_bytes.0.len(), &mut out)
        };
        assert_eq!(res.unwrap_err(), PreviewError::InvalidHeader);
    }

    #[test]
    fn consumer_rejects_unaligned_small_and_out_of_range_slot() {
        #[repr(C, align(8))]
        struct AlignedBuf([u8; 128]);
        let buf = AlignedBuf([0u8; 128]);
        let mut consumer = ShmPreviewConsumer::new();
        let mut out = Vec::new();

        // Unaligned pointer (+1 offset)
        let unaligned_ptr = unsafe { buf.0.as_ptr().add(1) };
        let res = unsafe { consumer.poll_latest_raw(unaligned_ptr, 64, &mut out) };
        assert_eq!(res.unwrap_err(), PreviewError::UnalignedHeader);

        // Buffer smaller than header
        let res_small = unsafe { consumer.poll_latest_raw(buf.0.as_ptr(), 32, &mut out) };
        assert_eq!(res_small.unwrap_err(), PreviewError::BufferTooSmall);

        // Buffer smaller than declared ring
        let hdr = ShmRingHeader {
            width: 4,
            height: 4,
            stride: 16,
            slot_count: 3,
            pixel_format: PIXEL_FORMAT_BGRA8_UNORM,
            ..Default::default()
        };
        let mut shm = AlignedShmStorage::new(hdr).unwrap();
        let res_truncated = unsafe { consumer.poll_latest_raw(shm.as_ptr(), 80, &mut out) };
        assert_eq!(res_truncated.unwrap_err(), PreviewError::BufferTooSmall);

        // Corrupt active_slot >= slot_count
        unsafe {
            let hdr_ptr = shm.as_mut_ptr() as *mut ShmRingHeader;
            ShmRingHeader::atomic_store_active_slot(hdr_ptr, 99);
            ShmRingHeader::atomic_store_write_seq(hdr_ptr, 1);
        }
        let res_bad_slot = consumer.poll_latest(&shm, &mut out);
        assert_eq!(res_bad_slot.unwrap_err(), PreviewError::InvalidSlotIndex);
    }
}
