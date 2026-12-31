//! A shortcut is an explicit start or stop, never a toggle. Only a verified
//! external 1:1 fullscreen destination can skip the normal confirmation.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::gpui_app) struct StageShortcut {
    project: u64,
    sessions: on_air::Sessions,
    stage: Option<u64>,
    size: [u32; 2],
    delay: u16,
    picture: Picture,
    input: Option<u16>,
    layers: OutputLayers,
    ready: bool,
}

impl StageShortcut {
    fn can_open(self, now: Self, other_display: bool, pixels: Option<[u32; 2]>) -> bool {
        self == now
            && self.ready
            && self.stage.is_none()
            && self.picture == Picture::Program
            && other_display
            && pixels == Some(self.size)
    }

    pub(super) fn can_close(self, project: u64, stage: Option<u64>) -> bool {
        self.project == project && self.stage.is_some() && self.stage == stage
    }
}

impl VoidCastStudioView {
    /// Opening Stage deliberately leaves native focus on the desk. Never let
    /// blind presses hit the matrix, a text field or a control behind Stage.
    /// The emergency cut already ran before this capture hook.
    pub(in crate::gpui_app) fn covered_stage_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.stage_output.mask_closed_repeat(ev) {
            window.prevent_default();
            cx.stop_propagation();
            return true;
        }

        let Some(session) = self.stage_output.covered_session(window, cx) else {
            return false;
        };
        let key = ev.keystroke.key.as_str();
        if key == "escape"
            && self.show_guard.reviewing()
            && !ev.is_held
            && !ev.keystroke.modifiers.modified()
        {
            // Honour a native request to quit Studio: let the existing review
            // consume Escape without arming or dismissing the projector.
            self.stage_output.cancel_console_exit();
            return false;
        }

