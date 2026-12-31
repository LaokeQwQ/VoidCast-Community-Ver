//! Zero-Allocation 60Hz Telemetry Bank.
//!
//! Consumes `voidcast_abi::TelemetryFrame64` packets into pre-allocated flat ring
//! storage so 60Hz telemetry updates never allocate on the heap or trigger UI tree rebuilds.

use voidcast_abi::{
    TelemetryFrame64, TELEMETRY_MODE_AUTHORING, TELEMETRY_MODE_ON_AIR, VOIDCAST_TELEMETRY_MAGIC,
};

/// Number of frames retained in the flat telemetry history ring (2 seconds @ 60Hz).
pub const TELEMETRY_HISTORY_CAP: usize = 120;

/// Decoded single-frame telemetry sample stored inline in the pre-allocated ring.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TelemetrySample {
    pub frame_seq: u64,
    pub mode: u16,
    pub fps: f32,
    pub frame_time_ms: f32,
    pub gpu_time_ms: f32,
    pub vram_used_mb: u32,
    pub vram_limit_mb: u32,
    pub audio_clock_ns: u64,
    pub bpm: f32,
    pub active_layers: u16,
    pub dropped_frames: u16,
    pub health_flags: u32,
}

impl TelemetrySample {
    /// Converts a wire-format `TelemetryFrame64` into decoded studio units.
    #[inline]
    pub fn from_abi(frame: &TelemetryFrame64) -> Self {
        let frame_time_ms = frame.frame_time_us as f32 / 1_000.0;
        let gpu_time_ms = frame.gpu_time_us as f32 / 1_000.0;
        let fps = if frame.frame_time_us > 0 {
            1_000_000.0 / frame.frame_time_us as f32
        } else {
            0.0
        };
        Self {
            frame_seq: frame.frame_seq,
            mode: frame.mode,
            fps,
            frame_time_ms,
            gpu_time_ms,
            vram_used_mb: frame.vram_used_mb,
            vram_limit_mb: frame.vram_limit_mb,
            audio_clock_ns: frame.audio_clock_ns,
            bpm: frame.master_bpm_x100 as f32 / 100.0,
            active_layers: frame.active_layers,
            dropped_frames: frame.dropped_frames,
            health_flags: frame.health_flags,
        }
    }

    /// Returns VRAM utilization ratio in `[0.0, 1.0+]` (`0.0` if limit is zero).
    #[inline]
    pub fn vram_ratio(&self) -> f32 {
        if self.vram_limit_mb == 0 {
            0.0
        } else {
            self.vram_used_mb as f32 / self.vram_limit_mb as f32
        }
    }
}

/// Pre-allocated flat telemetry ring bank (`O(1)` steady-state, zero heap allocations).
#[derive(Debug, Clone)]
pub struct TelemetryBank {
    ring: [TelemetrySample; TELEMETRY_HISTORY_CAP],
    write_idx: usize,
    len: usize,
    total_ingested: u64,
    rejected_packets: u64,
    latest: TelemetrySample,
}

impl Default for TelemetryBank {
    fn default() -> Self {
        Self::new()
    }
}

impl TelemetryBank {
    /// Creates an empty pre-allocated telemetry bank.
    pub const fn new() -> Self {
        const EMPTY: TelemetrySample = TelemetrySample {
            frame_seq: 0,
            mode: 0,
            fps: 0.0,
            frame_time_ms: 0.0,
            gpu_time_ms: 0.0,
            vram_used_mb: 0,
            vram_limit_mb: 0,
            audio_clock_ns: 0,
            bpm: 0.0,
            active_layers: 0,
            dropped_frames: 0,
            health_flags: 0,
        };
        Self {
            ring: [EMPTY; TELEMETRY_HISTORY_CAP],
            write_idx: 0,
            len: 0,
            total_ingested: 0,
            rejected_packets: 0,
            latest: EMPTY,
        }
    }

    /// Creates a telemetry bank seeded with realistic 60Hz studio telemetry on launch.
    pub fn seeded_demo(on_air: bool) -> Self {
        let mut bank = Self::new();
        let frame = TelemetryFrame64 {
            magic: VOIDCAST_TELEMETRY_MAGIC,
            version: 1,
            mode: if on_air {
                TELEMETRY_MODE_ON_AIR
            } else {
                TELEMETRY_MODE_AUTHORING
            },
            frame_seq: 14_400,
            frame_time_us: 16_667,
            gpu_time_us: 3_840,
            vram_used_mb: 1_240,
            vram_limit_mb: 3_584,
            audio_clock_ns: 240_000_000_000,
            master_bpm_x100: 12_800,
            active_layers: 4,
            dropped_frames: 0,
            health_flags: 0x0000_0007,
            reserved: [0; 12],
        };
        let _ = bank.ingest(&frame);
        bank
    }

    /// Ingests a `TelemetryFrame64` packet with zero allocations.
    ///
    /// Returns `false` if the packet fails magic/version validation.
    #[inline]
    pub fn ingest(&mut self, frame: &TelemetryFrame64) -> bool {
        if !frame.is_valid() {
            self.rejected_packets += 1;
            return false;
        }
        let sample = TelemetrySample::from_abi(frame);
        self.ring[self.write_idx] = sample;
        self.write_idx = (self.write_idx + 1) % TELEMETRY_HISTORY_CAP;
        if self.len < TELEMETRY_HISTORY_CAP {
            self.len += 1;
        }
        self.total_ingested += 1;
        self.latest = sample;
        true
    }

