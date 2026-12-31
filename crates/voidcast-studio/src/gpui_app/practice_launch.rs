//! The one-click practice launcher is a separate local workspace. Only
//! prepare a show in memory; never grant Ctrl+S an existing save target.
use super::*;
use crate::show_file::LoadedShow;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PracticeLaunch {
    BuiltIn,
    Copy(String),
    Failed,
}

impl PracticeLaunch {
    pub(super) fn requested(args: &[String]) -> bool {
        args.iter()
            .any(|a| crate::preferences::practice_argument(a))
    }

    pub(super) fn prepare(ws: &mut StudioWorkspace, args: &[String]) -> Self {
        let mut requests = args
            .iter()
            .filter(|a| crate::preferences::practice_argument(a));
        let Some(first) = requests.next() else {
            return Self::Failed;
        };
        if requests.next().is_some() {
            return Self::Failed;
        }
        let Some(file) = first.strip_prefix("--practice=") else {
            return Self::BuiltIn;
        };
        let path = Path::new(file);
        if !path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("voidshow"))
        {
            return Self::Failed;
        }
        // Applying a show stages its manual pads, never starts them. Constrain
        // this shortcut to the initial authoring workspace, not a live session.
        let staged = LoadedShow::open(path, None).and_then(|show| {
            if show.missing() != 0 {
                return Err("Practice project is missing media".into());
            }
            show.apply(ws, true)
        });
        if let Err(e) = staged {
            eprintln!("Cannot load practice copy: {e}");
            return Self::Failed;
        }
        let label = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect();
        Self::Copy(label)
    }

    pub(super) fn start(
        &self,
        view: &mut VoidCastStudioView,
        window: &mut Window,
        cx: &mut Context<VoidCastStudioView>,
    ) {
        view.beginner_practice = true;
        view.practice_return_layout = Some(view.prefs.layout);
        view.prefs.layout = Layout::Beginner;
        view.workspace.arena.show_dj_booth = false;
        view.focus_lesson(0, window, cx);
        let msg = match self {
            Self::BuiltIn => view
                .tr(crate::msg::practice_launch::LOCAL_PRACTICE_TAP_L1_START_EXTERNAL)
                .to_owned(),
            Self::Copy(name) => format!(
                "{} · {name} · {}",
                view.tr(crate::msg::practice_launch::PRACTICE_COPY),
                view.tr(crate::msg::practice_launch::TAP_L1_START)
            ),
            Self::Failed => view
                .tr(crate::msg::practice_launch::PRACTICE_SHOW_UNAVAILABLE_CHECK_ITS_FILES)
                .to_owned(),
        };
        view.flash(msg);
    }
}

/// Do not preview an ejected, parked or hidden pad. In particular a virtual
/// test beat is not an input and must never light an audio or FX cell.
fn pulse_available(ws: &StudioWorkspace, layer: u16) -> bool {
    let index = usize::from(layer);
    if !matches!(
        ws.track_role(layer),
        Some(TrackRole::Overlay | TrackRole::Material | TrackRole::Lyrics)
    ) || !ws.solo_allows(layer)
        || ws
            .arena
            .layer_strips
            .get(index)
            .is_none_or(|strip| strip.bypassed)
    {
        return false;
    }
    ws.clip_matrix
        .active_slot_per_layer
        .get(index)
        .copied()
        .flatten()
        .and_then(|id| ws.clip_matrix.slots.get(id as usize))
        .is_some_and(|s| s.has_media && s.effect_clip.is_none() && s.audio_input.is_none())
}

fn pulse_layer(ws: &StudioWorkspace) -> Option<u16> {
    if let Some(r) = ws.arena.audio_reaction {
        return pulse_available(ws, r.layer).then_some(r.layer);
    }
    // A fresh project has no focused pad. A scene launch intentionally
    // leaves selection alone, so defaulting to selected_layer (L1) here
    // would pump the backdrop instead of the object above it.
    if ws.arena.selected_clip.is_none() {
        if let Some(column) = ws.arena.active_column {
            let overlay = STAGE_LAYERS.into_iter().find(|&layer| {
                ws.track_role(layer) == Some(TrackRole::Overlay)
                    && pulse_available(ws, layer)
                    && ws
                        .clip_matrix
                        .slot(layer, column)
                        .is_some_and(|pad| pad.active && pad.lyrics.is_none())
            });
            if overlay.is_some() {
                return overlay;
            }
        }
    }
    std::iter::once(ws.arena.selected_layer as u16)
        .chain([STAGE_LAYERS[1]])
        .chain(STAGE_LAYERS)
        .find(|&l| pulse_available(ws, l))
}

impl VoidCastStudioView {
    fn practice_has_input(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        if self.network_panel.audio.source().is_some() {
            return true;
        }
        self.workspace.active_audio_input().is_some()
    }

    fn pulse_allowed(&self) -> bool {
        self.beginner_practice
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && !self.workspace.arena.show_midi_map
            && !self.emergency_cut_latched
            && !self.has_outputs()
    }

    /// Show the target on the button before a tap, not just after it.
    pub(super) fn practice_pulse_hint(&self) -> Option<u16> {
        if !self.pulse_allowed()
            || self.practice_has_input()
            || self.workspace.arena.global_bypass
            || self.workspace.arena.blackout
            || self.workspace.arena.freeze_hold
        {
            return None;
        }
        pulse_layer(&self.workspace)
    }

