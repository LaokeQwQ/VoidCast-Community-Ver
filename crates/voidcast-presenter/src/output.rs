//! Virtual Output & Swapchain Hot-Plug State Machine (Redline R5 & R6).
//!
//! Decouples logical outputs (bound by EDID + port name) from transient physical
//! HDMI/DP/SDI disconnects, occluded windows, minimized (`width == 0 || height == 0`)
//! surfaces, and enforces the macOS no-`Mailbox` presentation policy.

use std::fmt;

/// Target operating system for presentation mode selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputTargetPlatform {
    Windows,
    Linux,
    MacOs,
}

impl OutputTargetPlatform {
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Self::Windows
        }
    }
}

/// Swapchain presentation mode policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentMode {
    Fifo,
    Mailbox,
    Immediate,
}

/// Selects a compliant presentation mode for the target platform (Redline R5).
///
/// On macOS, `Mailbox` is forbidden (`CAMetalDisplayLink` + `Fifo` pacing only).
#[inline]
pub const fn select_present_mode(
    platform: OutputTargetPlatform,
    low_latency_preferred: bool,
) -> PresentMode {
    match platform {
        OutputTargetPlatform::MacOs => PresentMode::Fifo,
        OutputTargetPlatform::Windows | OutputTargetPlatform::Linux => {
            if low_latency_preferred {
                PresentMode::Mailbox
            } else {
                PresentMode::Fifo
            }
        }
    }
}

/// Per-frame physical surface acquisition outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceTick {
    Success,
    Suboptimal,
    Occluded,
    Timeout,
    Outdated { width: u32, height: u32 },
    Lost,
}

/// Reason a logical output switched to virtual offscreen clocking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffscreenReason {
    Occluded,
    ZeroSizedSurface,
    DisplayLost,
}

/// Physical attachment state of a logical stage output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputAttachment {
    Attached {
        width: u32,
        height: u32,
        present_mode: PresentMode,
        suboptimal: bool,
    },
    OffscreenVirtual {
        reason: OffscreenReason,
        last_width: u32,
        last_height: u32,
    },
}

/// Action returned to the Tier 0 presenter loop after handling a surface tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputAction {
    Present,
    PresentAndScheduleReconfigure,
    ReconfigureAndPresent { width: u32, height: u32 },
    RunOffscreenVirtual,
    RetryNextVsync,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputError {
    EdidMismatch {
        expected_edid: String,
        actual_edid: String,
    },
    ZeroSizedReattach,
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EdidMismatch {
                expected_edid,
                actual_edid,
            } => write!(
                f,
                "EDID mismatch on reattach: expected '{}', got '{}'",
                expected_edid, actual_edid
            ),
            Self::ZeroSizedReattach => write!(f, "cannot reattach swapchain with zero width or height"),
        }
    }
}

impl std::error::Error for OutputError {}

/// Logical stage output bound by EDID + connector port name.
#[derive(Debug, Clone)]
pub struct VirtualOutput {
    pub edid_id: String,
    pub port_name: String,
    pub platform: OutputTargetPlatform,
    pub low_latency_preferred: bool,
    attachment: OutputAttachment,
    internal_clock_ticks: u64,
    timeout_count: u64,
    reattach_count: u64,
}

impl VirtualOutput {
    pub fn new(
        edid_id: impl Into<String>,
        port_name: impl Into<String>,
        width: u32,
        height: u32,
        platform: OutputTargetPlatform,
        low_latency_preferred: bool,
    ) -> Self {
        let attachment = if width == 0 || height == 0 {
            OutputAttachment::OffscreenVirtual {
                reason: OffscreenReason::ZeroSizedSurface,
                last_width: width,
                last_height: height,
            }
        } else {
            OutputAttachment::Attached {
                width,
                height,
                present_mode: select_present_mode(platform, low_latency_preferred),
                suboptimal: false,
            }
        };

        Self {
            edid_id: edid_id.into(),
            port_name: port_name.into(),
            platform,
            low_latency_preferred,
            attachment,
            internal_clock_ticks: 0,
            timeout_count: 0,
            reattach_count: 0,
        }
    }

