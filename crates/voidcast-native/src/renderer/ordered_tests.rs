//! Cross-check the public rack API, the pass planner and the pixels. When
//! hardware is available call it directly, never the automatic CPU fallback.
use super::tests::with_renderer;
use super::*;

const MODES: [BlendModeGpu; 6] = [
    BlendModeGpu::Alpha,
    BlendModeGpu::Add,
    BlendModeGpu::Screen,
    BlendModeGpu::Multiply,
    BlendModeGpu::Add50,
    BlendModeGpu::LumaKey,
];

fn ramp(w: u32, h: u32, index: u32) -> Vec<u8> {
    (0..w * h)
        .flat_map(|n| {
            let (x, y) = (n % w, n / w);
            [
                (13 * x + index * 41) as u8,
                (5 * y + index * 31) as u8,
                (x * 7 + y * 3) as u8,
                if index == 0 {
                    255
                } else {
                    (x * 3 + index * 50) as u8
                },
            ]
        })
        .collect()
}

fn paired(
    renderer: &mut OffscreenStageRenderer,
    scene: &StageCompositeParams,
    warp: &SliceWarpInput,
    size: [u32; 2],
) -> RenderedFrame {
    let [w, h] = size;
    let textures = renderer.layer_use_texture;
    let cpu = cpu_fallback::render_composite_full(
        scene,
        warp,
        &renderer.cpu_layer_textures,
        textures,
        w,
        h,
    );
    let Some(gpu) = &mut renderer.gpu else {
        return cpu;
    };
    let sizes = texture_sizes(&renderer.cpu_layer_textures, textures);
    let actual = OffscreenStageRenderer::render_gpu(
        gpu,
        scene,
        warp,
        sizes,
        w,
        h,
        std::time::Duration::from_secs(3),
    )
    .expect("ordered GPU path failed");
    assert_eq!((actual.width, actual.height), (w, h));
    let mean = actual
        .bgra
        .iter()
        .zip(&cpu.bgra)
        .map(|(a, b)| a.abs_diff(*b) as u64)
        .sum::<u64>() as f32
        / (w * h * 3) as f32;
    assert!(mean < 2., "CPU and GPU disagree (mean {mean})");
    actual
}

fn push(rack: &mut FxRack, id: u8, value: f32, mix: f32, mode: BlendModeGpu) {
    assert!(rack.push(id, value, mix, 0., mode))
}

#[test]
fn twist_pad_and_rack_match_on_landscape_and_portrait_ramps() {
    with_renderer(|r| {
        let warp = SliceWarpInput::default();
        for [w, h] in [[97, 55], [55, 97]] {
            let mut s = StageCompositeParams::default();
            s.layers[0].active = true;
            r.upload_layer_texture(0, w, h, &ramp(w, h, 0));
            let dry = paired(r, &s, &warp, [w, h]);
            s.fx.orbit_twist = 0.9;
            let pressed = paired(r, &s, &warp, [w, h]);
            assert_ne!(pressed.bgra, dry.bgra);
            for (x, y) in [(0, 0), (w / 2, h / 2), (w - 1, h - 1)] {
                let i = ((y * w + x) * 4) as usize;
                for c in i..i + 4 {
                    assert!(pressed.bgra[c].abs_diff(dry.bgra[c]) <= 1);
                }
            }
            s.beat_phase = 1.;
            s.fx.orbit_twist = 0.;
            push(&mut s.fx.performance, 19, 3.6, 1., MODES[0]);
            assert_eq!(pressed, paired(r, &s, &warp, [w, h]));
            s.beat_phase = 0.5;
            assert!(pressed != paired(r, &s, &warp, [w, h]));
            r.clear_layer_texture(0);
        }
    })
}

