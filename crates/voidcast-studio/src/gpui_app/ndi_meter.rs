//! Delivery is never inferred from a local SDK call. Keep adapter totals,
//! local raw pipe throughput and private NDI loopback results separate.
use super::*;
use crate::workspace::valid_ndi_size;
use std::net::Ipv4Addr;
use std::time::Instant;
mod probe;
mod sampling;
mod traffic;
mod ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Origin {
    project: u64,
    size: [u32; 2],
    ip: Ipv4Addr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Streams {
    send: Option<u64>,
    // Some((id, None)) reserves a receiver that has not locked yet. It
    // disallows both the local sender and a misleading "live" measurement.
    receive: Option<(u64, Option<Instant>)>,
}

impl Streams {
    fn active(self) -> bool {
        self.send.is_some() || self.receive.is_some()
    }
}

// Checked again on mouse-up and while the worker is running. An offline
// benchmark must never switch into a live measurement or vice versa.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Request {
    origin: Origin,
    streams: Streams,
    output_page: bool,
}

#[derive(Default)]
pub(super) struct Meter {
    nic: traffic::Meter,
    probe: probe::Probe,
    watch: Option<sampling::Window>,
    ticket: Option<Request>,
    previous: Option<(Origin, Streams)>,
    live_result: Option<Result<sampling::Totals, ()>>,
}

impl Meter {
    pub(super) fn cancel(&mut self) {
        self.ticket = None;
        self.watch = None;
        self.probe.cancel();
    }

    // A passive traffic sample has no encoder to stop when a local display opens.
    pub(super) fn stop_local_test(&mut self) {
        if self.probe.busy() {
            self.cancel();
        }
    }

    fn busy(&self) -> bool {
        self.watch.is_some() || self.probe.busy()
    }

    fn start(&mut self, request: Request) {
        if self.busy() {
            return;
        }
        self.previous = Some((request.origin, request.streams));
        self.live_result = None;
        self.probe.clear();
        if request.streams.active() {
            self.watch = Some(sampling::Window::new(Instant::now()));
        } else if !self.probe.start(request.origin.size) {
            return;
        }
        self.ticket = Some(request);
    }

    fn reconcile(&mut self, key: (Origin, Streams), visible: bool, allowed: Option<Request>) {
        self.nic.update(visible || key.1.active(), key.0.ip);
        let changed = self.previous.is_some_and(|prior| prior != key);
        if changed {
            self.probe.clear();
            self.live_result = None;
            self.previous = None;
        }
        if self.ticket.is_some() && (changed || !visible || self.ticket != allowed) {
            self.cancel();
        }
        self.probe.poll();
        if let Some(test) = self.watch.as_mut() {
            let sample = self.nic.sample();
            if let Some(result) = test.read(Instant::now(), sample) {
                self.watch = None;
                self.live_result = Some(result);
            }
        }
        if !self.busy() {
            self.ticket = None;
        }
    }

    // Never show A's sample under B's name, even on the first paint
    // after applying a new interface, before the next transport tick.
    pub(super) fn traffic(&self, ip: Ipv4Addr) -> Option<traffic::Sample> {
        self.nic.sample_for(ip)
    }

    pub(super) fn local_report(&self) -> Option<probe::Report> {
        self.probe.outcome()?.ok()
    }
}

fn raw_megabytes([w, h]: [u32; 2], fps: f64) -> f64 {
    f64::from(w) * f64::from(h) * 4.0 * fps / 1e6
}

impl VoidCastStudioView {
    fn meter_visible(&self) -> bool {
        self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.beginner_practice
            && (self.editing_ndi_output()
                || (self.drawer == Some(Drawer::Network) && self.network_panel.section.video()))
    }

    fn meter_key(&self) -> (Origin, Streams) {
        let panel = &self.network_panel;
        (
            Origin {
                project: self.workspace.arena.project_generation,
                size: self.workspace.arena.program_size(),
                ip: self.prefs.network.ndi,
            },
            Streams {
                send: panel.ndi_session(),
                receive: panel
                    .ndi_input
                    .input_epoch()
                    .map(|id| (id, panel.ndi_input.signal_since())),
            },
        )
    }

