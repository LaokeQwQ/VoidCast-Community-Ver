//! Keep the name and role together. On short screens routing sits beside
//! the two stacked faders rather than reducing the height of the hit areas.
mod faders;
mod menu;
mod rename;
pub(super) use rename::Rename;

use super::*;
use crate::theme::ThemeMode;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Live input replaces a row without occupying a matrix slot. The workspace
// alone cannot tell that an otherwise empty Material row is on screen.
fn hides_live_source(
    live: Option<u16>,
    reserved: Option<u16>,
    layer: usize,
    role: TrackRole,
) -> bool {
    // A local sharing worker owns its row while waiting, even without a texture.
    !crate::smart_assist::AssetKind::Video.fits(role)
        && [live, reserved]
            .into_iter()
            .flatten()
            .any(|model| usize::from(model) == layer)
}

// Groups are independent of roles. Only the two stock group names become
// symbols; never hide a custom group name just because it occupies that slot.
fn group_mark(locale: Locale, name: &str) -> (&str, Option<&'static str>) {
    let english = locale == Locale::EnUs;
    match name {
        "内容轨道" => (
            if english { "Content" } else { name },
            Some("icons/layers.svg"),
        ),
        "视觉轨道" => (
            if english { "Visual" } else { name },
            Some("icons/image.svg"),
        ),
        _ => (name, None),
    }
}

fn group_label(locale: Locale, name: &str) -> &str {
    group_mark(locale, name).0
}

// The fill also paints the fader's 1.5px position marker. Keep its hue but
// darken it in rehearsal mode so even the white track is visible in the well.
fn fader_ink(color: Color, mode: ThemeMode) -> Color {
    match mode {
        ThemeMode::DarkStudio => color,
        ThemeMode::WarmLight => {
            let tint = |v: u8| (u16::from(v) * 2 / 5) as u8;
            Color::rgb(tint(color.r), tint(color.g), tint(color.b))
        }
    }
}

/// Native truncation sometimes collapses the entire CJK run to an ellipsis
/// in a flex child. Keep a useful prefix and never cut inside a grapheme.
pub(super) fn pad_caption(text: &str, width: f32, em: f32) -> String {
    let budget = (width / (em * 0.55)).floor().max(3.) as usize;
    let mut units: usize = 0;
    let mut prefix = 0;
    for (pos, glyph) in text.grapheme_indices(true) {
        units = units.saturating_add(glyph.width());
        if units > budget {
            return format!("{}…", &text[..prefix]);
        }
        if units + 2 <= budget {
            prefix = pos + glyph.len();
        }
    }
    text.to_owned()
}

impl VoidCastStudioView {
    fn strip_solo(&mut self, layer: u16) {
        let Some(role) = self.workspace.track_role(layer) else {
            return;
        };
        if self.midi_routing() != MidiRouting::Perform
            || role == TrackRole::Audio
            || !self.check_picture(last_picture::Action::Solo(layer))
        {
            return;
        }
        let strip = &mut self.workspace.arena.layer_strips[usize::from(layer)];
        strip.solo = !strip.solo;
        if strip.solo && role == TrackRole::Effect {
            self.flash(self.tr(crate::msg::mixer::SOLO_FX_VISUALS_STAY_LIVE));
        }
    }