#[test]
fn scope_order_and_pixels_survive_spatial_pass_fusion() {
    with_renderer(|r| {
        let size = [87, 53];
        r.upload_layer_texture(0, size[0], size[1], &ramp(size[0], size[1], 0));
        let warp = SliceWarpInput::default();
        let mut s = StageCompositeParams::default();
        s.layers[0].active = true;
        let base = paired(r, &s, &warp, size);
        push(&mut s.layers[0].clip_fx, 15, 4., 1., MODES[0]);
        let one = paired(r, &s, &warp, size);
        assert!(one != base);
        push(&mut s.layers[0].fx.rack, 15, 4., 1., MODES[0]);
        let two = paired(r, &s, &warp, size);
        assert!(
            two.bgra
                .iter()
                .zip(&base.bgra)
                .all(|(a, b)| a.abs_diff(*b) <= 1),
            "two full negatives should cancel"
        );
        s.layers[0].fx.rack = FxRack::default();
        push(&mut s.layers[0].fx.rack, 2, 0.56, 1., MODES[0]);
        let forward = paired(r, &s, &warp, size);
        let layer = &mut s.layers[0];
        std::mem::swap(&mut layer.clip_fx, &mut layer.fx.rack);
        let backward = paired(r, &s, &warp, size);
        assert!(
            forward != backward,
            "vignette and negative are not commutative"
        );
        push(&mut s.layers[0].fx.rack, 8, 2., 0.8, MODES[0]);
        push(&mut s.layers[0].fx.rack, 4, 0.8, 0.6, MODES[0]);
        push(&mut s.layers[0].fx.rack, 10, 1.7, 0.9, MODES[0]);
        let plan = plan::Plan::new(&s);
        let passes: Vec<_> = plan.passes(plan.sources[0].clone()).collect();
        assert_eq!(passes, vec![0..2, 2..4, 4..5]);
        assert!(paired(r, &s, &warp, size) != backward);
        s.global_bypass = true;
        assert!(paired(r, &s, &warp, size) == base);
        r.clear_layer_texture(0);
    })
}

#[test]
fn blend_modes_are_pixel_operations_with_continuous_low_mix() {
    with_renderer(|r| {
        let size = [128, 72];
        r.upload_layer_texture(0, size[0], size[1], &ramp(size[0], size[1], 0));
        let mut s = StageCompositeParams::default();
        s.layers[0].active = true;
        let warp = SliceWarpInput::default();
        let base = paired(r, &s, &warp, size);
        let mut signatures = std::collections::HashSet::new();
        for mode in MODES {
            s.fx.rack = FxRack::default();
            push(&mut s.fx.rack, 15, 4., 0.35, mode);
            let frame = paired(r, &s, &warp, size);
            assert!(frame != base);
            assert!(signatures.insert(frame.bgra.clone()), "duplicate {mode:?}");
            // A real luminance key suppresses the near-black wet pixel
            // even though the neighbouring bright wet pixel has the same mix.
            if mode == BlendModeGpu::LumaKey {
                let mut seen_bright = false;
                let mut seen_dark = false;
                let initial = base.bgra.as_chunks::<4>().0;
                let changed = frame.bgra.as_chunks::<4>().0;
                for (before, after) in initial.iter().zip(changed) {
                    let luma = (before[0] as f32 * 0.0722
                        + before[1] as f32 * 0.7152
                        + before[2] as f32 * 0.2126)
                        / 255.;
                    if luma < 0.06 {
                        assert!(after[1] > before[1] + 65);
                        seen_bright = true;
                    }
                    if luma > 0.76 && before[1] > 202 {
                        assert!(before[1] - after[1] < 45);
                        seen_dark = true;
                    }
                }
                assert!(seen_bright && seen_dark);
            }
        }
        r.clear_layer_texture(0);
    })
}

