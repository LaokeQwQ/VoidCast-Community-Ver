//! Explicit speed comparison. Unlike the Tap tempo control this has no
//! access to the clock, follow state, FX queue, or a pending take.
use super::{
    follow::{Rate, Target},
    Duration, Instant,
};

#[derive(Default)]
pub(super) struct Compare {
    source: Option<(Target, f32)>,
    taps: Vec<Instant>,
}

#[derive(Debug, PartialEq)]
pub(super) enum Reading {
    Idle,
    Taps(usize),
    Retry,
    Estimate {
        heard: f32,
        match_rate: Option<Rate>,
    },
}

fn closest(tapped: f32, raw: f32) -> Option<Rate> {
    [Rate::Half, Rate::Normal, Rate::Double]
        .into_iter()
        .find(|rate| {
            rate.apply(raw)
                .is_some_and(|tempo| (tempo / tapped - 1.).abs() <= 0.075)
        })
}

impl Compare {
    fn same(&self, target: Target, raw: f32) -> bool {
        self.source
            .is_some_and(|(old, bpm)| old == target && (raw / bpm - 1.).abs() < 0.035)
    }

    pub(super) fn tap(&mut self, target: Target, raw: f32, now: Instant) {
        if !self.same(target, raw) {
            self.taps.clear();
        }
        if let Some(last) = self.taps.last() {
            let elapsed = now.saturating_duration_since(*last);
            if elapsed < Duration::from_millis(190) {
                return;
            }
            if elapsed > Duration::from_millis(1680) {
                self.taps.clear();
            }
        }
        if self.taps.is_empty() {
            self.source = Some((target, raw));
        }
        if self.taps.len() == 4 {
            self.taps.remove(0);
        }
        self.taps.push(now);
    }

    pub(super) fn read(&self, target: Target, raw: f32, now: Instant) -> Reading {
        if !self.same(target, raw) {
            return Reading::Idle;
        }
        let Some(last) = self.taps.last() else {
            return Reading::Idle;
        };
        let age = now.saturating_duration_since(*last);
        if self.taps.len() < 4 {
            return if age > Duration::from_millis(1680) {
                Reading::Idle
            } else {
                Reading::Taps(self.taps.len())
            };
        }
        if age > Duration::from_secs(8) {
            return Reading::Idle;
        }
        let interval = |i: usize| self.taps[i + 1].duration_since(self.taps[i]).as_secs_f32();
        let mut gaps = [interval(0), interval(1), interval(2)];
        gaps.sort_by(f32::total_cmp);
        if gaps[2] - gaps[0] > gaps[1] * 0.23 {
            return Reading::Retry;
        }
        let heard = 180. / gaps.iter().sum::<f32>();
        if !(39.5..=241.).contains(&heard) {
            return Reading::Retry;
        }
        Reading::Estimate {
            heard,
            match_rate: closest(heard, raw),
        }
    }
}

use super::{Context, Div, VoidCastStudioView};
use crate::gpui_app::routing::network_row;
use gpui::prelude::*;
use gpui::px;

impl VoidCastStudioView {
    pub(super) fn compare_rate(&self, target: Target, raw: f32, cx: &mut Context<Self>) -> Div {
        let state = self.metronome.compare.read(target, raw, Instant::now());
        let button = match state {
            Reading::Taps(i) => format!("{}  {i}/4", self.tr(crate::msg::audio::TAP)),
            _ => self.tr(crate::msg::audio::COMPARE_TAPS).to_owned(),
        };
        let message = match state {
            Reading::Idle | Reading::Taps(_) => self
                .tr(crate::msg::audio::TAP_FOUR_BEATS_COMPARE_TEMPO_STAYS)
                .to_owned(),
            Reading::Retry => self
                .tr(crate::msg::audio::UNEVEN_TAPS_TRY_FOUR_STEADY_BEATS)
                .to_owned(),
            Reading::Estimate { heard, match_rate } => {
                let prefix = format!("{} {heard:.1} BPM", self.tr(crate::msg::audio::TAPS));
                match match_rate {
                    Some(rate) if self.metronome.follow.rate == rate => format!(
                        "{prefix} · {}",
                        self.tr(crate::msg::audio::MATCHES_CURRENT_RATE)
                    ),
                    Some(rate) => {
                        let label = match rate {
                            Rate::Normal => "1×",
                            Rate::Half => "½",
                            Rate::Double => "2×",
                        };
                        format!("{prefix} · {} {label}", self.tr(crate::msg::audio::CLOSEST))
                    }
                    None => format!(
                        "{prefix} · {}",
                        self.tr(crate::msg::audio::NO_CLOSE_MATCH)
                    ),
                }
            }
        };
        network_row()
            .items_center()
            .flex_wrap()
            .child(
                self.keycap("rhythm-compare", button, matches!(state, Reading::Taps(_)))
                    .min_w(px(104.))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |v, _, _, cx| {
                            if v.metronome.expanded
                                && v.metronome.calibrating
                                && v.local_audio_target() == Some(target)
                            {
                                if let Some(bpm) = v.metronome.follow.available_bpm() {
                                    v.metronome.compare.tap(target, bpm, Instant::now());
                                    cx.notify();
                                }
                            }
                        }),
                    ),
            )
            .child(
                self.body_text(message)
                    .flex_1()
                    .min_w(px(180.))
                    .whitespace_normal(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::follow::Follow;
    use super::*;

    #[test]
    fn four_comparison_taps_do_not_apply_a_rate_or_clamp_an_unsupported_bpm() {
        let target = Follow::default().target();
        let at = Instant::now();
        for (raw, step, want) in [
            (85., 353, Some(Rate::Double)),
            (174., 690, Some(Rate::Half)),
            (120., 500, Some(Rate::Normal)),
            (120., 390, None),
        ] {
            let mut check = Compare::default();
            for n in 0..4 {
                check.tap(target, raw, at + Duration::from_millis(n * step));
            }
            let now = at + Duration::from_millis(3 * step);
            let Reading::Estimate { match_rate, .. } = check.read(target, raw, now) else {
                panic!()
            };
            assert_eq!(match_rate, want);
            assert_eq!(check.read(target, raw * 1.09, now), Reading::Idle);
            assert_eq!(
                check.read(target, raw, now + Duration::from_secs(9)),
                Reading::Idle
            );
        }
        assert_eq!(closest(242., 121.), None);
    }

    #[test]
    fn double_clicks_missed_beats_and_stale_taps_are_not_advice() {
        let target = Follow::default().target();
        let at = Instant::now();
        let mut check = Compare::default();
        for ms in [0, 90, 500, 1500, 2000] {
            check.tap(target, 120., at + Duration::from_millis(ms));
        }
        assert_eq!(
            check.read(target, 120., at + Duration::from_secs(2)),
            Reading::Retry
        );
        let then = at + Duration::from_secs(6);
        check.tap(target, 120., then);
        assert_eq!(check.read(target, 120., then), Reading::Taps(1));
        assert_eq!(
            check.read(target, 120., then + Duration::from_secs(2)),
            Reading::Idle
        );
    }
}
