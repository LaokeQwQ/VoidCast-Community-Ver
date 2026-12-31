//! Shared C-ABI contracts between Go (`voidcastd`), Rust native core (`voidcast-native`),
//! Tier 0 output keeper (`voidcast-presenter`), and Tier 2 UI (`voidcast-studio`).

use core::mem::{align_of, offset_of, size_of};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// ABI version 1.0.0 (`0x0001_0000`) verified across Go `purego` and Rust `cdylib` boundary.
pub const VOIDCAST_ABI_VERSION: u32 = 0x0001_0000;

/// Magic number `"VCT1"` (`0x5643_5431`) identifying a 64-byte `TelemetryFrame64`.
pub const VOIDCAST_TELEMETRY_MAGIC: u32 = 0x5643_5431;

/// Protocol version of the fixed telemetry layout, independent of the library ABI.
pub const VOIDCAST_TELEMETRY_VERSION: u16 = 1;

/// Magic number `"VCS1"` (`0x5643_5331`) identifying a Drop-Oldest `ShmRingHeader`.
pub const VOIDCAST_SHM_RING_MAGIC: u32 = 0x5643_5331;

/// Current SHM ring layout version.
pub const VOIDCAST_SHM_RING_VERSION: u32 = 1;

/// Engine operating mode encoded in `TelemetryFrame64::mode`.
pub const TELEMETRY_MODE_AUTHORING: u16 = 0;
pub const TELEMETRY_MODE_ON_AIR: u16 = 1;
pub const TELEMETRY_MODE_HOT_FIX_OVERLAY: u16 = 2;

/// Pixel format identifiers for `ShmRingHeader::pixel_format` and `ExternalTextureDesc::format`.
pub const PIXEL_FORMAT_BGRA8_UNORM: u32 = 1;
pub const PIXEL_FORMAT_RGBA8_UNORM: u32 = 2;
pub const PIXEL_FORMAT_NV12: u32 = 3;
pub const PIXEL_FORMAT_P010: u32 = 4;

/// Fixed 64-byte cache-line-aligned telemetry packet streamed at 60Hz.
///
/// Must match Go `pkg/protocol.TelemetryFrame64` byte-for-byte.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetryFrame64 {
    pub magic: u32,
    pub version: u16,
    pub mode: u16,
    pub frame_seq: u64,
    pub frame_time_us: u32,
    pub gpu_time_us: u32,
    pub vram_used_mb: u32,
    pub vram_limit_mb: u32,
    pub audio_clock_ns: u64,
    pub master_bpm_x100: u32,
    pub active_layers: u16,
    pub dropped_frames: u16,
    pub health_flags: u32,
    pub reserved: [u8; 12],
}

impl Default for TelemetryFrame64 {
    fn default() -> Self {
        Self {
            magic: VOIDCAST_TELEMETRY_MAGIC,
            version: VOIDCAST_TELEMETRY_VERSION,
            mode: TELEMETRY_MODE_AUTHORING,
            frame_seq: 0,
            frame_time_us: 0,
            gpu_time_us: 0,
            vram_used_mb: 0,
            vram_limit_mb: 0,
            audio_clock_ns: 0,
            master_bpm_x100: 12000,
            active_layers: 0,
            dropped_frames: 0,
            health_flags: 0,
            reserved: [0u8; 12],
        }
    }
}

impl TelemetryFrame64 {
    /// Returns `true` when the packet version and mode are supported and the magic matches [`VOIDCAST_TELEMETRY_MAGIC`].
    #[inline]
    pub const fn is_valid(&self) -> bool {
        self.magic == VOIDCAST_TELEMETRY_MAGIC
            && self.version == VOIDCAST_TELEMETRY_VERSION
            && matches!(
                self.mode,
                TELEMETRY_MODE_AUTHORING | TELEMETRY_MODE_ON_AIR | TELEMETRY_MODE_HOT_FIX_OVERLAY
            )
    }

