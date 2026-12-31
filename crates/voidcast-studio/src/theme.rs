//! ShadCN Dark Studio + Brand Guidelines Warm Light Theme System.
//!
//! Enforces VoidCast Redline R2:
//! - Semantic palette tokens matching ShadCN Dark Studio + Warm Light rehearsal theme
//! - Filled accent badges/buttons (`#d97757`, `#6a9bcc`, `#788c5d`) MUST use `#141413` foreground
//! - Automated WCAG 2.1 AA (>= 4.5:1) contrast verification across every semantic fg/bg pair

use std::fmt;

/// Immutable sRGB 8-bit color with alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// Constructs an opaque sRGB color from 8-bit channels.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Constructs a color from a 24-bit `0xRRGGBB` literal.
    pub const fn hex(rgb: u32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as u8,
            g: ((rgb >> 8) & 0xFF) as u8,
            b: (rgb & 0xFF) as u8,
            a: 255,
        }
    }

    /// Returns normalized `[0.0, 1.0]` RGBA components for GPU shaders / GPUI `Rgba`.
    pub fn to_rgba_f32(self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }

    /// Returns 32-bit `0xRRGGBBAA` packed integer.
    pub const fn to_u32_rgba(self) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | (self.a as u32)
    }

    /// Computes WCAG 2.1 linearized relative luminance in `[0.0, 1.0]`.
    pub fn relative_luminance(self) -> f64 {
        let r = srgb_channel_to_linear(self.r as f64 / 255.0);
        let g = srgb_channel_to_linear(self.g as f64 / 255.0);
        let b = srgb_channel_to_linear(self.b as f64 / 255.0);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// Computes WCAG 2.1 contrast ratio against another opaque color in `[1.0, 21.0]`.
    pub fn contrast_ratio(self, other: Self) -> f64 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (lighter + 0.05) / (darker + 0.05)
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// WCAG 2.1 sRGB transfer function linearization.
#[inline]
pub fn srgb_channel_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Studio color theme polarity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeMode {
    /// Default dark stage control room theme.
    DarkStudio,
    /// High-ambient-light daytime rehearsal theme.
    WarmLight,
}

/// UI-only text sizing. The old, dense layout remains available for operators
/// with large projects. A fresh profile uses the more legible middle setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDensity {
    Compact,
    #[default]
    Standard,
    Large,
}

#[cfg(any(test, feature = "gpui-ui"))]
#[derive(Clone, Copy)]
struct DeskType {
    density: TextDensity,
    narrow: bool,
    scale: f32,
}

#[cfg(any(test, feature = "gpui-ui"))]
impl DeskType {
    fn new(density: TextDensity, width: f32, scale: f32) -> Self {
        Self {
            density,
            narrow: !width.is_finite() || width < 1270.,
            scale: if scale.is_finite() {
                scale.clamp(1., 8.)
            } else {
                1.
            },
        }
    }

    // These are logical pixels. Quantize the em to a whole *physical* pixel
    // first, not each glyph advance, so GPUI can still kern and shape text.
    fn size(self, base: f32, fixed: bool) -> f32 {
        let base = if base.is_finite() { base.max(8.) } else { 12. };
        let compact = self.density == TextDensity::Compact;
        let large = self.density == TextDensity::Large;
        let target = if compact {
            base.max(10.)
        } else if fixed {
            // Never expand an occupied tool strip like a paragraph. Tiny
            // key labels and readouts still benefit from a minimum size.
            if self.narrow {
                base.max(if large { 11. } else { 10.5 })
            } else {
                (base + if large { 1. } else { 0.5 }).max(if large { 12. } else { 11. })
            }
        } else if self.narrow {
            (base + if large { 1.5 } else { 0.5 }).max(if large { 12. } else { 11. })
        } else {
            (base + if large { 2. } else { 1. }).max(if large { 13. } else { 12. })
        };
        (target * self.scale).round() / self.scale
    }
}

#[cfg(feature = "gpui-ui")]
std::thread_local! {
    // Only consulted by the operator view when constructing elements. No
    // global flags, asset reloads, effects or changes to Stage resolution.
    static DESK_TYPE: std::cell::Cell<DeskType> = const { std::cell::Cell::new(DeskType {
        density: TextDensity::Standard, narrow: true, scale: 1.,
    }) };
}

