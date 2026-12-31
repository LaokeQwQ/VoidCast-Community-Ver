//! Operator-only box filter. Program, TAKE and output paths keep the original pixels.

pub(in crate::gpu_preview) fn downsample_bgra(
    source: &[u8],
    width: u32,
    height: u32,
    factor: u32,
) -> Option<Vec<u8>> {
    let stride = (width as usize).checked_mul(4)?;
    if !matches!(factor, 2 | 4)
        || width == 0
        || height == 0
        || !width.is_multiple_of(factor)
        || !height.is_multiple_of(factor)
        || stride.checked_mul(height as usize)? != source.len()
    {
        return None;
    }
    Some(if factor == 2 {
        shrink::<2, 8>(source, stride)
    } else {
        shrink::<4, 16>(source, stride)
    })
}

// Work on eight input pixels at once to let LLVM vectorize the vertical sums.
// A short final block uses the same filter one output pixel at a time.
fn shrink<const N: usize, const BOX_BYTES: usize>(source: &[u8], stride: usize) -> Vec<u8> {
    debug_assert_eq!(BOX_BYTES, N * 4);
    let mut result = vec![0; source.len() / (N * N)];
    let split = stride / 32 * 32;
    for (rows, output) in source
        .chunks_exact(stride * N)
        .zip(result.chunks_exact_mut(stride / N))
    {
        let (blocks, tail) = output.split_at_mut(split / N);
        let rows: [&[u8]; N] = std::array::from_fn(|y| &rows[y * stride..(y + 1) * stride]);
        filter::<N, 32>(rows, blocks);
        if !tail.is_empty() {
            filter::<N, BOX_BYTES>(rows.map(|row| &row[split..]), tail);
        }
    }
    result
}

fn filter<const N: usize, const IN: usize>(rows: [&[u8]; N], output: &mut [u8]) {
    let parts = rows.map(|row| row.as_chunks::<IN>().0);
    for (x, block) in output.chunks_exact_mut(IN / N).enumerate() {
        let mut vertical = [0u16; IN];
        for row in parts {
            for (sum, &value) in vertical.iter_mut().zip(&row[x]) {
                *sum += u16::from(value);
            }
        }
        // At most 16 samples per channel. Round once after the full box.
        for (c, byte) in block.iter_mut().enumerate() {
            let start = c / 4 * N * 4 + c % 4;
            let mut sum = (N * N / 2) as u16;
            for j in 0..N {
                sum += vertical[start + j * 4];
            }
            *byte = (sum / (N * N) as u16) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::downsample_bgra;

    #[test]
    fn full_blocks_and_short_rows_match_per_channel_box_average() {
        for n in [2usize, 4] {
            for columns in 1..=11 {
                let w = columns * n;
                let h = 3 * n;
                let source: Vec<u8> = (0..w * h * 4).map(|i| (i * 57 + i / 19) as u8).collect();
                let image = downsample_bgra(&source, w as u32, h as u32, n as u32).unwrap();
                assert_eq!(image.len(), columns * 3 * 4);
                for (i, actual) in image.iter().enumerate() {
                    let x = i / 4 % columns * n;
                    let y = i / 4 / columns * n;
                    let mut sum = 0;
                    for v in y..y + n {
                        for u in x..x + n {
                            sum += usize::from(source[(v * w + u) * 4 + i % 4]);
                        }
                    }
                    assert_eq!(usize::from(*actual), (sum + n * n / 2) / (n * n));
                }
            }
        }
    }

    #[test]
    fn rounds_once_without_swapping_channels_or_dropping_alpha() {
        let pixels = [
            0, 0, 255, 224, 0, 0, 255, 224, 0, 1, 255, 255, 1, 1, 255, 255,
        ];
        assert_eq!(downsample_bgra(&pixels, 2, 2, 2).unwrap(), [0, 1, 255, 240]);
    }

    #[test]
    fn rejects_invalid_or_partial_frames_before_allocating() {
        for factor in [0, 1, 3, 8] {
            assert!(downsample_bgra(&[0; 256], 8, 8, factor).is_none());
        }
        for (len, w, h) in [
            (0, 0, 2),
            (0, 2, 0),
            (24, 2, 3),
            (24, 3, 2),
            (15, 2, 2),
            (17, 2, 2),
            (0, u32::MAX - 1, u32::MAX - 1),
        ] {
            assert!(downsample_bgra(&vec![0; len], w, h, 2).is_none());
        }
        assert!(downsample_bgra(&[0; 32], 4, 2, 4).is_none());
    }
}
