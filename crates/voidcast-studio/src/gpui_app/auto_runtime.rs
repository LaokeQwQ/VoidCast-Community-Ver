//! AutoShow owns no outputs. Opening, importing, editing and previewing
//! never arm Program. A live run requires two fresh operator clicks and is
//! invalidated by the first takeover, cover, clock gap or session change.
use super::*;
use crate::gpu_preview::auto_preview::{Identity, Shot};
use crate::msg::{desk as m, Text};
use crate::workspace::{ArenaEffectSlot, ArenaLayerState, ClipSlot};
use metronome::DeskBeat;
mod clock;
mod live_controls;
use clock::{Clock, Sample, Source};

const CONFIRM: Duration = Duration::from_secs(5);
const SEPARATE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Ignore,
    Arm,
    Confirm,
}

fn press_age(age: Duration) -> Press {
    if age < SEPARATE {
        Press::Ignore
    } else if age >= CONFIRM {
        Press::Arm
    } else {
        Press::Confirm
    }
}

fn strobe(rack: &[ArenaEffectSlot]) -> bool {
    rack.iter()
        .any(|fx| !fx.bypassed && fx.kind_id == crate::fx::ids::BEAT_STROBE)
}

#[derive(PartialEq)]
struct Target {
    key: (u16, u16),
    epoch: u64,
    shader: Option<u8>,
    rack: Vec<ArenaEffectSlot>,
}
impl Target {
    fn read(slot: &ClipSlot) -> Self {
        Self {
            key: (slot.layer, slot.column),
            epoch: slot.transport.media_epoch,
            shader: slot.shader_kind,
            rack: slot.clip_effects.clone(),
        }
    }
}
struct Guard {
    desk: Identity,
    sessions: on_air::Sessions,
    targets: Vec<Target>,
    input: Option<crate::preferences::AudioInputSource>,
    master_rack: Vec<ArenaEffectSlot>,
    layer_racks: [Vec<ArenaEffectSlot>; 4],
    strips: [ArenaLayerState; 5],
}
impl Guard {
    fn capture(ws: &StudioWorkspace, sessions: on_air::Sessions) -> Result<Self, Text> {
        if !ws.auto_editor_unlocked() {
            return Err(m::AUTO_RUN_GUARD);
        }
        let show = ws.auto_show.as_ref().ok_or(m::AUTO_RUN_MISSING)?;
        show.validate_workspace(ws)
            .map_err(|_| m::AUTO_RUN_MISSING)?;
        let mut used = [0u64; 4];
        let mut targets = Vec::new();
        for cue in show.cues() {
            for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
                let Some(col) = cue.columns[i] else {
                    continue;
                };
                let bit = 1u64.checked_shl(col.into()).ok_or(m::AUTO_RUN_MISSING)?;
                if used[i] & bit != 0 {
                    continue;
                }
                let slot = ws.clip_matrix.slot(layer, col).ok_or(m::AUTO_RUN_MISSING)?;
                if strobe(&slot.clip_effects) {
                    return Err(m::AUTO_RUN_STROBE);
                }
                targets.push(Target::read(slot));
                used[i] |= bit;
            }
        }
        Ok(Self {
            desk: Identity::read(ws),
            sessions,
            targets,
            input: None,
            master_rack: ws.arena.effects_stack.clone(),
            layer_racks: ws.arena.layer_effects.clone(),
            strips: ws.arena.layer_strips.clone(),
        })
    }
    fn matches(&self, ws: &StudioWorkspace, sessions: on_air::Sessions) -> bool {
        ws.auto_editor_unlocked()
            && self.sessions == sessions
            && self.desk == Identity::read(ws)
            && self.master_rack == ws.arena.effects_stack
            && self.layer_racks == ws.arena.layer_effects
            && self.strips == ws.arena.layer_strips
            && self.targets.iter().all(|target| {
                let (l, c) = target.key;
                ws.clip_matrix.slot(l, c).is_some_and(|s| {
                    target.key == (s.layer, s.column)
                        && target.epoch == s.transport.media_epoch
                        && target.shader == s.shader_kind
                        && target.rack == s.clip_effects
                        && s.has_media
                        && s.offline_path.is_none()
                        && !s.manual_only()
                        && s.effect_clip.is_none()
                })
            })
    }
}

