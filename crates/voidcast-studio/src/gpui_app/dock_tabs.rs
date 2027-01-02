//! Editor tabs, shared by laptop, split and live-setup layouts. Enlarging
//! an editor is temporary: never rewrite the operator's panel arrangement.
use super::*;
use crate::preferences::Arrangement;
use ArenaBrowserTab as Browser;
use ArenaInspectorTab as Inspector;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Clip,
    Pads,
    Tools(Inspector),
    Library(Browser),
}
use Page::{Clip, Library, Pads, Tools};
const INSPECT: [Page; 4] = [
    Tools(Inspector::Composition),
    Tools(Inspector::Layer),
    Tools(Inspector::Effects),
    Tools(Inspector::Knobs),
];
const LIBRARY: [Page; 6] = [
    Library(Browser::Files),
    Library(Browser::Effects),
    Library(Browser::Generators),
    Library(Browser::Sources),
    Library(Browser::MidiMap),
    Library(Browser::Outputs),
];
// No duplicate FX tabs in the full editor: the rack and library are peers.
const EXPANDED: [Page; 11] = [
    Clip, INSPECT[0], INSPECT[1], INSPECT[2], INSPECT[3], LIBRARY[0], LIBRARY[2], LIBRARY[3],
    LIBRARY[4], LIBRARY[5], Pads,
];

// Keep all hit targets equal and stationary as the selection changes. On
// narrow rails rely on the glyph and full tooltip rather than clipped words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabFace {
    Icon,
    Short,
    Full,
}

fn tab_face(width: f32, count: usize, controls: usize, big: bool, english: bool) -> TabFace {
    let count = count as f32;
    // Rail padding + gaps + either 23px controls or the Back / Esc key.
    let reserved = if big {
        14. + 3. * count + 156. + 6.
    } else {
        4. + count + 24. * controls as f32
    };
    let cell = (width - reserved) / count;
    let (short, full) = if english { (90., 142.) } else { (65., 84.) };
    if cell >= full {
        TabFace::Full
    } else if cell >= short {
        TabFace::Short
    } else {
        TabFace::Icon
    }
}

