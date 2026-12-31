//! Decks are viewports over absolute pad addresses. Navigating here must
//! never be implemented as a column trigger or a project reload.
use super::*;
use crate::workspace::{MAX_DECKS, valid_deck_name};
use gpui_component::menu::PopupMenu;

mod editor;
mod menu;
pub(super) use editor::Editor;

pub(super) const DECK_MODIFIER: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

// Keep the two original keys absolute, even when decks have been renamed.
// Adjacent navigation stops at either edge; it never creates or launches a page.
fn deck_key_target(key: &str, relative: bool, active: usize, count: usize) -> Option<usize> {
    let index = match (key, relative) {
        ("[", false) => 0,
        ("]", false) => 1,
        ("[", true) => active.checked_sub(1)?,
        ("]", true) => active.checked_add(1)?,
        _ => return None,
    };
    (index < count && index != active).then_some(index)
}

const SWATCHES: [(&str, &str); TRACK_COLOR_PALETTE.len()] = [
    crate::msg::shared::TEAL,
    crate::msg::shared::BLUE,
    crate::msg::shared::VIOLET,
    crate::msg::shared::ROSE,
    crate::msg::shared::AMBER,
    crate::msg::shared::GREEN,
    crate::msg::shared::MAGENTA,
    crate::msg::shared::SILVER,
];

fn color(index: Option<u8>, fallback: Color) -> Color {
    index
        .and_then(|i| TRACK_COLOR_PALETTE.get(usize::from(i)))
        .copied()
        .map(Color::hex)
        .unwrap_or(fallback)
}

fn editable(ws: &StudioWorkspace) -> bool {
    let a = &ws.arena;
    ws.mode == StudioMode::Authoring
        && !ws.tally.on_air
        && !ws.tally.structural_locked
        && !a.take_active
        && !a.take_returning
        && a.take_target.is_none()
        && !a.show_midi_map
        && a.midi_learn_armed.is_none()
        && a.audition.draft.is_none()
        && !a.audition.next_beat
}

/// A popup can outlive a deck switch or project replacement. Do not write
/// through a stale menu, even if the new project has the same number of pages.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Page {
    project: u64,
    count: usize,
    active: usize,
    index: usize,
    custom: Option<String>,
    inherited: Option<String>,
    color: Option<u8>,
}

impl Page {
    fn capture(ws: &StudioWorkspace, index: usize) -> Option<Self> {
        if index >= ws.deck_count() || index >= MAX_DECKS {
            return None;
        }
        Some(Self {
            project: ws.arena.project_generation,
            count: ws.deck_count(),
            active: ws.arena.active_deck,
            index,
            custom: ws.deck_custom_name(index).map(str::to_owned),
            inherited: ws.arena.imported_names[index].clone(),
            color: ws.deck_color(index),
        })
    }

    fn current(&self, ws: &StudioWorkspace) -> bool {
        Self::capture(ws, self.index).as_ref() == Some(self)
    }

