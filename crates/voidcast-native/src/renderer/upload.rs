//! One CPU fallback image per Program/Preview texture. Never retain a
//! borrowed frame: capture devices may recycle its storage immediately.
use super::{Arc, LayerPixels};

pub(super) enum TextureUpload<'a> {
    Borrowed(&'a [u8]),
    Decoded(&'a Arc<Vec<u8>>),
}

#[cfg(test)]
thread_local! {
    pub(super) static GPU_WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl<'a> TextureUpload<'a> {
    /// Only an immutable owned allocation already bound on this bus qualifies.
    /// The retained strong reference prevents ABA reuse. Equal filenames, equal
    /// bytes, borrowed captures, and the same bytes reshaped to a new grid do not.
    pub(super) fn resident(&self, slot: &Option<LayerPixels>, width: u32, height: u32) -> bool {
        matches!((self, slot),
            (Self::Decoded(frame), Some((w, h, old)))
                if (*w, *h) == (width, height) && Arc::ptr_eq(frame, old))
    }

    /// Return exactly the packed rows for the GPU write. The caller clears
    /// both CPU and GPU bindings on rejection.
    pub(super) fn store(
        self,
        slot: &mut Option<LayerPixels>,
        width: u32,
        height: u32,
        limit: u32,
    ) -> Option<&'a [u8]> {
        if width == 0 || height == 0 || width.max(height) > limit {
            return None;
        }
        let row = width.checked_mul(4)?;
        let len = (row as usize).checked_mul(height as usize)?;
        let pixels = match self {
            Self::Decoded(frame) => {
                // File decoders emit tight BGRA. Don't interpret padded rows
                // as packed pixels or pin an oversized decoder allocation.
                if frame.len() != len {
                    return None;
                }
                if frame.capacity() == len {
                    *slot = Some((width, height, Arc::clone(frame)));
                    return Some(frame.as_slice());
                }
                frame.as_slice()
            }
            // Preserve the slice API's tolerance for trailing storage.
            Self::Borrowed(frame) => frame.get(..len)?,
        };
        if let Some((w, h, previous)) = slot
            && previous.len() == len
            && let Some(buffer) = Arc::get_mut(previous)
        {
            *w = width;
            *h = height;
            buffer.copy_from_slice(pixels);
        } else {
            // Never clone the previous frame via Arc::make_mut.
            *slot = Some((width, height, Arc::new(pixels.to_vec())));
        }
        Some(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{tests::with_renderer, *};
    use std::hint::black_box;
    use std::time::{Duration, Instant};

    #[test]
    fn resident_identity_is_local_to_a_tight_decoded_binding() {
        let frame = Arc::new(vec![7; 24]);
        let copy = Arc::new(frame.as_ref().clone());
        let mut slot = None;
        assert!(!TextureUpload::Decoded(&frame).resident(&slot, 3, 2));
        TextureUpload::Decoded(&frame)
            .store(&mut slot, 3, 2, 8192)
            .unwrap();
        assert!(TextureUpload::Decoded(&frame.clone()).resident(&slot, 3, 2));
        assert!(!TextureUpload::Decoded(&copy).resident(&slot, 3, 2));
        assert!(!TextureUpload::Decoded(&frame).resident(&slot, 2, 3));
        assert!(!TextureUpload::Borrowed(&frame).resident(&slot, 3, 2));
        let mut spare = Vec::with_capacity(512);
        spare.resize(24, 7);
        let spare = Arc::new(spare);
        TextureUpload::Decoded(&spare)
            .store(&mut slot, 3, 2, 8192)
            .unwrap();
        assert!(!TextureUpload::Decoded(&spare).resident(&slot, 3, 2));
    }

    #[test]
    fn repeated_decoded_uploads_skip_only_the_resident_texture_write() {
        with_renderer(|r| {
            let writes = || super::GPU_WRITES.with(|count| count.get());
            let initial = writes();
            let per = usize::from(r.gpu.is_some());
            let frame = Arc::new(vec![47; 24]);
            let copy = Arc::new(frame.as_ref().clone());
            for _ in 0..16 {
                assert!(r.try_upload_decoded_layer_texture(0, 3, 2, &frame));
                assert!(r.upload_decoded_cue_texture(3, 2, &frame));
            }
            assert_eq!(writes() - initial, 2 * per);
            assert!(r.try_upload_decoded_layer_texture(1, 3, 2, &frame));
            assert!(r.try_upload_decoded_layer_texture(0, 2, 3, &frame));
            assert!(r.upload_decoded_cue_texture(2, 3, &frame));
            assert!(r.try_upload_decoded_layer_texture(0, 2, 3, &copy));
            assert!(r.upload_decoded_cue_texture(2, 3, &copy));
            assert_eq!(writes() - initial, 7 * per);
            r.set_layer_use_texture(0, false);
            assert!(r.try_upload_decoded_layer_texture(0, 2, 3, &copy));
            assert!(r.layer_use_texture(0));
            assert_eq!(writes() - initial, 7 * per);
            assert!(r.try_promote_cue_texture(1, 2, 3, &copy));
            assert!(r.try_upload_decoded_layer_texture(1, 2, 3, &copy));
            assert!(r.upload_decoded_cue_texture(2, 3, &copy));
            assert_eq!(writes() - initial, 8 * per);
            for _ in 0..2 {
                assert!(r.try_upload_layer_texture(0, 2, 3, &copy));
                assert!(r.upload_cue_texture(2, 3, &copy));
            }
            assert_eq!(writes() - initial, 12 * per);
            assert!(!r.try_upload_decoded_layer_texture(1, 2, 4, &copy));
            assert!(!r.upload_decoded_cue_texture(2, 4, &copy));
            assert!(!r.layer_use_texture(1) && r.cpu_cue.is_none());
            let after_clear = writes();
            assert!(r.try_upload_decoded_layer_texture(1, 2, 3, &copy));
            assert!(r.upload_decoded_cue_texture(2, 3, &copy));
            assert_eq!(writes() - after_clear, 2 * per);
            r.clear_cue_texture();
            r.clear_layer_texture(0);
            r.clear_layer_texture(1);
            assert!(r.try_upload_layer_texture(0, 1, 1, &[65, 30, 44, 255]));
            let before_clear = writes();
            r.clear_layer_texture(0);
            // A real 1x1 frame is NOT the fallback texel. Clear it once;
            // subsequent empty-slot clears must not queue another GPU write.
            assert_eq!(writes() - before_clear, per);
            r.set_layer_use_texture(0, true);
            r.clear_layer_texture(0);
            assert!(!r.layer_use_texture(0));
            assert_eq!(writes() - before_clear, per);
        });
    }

    #[test]
    fn decoded_rows_must_be_tight_and_capture_storage_stays_independent() {
        let mut slot = None;
        let mut oversized = Vec::with_capacity(4096);
        oversized.extend_from_slice(&[42; 24]);
        let source = Arc::new(oversized);
        assert_eq!(
            TextureUpload::Decoded(&source).store(&mut slot, 3, 2, 8192),
            Some(source.as_slice())
        );
        assert_eq!(Arc::strong_count(&source), 1);
        let first = &slot.as_ref().unwrap().2;
        assert_eq!(first.capacity(), 24);
        let ptr = first.as_ptr();
        let live = [17; 32];
        let rows = TextureUpload::Borrowed(&live)
            .store(&mut slot, 2, 3, 8192)
            .unwrap();
        assert_eq!(rows, &live[..24]);
        let (w, h, backup) = slot.as_ref().unwrap();
        assert_eq!((*w, *h), (2, 3));
        assert_eq!(ptr, backup.as_ptr());
        assert_eq!(backup.as_slice(), rows);
        assert_ne!(backup.as_ptr(), live.as_ptr());
        assert_eq!(source.as_slice(), &[42; 24]);

        for (w, h, limit) in [(0, 2, 8), (2, 0, 8), (3, 2, 2), (u32::MAX, 1, u32::MAX)] {
            assert!(
                TextureUpload::Decoded(&source)
                    .store(&mut slot, w, h, limit)
                    .is_none()
            );
        }
    }

    #[test]
    fn decoded_program_and_preview_match_copied_frames_and_release_on_replace() {
        with_renderer(|r| {
            let mut scene = StageCompositeParams::default();
            scene.layers[0].active = true;
            let warp = SliceWarpInput::default();
            let pair = |r: &mut OffscreenStageRenderer, cue: bool| {
                r.with_cue(cue.then_some((0, true)), |r, textures| {
                    let media = &r.cpu_layer_textures;
                    let cpu =
                        cpu_fallback::render_composite_full(&scene, &warp, media, textures, 64, 32);
                    let gpu = r.gpu.as_mut().map(|gpu| {
                        OffscreenStageRenderer::render_gpu(
                            gpu,
                            &scene,
                            &warp,
                            texture_sizes(media, textures),
                            64,
                            32,
                            Duration::from_secs(3),
                        )
                        .expect("GPU draw must not silently fall back")
                    });
                    Some((cpu, gpu))
                })
                .unwrap()
            };
            let a = Arc::new([190, 40, 30, 255].repeat(13 * 7));
            let mut b = [10, 70, 220, 255].repeat(13 * 7);
            b[13 * 4..13 * 4 * 2].fill(255);
            let b = Arc::new(b);
            assert!(r.try_upload_layer_texture(0, 13, 7, &a));
            assert!(r.upload_cue_texture(13, 7, &b));
            let program = pair(r, false);
            let preview = pair(r, true);
            assert!(program.0 != preview.0);
            for (cpu, gpu) in [&program, &preview] {
                if let Some(gpu) = gpu {
                    assert_eq!(cpu.bgra.len(), gpu.bgra.len());
                    let delta: usize = cpu
                        .bgra
                        .iter()
                        .zip(&gpu.bgra)
                        .map(|(a, b)| a.abs_diff(*b) as usize)
                        .sum();
                    assert!(delta < 2 * 64 * 32 * 3, "CPU/GPU color mismatch: {delta}");
                }
            }
            assert!(r.try_upload_decoded_layer_texture(0, 13, 7, &a));
            assert!(r.upload_decoded_cue_texture(13, 7, &b));
            assert!(Arc::ptr_eq(
                &r.cpu_layer_textures[0].as_ref().unwrap().2,
                &a
            ));
            assert!(Arc::ptr_eq(&r.cpu_cue.as_ref().unwrap().2, &b));
            assert!(pair(r, true) == preview);
            assert!(pair(r, false) == program);

            assert!(!r.try_promote_cue_texture(0, 13, 7, &b[..b.len() - 1]));
            assert!(!r.try_promote_cue_texture(0, 13, 7, &a));
            assert!(r.try_promote_cue_texture(0, 13, 7, &b));
            assert_eq!(Arc::strong_count(&a), 1);
            assert_eq!(Arc::strong_count(&b), 2);
            assert!(r.cpu_cue.is_none());
            assert!(pair(r, false) == preview);

            // Live takeover must not overwrite shared decoder pixels.
            assert!(r.try_upload_layer_texture(0, 13, 7, &a));
            assert_eq!(Arc::strong_count(&b), 1);
            assert!(pair(r, false) == program);
            assert!(r.try_upload_decoded_layer_texture(0, 13, 7, &b));
            assert!(pair(r, false) == preview);
            assert!(r.try_upload_decoded_layer_texture(0, 13, 7, &a));
            assert_eq!(Arc::strong_count(&b), 1);

            assert!(r.upload_decoded_cue_texture(13, 7, &b));
            let restarted = b.as_ref().clone();
            assert_ne!(b.as_ptr(), restarted.as_ptr());
            assert!(r.try_promote_cue_texture(0, 13, 7, &restarted));
            assert_eq!(Arc::strong_count(&a), 1);
            r.clear_layer_texture(0);
            assert_eq!(Arc::strong_count(&b), 1);
            for invalid in [Arc::new(vec![0; a.len() - 1]), Arc::new(vec![0; 7 * 64])] {
                assert!(r.try_upload_decoded_layer_texture(0, 13, 7, &a));
                assert!(r.upload_decoded_cue_texture(13, 7, &a));
                assert!(!r.try_upload_decoded_layer_texture(0, 13, 7, &invalid));
                assert!(!r.upload_decoded_cue_texture(13, 7, &invalid));
                assert!(!r.layer_use_texture(0) && r.cpu_layer_textures[0].is_none());
                assert!(r.cpu_cue.is_none());
                assert_eq!(Arc::strong_count(&a), 1);
            }
        });
    }

    #[test]
    #[ignore = "CPU backup only; run in release with --nocapture, not a GPU or FPS benchmark"]
    fn decoded_backup_copy_vs_shared_1080p_4k() {
        const N: usize = 120;
        const WARMUP: usize = 8;
        for (width, height) in [(1920, 1080), (3840, 2160)] {
            let count = width as usize * height as usize;
            let frames = [
                Arc::new([34, 19, 200, 255].repeat(count)),
                Arc::new([157, 211, 61, 255].repeat(count)),
            ];
            let mut media = [LayerMedia::default(), LayerMedia::default()];
            let mut samples = [[Duration::ZERO; N]; 2];
            let mut copied = [0u64; 2];
            for i in 0..N + WARMUP {
                let frame = &frames[i % 2];
                // Alternate order independently of which frame is being uploaded.
                let first = (i / 2) % 2;
                for mode in [first, 1 - first] {
                    let slot = &mut media[mode][0];
                    let src = if mode == 0 {
                        TextureUpload::Borrowed(frame)
                    } else {
                        TextureUpload::Decoded(frame)
                    };
                    let start = Instant::now();
                    black_box(src.store(slot, width, height, 8192).unwrap());
                    black_box(&*slot);
                    let elapsed = start.elapsed();
                    let backup = &slot.as_ref().unwrap().2;
                    let shared = Arc::ptr_eq(backup, frame);
                    assert_eq!(shared, mode == 1);
                    if i >= WARMUP {
                        samples[mode][i - WARMUP] = elapsed;
                        if !shared {
                            copied[mode] += frame.len() as u64;
                        }
                    }
                }
                if i >= N + WARMUP - 2 {
                    // Same scene in both paths for each pattern. Exclude
                    // rasterization and equality checks from copy timings.
                    let mut scene = StageCompositeParams::default();
                    scene.layers[0].active = true;
                    let render = |textures: &LayerMedia| {
                        cpu_fallback::render_composite_full(
                            &scene,
                            &SliceWarpInput::default(),
                            textures,
                            [true, false, false, false],
                            128,
                            72,
                        )
                    };
                    assert!(render(&media[0]) == render(&media[1]));
                }
            }
            assert_eq!(copied, [N as u64 * frames[0].len() as u64, 0]);
            for (mode, name) in ["owned-reuse", "decoded-share"].iter().enumerate() {
                let values = &mut samples[mode];
                values.sort_unstable();
                eprintln!(
                    "CPU backup {width}x{height} {name} n={N} payload_copied_bytes={} p50={:?} p95={:?}",
                    copied[mode],
                    values[N / 2 - 1],
                    values[95 * N / 100 - 1]
                );
            }
        }
    }
}