#[test]
fn ordered_effects_on_all_four_layers_rebind_after_source_resize() {
    with_renderer(|r| {
        let size = [79, 43];
        let warp = SliceWarpInput {
            enabled: true,
            edge_blend: [0.12, 0.08, 0.15, 0.06],
            corners: [[0.04, 0.12], [0.98, 0.02], [0.93, 0.91], [0.18, 0.99]],
            ..Default::default()
        };
        let mut scene = StageCompositeParams {
            time_sec: 1.35,
            beat_phase: 0.02,
            ..Default::default()
        };
        for (i, layer) in scene.layers.iter_mut().enumerate() {
            let w = 38 + i as u32;
            r.upload_layer_texture(i, w, 33, &ramp(w, 33, i as u32));
            layer.active = true;
            layer.blend = if i == 0 { MODES[0] } else { MODES[2] };
            layer.opacity = 1. - i as f32 * 0.14;
            layer.rotation_rad = i as f32 * 0.084;
            layer.offset_x = i as f32 * 0.02;
        }
        let count = RACK_CAPACITY as u8;
        for id in 0..count {
            let i = usize::from(id) % 4;
            scene.layers[i].clip_fx = FxRack::default();
            scene.layers[i].fx.rack = FxRack::default();
            push(&mut scene.layers[i].clip_fx, id, 1.75, 0.45, MODES[i]);
            push(
                &mut scene.layers[i].fx.rack,
                (id + 1) % count,
                2.25,
                0.61,
                MODES[(i + 2) % 6],
            );
            scene.fx.rack = FxRack::default();
            push(&mut scene.fx.rack, (id + 6) % count, 2.9, 0.72, MODES[0]);
            let frame = paired(r, &scene, &warp, size);
            assert!(frame.bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            assert_eq!(&frame.bgra[..4], &[0, 0, 0, 255]);
        }
        scene.layers[2].clip_fx = FxRack::default();
        scene.layers[2].fx.rack = FxRack::default();
        let before = paired(r, &scene, &warp, size);
        // Same mask with a different media view must invalidate the cached
        // composite bind group (including unprocessed textures).
        r.upload_layer_texture(2, 20, 22, &[20, 220, 10, 255].repeat(20 * 22));
        let after = paired(r, &scene, &warp, size);
        assert!(before != after);
        scene.blackout = true;
        let black = paired(r, &scene, &warp, size);
        assert!(black.bgra.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
        for i in 0..4 {
            r.clear_layer_texture(i)
        }
    })
}

#[test]
fn bounded_plans_skip_disabled_layers_and_reject_invalid_inputs() {
    let mut s = StageCompositeParams::default();
    let mut rack = FxRack::default();
    assert!(!rack.push(RACK_CAPACITY as u8, 1., 1., 0., MODES[0]));
    assert!(!rack.push(5, f32::INFINITY, 1., 0., MODES[0]));
    assert!(!rack.push(0, 1., f32::NAN, 0., MODES[0]));
    assert!(!rack.push(0, 1., 0., 0.5, MODES[0]));
    assert!(!rack.push(14, 4., 0.5, 0., MODES[0]));
    for id in 0..RACK_CAPACITY as u8 {
        push(&mut rack, id, 2., 0.5, MODES[0]);
    }
    assert!(!rack.push(3, 1., 1., 0., MODES[0]));
    for layer in &mut s.layers {
        layer.clip_fx = rack;
        layer.fx.rack = rack;
        layer.active = true;
    }
    s.fx.rack = rack;
    let plan = plan::Plan::new(&s);
    assert_eq!(plan.len, 9 * RACK_CAPACITY + 1);
    assert_eq!(
        plan.ops
            .iter()
            .filter(|o| o.kind == FxKind::ToneMap)
            .count(),
        1
    );
    s.crossfader = 1.;
    s.layers[0].bus = CrossfaderBusGpu::BusA;
    s.layers[1].bypassed = true;
    s.layers[2].opacity = 0.;
    s.layers[3].active = false;
    assert_eq!(plan::Plan::new(&s).len, RACK_CAPACITY + 1);
    s.master_opacity = 0.;
    assert_eq!(plan::Plan::new(&s).len, 0);
}

#[test]
fn cue_and_resize_resources_cannot_contaminate_program() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        push(&mut scene.layers[0].fx.rack, 1, 2., 0.7, MODES[0]);
        r.upload_layer_texture(0, 8, 7, &[100, 40, 52, 255].repeat(8 * 7));
        let base = r.render_composite(&scene, 71, 37);
        let warp = SliceWarpInput::default();
        r.clear_cue_texture();
        assert!(r.render_cue(&scene, &warp, 0, true, [71, 37]).is_none());
        assert!(r.upload_cue_texture(9, 5, &[13, 210, 69, 255].repeat(9 * 5)));
        let cue = r.render_cue(&scene, &warp, 0, true, [71, 37]).unwrap();
        let shader = r.render_cue(&scene, &warp, 0, false, [71, 37]).unwrap();
        assert!(cue != base && cue != shader && shader != base);
        assert!(r.render_composite(&scene, 71, 37) == base);
        assert!(!r.upload_cue_texture(5, 6, &[0; 4]));
        assert!(r.render_cue(&scene, &warp, 0, true, [71, 37]).is_none());
        assert!(r.render_composite(&scene, u32::MAX, u32::MAX).bgra == [0, 0, 0, 255]);
        for n in 0..15 {
            r.render_composite(&scene, 90 + n, 25);
            let again = r.render_composite(&scene, 71, 37);
            assert!(again == base);
            if let Some(gpu) = &r.gpu {
                assert!(gpu.targets.len() <= gpu::MAX_TARGETS);
                assert!(gpu.targets.contains_key(&(71, 37)));
            }
        }
        r.clear_layer_texture(0);
    })
}

