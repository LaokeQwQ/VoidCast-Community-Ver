//! Absolute song time, calibrated desk beats and external show control are
//! mutually exclusive. No queued GO survives a change of clock or loss of lock.
use super::{DeskBeat, Duration, Instant};
use crate::autoshow::SongAnalysis;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Song,
    Beat,
    Code(u64),
}

pub(super) struct Sample {
    pub now: Instant,
    pub beat: DeskBeat,
    pub phase: f32,
    pub timecode: Option<(u64, u64)>,
}

pub(super) struct Clock {
    source: Source,
    start: Instant,
    last: Instant,
    code_origin: u64,
    edge: Option<i64>,
    edge_at: Instant,
}

fn beats(song: &SongAnalysis, at: u32) -> f64 {
    let grid = &song.beats_ms;
    let n = grid.partition_point(|&t| t <= at);
    let period = 60_000. / f64::from(song.bpm);
    if n == 0 {
        return (f64::from(at) - f64::from(grid.first().copied().unwrap_or(0))) / period;
    }
    let base = grid[n - 1];
    let span = grid.get(n).map_or(period, |&next| f64::from(next - base));
    (n - 1) as f64 + f64::from(at - base) / span
}

fn millis(song: &SongAnalysis, count: i64, phase: f32) -> u32 {
    let grid = &song.beats_ms;
    let period = 60_000. / f64::from(song.bpm);
    let position = count as f64 + f64::from(phase);
    let ms = if count < 0 || grid.is_empty() {
        f64::from(grid.first().copied().unwrap_or(0)) + position * period
    } else {
        let i = (count as usize).min(grid.len() - 1);
        let t = grid[i];
        let span = grid.get(i + 1).map_or(period, |&next| f64::from(next - t));
        f64::from(t) + (position - i as f64) * span
    };
    ms.max(0.) as u32
}

/// Four-beat FX position. Keep sub-beat precision in long sets.
pub(super) fn bar(song: &SongAnalysis, ms: u32) -> f32 {
    // Shift only the FX accent, never the transport or incoming clock.
    (beats(song, ms) - f64::from(song.bar_origin.unwrap_or(0))).rem_euclid(4.) as f32
}

impl Clock {
    pub(super) fn new(source: Source, sample: &Sample) -> Option<Self> {
        let code_origin = match source {
            Source::Code(id) => sample.timecode.filter(|&(_, segment)| segment == id)?.0,
            _ => 0,
        };
        Some(Self {
            source,
            start: sample.now,
            last: sample.now,
            code_origin,
            edge: None,
            edge_at: sample.now,
        })
    }

    pub(super) fn source(&self) -> Source {
        self.source
    }

