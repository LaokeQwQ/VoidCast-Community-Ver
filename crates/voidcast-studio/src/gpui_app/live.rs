//! The locked desk is an operating surface, not a resizable editing layout.
//! Each on-screen pad has one hit region. Preview selection never deletes,
//! imports, or restarts media on Program.
use super::*;
use crate::workspace::ON_AIR_MIN_HIT_TARGET_PX as TOUCH;

const LIVE_TAB_GAP: f32 = 4.;
const LIVE_TAB_PADDING: f32 = 4.;
const LIVE_TAB_MARKER: f32 = 4.;
const LIVE_TAB_TEXT: f32 = 12.;
// Both states reserve the same two-pixel border and marker slot.
const LIVE_TAB_INSETS: f32 =
    2. * (2. + LIVE_TAB_PADDING) + LIVE_TAB_MARKER + LIVE_TAB_GAP;

// Keep every deck directly reachable on the locked desk. Never trade away
// the minimum touch area just because the operator has added another page.
fn live_deck_width(window: f32, count: usize) -> f32 {
    let budget = if window < 1160. { 256. } else { (window * 0.32).max(304.) };
    let n = count.max(1) as f32;
    ((budget - (n - 1.) * LIVE_TAB_GAP) / n)
        .floor()
        .clamp(TOUCH, 150.)
}

