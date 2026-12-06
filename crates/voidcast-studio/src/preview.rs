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
            Self::InvalidHeader => write!(f, "invalid SHM ring header magic/version"),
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
    bytes: Vec<u8>,
}

impl AlignedShmStorage {
    /// Allocates an 8-byte aligned SHM ring buffer initialized with `header`.
    pub fn new(header: ShmRingHeader) -> Result<Self, PreviewError> {
        if !header.is_valid() {
            return Err(PreviewError::InvalidHeader);
        }
        let slot_len = (header.stride as usize)
            .checked_mul(header.height as usize)
            .ok_or(PreviewError::BufferTooSmall)?;
        let ring_bytes = slot_len
            .checked_mul(header.slot_count as usize)
            .ok_or(PreviewError::BufferTooSmall)?;
        let total = core::mem::size_of::<ShmRingHeader>()
            .checked_add(ring_bytes)
            .ok_or(PreviewError::BufferTooSmall)?;
        let mut bytes = vec![0u8; total];
        unsafe {
            core::ptr::write(bytes.as_mut_ptr() as *mut ShmRingHeader, header);
        }
        Ok(Self { bytes })
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.bytes.as_ptr()
    }

    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.bytes.as_mut_ptr()
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// Non-blocking Drop-Oldest consumer reading from a `ShmRingHeader`-prefixed ring.
#[derive(Debug, Default)]
pub struct ShmPreviewConsumer {
    last_seen_seq: u64,
    frames_consumed: u64,
    frames_dropped_by_producer: u64,
    torn_retries: u64,
}

impl ShmPreviewConsumer {
    pub const fn new() -> Self {
        Self {
            last_seen_seq: 0,
            frames_consumed: 0,
            frames_dropped_by_producer: 0,
            torn_retries: 0,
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
    /// valid for concurrent reads for the duration of this call.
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
        // Read immutable geometry snapshot
        let hdr_copy = unsafe { core::ptr::read_volatile(hdr_ptr) };
        if !hdr_copy.is_valid() {
            return Err(PreviewError::InvalidHeader);
        }
        let slot_len = (hdr_copy.stride as usize)
            .checked_mul(hdr_copy.height as usize)
            .ok_or(PreviewError::BufferTooSmall)?;
        let ring_bytes = slot_len
            .checked_mul(hdr_copy.slot_count as usize)
            .ok_or(PreviewError::BufferTooSmall)?;
        let required = header_size
            .checked_add(ring_bytes)
            .ok_or(PreviewError::BufferTooSmall)?;
        if shm_byte_len < required {
            return Err(PreviewError::BufferTooSmall);
        }

        // Bounded non-blocking attempts (max 3) to grab an un-lapped slot
        for _ in 0..3 {
            let seq_before = unsafe { ShmRingHeader::atomic_load_write_seq(hdr_ptr) };
            if seq_before == 0 || seq_before == self.last_seen_seq {
                return Ok(None);
            }

            let active_slot = unsafe { ShmRingHeader::atomic_load_active_slot(hdr_ptr) };
            if active_slot >= hdr_copy.slot_count {
                return Err(PreviewError::InvalidSlotIndex);
            }

            if slot_len > 0 {
                let slot_offset = (active_slot as usize)
                    .checked_mul(slot_len)
                    .and_then(|off| header_size.checked_add(off))
                    .ok_or(PreviewError::BufferTooSmall)?;
                let slot_end = slot_offset
                    .checked_add(slot_len)
                    .ok_or(PreviewError::BufferTooSmall)?;
                if slot_end > shm_byte_len {
                    return Err(PreviewError::BufferTooSmall);
                }
                if out_frame.len() != slot_len {
                    out_frame.resize(slot_len, 0);
                }
                let src_ptr = unsafe { shm_base.add(slot_offset) };
                unsafe {
                    core::ptr::copy_nonoverlapping(src_ptr, out_frame.as_mut_ptr(), slot_len);
                }
            } else {
                out_frame.clear();
            }

            fence(Ordering::Acquire);
            let seq_after = unsafe { ShmRingHeader::atomic_load_write_seq(hdr_ptr) };

            // Once write_seq advances by >= (slot_count - 1), the producer's next in-flight
            // write can already be touching `active_slot` (or for 1-slot rings, any seq advance).
            let lap_threshold = if hdr_copy.slot_count <= 1 {
                1
            } else {
                u64::from(hdr_copy.slot_count - 1)
            };
            if seq_after.saturating_sub(seq_before) >= lap_threshold {
                self.torn_retries = self.torn_retries.saturating_add(1);
                continue;
            }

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
    let (slot_count, slot_len) = unsafe {
        let hdr = &*hdr_ptr;
        assert!(hdr.is_valid(), "invalid ShmRingHeader in storage");
        let slot_len = (hdr.stride as usize)
            .checked_mul(hdr.height as usize)
            .expect("slot byte length overflow");
        (hdr.slot_count, slot_len)
    };
    let next_slot = ((seq.saturating_sub(1)) % u64::from(slot_count)) as u32;
    let copy_len = slot_len.min(payload.len());
    let slot_offset = (next_slot as usize)
        .checked_mul(slot_len)
        .and_then(|off| header_size.checked_add(off))
        .expect("slot offset overflow");
    assert!(
        slot_offset
            .checked_add(copy_len)
            .is_some_and(|end| end <= total_len),
        "slot write exceeds backing storage"
    );

    unsafe {
        if copy_len > 0 {
            core::ptr::copy_nonoverlapping(payload.as_ptr(), base.add(slot_offset), copy_len);
        }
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
