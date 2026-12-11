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
        ((self.r as u32) << 24)
            | ((self.g as u32) << 16)
            | ((self.b as u32) << 8)
            | (self.a as u32)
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

/// Complete ShadCN + VoidCast semantic palette tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StudioPalette {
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
        *self = Self::new(next);
    }

    /// Tight Pro-Studio dock corner radius (`1px` hairline edge-to-edge panels).
    #[inline]
    pub const fn pro_dock_radius_px(&self) -> f32 {
        1.0
    }

    /// Tight Pro-Studio inner control radius (`3px`).
    #[inline]
    pub const fn pro_control_radius_px(&self) -> f32 {
        3.0
    }

    /// Micro Pro-Studio indicator radius (`2px`).
    #[inline]
    pub const fn pro_badge_radius_px(&self) -> f32 {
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
    /// Deep recessed well background (`#0b0b0d` in dark mode) for monitor surrounds,
    /// fader grooves, and waveform tracks.
    #[inline]
    pub const fn well_bg(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x0b0b0d)
        } else {
            Color::hex(0xefede4)
        }
    }

    /// App base carbon surface (`#131316` in dark mode).
    #[inline]
    pub const fn app_base(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x131316)
        } else {
            Color::hex(0xf6f4ec)
        }
    }

    /// Subtle darker recessed surface (`#101013` in dark mode).
    #[inline]
    pub const fn inset_bg(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x101013)
        } else {
            Color::hex(0xeae7dd)
        }
    }

    /// Studio panel body surface (`#1a1a1e` in dark mode).
    #[inline]
    pub const fn panel_bg(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x1a1a1e)
        } else {
            self.card
        }
    }

    /// Panel header bar surface (`#212126` in dark mode).
    #[inline]
    pub const fn panel_header_bg(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x212126)
        } else {
            Color::hex(0xe2dfd4)
        }
    }

    /// Panel header top gradient stop (`#25252b` in dark mode).
    #[inline]
    pub const fn panel_header_top(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x25252b)
        } else {
            Color::hex(0xeae7dd)
        }
    }

    /// Panel header bottom gradient stop (`#1c1c21` in dark mode).
    #[inline]
    pub const fn panel_header_bottom(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x1c1c21)
        } else {
            Color::hex(0xdcd9cd)
        }
    }

    /// 1px top specular highlight for panel headers (`#2f2f37` in dark mode).
    #[inline]
    pub const fn panel_specular(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x2f2f37)
        } else {
            Color::hex(0xffffff)
        }
    }

    /// 1px bottom seam below panel headers (`#0c0c0e` in dark mode).
    #[inline]
    pub const fn panel_seam(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x0c0c0e)
        } else {
            Color::hex(0xc9c5b7)
        }
    }

    /// Tactile hardware keycap surface (`#28282f` in dark mode).
    #[inline]
    pub const fn control_bg(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x28282f)
        } else {
            Color::hex(0xdfdcd0)
        }
    }

    /// Tactile hardware keycap top gradient stop (`#2e2e36` in dark mode).
    #[inline]
    pub const fn keycap_top(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x2e2e36)
        } else {
            Color::hex(0xebe8de)
        }
    }

    /// Tactile hardware keycap bottom gradient stop (`#222228` in dark mode).
    #[inline]
    pub const fn keycap_bottom(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x222228)
        } else {
            Color::hex(0xd7d3c6)
        }
    }

    /// 1px top specular highlight for machined keycaps (`#3b3b45` in dark mode).
    #[inline]
    pub const fn keycap_highlight(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x3b3b45)
        } else {
            Color::hex(0xfaf8f2)
        }
    }

    /// Crisp silver primary typography (`#e4e4e8` in dark mode).
    #[inline]
    pub const fn silver_primary(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0xe4e4e8)
        } else {
            self.foreground
        }
    }

    /// Muted steel secondary typography (`#92929d` in dark mode).
    #[inline]
    pub const fn steel_secondary(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x92929d)
        } else {
            self.muted_foreground
        }
    }

    /// Subtle tertiary steel typography (`#5a5a65` in dark mode).
    #[inline]
    pub const fn steel_tertiary(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x5a5a65)
        } else {
            Color::hex(0x828077)
        }
    }

    /// Subtle structural 1px hairline separator (`#2c2c33` in dark mode).
    #[inline]
    pub const fn hairline(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x2c2c33)
        } else {
            self.border
        }
    }

    /// Neutral steel slate accent (`#8d96a5` in dark mode).
    #[inline]
    pub const fn cat_slate(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x8d96a5)
        } else {
            Color::hex(0x475569)
        }
    }

    /// Muted steel blue accent (`#6a9bcc`).
    #[inline]
    pub const fn cat_cyan(&self) -> Color {
        self.preview
    }

    /// Muted warm terracotta accent (`#d97757`).
    #[inline]
    pub const fn cat_amber(&self) -> Color {
        self.primary
    }

    /// Neutral graphite secondary accent (eliminates carnival purple).
    #[inline]
    pub const fn cat_violet(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x92929d)
        } else {
            Color::hex(0x57554e)
        }
    }

    // -------------------------------------------------------------------------
    // Resolume Arena 7 Native Industrial Chrome Tokens
    // -------------------------------------------------------------------------

    /// Structural 2px splitters & 1px cell grid seams (`#0b0b0b`).
    #[inline]
    pub const fn arena_seam(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x0b0b0b)
        } else {
            Color::hex(0xc6c2b4)
        }
    }

    /// Recessed slider tracks, empty clip slots, and monitor wells (`#131313`).
    #[inline]
    pub const fn arena_well(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x131313)
        } else {
            Color::hex(0xefede4)
        }
    }

    /// Flush dock panel background — authentic Resolume charcoal (`#1e1e1e`).
    #[inline]
    pub const fn arena_panel(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x1e1e1e)
        } else {
            Color::hex(0xe8e5db)
        }
    }

    /// Flat 20px dock panel title bar background (`#292929`).
    #[inline]
    pub const fn arena_header(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x292929)
        } else {
            Color::hex(0xddd9cd)
        }
    }

    /// Top 22px native menu bar & matrix footer background (`#242424`).
    #[inline]
    pub const fn arena_menu_bar(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x242424)
        } else {
            Color::hex(0xe2dfd4)
        }
    }

    /// Inactive clip cell bottom title strip (`#262626`).
    #[inline]
    pub const fn arena_clip_title(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x262626)
        } else {
            Color::hex(0xdad6ca)
        }
    }

    /// Flat industrial control button background (`#2f2f2f`).
    #[inline]
    pub const fn arena_control(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x2f2f2f)
        } else {
            Color::hex(0xd5d1c4)
        }
    }

    /// Hovered flat industrial control button (`#3c3c3c`).
    #[inline]
    pub const fn arena_control_hover(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x3c3c3c)
        } else {
            Color::hex(0xc9c4b6)
        }
    }

    /// Iconic Resolume Arena seafoam-teal (`#2f9e8f`) for slider fills, active clips, toggles & playheads.
    #[inline]
    pub const fn arena_teal(&self) -> Color {
        Color::hex(0x2f9e8f)
    }

    /// Bright leading edge & focus border (`#45c4b0`).
    #[inline]
    pub const fn arena_teal_bright(&self) -> Color {
        Color::hex(0x45c4b0)
    }

    /// VoidCast signature subtle amber accent for Preview/Secondary highlight (`#d97757`).
    #[inline]
    pub const fn arena_amber(&self) -> Color {
        self.primary
    }

    /// Broadcast red strictly for ON-AIR tally & CDJ ON-AIR flag (`#dc2626`).
    #[inline]
    pub const fn arena_red(&self) -> Color {
        self.destructive
    }

    /// Crisp industrial primary label (`#dcdcdc`).
    #[inline]
    pub const fn arena_text(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0xdcdcdc)
        } else {
            self.foreground
        }
    }

    /// Muted secondary label (`#8e8e8e`).
    #[inline]
    pub const fn arena_muted(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x8e8e8e)
        } else {
            self.muted_foreground
        }
    }

    /// Dim tertiary label (`#5c5c5c`).
    #[inline]
    pub const fn arena_dim(&self) -> Color {
        if self.background.r < 0x40 {
            Color::hex(0x5c5c5c)
        } else {
            Color::hex(0x828077)
        }
    }

    /// Crisp dark text on `#2f9e8f` teal active clip title strip (`#0f0f0f`).
    #[inline]
    pub const fn arena_active_clip_text(&self) -> Color {
        Color::hex(0x0f0f0f)
    }
}

