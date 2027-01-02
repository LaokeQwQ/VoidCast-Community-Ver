//! File browser suggestions. Clicking a result only selects Preview.
//! Local learning and explicitly requested deck analysis are independent.
#[cfg(any(windows, target_os = "macos"))]
pub(super) mod audio;
#[cfg(any(windows, target_os = "macos"))]
mod inspect;
mod next;
mod reference;
mod share;
use super::*;
use crate::smart_assist::{
    materials::{material_id, mood_tags, named_bpm, poster_color},
    memory::{key, profile, Mix, Reply, Request, Worker},
    AssetProfile, BpmRelation, Feedback, MoodTag, Recommendation, RecommendationReason as Why,
    SuggestionContext,
};

type Pad = (u16, u16);
pub(super) type FolderHints =
    std::collections::HashMap<u64, (Option<Feedback>, f32, Option<AssetProfile>)>;

#[derive(Clone, Copy)]
enum Control {
    Enable(bool),
    Prefer(u64, Option<Feedback>, u64),
    Clear,
}

#[derive(Clone, Copy)]
enum Frame {
    /// Only committed Program pictures, never a click, preview or poster.
    Program(Mix),
    /// An in-flight media switch must retain the previous transition anchor.
    Pending,
    /// A blocked or synthetic frame ends the observation window.
    Pause,
}

#[derive(Default)]
pub(super) struct Recommendations {
    worker: Option<Worker>,
    share: share::Panel,
    enabled: bool,
    waiting: bool,
    failed: bool,
    count: usize,
    has_edits: bool,
    feedback: Vec<(u64, Feedback)>,
    in_use: bool,
    next_sample: Option<Instant>,
    end_pending: Option<u64>,
    rerank: Option<Instant>,
    pending: Option<Control>,
    saving: Option<Instant>,
    warned_until: Option<Instant>,
    previous: Option<Mix>,
    #[cfg(any(windows, target_os = "macos"))]
    scan: audio::Scan,
    clock: reference::StageClock,
    has_dj_title: bool,
    refresh: Option<Instant>,
    serial: u64,
    candidates: Vec<(Pad, AssetProfile)>,
    context: SuggestionContext,
    rows: Vec<Recommendation>,
    rotation: next::Rotation,
    clear_until: Option<Instant>,
}

impl Recommendations {
    pub(super) fn new(capture: bool) -> Self {
        Self {
            worker: if capture {
                None
            } else {
                let path = profile::directory().join("material-affinity.json");
                let prior = studio_dir().join("material-affinity.json");
                Worker::start(path, Some(prior)).ok()
            },
            waiting: true,
            ..Default::default()
        }
    }

    pub(super) fn reset_show(&mut self) {
        self.share.forget();
        self.rotation = next::Rotation::default();
        self.pause();
        self.clear_until = None;
        self.context = SuggestionContext::default();
        self.clock = reference::StageClock::default();
        self.has_dj_title = false;
        #[cfg(any(windows, target_os = "macos"))]
        self.scan.clear();
        self.invalidate();
    }

    fn invalidate(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.rows.clear();
        self.candidates.clear();
        self.refresh = None;
    }

    fn control(&mut self, message: Control) {
        if self.waiting || self.pending.is_some() || self.worker.is_none() {
            return;
        }
        // Stop learning *now*. A full event queue during a quick performance
        // can delay saving a privacy choice, never silently discard it.
        self.waiting = true;
        self.pending = Some(message);
        self.saving = Some(Instant::now());
        self.warned_until = None;
        self.clear_until = None;
        if !matches!(message, Control::Prefer(..)) {
            self.share.forget();
            self.rotation = next::Rotation::default();
            self.previous = None;
            self.next_sample = None;
            self.end_pending = None;
        }
        self.invalidate();
        #[cfg(any(windows, target_os = "macos"))]
        if matches!(message, Control::Clear | Control::Enable(false)) {
            self.scan.clear();
        }
        self.flush_control();
    }

    // Waiting for the initial read does not block Quit. Once the operator
    // changes a preference, wait for the disk receipt, not just a queue slot.
    // A stalled profile must still offer an explicit way out.
    pub(super) fn exit_notice(&mut self, now: Instant) -> Option<(&'static str, &'static str)> {
        let started = self.saving?;
        if now.saturating_duration_since(started) < Duration::from_secs(2) {
            return Some(crate::msg::companion::SAVING_LOCAL_PREFERENCES_TRY_QUITTING_AGAIN);
        }
        if self.warned_until.take().is_some_and(|t| now < t) {
            return None;
        }
        self.warned_until = Some(now + Duration::from_secs(5));
        Some(crate::msg::companion::LOCAL_PREFERENCES_ARE_NOT_SAVED_QUIT)
    }

