//! Lock-free SPSC hardware sample clock & audio ring buffer (Redline R4).
//!
//! Avoids C->Go audio callbacks (which would stall on Go GC STW) by owning the
//! lock-free sample ring and monotonic hardware sample clock in native Rust.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

#[repr(align(64))]
struct CachePadded<T>(T);

// A shared reference can be used by overlapping callbacks. Admit one callback
// per side, never waiting for another producer or consumer on the realtime path.
#[derive(Default)]
#[repr(align(64))]
struct Cursor {
    index: AtomicUsize,
    busy: AtomicBool,
}

struct Claim<'a>(&'a AtomicBool);

impl Cursor {
    fn try_claim(&self) -> Option<Claim<'_>> {
        self.busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Claim(&self.busy))
    }
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Lock-free single-producer single-consumer f32 sample ring with atomic sample clock.
pub struct AudioClockRing {
    capacity: usize,
    channels: u16,
    sample_rate_hz: u32,
    write: Cursor,
    read: Cursor,
    total_frames_clocked: CachePadded<AtomicU64>,
    // The release/acquire cursor handoff publishes a whole batch. Each slot
    // needs only a relaxed bitwise transfer, with no unsafe Send/Sync contract.
    buffer: Box<[AtomicU32]>,
}

impl AudioClockRing {
    /// Allocates a lock-free SPSC ring buffer holding `frame_capacity` interleaved audio frames.
    /// `frame_capacity` is rounded up to at least 2 frames; one slot distinguishes full vs empty.
    ///
    /// # Panics
    /// Panics if the computed sample count overflows `usize` or exceeds `isize::MAX / size_of::<f32>()`.
    pub fn new(frame_capacity: usize, channels: u16, sample_rate_hz: u32) -> Self {
        Self::try_new(frame_capacity.max(2), channels.max(1), sample_rate_hz.max(1))
            .expect("AudioClockRing capacity overflow")
    }