    /// The same actual selector appears in the matrix and the inspector.
    /// Changing a blend is a single explicit choice, not cycling through the
    /// intermediate modes on a running output.
    pub(super) fn layer_blend_menu(
        &self,
        layer: usize,
        scope: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.theme.palette;
        let blend = self.workspace.arena.layer_strips[layer].blend;
        let strings = self.desk_copy();
        let view = cx.entity().clone();
        Button::new(SharedString::from(format!("blend-{scope}-{layer}")))
            .label(SharedString::from(format!(
                "{} ▾",
                localized_blend_label(blend, strings)
            )))
            .xsmall()
            .compact()
            .custom(
                Self::button_variant(
                    cx,
                    palette.arena_control(),
                    palette.arena_text(),
                    Some(palette.arena_control()),
                )
                .hover(to_gpui_rgb(palette.arena_control_hover()).into()),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for next in BlendMode::ALL {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(localized_blend_label(next, strings))
                            .checked(blend == next)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| {
                                    if this.workspace.mode != StudioMode::Authoring
                                        || this.midi_routing() != MidiRouting::Perform
                                        || !matches!(
                                            this.workspace.track_role(layer as u16),
                                            Some(
                                                TrackRole::Material
                                                    | TrackRole::Overlay
                                                    | TrackRole::Lyrics
                                            )
                                        )
                                    {
                                        return;
                                    }
                                    this.workspace.arena.layer_strips[layer].blend = next;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn layer_bus_menu(&self, layer: usize, current: CrossfaderBus, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut group = h_flex().gap(px(2.)).flex_shrink_0();
        for (label, bus, tint) in [
            ("A", CrossfaderBus::A, p.arena_teal()),
            ("B", CrossfaderBus::B, p.arena_amber()),
        ] {
            let selected = current == bus;
            let bg = if selected { tint } else { p.arena_control() };
            let fg = if selected {
                p.arena_active_clip_text()
            } else {
                p.arena_muted()
            };
            group = group.child(
                arena_square_btn(format!("lyr-bus-{label}-{layer}"), 17., bg, bg)
                    .rounded(px(4.))
                    .when(!self.workspace.arena.show_midi_map, |b| {
                        b.hover(move |s| s.border_color(to_gpui_rgb(p.arena_teal_bright())))
                    })
                    .child(
                        div()
                            .text_size(crate::theme::compact_px(10.))
                            .line_height(px(13.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(fg))
                            .child(label),
                    )
                    .when(self.workspace.arena.show_midi_map, |button| {
                        button.opacity(0.38).cursor_default()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.workspace.mode == StudioMode::Authoring
                            && this.midi_routing() == MidiRouting::Perform
                            && this.workspace.track_role(layer as u16) != Some(TrackRole::Audio)
                        {
                            if this.check_picture(last_picture::Action::Bus(layer as u16, bus)) {
                                this.workspace.set_layer_bus(layer, bus);
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        group
    }

    // This is a transport control, not a delete or a blackout. The track
    // and all its media stay in place, including pads on the other deck.
    pub(super) fn layer_stop(&self, layer: u16, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let enabled = self.midi_routing() == MidiRouting::Perform;
        let active = self.workspace.running_slot(layer).is_some();
        let armed = self.picture_armed(last_picture::Action::Stop(layer));
        div()
            .id(SharedString::from(format!("lyr-x-{layer}")))
            .w(px(STOP_COLUMN_PX))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            // Retain the full-height hit target; red fills it only on confirmation.
            .bg(to_gpui_rgb(if armed {
                p.arena_red()
            } else {
                p.arena_well()
            }))
            .when(armed, |b| {
                b.child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(p.destructive_foreground))
                        .child(self.tr(crate::msg::mixer::STOP)),
                )
            })
            .when(!armed, |b| {
                let ink = if active {
                    p.arena_red_text()
                } else {
                    p.arena_muted()
                };
                b.child(
                    h_flex()
                        .size(px(35.))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(to_gpui_hsla_alpha(ink, if active { 0.12 } else { 0.055 }))
                        .child(icon_svg("icons/x.svg", px(24.), ink)),
                )
            })
            .when(!enabled, |b| b.opacity(0.35).cursor_default())
            .when(enabled, |b| {
                b.cursor_pointer()
                    .when(!armed, |button| {
                        button
                            .hover(move |s| s.bg(to_gpui_rgb(p.arena_header())))
                            .active(move |s| s.bg(to_gpui_rgb(p.arena_control())))
                    })
                    .stage_control(press::Hit::Eject(layer), cx, move |this, _, window, cx| {
                        this.stop_layer(layer);
                        this.focus_handle.focus(window);
                        cx.notify();
                    })
            })
    }

    fn strip_group_mark(&self, layer: usize, name: &str) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let (label, icon) = group_mark(self.locale, name);
        let label = SharedString::from(label.to_owned());
        let editable = self.context_editable() && self.track_rename_index.is_none();
        let title = self.tr(crate::msg::mixer::TRACK_GROUP);
        let help = self.tr(crate::msg::mixer::RIGHT_CLICK_HEADER_CHANGE_GROUP);
        let badge = match icon {
            Some(path) => h_flex()
                .w(px(20.))
                .h(px(18.))
                .items_center()
                .justify_center()
                .child(icon_svg(path, px(16.), p.arena_text())),
            None => div()
                .max_w(px(78.))
                .truncate()
                .px(px(4.))
                .rounded(px(5.))
                .bg(to_gpui_rgb(p.arena_well()))
                .text_size(crate::theme::compact_px(10.))
                .line_height(px(16.))
                .text_color(to_gpui_rgb(p.arena_text()))
                .child(label.clone()),
        };
        badge
            .id(SharedString::from(format!("lyr-group-{layer}")))
            .flex_shrink_0()
            .tooltip(move |window, cx| {
                let mut hint = format!("{title} · {label}");
                if editable {
                    hint.push_str(" · ");
                    hint.push_str(help);
                }
                gpui_component::tooltip::Tooltip::new(hint).build(window, cx)
            })
    }

    pub(super) fn render_matrix_layer_row(&self, layer_idx: usize, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;
        let strip = &arena.layer_strips[layer_idx];
        let track_meta = track_index_for_layer(layer_idx).map(|index| &arena.track_metadata[index]);
        let track_color = track_meta
            .map(|meta| {
                Color::hex(TRACK_COLOR_PALETTE[usize::from(meta.color) % TRACK_COLOR_PALETTE.len()])
            })
            .unwrap_or_else(|| p.arena_teal_bright());
        let track_group = track_meta
            .and_then(|meta| arena.track_groups.get(usize::from(meta.group)))
            .map(|group| group.name.as_str())
            .filter(|name| !name.is_empty());
        let custom_track_name = track_meta.and_then(|meta| meta.name.as_deref());
        let track_role = track_meta.map_or(TrackRole::Material, |meta| meta.role);
        let audio_layer = track_role == TrackRole::Audio;
        let effect_layer = track_role == TrackRole::Effect;
        let mapping = self.midi_routing() == MidiRouting::LearnOnly;
        let english = self.locale == Locale::EnUs;
        let is_selected = arena.selected_layer == layer_idx;
        let display_track_name: SharedString = custom_track_name
            .map(ToOwned::to_owned)
            .or_else(|| {
                let page = arena
                    .active_deck
                    .min(self.workspace.deck_count().saturating_sub(1));
                arena.imported_layers.get(page)?.get(layer_idx)?.clone()
            })
            .unwrap_or_else(|| ui_layer_name(layer_idx, s).to_owned())
            .into();
        // Keep physical row numbers stable for MIDI, linked lyrics and the
        // audio response target, even when a user or importer renames a row.
        let ordinal = track_index_for_layer(layer_idx).unwrap_or(0) + 1;
        let prefix = format!("L{ordinal}");
        let numbered = display_track_name
            .strip_prefix(&prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '·', ':', '：', '-']));
        let display_track_name = if numbered {
            display_track_name
        } else {
            format!("{prefix} · {display_track_name}").into()
        };
        if self.workspace.mode == StudioMode::OnAir {
            return self.render_live_layer(layer_idx, display_track_name, track_color, cx);
        }
        let editor = self.layer_name_editor(layer_idx, cx);
        let renaming = editor.is_some();
        let label_control: AnyElement = if let Some(field) = editor {
            field
        } else {
            let target = rename::Label::at(&self.workspace, layer_idx).filter(|_| self.context_editable());
            let hint = self.tr(crate::msg::mixer::SELECT_LAYER_DOUBLE_CLICK_RENAME);
            div()
                .id(SharedString::from(format!("lyr-lbl-{layer_idx}")))
                .flex_1()
                .min_w_0()
                .pl(px(3.0))
                .text_size(crate::theme::compact_px(11.0))
                .font_weight(if is_selected {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                })
                .text_color(to_gpui_rgb(if is_selected {
                    p.arena_teal_bright()
                } else {
                    p.arena_text()
                }))
                .truncate()
                .when_some(target, |label, target| {
                    label
                        .cursor_pointer()
                        .hover(move |s| s.text_color(to_gpui_rgb(p.arena_teal_bright())))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(hint).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            this.choose_layer_header(target, event.click_count() == 2, window, cx);
                        }))
                })
                .child(display_track_name.clone())
                .into_any_element()
        };
        let layer_u16 = layer_idx as u16;
        let view = cx.entity().clone();
        let (_, bypass_armed) = self.midi_badge_for(MidiTarget::LayerBypass(layer_idx));

        // The name always gets a full row alongside the role. Route and blend live below.
        let sub1 = h_flex()
            .w_full()
            .h(px(20.0))
            .items_center()
            .justify_between()
            .gap(px(3.0))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w_0()
                    .child(
                        arena_square_btn(
                            format!("lyr-b-{layer_idx}"),
                            16.0,
                            if bypass_armed {
                                p.arena_teal()
                            } else if strip.bypassed && !mapping {
                                p.arena_amber()
                            } else {
                                p.arena_control()
                            },
                            if mapping { p.arena_teal_bright() } else { p.arena_control() },
                        )
                        .rounded(px(4.))
                        .hover(move |s| s.border_color(to_gpui_rgb(p.arena_teal_bright())))
                        .child(
                            div()
                                .text_size(crate::theme::compact_px(10.))
                                .line_height(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(if bypass_armed || (strip.bypassed && !mapping) {
                                    p.arena_active_clip_text()
                                } else if mapping {
                                    p.arena_teal_bright()
                                } else {
                                    p.arena_text()
                                }))
                                .child("B"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.maybe_arm_midi(MidiTarget::LayerBypass(layer_idx)) {
                                this.toggle_layer_bypass(layer_idx, false);
                            }
                            cx.notify();
                        })),
                    )
                    .when(!audio_layer, |row| row.child(
                        arena_square_btn(
                            format!("lyr-s-{layer_idx}"),
                            16.0,
                            if strip.solo {
                                p.arena_teal()
                            } else {
                                p.arena_control()
                            },
                            p.arena_control(),
                        )
                        .rounded(px(4.))
                        .when(!mapping, |button| {
                            button.hover(move |s| s.border_color(to_gpui_rgb(p.arena_teal_bright())))
                        })
                        .child(
                            div()
                                .text_size(crate::theme::compact_px(10.))
                                .line_height(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(if strip.solo {
                                    p.arena_active_clip_text()
                                } else {
                                    p.arena_text()
                                }))
                                .child("S"),
                        )
                        .when(mapping, |button| button.opacity(0.35).cursor_default())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.strip_solo(layer_u16);
                            cx.notify();
                        })),
                    ))
                    .child(
                        arena_square_btn(
                            format!("lyr-color-{layer_idx}"),
                            16.0,
                            p.arena_active_clip_text(),
                            p.arena_control(),
                        )
                        .rounded(px(5.))
                        .hover(move |s| s.border_color(to_gpui_rgb(p.arena_teal_bright())))
                        .child(
                            div()
                                .size(px(11.))
                                .rounded(px(4.))
                                .bg(to_gpui_rgb(track_color)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(error) = this.workspace.cycle_track_color(layer_idx) {
                                this.flash(error);
                            }
                            cx.notify();
                        })),
                    )
                    .child(label_control),
            )
            .when(!renaming, |bar| {
                bar.child(
                    h_flex()
                        .items_center()
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .child(
                            Button::new(SharedString::from(format!("lyr-role-{layer_idx}")))
                            .label(SharedString::from(format!("{} ▾", track_role.label(english))))
                            .xsmall()
                            .compact()
                            .custom(Self::button_variant(
                                cx,
                                p.arena_control(),
                                p.arena_text(),
                                Some(p.arena_control()),
                            ).hover(to_gpui_rgb(p.arena_control_hover()).into()))
                            .dropdown_menu({
                                let role_view = view.clone();
                                move |mut menu, _, _| {
                                    for role in TrackRole::ALL {
                                        let view = role_view.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(role.label(english))
                                                .checked(track_role == role)
                                                .on_click(move |_, _, cx| {
                                                    view.update(cx, |this, cx| {
                                                        if this.midi_routing() != MidiRouting::Perform { return; }
                                                        if hides_live_source(
                                                            this.gpu.live_input_layer(),
                                                            this.network_panel.spout.reserved_layer(),
                                                            layer_idx,
                                                            role,
                                                        ) {
                                                            this.flash(this.tr(crate::msg::mixer::DISCONNECT_LIVE_VIDEO_LAYER_BEFORE_CHANGING));
                                                            cx.notify();
                                                            return;
                                                        }
                                                        let hidden = (0..this.workspace.stage_columns())
                                                            .filter(|&column| {
                                                                this.workspace
                                                                    .slot_kind(layer_idx as u16, column)
                                                                    .is_some_and(|kind| !kind.fits(role))
                                                            })
                                                            .count();
                                                        if let Err(error) = this
                                                            .workspace
                                                            .set_track_role(layer_idx, role)
                                                        {
                                                            this.flash(error);
                                                        } else if hidden > 0 {
                                                            this.flash(format!(
                                                                "{} {} {}",
                                                                role.label(english),
                                                                hidden,
                                                                this.tr(crate::msg::mixer::EXISTING_CLIPS_ARE_RETAINED_BUT_INACTIVE),
                                                            ));
                                                        }
                                                        cx.notify();
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                }
                            }),
                        ),
                )
            });

        // The destination's TAKE time is sampled when armed, not on direct pad taps.
        let vt = view.clone();
        let vtr = view.clone();
        let t_norm = (strip.auto_transition_sec / 3.0).clamp(0.0, 1.0);
        let t_fader = compact_inline_fader(
            CompactFaderSpec {
                elem_id: &format!("lyr-t-{layer_idx}"),
                drag_id: ParamDragId::LayerAutoTrans(layer_idx),
                norm: t_norm,
                value_text: Some(SharedString::from(format!(
                    "{:.2}s",
                    strip.auto_transition_sec
                ))),
                height_px: 15.0,
                fill_color: p.arena_teal(),
                danger_mode: false,
                midi_badge: None,
                midi_armed: false,
            },
            p,
            move |val, _, cx| {
                vt.update(cx, |this, cx| {
                    if this.midi_routing() != MidiRouting::Perform {
                        return;
                    }
                    this.workspace.arena.layer_strips[layer_idx].auto_transition_sec =
                        (val * 30.).round() / 10.;
                    cx.notify();
                });
            },
            move |_, cx| {
                vtr.update(cx, |this, cx| {
                    if this.midi_routing() != MidiRouting::Perform {
                        return;
                    }
                    this.workspace.arena.layer_strips[layer_idx].auto_transition_sec = 0.5;
                    cx.notify();
                });
            },
        );

        let timing_hint = self.tr(crate::msg::mixer::TAKE_DURATION_DRAG_ADJUST_RIGHT_CLICK);
        let timing =
            div()
                .flex()
                .w(px(60.))
                .flex_shrink_0()
                .child(t_fader.rounded(px(4.)).tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(timing_hint).build(window, cx)
                }));
        let compact = faders::side_routing(self.desk_matrix_height(), track_role);
        let routes = h_flex()
            .h(px(18.))
            .min_w_0()
            .items_center()
            .gap(px(3.))
            .when(!effect_layer && !audio_layer, |row| {
                row.child(self.layer_blend_menu(layer_idx, "matrix", cx))
            })
            .child(self.layer_bus_menu(layer_idx, strip.bus, cx));

        let left_strip = v_flex()
            .id(SharedString::from(format!("layer-strip-{layer_idx}")))
            .relative()
            .w(px(LAYER_STRIP_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(if is_selected {
                p.arena_header()
            } else {
                p.arena_panel()
            }))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .px(px(5.0))
            .py(px(2.0))
            .justify_between()
            .when(is_selected, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(4.))
                        .bottom(px(4.))
                        .w(px(2.))
                        .rounded(px(1.))
                        .bg(to_gpui_rgb(p.arena_teal_bright())),
                )
            })
            // Only the header owns the menu. Faders retain their right-click reset.
            .child(self.layer_header(sub1, layer_u16, display_track_name, cx));
        let left_strip = if audio_layer {
            left_strip.child(self.render_audio_lane(layer_u16, cx))
        } else {
            let pair = self.layer_level_rows(layer_idx, track_role, track_color, compact, cx);
            let badge = track_group.map(|name| self.strip_group_mark(layer_idx, name));
            if compact {
                let show_label =
                    track_group.is_none_or(|name| group_mark(self.locale, name).1.is_some());
                let upper = h_flex()
                    .w_full()
                    .h(px(18.))
                    .items_center()
                    .gap(px(3.))
                    .children(badge.map(|b| b.max_w(px(50.))))
                    .child(div().flex_1())
                    .when(show_label, |row| {
                        row.child(icon_svg("icons/clock.svg", px(14.), p.arena_muted()))
                    })
                    .child(timing);
                left_strip.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(px(5.))
                        .child(pair)
                        .child(
                            v_flex()
                                .w(px(faders::ROUTES_WIDTH))
                                .flex_shrink_0()
                                .gap(px(1.))
                                .child(upper)
                                .child(routes.w_full().justify_between()),
                        ),
                )
            } else {
                let levels = h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(4.))
                    .child(pair)
                    .children(badge);
                let mut footer = routes.w_full().child(div().flex_1());
                if faders::monitors_media(track_role) {
                    footer = footer
                        .child(
                            self.body_text(self.tr(crate::msg::mixer::TAKE))
                                .text_size(crate::theme::compact_px(10.)),
                        )
                        .child(timing);
                } else {
                    let hint = if effect_layer {
                        self.tr(crate::msg::mixer::FX_PAD_FADER_SETS_MIX)
                    } else {
                        self.tr(crate::msg::mixer::TAP_STEP)
                    };
                    footer = footer.child(
                        self.body_text(hint)
                            .text_size(crate::theme::compact_px(10.))
                            .truncate(),
                    );
                }
                left_strip.child(levels).child(footer)
            }
        };

        let mut cells_row = h_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(to_gpui_rgb(p.arena_seam()))
            .when(self.workspace.mode != StudioMode::OnAir, |row| {
                row.p(px(1.)).gap(px(2.))
            });
        for col in 0..VISIBLE_COLS {
            cells_row = cells_row.child(self.render_matrix_clip_cell(
                layer_u16,
                self.workspace.deck_start() + col as u16,
                cx,
            ));
        }

        h_flex()
            .w_full()
            .flex_1()
            .min_h(px(60.0))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(left_strip)
            .child(self.layer_stop(layer_u16, cx))
            .child(cells_row)
    }

    /// Audio pads analyze rather than play sound. A visual opacity slider,
    /// blend menu or A/B buttons here would imply controls that do nothing.
    fn render_audio_lane(&self, layer: u16, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let active = self
            .workspace
            .running_slot(layer)
            .and_then(|s| s.audio_input.as_ref())
            .and_then(|pad| pad.source.as_ref());
        let bypassed = self.workspace.arena.layer_strips[usize::from(layer)].bypassed;
        #[cfg(any(windows, target_os = "macos"))]
        let status = if bypassed {
            self.tr(crate::msg::shared::BYPASSED)
        } else if active.is_some() {
            self.audio_badge()
        } else {
            self.tr(crate::msg::mixer::PICK_INPUT)
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let status = if bypassed {
            self.tr(crate::msg::shared::BYPASSED)
        } else {
            "Windows"
        };
        let name = active
            .map(|s| s.display_name().to_owned())
            .unwrap_or_else(|| self.tr(crate::msg::mixer::ANALYSIS_ONLY).to_owned());
        let row = h_flex().items_center().w_full().gap(px(6.));
        #[cfg(any(windows, target_os = "macos"))]
        let row = row.when(active.is_some() && !bypassed, |row| {
            row.child(self.audio_pulse_indicator())
        });
        let sources = self
            .keycap(
                format!("audio-shelf-{layer}"),
                self.tr(crate::msg::mixer::SOURCES),
                false,
            )
            .h(px(25.))
            .px(px(7.))
            .text_size(crate::theme::compact_px(10.5))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.workspace.track_role(layer) != Some(TrackRole::Audio) {
                    return;
                }
                if this.workspace.edit_pad().is_none_or(|(l, _)| l != layer) {
                    this.workspace.arena.edit_pad = None;
                    this.workspace.arena.selected_layer = usize::from(layer);
                    let start = this.workspace.deck_start();
                    if let Some(col) =
                        (start..start + DECK_COLUMNS).find(|&c| this.workspace.vacant_pad(layer, c))
                    {
                        this.workspace.select_empty_pad(layer, col);
                    }
                }
                this.reveal_browser(ArenaBrowserTab::Sources);
                this.focus_handle.focus(window);
                cx.notify();
            }));
        row.child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    self.body_text(name)
                        .text_size(crate::theme::compact_px(11.))
                        .truncate()
                        .text_color(to_gpui_rgb(p.arena_text())),
                )
                .child(
                    self.body_text(status)
                        .text_size(crate::theme::compact_px(10.))
                        .truncate()
                        .text_color(to_gpui_rgb(if bypassed {
                            p.arena_amber_text()
                        } else {
                            p.arena_teal_bright()
                        })),
                ),
        )
        .child(sources)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_stock_groups_collapse_to_locale_independent_symbols() {
        let content = group_mark(Locale::ZhCn, "内容轨道");
        let visual = group_mark(Locale::ZhCn, "视觉轨道");
        assert!(content.1.is_some() && visual.1.is_some());
        assert_ne!(content.1, visual.1);
        assert_eq!(group_mark(Locale::EnUs, content.0), ("Content", content.1));
        assert_eq!(group_mark(Locale::EnUs, visual.0), ("Visual", visual.1));
        for name in ["内容轨道 2", "Visual", "L1 · 视觉轨道", "海面🌊"] {
            for locale in [Locale::ZhCn, Locale::EnUs] {
                assert_eq!(group_mark(locale, name), (name, None));
                assert_eq!(group_label(locale, name), name);
            }
        }
    }

    #[test]
    fn every_track_has_a_readable_fader_marker_in_both_themes() {
        for theme in [StudioTheme::dark_studio(), StudioTheme::warm_light()] {
            let p = theme.palette;
            let well = p.arena_well();
            for color in TRACK_COLOR_PALETTE {
                let marker = fader_ink(Color::hex(color), theme.mode);
                // Same 33% fill as compact_inline_fader with a value label.
                let mix = |a: u8, b: u8| ((u32::from(a) * 33 + u32::from(b) * 67) / 100) as u8;
                let filled = Color::rgb(
                    mix(marker.r, well.r),
                    mix(marker.g, well.g),
                    mix(marker.b, well.b),
                );
                for surface in [well, filled] {
                    assert!(marker.contrast_ratio(surface) >= 3.);
                    assert!(p.arena_text().contrast_ratio(surface) >= 4.5);
                }
            }
        }
    }

    #[test]
    fn a_live_row_cannot_be_turned_into_an_invisible_input() {
        for role in [TrackRole::Effect, TrackRole::Lyrics, TrackRole::Audio] {
            assert!(hides_live_source(Some(3), None, 3, role));
            assert!(hides_live_source(None, Some(3), 3, role));
            assert!(!hides_live_source(Some(3), None, 1, role));
            assert!(!hides_live_source(None, Some(3), 1, role));
            assert!(!hides_live_source(None, None, 3, role));
        }
        for role in [TrackRole::Material, TrackRole::Overlay] {
            assert!(!hides_live_source(Some(3), None, 3, role));
            assert!(!hides_live_source(None, Some(3), 3, role));
        }
    }

    #[test]
    fn pad_text_keeps_the_head_and_combining_characters_in_small_cells() {
        assert_eq!(pad_caption("低音", 62., 11.), "低音");
        assert_eq!(pad_caption("夜景演出现场灯光", 62., 11.), "夜景演出…");
        assert_eq!(pad_caption("ABCDE", 120., 12.), "ABCDE");
        assert_eq!(pad_caption("ÁBCDEFG", 31., 11.), "ÁBC…");
        assert_eq!(pad_caption("👩‍🎤练习模式", 31., 11.), "👩‍🎤…");
    }
}
