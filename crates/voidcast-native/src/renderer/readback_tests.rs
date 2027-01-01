//! Cross-check current-frame GPU scheduling and exact box-monitor pixels.
use super::tests::with_renderer;
use super::*;

fn compare_box(frame: &RenderedFrame, monitor: &RenderedFrame, n: u32) {
    assert_eq!(
        (frame.width, frame.height),
        (n * monitor.width, n * monitor.height)
    );
    for y in 0..monitor.height {
        for x in 0..monitor.width {
            let mut sum = [n * n / 2; 4];
            for dy in 0..n {
                for dx in 0..n {
                    let pos = ((y * n + dy) * frame.width + x * n + dx) as usize * 4;
                    for (total, sample) in sum.iter_mut().zip(&frame.bgra[pos..pos + 4]) {
                        *total += u32::from(*sample);
                    }
                }
            }
            let pos = (y * monitor.width + x) as usize * 4;
            assert_eq!(
                &monitor.bgra[pos..pos + 4],
                &sum.map(|v| (v / (n * n)) as u8)
            );
        }
    }
}

// Exact production rounding, not an epsilon comparison and not premultiplied
// interpolation of the unprojected scene.
fn reference_take(mut a: RenderedFrame, b: &RenderedFrame, mix: u16) -> RenderedFrame {
    assert_eq!((a.width, a.height), (b.width, b.height));
    assert_eq!(a.bgra.len(), b.bgra.len());
    for (dst, &src) in a.bgra.iter_mut().zip(&b.bgra) {
        *dst = ((u16::from(*dst) * (256 - mix) + u16::from(src) * mix + 128) >> 8) as u8;
    }
    a
}

#[test]
fn gpu_take_matches_both_projected_displays_and_reuses_attachments() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        let cue = Some((0, true));
        let pattern = |seed: u32| -> Vec<u8> {
            (0u32..132 * 76)
                .flat_map(|i| {
                    [
                        (19 * i + seed) as u8,
                        (i / 15 + seed) as u8,
                        (i / 53 + seed) as u8,
                        255,
                    ]
                })
                .collect()
        };
        assert!(r.try_upload_layer_texture(0, 132, 76, &pattern(0)));
        assert!(r.upload_cue_texture(132, 76, &pattern(173)));
        // Includes unaligned widths, portrait, direct, fused master,
        // projected master, layer scratch and a no-monitor render.
        for (size, factor, warped) in [
            ([132, 76], 2, false),
            ([76, 132], 4, true),
            ([131, 71], 0, false),
        ] {
            let warp = SliceWarpInput {
                enabled: warped,
                edge_blend: [0.2, 0.1, 0., 0.],
                ..Default::default()
            };
            let preview = if factor == 0 {
                None
            } else {
                Some(size.map(|v| v / factor))
            };
            let mut incoming = scene;
            if factor != 2 {
                incoming.fx.punch_zoom = 0.38;
                incoming.layers[0].fx.punch_zoom = 0.49;
                incoming.master_opacity = 0.72;
            }
            let a = r.try_render_realtime(&scene, &warp, size, None).unwrap();
            let b = r.try_render_realtime(&incoming, &warp, size, cue).unwrap();
            assert!(a != b);
            let mut held = None;
            for mix in [0, 1, 87, 127, 128, 129, 255, 256, 97, 0] {
                let (pgm, reduced, mixed) = r
                    .try_render_realtime_take(&scene, &incoming, &warp, size, cue, mix, preview)
                    .unwrap();
                assert!(mixed);
                assert!(
                    pgm == reference_take(a.clone(), &b, mix),
                    "TAKE mismatch {size:?}, weight {mix}"
                );
                if factor != 0 {
                    compare_box(&b, &reduced.unwrap(), factor)
                } else {
                    assert!(reduced.is_none());
                }
                let slot = &r.gpu.as_ref().unwrap().targets[&(size[0], size[1])];
                assert!(slot.secondary_staging.is_none());
                let current = &slot.take.as_ref().unwrap().mixed;
                assert_eq!(&*held.get_or_insert_with(|| current.clone()), current);
            }
            drop(held);
            assert!(r.try_render_realtime(&scene, &warp, size, None).unwrap() == a);
            assert!(
                r.gpu.as_ref().unwrap().targets[&(size[0], size[1])]
                    .take
                    .is_none()
            );
            r.release_target(size);
        }
        r.clear_cue_texture();
        r.clear_layer_texture(0);
    });
}

