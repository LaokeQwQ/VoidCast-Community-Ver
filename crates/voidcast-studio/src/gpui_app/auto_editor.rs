//! Local-only editing surface. Neither analysis nor timeline changes can start
//! a performance. The transport is shared with auto_runtime, not the Deck cue.
use super::*;
use crate::autoshow::{AutoFx, AutoShow, Edit, SectionKind, SongAnalysis, Style, Transition};
use crate::msg::desk as m;
#[cfg(any(windows, target_os = "macos"))]
use crate::song_analysis::LiveAnalysis;
use crate::song_analysis::{AnalysisError, FileAnalysis, GridRate, Report};

mod inspector;
#[cfg(any(windows, target_os = "macos"))]
mod listen;
mod make;
mod pool;
mod panel;
mod source;
mod timeline;

#[derive(Default)]
pub(super) struct Editor {
    #[cfg(any(windows, target_os = "macos"))]
    song_pick: Option<listen::Pending>,
    project: Option<u64>,
    revision: u64,
    advanced: bool,
    builder: bool,
    style: Option<Style>,
    pool: Pool,
    audio: Option<Report>,
    // Keep the source intact. Rebuild the view only on an explicit grid change.
    adjusted: Option<(GridRate, SongAnalysis)>,
    // A private ruler position, never the current show's playback cursor.
    grid_focus_ms: Option<u32>,
    fixed: Option<(u16, u16)>,
    audio_name: String,
    song_file_id: Option<u64>,
    folder: Option<(String, pool::Folder)>,
    folder_receipt: Option<(u64, String)>,
    job: Option<Job>,
    replace: bool,
    cursor_ms: u32,
    zoom: bool,
    error: Option<String>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Pool {
    #[default]
    Pack,
    Deck,
    Folder,
}

enum Job {
    Picking(Arc<()>, bool),
    Folder(pool::Scan),
    File(FileAnalysis, String, Option<u64>),
    #[cfg(any(windows, target_os = "macos"))]
    Live(Box<LiveAnalysis>, crate::preferences::AudioInputSource),
    #[cfg(any(windows, target_os = "macos"))]
    Finishing(Arc<()>),
}

#[derive(Clone, Copy)]
enum Action {
    #[cfg(any(windows, target_os = "macos"))]
    SongListen(listen::Choice),
    Build(bool),
    Advanced(bool),
    Style(Style),
    Pool(Pool),
    Pick(bool),
    Listen,
    AudioSettings,
    Preset,
    Fixed(u16, u16),
    Grid(GridRate),
    Downbeat(Option<u8>),
    GridFocus(u32),
    Cancel,
    Generate,
    Undo,
    Redo,
    Edit(Edit),
    Cursor(u32),
    Zoom,
    Preview(u32),
    Stop,
    Play,
    Sync,
    Save(bool),
    Fold,
    Close,
}

fn locked_music(ws: &StudioWorkspace) -> bool {
    ws.auto_show.as_ref().is_some_and(|show| show.sections.iter()
        .any(|s| s.locked || s.layer_locks.contains(&true)))
}

fn downbeat_window(beats: &[u32], focus_ms: Option<u32>) -> std::ops::Range<usize> {
    if beats.len() < 4 { return 0..0; }
    let target = focus_ms.unwrap_or(0);
    let n = beats.partition_point(|&v| v < target);
    let center = match n {
        0 => 0,
        n if n >= beats.len() => beats.len() - 1,
        n if target - beats[n - 1] < beats[n] - target => n - 1,
        n => n,
    };
    let start = (center / 4 * 4).min(beats.len() - 4);
    start..start + 4
}

impl Editor {
    fn measured_grid(&self) -> Option<&SongAnalysis> {
        let raw = &self.audio.as_ref()?.song;
        Some(self.adjusted.as_ref().map_or(raw, |(_, grid)| grid))
    }

