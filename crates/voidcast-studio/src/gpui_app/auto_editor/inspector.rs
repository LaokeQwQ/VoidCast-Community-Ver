use super::*;
use crate::autoshow::Section;
use panel::row;
use timeline::stamp;

fn nearby(total: usize, current: usize, count: usize) -> std::ops::Range<usize> {
    let first = current
        .saturating_sub(count / 2)
        .min(total.saturating_sub(count));
    first..(first + count).min(total)
}

fn percentage(value: f32) -> String {
    format!("{:.0}%", value * 100.)
}

impl VoidCastStudioView {
    fn auto_level(
        &self,
        id: &str,
        value: f32,
        enabled: bool,
        change: impl Fn(f32) -> Edit,
        cx: &mut Context<Self>,
    ) -> Div {
        h_flex()
            .gap(px(3.))
            .items_center()
            .flex_shrink_0()
            .child(
                self.auto_key(
                    format!("{id}-down"),
                    "−",
                    Action::Edit(change((value - 0.05).max(0.))),
                    false,
                    enabled && value > 0.,
                    cx,
                )
                .px_0()
                .w(px(28.)),
            )
            .child(
                div()
                    .w(px(48.))
                    .text_center()
                    .font_family(crate::theme::mono_family())
                    .child(percentage(value)),
            )
            .child(
                self.auto_key(
                    format!("{id}-up"),
                    "+",
                    Action::Edit(change((value + 0.05).min(1.))),
                    false,
                    enabled && value < 1.,
                    cx,
                )
                .px_0()
                .w(px(28.)),
            )
    }

