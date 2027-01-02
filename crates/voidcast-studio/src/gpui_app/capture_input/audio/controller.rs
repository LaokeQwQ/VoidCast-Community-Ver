//! Local audio is a single exclusive resource. Hardware is opened only after
//! a deliberate press, never on scan, assignment, show load or preference restore.
use super::*;
mod switching;
mod waits;
use waits::Closing;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    Monitor, // F8 test; closing the drawer ends an on-demand test.
    Shelf,   // explicit activation from Sources survives a drawer change.
    Pad,     // follows the routed (not merely selected) audio pad.
    Warm,    // the driver stays open, but the stage gets no modulation.
}

struct Request {
    source: AudioInputSource,
    owner: Owner,
    #[cfg(target_os = "macos")]
    explicit_output_start: bool,
}

/// Editing settings must never retarget a running session. The visible draft
/// is independent of the active request and of persisted shelf entries.
pub(in crate::gpui_app) struct Panel {
    pub(in crate::gpui_app::capture_input) confirm_remove: Option<(AudioInputSource, Instant)>,
    scanner: Option<Scanner>,
    // A user-requested transfer has its own receiver: the device list and
    // the currently audible source remain untouched during validation.
    pending_switch: Option<switching::Check>,
    reconnect: Option<AudioInputSource>,
    page_start: usize,
    pub(in crate::gpui_app::capture_input) format_open: bool,
    scan_slots: Arc<AtomicU32>,
    // Keep the stable ID across failed scans, but never enable/update from it
    // until rediscovered or explicitly replaced. This is not a live request.
    unresolved_device: bool,
    pub(in crate::gpui_app::capture_input) devices: Option<Devices>,
    pub(in crate::gpui_app::capture_input) selected: usize,
    pub(in crate::gpui_app::capture_input) draft: AudioInputSource,
    pub(in crate::gpui_app::capture_input) selection: BandSelection,
    pub(in crate::gpui_app::capture_input) sensitivity: u16,
    pub(in crate::gpui_app::capture_input) response: crate::workspace::BeatResponse,
    pub(in crate::gpui_app::capture_input) issue: Option<Issue>,
    desired: Option<Request>,
    active: Option<Session>,
    // Never block a UI frame on driver teardown or start two exclusive
    // drivers at once. A rapid burst replaces only the pending request.
    retiring: Option<Closing>,
    // At most one stopped, unresponsive subscriber per driver family.
    parked: Vec<Session>,
    observed_pad: Option<(u16, u16)>,
    // Only a soft bypass can resume a held pad without a new press.
    resume_on_unbypass: bool,
    // The physical stream never changes when a new visual band is selected.
    // Retain its time stamp, but hide the old range from modulation and capture.
    latest: Option<Signal>,
    band_ready: bool,
}

fn blank(backend: AudioInputBackend) -> AudioInputSource {
    AudioInputSource {
        backend,
        host: backend.host().to_owned(),
        device: String::new(),
        sample_rate_hz: 0,
        buffer_ms: 0,
        buffer_frames: 0,
        channel_pair: 0,
        auto_gain: false,
        continuous: true,
    }
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            confirm_remove: None,
            scanner: None,
            pending_switch: None,
            reconnect: None,
            page_start: 0,
            format_open: false,
            scan_slots: Arc::default(),
            unresolved_device: false,
            devices: None,
            selected: 0,
            draft: blank(AudioInputBackend::default()),
            selection: BandSelection::Auto,
            sensitivity: 100,
            response: Default::default(),
            issue: None,
            desired: None,
            active: None,
            retiring: None,
            parked: Vec::new(),
            observed_pad: None,
            resume_on_unbypass: false,
            latest: None,
            band_ready: false,
        }
    }
}

impl Panel {
    pub(in crate::gpui_app::capture_input) fn available(backend: AudioInputBackend) -> bool {
        match backend {
            AudioInputBackend::DirectShow => cfg!(windows),
            #[cfg(windows)]
            AudioInputBackend::Microphone => true,
            AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput => cfg!(any(windows, target_os = "macos")),
            #[cfg(target_os = "macos")]
            AudioInputBackend::CoreAudio => true,
            AudioInputBackend::Asio | AudioInputBackend::Jack => false,
        }
    }

    pub(in crate::gpui_app::capture_input) fn scanning(&self) -> bool {
        self.scanner.is_some()
    }