/// Refresh even without a preference change: the window can cross a DPI boundary.
#[cfg(feature = "gpui-ui")]
pub(crate) fn begin_ui_frame(density: TextDensity, width: f32, scale: f32) {
    DESK_TYPE.set(DeskType::new(density, width, scale));
}

#[cfg(feature = "gpui-ui")]
#[inline]
pub(crate) fn ui_px(base: f32) -> gpui::Pixels {
    gpui::px(DESK_TYPE.get().size(base, false))
}

#[cfg(feature = "gpui-ui")]
#[inline]
pub(crate) fn compact_px(base: f32) -> gpui::Pixels {
    gpui::px(DESK_TYPE.get().size(base, true))
}

/// Prefer the OS screen face to an unbundled outline font. Keep the Chinese
/// fallback explicit even when Studio runs on an English-language desktop.
#[cfg(feature = "gpui-ui")]
pub(crate) fn desk_font() -> gpui::Font {
    static FALLBACK: std::sync::OnceLock<gpui::FontFallbacks> = std::sync::OnceLock::new();
    let mut face = gpui::font(desk_family());
    if cfg!(any(windows, target_os = "macos")) {
        let fallbacks = FALLBACK.get_or_init(|| {
            let cjk = if cfg!(windows) {
                "Microsoft YaHei UI"
            } else {
                "PingFang SC"
            };
            gpui::FontFallbacks::from_fonts(vec![cjk.to_owned()])
        });
        face.fallbacks = Some(fallbacks.clone());
    }
    face
}

#[cfg(feature = "gpui-ui")]
pub(crate) fn desk_family() -> &'static str {
    if cfg!(windows) {
        "Segoe UI"
    } else {
        ".SystemUIFont"
    }
}

#[cfg(feature = "gpui-ui")]
pub(crate) fn mono_family() -> &'static str {
    if cfg!(windows) {
        "Consolas"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "monospace"
    }
}

/// Modern rounded corner radius scale (in logical px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RadiusScale {
    /// Micro status badges (`4px`).
    pub badge_px: f32,
    /// Buttons, inputs, Clip Matrix slots (`6px`).
    pub control_px: f32,
    /// Dock panels, Inspector cards, dialogs (`8px`).
    pub panel_px: f32,
}

impl Default for RadiusScale {
    fn default() -> Self {
        Self {
            badge_px: 4.0,
            control_px: 6.0,
            panel_px: 8.0,
        }
    }
}

/// Cross-platform typography stack with zero-tofu CJK fallback and tabular telemetry figures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontStack {
    /// Brand headings & mode indicators.
    pub display: &'static str,
    /// High-density UI control labels.
    pub ui_sans: &'static str,
    /// CJK fallback bundled/configured alongside Inter.
    pub cjk_fallback: &'static str,
    /// Timecode / BPM / FPS / VRAM / dB telemetry (use `tabular-nums`).
    pub mono_telemetry: &'static str,
    /// Editorial / empty-state documentation accents.
    pub serif_editorial: &'static str,
}

impl Default for FontStack {
    fn default() -> Self {
        Self {
            display: "Poppins",
            ui_sans: "Inter",
            cjk_fallback: "Noto Sans CJK SC",
            mono_telemetry: "JetBrains Mono",
            serif_editorial: "Lora",
        }
    }
}

/// Operators can match the selected matrix color to their controller LEDs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    #[default]
    Jade,
    Ice,
    Gold,
}

impl Accent {
    pub const ALL: [Self; 3] = [Self::Jade, Self::Ice, Self::Gold];
}

/// Complete ShadCN + VoidCast semantic palette tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StudioPalette {
    pub accent: Accent,
    pub background: Color,
    pub card: Color,
    pub popover: Color,
    pub border: Color,
    pub foreground: Color,
    pub muted_foreground: Color,
    pub secondary_foreground: Color,
    /// Terracotta orange (`#d97757`) — active Clip, Program bus, primary CTA.
    pub primary: Color,
    pub primary_foreground: Color,
    /// Slate blue (`#6a9bcc`) — Preview bus, selected node, CHOP signal line.
    pub preview: Color,
    pub preview_foreground: Color,
    /// Sage green (`#788c5d`) — Clock lock, cluster heartbeat OK, VRAM healthy.
    pub signal_ok: Color,
    pub signal_ok_foreground: Color,
    /// Broadcast red (`#dc2626`) — On-Air Tally light, EDID disconnect / fault alert.
    pub destructive: Color,
    pub destructive_foreground: Color,
}