    pub(super) fn auto_inspector(&self, show: &AutoShow, cx: &mut Context<Self>) -> Div {
        let d = &self.auto_editor;
        let en = self.prefs.english;
        let p = self.theme.palette;
        let ms = d.cursor_ms.min(show.song.duration_ms.saturating_sub(1));
        let Some(i) = show.section_at(ms) else {
            return self.body_text(self.tr(m::AUTO_INVALID));
        };
        let s = &show.sections[i];
        let j = s.cues.partition_point(|c| c.at_ms <= ms).saturating_sub(1);
        let Some(cue) = s.cues.get(j) else {
            return self.body_text(self.tr(m::AUTO_INVALID));
        };
        let seg = s.segment;
        let song = &show.song;
        let mut nav = row().child(self.auto_key(
            "prev-section",
            "‹",
            Action::Cursor(show.sections[i.saturating_sub(1)].segment.start_ms),
            false,
            i > 0,
            cx,
        ));
        for k in nearby(
            show.sections.len(),
            i,
            if self.window_size.0 < 880. { 4 } else { 6 },
        ) {
            let section = &show.sections[k];
            let label = format!("{:02}  {}", k + 1, section.segment.kind.label(en));
            nav = nav.child(
                self.auto_key(
                    format!("section-{k}"),
                    label,
                    Action::Cursor(section.segment.start_ms),
                    k == i,
                    true,
                    cx,
                )
                .h(px(35.))
                .px(px(4.))
                .min_w(px(93.))
                .flex_1()
                .when(section.locked, |b| {
                    b.border_b_2().border_color(to_gpui_rgb(p.arena_amber()))
                }),
            );
        }
        nav = nav.child(self.auto_key(
            "next-section",
            "›",
            Action::Cursor(seg.end_ms),
            false,
            i + 1 < show.sections.len(),
            cx,
        ));
        let mut overview = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(7.))
            .child(
                row()
                    .child(self.heading(show.style.label(en)))
                    .child(self.body_text(format!(
                        "{:.1} BPM  ·  {}  ·  {} {}",
                        song.bpm,
                        stamp(song.duration_ms),
                        show.sections.len(),
                        self.tr(m::AUTO_SECTIONS)
                    )))
                    .child(div().flex_1())
                    .child(self.auto_key(
                        "zoom",
                        self.tr(if d.zoom { m::AUTO_FULL } else { m::AUTO_ZOOM }),
                        Action::Zoom,
                        d.zoom,
                        true,
                        cx,
                    )),
            )
            .child(self.auto_wave(song, Some(show), i, cx))
            .child(self.body_text(self.tr(m::AUTO_WAVE_HINT)));
        if let Some((_, note)) = d.folder_receipt.as_ref().filter(|(r, _)| *r == show.revision()) {
            overview = overview.child(self.body_text(note.clone()));
        }
        if self.auto_live() || self.auto_previewing() {
            let at = (self.auto_seconds() * 1000.) as u32;
            if let Some(k) = show.section_at(at) {
                let label = format!(
                    "{}  {:02}   ·   {}",
                    self.tr(m::AUTO_PLAYHEAD),
                    k + 1,
                    show.sections[k].segment.kind.label(en)
                );
                overview = overview.child(
                    self.body_text(label)
                        .text_color(to_gpui_rgb(p.arena_teal_bright())),
                );
            }
        }
        let mut above = h_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(12.))
            .items_center()
            .child(overview);
        if let Some(picture) = self.auto_picture() {
            let w = (self.window_size.0 * 0.28).clamp(180., 308.);
            above = above.child(
                div()
                    .w(px(w))
                    .h(px(w * 9. / 16.))
                    .flex_shrink_0()
                    .bg(to_gpui_rgb(Color::hex(0x000000)))
                    .child(
                        img(ImageSource::Render(picture))
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }
        let mut kinds = row().child(self.auto_caption(m::AUTO_SECTION_KIND));
        for kind in SectionKind::ALL {
            kinds = kinds.child(self.auto_key(
                format!("kind-{kind:?}"),
                kind.label(en),
                Action::Edit(Edit::Kind(i, kind)),
                seg.kind == kind,
                !s.locked,
                cx,
            ));
        }
        let beats = s.beats_per_cue;
        let body = v_flex()
            .w_full()
            .p(px(18.))
            .gap(px(10.))
            .child(above)
            .child(nav)
            .child(
                row()
                    .child(self.heading(format!(
                        "{:02} / {:02}   ·   {}",
                        i + 1,
                        show.sections.len(),
                        seg.kind.label(en)
                    )))
                    .child(self.body_text(format!(
                        "{} – {}    ·    {} {}",
                        stamp(seg.start_ms),
                        stamp(seg.end_ms),
                        self.tr(m::AUTO_ENERGY),
                        percentage(seg.energy)
                    )))
                    .child(div().flex_1())
                    .child(self.auto_key(
                        "lock",
                        self.tr(if s.locked {
                            m::AUTO_UNLOCK
                        } else {
                            m::AUTO_LOCK
                        }),
                        Action::Edit(Edit::Lock(i, !s.locked)),
                        s.locked,
                        true,
                        cx,
                    ))
                    .child(self.auto_key(
                        "regen",
                        self.tr(m::AUTO_REGEN),
                        Action::Edit(Edit::Regenerate(i)),
                        false,
                        !s.locked,
                        cx,
                    )),
            )
            .child(kinds)
            .child(
                row()
                    .child(self.auto_caption(m::AUTO_INTERVAL))
                    .child(self.auto_key(
                        "slower",
                        self.tr(m::AUTO_SLOW),
                        Action::Edit(Edit::Rate(i, (beats * 2).min(128))),
                        false,
                        !s.locked && beats < 128,
                        cx,
                    ))
                    .child(self.heading(format!("{beats} {}", self.tr(m::AUTO_BEATS))))
                    .child(self.auto_key(
                        "faster",
                        self.tr(m::AUTO_FAST),
                        Action::Edit(Edit::Rate(i, (beats / 2).max(1))),
                        false,
                        !s.locked && beats > 1,
                        cx,
                    ))
                    .child(div().w(px(10.)))
                    .child(self.body_text(self.tr(m::AUTO_STRENGTH)))
                    .child(self.auto_level(
                        "strength",
                        s.strength,
                        !s.locked,
                        |v| Edit::Strength(i, v),
                        cx,
                    )),
            )
            .child(self.body_text(self.tr(if s.locked {
                m::AUTO_LOCK_HINT
            } else {
                m::AUTO_SECTION_HINT
            })));
        if !d.advanced {
            return body.child(
                row()
                    .child(self.body_text(format!(
                        "{}  {}/{}   ·   {}   ·   FX {}  {}",
                        self.tr(m::AUTO_CUE),
                        j + 1,
                        s.cues.len(),
                        cue.transition.label(en),
                        cue.fx.label(en),
                        percentage(cue.intensity)
                    )))
                    .child(div().flex_1())
                    .child(self.auto_key(
                        "fine",
                        self.tr(m::AUTO_FINE),
                        Action::Advanced(true),
                        false,
                        true,
                        cx,
                    )),
            );
        }
        let mut modes = row().child(self.auto_caption(m::AUTO_RESTYLE));
        for style in Style::ALL {
            modes = modes.child(
                self.auto_key(
                    format!("restyle-{style:?}"),
                    style.label(en),
                    Action::Edit(Edit::Style(style)),
                    show.style == style,
                    true,
                    cx,
                )
                .px(px(6.)),
            );
        }
        body.child(self.auto_cue_panel(i, j, s, cx))
            .child(modes)
            .child(self.body_text(self.tr(m::AUTO_STYLE_HINT)))
    }

    fn auto_cue_panel(&self, i: usize, j: usize, s: &Section, cx: &mut Context<Self>) -> Div {
        let en = self.prefs.english;
        let cue = &s.cues[j];
        let prev = s.cues[j.saturating_sub(1)].at_ms;
        let next = s.cues.get(j + 1).map_or(s.segment.end_ms, |c| c.at_ms);
        let movable = !s.locked && j > 0 && !s.layer_locks.contains(&true);
        let mut fx = row().child(self.auto_caption(m::AUTO_FX));
        for effect in AutoFx::ALL {
            fx = fx.child(self.auto_key(
                format!("fx-{effect:?}"),
                effect.label(en),
                Action::Edit(Edit::Fx(i, j, effect)),
                cue.fx == effect,
                !s.locked,
                cx,
            ));
        }
        fx = fx.child(self.auto_level(
            "intensity",
            cue.intensity,
            !s.locked,
            |v| Edit::Intensity(i, j, v),
            cx,
        ));
        let mut transition = row().child(self.auto_caption(m::AUTO_TRANSITION));
        for t in Transition::ALL {
            transition = transition.child(self.auto_key(
                format!("tx-{t:?}"),
                t.label(en),
                Action::Edit(Edit::Transition(i, j, t)),
                cue.transition == t,
                !s.locked,
                cx,
            ));
        }
        if cue.fade_ms != 0 {
            transition = transition.child(self.body_text(format!("{} ms", cue.fade_ms)));
        }
        let mut body = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(7.))
            .pt(px(11.))
            .border_t_1()
            .border_color(to_gpui_rgb(self.theme.palette.arena_control_hover()))
            .child(
                row()
                    .child(self.heading(format!(
                        "{}  {}/{}",
                        self.tr(m::AUTO_CUE),
                        j + 1,
                        s.cues.len()
                    )))
                    .child(self.auto_key("prev-cue", "‹", Action::Cursor(prev), false, j > 0, cx))
                    .child(self.heading(stamp(cue.at_ms)))
                    .child(self.auto_key(
                        "next-cue",
                        "›",
                        Action::Cursor(next),
                        false,
                        j + 1 < s.cues.len(),
                        cx,
                    ))
                    .child(self.auto_key(
                        "earlier",
                        "−50 ms",
                        Action::Edit(Edit::MoveCue(i, j, cue.at_ms.saturating_sub(50))),
                        false,
                        movable && cue.at_ms > prev + 50,
                        cx,
                    ))
                    .child(self.auto_key(
                        "later",
                        "+50 ms",
                        Action::Edit(Edit::MoveCue(i, j, cue.at_ms + 50)),
                        false,
                        movable && next > cue.at_ms + 50,
                        cx,
                    ))
                    .child(div().flex_1())
                    .child(self.auto_key(
                        "audition",
                        self.tr(m::AUTO_AUDITION),
                        Action::Preview(cue.at_ms),
                        false,
                        true,
                        cx,
                    )),
            )
            .child(fx)
            .child(transition);
        for (lane, layer) in STAGE_LAYERS.into_iter().enumerate().rev() {
            let current = cue.columns[lane];
            let selection = current
                .and_then(|c| {
                    self.workspace.clip_matrix.slot(layer, c).map(|pad| {
                        format!(
                            "D{} · {:02}   {}",
                            c / DECK_COLUMNS + 1,
                            c % DECK_COLUMNS + 1,
                            pad.label
                        )
                    })
                })
                .unwrap_or_else(|| self.tr(m::AUTO_MANUAL).into());
            let usable = |c: &u16| crate::autoshow::is_visual(&self.workspace, layer, *c);
            let mut choices = (0..self.workspace.stage_columns()).filter(usable);
            let prev = choices
                .clone()
                .rev()
                .find(|&c| current.is_none_or(|at| c < at));
            let next = choices.find(|&c| current.is_none_or(|at| c > at));
            let locked = s.layer_locks[lane];
            let enabled = !locked && !s.locked;
            let tag = format!("lane-{lane}");
            body = body.child(
                row()
                    .child(self.heading(format!("L{}", lane + 1)).w(px(30.)))
                    .child(self.auto_key(
                        format!("{tag}-prev"),
                        "‹",
                        Action::Edit(Edit::Assign(i, j, lane, prev.unwrap_or_default())),
                        false,
                        enabled && prev.is_some(),
                        cx,
                    ))
                    .child(div().flex_1().min_w(px(108.)).truncate().child(selection))
                    .child(self.auto_key(
                        format!("{tag}-next"),
                        "›",
                        Action::Edit(Edit::Assign(i, j, lane, next.unwrap_or_default())),
                        false,
                        enabled && next.is_some(),
                        cx,
                    ))
                    .child(self.body_text(self.tr(m::AUTO_OPACITY)))
                    .child(self.auto_level(
                        &tag,
                        cue.opacity[lane],
                        enabled && current.is_some(),
                        |v| Edit::Opacity(i, j, lane, v),
                        cx,
                    ))
                    .child(self.auto_key(
                        format!("{tag}-lock"),
                        self.tr(if locked {
                            m::AUTO_UNLOCK_LAYER
                        } else {
                            m::AUTO_LOCK_LAYER
                        }),
                        Action::Edit(Edit::LockLayer(i, lane, !locked)),
                        locked,
                        !s.locked,
                        cx,
                    ))
                    .child(self.auto_key(
                        format!("{tag}-regen"),
                        self.tr(m::AUTO_REGEN_LAYER),
                        Action::Edit(Edit::RegenerateLayer(i, lane)),
                        false,
                        enabled,
                        cx,
                    )),
            );
        }
        body.child(self.body_text(self.tr(m::AUTO_LAYER_HINT)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn section_navigation_keeps_both_edges_reachable() {
        for n in [1, 4, 6, 7, 512] {
            for i in 0..n {
                let view = nearby(n, i, 6);
                assert!(view.contains(&i));
                assert!(view.end <= n && view.len() <= 6);
            }
        }
    }
}