    pub(in crate::gpui_app::capture_input) fn set_backend(&mut self, backend: AudioInputBackend) {
        if !Self::available(backend) {
            self.issue = Some(BACKEND_UNAVAILABLE);
            return;
        }
        if self.draft.backend != backend {
            // Dropping the receiver invalidates a late list from another backend.
            self.scanner = None;
            let continuous = self.draft.continuous;
            self.unresolved_device = false;
            self.draft = blank(backend);
            self.draft.continuous = continuous;
            self.devices = None;
            self.selected = 0;
            self.page_start = 0;
            self.cancel_switch();
            self.issue = None;
        }
    }

    pub(in crate::gpui_app::capture_input) fn edit(&mut self, source: &AudioInputSource) {
        if !source.valid() {
            self.issue = Some(DEVICE_FAILED);
            return;
        }
        // A pending discovery result must not overwrite an explicit selection.
        self.scanner = None;
        self.devices = None;
        self.selected = 0;
        self.page_start = 0;
        self.cancel_switch();
        self.unresolved_device = false;
        self.draft = source.clone();
        self.issue = (!Self::available(source.backend)).then_some(BACKEND_UNAVAILABLE);
    }

    pub(in crate::gpui_app::capture_input) fn scan(&mut self) {
        if self.scanning() {
            return;
        }
        if self.driver_busy(self.draft.backend) {
            self.issue = Some(waits::BUSY);
            return;
        }
        self.issue = None;
        self.devices = None;
        self.selected = 0;
        self.page_start = 0;
        self.cancel_switch();
        self.unresolved_device = true;
        match Scanner::start(self.draft.backend, &self.scan_slots) {
            Ok(scan) => self.scanner = Some(scan),
            Err(issue) => self.issue = Some(issue),
        }
    }

    fn discovered(&mut self, result: Result<Devices, Issue>) {
        self.unresolved_device = true;
        self.devices = None;
        self.selected = 0;
        self.page_start = 0;
        match result {
            Ok(devices) if devices.entries.iter().any(|d| d.backend != self.draft.backend) => {
                self.issue = Some(DEVICE_FAILED);
            }
            Ok(devices) if !devices.entries.is_empty() => {
                let index = if self.draft.device.is_empty() {
                    Some(0)
                } else {
                    devices.entries.iter().position(|d| d.name == self.draft.device)
                };
                self.devices = Some(devices);
                if let Some(i) = index {
                    self.select(i);
                } else {
                    self.issue = Some(Issue::translated(crate::msg::inputs::PREVIOUS_SOURCE_UNAVAILABLE_SELECT_ANOTHER_RECONNECT));
                }
            }
            Ok(devices) => {
                self.devices = Some(devices);
                self.issue = (!self.draft.backend.uses_display_name()).then_some(Issue::translated(crate::msg::inputs::NO_USABLE_INPUT_CHECK_CONNECTION));
            }
            Err(issue) => self.issue = Some(issue),
        }
    }

    pub(in crate::gpui_app::capture_input) fn select(&mut self, index: usize) {
        let Some(device) = self.devices.as_ref().and_then(|d| d.entries.get(index)) else {
            return;
        };
        if device.backend != self.draft.backend {
            return;
        }
        if self.draft.backend.uses_display_name() {
            self.draft.host.clone_from(&device.host);
        } else if device.host != self.draft.host {
            return;
        }
        if self.draft.device != device.name {
            // A driver clock or period override belongs to one device. A
            // rescan of the same stable ID should retain outstanding edits.
            self.draft.sample_rate_hz = 0;
            self.draft.set_buffer_samples(0);
            self.draft.channel_pair = 0;
            self.draft.auto_gain = false;
        }
        self.unresolved_device = false;
        self.draft.device.clone_from(&device.name);
        self.selected = index;
        self.page_start = index / Self::PAGE_SIZE * Self::PAGE_SIZE;
        self.issue = None;
    }

    pub(in crate::gpui_app::capture_input) const PAGE_SIZE: usize = 3;

    pub(in crate::gpui_app::capture_input) fn page_start(&self) -> usize {
        self.page_start
    }

    pub(in crate::gpui_app::capture_input) fn browse(&mut self, offset: usize) {
        if self.devices.as_ref().is_some_and(|d| offset < d.entries.len()) {
            self.page_start = offset / Self::PAGE_SIZE * Self::PAGE_SIZE;
        }
    }