/// A named foreground/background semantic pair audited for WCAG 2.1 AA compliance.
#[derive(Debug, Clone, Copy)]
pub struct SemanticPair {
    pub name: &'static str,
    pub fg: Color,
    pub bg: Color,
}

impl StudioPalette {
    /// ShadCN Dark Studio default palette (stage control room).
    pub const DARK_STUDIO: Self = Self {
        accent: Accent::Jade,
        background: Color::hex(0x141413),
        card: Color::hex(0x1c1c1a),
        popover: Color::hex(0x242421),
        border: Color::hex(0x2e2e2a),
        foreground: Color::hex(0xfaf9f5),
        muted_foreground: Color::hex(0xb0aea5),
        secondary_foreground: Color::hex(0xe8e6dc),
        primary: Color::hex(0xd97757),
        primary_foreground: Color::hex(0x141413),
        preview: Color::hex(0x6a9bcc),
        preview_foreground: Color::hex(0x141413),
        signal_ok: Color::hex(0x788c5d),
        signal_ok_foreground: Color::hex(0x141413),
        destructive: Color::hex(0xdc2626),
        destructive_foreground: Color::hex(0xfaf9f5),
    };

    /// Warm Light rehearsal palette (daytime venue / bright ambient environment).
    pub const WARM_LIGHT: Self = Self {
        accent: Accent::Jade,
        background: Color::hex(0xfaf9f5),
        card: Color::hex(0xe8e6dc),
        popover: Color::hex(0xf4f2ea),
        border: Color::hex(0xd5d2c5),
        foreground: Color::hex(0x141413),
        muted_foreground: Color::hex(0x57554e),
        secondary_foreground: Color::hex(0x141413),
        primary: Color::hex(0xd97757),
        primary_foreground: Color::hex(0x141413),
        preview: Color::hex(0x6a9bcc),
        preview_foreground: Color::hex(0x141413),
        signal_ok: Color::hex(0x788c5d),
        signal_ok_foreground: Color::hex(0x141413),
        destructive: Color::hex(0xdc2626),
        destructive_foreground: Color::hex(0xfaf9f5),
    };

    /// Returns all semantic fg/bg pairs that must satisfy WCAG 2.1 AA (>= 4.5:1).
    pub fn semantic_pairs(&self) -> [SemanticPair; 10] {
        [
            SemanticPair {
                name: "foreground_on_background",
                fg: self.foreground,
                bg: self.background,
            },
            SemanticPair {
                name: "foreground_on_card",
                fg: self.foreground,
                bg: self.card,
            },
            SemanticPair {
                name: "secondary_foreground_on_popover",
                fg: self.secondary_foreground,
                bg: self.popover,
            },
            SemanticPair {
                name: "muted_foreground_on_background",
                fg: self.muted_foreground,
                bg: self.background,
            },
            SemanticPair {
                name: "muted_foreground_on_card",
                fg: self.muted_foreground,
                bg: self.card,
            },
            SemanticPair {
                name: "muted_foreground_on_popover",
                fg: self.muted_foreground,
                bg: self.popover,
            },
            SemanticPair {
                name: "primary_foreground_on_primary",
                fg: self.primary_foreground,
                bg: self.primary,
            },
            SemanticPair {
                name: "preview_foreground_on_preview",
                fg: self.preview_foreground,
                bg: self.preview,
            },
            SemanticPair {
                name: "signal_ok_foreground_on_signal_ok",
                fg: self.signal_ok_foreground,
                bg: self.signal_ok,
            },
            SemanticPair {
                name: "destructive_foreground_on_destructive",
                fg: self.destructive_foreground,
                bg: self.destructive,
            },
        ]
    }
}

/// Complete runtime theme configuration for `voidcast-studio`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StudioTheme {
    pub mode: ThemeMode,
    pub palette: StudioPalette,
    pub radius: RadiusScale,
    pub fonts: FontStack,
}