impl Page {
    fn icon(self) -> &'static str {
        match self {
            Clip => "icons/film.svg",
            Pads => "icons/grid.svg",
            Tools(Inspector::Composition) => "icons/sliders.svg",
            Tools(Inspector::Layer | Inspector::NodeGraph) => "icons/layers.svg",
            Tools(Inspector::Effects) => "icons/wave.svg",
            Tools(Inspector::Knobs) => "icons/settings.svg",
            Library(Browser::Files) => "icons/folder.svg",
            Library(Browser::Effects) => "icons/zap.svg",
            Library(Browser::Generators) => "icons/generate.svg",
            Library(Browser::Sources) => "icons/radio.svg",
            Library(Browser::MidiMap) => "icons/midi.svg",
            Library(Browser::Outputs) => "icons/projector.svg",
        }
    }

    fn expand(self) -> Self {
        match self {
            Library(Browser::Effects) => Tools(Inspector::Effects),
            Tools(Inspector::NodeGraph) => Tools(Inspector::Layer),
            other => other,
        }
    }
    /// The small browser lives beside the inspector. Enlarging it, switching
    /// inspectors, or opening the MIDI editor replaces the name field.
    fn hides_fx_name(self, enlarge: bool) -> bool {
        match self {
            Tools(Inspector::Effects) => false,
            Library(Browser::MidiMap) => true,
            Library(_) => enlarge,
            _ => true,
        }
    }

    fn label(
        self,
        v: &VoidCastStudioView,
        compact: bool,
        big: bool,
    ) -> (&'static str, &'static str, &'static str) {
        let s = v.desk_copy();
        match self {
            Clip => (
                "insp-tab-clip",
                v.tr(crate::msg::shared::CLIP),
                v.tr(crate::msg::dock_tabs::CLIP_PLAYBACK),
            ),
            Pads => (
                "insp-tab-jam",
                if compact {
                    v.tr(crate::msg::dock_tabs::PADS)
                } else {
                    v.tr(crate::msg::shared::PADS)
                },
                v.tr(crate::msg::dock_tabs::PERFORMANCE_PADS),
            ),
            Tools(Inspector::Composition) => (
                "insp-tab-comp",
                if compact {
                    v.tr(crate::msg::dock_tabs::MIX)
                } else {
                    s.tab_composition
                },
                v.tr(crate::msg::dock_tabs::COMPOSITION_FADERS),
            ),
            Tools(Inspector::Layer | Inspector::NodeGraph) => (
                "insp-tab-layer",
                s.tab_layer,
                v.tr(crate::msg::dock_tabs::LAYER_CONTROLS),
            ),
            Tools(Inspector::Effects) => (
                "insp-tab-effects",
                if big {
                    v.tr(crate::msg::dock_tabs::FX_DESK)
                } else {
                    v.tr(crate::msg::shared::FX)
                },
                v.tr(crate::msg::dock_tabs::FX_STACK),
            ),
            Tools(Inspector::Knobs) => (
                "insp-tab-knobs",
                if compact {
                    v.tr(crate::msg::dock_tabs::DIALS)
                } else {
                    s.tab_knobs
                },
                v.tr(crate::msg::dock_tabs::MACRO_KNOBS),
            ),
            Library(Browser::Files) => (
                "br-tab-files",
                s.tab_files,
                v.tr(crate::msg::dock_tabs::FILES_FAVORITES),
            ),
            Library(Browser::Effects) => (
                "br-tab-fx",
                if compact {
                    v.tr(crate::msg::dock_tabs::FX)
                } else {
                    s.tab_effects
                },
                v.tr(crate::msg::dock_tabs::FX_LIBRARY),
            ),
            Library(Browser::Generators) => (
                "br-tab-generators",
                if compact {
                    v.tr(crate::msg::dock_tabs::CREATE)
                } else {
                    v.tr(crate::msg::dock_tabs::GENERATORS)
                },
                v.tr(crate::msg::dock_tabs::GENERATORS_HELP),
            ),
            Library(Browser::Sources) => (
                "br-tab-src",
                if compact {
                    v.tr(crate::msg::dock_tabs::IN)
                } else {
                    s.tab_sources
                },
                v.tr(crate::msg::dock_tabs::SOURCE_SIGNALS),
            ),
            Library(Browser::MidiMap) => (
                "br-tab-midi",
                s.tab_midi,
                v.tr(crate::msg::dock_tabs::MIDI_MAPPINGS),
            ),
            Library(Browser::Outputs) => (
                "br-tab-out",
                if compact {
                    v.tr(crate::msg::dock_tabs::OUT)
                } else {
                    v.tr(crate::msg::shared::OUTPUT)
                },
                s.tab_outputs,
            ),
        }
    }
}

#[derive(Default)]
pub(super) struct Dock {
    page: Option<Page>,
    without_target: Option<(u64, usize)>,
    last_library: bool,
    // Explicit links can temporarily reveal a hidden library. This does not
    // opt the user into a custom layout or persist across project changes.
    library_for: Option<u64>,
    pub(super) motion: console::motion::Motion,
}
impl Dock {
    fn close_editor(&mut self) {
        self.page = None;
        self.without_target = None;
    }

    pub(super) fn close(&mut self) {
        self.close_editor();
        self.library_for = None;
    }

    fn reveal(&mut self, ws: &mut StudioWorkspace, tab: Browser, hidden: bool, expanded: bool) {
        if ws.mode != StudioMode::Authoring || ws.arena.show_midi_map {
            return;
        }
        self.library_for = hidden.then_some(ws.arena.project_generation);
        self.last_library = true;
        ws.arena.browser_tab = tab;
        if expanded {
            self.page = Some(Library(tab).expand());
        }
    }

    fn transient(&self, ws: &StudioWorkspace, layout: Arrangement) -> bool {
        ws.mode == StudioMode::Authoring
            && !layout.visible[Panel::Browser as usize]
            && (ws.arena.show_midi_map || self.library_for == Some(ws.arena.project_generation))
    }

