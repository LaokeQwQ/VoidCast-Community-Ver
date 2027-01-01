//! Lyric pads use the normal straight-alpha video texture path, before layer FX,
//! master processing, warp, freeze, blackout and external outputs. Font lookup
//! and shaping never run on the render thread.
use crate::lyrics::{LyricStyle, LyricVisual};
use crate::workspace::DECK_COLUMNS;
use cosmic_text::{Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache};
use std::{
    collections::VecDeque,
    sync::{mpsc, Arc},
};

/// Even at UHD keep the current and upcoming line; the GPU and fallback
/// renderer already own any displayed pixels and do not depend on this cache.
const CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_LINES: usize = 8;
const FONT_ERROR: &str = "歌词字体不可用 · 请检查系统字体 / Could not render lyrics";

#[derive(Clone, Copy)]
struct Line<'a> {
    size: [u32; 2],
    text: &'a str,
    style: &'a LyricStyle,
}

impl<'a> Line<'a> {
    fn from(visual: &'a LyricVisual, index: usize, size: [u32; 2]) -> Option<Self> {
        Some(Self {
            size,
            text: &visual.document.lines.get(index)?.text,
            style: &visual.style,
        })
    }

    fn matches(self, existing: &Job) -> bool {
        self.size == existing.size && self.text == existing.text && self.style == &existing.style
    }
}

struct Job {
    size: [u32; 2],
    text: String,
    style: LyricStyle,
}

impl From<Line<'_>> for Job {
    fn from(line: Line<'_>) -> Self {
        Self {
            size: line.size,
            text: line.text.into(),
            style: line.style.clone(),
        }
    }
}

struct ResultFrame {
    job: Arc<Job>,
    pixels: Option<Arc<Vec<u8>>>,
    reported: bool,
}

// The mailbox, warm cache and renderer share one immutable allocation.
// Keep the cue lease valid even if the next line evicts it from the cache.
#[derive(Clone)]
struct ReadyLine {
    job: Arc<Job>,
    pixels: Arc<Vec<u8>>,
}