    pub(super) fn finish(&mut self) {
        self.share.forget();
        // Fallback for a platform-initiated teardown without a close review.
        // Only at teardown, never in the live frame or input handlers.
        let until = Instant::now() + Duration::from_millis(100);
        while self.pending.is_some() && self.worker.is_some() {
            self.flush_control();
            if self.pending.is_none() || Instant::now() >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.worker.take();
    }

    fn flush_control(&mut self) {
        if let (Some(worker), Some(control)) = (&self.worker, self.pending) {
            let request = match control {
                Control::Enable(v) => Request::Enable(v),
                Control::Clear => Request::Clear,
                Control::Prefer(id, value, at) => Request::Prefer(id, value, at),
            };
            if worker.request(request) {
                self.pending = None;
            }
        }
    }

    fn pause(&mut self) {
        if self.previous.take().is_some() {
            self.end_pending.get_or_insert_with(epoch_ms);
        }
        self.next_sample = None;
    }

    fn update(&mut self, frame: Frame, bpm: Option<f32>, now: Instant) {
        self.flush_control();
        let Some(worker) = &self.worker else { return };
        let mut invalidate = false;
        loop {
            use std::sync::mpsc::TryRecvError;
            let reply = match worker.replies.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.pending = None;
                    self.failed = true;
                    self.enabled = false;
                    self.waiting = false;
                    self.saving = None;
                    self.invalidate();
                    return;
                }
            };
            match reply {
                Reply::Ready {
                    enabled,
                    count,
                    has_edits,
                    feedback,
                } => {
                    self.enabled = enabled;
                    self.count = count;
                    self.has_edits = has_edits;
                    self.feedback = feedback;
                    self.in_use = false;
                    self.failed = false;
                    self.waiting = false;
                    self.saving = None;
                    invalidate = true;
                }
                Reply::Failed | Reply::InUse => {
                    self.in_use = matches!(reply, Reply::InUse);
                    self.failed = !self.in_use;
                    self.enabled = false;
                    self.waiting = false;
                    self.saving = None;
                    self.previous = None;
                    self.feedback.clear();
                    invalidate = true;
                }
                Reply::Refreshed {
                    count,
                    has_edits,
                    feedback,
                } => {
                    self.count = count;
                    self.has_edits = has_edits;
                    self.feedback = feedback;
                    invalidate = true;
                }
                Reply::Count(n) => {
                    self.count = n;
                    self.rerank = None;
                }
                Reply::Ranked(serial, rows) if self.serial == serial => self.rows = rows,
                Reply::Ranked(..) => {}
            }
        }
        if invalidate {
            self.invalidate();
        }
        if !self.enabled || self.waiting || self.pending.is_some() {
            return;
        }
        if matches!(frame, Frame::Pause) {
            self.pause();
        }
        let Some(worker) = &self.worker else { return };
        if let Some(at) = self.end_pending {
            if !worker.request(Request::End(at)) {
                return;
            }
            self.end_pending = None;
        }
        let Frame::Program(mix) = frame else { return };
        let changed = self.previous != Some(mix);
        if !changed && self.next_sample.is_some_and(|at| now < at) {
            return;
        }
        if worker.request(Request::Observe {
            mix,
            at: epoch_ms(),
            bpm,
            baseline: self.previous.is_none(),
        }) {
            self.previous = Some(mix);
            self.next_sample = Some(now + Duration::from_secs(2));
            if changed {
                let next = self.refresh;
                self.invalidate();
                self.refresh = next;
            }
        }
    }
}

// A DJ application or system time service can correct the wall clock during a
// show. Preserve a comparable epoch across devices but use monotonic deltas.
fn epoch_ms() -> u64 {
    static START: std::sync::OnceLock<(u64, Instant)> = std::sync::OnceLock::new();
    let (ms, start) = START.get_or_init(|| {
        (
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            Instant::now(),
        )
    });
    ms.saturating_add(start.elapsed().as_millis() as u64)
}

// The edit cursor deliberately leaves Preview alone. A blank pad or a
// different deck must never let the operator tag an earlier picture.
fn preference_target(ws: &StudioWorkspace) -> Option<Pad> {
    let pad = ws.edit_pad().or(ws.arena.selected_clip)?;
    (usize::from(pad.0) == ws.arena.selected_layer
        && (ws.deck_start()..ws.deck_start() + DECK_COLUMNS).contains(&pad.1)
        && ws.slot_role_compatible(pad.0, pad.1)
        && ws.clip_matrix.slot(pad.0, pad.1)?.has_media)
        .then_some(pad)
}

impl VoidCastStudioView {
    // No disk reads on the card's render path. Ignore previous preferences
    // while a reset, pause, or history import is still outstanding.

    fn suggestion_allowed(&self) -> bool {
        let arena = &self.workspace.arena;
        arena.browser_tab == ArenaBrowserTab::Files
            && self.workspace.mode == StudioMode::Authoring
            && !self.show_panel.busy()
            && !self.show_splash
            && !arena.take_active
            && !arena.show_midi_map
            && arena.audition.draft.is_none()
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.emergency_cut_latched
            && self.drawer.is_none()
            && self.capture_path.is_none()
    }

    fn pad_id(&self, (layer, col): Pad) -> Option<u64> {
        let slot = self.workspace.clip_matrix.slot(layer, col)?;
        if !slot.has_media
            || slot.offline_path.is_some()
            || slot.effect_clip.is_some()
            || self.gpu.media_error((layer, col)).is_some()
            || slot.audio_input.is_some()
            || slot.lyrics.is_some()
            || !matches!(
                self.workspace.track_role(layer),
                Some(TrackRole::Material | TrackRole::Overlay)
            )
        {
            return None;
        }
        material_id(slot.media_path.as_deref(), slot.shader_kind)
    }

