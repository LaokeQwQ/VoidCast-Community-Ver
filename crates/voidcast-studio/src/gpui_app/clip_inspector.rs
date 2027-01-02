//! Clip controls edit the selected slot. These do not start it on Program.
use super::*;

mod gestures;
pub(super) use gestures::Gestures;
mod markers;
mod quick_preview;
mod video_gain;

fn ruler_readout(mode: u8, seconds: f32, bpm: f32, fps: f32) -> String {
    let units = crate::widgets::timeline_units(mode, seconds, bpm, fps);
    match mode {
        0 => format!("{units:.2}"),
        2 => format!("{:.0}", units.floor()),
        _ => clip_time(seconds),
    }
}

// Reserve solid accent fills for the current choice. A saved marker gets
// accent text only, so it stays distinct even on the smallest transport.
fn clip_key(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    p: StudioPalette,
) -> gpui::Stateful<Div> {
    let (fill, ink) = if active {
        (p.arena_teal(), p.arena_active_clip_text())
    } else {
        (p.arena_control(), p.arena_text())
    };
    flat_btn(id, label, fill, ink, fill)
        .rounded(px(4.))
        .px(px(3.))
        .py(px(0.))
        .text_size(crate::theme::compact_px(10.5))
        .line_height(px(13.))
        .hover(move |style| {
            if active {
                style
            } else {
                style
                    .bg(to_gpui_rgb(p.arena_control_hover()))
                    .border_color(to_gpui_rgb(p.arena_teal_bright()))
            }
        })
}

fn transport_key(
    id: &'static str,
    icon: &'static str,
    fill: Color,
    ink: Color,
    p: StudioPalette,
) -> gpui::Stateful<Div> {
    arena_square_btn(id, 18., fill, fill)
        .rounded(px(4.))
        .child(icon_svg(icon, px(11.), ink))
        .hover(move |style| style.border_color(to_gpui_rgb(p.arena_teal_bright())))
}

impl VoidCastStudioView {
    pub(super) fn render_col3_clip_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;

        if let Some((layer, col)) = self.workspace.edit_pad() {
            return self.render_pad_cursor(layer, col, cx);
        }
        let sel_slot = arena
            .selected_clip
            .and_then(|(l, c)| self.workspace.clip_matrix.slot(l, c));

        if arena.selected_clip.is_none() && self.pad_properties.is_none() {
            return self.idle_clip_inspector(cx);
        }

        // Manual pads have their own live state, not a file playhead or loop.
        if sel_slot.is_some_and(|slot| slot.lyrics.is_some()) {
            return self.render_lyric_inspector(cx);
        }
        let empty_role = sel_slot
            .filter(|slot| !slot.has_media && slot.offline_path.is_none())
            .and_then(|slot| self.workspace.track_role(slot.layer));
        if empty_role == Some(TrackRole::Lyrics) {
            return self.render_empty_lyric_inspector(cx);
        }
        if empty_role == Some(TrackRole::Audio)
            || sel_slot.is_some_and(|slot| slot.audio_input.is_some())
        {
            #[cfg(any(windows, target_os = "macos"))]
            return self.render_audio_inspector(cx);
            #[cfg(not(any(windows, target_os = "macos")))]
            return self
                .body_text(self.tr(crate::msg::clips::BIND_AUDIO_DEVICE_WINDOWS_MACOS))
                .p(px(12.));
        }