    /// Encodes the struct into a canonical 64-byte little-endian buffer.
    pub fn to_le_bytes(&self) -> [u8; 64] {
        let mut out = [0u8; 64];
        out[0..4].copy_from_slice(&self.magic.to_le_bytes());
        out[4..6].copy_from_slice(&self.version.to_le_bytes());
        out[6..8].copy_from_slice(&self.mode.to_le_bytes());
        out[8..16].copy_from_slice(&self.frame_seq.to_le_bytes());
        out[16..20].copy_from_slice(&self.frame_time_us.to_le_bytes());
        out[20..24].copy_from_slice(&self.gpu_time_us.to_le_bytes());
        out[24..28].copy_from_slice(&self.vram_used_mb.to_le_bytes());
        out[28..32].copy_from_slice(&self.vram_limit_mb.to_le_bytes());
        out[32..40].copy_from_slice(&self.audio_clock_ns.to_le_bytes());
        out[40..44].copy_from_slice(&self.master_bpm_x100.to_le_bytes());
        out[44..46].copy_from_slice(&self.active_layers.to_le_bytes());
        out[46..48].copy_from_slice(&self.dropped_frames.to_le_bytes());
        out[48..52].copy_from_slice(&self.health_flags.to_le_bytes());
        out[52..64].copy_from_slice(&self.reserved);
        out
    }

    /// Decodes a 64-byte little-endian buffer into `TelemetryFrame64`.
    pub fn from_le_bytes(bytes: &[u8; 64]) -> Self {
        let mut reserved = [0u8; 12];
        reserved.copy_from_slice(&bytes[52..64]);
        Self {
            magic: u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
            version: u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
            mode: u16::from_le_bytes(bytes[6..8].try_into().unwrap()),
            frame_seq: u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
            frame_time_us: u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            gpu_time_us: u32::from_le_bytes(bytes[20..24].try_into().unwrap()),
            vram_used_mb: u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            vram_limit_mb: u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
            audio_clock_ns: u64::from_le_bytes(bytes[32..40].try_into().unwrap()),
            master_bpm_x100: u32::from_le_bytes(bytes[40..44].try_into().unwrap()),
            active_layers: u16::from_le_bytes(bytes[44..46].try_into().unwrap()),
            dropped_frames: u16::from_le_bytes(bytes[46..48].try_into().unwrap()),
            health_flags: u32::from_le_bytes(bytes[48..52].try_into().unwrap()),
            reserved,
        }
    }
}

/// Drop-Oldest cross-process preview ring header (Redline R9).
///
/// The producer (`voidcastd` / `voidcast-native`) writes into `(write_seq + 1) % slot_count`,
/// updates `active_slot` with release ordering, and increments `write_seq` so slow consumers
/// (`voidcast-studio`) never cause backpressure on the stage render loop.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShmRingHeader {
    pub magic: u32,
    pub version: u32,
    pub slot_count: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixel_format: u32,
    pub active_slot: u32,
    pub write_seq: u64,
    pub flags: u32,
    pub reserved: [u8; 20],
}

impl Default for ShmRingHeader {
    fn default() -> Self {
        Self {
            magic: VOIDCAST_SHM_RING_MAGIC,
            version: VOIDCAST_SHM_RING_VERSION,
            slot_count: 3,
            width: 0,
            height: 0,
            stride: 0,
            pixel_format: PIXEL_FORMAT_BGRA8_UNORM,
            active_slot: 0,
            write_seq: 0,
            flags: 0,
            reserved: [0u8; 20],
        }
    }
}

impl ShmRingHeader {
    /// Validates immutable ring geometry. Consumers check the mutable slot
    /// separately after loading it atomically.
    #[inline]
    pub const fn is_valid(&self) -> bool {
        let width = self.width as u64;
        let min_stride = match self.pixel_format {
            PIXEL_FORMAT_BGRA8_UNORM | PIXEL_FORMAT_RGBA8_UNORM => width * 4,
            PIXEL_FORMAT_NV12 => width.div_ceil(2) * 2,
            PIXEL_FORMAT_P010 => width.div_ceil(2) * 4,
            _ => return false,
        };
        self.magic == VOIDCAST_SHM_RING_MAGIC
            && self.version == VOIDCAST_SHM_RING_VERSION
            && self.slot_count > 0
            && self.width > 0
            && self.height > 0
            && self.stride as u64 >= min_stride
    }