#[test]
fn gpu_take_monitored_reduces_the_rounded_result_without_replacing_the_cue() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let size = [132, 76];
        let half = Some([66, 38]);
        let quarter = Some([33, 19]);
        let warp = SliceWarpInput {
            enabled: true,
            edge_blend: [0.2, 0.1, 0., 0.],
            ..Default::default()
        };
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.fx.punch_zoom = 0.37;
        let mut candidate = scene;
        candidate.master_opacity = 0.83;
        candidate.layers[0].fx.bloom_intensity = 0.4;
        let cue = Some((0, true));
        let pixels = |seed: u32| -> Vec<u8> {
            (0u32..132 * 76)
                .flat_map(|i| {
                    [
                        (i * 31 + seed) as u8,
                        (i / 19 + seed) as u8,
                        (i * 89 + seed) as u8,
                        255,
                    ]
                })
                .collect()
        };
        assert!(r.try_upload_layer_texture(0, 132, 76, &pixels(0)));
        assert!(r.upload_cue_texture(132, 76, &pixels(147)));
        let a = r.try_render_realtime(&scene, &warp, size, None).unwrap();
        let b = r.try_render_realtime(&candidate, &warp, size, cue).unwrap();
        assert!(a != b);
        let mut held = None;
        for (preview, monitor, mix) in [
            (quarter, quarter, 0),
            (quarter, quarter, 121),
            (half, quarter, 128),
            (quarter, half, 129),
            (None, half, 255),
            (half, None, 127),
            (quarter, Some([32, 19]), 42),
            (quarter, Some([0, 0]), 109),
            (None, quarter, 256),
        ] {
            let (full, incoming, mixed, ok) = r
                .try_render_realtime_take_monitored(
                    &scene, &candidate, &warp, size, cue, mix, preview, monitor,
                )
                .unwrap();
            assert!(ok && full == reference_take(a.clone(), &b, mix));
            assert_eq!(incoming.is_some(), preview.is_some());
            if let Some(frame) = incoming {
                let grid = preview.unwrap();
                assert_eq!([frame.width, frame.height], grid);
                compare_box(&b, &frame, size[0] / grid[0]);
            }
            let expected = monitor.filter(|grid| Some(*grid) == half || Some(*grid) == quarter);
            assert_eq!(mixed.is_some(), expected.is_some());
            if let Some(frame) = mixed {
                let grid = expected.unwrap();
                assert_eq!([frame.width, frame.height], grid);
                compare_box(&full, &frame, size[0] / grid[0]);
            }
            let slot = &r.gpu.as_ref().unwrap().targets[&(size[0], size[1])];
            let pair = slot.take.as_ref().unwrap();
            assert!(slot.secondary_staging.is_none());
            assert_eq!(pair.desk.is_some(), expected.is_some());
            assert_eq!(
                &*held.get_or_insert_with(|| pair.mixed.clone()),
                &pair.mixed
            );
        }
        drop(held);
        r.clear_cue_texture();
        let (out, incoming, mixed, ok) = r
            .try_render_realtime_take_monitored(
                &scene, &candidate, &warp, size, cue, 192, quarter, quarter,
            )
            .unwrap();
        assert!(!ok && out == a && incoming.is_none() && mixed.is_none());
        r.clear_layer_texture(0);
        r.release_target(size);
    });
}