    // Only on a new selection, never on a refresh of the current draft. A
    // running profile takes precedence over an older shelf copy. Preserve the
    // newly discovered label (device renames do not change the routing ID).
    pub(in crate::gpui_app::capture_input) fn restore_profile(
        &mut self,
        saved: &[AudioInputSource],
        _explicit_pair: bool,
    ) {
        let draft = &self.draft;
        let selected = self.source()
            .filter(|source| source.same_endpoint(draft))
            .or_else(|| saved.iter().find(|source| source.same_endpoint(draft)))
            .filter(|source| source.valid())
            .cloned();
        if let Some(mut remembered) = selected {
            remembered.host.clone_from(&draft.host);
            remembered.device.clone_from(&draft.device);
            self.draft = remembered;
        } else {
            self.draft.auto_gain = false;
        }
    }

    pub(in crate::gpui_app::capture_input) fn profile(&self) -> Option<&AudioInputSource> {
        (!self.scanning()
            && !self.unresolved_device
            && self.draft.valid()
            && Self::available(self.draft.backend))
        .then_some(&self.draft)
    }

    pub(in crate::gpui_app) fn source(&self) -> Option<&AudioInputSource> {
        self.desired.as_ref().map(|r| &r.source)
    }
    pub(in crate::gpui_app) fn warm(&self) -> bool {
        self.desired
            .as_ref()
            .is_some_and(|r| r.owner == Owner::Warm)
    }
    pub(in crate::gpui_app::capture_input) fn releasing(&self) -> bool {
        self.retiring.is_some()
    }
    pub(in crate::gpui_app) fn ltc_sample(&self, channel: Option<usize>) -> Option<crate::timecode::Sample> {
        let active = self.active.as_ref()?;
        let usable = !self.warm()
            && !active.mailbox.stop.load(Ordering::Acquire);
        let sample = active.mailbox.ltc.select(channel.filter(|_| usable));
        self.current_signal()?;
        sample
    }

    fn current_signal(&self) -> Option<Signal> {
        self.latest.filter(|signal| signal.captured.elapsed() < signal.ttl)
    }
    // Monitoring is independent of which visual band is being armed. Only
    // fresh, timestamped PCM can update the meter; no synthetic silence.
    pub(in crate::gpui_app::capture_input) fn input_levels(&self) -> Option<(f32, f32)> {
        let signal = self.current_signal()?;
        (signal.features.frames_processed > 0).then(|| gain::unpack_levels(signal.levels))
    }

    pub(in crate::gpui_app) fn features(&self) -> Option<AudioFeatures> {
        self.current_signal().filter(|_| self.band_ready).map(|s| s.features)
    }
    // The clock reads the unscaled, timestamped snapshot. A retained but
    // bypassed input must not drive the live transport.
    pub(in crate::gpui_app) fn metronome_sample(&self) -> Option<(AudioFeatures, Instant)> {
        self.metronome_with_ttl().map(|(f, at, _)| (f, at))
    }

    pub(in crate::gpui_app) fn metronome_with_ttl(&self) -> Option<(AudioFeatures, Instant, Duration)> {
        if self.warm() {
            return None;
        }
        let s = self.current_signal()?;
        // Only the sample-clocked grid is independent of visual selection.
        // Event-only legacy sources must wait for the matching snapshot.
        (self.band_ready || s.features.tempo_frame.is_some()).then_some((s.features, s.captured, s.ttl))
    }

    pub(in crate::gpui_app) fn phrase_sample(&self) -> Option<(AudioFeatures, Instant)> {
        self.metronome_sample().filter(|_| self.band_ready)
    }

    pub(in crate::gpui_app::capture_input) fn modulation(&self) -> Option<AudioFeatures> {
        if self.warm() {
            None
        } else {
            self.features().map(|features| {
                // Gain is applied once, from the raw snapshot, never on the input meter.
                if features.music.sample_rate != 0 {
                    return self.response.route(&features);
                }
                let mut adjusted = features.with_sensitivity(self.sensitivity);
                let gain = self.sensitivity.min(200) as f32 / 100.0;
                let scale = |v: f32| if v.is_finite() { (v * gain).clamp(0., 1.) } else { 0. };
                adjusted.low = scale(features.low);
                adjusted.mid = scale(features.mid);
                adjusted.high = scale(features.high);
                adjusted
            })
        }
    }
    pub(in crate::gpui_app::capture_input) fn dropouts(&self) -> u32 {
        self.active
            .as_ref()
            .map_or(0, |s| s.mailbox.dropouts.load(Ordering::Relaxed))
    }

    pub(in crate::gpui_app::capture_input) fn driver_format(&self) -> Option<(u32, u32)> {
        let value = self.active.as_ref()?.mailbox.format.load(Ordering::Acquire);
        (value != 0).then_some(((value >> 32) as u32, value as u32))
    }