    /// Returns the total byte size required for one frame slot (saturating on overflow).
    #[inline]
    pub const fn slot_byte_len(&self) -> usize {
        match self.checked_slot_byte_len() {
            Some(bytes) => bytes,
            None => usize::MAX,
        }
    }

    /// Checked byte size required for one frame slot, returning `None` on overflow.
    #[inline]
    pub const fn checked_slot_byte_len(&self) -> Option<usize> {
        // NV12 and P010 store interleaved UV after Y at the same pitch.
        let height = self.height as usize;
        let rows = match self.pixel_format {
            PIXEL_FORMAT_NV12 | PIXEL_FORMAT_P010 => {
                let Some(rows) = height.checked_add(height.div_ceil(2)) else {
                    return None;
                };
                rows
            }
            _ => height,
        };
        (self.stride as usize).checked_mul(rows)
    }

    /// Checked total byte size of the SHM ring (`size_of::<ShmRingHeader>() + slot_count * slot_byte_len`),
    /// returning `None` if dimensions or slot counts overflow `usize` / `isize::MAX`.
    #[inline]
    pub const fn checked_ring_byte_len(&self) -> Option<usize> {
        if !self.is_valid() || self.active_slot >= self.slot_count {
            return None;
        }
        let Some(slot_bytes) = self.checked_slot_byte_len() else {
            return None;
        };
        let Some(slots_total) = (self.slot_count as usize).checked_mul(slot_bytes) else {
            return None;
        };
        let Some(total) = size_of::<Self>().checked_add(slots_total) else {
            return None;
        };
        if total > isize::MAX as usize {
            return None;
        }
        Some(total)
    }

    /// Atomically loads `write_seq` from an aligned shared-memory `ShmRingHeader` pointer.
    ///
    /// # Safety
    /// `hdr` must be non-null, properly aligned for `ShmRingHeader`, and point to valid readable
    /// shared/atomic memory with no overlapping `&mut ShmRingHeader` or non-atomic writes.
    #[inline]
    pub unsafe fn atomic_load_write_seq(hdr: *const Self) -> u64 {
        unsafe {
            let seq_ptr = core::ptr::addr_of!((*hdr).write_seq).cast_mut();
            AtomicU64::from_ptr(seq_ptr).load(Ordering::Acquire)
        }
    }

    /// Atomically stores `write_seq` into an aligned shared-memory `ShmRingHeader` pointer.
    ///
    /// # Safety
    /// `hdr` must be non-null, properly aligned for `ShmRingHeader`, and point to valid writable
    /// memory with no overlapping `&ShmRingHeader` or `&mut ShmRingHeader` references.
    #[inline]
    pub unsafe fn atomic_store_write_seq(hdr: *mut Self, seq: u64) {
        unsafe {
            let seq_ptr = core::ptr::addr_of_mut!((*hdr).write_seq);
            AtomicU64::from_ptr(seq_ptr).store(seq, Ordering::Release);
        }
    }

    /// Atomically loads `active_slot` from an aligned shared-memory `ShmRingHeader` pointer.
    ///
    /// # Safety
    /// `hdr` must be non-null, properly aligned for `ShmRingHeader`, and point to valid readable
    /// shared/atomic memory with no overlapping `&mut ShmRingHeader` or non-atomic writes.
    #[inline]
    pub unsafe fn atomic_load_active_slot(hdr: *const Self) -> u32 {
        unsafe {
            let slot_ptr = core::ptr::addr_of!((*hdr).active_slot).cast_mut();
            AtomicU32::from_ptr(slot_ptr).load(Ordering::Acquire)
        }
    }