enum Mode {
    Armed {
        at: Instant,
        source: Source,
    },
    Preview {
        offset: u32,
        started: Option<Instant>,
        #[cfg(any(windows, target_os = "macos"))]
        check: Option<metronome::check::Player>,
    },
    Live {
        clock: Clock,
        applied: Option<u32>,
    },
}
struct Session {
    guard: Guard,
    mode: Mode,
}
// A collapsed transport remains visible and interruptible. It never
// extends a session across a mode or project change.
fn editor_visible(ws: &StudioWorkspace, drawer: Option<Drawer>, folded: bool, live: bool) -> bool {
    ws.auto_editor_unlocked()
        && (drawer == Some(Drawer::AutoShow) || (live && folded && drawer.is_none()))
}

#[derive(Default)]
pub(super) struct Runtime {
    session: Option<Session>,
    folded: bool,
    cursor: u32,
    follow: bool,
    note: Option<Text>,
}

impl VoidCastStudioView {
    pub(super) fn auto_enter_show(&mut self) {
        self.auto_reset();
    }
    pub(super) fn auto_live(&self) -> bool {
        matches!(
            self.auto_runtime.session.as_ref().map(|s| &s.mode),
            Some(Mode::Live { .. })
        )
    }
    pub(super) fn auto_live_armed(&self) -> bool {
        matches!(
            self.auto_runtime.session.as_ref().map(|s| &s.mode),
            Some(Mode::Armed { at, .. }) if at.elapsed() < CONFIRM
        )
    }
    pub(super) fn auto_previewing(&self) -> bool {
        matches!(
            self.auto_runtime.session.as_ref().map(|s| &s.mode),
            Some(Mode::Preview { .. })
        )
    }
    pub(super) fn auto_seconds(&self) -> f32 {
        self.auto_runtime.cursor as f32 * 0.001
    }
    pub(super) fn auto_follow_beat(&self) -> bool {
        self.auto_runtime.follow && !self.external_timecode_selected()
    }
    pub(super) fn auto_toggle_follow_beat(&mut self) {
        if self.auto_live() {
            return;
        }
        self.auto_stop();
        if self.external_timecode_selected() {
            self.auto_runtime.note = Some(m::AUTO_RUN_CODE_SELECTED);
        } else {
            self.auto_runtime.follow = !self.auto_runtime.follow;
        }
    }
    pub(super) fn auto_picture(&self) -> Option<Arc<RenderImage>> {
        if self.auto_previewing() {
            self.gpu.auto_monitor()
        } else if self.auto_live() {
            self.gpu.program_image.clone()
        } else {
            None
        }
    }
    pub(super) fn auto_status(&self) -> Option<String> {
        let note = match self.auto_runtime.session.as_ref().map(|s| &s.mode) {
            Some(Mode::Armed {
                source: Source::Code(_),
                ..
            }) => m::AUTO_RUN_ARM_CODE,
            Some(Mode::Armed {
                source: Source::Beat,
                ..
            }) => m::AUTO_AIR_ARM_BEAT,
            Some(Mode::Armed { .. }) => m::AUTO_RUN_ARM,
            Some(Mode::Preview { started: None, .. }) => m::AUTO_RUN_WARM,
            Some(Mode::Preview { .. }) => m::AUTO_RUN_PREVIEW,
            Some(Mode::Live { applied: None, .. }) => m::AUTO_RUN_WAIT,
            Some(Mode::Live { clock, .. }) => match clock.source() {
                Source::Song => m::AUTO_RUN_PLAY,
                Source::Beat => m::AUTO_RUN_BEAT,
                Source::Code(_) => m::AUTO_RUN_CODE,
            },
            None => self.auto_runtime.note?,
        };
        Some(self.tr(note).to_owned())
    }
    pub(super) fn auto_stop(&mut self) {
        self.auto_runtime.folded = false;
        if self.auto_runtime.session.take().is_some() {
            self.gpu.auto_release();
        }
        self.auto_runtime.note = None;
    }
    pub(super) fn auto_reset(&mut self) {
        self.gpu.auto_release();
        self.auto_runtime = Runtime::default();
    }
    fn auto_cancel(&mut self, note: Text) {
        self.auto_stop();
        self.auto_runtime.note = Some(note);
    }
    fn auto_source(&self) -> Result<Source, Text> {
        if self.external_timecode_selected() {
            self.external_timecode()
                .map(|(_, id)| Source::Code(id))
                .ok_or(m::AUTO_RUN_UNLOCKED)
        } else if self.auto_follow_beat() {
            Ok(Source::Beat)
        } else {
            Ok(Source::Song)
        }
    }

