//! Same effect library for racks, momentary drum keys and latched FX cells.
//! A drop is configuration, not a performance event. It must not fire a pad.
use super::*;
use crate::real_midi::DRUM_PADS;
use gpui_component::menu::PopupMenu;
use pad_actions::Origin;

mod library;
mod sample;
mod tile;
mod trial;

#[derive(Default)]
pub(super) struct Browser {
    group: Group,
    trial: Option<trial::Trial>,
    pub(super) bank: bool,
    pub(super) presets: bool,
    pub(super) open: Option<(fx_history::Key, Option<u8>)>,
}

use crate::fx::Group;

impl Group {
    fn ids(self, query: &str) -> impl Iterator<Item = u8> + '_ {
        let query = query.trim().to_lowercase();
        crate::fx::ORDER.into_iter().filter(move |&id| {
            (self == Self::All || Self::of(id) == self)
                && (query.is_empty() || crate::fx::matches_terms(usize::from(id), &query))
        })
    }
}

pub(super) struct DragLabel {
    pub(super) label: &'static str,
    pub(super) p: StudioPalette,
}
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(5.))
            .rounded(px(6.))
            .bg(to_gpui_rgb(self.p.arena_teal()))
            .text_color(to_gpui_rgb(self.p.arena_active_clip_text()))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(12.))
            .child(self.label)
    }
}

fn slot_origin(ws: &StudioWorkspace, layer: u16, col: u16) -> Option<Origin> {
    let slot = ws.clip_matrix.slot(layer, col)?;
    Some((
        layer,
        col,
        ws.arena.project_generation,
        slot.transport.media_epoch,
    ))
}

// Keep the user's selected pad (the inspector) independent of where the
// next click will land. Never fall back to toggling the program rack if the
// layer fills up, if a file arrives, or if the operator switches decks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Placement {
    anchor: Origin,
    destination: Option<Origin>,
}

fn placement(ws: &StudioWorkspace) -> Option<Placement> {
    let (l, c) = ws.edit_pad()?;
    if ws.track_role(l) != Some(TrackRole::Effect) {
        return None;
    }
    let first = ws.deck_start();
    let destination = (c..first + DECK_COLUMNS)
        .chain(first..c)
        .find(|&col| ws.vacant_pad(l, col))
        .and_then(|col| slot_origin(ws, l, col));
    Some(Placement {
        anchor: slot_origin(ws, l, c)?,
        destination,
    })
}

fn next_fx_pad(ws: &StudioWorkspace) -> Option<Origin> {
    let effect_layer = |l| ws.track_role(l) == Some(TrackRole::Effect);
    if let Some(cursor) = placement(ws) {
        return cursor.destination;
    }
    let first = ws.deck_start();
    let selected = ws.arena.selected_layer as u16;
    std::iter::once(selected)
        .chain(STAGE_LAYERS.into_iter().filter(|&l| l != selected))
        .filter(|&l| effect_layer(l))
        .find_map(|l| {
            (first..first + DECK_COLUMNS)
                .find(|&c| ws.vacant_pad(l, c))
                .and_then(|c| slot_origin(ws, l, c))
        })
}

fn put_fx_pad(ws: &mut StudioWorkspace, origin: Origin, kind: u8) -> bool {
    let (layer, col, ..) = origin;
    if !pad_actions::current(ws, origin)
        || usize::from(kind) >= crate::fx::COUNT
        || ws.track_role(layer) != Some(TrackRole::Effect)
        || !ws.vacant_pad(layer, col)
    {
        return false;
    }
    let old = (ws.arena.selected_layer, ws.arena.edit_pad);
    if !ws.select_empty_pad(layer, col)
        || ws
            .place_effect_pad(layer, col, EffectClipKind::Rack(kind))
            .is_err()
    {
        (ws.arena.selected_layer, ws.arena.edit_pad) = old;
        return false;
    }
    true
}

