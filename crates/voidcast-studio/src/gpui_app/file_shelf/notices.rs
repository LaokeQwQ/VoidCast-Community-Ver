//! Keep raw player diagnostics out of the live desk. They can include
//! unbounded multi-line decoder output and full local paths.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Issue {
    Incomplete,
    Missing,
    InUse,
    Unsupported,
    Decode,
    Holding,
    Partial,
    Live,
    Upload,
    Lyrics,
    Preview,
    ProgramHold,
    ProgramBlack,
}

impl Issue {
    fn parse(raw: &str) -> Self {
        if raw.starts_with("主画面 ") {
            return if raw.contains("保留上一帧") {
                Self::ProgramHold
            } else {
                Self::ProgramBlack
            };
        }
        if raw.starts_with("预览 ") || raw.starts_with("预监渲染失败") {
            return Self::Preview;
        }
        if raw.starts_with("首帧超时 ·") || raw.starts_with("素材不可用 ·") {
            return Self::Holding;
        }
        if raw.starts_with("部分首帧") {
            return Self::Partial;
        }
        if raw.starts_with("歌词") {
            return Self::Lyrics;
        }
        if raw.starts_with("Live input rejected:") {
            return Self::Live;
        }
        if raw.starts_with("Media frame rejected:") {
            return Self::Upload;
        }
        let text = raw.to_ascii_lowercase();
        if text.contains("moov atom not found") || text.contains("unexpected end of file") {
            Self::Incomplete
        } else if text.contains("no such file")
            || text.contains("os error 2)")
            || text.contains("os error 3)")
        {
            Self::Missing
        } else if text.contains("permission denied")
            || text.contains("os error 5)")
            || text.contains("os error 32)")
        {
            Self::InUse
        } else if text.contains("decoder not found") || text.contains("unsupported codec") {
            Self::Unsupported
        } else {
            Self::Decode
        }
    }

    fn label(self, en: bool) -> &'static str {
        let (zh, english) = match self {
            Self::Incomplete => crate::msg::clips::INCOMPLETE_VIDEO_EXPORT_COPY_AGAIN,
            Self::Missing => crate::msg::clips::FILE_MISSING_RELINK_CLIP,
            Self::InUse => crate::msg::clips::CHECK_FILE_ACCESS_CLOSE_ANY_WRITER,
            Self::Unsupported => crate::msg::clips::UNSUPPORTED_CODEC_TRANSCODE_CLIP,
            Self::Decode => crate::msg::clips::COULD_NOT_READ_MEDIA_SELECT_PAD,
            Self::Holding => crate::msg::clips::HOLDING_LAST_PICTURE_SWITCH_RETRY,
            Self::Partial => crate::msg::clips::READY_LAYERS_ARE_LIVE_REST_ARE,
            Self::Live => crate::msg::clips::CHECK_LIVE_VIDEO_SIGNAL,
            Self::Upload => crate::msg::clips::CHECK_CLIP_DIMENSIONS,
            Self::Lyrics => crate::msg::clips::COULD_NOT_DRAW_LYRICS_CHECK_FONT,
            Self::Preview => crate::msg::clips::PREVIEW_FAILED_RETRYING,
            Self::ProgramHold => crate::msg::clips::PROGRAM_FAILED_HOLDING_LAST_FRAME_WHILE,
            Self::ProgramBlack => crate::msg::clips::PROGRAM_FAILED_OUTPUT_BLACK_WHILE_RETRYING,
        };
        if en { english } else { zh }
    }
}

pub(in crate::gpui_app) struct Notice {
    issue: Issue,
    position: Option<(u16, u16)>,
    raw: Arc<str>,
}

impl Notice {
    fn matches(&self, report: Option<&str>) -> bool {
        self.position.is_some()
            && report.is_some_and(|line| !line.is_empty() && self.raw.ends_with(line))
    }

    fn archive(&self, en: bool) -> String {
        let last = crate::msg::get(en, crate::msg::clips::LAST_LOG);
        self.position.map_or_else(
            || last.to_string(),
            |(l, c)| {
                let index = track_index_for_layer(usize::from(l)).unwrap_or(0);
                format!(
                    "{last} · L{} D{}/{:02}",
                    index + 1,
                    c / DECK_COLUMNS + 1,
                    c % DECK_COLUMNS + 1
                )
            },
        )
    }