    fn set_downbeat(&mut self, origin: Option<u8>) -> Result<(), AnalysisError> {
        let grid = self.measured_grid().ok_or(AnalysisError::InvalidRate)?;
        if origin.is_some_and(|p| p >= 4 || grid.beats_ms.len() < 4) {
            return Err(AnalysisError::InvalidRate);
        }
        let rate = self.adjusted.as_ref().map_or(GridRate::Original, |v| v.0);
        if origin.is_none() && rate == GridRate::Original {
            self.adjusted = None;
        } else if let Some((_, adjusted)) = self.adjusted.as_mut() {
            adjusted.bar_origin = origin;
        } else {
            let mut adjusted = self.audio.as_ref().ok_or(AnalysisError::InvalidRate)?.song.clone();
            adjusted.bar_origin = origin;
            self.adjusted = Some((rate, adjusted));
        }
        Ok(())
    }

    fn set_grid(&mut self, rate: GridRate) -> Result<(), AnalysisError> {
        if self.measured_grid().is_some_and(|s|s.bar_origin.is_some()) {
            return Err(AnalysisError::InvalidRate);
        }
        let source = &self.audio.as_ref().ok_or(AnalysisError::InvalidRate)?.song;
        self.adjusted = if rate == GridRate::Original {
            None
        } else {
            Some((rate, rate.apply(source)?))
        };
        Ok(())
    }

    fn touch(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        { self.song_pick = None; }
        self.revision = self.revision.wrapping_add(1);
    }

    fn song_id(&self) -> Option<u64> {
        self.audio.as_ref().and(self.song_file_id)
    }

    fn abandon(&mut self) {
        self.touch();
        self.job = None;
        self.error = None;
        self.replace = false;
    }

    fn select(&mut self, project: u64, advanced: bool) {
        if self.project != Some(project) {
            *self = Self {
                project: Some(project),
                advanced,
                ..Self::default()
            };
        }
    }

    fn style(&self) -> Style {
        self.style.unwrap_or(Style::Techno)
    }

    fn building(&self, ws: &StudioWorkspace) -> bool {
        self.builder || ws.auto_show.is_none()
    }
}

impl VoidCastStudioView {
    pub(super) fn set_auto_advanced(&mut self, enabled: bool) {
        self.auto_editor.advanced = enabled;
        self.auto_editor.touch();
    }

    pub(super) fn open_auto_pack(
        &mut self,
        style: Style,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.auto_live()
            || self.auto_live_armed()
            || self.auto_previewing()
            || self.auto_editor.job.is_some()
        {
            return;
        }
        self.show_drawer(Some(Drawer::AutoShow), window, cx);
        if !self.auto_here() {
            return;
        }
        self.auto_editor.abandon();
        self.auto_editor.builder = true;
        self.auto_editor.style = Some(style);
        self.auto_editor.pool = Pool::Pack;
        cx.notify();
    }

    pub(super) fn create_starter_pack(
        &mut self,
        style: Style,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.workspace.auto_show.is_some() || self.drawer == Some(Drawer::AutoShow) {
            return false;
        }
        self.open_auto_pack(style, window, cx);
        if !self.auto_here() {
            return false;
        }
        self.set_auto_advanced(false);
        self.auto_action(Action::Preset, window, cx);
        self.auto_action(Action::Generate, window, cx);
        self.workspace.auto_show.is_some()
    }

    pub(super) fn auto_editor_transition(&mut self, mode: Option<Drawer>) {
        if self.drawer == Some(Drawer::AutoShow) && mode != self.drawer {
            self.auto_editor.abandon();
        }
        self.auto_drawer_transition(mode);
        if mode == Some(Drawer::AutoShow) {
            self.auto_editor.select(
                self.workspace.arena.project_generation,
                self.prefs.desk_kind() != Layout::Beginner,
            );
        }
    }

    fn auto_grid_editable(&self) -> bool {
        self.auto_here()
            && self.auto_editor.building(&self.workspace)
            && self.auto_editor.job.is_none()
            && !self.auto_live() && !self.auto_live_armed() && !self.auto_previewing()
            && !self.workspace.tally.structural_locked && !self.workspace.tally.on_air
            && !self.workspace.arena.take_active && !self.workspace.arena.take_returning
            && !self.launch.pending() && !self.selecting()
            && self.midi_routing() == MidiRouting::Perform
            && !locked_music(&self.workspace)
    }

