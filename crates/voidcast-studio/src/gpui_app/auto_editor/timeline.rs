//! One paint pass, independent of song length. The selected edit position is
//! separate from the transport playhead; neither can silently move a cue.
use super::*;
use std::{cell::Cell, rc::Rc};

pub(super) fn stamp(ms: u32) -> String {
    format!(
        "{:02}:{:02}.{:02}",
        ms / 60_000,
        ms / 1000 % 60,
        ms / 10 % 100
    )
}

#[derive(Clone, Copy)]
struct Span {
    first: u32,
    end: u32,
}

impl Span {
    fn position(self, ms: u32) -> f32 {
        ms.saturating_sub(self.first) as f32 / self.end.saturating_sub(self.first).max(1) as f32
    }
    fn at(self, ratio: f32) -> u32 {
        let len = self.end.saturating_sub(self.first);
        self.first + ((ratio.clamp(0., 1.) * len as f32) as u32).min(len.saturating_sub(1))
    }
    fn energy(self, song: &SongAnalysis) -> Vec<f32> {
        if song.energy.is_empty() || song.duration_ms == 0 {
            return Vec::new();
        }
        let len = song.energy.len();
        let index = |ms: u32| ((u64::from(ms) * len as u64) / u64::from(song.duration_ms)) as usize;
        let start = index(self.first).min(len - 1);
        let end = (index(self.end.saturating_sub(1)) + 1).min(len);
        let samples = &song.energy[start..end];
        samples
            .chunks(samples.len().div_ceil(212).max(1))
            .map(|c| c.iter().copied().fold(0.0, f32::max))
            .collect()
    }
    fn grid(self, beats: &[u32], origin: u8) -> Vec<(f32, bool)> {
        let lo = beats.partition_point(|b| *b < self.first);
        let hi = beats.partition_point(|b| *b < self.end);
        let step = (hi - lo).div_ceil(176).max(1).next_power_of_two();
        // If the overview has to decimate, keep the calibrated phase,
        // even for sparse views where every visible tick is a downbeat.
        let origin = usize::from(origin);
        let first = lo + (origin % step + step - lo % step) % step;
        (first..hi)
            .step_by(step)
            .map(|i| (self.position(beats[i]), i % 4 == origin))
            .collect()
    }
}