    fn auto_input(&self) -> Option<&crate::preferences::AudioInputSource> {
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.network_panel
                .audio
                .source()
                .filter(|_| !self.network_panel.audio.warm())
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            None
        }
    }
    fn auto_gate(&self, live: bool) -> Result<(), Text> {
        let ws = &self.workspace;
        let a = &ws.arena;
        if !editor_visible(ws, self.drawer, self.auto_runtime.folded, live)
            || (live
                && (!self.desk_active || self.command_surface.is_some() || self.pad_editor_open()))
            || self.midi_routing() != MidiRouting::Perform
            || self.on_air_hold.armed()
            || self.launch.pending()
            || self.picture_warning().is_some()
            || self.gpu.phrase_auditioning()
            || self.editing_phrases()
            || a.show_shortcuts
            || a.show_midi_map
            || a.midi_learn_armed.is_some()
            || a.freeze_hold
            || a.blackout
            || a.global_bypass
            || a.show_test_card
            || a.take_active
            || a.take_target.is_some()
            || a.take_returning
            || ws.waiting_preview().is_some()
            || a.audition.draft.is_some()
            || a.audition.next_beat
            || !(a.master_opacity > 0. && a.master_opacity <= 1.)
            || self.conversions.pending_trim_update()
            || (live && (self.beginner_practice || self.stage_disconnected))
        {
            return Err(m::AUTO_RUN_GUARD);
        }
        // An explicitly routed source is not interchangeable with the local
        // grid. A silent but fresh PCM frame is fine; a stale device is not.
        #[cfg(any(windows, target_os = "macos"))]
        if live
            && self.auto_input().is_some()
            && self.network_panel.audio.metronome_sample().is_none()
        {
            return Err(m::AUTO_RUN_UNLOCKED);
        }
        if self.gpu.program_fault()
            || self.gpu.holding_for_media_failure()
            || self.gpu.media_notice.is_some()
        {
            return Err(m::AUTO_RUN_MEDIA);
        }
        if self.gpu.live_stage_layer(ws).is_some()
            || self.waiting_spout_layer().is_some()
            || STAGE_LAYERS
                .into_iter()
                .any(|l| ws.running_slot(l).is_some_and(|s| s.lyrics.is_some()))
        {
            return Err(m::AUTO_RUN_INPUT);
        }
        if a.piano_flash.strobe
            || !(0.0..=0.08).contains(&a.knobs[4].value)
            || strobe(&a.effects_stack)
            || a.layer_effects.iter().any(|rack| strobe(rack))
            || STAGE_LAYERS.into_iter().any(|l| {
                ws.running_slot(l).is_some_and(|s| {
                    matches!(
                        s.effect_clip,
                        Some(
                            EffectClipKind::BeatStrobe
                                | EffectClipKind::Rack(crate::fx::ids::BEAT_STROBE)
                        )
                    ) || strobe(&s.clip_effects)
                })
            })
        {
            return Err(m::AUTO_RUN_STROBE);
        }
        Ok(())
    }

    fn auto_prepare(&self, live: bool) -> Result<Guard, Text> {
        self.auto_gate(live)?;
        if !self.desk_active || self.gpu.waiting_for_scene() {
            return Err(m::AUTO_RUN_GUARD);
        }
        let mut guard = Guard::capture(&self.workspace, self.output_sessions())?;
        guard.input = self.auto_input().cloned();
        if live
            && guard
                .targets
                .iter()
                .any(|t| self.gpu.media_retry_error(t.key).is_some())
        {
            return Err(m::AUTO_RUN_MEDIA);
        }
        Ok(guard)
    }

    pub(super) fn auto_preview_start(&mut self, seconds: f32) {
        if self.cancel_auto_folder() {
            return;
        }
        if self.auto_live() {
            return;
        }
        self.auto_stop();
        let guard = match self.auto_prepare(false) {
            Ok(g) => g,
            Err(note) => {
                self.auto_cancel(note);
                return;
            }
        };
        let offset = (seconds * 1000.).round() as u32;
        if !seconds.is_finite()
            || seconds < 0.
            || self
                .workspace
                .auto_show
                .as_ref()
                .is_none_or(|s| offset >= s.song.duration_ms)
        {
            self.auto_cancel(m::AUTO_RUN_POSITION);
            return;
        }
        if self.gpu.auto_begin_monitor(Instant::now()).is_err() {
            self.auto_cancel(m::AUTO_RUN_DECODE);
            return;
        }
        self.auto_runtime.cursor = offset;
        self.auto_runtime.session = Some(Session {
            guard,
            mode: Mode::Preview {
                offset,
                started: None,
                #[cfg(any(windows, target_os = "macos"))]
                check: None,
            },
        });
    }

    /// This method is called only by a deliberate local Play/Confirm click.
    /// We do not open an output, switch the lock, restore audio or dispatch a
    /// cue here. The next transport sample rechecks all guards after real I/O.
    pub(super) fn auto_live_start(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        if self.wait_for_phones() { return; }
        if self.cancel_auto_folder() {
            return;
        }
        if !self.workspace.auto_editor_unlocked()
            || self.drawer != Some(Drawer::AutoShow)
            || self.auto_live()
        {
            return;
        }
        let guard = match self.auto_prepare(true) {
            Ok(g) => g,
            Err(note) => {
                self.auto_cancel(note);
                return;
            }
        };
        let source = match self.auto_source() {
            Ok(s) => s,
            Err(note) => {
                self.auto_cancel(note);
                return;
            }
        };
        let now = Instant::now();
        let mut mode = Mode::Armed { at: now, source };
        if let Some(Session {
            guard: prior,
            mode: Mode::Armed { at, source: old },
        }) = self.auto_runtime.session.as_ref()
        {
            let press = press_age(now.saturating_duration_since(*at));
            if press == Press::Ignore {
                return;
            }
            if press == Press::Confirm {
                if *old != source
                    || prior.input != guard.input
                    || !prior.matches(&self.workspace, self.output_sessions())
                {
                    self.auto_cancel(m::AUTO_RUN_CHANGED);
                    return;
                }
                let Some(clock) = Clock::new(source, &self.auto_sample(now, DeskBeat::Waiting))
                else {
                    self.auto_cancel(m::AUTO_RUN_UNLOCKED);
                    return;
                };
                mode = Mode::Live {
                    clock,
                    applied: None,
                };
            }
        }
        self.auto_stop();
        self.gpu.stop_sketch();
        self.auto_runtime.cursor = 0;
        self.auto_runtime.session = Some(Session { guard, mode });
    }
    fn auto_sample(&self, now: Instant, beat: DeskBeat) -> Sample {
        Sample {
            now,
            beat,
            phase: self.metronome_phase(),
            timecode: self.external_timecode(),
        }
    }

    /// After MIDI, OSC, Art-Net, timecode and quantized hand controls. No
    /// late or background rehearsal result can call commit_auto_cue on Program.
    pub(super) fn auto_runtime_tick(&mut self, beat: DeskBeat) {
        let Some(mut session) = self.auto_runtime.session.take() else {
            return;
        };
        match self.auto_step(&mut session, beat) {
            Ok(()) => self.auto_runtime.session = Some(session),
            Err(note) => {
                self.gpu.auto_release();
                self.auto_runtime.note = Some(note);
            }
        }
    }
    fn auto_step(&mut self, s: &mut Session, beat: DeskBeat) -> Result<(), Text> {
        let now = Instant::now();
        let live = !matches!(s.mode, Mode::Preview { .. });
        self.auto_gate(live)?;
        #[cfg(any(windows, target_os = "macos"))]
        if let Mode::Preview { check: Some(player), started, .. } = &s.mode {
            if !self.allow_song_check() || !self.song_route_matches(player.route()) {
                return Err(m::AUTO_CHECK_STOPPED);
            }
            // Submit no frames until decode + dedicated device checks finish.
            if !player.ready(now, *started)? {
                return Ok(());
            }
        }
        if (live && s.guard.input.as_ref() != self.auto_input())
            || !s.guard.matches(&self.workspace, self.output_sessions())
        {
            return Err(m::AUTO_RUN_CHANGED);
        }
        let show = self
            .workspace
            .auto_show
            .as_ref()
            .ok_or(m::AUTO_RUN_MISSING)?;
        let ms = match &mut s.mode {
            Mode::Armed { at, source } => {
                if !self.desk_active || now.saturating_duration_since(*at) >= CONFIRM {
                    return Err(m::AUTO_RUN_EXPIRED);
                }
                if self.auto_source()? != *source {
                    return Err(m::AUTO_RUN_UNLOCKED);
                }
                return Ok(());
            }
            Mode::Preview { offset, started, .. } => {
                let age = started.map_or(0, |at| {
                    now.saturating_duration_since(at)
                        .as_millis()
                        .min(u128::from(u32::MAX)) as u32
                });
                offset.saturating_add(age)
            }
            Mode::Live { clock, applied } => {
                if (applied.is_none() && !self.desk_active) || self.auto_source()? != clock.source()
                {
                    return Err(m::AUTO_RUN_UNLOCKED);
                }
                let sample = self.auto_sample(now, beat);
                let position = clock
                    .position(&show.song, &sample, |elapsed| {
                        (elapsed >= self.timecode_delay_ms().max(0) as u64)
                            .then(|| self.apply_timecode_delay(elapsed))
                    })
                    .map_err(|_| m::AUTO_RUN_UNLOCKED)?;
                let Some(ms) = position else {
                    return Ok(());
                };
                if ms < self.auto_runtime.cursor {
                    return Err(m::AUTO_RUN_UNLOCKED);
                }
                ms
            }
        };
        if ms >= show.song.duration_ms {
            self.auto_runtime.cursor = show.song.duration_ms;
            return Err(if live {
                m::AUTO_RUN_END
            } else {
                m::AUTO_RUN_PREVIEW_END
            });
        }
        let cue = *show.cue_at(ms).ok_or(m::AUTO_RUN_MISSING)?;
        let shot = Shot {
            cue,
            ms,
            bar: clock::bar(&show.song, ms),
        };
        match &mut s.mode {
            Mode::Preview { started, .. } => {
                let shown = self
                    .gpu
                    .auto_poll_monitor(&self.workspace, shot, now)
                    .map_err(|_| m::AUTO_RUN_DECODE)?;
                if let Some(shown) = shown {
                    started.get_or_insert(now);
                    self.auto_runtime.cursor = shown;
                }
                #[cfg(any(windows, target_os = "macos"))]
                if let Mode::Preview { check: Some(player), offset, started: Some(first) } = &mut s.mode {
                    let picture = match shown {
                        None => None,
                        Some(stamp) => Some(stamp.checked_sub(*offset).ok_or(m::AUTO_CHECK_LATE)?),
                    };
                    player.picture(now, *first, ms.checked_sub(*offset).ok_or(m::AUTO_CHECK_LATE)?, picture)?;
                }
            }
            Mode::Live { applied, .. } => {
                if *applied != Some(cue.at_ms) {
                    if self.gpu.waiting_for_scene()
                        || STAGE_LAYERS.into_iter().zip(cue.columns).any(|(l, c)| {
                            c.is_some_and(|col| self.gpu.media_retry_error((l, col)).is_some())
                        })
                    {
                        return Err(m::AUTO_RUN_MEDIA);
                    }
                    let signals = self.picture_signals();
                    if !self.workspace.commit_auto_cue(&cue, signals) {
                        return Err(m::AUTO_RUN_HELD);
                    }
                    s.guard.desk = Identity::read(&self.workspace);
                    *applied = Some(cue.at_ms);
                }
                self.gpu.auto_program(s.guard.desk, shot);
                self.auto_runtime.cursor = ms;
            }
            Mode::Armed { .. } => return Err(m::AUTO_RUN_EXPIRED),
        }
        Ok(())
    }
}