impl StudioTheme {
    pub fn new(mode: ThemeMode) -> Self {
        let palette = match mode {
            ThemeMode::DarkStudio => StudioPalette::DARK_STUDIO,
            ThemeMode::WarmLight => StudioPalette::WARM_LIGHT,
        };
        Self {
            mode,
            palette,
            radius: RadiusScale::default(),
            fonts: FontStack::default(),
        }
    }

    pub fn dark_studio() -> Self {
        Self::new(ThemeMode::DarkStudio)
    }

    pub fn warm_light() -> Self {
        Self::new(ThemeMode::WarmLight)
    }

    /// Toggles between Dark Studio and Warm Light rehearsal modes.
    pub fn toggle_mode(&mut self) {
        let next = match self.mode {
            ThemeMode::DarkStudio => ThemeMode::WarmLight,
            ThemeMode::WarmLight => ThemeMode::DarkStudio,
        };
        let accent = self.palette.accent;
        *self = Self::new(next);
        self.palette.accent = accent;
    }

    /// Tight Studio dock corner radius (`1px` hairline edge-to-edge panels).
    #[inline]
    pub const fn studio_dock_radius_px(&self) -> f32 {
        1.0
    }

    /// Tight Studio inner control radius (`3px`).
    #[inline]
    pub const fn studio_control_radius_px(&self) -> f32 {
        3.0
    }

    /// Micro Studio indicator radius (`2px`).
    #[inline]
    pub const fn studio_badge_radius_px(&self) -> f32 {
        2.0
    }

    /// Audits every semantic pair against `min_ratio` (4.5 for WCAG 2.1 AA normal text).
    pub fn verify_wcag_aa(&self) -> Result<(), Vec<String>> {
        const WCAG_AA_NORMAL_TEXT: f64 = 4.5;
        let mut failures = Vec::new();
        for pair in self.palette.semantic_pairs() {
            let ratio = pair.fg.contrast_ratio(pair.bg);
            if ratio < WCAG_AA_NORMAL_TEXT {
                failures.push(format!(
                    "{:?} {} ({} on {}) has contrast {:.2}:1 < 4.50:1",
                    self.mode, pair.name, pair.fg, pair.bg, ratio
                ));
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures)
        }
    }
}

impl StudioPalette {
    // Keep the stage and rehearsal versions of each console token side by side.
    const fn desk(&self, night: u32, daylight: u32) -> Color {
        Color::hex(if self.background.r < 0x40 {
            night
        } else {
            daylight
        })
    }

    // Structural seams, recessed wells and working surfaces, in order of depth.
    pub const fn arena_seam(&self) -> Color {
        self.desk(0x0e141d, 0xc4cbd1)
    }

    pub const fn arena_well(&self) -> Color {
        self.desk(0x111822, 0xe3e8ec)
    }

    pub const fn arena_menu_bar(&self) -> Color {
        self.desk(0x151c27, 0xeff1f1)
    }

    pub const fn arena_panel(&self) -> Color {
        self.desk(0x171f2a, 0xf6f6f3)
    }

    pub const fn arena_clip_title(&self) -> Color {
        self.desk(0x1d2734, 0xe8edef)
    }

    pub const fn arena_header(&self) -> Color {
        self.desk(0x202a37, 0xeaeef0)
    }

    pub const fn arena_control(&self) -> Color {
        self.desk(0x283546, 0xdde4ea)
    }

    pub const fn arena_control_hover(&self) -> Color {
        self.desk(0x334255, 0xcbd8e2)
    }

    pub const fn arena_text(&self) -> Color {
        self.desk(0xf0f6ff, 0x101d2c)
    }

    pub const fn arena_muted(&self) -> Color {
        self.desk(0xc8d6e9, 0x24384c)
    }

    pub const fn arena_dim(&self) -> Color {
        self.desk(0xb3c4d9, 0x37485a)
    }

    /// Filled toggles, clips and faders. Pair with `arena_active_clip_text`.
    pub const fn arena_teal(&self) -> Color {
        match self.accent {
            Accent::Jade => self.desk(0x53e1c1, 0x36bea2),
            Accent::Ice => self.desk(0x86bcff, 0x72aff1),
            Accent::Gold => self.desk(0xf4c66e, 0xefb35e),
        }
    }

