//! A worker can be inside an uninterruptible driver call, even on shutdown.
//! A deadline revokes its right to supply audio, not the driver's resources.
use super::*;

pub(super) const BUSY: Issue = Issue::translated(crate::msg::inputs::PREVIOUS_AUDIO_DRIVER_STILL_BUSY_CHOOSE);


#[derive(PartialEq, Eq)]
enum Family {
    Device,
    OutputTap,
    Jack,
}

// Never try to reopen a hung device using a different API. E.g. an ASIO
// input and a DirectShow input can refer to the very same physical card.
fn family(backend: AudioInputBackend) -> Family {
    match backend {
        AudioInputBackend::Jack => Family::Jack,
        AudioInputBackend::AppOutput | AudioInputBackend::SystemOutput => Family::OutputTap,
        AudioInputBackend::Asio | AudioInputBackend::DirectShow => Family::Device,
        #[cfg(windows)]
        AudioInputBackend::Microphone => Family::Device,
        #[cfg(target_os = "macos")]
        AudioInputBackend::CoreAudio => Family::Device,
    }
}

pub(super) struct Closing {
    pub(super) session: Session,
    pub(super) deadline: Instant,
}

impl Closing {
    pub(super) fn begin(session: Session) -> Self {
        session.stop();
        let grace = Duration::from_secs(3);
        Self {
            session,
            deadline: Instant::now() + grace,
        }
    }
}

impl Panel {
    /// Called only on the controller thread. Park at most one explicitly
    /// stopped worker per family. Never join it or inspect its old samples.
    pub(super) fn drain(&mut self) -> bool {
        if !self.parked.is_empty() {
            self.parked.retain(|session| session.finished().is_none());
            if self.parked.is_empty() && self.issue == Some(BUSY) {
                self.issue = None;
            }
        }
        let Some(old) = &self.retiring else {
            return true;
        };
        if let Some(_result) = old.session.finished() {
            self.retiring = None;
        } else if Instant::now() < old.deadline {
            return false;
        } else if let Some(old) = self.retiring.take() {
            self.parked.push(old.session);
            if self.desired.is_none() && self.issue.is_none() {
                self.issue = Some(BUSY);
            }
        }
        true
    }

    pub(in crate::gpui_app::capture_input) fn driver_busy(
        &self,
        backend: AudioInputBackend,
    ) -> bool {
        self.parked
            .iter()
            .any(|old| family(old.backend) == family(backend))
    }

    pub(in crate::gpui_app::capture_input) fn waiting_on_driver(&self) -> bool {
        self.desired.is_none() && !self.parked.is_empty()
    }

    #[cfg(target_os = "macos")]
    pub(in crate::gpui_app::capture_input) fn needs_output_start(
        &self,
        source: &AudioInputSource,
    ) -> bool {
        matches!(
            source.backend,
            AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput
        ) && !self
            .desired
            .as_ref()
            .is_some_and(|r| r.explicit_output_start && r.source.same_endpoint(source))
    }

    /// Check before committing a pad or ejecting the current audio row.
    pub(in crate::gpui_app::capture_input) fn blocked(
        &self,
        source: &AudioInputSource,
        from_pad: bool,
    ) -> Option<Issue> {
        if !source.valid() {
            return Some(DEVICE_FAILED);
        }
        if !Self::available(source.backend) {
            return Some(BACKEND_UNAVAILABLE);
        }
        if self.driver_busy(source.backend) {
            return Some(BUSY);
        }
        #[cfg(target_os = "macos")]
        if from_pad && self.needs_output_start(source) {
            return Some(if source.continuous {
                Issue::translated(crate::msg::inputs::ENABLE_INPUT_SOURCES_AUDIO_PAD_INSPECTOR)
            } else {
                Issue::translated(crate::msg::inputs::DEMAND_INPUT_OFF_ENABLE_SOURCES_PAD)
            });
        }
        #[cfg(not(target_os = "macos"))]
        let _ = from_pad;
        None
    }
}