// Methods live here, not on the musical transport. Only the explicit file
// confirmation can attach a Player to a freshly created Preview variant.
#[cfg(any(windows, target_os = "macos"))]
impl VoidCastStudioView {
    pub(super) fn song_check_route(&self) -> Option<&metronome::check::Route> {
        match &self.auto_runtime.session.as_ref()?.mode {
            Mode::Preview {
                check: Some(player),
                ..
            } => Some(player.route()),
            _ => None,
        }
    }

    pub(super) fn start_song_check(
        &mut self,
        path: std::path::PathBuf,
        route: metronome::check::Route,
        cursor: u32,
    ) {
        if !self.allow_song_check()
            || self.auto_previewing()
            || self.song_route().as_ref() != Some(&route)
        {
            return;
        }
        let Some(remaining) = self
            .workspace
            .auto_show
            .as_ref()
            .and_then(|s| s.song.duration_ms.checked_sub(cursor))
            .filter(|n| *n > 0)
        else {
            return;
        };
        self.auto_preview_start(cursor as f32 / 1000.);
        let Some(Mode::Preview {
            check,
            offset,
            started: None,
        }) = self.auto_runtime.session.as_mut().map(|s| &mut s.mode)
        else {
            return;
        };
        if *offset != cursor {
            self.auto_cancel(m::AUTO_RUN_POSITION);
            return;
        }
        match metronome::check::Player::start(path, route, cursor, remaining) {
            Ok(player) => *check = Some(player),
            Err(note) => self.auto_cancel(note),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autoshow::{AutoShow, Edit, SongAnalysis, Style};

    fn score() -> StudioWorkspace {
        let mut ws = StudioWorkspace::new();
        ws.auto_show = Some(
            AutoShow::generate(&ws, SongAnalysis::preset(120., 30_000), Style::Techno).unwrap(),
        );
        ws
    }
    #[test]
    fn auto_playback_requires_the_editor_or_an_explicitly_folded_live_transport() {
        let mut ws = score();
        let sessions = on_air::Sessions::test_stage(7);
        let guard = Guard::capture(&ws, sessions).unwrap();
        let editor = Some(Drawer::AutoShow);
        assert!(editor_visible(&ws, editor, false, true));
        assert!(editor_visible(&ws, editor, false, false));
        assert!(!editor_visible(&ws, None, false, true));
        assert!(!editor_visible(&ws, None, true, false));
        assert!(!editor_visible(&ws, Some(Drawer::Preferences), true, true));
        assert!(editor_visible(&ws, None, true, true));

        ws.enter_on_air().unwrap();
        assert!(!guard.matches(&ws, sessions));
        assert!(Guard::capture(&ws, sessions).is_err());
        for drawer in [None, editor] {
            for live in [false, true] {
                assert!(!editor_visible(&ws, drawer, false, live));
                assert!(!editor_visible(&ws, drawer, true, live));
            }
        }
    }

    #[test]
    fn auto_arming_rejects_a_double_click_and_expired_confirmation() {
        assert_eq!(press_age(Duration::ZERO), Press::Ignore);
        assert_eq!(press_age(Duration::from_millis(499)), Press::Ignore);
        assert_eq!(press_age(Duration::from_millis(500)), Press::Confirm);
        assert_eq!(press_age(Duration::from_millis(4999)), Press::Confirm);
        assert_eq!(press_age(Duration::from_secs(5)), Press::Arm);
    }
    #[test]
    fn auto_session_follows_real_clocks_but_not_a_takeover_or_replaced_project() {
        let mut ws = score();
        let sessions = on_air::Sessions::default();
        let guard = Guard::capture(&ws, sessions).unwrap();
        ws.advance_desk_transports(0.016, 0.016, Default::default());
        assert!(guard.matches(&ws, sessions));
        assert!(!guard.matches(&ws, on_air::Sessions::test_stage(1)));
        let edits: &[fn(&mut StudioWorkspace)] = &[
            |w| w.arena.project_generation = w.arena.project_generation.wrapping_add(1),
            |w| w.arena.master_opacity = 0.25,
            |w| w.clip_matrix.layer_opacity[0] = 0.21,
            |w| w.arena.crossfader = 0.13,
            |w| w.arena.effects_stack[0].opacity = 0.1,
            |w| w.arena.layer_effects[1].push(crate::fx::new_slot(4).unwrap()),
            |w| w.arena.layer_strips[0].pos_x += 0.15,
            |w| {
                w.trigger_clip_live(0, 1).unwrap();
            },
            |w| {
                w.auto_show = None;
            },
        ];
        for edit in edits {
            let mut changed = ws.clone();
            edit(&mut changed);
            assert!(!guard.matches(&changed, sessions));
        }
        let mut show = ws.auto_show.take().unwrap();
        show.edit(&ws, Edit::Lock(0, true)).unwrap();
        ws.auto_show = Some(show);
        assert!(!guard.matches(&ws, sessions));
    }
    #[test]
    fn auto_arming_rechecks_even_inactive_clip_assignments_and_strobe_racks() {
        let mut ws = score();
        let sessions = on_air::Sessions::default();
        let guard = Guard::capture(&ws, sessions).unwrap();
        let (l, c) = guard.targets.last().unwrap().key;
        ws.clip_matrix
            .slot_mut(l, c)
            .unwrap()
            .clip_effects
            .push(crate::fx::new_slot(4).unwrap());
        assert!(!guard.matches(&ws, sessions));
        let slot = ws.clip_matrix.slot_mut(l, c).unwrap();
        slot.clip_effects.pop();
        slot.transport.media_epoch = slot.transport.media_epoch.wrapping_add(1);
        assert!(!guard.matches(&ws, sessions));
        let slot = ws.clip_matrix.slot_mut(l, c).unwrap();
        let mut effect = crate::fx::new_slot(crate::fx::ids::BEAT_STROBE).unwrap();
        effect.bypassed = false;
        slot.clip_effects.push(effect);
        assert!(matches!(Guard::capture(&ws,sessions),Err(text) if text==m::AUTO_RUN_STROBE));
    }
}
