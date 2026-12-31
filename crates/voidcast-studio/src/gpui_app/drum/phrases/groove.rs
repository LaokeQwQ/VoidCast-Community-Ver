//! Timing edits share the draft's undo history and private preview. The menu
//! never builds a candidate, changes the transport, or edits a saved slot.
use super::*;
use gpui_component::menu::PopupMenu;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    project: u64,
    deck: u16,
    slot: usize,
    revision: u64,
    page: Page,
}

impl Target {
    fn read(view: &VoidCastStudioView) -> Option<Self> {
        let desk = &view.phrases;
        if !view.editing_phrases()
            || !view.context_editable()
            || !view.phrase_surface_allowed()
            || desk.book.busy()
            || desk.project != view.workspace.arena.project_generation
            || !view
                .workspace
                .arena
                .drum
                .phrase_safe(desk.selected().phrase()?)
        {
            return None;
        }
        Some(Self {
            project: desk.project,
            deck: view.workspace.deck_start(),
            slot: desk.slot,
            revision: desk.revision,
            page: desk.page,
        })
    }
}

fn menu(
    menu: PopupMenu,
    owner: &Entity<VoidCastStudioView>,
    target: Target,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let view = owner.read(cx);
    if Target::read(view) != Some(target) {
        return menu;
    }
    let p = view.theme.palette;
    let mut menu = context_ui::panel(
        menu,
        p,
        view.tr(crate::msg::performance::SNAP_SWING),
        format!("{} · {}", LETTERS[target.slot], view.tr(crate::msg::performance::DRAFT_GROOVE)),
    )
    .min_w(px(334.));

    // Straight settings vary the pull towards the grid. Swing settings
    // fully apply their chosen ratio, not a second percentage of pull.
    for (zh, en, strength, swing) in [
        (crate::msg::performance::TIGHTEN.0, crate::msg::performance::TIGHTEN.1, 50, 50),
        (crate::msg::performance::SNAP_GRID.0, crate::msg::performance::SNAP_GRID.1, 100, 50),
        (crate::msg::performance::LIGHT_SWING.0, crate::msg::performance::LIGHT_SWING.1, 100, 60),
        (crate::msg::performance::TRIPLET_SWING.0, crate::msg::performance::TRIPLET_SWING.1, 100, 66),
        (crate::msg::performance::HEAVY_SWING.0, crate::msg::performance::HEAVY_SWING.1, 100, 75),
    ] {
        if swing == 60 {
            menu = menu.separator();
        }
        let weak = owner.downgrade();
        let (icon, percent) = if swing == 50 {
            ("icons/grid.svg", strength)
        } else {
            ("icons/clock.svg", swing)
        };
        let item = context_ui::action(p, icon, view.t(zh, en), format!("{percent}%"));
        menu = menu.item(item.on_click(move |_, window, cx| {
            let _ = weak.update(cx, |this, cx| {
                if window.is_window_active() && Target::read(this) == Some(target) {
                    this.edit_phrase(Edit::Groove { strength, swing }, window, cx);
                }
            });
        }));
    }

    let undo = view.tr(crate::msg::performance::KEEPS_STRENGTH_DURATION_UNDO_RESTORE);
    let clash = view.tr(crate::msg::performance::OVERLAPPING_HITS_KEEP_THEIR_ORIGINAL_TIMING);
    menu.separator().item(
        PopupMenuItem::element(move |_, _| {
            v_flex()
                .flex_1()
                .min_w_0()
                .py(px(4.))
                .gap(px(2.))
                .text_color(to_gpui_rgb(p.arena_text()))
                .text_size(crate::theme::compact_px(11.5))
                .line_height(px(17.))
                .child(div().child(undo))
                .child(div().child(clash))
        })
        .disabled(true),
    )
}

impl VoidCastStudioView {
    pub(in crate::gpui_app::drum) fn phrase_groove_key(
        &self,
        half: f32,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let weak = cx.weak_entity();
        let button = self
            .keycap("phrase-groove", self.tr(crate::msg::performance::GROOVE), false)
            .w(px(84.))
            .h(px(half))
            .px(px(2.))
            .rounded(px(6.))
            .text_size(crate::theme::compact_px(12.))
            .child(icon_svg(
                "icons/chevron-down.svg",
                px(11.),
                self.theme.palette.arena_muted(),
            ));
        let Some(target) = Target::read(self) else {
            return button.opacity(0.42).cursor_default();
        };
        button.studio_choice(cx, move |popup, _, cx| {
            let Some(owner) = weak.upgrade() else {
                return popup;
            };
            menu(popup, &owner, target, cx)
        })
    }
}