#[test]
fn source_clock_drives_the_same_pixels_in_direct_and_ordered_passes() {
    with_renderer(|r| {
        for i in 0..4 {
            r.clear_layer_texture(i);
        }
        eprintln!("offscreen backend: {}", r.backend_name());
        let size = [96, 54];
        let warp = SliceWarpInput::default();
        let mut scene = StageCompositeParams::default();
        scene.layers[0] = LayerRenderInput {
            active: true,
            shader: StarterShader::GlitchWave,
            source_time_sec: Some(0.74),
            ..Default::default()
        };
        for ordered in [false, true] {
            if ordered {
                push(&mut scene.layers[0].clip_fx, 15, 2.9, 0.6, MODES[0]);
                push(&mut scene.layers[0].fx.rack, 6, 1.2, 1., MODES[0]);
                push(&mut scene.fx.rack, 14, 0.2, 0.7, MODES[0]);
            }
            scene.layers[0].source_time_sec = Some(0.74);
            scene.layers[0].source_signal = Some([0.18, 0.34, 0.79, 0.85]);
            scene.beat_phase = 0.1;
            scene.fft_low = 0.8;
            scene.fft_mid = 0.4;
            scene.fft_high = 0.2;
            scene.time_sec = 1.;
            let cpu = cpu_fallback::render_composite(&scene, size[0], size[1]);
            let first = paired(r, &scene, &warp, size);
            scene.time_sec = 93.;
            scene.beat_phase = 0.89;
            scene.fft_low = 0.12;
            scene.fft_mid = 0.95;
            scene.fft_high = 0.6;
            scene.layers[0].playhead = 0.67;
            let later = paired(r, &scene, &warp, size);
            assert!(later == first);
            assert!(cpu_fallback::render_composite(&scene, size[0], size[1]) == cpu);
            scene.layers[0].source_signal = None;
            assert!(paired(r, &scene, &warp, size) != first);
            assert!(cpu_fallback::render_composite(&scene, size[0], size[1]) != cpu);
            scene.layers[0].source_signal = Some([0.18, 0.34, 0.79, 0.85]);
            scene.layers[0].source_time_sec = Some(1.22);
            assert!(paired(r, &scene, &warp, size) != first);
            assert!(cpu_fallback::render_composite(&scene, size[0], size[1]) != cpu);
        }
    });
}

#[test]
fn rejected_program_upload_retires_old_cpu_and_gpu_pixels() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        for (w, h) in [(2, 2), (0, 1), (u32::MAX, 1)] {
            assert!(r.try_upload_layer_texture(0, 1, 1, &[0, 0, 255, 255]));
            let old = paired(r, &scene, &SliceWarpInput::default(), [16, 8]);
            assert!(old.bgra[2] > 100);
            assert!(!r.try_upload_layer_texture(0, w, h, &[0; 4]));
            assert!(r.cpu_layer_textures[0].is_none() && !r.layer_use_texture(0));
            r.set_layer_use_texture(0, true);
            let black = paired(r, &scene, &SliceWarpInput::default(), [16, 8]);
            assert!(black.bgra.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
        }
        r.clear_layer_texture(0);
    });
}

fn lit_bgr(frame: &RenderedFrame, [x, y]: [u32; 2]) -> [bool; 3] {
    let offset = ((y * frame.width + x) * 4) as usize;
    std::array::from_fn(|i| frame.bgra[offset + i] > 128)
}

#[test]
fn zoom_is_bounded_and_zero_depth_needs_no_spatial_pass() {
    assert_eq!(FxKind::Zoom as u8, 20);
    assert_eq!(FxKind::ToneMap as usize, RACK_CAPACITY);
    let mut scene = StageCompositeParams::default();
    let rack = &mut scene.fx.rack;
    for (depth, modulation) in [(0., 0.), (4., -0.5), (2., f32::NAN)] {
        assert!(!rack.push(20, depth, 1., modulation, MODES[0]));
    }
    assert!(rack.is_empty());
    push(rack, 0, 0.7, 1., MODES[0]);
    assert!(rack.push(20, 4., 1., -0.25, MODES[0]));
    assert_eq!(rack.as_slice()[1].value, 0.5);
    let plan = plan::Plan::new(&scene);
    assert_eq!(
        plan.passes(plan.master.clone()).collect::<Vec<_>>(),
        [0..1, 1..3]
    );
    let mut rack = FxRack::default();
    assert!(rack.push(20, 4., 1., 0.25, MODES[0]));
    assert_eq!(rack.as_slice()[0].value, 1.);
}

