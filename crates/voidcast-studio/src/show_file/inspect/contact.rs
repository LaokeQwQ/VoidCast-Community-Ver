//! Reference frames for the Studio columns or an explicit frame plan. The atlas
//! uses five tiles per row in request order, with a fixed four rows for
//! explicit plans. Alpha zero means "not rendered",
//! distinct from a deliberately black, opaque look. Never publish a
//! partial composite with a placeholder image for a missing texture.
use super::{frames, plain_path, LoadedShow, NamedTempFile, Path, MAX_FRAMES};
use crate::{
    gpu_preview::{visual_signal, GpuPreviewPipeline, THUMB_HEIGHT, THUMB_WIDTH},
    telemetry::TelemetryBank,
    workspace::{ClipTransport, StudioWorkspace, STAGE_LAYERS},
};
use image::{codecs::png::PngEncoder, ImageEncoder};
use std::{
    collections::HashMap,
    sync::{atomic::AtomicBool, Arc},
};
use voidcast_native::{
    media::{resize_straight_alpha, LocalMediaPlayer},
    renderer::{OffscreenStageRenderer, SliceWarpInput},
};

const ACROSS: u32 = 5;
const POSTER_LIMIT: usize = MAX_FRAMES * STAGE_LAYERS.len();
type Poster = (u32, u32, Arc<Vec<u8>>);

const SNAPSHOT_SEC: f32 = 1.25;

#[derive(Clone, Copy)]
struct Layout {
    tile: [u32; 2],
    canvas: [u32; 2],
    across: u32,
}

impl Layout {
    const fn grid(count: u16) -> Self {
        Self {
            tile: [THUMB_WIDTH, THUMB_HEIGHT],
            canvas: [
                THUMB_WIDTH * ACROSS,
                THUMB_HEIGHT * (count as u32).div_ceil(ACROSS),
            ],
            across: ACROSS,
        }
    }
}

const PLAN_GRID: Layout = Layout::grid(MAX_FRAMES as u16);

fn shader_time(t: ClipTransport) -> f32 {
    let (lo, hi) = t.range();
    SNAPSHOT_SEC.clamp(lo * t.duration, hi * t.duration)
}

fn poster(path: &str, start: f32, [max_w, max_h]: [u32; 2]) -> Option<Poster> {
    let local = Path::new(path);
    if !plain_path(local) {
        return None;
    }
    // Program samples the entire source UV range. The browser thumbnail
    // has opaque letterboxing, which would also hide lower layers.
    let cancel = AtomicBool::new(false);
    let (w, h, pixels) = if max_w == THUMB_WIDTH {
        LocalMediaPlayer::open_at_with_cancel(local, true, start, &cancel)
    } else {
        LocalMediaPlayer::open_reference_at(local, start, max_w, &cancel)
    }
    .ok()?
    .poll_latest_frame()?;
    if w <= max_w && h <= max_h {
        return Some((w, h, pixels));
    }

    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    let width = ((w as f64 * scale).round() as u32).clamp(1, max_w);
    let height = ((h as f64 * scale).round() as u32).clamp(1, max_h);
    let frame = image::RgbaImage::from_raw(w, h, Arc::unwrap_or_clone(pixels))?;
    let resized = resize_straight_alpha(frame, width, height);
    Some((width, height, Arc::new(resized.into_raw())))
}

