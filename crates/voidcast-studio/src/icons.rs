//! Embedded Vector SVG Icon Set & Brand AssetSource (`gpui::AssetSource`).
//!
//! Serves `voidcast-logo.png` plus monochrome vector SVG icons at two optical weights
//! (and `gpui-component` standard icon paths) directly from memory with zero disk I/O.

use std::borrow::Cow;

use gpui::{svg, AssetSource, Pixels, SharedString, Styled as _, Svg};

use crate::theme::{to_gpui_rgb, Color};

const LOGO_PNG: &[u8] = include_bytes!("../../../assets/brand/voidcast-logo.png");

#[inline]
pub fn icon_svg(path: &'static str, size_px: Pixels, color: Color) -> Svg {
    svg()
        .path(optical_path(path, size_px))
        .size(size_px)
        .flex_shrink_0()
        .text_color(to_gpui_rgb(color))
}

// The two masks share one path definition. GPUI samples SVGs at twice the
// display resolution, but a normal 1.75/24 stroke on an 11 px key covers less
// than one pixel. Give those keys a heavier mask and an independent atlas key.
// Build both byte slices at compile time: no XML editing on the render thread.
macro_rules! mask {
    ($fill:literal, $weight:literal, $body:literal) => {
        concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill=""##,
            $fill, r##"" stroke="#ffffff" stroke-width=""##,
            $weight, r##"" stroke-linecap="round" stroke-linejoin="round">"##,
            $body, "</svg>"
        ).as_bytes()
    };
}

macro_rules! icon_set {
    ($($path:literal => ($fill:literal, $normal:literal, $micro:literal, $body:literal)),* $(,)?) => {
        const ALL_PATHS: &[&str] = &["voidcast-logo.png", $($path,)*];
        const COMPACT_PATHS: &[&str] = &[$(concat!("compact/", $path),)*];

        fn optical_path(path: &'static str, size: Pixels) -> &'static str {
            if size >= gpui::px(16.) {
                return path;
            }
            match path {
                $($path => concat!("compact/", $path),)*
                _ => path,
            }
        }

        fn asset(path: &str) -> Option<&'static [u8]> {
            match path {
                "voidcast-logo.png" => Some(LOGO_PNG),
                $(
                    $path => Some(mask!($fill, $normal, $body)),
                    concat!("compact/", $path) => Some(mask!($fill, $micro, $body)),
                )*
                _ => None,
            }
        }
    };
}