#[test]
fn zoom_scales_about_the_center_with_alpha_at_every_scope() {
    with_renderer(|r| {
        let size = [96, 48];
        let warp = SliceWarpInput::default();
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.layers[1].active = true;
        // The foreground is red everywhere, only its alpha defines the shape.
        let pixels: Vec<_> = (0..96 * 48)
            .flat_map(|i| {
                let inside = (36..60).contains(&(i % 96)) && (18..30).contains(&(i / 96));
                [0, 0, 255, if inside { 255 } else { 0 }]
            })
            .collect();
        assert!(r.try_upload_layer_texture(0, 1, 1, &[255, 0, 0, 255]));
        assert!(r.try_upload_layer_texture(1, 96, 48, &pixels));
        let dry = paired(r, &scene, &warp, size);
        let blue = [true, false, false];
        let red = [false, false, true];
        for scope in 0..3 {
            let mut render = |mix| {
                let mut wet = scene;
                let rack = match scope {
                    0 => &mut wet.layers[1].clip_fx,
                    1 => &mut wet.layers[1].fx.rack,
                    _ => &mut wet.fx.rack,
                };
                push(rack, 20, 4., mix, MODES[0]);
                paired(r, &wet, &warp, size)
            };
            let full = render(1.);
            let half = render(0.5);
            assert_eq!(lit_bgr(&full, [48, 24]), red);
            for pos in [[27, 24], [68, 24], [48, 14], [48, 33]] {
                assert_eq!(lit_bgr(&dry, pos), blue);
                assert_eq!(lit_bgr(&full, pos), red);
                assert_eq!(lit_bgr(&half, pos), [true, false, true]);
            }
            for pos in [[21, 24], [74, 24], [48, 9], [48, 38]] {
                assert_eq!(lit_bgr(&full, pos), blue);
            }
        }
        r.clear_layer_texture(0);
        r.clear_layer_texture(1);
    });
}

#[test]
fn media_gain_matches_software_and_is_applied_once_before_clip_fx() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        assert_eq!(scene.layers[0].media_gain_pct, 100);
        let mut sample = |px: [u8; 4], gain, negative| {
            scene.layers[0].media_gain_pct = gain;
            scene.layers[0].clip_fx = FxRack::default();
            if negative {
                push(&mut scene.layers[0].clip_fx, 15, 4., 1., MODES[0]);
            }
            assert!(r.try_upload_layer_texture(0, 1, 1, &px));
            let frame = paired(r, &scene, &SliceWarpInput::default(), [32, 16]);
            let i = (8 * 32 + 16) * 4;
            [frame.bgra[i], frame.bgra[i + 1], frame.bgra[i + 2]]
        };
        let original = [34, 51, 85, 255];
        let dry = sample(original, 100, false);
        let wet = sample(original, 150, false);
        assert!(wet[2] > dry[2]);
        assert!(sample(original, 70, false)[2] < dry[2]);
        assert_eq!(sample(original, u16::MAX, false), dry);
        // Peak 85/255 at 150% gives a 9/7 multiplier on all channels.
        for negative in [false, true] {
            let expected = sample([44, 66, 109, 255], 100, negative);
            let observed = sample(original, 150, negative);
            for i in 0..3 {
                assert!(observed[i].abs_diff(expected[i]) <= 2);
            }
        }
        for pixel in [[0, 0, 0, 255], [63, 171, 255, 255], [45, 67, 89, 0]] {
            assert_eq!(sample(pixel, 100, false), sample(pixel, 180, false));
        }
        r.clear_layer_texture(0);
    });
}

#[test]
fn media_fit_fill_and_stretch_use_upload_aspect_before_and_after_fx() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        let warp = SliceWarpInput::default();
        let size = [96, 48];
        scene.layers[0].active = true;
        scene.layers[1].active = true;
        assert_eq!(scene.layers[1].fit_mode, 2);
        assert!(r.try_upload_layer_texture(0, 1, 1, &[255, 0, 0, 255]));
        let blue = [true, false, false];
        for (w, h) in [(128, 32), (24, 48)] {
            // Red outer bands on the long axis; green center over a blue base.
            let wide = w > h;
            let pixels: Vec<_> = (0..w * h)
                .flat_map(|n| {
                    let p = if wide { n % w } else { n / w };
                    let len = w.max(h);
                    if p < len / 5 || p >= len - len / 5 {
                        [0, 0, 255, 255]
                    } else {
                        [0, 255, 0, 255]
                    }
                })
                .collect();
            assert!(r.try_upload_layer_texture(1, w, h, &pixels));
            let (ends, margins) = if wide {
                ([[8, 24], [87, 24]], [[48, 4], [48, 43]])
            } else {
                ([[48, 4], [48, 43]], [[8, 24], [87, 24]])
            };
            for negative in [false, true] {
                scene.layers[1].clip_fx = FxRack::default();
                if negative {
                    push(&mut scene.layers[1].clip_fx, 15, 4., 1., MODES[0]);
                }
                let red = [negative, negative, !negative];
                let green = [negative, !negative, negative];
                let mut render = |mode| {
                    scene.layers[1].fit_mode = mode;
                    paired(r, &scene, &warp, size)
                };
                let stretch = render(2);
                assert!(render(u8::MAX) == stretch);
                let fit = render(1);
                let fill = render(0);
                for p in ends {
                    assert_eq!(lit_bgr(&stretch, p), red);
                    assert_eq!(lit_bgr(&fit, p), red);
                    assert_eq!(lit_bgr(&fill, p), green);
                }
                for p in margins {
                    assert_eq!(lit_bgr(&stretch, p), green);
                    assert_eq!(lit_bgr(&fit, p), blue);
                    assert_eq!(lit_bgr(&fill, p), green);
                }
                assert_eq!(lit_bgr(&fit, [48, 24]), green);
            }
        }
        r.clear_layer_texture(0);
        r.clear_layer_texture(1);
    });
}