    fn auto_here(&self) -> bool {
        self.drawer == Some(Drawer::AutoShow)
            && self.auto_editor.project == Some(self.workspace.arena.project_generation)
            && self.workspace.mode == StudioMode::Authoring
            && self.preflight.is_none()
            && !self.show_guard.reviewing()
            && !self.show_splash
    }

    pub(super) fn auto_editor_tick(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        self.expire_song_choice();
        if self.drawer != Some(Drawer::AutoShow) {
            if self.auto_editor.job.is_some() {
                self.auto_editor.abandon();
            }
            return;
        }
        self.auto_editor.select(
            self.workspace.arena.project_generation,
            self.prefs.desk_kind() != Layout::Beginner,
        );
        if self.auto_editor.job.is_some() {
            if !self.auto_here() {
                self.auto_editor.abandon();
            } else if matches!(
                &self.auto_editor.job, Some(Job::Picking(_, true) | Job::Folder(_))
            ) {
                self.poll_auto_folder();
            } else {
                self.poll_auto_source();
            }
        }
    }

    fn auto_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !self.auto_here() {
            return;
        }
        #[cfg(any(windows, target_os = "macos"))]
        if let Action::SongListen(intent) = action {
            self.song_action(intent, cx);
            return;
        }
        if matches!(action, Action::Fold) {
            self.auto_fold(window, cx);
            return;
        }
        if matches!(action, Action::Close) {
            self.show_drawer(None, window, cx);
            return;
        }
        if matches!(action, Action::Stop) {
            let cursor = (self.auto_seconds() * 1000.) as u32;
            if self.auto_live() || self.auto_previewing() {
                self.auto_editor.cursor_ms = cursor;
            }
            self.auto_stop();
            self.auto_editor.touch();
            cx.notify();
            return;
        }
        if self.auto_live()
            || self.auto_editor.job.is_some() && !matches!(action, Action::Cancel | Action::Listen)
        {
            return;
        }
        // A delayed gesture may arrive while the player is arming or
        // a protected show is loading. Never implicitly stop or overwrite it.
        if (matches!(action, Action::Grid(_) | Action::Downbeat(_) | Action::GridFocus(_))
            || matches!(action,Action::Generate) && self.auto_editor.measured_grid().is_some())
            && !self.auto_grid_editable() {
            return;
        }
        if matches!(
            action,
            Action::Edit(_)
                | Action::Undo
                | Action::Redo
                | Action::Generate
                | Action::Play
                | Action::Preview(_)
        ) && !self.show_action_allowed(false, cx)
        {
            return;
        }
        if (self.auto_live_armed() || self.auto_previewing())
            && !matches!(action, Action::Play | Action::Zoom | Action::Advanced(_))
        {
            self.auto_stop();
        }
        let d = &mut self.auto_editor;
        d.touch();
        d.error = None;
        if !matches!(action, Action::Generate) {
            d.replace = false;
        }
        match action {
            Action::Build(on) => {
                d.builder = on;
                if on {
                    d.style = self.workspace.auto_show.as_ref().map(|s| s.style);
                }
            }
            Action::Style(style) => d.style = Some(style),
            Action::Pool(pool) => d.pool = pool,
            Action::Advanced(advanced) => d.advanced = advanced,
            Action::GridFocus(at) => {
                d.grid_focus_ms = d.measured_grid().map(|g| at.min(g.duration_ms.saturating_sub(1)));
            }
            Action::Downbeat(phase) => {
                if let Err(reason) = d.set_downbeat(phase) {
                    d.error = Some(reason.label(self.prefs.english).to_owned());
                }
            }
            Action::Grid(rate) => {
                if let Err(reason) = d.set_grid(rate) {
                    d.error = Some(reason.label(self.prefs.english).to_owned());
                }
            }
            Action::Fixed(bpm, seconds) => {
                d.audio = None;
                d.adjusted = None;
                d.grid_focus_ms = None;
                d.audio_name.clear();
                d.fixed = Some((bpm.clamp(20, 300), seconds.clamp(30, 1200)));
            }
            Action::Preset => {
                d.fixed = None;
                d.audio = None;
                d.adjusted = None;
                d.grid_focus_ms = None;
                d.audio_name.clear();
            }
            Action::Pick(folder) => self.pick_auto_source(folder, cx),
            Action::Listen => self.listen_auto_source(cx),
            Action::AudioSettings => self.open_routes_at(routing::Section::Audio, window, cx),
            #[cfg(any(windows, target_os = "macos"))]
            Action::SongListen(_) => unreachable!(),
            Action::Cancel => d.abandon(),
            Action::Generate if self.workspace.auto_show.is_some() && !d.replace => {
                d.replace = true
            }
            Action::Generate => {
                d.replace = false;
                if let Err(error) = self.make_auto_show() {
                    self.auto_editor.error = Some(error);
                }
            }
            Action::Cursor(ms) => d.cursor_ms = ms,
            Action::Zoom => d.zoom = !d.zoom,
            Action::Preview(ms) => {
                d.cursor_ms = ms;
                self.auto_preview_start(ms as f32 / 1000.);
            }
            Action::Sync => self.auto_toggle_follow_beat(),
            Action::Play => self.auto_live_start(),
            Action::Save(copy) => self.save_shortcut(copy, window, cx),
            Action::Edit(_) | Action::Undo | Action::Redo => self.update_auto_score(action),
            Action::Stop | Action::Close | Action::Fold => unreachable!(),
        }
        cx.notify();
    }