    fn text(&self, en: bool) -> String {
        let message = self.issue.label(en);
        let Some((l, c)) = self.position else {
            return message.to_owned();
        };
        let index = track_index_for_layer(usize::from(l)).unwrap_or(0);
        format!(
            "L{}  D{}/{:02}  ·  {message}",
            index + 1,
            c / DECK_COLUMNS + 1,
            c % DECK_COLUMNS + 1
        )
    }
}

impl VoidCastStudioView {
    pub(in crate::gpui_app) fn report_media(&mut self, raw: String) {
        let issue = Issue::parse(&raw);
        let ws = &self.workspace;
        let position = ws
            .arena
            .selected_clip
            .into_iter()
            .chain(
                STAGE_LAYERS
                    .into_iter()
                    .filter_map(|l| Some((l, ws.running_slot(l)?.column))),
            )
            .find(|&key| {
                self.gpu
                    .media_error(key)
                    .is_some_and(|s| !s.is_empty() && raw.ends_with(s))
            });
        let notice = Notice {
            issue,
            position,
            raw: raw.into(),
        };
        self.flash(notice.text(self.prefs.english));
        self.last_media_error = Some(notice);
    }

    // A recovery click must never become TAKE, even if the decoder recovers,
    // the slot is replaced or a remote control starts it under a held pointer.
    pub(in crate::gpui_app) fn retry_preview_key(&self) -> Option<(u64, u16, u16, u64, u64)> {
        let ws = &self.workspace;
        let a = &ws.arena;
        let (l, c) = a.selected_clip?;
        if a.take_active
            || a.blackout
            || a.freeze_hold
            || a.show_test_card
            || a.audition.draft.is_some()
            || !self.launch_allowed()
            || !ws.can_trigger_remote_clip(l, c)
            || ws.running_slot(l).is_some_and(|s| s.column == c)
        {
            return None;
        }
        self.gpu.media_retry_error((l, c))?;
        let slot = ws.clip_matrix.slot(l, c)?;
        slot.media_path.as_ref()?;
        Some((
            a.project_generation,
            l,
            c,
            slot.transport.media_epoch,
            slot.transport.generation,
        ))
    }

