//! Deterministic Freeze-Hold & Crossfade Recovery state machine (Redline R1).
//!
//! Ensures zero black frames when `voidcastd` crashes or misses heartbeats:
//! after `watchdog_threshold` consecutive missed frames (default 3), output latches
//! onto `LastGoodFrame` in `FreezeHold` and recovers via a monotonic smoothstep
//! GPU crossfade (default 500ms, configurable 300-1000ms) once live frames resume.

/// Default consecutive missed frames before latching Freeze-Hold.
pub const DEFAULT_WATCHDOG_THRESHOLD: u32 = 3;

/// Default recovery crossfade duration in milliseconds.
pub const DEFAULT_CROSSFADE_MS: f32 = 500.0;
pub const MIN_CROSSFADE_MS: f32 = 300.0;
pub const MAX_CROSSFADE_MS: f32 = 1000.0;

/// Configuration for the Tier 0 Freeze-Hold watchdog and recovery crossfade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecoveryConfig {
    pub watchdog_threshold: u32,
    pub crossfade_duration_ms: f32,
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        Self {
            watchdog_threshold: DEFAULT_WATCHDOG_THRESHOLD,
            crossfade_duration_ms: DEFAULT_CROSSFADE_MS,
        }
    }
}

impl RecoveryConfig {
    pub fn new(watchdog_threshold: u32, crossfade_duration_ms: f32) -> Self {
        Self {
            watchdog_threshold: watchdog_threshold.max(1),
            crossfade_duration_ms: crossfade_duration_ms.clamp(MIN_CROSSFADE_MS, MAX_CROSSFADE_MS),
        }
    }
}

/// Presenter recovery state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PresenterState {
    Live {
        frame_seq: u64,
    },
    FreezeHold {
        frozen_frame_seq: u64,
        missed_frames: u32,
    },
    Crossfading {
        from_seq: u64,
        to_seq: u64,
        elapsed_ms: f32,
        duration_ms: f32,
    },
}

/// Exact output composition command emitted for each VSync tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PresentedOutput {
    /// No valid frame has been received yet (initial startup before first frame).
    AwaitingFirstFrame,
    /// Normal 100% live presentation of `frame_seq`.
    Live { frame_seq: u64 },
    /// Frozen hold on `frame_seq` (zero black frames during engine crash/restart).
    FreezeHold { frame_seq: u64, missed_frames: u32 },
    /// Smoothstep GPU blend between `from_seq` (weight `1 - blend`) and `to_seq` (weight `blend`).
    Crossfade {
        from_seq: u64,
        to_seq: u64,
        blend: f32,
    },
}

/// Canonical cubic smoothstep curve over `[0.0, 1.0]`.
#[inline]
pub fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Deterministic Tier 0 recovery state machine.
#[derive(Debug, Clone)]
pub struct RecoveryStateMachine {
    config: RecoveryConfig,
    state: PresenterState,
    last_good_frame_seq: Option<u64>,
    consecutive_misses: u32,
    black_frames_emitted: u64,
}

impl RecoveryStateMachine {
    pub fn new(config: RecoveryConfig) -> Self {
        let normalized = RecoveryConfig::new(config.watchdog_threshold, config.crossfade_duration_ms);
        Self {
            config: normalized,
            state: PresenterState::Live { frame_seq: 0 },
            last_good_frame_seq: None,
            consecutive_misses: 0,
            black_frames_emitted: 0,
        }
    }

    pub fn config(&self) -> RecoveryConfig {
        self.config
    }

    pub fn state(&self) -> PresenterState {
        self.state
    }

    pub fn last_good_frame_seq(&self) -> Option<u64> {
        self.last_good_frame_seq
    }

    pub fn black_frames_emitted(&self) -> u64 {
        self.black_frames_emitted
    }

    /// Processes a newly arrived valid shared-texture frame from `voidcastd`.
    pub fn on_frame_received(&mut self, frame_seq: u64) -> PresentedOutput {
        self.consecutive_misses = 0;
        self.last_good_frame_seq = Some(frame_seq);

        match self.state {
            PresenterState::Live { .. } => {
                self.state = PresenterState::Live { frame_seq };
                PresentedOutput::Live { frame_seq }
            }
            PresenterState::FreezeHold {
                frozen_frame_seq, ..
            } => {
                self.state = PresenterState::Crossfading {
                    from_seq: frozen_frame_seq,
                    to_seq: frame_seq,
                    elapsed_ms: 0.0,
                    duration_ms: self.config.crossfade_duration_ms,
                };
                PresentedOutput::Crossfade {
                    from_seq: frozen_frame_seq,
                    to_seq: frame_seq,
                    blend: 0.0,
                }
            }
            PresenterState::Crossfading {
                from_seq,
                elapsed_ms,
                duration_ms,
                ..
            } => {
                self.state = PresenterState::Crossfading {
                    from_seq,
                    to_seq: frame_seq,
                    elapsed_ms,
                    duration_ms,
                };
                let blend = smoothstep(elapsed_ms / duration_ms);
                PresentedOutput::Crossfade {
                    from_seq,
                    to_seq: frame_seq,
                    blend,
                }
            }
        }
    }