// Fill, normal stroke, micro stroke, geometry. Fine details need less ink
// than sparse controls (e.g. chevrons) so their holes stay open.
icon_set! {
    "icons/list.svg" => ("none", "1.8", "2.2", r##"<path d="M8.5 5h12M8.5 12h12M8.5 19h12M3.5 5h.7m-.7 7h.7m-.7 7h.7"/>"##),
    "icons/folder-plus.svg" => ("none", "1.8", "2.2", r##"<path d="M3 19V5a1 1 0 0 1 1-1h5l2 3h9a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1ZM12 10.5v6M9 13.5h6"/>"##),
    "icons/star.svg" => ("none", "1.8", "2.2", r##"<path d="m12 2.5 2.9 6.1 6.6.9-4.8 4.7 1.2 6.6-5.9-3.1-5.9 3.1 1.2-6.6-4.8-4.7 6.6-.9Z"/>"##),
    "icons/pencil.svg" => ("none", "1.8", "2.2", r##"<path d="m15.4 4.5 4.1 4.1M3 21l5.5-1.4L21 7.1a1.6 1.6 0 0 0 0-2.2L19 3a1.6 1.6 0 0 0-2.2 0L4.4 15.5Z"/>"##),
    "icons/arrange.svg" => ("none", "1.75", "2.1", r##"<path d="M4 3v18M4 7h5m6 10h5M10 12h10"/><rect x="9" y="5" width="11" height="4" rx="1.5"/><rect x="4" y="15" width="11" height="4" rx="1.5"/>"##),
    "icons/music.svg" => ("none", "1.8", "2.2", r##"<path d="M8 17.5V6l12-3v12M8 10l12-3"/><ellipse cx="5" cy="18.2" rx="3" ry="2.6"/><ellipse cx="17" cy="15.5" rx="3" ry="2.6"/>"##),
    "icons/window-minimize.svg" => ("none", "1.8", "2.2", r##"<path d="M4.5 12h15"/>"##),
    "icons/window-expand.svg" => ("none", "1.8", "2.2", r##"<path d="M9.5 4.5h-5v5m10-5h5v5m0 5v5h-5m-10-5v5h5"/>"##),
    "icons/window-restore.svg" => ("none", "1.8", "2.2", r##"<path d="M4 9.5h5.5V4m5 0v5.5H20m0 5h-5.5V20m-5.0 0v-5.5H4"/>"##),
    "icons/window-dismiss.svg" => ("none", "1.8", "2.2", r##"<path d="m5.5 5.5 13 13m0-13-13 13"/>"##),
    "icons/select-area.svg" => ("none", "1.8", "2.2", r##"<path d="M8 4H4v4m8-4h1m4 0h3v4m0 4v1M4 12v1m0 4v3h4m4 0h1"/><path d="m12 11 9 4.5-4 1.5-1.5 4Z"/>"##),
    "icons/projector.svg" => ("none", "1.8", "2.2", r##"<rect x="3" y="4" width="18" height="13" rx="2"/><path d="M8 21h8m-4-4v4"/><path d="m10 7.5 5 3-5 3Z"/>"##),
    "icons/curtain.svg" => ("none", "1.8", "2.2", r##"<path d="M3 4h18M4 4v16h5l-2-6q4-3 4-10m9 0v16h-5l2-6q-4-3-4-10M4 14h3m10 0h3"/>"##),
    "icons/community.svg" => ("none", "1.8", "2.2", r##"<circle cx="9.5" cy="8" r="3.5"/><path d="M2.5 20a7 6 0 0 1 14 0m-1-16a3.75 3.75 0 0 1 0 7.5M18 14a6 6 0 0 1 3.5 6"/>"##),
    "icons/blackout.svg" => ("none", "1.8", "2.2", r##"<rect x="2.5" y="5" width="19" height="14" rx="2"/><path d="m4 3 16 18"/>"##),
    "icons/freeze.svg" => ("none", "1.8", "2.2", r##"<path d="M12 2v20M3.34 7l17.32 10M3.34 17l17.32-10M9.5 4.5 12 7l2.5-2.5m-5 15L12 17l2.5 2.5M4 10l3.5-1-1-3.5M20 14l-3.5 1 1 3.5M4 14l3.5 1-1 3.5M20 10l-3.5-1 1-3.5"/>"##),
    "icons/generate.svg" => ("none", "1.8", "2.2", r##"<path d="m9 3 2.2 6.8L18 12l-6.8 2.2L9 21l-2.2-6.8L1 12l5.8-2.2Z"/><path d="M18 2v6m-3-3h6m-2 11v5m-2.5-2.5h5"/>"##),
    "icons/wave.svg" => ("none", "1.8", "2.2", r##"<path d="M3 10v4m4.5-8v12M12 3v18m4.5-13v8M21 10v4"/>"##),
    "icons/move.svg" => ("none", "1.8", "2.2", r##"<path d="M12 3v18M3 12h18M8 7l4-4 4 4M8 17l4 4 4-4M7 8l-4 4 4 4M17 8l4 4-4 4"/>"##),
    "icons/paste.svg" => ("none", "1.8", "2.2", r##"<path d="M9 5H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h4m5-16h1a2 2 0 0 1 2 2v1"/><rect x="8" y="2" width="7" height="5" rx="1.5"/><rect x="12" y="11" width="9" height="10" rx="1.5"/>"##),
    "icons/clone.svg" => ("none", "1.8", "2.2", r##"<rect x="8" y="8" width="13" height="13" rx="2.5"/><path d="M5 16H4a1 1 0 0 1-1-1V5a2 2 0 0 1 2-2h10a1 1 0 0 1 1 1v1m-2 6v7m-3.5-3.5h7"/>"##),
    "icons/grid.svg" => ("none", "1.8", "2.2", r##"<rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/>"##),
    "icons/mic.svg" => ("none", "1.85", "2.35", r##"<rect x="9" y="2" width="6" height="13" rx="3"/><path d="M5 10.5v1.4a7 7 0 0 0 14 0v-1.4M12 19v3M9 22h6"/>"##),
    "icons/paperclip.svg" => ("none", "1.85", "2.35", r##"<path d="m20.3 10.8-8.9 8.9a6 6 0 0 1-8.5-8.5l9-9a4.15 4.15 0 0 1 5.9 5.9l-8.9 8.85a2.15 2.15 0 0 1-3.05-3.05l8.2-8.2"/>"##),
    "icons/history.svg" => ("none", "1.8", "2.2", r##"<path d="M3 4v5h5M3.5 9a9 9 0 1 1 0 6M12 7.5v5l3.2 2"/>"##),
    "icons/copy.svg" => ("none", "1.8", "2.2", r##"<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M15 5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2"/>"##),
    "icons/trash.svg" => ("none", "1.8", "2.2", r##"<path d="M3 6h18M9 6V3h6v3M5 6l1.1 13a2 2 0 0 0 2 2h7.8a2 2 0 0 0 2-2L19 6M10 10v7M14 10v7"/>"##),
    "icons/help.svg" => ("none", "1.75", "2.25", r##"<circle cx="12" cy="12" r="9.5"/><path d="M9 9a3 3 0 1 1 4.5 2.6Q12 12.5 12 14m0 3v.1"/>"##),
    "icons/play.svg" => ("#ffffff", "1.5", "2.25", r##"<polygon points="6 4 20 12 6 20 6 4"/>"##),
    "icons/pause.svg" => ("none", "1.75", "2.25", r##"<rect x="6" y="4" width="4" height="16" rx="1"/><rect x="14" y="4" width="4" height="16" rx="1"/>"##),
    "icons/stop.svg" => ("#ffffff", "1.5", "2.25", r##"<rect x="5" y="5" width="14" height="14" rx="2"/>"##),
    "icons/skip-back.svg" => ("none", "1.75", "2.25", r##"<polygon points="19 20 9 12 19 4 19 20"/><line x1="5" x2="5" y1="19" y2="5"/>"##),
    "icons/skip-forward.svg" => ("none", "1.75", "2.25", r##"<polygon points="5 4 15 12 5 20 5 4"/><line x1="19" x2="19" y1="5" y2="19"/>"##),
    "icons/repeat.svg" => ("none", "1.75", "2.25", r##"<path d="m17 2 4 4-4 4"/><path d="M3 11v-1a4 4 0 0 1 4-4h14"/><path d="m7 22-4-4 4-4"/><path d="M21 13v1a4 4 0 0 1-4 4H3"/>"##),
    "icons/shuffle.svg" => ("none", "1.75", "2.25", r##"<path d="M2 18h1.4c1.3 0 2.5-.6 3.3-1.7l6.1-8.6c.7-1.1 2-1.7 3.3-1.7H22"/><path d="m18 2 4 4-4 4"/><path d="M2 6h1.9c1.5 0 2.9.9 3.6 2.2"/><path d="M22 18h-5.9c-1.3 0-2.6-.7-3.3-1.8l-.5-.8"/><path d="m18 14 4 4-4 4"/>"##),
    "icons/layers.svg" => ("none", "1.75", "2.25", r##"<path d="m12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/>"##),
    "icons/settings.svg" => ("none", "1.75", "2.2", r##"<circle cx="12" cy="12" r="3.25"/><path d="M10 2h4l.65 2.3 2 .83 2.12-1.18 2.82 2.84-1.18 2.13.81 2 2.28.64v3.9l-2.28.65-.81 2 1.18 2.13-2.82 2.83-2.12-1.17-2 .82L14 25h-4l-.65-2.28-2-.82-2.12 1.17-2.82-2.83 1.18-2.13-.81-2L.5 15.46v-3.9l2.28-.64.81-2-1.18-2.13 2.82-2.84 2.12 1.18 2-.83Z" transform="translate(1.8 .525) scale(.85)"/>"##),
    "icons/sliders.svg" => ("none", "1.75", "2", r##"<line x1="4" x2="4" y1="21" y2="14"/><line x1="4" x2="4" y1="10" y2="3"/><line x1="12" x2="12" y1="21" y2="12"/><line x1="12" x2="12" y1="8" y2="3"/><line x1="20" x2="20" y1="21" y2="16"/><line x1="20" x2="20" y1="12" y2="3"/><line x1="2" x2="6" y1="14" y2="14"/><line x1="10" x2="14" y1="8" y2="8"/><line x1="18" x2="22" y1="16" y2="16"/>"##),
    "icons/lock.svg" => ("none", "1.75", "2.25", r##"<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>"##),
    "icons/unlock.svg" => ("none", "1.75", "2.25", r##"<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 9.9-1"/>"##),
    "icons/eye.svg" => ("none", "1.75", "2", r##"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"##),
    "icons/power.svg" => ("none", "1.75", "2.25", r##"<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>"##),
    "icons/x.svg" => ("none", "1.75", "2.75", r##"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"##),
    "icons/close.svg" => ("none", "1.75", "2.75", r##"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"##),
    "icons/window-close.svg" => ("none", "1.75", "2.75", r##"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"##),
    "icons/search.svg" => ("none", "1.75", "2.25", r##"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"##),
    "icons/radio.svg" => ("none", "1.75", "2.25", r##"<path d="M4.9 19.1C1 15.2 1 8.8 4.9 4.9"/><path d="M7.8 16.2c-2.3-2.3-2.3-6.1 0-8.5"/><circle cx="12" cy="12" r="2"/><path d="M16.2 7.8c2.3 2.3 2.3 6.1 0 8.5"/><path d="M19.1 4.9C23 8.8 23 15.1 19.1 19"/>"##),
    "icons/sparkles.svg" => ("none", "1.75", "2.25", r##"<path d="M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z"/>"##),
    "icons/monitor.svg" => ("none", "1.75", "2.25", r##"<rect width="20" height="14" x="2" y="3" rx="2"/><line x1="8" x2="16" y1="21" y2="21"/><line x1="12" x2="12" y1="17" y2="21"/>"##),
    "icons/link.svg" => ("none", "1.75", "2.25", r##"<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>"##),
    "icons/clock.svg" => ("none", "1.75", "2.25", r##"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"##),
    "icons/midi.svg" => ("none", "1.75", "2.25", r##"<circle cx="12" cy="12" r="9"/><circle cx="8" cy="12" r="1" fill="#ffffff"/><circle cx="12" cy="8" r="1" fill="#ffffff"/><circle cx="16" cy="12" r="1" fill="#ffffff"/><circle cx="9.5" cy="9.5" r="1" fill="#ffffff"/><circle cx="14.5" cy="9.5" r="1" fill="#ffffff"/><line x1="10" x2="14" y1="16" y2="16"/>"##),
    "icons/plus.svg" => ("none", "1.75", "2.75", r##"<path d="M5 12h14"/><path d="M12 5v14"/>"##),
    "icons/minus.svg" => ("none", "1.75", "2.75", r##"<path d="M5 12h14"/>"##),
    "icons/chevron-down.svg" => ("none", "1.75", "2.75", r##"<path d="m6 9 6 6 6-6"/>"##),
    "icons/chevron-right.svg" => ("none", "1.75", "2.75", r##"<path d="m9 18 6-6-6-6"/>"##),
    "icons/chevron-left.svg" => ("none", "1.75", "2.75", r##"<path d="m15 18-6-6 6-6"/>"##),
    "icons/chevron-up.svg" => ("none", "1.75", "2.75", r##"<path d="m18 15-6-6-6 6"/>"##),
    "icons/maximize.svg" => ("none", "1.75", "2.25", r##"<path d="M15 3h6v6"/><path d="m21 3-7 7"/><path d="m3 21 7-7"/><path d="M9 21H3v-6"/>"##),
    "icons/window-maximize.svg" => ("none", "1.75", "2.25", r##"<path d="M15 3h6v6"/><path d="m21 3-7 7"/><path d="m3 21 7-7"/><path d="M9 21H3v-6"/>"##),
    "icons/zap.svg" => ("none", "1.75", "2.25", r##"<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>"##),
    "icons/check.svg" => ("none", "2", "2.75", r##"<path d="M20 6 9 17l-5-5"/>"##),
    "icons/folder.svg" => ("none", "1.75", "2.25", r##"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"##),
    "icons/film.svg" => ("none", "1.75", "2", r##"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M7 3v18"/><path d="M3 7.5h4"/><path d="M3 12h18"/><path d="M3 16.5h4"/><path d="M17 3v18"/><path d="M17 7.5h4"/><path d="M17 16.5h4"/>"##),
    "icons/image.svg" => ("none", "1.75", "2.25", r##"<rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>"##),
    "icons/arrow-up.svg" => ("none", "1.75", "2.25", r##"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"##),
    "icons/arrow-down.svg" => ("none", "1.75", "2.25", r##"<path d="m5 12 7 7 7-7"/><path d="M12 5v14"/>"##),
    "icons/refresh.svg" => ("none", "1.75", "2.25", r##"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"##),
}

/// In-memory `gpui::AssetSource` serving `voidcast-logo.png` and all vector SVG icons.
pub struct StudioAssets;

impl AssetSource for StudioAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(asset(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let paths = if path.starts_with("compact/") {
            COMPACT_PATHS
        } else {
            ALL_PATHS
        };
        Ok(paths
            .iter()
            .filter(|p| path.is_empty() || p.starts_with(path))
            .map(|&p| SharedString::from(p))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn micro_controls_share_the_outline_but_not_the_large_atlas_key() {
        let assets = StudioAssets;
        for &source in ALL_PATHS.iter().filter(|path| path.ends_with(".svg")) {
            let micro = optical_path(source, gpui::px(11.));
            assert_ne!(source, micro);
            assert_eq!(optical_path(source, gpui::px(21.)), source);
            let loaded = assets.load(micro).unwrap().unwrap();
            assert!(matches!(loaded, Cow::Borrowed(_)));
            let markup = std::str::from_utf8(&loaded).unwrap();
            assert!(markup.contains("stroke-width=\"2"));
            assert!(markup.contains("stroke-linecap=\"round\""));
            assert_eq!(
                markup.split_once('>').unwrap().1,
                std::str::from_utf8(asset(source).unwrap())
                    .unwrap()
                    .split_once('>')
                    .unwrap()
                    .1
            );
        }
        assert!(assets.load("compact/voidcast-logo.png").unwrap().is_none());
    }

    #[test]
    fn studio_assets_serve_logo_and_all_svg_icons() {
        let assets = StudioAssets;
        assert!(assets.load("voidcast-logo.png").unwrap().is_some());
        for p in ALL_PATHS {
            let loaded = assets.load(p).unwrap();
            assert!(loaded.is_some(), "missing asset path {p}");
            if p.ends_with(".svg") {
                let bytes = loaded.unwrap();
                let txt = std::str::from_utf8(bytes.as_ref()).unwrap();
                assert!(txt.contains("<svg"), "invalid svg for {p}");
            }
        }
    }
}