    pub fn attachment(&self) -> OutputAttachment {
        self.attachment
    }

    pub fn internal_clock_ticks(&self) -> u64 {
        self.internal_clock_ticks
    }

    pub fn timeout_count(&self) -> u64 {
        self.timeout_count
    }

    pub fn reattach_count(&self) -> u64 {
        self.reattach_count
    }

    pub fn present_mode(&self) -> PresentMode {
        select_present_mode(self.platform, self.low_latency_preferred)
    }

    /// Processes a swapchain/surface event without ever blocking or panicking on 0x0 resize.
    pub fn handle_surface_tick(&mut self, tick: SurfaceTick) -> OutputAction {
        self.internal_clock_ticks = self.internal_clock_ticks.saturating_add(1);

        if tick == SurfaceTick::Timeout {
            self.timeout_count = self.timeout_count.saturating_add(1);
        }
        // Late events from an obsolete swapchain do not prove that the original
        // display has returned. Only reattach_by_edid may release DisplayLost.
        if let OutputAttachment::OffscreenVirtual { reason, .. } = self.attachment {
            match reason {
                OffscreenReason::DisplayLost => return OutputAction::RunOffscreenVirtual,
                OffscreenReason::ZeroSizedSurface
                    if !matches!(tick, SurfaceTick::Outdated { .. } | SurfaceTick::Lost) =>
                {
                    return OutputAction::RunOffscreenVirtual;
                }
                _ => {}
            }
        }

        match tick {
            SurfaceTick::Success => match self.attachment {
                OutputAttachment::Attached {
                    width,
                    height,
                    present_mode,
                    ..
                } => {
                    self.attachment = OutputAttachment::Attached {
                        width,
                        height,
                        present_mode,
                        suboptimal: false,
                    };
                    OutputAction::Present
                }
                OutputAttachment::OffscreenVirtual {
                    last_width,
                    last_height,
                    ..
                } => {
                    if last_width > 0 && last_height > 0 {
                        self.attachment = OutputAttachment::Attached {
                            width: last_width,
                            height: last_height,
                            present_mode: self.present_mode(),
                            suboptimal: false,
                        };
                        OutputAction::Present
                    } else {
                        OutputAction::RunOffscreenVirtual
                    }
                }
            },
            SurfaceTick::Suboptimal => {
                if let OutputAttachment::Attached {
                    width,
                    height,
                    present_mode,
                    ..
                } = self.attachment
                {
                    self.attachment = OutputAttachment::Attached {
                        width,
                        height,
                        present_mode,
                        suboptimal: true,
                    };
                    OutputAction::PresentAndScheduleReconfigure
                } else {
                    OutputAction::RunOffscreenVirtual
                }
            }
            SurfaceTick::Occluded => {
                let (w, h) = self.last_dimensions();
                self.attachment = OutputAttachment::OffscreenVirtual {
                    reason: OffscreenReason::Occluded,
                    last_width: w,
                    last_height: h,
                };
                OutputAction::RunOffscreenVirtual
            }
            SurfaceTick::Timeout => OutputAction::RetryNextVsync,
            SurfaceTick::Outdated { width, height } => {
                if width == 0 || height == 0 {
                    let (w, h) = self.last_dimensions();
                    self.attachment = OutputAttachment::OffscreenVirtual {
                        reason: OffscreenReason::ZeroSizedSurface,
                        last_width: w,
                        last_height: h,
                    };
                    OutputAction::RunOffscreenVirtual
                } else {
                    self.attachment = OutputAttachment::Attached {
                        width,
                        height,
                        present_mode: self.present_mode(),
                        suboptimal: false,
                    };
                    OutputAction::ReconfigureAndPresent { width, height }
                }
            }
            SurfaceTick::Lost => {
                let (w, h) = self.last_dimensions();
                self.attachment = OutputAttachment::OffscreenVirtual {
                    reason: OffscreenReason::DisplayLost,
                    last_width: w,
                    last_height: h,
                };
                OutputAction::RunOffscreenVirtual
            }
        }
    }