    fn include_browser(&self, ws: &StudioWorkspace, layout: &mut Arrangement) {
        if self.transient(ws, *layout) {
            let i = Panel::Browser as usize;
            // Give the six tabs and return button room on a 960 px desk.
            // A hidden pane's old width may be tiny or dominate the layout.
            let rest: u32 = layout
                .panels()
                .map(|p| u32::from(layout.widths[p as usize]))
                .sum();
            layout.widths[i] = (rest / 2).clamp(1, 32768) as u16;
            layout.visible[i] = true;
        }
    }
    pub(super) fn sync(&mut self, ws: &StudioWorkspace) {
        let a = &ws.arena;
        if ws.mode != StudioMode::Authoring {
            self.close();
        } else if a.show_midi_map {
            self.close_editor();
        }
        if self.library_for != Some(a.project_generation) {
            self.library_for = None;
        }
        if self.without_target != Some((a.project_generation, a.selected_layer))
            || a.selected_clip.is_some()
            || a.edit_pad.is_some()
        {
            self.without_target = None;
        }
    }
}
fn focus_sizes(screen: f32, height: f32, fx: bool) -> (f32, f32, f32) {
    // Two stacked 16:9 pictures. A very wide but short screen doesn't need
    // a 900px column just to show 300px of usable picture.
    let max_monitor = (screen - if fx { 565. } else { 470. }).max(305.);
    let monitors = (screen * if fx { 0.36 } else { 0.43 })
        .min((height - 186.) * 8. / 9.)
        .clamp(304., max_monitor)
        .round();
    let left = screen - monitors;
    let rack = if fx { (left * 0.50).round() } else { 0. };
    (monitors, rack, left - rack)
}
fn cycle(pages: &[Page], page: Page, reverse: bool) -> Page {
    let i = pages.iter().position(|p| *p == page).unwrap_or(0);
    pages[(i + if reverse { pages.len() - 1 } else { 1 }) % pages.len()]
}
fn expanded_list(perform: bool) -> &'static [Page] {
    if perform {
        &EXPANDED
    } else {
        &EXPANDED[..EXPANDED.len() - 1]
    }
}

impl VoidCastStudioView {
    pub(super) fn reveal_browser(&mut self, tab: Browser) {
        let expanded = self.expanded_page().is_some();
        if self.workspace.mode != StudioMode::Authoring
            || self.workspace.arena.show_midi_map
            || (expanded && Library(tab).expand().hides_fx_name(true) && self.fx_name_pending())
        {
            return;
        }
        let hidden = !self.prefs.arrangement().visible[Panel::Browser as usize];
        self.dock.reveal(&mut self.workspace, tab, hidden, expanded);
        if tab == Browser::Effects {
            // An FX pad destination needs the effect library, not the drum bank.
            self.fx_browser.bank = false;
        }
    }

    pub(super) fn transient_browser_visible(&self) -> bool {
        self.dock
            .transient(&self.workspace, self.prefs.arrangement())
    }

    pub(super) fn toggle_midi_browser(&mut self) {
        let visible = match self.expanded_page() {
            Some(Tools(Inspector::Effects) | Library(_)) => true,
            Some(_) => false,
            None => self.visible_dock_layout().visible[Panel::Browser as usize],
        };
        self.dock.close_editor();
        let arena = &mut self.workspace.arena;
        arena.show_midi_map = !arena.show_midi_map;
        self.midi_banks
            .toggle(&mut arena.browser_tab, arena.show_midi_map, visible);
    }

    pub(super) fn include_transient_browser(&self, layout: &mut Arrangement) {
        self.dock.include_browser(&self.workspace, layout);
    }

    pub(super) fn visible_dock_layout(&self) -> Arrangement {
        let mut layout = self.prefs.dock_plan(self.window_size.0).layout;
        self.include_transient_browser(&mut layout);
        layout
    }