    pub(in crate::gpui_app) fn preview_failure_label(&self) -> &'static str {
        let en = self.prefs.english;
        let issue = self.last_media_error.as_ref().and_then(|n| {
            let key = self.workspace.arena.selected_clip?;
            let current = self.gpu.media_retry_error(key)?;
            (n.position == Some(key) && !current.is_empty() && n.raw.ends_with(current))
                .then_some(n.issue)
        });
        let (zh, english) = match issue {
            Some(Issue::Incomplete) => crate::msg::clips::INCOMPLETE_VIDEO,
            Some(Issue::Missing) => crate::msg::clips::FILE_MISSING,
            Some(Issue::InUse) => crate::msg::clips::CANNOT_OPEN_FILE,
            Some(Issue::Unsupported) => crate::msg::clips::UNSUPPORTED_CODEC,
            _ => crate::msg::clips::READ_FAILED,
        };
        if en { english } else { zh }
    }

    pub(in crate::gpui_app) fn obsolete_notice(&self, text: &str) -> bool {
        self.last_media_error.as_ref().is_some_and(|n| {
            n.position
                .is_some_and(|key| !n.matches(self.gpu.media_error(key)))
                && (n.text(self.prefs.english) == text || n.text(!self.prefs.english) == text)
        })
    }

    pub(in crate::gpui_app) fn media_warning(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let note = self.last_media_error.as_ref()?;
        let current = note.matches(note.position.and_then(|key| self.gpu.media_error(key)));
        let en = self.prefs.english;
        let mut label = note.text(en);
        let p = self.theme.palette;
        let available = (width - 111.).max(45.);
        let text = if current {
            layer_strip::pad_caption(&label, available, 12.)
        } else {
            let history = note.archive(en);
            label = format!("{history} · {label}");
            layer_strip::pad_caption(&history, available, 12.)
        };
        let help = self.tr(crate::msg::clips::COPY_DIAGNOSTICS_INCLUDING_LOCAL_PATHS);
        Some(
            h_flex()
                .gap(px(4.))
                .px(px(5.))
                .h(px(31.))
                .w_full()
                .min_w_0()
                .flex_none()
                .items_center()
                .rounded(px(4.))
                .bg(to_gpui_rgb(p.arena_well()))
                .child(
                    div()
                        .id("media-last-error")
                        .flex_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_color(to_gpui_rgb(if current {
                            p.arena_amber_text()
                        } else {
                            p.arena_muted()
                        }))
                        .text_size(crate::theme::compact_px(11.5))
                        .child(text)
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(label.clone()).build(w, cx)
                        }),
                )
                .child(
                    self.keycap("copy-media-issue", self.tr(crate::msg::clips::COPY_LOG), false)
                        .h(px(23.))
                        .px(px(6.))
                        .flex_shrink_0()
                        .tooltip(move |w, cx| {
                            gpui_component::tooltip::Tooltip::new(help).build(w, cx)
                        })
                        .checked_press(note.raw.clone(), cx, |v, original, _, cx| {
                            if v.last_media_error
                                .as_ref()
                                .is_some_and(|n| Arc::ptr_eq(&n.raw, original))
                            {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    original.to_string(),
                                ));
                                v.flash(v.tr(crate::msg::clips::DIAGNOSTICS_COPIED));
                                cx.notify();
                            }
                        }),
                )
                .child(
                    self.keycap("dismiss-media-issue", "×", false)
                        .size(px(23.))
                        .px(px(0.))
                        .flex_shrink_0()
                        .checked_press(note.raw.clone(), cx, |v, original, _, cx| {
                            if v.last_media_error
                                .as_ref()
                                .is_some_and(|n| Arc::ptr_eq(&n.raw, original))
                            {
                                v.last_media_error = None;
                                cx.notify();
                            }
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_errors_remain_copyable_but_no_longer_mark_a_recovered_pad() {
        let note = Notice {
            position: Some((2, 16)),
            issue: Issue::Incomplete,
            raw: Arc::from("fixture: broken"),
        };
        assert!(note.matches(Some("broken")));
        assert!(!note.matches(None));
        assert!(!note.matches(Some("")));
        assert!(!note.matches(Some("other issue")));
        for en in [true, false] {
            let archive = note.archive(en);
            assert!(!archive.contains("fixture"));
            assert!(!archive.contains(note.issue.label(en)));
            assert!(archive.starts_with(crate::msg::get(en, crate::msg::clips::LAST_LOG)));
        }
    }

    #[test]
    fn player_error_on_the_desk_never_echoes_paths_or_a_tool_log() {
        for (reason, issue) in [
            (
                r"C:\My Shows\Broken.mp4 · ffprobe.exe: moov atom not found",
                Issue::Incomplete,
            ),
            (
                "素材不可用 · 保留上幅 / retry C:/My Shows/Broken.mp4",
                Issue::Holding,
            ),
            (
                "主画面 3840×2160 渲染失败，保留上一帧 · 2 秒后重试",
                Issue::ProgramHold,
            ),
            (
                "主画面 3840×2160 渲染失败，已切黑 · 2 秒后重试",
                Issue::ProgramBlack,
            ),
            ("预监渲染失败，保留原画面 · 2 秒后重试", Issue::Preview),
            ("C:/My Shows/a\nffmpeg: bad", Issue::Decode),
        ] {
            let n = Notice {
                issue: Issue::parse(reason),
                position: Some((3, 16)),
                raw: reason.into(),
            };
            assert_eq!(n.issue, issue);
            for en in [false, true] {
                let label = n.text(en);
                assert!(label.starts_with("L3  D2/07"));
                assert!(
                    !label.contains("My Shows")
                        && !label.contains("ffprobe")
                        && !label.contains('\n')
                );
                assert_eq!(&*n.raw, reason);
            }
        }
    }
}