    /// None waits for the first *new* edge after explicit confirmation.
    /// Err cancels the session. Never issue a burst of overdue transitions.
    pub(super) fn position(
        &mut self,
        song: &SongAnalysis,
        sample: &Sample,
        delay: impl FnOnce(u64) -> Option<u64>,
    ) -> Result<Option<u32>, ()> {
        if sample.now < self.last
            || sample.now.duration_since(self.last) > Duration::from_millis(500)
        {
            return Err(());
        }
        self.last = sample.now;
        let age = sample.now.duration_since(self.start);
        let ms = match self.source {
            Source::Song => age.as_millis().min(u128::from(u32::MAX)) as u32,
            Source::Code(id) => {
                let (current, _) = sample
                    .timecode
                    .filter(|&(_, segment)| segment == id)
                    .ok_or(())?;
                // The last locked reading can outlive the sender by 250 ms.
                // Never fire a cue using the cached Confirm sample, even
                // when negative latency compensation would advance it.
                let elapsed = current.checked_sub(self.code_origin).ok_or(())?;
                if elapsed == 0 {
                    return Ok(None);
                }
                let Some(ms) = delay(elapsed) else {
                    return Ok(None);
                };
                u32::try_from(ms).map_err(|_| ())?
            }
            Source::Beat => {
                if !(0.0..1.0).contains(&sample.phase) {
                    return Err(());
                }
                if sample.now.saturating_duration_since(self.edge_at) > Duration::from_millis(3350)
                {
                    return Err(());
                }
                match sample.beat {
                    DeskBeat::Discontinuity => return Err(()),
                    DeskBeat::Crossed(at) if at > self.edge_at && at <= sample.now => {
                        self.edge_at = at;
                        self.edge = Some(
                            self.edge
                                .map_or_else(|| beats(song, 0).floor() as i64, |index| index + 1),
                        );
                    }
                    _ => {}
                }
                let Some(index) = self.edge else {
                    return Ok(None);
                };
                millis(song, index, sample.phase)
            }
        };
        Ok(Some(ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn song() -> SongAnalysis {
        let mut s = SongAnalysis::preset(120., 5000);
        s.beats_ms = vec![100, 600, 1200, 1600];
        s
    }

    #[test]
    fn downbeat_changes_fx_phase_but_not_playhead_or_external_time() {
        let mut s = song();
        let original = s.clone();
        for offset in 0..4_u8 {
            s.bar_origin = Some(offset);
            assert_eq!(bar(&s, s.beats_ms[usize::from(offset)]), 0.);
            for t in [0, 100, 810, 1200, 1600, 2100, 4999] {
                assert_eq!(beats(&s, t), beats(&original, t));
                assert_eq!(millis(&s, 2, 0.25), millis(&original, 2, 0.25));
                assert!((0.0..4.0).contains(&bar(&s, t)));
            }
        }
    }

    #[test]
    fn auto_clock_interpolates_a_variable_beat_grid_and_leadin() {
        let s = song();
        assert_eq!(millis(&s, 1, 0.5), 900);
        assert_eq!(bar(&s, 1400), 2.5);
        assert_eq!(bar(&s, 2100), 0.);
        assert_eq!(millis(&s, -1, 0.), 0);
        assert_eq!(millis(&s, 0, 0.), 100);
        let mut no_grid = s;
        no_grid.beats_ms.clear();
        assert_eq!(bar(&no_grid, 750), 1.5);
        assert_eq!(millis(&no_grid, 1, 0.5), 750);
    }

    #[test]
    fn external_confirmation_waits_for_progress_before_applying_signed_delay() {
        let now = Instant::now();
        let mut sample = Sample {
            now,
            beat: DeskBeat::Waiting,
            phase: 0.,
            timecode: Some((80_000, 7)),
        };
        let mut code = Clock::new(Source::Code(7), &sample).unwrap();
        let s = song();
        sample.now += Duration::from_millis(40);
        assert_eq!(code.position(&s, &sample, Some), Ok(None));
        assert_eq!(code.position(&s, &sample, |t| Some(t + 200)), Ok(None));
        sample.timecode = None;
        assert!(code.position(&s, &sample, Some).is_err());
        sample.timecode = Some((80_040, 8));
        assert!(code.position(&s, &sample, Some).is_err());
        sample.timecode = Some((80_040, 7));
        assert_eq!(code.position(&s, &sample, |t| Some(t + 200)), Ok(Some(240)));
        assert_eq!(code.position(&s, &sample, |t| t.checked_sub(100)), Ok(None));
    }

    #[test]
    fn auto_clock_never_replays_a_beat_before_confirm_or_a_stale_code() {
        let now = Instant::now();
        let mut sample = Sample {
            now,
            beat: DeskBeat::Crossed(now),
            phase: 0.,
            timecode: Some((9817, 4)),
        };
        let mut live = Clock::new(Source::Beat, &sample).unwrap();
        let mut code = Clock::new(Source::Code(4), &sample).unwrap();
        let s = song();
        assert_eq!(live.position(&s, &sample, Some), Ok(None));
        sample.now += Duration::from_millis(52);
        sample.beat = DeskBeat::Crossed(sample.now);
        assert_eq!(live.position(&s, &sample, Some), Ok(Some(0)));
        // Repeating the same edge must not count a second beat.
        assert_eq!(live.position(&s, &sample, Some), Ok(Some(0)));
        sample.beat = DeskBeat::Discontinuity;
        assert!(live.position(&s, &sample, Some).is_err());
        sample.timecode = Some((9900, 4));
        assert_eq!(code.position(&s, &sample, |t| Some(t - 10)), Ok(Some(73)));
        sample.timecode = Some((9900, 5));
        assert!(code.position(&s, &sample, Some).is_err());
        sample.timecode = None;
        assert!(code.position(&s, &sample, Some).is_err());
        let mut internal = Clock::new(Source::Song, &sample).unwrap();
        sample.now += Duration::from_secs(3);
        assert!(internal.position(&s, &sample, Some).is_err());
    }
}
