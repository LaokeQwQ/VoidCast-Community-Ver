//! Operator-only presentation state. None of it changes Program pixels, a
//! projector, another transport or the saved show. It survives a close/reopen.
use super::*;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowFit {
    #[default]
    Contain,
    Cover,
    Pixel,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Presentation {
    pub(super) fit: WindowFit,
    pub(super) gray: bool,
}

impl StageOutputChannel {
    fn presentation(&self) -> Presentation {
        *self.presentation.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn stage_presentation(&self) -> Presentation {
        if self.is_fullscreen() {
            Presentation::default()
        } else {
            self.presentation()
        }
    }

    pub(crate) fn window_fit(&self) -> WindowFit {
        self.presentation().fit
    }

    pub(crate) fn window_matte(&self) -> bool {
        self.presentation().gray
    }

    pub(crate) fn set_window_fit(&self, fit: WindowFit) {
        self.change_presentation(|p| p.fit = fit);
    }

    pub(crate) fn set_window_matte(&self, gray: bool) {
        self.change_presentation(|p| p.gray = gray);
    }

    fn change_presentation(&self, change: impl FnOnce(&mut Presentation)) {
        {
            let mut selected = self.presentation.lock().unwrap_or_else(|e| e.into_inner());
            let previous = *selected;
            change(&mut selected);
            if previous == *selected {
                return;
            }
        }
        // A paused frame has no future dispatch to invalidate the window.
        // Reuse the single pending notification; don't discard its atlas tile.
        if let Ok(mut slot) = self.mailbox.lock() {
            if self.is_open() && !self.is_fullscreen() && slot.repaint == Repaint::Idle {
                slot.repaint = Repaint::Ready;
            }
        }
    }

    pub(crate) fn take_window_error(&self) -> Option<String> {
        self.window_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn window_error(&self, session: u64, error: String) {
        let mut slot = self.window_error.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_current(session) {
            *slot = Some(error);
        }
    }

    // Report a continuous atlas/upload failure once, and permit another report
    // after recovery. A late paint must not alter the replacement window.
    pub(super) fn paint_result(&self, session: u64, error: Option<String>) {
        let Ok(mut slot) = self.mailbox.lock() else {
            return;
        };
        if !self.is_current(session) {
            return;
        }
        let previously_failed = std::mem::replace(&mut slot.paint_failed, error.is_some());
        drop(slot);
        if let Some(reason) = error.filter(|_| !previously_failed) {
            self.window_error(session, format!("Stage frame could not be drawn: {reason}"));
        }
    }

    // The typed GPUI handle is not an HWND. Publish only after the initial
    // destination check and non-activating show have both succeeded.
    pub(super) fn register_shown(
        &self,
        session: u64,
        stage: gpui::WindowHandle<StageOutputWindow>,
    ) {
        self.update_visibility(session, true);
        if let Ok(mut slot) = self.mailbox.lock() {
            if self.is_current(session) && !self.is_fullscreen() {
                slot.shown_window = Some(stage);
            }
        }
    }

    fn windowed_session(&self, session: u64) -> bool {
        self.is_current(session) && !self.is_fullscreen()
    }

    /// Return whether an explicit operator request was scheduled, not whether
    /// the OS has completed the restore. Never activate or seek a window by title.
    pub(crate) fn reveal_windowed(&self, session: u64, cx: &App) -> bool {
        let Some(stage) = self.mailbox.lock().ok().and_then(|slot| slot.shown_window) else {
            return false;
        };
        if !self.topmost_supported() || !self.windowed_session(session) {
            return false;
        }
        let channel = self.clone();
        cx.spawn(async move |cx| {
            let current = || channel.windowed_session(session);
            if !current() {
                return;
            }
            // Acquire a live native window on its UI thread. Finish the GPUI
            // update before a native restore can dispatch resize/move callbacks.
            let result = stage.update(cx, |view, window, cx| {
                if !current() || view.generation != session {
                    return Err("Stage window changed.".to_owned());
                }
                level::prepare_restore(view, window, cx)
            });
            if !current() {
                return;
            }
            let restored = match result {
                Ok(Ok(restore)) => restore(),
                Ok(Err(error)) => Err(error),
                Err(_) => Err("Stage window is no longer available.".to_owned()),
            };
            if let Err(error) = restored {
                channel.window_error(session, error);
            } else if current() {
                let _ = stage.update(cx, |view, _, cx| {
                    if view.generation == session && current() {
                        channel.update_visibility(session, true);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_controls_repaint_even_when_paused_and_never_change_projection() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "window", false);
        let session = stage.session().unwrap();
        assert_eq!(stage.window_fit(), WindowFit::Contain);
        assert!(!stage.window_matte());
        stage.set_window_fit(WindowFit::Contain);
        assert!(stage.mailbox.lock().unwrap().repaint == Repaint::Idle);
        stage.set_window_fit(WindowFit::Cover);
        assert!(stage.mailbox.lock().unwrap().repaint == Repaint::Ready);
        stage.mailbox.lock().unwrap().repaint = Repaint::Requested;
        stage.set_window_matte(true);
        assert!(stage.mailbox.lock().unwrap().repaint == Repaint::Requested);
        assert!(matches!(
            stage.poll_frame(session, None),
            StagePoll::Unchanged
        ));
        assert!(stage.stage_presentation().gray);
        assert_eq!(stage.stage_presentation().fit, WindowFit::Cover);
        stage.close();
        stage.begin_window(None, "projection", true);
        stage.set_window_fit(WindowFit::Pixel);
        assert_eq!(stage.stage_presentation(), Presentation::default());
        assert!(stage.mailbox.lock().unwrap().repaint == Repaint::Idle);
        stage.close();
        stage.begin_window(None, "next window", false);
        assert_eq!(stage.stage_presentation().fit, WindowFit::Pixel);
        assert!(stage.window_matte());
    }

    #[test]
    fn window_restore_and_image_failure_are_generation_scoped() {
        let stage = StageOutputChannel::new();
        stage.begin_window(None, "window", false);
        let first = stage.session().unwrap();
        assert!(stage.windowed_session(first));
        stage.paint_result(first, Some("atlas".into()));
        assert!(stage.take_window_error().unwrap().contains("atlas"));
        stage.paint_result(first, Some("retry".into()));
        assert!(stage.take_window_error().is_none());
        stage.paint_result(first, None);
        stage.paint_result(first, Some("new".into()));
        assert!(stage.take_window_error().unwrap().contains("new"));
        stage.close();
        assert!(!stage.windowed_session(first));
        stage.begin_window(None, "projector", true);
        assert!(!stage.windowed_session(stage.session().unwrap()));
        stage.close();
        stage.begin_window(None, "replacement", false);
        assert!(!stage.windowed_session(first));
        stage.paint_result(first, Some("old".into()));
        stage.window_error(first, "old restore".into());
        assert!(stage.take_window_error().is_none());
        assert!(!stage.mailbox.lock().unwrap().paint_failed);
    }
}