    fn playing_mix(&self) -> Mix {
        let ws = &self.workspace;
        let route = ws.picture_route();
        std::array::from_fn(|i| {
            let layer = STAGE_LAYERS[i];
            if !route.visible_if(ws, i, None, false)
                || self.gpu.live_stage_layer(ws) == Some(layer)
                || !self.gpu.picture_uploaded(ws, layer)
            {
                return None;
            }
            self.pad_id((layer, route.columns[i]?))
        })
    }

    fn program_frame(&self) -> Frame {
        let ws = &self.workspace;
        let a = &ws.arena;
        if !self.recommendations.enabled
            || self.beginner_practice
            || self.emergency_cut_latched
            || a.freeze_hold
            || a.blackout
            || self.gpu.program_image.is_none()
            || self.gpu.program_black()
            || self.gpu.program_fault()
            || a.show_test_card
            || a.master_opacity <= 0.
            || self.show_splash
            || self.preflight.is_some()
            || self.show_guard.reviewing()
            || self.gpu.holding_for_media_failure()
        {
            return Frame::Pause;
        }
        if a.take_active || self.gpu.waiting_for_scene() {
            return Frame::Pending;
        }
        let mut mix = self.playing_mix();
        // Preserve A -> B while a replacement decoder warms up. If this is
        // the first frame of a loaded show, wait for a complete baseline.
        let route = ws.picture_route();
        for (i, layer) in STAGE_LAYERS.into_iter().enumerate() {
            if let Some(slot) = ws.running_slot(layer) {
                if slot.media_path.is_none()
                    || self.gpu.live_stage_layer(ws) == Some(layer)
                    || !route.visible_if(ws, i, None, false)
                {
                    continue;
                }
                if self.gpu.media_error((layer, slot.column)).is_some() {
                    return Frame::Pause;
                }
                if !self.gpu.picture_uploaded(ws, layer) {
                    let Some(previous) = self.recommendations.previous else {
                        return Frame::Pending;
                    };
                    mix[i] = previous[i];
                }
            }
        }
        Frame::Program(mix)
    }

    /// Material hints are a short-lived projection of the existing caches.
    /// Don't wake the learner or read private history on the rendering thread.
    pub(super) fn auto_show_preferences(&self) -> crate::autoshow::Preferences {
        let mut prefs = crate::autoshow::Preferences::default();
        let state = &self.recommendations;
        let learn = state.enabled && !state.waiting && state.pending.is_none() && !state.failed;
        for layer in STAGE_LAYERS {
            for col in 0..self.workspace.stage_columns() {
                if !self.workspace.clip_matrix.slot(layer, col).is_some_and(|s| s.has_media) {
                    continue;
                }
                let pad = (layer, col);
                if self.gpu.live_input_layer() == Some(layer) {
                    prefs.exclude(layer, col);
                    continue;
                }
                let Some(profile) = self.suggestion_profile(pad) else {
                    prefs.exclude(layer, col);
                    continue;
                };
                let (feedback, affinity) = if learn {
                    let id = self.pad_id(pad);
                    let feedback = state.feedback.iter()
                        .find_map(|&(k, v)| (Some(k) == id).then_some(v));
                    let affinity = state.rows.iter()
                        .find(|row| row.asset.id == profile.id).map_or(0., |row| row.score);
                    (feedback, affinity)
                } else {
                    (None, 0.)
                };
                prefs.include(layer, col, &profile, feedback, affinity);
            }
        }
        prefs
    }

    /// File-keyed snapshot only. No learner requests, probes or pixel buffers.
    pub(super) fn auto_folder_hints(&self) -> FolderHints {
        let mut hints = FolderHints::new();
        let state = &self.recommendations;
        if state.enabled && !state.waiting && state.pending.is_none() && !state.failed {
            for &(id, feedback) in state.feedback.iter().take(crate::smart_assist::MAX_FEEDBACK) {
                hints.insert(id, (Some(feedback), 0., None));
            }
            for row in &state.rows {
                if let Ok(id) = u64::from_str_radix(&row.asset.id, 16) {
                    hints.entry(id).or_default().1 = row.score;
                }
            }
        }
        for layer in STAGE_LAYERS {
            for col in 0..self.workspace.stage_columns() {
                let pad = (layer, col);
                if !self.workspace.clip_matrix.slot(layer, col).is_some_and(|s| s.media_path.is_some()) {
                    continue;
                }
                if let Some(id) = self.pad_id(pad) {
                    hints.entry(id).or_default().2 = self.suggestion_profile(pad);
                }
            }
        }
        hints
    }