#[test]
fn media_fit_follows_layer_transform_and_cue_without_leaking_to_program_or_generators() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        let warp = SliceWarpInput::default();
        let size = [96, 48];
        scene.layers[0].active = true;
        scene.layers[1] = LayerRenderInput {
            active: true,
            fit_mode: 1,
            shader: StarterShader::TestBars,
            ..Default::default()
        };
        let blue = [true, false, false];
        let green = [false, true, false];
        let red = [false, false, true];
        assert!(r.try_upload_layer_texture(0, 1, 1, &[255, 0, 0, 255]));
        assert!(r.try_upload_layer_texture(1, 16, 4, &[0, 255, 0, 255].repeat(64)));
        assert!(r.upload_cue_texture(4, 8, &[0, 0, 255, 255].repeat(32)));
        for ordered in [false, true] {
            if ordered {
                push(&mut scene.layers[1].fx.rack, 15, 4., 1., MODES[0]);
                push(&mut scene.layers[1].clip_fx, 15, 4., 1., MODES[0]);
            }
            let program = paired(r, &scene, &warp, size);
            assert_eq!(lit_bgr(&program, [8, 24]), green);
            assert_eq!(lit_bgr(&program, [48, 4]), blue);
            let cue = r.render_cue(&scene, &warp, 1, true, size).unwrap();
            let gpu = r.gpu.take();
            let cpu_cue = r.render_cue(&scene, &warp, 1, true, size);
            r.gpu = gpu;
            for frame in [cue, cpu_cue.unwrap()] {
                assert_eq!(lit_bgr(&frame, [8, 24]), blue);
                assert_eq!(lit_bgr(&frame, [48, 4]), red);
            }
            assert!(paired(r, &scene, &warp, size) == program);
        }
        scene.layers[1].scale = 0.5;
        scene.layers[1].offset_x = 0.125;
        scene.layers[1].rotation_rad = std::f32::consts::FRAC_PI_2;
        let moved = paired(r, &scene, &warp, size);
        // The 96x24 rectangle is now 12x48, centered at (60, 24).
        for x in [50, 69] {
            assert_eq!(lit_bgr(&moved, [x, 24]), blue);
        }
        for y in [4, 24, 43] {
            assert_eq!(lit_bgr(&moved, [60, y]), green);
        }
        r.set_layer_use_texture(1, false);
        let generator = paired(r, &scene, &warp, size);
        for mode in [0, 2] {
            scene.layers[1].fit_mode = mode;
            assert!(paired(r, &scene, &warp, size) == generator);
        }
        r.clear_cue_texture();
        r.clear_layer_texture(0);
        r.clear_layer_texture(1);
    });
}

#[test]
fn realtime_failure_never_runs_software_or_keeps_the_cue_bound() {
    with_renderer(|r| {
        let warp = SliceWarpInput::default();
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        push(&mut scene.layers[0].clip_fx, 15, 4., 1., MODES[0]);
        let size = [96, 54];
        assert!(r.try_upload_layer_texture(0, 1, 1, &[30, 40, 230, 255]));
        assert!(r.upload_cue_texture(1, 1, &[250, 80, 0, 255]));
        let program = paired(r, &scene, &warp, size);
        let failed = r.with_cue::<RenderedFrame>(Some((0, true)), |_, _| None);
        assert!(failed.is_none());
        assert!(paired(r, &scene, &warp, size) == program);
        if r.is_gpu_accelerated() {
            let cue = r
                .try_render_realtime(&scene, &warp, size, Some((0, true)))
                .unwrap();
            assert!(cue != program);
            assert!(r.try_render_realtime(&scene, &warp, size, None).unwrap() == program);
            assert!(r.gpu.as_ref().unwrap().targets.contains_key(&(96, 54)));
            r.release_target(size);
            assert!(!r.gpu.as_ref().unwrap().targets.contains_key(&(96, 54)));
        }
        let gpu = r.gpu.take();
        let strict = r.try_render_realtime(&scene, &warp, size, None);
        let legacy = r.render_composite_with_warp(&scene, &warp, size[0], size[1]);
        r.gpu = gpu;
        assert!(strict.is_none());
        assert_eq!(legacy.bgra.len(), 96 * 54 * 4);
        assert!(legacy.bgra.iter().any(|&v| v > 0 && v < 255));
        r.clear_cue_texture();
        r.clear_layer_texture(0);
    });
}

