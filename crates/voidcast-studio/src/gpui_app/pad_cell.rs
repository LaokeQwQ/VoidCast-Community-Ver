//! Paint and hit-test a single slot on the clip matrix.
use super::*;
use gpui_component::tooltip::Tooltip;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// Unique across decks; don't allocate strings just to give each hit target a key.
fn pad_id(layer: u16, col: u16) -> u32 {
    (u32::from(layer) << 16) | u32::from(col)
}

// A clip name can be a single long filename. Keep the suffix, and don't
// split a combining mark or an emoji when wrapping it for the tooltip.
fn hover_name(name: &str) -> String {
    let mut text = String::with_capacity(name.len());
    let mut used = 0;
    for glyph in name.graphemes(true) {
        let width = glyph.width();
        if used + width > 36 {
            text.push('\n');
            used = 0;
        }
        text.push_str(glyph);
        used += width;
    }
    text
}

// Prefer the short, complete action to an ellipsis. At the minimum desk
// width each pad has about 65 px before borders, inset and focus rings.
fn notice_label(short: &'static str, long: &'static str, room: f32, em: f32) -> (&'static str, bool) {
    let width = |s: &str| s.width() as f32 * em * if s.is_ascii() { 0.65 } else { 0.53 };
    let label = if width(long) <= room { long } else { short };
    (label, width(label) + 16. <= room)
}

fn mapping_label(text: SharedString, room: f32, em: f32) -> SharedString {
    // Split at the channel boundary. Never turn CH16 CC127 into CH16 CC1…
    let content: &str = text.as_ref();
    if content.contains(' ') && content.width() as f32 * em * 0.65 > room {
        content.replacen(' ', "\n", 1).into()
    } else {
        text
    }
}