    /// Atomically stores `active_slot` into an aligned shared-memory `ShmRingHeader` pointer.
    ///
    /// # Safety
    /// `hdr` must be non-null, properly aligned for `ShmRingHeader`, and point to valid writable
    /// memory with no overlapping `&ShmRingHeader` or `&mut ShmRingHeader` references.
    #[inline]
    pub unsafe fn atomic_store_active_slot(hdr: *mut Self, slot: u32) {
        unsafe {
            let slot_ptr = core::ptr::addr_of_mut!((*hdr).active_slot);
            AtomicU32::from_ptr(slot_ptr).store(slot, Ordering::Release);
        }
    }
}

/// Platform-native zero-copy GPU external memory handle kind (Redline R5).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalHandleKind {
    WinNtHandle = 1,
    LinuxDmaBufFd = 2,
    MacIoSurfaceId = 3,
}

impl ExternalHandleKind {
    /// Safely decodes a raw `u32` discriminant without assuming validity.
    #[inline]
    pub const fn try_from_u32(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::WinNtHandle),
            2 => Some(Self::LinuxDmaBufFd),
            3 => Some(Self::MacIoSurfaceId),
            _ => None,
        }
    }
}

/// Cross-process zero-copy GPU texture descriptor exchanged between `voidcast-native` and `voidcast-presenter`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalTextureDesc {
    pub kind: ExternalHandleKind,
    pub flags: u32,
    pub handle: u64,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub stride: u32,
    pub modifier: u64,
    pub fence_value: u64,
}