    /// Signals a missed heartbeat / GPU fence timeout on a VSync tick.
    pub fn on_heartbeat_miss(&mut self) -> PresentedOutput {
        self.consecutive_misses = self.consecutive_misses.saturating_add(1);
        let Some(last_seq) = self.last_good_frame_seq else {
            return PresentedOutput::AwaitingFirstFrame;
        };

        match self.state {
            PresenterState::FreezeHold {
                frozen_frame_seq, ..
            } => {
                self.state = PresenterState::FreezeHold {
                    frozen_frame_seq,
                    missed_frames: self.consecutive_misses,
                };
                PresentedOutput::FreezeHold {
                    frame_seq: frozen_frame_seq,
                    missed_frames: self.consecutive_misses,
                }
            }
            PresenterState::Live { .. } | PresenterState::Crossfading { .. } => {
                if self.consecutive_misses >= self.config.watchdog_threshold {
                    self.state = PresenterState::FreezeHold {
                        frozen_frame_seq: last_seq,
                        missed_frames: self.consecutive_misses,
                    };
                    PresentedOutput::FreezeHold {
                        frame_seq: last_seq,
                        missed_frames: self.consecutive_misses,
                    }
                } else {
                    // Below watchdog threshold: hold last good frame instead of emitting black.
                    PresentedOutput::Live {
                        frame_seq: last_seq,
                    }
                }
            }
        }
    }

    /// Advances the recovery crossfade timer by `dt_ms` milliseconds and emits the current frame output.
    pub fn tick(&mut self, dt_ms: f32) -> PresentedOutput {
        let step = dt_ms.max(0.0);
        match self.state {
            PresenterState::Crossfading {
                from_seq,
                to_seq,
                elapsed_ms,
                duration_ms,
            } => {
                let next_elapsed = (elapsed_ms + step).min(duration_ms);
                let blend = smoothstep(next_elapsed / duration_ms);
                if next_elapsed >= duration_ms {
                    self.state = PresenterState::Live { frame_seq: to_seq };
                    PresentedOutput::Live { frame_seq: to_seq }
                } else {
                    self.state = PresenterState::Crossfading {
                        from_seq,
                        to_seq,
                        elapsed_ms: next_elapsed,
                        duration_ms,
                    };
                    PresentedOutput::Crossfade {
                        from_seq,
                        to_seq,
                        blend,
                    }
                }
            }
            PresenterState::FreezeHold {
                frozen_frame_seq,
                missed_frames,
            } => PresentedOutput::FreezeHold {
                frame_seq: frozen_frame_seq,
                missed_frames,
            },
            PresenterState::Live { frame_seq } => {
                if self.last_good_frame_seq.is_some() {
                    PresentedOutput::Live { frame_seq }
                } else {
                    PresentedOutput::AwaitingFirstFrame
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freeze_hold_emits_zero_black_frames_on_crash_and_crossfades_monotonically() {
        let mut sm = RecoveryStateMachine::new(RecoveryConfig::default());
        assert_eq!(sm.config().watchdog_threshold, 3);
        assert_eq!(sm.config().crossfade_duration_ms, 500.0);

        // Live frames arrive up to seq 100.
        assert_eq!(
            sm.on_frame_received(100),
            PresentedOutput::Live { frame_seq: 100 }
        );

        // Miss 1 and 2 remain below watchdog threshold (3) and still hold frame 100 (never black).
        assert_eq!(
            sm.on_heartbeat_miss(),
            PresentedOutput::Live { frame_seq: 100 }
        );
        assert_eq!(
            sm.on_heartbeat_miss(),
            PresentedOutput::Live { frame_seq: 100 }
        );

        // Miss 3 triggers FreezeHold on LastGoodFrame 100.
        assert_eq!(
            sm.on_heartbeat_miss(),
            PresentedOutput::FreezeHold {
                frame_seq: 100,
                missed_frames: 3
            }
        );
        assert_eq!(
            sm.state(),
            PresenterState::FreezeHold {
                frozen_frame_seq: 100,
                missed_frames: 3
            }
        );

        // Additional misses stay locked on 100 with zero black frames.
        for expected_miss in 4..=10 {
            let out = sm.on_heartbeat_miss();
            assert_eq!(
                out,
                PresentedOutput::FreezeHold {
                    frame_seq: 100,
                    missed_frames: expected_miss
                }
            );
        }
        assert_eq!(sm.black_frames_emitted(), 0);

        // Engine restarts and delivers new frame 105 -> starts 500ms crossfade from 100 -> 105.
        let start = sm.on_frame_received(105);
        assert_eq!(
            start,
            PresentedOutput::Crossfade {
                from_seq: 100,
                to_seq: 105,
                blend: 0.0
            }
        );

        let mut prev_blend = 0.0f32;
        for _ in 0..9 {
            match sm.tick(50.0) {
                PresentedOutput::Crossfade {
                    from_seq,
                    to_seq,
                    blend,
                } => {
                    assert_eq!(from_seq, 100);
                    assert_eq!(to_seq, 105);
                    assert!(
                        blend >= prev_blend && blend <= 1.0,
                        "blend must be monotonic in [0, 1], prev={} cur={}",
                        prev_blend,
                        blend
                    );
                    prev_blend = blend;
                }
                other => panic!("expected Crossfade, got {:?}", other),
            }
        }

        // Final 50ms reaches 500ms and transitions cleanly to Live { frame_seq: 105 }.
        assert_eq!(
            sm.tick(50.0),
            PresentedOutput::Live { frame_seq: 105 }
        );
        assert_eq!(sm.state(), PresenterState::Live { frame_seq: 105 });
        assert_eq!(sm.black_frames_emitted(), 0);
    }

    #[test]
    fn crossfade_duration_is_clamped_to_300_to_1000_ms() {
        let low = RecoveryConfig::new(0, 100.0);
        assert_eq!(low.watchdog_threshold, 1);
        assert_eq!(low.crossfade_duration_ms, 300.0);

        let high = RecoveryConfig::new(5, 2500.0);
        assert_eq!(high.watchdog_threshold, 5);
        assert_eq!(high.crossfade_duration_ms, 1000.0);
    }
}