    const fn accent_hover(&self) -> Color {
        match self.accent {
            Accent::Jade => Color::hex(0x76f1d2),
            Accent::Ice => Color::hex(0x99caff),
            Accent::Gold => Color::hex(0xffd47c),
        }
    }

    /// Accent ink and focus outlines on neutral surfaces, not a button fill.
    pub const fn arena_teal_bright(&self) -> Color {
        if self.background.r < 0x40 {
            return self.accent_hover();
        }
        match self.accent {
            Accent::Jade => Color::hex(0x005747),
            Accent::Ice => Color::hex(0x084878),
            Accent::Gold => Color::hex(0x653f00),
        }
    }

    /// Preview tally and filled buttons, independent of the selected accent.
    pub const fn arena_amber(&self) -> Color {
        self.desk(0xffb965, 0xf7a84e)
    }

    pub const fn arena_amber_text(&self) -> Color {
        self.desk(0xffc680, 0x743e08)
    }

    pub const fn arena_active_clip_text(&self) -> Color {
        Color::hex(0x081920)
    }

    /// On-air and destructive fills need the light `destructive_foreground`.
    pub const fn arena_red(&self) -> Color {
        self.destructive
    }

    pub const fn arena_red_text(&self) -> Color {
        self.desk(0xff98a3, 0x860d28)
    }

    // Keep older panels and the clip matrix on the same surface scale.
    pub const fn well_bg(&self) -> Color {
        self.arena_well()
    }

    pub const fn app_base(&self) -> Color {
        self.desk(0x101621, 0xf1f3f3)
    }

    pub const fn inset_bg(&self) -> Color {
        self.arena_well()
    }

    pub const fn panel_bg(&self) -> Color {
        self.arena_panel()
    }

    pub const fn panel_header_bg(&self) -> Color {
        self.arena_header()
    }

    pub const fn panel_header_top(&self) -> Color {
        self.panel_header_bg()
    }

    pub const fn panel_header_bottom(&self) -> Color {
        self.panel_header_bg()
    }

    pub const fn panel_specular(&self) -> Color {
        self.arena_control()
    }

    pub const fn panel_seam(&self) -> Color {
        self.arena_seam()
    }

    pub const fn control_bg(&self) -> Color {
        self.arena_control()
    }

    pub const fn keycap_top(&self) -> Color {
        self.control_bg()
    }

    pub const fn keycap_bottom(&self) -> Color {
        self.control_bg()
    }

    pub const fn keycap_highlight(&self) -> Color {
        self.arena_control_hover()
    }

    pub const fn silver_primary(&self) -> Color {
        self.arena_text()
    }

    pub const fn steel_secondary(&self) -> Color {
        self.arena_muted()
    }

    pub const fn steel_tertiary(&self) -> Color {
        self.arena_dim()
    }

    pub const fn hairline(&self) -> Color {
        self.desk(0x475d72, 0x8496a8)
    }

    pub const fn cat_slate(&self) -> Color {
        self.arena_dim()
    }

    pub const fn cat_cyan(&self) -> Color {
        self.desk(0x87cbef, 0x145376)
    }

    pub const fn cat_amber(&self) -> Color {
        self.arena_amber_text()
    }

    pub const fn cat_violet(&self) -> Color {
        self.desk(0xc3b5f5, 0x4b3b80)
    }
}

/// Flat surface for callers of the original header paint helper.
#[cfg(feature = "gpui-ui")]
#[inline]
pub fn panel_header_gradient(p: StudioPalette) -> gpui::Background {
    to_gpui_hsla(p.panel_header_bg()).into()
}

/// Flat surface for callers of the original keycap paint helper.
#[cfg(feature = "gpui-ui")]
#[inline]
pub fn keycap_gradient(p: StudioPalette) -> gpui::Background {
    to_gpui_hsla(p.control_bg()).into()
}

/// Converts a [`Color`] to GPUI [`gpui::Hsla`] with custom alpha (`0.0..=1.0`).
#[cfg(feature = "gpui-ui")]
#[inline]
pub fn to_gpui_hsla_alpha(c: Color, alpha: f32) -> gpui::Hsla {
    let mut h = to_gpui_hsla(c);
    h.a = alpha.clamp(0.0, 1.0);
    h
}

