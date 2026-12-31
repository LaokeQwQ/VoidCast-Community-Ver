//! Pixel limits shared by Program, local preferences and output transports.
//! Test dimensions before multiplying: callers include hand-edited JSON.
const MIN_SIDE: u32 = 64;
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u32 = 4096 * 2160;

pub fn valid_program_size([width, height]: [u32; 2]) -> bool {
    (MIN_SIDE..=MAX_SIDE).contains(&width)
        && (MIN_SIDE..=MAX_SIDE).contains(&height)
        && width * height <= MAX_PIXELS
}

/// The Spout bridge has a tighter per-axis texture limit, even for a banner.
#[cfg(any(feature = "gpui-ui", test))]
pub fn valid_spout_size(size: [u32; 2]) -> bool {
    valid_program_size(size) && size[0] <= 4096 && size[1] <= 4096
}

/// NDI uses pairs of columns for 4:2:2. Match internal/media/ndi/runtime.go.
#[cfg(any(feature = "gpui-ui", test))]
pub fn valid_ndi_size(size: [u32; 2]) -> bool {
    valid_program_size(size) && size[0] & 1 == 0
}

/// Scale ordinary Preview to the Program aspect. The quality tier caps both
/// the long edge and the number of pixels; do not stretch a portrait to 16:9
/// or allocate a new target for every change in the UI viewport. A TAKE or
/// FX comparison instead uses the full Program dimensions.
#[cfg(any(feature = "gpui-ui", test))]
pub(crate) fn monitor_size([w, h]: [u32; 2], tier: [u32; 2]) -> [u32; 2] {
    let landscape = w >= h;
    let (long, short) = if landscape { (w, h) } else { (h, w) };
    let pixels = tier[0] * tier[1];
    let ratio = f64::from(long) / f64::from(short);
    let a = ((f64::from(pixels) * ratio).sqrt() as u32).clamp(1, tier[0]);
    let b = ((f64::from(a) / ratio).round() as u32).clamp(1, pixels / a);
    if landscape {
        [a, b]
    } else {
        [b, a]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_can_be_odd_or_vertical_without_changing_the_transport_contract() {
        for size in [[64, 64], [1080, 1920], [4096, 2160], [1366, 767]] {
            assert!(valid_program_size(size) && valid_spout_size(size) && valid_ndi_size(size));
        }
        for size in [[8192, 1080], [1080, 8192], [5760, 1080]] {
            assert!(valid_program_size(size) && valid_ndi_size(size));
            assert!(!valid_spout_size(size));
        }
        assert!(valid_spout_size([1365, 767]));
        assert!(!valid_ndi_size([1365, 767]));
        for size in [
            [63, 64],
            [64, 0],
            [8193, 64],
            [64, 8193],
            [8192, 1081],
            [4096, 2161],
            [u32::MAX, u32::MAX],
        ] {
            assert!(!valid_program_size(size));
            assert!(!valid_spout_size(size));
            assert!(!valid_ndi_size(size));
        }
    }

    #[test]
    fn monitor_follows_orientation_even_at_the_emergency_preview_tier() {
        for tier in [[512, 288], [768, 432], [960, 540], [1280, 720]] {
            assert_eq!(monitor_size([1920, 1080], tier), tier);
            assert_eq!(monitor_size([1080, 1920], tier), [tier[1], tier[0]]);
            for [w, h] in [[64, 8192], [8192, 64], [2500, 600], [1351, 911], [768, 768]] {
                let [x, y] = monitor_size([w, h], tier);
                assert!(x.min(y) >= 1 && x.max(y) <= tier[0]);
                assert!(x * y <= tier[0] * tier[1]);
                assert_eq!(monitor_size([h, w], tier), [y, x]);
                assert!((x * h).abs_diff(y * w) <= 2 * w.max(h));
            }
        }
    }
}
