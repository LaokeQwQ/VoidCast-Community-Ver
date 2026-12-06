//! Lock-free SPSC hardware sample clock & audio ring buffer (Redline R4).
//!
//! Avoids C->Go audio callbacks (which would stall on Go GC STW) by owning the
//! lock-free sample ring and monotonic hardware sample clock in native Rust.

use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::cell::UnsafeCell;

#[repr(align(64))]
struct CachePadded<T>(T);

/// Lock-free single-producer single-consumer f32 sample ring with atomic sample clock.
pub struct AudioClockRing {
    capacity: usize,
    channels: u16,
    sample_rate_hz: u32,
    write_idx: CachePadded<AtomicUsize>,
    read_idx: CachePadded<AtomicUsize>,
    total_frames_clocked: CachePadded<AtomicU64>,
    buffer: Box<[UnsafeCell<f32>]>,
}

// SAFETY: AudioClockRing enforces single-producer / single-consumer access via atomic
// Acquire/Release indices; producer writes only slots in [write, read+cap) and consumer
// reads only slots in [read, write).
unsafe impl Send for AudioClockRing {}
unsafe impl Sync for AudioClockRing {}

impl AudioClockRing {
    /// Allocates a lock-free SPSC ring buffer holding `frame_capacity` interleaved audio frames.
    /// `frame_capacity` is rounded up to at least 2 frames; one slot distinguishes full vs empty.
    pub fn new(frame_capacity: usize, channels: u16, sample_rate_hz: u32) -> Self {
        let ch = channels.max(1);
        let rate = sample_rate_hz.max(1);
        let cap_samples = frame_capacity.max(2) * (ch as usize) + (ch as usize);
        let mut vec = Vec::with_capacity(cap_samples);
        for _ in 0..cap_samples {
            vec.push(UnsafeCell::new(0.0f32));
        }
        Self {
            capacity: cap_samples,
            channels: ch,
            sample_rate_hz: rate,
            write_idx: CachePadded(AtomicUsize::new(0)),
            read_idx: CachePadded(AtomicUsize::new(0)),
            total_frames_clocked: CachePadded(AtomicU64::new(0)),
            buffer: vec.into_boxed_slice(),
        }
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    /// Producer-side non-blocking push of interleaved f32 samples.
    /// Returns the number of samples actually written (never blocks or allocates).
    pub fn push_samples(&self, samples: &[f32]) -> usize {
        let ch = self.channels as usize;
        let aligned_len = (samples.len() / ch) * ch;
        let write = self.write_idx.0.load(Ordering::Relaxed);
        let read = self.read_idx.0.load(Ordering::Acquire);

        let free = if read > write {
            read - write - 1
        } else {
            self.capacity - (write - read) - 1
        };
        let to_write = ((aligned_len.min(free)) / ch) * ch;

        for (i, &sample) in samples[..to_write].iter().enumerate() {
            let slot = (write + i) % self.capacity;
            // SAFETY: slot is strictly within producer-owned free range before write_idx advance.
            unsafe {
                *self.buffer[slot].get() = sample;
            }
        }

        let new_write = (write + to_write) % self.capacity;
        self.write_idx.0.store(new_write, Ordering::Release);
        let frames_pushed = (to_write / ch) as u64;
        if frames_pushed > 0 {
            self.total_frames_clocked
                .0
                .fetch_add(frames_pushed, Ordering::Release);
        }
        to_write
    }

    /// Consumer-side non-blocking pop of interleaved f32 samples.
    /// Returns the number of samples read.
    pub fn pop_samples(&self, out: &mut [f32]) -> usize {
        let ch = self.channels as usize;
        let aligned_len = (out.len() / ch) * ch;
        let read = self.read_idx.0.load(Ordering::Relaxed);
        let write = self.write_idx.0.load(Ordering::Acquire);

        let available = if write >= read {
            write - read
        } else {
            self.capacity - (read - write)
        };
        let to_read = ((aligned_len.min(available)) / ch) * ch;

        for (i, dst) in out[..to_read].iter_mut().enumerate() {
            let slot = (read + i) % self.capacity;
            // SAFETY: slot is strictly within consumer-owned filled range before read_idx advance.
            *dst = unsafe { *self.buffer[slot].get() };
        }

        let new_read = (read + to_read) % self.capacity;
        self.read_idx.0.store(new_read, Ordering::Release);
        to_read
    }

    /// Lock-free monotonic hardware audio clock in nanoseconds derived from clocked frames.
    pub fn snapshot_clock_ns(&self) -> u64 {
        let frames = self.total_frames_clocked.0.load(Ordering::Acquire);
        ((frames as u128 * 1_000_000_000u128) / (self.sample_rate_hz as u128)) as u64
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
}
