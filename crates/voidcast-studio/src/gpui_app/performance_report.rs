//! Operator performance reports. Sample the real compose/transport paths,
//! including On-Air and minimized outputs, independently of the developer lab.
//! No personal files, network requests, extra hardware probes or frame copies.
use super::*;
use profiles::Preview;
use serde::Serialize;
use statistics::{FrameTimes, Telemetry};

mod package;
mod panel;
mod profiles;
mod statistics;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scope {
    project: u64,
    on_air: bool,
    canvas: [u32; 2],
    preview: Preview,
    accelerated: bool,
    output_delay_ms: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RunId {
    scope: Scope,
    start: Instant,
}

#[derive(Default)]
enum Export {
    #[default]
    Idle,
    Writing,
    Saved(PathBuf),
    Failed,
}

/// Counters overlap by design (e.g. a decode hold can coincide with a
/// requested blackout). None of these signals reads or classifies pixels.
#[derive(Clone, Copy, Default, Serialize)]
struct Counters {
    compose_passes: u64,
    freeze_requested: u64,
    blackout_requested: u64,
    test_card: u64,
    program_unavailable: u64,
    program_fault: u64,
    fallback_black: u64,
    waiting_for_media: u64,
    holding_for_media_failure: u64,
    idle_ndi_ticks: u64,
    output_polls: u64,
    outputs_requested_union: u32,
    outputs_locally_ready_union: u32,
}

#[derive(Default)]
struct Pass {
    render_ms: f32,
    freeze: bool,
    blackout: bool,
    test_card: bool,
    missing: bool,
    fault: bool,
    fallback: bool,
    waiting: bool,
    protecting: bool,
}

struct Run {
    id: RunId,
    times: FrameTimes,
    counters: Counters,
    telemetry: Telemetry,
    last_poll: Option<Instant>,
    elapsed: Duration,
    blocked_since: Option<Instant>,
    longest_block: Duration,
    export: Export,
}

impl Run {
    fn new(scope: Scope, start: Instant) -> Self {
        Self {
            id: RunId { scope, start },
            times: FrameTimes::default(),
            counters: Counters::default(),
            telemetry: Telemetry::default(),
            last_poll: None,
            elapsed: Duration::ZERO,
            blocked_since: None,
            longest_block: Duration::ZERO,
            export: Export::Idle,
        }
    }

    fn advance(&mut self, now: Instant) {
        self.elapsed = now.saturating_duration_since(self.id.start);
        if let Some(start) = self.blocked_since {
            self.longest_block = self.longest_block.max(now.saturating_duration_since(start));
        }
    }