    pub(super) fn toggle_practice_pulse(&mut self) {
        if self.gpu.practice_pulse().is_some() {
            self.gpu.set_practice_pulse(None);
        } else if !self.pulse_allowed() {
            self.flash(self.tr(crate::msg::practice_launch::RETURN_LOCAL_PRACTICE_FIRST));
        } else if self.practice_has_input() {
            self.flash(self.tr(crate::msg::practice_launch::USING_REAL_INPUT_STOP_BEFORE_TRYING));
        } else if self.workspace.arena.global_bypass
            || self.workspace.arena.blackout
            || self.workspace.arena.freeze_hold
        {
            self.flash(self.tr(crate::msg::practice_launch::RELEASE_GLOBAL_BYPASS_BLACKOUT_FREEZE_FIRST));
        } else if let Some(layer) = pulse_layer(&self.workspace) {
            self.gpu.set_practice_pulse(Some(layer));
        } else {
            self.flash(self.tr(crate::msg::practice_launch::LAUNCH_VISUAL_TARGET_LAYER_FIRST_NO));
        }
    }

    /// A real input takes priority permanently, even after a dropout. No
    /// silent fallback to a synthetic beat in the middle of a performance.
    pub(super) fn sync_practice_pulse(&mut self) {
        if let Some(layer) = self.gpu.practice_pulse() {
            let next = self
                .workspace
                .arena
                .audio_reaction
                .map_or(layer, |r| r.layer);
            if !self.pulse_allowed()
                || self.practice_has_input()
                || !pulse_available(&self.workspace, next)
            {
                self.gpu.set_practice_pulse(None);
            } else if next != layer {
                self.gpu.set_practice_pulse(Some(next));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_beat_follows_the_selected_picture_and_never_selects_a_hidden_layer() {
        let mut desk = StudioWorkspace::new();
        desk.apply_default_scene();
        assert_eq!(pulse_layer(&desk), Some(0));
        desk.arena.selected_layer = 3;
        assert_eq!(pulse_layer(&desk), Some(3));
        desk.arena.layer_strips[3].bypassed = true;
        assert_ne!(pulse_layer(&desk), Some(3));
        desk.arena.audio_reaction = Some(crate::workspace::AudioReaction {
            layer: 3,
            mode: crate::workspace::AudioReactionMode::Zoom,
            amount: 0.5,
        });
        assert_eq!(pulse_layer(&desk), None);
        desk.arena.layer_strips[3].bypassed = false;
        desk.arena.selected_layer = 0;
        assert_eq!(pulse_layer(&desk), Some(3));
        desk.eject_all_arena_layers();
        assert_eq!(pulse_layer(&desk), None);
        assert!(!pulse_available(&desk, u16::MAX));
    }

    #[test]
    fn a_fresh_scene_pulses_the_launched_overlay_until_a_pad_is_chosen() {
        let mut desk = StudioWorkspace::new();
        desk.set_track_role(1, TrackRole::Overlay).unwrap();
        desk.eject_all_arena_layers();
        desk.arena.selected_layer = 0;
        desk.arena.selected_clip = None;
        desk.trigger_arena_column(0).unwrap();
        assert_eq!(pulse_layer(&desk), Some(1));
        assert_eq!(desk.arena.selected_clip, None);
        assert_eq!(desk.arena.selected_layer, 0);
        desk.arena.layer_strips[1].bypassed = true;
        assert_eq!(pulse_layer(&desk), Some(0));
        desk.arena.layer_strips[1].bypassed = false;
        desk.trigger_clip_live(0, 0).unwrap();
        assert_eq!(pulse_layer(&desk), Some(0));
        desk.trigger_clip_live(1, 0).unwrap();
        assert_eq!(pulse_layer(&desk), Some(1));
    }

    #[test]
    fn a_bad_or_ambiguous_practice_argument_never_replaces_the_initial_set() {
        let mut desk = StudioWorkspace::new();
        desk.apply_default_scene();
        let original = desk.arena.selected_clip;
        for args in [
            vec!["--practice=".into()],
            vec!["--practice=not-a-project.png".into()],
            vec!["--practice".into(), "--practice=other.voidshow".into()],
        ] {
            assert!(PracticeLaunch::requested(&args));
            assert_eq!(
                PracticeLaunch::prepare(&mut desk, &args),
                PracticeLaunch::Failed
            );
            assert_eq!(desk.arena.selected_clip, original);
        }
        assert_eq!(
            PracticeLaunch::prepare(&mut desk, &["--practice".into()]),
            PracticeLaunch::BuiltIn
        );
        assert!(!PracticeLaunch::requested(&["--beginner".into()]));
    }

    #[test]
    fn a_practice_copy_is_staged_without_live_actions_or_source_edits() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("光与影 01.voidshow");
        let mut source = StudioWorkspace::new();
        source.arena.master_opacity = 0.37;
        crate::show_file::save(&source, &path, None).unwrap();
        let original = std::fs::read(&path).unwrap();
        let mut desk = StudioWorkspace::new();
        desk.apply_default_scene();
        let arg = format!("--practice={}", path.display());
        assert_eq!(
            PracticeLaunch::prepare(&mut desk, &[arg]),
            PracticeLaunch::Copy("光与影 01".to_owned())
        );
        assert_eq!(desk.mode, StudioMode::Authoring);
        assert!(!desk.arena.take_active);
        assert!((desk.arena.master_opacity - 0.37).abs() < 0.0001);
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
}