        let clip_name: SharedString = match sel_slot {
            Some(sl) if sl.media_path.is_some() || sl.offline_path.is_some() => {
                sl.label.clone().into()
            }
            Some(sl) if sl.effect_clip.is_some() => {
                fx_clip_title(sl.effect_clip.unwrap(), s).into()
            }
            Some(sl) if sl.shader_kind.is_some() => shader_title(sl.shader_kind.unwrap(), s).into(),
            Some(_) => self.tr(crate::msg::clips::EMPTY_PAD).into(),
            None => self.tr(crate::msg::clips::NO_SELECTION).into(),
        };
        let properties = self.pad_properties.is_some();
        let hdr_right = (!properties).then(|| {
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(4.))
                .when(!self.prefs.dock_plan(self.window_size.0).tabs, |r| {
                    r.children(self.expand_control(dock_tabs::Page::Clip, cx))
                })
                .when(sel_slot.is_some_and(|s| s.has_media), |r| {
                    r.child(self.duplicate_button(cx))
                })
                .child(
                    clip_key("clip-open-local-file", s.open_local_file, false, p)
                        .h(px(18.))
                        .px(px(5.))
                        .text_size(crate::theme::compact_px(10.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.prompt_open_local_file(cx);
                        })),
                )
                .into_any_element()
        });
        // The editable file caption already occupies the properties bar.
        let show_header = !properties || sel_slot.is_some_and(|slot| slot.media_path.is_none());
        let shell = v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_r_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .when(show_header, |shell| {
                shell.child(arena_panel_header(
                    format!("{} · {clip_name}", self.tr(crate::msg::shared::CLIP)),
                    hdr_right,
                    p,
                ))
            });
        let unavailable = match sel_slot {
            Some(sl) if sl.offline_path.is_some() => Some((
                "icons/link.svg",
                p.arena_amber_text(),
                self.tr(crate::msg::shared::MEDIA_OFFLINE),
                self.tr(crate::msg::clips::OPEN_SHOWS_RELINK_FILE_BEFORE_EDITING),
            )),
            Some(sl)
                if sl.effect_clip.is_some()
                    && !self.workspace.slot_role_compatible(sl.layer, sl.column) =>
            {
                Some((
                    "icons/layers.svg",
                    p.arena_amber_text(),
                    self.tr(crate::msg::clips::FX_PAD_PARKED),
                    self.tr(crate::msg::clips::SWITCH_LAYER_BACK_FX_USE_PAD),
                ))
            }
            Some(sl) if sl.effect_clip.is_some() => Some((
                "icons/sliders.svg",
                p.arena_teal_bright(),
                self.tr(crate::msg::clips::FX_PAD),
                if properties {
                    self.tr(crate::msg::clips::LAYER_MIX_ALSO_CHANGES_EFFECT_CURRENTLY)
                } else {
                    self.tr(crate::msg::clips::USE_LAYER_FADER_CHANGE_INTENSITY)
                },
            )),
            Some(sl) if sl.has_media && (sl.media_path.is_some() || sl.shader_kind.is_some()) => {
                None
            }
            Some(_) => Some((
                "icons/plus.svg",
                p.arena_teal_bright(),
                self.pad_add_label(empty_role),
                self.tr(crate::msg::clips::CLICK_SELECT_DOUBLE_CLICK_ADD),
            )),
            None => Some((
                "icons/eye.svg",
                p.arena_amber_text(),
                s.no_clip_selected,
                self.tr(crate::msg::clips::CLICK_EMPTY_PAD_SELECT_DOUBLE_CLICK),
            )),
        };
        if let Some((icon, ink, title, hint)) = unavailable {
            let strength = sel_slot
                .filter(|sl| sl.effect_clip.is_some())
                .and_then(|sl| self.pad_layer_strength(sl.layer, sl.column, cx));
            return shell.child(
                v_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .id("clip-unavailable")
                    .overflow_y_scrollbar()
                    .p(px(11.))
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(7.))
                            .child(icon_svg(icon, px(15.), ink))
                            .child(self.heading(title).text_size(px(12.)).line_height(px(16.))),
                    )
                    .children(strength)
                    .child(
                        self.body_text(hint)
                            .w_full()
                            .text_size(crate::theme::compact_px(11.))
                            .line_height(px(16.)),
                    ),
            );
        }
        let controls = gestures::Controls::new(self, cx);
        let file = sel_slot.filter(|sl| sl.media_path.is_some());
        let meta = file.and_then(|sl| self.gpu.media_info(sl));
        let file_fps = meta
            .filter(|info| info.is_animated)
            .map(|info| info.fps)
            .filter(|f| f.is_finite() && *f > 0.);
        let fps = file_fps.unwrap_or(arena.pro_link.smpte_fps.max(1.));
        let mut badge = match (meta, file) {
            (Some(info), _) => {
                let rate = file_fps.map_or_else(String::new, |rate| format!(" · {rate:.2} fps"));
                format!("{} · {}×{}{}", info.codec, info.width, info.height, rate)
            }
            (_, Some(sl)) => {
                let codec = sl.media_codec.as_deref().unwrap_or("MEDIA");
                sl.media_dims
                    .map_or_else(|| codec.to_owned(), |(w, h)| format!("{codec} · {w}×{h}"))
            }
            _ => self
                .tr(crate::msg::clips::GENERATOR_LOCAL_CLOCK)
                .to_owned(),
        };
        if meta.is_none_or(|info| !info.is_animated)
            && file.is_some_and(|sl| {
                self.gpu
                    .still_is_warm(&self.workspace, (sl.layer, sl.column))
            })
        {
            badge.insert_str(0, self.tr(crate::msg::clips::WARM));
        }
        if properties {
            if let Some(filename) = file
                .and_then(|sl| sl.media_path.as_deref())
                .and_then(|path| std::path::Path::new(path).file_name())
                .and_then(|name| name.to_str())
            {
                badge.push_str(" · ");
                badge.push_str(filename);
            }
        }
        // An active slot can still be bypassed, frozen or covered by another
        // layer. Report the edited pad, never imply a Program tally here.
        let mut info = h_flex()
            .w_full()
            .items_center()
            .gap(px(7.))
            .px(px(7.))
            .py(px(3.));
        if let Some(sl) = sel_slot {
            let key = (sl.layer, sl.column);
            let (state, ink) = if !self.workspace.slot_role_compatible(sl.layer, sl.column) {
                (self.tr(crate::msg::shared::PARKED), p.arena_amber_text())
            } else if file.is_some() && self.gpu.media_retry_error(key).is_some() {
                (self.tr(crate::msg::clips::RETRY_NEEDED), p.arena_red_text())
            } else if sl.active {
                (self.tr(crate::msg::clips::USE), p.arena_teal_bright())
            } else {
                (self.tr(crate::msg::clips::SELECTED), p.arena_muted())
            };
            info = info.child(
                div()
                    .flex_shrink_0()
                    .text_size(crate::theme::compact_px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(ink))
                    .child(state),
            );
        }
        let mut content = v_flex().w_full().child(
            info.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::compact_px(10.))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(badge),
            ),
        );
        if let Some(slot) = file.filter(|slot| {
            meta.is_some_and(|m| m.is_animated) || slot.transport.video_gain_pct.is_some()
        }) {
            content = content.child(self.picture_gain_row(slot, controls.serial, cx));
        }
        if let Some(orb) = sel_slot.filter(|s| {
            s.shader_kind == Some(crate::workspace::BEAT_DOT_SHADER) && s.effect_clip.is_none()
        }) {
            content = content.child(self.render_legacy_orb_options(
                orb.layer,
                orb.column,
                orb.transport.dot_bounce,
                cx,
            ));
        }
        if meta.is_none_or(|info| info.is_animated) {
            content = content.child(
                arena_section_header(
                    "clip-sec-transport",
                    s.clip_section_transport,
                    arena.sec_clip_transport,
                    Some(
                        format!(
                            "{} – {}",
                            clip_time(arena.clip_in_norm * arena.clip_duration_sec),
                            clip_time(arena.clip_out_norm * arena.clip_duration_sec)
                        )
                        .into(),
                    ),
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.arena.sec_clip_transport =
                        !this.workspace.arena.sec_clip_transport;
                    cx.notify();
                })),
            );

            if arena.sec_clip_transport {
                let mode_labels = [
                    self.tr(crate::msg::clips::BEATS).to_owned(),
                    self.tr(crate::msg::clips::TIME).to_owned(),
                    if file_fps.is_some() {
                        self.tr(crate::msg::clips::EST_FRAMES).to_owned()
                    } else {
                        format!("{} {:.0}", self.tr(crate::msg::clips::F), fps)
                    },
                ];
                let mut mode_row = h_flex().w_full().gap(px(2.0));
                for (m_idx, lbl) in mode_labels.into_iter().enumerate() {
                    let active = arena.clip_timeline_mode as usize == m_idx;
                    mode_row = mode_row.child(
                        clip_key(format!("clip-tl-mode-{m_idx}"), lbl, active, p)
                            .flex_1()
                            .min_w_0()
                            .h(px(17.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.workspace.arena.clip_timeline_mode = m_idx as u8;
                                cx.notify();
                            })),
                    );
                }

                let scrubber = interactive_clip_timeline(
                    arena,
                    controls.serial,
                    fps,
                    p,
                    controls.change(StudioWorkspace::seek_selected_clip),
                );

                let read = |head: f32| {
                    ruler_readout(
                        arena.clip_timeline_mode,
                        head * arena.clip_duration_sec,
                        arena.bpm,
                        fps,
                    )
                };
                let cur_time = read(arena.clip_playhead);
                let total_time = read(1.);
                let forward_only = file.is_some();

                let transport_row = h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                transport_key(
                                    "tr-back",
                                    "icons/skip-back.svg",
                                    p.arena_control(),
                                    p.arena_text(),
                                    p,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        let a = &this.workspace.arena;
                                        let (lo, hi) = a.clip_range();
                                        let start = if a.clip_reverse { hi } else { lo };
                                        this.workspace.seek_selected_clip(start);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                transport_key(
                                    "tr-rev",
                                    "icons/chevron-left.svg",
                                    if arena.clip_reverse {
                                        p.arena_teal()
                                    } else {
                                        p.arena_control()
                                    },
                                    if forward_only {
                                        p.arena_dim()
                                    } else if arena.clip_reverse {
                                        p.arena_active_clip_text()
                                    } else {
                                        p.arena_text()
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        if !this
                                            .workspace
                                            .set_clip_reverse(!this.workspace.arena.clip_reverse)
                                        {
                                            this.flash(this.tr(crate::msg::clips::FILE_PLAYBACK_FORWARD_ONLY));
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                transport_key(
                                    "tr-play",
                                    "icons/play.svg",
                                    if arena.clip_playing {
                                        p.arena_teal()
                                    } else {
                                        p.arena_control()
                                    },
                                    if arena.clip_playing {
                                        p.arena_active_clip_text()
                                    } else {
                                        p.arena_text()
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.workspace.play_selected(true);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                transport_key(
                                    "tr-pause",
                                    "icons/pause.svg",
                                    if !arena.clip_playing {
                                        p.arena_amber()
                                    } else {
                                        p.arena_control()
                                    },
                                    if !arena.clip_playing {
                                        p.arena_active_clip_text()
                                    } else {
                                        p.arena_text()
                                    },
                                    p,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.workspace.play_selected(false);
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::compact_px(10.5))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(SharedString::from(format!("{cur_time} / {total_time}"))),
                    );

                let play_modes = [
                    (ClipPlayMode::Loop, s.play_mode_loop),
                    (ClipPlayMode::Bounce, s.play_mode_bounce),
                    (ClipPlayMode::OneShot, s.play_mode_oneshot),
                    (ClipPlayMode::Pause, s.play_mode_pause),
                ];
                let mut pm_row = h_flex().w_full().gap(px(2.0));
                for (pm, lbl) in play_modes {
                    if forward_only && pm == ClipPlayMode::Bounce {
                        continue;
                    }
                    let active = arena.clip_play_mode == pm;
                    pm_row = pm_row.child(
                        clip_key(format!("pm-{lbl}"), lbl, active, p)
                            .flex_1()
                            .min_w_0()
                            .h(px(17.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.workspace.set_clip_play_mode(pm) {
                                    this.flash(this.tr(crate::msg::clips::BOUNCE_UNAVAILABLE_FILES));
                                }
                                cx.notify();
                            })),
                    );
                }

                let spd_slider = recessed_slider(
                    RecessedSliderSpec {
                        elem_id: "clip-speed",
                        drag_id: ParamDragId::ClipSpeed(controls.serial),
                        label: s.clip_speed_label.into(),
                        value_text: format!("{:.2}×", arena.clip_speed).into(),
                        norm: ((arena.clip_speed - 0.1) / 3.9).clamp(0.0, 1.0),
                        fill_color: p.arena_teal(),
                        danger_mode: false,
                        bipolar: false,
                        mod_source: ModSource::None,
                        mod_level: 0.0,
                        track_height_px: 17.0,
                        label_width_px: 64.0,
                        value_width_px: 44.0,
                        show_mod_badge: false,
                        midi_badge: None,
                        midi_armed: false,
                    },
                    p,
                    s,
                    controls.change(|ws, val| ws.arena.clip_speed = 0.1 + val * 3.9),
                    controls.reset(|ws| ws.arena.clip_speed = 1.0),
                    None,
                );

                // Six numbered markers and quick slices within the trim.
                let mut cue_row = h_flex().w_full().gap(px(2.0)).items_center();
                cue_row = cue_row.child(
                    div()
                        .w(px(52.0))
                        .text_size(crate::theme::compact_px(10.5))
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(s.cue_label),
                );
                for idx in 0..6usize {
                    let has_cue = arena.clip_cues[idx].is_some();
                    let is_cur = has_cue && arena.active_cue == idx as u8;
                    let owner = cx.weak_entity();
                    let marker = markers::Marker::selected(&self.workspace, idx, properties);
                    cue_row = cue_row.child(
                        clip_key(format!("clip-cue-{idx}"), format!("{}", idx + 1), is_cur, p)
                            .flex_1()
                            .min_w_0()
                            .h(px(22.))
                            .when(!has_cue, |b| {
                                b.bg(to_gpui_rgb(p.arena_well()))
                                    .border_color(to_gpui_rgb(p.arena_well()))
                                    .text_color(to_gpui_rgb(p.arena_dim()))
                            })
                            .when(has_cue && !is_cur, |b| {
                                b.text_color(to_gpui_rgb(p.arena_teal_bright()))
                                    .font_weight(FontWeight::BOLD)
                            })
                            .font_family(crate::theme::mono_family())
                            .studio_inspector_menu(cx, move |menu, _, cx| {
                                let Some(desk) = owner.upgrade() else {
                                    return menu;
                                };
                                markers::menu(menu, &desk, marker, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.workspace.use_clip_cue(idx) {
                                    this.flash(this.tr(crate::msg::clips::MARKER_OUTSIDE_PLAYBACK_RANGE));
                                }
                                cx.notify();
                            })),
                    );
                }

                let loopr_opts = [(1u8, "1/16"), (2, "1/8"), (3, "1/4"), (4, "1/2")];
                let mut loopr_row = h_flex().w_full().gap(px(2.0)).items_center();
                loopr_row = loopr_row.child(
                    div()
                        .w(px(52.0))
                        .text_size(crate::theme::compact_px(10.5))
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(self.tr(crate::msg::clips::SLICE)),
                );
                for (val, lbl) in loopr_opts {
                    let active = arena.beat_loopr == Some(val);
                    loopr_row = loopr_row.child(
                        clip_key(format!("loopr-{val}"), lbl, active, p)
                            .flex_1()
                            .min_w_0()
                            .h(px(16.))
                            .font_family(crate::theme::mono_family())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.workspace.toggle_clip_slice(val) {
                                    this.flash(this.tr(crate::msg::clips::FINISH_TRANSITION_BEFORE_SLICING));
                                }
                                cx.notify();
                            })),
                    );
                }

                let mut trim_row = h_flex().w_full().gap(px(2.));
                for (id, lbl) in [
                    self.tr(crate::msg::clips::SET),
                    self.tr(crate::msg::clips::SET_OUT),
                    self.tr(crate::msg::clips::RESET),
                ]
                .into_iter()
                .enumerate()
                {
                    trim_row = trim_row.child(
                        clip_key(format!("trim-{id}"), lbl, false, p)
                            .flex_1()
                            .min_w_0()
                            .h(px(18.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let a = &this.workspace.arena;
                                let (lo, hi) = match id {
                                    0 => (a.clip_playhead, a.clip_out_norm),
                                    1 => (a.clip_in_norm, a.clip_playhead),
                                    _ => (0., 1.),
                                };
                                if !this.workspace.set_clip_trim(lo, hi) {
                                    this.flash(this.tr(crate::msg::clips::NOT_DURING_TRANSITION_KEEP_AT_LEAST));
                                }
                                cx.notify();
                            })),
                    );
                }

                content = content.child(
                    v_flex()
                        .w_full()
                        .px(px(6.0))
                        .py(px(4.0))
                        .gap(px(3.0))
                        .child(mode_row)
                        .child(scrubber)
                        .child(transport_row)
                        .child(pm_row)
                        .child(spd_slider)
                        .child(cue_row)
                        .child(loopr_row)
                        .child(trim_row)
                        .child(
                            div()
                                .text_size(crate::theme::compact_px(10.))
                                .line_height(px(14.))
                                .text_color(to_gpui_rgb(p.arena_dim()))
                                .child(self.tr(crate::msg::clips::CLICK_MARK_JUMP_RIGHT_CLICK_UPDATE)),
                        ),
                );
            }
        }
        // Clip Video Section
        content = content.child(
            arena_section_header(
                "clip-sec-video",
                s.clip_section_video,
                arena.sec_clip_video,
                None,
                p,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.workspace.arena.sec_clip_video = !this.workspace.arena.sec_clip_video;
                cx.notify();
            })),
        );

        if arena.sec_clip_video {
            let mut fit_row = h_flex().w_full().gap(px(2.0)).items_center();
            fit_row = fit_row.child(
                div()
                    .w(px(64.0))
                    .text_size(crate::theme::compact_px(10.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.clip_fit_label),
            );
            for (f_idx, lbl) in s.clip_fit_modes.into_iter().enumerate() {
                let active = arena.clip_fit_mode as usize == f_idx;
                fit_row = fit_row.child(
                    clip_key(format!("clip-fit-{f_idx}"), lbl, active, p)
                        .flex_1()
                        .min_w_0()
                        .h(px(16.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.workspace.arena.clip_fit_mode = f_idx as u8;
                            cx.notify();
                        })),
                );
            }

            content = content.child(
                v_flex()
                    .w_full()
                    .px(px(6.0))
                    .py(px(4.0))
                    .gap(px(2.0))
                    .when(file.is_some(), |this| this.child(fit_row))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-op",
                            drag_id: ParamDragId::ClipOpacity(controls.serial),
                            label: s.opacity_label.into(),
                            value_text: format!("{}%", (arena.clip_opacity * 100.0).round() as u32)
                                .into(),
                            norm: arena.clip_opacity,
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        controls.change(|ws, val| ws.set_manual_clip_opacity(val)),
                        controls.reset(|ws| ws.set_manual_clip_opacity(1.0)),
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-sc",
                            drag_id: ParamDragId::ClipScale(controls.serial),
                            label: s.scale_label.into(),
                            value_text: format!("{:.0}%", arena.clip_scale * 100.0).into(),
                            norm: ((arena.clip_scale - 0.25) / 2.75).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        controls.change(|ws, val| ws.arena.clip_scale = 0.25 + val * 2.75),
                        controls.reset(|ws| ws.arena.clip_scale = 1.0),
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-px",
                            drag_id: ParamDragId::ClipPosX(controls.serial),
                            label: s.position_x_label.into(),
                            value_text: format!("{:+.1}%", arena.clip_pos_x * 100.0).into(),
                            norm: (arena.clip_pos_x + 0.5).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        controls.change(|ws, val| ws.arena.clip_pos_x = val - 0.5),
                        controls.reset(|ws| ws.arena.clip_pos_x = 0.0),
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-py",
                            drag_id: ParamDragId::ClipPosY(controls.serial),
                            label: s.position_y_label.into(),
                            value_text: format!("{:+.1}%", arena.clip_pos_y * 100.0).into(),
                            norm: (arena.clip_pos_y + 0.5).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        controls.change(|ws, val| ws.arena.clip_pos_y = val - 0.5),
                        controls.reset(|ws| ws.arena.clip_pos_y = 0.0),
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "clip-vid-rot",
                            drag_id: ParamDragId::ClipRotZ(controls.serial),
                            label: s.rotation_z_label.into(),
                            value_text: format!("{:.1}°", arena.clip_rot_deg).into(),
                            norm: ((arena.clip_rot_deg + 180.0) / 360.0).clamp(0.0, 1.0),
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 64.0,
                            value_width_px: 44.0,
                            show_mod_badge: false,
                            midi_badge: None,
                            midi_armed: false,
                        },
                        p,
                        s,
                        controls.change(|ws, val| ws.arena.clip_rot_deg = val * 360.0 - 180.0),
                        controls.reset(|ws| ws.arena.clip_rot_deg = 0.0),
                        None,
                    )),
            );
        }

        shell.child(
            div()
                .id(("col3-clip-scroll", arena.selected_clip.map_or(0, |(l,c)| {
                    1 + usize::from(l) * 256 + usize::from(c)
                })))
                .flex_1()
                .w_full()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(content.id(("clip-controls", controls.serial))),
        )
    }
}