    pub(in crate::gpui_app::capture_input) fn set_band(&mut self, selection: BandSelection) {
        if self.selection == selection {
            return;
        }
        self.band_ready = false;
        self.selection = selection;
        if let Some(session) = &self.active {
            session.set_band(selection);
        }
    }

    pub(in crate::gpui_app::capture_input) fn enable(
        &mut self,
        source: &AudioInputSource,
        from_shelf: bool,
    ) {
        let previous = self.source().filter(|s| self.active.is_some() && *s != source).cloned();
        let owner = if from_shelf { Owner::Shelf } else { Owner::Monitor };
        if self.request(source, owner).is_ok() && self.active.is_none() {
            self.reconnect = previous;
        }
    }

    fn request(&mut self, source: &AudioInputSource, owner: Owner) -> Result<(), Issue> {
        self.cancel_switch();
        if let Some(issue) = self.blocked(source, owner == Owner::Pad) {
            if issue == DEVICE_FAILED || issue == BACKEND_UNAVAILABLE {
                self.stop();
            }
            self.issue = Some(issue);
            return Err(issue);
        }
        self.issue = None;
        #[cfg(target_os = "macos")]
        let is_output = matches!(
            source.backend,
            AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput
        );
        #[cfg(target_os = "macos")]
        let explicit_output_start = is_output && matches!(owner, Owner::Monitor | Owner::Shelf);
        if let Some(existing) = &mut self.desired {
            // The operator explicitly reapplied the same input. A trim
            // change alone is not a format change or a new permission.
            if existing.source != *source && existing.source.same_endpoint(source) {
                let mut adjusted = existing.source.clone();
                adjusted.auto_gain = source.auto_gain;
                adjusted.continuous = source.continuous;
                if source.backend.uses_display_name() {
                    adjusted.host.clone_from(&source.host);
                }
                let reuse = adjusted == *source;
                #[cfg(target_os = "macos")]
                let reuse = reuse || is_output;
                if reuse {
                    existing.source = adjusted;
                    if let Some(session) = &self.active {
                        session.mailbox.auto_gain.store(source.auto_gain, Ordering::Release);
                    }
                }
            }
            #[cfg(target_os = "macos")]
            if is_output && existing.source.same_endpoint(source) {
                // The tap follows the OS format. A label or pad mode change
                // must not close the same tap or cancel an explicit start.
                existing.source.clone_from(source);
                existing.owner = owner;
                existing.explicit_output_start |= explicit_output_start;
                return Ok(());
            }
            if existing.source == *source {
                existing.owner = owner;
                return Ok(());
            }
        }
        self.stop();
        self.desired = Some(Request {
            source: source.clone(),
            owner,
            #[cfg(target_os = "macos")]
            explicit_output_start,
        });
        Ok(())
    }

    pub(in crate::gpui_app) fn stop(&mut self) {
        self.cancel_switch();
        self.reconnect = None;
        self.resume_on_unbypass = false;
        self.desired = None;
        self.latest = None;
        self.band_ready = false;
        if let Some(session) = self.active.take() {
            self.retiring = Some(Closing::begin(session));
        }
        // Do not forget the pad edge: a driver fault / stop must not retry
        // continuously merely because the same cell is still highlighted.
    }

    /// Call only after an explicit stop, fault or ownership transfer has
    /// removed the logical pad from the workspace. The same pad can be hit
    /// again by MIDI before the next UI tick observes an empty row.
    pub(in crate::gpui_app::capture_input) fn acknowledge_eject(&mut self) {
        self.observed_pad = None;
        self.resume_on_unbypass = false;
    }

    /// Called on closing F8, not only when the next poll finds it hidden:
    /// closing and reopening the drawer can happen within a single tick.
    pub(in crate::gpui_app::capture_input) fn close_monitor(&mut self) -> bool {
        self.close_pending_monitor();
        if self.testing() {
            self.stop();
            return true;
        }
        false
    }

    fn suspend(&mut self) {
        self.cancel_switch();
        if let Some(request) = &mut self.desired {
            if request.source.continuous && self.active.is_some() {
                request.owner = Owner::Warm;
            } else {
                // A queued request is not yet a warm driver. Never start it
                // just to preheat a pad that has already been released.
                self.stop();
            }
        }
    }

