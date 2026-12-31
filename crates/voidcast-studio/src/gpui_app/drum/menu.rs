//! A right click configures one voice. It never goes through a strike,
//! arms the automatic player, or changes the four-beat take.
use super::profile::Patch;
use super::*;
use crate::fx::{ids::BEAT_STROBE, pads::QUICK_EFFECTS};
use gpui_component::menu::PopupMenu;

const LEVELS: &[u16] = &[50, 75, 100, 125, 150, 200];
const TAILS: &[u16] = &[0, 50, 100, 150, 200];

#[derive(Clone, Copy)]
enum Edit {
    Details,
    Picker,
    Bind(Option<u8>),
    Level(u16),
    Tail(u16),
}

#[derive(Clone)]
struct PadMenu {
    view: gpui::WeakEntity<VoidCastStudioView>,
    project: u64,
    index: usize,
    patch: Patch,
}

fn unchanged(project: u64, index: usize, patch: Patch, desk: &PadDesk, generation: u64) -> bool {
    project == generation
        && patch.auto.pad == index
        && desk.profile.patches.get(index) == Some(&patch)
}

impl PadMenu {
    fn item(&self, item: PopupMenuItem, edit: Edit) -> PopupMenuItem {
        let target = self.clone();
        item.on_click(move |_, window, cx| {
            let _ = target.view.update(cx, |this, cx| {
                if !window.is_window_active() || !this.context_editable() {
                    return;
                }
                this.focus_handle.focus(window);
                let index = target.index;
                if !unchanged(
                    target.project,
                    index,
                    target.patch,
                    &this.pad_desk,
                    this.workspace.arena.project_generation,
                ) {
                    this.flash(this.tr(crate::msg::performance::PAD_CHANGED_OPEN_ITS_MENU_AGAIN));
                    cx.notify();
                    return;
                }
                // Opening the full editor cancels local input. Never cut a
                // held key or tail arriving between right-click and selection.
                if matches!(edit, Edit::Details | Edit::Picker)
                    && this.workspace.arena.drum.manual_active()
                {
                    this.flash(this.tr(crate::msg::performance::RELEASE_PADS_LET_THEM_FADE));
                    cx.notify();
                    return;
                }
                if !matches!(edit, Edit::Details) {
                    if let Some(reason) = this.binding_block(index) {
                        this.flash(reason);
                        cx.notify();
                        return;
                    }
                }
                let mut cfg = target.patch.manual;
                match edit {
                    Edit::Details | Edit::Picker => {
                        this.open_pad_editor(index, window, cx);
                        if this.pad_editor_open() {
                            this.pad_desk.choosing_effect = matches!(edit, Edit::Picker);
                        }
                        return;
                    }
                    Edit::Bind(effect) => return this.bind_drum_effect(index, effect, cx),
                    Edit::Level(percent) => cfg.strength = percent,
                    Edit::Tail(percent) => cfg.tail = percent,
                }
                if cfg != target.patch.manual && this.save_manual_pad_config(index, cfg, cx) {
                    this.pad_desk.confirm = None;
                    let label = if matches!(edit, Edit::Level(_)) {
                        this.tr(crate::msg::performance::FX_LEVEL)
                    } else {
                        this.tr(crate::msg::performance::RELEASE)
                    };
                    let value = if matches!(edit, Edit::Level(_)) {
                        cfg.strength
                    } else {
                        cfg.tail
                    };
                    this.flash(format!("{} · {label} {value}%", DRUM_PADS[index].key));
                }
            });
        })
    }
}

