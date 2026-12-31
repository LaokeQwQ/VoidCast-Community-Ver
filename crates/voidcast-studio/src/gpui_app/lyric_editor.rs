//! A lyric pad is silent until played. Import and style changes only prepare Preview.
use super::*;
use crate::lyrics::{LyricBinding, LyricStyle, LyricVisual};
use crate::workspace::PictureSignals;
use std::cell::Cell;

#[derive(Default)]
pub(super) struct LyricEditor {
    generation: u64,
    importing: bool,
    // A browser click must never silently change a layer's role or import
    // to a location other than the empty pad the operator selected.
    proposal: Option<(Destination, PathBuf)>,
}

impl LyricEditor {
    pub(super) fn pending(&self) -> bool {
        self.importing || self.proposal.is_some()
    }

    pub(super) fn cancel_import(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.importing = false;
        self.proposal = None;
    }

    fn propose(&mut self, target: Destination, path: PathBuf) {
        self.cancel_import();
        self.proposal = Some((target, path));
    }

    fn begin(&mut self) -> u64 {
        self.cancel_import();
        self.importing = true;
        self.generation
    }

    fn finish(&mut self, ticket: u64) -> bool {
        if !self.importing || ticket != self.generation {
            return false;
        }
        self.importing = false;
        true
    }
}

fn track_name(layer: u16) -> String {
    match track_index_for_layer(usize::from(layer)) {
        Some(index) => format!("L{}", index + 1),
        None => "—".into(),
    }
}

// A file chooser can stay open over a deck change, slot replacement or project load.
// Never recompute a *different* free slot when its result arrives.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Destination {
    selection: MediaTarget,
    layer: u16,
    column: u16,
    role: TrackRole,
    epoch: u64,
}

impl Destination {
    fn proposed(ws: &StudioWorkspace, live_input: Option<u16>) -> Option<Self> {
        let selection = MediaTarget::current(ws)?;
        let deck = selection.deck..selection.deck + DECK_COLUMNS;
        let vacant = |layer: u16, column: u16| {
            if live_input == Some(layer) || !deck.contains(&column) {
                return None;
            }
            let slot = ws.clip_matrix.slot(layer, column)?;
            let role = ws.track_role(layer)?;
            if slot.has_media
                || slot.active
                || slot.persistent
                || slot.offline_path.is_some()
                || slot.lyrics.is_some()
                || slot.audio_input.is_some()
                || !slot.clip_effects.is_empty()
                || slot.media_path.is_some()
                || slot.effect_clip.is_some()
                || slot.shader_kind.is_some()
            {
                return None;
            }
            Some(Self {
                selection,
                layer,
                column,
                role,
                epoch: slot.transport.media_epoch,
            })
        };
        if let Some((l, c)) = ws.edit_pad().filter(|&(l, c)| ws.vacant_pad(l, c)) {
            return vacant(l, c).filter(|p| matches!(p.role,
                TrackRole::Lyrics | TrackRole::Overlay | TrackRole::Material));
        }
        let selected = selection
            .clip
            .filter(|&(layer, _)| usize::from(layer) == selection.layer)
            .and_then(|(layer, column)| vacant(layer, column));
        let mut candidates = selected.into_iter().chain(
            std::iter::once(selection.layer as u16)
                .chain(STAGE_LAYERS.into_iter().rev())
                .filter_map(|layer| deck.clone().find_map(|column| vacant(layer, column))),
        );
        candidates
            .find(|t| matches!(t.role, TrackRole::Lyrics | TrackRole::Overlay))
            .or_else(|| selected.filter(|t| t.role == TrackRole::Material))
            .or_else(|| {
                STAGE_LAYERS.into_iter().rev().find_map(|layer| {
                    deck.clone().find_map(|column| {
                        vacant(layer, column).filter(|t| t.role == TrackRole::Material)
                    })
                })
            })
    }

    /// The Sources button explicitly offers Material → Overlay. Do not
    /// change the role until a valid file has returned to the original pad.
    /// Overlay accepts every Material kind; no playing picture is parked.
    fn commit(
        self,
        ws: &mut StudioWorkspace,
        live_input: Option<u16>,
        pad: LyricVisual,
        label: &str,
    ) -> bool {
        if ws.arena.take_active || Self::proposed(ws, live_input) != Some(self) {
            return false;
        }
        let change = self.role == TrackRole::Material;
        let layer = usize::from(self.layer);
        if change && ws.set_track_role(layer, TrackRole::Overlay).is_err() {
            return false;
        }
        if ws
            .assign_slot_lyrics(self.layer, self.column, pad, label)
            .is_err()
        {
            if change {
                let _ = ws.set_track_role(layer, self.role);
            }
            return false;
        }
        true
    }

    fn label(self) -> String {
        format!(
            "{} · {:02}",
            track_name(self.layer),
            self.column % DECK_COLUMNS + 1
        )
    }
}

fn read_pad(path: &Path) -> Result<(LyricVisual, String), String> {
    let document = crate::lyrics::read_lrc(path)?;
    let title = document
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| path.file_stem().and_then(|s| s.to_str()))
        .unwrap_or("LRC");
    let label: String = title.chars().filter(|c| !c.is_control()).take(64).collect();
    let visual = LyricVisual::new(document);
    if !visual.valid() {
        return Err("没有可用的歌词行 / No usable lyrics".into());
    }
    Ok((
        visual,
        if label.trim().is_empty() {
            "LRC".into()
        } else {
            label
        },
    ))
}

#[derive(Clone, Copy)]
enum Preset {
    Subtitle,
    Focus,
    Glow,
}