// Paint into the picture, not the title. This leaves the status mark,
// transport line, and both hit targets unchanged as the pointer moves.
fn pad_affordance(
    footer: gpui::Pixels,
    effect: bool,
    cue_only: bool,
    launch: &'static str,
    preview: &'static str,
    motion: Option<Instant>,
) -> impl IntoElement {
    gpui::canvas(
        |bounds, window, cx| {
            (bounds.contains(&window.mouse_position())
                && window.is_window_active()
                && window.is_window_hovered()
                && !cx.has_active_drag())
                .then(|| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal).id)
        },
        move |bounds, hit, window, cx| {
            if !hit.is_some_and(|id| id.is_hovered(window)) || bounds.size.height < footer + px(39.) {
                return;
            }
            let bottom = bounds.origin.y + bounds.size.height - footer;
            let previewing = cue_only || window.mouse_position().y >= bottom;
            let (symbol, text, tint) = if previewing {
                ("compact/icons/eye.svg", preview, Color::hex(0xffd28c))
            } else {
                let icon = if effect { "compact/icons/zap.svg" } else { "compact/icons/monitor.svg" };
                (icon, launch, Color::hex(0x90f4df))
            };
            // On a 65 px pad the icon alone fits beside the poster. Shape
            // text only for the hovered pad, never for a row of idle pads.
            let color = crate::theme::to_gpui_hsla(tint);
            let label = (bounds.size.width >= px(90.) && bottom - bounds.origin.y >= px(38.)).then(|| {
                let run = gpui::TextRun {
                    len: text.len(),
                    font: crate::theme::desk_font(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window.text_system().shape_line(text.into(), px(11.), &[run], None)
            });
            let width = label.as_ref().map_or(px(18.), |line| line.width + px(26.));
            let offset = motion.map_or(0., |now| console::motion::hover_inset(window, previewing, now));
            let x = bounds.origin.x + bounds.size.width - width - px(3. + offset);
            let y = bottom - px(22.);
            window.paint_quad(
                gpui::fill(
                    gpui::Bounds::new(point(x, y), size(width, px(18.))),
                    to_gpui_hsla_alpha(Color::hex(0x08171e), 0.94),
                )
                .corner_radii(px(5.))
                .border_widths(px(1.))
                .border_color(to_gpui_hsla_alpha(tint, 0.55)),
            );
            let _ = window.paint_svg(
                gpui::Bounds::new(point(x + px(3.), y + px(3.)), size(px(12.), px(12.))),
                symbol.into(),
                gpui::TransformationMatrix::unit(),
                color,
                cx,
            );
            if let Some(line) = label {
                let _ = line.paint(point(x + px(20.), y), px(18.), window, cx);
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

impl VoidCastStudioView {
    pub(super) fn render_matrix_clip_cell(
        &self,
        layer_u16: u16,
        col: u16,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.theme.palette;
        let arena = &self.workspace.arena;
        let slot = self.workspace.clip_matrix.slot(layer_u16, col);
        let is_active = slot.map(|sl| sl.active).unwrap_or(false);
        let edit = self.workspace.edit_pad();
        let mark = self.region.mark(&self.workspace, layer_u16, col);
        let cursor = !self.selecting() && edit == Some((layer_u16, col));
        let is_selected = !self.selecting() && edit.or(arena.selected_clip) == Some((layer_u16, col));
        let has_media = slot.map(|sl| sl.has_media).unwrap_or(false);
        let fx_kind = slot.and_then(|sl| sl.effect_clip);
        let shader_kind = slot.and_then(|sl| sl.shader_kind);
        let media_path = slot.and_then(|sl| sl.media_path.as_deref());
        let offline = slot.is_some_and(|sl| sl.offline_path.is_some());
        let (midi_badge, midi_armed) =
            self.midi_badge_for(MidiTarget::ClipTrigger(layer_u16 as usize, col as usize));

        let manual = slot.is_some_and(|sl| sl.manual_only());
        let parked = (has_media || offline) && !self.workspace.slot_role_compatible(layer_u16, col);
        let mapping = midi_badge.is_some();
        let retry = !mapping && !parked && !offline && media_path.is_some()
            && self.gpu.media_retry_error((layer_u16, col)).is_some();
        let thumb = if mapping || parked || offline || manual || retry {
            None
        } else if media_path.is_some() {
            self.gpu.custom_thumbs.get(&(layer_u16, col)).cloned()
        } else if has_media {
            self.gpu.slot_thumb(
                usize::from(layer_u16),
                usize::from(col),
                shader_kind.unwrap_or(0),
                fx_kind,
            )
        } else {
            None
        };

        let pad_id = pad_id(layer_u16, col);
        let cue_only = self.pad_preview_only();
        let for_show = self.workspace.mode;
        let project = arena.project_generation;
        let epoch = slot.map(|s| s.transport.media_epoch);
        let waiting = !mapping && self.workspace.waiting_preview() == Some((layer_u16, col));
        let live = for_show == StudioMode::OnAir;
        let empty = !has_media && !offline;
        let footer = if self.window_size.1 < 715. { 18. } else { 21. };
        let live_label = live && !empty && slot.is_none_or(|s| s.lyrics.is_none());
        let caption_height = if live_label { footer } else { 0. };
        let cell_width = (self.window_size.0 - LAYER_STRIP_WIDTH_PX - STOP_COLUMN_PX)
            / VISIBLE_COLS as f32;
        let room = (cell_width - 12.).max(1.);
        let compact = cell_width < 98.;
        let poster = thumb.is_some();

        // Launch only from the picture, never from the name below it.
        let mut thumb_box = div()
            .id(("clip-img", pad_id))
            .children(self.guide_pin(if has_media {
                Spot::Thumb(layer_u16, col)
            } else {
                Spot::Empty(layer_u16, col)
            }))
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .bg(to_gpui_rgb(if has_media || offline {
                Color::hex(0x0b0b0b)
            } else {
                p.arena_well()
            }))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .stage_control(press::Hit::Thumb(layer_u16, col), cx, move |this, ev: &gpui::ClickEvent, window, cx| {
                if this.region_click((layer_u16, col), ev, window, cx) { return; }
                if this.pad_preview_only() != cue_only || this.workspace.mode != for_show
                    || this.workspace.arena.project_generation != project
                    || this.workspace.clip_matrix.slot(layer_u16, col).map(|s| s.transport.media_epoch) != epoch
                {
                    return;
                }
                if this.maybe_arm_midi(MidiTarget::ClipTrigger(layer_u16 as usize, col as usize)) {
                    cx.notify();
                    return;
                }
                if this.workspace.mode == StudioMode::OnAir || (cue_only && has_media && !offline) {
                    let key = (layer_u16, col);
                    match live::pad_action(
                        this.pad_preview_only(),
                        has_media,
                        offline,
                        this.gpu.media_retry_error(key).is_some(),
                        ev.click_count(),
                        manual,
                    ) {
                        live::PadAction::Ignore => {
                            if offline {
                                this.flash(this.tr(crate::msg::pad_cell::OFFLINE_NO_SWITCH));
                            }
                        }
                        live::PadAction::Retry => this.retry_live_media(key),
                        live::PadAction::Cue => {
                            let _ = this.operator_preview(layer_u16, col);
                        }
                        live::PadAction::Trigger => {
                            this.fire_live_pad(layer_u16, col);
                        }
                    }
                } else if offline {
                    let _ = this.operator_preview(layer_u16, col);
                    this.flash(this.tr(crate::msg::pad_cell::OFFLINE_RELINK_SHOW_PANEL));
                } else if this.gpu.media_retry_error((layer_u16, col)).is_some() {
                    // Same retry policy as Live: retrying Program must not
                    // take over Preview or expose decoder diagnostics here.
                    if ev.click_count() <= 1 {
                        this.retry_live_media((layer_u16, col));
                    }
                } else if has_media {
                    if ev.click_count() <= 1 || manual || fx_kind.is_some() {
                        this.fire_live_pad(layer_u16, col);
                    }
                } else {
                    this.point_at_empty_pad(layer_u16, col, ev.click_count(), cx);
                }
                this.focus_handle.focus(window);
                cx.notify();
            });

        // Reserve the live title and transport line for non-photo faces.
        // Mapping, notices and thumbnails are exclusive, not stacked badges.
        if !poster && live_label {
            thumb_box = thumb_box.pb(px(caption_height + 2.));
        }
        let loading = !poster && media_path.is_some() && (is_active || is_selected);
        if let Some(text) = midi_badge {
            let font = crate::theme::compact_px(10.5);
            let fg = if midi_armed { p.arena_active_clip_text() } else { Color::hex(0xfafafa) };
            thumb_box = thumb_box.child(
                div().absolute().inset(px(1.)).rounded(px(4.))
                    .bg(to_gpui_rgb(if midi_armed { p.arena_teal() } else { Color::hex(0x165a62) }))
                    .border_1().border_color(to_gpui_rgb(p.arena_teal_bright()))
                    .flex().items_center().justify_center().overflow_hidden()
                    .child(div().font_family(crate::theme::mono_family()).text_center()
                        .line_height(px(13.)).text_size(font).font_weight(FontWeight::BOLD)
                        .text_color(to_gpui_rgb(fg))
                        .child(mapping_label(text, room, f32::from(font)))),
            );
        } else if parked || offline || retry || loading {
            let (icon, short, long, tip) = if parked {
                let label = self.tr(crate::msg::shared::PARKED);
                ("icons/layers.svg", label, label,
                    self.tr(crate::msg::pad_cell::SWITCH_COMPATIBLE_LAYER_TYPE_USE_PAD))
            } else if offline {
                let label = self.tr(crate::msg::shared::OFFLINE);
                ("icons/link.svg", label, label, if live {
                    self.tr(crate::msg::pad_cell::OFFLINE_PAD_CANNOT_GO_LIVE)
                } else {
                    self.tr(crate::msg::pad_cell::RELINK_FILE_SHOW_PANEL)
                })
            } else if retry && arena.take_active {
                let label = self.tr(crate::msg::pad_cell::WAIT);
                ("icons/clock.svg", label, label, self.tr(crate::msg::pad_cell::RETRY_AFTER_TRANSITION))
            } else if retry && is_active && cue_only {
                let label = self.tr(crate::msg::pad_cell::FAILED);
                ("icons/lock.svg", label, label,
                    self.tr(crate::msg::pad_cell::SWITCH_DIRECT_RETRY_LIVE_CLIP))
            } else if retry && is_active {
                ("icons/refresh.svg", self.tr(crate::msg::shared::RETRY), self.tr(crate::msg::pad_cell::RETRY_LIVE),
                    self.tr(crate::msg::pad_cell::CLICK_RETRY_LIVE_CLIP))
            } else if retry {
                ("icons/eye.svg", self.tr(crate::msg::shared::RETRY), self.tr(crate::msg::pad_cell::RETRY_PREVIEW),
                    self.tr(crate::msg::pad_cell::CLICK_RETRY_PREVIEW_ONLY))
            } else {
                let label = self.tr(crate::msg::shared::LOADING);
                ("icons/clock.svg", label, label, "")
            };
            let font = crate::theme::ui_px(11.);
            let (label, show_icon) = notice_label(short, long, room, f32::from(font));
            let ink = if retry || offline { Color::hex(0xffa5ae) } else { Color::hex(0xc6d5e6) };
            thumb_box = thumb_box
                .child(h_flex().items_center().justify_center().gap(px(3.)).min_w_0()
                    .when(show_icon, |row| row.child(icon_svg(icon, px(13.), ink)))
                    .child(div().whitespace_nowrap().font_weight(FontWeight::SEMIBOLD)
                        .text_size(font).text_color(to_gpui_rgb(ink)).child(label)))
                .when(!tip.is_empty() && !self.selecting() && self.surface_hints(), |el| {
                    el.tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
                });
        } else if let Some(visual) = slot.and_then(|sl| sl.lyrics.as_ref()) {
            let i = visual.visible_line.unwrap_or(visual.selected_line);
            let line = visual.document.lines.get(i).map(|row| row.text.as_str()).unwrap_or("");
            let font_size = f32::from(crate::theme::ui_px(if live && room >= 90. { 12. } else { 11. }));
            let caption = layer_strip::pad_caption(line, room, font_size);
            let top = if live && is_active {
                p.arena_active_clip_text()
            } else {
                Color::hex(0x99f1de)
            };
            // Live cells can be just 48 px tall. Keep both lines in flow;
            // never overlay a filename on the phrase the operator needs.
            thumb_box = thumb_box.child(v_flex().w_full().items_center().gap(px(2.))
                .child(div().w_full().text_center().px(px(3.)).truncate().text_size(crate::theme::compact_px(10.))
                    .text_color(to_gpui_rgb(top))
                    .when(live && is_active, |d| d.bg(to_gpui_rgb(p.arena_teal())))
                    .child(if waiting { self.tr(crate::msg::pad_cell::NEXT).to_owned() }
                        else { format!("LRC  {} / {}", i + 1, visual.document.lines.len()) }))
                .child(div().w_full().px(px(5.)).overflow_hidden().whitespace_nowrap().text_center()
                    .text_size(px(font_size)).text_color(to_gpui_rgb(Color::hex(0xf2f7f5))).child(caption)));
        } else if let Some(pad) = slot.and_then(|sl| sl.audio_input.as_ref()) {
            let label = match &pad.source {
                None => self.tr(crate::msg::pad_cell::LINK_INPUT).to_owned(),
                Some(source) if source.backend == crate::preferences::AudioInputBackend::Asio => format!("ASIO  {}/{}",1 + source.channel_pair * 2, 2 + source.channel_pair * 2),
                Some(source) => source.backend.label(self.prefs.english).to_owned(),
            };
            thumb_box = thumb_box.child(self.body_text(label).truncate().text_size(crate::theme::compact_px(11.))
                .text_color(to_gpui_rgb(if pad.source.is_some() { Color::hex(0x99f1de) } else { p.arena_amber() })));
        } else if let Some(img_arc) = thumb {
            thumb_box = thumb_box.child(
                img(ImageSource::Render(img_arc))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        } else if media_path.is_some() {
            let picture = self.workspace.slot_kind(layer_u16, col) == Some(crate::smart_assist::AssetKind::Image);
            let icon = if picture { "icons/image.svg" } else { "icons/film.svg" };
            thumb_box = thumb_box.child(icon_svg(icon, px(21.), Color::hex(0xb7c7db)));
        } else if !has_media && self.workspace.mode != StudioMode::OnAir {
            thumb_box = thumb_box
                .text_color(gpui::rgba(0))
                .when(cursor, |cell| cell.text_color(to_gpui_rgb(p.arena_teal_bright())))
                .hover(move |style| {
                    style.bg(to_gpui_rgb(p.arena_clip_title())).text_color(to_gpui_rgb(p.arena_dim()))
                });
            thumb_box = thumb_box.child(
                div()
                    .font_family(crate::theme::mono_family())
                    .text_size(px(13.))
                    .child(format!("{:02}", col - self.workspace.deck_start() + 1)),
            );
        }

        // Format is secondary. It must never share a text-only face or the
        // Next marker. Leave the playing picture clear for the operator.
        if poster && !waiting && !is_active {
            let tag = if fx_kind.is_some() {
                Some((SharedString::from("FX"), Color::hex(0x99f1de)))
            } else if media_path.is_some() {
                let codec = slot.and_then(|s| self.gpu.media_info(s))
                    .map(|m| m.codec.as_str())
                    .or_else(|| slot.and_then(|s| s.media_codec.as_deref()))
                    .unwrap_or("MEDIA");
                Some((SharedString::from(codec.to_owned()), Color::hex(0xffd28c)))
            } else {
                None
            };
            if let Some((text, color)) = tag {
                thumb_box = thumb_box.child(
                    div().absolute().top(px(2.)).left(px(3.)).px(px(3.))
                        .max_w(px(room)).truncate().rounded(px(3.))
                        .bg(to_gpui_hsla_alpha(Color::hex(0x131313), 0.90))
                        .font_family(crate::theme::mono_family())
                        .line_height(px(14.)).text_size(crate::theme::compact_px(9.))
                        .font_weight(FontWeight::BOLD).text_color(to_gpui_rgb(color))
                        .child(text),
                );
            }
        }

        // Playhead 2px progress bar right above title strip when active
        if is_active {
            let head = self
                .workspace
                .clip_transport((layer_u16, col))
                .map_or(0., |t| t.head);
            thumb_box = thumb_box.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(caption_height))
                    .h(px(2.0))
                    .bg(to_gpui_rgb(Color::hex(0x0b0b0b)))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(head.clamp(0.0, 1.0)))
                            .bg(to_gpui_rgb(p.arena_teal_bright())),
                    ),
            );
        }

        let audition = is_selected && !cursor && !is_active && !manual && !parked && !empty;
        let footer_bg = if retry {
            p.arena_red()
        } else if is_active {
            p.arena_teal()
        } else if audition {
            p.arena_amber()
        } else if is_selected {
            p.arena_control_hover()
        } else {
            p.arena_clip_title()
        };
        let footer_fg = if retry {
            p.destructive_foreground
        } else if is_active || audition {
            p.arena_active_clip_text()
        } else {
            p.arena_text()
        };
        if waiting && poster {
            thumb_box = thumb_box.child(
                div().absolute().top(px(3.)).right(px(3.)).rounded(px(4.)).px(px(4.)).py(px(2.))
                    .bg(to_gpui_rgb(p.arena_amber())).text_color(to_gpui_rgb(p.arena_active_clip_text()))
                    .text_size(crate::theme::compact_px(11.)).font_weight(FontWeight::BOLD)
                    .child(self.tr(crate::msg::pad_cell::NEXT)),
            );
        }
        let edge = if let Some(mark) = mark {
            match mark {
                region::Mark::Source => p.arena_teal(),
                region::Mark::Anchor => p.arena_text(),
                region::Mark::Landing => p.arena_amber(),
                region::Mark::Placed => p.arena_teal_bright(),
            }
        } else if waiting {
            p.arena_amber()
        } else if retry {
            p.arena_red()
        } else if cursor {
            p.arena_teal_bright()
        } else if is_active {
            p.arena_teal()
        } else if is_selected {
            p.arena_amber()
        } else {
            p.arena_seam()
        };
        // Empty slots and live lyric pads don't display a caption. Avoid
        // constructing their label tree (and formatting clipped strings).
        let caption = || {
            let title_str = slot.map_or("", |sl| placement::pad_title(sl, self.locale));
            let mark = if !retry && is_active {
                Some("icons/play.svg")
            } else if waiting && !poster {
                Some("icons/clock.svg")
            } else if !retry && audition {
                Some("icons/eye.svg")
            } else {
                None
            };
            let font = f32::from(crate::theme::ui_px(if compact { 10.5 } else { 11.5 }));
            let label_space = cell_width - if mark.is_some() { 30. } else { 15. };
            let mut caption = h_flex()
                .items_center()
                .gap(px(3.))
                .w_full()
                .min_w_0()
                .overflow_hidden();
            if let Some(symbol) = mark {
                caption = caption.child(icon_svg(symbol, px(11.), footer_fg).flex_shrink_0());
            }
            caption.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(font))
                    .font_weight(if is_active || audition { FontWeight::BOLD } else { FontWeight::MEDIUM })
                    .text_color(to_gpui_rgb(footer_fg))
                    .child(layer_strip::pad_caption(title_str, label_space, font)),
            )
        };
        if live {
            // One uninterrupted launch target. No secondary action on stage.
            if live_label {
                thumb_box = thumb_box.child(
                    div()
                        .absolute()
                        .bottom_0().left_0().right_0()
                        .px(px(if compact { 3. } else { 5. }))
                        .h(px(footer)).flex().items_center()
                        .bg(to_gpui_hsla_alpha(footer_bg, if is_active || audition { 1. } else { 0.92 }))
                        .child(caption()),
                );
            }
            return thumb_box
                .h_full()
                .min_w_0()
                .rounded(px(6.))
                .border_1()
                .border_color(to_gpui_rgb(edge))
                .into_any_element();
        }
        // A menu, tutorial, MIDI learn or held program bus owns its own
        // feedback. Never promise an on-screen change in those states.
        let hints = !mapping && !waiting && !loading && !self.selecting()
            && has_media && !offline && !manual && !parked && !retry
            && self.command_surface.is_none() && !self.beginner_practice
            && !arena.blackout && !arena.freeze_hold && !arena.show_test_card
            && self.gpu.live_input_layer() != Some(layer_u16)
            && self.context_editable();
        if is_selected {
            thumb_box = thumb_box.children(self.pad_mark(
                pad_id, epoch, hints && !is_active && (cursor || audition), edge,
            ));
        }
        let effect = fx_kind.is_some();
        if hints && (compact || !poster) {
            let hint = if cue_only {
                self.tr(crate::msg::pad_cell::CLICK_PREVIEW)
            } else if effect {
                self.tr(crate::msg::pad_cell::CLICK_TRIGGER_FX)
            } else {
                self.tr(crate::msg::pad_cell::CLICK_LAUNCH)
            };
            thumb_box = thumb_box.tooltip(move |window, cx| Tooltip::new(hint).build(window, cx));
        }
        let title_strip = (!empty).then(|| {
            div()
                .id(("clip-ttl", pad_id))
                .relative().children(self.guide_pin(Spot::Name(layer_u16, col)))
                .w_full()
                .h(px(footer))
                .flex_shrink_0()
                .bg(to_gpui_rgb(footer_bg))
                .when(!is_active && !audition && !retry, |title| title
                    .hover(move |style| style.bg(to_gpui_rgb(p.arena_control_hover()))))
                .px(px(if compact { 3. } else { 5. }))
                .flex()
                .items_center()
                .cursor_pointer()
                .stage_control(press::Hit::Name(layer_u16, col), cx, move |this, ev, window, cx| {
                    if this.region_click((layer_u16, col), ev, window, cx) { return; }
                    if ev.click_count() > 1 { return; }
                    if this.maybe_arm_midi(MidiTarget::ClipTrigger(layer_u16 as usize, col as usize)) {
                        cx.notify();
                        return;
                    }
                    if this.midi_routing() == MidiRouting::Perform
                        && this.operator_preview(layer_u16, col) {
                        this.guide_action(Spot::Name(layer_u16, col));
                    }
                    this.focus_handle.focus(window);
                    cx.notify();
                })
                .when(hints, |title| {
                    let owner = cx.weak_entity();
                    let action = self.tr(crate::msg::pad_cell::CLICK_PREVIEW);
                    title.tooltip(move |window, cx| {
                        // Resolve the full localized name only on dwell, not for
                        // every visible cell on every video frame.
                        let name = owner.upgrade().and_then(|view| {
                            let desk = view.read(cx);
                            let slot = desk.workspace.clip_matrix.slot(layer_u16, col)?;
                            Some(hover_name(placement::pad_title(slot, desk.locale)))
                        }).unwrap_or_default();
                        Tooltip::element(move |_, _| {
                            v_flex().gap(px(2.)).max_w(px(340.))
                                .child(h_flex().items_center().gap(px(5.))
                                    .child(icon_svg("icons/eye.svg", px(13.), p.arena_amber_text()))
                                    .child(div().text_size(px(11.)).child(action)))
                                .child(div().text_size(px(12.)).child(name.clone()))
                        }).build(window, cx)
                    })
                })
                .child(caption())
        });

        let cell = v_flex()
            .id(("clip-cell", pad_id))
            .flex_1()
            .h_full()
            .min_w_0()
            .rounded(px(6.))
            .border_1()
            .border_color(to_gpui_rgb(edge))
            .when(mark.is_none() && !is_selected && !is_active && !retry, |cell| {
                cell.hover(move |s| s.border_color(to_gpui_rgb(p.arena_muted())))
            })
            .when(cursor || mark.is_some(), |cell| cell.border_2())
            .overflow_hidden()
            .relative()
            .child(thumb_box)
            .children(title_strip)
            .when(hints && !effect && !is_active && !audition, |cell| {
                self.track_hover_cell(cell, (layer_u16, col), cx)
            })
            .when(hints && poster, |cell| {
                let launch = if effect { self.tr(crate::msg::pad_cell::TRIGGER) } else { self.tr(crate::msg::pad_cell::LAUNCH) };
                cell.child(pad_affordance(
                    px(footer), effect, cue_only, launch, self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW),
                    self.motion_allowed().then_some(self.last_ui_paint),
                ))
            });

        if self.midi_routing() == MidiRouting::LearnOnly {
            // Right-click must not eject, replace or fire a pad while mapping.
            return cell.into_any_element();
        }
        let origin = slot.map(|s| (layer_u16, col, self.workspace.arena.project_generation, s.transport.media_epoch));
        let Some(origin) = origin else { return cell.into_any_element(); };
        if self.selecting() {
            let v_ctx = cx.entity();
            return cell.studio_menu(cx, move |menu, window, cx| {
                Self::clip_menu(menu, window, cx, &v_ctx, origin)
            }).into_any_element();
        }
        let cell = if empty {
            let is_fx = self.workspace.track_role(layer_u16) == Some(TrackRole::Effect);
            cell
                .when(self.can_drop_shelf_file(origin), |cell| {
                    cell.drag_over::<file_shelf::ShelfDrag>(move |style, _, _, _| {
                        style.border_2().border_color(to_gpui_rgb(p.arena_teal_bright()))
                            .bg(to_gpui_rgb(p.arena_control_hover()))
                    })
                    .on_drop::<file_shelf::ShelfDrag>(cx.listener(move |this, drag: &file_shelf::ShelfDrag, window, cx| {
                        cx.stop_propagation();
                        if window.is_window_active() {
                            this.focus_handle.focus(window);
                            this.drop_shelf_file(origin, drag, cx);
                        }
                    }))
                })
                .drag_over::<FxDrag>(move |style, _, _, _| {
                    let edge = if is_fx { p.arena_teal_bright() } else { p.arena_amber() };
                    style.border_2().border_color(to_gpui_rgb(edge))
                        .bg(to_gpui_rgb(p.arena_control_hover()))
                })
                .on_drop::<FxDrag>(cx.listener(move |this, drag: &FxDrag, window, cx| {
                    cx.stop_propagation();
                    if window.is_window_active() && drag.project == origin.2 {
                        this.place_browser_fx(origin, drag.kind, cx);
                        this.focus_handle.focus(window);
                    }
                }))
        } else {
            cell
        };
        let v_ctx = cx.entity();
        cell.studio_menu(cx, move |menu, window, cx| {
            Self::clip_menu(menu, window, cx, &v_ctx, origin)
        }).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_notice_keeps_the_action_whole_at_large_text_sizes() {
        let room = (960. - LAYER_STRIP_WIDTH_PX - STOP_COLUMN_PX) / VISIBLE_COLS as f32 - 12.;
        for em in [11., 12., 13.] {
            assert_eq!(notice_label("重试", "重试预监", room, em), ("重试预监", false));
            assert_eq!(notice_label("Retry", "Retry preview", room, em).0, "Retry");
            assert_eq!(notice_label("Offline", "Offline", room, em), ("Offline", false));
        }
        assert_eq!(notice_label("Retry", "Retry preview", 140., 13.), ("Retry preview", true));
    }

    #[test]
    fn narrow_mapping_keeps_channel_and_control_number_intact() {
        let binding = SharedString::from("CH16 CC127");
        assert_eq!(mapping_label(binding.clone(), 54., 11.), SharedString::from("CH16\nCC127"));
        assert_eq!(mapping_label(binding.clone(), 120., 11.), binding);
        assert_eq!(mapping_label("等待输入".into(), 54., 11.), SharedString::from("等待输入"));
    }

    #[test]
    fn pad_keys_preserve_the_absolute_column_and_layer() {
        for (layer, col) in [(0, 0), (0, u16::MAX), (1, 0), (u16::MAX, u16::MAX)] {
            let id = pad_id(layer, col);
            assert_eq!(((id >> 16) as u16, id as u16), (layer, col));
        }
    }

    #[test]
    fn hover_keeps_the_full_filename_and_whole_graphemes() {
        let name = format!("{}👩‍🎤e\u{301}舞台.mov", "A".repeat(35));
        let wrapped = hover_name(&name);
        assert!(wrapped.contains("\n👩‍🎤e\u{301}舞台.mov"));
        assert_eq!(wrapped.replace('\n', ""), name);
        assert_eq!(hover_name("海浪.mp4"), "海浪.mp4");
    }
}
