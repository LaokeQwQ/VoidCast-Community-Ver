//! Explicit, silent local analysis for Files. A standalone song is not a
//! visual clip, a live device or a clock owner. PCM never leaves the worker.
use super::*;

#[cfg(any(windows, target_os = "macos"))]
use super::recommendations::audio::{classify_with_pulses, groove_pcm, Analysis, GrooveError};
#[cfg(any(windows, target_os = "macos"))]
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Weak,
};

#[derive(Default)]
pub(super) struct AudioFile {
    #[cfg(any(windows, target_os = "macos"))]
    current: Option<Selection>,
    #[cfg(any(windows, target_os = "macos"))]
    workers: Vec<Weak<AtomicBool>>,
}

impl AudioFile {
    pub(super) fn clear(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.current = None;
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
impl VoidCastStudioView {
    pub(super) fn open_audio_file(&mut self, _: &Path, cx: &mut Context<Self>) {
        self.audio_file.clear();
        self.flash(self.tr(crate::msg::performance::AUDIO_DECODER_UNAVAILABLE_CHECK_INSTALLATION));
        cx.notify();
    }

    pub(super) fn audio_file_panel(&self, _: &mut Context<Self>) -> Option<Div> {
        None
    }
}

#[cfg(any(windows, target_os = "macos"))]
use desktop::Selection;

#[cfg(any(windows, target_os = "macos"))]
mod desktop {
    use super::*;
    use crate::msg::{audio, companion, outputs, shared};

    // groove_pcm emits at most twelve seconds of signed 16-bit mono at 16 kHz.
    const RATE: usize = 16_000;
    const SECONDS: u32 = 12;
    const BINS: usize = 72;

    pub(super) struct Selection {
        path: PathBuf,
        start: u32,
        project: u64,
        cancel: Arc<AtomicBool>,
        result: Option<Result<Reading, GrooveError>>,
    }

    impl Drop for Selection {
        fn drop(&mut self) {
            self.cancel.store(true, Ordering::Release);
        }
    }

    struct Reading {
        tempo: Analysis,
        peaks: [u16; BINS],
        pulses: [bool; BINS],
        samples: usize,
    }

    impl Reading {
        fn measure(bytes: &[u8], cancel: &AtomicBool) -> Result<Self, GrooveError> {
            if bytes.is_empty()
                || !bytes.len().is_multiple_of(2)
                || bytes.len() > RATE * SECONDS as usize * 2
            {
                return Err(GrooveError::Unreadable);
            }
            let samples = bytes.len() / 2;
            let mut pulses = [false; BINS];
            let tempo = classify_with_pulses(bytes, cancel, |frame| {
                // Frames count samples processed, including this pulse.
                if (1..=samples as u64).contains(&frame) {
                    pulses[(frame as usize - 1) * BINS / samples] = true;
                }
            })
            .ok_or(GrooveError::Cancelled)?;
            if tempo.bpm().is_none() {
                pulses.fill(false);
            }
            let mut peaks = [0u16; BINS];
            for (i, pair) in bytes.chunks_exact(2).enumerate() {
                let peak = &mut peaks[i * BINS / samples];
                *peak = (*peak).max(i16::from_le_bytes([pair[0], pair[1]]).unsigned_abs());
            }
            Ok(Self {
                tempo,
                peaks,
                pulses,
                samples,
            })
        }

        fn more(&self) -> bool {
            self.samples == RATE * SECONDS as usize
        }
    }

    impl Selection {
        fn page(&self, next: bool) -> Option<u32> {
            let result = self.result.as_ref()?;
            if !next {
                return self.start.checked_sub(SECONDS);
            }
            (self.start < 86_400 && result.as_ref().is_ok_and(Reading::more))
                .then_some(self.start + SECONDS)
        }

        fn reading(&self) -> Option<&Reading> {
            self.result.as_ref()?.as_ref().ok()
        }

        fn status(&self) -> crate::msg::Text {
            match &self.result {
                None => outputs::ANALYZING,
                Some(Ok(read)) => match read.tempo {
                    Analysis::Tempo(..) => outputs::ANALYSIS_ONLY_NO_PLAYBACK,
                    Analysis::Silent => companion::SILENT,
                    Analysis::Uncertain => companion::TOO_SHORT_IRREGULAR,
                    Analysis::NotLocal => companion::NOT_PLAIN_LOCAL_FILE,
                    Analysis::Timeout => companion::TIMED_OUT,
                    Analysis::Unreadable => companion::NO_AUDIO_CANNOT_DECODE,
                    Analysis::Unavailable => companion::CHECK_FFMPEG,
                },
                Some(Err(GrooveError::NotLocal)) => companion::NOT_PLAIN_LOCAL_FILE,
                Some(Err(GrooveError::Timeout)) => companion::TIMED_OUT,
                Some(Err(GrooveError::Unavailable)) => companion::CHECK_FFMPEG,
                Some(Err(GrooveError::Unreadable | GrooveError::Cancelled)) => {
                    companion::NO_AUDIO_CANNOT_DECODE
                }
            }
        }
    }

    impl AudioFile {
        fn begin(&mut self, path: PathBuf, start: u32, project: u64) -> Option<Arc<AtomicBool>> {
            // A removable disk might still be inside a kernel read after cancel.
            // Permit one replacement but never an unbounded queue of workers.
            self.workers.retain(|w| w.strong_count() > 0);
            if self.workers.len() >= 2 {
                return None;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.workers.push(Arc::downgrade(&cancel));
            self.current = Some(Selection {
                path,
                start,
                project,
                cancel: cancel.clone(),
                result: None,
            });
            Some(cancel)
        }

        fn matches(&self, request: &Weak<AtomicBool>, project: u64) -> bool {
            self.current
                .as_ref()
                .is_some_and(|s| s.project == project && request.ptr_eq(&Arc::downgrade(&s.cancel)))
        }
    }

    impl VoidCastStudioView {
        fn file_analysis_allowed(&self) -> bool {
            self.workspace.mode == StudioMode::Authoring
                && !self.has_outputs()
                && !self.workspace.arena.show_test_card
                && !self.workspace.arena.take_active
                && self.capture_path.is_none()
                && !self.show_panel.busy()
                && !self.emergency_cut_latched
        }

        pub(in crate::gpui_app) fn open_audio_file(&mut self, path: &Path, cx: &mut Context<Self>) {
            if crate::file_browser::classify_media_extension(path) != Some(FileEntryKind::Audio) {
                self.flash(self.tr(audio::UNSUPPORTED_MEDIA_FORMAT));
                return;
            }
            self.read_audio_section(path.to_owned(), 0, cx);
        }

        fn read_audio_section(&mut self, path: PathBuf, start: u32, cx: &mut Context<Self>) {
            if !self.file_analysis_allowed() {
                self.flash(self.tr(audio::RETURN_EDIT_MODE_STOP_ALL_OUTPUTS));
                return;
            }
            if !self.media_grid_ready() || !self.show_action_allowed(false, cx) {
                return;
            }
            self.reveal_browser(ArenaBrowserTab::Files);
            if self.workspace.arena.browser_tab != ArenaBrowserTab::Files {
                return;
            }
            let project = self.workspace.arena.project_generation;
            let Some(cancel) = self.audio_file.begin(path.clone(), start, project) else {
                self.flash(self.tr(companion::BUSY_TIMED_OUT_TRY_AGAIN));
                return;
            };
            let request = Arc::downgrade(&cancel);
            cx.notify();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        groove_pcm(&path, start, &cancel)
                            .and_then(|bytes| Reading::measure(&bytes, &cancel))
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.audio_file.workers.retain(|w| !w.ptr_eq(&request));
                    if !view.audio_file.matches(&request, project) {
                        return;
                    }
                    if project != view.workspace.arena.project_generation
                        || !view.file_analysis_allowed()
                    {
                        view.audio_file.clear();
                    } else if let Some(selected) = view.audio_file.current.as_mut() {
                        selected.result = Some(result);
                    }
                    cx.notify();
                });
            })
            .detach();
        }