#[test]
fn gpu_take_rebinds_changed_cues_without_reallocating_or_leaking_into_program() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let size = [132, 76];
        let warp = SliceWarpInput::default();
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.layers[0].fx.punch_zoom = 0.25;
        scene.fx.bloom_intensity = 0.36;
        let cue = Some((0, true));
        assert!(r.try_upload_layer_texture(0, 1, 1, &[12, 26, 192, 255]));
        let blue = [220, 26, 11, 255];
        let green = [12, 184, 11, 255];
        let a = r.try_render_realtime(&scene, &warp, size, None).unwrap();
        assert!(r.upload_cue_texture(1, 1, &blue));
        let b = r.try_render_realtime(&scene, &warp, size, cue).unwrap();
        assert!(r.upload_cue_texture(1, 1, &green));
        let c = r.try_render_realtime(&scene, &warp, size, cue).unwrap();
        assert!(b != c && a != b && a != c);
        let mut held = None;
        for (pixels, source, proxy) in [
            (blue, &b, Some([66, 38])),
            (green, &c, None),
            (blue, &b, Some([33, 19])),
        ] {
            assert!(r.upload_cue_texture(1, 1, &pixels));
            let (out, small, mixed) = r
                .try_render_realtime_take(&scene, &scene, &warp, size, cue, 123, proxy)
                .unwrap();
            assert!(mixed && out == reference_take(a.clone(), source, 123));
            assert_eq!(small.is_some(), proxy.is_some());
            if let Some(small) = small {
                compare_box(source, &small, size[0] / small.width);
            }
            let slot = &r.gpu.as_ref().unwrap().targets[&(size[0], size[1])];
            let current = &slot.take.as_ref().unwrap().mixed;
            assert_eq!(&*held.get_or_insert_with(|| current.clone()), current);
        }
        drop(held);
        let (normal, full) = r.try_render_realtime_pair(&scene, &scene, &warp, size, size, cue);
        assert!(normal == Some(a) && full == Some(b));
        let slot = &r.gpu.as_ref().unwrap().targets[&(size[0], size[1])];
        assert!(slot.take.is_none() && slot.secondary_staging.is_some());
        r.clear_cue_texture();
        r.clear_layer_texture(0);
    });
}

#[test]
fn gpu_take_rejects_unsupported_sizes_and_preserves_program_on_cue_loss() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        let mut incoming = scene;
        incoming.layers[0].shader = StarterShader::TestBars;
        let size = [96, 56];
        let warp = SliceWarpInput::default();
        assert!(r.try_upload_layer_texture(0, 1, 1, &[199, 8, 171, 255]));
        let a = r.try_render_realtime(&scene, &warp, size, None).unwrap();
        let b = r
            .try_render_realtime(&incoming, &warp, size, Some((0, false)))
            .unwrap();
        assert!(a != b);
        for (weight, grid, proxy) in [
            (257, size, None),
            (16, [0, 1], None),
            (24, size, Some([72, 56])),
            (222, [u32::MAX, u32::MAX], None),
        ] {
            assert!(
                r.try_render_realtime_take(&scene, &incoming, &warp, grid, None, weight, proxy)
                    .is_none()
            );
        }
        let (blended, view, ok) = r
            .try_render_realtime_take(
                &scene,
                &incoming,
                &warp,
                size,
                Some((0, false)),
                123,
                Some([24, 14]),
            )
            .unwrap();
        assert!(ok && blended == reference_take(a.clone(), &b, 123));
        compare_box(&b, &view.unwrap(), 4);
        r.clear_cue_texture();
        for cue in [Some((0, true)), Some((5, false))] {
            let (dry, view, ok) = r
                .try_render_realtime_take(&scene, &incoming, &warp, size, cue, 255, Some([24, 14]))
                .unwrap();
            assert!(!ok && view.is_none() && dry == a);
        }
        assert!(r.layer_use_texture(0));
        assert!(r.try_render_realtime(&scene, &warp, size, None).unwrap() == a);
        r.clear_layer_texture(0);
    });
}