impl VoidCastStudioView {
    pub(super) fn auto_wave(
        &self,
        song: &SongAnalysis,
        show: Option<&AutoShow>,
        selected: usize,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let palette = self.theme.palette;
        let range = match show
            .and_then(|s| s.sections.get(selected))
            .filter(|_| self.auto_editor.zoom)
        {
            Some(s) => Span {
                first: s.segment.start_ms,
                end: s.segment.end_ms,
            },
            None => Span {
                first: 0,
                end: song.duration_ms,
            },
        };
        let energy = range.energy(song);
        let beats = range.grid(&song.beats_ms, song.bar_origin.unwrap_or(0));
        let sections = song
            .segments
            .iter()
            .enumerate()
            .filter(|(_, seg)| seg.start_ms < range.end && seg.end_ms > range.first)
            .map(|(i, seg)| {
                let active = show.is_some() && i == selected;
                let locked = show
                    .and_then(|s| s.sections.get(i))
                    .is_some_and(|s| s.locked);
                let ink = match seg.kind {
                    SectionKind::Intro | SectionKind::Outro => palette.arena_muted(),
                    SectionKind::BuildUp => palette.arena_amber(),
                    SectionKind::Drop => palette.arena_teal_bright(),
                    SectionKind::Breakdown => Color::hex(TRACK_COLOR_PALETTE[1]),
                };
                (
                    range.position(seg.start_ms),
                    range.position(seg.end_ms),
                    ink,
                    active,
                    locked,
                )
            })
            .collect::<Vec<_>>();
        let mut cues = Vec::new();
        if let Some(s) = show {
            let mut before: Option<f32> = None;
            for cue in s
                .cues()
                .filter(|c| c.at_ms >= range.first && c.at_ms < range.end)
            {
                let at = range.position(cue.at_ms);
                if before.is_none_or(|prev| at - prev >= 0.004) {
                    cues.push(at);
                    before = Some(at);
                }
            }
        }
        let playing = self.auto_previewing() || self.auto_live();
        let cursor = self
            .auto_editor
            .cursor_ms
            .clamp(range.first, range.end.saturating_sub(1));
        let playhead = (self.auto_seconds() * 1000.) as u32;
        let marker = if show.is_some() {
            Some(range.position(cursor))
        } else {
            self.auto_editor.grid_focus_ms.map(|ms| range.position(ms))
        };
        let play = (playing && (range.first..range.end).contains(&playhead))
            .then(|| range.position(playhead));
        let rect = Rc::new(Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let painted = rect.clone();
        let id = self.auto_editor.project;
        let bridge = if show.is_none() {
            self.auto_editor.audio.as_ref().and_then(|r| r.longest_bridge_ms)
                .map(|(a,b)| (range.position(a), range.position(b)))
        } else {
            None
        };
        let builder = show.is_none();
        let version = self.workspace.auto_show.as_ref().map(AutoShow::revision);
        let revision = self.auto_editor.revision;
        let clickable = if builder {
            self.auto_grid_editable() && song.beats_ms.len() >= 4
        } else {
            !self.auto_live()
        };
        div()
            .id("auto-show-wave")
            .w_full()
            .h(px(if show.is_some() { 102. } else { 67. }))
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(px(5.))
            .bg(to_gpui_rgb(palette.arena_well()))
            .when(clickable, |el| {
                el.cursor_pointer().on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |v, e: &gpui::MouseDownEvent, w, cx| {
                        let b = rect.get();
                        let width = f32::from(b.size.width);
                        if width > 1.
                            && id == v.auto_editor.project
                            && revision == v.auto_editor.revision
                            && version == v.workspace.auto_show.as_ref().map(AutoShow::revision)
                        {
                            let ms = range.at(f32::from(e.position.x - b.left()) / width);
                            let action = if builder {
                                Action::GridFocus(ms)
                            } else if v.auto_previewing() {
                                Action::Preview(ms)
                            } else {
                                Action::Cursor(ms)
                            };
                            v.auto_action(action, w, cx);
                        }
                    }),
                )
            })
            .child(
                gpui::canvas(
                    move |b, _, _| painted.set(b),
                    move |b: gpui::Bounds<gpui::Pixels>, _, window, _| {
                        let w = f32::from(b.size.width);
                        let h = f32::from(b.size.height);
                        if w < 2. || h < 30. {
                            return;
                        }
                        let mut paint =
                            |x: f32, y: f32, width: f32, height: f32, color: Color, alpha: f32| {
                                let rect = gpui::Bounds::new(
                                    point(b.left() + px(x), b.top() + px(y)),
                                    size(px(width), px(height)),
                                );
                                window
                                    .paint_quad(gpui::fill(rect, to_gpui_hsla_alpha(color, alpha)));
                            };
                        for (a, z, ink, selected, locked) in sections {
                            let dx = ((z - a) * w - 1.).max(1.);
                            paint(a * w, 0., dx, h, ink, if selected { 0.16 } else { 0.04 });
                            paint(
                                a * w,
                                0.,
                                dx,
                                if selected { 8. } else { 4. },
                                ink,
                                if selected { 1. } else { 0.65 },
                            );
                            if locked {
                                paint(a * w, 9., dx, 2., palette.arena_amber(), 1.);
                            }
                        }
                        for (at, strong) in beats {
                            paint(
                                at * w,
                                12.,
                                1.,
                                h - 24.,
                                palette.arena_text(),
                                if strong { 0.55 } else { 0.09 },
                            );
                        }
                        let step = w / energy.len().max(1) as f32;
                        for (i, e) in energy.into_iter().enumerate() {
                            let height = (h - 30.) * e.clamp(0., 1.);
                            paint(
                                i as f32 * step,
                                h - 15. - height,
                                (step - 1.).max(1.),
                                height.max(1.),
                                palette.arena_teal_bright(),
                                0.77,
                            );
                        }
                        if let Some((a,b)) = bridge {
                            paint(a * w, h - 10., ((b - a) * w).max(1.), 4., palette.arena_amber(), 0.95);
                        }
                        for at in cues {
                            paint(at * w, h - 10., 2., 7., palette.arena_amber(), 0.9);
                        }
                        if let Some(at) = marker {
                            paint(at * w, 0., 1., h, palette.arena_text(), 1.);
                        }
                        if let Some(at) = play {
                            paint(at * w, 0., 2., h, palette.arena_amber(), 1.);
                        }
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_keep_end_exclusive_even_at_last_pixel() {
        let span = Span {
            first: 1234,
            end: 2234,
        };
        assert_eq!(span.at(-1.), 1234);
        assert_eq!(span.at(0.5), 1734);
        assert_eq!(span.at(1.), 2233);
        assert_eq!(
            span.grid(&[1233, 1234, 1734, 2234], 0),
            [(0., false), (0.5, false)]
        );
    }

    #[test]
    fn long_track_overview_is_bounded_and_preserves_peaks() {
        let span = Span {
            first: 0,
            end: 7_200_000,
        };
        let mut song = SongAnalysis::preset(120., 120_000);
        song.duration_ms = span.end;
        song.energy = vec![0.; 65_536];
        song.energy[5000] = 1.;
        let samples = span.energy(&song);
        assert!(samples.len() <= 212 && samples.contains(&1.));
        let beats = (0..36_000).map(|i| i * 200).collect::<Vec<_>>();
        for p in 0..4_u8 {
            let grid = span.grid(&beats, p);
            assert!(grid.len() <= 176 && !grid.is_empty());
            assert!(grid.iter().all(|tick|tick.1));
            assert_eq!(grid[0].0, span.position(beats[usize::from(p)]));
        }
    }
}