struct Worker {
    input: mpsc::SyncSender<Arc<Job>>,
    output: mpsc::Receiver<ResultFrame>,
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (input, jobs) = mpsc::sync_channel::<Arc<Job>>(1);
        let (frames, output) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("lyric-raster".into())
            .spawn(move || {
                let mut fonts = FontSystem::new();
                #[cfg(windows)]
                {
                    let db = fonts.db_mut();
                    db.set_sans_serif_family("Segoe UI");
                    db.set_serif_family("Times New Roman");
                    db.set_monospace_family("Consolas");
                }
                let mut glyphs = SwashCache::new();
                while let Ok(job) = jobs.recv() {
                    let pixels = rasterize(&job, &mut fonts, &mut glyphs).map(Arc::new);
                    if frames
                        .send(ResultFrame {
                            job,
                            pixels,
                            reported: false,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self { input, output })
    }
}

#[derive(Default)]
pub(super) struct Textures {
    worker: Option<Worker>,
    busy: bool,
    failed: bool,
    ready: VecDeque<ResultFrame>,
    // Texture identity is content + style + size, not just (layer, pad).
    // Subsequent clicks on one pad change the line without changing its key.
    program: [Option<Arc<Job>>; 4],
    // Content IDs only: Program may still be displaying a held composite
    // after the current texture was replaced or unbound.
    displayed: [Option<Arc<Job>>; 4],
    preview: Option<ReadyLine>,
}

impl Textures {
    fn visible_job(&self, params: &StageCompositeParams, index: usize) -> Option<&Arc<Job>> {
        let job = self.program[index].as_ref()?;
        let layer = &params.layers[index];
        (layer.active
            && !layer.bypassed
            && layer.opacity > 0.
            && params.master_opacity > 0.
            && !(layer.bus == CrossfaderBusGpu::BusA && params.crossfader >= 1.)
            && !(layer.bus == CrossfaderBusGpu::BusB && params.crossfader <= 0.))
            .then_some(job)
    }

    pub(super) fn record_frame(&mut self, params: &StageCompositeParams) {
        self.displayed = std::array::from_fn(|i| self.visible_job(params, i).cloned());
    }

    pub(super) fn can_hold(&self, params: &StageCompositeParams) -> bool {
        self.displayed.iter().enumerate().all(|(i, shown)| {
            match (shown, self.visible_job(params, i)) {
                (None, None) => true,
                (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                _ => false,
            }
        })
    }

    pub(super) fn forget_layer(&mut self, index: usize) {
        self.program[index] = None;
    }

    pub(super) fn poll(&mut self, notice: &mut Option<String>) {
        let Some(worker) = &self.worker else { return };
        match worker.output.try_recv() {
            Ok(frame) => {
                self.busy = false;
                self.ready.push_back(frame);
                while self.ready.len() > MAX_LINES
                    || self
                        .ready
                        .iter()
                        .filter_map(|r| r.pixels.as_ref())
                        .map(|pixels| pixels.len())
                        .sum::<usize>()
                        > CACHE_BYTES
                {
                    self.ready.pop_front();
                }
            }
            Err(mpsc::TryRecvError::Empty) => (),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.worker = None;
                self.failed = true;
                *notice = Some(FONT_ERROR.into());
            }
        }
    }

    /// Idle-time shaping only. Never binds a texture, triggers a pad, or
    /// starts a backlog. Budget the upcoming rows at the actual output
    /// resolution so a deck larger than the cache cannot churn continually.
    pub(super) fn warm_deck(&mut self, ws: &StudioWorkspace, notice: &mut Option<String>) {
        if self.busy || self.failed {
            return;
        }
        let size = ws.arena.program_size();
        let mut room = MAX_LINES.min(CACHE_BYTES / (size[0] * size[1] * 4) as usize);
        if room == 0 {
            return;
        }
        let mut warm = |v: &LyricVisual, row: usize| {
            let Some(line) = Line::from(v, row, size) else {
                return false;
            };
            if let Some(pos) = self.ready.iter().position(|r| line.matches(&r.job)) {
                // Protect higher priority rows when evicting for a later one.
                if let Some(hit) = self.ready.remove(pos) {
                    self.ready.push_back(hit);
                }
                room -= 1;
                return room == 0;
            }
            let _ = self.request(line, notice);
            true
        };
        let lyrics = |layer, col| {
            let slot = ws.clip_matrix.slot(layer, col)?;
            let visual = slot.lyrics.as_ref()?;
            (slot.has_media && ws.slot_role_compatible(layer, col)).then_some(visual)
        };
        // A second tap advances from the *visible* row even when the
        // performer has selected another line in Preview.
        let upcoming = |v: &LyricVisual| {
            v.visible_line.map_or(v.selected_line, |i| {
                let next = i.saturating_add(1);
                if next < v.document.lines.len() {
                    next
                } else {
                    0
                }
            })
        };
        let selected = ws.arena.selected_clip.and_then(|(l, c)| lyrics(l, c));
        if selected.is_some_and(|v| warm(v, upcoming(v))) {
            return;
        }
        for layer in STAGE_LAYERS {
            let Some(slot) = ws.clip_matrix.active_slot_per_layer[layer as usize]
                .and_then(|id| ws.clip_matrix.slots.get(id as usize))
            else {
                continue;
            };
            if slot.active && ws.arena.selected_clip != Some((layer, slot.column)) {
                if let Some(v) = lyrics(layer, slot.column) {
                    if warm(v, upcoming(v)) {
                        return;
                    }
                }
            }
        }
        if selected.is_some_and(|v| warm(v, upcoming(v).saturating_add(1))) {
            return;
        }
        // When a show opens, prepare the first manual hit on the current
        // deck before spending spare capacity on any second hit.
        let start = ws.deck_start();
        for offset in [0, 1] {
            for col in start..start + DECK_COLUMNS {
                for layer in STAGE_LAYERS {
                    if ws.arena.selected_clip == Some((layer, col)) {
                        continue;
                    }
                    if let Some(v) = lyrics(layer, col) {
                        if v.visible_line.is_none()
                            && warm(v, v.selected_line.saturating_add(offset))
                        {
                            return;
                        }
                    }
                }
            }
        }
    }

    /// At most one outstanding job: rapid changes never queue a backlog.
    /// The caller rechecks the latest exact request every tick. Out-of-date
    /// results populate the cache only; they cannot replace the live binding.
    fn request(
        &mut self,
        line: Line<'_>,
        notice: &mut Option<String>,
    ) -> Option<ReadyLine> {
        if let Some(entry) = self.ready.iter_mut().find(|r| line.matches(&r.job)) {
            // A speculative failure on an unused pad must not interrupt a set.
            if entry.pixels.is_none() && !entry.reported {
                entry.reported = true;
                *notice = Some(FONT_ERROR.into());
            }
            return Some(ReadyLine {
                job: entry.job.clone(),
                pixels: entry.pixels.clone()?,
            });
        }
        if !self.busy && !self.failed {
            if self.worker.is_none() {
                self.worker = Worker::start().ok();
            }
            if let Some(worker) = &self.worker {
                self.busy = worker.input.try_send(Arc::new(line.into())).is_ok();
            } else {
                self.failed = true;
                *notice = Some(FONT_ERROR.into());
            }
        }
        None
    }
}

/// Size, outline and shadow are authored at 1080p and scale together. Use
/// the short edge as the baseline so rotating the canvas does not enlarge
/// the glyphs or force the ends of a line off-screen.
fn rasterize(job: &Job, fonts: &mut FontSystem, glyphs: &mut SwashCache) -> Option<Vec<u8>> {
    let [w, h] = job.size;
    if !crate::workspace::valid_program_size(job.size) || job.text.trim().is_empty() {
        return None;
    }
    let s = job.style.validated();
    let family = match s.font_family.as_str() {
        "sans-serif" => Family::SansSerif,
        "serif" => Family::Serif,
        "monospace" => Family::Monospace,
        name => Family::Name(name),
    };
    let text = if s.uppercase {
        job.text.to_uppercase()
    } else {
        job.text.clone()
    };
    let width = (w as f32 * s.max_width).max(1.);
    let scale = w.min(h) as f32 / 1080.;
    let mut px = (s.font_size_px * scale).max(3.);
    let mut buffer = Buffer::new(fonts, Metrics::new(px, px * 1.25));
    buffer.set_size(fonts, Some(width), None);
    buffer.set_text(
        fonts,
        &text,
        &Attrs::new().family(family),
        Shaping::Advanced,
    );
    for line in &mut buffer.lines {
        line.set_align(Some(Align::Center));
    }
    buffer.shape_until_scroll(fonts, false);
    // Reduce oversized fonts instead of throwing away the bottom rows.
    let extent = |b: &Buffer| {
        b.layout_runs()
            .last()
            .map_or(0., |run| run.line_top + run.line_height)
    };
    for _ in 0..8 {
        if extent(&buffer) <= h as f32 * 0.96 || px <= 3.0 {
            break;
        }
        px = (px * (h as f32 * 0.92 / extent(&buffer)).sqrt().min(0.95)).max(3.);
        buffer.set_metrics(fonts, Metrics::new(px, px * 1.25));
    }

    // Restrict filter work to the text bounds, not the entire 4K canvas.
    let ink_width = buffer.layout_runs().map(|r| r.line_w).fold(0., f32::max);
    let stroke = s.outline_width_px * scale;
    let blur = (s.shadow_blur_px * scale * 0.5).round() as usize;
    let pad = ((px * 0.4).max(stroke).ceil() as usize).max(blur * 3) + 2;
    let mw = (ink_width.ceil() as usize + 2 * pad).min(w as usize);
    let mh = (extent(&buffer).ceil() as usize + 2 * pad).min(h as usize);
    let dx = ((mw as f32 - width) / 2.).round() as i32;
    let dy = ((mh as f32 - extent(&buffer)) / 2.).round() as i32;
    let mut mask = vec![0u8; mw * mh];
    buffer.draw(
        fonts,
        glyphs,
        Color::rgb(255, 255, 255),
        |x, y, _, _, color| {
            let (x, y) = ((x + dx) as usize, (y + dy) as usize);
            if x < mw && y < mh {
                let pixel = &mut mask[y * mw + x];
                *pixel = (*pixel).max(color.a());
            }
        },
    );
    if glyphs.image_cache.len() > 1024
        || glyphs
            .image_cache
            .values()
            .flatten()
            .map(|i| i.data.len())
            .sum::<usize>()
            > 16 * 1024 * 1024
    {
        glyphs.image_cache.clear();
    }
    if !mask.iter().any(|&v| v != 0) {
        return None;
    }

    let outline = (stroke > 0. && s.outline_color[3] > 0.).then(|| dilate(&mask, mw, stroke));
    let shadow = (blur > 0 && s.shadow_color[3] > 0.).then(|| {
        let mut a = mask.clone();
        let mut b = vec![0; a.len()];
        for _ in 0..2 {
            blur_and_transpose(&a, &mut b, mw, mh, blur);
            blur_and_transpose(&b, &mut a, mh, mw, blur);
        }
        a
    });
    let offset = |position: f32, span: u32, dim: usize| {
        ((position * span as f32 - dim as f32 * 0.5).round() as usize).min(span as usize - dim)
    };
    let left = offset(s.position[0], w, mw);
    let top = offset(s.position[1], h, mh);
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    for (i, &fill) in mask.iter().enumerate() {
        let shadow = shadow
            .as_ref()
            .and_then(|a| i.checked_sub(blur * mw).map(|j| a[j]))
            .unwrap_or(0);
        let outline = outline.as_ref().map_or(0, |a| a[i]);
        if fill | shadow | outline == 0 {
            continue;
        }
        let mut rgba = [0.; 4];
        for (coverage, color) in [
            (shadow, s.shadow_color),
            (outline, s.outline_color),
            (fill, s.color),
        ] {
            let alpha = f32::from(coverage) / 255. * color[3];
            for c in 0..3 {
                rgba[c] = color[c] * alpha + rgba[c] * (1. - alpha);
            }
            rgba[3] = alpha + rgba[3] * (1. - alpha);
        }
        // The compositor multiplies by alpha itself. Upload straight BGRA,
        // not premultiplied GPUI glyphs (which cause dark fringes).
        if rgba[3] > 0. {
            let index = 4 * ((top + i / mw) * w as usize + left + i % mw);
            let to_byte = |v: f32| (v * 255. / rgba[3]).round() as u8;
            pixels[index..index + 4].copy_from_slice(&[
                to_byte(rgba[2]),
                to_byte(rgba[1]),
                to_byte(rgba[0]),
                (rgba[3] * 255.).round() as u8,
            ]);
        }
    }
    Some(pixels)
}

/// Eight-connected chamfer distance produces rounded outlines in two
/// linear passes regardless of stroke width.
fn dilate(mask: &[u8], width: usize, radius: f32) -> Vec<u8> {
    let mut distance: Vec<_> = mask
        .iter()
        .map(|&v| {
            if v == 0 {
                f32::INFINITY
            } else {
                1. - f32::from(v) / 255.
            }
        })
        .collect();
    for _ in 0..2 {
        for i in 0..distance.len() {
            let x = i % width;
            let mut d = distance[i];
            if x > 0 {
                d = d.min(distance[i - 1] + 1.);
            }
            if i >= width {
                let prev = i - width;
                d = d.min(distance[prev] + 1.);
                if x > 0 {
                    d = d.min(distance[prev - 1] + std::f32::consts::SQRT_2);
                }
                if x + 1 < width {
                    d = d.min(distance[prev + 1] + std::f32::consts::SQRT_2);
                }
            }
            distance[i] = d;
        }
        distance.reverse();
    }
    distance
        .into_iter()
        .map(|d| ((1. + radius - d).clamp(0., 1.) * 255.).round() as u8)
        .collect()
}

fn blur_and_transpose(input: &[u8], output: &mut [u8], w: usize, h: usize, radius: usize) {
    for (y, row) in input.chunks_exact(w).enumerate() {
        let mut sum: u32 = row.iter().take(radius).map(|&v| u32::from(v)).sum();
        for x in 0..w {
            if let Some(&v) = row.get(x + radius) {
                sum += u32::from(v);
            }
            if x > radius {
                sum -= u32::from(row[x - 1 - radius]);
            }
            output[x * h + y] = (sum / (radius * 2 + 1) as u32) as u8;
        }
    }
}

use super::{
    CrossfaderBusGpu, GpuPreviewPipeline, Key, StageCompositeParams, StudioWorkspace, STAGE_LAYERS,
};

impl GpuPreviewPipeline {
    /// A slot key is deliberately not enough here. The selected row may be
    /// edited or moved independently from the row the audience can see.
    pub(super) fn sync_lyric_layer(
        &mut self,
        ws: &StudioWorkspace,
        index: usize,
        layer: u16,
    ) -> bool {
        let active = ws.clip_matrix.active_slot_per_layer[layer as usize]
            .and_then(|id| ws.clip_matrix.slots.get(id as usize))
            .filter(|s| {
                s.layer == layer
                    && s.active
                    && s.has_media
                    && s.lyrics.is_some()
                    && ws.slot_role_compatible(layer, s.column)
            })
            .and_then(|slot| {
                let v = slot.lyrics.as_ref()?;
                let line = Line::from(v, v.visible_line?, ws.arena.program_size())?;
                Some(((layer, slot.column), line))
            });
        let Some((key, line)) = active else {
            if self.lyric_textures.program[index].take().is_some() {
                self.active_tex_slots[index] = None;
                self.renderer.set_layer_use_texture(index, false);
            }
            return false;
        };

        if self.active_tex_slots[index] == Some(key)
            && self.lyric_textures.program[index]
                .as_deref()
                .is_some_and(|job| line.matches(job))
        {
            return true;
        }

        // Do not display a stale line, a file in this position, or a built-in
        // shader while waiting for the worker. Other layers keep moving.
        self.program_reuse.invalidate_layer(index);
        self.active_tex_slots[index] = None;
        self.lyric_textures.program[index] = None;
        self.renderer.set_layer_use_texture(index, false);
        let cue = self.lyric_textures.preview.as_ref()
            .filter(|cue| self.media_preview == Some(key) && line.matches(&cue.job))
            .cloned();
        let promote = cue.is_some();
        if let Some(frame) = cue.or_else(|| self.lyric_textures.request(line, &mut self.media_notice)) {
            let [w, h] = line.size;
            let promoted = promote
                && self.renderer.try_promote_cue_texture(index, w, h, &frame.pixels);
            if promoted {
                self.media_preview = None;
                self.lyric_textures.preview = None;
            }
            self.texture_upload_pending |= !promoted;
            if promoted || self.renderer.try_upload_decoded_layer_texture(index, w, h, &frame.pixels) {
                self.active_tex_slots[index] = Some(key);
                self.lyric_textures.program[index] = Some(frame.job);
            } else {
                self.media_notice =
                    Some(format!("歌词画面上传失败 / Lyric frame rejected: {w}×{h}"));
            }
        }
        true
    }

    fn selected_lyrics<'a>(
        &self,
        ws: &'a StudioWorkspace,
    ) -> Option<(Key, usize, &'a LyricVisual)> {
        let key = ws.arena.selected_clip?;
        let index = STAGE_LAYERS.iter().position(|&l| l == key.0)?;
        let slot = ws.clip_matrix.slot(key.0, key.1)?;
        let visual = slot.lyrics.as_ref()?;
        if !slot.has_media
            || !ws.slot_role_compatible(key.0, key.1)
            || ws.arena.audition.draft.is_some()
            || ws.arena.take_active
            || ws.arena.show_test_card
            || self.live_stage_layer(ws) == Some(key.0)
        {
            return None;
        }
        Some((key, index, visual))
    }

    /// Preview can share a matching live binding. Otherwise only the renderer's
    /// independent preview texture may be swapped into the preview draw.
    pub(super) fn lyric_preview_binding(&self, ws: &StudioWorkspace) -> Option<bool> {
        let (key, index, v) = self.selected_lyrics(ws)?;
        let line = Line::from(v, v.selected_line, ws.arena.program_size())?;
        if self.active_tex_slots[index] == Some(key)
            && self.lyric_textures.program[index]
                .as_deref()
                .is_some_and(|job| line.matches(job))
        {
            Some(false)
        } else if self.media_preview == Some(key)
            && self
                .lyric_textures
                .preview
                .as_ref()
                .is_some_and(|cue| line.matches(&cue.job))
        {
            Some(true)
        } else {
            None
        }
    }

    pub(super) fn sync_lyric_preview(&mut self, ws: &StudioWorkspace) -> bool {
        let Some((key, _, v)) = self.selected_lyrics(ws) else {
            if self.lyric_textures.preview.take().is_some() {
                self.renderer.clear_cue_texture();
                self.media_preview = None;
            }
            return false;
        };
        let size = ws.arena.program_size();
        let binding = self.lyric_preview_binding(ws);
        if binding != Some(true) {
            self.lyric_textures.preview = None;
            if self.media_preview.take().is_some() {
                self.renderer.clear_cue_texture();
            }
            if binding.is_none() {
                let Some(line) = Line::from(v, v.selected_line, size) else {
                    return true;
                };
                let Some(frame) = self.lyric_textures.request(line, &mut self.media_notice)
                else {
                    return true;
                };
                self.texture_upload_pending = true;
                if !self.renderer.upload_decoded_cue_texture(size[0], size[1], &frame.pixels) {
                    self.media_notice = Some("歌词预览失败 / Lyric preview rejected".into());
                    return true;
                }
                self.media_preview = Some(key);
                self.lyric_textures.preview = Some(frame);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lyrics::parse_lrc, smart_assist::TrackRole};

    #[test]
    fn outline_and_shadow_have_no_row_wraparound() {
        let mask = [0, 0, 0, 0, 0, 255, 0, 0, 0];
        let stroke = dilate(&mask, 3, 1.);
        assert_eq!([stroke[2], stroke[4], stroke[5], stroke[8]], [255; 4]);
        assert_eq!([stroke[0], stroke[3], stroke[6]], [0; 3]);
        assert!((1..255).contains(&stroke[1]));
        let mut blurred = [0; 9];
        blur_and_transpose(&mask, &mut blurred, 3, 3, 1);
        assert_eq!(blurred, [0, 0, 0, 0, 85, 0, 0, 85, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn text_has_transparent_background_and_straight_bgra_edges() {
        let style = LyricStyle {
            color: [1., 0., 0., 0.5],
            outline_width_px: 0.,
            shadow_blur_px: 0.,
            position: [0.5, 0.75],
            ..LyricStyle::default()
        };
        let job = Job {
            size: [768, 432],
            style,
            text: "字形测试 VJ".into(),
        };
        let mut fonts = FontSystem::new();
        let pixels = rasterize(&job, &mut fonts, &mut SwashCache::new()).unwrap();
        assert_eq!(pixels.len(), 768 * 432 * 4);
        let mut ink = 0;
        for (i, p) in pixels.chunks_exact(4).enumerate() {
            if p[3] > 0 {
                assert_eq!(&p[..3], &[0, 0, 255]);
                assert!(p[3] <= 128);
                assert!((280..360).contains(&(i / 768)));
                ink += 1;
            }
        }
        assert!(ink > 100);
    }

    #[cfg(windows)]
    #[test]
    fn lyrics_follow_custom_canvas_and_reject_oversized_jobs() {
        let mut fonts = FontSystem::new();
        let mut glyphs = SwashCache::new();
        let mut job = Job {
            size: [8192, 1081],
            style: LyricStyle::default(),
            text: "VJ".into(),
        };
        assert!(rasterize(&job, &mut fonts, &mut glyphs).is_none());
        for size in [[5760, 540], [540, 5760], [1365, 767], [64, 8192], [8192, 64]] {
            job.size = size;
            let pixels = rasterize(&job, &mut fonts, &mut glyphs).unwrap();
            assert_eq!(pixels.len(), (size[0] * size[1] * 4) as usize);
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] > 0));
        }
    }

    #[test]
    fn deck_preheat_respects_uhd_budget_without_enabling_unused_pads() {
        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.set_track_role(3, TrackRole::Lyrics).unwrap();
        assert!(ws.set_program_size([3840, 2160]));
        for col in [5, 6, 7, 10] {
            let text = format!("[00:00]Row {col}\n[00:02]Next {col}");
            let visual = LyricVisual::new(parse_lrc(&text).unwrap());
            ws.assign_slot_lyrics(3, col, visual, "Rows").unwrap();
        }
        ws.select_clip_for_preview(0, 0).unwrap();
        // Emulate the asynchronous worker without allocating UHD frames.
        let (input, jobs) = mpsc::sync_channel(1);
        let (done, output) = mpsc::sync_channel(1);
        let mut cache = Textures {
            worker: Some(Worker { input, output }),
            ..Default::default()
        };
        let mut notice = None;
        for text in ["Row 5", "Row 6"] {
            cache.warm_deck(&ws, &mut notice);
            let job = jobs.try_recv().unwrap();
            assert_eq!(job.text, text);
            cache.warm_deck(&ws, &mut notice);
            assert!(jobs.try_recv().is_err());
            done.send(ResultFrame {
                job,
                pixels: None,
                reported: false,
            })
            .unwrap();
            cache.poll(&mut notice);
        }
        for _ in 0..8 {
            cache.warm_deck(&ws, &mut notice);
        }
        assert!(jobs.try_recv().is_err());
        assert!(notice.is_none());
        assert!(cache.program.iter().all(Option::is_none));
        assert!(cache.preview.is_none());
        assert!(ws.clip_matrix.active_slot_per_layer[3].is_none());
        ws.trigger_clip_live(3, 6).unwrap();
        ws.select_deck(1);
        cache.warm_deck(&ws, &mut notice);
        // A live performer's next tap takes precedence over the new page.
        let job = jobs.try_recv().unwrap();
        assert_eq!(job.text, "Next 6");
        done.send(ResultFrame {
            job,
            pixels: None,
            reported: false,
        })
        .unwrap();
        cache.poll(&mut notice);
        cache.warm_deck(&ws, &mut notice);
        assert_eq!(jobs.try_recv().unwrap().text, "Row 10");
    }

    #[test]
    fn next_row_preview_and_manual_hide_override_a_cold_video_hold() {
        use std::time::Instant;

        let mut ws = StudioWorkspace::new();
        ws.eject_all_arena_layers();
        ws.set_track_role(0, TrackRole::Lyrics).unwrap();
        ws.arena.global_bypass = true;
        ws.arena.crossfader = 0.;
        let visual = LyricVisual::new(parse_lrc("[00:00]Red\n[00:02]Blue").unwrap());
        ws.assign_slot_lyrics(0, 12, visual, "Rows").unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        pipe.lyric_textures.failed = true;
        let size = ws.arena.program_size();
        for (text, bgra) in [("Red", [0, 0, 255, 255]), ("Blue", [255, 0, 0, 255])] {
            pipe.lyric_textures.ready.push_back(ResultFrame {
                job: Arc::new(Job {
                    size,
                    text: text.into(),
                    style: LyricStyle::default(),
                }),
                pixels: Some(Arc::new(bgra.repeat((size[0] * size[1]) as usize))),
                reported: false,
            });
        }
        ws.trigger_clip_live(0, 12).unwrap();
        ws.clip_matrix
            .slot_mut(0, 12)
            .unwrap()
            .lyrics
            .as_mut()
            .unwrap()
            .select_line(1);
        pipe.output_tick(&ws, 0., false);
        let preview = pipe.preview_frame(&ws, 0., &Default::default()).unwrap();
        let program = pipe.program_image.as_ref().unwrap().as_bytes(0).unwrap();
        let at = 4 * ((size[1] / 2) * size[0] + size[0] / 2) as usize;
        assert!(program[at + 2] > program[at]);
        let at = 4 * ((preview.height / 2) * preview.width + preview.width / 2) as usize;
        assert!(preview.bgra[at] > preview.bgra[at + 2]);

        // Exercise the gap before a worker delivers any video. The loader
        // may hold the previous composite only until the VJ hides the line.
        ws.assign_slot_media(
            1,
            13,
            "cold.mp4".into(),
            "Test".into(),
            "video".into(),
            (80, 48),
        )
        .unwrap();
        ws.trigger_clip_live(1, 13).unwrap();
        let now = Instant::now();
        let waiting = |pipe: &mut GpuPreviewPipeline, ws: &StudioWorkspace| {
            let scene = pipe.scene(ws, 0., None, None);
            pipe.wait_for_scene(ws, &scene, now)
        };
        assert!(waiting(&mut pipe, &ws));
        ws.eject_arena_layer(0);
        pipe.sync_lyric_layer(&ws, 0, 0);
        assert!(!waiting(&mut pipe, &ws));
        let scene = pipe.scene(&ws, 0., None, None);
        pipe.lyric_textures.record_frame(&scene);
        assert!(!waiting(&mut pipe, &ws));
        assert!(pipe.media_notice.is_none());
    }

    #[test]
    fn lyric_rows_stay_on_preview_until_trigger_and_never_reuse_stale_pixels() {
        let mut ws = StudioWorkspace::new();
        for l in STAGE_LAYERS {
            ws.eject_arena_layer(l);
        }
        ws.set_track_role(0, TrackRole::Lyrics).unwrap();
        let visual = LyricVisual::new(parse_lrc("[00:00]Row A\n[00:02]Row B").unwrap());
        ws.assign_slot_lyrics(0, 12, visual, "Rows").unwrap();
        let mut pipe = GpuPreviewPipeline::new();
        // Deterministic worker mailbox: A is ready immediately, B arrives late.
        pipe.lyric_textures.failed = true;
        let size = ws.arena.program_size();
        let entry = |text: &str, bgra: [u8; 4]| ResultFrame {
            job: Arc::new(Job {
                size,
                text: text.into(),
                style: LyricStyle::default(),
            }),
            pixels: Some(Arc::new(bgra.repeat((size[0] * size[1]) as usize))),
            reported: false,
        };
        pipe.lyric_textures
            .ready
            .push_back(entry("Row A", [0, 0, 255, 255]));
        pipe.sync_workspace_media(&ws);
        assert!(!pipe.cue_ready(&ws));
        assert_eq!(pipe.lyric_preview_binding(&ws), Some(true));
        assert!(!pipe.scene(&ws, 0., None, None).layers[0].active);
        assert!(pipe.scene(&ws, 0., Some((0, 12)), None).layers[0].active);
        assert!(!pipe.lyric_preview_matches(&ws));
        pipe.output_tick(&ws, 0.1, true);
        assert!(pipe.lyric_preview_matches(&ws));
        assert!(!pipe.ordinary_preview_matches(&ws));
        assert!(!pipe.monitor_preview_matches(&ws));
        // Edits between output ticks cannot borrow the last drawn row.
        let edit = |ws: &mut StudioWorkspace, uppercase: bool| {
            ws.clip_matrix.slot_mut(0, 12).unwrap().lyrics.as_mut().unwrap()
                .style.uppercase = uppercase;
        };
        let original = LyricStyle::default().uppercase;
        edit(&mut ws, !original);
        assert!(!pipe.lyric_preview_matches(&ws));
        edit(&mut ws, original);
        assert!(pipe.lyric_preview_matches(&ws));

        // The 4K cache can turn over between Preview and launch. Promote
        // its exact upload instead of missing the first frame or recloning.
        let pixels = Arc::downgrade(&pipe.lyric_textures.preview.as_ref().unwrap().pixels);
        pipe.lyric_textures.ready.clear();
        ws.trigger_clip_live(0, 12).unwrap();
        pipe.sync_workspace_media(&ws);
        assert!(pipe.lyric_textures.preview.is_none());
        assert!(pixels.upgrade().is_some(), "Program owns the same pixel storage");
        assert_eq!(pipe.lyric_preview_binding(&ws), Some(false));
        assert!(pipe.scene(&ws, 0., None, None).layers[0].active);
        assert!(pipe.renderer.layer_use_texture(0));
        assert!(!pipe.cue_ready(&ws));
        pipe.output_tick(&ws, 0.2, true);
        assert!(pipe.lyric_preview_matches(&ws));
        assert!(!pipe.ordinary_preview_matches(&ws));

        ws.clip_matrix
            .slot_mut(0, 12)
            .unwrap()
            .lyrics
            .as_mut()
            .unwrap()
            .select_line(1);
        assert!(!pipe.lyric_preview_matches(&ws));
        pipe.sync_workspace_media(&ws);
        assert_eq!(pipe.lyric_preview_binding(&ws), None);
        assert_eq!(
            pipe.lyric_textures.program[0].as_ref().unwrap().text,
            "Row A"
        );
        ws.trigger_clip_live(0, 12).unwrap();
        pipe.sync_workspace_media(&ws);
        assert!(!pipe.scene(&ws, 0., None, None).layers[0].active);
        assert!(!pipe.renderer.layer_use_texture(0));
        assert!(pixels.upgrade().is_none(), "retire the previous line after unbinding");
        pipe.lyric_textures
            .ready
            .push_back(entry("Row B", [255, 0, 0, 255]));
        pipe.sync_workspace_media(&ws);
        assert!(pipe.scene(&ws, 0., None, None).layers[0].active);
        assert_eq!(
            pipe.lyric_textures.program[0].as_ref().unwrap().text,
            "Row B"
        );

        ws.trigger_clip_live(0, 12).unwrap();
        pipe.sync_workspace_media(&ws);
        assert!(!pipe.renderer.layer_use_texture(0));
        assert!(!pipe.scene(&ws, 0., None, None).layers[0].active);
        ws.set_track_role(0, TrackRole::Material).unwrap();
        pipe.sync_workspace_media(&ws);
        assert_eq!(pipe.lyric_preview_binding(&ws), None);
        assert!(pipe.media_preview.is_none());
    }
}
