//! A manual source change is a two-step handoff. Re-check the target's
//! identity off the UI thread *before* relinquishing a healthy live route.
//! This is metadata only; it never opens two capture streams. Pad presses
//! remain immediate and supersede any pending transfer.
use super::*;

pub(super) struct Check {
    pub(super) input: AudioInputSource,
    pub(super) from_shelf: bool,
    pub(super) scanner: Scanner,
}

fn contains(list: &Devices, source: &AudioInputSource) -> bool {
    let mut matched = list.entries.iter().filter(|row| {
        if row.backend != source.backend || row.name != source.device {
            return false;
        }
        // Windows process loopback revalidates the visible executable too.
        // Other stable IDs may have been renamed by the operator.
        #[cfg(windows)]
        if source.backend == AudioInputBackend::AppOutput {
            return row.host == source.host;
        }
        source.backend.uses_display_name() || row.host == source.host
    });
    matched.next().is_some() && matched.next().is_none()
}

impl Panel {
    pub(in crate::gpui_app::capture_input) fn testing(&self) -> bool {
        self.desired
            .as_ref()
            .is_some_and(|r| r.owner == Owner::Monitor && !r.source.continuous)
    }

    pub(in crate::gpui_app::capture_input) fn checking(&self) -> Option<&AudioInputSource> {
        self.pending_switch.as_ref().map(|check| &check.input)
    }

    pub(in crate::gpui_app::capture_input) fn cancel_switch(&mut self) {
        self.pending_switch = None;
    }

    pub(super) fn close_pending_monitor(&mut self) {
        if self
            .pending_switch
            .as_ref()
            .is_some_and(|check| !check.from_shelf && !check.input.continuous)
        {
            self.cancel_switch();
        }
    }

    pub(in crate::gpui_app::capture_input) fn check_switch(
        &mut self,
        source: &AudioInputSource,
        from_shelf: bool,
    ) -> Result<bool, Issue> {
        if self.checking() == Some(source) {
            return Ok(true);
        }
        self.cancel_switch();
        if self.active.is_none() || self.source().is_none_or(|s| s.same_endpoint(source)) {
            return Ok(false);
        }
        let scanner = Scanner::start(source.backend, &self.scan_slots)?;
        self.issue = None;
        self.pending_switch = Some(Check {
            input: source.clone(),
            from_shelf,
            scanner,
        });
        Ok(true)
    }

    pub(in crate::gpui_app::capture_input) fn poll_switch(
        &mut self,
    ) -> Option<Result<(AudioInputSource, bool), Issue>> {
        let result = self.pending_switch.as_ref()?.scanner.poll()?;
        let check = self.pending_switch.take()?;
        if !check.from_shelf && self.profile() != Some(&check.input) {
            return None;
        }
        Some(result.and_then(|list| {
            if contains(&list, &check.input) {
                Ok((check.input, check.from_shelf))
            } else {
                Err(Issue::translated(crate::msg::audio::SWITCH_MISSING))
            }
        }))
    }

    // A verified device can still fail while opening, e.g. if another app
    // claimed its driver. Keep a one-click option, not an automatic fallback.
    pub(super) fn stop_after_fault(&mut self) {
        let previous = self.reconnect.take();
        self.stop();
        self.reconnect = previous;
    }

    pub(in crate::gpui_app::capture_input) fn reconnect_option(&self) -> Option<&AudioInputSource> {
        self.reconnect.as_ref().filter(|_| self.desired.is_none())
    }
}