// A clipped name is ambiguous on stage. Use the complete name or its
// one-based address, never a fragment. The tooltip retains the full name.
// Budget for the bold state, so the label cannot change on selection.
fn live_deck_caption(title: &str, page: &str, index: usize, width: f32) -> String {
    let text = deck_tabs::bare_deck_title(title, page).trim();
    let ems: f32 = text
        .chars()
        .map(|ch| match ch {
            ' ' => 0.4,
            '0'..='9' => 0.7,
            'a'..='z' if ch != 'w' && ch != 'm' => 0.65,
            'A'..='Z' if ch != 'W' && ch != 'M' => 0.9,
            _ => 1.1,
        })
        .sum();
    if width < 64. || text.is_empty() || ems * LIVE_TAB_TEXT > width - LIVE_TAB_INSETS {
        (index + 1).to_string()
    } else {
        text.to_owned()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PadAction {
    Ignore,
    Cue,
    Trigger,
    Retry,
}

pub(super) fn pad_action(
    cue_only: bool,
    populated: bool,
    offline: bool,
    error: bool,
    clicks: usize,
    manual: bool,
) -> PadAction {
    // Lyrics and input toggles are instruments. A rapid new tap is intentional,
    // but never double-fire a media file, a retry or a preview selection.
    if !populated || offline || (clicks > 1 && (!manual || cue_only || error)) {
        PadAction::Ignore
    } else if error {
        PadAction::Retry
    } else if cue_only {
        PadAction::Cue
    } else {
        PadAction::Trigger
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Retry {
    Preview,
    Program,
    NeedDirect,
    Taking,
    Unavailable,
}

// Clearing a decoder is not a passive selection: an active slot will
// immediately reload onto Program. An inactive slot needs Preview demand,
// or clearing its error would only hide the failure without starting a job.
fn prepare_retry(ws: &mut StudioWorkspace, cue_only: bool, key: (u16, u16)) -> Retry {
    let (layer, column) = key;
    if ws.arena.take_active {
        return Retry::Taking;
    }
    if !ws.can_trigger_remote_clip(layer, column)
        || ws.clip_matrix.slot(layer, column).is_none_or(|s| s.media_path.is_none())
    {
        return Retry::Unavailable;
    }
    if ws.running_slot(layer).is_some_and(|s| s.column == column) {
        return if cue_only { Retry::NeedDirect } else { Retry::Program };
    }
    if ws.select_clip_for_preview(layer, column).is_ok() {
        Retry::Preview
    } else {
        Retry::Unavailable
    }
}

/// Only the operator sees the next line. Use the selected lane when possible,
/// otherwise follow the topmost active lyric without changing the selection.
fn next_lyric(ws: &StudioWorkspace, live_input: Option<u16>, english: bool) -> Option<String> {
    let arena = &ws.arena;
    // During a hold the pad cursor need not match the frozen frame.
    if arena.blackout || arena.show_test_card || arena.freeze_hold || arena.master_opacity <= 0. {
        return None;
    }
    let selected = arena.selected_layer as u16;
    std::iter::once(selected)
        .chain(STAGE_LAYERS.into_iter().rev())
        .find_map(|layer| {
            let i = usize::from(layer);
            let number = track_index_for_layer(i)? + 1;
            let slot = ws.running_slot(layer)?;
            let pad = slot.lyrics.as_ref()?;
            let strip = &arena.layer_strips[i];
            // Match Program routing, not just pad activation. A video source
            // replaces an Overlay lane, but cannot occupy a Lyrics-only lane.
            if strip.bypassed
                || !ws.solo_allows(layer)
                || !ws.slot_role_compatible(layer, slot.column)
                || ws.layer_fader_readout(layer, live_input).0 <= 0.
                || (strip.bus == CrossfaderBus::A && arena.crossfader >= 1.)
                || (strip.bus == CrossfaderBus::B && arena.crossfader <= 0.)
                || (live_input == Some(layer)
                    && crate::smart_assist::AssetKind::Video.fits(ws.track_role(layer)?))
            {
                return None;
            }
            let index = pad.visible_line?;
            let count = pad.document.lines.len();
            let next = pad.document.lines.get(index + 1);
            let hint = match (english, next) {
                (true, Some(line)) => format!("Next · {}", line.text),
                (false, Some(line)) => format!("下一句 · {}", line.text),
                (true, None) => "Last line · next trigger hides".to_owned(),
                (false, None) => "已到末句 · 再触发收起".to_owned(),
            };
            Some(format!("L{number}  ·  {}/{}    {hint}", index + 1, count))
        })
}

impl VoidCastStudioView {
    pub(super) fn retry_live_media(&mut self, key: (u16, u16)) {
        if self.midi_routing() != MidiRouting::Perform {
            return;
        }
        let preview_only = self.pad_preview_only();
        self.launch.clear();
        let retry = prepare_retry(&mut self.workspace, preview_only, key);
        if matches!(retry, Retry::Preview | Retry::Program) {
            self.gpu.clear_slot_media(key.0, key.1);
        }
        let message = match retry {
            Retry::Preview => self.tr(crate::msg::shared::RETRYING_PREVIEW),
            Retry::Program => self.tr(crate::msg::live::RETRYING_LIVE_MEDIA),
            Retry::NeedDirect => self.tr(crate::msg::live::SWITCH_DIRECT_RETRY_LIVE_MEDIA),
            Retry::Taking => self.tr(crate::msg::live::RETRY_AFTER_TAKE),
            Retry::Unavailable => self.tr(crate::msg::live::CHECK_MEDIA_LAYER_TYPE),
        };
        self.flash(message);
    }

    pub(super) fn render_on_air_tally_strip(&self, _cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let arena = &self.workspace.arena;
        let tc = self.timecode_readout();
        let m = self.live_metrics();
        let delay = match self.prefs.output_delay_ms {
            0 => self.tr(crate::msg::live::NO_DELAY).to_owned(),
            ms => format!("{} {:.2} s", self.tr(crate::msg::shared::DELAY), f32::from(ms) / 1000.),
        };
        let warp = if arena.slice_warp_enabled {
            self.tr(crate::msg::live::WARP)
        } else {
            self.tr(crate::msg::live::WARP_OFF)
        };
        let resources = if m.memory_total == 0 {
            self.tr(crate::msg::live::WAITING_SYSTEM_METRICS)
                .to_owned()
        } else if !m.rates_ready {
            format!(
                "{}  {}  ·  {}",
                self.tr(crate::msg::live::FREE_RAM),
                format_bytes(m.memory_available),
                self.tr(crate::msg::live::SAMPLING_CPU_NETWORK_DISK_RATES)
            )
        } else {
            format!(
                "CPU {:.0}%    ·    {} {}    ·    {} ↓{}  ↑{}    ·    {} R {}  W {}    ·    {} {}",
                m.cpu_percent,
                self.tr(crate::msg::live::FREE_RAM),
                format_bytes(m.memory_available),
                self.tr(crate::msg::live::NET),
                format_rate(m.network_rx_per_sec),
                format_rate(m.network_tx_per_sec),
                self.tr(crate::msg::live::PROCESS_I_O),
                format_rate(m.process_read_per_sec),
                format_rate(m.process_write_per_sec),
                self.tr(crate::msg::live::CACHE_FREE),
                m.cache_free.map(format_bytes).unwrap_or_else(|| "—".into())
            )
        };
        // A DJ tip temporarily borrows the telemetry line; never push touch
        // targets or the two monitors around when the hint arrives or expires.
        let hint = self.dj_coach.current_hint(Instant::now());
        let notice = self
            .notice
            .as_ref()
            .filter(|(_, until)| *until > self.elapsed_sec);
        let protection = if let Some(chord) = self.stage_output.exit_chord() {
            Some(if chord == "Alt+F4" {
                self.tr(crate::msg::live::PRESS_ALT_F4_AGAIN_WITHIN_2)
            } else {
                self.tr(crate::msg::live::PRESS_ESC_AGAIN_WITHIN_2_S)
            })
        } else {
            self.picture_warning()
        };
        let detail = match (notice, hint) {
            _ if protection.is_some() => protection.unwrap_or_default().to_owned(),
            (Some((text, _)), _) => text.clone(),
            (_, Some(hint)) => format!("DJ  ·  {}", self.format_dj_hint(hint)),
            _ if !m.rates_ready || m.cpu_percent < 90. => next_lyric(
                &self.workspace,
                self.gpu.live_input_layer(),
                self.prefs.english,
            )
            .unwrap_or(resources),
            _ => resources,
        };
        v_flex()
            .w_full()
            .h(px(48.))
            .flex_shrink_0()
            .px(px(14.))
            .justify_center()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(14.))
                    .child(
                        div()
                            .min_w_0()
                            .px(px(7.))
                            .rounded(px(3.))
                            .bg(to_gpui_rgb(
                                if self.emergency_cut_latched || self.has_outputs() {
                                    p.arena_red()
                                } else {
                                    p.arena_control()
                                },
                            ))
                            .text_color(to_gpui_rgb(
                                if self.emergency_cut_latched || self.has_outputs() {
                                    p.destructive_foreground
                                } else {
                                    p.arena_text()
                                },
                            ))
                            .text_size(px(12.))
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(self.output_tally()),
                    )
                    .child(div().text_size(crate::theme::compact_px(11.5)).flex_shrink_0().child(format!(
                        "{tc}    ·    {warp}    ·    {delay}"
                    )))
                    .child(div().flex_1().min_w_0())
                    .child(
                        div()
                            .text_size(crate::theme::compact_px(11.5))
                            .flex_shrink_0()
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(self.tr(crate::msg::live::LOCKED_CUT_CTRL_SHIFT_F12)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(crate::theme::compact_px(11.5))
                    .text_color(to_gpui_rgb(
                        if protection.is_some() || notice.is_some()
                            || hint.is_some()
                            || (m.rates_ready && m.cpu_percent >= 90.)
                        {
                            p.arena_amber()
                        } else {
                            p.arena_muted()
                        },
                    ))
                    .child(detail),
            )
    }

    pub(super) fn render_live_layer(
        &self,
        index: usize,
        name: SharedString,
        color: Color,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.theme.palette;
        let strip = &self.workspace.arena.layer_strips[index];
        let model = index as u16;
        let (percent, held) = self
            .workspace
            .layer_fader_readout(model, self.gpu.live_input_layer());
        let route = match strip.bus {
            CrossfaderBus::A => "A",
            CrossfaderBus::B => "B",
            CrossfaderBus::None => "—",
        };
        let audio = self.workspace.track_role(model) == Some(TrackRole::Audio);
        let lyric_key = self.workspace.running_slot(model).and_then(|slot| {
            Some((
                slot.column,
                slot.transport.media_epoch,
                slot.lyrics.as_ref()?.visible_line?,
            ))
        });
        let lyric_live = lyric_key.is_some();
        let soloed_out = !self.workspace.solo_allows(model);
        let name = if self.gpu.live_input_layer() == Some(model) {
            format!("{} · {name}", self.tr(crate::msg::live::IN)).into()
        } else {
            name
        };
        let state = if strip.bypassed {
            self.tr(crate::msg::live::BYPASS)
        } else if soloed_out {
            self.tr(crate::msg::live::MUTED)
        } else if !audio && strip.solo {
            self.tr(crate::msg::shared::SOLO)
        } else {
            localized_blend_label(strip.blend, self.desk_copy())
        };
        let role = self
            .workspace
            .track_role(model)
            .unwrap_or(TrackRole::Material)
            .label(self.locale == Locale::EnUs);
        let v = cx.entity().clone();
        let reset = v.clone();
        let fader = compact_inline_fader(
            CompactFaderSpec {
                elem_id: &format!("live-opacity-{index}"),
                drag_id: ParamDragId::LayerOpacity(index),
                norm: percent,
                value_text: Some(format!("{:.0}%", percent * 100.).into()),
                height_px: TOUCH,
                fill_color: if held { p.arena_amber() } else { color },
                danger_mode: false,
                midi_badge: None,
                midi_armed: false,
            },
            p,
            move |val, _, cx| {
                v.update(cx, |this, cx| {
                    let _ = this.workspace.clip_matrix.set_layer_opacity(model, val);
                    cx.notify();
                })
            },
            move |_, cx| {
                reset.update(cx, |this, cx| {
                    let _ = this.workspace.clip_matrix.set_layer_opacity(model, 1.);
                    cx.notify();
                })
            },
        );
        let control = if audio {
            // Audio is an analysis lane, not a visual fader. The operator
            // can suspend the routing without losing the selected pad.
            self.keycap(
                format!("live-input-{index}"),
                if strip.bypassed {
                    self.tr(crate::msg::live::ENABLE)
                } else {
                    self.tr(crate::msg::live::BYPASS_2)
                },
                strip.bypassed,
            )
            .h(px(TOUCH))
            .px(px(4.))
            .flex_1()
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.workspace.track_role(model) == Some(TrackRole::Audio) {
                    let strip = &mut this.workspace.arena.layer_strips[index];
                    strip.bypassed = !strip.bypassed;
                    #[cfg(any(windows, target_os = "macos"))]
                    this.sync_audio_pad_event();
                }
                this.focus_handle.focus(window);
                cx.notify();
            }))
            .into_any_element()
        } else if lyric_live || self.workspace.track_role(model) == Some(TrackRole::Lyrics) {
            self.keycap(
                format!("live-hide-lyrics-{index}"),
                self.tr(crate::msg::shared::HIDE_LYRICS),
                false,
            )
            .h(px(TOUCH))
            .px(px(4.))
            .flex_1()
            .when(!lyric_live, |btn| btn.opacity(0.5).cursor_default())
            .when(lyric_live, |btn| {
                btn.on_click(cx.listener(move |this, _, window, cx| {
                    if let Some((column, epoch, line)) = lyric_key {
                        this.workspace.hide_lyric_pad(model, column, epoch, line);
                    }
                    this.focus_handle.focus(window);
                    cx.notify();
                }))
            })
            .into_any_element()
        } else {
            fader.into_any_element()
        };
        let mut cells = h_flex().flex_1().h_full().min_w_0();
        for col in 0..VISIBLE_COLS {
            cells = cells.child(self.render_matrix_clip_cell(
                model,
                self.workspace.deck_start() + col as u16,
                cx,
            ));
        }
        h_flex()
            .w_full()
            .flex_1()
            .min_h(px(TOUCH + 1.))
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                h_flex()
                    .h_full()
                    .w(px(LAYER_STRIP_WIDTH_PX))
                    .flex_shrink_0()
                    .items_center()
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .px(px(6.))
                    .gap(px(7.))
                    .child(
                        div()
                            .w(px(4.))
                            .h(px(35.))
                            .rounded(px(2.))
                            .bg(to_gpui_rgb(color)),
                    )
                    .child(
                        v_flex()
                            .w(px(84.))
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::compact_px(10.5))
                                    .text_color(to_gpui_rgb(if strip.bypassed || soloed_out {
                                        p.arena_amber()
                                    } else {
                                        p.arena_muted()
                                    }))
                                    .child(
                                        if strip.bypassed || soloed_out || (!audio && strip.solo) {
                                            format!("{role} · {state}")
                                        } else if audio {
                                            role.to_owned()
                                        } else {
                                            format!("{role} · {route}")
                                        },
                                    ),
                            ),
                    )
                    .child(control),
            )
            .child(self.layer_stop(model, cx))
            .child(cells)
    }

    pub(super) fn render_live_footer(&self, xf: Div, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let arena = &self.workspace.arena;
        let count = self.workspace.deck_count();
        let width = live_deck_width(self.window_size.0, count);
        let mut decks = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(LIVE_TAB_GAP));
        for index in 0..count {
            let active = arena.active_deck == index;
            let tint = deck_tabs::tab_tint(self.workspace.deck_color(index), self.theme);
            let name = self.deck_title(index);
            let caption = live_deck_caption(&name, &self.deck_page_label(index), index, width);
            let owner = cx.weak_entity();
            decks = decks.child(
                h_flex()
                    .id(SharedString::from(format!("live-deck-{index}")))
                    .flex_shrink_0()
                    .h(px(TOUCH))
                    .w(px(width))
                    .items_center()
                    .px(px(LIVE_TAB_PADDING))
                    .gap(px(LIVE_TAB_GAP))
                    .rounded(px(7.))
                    .border_2()
                    .border_color(to_gpui_hsla_alpha(tint, if active { 1. } else { 0.22 }))
                    .bg(to_gpui_hsla_alpha(tint, deck_tabs::tab_fill(active, false)))
                    .hover(move |el| {
                        el.bg(to_gpui_hsla_alpha(tint, deck_tabs::tab_fill(active, true)))
                            .border_color(to_gpui_hsla_alpha(tint, if active { 1. } else { 0.6 }))
                    })
                    .cursor_pointer()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(px(LIVE_TAB_MARKER))
                            .h(px(if active { 30. } else { 18. }))
                            .rounded(px(LIVE_TAB_MARKER / 2.))
                            .bg(to_gpui_rgb(tint)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_center()
                            .whitespace_nowrap()
                            .text_size(px(LIVE_TAB_TEXT))
                            .line_height(px(16.))
                            .font_weight(if active {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(caption),
                    )
                    .tooltip(move |window, cx| {
                        let text = owner
                            .upgrade()
                            .map(|view| view.read(cx).deck_tab_hint(index))
                            .unwrap_or_else(|| name.clone());
                        gpui_component::tooltip::Tooltip::new(text).build(window, cx)
                    })
                    .stage_control(press::Hit::Deck(index), cx, move |this, _, _, cx| {
                        this.select_desk_deck(index);
                        cx.notify();
                    }),
            );
        }
        h_flex()
            .w_full()
            .h(px(52.))
            .px(px(6.))
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(decks)
            .child(self.live_recommendation(cx))
            .child(xf)
            .child(div().flex_1().min_w_0())
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .text_size(px(14.))
                            .text_color(to_gpui_rgb(if self.holding_tempo() {
                                p.arena_amber_text()
                            } else {
                                p.arena_teal_bright()
                            }))
                            .child(if self.holding_tempo() {
                                format!("{:.1} {}", arena.bpm, self.tr(crate::msg::live::HOLD))
                            } else {
                                format!("{:.2} BPM", arena.bpm)
                            }),
                    )
                    .child(self.live_metronome(cx))
                    .child(
                        self.keycap("live-bpm-tap", self.desk_copy().bpm_tap, false)
                            .h(px(TOUCH))
                            .min_w(px(64.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tap_tempo();
                                cx.notify();
                            })),
                    )
                    .child(
                        self.keycap("live-bpm-resync", self.desk_copy().bpm_resync, false)
                            .h(px(TOUCH))
                            .min_w(px(64.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.workspace.arena.beat_phase = 0.;
                                this.reset_metronome_phase();
                                cx.notify();
                            })),
                    )
                    .child(
                        self.keycap(
                            "live-master-link",
                            self.live_link_caption(),
                            arena.pro_link.lock_to_master_bpm,
                        )
                        .h(px(TOUCH))
                        .min_w(px(80.))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_dj_link(cx);
                        })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_decks_remain_direct_touch_targets_at_minimum_width() {
        for count in 2..=crate::workspace::MAX_DECKS {
            let w = live_deck_width(960., count);
            assert!(w >= TOUCH);
            assert!(w * count as f32 + 4. * (count - 1) as f32 <= 308.);
        }
        assert!(live_deck_width(1920., 6) >= 72.);
    }

    #[test]
    fn live_deck_colors_follow_metadata_and_return_to_the_theme_default() {
        let mut ws = StudioWorkspace::new();
        let dark = StudioTheme::dark_studio();
        let light = StudioTheme::warm_light();
        ws.set_deck_metadata(1, Some("Encore"), Some(4)).unwrap();
        assert_eq!(
            deck_tabs::tab_tint(ws.deck_color(1), dark),
            Color::hex(TRACK_COLOR_PALETTE[4])
        );
        assert_ne!(
            deck_tabs::tab_tint(ws.deck_color(1), light),
            light.palette.arena_teal_bright()
        );
        ws.set_deck_metadata(1, None, None).unwrap();
        for theme in [dark, light] {
            assert_eq!(
                deck_tabs::tab_tint(ws.deck_color(1), theme),
                theme.palette.arena_teal_bright()
            );
        }
        assert!(deck_tabs::tab_fill(true, false) > deck_tabs::tab_fill(false, true));
    }

    #[test]
    fn live_deck_names_are_complete_or_use_the_page_address() {
        let wide = live_deck_width(1600., 2);
        assert_eq!(live_deck_caption("Deck 1 · Main", "Deck 1", 0, wide), "Main");
        assert_eq!(live_deck_caption("Deck 2 · Spare", "Deck 2", 1, wide), "Spare");
        assert_eq!(live_deck_caption("主舞台", "素材页 1", 0, wide), "主舞台");
        assert_eq!(live_deck_caption("备用", "素材页 2", 1, wide), "备用");
        assert_eq!(live_deck_caption("终场返场", "素材页 3", 2, wide), "终场返场");
        assert_eq!(live_deck_caption("Encore", "Deck 4", 3, wide), "Encore");
        assert_eq!(live_deck_caption("素材页 6", "素材页 6", 5, wide), "素材页 6");
        assert_eq!(live_deck_caption("WWWWWWWWWWWW", "Deck 4", 3, wide), "4");
        assert_eq!(live_deck_caption("  ", "Deck 5", 4, wide), "5");
    }

    #[test]
    fn live_decks_keep_six_distinct_addresses_and_stable_touch_bounds() {
        for window in [960., 1024., 1159., 1160., 1280., 1366., 1600., 1920., 3840.] {
            let width = live_deck_width(window, 6);
            let span = width * 6. + LIVE_TAB_GAP * 5.;
            assert!(width >= TOUCH && width - LIVE_TAB_INSETS >= 2. * LIVE_TAB_TEXT);
            assert!(span <= (window * 0.32).max(308.));
            for index in 0..6 {
                let page = format!("素材页 {}", index + 1);
                let number = (index + 1).to_string();
                let title = "同名开场素材的第二版及舞台过渡";
                assert_eq!(live_deck_caption(title, &page, index, width), number);
                let default = live_deck_caption(&page, &page, index, width);
                assert!(default == number || default == page);
                if window <= 1159. {
                    assert_eq!(default, number);
                    assert_eq!(live_deck_caption("Main", "Deck 1", index, width), number);
                } else if window >= 1600. {
                    assert_eq!(default, page);
                    assert_eq!(live_deck_caption("Encore", &page, index, width), "Encore");
                }
            }
        }
    }

    #[test]
    fn retry_in_preview_never_reloads_program_or_aborts_a_take() {
        let mut ws = StudioWorkspace::new();
        ws.assign_slot_media(
            0, 8, "offline-test.mp4".into(), "Test".into(), "video".into(), (80, 48),
        ).unwrap();
        ws.trigger_clip_live(0, 8).unwrap();
        ws.select_clip_for_preview(0, 1).unwrap();
        ws.enter_on_air().unwrap();
        assert_eq!(prepare_retry(&mut ws, true, (0, 8)), Retry::NeedDirect);
        assert_eq!(prepare_retry(&mut ws, false, (0, 8)), Retry::Program);
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        ws.start_take_transition();
        for cue in [false, true] {
            assert_eq!(prepare_retry(&mut ws, cue, (0, 8)), Retry::Taking);
            assert!(ws.arena.take_active);
            assert_eq!(ws.arena.take_target, Some((0, 1)));
        }
        ws.advance_playback(2.);
        for cue in [true, false] {
            ws.select_clip_for_preview(0, 0).unwrap();
            assert_eq!(prepare_retry(&mut ws, cue, (0, 8)), Retry::Preview);
            assert_eq!(ws.arena.selected_clip, Some((0, 8)));
            assert_eq!(ws.running_slot(0).unwrap().column, 1);
        }
        assert_eq!(prepare_retry(&mut ws, true, (0, 0)), Retry::Unavailable);
    }

    #[test]
    fn stage_hint_follows_the_visible_lyric_without_stepping_it() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        let words = crate::lyrics::LyricVisual::new(
            crate::lyrics::parse_lrc("[00:01]一\n[00:02]二").unwrap(),
        );
        ws.assign_slot_lyrics(3, 9, words, "Lines").unwrap();
        assert!(next_lyric(&ws, None, false).is_none());
        ws.trigger_clip_live(3, 9).unwrap();
        assert!(next_lyric(&ws, None, false)
            .unwrap()
            .contains("下一句 · 二"));
        assert!(next_lyric(&ws, None, true).unwrap().contains("Next · 二"));
        ws.arena.layer_strips[3].bypassed = true;
        assert!(next_lyric(&ws, None, false).is_none());
        ws.arena.layer_strips[3].bypassed = false;
        ws.trigger_clip_live(3, 9).unwrap();
        assert!(next_lyric(&ws, None, false).unwrap().contains("已到末句"));
        ws.trigger_clip_live(3, 9).unwrap();
        assert!(next_lyric(&ws, None, false).is_none());
    }

    fn start_lyrics(ws: &mut StudioWorkspace, layer: u16, role: TrackRole) {
        ws.set_track_role(usize::from(layer), role).unwrap();
        let lines = crate::lyrics::parse_lrc("[00:01]A\n[00:02]B").unwrap();
        let visual = crate::lyrics::LyricVisual::new(lines);
        ws.assign_slot_lyrics(layer, 9, visual, "Lines").unwrap();
        ws.trigger_clip_live(layer, 9).unwrap();
    }

    #[test]
    fn hint_falls_back_to_the_routed_lane_and_never_changes_the_cursor() {
        let mut ws = StudioWorkspace::new();
        start_lyrics(&mut ws, 0, TrackRole::Overlay);
        start_lyrics(&mut ws, 3, TrackRole::Overlay);
        ws.arena.layer_strips[0].bus = CrossfaderBus::A;
        ws.arena.layer_strips[3].bus = CrossfaderBus::B;
        let shows = |ws: &StudioWorkspace, input, expected: &str| {
            assert!(next_lyric(ws, input, true).unwrap().starts_with(expected));
        };
        shows(&ws, None, "L3");
        shows(&ws, Some(3), "L1");
        ws.arena.crossfader = 0.;
        shows(&ws, None, "L1");
        assert!(next_lyric(&ws, Some(0), false).is_none());
        ws.arena.crossfader = 1.;
        shows(&ws, None, "L3");
        assert!(next_lyric(&ws, Some(3), false).is_none());
        ws.arena.crossfader = 0.5;
        ws.clip_matrix.layer_opacity[3] = 0.;
        shows(&ws, None, "L1");
        ws.clip_matrix.layer_opacity[3] = 0.01;
        shows(&ws, None, "L3");
        ws.arena.layer_strips[0].solo = true;
        shows(&ws, None, "L1");
        assert_eq!(ws.arena.selected_clip, Some((3, 9)));
        for layer in [0, 3] {
            let pad = ws.running_slot(layer).unwrap().lyrics.as_ref().unwrap();
            assert_eq!(pad.visible_line, Some(0));
        }
    }

    #[test]
    fn hints_pause_when_program_is_held_replaced_or_dark() {
        let mut ws = StudioWorkspace::new();
        ws.eject_arena_layer(3);
        start_lyrics(&mut ws, 3, TrackRole::Lyrics);
        // A stale input on a non-video role is not routed by the renderer.
        assert!(next_lyric(&ws, Some(3), false).is_some());
        ws.arena.master_opacity = 0.;
        assert!(next_lyric(&ws, None, true).is_none());
        ws.arena.master_opacity = 1.;
        ws.arena.blackout = true;
        assert!(next_lyric(&ws, None, true).is_none());
        ws.arena.blackout = false;
        ws.arena.freeze_hold = true;
        assert!(next_lyric(&ws, None, true).is_none());
        ws.arena.freeze_hold = false;
        ws.arena.show_test_card = true;
        assert!(next_lyric(&ws, None, true).is_none());
        ws.arena.show_test_card = false;
        assert!(next_lyric(&ws, None, true).is_some());
    }

    #[test]
    fn manual_pads_accept_fast_steps_and_ejects_but_never_bypass_preview_or_offline() {
        for clicks in [2, 3, 4] {
            assert_eq!(
                pad_action(false, true, false, false, clicks, true),
                PadAction::Trigger
            );
            assert_eq!(
                pad_action(true, true, false, false, clicks, true),
                PadAction::Ignore
            );
            assert_eq!(
                pad_action(false, true, true, false, clicks, true),
                PadAction::Ignore
            );
            assert_eq!(
                pad_action(false, true, false, true, clicks, true),
                PadAction::Ignore
            );
            assert_eq!(
                pad_action(false, false, false, false, clicks, true),
                PadAction::Ignore
            );
        }
    }

    #[test]
    fn a_locked_pad_has_no_edit_or_double_fire_path() {
        for cue in [false, true] {
            assert_eq!(
                pad_action(cue, false, false, false, 1, false),
                PadAction::Ignore
            );
            assert_eq!(
                pad_action(cue, true, true, false, 1, false),
                PadAction::Ignore
            );
            assert_eq!(
                pad_action(cue, true, false, false, 2, false),
                PadAction::Ignore
            );
            assert_eq!(
                pad_action(cue, true, false, true, 1, false),
                PadAction::Retry
            );
        }
        assert_eq!(
            pad_action(true, true, false, false, 1, false),
            PadAction::Cue
        );
        assert_eq!(
            pad_action(false, true, false, false, 1, false),
            PadAction::Trigger
        );
    }
}
