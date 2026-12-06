//! FFmpeg hardware decode opaque session pool ABI boundary (Redline R4 & R5).
//!
//! Keeps raw FFmpeg C struct layouts completely opaque behind a bounded session pool
//! that yields zero-copy `ExternalTextureDesc` GPU handles.

use std::collections::HashMap;
use std::fmt;
use voidcast_abi::{ExternalHandleKind, ExternalTextureDesc, PIXEL_FORMAT_NV12};

/// Supported hardware decode acceleration backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwDecBackend {
    Nvdec,
    Amf,
    VideoToolbox,
    D3d11Va,
    VaApi,
    SoftwareFallback,
}

impl HwDecBackend {
    pub const fn platform_default() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Nvdec
        }
        #[cfg(target_os = "macos")]
        {
            Self::VideoToolbox
        }
        #[cfg(target_os = "linux")]
        {
            Self::VaApi
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            Self::SoftwareFallback
        }
    }

    pub const fn external_handle_kind(&self) -> ExternalHandleKind {
        match self {
            Self::Nvdec | Self::Amf | Self::D3d11Va => ExternalHandleKind::WinNtHandle,
            Self::VaApi => ExternalHandleKind::LinuxDmaBufFd,
            Self::VideoToolbox => ExternalHandleKind::MacIoSurfaceId,
            Self::SoftwareFallback => ExternalHandleKind::WinNtHandle,
        }
    }
}

/// Opaque hardware decoder session handle exported across the native boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HwDecSessionId(pub u64);

/// Codec descriptor for opening a hardware decoder session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HwDecSessionConfig {
    pub codec_fourcc: [u8; 4],
    pub width: u32,
    pub height: u32,
    pub backend: HwDecBackend,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HwDecError {
    InvalidDimensions,
    SessionNotFound(HwDecSessionId),
    AllSessionsBusy { max_sessions: usize },
}

impl fmt::Display for HwDecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDimensions => write!(f, "hardware decoder dimensions must be non-zero"),
            Self::SessionNotFound(id) => write!(f, "hardware decoder session {:?} not found", id),
            Self::AllSessionsBusy { max_sessions } => {
                write!(f, "all {} hardware decoder sessions are pinned/busy", max_sessions)
            }
        }
    }
}

impl std::error::Error for HwDecError {}

#[derive(Debug, Clone)]
struct SessionSlot {
    config: HwDecSessionConfig,
    last_used_tick: u64,
    active_decode: bool,
    frames_decoded: u64,
}

/// Bounded LRU pool of opaque hardware decode sessions (prevents NVDEC session exhaustion).
#[derive(Debug)]
pub struct HwDecSessionPool {
    max_sessions: usize,
    next_id: u64,
    tick: u64,
    sessions: HashMap<HwDecSessionId, SessionSlot>,
}

impl HwDecSessionPool {
    /// Creates a new session pool capped at `max_sessions` (minimum 1).
    pub fn new(max_sessions: usize) -> Self {
        Self {
            max_sessions: max_sessions.max(1),
            next_id: 1,
            tick: 0,
            sessions: HashMap::new(),
        }
    }

    pub fn max_sessions(&self) -> usize {
        self.max_sessions
    }

    pub fn active_count(&self) -> usize {
        self.sessions.len()
    }

    /// Opens a decoder session, evicting the least-recently-used idle session if at capacity.
    pub fn open_session(
        &mut self,
        config: HwDecSessionConfig,
    ) -> Result<(HwDecSessionId, Option<HwDecSessionId>), HwDecError> {
        if config.width == 0 || config.height == 0 {
            return Err(HwDecError::InvalidDimensions);
        }

        let mut evicted = None;
        if self.sessions.len() >= self.max_sessions {
            let victim = self
                .sessions
                .iter()
                .filter(|(_, s)| !s.active_decode)
                .min_by_key(|(_, s)| s.last_used_tick)
                .map(|(id, _)| *id)
                .ok_or(HwDecError::AllSessionsBusy {
                    max_sessions: self.max_sessions,
                })?;
            self.sessions.remove(&victim);
            evicted = Some(victim);
        }

        let id = HwDecSessionId(self.next_id);
        self.next_id += 1;
        self.tick += 1;
        self.sessions.insert(
            id,
            SessionSlot {
                config,
                last_used_tick: self.tick,
                active_decode: false,
                frames_decoded: 0,
            },
        );
        Ok((id, evicted))
    }

    pub fn set_busy(&mut self, id: HwDecSessionId, busy: bool) -> Result<(), HwDecError> {
        self.tick += 1;
        let tick = self.tick;
        let slot = self
            .sessions
            .get_mut(&id)
            .ok_or(HwDecError::SessionNotFound(id))?;
        slot.active_decode = busy;
        slot.last_used_tick = tick;
        Ok(())
    }

    /// Produces a zero-copy `ExternalTextureDesc` descriptor representing a decoded NV12 GPU surface.
    pub fn record_decoded_frame(
        &mut self,
        id: HwDecSessionId,
        external_handle: u64,
        fence_value: u64,
    ) -> Result<ExternalTextureDesc, HwDecError> {
        self.tick += 1;
        let tick = self.tick;
        let slot = self
            .sessions
            .get_mut(&id)
            .ok_or(HwDecError::SessionNotFound(id))?;
        slot.last_used_tick = tick;
        slot.frames_decoded += 1;
        Ok(ExternalTextureDesc {
            kind: slot.config.backend.external_handle_kind(),
            flags: 0,
            handle: external_handle,
            width: slot.config.width,
            height: slot.config.height,
            format: PIXEL_FORMAT_NV12,
            stride: slot.config.width,
            modifier: 0,
            fence_value,
        })
    }

    pub fn close_session(&mut self, id: HwDecSessionId) -> Result<(), HwDecError> {
        self.sessions
            .remove(&id)
            .map(|_| ())
            .ok_or(HwDecError::SessionNotFound(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_session_cap_and_evicts_lru_idle() {
        let mut pool = HwDecSessionPool::new(2);
        let cfg = HwDecSessionConfig {
            codec_fourcc: *b"h264",
            width: 3840,
            height: 2160,
            backend: HwDecBackend::Nvdec,
        };

        let (s1, e1) = pool.open_session(cfg).unwrap();
        let (s2, e2) = pool.open_session(cfg).unwrap();
        assert!(e1.is_none() && e2.is_none());

        // Mark s1 active and decode a frame on s1, leaving s2 idle LRU.
        pool.set_busy(s1, true).unwrap();
        let desc = pool.record_decoded_frame(s1, 0x1234, 7).unwrap();
        assert_eq!(desc.kind, ExternalHandleKind::WinNtHandle);
        assert_eq!(desc.width, 3840);
        assert_eq!(desc.fence_value, 7);

        let (s3, evicted) = pool.open_session(cfg).unwrap();
        assert_eq!(evicted, Some(s2));
        assert_eq!(pool.active_count(), 2);

        // If all remaining sessions are busy, opening another returns AllSessionsBusy.
        pool.set_busy(s3, true).unwrap();
        let err = pool.open_session(cfg).unwrap_err();
        assert!(matches!(err, HwDecError::AllSessionsBusy { max_sessions: 2 }));
    }
}