    fn suggestion_profile(&self, pad: Pad) -> Option<AssetProfile> {
        let (layer, col) = pad;
        let id = self.pad_id(pad)?;
        let slot = self.workspace.clip_matrix.slot(layer, col)?;
        let color = self
            .gpu
            .custom_thumbs
            .get(&pad)
            .and_then(|image| image.as_bytes(0))
            .and_then(poster_color);
        let name = slot
            .media_path
            .as_deref()
            .and_then(|path| path.rsplit(['/', '\\']).next())
            .unwrap_or("");
        let label = slot
            .shader_kind
            .map(|s| shader_title(s, self.desk_copy()).to_owned())
            .unwrap_or_else(|| slot.label.clone());
        let hints = format!("{label} {name}");
        let bpm = named_bpm(&hints);
        let moods = mood_tags(&hints, slot.shader_kind, color);
        #[cfg(any(windows, target_os = "macos"))]
        let (bpm, moods) = {
            let result = self
                .recommendations
                .scan
                .measured(pad, slot.transport.media_epoch);
            let mut tags = moods;
            if let Some(audio::Analysis::Tempo(_, Some(tag))) = result {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
            (bpm.or_else(|| result.and_then(audio::Analysis::bpm)), tags)
        };
        Some(AssetProfile {
            id: key(id),
            kind: self.workspace.slot_kind(layer, col)?,
            label,
            bpm,
            moods,
            dominant_color: color,
            duration_seconds: None,
        })
    }

    fn available_pad(&self, (layer, col): Pad) -> bool {
        let ws = &self.workspace;
        let start = ws.deck_start();
        (start..start + DECK_COLUMNS).contains(&col)
            && self.live_candidate((layer, col))
            && ws.track_role(layer) == ws.track_role(ws.arena.selected_layer as u16)
            && matches!(
                ws.track_role(layer),
                Some(TrackRole::Material | TrackRole::Overlay)
            )
            && self.gpu.live_input_layer() != Some(layer)
            && ws.can_trigger_remote_clip(layer, col)
            && ws.clip_matrix.slot(layer, col).is_some_and(|s| !s.active)
    }

    // No Program frames were composed while minimized without an output.
    // Do not charge idle time to the last picture or infer a later switch.
    pub(super) fn pause_hidden_recommendations(&mut self, now: Instant) {
        self.poll_private_transfer(now);
        self.recommendations.update(Frame::Pause, None, now);
    }

    pub(super) fn poll_recommendations(&mut self, now: Instant) {
        self.poll_private_transfer(now);
        #[cfg(any(windows, target_os = "macos"))]
        if self.recommendations.scan.progress().is_some() {
            let allowed = self.analysis_allowed();
            if self
                .recommendations
                .scan
                .poll(self.workspace.deck_start(), allowed)
            {
                self.recommendations.invalidate();
            }
        }
        if self.recommendations.worker.is_none() {
            return;
        }
        let ws = &self.workspace;
        let a = &ws.arena;
        // Follow clock ownership even with the browser closed, so reopening
        // after a disconnect cannot revive the last DJ tempo as a local one.
        let local = self.recommendations.clock.local(
            a.bpm,
            a.pro_link.lock_to_master_bpm,
            crate::real_net_sync::live_master(&self.net_snapshot.decks),
        );
        if !self.recommendations.enabled {
            // We still need to consume startup/control replies. No audio or
            // track title is consulted until learning is explicitly on.
            self.recommendations.update(Frame::Pause, None, now);
            return;
        }
        let (dj_bpm, title) = self
            .dj_coach
            .recommendation_source(&self.net_snapshot.decks, now);
        #[cfg(any(windows, target_os = "macos"))]
        let dj_bpm = dj_bpm.or_else(|| {
            let audio = &self.network_panel.audio;
            reference::from_audio(audio.features(), audio.warm())
        });
        let bpm = dj_bpm.or(local).map(f32::round);
        let frame = self.program_frame();
        self.recommendations.update(frame, bpm, now);
        if !self.recommendations.enabled
            || self.recommendations.waiting
            || (!self.suggestion_allowed() && !self.next_allowed())
        {
            if !self.recommendations.candidates.is_empty() {
                self.recommendations.invalidate();
            }
            return;
        }
        let mix = match frame {
            Frame::Program(mix) => mix,
            _ => [None; 4],
        };
        // Withdraw invalid evidence immediately. Keep ordinary pitch changes
        // and other ranking work on the inexpensive half-second cadence.
        if let Some(next) = self.recommendations.refresh.filter(|next| now < *next) {
            let state = &mut self.recommendations;
            if !state.candidates.is_empty()
                && ((state.has_dj_title && title.is_none())
                    || (state.context.bpm.is_some() && bpm.is_none()))
            {
                // Cancel late replies as well, without letting a flapping
                // input or a full worker queue force a scan every frame.
                state.invalidate();
                state.refresh = Some(next);
            }
            return;
        }
        self.recommendations.refresh = Some(now + Duration::from_millis(500));
        self.recommendations.has_dj_title = title.is_some();
        let mut ctx = SuggestionContext {
            role: ws.track_role(a.selected_layer as u16),
            layer: track_index_for_layer(a.selected_layer).map_or(0, |i| i as u8 + 1),
            bpm,
            moods: title.map_or_else(Vec::new, |name| mood_tags(name, None, None)),
            ..Default::default()
        };
        let mut pads = vec![];
        let mut layers = STAGE_LAYERS;
        layers.sort_by_key(|&layer| layer as usize != a.selected_layer);
        for layer in layers {
            if let Some(active) = ws
                .clip_matrix
                .active_slot_per_layer
                .get(layer as usize)
                .copied()
                .flatten()
                .and_then(|id| ws.clip_matrix.slots.get(id as usize))
                .and_then(|slot| self.suggestion_profile((layer, slot.column)))
            {
                if track_index_for_layer(layer as usize)
                    .and_then(|i| mix[i])
                    .is_some_and(|id| key(id) == active.id)
                {
                    ctx.anchor_asset_ids.push(active.id.clone());
                    ctx.moods.extend(active.moods);
                    ctx.dominant_color = ctx.dominant_color.or(active.dominant_color);
                }
                ctx.exclude_asset_ids.push(active.id);
            }
            for col in ws.deck_start()..ws.deck_start() + DECK_COLUMNS {
                let pad = (layer, col);
                if self.available_pad(pad) {
                    if let Some(profile) = self.suggestion_profile(pad) {
                        pads.push((pad, profile));
                    }
                }
            }
        }
        let state = &mut self.recommendations;
        let same = pads == state.candidates && ctx == state.context;
        if same && (pads.is_empty() || state.rerank.is_some_and(|at| now < at)) {
            return;
        }
        // A timer refresh keeps the same clickable rows until replacement.
        // A real context change invalidates actions immediately.
        if !same {
            state.invalidate();
        }
        state.refresh = Some(now + Duration::from_millis(500));
        if pads.is_empty() {
            state.context = ctx;
            return;
        }
        let profiles = pads.iter().map(|(_, profile)| profile.clone()).collect();
        let mut request_ctx = ctx.clone();
        request_ctx.now_ms = epoch_ms();
        if state
            .worker
            .as_ref()
            .is_some_and(|w| w.request(Request::Rank(state.serial, profiles, request_ctx)))
        {
            state.context = ctx;
            state.candidates = pads;
            state.rerank = Some(now + Duration::from_secs(10));
        }
    }

    fn recommendation_reason(&self, row: &Recommendation, _pad: Pad) -> String {
        fn weight(r: &Why) -> u8 {
            match r {
                Why::Favourite | Why::Less => 0,
                Why::OftenPaired { .. } | Why::Followed { .. } => 1,
                Why::AtTempo { .. } => 2,
                Why::OnLayer { .. } => 3,
                Why::Tempo(_) => 4,
                Why::Held { .. } => 5,
                Why::SharedMood(_) => 6,
                Why::SimilarPalette { .. } => 7,
                Why::UsedBefore { .. } => 8,
                Why::Skipped { .. } | Why::RecentlyUsed { .. } => 9,
            }
        }
        match row.reasons.iter().min_by_key(|r| weight(r)) {
            Some(Why::Favourite) => self.tr(crate::msg::companion::FAVOURITE).to_owned(),
            Some(Why::Less) => self.tr(crate::msg::companion::LESS_OFTEN).to_owned(),
            Some(Why::AtTempo { bpm, .. }) => format!("{} {bpm} BPM", self.tr(crate::msg::companion::USED_AT)),
            Some(Why::OnLayer { layer, times }) => {
                format!("L{layer} {} ×{times}", self.tr(crate::msg::companion::USED_RECOMMENDATIONS))
            }
            Some(Why::Held { times }) => format!("{} ×{times}", self.tr(crate::msg::companion::HELD)),
            Some(Why::Skipped { times }) => format!("{} ×{times}", self.tr(crate::msg::companion::SHORT)),
            Some(Why::OftenPaired { shared_scenes, .. }) => {
                format!("{} ×{shared_scenes}", self.tr(crate::msg::companion::LAYERED))
            }
            Some(Why::Followed { times, .. }) => {
                format!("{} ×{times}", self.tr(crate::msg::companion::FOLLOWED))
            }
            Some(Why::Tempo(relation)) => {
                let factor = match relation {
                    BpmRelation::HalfTime => " · ½",
                    BpmRelation::DoubleTime => " · 2×",
                    _ => "",
                };
                #[cfg(any(windows, target_os = "macos"))]
                if self.measured_bpm_used(_pad) {
                    return format!("≈{} BPM{factor}", row.asset.bpm.unwrap_or_default());
                }
                format!("{} BPM{factor}", row.asset.bpm.unwrap_or_default())
            }
            Some(Why::SharedMood(moods)) => {
                use MoodTag::*;
                match moods.first() {
                    Some(Calm) => self.tr(crate::msg::companion::CALM_RECOMMENDATIONS),
                    Some(Dark) => self.tr(crate::msg::companion::DARK),
                    Some(Dreamy) => self.tr(crate::msg::companion::DREAMY),
                    Some(Driving) => self.tr(crate::msg::companion::DRIVING_RECOMMENDATIONS),
                    Some(Euphoric) => self.tr(crate::msg::companion::EUPHORIC),
                    Some(Playful) => self.tr(crate::msg::companion::PLAYFUL),
                    Some(Warm) => self.tr(crate::msg::companion::WARM),
                    Some(Cold) => self.tr(crate::msg::companion::COOL),
                    Some(Organic) => self.tr(crate::msg::companion::ORGANIC),
                    Some(Futuristic) => self.tr(crate::msg::companion::FUTURISTIC),
                    None => "",
                }
                .to_owned()
            }
            Some(Why::SimilarPalette { .. }) => self.tr(crate::msg::companion::SIMILAR_COLOR).to_owned(),
            Some(Why::UsedBefore { count }) => format!("{} ×{count}", self.tr(crate::msg::companion::USED)),
            _ => self.tr(crate::msg::companion::RECENT).to_owned(),
        }
    }

    fn file_reason(&self, row: &Recommendation, pad: Pad) -> String {
        let primary = self.recommendation_reason(row, pad);
        if self.window_size.0 >= 1440. {
            if let Some(Why::Skipped { times }) = row
                .reasons
                .iter()
                .find(|v| matches!(v, Why::Skipped { .. }))
            {
                return format!("{primary} · {} ×{times}", self.tr(crate::msg::companion::SHORT));
            }
        }
        primary
    }

    fn selected_material(&self) -> Option<(Pad, u64, u64)> {
        let ws = &self.workspace;
        let pad = preference_target(ws)?;
        let slot = ws.clip_matrix.slot(pad.0, pad.1)?;
        Some((pad, self.pad_id(pad)?, slot.transport.media_epoch))
    }

    fn preference_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.recommendations;
        if !state.enabled || state.waiting || self.beginner_practice {
            return None;
        }
        let target @ (pad, id, _) = self.selected_material()?;
        let project = self.workspace.arena.project_generation;
        let current = state.feedback.iter().find(|v| v.0 == id).map(|v| v.1);
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .text_color(to_gpui_rgb(self.theme.palette.arena_muted()))
                    .child(format!(
                        "L{}·{:02}",
                        track_index_for_layer(pad.0 as usize)? + 1,
                        pad.1 % DECK_COLUMNS + 1
                    )),
            );
        if current.is_none() && state.feedback.len() >= crate::smart_assist::MAX_FEEDBACK {
            return Some(row.child(self.tr(crate::msg::companion::REMOVE_PREFERENCE_FIRST)));
        }
        for (button, value, label) in [
            (
                "assist-fav",
                Feedback::Favourite,
                self.tr(crate::msg::companion::FAVOURITE),
            ),
            ("assist-less", Feedback::Less, self.tr(crate::msg::companion::LESS_OFTEN)),
        ] {
            let active = current == Some(value);
            let label = if !active {
                label
            } else if value == Feedback::Favourite {
                self.tr(crate::msg::companion::UNFAVOURITE)
            } else {
                self.tr(crate::msg::companion::RESET)
            };
            row = row.child(
                self.keycap(button, label, active)
                    .h(px(20.))
                    .px(px(7.))
                    .text_size(crate::theme::ui_px(10.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.suggestion_allowed()
                            && this.recommendations.enabled
                            && !this.beginner_practice
                            && this.workspace.arena.project_generation == project
                            && this.selected_material() == Some(target)
                            && this
                                .recommendations
                                .feedback
                                .iter()
                                .find(|v| v.0 == id)
                                .map(|v| v.1)
                                == current
                        {
                            this.recommendations.control(Control::Prefer(
                                id,
                                (!active).then_some(value),
                                epoch_ms(),
                            ));
                            cx.notify();
                        }
                    })),
            );
        }
        Some(row)
    }

    /// Keep the first file rows visible in a shallow dock. Do not move the
    /// active recommendation controls or a warning below the list.
    pub(super) fn quiet_suggestions(&self) -> bool {
        let state = &self.recommendations;
        !self.beginner_practice
            && !state.enabled
            && !state.waiting
            && !state.failed
            && !state.in_use
            && state.worker.is_some()
    }

    pub(super) fn render_recommendations(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.recommendations;
        if !self.suggestion_allowed() {
            return div();
        }
        let p = self.theme.palette;
        let mut bar = h_flex().w_full().items_center().gap(px(5.)).flex_wrap();
        if self.beginner_practice {
            bar = bar.child(
                self.body_text(self.tr(crate::msg::companion::PRACTICE_HITS_ARENT_LOGGED))
                    .text_size(crate::theme::ui_px(10.)),
            );
        } else if state.failed || state.worker.is_none() {
            bar = bar.child(
                div()
                    .text_color(to_gpui_rgb(p.arena_amber()))
                    .child(self.tr(crate::msg::companion::LOCAL_HISTORY_UNAVAILABLE)),
            );
        } else {
            let enabled = state.enabled;
            let label = if state.waiting {
                self.tr(crate::msg::companion::LOCAL_LEARNING_RECOMMENDATIONS)
            } else if enabled {
                self.tr(crate::msg::companion::LOCAL_LEARNING)
            } else {
                self.tr(crate::msg::companion::LOCAL_LEARNING_OFF)
            };
            bar = bar.child(
                self.keycap("assist-toggle", label, enabled)
                    .h(px(19.))
                    .px(px(7.))
                    .text_size(crate::theme::ui_px(10.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.beginner_practice
                            && this.suggestion_allowed()
                            && this.recommendations.enabled == enabled
                        {
                            this.recommendations.control(Control::Enable(!enabled));
                        }
                        cx.notify();
                    })),
            );
        }
        if let Some(toggle) = self.sharing_toggle(cx) {
            bar = bar.child(toggle);
        }
        if state.in_use {
            bar = bar.child(
                self.body_text(self.tr(crate::msg::companion::USE_ANOTHER_WINDOW))
                    .text_size(crate::theme::ui_px(10.)),
            );
        }
        if !self.beginner_practice
            && !state.waiting
            && !state.in_use
            && state.worker.is_some()
            && (state.count > 0 || state.has_edits || !state.feedback.is_empty() || state.failed)
        {
            let confirming = state.clear_until.is_some_and(|t| Instant::now() < t);
            let label = if confirming {
                self.tr(crate::msg::companion::CONFIRM)
            } else {
                self.tr(crate::msg::companion::CLEAR_LOCAL_DATA)
            };
            bar = bar.child(
                self.keycap("assist-clear", label, confirming)
                    .h(px(19.))
                    .px(px(6.))
                    .text_size(crate::theme::ui_px(10.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.suggestion_allowed() {
                            return;
                        }
                        let state = &mut this.recommendations;
                        let now = Instant::now();
                        if confirming && state.clear_until.is_some_and(|t| now < t) {
                            state.control(Control::Clear);
                        } else {
                            state.clear_until = Some(now + Duration::from_secs(3));
                        }
                        cx.notify();
                    })),
            );
        }
        let mut block = v_flex()
            .w_full()
            .flex_shrink_0()
            .text_size(crate::theme::ui_px(10.))
            .gap(px(2.))
            .child(bar);
        if let Some(panel) = self.sharing_controls(cx) {
            return block.child(panel);
        }
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(panel) = self.render_analysis(cx) {
            block = block.child(panel);
        }
        if let Some(prefs) = self.preference_bar(cx) {
            block = block.child(prefs);
        }
        if !state.enabled || state.waiting || state.rows.is_empty() {
            return block;
        }
        block = block.child(
            div()
                .text_color(to_gpui_rgb(p.arena_muted()))
                .child(self.tr(crate::msg::companion::SUGGESTIONS_PREVIEW_ONLY)),
        );
        let focus = preference_target(&self.workspace);
        for row in state.rows.iter().take(3) {
            let Some(&(pad, _)) = state.candidates.iter().find(|(_, a)| a.id == row.asset.id)
            else {
                continue;
            };
            if !self.available_pad(pad) {
                continue;
            }
            let epoch = self
                .workspace
                .clip_matrix
                .slot(pad.0, pad.1)
                .map(|slot| slot.transport.media_epoch);
            let serial = state.serial;
            let id = row.asset.id.clone();
            let selected = focus == Some(pad);
            let track = track_index_for_layer(usize::from(pad.0)).unwrap_or_default() + 1;
            let coord = format!("L{track}·{:02}", pad.1 % DECK_COLUMNS + 1);
            block = block.child(
                h_flex()
                    .id(SharedString::from(format!("assist-{}-{}", pad.0, pad.1)))
                    .w_full()
                    .min_w_0()
                    .h(px(21.))
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .bg(to_gpui_rgb(if selected {
                        p.arena_control()
                    } else {
                        p.arena_well()
                    }))
                    .hover(move |el| el.bg(to_gpui_rgb(p.arena_control())))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(coord),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .child(row.asset.label.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(to_gpui_rgb(p.arena_muted()))
                            .child(self.file_reason(row, pad)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.suggestion_allowed()
                            && this.recommendations.serial == serial
                            && this.available_pad(pad)
                            && this
                                .workspace
                                .clip_matrix
                                .slot(pad.0, pad.1)
                                .map(|slot| slot.transport.media_epoch)
                                == epoch
                            && this.pad_id(pad).is_some_and(|candidate| {
                                key(candidate) == id
                                    && !this.playing_mix().contains(&Some(candidate))
                            })
                        {
                            if let Err(err) = this.workspace.select_clip_for_preview(pad.0, pad.1) {
                                this.flash(format!("{err:?}"));
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_waits_for_a_choice_receipt_but_not_for_initial_load_or_a_hung_disk() {
        let (worker, rx, tx) = Worker::paused();
        let mut state = Recommendations {
            worker: Some(worker),
            waiting: true,
            ..Default::default()
        };
        assert!(state.exit_notice(Instant::now()).is_none());
        state.waiting = false;
        state.control(Control::Enable(false));
        assert!(matches!(rx.try_recv(), Ok(Request::Enable(false))));
        // Not pending in the queue is not proof of a successful save.
        assert!(state.pending.is_none());
        let now = state.saving.unwrap();
        assert!(state.exit_notice(now).is_some());
        let late = now + Duration::from_secs(3);
        assert!(state.exit_notice(late).is_some());
        assert!(state.exit_notice(late + Duration::from_secs(6)).is_some());
        assert!(state.exit_notice(late + Duration::from_secs(7)).is_none());
        tx.send(Reply::Ready {
            enabled: false,
            count: 0,
            has_edits: false,
            feedback: vec![],
        })
        .unwrap();
        state.update(Frame::Pause, None, now);
        assert!(state.exit_notice(now).is_none());
        state.control(Control::Clear);
        assert!(state.exit_notice(Instant::now()).is_some());
        tx.send(Reply::Failed).unwrap();
        state.update(Frame::Pause, None, now);
        assert!(state.failed);
        assert!(state.exit_notice(now).is_none());
        state.finish();
    }

    #[test]
    fn teardown_retries_a_privacy_choice_even_when_the_first_send_failed() {
        let (worker, rx, _tx) = Worker::paused();
        assert!(worker.request(Request::End(0)));
        let mut state = Recommendations {
            worker: Some(worker),
            enabled: true,
            ..Default::default()
        };
        state.control(Control::Clear);
        assert!(state.pending.is_some());
        assert!(matches!(rx.try_recv(), Ok(Request::End(0))));
        state.finish();
        assert!(matches!(rx.try_recv(), Ok(Request::Clear)));
        assert!(state.pending.is_none());
    }

    #[test]
    fn feedback_follows_the_edit_cursor_not_a_preview_left_on_another_pad() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 1).unwrap();
        assert_eq!(preference_target(&ws), Some((0, 1)));
        assert!(ws.select_empty_pad(0, 9));
        assert_eq!(ws.arena.selected_clip, Some((0, 1)));
        assert_eq!(preference_target(&ws), None);
        let slot = ws.clip_matrix.slot_mut(0, 9).unwrap();
        slot.has_media = true;
        slot.shader_kind = Some(7);
        assert_eq!(preference_target(&ws), Some((0, 9)));
        ws.arena.selected_layer = 1;
        assert_eq!(preference_target(&ws), None);
        ws.arena.selected_layer = 0;
        ws.arena.active_deck = 1;
        assert_eq!(preference_target(&ws), None);
        ws.arena.active_deck = 0;
        ws.select_clip_for_preview(0, 2).unwrap();
        assert_eq!(preference_target(&ws), Some((0, 2)));
    }

    #[test]
    fn pending_privacy_controls_pause_learning_even_on_a_full_queue() {
        for action in [Control::Enable(false), Control::Clear] {
            let (worker, rx, tx) = Worker::paused();
            let previous = [Some(1), None, None, None];
            let next = [Some(2), None, None, None];
            assert!(worker.request(Request::Observe {
                mix: previous,
                at: 1,
                bpm: None,
                baseline: true
            }));
            let mut state = Recommendations {
                worker: Some(worker),
                enabled: true,
                previous: Some(previous),
                ..Default::default()
            };
            state.control(action);
            assert!(state.waiting && state.pending.is_some() && state.previous.is_none());
            state.update(Frame::Program(next), None, Instant::now());
            assert!(state.previous.is_none());
            assert!(matches!(rx.try_recv(), Ok(Request::Observe { .. })));
            state.update(Frame::Program(next), None, Instant::now());
            assert!(state.waiting && state.pending.is_none());
            assert!(matches!(
                (action, rx.try_recv()),
                (Control::Enable(false), Ok(Request::Enable(false)))
                    | (Control::Clear, Ok(Request::Clear))
            ));
            tx.send(Reply::Ready {
                enabled: matches!(action, Control::Clear),
                count: 0,
                has_edits: false,
                feedback: vec![],
            })
            .unwrap();
            state.update(Frame::Program(next), None, Instant::now());
            assert!(!state.waiting);
            if matches!(action, Control::Clear) {
                assert!(matches!(
                    rx.try_recv(),
                    Ok(Request::Observe { baseline: true, .. })
                ));
            }
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_new_show_forgets_old_scene_context_and_ignores_late_rankings() {
        let (worker, rx, tx) = Worker::paused();
        let mut state = Recommendations {
            worker: Some(worker),
            enabled: true,
            previous: Some([Some(1), None, None, None]),
            ..Default::default()
        };
        state.context.anchor_asset_ids.push("prior".into());
        let serial = state.serial;
        state.reset_show();
        assert_ne!(state.serial, serial);
        assert!(state.context.anchor_asset_ids.is_empty());
        let frame = Frame::Program([Some(2), None, None, None]);
        state.update(frame, None, Instant::now());
        assert!(matches!(rx.try_recv(), Ok(Request::End(_))));
        state.update(frame, None, Instant::now());
        assert!(matches!(
            rx.try_recv(),
            Ok(Request::Observe { baseline: true, .. })
        ));
        drop(tx);
        state.update(Frame::Pause, None, Instant::now());
        assert!(state.failed && !state.enabled && !state.waiting);
    }

    #[test]
    fn stalled_media_blocks_transitions_and_stable_frames_do_not_flood_worker() {
        let (worker, rx, _tx) = Worker::paused();
        let mut state = Recommendations {
            worker: Some(worker),
            enabled: true,
            ..Default::default()
        };
        let a = Frame::Program([Some(2), None, None, None]);
        let b = Frame::Program([Some(3), None, None, None]);
        let now = Instant::now();
        state.update(a, None, now);
        assert!(matches!(
            rx.try_recv(),
            Ok(Request::Observe { baseline: true, .. })
        ));
        state.update(a, Some(110.), now + Duration::from_millis(200));
        state.update(Frame::Pending, None, now + Duration::from_secs(2));
        assert!(rx.try_recv().is_err());
        state.update(b, Some(125.), now + Duration::from_secs(3));
        assert!(matches!(
            rx.try_recv(),
            Ok(Request::Observe {
                baseline: false,
                bpm: Some(125.),
                ..
            })
        ));
        state.update(b, Some(125.), now + Duration::from_secs(5));
        assert!(matches!(
            rx.try_recv(),
            Ok(Request::Observe {
                baseline: false,
                ..
            })
        ));
        state.update(Frame::Pause, None, now + Duration::from_secs(6));
        assert!(matches!(rx.try_recv(), Ok(Request::End(_))));
        state.update(Frame::Pause, None, now + Duration::from_secs(7));
        assert!(rx.try_recv().is_err());
        state.update(a, None, now + Duration::from_secs(8));
        assert!(matches!(
            rx.try_recv(),
            Ok(Request::Observe { baseline: true, .. })
        ));
    }
}