    fn update(&self, ws: &mut StudioWorkspace, name: Option<&str>, tint: Option<u8>) -> bool {
        editable(ws)
            && self.current(ws)
            && name.is_none_or(valid_deck_name)
            && ws.set_deck_metadata(self.index, name, tint).is_ok()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Append {
    project: u64,
    count: usize,
    active: usize,
}
impl Append {
    fn at(ws: &StudioWorkspace) -> Option<Self> {
        (editable(ws) && ws.deck_count() < MAX_DECKS).then_some(Self {
            project: ws.arena.project_generation,
            count: ws.deck_count(),
            active: ws.arena.active_deck,
        })
    }
    fn create(self, ws: &mut StudioWorkspace) -> Option<usize> {
        if Self::at(ws) != Some(self) {
            return None;
        }
        ws.add_deck().ok()
    }
}

#[derive(Default, Debug, Eq, PartialEq)]
struct Tally {
    filled: usize,
    active: usize,
    missing: usize,
}
impl Tally {
    fn read(ws: &StudioWorkspace, index: usize) -> Self {
        let mut tally = Self::default();
        if index >= ws.deck_count().min(MAX_DECKS) {
            return tally;
        }
        let start = index as u16 * DECK_COLUMNS;
        for layer in STAGE_LAYERS {
            for col in start..start + DECK_COLUMNS {
                if let Some(slot) = ws.clip_matrix.slot(layer, col) {
                    tally.filled += usize::from(slot.has_media || slot.offline_path.is_some());
                    tally.active += usize::from(slot.active);
                    tally.missing += usize::from(slot.offline_path.is_some());
                }
            }
        }
        tally
    }
    fn label(&self, english: bool) -> String {
        let capacity = STAGE_LAYERS.len() * usize::from(DECK_COLUMNS);
        let mut s = crate::msg::desk::PADS_ACTIVE!(english, self.filled, self.active, capacity = capacity);
        if self.missing != 0 {
            s += &crate::msg::desk::OFFLINE!(english, self.missing);
        }
        s
    }
}

// Every deck retains its hit rectangle when the active page changes. Leave a
// full-width plus at the end even at the limit, so a held click cannot switch.
fn tab_width(width: f32, count: usize, add: bool) -> f32 {
    let budget = 216. + ((width - 1120.) * 0.26).clamp(0., 224.);
    let count = count.clamp(1, MAX_DECKS) as f32;
    let reserve = if add { 24. } else { 0. };
    ((budget - reserve + 2.) / count).floor().min(132.) - 2.
}

fn short_title(title: &str, index: usize, width: f32) -> String {
    if width < 50. {
        return (index + 1).to_string();
    }
    let qualifier = format!("Deck {} · ", index + 1);
    let text = title.strip_prefix(&qualifier).unwrap_or(title);
    layer_strip::pad_caption(text, width - 10., 11.)
}

impl VoidCastStudioView {
    fn inherited_deck_title(&self, index: usize) -> String {
        if let Some(name) = self
            .workspace
            .arena
            .imported_names
            .get(index)
            .and_then(Option::as_ref)
        {
            return name.clone();
        }
        match index {
            0 => self.desk_copy().starter_deck_name.to_owned(),
            1 => self.desk_copy().deck_2_name.to_owned(),
            _ => format!("Deck {}", index + 1),
        }
    }

    fn deck_title(&self, index: usize) -> String {
        self.workspace
            .deck_name(index)
            .map(str::to_owned)
            .unwrap_or_else(|| self.inherited_deck_title(index))
    }

    fn deck_tab_hint(&self, index: usize) -> String {
        let name = self.deck_title(index);
        let detail = Tally::read(&self.workspace, index).label(self.locale == Locale::EnUs);
        let heading = if name.starts_with(&format!("Deck {}", index + 1)) {
            name
        } else {
            format!("Deck {} · {name}", index + 1)
        };
        let mut tip = heading;
        if let Some(key) = ["[", "]"].get(index) {
            tip.push_str(&format!("  ·  {key}"));
        }
        tip.push('\n');
        tip.push_str(&detail);
        if self.workspace.deck_count() > 2 {
            let steps = self.tr(crate::msg::desk::PREVIOUS_NEXT_DECK);
            tip.push_str(&format!("\n{DECK_MODIFIER} + [ / ]  ·  {steps}"));
        }
        if self.deck_edit_allowed(false) {
            tip.push('\n');
            tip.push_str(self.tr(crate::msg::desk::RIGHT_CLICK_CHANGE_NAME_COLOR));
        }
        tip
    }

    fn deck_edit_allowed(&self, editing: bool) -> bool {
        editable(&self.workspace)
            && !self.launch.pending()
            && !self.selecting()
            && !self.editing_phrases()
            && !self.pad_editor_open()
            && self.track_rename_index.is_none()
            && self.pad_properties.is_none()
            && self.column_rename.is_none()
            && !self.beginner_practice
            && self.midi_routing() == MidiRouting::Perform
            && !self.workspace.arena.show_shortcuts
            && self.drawer == editing.then_some(Drawer::Deck)
            && !self.conversions.pending_trim_update()
    }

    fn deck_navigation_allowed(&self) -> bool {
        self.drawer.is_none()
            && self.preflight.is_none()
            && self.midi_routing() != MidiRouting::Suspended
            && !self.workspace.arena.show_shortcuts
            && !self.editing_phrases()
            && !self.pad_editor_open()
            && self.column_rename.is_none()
            && self.track_rename_index.is_none()
            && self.pad_properties.is_none()
    }

    pub(super) fn deck_shortcut(
        &mut self,
        event: &gpui::KeyDownEvent,
        command: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if !matches!(key, "[" | "]")
            || event.is_held
            || mods.alt
            || mods.shift
            || (!command && (mods.control || mods.platform))
            || !self.focus_handle.is_focused(window)
            || !self.deck_navigation_allowed()
            || self.workspace.arena.show_midi_map
            || self.command_surface.is_some()
            || self.domo.expanded
            || self.coach.active
            || self.selecting()
            || self.focused_editor()
        {
            return false;
        }
        if let Some(index) = deck_key_target(
            key,
            command,
            self.workspace.arena.active_deck,
            self.workspace.deck_count(),
        ) {
            self.navigate_page(index, window, cx);
        }
        cx.stop_propagation();
        true
    }

    fn navigate_page(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.deck_navigation_allowed() || index >= self.workspace.deck_count() {
            return;
        }
        if index != self.workspace.arena.active_deck {
            self.select_desk_deck(index);
            cx.notify();
        }
        self.focus_handle.focus(window);
    }

    fn append_page(&mut self, request: Append, window: &mut Window, cx: &mut Context<Self>) {
        if !self.deck_edit_allowed(false) || !self.show_action_allowed(false, cx) {
            return;
        }
        if let Some(index) = request.create(&mut self.workspace) {
            self.select_desk_deck(index);
            self.focus_handle.focus(window);
            cx.notify();
        }
    }

    pub(super) fn render_deck_tabs(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let ws = &self.workspace;
        let count = ws.deck_count().min(MAX_DECKS);
        let show_new = ws.mode == StudioMode::Authoring
            && !self.selecting()
            && !ws.arena.show_midi_map
            && !self.beginner_practice;
        let width = tab_width(self.window_size.0, count, show_new);
        let mut tabs = h_flex().flex_shrink_0().items_center().gap(px(2.));
        for index in 0..count {
            let active = ws.arena.active_deck == index;
            let name = self.deck_title(index);
            let tint = color(ws.deck_color(index), p.arena_teal_bright());
            let owner = cx.weak_entity();
            let tip_owner = owner.clone();
            let mut tab = h_flex()
                .id(SharedString::from(format!("deck-tab-{index}")))
                .relative()
                .flex_shrink_0()
                .w(px(width))
                .h(px(21.))
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .border_1()
                .border_color(to_gpui_rgb(if active {
                    p.arena_teal_bright()
                } else {
                    p.arena_seam()
                }))
                .bg(if active {
                    to_gpui_hsla_alpha(p.arena_teal(), 0.20)
                } else {
                    to_gpui_hsla_alpha(p.arena_control(), 1.)
                })
                .px(px(4.))
                .overflow_hidden()
                .text_size(crate::theme::compact_px(11.))
                .line_height(px(14.))
                .font_weight(if active {
                    FontWeight::BOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(to_gpui_rgb(p.arena_text()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(short_title(&name, index, width)),
                )
                .when(active || ws.deck_color(index).is_some(), |tab| {
                    tab.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left(px(4.))
                            .right(px(4.))
                            .h(px(2.))
                            .rounded(px(1.))
                            .bg(to_gpui_rgb(tint)),
                    )
                })
                .tooltip(move |window, cx| {
                    let text = tip_owner
                        .upgrade()
                        .map(|view| view.read(cx).deck_tab_hint(index))
                        .unwrap_or_else(|| name.clone());
                    gpui_component::tooltip::Tooltip::new(text).build(window, cx)
                });
            if self.deck_navigation_allowed() {
                tab = tab
                    .cursor_pointer()
                    .hover(move |el| el.border_color(to_gpui_rgb(p.arena_teal_bright())))
                    .stage_control(press::Hit::Deck(index), cx, move |v, event, window, cx| {
                        if event.click_count() <= 1 {
                            v.navigate_page(index, window, cx);
                        }
                    });
            }
            if self.context_editable() {
                tab = tab.studio_menu(cx, move |menu, window, cx| {
                    let Some(view) = owner.upgrade() else {
                        return menu;
                    };
                    Self::deck_context(menu, window, cx, &view, index)
                });
            }
            tabs = tabs.child(tab);
        }
        if show_new {
            let request = Append::at(ws).filter(|_| self.deck_edit_allowed(false));
            let hint = if count >= MAX_DECKS {
                self.tr(crate::msg::desk::ALL_6_DECKS_ARE_USE)
            } else if request.is_none() {
                self.tr(crate::msg::desk::FINISH_CURRENT_OPERATION_ADD_DECK)
            } else {
                self.tr(crate::msg::desk::ADD_EMPTY_DECK)
            };
            let mut add = arena_square_btn("deck-add", 21., p.arena_control(), p.arena_seam())
                .rounded(px(5.))
                .child(icon_svg("icons/plus.svg", px(14.), p.arena_text()))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(hint).build(window, cx)
                });
            if let Some(request) = request {
                add = add
                    .hover(move |b| b.border_color(to_gpui_rgb(p.arena_teal_bright())))
                    .checked_press(request, cx, |v, request, w, cx| {
                        v.append_page(*request, w, cx)
                    });
            } else {
                add = add.opacity(0.48).cursor_default();
            }
            tabs = tabs.child(add);
        }
        tabs
    }
}

#[cfg(test)]
mod tests;