        pub(in crate::gpui_app) fn audio_file_panel(&self, cx: &mut Context<Self>) -> Option<Div> {
            let selected = self.audio_file.current.as_ref()?;
            let project = self.workspace.arena.project_generation;
            if selected.project != project || !self.file_analysis_allowed() {
                return None;
            }
            let p = self.theme.palette;
            let key = |id: &'static str, text: String| {
                self.keycap(id, text, false)
                    .h(px(19.))
                    .px(px(6.))
                    .text_size(crate::theme::ui_px(10.))
            };
            let name: String = selected
                .path
                .file_name()?
                .to_str()
                .unwrap_or("…")
                .chars()
                .filter(|c| !c.is_control())
                .take(112)
                .collect();
            let mut header = h_flex()
                .w_full()
                .items_center()
                .gap(px(4.))
                .child(div().min_w_0().flex_1().truncate().child(name))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(format!(
                            "{:02}:{:02}",
                            selected.start / 60,
                            selected.start % 60
                        )),
                );
            for (next, id, label) in [
                (false, "audio-file-prev", "−12s"),
                (true, "audio-file-next", "+12s"),
            ] {
                let Some(start) = selected.page(next) else {
                    continue;
                };
                let request = Arc::downgrade(&selected.cancel);
                header = header.child(key(id, label.into()).on_click(cx.listener(
                    move |view, _, _, cx| {
                        if !view
                            .audio_file
                            .matches(&request, view.workspace.arena.project_generation)
                        {
                            return;
                        }
                        if let Some(s) = &view.audio_file.current {
                            view.read_audio_section(s.path.clone(), start, cx);
                        }
                    },
                )));
            }
            let request = Arc::downgrade(&selected.cancel);
            header = header.child(
                key("audio-file-close", self.tr(shared::CLOSE).into()).on_click(cx.listener(
                    move |view, _, _, cx| {
                        if view
                            .audio_file
                            .matches(&request, view.workspace.arena.project_generation)
                        {
                            view.audio_file.clear();
                            cx.notify();
                        }
                    },
                )),
            );
            let mut panel = v_flex()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .bg(to_gpui_rgb(p.arena_well()))
                .text_color(to_gpui_rgb(p.arena_text()))
                .text_size(crate::theme::ui_px(10.))
                .px(px(7.))
                .py(px(4.))
                .gap(px(2.))
                .child(header);
            if let Some(read) = selected.reading() {
                let waveform =
                    h_flex()
                        .w_full()
                        .h(px(16.))
                        .items_center()
                        .gap(px(1.))
                        .children(read.peaks.iter().zip(read.pulses.iter()).map(
                            |(&peak, &pulse)| {
                                let level = (f32::from(peak) / 32768.).sqrt();
                                div().flex_1().min_w_0().h(px((16. * level).max(1.))).bg(
                                    to_gpui_rgb(if pulse {
                                        p.arena_amber()
                                    } else if level < 0.05 {
                                        p.arena_seam()
                                    } else {
                                        p.arena_teal()
                                    }),
                                )
                            },
                        ));
                panel = panel.child(waveform);
            }
            let mut footer = h_flex().w_full().items_center().gap(px(4.)).child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(self.tr(selected.status())),
            );
            if let Some(bpm) = selected.reading().and_then(|read| read.tempo.bpm()) {
                let request = Arc::downgrade(&selected.cancel);
                footer = footer.child(
                    key(
                        "audio-file-copy",
                        format!("{} ≈{bpm:.0} BPM", self.tr(shared::COPY)),
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !view
                            .audio_file
                            .matches(&request, view.workspace.arena.project_generation)
                            || !view.media_grid_ready()
                            || !view.file_analysis_allowed()
                        {
                            return;
                        }
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("{bpm:.0}")));
                        view.flash(view.tr(shared::COPIED));
                        cx.notify();
                    })),
                );
            }
            Some(panel.child(footer))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn repeated_selection_never_accepts_an_old_reply_or_accumulates_workers() {
            let mut file = AudioFile::default();
            let open = |file: &mut AudioFile| file.begin(PathBuf::from("mix.wav"), 0, 7);
            let first = open(&mut file).unwrap();
            let second = open(&mut file).unwrap();
            assert!(first.load(Ordering::Acquire));
            assert!(!file.matches(&Arc::downgrade(&first), 7));
            assert!(!file.matches(&Arc::downgrade(&second), 8));
            assert!(file.matches(&Arc::downgrade(&second), 7));
            assert!(open(&mut file).is_none());
            assert!(!second.load(Ordering::Acquire));
            drop(first);
            let third = open(&mut file).unwrap();
            assert!(second.load(Ordering::Acquire));
            file.clear();
            assert!(third.load(Ordering::Acquire));
            assert!(!file.matches(&Arc::downgrade(&third), 7));
        }

        #[test]
        fn waveform_keeps_true_peaks_and_does_not_invent_a_tempo() {
            let stop = AtomicBool::new(false);
            let mut bytes = vec![0; 2 * RATE];
            bytes[..2].copy_from_slice(&i16::MIN.to_le_bytes());
            bytes[2 * RATE - 2..].copy_from_slice(&1234i16.to_le_bytes());
            let read = Reading::measure(&bytes, &stop).unwrap();
            assert_eq!(read.peaks[0], 32_768);
            assert_eq!(read.peaks[BINS - 1], 1234);
            assert!(read.peaks[1..BINS - 1].iter().all(|&x| x == 0));
            assert!(read.tempo.bpm().is_none());
            assert!(!read.pulses.contains(&true));
            assert!(!read.more());
            assert!(Reading::measure(&[0], &stop).is_err());
            stop.store(true, Ordering::Release);
            assert!(matches!(
                Reading::measure(&bytes, &stop),
                Err(GrooveError::Cancelled)
            ));
        }

        #[test]
        fn stable_pulses_use_the_same_source_as_the_bpm_without_filling_in_a_grid() {
            let stop = AtomicBool::new(false);
            let mut bytes = vec![0u8; 2 * RATE * 8];
            for beat in bytes.chunks_exact_mut(RATE) {
                for (i, pair) in beat.chunks_exact_mut(2).take(RATE / 24).enumerate() {
                    let t = i as f32 / RATE as f32;
                    let hit = 24_000. * (62. * std::f32::consts::TAU * t).sin();
                    pair.copy_from_slice(&(hit as i16).to_le_bytes());
                }
            }
            let read = Reading::measure(&bytes, &stop).unwrap();
            assert_eq!(read.tempo.bpm(), Some(120.));
            assert!(read.pulses.iter().filter(|&&pulse| pulse).count() >= 4);
            let short = Reading::measure(&bytes[..2 * RATE * 2], &stop).unwrap();
            assert!(short.tempo.bpm().is_none());
            assert!(!short.pulses.contains(&true));
        }

        #[test]
        fn navigation_has_no_implicit_reads_and_error_can_go_back() {
            let mut file = AudioFile::default();
            let stop = file.begin(PathBuf::from("mix.wav"), 0, 1).unwrap();
            let s = file.current.as_mut().unwrap();
            assert_eq!(s.page(true), None);
            s.result = Some(Reading::measure(
                &vec![0; 2 * RATE * SECONDS as usize],
                &stop,
            ));
            assert_eq!(s.reading().unwrap().tempo, Analysis::Silent);
            assert_eq!(s.page(false), None);
            assert_eq!(s.page(true), Some(12));
            s.start = 12;
            s.result = Some(Err(GrooveError::Unreadable));
            assert_eq!(s.page(false), Some(0));
            assert_eq!(s.page(true), None);
        }
    }
}