#[test]
fn sweep_moves_across_a_plain_fill_and_scan_lines_move_without_a_flash() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        assert!(r.try_upload_layer_texture(0, 1, 1, &[96, 96, 96, 255]));
        let mut render = |id, phase| {
            scene.beat_phase = phase;
            scene.fx.rack = FxRack::default();
            push(&mut scene.fx.rack, id, 4., 1., MODES[0]);
            paired(r, &scene, &SliceWarpInput::default(), [96, 96])
        };
        for (phase, side) in [(0.375, 0), (0.625, 1)] {
            let beam = render(21, phase);
            let mut light = [0u32; 2];
            for (i, p) in beam.bgra.as_chunks::<4>().0.iter().enumerate() {
                light[i % 96 / 48] += u32::from(p[1]);
            }
            assert!(light[side] > light[1 - side] + 3 * 48 * 96);
        }
        let a = render(24, 0.);
        let b = render(24, 0.5);
        let (mut lo, mut hi, mut total) = (0, 0, 0);
        const ROW: usize = 96 * 4;
        let previous = a.bgra.as_chunks::<ROW>().0;
        for (p, q) in previous.iter().zip(b.bgra.as_chunks::<ROW>().0) {
            let delta = i32::from(p[1]) - i32::from(q[1]);
            lo = lo.min(delta);
            hi = hi.max(delta);
            total += delta;
        }
        assert!(lo < -8 && hi > 8 && total.abs() < 96 * 2);
        r.clear_layer_texture(0);
    });
}

#[test]
fn print_filters_share_one_pass_and_never_occupy_a_slot_at_zero() {
    let mut scene = StageCompositeParams::default();
    let rack = &mut scene.fx.performance;
    for (id, kind) in [
        (25, FxKind::SilverPrint),
        (26, FxKind::HeatMap),
        (27, FxKind::Halftone),
    ] {
        assert_eq!(kind as u8, id);
        assert!(!rack.push(id, 0., 1., 0.3, MODES[0]));
        assert!(!rack.push(id, 4., 1., -0.5, MODES[0]));
        assert!(rack.push(id, 4., 0.35, -0.25, MODES[0]));
        let op = rack.as_slice().last().unwrap();
        assert_eq!(op.kind, kind);
        assert_eq!((op.value, op.mix), (0.5, 0.35));
    }
    assert_eq!(FxKind::ToneMap as u8, 28);
    let plan = plan::Plan::new(&scene);
    assert_eq!(plan.ops[0].kind, FxKind::ToneMap);
    let mut passes = plan.passes(plan.master.clone());
    assert_eq!(passes.next(), Some(0..4));
    assert_eq!(passes.next(), None);
}