    /// Checked constructor returning `None` if `channels == 0`, `sample_rate_hz == 0`,
    /// or `frame_capacity` overflows `isize::MAX / size_of::<f32>()`.
    pub fn try_new(frame_capacity: usize, channels: u16, sample_rate_hz: u32) -> Option<Self> {
        if channels == 0 || sample_rate_hz == 0 {
            return None;
        }
        let ch = channels as usize;
        let frames = frame_capacity.max(2);
        let cap_samples = frames.checked_add(1)?.checked_mul(ch)?;
        let max_samples = (isize::MAX as usize) / core::mem::size_of::<f32>();
        if cap_samples > max_samples {
            return None;
        }
        let buffer = (0..cap_samples).map(|_| AtomicU32::new(0)).collect();
        Some(Self {
            capacity: cap_samples,
            channels,
            sample_rate_hz,
            write: Cursor::default(),
            read: Cursor::default(),
            total_frames_clocked: CachePadded(AtomicU64::new(0)),
            buffer,
        })
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    /// Producer-side non-blocking push of interleaved f32 samples.
    /// Returns the number of samples actually written (never blocks or allocates).
    /// Returns zero if another producer is already writing.
    pub fn push_samples(&self, samples: &[f32]) -> usize {
        let Some(_claim) = self.write.try_claim() else {
            return 0;
        };
        let ch = self.channels as usize;
        let aligned_len = (samples.len() / ch) * ch;
        let write = self.write.index.load(Ordering::Relaxed);
        let read = self.read.index.load(Ordering::Acquire);

        let free = if read > write {
            read - write - 1
        } else {
            self.capacity - (write - read) - 1
        };
        let to_write = ((aligned_len.min(free)) / ch) * ch;
        if to_write == 0 {
            return 0;
        }

        let slots = self.buffer[write..].iter().chain(&self.buffer[..write]);
        for (slot, sample) in slots.zip(&samples[..to_write]) {
            slot.store(sample.to_bits(), Ordering::Relaxed);
        }

        let new_write = (write + to_write) % self.capacity;
        self.write.index.store(new_write, Ordering::Release);
        let frames_pushed = (to_write / ch) as u64;
        self.total_frames_clocked
            .0
            .fetch_add(frames_pushed, Ordering::Release);
        to_write
    }

    /// Consumer-side non-blocking pop of interleaved f32 samples.
    /// Returns the number of samples read, or zero if a consumer is already reading.
    pub fn pop_samples(&self, out: &mut [f32]) -> usize {
        let Some(_claim) = self.read.try_claim() else {
            return 0;
        };
        let ch = self.channels as usize;
        let aligned_len = (out.len() / ch) * ch;
        let read = self.read.index.load(Ordering::Relaxed);
        let write = self.write.index.load(Ordering::Acquire);

        let available = if write >= read {
            write - read
        } else {
            self.capacity - (read - write)
        };
        let to_read = ((aligned_len.min(available)) / ch) * ch;
        if to_read == 0 {
            return 0;
        }

        let slots = self.buffer[read..].iter().chain(&self.buffer[..read]);
        for (slot, dst) in slots.zip(&mut out[..to_read]) {
            *dst = f32::from_bits(slot.load(Ordering::Relaxed));
        }

        let new_read = (read + to_read) % self.capacity;
        self.read.index.store(new_read, Ordering::Release);
        to_read
    }

    /// Lock-free monotonic hardware audio clock in nanoseconds derived from clocked frames.
    pub fn snapshot_clock_ns(&self) -> u64 {
        let frames = self.total_frames_clocked.0.load(Ordering::Acquire);
        let ns = (frames as u128 * 1_000_000_000u128) / (self.sample_rate_hz as u128);
        ns.min(u64::MAX as u128) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn wrap_around_and_clock_advance() {
        let ring = AudioClockRing::new(4, 2, 48_000);
        // 4 frames * 2 channels = 8 samples capacity
        let wrote = ring.push_samples(&[1.0, -1.0, 2.0, -2.0, 3.0, -3.0]);
        assert_eq!(wrote, 6);

        let mut out = [0.0f32; 4];
        assert_eq!(ring.pop_samples(&mut out), 4);
        assert_eq!(out, [1.0, -1.0, 2.0, -2.0]);

        // Wrap around the ring boundary.
        let wrote2 = ring.push_samples(&[4.0, -4.0, 5.0, -5.0, 6.0, -6.0]);
        assert_eq!(wrote2, 6);

        let mut out2 = [0.0f32; 8];
        assert_eq!(ring.pop_samples(&mut out2), 8);
        assert_eq!(out2, [3.0, -3.0, 4.0, -4.0, 5.0, -5.0, 6.0, -6.0]);

        // 6 total frames at 48kHz = 125_000 ns.
        assert_eq!(ring.snapshot_clock_ns(), 125_000);
    }

    #[test]
    fn overlapping_same_side_is_rejected_without_blocking_the_other_side() {
        let ring = AudioClockRing::new(2, 2, 1_000);
        let mut out = [0.; 2];
        let producer = ring.write.try_claim().unwrap();
        assert_eq!(ring.push_samples(&[1., 2.]), 0);
        assert_eq!(ring.snapshot_clock_ns(), 0);
        drop(producer);

        let consumer = ring.read.try_claim().unwrap();
        assert_eq!(ring.push_samples(&[3., 4.]), 2);
        assert_eq!(ring.pop_samples(&mut out), 0);
        assert_eq!(out, [0.; 2]);
        drop(consumer);

        let _producer = ring.write.try_claim().unwrap();
        assert_eq!(ring.pop_samples(&mut out), 2);
        assert_eq!(out, [3., 4.]);
        assert_eq!(ring.snapshot_clock_ns(), 1_000_000);
    }

    #[test]
    fn concurrent_spsc_transfer() {
        let ring = Arc::new(AudioClockRing::new(64, 2, 48_000));
        let producer = Arc::clone(&ring);
        let total_frames = 2000usize;

        let handle = std::thread::spawn(move || {
            let mut sent = 0usize;
            while sent < total_frames {
                let sample = sent as f32;
                let pushed = producer.push_samples(&[sample, -sample]);
                if pushed == 2 {
                    sent += 1;
                } else {
                    std::thread::yield_now();
                }
            }
        });

        let mut received = 0usize;
        let mut buf = [0.0f32; 2];
        while received < total_frames {
            if ring.pop_samples(&mut buf) == 2 {
                assert_eq!(buf[0], received as f32);
                assert_eq!(buf[1], -(received as f32));
                received += 1;
            } else {
                std::thread::yield_now();
            }
        }

        handle.join().unwrap();
        // 2000 frames @ 48kHz = 41_666_666 ns
        assert_eq!(ring.snapshot_clock_ns(), 41_666_666);
    }

    #[test]
    fn try_new_rejects_overflow_and_zero_params() {
        assert!(AudioClockRing::try_new(usize::MAX, 2, 48_000).is_none());
        assert!(AudioClockRing::try_new(1024, 0, 48_000).is_none());
        assert!(AudioClockRing::try_new(1024, 2, 0).is_none());
        let ring = AudioClockRing::try_new(1, 2, 48_000).unwrap();
        // Empty pop and unaligned push return 0 safely.
        let mut out = [0.0f32; 1];
        assert_eq!(ring.push_samples(&[1.0f32]), 0);
        assert_eq!(ring.pop_samples(&mut out), 0);
    }
}