// Compile-time ABI layout invariants — compilation fails immediately if any field shifts.
const _: () = {
    assert!(size_of::<TelemetryFrame64>() == 64);
    assert!(align_of::<TelemetryFrame64>() == 8);
    assert!(offset_of!(TelemetryFrame64, magic) == 0);
    assert!(offset_of!(TelemetryFrame64, version) == 4);
    assert!(offset_of!(TelemetryFrame64, mode) == 6);
    assert!(offset_of!(TelemetryFrame64, frame_seq) == 8);
    assert!(offset_of!(TelemetryFrame64, frame_time_us) == 16);
    assert!(offset_of!(TelemetryFrame64, gpu_time_us) == 20);
    assert!(offset_of!(TelemetryFrame64, vram_used_mb) == 24);
    assert!(offset_of!(TelemetryFrame64, vram_limit_mb) == 28);
    assert!(offset_of!(TelemetryFrame64, audio_clock_ns) == 32);
    assert!(offset_of!(TelemetryFrame64, master_bpm_x100) == 40);
    assert!(offset_of!(TelemetryFrame64, active_layers) == 44);
    assert!(offset_of!(TelemetryFrame64, dropped_frames) == 46);
    assert!(offset_of!(TelemetryFrame64, health_flags) == 48);
    assert!(offset_of!(TelemetryFrame64, reserved) == 52);

    assert!(size_of::<ShmRingHeader>() == 64);
    assert!(align_of::<ShmRingHeader>() == 8);
    assert!(offset_of!(ShmRingHeader, magic) == 0);
    assert!(offset_of!(ShmRingHeader, version) == 4);
    assert!(offset_of!(ShmRingHeader, slot_count) == 8);
    assert!(offset_of!(ShmRingHeader, width) == 12);
    assert!(offset_of!(ShmRingHeader, height) == 16);
    assert!(offset_of!(ShmRingHeader, stride) == 20);
    assert!(offset_of!(ShmRingHeader, pixel_format) == 24);
    assert!(offset_of!(ShmRingHeader, active_slot) == 28);
    assert!(offset_of!(ShmRingHeader, write_seq) == 32);
    assert!(offset_of!(ShmRingHeader, flags) == 40);
    assert!(offset_of!(ShmRingHeader, reserved) == 44);

    assert!(size_of::<ExternalHandleKind>() == 4);
    assert!(size_of::<ExternalTextureDesc>() == 48);
    assert!(align_of::<ExternalTextureDesc>() == 8);
    assert!(offset_of!(ExternalTextureDesc, kind) == 0);
    assert!(offset_of!(ExternalTextureDesc, flags) == 4);
    assert!(offset_of!(ExternalTextureDesc, handle) == 8);
    assert!(offset_of!(ExternalTextureDesc, width) == 16);
    assert!(offset_of!(ExternalTextureDesc, height) == 20);
    assert!(offset_of!(ExternalTextureDesc, format) == 24);
    assert!(offset_of!(ExternalTextureDesc, stride) == 28);
    assert!(offset_of!(ExternalTextureDesc, modifier) == 32);
    assert!(offset_of!(ExternalTextureDesc, fence_value) == 40);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_frame64_layout_and_roundtrip() {
        assert_eq!(size_of::<TelemetryFrame64>(), 64);
        assert_eq!(align_of::<TelemetryFrame64>(), 8);
        assert_eq!(offset_of!(TelemetryFrame64, magic), 0);
        assert_eq!(offset_of!(TelemetryFrame64, version), 4);
        assert_eq!(offset_of!(TelemetryFrame64, mode), 6);
        assert_eq!(offset_of!(TelemetryFrame64, frame_seq), 8);
        assert_eq!(offset_of!(TelemetryFrame64, frame_time_us), 16);
        assert_eq!(offset_of!(TelemetryFrame64, gpu_time_us), 20);
        assert_eq!(offset_of!(TelemetryFrame64, vram_used_mb), 24);
        assert_eq!(offset_of!(TelemetryFrame64, vram_limit_mb), 28);
        assert_eq!(offset_of!(TelemetryFrame64, audio_clock_ns), 32);
        assert_eq!(offset_of!(TelemetryFrame64, master_bpm_x100), 40);
        assert_eq!(offset_of!(TelemetryFrame64, active_layers), 44);
        assert_eq!(offset_of!(TelemetryFrame64, dropped_frames), 46);
        assert_eq!(offset_of!(TelemetryFrame64, health_flags), 52 - 4);
        assert_eq!(offset_of!(TelemetryFrame64, reserved), 52);

        let frame = TelemetryFrame64 {
            magic: VOIDCAST_TELEMETRY_MAGIC,
            version: 1,
            mode: TELEMETRY_MODE_ON_AIR,
            frame_seq: 42_000,
            frame_time_us: 8_333,
            gpu_time_us: 4_120,
            vram_used_mb: 1_536,
            vram_limit_mb: 3_584,
            audio_clock_ns: 9_876_543_210,
            master_bpm_x100: 12_850,
            active_layers: 4,
            dropped_frames: 0,
            health_flags: 0x0000_000F,
            reserved: [0xAA; 12],
        };
        assert!(frame.is_valid());
        let raw = frame.to_le_bytes();
        let decoded = TelemetryFrame64::from_le_bytes(&raw);
        assert_eq!(decoded, frame);
    }

    #[test]
    fn shm_ring_header_layout_and_atomics() {
        assert_eq!(size_of::<ShmRingHeader>(), 64);
        assert_eq!(align_of::<ShmRingHeader>(), 8);
        assert_eq!(offset_of!(ShmRingHeader, magic), 0);
        assert_eq!(offset_of!(ShmRingHeader, version), 4);
        assert_eq!(offset_of!(ShmRingHeader, slot_count), 8);
        assert_eq!(offset_of!(ShmRingHeader, width), 12);
        assert_eq!(offset_of!(ShmRingHeader, height), 16);
        assert_eq!(offset_of!(ShmRingHeader, stride), 20);
        assert_eq!(offset_of!(ShmRingHeader, pixel_format), 24);
        assert_eq!(offset_of!(ShmRingHeader, active_slot), 28);
        assert_eq!(offset_of!(ShmRingHeader, write_seq), 32);
        assert_eq!(offset_of!(ShmRingHeader, flags), 40);
        assert_eq!(offset_of!(ShmRingHeader, reserved), 44);

        let mut hdr = ShmRingHeader {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            ..Default::default()
        };
        assert!(hdr.is_valid());
        assert_eq!(hdr.slot_byte_len(), 1920 * 4 * 1080);
        assert_eq!(hdr.checked_slot_byte_len(), Some(1920 * 4 * 1080));
        assert_eq!(hdr.checked_ring_byte_len(), Some(64 + 3 * 1920 * 4 * 1080));

        // Raw pointer provenance without overlapping shared `&hdr` / `&mut hdr` references.
        let hdr_ptr = core::ptr::addr_of_mut!(hdr);
        unsafe {
            ShmRingHeader::atomic_store_active_slot(hdr_ptr, 2);
            ShmRingHeader::atomic_store_write_seq(hdr_ptr, 99);
            assert_eq!(ShmRingHeader::atomic_load_active_slot(hdr_ptr), 2);
            assert_eq!(ShmRingHeader::atomic_load_write_seq(hdr_ptr), 99);
        }

        // Checked arithmetic rejects overflowing dimensions/slot counts.
        let huge = ShmRingHeader {
            slot_count: u32::MAX,
            width: u32::MAX,
            height: u32::MAX,
            stride: u32::MAX,
            ..Default::default()
        };
        assert_eq!(huge.checked_ring_byte_len(), None);
        if usize::BITS == 64 {
            assert_eq!(huge.checked_slot_byte_len(), Some((u32::MAX as usize) * (u32::MAX as usize)));
        }
    }

    #[test]
    fn reject_unsupported_protocol_headers() {
        let mut frame = TelemetryFrame64 { version: 2, ..Default::default() };
        assert!(!frame.is_valid());
        frame.version = 1;
        frame.mode = 3;
        assert!(!frame.is_valid());
        let hdr = ShmRingHeader { width: 8, height: 5, stride: 32, ..Default::default() };
        for bad in [
            ShmRingHeader { width: 0, ..hdr },
            ShmRingHeader { height: 0, ..hdr },
            ShmRingHeader { stride: 31, ..hdr },
            ShmRingHeader { width: u32::MAX, ..hdr },
            ShmRingHeader { pixel_format: 0, ..hdr },
            ShmRingHeader { active_slot: 3, ..hdr },
        ] {
            assert_eq!(bad.checked_ring_byte_len(), None);
        }
    }

    #[test]
    fn planar_slots_include_padded_chroma_rows_and_check_overflow() {
        for (pixel_format, stride) in [(PIXEL_FORMAT_NV12, 6), (PIXEL_FORMAT_P010, 12)] {
            let hdr = ShmRingHeader {
                pixel_format, width: 5, height: 3, stride, ..Default::default()
            };
            assert_eq!(hdr.slot_byte_len(), stride as usize * 5);
            assert_eq!(hdr.checked_ring_byte_len(), Some(64 + 3 * stride as usize * 5));
            assert!(!ShmRingHeader { stride: stride - 1, ..hdr }.is_valid());
            let huge = ShmRingHeader { stride: u32::MAX, height: u32::MAX, ..hdr };
            assert_eq!(huge.checked_slot_byte_len(), None);
            assert_eq!(huge.slot_byte_len(), usize::MAX);
        }
    }

    #[test]
    fn external_texture_desc_layout() {
        assert_eq!(size_of::<ExternalHandleKind>(), 4);
        assert_eq!(ExternalHandleKind::WinNtHandle as u32, 1);
        assert_eq!(ExternalHandleKind::LinuxDmaBufFd as u32, 2);
        assert_eq!(ExternalHandleKind::MacIoSurfaceId as u32, 3);
        assert_eq!(ExternalHandleKind::try_from_u32(1), Some(ExternalHandleKind::WinNtHandle));
        assert_eq!(ExternalHandleKind::try_from_u32(2), Some(ExternalHandleKind::LinuxDmaBufFd));
        assert_eq!(ExternalHandleKind::try_from_u32(3), Some(ExternalHandleKind::MacIoSurfaceId));
        assert_eq!(ExternalHandleKind::try_from_u32(0), None);
        assert_eq!(ExternalHandleKind::try_from_u32(99), None);
        assert_eq!(size_of::<ExternalTextureDesc>(), 48);
        assert_eq!(align_of::<ExternalTextureDesc>(), 8);
    }
}