    fn meter_request(&self, cx: &App) -> Result<Request, &'static str> {
        let (origin, streams) = self.meter_key();
        let panel = &self.network_panel;
        let wait = self.tr(crate::msg::ndi_meter::WAIT);
        if !self.meter_visible()
            || self.emergency_cut_latched
            || self.show_panel.busy()
            || panel.ndi_scanning()
            || (panel.ndi_input.busy() && streams.receive.is_none())
        {
            return Err(wait);
        }
        if self.pending_program_edit(cx) || panel.draft.ndi != origin.ip {
            return Err(self.tr(crate::msg::ndi_meter::APPLY));
        }
        if streams.active() {
            if matches!(streams.receive, Some((_, None))) {
                return Err(self.tr(crate::msg::ndi_meter::NEEDS_INPUT));
            }
            if streams.receive.is_none()
                && panel.ndi_status().is_none_or(|s| {
                    s.connections == Some(0) || matches!(s.traffic, ndi_output::Traffic::Standby)
                })
            {
                return Err(self.tr(crate::msg::ndi_meter::NEEDS_STREAM));
            }
        } else {
            if self.capture_path.is_some() || self.conversions.running() {
                return Err(wait);
            }
            if self.has_outputs()
                || self.gpu.live_input_layer().is_some()
                || panel.spout.reserved_layer().is_some()
            {
                return Err(self.tr(crate::msg::ndi_meter::LOCKED));
            }
            #[cfg(windows)]
            if panel.capture.busy() {
                return Err(self.tr(crate::msg::ndi_meter::LOCKED));
            }
            if self.workspace.arena.take_active || self.launch.pending() || self.on_air_hold.armed()
            {
                return Err(wait);
            }
            if !valid_ndi_size(origin.size) {
                return Err(self.tr(crate::msg::shared::NDI_REQUIRES_EVEN_WIDTH));
            }
            if !panel.ndi_inventory().is_ok_and(|i| i.ndi_available) {
                return Err(self.tr(crate::msg::ndi_meter::MISSING));
            }
        }
        Ok(Request {
            origin,
            streams,
            output_page: self.editing_ndi_output(),
        })
    }

    pub(super) fn tick_ndi_meter(&mut self, cx: &App) {
        let key = self.meter_key();
        let visible = self.meter_visible();
        let allowed = self
            .network_panel
            .meter
            .ticket
            .and_then(|_| self.meter_request(cx).ok());
        self.network_panel.meter.reconcile(key, visible, allowed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn signal() -> Request {
        Request {
            origin: Origin {
                project: 1,
                size: [1920, 1080],
                ip: Ipv4Addr::UNSPECIFIED,
            },
            streams: Streams {
                send: Some(8),
                receive: None,
            },
            output_page: true,
        }
    }

    #[test]
    fn live_traffic_never_starts_a_local_sender_and_cancels_instantly() {
        let mut m = Meter::default();
        let r = signal();
        m.start(r);
        assert!(m.busy() && m.watch.is_some() && !m.probe.busy());
        m.stop_local_test();
        assert!(m.busy() && m.watch.is_some());
        m.cancel();
        assert!(!m.busy() && m.live_result.is_none() && m.ticket.is_none());
    }

    #[test]
    fn a_stalled_or_resized_receiver_invalidates_the_previous_sample() {
        let mut m = Meter::default();
        let mut request = signal();
        let start = Instant::now();
        request.streams.receive = Some((7, Some(start)));
        m.previous = Some((request.origin, request.streams));
        m.live_result = Some(Ok(Default::default()));
        request.streams.receive = Some((7, None));
        assert!(request.streams.active());
        m.reconcile((request.origin, request.streams), false, None);
        assert!(m.live_result.is_none() && !m.busy());
        m.nic.update(false, request.origin.ip);
    }

    #[test]
    fn raw_pipe_cost_is_decoded_bytes_not_network_megabits() {
        let rate = raw_megabytes([3840, 2160], 60.);
        assert!((rate - 1990.656).abs() < 0.001);
    }

    #[test]
    fn a_result_is_invalid_after_a_new_show_even_at_the_same_resolution() {
        let mut m = Meter::default();
        let r = signal();
        let empty = Streams {
            send: None,
            receive: None,
        };
        m.previous = Some((r.origin, empty));
        m.live_result = Some(Ok(Default::default()));
        let mut next = r.origin;
        next.project += 1;
        m.reconcile((next, empty), false, None);
        assert!(m.live_result.is_none());
    }
}