#[test]
fn print_filters_have_distinct_textures_and_a_continuous_pad_fade() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        let warp = SliceWarpInput::default();
        let size = [96, 96];
        // Overscan so the layer's feathered border cannot skew the grain range.
        scene.layers[0].scale = 1.1;
        assert!(r.try_upload_layer_texture(0, 1, 1, &[28, 75, 174, 255]));
        let dry = paired(r, &scene, &warp, size);
        assert!(
            dry.bgra.as_chunks::<4>().0.iter().all(|p| p == &dry.bgra[..4]),
            "grain measurement requires a flat source, including the corners"
        );
        let mut draw = |kind, depth, phase| {
            scene.fx.performance = FxRack::default();
            scene.beat_phase = phase;
            scene.time_sec = phase * 8.;
            push(&mut scene.fx.performance, kind, depth, 1., MODES[0]);
            paired(r, &scene, &warp, size)
        };
        for kind in 25..=27 {
            let full = draw(kind, 4., 0.);
            let half = draw(kind, 2., 0.);
            let later = draw(kind, 4., 0.5);
            let mut diff = 0u64;
            for ((&a, &b), &h) in dry.bgra.iter().zip(&full.bgra).zip(&half.bgra) {
                diff += u64::from(a.abs_diff(b));
                assert!(
                    (i32::from(h) * 2 - i32::from(a) - i32::from(b)).abs() <= 5,
                    "{kind}: {a} {h} {b}"
                );
            }
            assert!(diff > 10 * 96 * 96 * 3, "{kind}: no visible hit");
            if kind == 26 {
                // A moving band changes individual pixels but not the wall's mean light.
                let sum = |f: &RenderedFrame| f.bgra.iter().map(|&c| i64::from(c)).sum::<i64>();
                assert!((sum(&full) - sum(&later)).abs() < 96 * 96);
                assert!(
                    full.bgra
                        .iter()
                        .zip(&later.bgra)
                        .any(|(&a, &b)| a.abs_diff(b) > 8)
                );
            } else {
                assert_eq!(full.bgra, later.bgra, "grain and dots must not crawl");
                let green = full.bgra.as_chunks::<4>().0.iter().map(|p| p[1]);
                let span = green.clone().max().unwrap() - green.min().unwrap();
                if kind == 25 {
                    assert!((2..=12).contains(&span), "grain span: {span}");
                    let pixels = full.bgra.as_chunks::<4>().0;
                    assert!(pixels.iter().all(|p| p[0].abs_diff(p[2]) < 24));
                } else {
                    assert!(span > 155, "print span: {span}");
                    assert!(
                        full.bgra.as_chunks::<4>().0.iter().any(|p| (40..180).contains(&p[1])),
                        "no antialiased dot edges"
                    );
                }
            }
        }
        // At native scale the first pixel centre is inside the stage's
        // 0.008-wide feather. Silver must preserve that falloff and leave
        // the entire flat interior's screen-space grain unchanged.
        let flat = draw(25, 4., 0.);
        scene.layers[0].scale = 1.;
        let edged = paired(r, &scene, &warp, size);
        for (i, (a, b)) in flat
            .bgra
            .as_chunks::<4>().0.iter()
            .zip(edged.bgra.as_chunks::<4>().0)
            .enumerate()
        {
            match (i % 96, i / 96) {
                (0 | 95, 0 | 95) => {
                    assert!(a[1].saturating_sub(b[1]) > 35, "corner {i} lost feather")
                }
                (1..=94, 1..=94) => assert_eq!(a, b, "interior grain drift at {i}"),
                _ => assert!(a[1] > b[1], "edge {i} lost feather"),
            }
        }
        assert!(r.try_upload_layer_texture(0, 1, 1, &[0, 0, 0, 255]));
        scene.fx.performance = FxRack::default();
        for id in 25..=27 {
            push(&mut scene.fx.rack, id, 4., 1., MODES[0]);
        }
        let black = paired(r, &scene, &warp, size);
        assert!(black.bgra.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
        r.clear_layer_texture(0);
    });
}

#[test]
fn duotone_splits_neutral_values_and_lens_magnifies_the_alpha_mask() {
    with_renderer(|r| {
        let mut scene = StageCompositeParams::default();
        let warp = SliceWarpInput::default();
        scene.layers[0].active = true;
        assert!(r.try_upload_layer_texture(0, 2, 1, &[20, 20, 20, 255, 153, 153, 153, 255]));
        push(&mut scene.fx.rack, 22, 4., 1., MODES[0]);
        let frame = paired(r, &scene, &warp, [96, 96]);
        let mut pixels = frame.bgra.as_chunks::<4>().0.iter();
        let dark = pixels.next().unwrap();
        let light = pixels.next_back().unwrap();
        assert!(dark[0] > dark[2] && light[2] > light[0]);

        scene.fx.rack = FxRack::default();
        scene.layers[1].active = true;
        let mask: Vec<_> = (0..96 * 96)
            .flat_map(|i| {
                let alpha = if (40..56).contains(&(i % 96)) { 255 } else { 0 };
                [0, 0, 255, alpha]
            })
            .collect();
        assert!(r.try_upload_layer_texture(0, 1, 1, &[255, 0, 0, 255]));
        assert!(r.try_upload_layer_texture(1, 96, 96, &mask));
        let dry = paired(r, &scene, &warp, [96, 96]);
        push(&mut scene.layers[1].clip_fx, 23, 4., 1., MODES[0]);
        let wet = paired(r, &scene, &warp, [96, 96]);
        assert_eq!(lit_bgr(&dry, [38, 48]), [true, false, false]);
        assert_eq!(lit_bgr(&wet, [38, 48]), [false, false, true]);
        assert_eq!(lit_bgr(&wet, [38, 0]), [true, false, false]);
        r.clear_layer_texture(0);
        r.clear_layer_texture(1);
    });
}