fn position((l, c, ..): Origin) -> String {
    format!(
        "L{} · {:02}",
        1 + track_index_for_layer(usize::from(l)).unwrap_or(0),
        c % DECK_COLUMNS + 1
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UseFx {
    Toggle,
    Enable,
    Remove,
    Inspect,
}

impl VoidCastStudioView {
    pub(super) fn place_browser_fx(&mut self, origin: Origin, kind: u8, cx: &mut Context<Self>) {
        if self.guard_fx_name(cx)
            || !self.pad_grid_ready(origin)
            || !self.show_action_allowed(false, cx)
        {
            return;
        }
        if put_fx_pad(&mut self.workspace, origin, kind) {
            self.gpu.clear_slot_media(origin.0, origin.1);
            self.gpu.queue_poster(&self.workspace, (origin.0, origin.1));
            self.beginner_tools_for = None;
            self.flash(format!(
                "{}  ·  {}",
                position(origin),
                self.fx_short_title(kind)
            ));
        } else {
            self.flash(self.tr(crate::msg::effects::DROP_EMPTY_FX_LAYER_PAD));
        }
        cx.notify();
    }

    fn fx_short_title(&self, kind: u8) -> &'static str {
        let Some(&(name, ..)) = self.desk_copy().browser_effects.get(usize::from(kind)) else {
            return "FX";
        };
        if self.prefs.english {
            name
        } else {
            name.split_whitespace().next().unwrap_or(name)
        }
    }

    fn use_fx(
        &mut self,
        scope: FxScope,
        key: fx_history::Key,
        kind: u8,
        action: UseFx,
        cx: &mut Context<Self>,
    ) {
        if self.guard_fx_name(cx) {
            return;
        }
        let Some(&(name, cat, ..)) = self.desk_copy().browser_effects.get(usize::from(kind)) else {
            return;
        };
        if !key.matches(scope, &self.workspace)
            || self.workspace.mode != StudioMode::Authoring
            || self.midi_routing() != MidiRouting::Perform
            || self.show_guard.reviewing()
            || self.preflight.is_some()
            || self.drawer.is_some()
            || self.pad_editor_open()
            || self.emergency_cut_latched
        {
            self.flash(self.tr(crate::msg::effects::FX_TARGET_CHANGED_LOCKED));
            cx.notify();
            return;
        }
        if action != UseFx::Inspect
            && scope.resolve(&self.workspace) == Some(FxTarget::Preview)
            && (self.workspace.arena.audition.next_beat || self.workspace.arena.audition.compare)
        {
            self.flash(self.tr(crate::msg::effects::CANCEL_QUEUED_SWITCH_EXIT_COMPARISON_BEFORE));
            cx.notify();
            return;
        }
        let existing = scope
            .resolve(&self.workspace)
            .and_then(|t| t.rack(&self.workspace))
            .and_then(|r| r.iter().find(|slot| slot.kind_id == kind))
            .map(|slot| !slot.bypassed);
        let old_scope = self.fx_scope;
        self.fx_scope = scope;
        let ok = match action {
            UseFx::Enable if existing == Some(true) => true,
            UseFx::Inspect => existing.is_some(),
            UseFx::Remove => existing.is_some() && self.edit_fx(key, kind, FxEdit::Remove),
            _ => self.edit_fx(key, kind, FxEdit::Browse(name, cat)),
        };
        if ok {
            if !matches!(action, UseFx::Inspect)
                && !(action == UseFx::Enable && existing == Some(true))
            {
                self.fx_browser.trial = None;
            }
            self.workspace.arena.inspector_tab = ArenaInspectorTab::Effects;
            self.workspace.arena.sec_fx = true;
            self.perform_inspector = true;
            self.beginner_tools_for = MediaTarget::current(&self.workspace);
            self.fx_browser.presets = false;
            self.fx_browser.open = if action == UseFx::Remove {
                None
            } else {
                Some((key, Some(kind)))
            };
        } else {
            self.fx_scope = old_scope;
            self.flash(self.tr(crate::msg::effects::FX_TARGET_CHANGED_LOCKED));
        }
        cx.notify();
    }

    // Menu callbacks are bound to original callers and epochs. No stale menu
    // can touch the new show or redirect an edit to a different selected clip.
    pub(super) fn fx_menu(
        mut menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
        view: &Entity<Self>,
        kind: u8,
    ) -> PopupMenu {
        let desk = view.read(cx);
        let ws = &desk.workspace;
        let english = desk.prefs.english;
        let project = ws.arena.project_generation;
        let p = desk.theme.palette;
        let group = if kind == crate::fx::ids::BEAT_STROBE {
            desk.tr(crate::msg::shared::MANUAL)
        } else {
            Group::of(kind).name(english)
        };
        menu = context_ui::panel(menu, p, desk.fx_short_title(kind), group);
        if desk.fx_name_pending() {
            let owner = view.downgrade();
            let label = desk.tr(crate::msg::effects::RETURN_PRESET_NAME);
            return menu.item(context_ui::action(p, "icons/eye.svg", label, "").on_click(
                move |_, window, cx| {
                    let _ = owner.update(cx, |this, cx| {
                        this.resume_fx_name(window, cx);
                    });
                },
            ));
        }
        if kind != crate::fx::ids::BEAT_STROBE
            && desk.fx_scope == FxScope::Composition
            && placement(ws).is_none()
            && !ws.arena.take_active
            && !ws.arena.freeze_hold
            && !ws.arena.show_test_card
            && !ws.arena.audition.next_beat
            && !ws.arena.audition.compare
            && !ws.edited_rack().iter().any(|slot| slot.kind_id == kind)
        {
            let previous = desk.fx_browser.try_kind(ws);
            if previous.is_some() || ws.arena.audition.draft.is_none() {
                let key = fx_history::Key::new(
                    if previous.is_some() {
                        FxTarget::Preview
                    } else {
                        FxTarget::Program
                    },
                    ws,
                );
                let owner = view.downgrade();
                let label = if previous.is_some() {
                    desk.tr(crate::msg::effects::REPLACE_TRIAL_EFFECT)
                } else {
                    desk.tr(crate::msg::effects::TRY_PREVIEW)
                };
                menu = menu
                    .item(context_ui::action(p, "icons/eye.svg", label, "").on_click(
                        move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if window.is_window_active()
                                    && this.fx_browser.try_kind(&this.workspace) == previous
                                {
                                    this.focus_handle.focus(window);
                                    this.try_browser_fx(key, kind, cx);
                                }
                            });
                        },
                    ))
                    .separator();
            }
        }
        let mut remove = None;
        if let Some(target) = desk.fx_scope.resolve(ws) {
            let scope = desk.fx_scope;
            let key = fx_history::Key::new(target, ws);
            if let Some(active) = target
                .rack(ws)
                .and_then(|r| r.iter().find(|s| s.kind_id == kind))
            {
                let toggle = if active.bypassed {
                    desk.tr(crate::msg::shared::ENABLE)
                } else {
                    desk.tr(crate::msg::shared::BYPASS)
                };
                let hint = match target {
                    FxTarget::Preview => desk.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW),
                    FxTarget::Program => desk.tr(crate::msg::effects::MASTER),
                    FxTarget::Layer(_) => desk.tr(crate::msg::effects::LAYER),
                    FxTarget::Clip { .. } => desk.tr(crate::msg::effects::CLIP),
                };
                let expected = active.clone();
                for (item, action) in [
                    (
                        context_ui::action(
                            p,
                            "icons/sliders.svg",
                            desk.tr(crate::msg::effects::EDIT_CONTROLS),
                            hint,
                        ),
                        UseFx::Inspect,
                    ),
                    (
                        context_ui::action(p, "icons/power.svg", toggle, ""),
                        UseFx::Toggle,
                    ),
                    (
                        context_ui::danger(
                            p,
                            "icons/trash.svg",
                            desk.tr(crate::msg::effects::REMOVE_EFFECT),
                            hint,
                        ),
                        UseFx::Remove,
                    ),
                ] {
                    let weak = view.downgrade();
                    let expected = expected.clone();
                    let command = item.on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            let unchanged = target
                                .rack(&this.workspace)
                                .is_some_and(|rack| rack.contains(&expected));
                            if !unchanged || !this.context_editable() || this.fx_scope != scope {
                                return;
                            }
                            this.focus_handle.focus(window);
                            this.use_fx(scope, key, kind, action, cx);
                        });
                    });
                    if action == UseFx::Remove {
                        remove = Some(command);
                    } else {
                        menu = menu.item(command);
                    }
                }
                menu = Self::rack_commands(menu, view, key, kind, window, cx).separator();
            }
        }
        let desk = view.read(cx);
        let pads: Vec<_> = DRUM_PADS
            .iter()
            .enumerate()
            .map(|(i, pad)| {
                let bound = desk.bound_drum_effect(i);
                let name = bound
                    .map(|id| desk.fx_short_title(id))
                    .unwrap_or_else(|| pad.label(english));
                (i, name, pad.key, bound)
            })
            .collect();
        let bank = view.downgrade();
        menu = menu.submenu_with_icon(
            Some(context_ui::icon("icons/grid.svg")),
            desk.tr(crate::msg::effects::ASSIGN_DRUM_PAD),
            window,
            cx,
            move |mut menu, _, _| {
                for (i, label, key, bound) in &pads {
                    let (index, previous) = (*i, *bound);
                    let weak = bank.clone();
                    if index == 4 {
                        menu = menu.separator();
                    }
                    menu = menu.item(
                        context_ui::action(p, "icons/zap.svg", *label, *key)
                            .checked(previous == Some(kind))
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    if this.context_editable()
                                        && this.workspace.arena.project_generation == project
                                        && this.bound_drum_effect(index) == previous
                                    {
                                        this.focus_handle.focus(window);
                                        this.bind_drum_effect(index, Some(kind), cx);
                                    }
                                });
                            }),
                    );
                }
                menu.min_w(px(184.)).check_side(gpui_component::Side::Right)
            },
        );
        let desk = view.read(cx);
        let ws = &desk.workspace;
        let pad = next_fx_pad(ws);
        let label = desk.tr(crate::msg::effects::PLACE_FX_LAYER);
        let hint = pad
            .map(position)
            .unwrap_or_else(|| desk.tr(crate::msg::effects::FULL).to_owned());
        let weak = view.downgrade();
        menu = menu
            .item(
                context_ui::action(p, "icons/sparkles.svg", label, hint)
                    .disabled(pad.is_none())
                    .on_click(move |_, window, cx| {
                        if let Some(origin) = pad {
                            let _ = weak.update(cx, |this, cx| {
                                if window.is_window_active()
                                    && this.context_editable()
                                    && next_fx_pad(&this.workspace) == Some(origin)
                                {
                                    this.focus_handle.focus(window);
                                    this.place_browser_fx(origin, kind, cx);
                                }
                            });
                        }
                    }),
            )
            .separator();
        for (scope, path, mut label) in [
            (
                FxScope::Clip,
                "icons/film.svg",
                desk.tr(crate::msg::effects::ADD_CLIP),
            ),
            (
                FxScope::Layer,
                "icons/layers.svg",
                desk.tr(crate::msg::effects::ADD_LAYER),
            ),
            (
                FxScope::Composition,
                "icons/monitor.svg",
                desk.tr(crate::msg::effects::ADD_PROGRAM),
            ),
        ] {
            let target = scope.resolve(ws);
            if target == Some(FxTarget::Preview) {
                label = desk.tr(crate::msg::effects::ADD_PREVIEW);
            }
            let key = target.map(|t| fx_history::Key::new(t, ws));
            let expected = target
                .and_then(|t| t.rack(ws))
                .and_then(|rack| rack.iter().find(|fx| fx.kind_id == kind))
                .cloned();
            let here = expected.as_ref().is_some_and(|fx| !fx.bypassed);
            let hint = match target {
                Some(FxTarget::Clip { layer, column, .. }) => position((layer, column, 0, 0)),
                Some(FxTarget::Layer(layer)) => format!("L{}", layer + 1),
                None => desk.tr(crate::msg::effects::NO_TARGET).to_owned(),
                _ => String::new(),
            };
            let weak = view.downgrade();
            menu = menu.item(
                context_ui::action(p, path, label, hint)
                    .checked(here)
                    .disabled(key.is_none())
                    .on_click(move |_, window, cx| {
                        if let Some(key) = key {
                            let _ = weak.update(cx, |this, cx| {
                                this.focus_handle.focus(window);
                                let unchanged = target
                                    .and_then(|t| t.rack(&this.workspace))
                                    .and_then(|r| r.iter().find(|fx| fx.kind_id == kind))
                                    == expected.as_ref();
                                if window.is_window_active() && unchanged && this.context_editable()
                                {
                                    this.use_fx(scope, key, kind, UseFx::Enable, cx);
                                }
                            });
                        }
                    }),
            );
        }
        if let Some(item) = remove {
            menu = menu.separator().item(item);
        }
        menu
    }

    fn pads_on_strip(&self) -> bool {
        self.expanded_fx_width().is_none()
            && self.instruments_strip() && self.workspace.arena.show_dj_booth && self.studio_drum_bank
    }

    fn detailed_bank(&self) -> bool {
        self.coach.ready(Spot::Drum)
            || self.workspace.arena.show_midi_map
            || (self.fx_browser.bank && !self.pads_on_strip())
    }

    // Keep the destination visible while scrolling even on a laptop without
    // the full-width performance strip. The buttons use the same press/release
    // and right-click handlers as their large counterparts.
    pub(super) fn fx_drop_strip(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.pads_on_strip()
            || self.coach.ready(Spot::Drum)
            || self.workspace.arena.show_midi_map
        {
            return None;
        }
        let open = self.detailed_bank();
        Some(
            h_flex()
                .w_full()
                .items_center()
                .flex_shrink_0()
                .gap(px(4.))
                .px(px(5.))
                .pt(px(4.))
                .child(
                    self.keycap(
                        "fx-drum-display",
                        if open {
                            self.tr(crate::msg::effects::BACK_FX)
                        } else {
                            self.tr(crate::msg::shared::PADS)
                        },
                        open,
                    )
                    .px(px(5.))
                    .h(px(24.))
                    .text_size(crate::theme::compact_px(11.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.fx_browser.bank = !open;
                        this.focus_handle.focus(window);
                        cx.notify();
                    })),
                )
                .when(!open, |row| {
                    row.child(div().min_w_0().flex_1().child(self.render_fx_drop_keys(cx)))
                }),
        )
    }

    pub(super) fn choose_browser_scope(&mut self, scope: FxScope, cx: &mut Context<Self>) {
        if self.guard_fx_name(cx) {
            return;
        }
        if scope != FxScope::Composition && self.workspace.arena.audition.draft.is_some() {
            self.flash(self.tr(crate::msg::effects::APPLY_CANCEL_PREVIEW_RACK_FIRST));
        } else {
            self.fx_scope = scope;
        }
        cx.notify();
    }

    fn fx_panel_width(&self) -> f32 {
        if let Some(width) = self.expanded_fx_width() { return width; }
        self.visible_dock_layout()
            .sizes(self.window_size.0)
            .into_iter()
            .find(|(which, _)| *which == Panel::Browser)
            .map_or(260., |(_, width)| width)
    }

    pub(super) fn fx_scroll_tools(&self) -> bool {
        self.library_height() < if self.pads_on_strip() { 152. } else { 180. }
    }

    fn fx_card_height(&self, width: f32) -> f32 {
        let room = self.library_height();
        // Two tool rows, padding, border, optional pad strip. At the
        // smallest sizes scroll the whole group, not just a sliver of art.
        let tools = if self.pads_on_strip() { 62. } else { 90. };
        let heading = if self.fx_show_heading() { 28. } else { 0. };
        let available = room - tools - 12. - sample::FOOTER - heading;
        sample::thumb_height(width).min(available.floor().max(48.))
    }

    fn fx_show_heading(&self) -> bool {
        !self.prefs.fx_library_cards || self.library_height() >= 212.
    }

    pub(super) fn fx_scroll_id(&self, cx: &Context<Self>) -> String {
        // Keep the number of scroll states bounded even when typing.
        format!(
            "fx-browser-{}-{:?}-{}-{}-{}",
            self.fx_scroll_tools(),
            self.fx_browser.group,
            self.detailed_bank(),
            self.prefs.fx_library_cards,
            !self.fx_search.read(cx).value().trim().is_empty()
        )
    }

    fn compact_scope(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let scope = self.fx_scope;
        let label = match scope.resolve(&self.workspace) {
            Some(FxTarget::Program) => self.tr(crate::msg::effects::MASTER).to_owned(),
            Some(FxTarget::Preview) => self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW).to_owned(),
            Some(FxTarget::Layer(l)) => format!("L{}", l + 1),
            Some(FxTarget::Clip { layer, column, .. }) => format!(
                "L{} · {:02}",
                track_index_for_layer(usize::from(layer)).unwrap_or(0) + 1,
                column % DECK_COLUMNS + 1
            ),
            None if scope == FxScope::Clip => self.tr(crate::msg::effects::PICK_CLIP).to_owned(),
            None => self.tr(crate::msg::effects::PICK_LAYER).to_owned(),
        };
        let view = cx.weak_entity();
        let labels = [
            (FxScope::Composition, self.tr(crate::msg::effects::COMPOSITION)),
            (FxScope::Layer, self.tr(crate::msg::effects::LAYER)),
            (FxScope::Clip, self.tr(crate::msg::shared::CLIP)),
        ];
        Button::new("fx-browser-scope")
            .label(label)
            .child(icon_svg(
                "icons/chevron-down.svg",
                px(12.),
                p.arena_teal_bright(),
            ))
            .xsmall()
            .compact()
            .custom(
                Self::button_variant(
                    cx,
                    p.arena_control(),
                    p.arena_teal_bright(),
                    Some(p.arena_seam()),
                )
                .hover(to_gpui_rgb(p.arena_control_hover()).into()),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for (choice, text) in labels {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(text).checked(scope == choice).on_click(
                        move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.focus_handle.focus(window);
                                this.choose_browser_scope(choice, cx);
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }

    pub(super) fn fx_browser_toolbar(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.fx_name_pending() {
            return Some(
                h_flex().w_full().p(px(5.)).child(
                    self.keycap(
                        "fx-return-to-name",
                        self.tr(crate::msg::effects::RETURN_PRESET_NAME),
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.resume_fx_name(window, cx);
                    })),
                ),
            );
        }
        if self.detailed_bank() && !self.pads_on_strip() {
            return None;
        }
        let p = self.theme.palette;
        let width = self.fx_panel_width();
        let compact = self.window_size.1 < 800. || width < 370.;
        let cursor = placement(&self.workspace);
        let inline_scope = compact && self.expanded_fx_width().is_none();
        let mut panel = v_flex()
            .w_full()
            .flex_shrink_0()
            .px(px(5.))
            .pt(px(4.))
            .gap(px(3.));
        let mut row = h_flex().w_full().gap(px(4.)).items_center();
        if let Some(cursor) = cursor {
            let dest = cursor
                .destination
                .map(position)
                .unwrap_or_else(|| self.tr(crate::msg::shared::FULL).to_owned());
            let text = if compact {
                dest
            } else {
                format!("{}  {dest}", self.tr(crate::msg::effects::PLACE))
            };
            row = row
                .child(
                    self.body_text(text)
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(crate::theme::compact_px(11.))
                        .text_color(to_gpui_rgb(p.arena_teal_bright())),
                )
                .child(
                    self.keycap("fx-placement-end", self.tr(crate::msg::effects::DONE), false)
                        .px(px(4.))
                        .h(px(23.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if placement(&this.workspace) == Some(cursor)
                                && this.pad_grid_ready(cursor.anchor)
                            {
                                this.workspace.arena.edit_pad = None;
                            }
                            this.focus_handle.focus(window);
                            cx.notify();
                        })),
                );
        } else if inline_scope {
            row = row.child(self.compact_scope(cx));
        } else if self.expanded_fx_width().is_none() {
            // In the expanded editor, the rack at left already owns scope.
            panel = panel.child(self.render_fx_scope("browser", cx));
        }
        let selected = self.fx_browser.group;
        let english = self.prefs.english;
        let view = cx.weak_entity();
        let filter = Button::new("fx-category")
            .label(selected.name(english))
            .child(icon_svg("icons/chevron-down.svg", px(12.), p.arena_muted()))
            .xsmall()
            .compact()
            .custom(
                Self::button_variant(cx, p.arena_control(), p.arena_text(), Some(p.arena_seam()))
                    .hover(to_gpui_rgb(p.arena_control_hover()).into()),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for group in Group::ALL {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(group.name(english))
                            .checked(selected == group)
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.fx_browser.group = group;
                                    this.focus_handle.focus(window);
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });
        // Keep category and search together. Only split off the destination
        // and view switch if they would squeeze out the search field.
        let split = (inline_scope || cursor.is_some()) && width < if english { 390. } else { 350. };
        if split {
            panel = panel.child(row.child(div().flex_1()).child(self.fx_view_picker(cx)));
            row = h_flex().w_full().gap(px(4.)).items_center();
        }
        let search = self
            .browser_filter_for(&self.fx_search)
            .id("fx-library-search")
            .w(px(0.))
            .flex_1()
            .min_w_0()
            .when(self.surface_hints(), |field| {
                let tip = self.tr(crate::msg::effects::DRAG_PAD_FX_LAYER_SEARCH_ASSIGNED);
                field.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                })
            });
        Some(
            panel.child(
                row.child(filter)
                    .child(search)
                    .when(!split, |row| row.child(self.fx_view_picker(cx))),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_has_one_category_and_a_searchable_entry_in_both_languages() {
        use std::collections::BTreeSet;
        let all: BTreeSet<_> = Group::All.ids("").collect();
        assert_eq!(all, (0..crate::fx::COUNT as u8).collect());
        for id in all {
            let group = Group::of(id);
            assert_ne!(group, Group::All);
            assert_eq!(
                Group::ALL[1..]
                    .iter()
                    .filter(|g| g.ids("").any(|i| i == id))
                    .count(),
                1
            );
            for locale in [Locale::ZhCn, Locale::EnUs] {
                let title = strings(locale).browser_effects[id as usize].0;
                assert!(group.ids(title).any(|found| found == id), "{title}");
            }
        }
    }

    #[test]
    fn filling_an_fx_layer_keeps_the_inspector_and_never_switches_to_program() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        let (l, c, ..) = next_fx_pad(&ws).unwrap();
        assert!(ws.select_empty_pad(l, c));
        let active = ws.clip_matrix.active_slot_per_layer.clone();
        let mut count = 0;
        while let Some(origin) = placement(&ws).unwrap().destination {
            assert_eq!(origin.0, l);
            assert_eq!(next_fx_pad(&ws), Some(origin));
            assert!(put_fx_pad(&mut ws, origin, 20));
            assert_eq!(ws.edit_pad(), Some((l, origin.1)));
            assert_eq!(ws.clip_matrix.active_slot_per_layer, active);
            count += 1;
            assert!(count <= DECK_COLUMNS);
        }
        assert!(count > 1);
        assert!(placement(&ws).is_some());
        assert!(next_fx_pad(&ws).is_none());
        ws.select_deck(0);
        assert!(placement(&ws).is_none());
    }

    #[test]
    fn placing_an_effect_is_silent_never_replaces_a_pad_and_rejects_old_drops() {
        let mut ws = StudioWorkspace::new();
        ws.select_deck(1);
        let origin = next_fx_pad(&ws).expect("free FX pad in deck 2");
        assert!(origin.1 >= DECK_COLUMNS);
        let preview = ws.arena.selected_clip;
        let bus = ws.clip_matrix.active_slot_per_layer.clone();
        assert!(!put_fx_pad(&mut ws, origin, crate::fx::COUNT as u8));
        assert!(put_fx_pad(&mut ws, origin, 20));
        assert_eq!(ws.arena.selected_clip, preview);
        assert_eq!(ws.clip_matrix.active_slot_per_layer, bus);
        assert!(!put_fx_pad(&mut ws, origin, 9));
        let other = next_fx_pad(&ws).unwrap();
        assert_ne!(origin, other);
        let selected = ws.arena.edit_pad;
        ws.arena.take_active = true;
        assert!(!put_fx_pad(&mut ws, other, 4));
        assert_eq!(ws.arena.edit_pad, selected);
        ws.arena.take_active = false;
        ws.arena.project_generation += 1;
        assert!(!put_fx_pad(&mut ws, other, 4));
    }
}