    fn tabs_allowed(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && !self.beginner_practice
            && !self.coach.active
            && !self.workspace.arena.show_midi_map
            && !self.selecting()
            && self.preflight.is_none()
            && self.pad_properties.is_none()
            && !self.editing_phrases()
    }
    pub(super) fn expanded_page(&self) -> Option<Page> {
        self.dock.page.filter(|_| self.tabs_allowed())
    }
    pub(super) fn focused_editor(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && (self.expanded_page().is_some() || self.pad_properties.is_some())
    }
    pub(super) fn expanded_fx_width(&self) -> Option<f32> {
        (self.expanded_page() == Some(Tools(Inspector::Effects)))
            .then(|| focus_sizes(self.window_size.0, self.window_size.1, true).2)
    }
    pub(super) fn editor_page(&self, combined: bool) -> Page {
        if let Some(page) = self.expanded_page() {
            return page;
        }
        let a = &self.workspace.arena;
        if self.fx_name_pending()
            && a.inspector_tab == Inspector::Effects
            && self.workspace.mode == StudioMode::Authoring
        {
            return Tools(Inspector::Effects);
        }
        if self.prefs.desk_kind() == Layout::Perform && !self.perform_inspector {
            return Pads;
        }
        let unlocked = self.dock.without_target == Some((a.project_generation, a.selected_layer));
        if combined
            && !unlocked
            && (self.beginner_tools_for.is_none()
                || self.beginner_tools_for != MediaTarget::current(&self.workspace))
        {
            return Clip;
        }
        Tools(a.inspector_tab).expand()
    }
    /// Open both halves even in layouts where one of them was hidden.
    /// Never launch a pad or reset the current draft when following a link.
    pub(super) fn focus_fx(
        &mut self,
        search: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tabs_allowed()
            || !self.context_editable()
            || (self.fx_shelf.busy() && !self.fx_name_pending())
        {
            return false;
        }
        self.show_tab(Tools(Inspector::Effects), true, w, cx);
        self.fx_browser.bank = false;
        if search && !self.fx_name_pending() {
            self.fx_search.read(cx).focus_handle(cx).focus(w);
        }
        true
    }