/// Subtle vertical linear gradient for panel headers (`#25252b -> #1c1c21`).
#[cfg(feature = "gpui-ui")]
#[inline]
pub fn panel_header_gradient(p: StudioPalette) -> gpui::Background {
    gpui::linear_gradient(
        180.0,
        gpui::linear_color_stop(to_gpui_hsla(p.panel_header_top()), 0.0),
        gpui::linear_color_stop(to_gpui_hsla(p.panel_header_bottom()), 1.0),
    )
}

/// Subtle vertical linear gradient for machined hardware keycaps (`#2e2e36 -> #222228`).
#[cfg(feature = "gpui-ui")]
#[inline]
pub fn keycap_gradient(p: StudioPalette) -> gpui::Background {
    gpui::linear_gradient(
        180.0,
        gpui::linear_color_stop(to_gpui_hsla(p.keycap_top()), 0.0),
        gpui::linear_color_stop(to_gpui_hsla(p.keycap_bottom()), 1.0),
    )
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

/// Synchronizes `gpui-component` global theme tokens with VoidCast's Resolume Arena 7 [`StudioTheme`]
/// so `Resizable`, `TabBar`, `PopupMenu`, `Tooltip`, and `Scrollbar` share flush `0px` industrial chrome.
#[cfg(feature = "gpui-ui")]
pub fn sync_gpui_component_theme(studio: &StudioTheme, cx: &mut gpui::App) {
    let p = studio.palette;
    let mode = match studio.mode {
        ThemeMode::DarkStudio => gpui_component::ThemeMode::Dark,
        ThemeMode::WarmLight => gpui_component::ThemeMode::Light,
    };
    let theme = gpui_component::Theme::global_mut(cx);
    theme.mode = mode;
    theme.radius = gpui::px(1.0);
    theme.radius_lg = gpui::px(0.0);
    theme.window_radius = gpui::px(0.0);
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
    theme.colors.primary_hover = to_gpui_hsla(p.arena_teal_bright());
    theme.colors.primary_active = to_gpui_hsla(p.arena_teal());
    theme.colors.secondary = to_gpui_hsla(p.arena_control());
    theme.colors.secondary_foreground = to_gpui_hsla(p.arena_text());
    theme.colors.secondary_hover = to_gpui_hsla(p.arena_control_hover());
    theme.colors.secondary_active = to_gpui_hsla(p.arena_control_hover());
    theme.colors.accent = to_gpui_hsla(p.arena_control());
    theme.colors.accent_foreground = to_gpui_hsla(p.arena_text());
    theme.colors.tab_bar = to_gpui_hsla(p.arena_header());
    theme.colors.tab_bar_segmented = to_gpui_hsla(p.arena_well());
    theme.colors.tab = gpui::transparent_black();
    theme.colors.tab_foreground = to_gpui_hsla(p.arena_muted());
    theme.colors.tab_active = to_gpui_hsla(p.arena_panel());
    theme.colors.tab_active_foreground = to_gpui_hsla(p.arena_text());
    theme.colors.input = to_gpui_hsla(p.arena_well());
    theme.colors.caret = to_gpui_hsla(p.arena_teal_bright());
    theme.colors.scrollbar = to_gpui_hsla(p.arena_well());
    theme.colors.scrollbar_thumb = to_gpui_hsla(p.arena_control());
    theme.colors.scrollbar_thumb_hover = to_gpui_hsla(p.arena_control_hover());
    theme.colors.danger = to_gpui_hsla(p.arena_red());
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