#[test]
fn gpu_take_accounts_for_two_extra_displays_and_padded_monitor_before_allocating() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let gpu = r.gpu.as_mut().unwrap();
        let base = plan::Plan::new(&StageCompositeParams::default());
        let mut layers = StageCompositeParams::default();
        for layer in &mut layers.layers {
            layer.active = true;
            layer.fx.punch_zoom = 0.4;
        }
        let five = plan::Plan::new(&layers);
        layers.layers[3].active = false;
        let four = plan::Plan::new(&layers);
        let count = gpu.targets.len();
        for size in [[3840, 2160], [4096, 2160], [2160, 4096]] {
            let quarter = Some(size.map(|v| v / 4));
            assert!(!gpu.prepare_take(size, &base, &five, false, quarter, &mut None));
            assert!(!gpu.prepare_take(size, &five, &base, false, None, &mut None));
            assert_eq!(gpu.targets.len(), count);
        }
        assert!(gpu.prepare_take(
            [3840, 2160],
            &base,
            &four,
            false,
            Some([1920, 1080]),
            &mut None
        ));
        assert!(gpu.prepare_take(
            [4096, 2160],
            &base,
            &four,
            false,
            Some([1024, 540]),
            &mut None
        ));
        assert!(!gpu.prepare_take(
            [4096, 2160],
            &base,
            &four,
            false,
            Some([2048, 1080]),
            &mut None
        ));
        // A DCI four-HDR pair fits two quarter-size proxies, not a
        // quarter-size candidate plus a half-size desk. Drop only the desk.
        let quarter = Some([1024, 540]);
        let mut monitor = quarter;
        assert!(gpu.prepare_take([4096, 2160], &base, &four, false, quarter, &mut monitor));
        assert_eq!(monitor, quarter);
        monitor = Some([2048, 1080]);
        assert!(gpu.prepare_take([4096, 2160], &base, &four, false, quarter, &mut monitor));
        assert_eq!(monitor, None);
    });
}

#[test]
#[ignore = "Release only, hardware GPU: compares complete reference blend and one full-size readback"]
fn gpu_take_release_timing() {
    with_renderer(|r| {
        assert!(r.supports_gpu_size(3840, 2160));
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.fx.punch_zoom = 0.72;
        scene.fx.bloom_intensity = 0.4;
        let warp = SliceWarpInput::default();
        let cue = Some((0, true));
        assert!(r.try_upload_layer_texture(0, 1, 1, &[134, 85, 213, 255]));
        assert!(r.upload_cue_texture(1, 1, &[50, 240, 55, 255]));
        let size = [3840, 2160];
        let monitor = size.map(|v| v / 4);
        for path in ["paired+cpu", "take+proxy", "take+both", "take-hidden"] {
            let mut calls = [0.; 120];
            let mut attachment = None;
            let mut first_ms = 0.;
            for i in 0..128 {
                scene.time_sec = i as f32 / 60.;
                let mix = 1 + ((i * 73) % 255) as u16;
                let begin = std::time::Instant::now();
                let (frame, preview, desk) = if path == "paired+cpu" {
                    let (a, b) = r.try_render_realtime_pair(&scene, &scene, &warp, size, size, cue);
                    (
                        reference_take(a.unwrap(), b.as_ref().unwrap(), mix),
                        b,
                        None,
                    )
                } else if path == "take+both" {
                    let (frame, preview, desk, ok) = r
                        .try_render_realtime_take_monitored(
                            &scene,
                            &scene,
                            &warp,
                            size,
                            cue,
                            mix,
                            Some(monitor),
                            Some(monitor),
                        )
                        .unwrap();
                    assert!(ok && preview.is_some() && desk.is_some());
                    (frame, preview, desk)
                } else {
                    let proxy = (path == "take+proxy").then_some(monitor);
                    let (frame, preview, ok) = r
                        .try_render_realtime_take(&scene, &scene, &warp, size, cue, mix, proxy)
                        .unwrap();
                    assert!(ok && preview.is_some() == proxy.is_some());
                    (frame, preview, None)
                };
                let elapsed = begin.elapsed().as_secs_f64() * 1000.;
                if i == 0 {
                    first_ms = elapsed;
                }
                if i >= 8 {
                    calls[i - 8] = elapsed;
                }
                assert_eq!(frame.bgra.len(), 3840 * 2160 * 4);
                std::hint::black_box((&frame, &preview, &desk));
                if path != "paired+cpu" {
                    let slot = &r.gpu.as_ref().unwrap().targets[&(size[0], size[1])];
                    let current = &slot.take.as_ref().unwrap().mixed;
                    assert_eq!(&*attachment.get_or_insert_with(|| current.clone()), current);
                    assert!(slot.secondary_staging.is_none());
                }
            }
            calls.sort_by(f64::total_cmp);
            eprintln!(
                "{} {} UHD {path} first={first_ms:.3} p50={:.3} p95={:.3} p99={:.3} ms",
                r.adapter_name(),
                r.backend_name(),
                calls[59],
                calls[113],
                calls[118]
            );
            drop(attachment);
            r.release_target(size);
        }
        r.clear_cue_texture();
        r.clear_layer_texture(0);
    });
}