    /// Capture all pad edges (including rapid MIDI events in one timer tick)
    /// without opening a driver here. Only poll_with starts the final request.
    pub(in crate::gpui_app::capture_input) fn sync_pad(
        &mut self,
        pad: Option<(u16, u16, &AudioInputSource)>,
        bypassed: bool,
    ) -> Result<(), Issue> {
        let Some((layer, column, source)) = pad else {
            self.acknowledge_eject();
            if self.desired.as_ref().is_some_and(|r| r.owner == Owner::Pad) {
                self.suspend();
            }
            return Ok(());
        };
        let key = Some((layer, column));
        if self.observed_pad == key && self.desired.is_none() && !self.resume_on_unbypass {
            // A raw stop or device fault suppressed this held pad. Even
            // bypass/unbypass is not a new press until it really ejects.
            return Ok(());
        }
        if bypassed {
            // A held bypass is not a second press. An on-demand tap has
            // already given up its handle and permission to open. Keep the
            // cell selected and silent until an actual unbypass or eject.
            if self.observed_pad == key && self.resume_on_unbypass && self.desired.is_none() {
                return Ok(());
            }
            // A bypassed pad is a deliberate (silent) takeover, not an idle
            // matrix. Never leave another source driving the picture.
            #[cfg(target_os = "macos")]
            if matches!(source.backend, AudioInputBackend::SystemOutput | AudioInputBackend::AppOutput) {
                // A renamed tap on the same endpoint keeps explicit ownership.
                // Don't release a healthy route for an unarmed, different tap.
                self.request(source, Owner::Pad)?;
            }
            if self.source() == Some(source) {
                self.suspend();
            } else if self.desired.is_some() {
                self.stop();
            }
            self.observed_pad = key;
            self.resume_on_unbypass = true;
            return Ok(());
        }
        if self.observed_pad != key || self.resume_on_unbypass || self.source() != Some(source) {
            // Consume a failed press too. Otherwise the polling loop can
            // reissue the same unavailable request every frame.
            self.observed_pad = key;
            self.resume_on_unbypass = false;
            self.request(source, Owner::Pad)?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn may_prompt(&self) -> bool {
        self.desired
            .as_ref()
            .is_some_and(|r| {
                r.explicit_output_start || matches!(r.owner, Owner::Monitor | Owner::Shelf)
            })
    }

    /// Returns a fault once, to clear a lit pad and display an actionable hint.
    pub(in crate::gpui_app::capture_input) fn poll(&mut self, visible: bool) -> Option<Issue> {
        #[cfg(windows)]
        let start = Session::start;
        #[cfg(target_os = "macos")]
        let start = {
            let may_prompt = self.may_prompt();
            move |source: &AudioInputSource| Session::start(source, may_prompt)
        };
        self.poll_with(visible, start)
    }

    fn poll_with(
        &mut self,
        visible: bool,
        start: impl FnOnce(&AudioInputSource) -> Result<Session, Issue>,
    ) -> Option<Issue> {
        if let Some(result) = self.scanner.as_ref().and_then(Scanner::poll) {
            self.scanner = None;
            // A capture fault reported after this scan began is more recent
            // than the scan. Updating the list must not dismiss that fault.
            let recent = self.issue;
            self.discovered(result);
            self.issue = recent.or(self.issue);
        }
        if !visible {
            self.close_monitor();
        }
        if !self.drain() {
            return None;
        }
        let request = self.desired.as_ref()?;
        if self.active.is_none() {
            // The previous driver may have failed to close while we waited.
            // Never reopen its family automatically when a late reply arrives.
            if self.driver_busy(request.source.backend) {
                self.stop_after_fault();
                self.issue = Some(waits::BUSY);
                return Some(waits::BUSY);
            }
            match start(&request.source) {
                Ok(session) => {
                    session.set_band(self.selection);
                    session.mailbox.auto_gain.store(request.source.auto_gain, Ordering::Release);
                    self.active = Some(session);
                }
                Err(issue) => {
                    self.stop_after_fault();
                    self.issue = Some(issue);
                    return Some(issue);
                }
            }
        }
        let session = self.active.as_ref()?;
        let finished = session.finished();
        if let Some(result) = finished {
            let issue = result.err().unwrap_or(DEVICE_FAILED);
            self.active = None;
            self.stop_after_fault();
            self.issue = Some(issue);
            return Some(issue);
        }
        let frame = session.poll();
        if let Some(frame) = frame {
            self.reconnect = None;
            self.band_ready = frame.features.selection == self.selection;
            self.latest = Some(frame);
        }
        None
    }
}

#[cfg(test)]
mod tests;
