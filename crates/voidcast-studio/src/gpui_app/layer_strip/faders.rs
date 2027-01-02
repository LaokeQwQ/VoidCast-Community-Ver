//! Picture opacity and local clip monitoring are independent. Changing a
//! monitor level never opens an audio endpoint, arms a pad or changes Program.
use super::*;

pub(super) const ROUTES_WIDTH: f32 = 118.;

pub(super) fn monitors_media(role: TrackRole) -> bool {
    matches!(role, TrackRole::Material | TrackRole::Overlay)
}

// 22 header + 24 footer + 2 border. At 83 px per layer the controls
// (20 + 36 + 18) fit together with padding and two breathing spaces.
pub(super) fn side_routing(matrix_height: f32, role: TrackRole) -> bool {
    monitors_media(role) && matrix_height < 48. + 83. * STAGE_LAYERS.len() as f32
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Opacity,
    Mix,
    Monitor,
}

impl Kind {
    fn parameter(self, layer: usize) -> ParamDragId {
        match self {
            Self::Opacity | Self::Mix => ParamDragId::LayerOpacity(layer),
            Self::Monitor => ParamDragId::LayerAudioLevel(layer),
        }
    }

    fn glyph(self, ink: Color, muted: bool) -> Div {
        let frame = h_flex()
            .size(px(16.))
            .flex_shrink_0()
            .items_center()
            .justify_center();
        if self == Self::Mix {
            return frame.child(icon_svg("icons/sparkles.svg", px(15.), ink));
        }
        // The same half-filled disc at every opacity, including zero. A
        // variable fill could make the control disappear when fully faded.
        frame.child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let at =
                        |x: f32, y: f32| gpui::point(bounds.left() + px(x), bounds.top() + px(y));
                    let mut fill = gpui::PathBuilder::fill();
                    let mut outline = gpui::PathBuilder::stroke(px(1.45));
                    if self == Self::Opacity {
                        let circle = |i: usize| {
                            let a = std::f32::consts::TAU * i as f32 / 32.;
                            at(8. + a.sin() * 6., 8. - a.cos() * 6.)
                        };
                        fill.move_to(circle(0));
                        outline.move_to(circle(0));
                        for i in 1..=32 {
                            outline.line_to(circle(i));
                            if i <= 16 {
                                fill.line_to(circle(i));
                            }
                        }
                        outline.close();
                    } else {
                        fill.move_to(at(1., 6.));
                        for (x, y) in [(4., 6.), (8., 2.5), (8., 13.5), (4., 10.), (1., 10.)] {
                            fill.line_to(at(x, y));
                        }
                        if muted {
                            outline.move_to(at(10., 6.));
                            outline.line_to(at(14., 10.));
                            outline.move_to(at(14., 6.));
                            outline.line_to(at(10., 10.));
                        } else {
                            for radius in [4., 7.] {
                                let arc = |i: usize| {
                                    let a = i as f32 * 0.18 - 0.72;
                                    at(7. + a.cos() * radius, 8. + a.sin() * radius)
                                };
                                outline.move_to(arc(0));
                                for i in 1..=8 {
                                    outline.line_to(arc(i));
                                }
                            }
                        }
                    }
                    fill.close();
                    if let Ok(path) = fill.build() {
                        window.paint_path(path, crate::theme::to_gpui_hsla(ink));
                    }
                    if let Ok(path) = outline.build() {
                        window.paint_path(path, crate::theme::to_gpui_hsla(ink));
                    }
                },
            )
            .size_full(),
        )
    }
}

#[derive(Clone, Copy)]
struct Target {
    layer: usize,
    role: TrackRole,
    project: u64,
    deck: usize,
}

impl Target {
    fn current(self, ws: &StudioWorkspace) -> bool {
        ws.mode == StudioMode::Authoring
            && ws.arena.project_generation == self.project
            && ws.arena.active_deck == self.deck
            && u16::try_from(self.layer)
                .ok()
                .and_then(|layer| ws.track_role(layer))
                == Some(self.role)
    }

    fn set_monitor(self, ws: &mut StudioWorkspace, value: f32) -> bool {
        if !self.current(ws) || !monitors_media(self.role) || !value.is_finite() {
            return false;
        }
        let Some(strip) = ws.arena.layer_strips.get_mut(self.layer) else {
            return false;
        };
        let next = value.clamp(0., 1.);
        if strip.audio_level == next {
            return false;
        }
        strip.audio_level = next;
        true
    }
}