/// Converts a [`Color`] to GPUI [`gpui::Rgba`].
#[cfg(feature = "gpui-ui")]
#[inline]
pub fn to_gpui_rgb(c: Color) -> gpui::Rgba {
    gpui::rgb(((u32::from(c.r)) << 16) | ((u32::from(c.g)) << 8) | u32::from(c.b))
}

/// Converts a [`Color`] to GPUI [`gpui::Hsla`].
#[cfg(feature = "gpui-ui")]
#[inline]
pub fn to_gpui_hsla(c: Color) -> gpui::Hsla {
    gpui::Hsla::from(to_gpui_rgb(c))
}

/// Keep native controls and text selection in sync with the operator console.
#[cfg(feature = "gpui-ui")]
pub fn sync_gpui_component_theme(studio: &StudioTheme, cx: &mut gpui::App) {
    let p = studio.palette;
    let mode = match studio.mode {
        ThemeMode::DarkStudio => gpui_component::ThemeMode::Dark,
        ThemeMode::WarmLight => gpui_component::ThemeMode::Light,
    };
    let theme = gpui_component::Theme::global_mut(cx);
    theme.mode = mode;
    theme.font_family = desk_family().into();
    theme.mono_font_family = mono_family().into();
    theme.radius = gpui::px(6.0);
    theme.radius_lg = gpui::px(9.0);
    theme.tile_radius = gpui::px(0.0);
    theme.shadow = false;
    theme.colors.background = to_gpui_hsla(p.arena_panel());
    theme.colors.border = to_gpui_hsla(p.arena_seam());
    theme.colors.drag_border = to_gpui_hsla(p.arena_teal_bright());
    theme.colors.popover = to_gpui_hsla(p.arena_header());
    theme.colors.popover_foreground = to_gpui_hsla(p.arena_text());
    theme.colors.foreground = to_gpui_hsla(p.arena_text());
    theme.colors.muted = to_gpui_hsla(p.arena_panel());
    theme.colors.muted_foreground = to_gpui_hsla(p.arena_muted());
    theme.colors.primary = to_gpui_hsla(p.arena_teal());
    theme.colors.primary_foreground = to_gpui_hsla(p.arena_active_clip_text());
    theme.colors.primary_hover = to_gpui_hsla(p.accent_hover());
    theme.colors.primary_active = to_gpui_hsla(p.arena_teal());
    theme.colors.secondary = to_gpui_hsla(p.arena_control());
    theme.colors.secondary_foreground = to_gpui_hsla(p.arena_text());
    theme.colors.secondary_hover = to_gpui_hsla(p.arena_control_hover());
    theme.colors.secondary_active = to_gpui_hsla(p.arena_control_hover());
    theme.colors.accent = to_gpui_hsla(p.arena_control());
    theme.colors.accent_foreground = to_gpui_hsla(p.arena_text());
    theme.colors.list = to_gpui_hsla(p.arena_panel());
    theme.colors.list_even = to_gpui_hsla(p.arena_clip_title());
    theme.colors.list_head = to_gpui_hsla(p.arena_header());
    theme.colors.list_hover = to_gpui_hsla(p.arena_control());
    theme.colors.list_active = to_gpui_hsla(p.arena_control_hover());
    theme.colors.list_active_border = to_gpui_hsla(p.arena_teal_bright());
    theme.colors.tab_bar = to_gpui_hsla(p.arena_header());
    theme.colors.tab_bar_segmented = to_gpui_hsla(p.arena_well());
    theme.colors.tab = gpui::transparent_black();
    theme.colors.tab_foreground = to_gpui_hsla(p.arena_muted());
    theme.colors.tab_active = to_gpui_hsla(p.arena_panel());
    theme.colors.tab_active_foreground = to_gpui_hsla(p.arena_text());
    theme.colors.input = to_gpui_hsla(p.hairline());
    theme.colors.selection = to_gpui_hsla_alpha(p.arena_teal(), 0.24);
    theme.colors.caret = to_gpui_hsla(p.arena_teal_bright());
    theme.colors.scrollbar = to_gpui_hsla(p.arena_well());
    theme.colors.scrollbar_thumb = to_gpui_hsla_alpha(p.arena_dim(), 0.72);
    theme.colors.scrollbar_thumb_hover = to_gpui_hsla(p.arena_muted());
    theme.colors.danger = to_gpui_hsla(p.arena_red());
    theme.colors.danger_hover = to_gpui_hsla(Color::hex(0xc52335));
    theme.colors.danger_active = to_gpui_hsla(Color::hex(0xaa1f34));
    theme.colors.danger_foreground = to_gpui_hsla(p.destructive_foreground);
    theme.colors.ring = to_gpui_hsla(p.arena_teal_bright());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_studio_tokens_match_spec_exact_hex() {
        let p = StudioPalette::DARK_STUDIO;
        assert_eq!(p.background, Color::hex(0x141413));
        assert_eq!(p.card, Color::hex(0x1c1c1a));
        assert_eq!(p.popover, Color::hex(0x242421));
        assert_eq!(p.border, Color::hex(0x2e2e2a));
        assert_eq!(p.foreground, Color::hex(0xfaf9f5));
        assert_eq!(p.muted_foreground, Color::hex(0xb0aea5));
        assert_eq!(p.secondary_foreground, Color::hex(0xe8e6dc));
        assert_eq!(p.primary, Color::hex(0xd97757));
        assert_eq!(p.primary_foreground, Color::hex(0x141413));
        assert_eq!(p.preview, Color::hex(0x6a9bcc));
        assert_eq!(p.preview_foreground, Color::hex(0x141413));
        assert_eq!(p.signal_ok, Color::hex(0x788c5d));
        assert_eq!(p.signal_ok_foreground, Color::hex(0x141413));
        assert_eq!(p.destructive, Color::hex(0xdc2626));
        assert_eq!(p.destructive_foreground, Color::hex(0xfaf9f5));
    }

    #[test]
    fn dark_studio_all_semantic_pairs_pass_wcag_aa() {
        let theme = StudioTheme::dark_studio();
        if let Err(errs) = theme.verify_wcag_aa() {
            panic!("DarkStudio WCAG AA failures:\n{}", errs.join("\n"));
        }

        // Verify exact blueprint-documented contrast ranges
        let p = theme.palette;
        assert!(p.foreground.contrast_ratio(p.background) > 17.0);
        assert!(p.primary_foreground.contrast_ratio(p.primary) >= 5.5);
        assert!(p.preview_foreground.contrast_ratio(p.preview) >= 6.0);
        assert!(p.signal_ok_foreground.contrast_ratio(p.signal_ok) >= 4.9);
        assert!(p.destructive_foreground.contrast_ratio(p.destructive) >= 4.5);
    }

    #[test]
    fn warm_light_all_semantic_pairs_pass_wcag_aa() {
        let theme = StudioTheme::warm_light();
        if let Err(errs) = theme.verify_wcag_aa() {
            panic!("WarmLight WCAG AA failures:\n{}", errs.join("\n"));
        }
        assert_eq!(theme.palette.background, Color::hex(0xfaf9f5));
        assert_eq!(theme.palette.card, Color::hex(0xe8e6dc));
        assert_eq!(theme.palette.foreground, Color::hex(0x141413));
    }

    #[test]
    fn redline_r2_light_text_on_accent_fills_fails_wcag_aa() {
        // Redline R2 proof: #faf9f5 on #d97757 / #6a9bcc / #788c5d fails 4.5:1 AA,
        // justifying mandatory #141413 foreground on filled accent buttons/badges.
        let light_fg = Color::hex(0xfaf9f5);
        let p = StudioPalette::DARK_STUDIO;

        let cr_primary = light_fg.contrast_ratio(p.primary);
        let cr_preview = light_fg.contrast_ratio(p.preview);
        let cr_signal_ok = light_fg.contrast_ratio(p.signal_ok);

        assert!(
            cr_primary < 4.5,
            "Expected #faf9f5 on #d97757 to fail AA, got {cr_primary:.2}"
        );
        assert!(
            cr_preview < 4.5,
            "Expected #faf9f5 on #6a9bcc to fail AA, got {cr_preview:.2}"
        );
        assert!(
            cr_signal_ok < 4.5,
            "Expected #faf9f5 on #788c5d to fail AA, got {cr_signal_ok:.2}"
        );
    }

    #[test]
    fn radius_and_font_stack_match_spec() {
        let theme = StudioTheme::dark_studio();
        assert_eq!(theme.radius.badge_px, 4.0);
        assert_eq!(theme.radius.control_px, 6.0);
        assert_eq!(theme.radius.panel_px, 8.0);
        assert_eq!(theme.fonts.display, "Poppins");
        assert_eq!(theme.fonts.ui_sans, "Inter");
        assert_eq!(theme.fonts.cjk_fallback, "Noto Sans CJK SC");
        assert_eq!(theme.fonts.mono_telemetry, "JetBrains Mono");
        assert_eq!(theme.fonts.serif_editorial, "Lora");
    }
}