impl Preset {
    fn style(self) -> LyricStyle {
        match self {
            Self::Subtitle => LyricStyle::default(),
            Self::Focus => LyricStyle {
                font_size_px: 108.,
                position: [0.5, 0.5],
                uppercase: true,
                outline_width_px: 5.,
                ..LyricStyle::default()
            },
            Self::Glow => LyricStyle {
                font_size_px: 80.,
                position: [0.5, 0.5],
                outline_width_px: 0.,
                shadow_color: [0.1, 0.95, 1., 0.95],
                shadow_blur_px: 24.,
                ..LyricStyle::default()
            },
        }
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Line(usize),
    Move(isize),
    Size(f32),
    Outline(f32),
    Tint([f32; 4]),
    Height(f32),
    Caps,
    Family(&'static str),
    Preset(Preset),
    DismissOn(Option<u16>),
}

impl Edit {
    fn apply(self, pad: &mut LyricVisual) {
        match self {
            Self::Line(index) => {
                pad.select_line(index);
                return;
            }
            Self::Move(step) => {
                let last = pad.document.lines.len().saturating_sub(1);
                pad.select_line(pad.selected_line.saturating_add_signed(step).min(last));
                return;
            }
            Self::Size(step) => pad.style.font_size_px += step,
            Self::Outline(width) => pad.style.outline_width_px = width,
            Self::Tint(color) => pad.style.color = color,
            Self::Height(y) => pad.style.position[1] = y,
            Self::Caps => pad.style.uppercase = !pad.style.uppercase,
            Self::Family(family) => pad.style.font_family = family.to_owned(),
            Self::Preset(preset) => pad.style = preset.style(),
            Self::DismissOn(layer) => {
                pad.binding = layer.map(|track_id| LyricBinding {
                    track_id,
                    clip_id: None,
                    clear_on_other_clip_on_track: true,
                });
            }
        }
        pad.style = pad.style.validated();
    }

    /// In-place style edits preserve the scene name, clip FX and GPU slot
    /// identity. Reassigning a pad here would clear those on every button tap.
    fn apply_to(self, ws: &mut StudioWorkspace, pad: PadKey) -> bool {
        if ws.mode != StudioMode::Authoring
            || !pad.current(ws)
            || pad.visible.is_some()
            || !matches!(
                ws.track_role(pad.layer),
                Some(TrackRole::Lyrics | TrackRole::Overlay)
            )
        {
            return false;
        }
        let Some(visual) = ws
            .clip_matrix
            .slot_mut(pad.layer, pad.column)
            .filter(|slot| !slot.persistent)
            .and_then(|slot| slot.lyrics.as_mut())
        else {
            return false;
        };
        if matches!(self, Self::Line(_) | Self::Move(_)) {
            let before = visual.selected_line;
            self.apply(visual);
            return visual.selected_line != before;
        }
        let previous = (visual.style.clone(), visual.binding);
        self.apply(visual);
        visual.style != previous.0 || visual.binding != previous.1
    }
}

#[derive(Clone, Copy)]
struct PadKey {
    layer: u16,
    column: u16,
    epoch: u64,
    visible: Option<usize>,
}

impl PadKey {
    fn current(self, ws: &StudioWorkspace) -> bool {
        let key = (self.layer, self.column);
        ws.arena.selected_clip == Some(key)
            && usize::from(self.layer) == ws.arena.selected_layer
            && (ws.deck_start()..ws.deck_start() + DECK_COLUMNS).contains(&self.column)
            && ws
                .clip_matrix
                .slot(self.layer, self.column)
                .is_some_and(|slot| {
                    slot.transport.media_epoch == self.epoch
                        && slot.active == self.visible.is_some()
                        && slot
                            .lyrics
                            .as_ref()
                            .is_some_and(|pad| pad.visible_line == self.visible)
                })
    }
}

// The editing desk can also have a physical output. Never infer visibility
// from the selected pad alone or from the state captured at render time.
#[derive(Clone, Copy, Default)]
struct LyricRoute {
    input: Option<u16>,
    outputs: bool,
    signals: PictureSignals,
}

impl LyricRoute {
    fn removes_picture(self, ws: &StudioWorkspace, pad: PadKey) -> bool {
        (self.outputs || ws.mode == StudioMode::OnAir)
            && ws.would_blank_clip(pad.layer, pad.column, self.signals)
    }
}

// Every click on the same rendered button advances its own expected cursor.
// A delayed click after an external hide, MIDI step or pad replacement is stale.
struct LyricTrigger(Cell<PadKey>);

impl LyricTrigger {
    fn press(&self, ws: &mut StudioWorkspace, route: LyricRoute) -> bool {
        let pad = self.0.get();
        if !pad.current(ws)
            || route.input == Some(pad.layer)
            || route.removes_picture(ws, pad)
            || ws.commit_preflighted_clip(pad.layer, pad.column).is_err()
        {
            return false;
        }
        let visible = ws
            .clip_matrix
            .slot(pad.layer, pad.column)
            .and_then(|slot| slot.lyrics.as_ref()?.visible_line);
        self.0.set(PadKey { visible, ..pad });
        true
    }
}

/// Use exactly the destination offered by the importer, including its explicit
/// “Material → Overlay” proposal. Merely opening a lesson never changes a role.
pub(super) fn lesson_target(ws: &StudioWorkspace, live_input: Option<u16>) -> Spot {
    let Some(target) = Destination::proposed(ws, live_input) else {
        return Spot::None;
    };
    if ws.edit_pad() == Some((target.layer, target.column)) {
        Spot::ImportLyrics
    } else {
        Spot::Empty(target.layer, target.column)
    }
}

impl VoidCastStudioView {
    fn lyric_target(&self) -> Option<Destination> {
        Destination::proposed(&self.workspace, self.gpu.live_input_layer())
    }

    fn lyric_action_allowed(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.show_action_allowed(false, cx) {
            return false;
        }
        let arena = &self.workspace.arena;
        if self.midi_routing() != MidiRouting::Perform
            || self.drawer.is_some()
            || arena.show_shortcuts
            || arena.take_active
        {
            self.flash(self.tr(crate::msg::lyric_editor::FINISH_TRANSITION_UNLOCK_STUDIO_FIRST));
            cx.notify();
            return false;
        }
        true
    }

    pub(super) fn import_lyric_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.lyric_editor.importing || !self.lyric_action_allowed(cx) {
            return;
        }
        let Some(target) = self.lyric_target() else {
            self.flash(self.tr(crate::msg::lyric_editor::NO_EMPTY_PAD_AVAILABLE_FREE_ONE));
            cx.notify();
            return;
        };
        if target.role == TrackRole::Material
            || target.selection.clip != Some((target.layer, target.column))
        {
            self.lyric_editor.propose(target, path);
            self.reveal_browser(ArenaBrowserTab::Sources);
            self.flash(self.tr(crate::msg::lyric_editor::CONFIRM_LYRIC_PAD_SOURCES_PROGRAM_UNCHANGED));
            cx.notify();
        } else {
            self.pick_lyrics(target, Some(path), cx);
        }
    }

    fn pick_lyrics(&mut self, target: Destination, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.lyric_editor.importing || !self.lyric_action_allowed(cx) {
            return;
        }
        if self.lyric_target() != Some(target) {
            self.flash(self.tr(crate::msg::lyric_editor::TARGET_CHANGED_CHOOSE_LYRIC_PAD_AGAIN));
            cx.notify();
            return;
        }
        let ticket = self.lyric_editor.begin();
        let rx = path.is_none().then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(self.tr(crate::msg::lyric_editor::CHOOSE_LYRICS_LRC).into()),
            })
        });
        cx.notify();
        cx.spawn(async move |view, cx| {
            let picked = match rx {
                None => Ok(path),
                Some(rx) => match rx.await {
                    Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                    Ok(Ok(None)) => Ok(None),
                    _ => Err("无法打开文件选择器 / File dialog unavailable".to_owned()),
                },
            };
            let result = match picked {
                Ok(Some(path)) => {
                    cx.background_executor()
                        .spawn(async move { read_pad(&path).map(Some) })
                        .await
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
            let _ = view.update(cx, |this, cx| {
                if !this.lyric_editor.finish(ticket) {
                    return;
                }
                cx.notify();
                if matches!(result, Ok(None)) || !this.lyric_action_allowed(cx) {
                    return;
                }
                match result {
                    Ok(Some((pad, label))) => {
                        if !crate::show_file::lyric_fits(&this.workspace, &pad) {
                            this.flash(this.tr(crate::msg::lyric_editor::LYRICS_EXCEED_1_MIB_SHOW_LIMIT));
                            return;
                        }
                        let (layer, column) = (target.layer, target.column);
                        if !target.commit(
                            &mut this.workspace,
                            this.gpu.live_input_layer(),
                            pad,
                            &label,
                        ) {
                            this.flash(this.tr(crate::msg::lyric_editor::TARGET_CHANGED_LOCKED_NO_LYRICS_IMPORTED));
                            return;
                        }
                        this.gpu.clear_slot_media(layer, column);
                        if !this.prefs.arrangement().visible[Panel::Clip as usize] {
                            this.customize(|a| a.visible[Panel::Clip as usize] = true);
                        }
                        this.show_guard.observe(&this.workspace, true);
                        this.flash(this.tr(crate::msg::lyric_editor::LYRICS_READY_SET_STYLE_THEN_PRESS));
                    }
                    Err(error) => this.flash(error),
                    Ok(None) => {}
                }
            });
        })
        .detach();
    }

    pub(super) fn render_lyric_sources(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let editor = &self.lyric_editor;
        let query = self.search_input.read(cx).value();
        if !editor.pending() && !self.coach.ready(Spot::ImportLyrics)
            && !"歌词视效 歌词层 叠加层 字幕 lrc lyric visual lyrics overlay subtitles"
                .contains(&query.trim().to_lowercase())
        {
            return div();
        }
        let mut panel = v_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(5.))
            .p(px(8.))
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()));
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(6.))
            .items_center()
            .justify_between()
            .child(
                self.heading(self.tr(crate::msg::lyric_editor::LYRIC_VISUAL))
                    .text_size(crate::theme::ui_px(12.)),
            );
        let ticket = editor.generation;
        if editor.pending() {
            row = row.child(
                self.keycap("lyrics-cancel", self.tr(crate::msg::shared::CANCEL), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.lyric_editor.generation == ticket {
                            this.lyric_editor.cancel_import();
                            cx.notify();
                        }
                    })),
            );
        }
        panel = panel.child(row);
        let note = if editor.importing {
            self.tr(crate::msg::lyric_editor::LOADING_LYRICS)
        } else if editor
            .proposal
            .as_ref()
            .is_some_and(|(target, _)| Some(*target) != self.lyric_target())
        {
            self.tr(crate::msg::lyric_editor::TARGET_CHANGED_CANCEL_CHOOSE_PAD_AGAIN)
        } else if let Some(target) = self.lyric_target() {
            if let Some((_, path)) = &editor.proposal {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                panel = panel.child(self.body_text(name).w_full().truncate());
            }
            let setup = target.role == TrackRole::Material;
            let label = if setup {
                format!(
                    "{} → {}",
                    self.tr(crate::msg::lyric_editor::OVERLAY_IMPORT),
                    target.label()
                )
            } else {
                format!("{} → {}", self.tr(crate::msg::shared::IMPORT_LRC), target.label())
            };
            panel = panel.child(
                self.keycap("lyrics-source", label, true)
                    .relative().children(self.guide_pin(Spot::ImportLyrics))
                    .w_full()
                    .text_size(crate::theme::ui_px(11.))
                    .px(px(8.))
                    .h(px(28.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.lyric_editor.generation != ticket {
                            return;
                        }
                        this.coach.pause();
                        let path = this.lyric_editor.proposal.take().map(|(_, path)| path);
                        this.pick_lyrics(target, path, cx);
                    })),
            );
            if setup {
                self.tr(crate::msg::lyric_editor::IMPORT_LRC_SWITCH_LAYER_OVERLAY_EXISTING)
            } else {
                self.tr(crate::msg::lyric_editor::IMPORT_PREVIEW_TAP_SHOW_TAP_AGAIN)
            }
        } else {
            self.tr(crate::msg::lyric_editor::FREE_LYRICS_OVERLAY_PAD_DECK)
        };
        panel.child(self.body_text(note).text_size(crate::theme::ui_px(11.)))
    }

    fn lyric_route(&self) -> LyricRoute {
        let outputs = self.has_outputs();
        LyricRoute {
            input: self.gpu.live_input_layer(),
            outputs,
            signals: if outputs || self.workspace.mode == StudioMode::OnAir {
                self.picture_signals()
            } else {
                PictureSignals::default()
            },
        }
    }

    fn lyric_picture_hint(&self) -> &'static str {
        self.tr(crate::msg::lyric_editor::PLAY_PICTURE_ANOTHER_LAYER_FIRST)
    }

    fn perform_lyrics(&mut self, trigger: &LyricTrigger, cx: &mut Context<Self>) {
        if !self.lyric_action_allowed(cx) {
            return;
        }
        let route = self.lyric_route();
        if !trigger.press(&mut self.workspace, route) {
            let pad = trigger.0.get();
            self.flash(if pad.current(&self.workspace) && route.removes_picture(&self.workspace, pad) {
                self.lyric_picture_hint()
            } else {
                self.tr(crate::msg::lyric_editor::LYRICS_LAYER_CHANGED_CHECK_SELECTED_PAD)
            });
        }
        cx.notify();
    }

    fn edit_lyrics(&mut self, pad: PadKey, edit: Edit, cx: &mut Context<Self>) {
        if !self.lyric_action_allowed(cx)
            || self.gpu.live_input_layer() == Some(pad.layer)
            || !edit.apply_to(&mut self.workspace, pad)
        {
            return;
        }
        // Scrubbing changes only the preview cursor. Don't serialize the show.
        if !matches!(edit, Edit::Line(_) | Edit::Move(_)) {
            self.show_guard.observe(&self.workspace, true);
        }
        cx.notify();
    }

    fn lyric_options(&self, pad: PadKey, visual: &LyricVisual, cx: &mut Context<Self>) -> Div {
        let style = &visual.style;
        let button = |id: &'static str, label: &'static str, selected: bool, edit: Edit| {
            self.keycap(id, label, selected)
                .h(px(24.))
                .px(px(5.))
                .text_size(crate::theme::ui_px(11.))
                .on_click(cx.listener(move |this, _, _, cx| this.edit_lyrics(pad, edit, cx)))
        };
        let row = || h_flex().w_full().items_center().flex_wrap().gap(px(4.));
        let caption = |label: &'static str| self.body_text(label).text_size(crate::theme::ui_px(11.)).w(px(42.));
        let index = visual.selected_line;
        let end = visual.document.lines.len().saturating_sub(1);
        let mut seek = row().child(caption(self.tr(crate::msg::lyric_editor::START)));
        for (id, label, edit, limit) in [
            ("lyrics-home", self.tr(crate::msg::lyric_editor::FIRST), Edit::Line(0), 0),
            ("lyrics-back", "−10", Edit::Move(-10), 0),
            ("lyrics-prev", "−1", Edit::Move(-1), 0),
            ("lyrics-next", "+1", Edit::Move(1), end),
            ("lyrics-jump", "+10", Edit::Move(10), end),
        ] {
            seek = seek.child(button(id, label, false, edit).opacity(if index == limit {
                0.4
            } else {
                1.
            }));
        }
        let size = row()
            .child(caption(self.tr(crate::msg::lyric_editor::SIZE)))
            .child(button("lyrics-small", "−", false, Edit::Size(-4.)))
            .child(
                div()
                    .w(px(38.))
                    .text_center()
                    .text_size(crate::theme::ui_px(12.))
                    .child(format!("{:.0}", style.font_size_px)),
            )
            .child(button("lyrics-large", "+", false, Edit::Size(4.)))
            .child(button("lyrics-caps", "ABC", style.uppercase, Edit::Caps));
        let mut color = row().child(caption(self.tr(crate::msg::lyric_editor::COLOR)));
        for (id, label, rgb) in [
            ("lyrics-snow", self.tr(crate::msg::lyric_editor::ICE), 0xffffffu32),
            ("lyrics-gold", self.tr(crate::msg::lyric_editor::GOLD), 0xffd568),
            ("lyrics-mint", self.tr(crate::msg::lyric_editor::MINT), 0x55ffdb),
            ("lyrics-pink", self.tr(crate::msg::lyric_editor::PINK), 0xff90cb),
        ] {
            let rgba = [
                (rgb >> 16) as f32 / 255.,
                ((rgb >> 8) & 255) as f32 / 255.,
                (rgb & 255) as f32 / 255.,
                1.,
            ];
            let mut swatch =
                button(id, label, false, Edit::Tint(rgba)).text_color(to_gpui_rgb(Color::hex(rgb)));
            if style.color == rgba {
                swatch = swatch.border_color(to_gpui_rgb(Color::hex(rgb)));
            }
            color = color.child(swatch);
        }
        let mut outline = row().child(caption(self.tr(crate::msg::lyric_editor::STROKE)));
        for (id, label, width) in [
            ("lyrics-none", self.tr(crate::msg::lyric_editor::OFF), 0.),
            ("lyrics-fine", self.tr(crate::msg::lyric_editor::THIN), 2.),
            ("lyrics-bold", self.tr(crate::msg::lyric_editor::BOLD), 5.),
        ] {
            outline = outline.child(button(
                id,
                label,
                style.outline_width_px == width,
                Edit::Outline(width),
            ));
        }
        let mut place = row().child(caption(self.tr(crate::msg::lyric_editor::PLACE)));
        for (id, label, y) in [
            ("lyrics-top", self.tr(crate::msg::lyric_editor::TOP), 0.18),
            ("lyrics-mid", self.tr(crate::msg::shared::MID), 0.5),
            ("lyrics-low", self.tr(crate::msg::lyric_editor::LOW), 0.82),
        ] {
            place = place.child(button(id, label, style.position[1] == y, Edit::Height(y)));
        }
        let mut presets = row().child(caption(self.tr(crate::msg::lyric_editor::LOOK)));
        for (id, label, preset) in [
            ("lyrics-reset", self.tr(crate::msg::lyric_editor::SUB), Preset::Subtitle),
            ("lyrics-focus", self.tr(crate::msg::lyric_editor::FOCUS), Preset::Focus),
            ("lyrics-glow", self.tr(crate::msg::lyric_editor::NEON), Preset::Glow),
        ] {
            presets = presets.child(button(
                id,
                label,
                *style == preset.style(),
                Edit::Preset(preset),
            ));
        }
        let mut family = row().child(caption(self.tr(crate::msg::lyric_editor::FONT)));
        for (id, label, name) in [
            ("lyrics-sans", self.tr(crate::msg::lyric_editor::SANS), "sans-serif"),
            ("lyrics-serif", self.tr(crate::msg::lyric_editor::SERIF), "serif"),
            ("lyrics-mono", self.tr(crate::msg::lyric_editor::MONO), "monospace"),
        ] {
            family = family.child(button(
                id,
                label,
                style.font_family == name,
                Edit::Family(name),
            ));
        }
        let mut links = row().child(button(
            "lyrics-unlink",
            self.tr(crate::msg::lyric_editor::LAYER),
            visual.binding.is_none(),
            Edit::DismissOn(None),
        ));
        for (id, layer) in ["lyrics-l1", "lyrics-l2", "lyrics-l3", "lyrics-l4"]
            .into_iter()
            .zip(STAGE_LAYERS)
        {
            if layer != pad.layer {
                let active = visual
                    .binding
                    .is_some_and(|b| b.track_id == layer && b.clear_on_other_clip_on_track);
                links = links.child(
                    self.keycap(id, track_name(layer), active)
                        .h(px(24.))
                        .px(px(7.))
                        .text_size(crate::theme::ui_px(11.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.edit_lyrics(pad, Edit::DismissOn(Some(layer)), cx)
                        })),
                );
            }
        }
        v_flex()
            .w_full()
            .gap(px(7.))
            .px(px(8.))
            .pt(px(2.))
            .pb(px(8.))
            .child(seek)
            .child(presets)
            .child(family)
            .child(size)
            .child(color)
            .child(outline)
            .when(
                self.workspace.arena.layer_strips[usize::from(pad.layer)].blend != BlendMode::Alpha,
                |panel| {
                    panel.child(
                        self.body_text(self.tr(crate::msg::lyric_editor::DARK_OUTLINES_SHADOWS_SET_LAYER_BLEND))
                        .text_size(crate::theme::ui_px(11.)),
                    )
                },
            )
            .child(place)
            .child(
                self.heading(self.tr(crate::msg::lyric_editor::HIDE_ANOTHER_CLIP))
                    .text_size(crate::theme::ui_px(12.))
                    .mt(px(4.)),
            )
            .child(links)
            .child(
                self.body_text(self.tr(crate::msg::lyric_editor::SAME_LAYER_ALWAYS_HIDES_LYRICS_ADD))
                .text_size(crate::theme::ui_px(11.)),
            )
    }

    pub(super) fn import_selected_lyric_pad(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.lyric_target().filter(|t| t.role == TrackRole::Lyrics
            && self.workspace.edit_pad() == Some((t.layer, t.column))) {
            if !self.lyric_editor.pending() && self.midi_routing() == MidiRouting::Perform {
                self.pick_lyrics(target, None, cx);
            }
        }
    }

    pub(super) fn render_empty_lyric_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let mut shell = v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .text_color(to_gpui_rgb(p.arena_text()))
            .child(arena_panel_header(
                self.tr(crate::msg::lyric_editor::LYRICS_LAYER),
                None,
                p,
            ));
        let target = self.lyric_target().filter(|t| {
            t.role == TrackRole::Lyrics && t.selection.clip == Some((t.layer, t.column))
        });
        let note = if self.lyric_editor.pending() {
            self.tr(crate::msg::lyric_editor::FINISH_CANCEL_IMPORT_SOURCES_FIRST)
        } else if let Some(target) = target {
            shell = shell.child(
                self.keycap(
                    "lyrics-empty-import",
                    format!("{} → {}", self.tr(crate::msg::shared::IMPORT_LRC), target.label()),
                    true,
                )
                .mx(px(8.))
                .my(px(5.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.lyric_editor.pending() {
                        this.pick_lyrics(target, None, cx);
                    }
                })),
            );
            self.tr(crate::msg::lyric_editor::STYLE_PREVIEW_THEN_TAP_PAD_SHOW)
        } else {
            self.tr(crate::msg::lyric_editor::SELECT_UNPINNED_PAD_DECK_WITHOUT_EFFECTS)
        };
        shell.child(
            div().flex_1().min_h_0().overflow_y_scrollbar().child(
                self.body_text(note)
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(crate::theme::ui_px(11.)),
            ),
        )
    }

    pub(super) fn render_lyric_inspector(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let ws = &self.workspace;
        let Some((slot, visual)) = ws
            .arena
            .selected_clip
            .and_then(|(l, c)| ws.clip_matrix.slot(l, c))
            .and_then(|slot| slot.lyrics.as_ref().map(|pad| (slot, pad)))
        else {
            return div();
        };
        let pad = PadKey {
            layer: slot.layer,
            column: slot.column,
            epoch: slot.transport.media_epoch,
            visible: visual.visible_line,
        };
        let live = pad.visible.is_some();
        let index = pad.visible.unwrap_or(visual.selected_line);
        let Some(line) = visual.document.lines.get(index) else {
            return div();
        };
        let count = visual.document.lines.len();
        let next = visual.document.lines.get(index + 1);
        let finish = live && next.is_none();
        let header = arena_panel_header(
            format!(
                "{} · {} · {}",
                self.tr(crate::msg::shared::LYRICS),
                track_name(pad.layer),
                slot.label
            ),
            Some(
                h_flex()
                    .items_center()
                    .gap(px(5.))
                    .child(self.duplicate_button(cx))
                    .flex_shrink_0()
                    .text_size(crate::theme::ui_px(10.))
                    .text_color(to_gpui_rgb(if live {
                        p.arena_amber()
                    } else {
                        p.arena_teal_bright()
                    }))
                    .child(format!(
                        "{}  {}/{count}",
                        if live {
                            self.tr(crate::msg::lyric_editor::LIVE)
                        } else {
                            self.tr(crate::msg::shared::PREVIEW_LYRIC_EDITOR)
                        },
                        index + 1,
                    ))
                    .into_any_element(),
            ),
            p,
        );
        let shell = v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .text_color(to_gpui_rgb(p.arena_text()))
            .border_r_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(header);
        let time = format!("{:02}:{:02}", line.at_ms / 60_000, line.at_ms / 1000 % 60);
        let info = v_flex()
            .w_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_well()))
            .gap(px(2.))
            .px(px(8.))
            .py(px(4.))
            .child(
                div()
                    .w_full()
                    .text_size(crate::theme::ui_px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(line.text.clone()),
            )
            .child(
                self.body_text(match next {
                    Some(line) => format!("{time}   {}  {}", self.tr(crate::msg::lyric_editor::NEXT), line.text),
                    None => format!("{time}   {}", self.tr(crate::msg::lyric_editor::FINAL_LINE)),
                })
                .w_full()
                .truncate()
                .text_size(crate::theme::ui_px(11.))
                .line_height(px(16.)),
            );
        let learning = self.midi_routing() == MidiRouting::LearnOnly;
        let blocked = if learning {
            Some(self.tr(crate::msg::lyric_editor::EXIT_MIDI_LEARN_TRIGGER_EDIT_LYRICS))
        } else if !pad.current(ws) {
            Some(self.tr(crate::msg::lyric_editor::RESELECT_LYRIC_PAD_DECK))
        } else if self.gpu.live_input_layer() == Some(pad.layer) {
            Some(self.tr(crate::msg::lyric_editor::LAYER_HAS_LIVE_VIDEO_INPUT))
        } else if !ws.can_trigger_clip(pad.layer, pad.column) {
            Some(self.tr(crate::msg::lyric_editor::SET_LAYER_LYRICS_OVERLAY))
        } else {
            None
        };
        // A held picture only prevents putting text on air, not previewing
        // another line or editing a style while the current picture plays.
        let hold = !live && blocked.is_none() && self.lyric_route().removes_picture(ws, pad);
        let can_play = blocked.is_none() && !hold;
        // Never move Hide under a rapid second tap on Show / Next / Finish.
        // Finish uses the matrix's end-of-document reset; Hide pauses in place.
        let trigger = LyricTrigger(Cell::new(pad));
        let play_label = if finish {
            self.tr(crate::msg::lyric_editor::FINISH)
        } else if live {
            self.tr(crate::msg::lyric_editor::NEXT_LINE)
        } else {
            self.tr(crate::msg::lyric_editor::SHOW)
        };
        let transport = h_flex()
            .w_full()
            .flex_shrink_0()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.))
            .child(
                self.keycap("lyrics-play", play_label, can_play)
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .when(!can_play, |b| b.opacity(0.45).cursor_default())
                    .when(can_play, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.perform_lyrics(&trigger, cx);
                        }))
                    }),
            )
            .child(
                self.keycap("lyrics-hide", self.tr(crate::msg::lyric_editor::HIDE), false)
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .when(!live || learning, |b| b.opacity(0.45).cursor_default())
                    .when_some(pad.visible.filter(|_| !learning), |b, index| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            if this.lyric_action_allowed(cx) && pad.current(&this.workspace) {
                                this.workspace
                                    .hide_lyric_pad(pad.layer, pad.column, pad.epoch, index);
                                cx.notify();
                            }
                        }))
                    }),
            );
        let locked = blocked.or_else(|| {
            if finish {
                Some(self.tr(crate::msg::lyric_editor::FINISH_RETURNS_LINE_ONE_HIDE_KEEPS))
            } else if live {
                Some(self.tr(crate::msg::lyric_editor::HIDE_KEEPS_PLACE_UNLOCKS_LINE_STYLE))
            } else if slot.persistent {
                Some(self.tr(crate::msg::lyric_editor::UNPIN_PAD_BEFORE_EDITING))
            } else {
                None
            }
        });
        let content = match locked {
            Some(note) => self.body_text(note).p(px(8.)).text_size(crate::theme::ui_px(11.)),
            None => self.lyric_options(pad, visual, cx),
        };
        // The desk can leave just 130px for Clip. Keep only the 20px header
        // and 40px transport fixed. Moving into Live must reveal the text even
        // if the operator had scrolled to the last style control in Preview.
        shell.child(transport).child(
            div()
                .id(SharedString::from(format!(
                    "lyric-content-{}-{live}",
                    pad.epoch
                )))
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(
                    div()
                        .id("lyric-clip-scroll")
                        .overflow_y_scrollbar()
                        .child(
                            v_flex()
                                .w_full()
                                .flex_shrink_0()
                                .child(info)
                                .when(hold, |panel| {
                                    panel.child(self.body_text(self.lyric_picture_hint()).p(px(8.)))
                                })
                                .child(content),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::parse_lrc;

    fn lines() -> LyricVisual {
        LyricVisual::new(parse_lrc("[00:01]A\n[00:02]B").unwrap())
    }

    #[test]
    fn cancelled_picker_cannot_finish_a_newer_import() {
        let mut editor = LyricEditor::default();
        let stale = editor.begin();
        editor.cancel_import();
        let current = editor.begin();
        assert!(!editor.finish(stale));
        assert!(editor.pending());
        assert!(editor.finish(current));
        assert!(!editor.pending());
        assert!(!editor.finish(current));
    }

    #[test]
    fn lyric_lesson_works_on_a_fresh_desk_without_retyping_or_loading_anything() {
        let mut ws = StudioWorkspace::new();
        let Spot::Empty(layer, col) = lesson_target(&ws, None) else {
            panic!("fresh demo needs a lyric destination");
        };
        let prior = ws.track_role(layer);
        let playing = ws.clip_matrix.active_slot_per_layer.clone();
        assert_eq!(prior, Some(TrackRole::Material));
        assert!(ws.select_empty_pad(layer, col));
        assert_eq!(lesson_target(&ws, None), Spot::ImportLyrics);
        assert_eq!(lesson_target(&ws, Some(layer)), Spot::None);
        assert_eq!(prior, ws.track_role(layer));
        assert!(ws.vacant_pad(layer, col));
        assert_eq!(playing, ws.clip_matrix.active_slot_per_layer);
    }

    #[test]
    fn suggested_pad_respects_track_role_deck_and_pending_selection() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(3, 8).unwrap();
        let setup = Destination::proposed(&ws, None).unwrap();
        assert_eq!(setup.role, TrackRole::Material);
        assert_eq!(setup.label(), "L3 · 09");
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        let target = Destination::proposed(&ws, None).unwrap();
        assert!(target != setup);
        assert_eq!((target.layer, target.column), (3, 8));
        assert!(Destination::proposed(&ws, Some(3)) != Some(target));
        ws.select_clip_for_preview(3, 9).unwrap();
        assert!(Destination::proposed(&ws, None) != Some(target));
        ws.select_clip_for_preview(3, 8).unwrap();
        ws.clip_matrix.slot_mut(3, 8).unwrap().transport.media_epoch += 1;
        assert!(Destination::proposed(&ws, None) != Some(target));
        ws.arena.active_deck = 1;
        assert!(Destination::proposed(&ws, None).unwrap().column >= DECK_COLUMNS);
        ws.mode = StudioMode::OnAir;
        assert!(Destination::proposed(&ws, None).is_none());
    }

    #[test]
    fn occupied_pinned_or_offline_pads_are_not_import_targets() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        ws.select_clip_for_preview(3, 8).unwrap();
        ws.clip_matrix.slot_mut(3, 8).unwrap().persistent = true;
        assert_ne!(Destination::proposed(&ws, None).unwrap().column, 8);
        let slot = ws.clip_matrix.slot_mut(3, 8).unwrap();
        slot.persistent = false;
        slot.offline_path = Some("missing".into());
        assert_ne!(Destination::proposed(&ws, None).unwrap().column, 8);
        ws.select_clip_for_preview(3, 0).unwrap();
        let target = Destination::proposed(&ws, None).unwrap();
        assert!(
            !ws.clip_matrix
                .slot(target.layer, target.column)
                .unwrap()
                .has_media
        );
    }

    #[test]
    fn edits_keep_preview_off_program_and_map_sparse_layer_ids() {
        let mut visual = lines();
        Edit::Line(1).apply(&mut visual);
        Edit::Size(1000.).apply(&mut visual);
        Edit::DismissOn(Some(3)).apply(&mut visual);
        assert_eq!(visual.style.font_size_px, 512.);
        assert!(visual.valid());
        Edit::Preset(Preset::Subtitle).apply(&mut visual);
        assert_eq!(visual.selected_line, 1);
        assert_eq!(visual.visible_line, None);
        assert_eq!(visual.binding.unwrap().track_id, 3);
        assert_eq!(track_name(3), "L3");
        assert_eq!(track_name(4), "L4");
        assert_eq!(visual.trigger_manual(), Some("B"));
        assert!(visual.trigger_manual().is_none());
    }

    #[test]
    fn import_changes_role_only_on_a_successful_confirmed_commit() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(3, 0).unwrap();
        ws.select_clip_for_preview(3, 8).unwrap();
        let target = Destination::proposed(&ws, None).unwrap();
        let mut editor = LyricEditor::default();
        editor.propose(target, "choice.lrc".into());
        assert!(editor.pending());
        editor.cancel_import();
        assert!(!editor.pending());
        assert!(!target.commit(&mut ws, Some(3), lines(), "Rows"));
        assert!(!target.commit(&mut ws, None, lines(), " "));
        assert_eq!(ws.track_role(3), Some(TrackRole::Material));
        assert!(!ws.clip_matrix.slot(3, 8).unwrap().has_media);
        ws.select_clip_for_preview(3, 9).unwrap();
        assert!(!target.commit(&mut ws, None, lines(), "Rows"));
        assert_eq!(ws.track_role(3), Some(TrackRole::Material));
        ws.select_clip_for_preview(3, 8).unwrap();
        assert!(target.commit(&mut ws, None, lines(), "Rows"));
        assert_eq!(ws.track_role(3), Some(TrackRole::Overlay));
        assert!(ws.clip_matrix.slot(3, 0).unwrap().active);
        let pad = ws.clip_matrix.slot(3, 8).unwrap();
        assert!(!pad.active);
        assert!(pad.lyrics.as_ref().unwrap().current_text().is_none());
    }

    #[test]
    fn style_edits_keep_scene_name_clip_effects_binding_and_cursor() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        ws.assign_slot_lyrics(3, 8, lines(), "Rows").unwrap();
        ws.arena.column_names[8] = Some("Keep this".into());
        let slot = ws.clip_matrix.slot_mut(3, 8).unwrap();
        slot.clip_effects.push(crate::fx::new_slot(0).unwrap());
        let key = PadKey {
            layer: 3,
            column: 8,
            epoch: slot.transport.media_epoch,
            visible: None,
        };
        assert!(Edit::Line(1).apply_to(&mut ws, key));
        assert!(Edit::DismissOn(Some(4)).apply_to(&mut ws, key));
        for preset in [Preset::Glow, Preset::Focus, Preset::Subtitle] {
            assert!(Edit::Preset(preset).apply_to(&mut ws, key));
            let slot = ws.clip_matrix.slot(3, 8).unwrap();
            let visual = slot.lyrics.as_ref().unwrap();
            assert!(visual.valid());
            assert_eq!(visual.visible_line, None);
            assert_eq!(visual.selected_line, 1);
            assert_eq!(visual.binding.unwrap().track_id, 4);
            assert_eq!(visual.style, preset.style());
            assert_eq!(slot.transport.media_epoch, key.epoch);
            assert_eq!(slot.clip_effects.len(), 1);
            assert_eq!(ws.arena.column_names[8].as_deref(), Some("Keep this"));
        }
        ws.toggle_slot_persistent(3, 8).unwrap();
        assert!(!Edit::Size(4.).apply_to(&mut ws, key));
        ws.toggle_slot_persistent(3, 8).unwrap();
        assert!(Edit::Family("serif").apply_to(&mut ws, key));
        ws.trigger_clip_live(3, 8).unwrap();
        assert!(!Edit::Preset(Preset::Glow).apply_to(&mut ws, key));
    }

    fn prepared_pad() -> (StudioWorkspace, PadKey) {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        ws.assign_slot_lyrics(3, 8, lines(), "Rows").unwrap();
        let pad = PadKey {
            layer: 3,
            column: 8,
            epoch: ws.clip_matrix.slot(3, 8).unwrap().transport.media_epoch,
            visible: None,
        };
        (ws, pad)
    }

    fn cursor(ws: &StudioWorkspace) -> (Option<usize>, usize) {
        let visual = ws.clip_matrix.slot(3, 8).unwrap().lyrics.as_ref().unwrap();
        (visual.visible_line, visual.selected_line)
    }

    #[test]
    fn armed_lyric_button_rechecks_the_last_picture_even_on_an_unlocked_desk() {
        let (mut ws, key) = prepared_pad();
        ws.arena.layer_strips[3].bus = crate::workspace::CrossfaderBus::None;
        ws.arena.layer_strips[0].bus = crate::workspace::CrossfaderBus::None;
        ws.trigger_clip_live(3, 0).unwrap();
        ws.select_clip_for_preview(3, 8).unwrap();
        let trigger = LyricTrigger(Cell::new(key));
        let sent = LyricRoute { outputs: true, ..Default::default() };
        assert!(!trigger.press(&mut ws, sent));
        assert_eq!(cursor(&ws), (None, 0));
        assert_eq!(ws.running_slot(3).unwrap().column, 0);

        let mut offscreen = ws.clone();
        assert!(trigger.press(&mut offscreen, LyricRoute::default()));
        assert_eq!(cursor(&offscreen), (Some(0), 0));

        let trigger = LyricTrigger(Cell::new(key));
        ws.enter_on_air().unwrap();
        assert!(!trigger.press(&mut ws, LyricRoute::default()));
        let mut capture = LyricRoute {
            input: Some(0),
            signals: PictureSignals::observe(&ws, Some(0), [false, false, true, false]),
            ..Default::default()
        };
        assert!(!trigger.press(&mut ws, capture));
        capture.signals = PictureSignals::observe(&ws, Some(0), [true, false, true, false]);
        assert!(trigger.press(&mut ws, capture));
        assert_eq!(cursor(&ws), (Some(0), 0));
        assert!(trigger.press(&mut ws, sent));
        assert_eq!(cursor(&ws), (Some(1), 1));
    }

    #[test]
    fn one_rendered_trigger_handles_rapid_show_step_finish_and_replay() {
        let (mut ws, key) = prepared_pad();
        let trigger = LyricTrigger(Cell::new(key));
        for expected in [(Some(0), 0), (Some(1), 1), (None, 0), (Some(0), 0)] {
            assert!(trigger.press(&mut ws, LyricRoute::default()));
            assert_eq!(cursor(&ws), expected);
        }
        assert!(!Edit::Move(1).apply_to(&mut ws, key));
        assert_eq!(cursor(&ws), (Some(0), 0));
    }

    #[test]
    fn hide_keeps_the_row_but_a_queued_next_must_not_reopen_it() {
        let (mut ws, key) = prepared_pad();
        let trigger = LyricTrigger(Cell::new(key));
        assert!(trigger.press(&mut ws, LyricRoute::default()));
        assert!(trigger.press(&mut ws, LyricRoute::default()));
        assert!(ws.hide_lyric_pad(3, 8, key.epoch, 1));
        assert!(!trigger.press(&mut ws, LyricRoute::default()));
        assert_eq!(cursor(&ws), (None, 1));
        let resumed = LyricTrigger(Cell::new(key));
        assert!(resumed.press(&mut ws, LyricRoute::default()));
        assert_eq!(cursor(&ws), (Some(1), 1));
        assert!(resumed.press(&mut ws, LyricRoute::default()));
        assert_eq!(cursor(&ws), (None, 0));
    }

    #[test]
    fn queued_press_never_overrides_a_device_midi_step_or_replacement() {
        let (mut ws, key) = prepared_pad();
        let trigger = LyricTrigger(Cell::new(key));
        assert!(!trigger.press(&mut ws, LyricRoute { input: Some(3), ..Default::default() }));
        assert_eq!(cursor(&ws), (None, 0));
        ws.trigger_clip_live(3, 8).unwrap();
        assert!(!trigger.press(&mut ws, LyricRoute::default()));
        assert_eq!(cursor(&ws), (Some(0), 0));
        ws.eject_arena_layer(3);
        ws.assign_slot_lyrics(3, 8, lines(), "New").unwrap();
        assert!(!trigger.press(&mut ws, LyricRoute::default()));
        assert_eq!(cursor(&ws), (None, 0));
    }

    #[test]
    fn rapid_relative_seek_uses_the_current_cursor_and_stays_in_preview() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        let visual = LyricVisual::new(parse_lrc("[00:01]A\n[00:02]B\n[00:03]C").unwrap());
        ws.assign_slot_lyrics(3, 8, visual, "Rows").unwrap();
        let key = PadKey {
            layer: 3,
            column: 8,
            epoch: ws.clip_matrix.slot(3, 8).unwrap().transport.media_epoch,
            visible: None,
        };
        let next = Edit::Move(1);
        assert!(next.apply_to(&mut ws, key));
        assert!(next.apply_to(&mut ws, key));
        assert!(!next.apply_to(&mut ws, key));
        assert_eq!(cursor(&ws), (None, 2));
        assert!(Edit::Move(-10).apply_to(&mut ws, key));
        assert_eq!(cursor(&ws), (None, 0));
    }

    #[test]
    fn stale_hide_cannot_target_another_visible_line() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(3, TrackRole::Overlay).unwrap();
        ws.assign_slot_lyrics(3, 8, lines(), "Labels").unwrap();
        let mut key = PadKey {
            layer: 3,
            column: 8,
            epoch: ws.clip_matrix.slot(3, 8).unwrap().transport.media_epoch,
            visible: None,
        };
        assert!(key.current(&ws));
        ws.trigger_clip_live(3, 8).unwrap();
        assert!(!key.current(&ws));
        key.visible = Some(0);
        assert!(key.current(&ws));
        ws.trigger_clip_live(3, 8).unwrap();
        assert!(!key.current(&ws));
    }
}