#[test]
fn dci_monitor_factor_requires_an_exact_in_budget_reduction() {
    use super::readback::monitor_factor;
    for size in [[4096, 2160], [2160, 4096], [8192, 1080], [3840, 2160]] {
        for factor in [2, 4] {
            assert_eq!(monitor_factor(size, size.map(|v| v / factor)), Some(factor));
        }
    }
    assert_eq!(monitor_factor([4096, 2162], [2048, 1081]), None);
    assert_eq!(monitor_factor([4095, 2160], [2048, 1080]), None);
    assert_eq!(monitor_factor([4096, 2160], [1024, 1080]), None);
    assert_eq!(monitor_factor([3840, 2160], [1280, 720]), None);
    assert_eq!(monitor_factor([0, 0], [0, 0]), None);
    assert_eq!(monitor_factor([u32::MAX; 2], [u32::MAX; 2]), None);
}

#[test]
fn dci_proxy_yields_to_program_before_allocating() {
    with_renderer(|renderer| {
        let Some(gpu) = &mut renderer.gpu else { return };
        let scene = StageCompositeParams::default();
        let warp = SliceWarpInput::default();
        let mut heavy = scene;
        for layer in &mut heavy.layers {
            layer.active = true;
            layer.fx.punch_zoom = 0.4;
        }
        let full = [4096, 2160];
        let mut monitor = Some([2048, 1080]);
        assert!(gpu.prepare_targets(&scene, &warp, full, None, &mut monitor));
        assert_eq!(monitor, Some([2048, 1080]));
        assert!(gpu.prepare_targets(&heavy, &warp, full, None, &mut monitor));
        assert_eq!(monitor, None);
        monitor = Some([1024, 540]);
        assert!(gpu.prepare_targets(
            &heavy,
            &warp,
            full,
            Some((&heavy, [512, 270])),
            &mut monitor,
        ));
        assert_eq!(monitor, Some([1024, 540]));
        assert!(!gpu.prepare_targets(&heavy, &warp, full, Some((&heavy, full)), &mut monitor,));
        assert_eq!(monitor, None);
    });
}

#[test]
fn same_tick_pair_preserves_cue_isolation_and_exact_program_monitor() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let size = [132, 76]; // row padding in Program, Preview and monitor
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.fx.punch_zoom = 0.41;
        scene.fx.bloom_intensity = 0.26;
        scene.master_opacity = 0.83;
        let mut queued = scene;
        queued.fx.rgb_shift_enabled = true;
        queued.fx.rgb_shift_px = 4.;
        queued.layers[0].fx.punch_zoom = 0.22;
        let pixels: Vec<u8> = (0..size[0] * size[1])
            .flat_map(|i| [i as u8, (i / 19) as u8, (i / 127) as u8, 255])
            .collect();
        assert!(r.try_upload_layer_texture(0, size[0], size[1], &pixels));
        assert!(r.upload_cue_texture(1, 1, &[40, 200, 230, 255]));
        let cue = Some((0, true));

        for (n, preview_size) in [(2, size), (4, [33, 19]), (2, [128, 64])] {
            let warp = SliceWarpInput {
                enabled: n == 4,
                edge_blend: [0.2, 0.1, 0., 0.],
                ..Default::default()
            };
            let a = r.try_render_realtime(&scene, &warp, size, None).unwrap();
            let b = r
                .try_render_realtime(&queued, &warp, preview_size, cue)
                .unwrap();
            let (program, preview, monitor) = r.try_render_realtime_monitored(
                &scene,
                &warp,
                size,
                Some((&queued, preview_size, cue)),
                Some(size.map(|v| v / n)),
            );
            assert!(program.as_ref() == Some(&a) && preview.as_ref() == Some(&b));
            assert!(a.bgra != b.bgra);
            compare_box(&a, &monitor.unwrap(), n);
            if preview_size == size {
                // Simulate a change away from TAKE under pressure. No huge
                // texture is allocated by the preflight calculation.
                let gpu = r.gpu.as_mut().unwrap();
                assert!(gpu.targets[&(132, 76)].secondary_staging.is_some());
                assert!(!gpu.prepare_targets(
                    &scene,
                    &warp,
                    size,
                    Some((&queued, [8192, 4320])),
                    &mut None,
                ));
                assert!(gpu.targets[&(132, 76)].secondary_staging.is_none());
            }
            assert!(r.try_render_realtime(&scene, &warp, size, None).unwrap() == a);
        }

        let warp = SliceWarpInput::default();
        r.clear_cue_texture();
        let (program, preview, monitor) = r.try_render_realtime_monitored(
            &scene,
            &warp,
            size,
            Some((&queued, size, cue)),
            Some([0, u32::MAX]),
        );
        assert!(program.is_some() && preview.is_none() && monitor.is_none());
        assert!(r.gpu.as_ref().unwrap().targets.contains_key(&(132, 76)));
        scene.blackout = true;
        let (black, _, small) =
            r.try_render_realtime_monitored(&scene, &warp, size, None, Some([33, 19]));
        let black = black.unwrap();
        assert!(black.bgra.as_chunks::<4>().0.iter().all(|p| *p == [0, 0, 0, 255]));
        compare_box(&black, &small.unwrap(), 4);
        r.clear_layer_texture(0);
    });
}