#[cfg(test)]
mod console_contrast {
    use super::*;

    #[test]
    fn desktop_type_is_pixel_aligned_monotonic_and_bounded() {
        for scale in [1., 1.25, 1.5, 1.75, 2., 2.25, 3.] {
            for width in [960., 1200., 1600., 3440.] {
                for base in [8., 8.5, 9., 9.5, 10., 10.5, 11., 11.5, 12., 14., 18.] {
                    for fixed in [true, false] {
                        let [dense, normal, large] = [
                            TextDensity::Compact,
                            TextDensity::Standard,
                            TextDensity::Large,
                        ]
                        .map(|density| DeskType::new(density, width, scale).size(base, fixed));
                        assert!(dense <= normal && normal <= large);
                        assert!(normal >= 10. && large <= base.max(11.) + 2.51);
                        assert!(fixed || normal >= 10.6);
                        for value in [dense, normal, large] {
                            let pixels = scale * value;
                            assert!((pixels - pixels.round()).abs() < 0.0001);
                        }
                        if fixed && width == 960. {
                            assert!(large <= base.max(11.) + 0.5);
                        }
                    }
                }
            }
        }
        let fallback = DeskType::new(TextDensity::default(), f32::NAN, f32::NAN);
        assert_eq!(fallback.size(f32::NAN, false), 13.);
    }