    fn record(&mut self, now: Instant, pass: Pass) {
        self.times.frame(now, pass.render_ms);
        let counts = &mut self.counters;
        counts.compose_passes += 1;
        counts.freeze_requested += u64::from(pass.freeze);
        counts.blackout_requested += u64::from(pass.blackout);
        counts.test_card += u64::from(pass.test_card);
        counts.program_unavailable += u64::from(pass.missing);
        counts.program_fault += u64::from(pass.fault);
        counts.fallback_black += u64::from(pass.fallback);
        counts.waiting_for_media += u64::from(pass.waiting);
        counts.holding_for_media_failure += u64::from(pass.protecting);

        // Separate readiness holds from operator-requested freezes and cuts.
        // This is not a claim about whether the physical display changed.
        if !pass.freeze
            && !pass.blackout
            && (pass.missing || pass.fault || pass.waiting || pass.protecting)
        {
            self.blocked_since.get_or_insert(now);
        } else {
            self.blocked_since = None;
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    current: Option<Run>,
    last_show: Option<Run>,
    show_desk: bool,
    undo: Option<profiles::Undo>,
}

impl State {
    fn observe(&mut self, scope: Scope, now: Instant) -> &mut Run {
        if self.current.as_ref().is_some_and(|r| r.id.scope != scope) {
            let mut previous = self.current.take().unwrap();
            if previous.id.scope.project != scope.project || scope.on_air {
                self.last_show = None;
                self.show_desk = false;
            } else if previous.id.scope.on_air {
                previous.advance(now);
                self.last_show = Some(previous);
                self.show_desk = false;
            }
        }
        let run = self.current.get_or_insert_with(|| Run::new(scope, now));
        run.advance(now);
        run
    }

    fn selected(&self) -> Option<&Run> {
        if !self.show_desk && self.last_show.is_some() {
            self.last_show.as_ref()
        } else {
            self.current.as_ref()
        }
    }

    fn get_mut(&mut self, id: RunId) -> Option<&mut Run> {
        self.current
            .iter_mut()
            .chain(self.last_show.iter_mut())
            .find(|r| r.id == id)
    }
}

impl VoidCastStudioView {
    fn report_scope(&self) -> Scope {
        Scope {
            project: self.workspace.arena.project_generation,
            on_air: self.workspace.mode == StudioMode::OnAir,
            canvas: self.workspace.arena.program_size(),
            preview: Preview {
                quality: self.report_preview_quality(),
                hover: self.prefs.hover_preview,
            },
            accelerated: self.gpu.is_gpu_accelerated(),
            output_delay_ms: self.prefs.output_delay_ms,
        }
    }

    /// dispatch_program is reached once after each compose, on either the
    /// transport clock or the repaint path, even with no publishable image.
    pub(super) fn observe_program_pass(&mut self) {
        let now = Instant::now();
        let scope = self.report_scope();
        let arena = &self.workspace.arena;
        let pass = Pass {
            render_ms: self.gpu.last_render_ms,
            freeze: arena.freeze_hold,
            blackout: arena.blackout || self.emergency_cut_latched,
            test_card: arena.show_test_card,
            missing: self.gpu.program_image.is_none(),
            fault: self.gpu.program_fault(),
            fallback: self.gpu.program_fault() && self.gpu.program_black() && !arena.blackout,
            waiting: self.gpu.waiting_for_scene(),
            protecting: self.gpu.holding_for_media_failure(),
        };
        self.performance_report
            .observe(scope, now)
            .record(now, pass);
    }

    pub(super) fn record_ndi_idle(&mut self) {
        let scope = self.report_scope();
        let run = self.performance_report.observe(scope, Instant::now());
        run.times.idle();
        run.counters.idle_ndi_ticks += 1;
    }

    /// This clock also runs with the desk hidden. Read only cached, fresh
    /// hardware data via try-locks; the adapter probe stays strictly opt-in.
    pub(super) fn tick_performance_report(&mut self) {
        let preview = Preview::current(&self.prefs);
        if self
            .performance_report
            .undo
            .is_some_and(|undo| !undo.valid_for(preview))
        {
            self.performance_report.undo = None;
        }
        let now = Instant::now();
        let scope = self.report_scope();
        let run = self.performance_report.observe(scope, now);
        if run
            .last_poll
            .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(1))
        {
            return;
        }
        run.last_poll = Some(now);
        let start = run.id.start;
        let cpu = self
            .resources
            .try_report_sample()
            .map(|(at, sample)| (at, hardware_meter::Snapshot::default().with_system(sample)));
        run.telemetry.sample(start, true, cpu);
        if self.prefs.hardware_meter {
            run.telemetry
                .sample(start, false, self.hardware_meter.report_reading());
        }
        let (requested, ready) = self.output_masks();
        let counts = &mut self.performance_report.current.as_mut().unwrap().counters;
        counts.output_polls += 1;
        counts.outputs_requested_union |= requested;
        counts.outputs_locally_ready_union |= ready;
    }

    fn report_click_valid(&self, id: RunId) -> bool {
        self.drawer == Some(Drawer::About)
            && self.desk_active
            && self.workspace.mode == StudioMode::Authoring
            && !self.show_splash
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && self.workspace.arena.project_generation == id.scope.project
            && self
                .performance_report
                .selected()
                .is_some_and(|r| r.id == id)
    }
}

#[cfg(test)]
mod tests;