#[test]
fn program_monitor_binding_tracks_source_lifetime_not_output_grid() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        let warp = SliceWarpInput::default();
        let size = [132, 76];
        let other = [264, 152];
        r.release_target(size);
        r.release_target(other);
        let draw = |r: &mut OffscreenStageRenderer, size: [u32; 2], factor: u32, color: [u8; 4]| {
            assert!(r.try_upload_layer_texture(0, 1, 1, &color));
            let (full, _, proxy) = r.try_render_realtime_monitored(
                &scene,
                &warp,
                size,
                None,
                Some(size.map(|v| v / factor)),
            );
            let full = full.unwrap();
            compare_box(&full, &proxy.unwrap(), factor);
            let slot = &r.gpu.as_ref().unwrap().targets[&(size[0], size[1])];
            (full, slot.monitor_inputs.clone().unwrap())
        };
        let red = [12, 24, 220, 255];
        let blue = [220, 24, 12, 255];
        let (a, first) = draw(r, size, 4, red);
        let (b, next) = draw(r, size, 2, blue);
        assert!(a != b);
        assert_eq!(first, next);
        // A different source with the same 66x38 proxy must not reuse it.
        let (_, second) = draw(r, other, 4, red);
        assert_ne!(first, second);
        // Recreate the same source dimensions while keeping that proxy alive.
        r.release_target(size);
        let (rebuilt, third) = draw(r, size, 2, [12, 220, 24, 255]);
        assert!(rebuilt != a && rebuilt != b);
        assert_ne!(first, third);
        assert_ne!(second, third);
        r.clear_layer_texture(0);
        r.release_target(size);
        r.release_target(other);
    });
}

#[test]
fn fused_master_matches_projected_identity_and_dimmer() {
    with_renderer(|r| {
        if !r.is_gpu_accelerated() {
            return;
        }
        let size = [128, 64];
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.fx.punch_zoom = 0.66;
        assert!(r.try_upload_layer_texture(0, 2, 1, &[28, 241, 61, 255, 140, 72, 221, 255]));
        let warp = SliceWarpInput::default();
        let identity = SliceWarpInput {
            enabled: true,
            ..warp
        };
        for dimmer in [1., 0.34, 0.] {
            scene.master_opacity = dimmer;
            let a = r.try_render_realtime(&scene, &warp, size, None).unwrap();
            let b = r
                .try_render_realtime(&scene, &identity, size, None)
                .unwrap();
            assert!(a.bgra.iter().zip(&b.bgra).all(|(x, y)| x.abs_diff(*y) <= 1));
        }
        let (a, b) = r.try_render_realtime_pair(&scene, &scene, &warp, [0, 64], size, None);
        assert!(a.is_none() && b.is_some());
        r.clear_layer_texture(0);
    });
}