pub(super) fn popup(
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
    view: &Entity<VoidCastStudioView>,
    project: u64,
    index: usize,
) -> PopupMenu {
    let desk = view.read(cx);
    if !desk.context_editable()
        || desk.capture_path.is_some()
        || desk.workspace.arena.project_generation != project
        || desk.workspace.arena.show_midi_map
        || desk.pad_desk.mouse.is_some()
    {
        return menu;
    }
    let Some(&patch) = desk.pad_desk.profile.patches.get(index) else {
        return menu;
    };
    let target = PadMenu {
        view: view.downgrade(),
        project,
        index,
        patch,
    };
    let p = desk.theme.palette;
    let pad = &DRUM_PADS[index];
    let original = pad.label(desk.prefs.english);
    let title = patch.effect.map_or(original, |id| desk.pad_effect_name(id));
    let badge = if patch.effect == Some(BEAT_STROBE) {
        format!("{} · {}", pad.key, desk.tr(crate::msg::performance::MANUAL_ONLY_MENU))
    } else {
        pad.key.to_owned()
    };
    let menu = context_ui::panel(menu, p, title, badge).item(target.item(
        context_ui::action(
            p,
            "icons/settings.svg",
            desk.tr(crate::msg::performance::EDIT_PAD),
            "",
        ),
        Edit::Details,
    ));
    if desk.binding_block(index).is_some() {
        let reason = if desk.workspace.arena.show_test_card {
            desk.tr(crate::msg::performance::CLOSE_TEST_CARD_FIRST)
        } else if desk.has_outputs() {
            desk.tr(crate::msg::performance::STOP_OUTPUT_CHANGE_FX)
        } else if desk.auto_drum.enabled() || desk.pad_loop_busy() {
            desk.tr(crate::msg::performance::STOP_AUTOMATIC_HITS_LOOPS)
        } else {
            desk.tr(crate::msg::performance::WAIT_PAD_FADE)
        };
        return menu.item(context_ui::action(p, "icons/lock.svg", reason, "").disabled(true));
    }

    let quick = QUICK_EFFECTS.map(|id| (id, desk.pad_effect_name(id)));
    let change = desk.tr(crate::msg::performance::CHANGE_EFFECT);
    let all = desk.tr(crate::msg::performance::ALL_EFFECTS);
    let restore = desk.tr(crate::msg::performance::RESTORE_ORIGINAL_FX);
    let values = [
        (
            "icons/zap.svg",
            desk.tr(crate::msg::performance::FX_LEVEL),
            patch.manual.strength,
            LEVELS,
            Edit::Level as fn(u16) -> Edit,
        ),
        (
            "icons/clock.svg",
            desk.tr(crate::msg::performance::RELEASE),
            patch.manual.tail,
            TAILS,
            Edit::Tail as fn(u16) -> Edit,
        ),
    ];
    let effects = target.clone();
    let mut menu = menu.submenu_with_icon(
        Some(context_ui::icon("icons/sparkles.svg")),
        change,
        window,
        cx,
        move |mut menu, _, _| {
            for (id, name) in quick {
                let item = PopupMenuItem::new(name).checked(patch.effect == Some(id));
                menu = menu.item(effects.item(item, Edit::Bind(Some(id))));
            }
            menu.separator().item(effects.item(
                context_ui::action(p, "icons/sliders.svg", all, ""),
                Edit::Picker,
            ))
        },
    );
    if patch.effect.is_some() {
        menu = menu.item(target.item(
            context_ui::action(p, "icons/refresh.svg", restore, original),
            Edit::Bind(None),
        ));
    }
    menu = menu.separator();
    for (icon, label, current, options, command) in values {
        let target = target.clone();
        menu = menu.submenu_with_icon(
            Some(context_ui::icon(icon)),
            format!("{label} · {current}%"),
            window,
            cx,
            move |menu, _, _| {
                options.iter().fold(menu.min_w(px(100.)), |menu, &percent| {
                    let item =
                        PopupMenuItem::new(format!("{percent}%")).checked(current == percent);
                    menu.item(target.item(item, command(percent)))
                })
            },
        );
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_menu_cannot_retarget_a_key_project_or_changed_patch() {
        let mut desk = PadDesk::default();
        let key = 2;
        let patch = desk.profile.patches[key];
        assert!(unchanged(5, key, patch, &desk, 5));
        assert!(!unchanged(5, key, patch, &desk, 6));
        assert!(!unchanged(5, key + 1, patch, &desk, 5));
        desk.profile.patches[key].effect = Some(crate::fx::FRAME_ZOOM);
        assert!(!unchanged(5, key, patch, &desk, 5));
        desk.profile.patches[key] = patch;
        desk.profile.patches[key].manual.strength += 1;
        assert!(!unchanged(5, key, patch, &desk, 5));
    }

    #[test]
    fn shortcuts_use_distinct_non_strobe_effects_and_reversible_levels() {
        for (i, &id) in QUICK_EFFECTS.iter().enumerate() {
            assert!(usize::from(id) < crate::fx::COUNT && id != BEAT_STROBE);
            assert!(!QUICK_EFFECTS[..i].contains(&id));
        }
        for values in [LEVELS, TAILS] {
            assert!(values.contains(&100));
            assert!(values.iter().all(|&percent| percent <= 200));
            assert!(values.windows(2).all(|pair| pair[0] < pair[1]));
        }
    }
}
