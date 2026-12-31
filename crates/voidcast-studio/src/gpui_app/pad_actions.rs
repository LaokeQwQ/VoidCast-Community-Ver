//! One set of clip commands for the menu bar, grid menus and shortcuts.
//! Coordinates alone do not identify a clip: a relink can reuse the same pad.
use super::*;

pub(super) type Origin = (u16, u16, u64, u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Copy,
    Paste,
    Clone,
    Properties,
}

impl Action {
    pub(super) fn shortcut(key: &str) -> Option<Self> {
        match key {
            "c" => Some(Self::Copy),
            "v" => Some(Self::Paste),
            "d" => Some(Self::Clone),
            "i" => Some(Self::Properties),
            _ => None,
        }
    }

    pub(super) fn item(
        self,
        view: &Entity<VoidCastStudioView>,
        origin: Option<Origin>,
        enabled: bool,
        cx: &App,
    ) -> PopupMenuItem {
        let desk = view.read(cx);
        let (label, key, icon) = match self {
            Self::Copy => (desk.tr(crate::msg::shared::COPY), "C", "icons/copy.svg"),
            Self::Paste if desk.pad_clipboard.is_group(&desk.workspace) => (desk.tr(crate::msg::pad_actions::PASTE_RANGE), "V", "icons/paste.svg"),
            Self::Paste => (desk.tr(crate::msg::shared::PASTE), "V", "icons/paste.svg"),
            Self::Clone => (
                desk.tr(crate::msg::pad_actions::CLONE_EMPTY_PAD),
                "D",
                "icons/clone.svg",
            ),
            Self::Properties => (desk.tr(crate::msg::shared::PROPERTIES), "I", "icons/sliders.svg"),
        };
        let p = desk.theme.palette;
        if !enabled {
            let reason = match self {
                Self::Paste if !desk.has_pad_copy() => desk.tr(crate::msg::pad_actions::COPY_PAD_FIRST),
                Self::Paste if origin.is_none() => desk.tr(crate::msg::pad_actions::SELECT_EMPTY_PAD),
                Self::Paste => desk.tr(crate::msg::pad_actions::CANT_PASTE_HERE),
                _ => desk.tr(crate::msg::pad_actions::SELECT_PAD),
            };
            return context_ui::unavailable(p, label, reason);
        }
        let (label, plan): (SharedString, _) = if self == Self::Clone {
            let Some(dest) = origin.and_then(|src| clip_menu::ClonePlan::new(&desk.workspace, src))
            else {
                return context_ui::unavailable(
                    p,
                    desk.tr(crate::msg::shared::CLONE),
                    desk.tr(crate::msg::pad_actions::NO_SUITABLE_PAD),
                );
            };
            (
                format!("{} {}", desk.tr(crate::msg::pad_actions::CLONE), dest.address()).into(),
                Some(dest),
            )
        } else {
            (label.into(), None)
        };
        let hint = if origin.is_some_and(|src| !clip_menu::shortcut_applies(&desk.workspace, src)) {
            String::new()
        } else {
            let modifier = if cfg!(target_os = "macos") {
                "⌘"
            } else {
                "Ctrl+"
            };
            format!("{modifier}{key}")
        };
        let view = view.downgrade();
        context_ui::action(p, icon, label, hint).on_click(move |_, window, cx| {
            let _ = view.update(cx, |this, cx| {
                this.focus_handle.focus(window);
                if plan.is_some_and(|dest| !dest.current(&this.workspace)) {
                    this.flash(this.tr(crate::msg::pad_actions::DESTINATION_CHANGED_CHOOSE_AGAIN));
                    cx.notify();
                    return;
                }
                this.run_pad_action(self, origin, window, cx);
            });
        })
    }
}

pub(super) fn current(ws: &StudioWorkspace, (layer, col, project, epoch): Origin) -> bool {
    let first = ws.deck_start();
    project == ws.arena.project_generation
        && (first..first + DECK_COLUMNS).contains(&col)
        && ws.track_role(layer).is_some()
        && ws
            .clip_matrix
            .slot(layer, col)
            .is_some_and(|s| s.transport.media_epoch == epoch)
}

impl VoidCastStudioView {
    pub(super) fn pad_grid_ready(&self, origin: Origin) -> bool {
        current(&self.workspace, origin) && self.context_editable()
    }

    pub(super) fn run_pad_action(
        &mut self,
        action: Action,
        origin: Option<Origin>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.context_editable() {
            return;
        }
        if self.selecting() {
            let key = match action { Action::Copy => "c", Action::Paste => "v", Action::Clone => "d", Action::Properties => "i" };
            self.region_key(key, window, cx);
            return;
        }
        match action {
            Action::Copy => self.copy_pad(origin, cx),
            Action::Paste => self.paste_pad(origin, cx),
            Action::Clone => self.duplicate_pad(origin, cx),
            Action::Properties => self.open_pad_properties(origin, window, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_shortcuts_are_unambiguous_and_leave_other_keys_alone() {
        for (key, command) in [
            ("c", Action::Copy),
            ("v", Action::Paste),
            ("d", Action::Clone),
            ("i", Action::Properties),
        ] {
            assert_eq!(Action::shortcut(key), Some(command));
        }
        for key in ["q", "s", "b", "f5", "escape", "enter", ""] {
            assert_eq!(Action::shortcut(key), None);
        }
    }
}