#[test]
#[ignore = "Requires a hardware GPU; reports full-resolution readback cost, not display FPS"]
fn rehearsal_output_readback_timing() {
    with_renderer(|r| {
        assert!(r.is_gpu_accelerated());
        let mut scene = StageCompositeParams::default();
        scene.layers[0].active = true;
        scene.fx.punch_zoom = 0.72;
        scene.fx.bloom_intensity = 0.4;
        let warp = SliceWarpInput::default();
        let cue = Some((0, true));
        assert!(r.try_upload_layer_texture(0, 1, 1, &[134, 85, 213, 255]));
        assert!(r.upload_cue_texture(1, 1, &[50, 240, 55, 255]));
        for size in [[1920, 1080], [3840, 2160]] {
            for name in ["program", "monitor", "serial", "paired"] {
                let mut ms = [0.; 40];
                for i in 0..48 {
                    scene.time_sec = i as f32 / 60.;
                    let begin = std::time::Instant::now();
                    let (a, b) = match name {
                        "serial" => (
                            r.try_render_realtime(&scene, &warp, size, None),
                            r.try_render_realtime(&scene, &warp, size, cue),
                        ),
                        "paired" => {
                            r.try_render_realtime_pair(&scene, &scene, &warp, size, size, cue)
                        }
                        "monitor" => {
                            let (a, _, thumb) = r.try_render_realtime_monitored(
                                &scene,
                                &warp,
                                size,
                                None,
                                Some([960, 540]),
                            );
                            (a, thumb)
                        }
                        _ => (r.try_render_realtime(&scene, &warp, size, None), None),
                    };
                    if i >= 8 {
                        ms[i - 8] = begin.elapsed().as_secs_f64() * 1000.;
                    }
                    assert!(a.is_some() && (name == "program" || b.is_some()));
                }
                ms.sort_by(f64::total_cmp);
                eprintln!(
                    "{} {} {size:?} {name} p50={:.3} p95={:.3} ms",
                    r.adapter_name(),
                    r.backend_name(),
                    ms[19],
                    ms[37]
                );
            }
        }
        r.clear_cue_texture();
        r.clear_layer_texture(0);
    });
}

#[test]
#[ignore = "Hardware GPU only; release, 120 measured frames; not display FPS"]
fn heavy_uhd_preview_keeps_the_program_target_resident() {
    with_renderer(|r| {
        assert!(r.supports_gpu_size(4096, 2160));
        let mut scene = StageCompositeParams::default();
        for (i, layer) in scene.layers.iter_mut().enumerate() {
            layer.active = true;
            layer.fx.punch_zoom = 0.4;
            assert!(r.try_upload_layer_texture(i, 1, 1, &[33, 66, 99, 255]));
        }
        let warp = SliceWarpInput::default();
        let mut cue = scene;
        cue.master_opacity = 0.75;
        for (full, tiers, expected) in [
            (
                [3840, 2160],
                [[1280, 720], [960, 540], [768, 432], [512, 288]],
                [960, 540],
            ),
            (
                [4096, 2160],
                [[1280, 675], [960, 506], [768, 405], [512, 270]],
                [512, 270],
            ),
        ] {
            let monitor = full.map(|v| v / 4);
            let mut calls = [0.; 120];
            let mut first = None;
            for i in 0..128 {
                let begin = std::time::Instant::now();
                let fit = OffscreenStageRenderer::fit_ordinary_preview(
                    (&scene, full),
                    (&cue, tiers[0]),
                    &warp,
                    Some(monitor),
                    tiers,
                );
                assert_eq!(fit, expected);
                let (a, b, c) = r.try_render_realtime_monitored(
                    &scene,
                    &warp,
                    full,
                    Some((&cue, fit, None)),
                    Some(monitor),
                );
                let elapsed = begin.elapsed().as_secs_f64() * 1000.;
                for (frame, grid) in [(a, full), (b, fit), (c, monitor)] {
                    let frame = frame.expect("readback failed");
                    assert_eq!([frame.width, frame.height], grid);
                }
                if i >= 8 {
                    calls[i - 8] = elapsed;
                }
                let current = &r.gpu.as_ref().unwrap().targets[&(full[0], full[1])].texture;
                assert_eq!(&*first.get_or_insert_with(|| current.clone()), current);
            }
            calls.sort_by(f64::total_cmp);
            eprintln!(
                "{} {full:?} + {expected:?} + {monitor:?}: PGM reallocs=0, p50={:.3} p95={:.3} ms",
                r.adapter_name(),
                calls[59],
                calls[113]
            );
            r.release_target(full);
            r.release_target(expected);
        }
        for i in 0..4 {
            r.clear_layer_texture(i);
        }
    });
}