fn compose(
    project: &StudioWorkspace,
    plan: Option<&[frames::Frame]>,
    layout: Layout,
    mut load: impl FnMut(&str, f32) -> Option<Poster>,
) -> Result<Vec<u8>, String> {
    let [width, height] = layout.canvas;
    let [tw, th] = layout.tile;
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let mut renderer = OffscreenStageRenderer::new();
    let telemetry = TelemetryBank::new();
    let mut posters = HashMap::<_, (usize, Option<Poster>)>::new();
    // These are static references, not simulation of a live track.
    // Use the same project, clock phase, knobs, racks and transform for all.
    let arena = &project.arena;
    let warp = SliceWarpInput {
        enabled: arena.slice_warp_enabled,
        corners: arena.slice_corners,
        edge_blend: if arena.slice_warp_enabled {
            arena.edge_blend_4
        } else {
            [0.; 4]
        },
        gamma: arena.edge_blend_gamma,
    };
    let count = plan.map_or(usize::from(project.stage_columns()), |frames| frames.len());
    if count > (layout.across * (height / th)) as usize {
        return Err("Too many references for output size".into());
    }
    'tile: for tile in 0..count {
        let ws = if let Some(frames) = plan {
            let Some(scene) = frames[tile].scene(project)? else {
                continue;
            };
            scene
        } else {
            let col = tile as u16;
            if !project.is_launchable_column(col) {
                continue;
            }
            let mut scene = project.clone();
            scene.trigger_arena_column(col).map_err(|e| e.to_string())?;
            scene
        };
        let mut params = GpuPreviewPipeline::build_composite_params(&ws, &telemetry, SNAPSHOT_SEC);
        // Keep the two-Deck poster budget. Under pressure retain the last
        // 19 tiles' sources (at most 76), including any shared backgrounds.
        // This leaves room for all four layers of the next tile.
        if posters.len() + STAGE_LAYERS.len() > POSTER_LIMIT {
            posters.retain(|_, (last_used, _)| tile - *last_used < MAX_FRAMES);
        }
        // Program supplies the stacking order in params.layer_order. Textures
        // and transport stay on their physical layers, even after a reorder.
        for (index, layer) in STAGE_LAYERS.into_iter().enumerate() {
            renderer.set_layer_use_texture(index, false);
            // Each layer may be playing a different column. Resolve the same
            // active slot used to build the Program params, not the tile index.
            let Some(id) = ws.clip_matrix.active_slot_per_layer[usize::from(layer)] else {
                continue;
            };
            let slot = ws
                .clip_matrix
                .slots
                .get(id as usize)
                .filter(|s| s.layer == layer)
                .ok_or("Missing stage slot")?;
            if params.layers[index].source_time_sec.is_some() {
                let seconds = shader_time(slot.transport);
                params.layers[index].source_time_sec = Some(seconds);
                params.layers[index].source_signal =
                    Some(visual_signal(params.beat_phase, seconds));
            }
            let Some(path) = slot.media_path.as_deref() else {
                continue;
            };
            // A file can appear at several distinct in-points.
            let start = slot.transport.range().0;
            let (last_used, cached) = posters
                .entry((path.to_owned(), start.to_bits()))
                .or_insert_with(|| (tile, load(path, start)));
            *last_used = tile;
            let Some((w, h, data)) = cached else {
                continue 'tile;
            };
            renderer.upload_layer_texture(index, *w, *h, data);
            if !renderer.layer_use_texture(index) {
                continue 'tile;
            }
        }
        let frame = renderer.render_composite_with_warp(&params, &warp, tw, th);
        if frame.width != tw || frame.height != th || frame.bgra.len() != (th * tw * 4) as usize {
            return Err("Incomplete contact sheet render".into());
        }
        let x = (tile as u32 % layout.across) * tw;
        let y = (tile as u32 / layout.across) * th;
        for (row, src) in frame.bgra.chunks_exact((tw * 4) as usize).enumerate() {
            let offset = (((y + row as u32) * width + x) * 4) as usize;
            let dst = &mut pixels[offset..offset + src.len()];
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                d.copy_from_slice(&[s[2], s[1], s[0], 255]);
            }
        }
    }
    Ok(pixels)
}