    fn update_auto_score(&mut self, action: Action) {
        // Work on a candidate: a budget rejection must restore both stacks,
        // not just the visible timeline. The history nodes are shared.
        let Some(mut show) = self.workspace.auto_show.clone() else {
            return;
        };
        let mut cursor = self.auto_editor.cursor_ms;
        match action {
            Action::Edit(edit) => {
                if let Err(e) = show.edit_with(&self.workspace, edit, &self.auto_show_preferences())
                {
                    self.auto_editor.error =
                        Some(crate::autoshow::message(&e, self.prefs.english).to_owned());
                    return;
                }
                if let Edit::MoveCue(_, _, at) = edit {
                    cursor = at;
                }
            }
            Action::Undo => {
                if !show.undo() {
                    return;
                }
            }
            Action::Redo => {
                if !show.redo() {
                    return;
                }
            }
            _ => return,
        }
        let cursor = cursor.min(show.song.duration_ms.saturating_sub(1));
        let previous = self.workspace.auto_show.replace(show);
        if let Err(e) = crate::show_file::check_project_budget(&self.workspace) {
            self.workspace.auto_show = previous;
            self.auto_editor.error = Some(e);
        } else {
            self.auto_editor.cursor_ms = cursor;
        }
    }

    pub(super) fn auto_editor_key(
        &mut self,
        ev: &KeyDownEvent,
        command: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.auto_here()
            || !self.focus_handle.is_focused(window)
            || ev.is_held
            || ev.keystroke.modifiers.alt
        {
            return false;
        }
        let key = ev.keystroke.key.as_str();
        let shift = ev.keystroke.modifiers.shift;
        let running = self.auto_live() || self.auto_previewing() || self.auto_live_armed();
        let action = if !command && key == "escape" && running {
            Action::Stop
        } else if self.auto_editor.building(&self.workspace) {
            return false;
        } else if command {
            match key {
                "s" => Action::Save(shift),
                "z" if !shift => Action::Undo,
                "z" | "y" => Action::Redo,
                _ => return false,
            }
        } else if key == "space"
            && !shift
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.platform
        {
            if running {
                Action::Stop
            } else {
                Action::Preview(self.auto_editor.cursor_ms)
            }
        } else {
            return false;
        };
        self.auto_action(action, window, cx);
        true
    }
}