impl VoidCastStudioView {
    pub(super) fn layer_level_rows(
        &self,
        layer: usize,
        role: TrackRole,
        color: Color,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let target = Target {
            layer,
            role,
            project: self.workspace.arena.project_generation,
            deck: self.workspace.arena.active_deck,
        };
        let kind = if role == TrackRole::Effect {
            Kind::Mix
        } else {
            Kind::Opacity
        };
        let paired = monitors_media(role);
        let mut rows = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .h(px(if paired { 36. } else { 18. }))
            .justify_center()
            .child(self.level_row(target, kind, color, compact, cx));
        if paired {
            rows = rows.child(self.level_row(
                target,
                Kind::Monitor,
                self.theme.palette.arena_teal_bright(),
                compact,
                cx,
            ));
        }
        rows
    }

    fn level_row(
        &self,
        target: Target,
        kind: Kind,
        color: Color,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let layer = target.layer;
        let monitor = kind == Kind::Monitor;
        let mapping = self.midi_routing() == MidiRouting::LearnOnly;
        let (badge, armed) = if monitor {
            (None, false)
        } else {
            self.midi_badge_for(MidiTarget::LayerOpacity(layer))
        };
        let (norm, held) = if monitor {
            (self.workspace.arena.layer_strips[layer].audio_level, false)
        } else {
            self.workspace
                .layer_fader_readout(layer as u16, self.gpu.live_input_layer())
        };
        let norm = if norm.is_finite() {
            norm.clamp(0., 1.)
        } else {
            0.
        };
        let value = format!("{}%", (norm * 100.).round() as u32);
        let name = match kind {
            Kind::Opacity => self.tr(crate::msg::mixer::LAYER_OPACITY),
            Kind::Mix => self.tr(crate::msg::mixer::EFFECT_MIX),
            Kind::Monitor => self.tr(crate::msg::mixer::CLIP_MONITOR_VOLUME),
        };
        let help = if mapping {
            if monitor {
                self.tr(crate::msg::mixer::EXIT_MIDI_MAPPING_ADJUST)
            } else {
                self.tr(crate::msg::mixer::CLICK_THEN_MOVE_MIDI_CONTROL)
            }
        } else {
            self.tr(crate::msg::mixer::DRAG_SHIFT_FINE_CONTROL_RIGHT_CLICK)
        };
        let mut hint = format!("{name} · {value}\n{help}");
        if held {
            hint.push('\n');
            hint.push_str(self.tr(crate::msg::mixer::AUTO_GAIN_HINT));
        }
        if monitor {
            let status = self.media_monitor_status(layer);
            if !status.is_empty() {
                hint.push('\n');
                hint.push_str(status);
            }
        }
        // DragMove is broadcast across all controls. The physical track,
        // source role and layout are part of the origin, not its screen row.
        let id = format!(
            "lyr-{kind:?}-{layer}-{}-{}-{:?}-{compact}-{mapping}",
            target.project, target.deck, target.role
        );
        let view = cx.entity().clone();
        let change = move |val: f32, window: &mut Window, cx: &mut App| {
            if !val.is_finite() || !window.is_window_active() {
                return;
            }
            view.update(cx, |desk, cx| {
                if !target.current(&desk.workspace) || !desk.desk_active {
                    return;
                }
                if mapping {
                    if !monitor
                        && desk.midi_routing() == MidiRouting::LearnOnly
                        && desk.maybe_arm_midi(MidiTarget::LayerOpacity(layer))
                    {
                        cx.notify();
                    }
                    return;
                }
                if desk.midi_routing() != MidiRouting::Perform {
                    return;
                }
                if monitor {
                    if target.set_monitor(&mut desk.workspace, val) {
                        cx.notify();
                    }
                } else if desk
                    .workspace
                    .clip_matrix
                    .set_layer_opacity(layer as u16, val)
                    .is_ok()
                {
                    desk.guide_fader(layer as u16, val);
                    cx.notify();
                }
            });
        };
        let reset = change.clone();
        let mut fader = compact_inline_fader(
            CompactFaderSpec {
                elem_id: &id,
                drag_id: kind.parameter(layer),
                norm,
                value_text: Some(value.into()),
                height_px: 17.,
                fill_color: fader_ink(if held { p.arena_amber() } else { color }, self.theme.mode),
                danger_mode: false,
                midi_badge: badge,
                midi_armed: armed,
            },
            p,
            change,
            move |w, cx| reset(1., w, cx),
        )
        .rounded(px(4.));
        if !monitor {
            fader = fader.children(self.guide_pin(Spot::Fader(layer as u16)));
        }
        h_flex()
            .id(SharedString::from(id))
            .w_full()
            .h(px(17.))
            .min_w_0()
            .items_center()
            .gap(px(3.))
            .child(kind.glyph(
                if held {
                    p.arena_amber_text()
                } else if monitor && norm == 0. {
                    p.arena_muted()
                } else {
                    p.arena_text()
                },
                norm == 0.,
            ))
            .child(fader.when(monitor && mapping, |b| b.cursor_default().opacity(0.52)))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(hint.clone()).build(window, cx)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(ws: &StudioWorkspace, layer: usize) -> Target {
        Target {
            role: ws.track_role(layer as u16).unwrap(),
            layer,
            deck: ws.arena.active_deck,
            project: ws.arena.project_generation,
        }
    }

    #[test]
    fn level_rows_keep_volume_separate_from_picture_and_clip_launch() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let picture = ws.clip_matrix.layer_opacity.clone();
        let buses = ws.clip_matrix.active_slot_per_layer.clone();
        let previous = ws.arena.layer_strips[1].audio_level;
        let row = target(&ws, 0);
        assert!(row.set_monitor(&mut ws, 0.37));
        assert_eq!(ws.arena.layer_strips[0].audio_level, 0.37);
        assert!(!row.set_monitor(&mut ws, f32::NAN));
        assert!(row.set_monitor(&mut ws, -0.5));
        assert_eq!(ws.arena.layer_strips[0].audio_level, 0.);
        assert!(row.set_monitor(&mut ws, 1.));
        assert_eq!(ws.arena.layer_strips[0].audio_level, 1.);
        assert_eq!(ws.arena.layer_strips[1].audio_level, previous);
        assert_eq!(ws.clip_matrix.layer_opacity, picture);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, buses);
        assert_eq!(Kind::Mix.parameter(0), ParamDragId::LayerOpacity(0));
        assert_ne!(Kind::Opacity.parameter(0), Kind::Monitor.parameter(0));
    }

    #[test]
    fn level_drag_does_not_follow_role_deck_project_or_live_changes() {
        let mut ws = StudioWorkspace::new();
        let row = target(&ws, 0);
        let start = ws.arena.layer_strips[0].audio_level;
        ws.select_deck(1);
        assert!(!row.set_monitor(&mut ws, 0.18));
        ws.select_deck(0);
        ws.arena.project_generation += 1;
        assert!(!row.set_monitor(&mut ws, 0.18));
        let row = target(&ws, 0);
        ws.set_track_role(0, TrackRole::Lyrics).unwrap();
        assert!(!row.set_monitor(&mut ws, 0.18));
        assert!(!target(&ws, 0).set_monitor(&mut ws, 0.18));
        ws.set_track_role(0, TrackRole::Material).unwrap();
        let row = target(&ws, 0);
        ws.mode = StudioMode::OnAir;
        assert!(!row.set_monitor(&mut ws, 0.18));
        assert_eq!(ws.arena.layer_strips[0].audio_level, start);
    }

    #[test]
    fn level_rows_fit_the_shortest_matrix_and_keep_readouts_usable() {
        for role in [TrackRole::Material, TrackRole::Overlay] {
            for height in [304., 322., 379., 380., 406., 494.] {
                let room = (height - 48.) / STAGE_LAYERS.len() as f32;
                let compact = side_routing(height, role);
                let used = 20. + 5. + if compact { 37. } else { 36. + 18. };
                assert!(used <= room);
                let reserved = if compact { ROUTES_WIDTH + 5. } else { 78. + 4. };
                let track = LAYER_STRIP_WIDTH_PX - 11. - reserved - 16. - 3.;
                assert!(track >= 64.);
            }
        }
        for role in [TrackRole::Audio, TrackRole::Effect, TrackRole::Lyrics] {
            assert!(!monitors_media(role));
        }
    }
}