    fn show_tab(&mut self, page: Page, enlarge: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.mode != StudioMode::Authoring
            || self.drawer.is_some()
            || self.pad_properties.is_some()
            || self.preflight.is_some()
            || self.show_guard.reviewing()
        {
            return;
        }
        let enlarge = enlarge && self.tabs_allowed();
        let page = if enlarge { page.expand() } else { page };
        if page.hides_fx_name(enlarge) && self.resume_fx_name(w, cx) {
            return;
        }
        self.focus_handle.focus(w);
        self.dock.page = enlarge.then_some(page);
        self.dock.last_library = matches!(page, Library(_));
        if !matches!(page, Library(Browser::MidiMap)) {
            self.midi_banks.dismiss();
        }
        match page {
            Library(tab) => self.workspace.arena.browser_tab = tab,
            Clip => {
                self.beginner_tools_for = None;
                self.dock.without_target = None;
            }
            Pads => self.perform_inspector = false,
            Tools(tab) => {
                self.perform_inspector = true;
                self.workspace.arena.inspector_tab = tab;
                self.beginner_tools_for = MediaTarget::current(&self.workspace);
                let a = &self.workspace.arena;
                self.dock.without_target = self
                    .beginner_tools_for
                    .is_none()
                    .then_some((a.project_generation, a.selected_layer));
                if enlarge && tab == Inspector::Effects {
                    self.workspace.arena.browser_tab = Browser::Effects;
                    self.workspace.arena.sec_fx = true;
                }
                if tab == Inspector::Effects && self.fx_name_pending() {
                    self.resume_fx_name(w, cx);
                }
            }
        }
        cx.notify();
    }
    pub(super) fn dock_key(
        &mut self,
        e: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tabs_allowed()
            || self.drawer.is_some()
            || self.workspace.arena.show_shortcuts
            || self.show_splash
            || !self.focus_handle.is_focused(w)
            || self.domo.expanded
        {
            return false;
        }
        let key = e.keystroke.key.as_str();
        let mods = e.keystroke.modifiers;
        if let Some(active) = self.expanded_page() {
            if key == "escape" && !self.launch.pending() {
                if active == Tools(Inspector::Effects) && self.resume_fx_name(w, cx) {
                    cx.stop_propagation();
                    return true;
                }
                self.dock.close();
                self.focus_handle.focus(w);
                cx.stop_propagation();
                cx.notify();
                return true;
            }
            if key == "tab" && mods.control && !mods.alt && !mods.platform {
                if !e.is_held {
                    let pages = expanded_list(self.prefs.desk_kind() == Layout::Perform);
                    self.show_tab(cycle(pages, active, mods.shift), true, w, cx);
                }
                cx.stop_propagation();
                return true;
            }
        } else if key == "tab" && mods.control && !mods.alt && !mods.platform {
            let mut plan = self.prefs.dock_plan(self.window_size.0);
            self.include_transient_browser(&mut plan.layout);
            let has_library = plan.layout.visible[Panel::Browser as usize];
            let has_tools = plan.layout.visible[Panel::Mixer as usize]
                || plan.tabs && plan.layout.visible[Panel::Clip as usize];
            let (pages, active) = if has_library && (self.dock.last_library || !has_tools) {
                (LIBRARY.to_vec(), Library(self.workspace.arena.browser_tab))
            } else if has_tools {
                let mut pages = vec![];
                if self.prefs.desk_kind() == Layout::Perform {
                    pages.push(Pads)
                }
                if plan.tabs {
                    pages.push(Clip)
                }
                pages.extend(INSPECT);
                (pages, self.editor_page(plan.tabs))
            } else {
                return false;
            };
            if !e.is_held {
                self.show_tab(cycle(&pages, active, mods.shift), false, w, cx);
            }
            cx.stop_propagation();
            return true;
        }
        false
    }
    fn tab(
        &self,
        page: Page,
        active: Page,
        face: TabFace,
        big: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let picked = page == active;
        let compact = face == TabFace::Short;
        let (id, text, desc) = page.label(self, compact, big);
        let ink = if picked {
            p.arena_teal_bright()
        } else {
            p.arena_muted()
        };
        let help = self.tr(crate::msg::dock_tabs::DOUBLE_CLICK_EXPAND);
        let zoomable = self.tabs_allowed() && !big;
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_b_2()
            .border_color(to_gpui_rgb(if picked {
                p.arena_teal_bright()
            } else {
                p.arena_seam()
            }))
            .bg(to_gpui_rgb(if picked {
                p.arena_control()
            } else {
                p.arena_header()
            }))
            .text_color(to_gpui_rgb(ink))
            .gap(px(4.))
            .when(!picked, |item| {
                item.hover(move |h| {
                    h.bg(to_gpui_rgb(p.arena_control_hover()))
                        .text_color(to_gpui_rgb(p.arena_text()))
                })
            })
            .when(picked, |item| {
                item.relative()
                    .children(self.tab_mark(id, matches!(page, Library(_)), big))
            })
            .active(move |style| style.border_color(to_gpui_rgb(p.arena_text())))
            .cursor_pointer()
            .tooltip(move |w, cx| {
                let label = if zoomable {
                    format!("{desc}  ·  {help}")
                } else {
                    desc.to_owned()
                };
                gpui_component::tooltip::Tooltip::new(label).build(w, cx)
            })
            .on_click(cx.listener(move |v, event: &gpui::ClickEvent, w, cx| {
                if event.click_count() <= 2 {
                    v.show_tab(page, big || (zoomable && event.click_count() == 2), w, cx);
                }
            }))
            .child(icon_svg(page.icon(), px(if big { 17. } else { 16. }), ink))
            .when(face != TabFace::Icon, |item| {
                item.child(
                    div()
                        .whitespace_nowrap()
                        .font_weight(if picked {
                            FontWeight::BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_size(crate::theme::compact_px(if compact {
                            11.5
                        } else if big {
                            13.
                        } else {
                            12.
                        }))
                        .child(text),
                )
            })
    }
    pub(super) fn expand_control(
        &self,
        page: Page,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if !self.tabs_allowed() || self.expanded_page().is_some() {
            return None;
        }
        let p = self.theme.palette;
        let hint = self.tr(crate::msg::dock_tabs::EXPAND_EDITOR_ESC_RETURN);
        Some(
            div()
                .id(if matches!(page, Library(_)) {
                    "expand-library"
                } else if page == Clip {
                    "expand-clip"
                } else {
                    "expand-tools"
                })
                .size(px(23.))
                .flex_shrink_0()
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |h| h.bg(to_gpui_rgb(p.arena_control_hover())))
                .child(icon_svg("icons/maximize.svg", px(14.), p.arena_text()))
                .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(hint).build(w, cx))
                .on_click(cx.listener(move |v, e: &gpui::ClickEvent, w, cx| {
                    if e.click_count() == 1 {
                        v.show_tab(page, true, w, cx)
                    }
                })),
        )
    }
    fn rail(&self) -> Div {
        let p = self.theme.palette;
        h_flex()
            .w_full()
            .h(px(28.))
            .px(px(2.))
            .gap(px(1.))
            .items_center()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_header()))
    }
    pub(super) fn inspector_tabs(
        &self,
        active: Page,
        width: f32,
        combined: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.expanded_page().is_some() {
            return None;
        }
        let perform = self.prefs.desk_kind() == Layout::Perform;
        let expand = self.expand_control(active, cx);
        let count = INSPECT.len() + usize::from(perform) + usize::from(combined);
        let face = tab_face(
            width,
            count,
            usize::from(expand.is_some()),
            false,
            self.prefs.english,
        );
        let mut bar = self.rail();
        if perform {
            bar = bar.child(self.tab(Pads, active, face, false, cx));
        }
        if combined {
            bar = bar.child(self.tab(Clip, active, face, false, cx));
        }
        for page in INSPECT {
            bar = bar.child(self.tab(page, active, face, false, cx));
        }
        Some(bar.children(expand))
    }
    pub(super) fn browser_tabs(&self, width: f32, cx: &mut Context<Self>) -> Option<Div> {
        if self.expanded_page().is_some() {
            return None;
        }
        let active = Library(self.workspace.arena.browser_tab);
        let mut bar = self.rail();
        let expand = self.expand_control(active, cx);
        let close = self.transient_browser_visible() && !self.workspace.arena.show_midi_map;
        let controls = usize::from(expand.is_some()) + usize::from(close);
        let face = tab_face(width, LIBRARY.len(), controls, false, self.prefs.english);
        for page in LIBRARY {
            bar = bar.child(self.tab(page, active, face, false, cx));
        }
        if close {
            let p = self.theme.palette;
            let hint = self.tr(crate::msg::dock_tabs::HIDE_TEMPORARY_BROWSER);
            let project = self.workspace.arena.project_generation;
            bar = bar.child(
                div()
                    .id("close-temporary-browser")
                    .size(px(23.))
                    .flex_shrink_0()
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |h| h.bg(to_gpui_rgb(p.arena_control_hover())))
                    .child(icon_svg("icons/x.svg", px(14.), p.arena_text()))
                    .tooltip(move |w, cx| gpui_component::tooltip::Tooltip::new(hint).build(w, cx))
                    .on_click(cx.listener(move |v, _: &gpui::ClickEvent, w, cx| {
                        if v.workspace.arena.project_generation == project
                            && !v.workspace.arena.show_midi_map
                            && v.expanded_page().is_none()
                            && v.transient_browser_visible()
                        {
                            v.dock.library_for = None;
                            v.dock.last_library = false;
                            v.focus_handle.focus(w);
                            cx.notify();
                        }
                    })),
            );
        }
        Some(bar.children(expand))
    }
    pub(super) fn render_focused_dock(&self, page: Page, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let effects = page == Tools(Inspector::Effects);
        let (images, rack, content) = focus_sizes(self.window_size.0, self.window_size.1, effects);
        let mut tabs = self.rail().h(px(35.)).px(px(7.)).gap(px(3.)).child(
            self.keycap(
                "dock-back",
                if effects && self.fx_name_pending() {
                    self.tr(crate::msg::dock_tabs::PRESET_NAME)
                } else {
                    self.tr(crate::msg::dock_tabs::BACK_GRID_ESC)
                },
                false,
            )
            .flex_shrink_0()
            .mr(px(6.))
            .on_click(cx.listener(move |v, _, w, cx| {
                if effects && v.resume_fx_name(w, cx) {
                    return;
                }
                v.dock.close();
                v.focus_handle.focus(w);
                cx.notify();
            })),
        );
        let pages = expanded_list(self.prefs.desk_kind() == Layout::Perform);
        let face = tab_face(self.window_size.0, pages.len(), 0, true, self.prefs.english);
        for &tab in pages {
            tabs = tabs.child(self.tab(tab, page, face, true, cx));
        }
        let right = match page {
            Pads => self.render_jam_panel(cx).into_any_element(),
            Clip => self.render_col3_clip_inspector(cx).into_any_element(),
            Tools(Inspector::Effects) => h_flex()
                .size_full()
                .child(
                    div()
                        .w(px(rack))
                        .h_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(self.render_col2_inspector(false, rack, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .child(self.render_col4_browser(content, cx)),
                )
                .into_any_element(),
            Tools(_) => self
                .render_col2_inspector(false, content, cx)
                .into_any_element(),
            Library(_) => self.render_col4_browser(content, cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .child(tabs)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .w(px(images))
                            .flex_shrink_0()
                            .h_full()
                            .overflow_hidden()
                            .child(self.render_col1_monitors(images, cx)),
                    )
                    .child(
                        div()
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(right),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_browser_links_are_temporary_and_do_not_launch_or_resize_the_show() {
        let mut ws = StudioWorkspace::new();
        ws.trigger_clip_live(0, 0).unwrap();
        let buses = ws.clip_matrix.active_slot_per_layer.clone();
        let preview = ws.arena.selected_clip;
        let mut dock = Dock::default();
        let mut prefs = Preferences::default();
        prefs.layout = Layout::Perform;
        let original = prefs.arrangement();
        for tab in [
            Browser::Files,
            Browser::Generators,
            Browser::Sources,
            Browser::Effects,
            Browser::Outputs,
        ] {
            let mut plan = prefs.dock_plan(960.);
            assert!(!dock.transient(&ws, plan.layout));
            dock.reveal(&mut ws, tab, true, false);
            assert_eq!(ws.arena.browser_tab, tab);
            assert!(dock.transient(&ws, plan.layout));
            dock.include_browser(&ws, &mut plan.layout);
            let sizes = plan.layout.sizes(960.);
            assert_eq!(sizes.len(), 3);
            assert!(sizes.iter().any(|&(p, w)| p == Panel::Browser && w >= 300.));
            assert!(sizes.iter().all(|&(p, w)| w >= p.min_width()));
            let widths = sizes.iter().map(|(_, w)| *w).collect::<Vec<_>>();
            assert!(!prefs.resize_dock(960., plan, &widths));
            assert_eq!(prefs.arrangement(), original);
            assert_eq!(prefs.layout, Layout::Perform);
            assert_eq!(ws.clip_matrix.active_slot_per_layer, buses);
            assert_eq!(ws.arena.selected_clip, preview);
            dock.close();
        }
        dock.reveal(&mut ws, Browser::Sources, true, false);
        ws.arena.project_generation += 1;
        dock.sync(&ws);
        assert!(!dock.transient(&ws, original));
    }

    #[test]
    fn learn_can_reveal_its_browser_without_changing_visible_or_live_layouts() {
        let mut ws = StudioWorkspace::new();
        let mut dock = Dock::default();
        let mut hidden = Arrangement::default();
        hidden.visible[Panel::Browser as usize] = false;
        ws.arena.browser_tab = Browser::MidiMap;
        ws.arena.show_midi_map = true;
        dock.sync(&ws);
        assert!(dock.transient(&ws, hidden));
        let mut shown = Arrangement::default();
        dock.include_browser(&ws, &mut shown);
        assert_eq!(shown, Arrangement::default());
        dock.reveal(&mut ws, Browser::Files, true, false);
        assert_eq!(ws.arena.browser_tab, Browser::MidiMap);
        ws.arena.show_midi_map = false;
        assert!(!dock.transient(&ws, hidden));
        dock.page = Some(Clip);
        dock.reveal(&mut ws, Browser::Sources, true, true);
        assert_eq!(dock.page, Some(Library(Browser::Sources)));
        ws.mode = StudioMode::OnAir;
        dock.sync(&ws);
        assert!(!dock.transient(&ws, hidden));
        assert_eq!(dock.page, None);
    }

    #[test]
    fn narrow_rails_reserve_return_controls_before_choosing_labels() {
        for english in [true, false] {
            assert_eq!(tab_face(240., 6, 1, false, english), TabFace::Icon);
            assert_eq!(
                tab_face(260., LIBRARY.len(), 2, false, english),
                TabFace::Icon
            );
            assert_eq!(
                tab_face(1920., EXPANDED.len(), 0, true, english),
                TabFace::Full
            );
        }
        assert_eq!(tab_face(960., EXPANDED.len(), 0, true, true), TabFace::Icon);
        assert_eq!(
            tab_face(960., EXPANDED.len(), 0, true, false),
            TabFace::Short
        );
        assert_eq!(
            tab_face(430., LIBRARY.len(), 1, false, false),
            TabFace::Short
        );
        assert_eq!(
            tab_face(430., LIBRARY.len(), 2, false, false),
            TabFace::Icon
        );
    }

    #[test]
    fn both_editor_rails_use_distinct_embedded_icons_and_keep_generators_separate() {
        use gpui::AssetSource;
        for pages in [&LIBRARY[..], expanded_list(true), expanded_list(false)] {
            let mut seen = std::collections::HashSet::new();
            for page in pages {
                assert!(seen.insert(page.icon()));
                assert!(crate::icons::StudioAssets
                    .load(page.icon())
                    .unwrap()
                    .is_some());
            }
            let create = Library(Browser::Generators);
            let inputs = Library(Browser::Sources);
            assert!(pages.contains(&create) && pages.contains(&inputs));
            assert_eq!(cycle(pages, create, false), inputs);
            assert_eq!(cycle(pages, inputs, true), create);
        }
    }

    #[test]
    fn library_and_rack_merge_only_in_the_tall_editor() {
        assert_ne!(LIBRARY[1], INSPECT[2]);
        assert_eq!(LIBRARY[1].expand(), INSPECT[2]);
        for perform in [true, false] {
            let order = expanded_list(perform);
            assert!(!order.contains(&LIBRARY[1]));
            assert_eq!(order.contains(&Pads), perform);
            let mut page = Clip;
            for _ in 0..order.len() {
                page = cycle(order, page, false);
            }
            assert_eq!(page, Clip);
            assert_eq!(cycle(order, Clip, true), *order.last().unwrap());
        }
    }
    #[test]
    fn naming_protects_its_inspector_but_not_the_adjacent_browser() {
        for page in expanded_list(true).iter().copied() {
            assert_eq!(page.hides_fx_name(true), page != Tools(Inspector::Effects));
        }
        assert!(!Library(Browser::Effects).expand().hides_fx_name(true));
        assert!(!Library(Browser::Files).hides_fx_name(false));
        assert!(Library(Browser::MidiMap).hides_fx_name(false));
        assert!(Clip.hides_fx_name(false));
        assert!(Pads.hides_fx_name(false));
        assert!(!Tools(Inspector::Effects).hides_fx_name(false));
    }

    #[test]
    fn even_a_laptop_keeps_both_fx_panes_and_two_full_monitors() {
        for w in [960., 1024., 1160., 1280., 1536., 1920., 3840.] {
            for h in [600., 720., 900., 1080., 2160.] {
                for fx in [false, true] {
                    let (m, a, b) = focus_sizes(w, h, fx);
                    assert!(m >= 300. && b >= 260.);
                    assert!(if fx { a >= 260. } else { a == 0. });
                    assert!((m + a + b - w).abs() < 0.01);
                    assert!(m * 9. / 8. + 52. <= h - 125.);
                }
            }
        }
    }
}