        window.prevent_default();
        cx.stop_propagation();
        if !window.is_window_active() {
            self.stage_output.cancel_console_exit();
        } else if crate::stage_output::pad_stop_shortcut(ev) {
            self.stage_output.cancel_console_exit();
            self.stop_pad_performance(ev, cx);
        } else if matches!(key, "escape" | "f4") {
            self.stage_output.console_key(session, ev);
            cx.notify();
        }
        true
    }

    pub(in crate::gpui_app) fn covered_stage_key_up(
        &mut self,
        ev: &gpui::KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(ev.keystroke.key.as_str(), "escape" | "f4") {
            return;
        }
        let Some(session) = self.stage_output.covered_session(window, cx) else {
            self.stage_output.cancel_console_exit();
            return;
        };
        if window.is_window_active() {
            self.stage_output.console_key_up(session, &ev.keystroke);
        } else {
            self.stage_output.cancel_console_exit();
        }
        cx.stop_propagation();
    }

    pub(in crate::gpui_app) fn stage_shortcut(&self) -> StageShortcut {
        let arena = &self.workspace.arena;
        StageShortcut {
            project: arena.project_generation,
            sessions: self.output_sessions(),
            stage: self.stage_output.session(),
            size: arena.program_size(),
            delay: self.prefs.output_delay_ms,
            picture: self.output_picture(),
            input: self.gpu.live_input_layer(),
            layers: OutputLayers::capture(&self.workspace),
            ready: self.context_editable()
                && !self.editing_phrases()
                && arena.program_size() == self.prefs.program_size
                && self.output_start_blocker().is_none(),
        }
    }

    fn stage_shortcut_allowed(&self, window: &mut Window) -> bool {
        window.is_window_active()
            && self.workspace.mode == StudioMode::Authoring
            && self.drawer.is_none()
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.show_splash
    }

    pub(in crate::gpui_app) fn close_stage_shortcut(
        &mut self,
        snapshot: StageShortcut,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.stage_shortcut_allowed(window) {
            return;
        }
        // A bad picture or a changed NDI session must not prevent closing Stage.
        if snapshot.can_close(
            self.workspace.arena.project_generation,
            self.stage_output.session(),
        ) {
            self.stage_output.close();
        } else {
            self.flash(self.tr(crate::msg::output_settings::STAGE_CHANGED_SELECT_AGAIN));
        }
        cx.notify();
    }

    pub(in crate::gpui_app) fn run_stage_shortcut(
        &mut self,
        snapshot: StageShortcut,
        target: Option<&DisplayTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.stage_shortcut_allowed(window) {
            return;
        }
        let now = self.stage_shortcut();
        if snapshot.project != now.project || snapshot.stage != now.stage {
            self.flash(self.tr(crate::msg::output_settings::SHOW_STAGE_CHANGED_SELECT_DISPLAY_AGAIN));
            cx.notify();
            return;
        }
        let console = window.display(cx).map(|d| d.id());
        let displays = enumerate_displays(cx);
        let action = match target {
            Some(d) if d.can_project() && displays.contains(d) => {
                // open_stage forces fresh native enumeration, including panel
                // identity; never resolve a stale item by display index alone.
                if snapshot.can_open(now, console.is_some_and(|id| id != d.id), d.pixel_size()) {
                    self.open_stage(Some(d), cx);
                    cx.notify();
                    return;
                }
                Some(Action::Fullscreen(d.clone()))
            }
            Some(_) => None,
            // A movable check window belongs on the operator's display. Never
            // let "no target" mean "pick the first projector".
            None => displays
                .into_iter()
                .find(|d| Some(d.id) == console)
                .map(Action::Window),
        };
        self.open_output_settings(window, cx);
        if !self.editing_outputs() {
            return;
        }
        self.select_output_section(Channel::Stage, window, cx);
        if now.stage.is_some() {
            self.flash(self.tr(crate::msg::output_settings::CLOSE_STAGE_BEFORE_SWITCHING_DISPLAY_MODE));
            return;
        }
        let Some(action) = action else {
            self.flash(self.tr(crate::msg::output_settings::CANNOT_VERIFY_THAT_DISPLAY_SELECT_AGAIN));
            return;
        };
        self.output_settings.preferred_stage = Some(action.clone());
        let request = self.output_request(action);
        // A busy Stage gets a highlighted destination, never an armed retry.
        if !self.accepts_output_request(&request, cx) {
            return;
        }
        let ticket = Pending {
            operator_screen: matches!(&request.action, Action::Fullscreen(d) if console.is_none_or(|id| id == d.id)),
            request,
            issued: Instant::now(),
        };
        // Opening settings initializes the dimension inputs. Their Change
        // events cancel old requests; arm the new confirmation after them.
        cx.defer_in(window, move |this, window, cx| {
            if window.is_window_active()
                && this.output_settings.pending.is_none()
                && this.output_settings.preferred_stage.as_ref() == Some(&ticket.request.action)
                && this.accepts_output_request(&ticket.request, cx)
            {
                this.output_settings.pending = Some(ticket);
                cx.notify();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> StageShortcut {
        StageShortcut {
            project: 12,
            sessions: on_air::Sessions::default(),
            stage: None,
            size: [1920, 1080],
            delay: 0,
            picture: Picture::Program,
            input: None,
            layers: Default::default(),
            ready: true,
        }
    }

    #[test]
    fn one_click_only_on_a_verified_matching_external_screen() {
        let s = ready();
        let pixels = Some(s.size);
        assert!(s.can_open(s, true, pixels));
        assert!(!s.can_open(s, false, pixels));
        assert!(!s.can_open(s, true, None));
        assert!(!s.can_open(s, true, Some([3840, 2160])));
        for risky in [
            StageShortcut { ready: false, ..s },
            StageShortcut {
                stage: Some(42),
                ..s
            },
            StageShortcut {
                picture: Picture::MasterDown,
                ..s
            },
            StageShortcut {
                picture: Picture::NoBackdrop,
                ..s
            },
            StageShortcut {
                picture: Picture::Held,
                ..s
            },
            StageShortcut {
                picture: Picture::Black,
                ..s
            },
            StageShortcut {
                picture: Picture::Fallback,
                ..s
            },
            StageShortcut {
                picture: Picture::Test,
                ..s
            },
        ] {
            assert!(!risky.can_open(risky, true, pixels));
            assert!(!risky.can_open(s, true, pixels));
            assert!(!s.can_open(risky, true, pixels));
        }
        for changed in [
            StageShortcut { project: 13, ..s },
            StageShortcut {
                sessions: on_air::Sessions::test_stage(3),
                ..s
            },
            StageShortcut {
                input: Some(1),
                ..s
            },
            StageShortcut { delay: 250, ..s },
        ] {
            assert!(!s.can_open(changed, true, pixels));
        }
    }

    #[test]
    fn closing_targets_only_the_painted_session_even_when_not_ready() {
        let s = StageShortcut {
            stage: Some(3),
            ready: false,
            ..ready()
        };
        assert!(s.can_close(12, Some(3)));
        assert!(!s.can_close(12, None));
        assert!(!s.can_close(13, Some(3)));
        assert!(!s.can_close(12, Some(4)));
        assert!(!ready().can_close(12, None));
    }
}