pub(super) fn write(
    show: &LoadedShow,
    path: &Path,
    plan: Option<&Path>,
    still: Option<(usize, u32)>,
) -> Result<(), String> {
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        || !plain_path(path)
        || path.try_exists().unwrap_or(true)
    {
        return Err("Expected a new local .png destination without links".into());
    }
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let dir = path.parent().ok_or("Expected a target directory")?;
    let mut ws = StudioWorkspace::new();
    show.apply(&mut ws, true)?;
    let frames = plan
        .map(|file| frames::read(file, ws.stage_columns()))
        .transpose()?;
    // A single still follows exactly the requested row of the same frame plan.
    // Never inflate an atlas tile or render a full atlas at print resolution.
    let (selection, layout) = if let Some((index, width)) = still {
        let frame = frames
            .as_ref()
            .and_then(|list| list.get(index))
            .ok_or("Reference frame is outside the plan")?;
        let size = [width, width / 16 * 9];
        if !ws.set_program_size(size) {
            return Err("Unsupported reference size".into());
        }
        (
            Some(std::slice::from_ref(frame)),
            Layout {
                tile: size,
                canvas: size,
                across: 1,
            },
        )
    } else if let Some(frames) = frames.as_deref() {
        (Some(frames), PLAN_GRID)
    } else {
        (None, Layout::grid(ws.stage_columns()))
    };
    let pixels = compose(&ws, selection, layout, |file, start| {
        poster(file, start, layout.tile)
    })?;
    if still.is_some() && pixels[3] != 255 {
        return Err("Cannot export a missing or undecodable reference".into());
    }
    let [width, height] = layout.canvas;
    let mut temp = NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    PngEncoder::new(temp.as_file_mut())
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist_noclobber(path)
        .map_err(|e| format!("Cannot create contact sheet: {}", e.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show_file::{inspect, Pad, Show};
    use crate::smart_assist::TrackRole;
    use crate::workspace::{LayerMove, MAX_DECKS};
    use std::fs;
    use tempfile::tempdir;

    fn fixture(dir: &Path) -> String {
        fixture_from(dir, &StudioWorkspace::new())
    }

    fn fixture_from(dir: &Path, ws: &StudioWorkspace) -> String {
        let mut show = Show::capture(ws, dir).unwrap();
        show.track_layout.as_mut().unwrap().tracks[3].role = Some(TrackRole::Material);
        show.clips.clear();
        show.master = 1.;
        show.crossfader = 0.5;
        show.bypass = true;
        for strip in &mut show.strips[..2] {
            strip.bus = 0;
            strip.blend = 0;
            strip.opacity = 1.;
            strip.mod_sources = [0; 3];
        }
        // Square overlay: transparent to the left and opaque blue on the right.
        image::RgbaImage::from_fn(512, 512, |x, _| {
            image::Rgba([0, 0, 244, if x < 320 { 0 } else { 255 }])
        })
        .save(dir.join("overlay.png"))
        .unwrap();
        image::RgbaImage::from_pixel(48, 27, image::Rgba([244, 4, 0, 255]))
            .save(dir.join("red.png"))
            .unwrap();
        fs::write(dir.join("no.png"), b"not a png").unwrap();
        for (row, col, shader, effect, file) in [
            (0, 0, None, None, Some("red.png")),
            (1, 0, None, None, Some("overlay.png")),
            (0, 1, Some(1), None, None),
            (1, 1, None, None, Some("no.png")),
            (0, 2, Some(3), Some(1), None),
            (3, 17, None, None, Some("red.png")),
            (1, 19, Some(4), None, None),
        ] {
            show.clips.push(Pad {
                lyrics: None,
                audio_input: None,
                row,
                col,
                label: "预览".into(),
                pinned: false,
                shader,
                effect,
                file: file.map(str::to_owned),
            });
        }
        let target = dir.join("示例.voidshow");
        fs::write(&target, serde_json::to_vec(&show).unwrap()).unwrap();
        target.to_str().unwrap().to_owned()
    }

    #[test]
    fn posters_keep_source_bounds_and_alpha_within_the_tile_budget() {
        let temp = tempdir().unwrap();
        fixture(temp.path());
        let read = |name: &str| {
            poster(temp.path().join(name).to_str().unwrap(), 0., PLAN_GRID.tile).unwrap()
        };
        let (w, h, _) = read("red.png");
        assert_eq!((w, h), (48, 27));
        let (w, h, data) = read("overlay.png");
        assert_eq!((w, h), (THUMB_HEIGHT, THUMB_HEIGHT));
        assert!(data.len() <= (THUMB_WIDTH * THUMB_HEIGHT * 4) as usize);
        assert_eq!(data[3], 0);
        assert_eq!(&data[data.len() - 4..], &[244, 0, 0, 255]);
    }

    #[test]
    fn contact_sheet_keeps_inventory_coordinates_and_never_invents_missing_media() {
        let temp = tempdir().unwrap();
        let input = fixture(temp.path());
        let png = temp.path().join("preview.png");
        let mut report = Vec::new();
        let args = [
            "--inspect-show".to_owned(),
            input,
            "--contact-sheet".to_owned(),
            png.to_str().unwrap().to_owned(),
        ];
        inspect::run(&args, &mut report).unwrap();
        let mut ordinary = Vec::new();
        inspect::run(&args[..2], &mut ordinary).unwrap();
        assert_eq!(report, ordinary);
        let atlas = image::open(&png).unwrap().to_rgba8();
        assert_eq!(atlas.dimensions(), (1280, 576));
        let center = |i: u32| {
            atlas
                .get_pixel(
                    i % ACROSS * THUMB_WIDTH + THUMB_WIDTH / 2,
                    i / ACROSS * THUMB_HEIGHT + THUMB_HEIGHT / 2,
                )
                .0
        };
        let red = center(0);
        assert_eq!(red[3], 255);
        assert!(red[0] > red[2], "{red:?}");
        // Both samples fall outside the old letterboxed texture area.
        let left = atlas.get_pixel(THUMB_WIDTH / 8, THUMB_HEIGHT / 2).0;
        let right = atlas.get_pixel(THUMB_WIDTH * 7 / 8, THUMB_HEIGHT / 2).0;
        assert!(left[0] > left[2], "transparent overlay hid red: {left:?}");
        assert!(right[2] > right[0], "blue overlay was padded: {right:?}");
        // A valid shader + an undecodable image is not a valid composite.
        for i in 1..17 {
            assert_eq!(center(i), [0; 4]);
        }
        assert_eq!(center(17)[3], 255);
        assert_eq!(center(18)[3], 0);
        assert_eq!(center(19)[3], 255);
        let before = fs::read(&png).unwrap();
        let mut out = Vec::new();
        assert!(inspect::run(&args, &mut out).is_err());
        assert!(out.is_empty());
        assert_eq!(fs::read(&png).unwrap(), before);
    }

    #[test]
    fn six_decks_keep_absolute_columns_and_physical_layers_in_both_grids() {
        let temp = tempdir().unwrap();
        let mut ws = StudioWorkspace::new();
        for _ in 2..MAX_DECKS {
            ws.add_deck().unwrap();
        }
        ws.select_deck(5);
        ws.move_layer(0, LayerMove::Top).unwrap();
        let input = fixture_from(temp.path(), &ws);
        let mut show: Show = serde_json::from_slice(&fs::read(&input).unwrap()).unwrap();
        // Red above a blue overlay in C60. C59 has an undecodable file;
        // C21 is the first column outside a legacy show's two Decks.
        for pad in &mut show.clips {
            pad.col = match pad.col {
                0 => 59,
                1 => 58,
                19 => 20,
                other => other,
            };
        }
        fs::write(&input, serde_json::to_vec(&show).unwrap()).unwrap();
        let atlas = temp.path().join("columns.png");
        let mut report = Vec::new();
        inspect::run(
            &[
                "--inspect-show",
                &input,
                "--contact-sheet",
                atlas.to_str().unwrap(),
            ]
            .map(str::to_owned),
            &mut report,
        )
        .unwrap();
        let atlas = image::open(atlas).unwrap().to_rgba8();
        assert_eq!(atlas.dimensions(), (1280, 1728));
        let sample = |sheet: &image::RgbaImage, i: u32| {
            sheet
                .get_pixel(
                    i % ACROSS * THUMB_WIDTH + THUMB_WIDTH * 7 / 8,
                    i / ACROSS * THUMB_HEIGHT + THUMB_HEIGHT / 2,
                )
                .0
        };
        for i in [0, 19, 57, 58] {
            assert_eq!(sample(&atlas, i), [0; 4], "tile {i}");
        }
        assert_eq!(sample(&atlas, 17)[3], 255);
        assert_eq!(sample(&atlas, 20)[3], 255);
        let red = sample(&atlas, 59);
        assert!(red[3] == 255 && red[0] > red[2], "{red:?}");

        let plan = temp.path().join("frames.json");
        let output = temp.path().join("frames.png");
        fs::write(
            &plan,
            br#"{"version":1,"frames":[
            {"at_ms":0,"columns":[60,60,0,0],"opacity":[null,null,null,null]},
            {"at_ms":1,"columns":[60,60,0,0],"opacity":[0,null,null,null]},
            {"at_ms":2,"columns":[0,59,0,0],"opacity":[null,null,null,null]}
        ]}"#,
        )
        .unwrap();
        let mut explicit_report = Vec::new();
        inspect::run(
            &[
                "--inspect-show",
                &input,
                "--frames",
                plan.to_str().unwrap(),
                "--contact-sheet",
                output.to_str().unwrap(),
            ]
            .map(str::to_owned),
            &mut explicit_report,
        )
        .unwrap();
        assert_eq!(report, explicit_report);
        let explicit = image::open(output).unwrap().to_rgba8();
        assert_eq!(explicit.dimensions(), (1280, 576));
        assert_eq!(sample(&explicit, 0), red);
        let blue = sample(&explicit, 1);
        assert!(blue[3] == 255 && blue[2] > blue[0], "{blue:?}");
        assert_eq!(sample(&explicit, 2), [0; 4]);
        assert_eq!(sample(&explicit, 19), [0; 4]);
    }

    #[test]
    fn extended_sheet_bounds_poster_memory_and_reuses_shared_backgrounds() {
        let mut ws = StudioWorkspace::new();
        for _ in 2..MAX_DECKS {
            ws.add_deck().unwrap();
        }
        ws.set_track_role(4, TrackRole::Material).unwrap();
        for column in 0..ws.stage_columns() {
            for layer in STAGE_LAYERS {
                let file = if layer == 0 {
                    "background.png".to_owned()
                } else {
                    format!("{layer}-{column}.png")
                };
                ws.place_slot_media(layer, column, file, "Tile".into(), "PNG".into(), (16, 9))
                    .unwrap();
            }
        }
        let grid = Layout {
            tile: [16, 9],
            canvas: [80, 108],
            across: ACROSS,
        };
        let mut posters = Vec::new();
        let mut backgrounds = 0;
        let atlas = compose(&ws, None, grid, |name, _| {
            if name == "background.png" {
                backgrounds += 1;
            }
            let data = Arc::new(vec![255; 16 * 9 * 4]);
            posters.push(Arc::downgrade(&data));
            assert!(posters.iter().filter(|p| p.strong_count() > 0).count() <= 80);
            Some((16, 9, data))
        })
        .unwrap();
        assert!(atlas.chunks_exact(4).all(|pixel| pixel[3] == 255));
        assert_eq!(backgrounds, 1);
        assert_eq!(posters.len(), 1 + 60 * 3);
        assert!(posters.iter().all(|p| p.strong_count() == 0));
    }

    #[test]
    fn still_rejects_out_of_show_columns_even_in_unselected_frames() {
        let temp = tempdir().unwrap();
        let input = fixture(temp.path());
        let plan = temp.path().join("frames.json");
        let output = temp.path().join("still.png");
        fs::write(
            &plan,
            br#"{"version":1,"frames":[
            {"at_ms":0,"columns":[1,0,0,0],"opacity":[null,null,null,null]},
            {"at_ms":1,"columns":[0,0,0,21],"opacity":[null,null,null,null]}
        ]}"#,
        )
        .unwrap();
        let mut report = Vec::new();
        let error = inspect::run(
            &[
                "--inspect-show",
                &input,
                "--frames",
                plan.to_str().unwrap(),
                "--still",
                "1",
                "1280",
                output.to_str().unwrap(),
            ]
            .map(str::to_owned),
            &mut report,
        )
        .unwrap_err();
        assert!(
            error.contains("frame 2") && error.contains("column 21"),
            "{error}"
        );
        assert!(error.contains("20 columns"), "{error}");
        assert!(!output.exists() && report.is_empty());
    }

    #[test]
    fn explicit_frames_are_independent_and_missing_sources_never_reuse_textures() {
        use serde_json::json;

        let temp = tempdir().unwrap();
        let input = fixture(temp.path());
        let mut project: Show = serde_json::from_slice(&fs::read(&input).unwrap()).unwrap();
        // Keep one FX on a compatible lane and one parked on a picture lane.
        let mut effect = project
            .clips
            .iter()
            .find(|pad| pad.effect.is_some())
            .unwrap()
            .clone();
        effect.row = 3;
        project.track_layout.as_mut().unwrap().tracks[3].role = Some(TrackRole::Effect);
        project.clips.push(effect);
        project.clips.push(Pad {
            lyrics: None,
            audio_input: None,
            row: 2,
            col: 10,
            file: Some("absent.png".into()),
            label: "Offline".into(),
            pinned: false,
            shader: None,
            effect: None,
        });
        // A second-column image on L2 must not be substituted by L2 C1.
        image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255]))
            .save(temp.path().join("green.png"))
            .unwrap();
        project.clips.push(Pad {
            lyrics: None,
            audio_input: None,
            row: 1,
            col: 4,
            file: Some("green.png".into()),
            label: "Green".into(),
            pinned: false,
            shader: None,
            effect: None,
        });
        let bytes = serde_json::to_vec(&project).unwrap();
        fs::write(&input, &bytes).unwrap();
        let plan = temp.path().join("frames.json");
        let png = temp.path().join("out.png");
        let args = [
            "--inspect-show".to_string(),
            input.clone(),
            "--frames".to_string(),
            plan.to_str().unwrap().to_string(),
            "--contact-sheet".to_string(),
            png.to_str().unwrap().to_string(),
        ];
        fs::write(&plan, br#"{"version":1,"frames":[]}"#).unwrap();
        let mut report = Vec::new();
        assert!(inspect::run(&args, &mut report).is_err());
        assert!(!png.exists() && report.is_empty());
        let frames = json!({"version":1,"frames":[
            {"at_ms":0,"columns":[1,5,0,0],"opacity":[null,0,null,null]},
            {"at_ms":0,"columns":[1,5,0,0],"opacity":[null,null,null,null]},
            {"at_ms":1,"columns":[1,0,0,0],"opacity":[null,null,null,null],"master":0},
            {"at_ms":2,"columns":[1,2,0,0],"opacity":[null,null,null,null]},
            {"at_ms":3,"columns":[1,0,11,0],"opacity":[null,null,null,null]},
            {"at_ms":4,"columns":[0,0,0,0],"opacity":[null,null,null,null]},
            {"at_ms":5,"columns":[1,0,0,0],"opacity":[null,null,null,null]},
            {"at_ms":6,"columns":[0,0,0,19],"opacity":[null,null,null,null]},
            {"at_ms":7,"columns":[0,0,0,3],"opacity":[null,null,null,null]},
            {"at_ms":8,"columns":[2,0,0,0],"opacity":[null,null,null,null]},
            {"at_ms":9,"columns":[3,0,0,0],"opacity":[null,null,null,null]},
            {"at_ms":86400000,"columns":[1,5,0,0],"opacity":[null,null,null,null],"master":null}
        ]});
        fs::write(&plan, serde_json::to_vec(&frames).unwrap()).unwrap();
        inspect::run(&args, &mut report).unwrap();
        let mut ordinary = Vec::new();
        inspect::run(&args[..2], &mut ordinary).unwrap();
        assert_eq!(report, ordinary);
        assert_eq!(fs::read(&input).unwrap(), bytes);
        let atlas = image::open(&png).unwrap().to_rgba8();
        assert_eq!(atlas.dimensions(), (1280, 576));
        let center = |i: u32| {
            atlas
                .get_pixel(
                    i % ACROSS * THUMB_WIDTH + THUMB_WIDTH / 2,
                    i / ACROSS * THUMB_HEIGHT + THUMB_HEIGHT / 2,
                )
                .0
        };
        assert!(center(0)[0] > center(0)[1]); // red, upper layer at zero
        assert!(center(1)[1] > center(1)[0]); // inherited upper layer opacity
        assert_eq!(center(2), [0, 0, 0, 255]); // master zero
        assert_eq!(center(3), [0; 4]); // undecodable L2 C2
        assert_eq!(center(4), [0; 4]); // offline L3 C11
        assert_eq!(center(5), [0, 0, 0, 255]); // deliberately empty
        assert_eq!(center(6), center(0)); // no ghost image or master override
        assert_eq!(center(7), [0; 4]); // empty L4 C19 is not a zero selection
        assert_eq!(center(8)[3], 255); // valid individual FX pad
        assert_eq!(center(9)[3], 255); // usable shader despite unrelated bad L2 C2
        assert_eq!(center(10), [0; 4]); // FX parked on a picture lane
        assert_eq!(center(11), center(1)); // time labels never drive transport
        for i in 12..20 {
            assert_eq!(center(i), [0; 4]);
        }
        let before = fs::read(&png).unwrap();
        report.clear();
        assert!(inspect::run(&args, &mut report).is_err());
        assert!(report.is_empty());
        assert_eq!(fs::read(&png).unwrap(), before);
    }

    #[test]
    fn shader_sample_respects_trim_and_short_loop() {
        let mut t = ClipTransport::default();
        assert_eq!(shader_time(t), 1.25);
        t.in_norm = 0.5;
        assert_eq!(shader_time(t), 2.);
        t.in_norm = 0.;
        t.out_norm = 0.25;
        assert_eq!(shader_time(t), 1.);
        t.beat_loopr = Some(1);
        assert_eq!(shader_time(t), 0.25);
    }

    #[test]
    fn atlas_samples_and_reuses_the_effective_file_in_point() {
        let dir = tempdir().unwrap();
        let file = dir.path().join("two.gif");
        {
            let mut gif = image::codecs::gif::GifEncoder::new(fs::File::create(&file).unwrap());
            for rgba in [[255, 0, 0, 255], [0, 0, 255, 255]] {
                gif.encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(16, 9, image::Rgba(rgba)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                ))
                .unwrap();
            }
        }
        let mut ws = StudioWorkspace::new();
        for l in STAGE_LAYERS {
            for c in 0..ws.stage_columns() {
                ws.clear_slot(l, c).unwrap();
            }
        }
        ws.arena.global_bypass = true;
        for (col, start) in [(0, 0.), (1, 0.75), (2, 0.75)] {
            ws.assign_slot_media(
                0,
                col,
                file.to_str().unwrap().into(),
                "Take".into(),
                "GIF".into(),
                (16, 9),
            )
            .unwrap();
            ws.arena.clip_in_norm = start;
        }
        // The third tile must be identical to the second. A lyric, an
        // unbound local input and a parked offline picture on the same
        // column neither block rendering nor start any extra decoder.
        ws.set_track_role(1, TrackRole::Lyrics).unwrap();
        ws.set_track_role(3, TrackRole::Audio).unwrap();
        let visual = crate::lyrics::LyricVisual::new(crate::lyrics::parse_lrc("[00:00]A").unwrap());
        ws.assign_slot_lyrics(1, 2, visual, "LRC").unwrap();
        let audio = ws.clip_matrix.slot_mut(3, 2).unwrap();
        audio.has_media = true;
        audio.audio_input = Some(Default::default());
        ws.clip_matrix.slot_mut(4, 2).unwrap().offline_path =
            Some(dir.path().join("parked.mov").to_string_lossy().into_owned());
        let show = crate::show_file::save(&ws, &dir.path().join("cuts.voidshow"), None).unwrap();
        show.apply(&mut ws, true).unwrap();
        assert!(ws.is_launchable_column(2));
        let mut starts = Vec::new();
        let grid = Layout::grid(ws.stage_columns());
        let pixels = compose(&ws, None, grid, |path, start| {
            assert!(path.ends_with("two.gif"));
            starts.push(start);
            poster(path, start, grid.tile)
        })
        .unwrap();
        assert_eq!(starts, [0., 0.75]);
        let [width, height] = grid.canvas;
        let atlas = image::RgbaImage::from_raw(width, height, pixels).unwrap();
        let center = |i: u32| {
            atlas
                .get_pixel(i * THUMB_WIDTH + THUMB_WIDTH / 2, THUMB_HEIGHT / 2)
                .0
        };
        assert!(center(0)[0] > center(0)[2]);
        assert!(center(1)[2] > center(1)[0]);
        assert_eq!(center(1), center(2));
    }

    #[test]
    fn still_is_an_independent_opaque_frame_and_never_a_missing_placeholder() {
        let temp = tempdir().unwrap();
        let input = fixture(temp.path());
        let plan = temp.path().join("frames.json");
        let dest = temp.path().join("参考 · 02.png");
        let request = |n: &str, width: &str| {
            let args = [
                "--inspect-show",
                &input,
                "--frames",
                plan.to_str().unwrap(),
                "--still",
                n,
                width,
                dest.to_str().unwrap(),
            ]
            .map(str::to_owned);
            let mut report = Vec::new();
            let result = inspect::run(&args, &mut report);
            assert_eq!(result.is_ok(), !report.is_empty());
            result
        };
        fs::write(
            &plan,
            br#"{"version":1,"frames":[
          {"at_ms":0,"columns":[0,2,0,0],"opacity":[null,null,null,null]},
          {"at_ms":1,"columns":[1,1,0,0],"opacity":[null,null,null,null]}
        ]}"#,
        )
        .unwrap();
        for (index, width) in [
            ("0", "1920"),
            ("1", "1280"),
            ("3", "1920"),
            ("2", "7000"),
            ("2", "0"),
        ] {
            assert!(request(index, width).is_err());
            assert!(!dest.exists());
        }
        request("2", "1280").unwrap();
        let saved = fs::read(&dest).unwrap();
        let still = image::load_from_memory(&saved).unwrap().to_rgba8();
        assert_eq!(still.dimensions(), (1280, 720));
        let left = still.get_pixel(160, 360).0;
        let right = still.get_pixel(1120, 360).0;
        assert!(left[0] > left[2] && right[2] > right[0]);
        assert!(still.pixels().all(|p| p[3] == 255));
        assert!(request("2", "1920").is_err());
        assert_eq!(fs::read(dest).unwrap(), saved);
    }

    #[test]
    fn missing_posters_are_cached_and_all_black_is_not_unavailable() {
        let temp = tempdir().unwrap();
        let input = fixture(temp.path());
        let mut ws = StudioWorkspace::new();
        LoadedShow::open(Path::new(&input), None)
            .unwrap()
            .apply(&mut ws, true)
            .unwrap();
        ws.arena.blackout = true;
        let mut count = 0;
        let atlas = compose(&ws, None, Layout::grid(ws.stage_columns()), |_, _| {
            count += 1;
            None
        })
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(&atlas[0..4], &[0; 4]);
        assert_eq!(&atlas[atlas.len() - 4..], &[0, 0, 0, 255]);
    }
}