    #[test]
    fn small_console_labels_have_extra_contrast_even_on_hover() {
        for p in [StudioPalette::DARK_STUDIO, StudioPalette::WARM_LIGHT] {
            for bg in [
                p.arena_control_hover(),
                p.arena_control(),
                p.arena_seam(),
                p.arena_well(),
            ] {
                for (fg, minimum) in [
                    (p.arena_text(), 9.),
                    (p.arena_muted(), 6.5),
                    (p.arena_dim(), 5.5),
                ] {
                    assert!(fg.contrast_ratio(bg) >= minimum, "{fg} on {bg}");
                }
            }
        }
    }

    #[test]
    fn active_controls_and_labels_readable_on_both_desks() {
        for mode in [ThemeMode::DarkStudio, ThemeMode::WarmLight] {
            for accent in Accent::ALL {
                let mut theme = StudioTheme::new(mode);
                theme.palette.accent = accent;
                let p = theme.palette;
                for fill in [p.arena_teal(), p.accent_hover(), p.arena_amber()] {
                    assert!(p.arena_active_clip_text().contrast_ratio(fill) >= 4.5);
                }
                assert!(p.destructive_foreground.contrast_ratio(p.arena_red()) >= 4.5);
                for bg in [
                    p.arena_header(),
                    p.arena_panel(),
                    p.arena_control(),
                    p.arena_control_hover(),
                    p.arena_well(),
                    p.arena_menu_bar(),
                    p.arena_clip_title(),
                    p.arena_seam(),
                ] {
                    for fg in [
                        p.arena_text(),
                        p.arena_muted(),
                        p.arena_dim(),
                        p.arena_teal_bright(),
                        p.arena_amber_text(),
                        p.arena_red_text(),
                    ] {
                        let ratio = fg.contrast_ratio(bg);
                        assert!(
                            ratio >= 4.5,
                            "{mode:?} {accent:?}: {fg} on {bg} = {ratio:.2}"
                        );
                    }
                }
                theme.toggle_mode();
                assert_eq!(theme.palette.accent, accent);
            }
        }
    }
}