    /// Reattaches a hot-plugged display matching the bound EDID without losing clock continuity.
    pub fn reattach_by_edid(
        &mut self,
        edid_id: &str,
        port_name: &str,
        width: u32,
        height: u32,
    ) -> Result<OutputAction, OutputError> {
        if edid_id != self.edid_id {
            return Err(OutputError::EdidMismatch {
                expected_edid: self.edid_id.clone(),
                actual_edid: edid_id.to_string(),
            });
        }
        if width == 0 || height == 0 {
            return Err(OutputError::ZeroSizedReattach);
        }

        self.port_name = port_name.to_string();
        self.reattach_count = self.reattach_count.saturating_add(1);
        self.attachment = OutputAttachment::Attached {
            width,
            height,
            present_mode: self.present_mode(),
            suboptimal: false,
        };
        Ok(OutputAction::ReconfigureAndPresent { width, height })
    }

    fn last_dimensions(&self) -> (u32, u32) {
        match self.attachment {
            OutputAttachment::Attached { width, height, .. } => (width, height),
            OutputAttachment::OffscreenVirtual {
                last_width,
                last_height,
                ..
            } => (last_width, last_height),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_all_surface_tick_variants_and_zero_size_guard() {
        let mut out = VirtualOutput::new(
            "EDID-NOVASTAR-MCTRL4K-01",
            "DP-1",
            3840,
            2160,
            OutputTargetPlatform::Windows,
            true,
        );
        assert_eq!(out.present_mode(), PresentMode::Mailbox);

        assert_eq!(out.handle_surface_tick(SurfaceTick::Success), OutputAction::Present);
        assert_eq!(
            out.handle_surface_tick(SurfaceTick::Suboptimal),
            OutputAction::PresentAndScheduleReconfigure
        );
        assert_eq!(
            out.handle_surface_tick(SurfaceTick::Timeout),
            OutputAction::RetryNextVsync
        );
        assert_eq!(out.timeout_count(), 1);

        // Minimized / zero-sized Outdated must NEVER attempt 0x0 swapchain creation.
        assert_eq!(
            out.handle_surface_tick(SurfaceTick::Outdated {
                width: 0,
                height: 0
            }),
            OutputAction::RunOffscreenVirtual
        );
        assert_eq!(
            out.attachment(),
            OutputAttachment::OffscreenVirtual {
                reason: OffscreenReason::ZeroSizedSurface,
                last_width: 3840,
                last_height: 2160
            }
        );

        // Non-zero Outdated reconfigures cleanly.
        assert_eq!(
            out.handle_surface_tick(SurfaceTick::Outdated {
                width: 1920,
                height: 1080
            }),
            OutputAction::ReconfigureAndPresent {
                width: 1920,
                height: 1080
            }
        );

        // Occluded transitions to OffscreenVirtual while advancing internal clock.
        assert_eq!(
            out.handle_surface_tick(SurfaceTick::Occluded),
            OutputAction::RunOffscreenVirtual
        );
        assert_eq!(out.internal_clock_ticks(), 6);
    }

    #[test]
    fn lost_to_offscreen_virtual_to_reattach_by_edid() {
        let mut out = VirtualOutput::new(
            "EDID-LED-MAIN",
            "HDMI-A-1",
            3840,
            2160,
            OutputTargetPlatform::Linux,
            false,
        );
        assert_eq!(
            out.handle_surface_tick(SurfaceTick::Lost),
            OutputAction::RunOffscreenVirtual
        );
        assert!(matches!(
            out.attachment(),
            OutputAttachment::OffscreenVirtual {
                reason: OffscreenReason::DisplayLost,
                ..
            }
        ));

        // Mismatched EDID is rejected safely.
        let err = out
            .reattach_by_edid("EDID-WRONG-MONITOR", "HDMI-A-2", 3840, 2160)
            .unwrap_err();
        assert!(matches!(err, OutputError::EdidMismatch { .. }));

        // Matching EDID on a different physical port restores physical output seamlessly.
        let action = out
            .reattach_by_edid("EDID-LED-MAIN", "HDMI-A-2", 3840, 2160)
            .unwrap();
        assert_eq!(
            action,
            OutputAction::ReconfigureAndPresent {
                width: 3840,
                height: 2160
            }
        );
        assert_eq!(out.port_name, "HDMI-A-2");
        assert_eq!(out.reattach_count(), 1);
    }

    #[test]
    fn lost_surface_stays_virtual_until_valid_edid_reattachment() {
        let mut out = VirtualOutput::new("A", "DP", 1280, 720, OutputTargetPlatform::Windows, true);
        for tick in [
            SurfaceTick::Lost,
            SurfaceTick::Success,
            SurfaceTick::Outdated { width: 1920, height: 1080 },
            SurfaceTick::Timeout,
            SurfaceTick::Occluded,
            SurfaceTick::Suboptimal,
        ] {
            assert_eq!(out.handle_surface_tick(tick), OutputAction::RunOffscreenVirtual);
        }
        assert_eq!(out.internal_clock_ticks(), 6);
        assert_eq!(out.timeout_count(), 1);
        assert!(out.reattach_by_edid("B", "DP", 1920, 1080).is_err());
        assert_eq!(out.handle_surface_tick(SurfaceTick::Success), OutputAction::RunOffscreenVirtual);
        out.reattach_by_edid("A", "DP", 1280, 720).unwrap();
        assert_eq!(out.handle_surface_tick(SurfaceTick::Success), OutputAction::Present);
    }

    #[test]
    fn minimized_surface_requires_positive_dimensions_to_resume() {
        let mut out = VirtualOutput::new("A", "DP", 1280, 720, OutputTargetPlatform::Windows, true);
        out.handle_surface_tick(SurfaceTick::Outdated { width: 0, height: 720 });
        out.handle_surface_tick(SurfaceTick::Occluded);
        assert_eq!(out.handle_surface_tick(SurfaceTick::Success), OutputAction::RunOffscreenVirtual);
        out.handle_surface_tick(SurfaceTick::Outdated { width: 640, height: 480 });
        out.handle_surface_tick(SurfaceTick::Occluded);
        assert_eq!(out.handle_surface_tick(SurfaceTick::Success), OutputAction::Present);
    }

    #[test]
    fn macos_never_uses_mailbox_present_mode() {
        assert_eq!(
            select_present_mode(OutputTargetPlatform::MacOs, true),
            PresentMode::Fifo
        );
        assert_eq!(
            select_present_mode(OutputTargetPlatform::MacOs, false),
            PresentMode::Fifo
        );
        assert_eq!(
            select_present_mode(OutputTargetPlatform::Windows, true),
            PresentMode::Mailbox
        );
        assert_eq!(
            select_present_mode(OutputTargetPlatform::Linux, true),
            PresentMode::Mailbox
        );
    }

    #[test]
    fn zero_sized_constructor_and_reattach_guard() {
        let mut out = VirtualOutput::new(
            "EDID-ZERO",
            "DP-3",
            0,
            1080,
            OutputTargetPlatform::Windows,
            true,
        );
        assert_eq!(
            out.attachment(),
            OutputAttachment::OffscreenVirtual {
                reason: OffscreenReason::ZeroSizedSurface,
                last_width: 0,
                last_height: 1080,
            }
        );
        assert_eq!(
            out.handle_surface_tick(SurfaceTick::Success),
            OutputAction::RunOffscreenVirtual
        );
        assert_eq!(
            out.reattach_by_edid("EDID-ZERO", "DP-3", 0, 1080).unwrap_err(),
            OutputError::ZeroSizedReattach
        );
        assert_eq!(
            out.reattach_by_edid("EDID-ZERO", "DP-3", 1920, 0).unwrap_err(),
            OutputError::ZeroSizedReattach
        );
    }
}