    /// Decodes raw 64-byte LE packet and ingests it without heap allocations.
    #[inline]
    pub fn ingest_bytes(&mut self, raw: &[u8; 64]) -> bool {
        let frame = TelemetryFrame64::from_le_bytes(raw);
        self.ingest(&frame)
    }

    #[inline]
    pub const fn latest(&self) -> &TelemetrySample {
        &self.latest
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub const fn total_ingested(&self) -> u64 {
        self.total_ingested
    }

    #[inline]
    pub const fn rejected_packets(&self) -> u64 {
        self.rejected_packets
    }

    /// Copies chronological `frame_time_ms` values into caller-supplied buffer (zero allocation).
    /// Returns the number of samples written.
    pub fn copy_frame_times_ms(&self, out: &mut [f32]) -> usize {
        let count = self.len.min(out.len());
        let start = if self.len == TELEMETRY_HISTORY_CAP {
            (self.write_idx + (TELEMETRY_HISTORY_CAP - count)) % TELEMETRY_HISTORY_CAP
        } else {
            self.len - count
        };
        for (i, slot) in out.iter_mut().take(count).enumerate() {
            let idx = (start + i) % TELEMETRY_HISTORY_CAP;
            *slot = self.ring[idx].frame_time_ms;
        }
        count
    }

    /// Actual throughput is frames divided by total elapsed time. An arithmetic
    /// mean of instantaneous FPS overstates performance whenever frames stall.
    pub fn average_fps(&self) -> f32 {
        let mut count = 0;
        let mut elapsed_ms = 0.0;
        for sample in &self.ring[..self.len] {
            if sample.frame_time_ms > 0.0 {
                count += 1;
                elapsed_ms += f64::from(sample.frame_time_ms);
            }
        }
        if count == 0 { 0.0 } else { (count as f64 * 1000.0 / elapsed_ms) as f32 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voidcast_abi::{TELEMETRY_MODE_ON_AIR, VOIDCAST_TELEMETRY_MAGIC};

    fn sample_frame(seq: u64, frame_time_us: u32) -> TelemetryFrame64 {
        TelemetryFrame64 {
            magic: VOIDCAST_TELEMETRY_MAGIC,
            version: 1,
            mode: TELEMETRY_MODE_ON_AIR,
            frame_seq: seq,
            frame_time_us,
            gpu_time_us: frame_time_us / 2,
            vram_used_mb: 1_800,
            vram_limit_mb: 3_600,
            audio_clock_ns: seq * 16_666_667,
            master_bpm_x100: 12_850,
            active_layers: 4,
            dropped_frames: 1,
            health_flags: 0b1011,
            reserved: [0; 12],
        }
    }

    #[test]
    fn telemetry_bank_rejects_corrupt_magic_and_parses_valid_packets() {
        let mut bank = TelemetryBank::new();

        let mut bad = sample_frame(1, 16_666);
        bad.magic = 0xDEAD_BEEF;
        assert!(!bank.ingest(&bad));
        assert_eq!(bank.rejected_packets(), 1);
        assert!(bank.is_empty());

        let good = sample_frame(42, 16_667);
        assert!(bank.ingest_bytes(&good.to_le_bytes()));
        assert_eq!(bank.len(), 1);
        assert_eq!(bank.total_ingested(), 1);

        let latest = bank.latest();
        assert_eq!(latest.frame_seq, 42);
        assert_eq!(latest.mode, TELEMETRY_MODE_ON_AIR);
        assert!((latest.fps - 59.9988).abs() < 0.01);
        assert!((latest.frame_time_ms - 16.667).abs() < 0.001);
        assert!((latest.gpu_time_ms - 8.333).abs() < 0.001);
        assert_eq!(latest.vram_used_mb, 1_800);
        assert_eq!(latest.vram_limit_mb, 3_600);
        assert!((latest.vram_ratio() - 0.5).abs() < 0.001);
        assert!((latest.bpm - 128.50).abs() < 0.001);
        assert_eq!(latest.dropped_frames, 1);
        assert_eq!(latest.health_flags, 0b1011);
    }

    #[test]
    fn throughput_counts_slow_frames_by_elapsed_time() {
        let mut bank = TelemetryBank::new();
        bank.ingest(&sample_frame(0, 0));
        assert_eq!(bank.average_fps(), 0.0);
        bank.ingest(&sample_frame(1, 10_000));
        bank.ingest(&sample_frame(2, 40_000));
        assert_eq!(bank.average_fps(), 40.0);
    }

    #[test]
    fn telemetry_ring_wraps_cleanly_in_chronological_order() {
        let mut bank = TelemetryBank::new();
        for i in 1..=(TELEMETRY_HISTORY_CAP as u64 + 25) {
            let f = sample_frame(i, (i as u32) * 1_000);
            assert!(bank.ingest(&f));
        }
        assert_eq!(bank.len(), TELEMETRY_HISTORY_CAP);
        assert_eq!(bank.total_ingested(), TELEMETRY_HISTORY_CAP as u64 + 25);

        let mut times = [0.0f32; 5];
        let written = bank.copy_frame_times_ms(&mut times);
        assert_eq!(written, 5);
        // Most recent 5 frames: seq 141..=145 -> 141.0..=145.0 ms
        assert_eq!(times, [141.0, 142.0, 143.0, 144.0, 145.0]);
    }
}
