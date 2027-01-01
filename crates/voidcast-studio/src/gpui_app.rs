//! Native Resolume Arena 7 Industrial Desktop Application (`gpui` + `gpui-component`).
//!
//! Zero WebView, Zero Chromium, Zero ShadCN rounded cards.
//! Wired 100% end-to-end to real engines:
//! - `voidcast_native::media::LocalMediaPlayer` (PNG/JPG/GIF/HAP/FFmpeg -> `upload_layer_texture`)
//! - `voidcast_native::renderer::OffscreenStageRenderer` (RTX 3050 DX12 + 4-corner Slice Warp)
//! - `crate::real_midi::{RealMidiHost, UserMidiRouter}` (OS hardware `midir` + MIDI Learn + LED)
//! - `crate::real_net_sync::RealNetSyncHub` (UDP Pro DJ Link / StageLinQ / OSC / Art-Net)
//! - `crate::file_browser::LocalFileBrowser` (real OS filesystem explorer)
//! - `crate::stage_output::{StageOutputChannel, enumerate_displays}` (real multi-monitor output)

#[cfg(windows)]
mod capture_input;
#[cfg(target_os = "macos")]
#[path = "gpui_app/capture_input/mac.rs"]
mod capture_input;
mod audio_meter;
#[cfg(any(windows, target_os = "macos"))]
mod reaction;
mod clip_inspector;
mod placement;
mod pad_actions;
mod context_ui;
mod clip_menu;
mod column_menu;
mod pad_cell;
mod press;
mod region;
mod dock_tabs;
use press::{StableButton, StageControl};
mod pad_properties;
use pad_actions::Action as PadAction;
mod link;
mod console;
mod deck_strip;
mod welcome;
mod settings;
mod output_settings;
mod audio_processing;
mod conversion;
mod domo;
mod metronome;
mod guide;
mod keymap;
use guide::Spot;
mod drum;
pub(crate) mod window_move;
mod exchange;
mod fx_history;
mod fx_browser;
mod fx_shelf;
mod fx_sequence;
mod inputs;
mod layer_strip;
mod last_picture;
mod live;
mod lyric_editor;
mod midi_banks;
mod midi_feedback;
mod midi_memory;
mod practice_launch;

use practice_launch::PracticeLaunch;
mod recommendations;
mod file_shelf;
mod about;
mod hardware_meter;
mod deck_tabs;
mod monitors;
mod ndi_rate;
mod ndi_meter;
mod ndi_output;
mod ndi_input;
#[cfg(target_os = "macos")]
pub(crate) use ndi_input::check_discovery;
mod on_air;
mod resolume_import;
mod routing;
mod show_guard;
mod show_library;
mod spout;
mod still_bank;
mod user_files;
#[cfg(windows)]
mod tally;

use crate::preferences::{Layout, Panel, Preferences, studio_dir};
use console::Drawer;
use exchange::Exchange;
use routing::NetworkPanel;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(not(target_os = "macos"))]
use gpui::WindowDecorations;
use gpui::{
    AnyElement, App, BoxShadow, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    ImageSource, KeyDownEvent, ObjectFit, PathPromptOptions, Render, RenderImage, SharedString,
    Window, WindowBounds, WindowOptions, div, img, point, prelude::*, px, size,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use context_ui::StudioMenuExt as _;
use gpui_component::resizable::{h_resizable, resizable_panel};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Root, Sizable as _, h_flex, v_flex};

use crate::dj_assist::{DjCoach, DjHint, DjHintKind};
use crate::file_browser::{FileEntryKind, LocalFileBrowser, collect_media_files_recursive};
use crate::gpu_preview::{GpuPreviewPipeline, load_png_as_render_image};
use crate::i18n::{Locale, Strings, strings};
use crate::icons::{StudioAssets, icon_svg};
use crate::real_midi::{
    MidiAction, MidiBindMode, MidiBinding, MidiMsgKind, MidiRouting, MidiTarget, RealMidiHost,
    UserMidiRouter,
};
use crate::real_net_sync::{LiveNetSyncSnapshot, NetDeckProtocol, RealNetSyncHub, ReceiveState};
use crate::smart_assist::TrackRole;
use crate::stage_output::{DisplayTarget, StageOutputChannel, enumerate_displays};
use crate::telemetry::TelemetryBank;
use crate::theme::{
    Color, StudioPalette, StudioTheme, sync_gpui_component_theme, to_gpui_hsla_alpha, to_gpui_rgb,
};
use crate::widgets::{
    CompactFaderSpec, ParamDragId, RecessedSliderSpec, RotaryKnobSpec, compact_inline_fader,
    horizontal_crossfader, interactive_clip_timeline, interactive_slice_warp_canvas,
    recessed_slider, rotary_knob_widget,
};
use crate::win_icon;
use crate::workspace::{
    ArenaBrowserTab, ArenaInspectorTab, BlendMode, ClipPlayMode, CrossfaderBus, DECK_COLUMNS,
    EffectClipKind, ModSource, OutputSlice, STAGE_LAYERS, StudioMode, StudioWorkspace,
    TRACK_COLOR_PALETTE, track_index_for_layer,
};

#[cfg(target_os = "macos")]
mod mac_practice;

#[cfg(target_os = "macos")]
mod mac_window {
    use super::VoidCastStudioView;
    use gpui::{AnyWindowHandle, App, KeyBinding, Menu, MenuItem, WeakEntity};

    gpui::actions!(voidcast, [CloseStudio, QuitStudio]);

    pub(super) fn menu(english: bool, cx: &App) {
        let mut menus = vec![
            Menu {
                name: "VoidCast".into(),
                items: vec![MenuItem::action(
                    crate::msg::get(english, crate::msg::desk::QUIT_VOIDCAST),
                    QuitStudio,
                )],
            },
            Menu {
                name: (crate::msg::get(english, crate::msg::desk::FILE)).into(),
                items: vec![MenuItem::action(
                    crate::msg::get(english, crate::msg::desk::CLOSE_WINDOW),
                    CloseStudio,
                )],
            },
        ];
        if let Some(practice) = super::mac_practice::menu(english) {
            menus.push(practice);
        }
        cx.set_menus(menus);
    }

    fn request_close(main: AnyWindowHandle, owner: WeakEntity<VoidCastStudioView>, cx: &mut App) {
        // The shortcut may arrive while GPUI still borrows the main window.
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| {
                let allowed = owner
                    .update(cx, |studio, cx| studio.allow_studio_close(cx))
                    .unwrap_or(false);
                if allowed {
                    window.remove_window();
                } else {
                    window.activate_window();
                }
            });
        });
    }

    pub(super) fn install(
        main: AnyWindowHandle,
        owner: WeakEntity<VoidCastStudioView>,
        english: bool,
        cx: &mut App,
    ) {
        cx.bind_keys([
            KeyBinding::new("cmd-w", CloseStudio, None),
            KeyBinding::new("cmd-q", QuitStudio, None),
        ]);
        super::mac_practice::install(main, owner.clone(), cx);
        let studio = owner.clone();
        cx.on_action(move |_: &CloseStudio, cx| {
            if cx.active_window() == Some(main) {
                request_close(main, studio.clone(), cx);
            }
        });
        cx.on_action(move |_: &QuitStudio, cx| request_close(main, owner.clone(), cx));
        menu(english, cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    }
}

/// 4 Broadcast Layers displayed top-to-bottom (`L4 全局特效`, `L3 空间光束`, `L2 几何律动`, `L1 主背景`).
const VISIBLE_COLS: usize = DECK_COLUMNS as usize;
const LAYER_STRIP_WIDTH_PX: f32 = 220.0;
const STOP_COLUMN_PX: f32 = crate::workspace::ON_AIR_MIN_HIT_TARGET_PX;
const SPLASH_DURATION_SECS: f32 = 2.0;
const LOGO_PNG_BYTES: &[u8] = include_bytes!("../../../assets/brand/voidcast-logo.png");

/// Controls whether the application boots through the animated GPU Splash Screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartupMode {
    AnimatedSplash,
    DemoSplash72,
    NoSplash,
}

#[inline]
const fn shader_title(shader_id: u8, s: &Strings) -> &'static str {
    s.shader_names_short[(shader_id % crate::workspace::SHADER_COUNT) as usize]
}

#[derive(Clone, Debug)]
struct FxDrag {
    kind: u8,
    project: u64,
}

#[inline]
const fn fx_clip_title(fx: EffectClipKind, s: &Strings) -> &'static str {
    match fx {
        EffectClipKind::Rack(kind) if (kind as usize) < crate::fx::COUNT => {
            s.browser_effects[kind as usize].0
        }
        EffectClipKind::Rack(_) => "FX",
        _ => match fx.code() {
            Some(code) => s.fx_clip_names[code as usize],
            None => "FX",
        },
    }
}

#[inline]
const fn ui_layer_name(model_layer_idx: usize, s: &Strings) -> &'static str {
    match model_layer_idx {
        0 => s.layer_names[0],
        1 => s.layer_names[1],
        3 => s.layer_names[2],
        4 => s.layer_names[3],
        _ => s.layer_names[1],
    }
}

#[inline]
const fn localized_blend_label(blend: BlendMode, s: &Strings) -> &'static str {
    match blend {
        BlendMode::Alpha => s.blend_alpha,
        BlendMode::Add => s.blend_add,
        BlendMode::Screen => s.blend_screen,
        BlendMode::Multiply => s.blend_multiply,
        BlendMode::FiftyAdd => s.blend_50add,
        BlendMode::LumaKey => s.blend_luma_key,
    }
}

fn clip_time(seconds: f32) -> String {
    let ticks = (f64::from(seconds.max(0.)) * 100.).round() as u64;
    format!(
        "{:02}:{:02}.{:02}",
        ticks / 6000,
        ticks / 100 % 60,
        ticks % 100
    )
}

#[inline]
fn format_smpte(total_frames: u64, fps: f32) -> String {
    let fps_u = (fps.round() as u64).max(24);
    let ff = total_frames % fps_u;
    let total_sec = total_frames / fps_u;
    let ss = total_sec % 60;
    let mm = (total_sec / 60) % 60;
    let hh = (total_sec / 3600) % 24;
    format!("{hh:02}:{mm:02}:{ss:02}:{ff:02}")
}

#[inline]
fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{:.1} GiB", bytes as f64 / 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[inline]
fn format_rate(bytes: u64) -> String {
    format!("{}/s", format_bytes(bytes))
}

#[inline]
fn flat_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    bg: Color,
    fg: Color,
    border: Color,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_center()
        .gap(px(3.0))
        .bg(to_gpui_rgb(bg))
        .text_color(to_gpui_rgb(fg))
        .border_1()
        .border_color(to_gpui_rgb(border))
        .rounded(px(4.0))
        .px(px(5.0))
        .py(px(1.5))
        .text_size(crate::theme::compact_px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .flex_shrink_0()
        .cursor_pointer()
        .child(label.into())
}

#[inline]
fn arena_square_btn(
    id: impl Into<SharedString>,
    size_px: f32,
    bg: Color,
    border: Color,
) -> gpui::Stateful<Div> {
    div()
        .id(id.into())
        .w(px(size_px))
        .h(px(size_px))
        .flex()
        .items_center()
        .justify_center()
        .bg(to_gpui_rgb(bg))
        .border_1()
        .border_color(to_gpui_rgb(border))
        .rounded(px(1.0))
        .flex_shrink_0()
        .cursor_pointer()
}

#[inline]
fn led_dot(active: bool, on_color: Color, p: StudioPalette) -> Div {
    div()
        .w(px(6.0))
        .h(px(6.0))
        .rounded(px(3.0))
        .bg(to_gpui_rgb(if active { on_color } else { p.arena_well() }))
        .border_1()
        .border_color(to_gpui_rgb(if active { on_color } else { p.arena_seam() }))
        .flex_shrink_0()
}

/// Short headers leave vertical room for faders on laptop displays.
fn arena_panel_header(
    title: impl Into<SharedString>,
    right_el: Option<AnyElement>,
    p: StudioPalette,
) -> Div {
    let mut bar = h_flex()
        .w_full()
        .h(px(20.0))
        .flex_shrink_0()
        .bg(to_gpui_rgb(p.arena_header()))
        .border_b_1()
        .border_color(to_gpui_rgb(p.arena_seam()))
        .px(px(8.0))
        .gap(px(6.))
        .justify_between()
        .items_center()
        .child(
            div()
                .min_w_0()
                .text_size(crate::theme::ui_px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(to_gpui_rgb(p.arena_text()))
                .truncate()
                .child(title.into()),
        );
    if let Some(r) = right_el {
        bar = bar.child(r);
    }
    bar
}

/// Collapsible section in the inspector.
fn arena_section_header(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    expanded: bool,
    right_label: Option<SharedString>,
    p: StudioPalette,
) -> gpui::Stateful<Div> {
    let mut row = h_flex()
        .id(id.into())
        .w_full()
        .h(px(20.0))
        .flex_shrink_0()
        .bg(to_gpui_rgb(p.arena_header()))
        .border_t_1()
        .border_b_1()
        .border_color(to_gpui_rgb(p.arena_seam()))
        .px(px(7.0))
        .justify_between()
        .gap(px(7.))
        .items_center()
        .cursor_pointer()
        .hover(move |s| s.bg(to_gpui_rgb(p.arena_control_hover())))
        .child(
            h_flex()
                .flex_1().min_w_0().overflow_hidden().whitespace_nowrap()
                .items_center()
                .gap(px(6.0))
                .child(icon_svg(
                    if expanded {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    },
                    px(10.0),
                    p.arena_muted(),
                ))
                .child(
                    div()
                        .min_w_0()
                        .text_size(crate::theme::ui_px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .child(title.into()),
                ),
        );
    if let Some(rl) = right_label {
        row = row.child(
            div()
                .flex_shrink_0().whitespace_nowrap()
                .font_family(crate::theme::mono_family())
                .text_size(crate::theme::ui_px(10.0))
                .text_color(to_gpui_rgb(p.arena_teal_bright()))
                .child(rl),
        );
    }
    row
}

fn default_user_midi_router() -> UserMidiRouter {
    fn make_cc(ch: u8, num: u8, target: MidiTarget) -> MidiBinding {
        MidiBinding {
            channel: ch,
            kind: MidiMsgKind::ControlChange,
            number: num,
            mode: MidiBindMode::Absolute,
            pickup: true,
            invert: false,
            min: 0.0,
            max: 1.0,
            target,
            led_active_vel: 127,
            led_idle_vel: 12,
        }
    }
    fn make_note(ch: u8, num: u8, target: MidiTarget) -> MidiBinding {
        MidiBinding {
            channel: ch,
            kind: MidiMsgKind::NoteOn,
            number: num,
            mode: MidiBindMode::Value,
            pickup: false,
            invert: false,
            min: 0.0,
            max: 1.0,
            target,
            led_active_vel: 127,
            led_idle_vel: 12,
        }
    }

    let mut router = UserMidiRouter::new();
    router.upsert_binding(make_cc(1, 14, MidiTarget::MasterOpacity));
    router.upsert_binding(make_cc(1, 15, MidiTarget::Crossfader));
    router.upsert_binding(make_cc(1, 1, MidiTarget::LayerOpacity(0)));
    router.upsert_binding(make_cc(1, 2, MidiTarget::LayerOpacity(1)));
    router.upsert_binding(make_cc(1, 3, MidiTarget::LayerOpacity(3)));
    router.upsert_binding(make_cc(1, 4, MidiTarget::LayerOpacity(4)));
    for k in 0..8usize {
        router.upsert_binding(make_cc(1, 48 + k as u8, MidiTarget::DashboardKnob(k)));
    }
    for col in 0..6u8 {
        router.upsert_binding(make_note(1, col, MidiTarget::ClipTrigger(0, col as usize)));
        router.upsert_binding(make_note(
            1,
            16 + col,
            MidiTarget::ClipTrigger(1, col as usize),
        ));
        router.upsert_binding(make_note(
            1,
            32 + col,
            MidiTarget::ClipTrigger(3, col as usize),
        ));
        router.upsert_binding(make_note(
            1,
            48 + col,
            MidiTarget::ClipTrigger(4, col as usize),
        ));
        router.upsert_binding(make_note(
            1,
            64 + col,
            MidiTarget::ColumnTrigger(col as usize),
        ));
    }
    router.upsert_binding(make_note(1, 80, MidiTarget::BpmTap));
    router.upsert_binding(make_note(1, 82, MidiTarget::Blackout));
    router.upsert_binding(make_note(1, 83, MidiTarget::Freeze));
    router.bind_default_drums();
    router
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FxScope {
    Composition,
    Layer,
    Clip,
}

/// A rendered control belongs to one rack, not whichever rack is selected at click time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FxTarget {
    Program,
    Preview,
    Layer(usize),
    Clip {
        layer: u16,
        column: u16,
        source: u64,
    },
}

#[derive(Clone, Copy)]
enum FxEdit {
    Browse(&'static str, &'static str),
    Bypass,
    Remove,
    Blend,
    Modulate,
    Listen(crate::fx::Trigger),
    Sequence(crate::fx::sequence::Sequence, crate::fx::sequence::Sequence),
    Opacity(f32),
    Param(f32),
}

fn fx_identity(key: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

impl FxScope {
    fn resolve(self, ws: &StudioWorkspace) -> Option<FxTarget> {
        let arena = &ws.arena;
        if arena.audition.draft.is_some() {
            return (self == Self::Composition).then_some(FxTarget::Preview);
        }
        match self {
            Self::Composition => Some(FxTarget::Program),
            Self::Layer => track_index_for_layer(arena.selected_layer).map(FxTarget::Layer),
            Self::Clip => {
                if ws.edit_pad().is_some() {
                    return None;
                }
                let (layer, column) = arena.selected_clip?;
                let start = ws.deck_start();
                if usize::from(layer) != arena.selected_layer
                    || !STAGE_LAYERS.contains(&layer)
                    || !(start..start + DECK_COLUMNS).contains(&column)
                {
                    return None;
                }
                let slot = ws.clip_matrix.slot(layer, column)?;
                if !slot.has_media
                    || slot.effect_clip.is_some()
                    || slot.offline_path.is_some()
                    || (slot.shader_kind.is_none() && slot.media_path.is_none())
                {
                    return None;
                }
                // Slot IDs identify coordinates and survive replacement of the source.
                let source = fx_identity((slot.shader_kind, &slot.media_path));
                Some(FxTarget::Clip {
                    layer,
                    column,
                    source,
                })
            }
        }
    }
}

impl FxTarget {
    fn rack(self, ws: &StudioWorkspace) -> Option<&crate::fx::Rack> {
        match self {
            Self::Program | Self::Preview => Some(ws.edited_rack()),
            Self::Layer(track) => ws.arena.layer_effects.get(track),
            Self::Clip { layer, column, .. } => {
                Some(&ws.clip_matrix.slot(layer, column)?.clip_effects)
            }
        }
    }

    fn rack_mut(self, ws: &mut StudioWorkspace) -> Option<&mut crate::fx::Rack> {
        match self {
            Self::Program | Self::Preview => ws.edited_rack_mut(self == Self::Preview),
            Self::Layer(track) => ws.arena.layer_effects.get_mut(track),
            Self::Clip { layer, column, .. } => {
                Some(&mut ws.clip_matrix.slot_mut(layer, column)?.clip_effects)
            }
        }
    }

    fn edit(self, scope: FxScope, ws: &mut StudioWorkspace, kind: u8, edit: FxEdit) -> bool {
        if scope.resolve(ws) != Some(self) {
            return false;
        }
        // Reject stale or locked controls before touching the draft's compare/next-beat state.
        let index = self
            .rack(ws)
            .and_then(|rack| rack.iter().position(|slot| slot.kind_id == kind));
        if ws.mode == StudioMode::OnAir
            && (index.is_none() || !matches!(edit, FxEdit::Browse(..) | FxEdit::Bypass))
        {
            return false;
        }
        let Some(index) = index else {
            let FxEdit::Browse(name, category) = edit else {
                return false;
            };
            let Some(mut slot) = crate::fx::new_slot(kind) else {
                return false;
            };
            let Some(rack) = self.rack_mut(ws) else {
                return false;
            };
            slot.name = name;
            slot.param_summary = category;
            if matches!(kind, 8 | 9) {
                slot.mod_source = ModSource::Bpm;
            }
            rack.insert(0, slot);
            return true;
        };
        let Some(rack) = self.rack_mut(ws) else {
            return false;
        };
        let slot = &mut rack[index];
        match edit {
            FxEdit::Browse(..) | FxEdit::Bypass => slot.bypassed = !slot.bypassed,
            FxEdit::Blend => slot.blend_mode = slot.blend_mode.next(),
            FxEdit::Modulate => slot.mod_source = slot.mod_source.cycle(),
            FxEdit::Listen(trigger) => slot.trigger = trigger,
            FxEdit::Sequence(before, after) => {
                if slot.sequence != before || !after.valid() { return false; }
                slot.sequence = after;
            },
            FxEdit::Opacity(value) => slot.opacity = value,
            FxEdit::Param(value) => slot.param_value = value,
            FxEdit::Remove => {
                rack.remove(index);
            }
        }
        true
    }

    fn apply_preset(self, scope: FxScope, ws: &mut StudioWorkspace, rack: crate::fx::Rack) -> bool {
        if scope.resolve(ws) != Some(self) || ws.mode == StudioMode::OnAir {
            return false;
        }
        if scope == FxScope::Composition {
            return ws.audition_rack(rack);
        }
        if !crate::fx::validate(&rack) {
            return false;
        }
        let Some(current) = self.rack_mut(ws) else {
            return false;
        };
        *current = rack;
        true
    }
}

fn next_fx_name(base: &str, entries: &[crate::fx::library::Entry]) -> String {
    fx_shelf::unique_preset_name(base, entries)
}

#[derive(Default)]
struct MidiPorts {
    inputs: Vec<String>,
    outputs: Vec<String>,
    scanning: bool,
    next_scan: Option<Instant>,
}

fn midi_mapping_active(ws: &StudioWorkspace, preflight_open: bool) -> bool {
    ws.mode == StudioMode::Authoring && !preflight_open && ws.arena.show_midi_map
}

// MIDI callbacks and OSC datagrams can land between the last modal tick and
// the click that resumes the desk. Consume that final ambiguous batch without
// committing it. A deliberate end-of-Learn drains both queues at the click.
fn performance_batch(route: MidiRouting, ready: &mut bool) -> MidiRouting {
    let was_ready = std::mem::replace(ready, route == MidiRouting::Perform);
    if route == MidiRouting::Perform && !was_ready {
        MidiRouting::Suspended
    } else {
        route
    }
}

fn midi_learn_gesture(target: MidiTarget, english: bool) -> &'static str {
    match target {
        MidiTarget::PhrasePlay(_) | MidiTarget::PhraseFill(_) | MidiTarget::PhraseStop =>
            crate::msg::get(english, crate::msg::desk::PRESS_MIDI_NOTE),
        MidiTarget::DrumPad(_) => crate::msg::get(english, crate::msg::desk::STRIKE_PAD),
        MidiTarget::MasterOpacity | MidiTarget::Crossfader | MidiTarget::LayerOpacity(_)
        | MidiTarget::DashboardKnob(_) => {
            crate::msg::get(english, crate::msg::desk::MOVE_CC_FADER_KNOB_PITCH_WHEEL)
        }
        _ => crate::msg::get(english, crate::msg::desk::PLAY_NOTE_PRESS_CC_BUTTON_64127),
    }
}

/// All continuous controls accept both an absolute value and encoder steps.
fn apply_midi_fader(ws: &mut StudioWorkspace, target: MidiTarget, value: f32, relative: bool) {
    if !value.is_finite() {
        return;
    }
    let control = match target {
        MidiTarget::MasterOpacity => &mut ws.arena.master_opacity,
        MidiTarget::Crossfader => &mut ws.arena.crossfader,
        MidiTarget::LayerOpacity(l)
            if track_index_for_layer(l).is_some() && ws.track_role(l as u16) != Some(TrackRole::Audio) => {
            let Some(opacity) = ws.clip_matrix.layer_opacity.get_mut(l) else {
                return;
            };
            opacity
        }
        MidiTarget::DashboardKnob(k) => {
            let Some(knob) = ws.arena.knobs.get_mut(k) else {
                return;
            };
            &mut knob.value
        }
        _ => return,
    };
    *control = (if relative { *control + value } else { value }).clamp(0., 1.);
}

/// Discovery heartbeats identify a player but carry no transport or beat data.
fn deck_timing(playing: bool, bpm: f32, beat_in_bar: u8) -> (Option<f32>, Option<u8>) {
    let tempo = (10.0..=500.0).contains(&bpm).then_some(bpm);
    let beat =
        (playing && tempo.is_some() && (1..=4).contains(&beat_in_bar)).then_some(beat_in_bar);
    (tempo, beat)
}

fn sync_midi_values(router: &mut UserMidiRouter, ws: &StudioWorkspace) {
    router.set_target_value(MidiTarget::MasterOpacity, ws.arena.master_opacity);
    router.set_target_value(MidiTarget::Crossfader, ws.arena.crossfader);
    for layer in STAGE_LAYERS.map(usize::from) {
        if let Some(&value) = ws.clip_matrix.layer_opacity.get(layer) {
            router.set_target_value(MidiTarget::LayerOpacity(layer), value);
        }
    }
    for (k, knob) in ws.arena.knobs.iter().enumerate() {
        router.set_target_value(MidiTarget::DashboardKnob(k), knob.value);
    }
}

/// A scan can outlive the deck or layer the operator was targeting.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MediaTarget {
    layer: usize,
    deck: u16,
    clip: Option<(u16, u16)>,
    edit: Option<(u16, u16)>,
    role: TrackRole,
    origin: u64,
    anchor_epoch: Option<u64>,
    destination: Option<(u16, u64)>,
}

impl MediaTarget {
    fn current(ws: &StudioWorkspace) -> Option<Self> {
        track_index_for_layer(ws.arena.selected_layer)?;
        let layer = ws.arena.selected_layer as u16;
        let edit = ws.edit_pad();
        let clip = edit.or(ws.arena.selected_clip);
        let start = ws.deck_start();
        let destination = Self::single(ws, layer);
        (ws.mode == StudioMode::Authoring).then_some(Self {
            layer: ws.arena.selected_layer,
            deck: start,
            clip,
            edit,
            role: ws.track_role(layer)?,
            origin: ws.arena.project_generation,
            anchor_epoch: clip.and_then(|(l, c)| ws.clip_matrix.slot(l, c).map(|s| s.transport.media_epoch)),
            destination,
        })
    }

    // A pre-armed blank belongs to its author. It may be filled deliberately
    // (prepare_replacement preserves the rack), but is never an automatic hole.
    fn writable_epoch(ws: &StudioWorkspace, layer: u16, col: u16) -> Option<u64> {
        if !ws.clip_matrix.slot(layer, col)?.clip_effects.is_empty() {
            return None;
        }
        ws.visual_pad_epoch(layer, col)
    }

    fn single(ws: &StudioWorkspace, layer: u16) -> Option<(u16, u64)> {
        if let Some((_, col)) = ws
            .edit_pad()
            .filter(|&(l, c)| l == layer && ws.vacant_pad(l, c))
        {
            return Some((col, ws.visual_pad_epoch(layer, col)?));
        }
        let start = ws.deck_start();
        (start..start + DECK_COLUMNS).find_map(|c| Some((c, Self::writable_epoch(ws, layer, c)?)))
    }

    fn batch_slots(ws: &StudioWorkspace, layer: u16) -> impl Iterator<Item = (u16, u64)> + '_ {
        let start = ws.deck_start();
        let first = ws
            .edit_pad()
            .filter(|&(l, c)| l == layer && ws.vacant_pad(l, c))
            .map_or(start, |(_, c)| c);
        (first..start + DECK_COLUMNS)
            .filter_map(move |c| Some((c, Self::writable_epoch(ws, layer, c)?)))
    }

    #[cfg(test)]
    fn import_slots(ws: &StudioWorkspace) -> Vec<(u16, u16)> {
        let layer = ws.arena.selected_layer as u16;
        if !matches!(
            ws.track_role(layer),
            Some(TrackRole::Material | TrackRole::Overlay)
        ) {
            return Vec::new();
        }
        Self::batch_slots(ws, layer)
            .map(|(c, _)| (layer, c))
            .collect()
    }

    fn file(ws: &mut StudioWorkspace, path: &Path, layer: u16, col: u16) -> bool {
        let ready = if ws.edit_pad() == Some((layer, col)) {
            ws.visual_pad_epoch(layer, col)
        } else {
            Self::writable_epoch(ws, layer, col)
        };
        if ready.is_none() {
            return false;
        }
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Media")
            .to_owned();
        let tag = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("Media")
            .to_uppercase();
        if ws
            .place_slot_media(
                layer,
                col,
                path.to_string_lossy().into_owned(),
                label,
                tag,
                (0, 0),
            )
            .is_err()
        {
            return false;
        }
        ws.arena.selected_layer = usize::from(layer);
        ws.arena.edit_pad = Some((layer, col));
        true
    }
}

// Construct only for explicit import commands, not during every grid paint.
// The file picker and the shelf must commit the same ordered set they advertised.
#[derive(Clone, PartialEq)]
struct MediaDestination {
    selection: MediaTarget,
    tab: ArenaBrowserTab,
    layer: u16,
    role: TrackRole,
    batch: bool,
    slots: Vec<(u16, u64)>,
    preset: Vec<crate::workspace::ArenaEffectSlot>,
}

impl MediaDestination {
    fn new(ws: &StudioWorkspace, live: Option<u16>, layer: u16, batch: bool) -> Option<Self> {
        let selection = MediaTarget::current(ws)?;
        let role = ws.track_role(layer)?;
        if !matches!(role, TrackRole::Material | TrackRole::Overlay)
            || live == Some(layer)
            || ws.arena.show_shortcuts
            || (ws.arena.edit_pad.is_some() && selection.edit.is_none())
        {
            return None;
        }
        let slots: Vec<_> = if batch {
            MediaTarget::batch_slots(ws, layer)
                .take(VISIBLE_COLS)
                .collect()
        } else {
            vec![MediaTarget::single(ws, layer)?]
        };
        let &(first, _) = slots.first()?;
        let preset = ws.clip_matrix.slot(layer, first)?.clip_effects.clone();
        Some(Self {
            selection,
            tab: ws.arena.browser_tab,
            layer,
            role,
            batch,
            slots,
            preset,
        })
    }

    fn label(&self) -> String {
        let track = track_index_for_layer(usize::from(self.layer)).unwrap_or_default();
        format!("L{} · {:02}", track + 1, self.slots[0].0 % DECK_COLUMNS + 1)
    }

    fn current(&self, ws: &StudioWorkspace, live: Option<u16>) -> bool {
        Self::new(ws, live, self.layer, self.batch).as_ref() == Some(self)
    }

    fn commit(
        &self,
        ws: &mut StudioWorkspace,
        live: Option<u16>,
        paths: &[PathBuf],
    ) -> Option<usize> {
        // No writes or GPU work before the entire plan passes, including gaps
        // opened during a scan and a later pad that was filled and cleared again.
        let count = paths.len().min(self.slots.len());
        if !self.current(ws, live) || !paths[..count].iter().all(|p| MediaBatch::supported(p)) {
            return None;
        }
        // No callbacks between validation and these writes. All addressed pads
        // are distinct and compatible with every supported visual file type.
        for (path, &(col, _)) in paths.iter().zip(&self.slots) {
            if !MediaTarget::file(ws, path, self.layer, col) {
                return None;
            }
        }
        if count > 0 {
            ws.arena.edit_pad = Some((self.layer, self.slots[0].0));
        }
        Some(count)
    }
}

struct MediaBatch {
    paths: Vec<PathBuf>,
    total: usize,
}

impl MediaBatch {
    // Keep single-file placement and a saved project's path rules aligned.
    // This part must be safe on the UI thread (no filesystem calls).
    fn supported(path: &Path) -> bool {
        !crate::file_browser::conversion_artifact(path)
            && path.to_str().is_some_and(|raw| {
                (cfg!(windows) || !raw.contains('\\')) && crate::show_file::media_reference(raw)
            })
    }

    // A cached row is not proof that the file still exists. Worker only.
    fn regular_file(path: &Path) -> bool {
        crate::resolume::plain_path(path)
            && path.symlink_metadata().is_ok_and(|m| m.is_file() && !crate::resolume::is_link(&m))
    }

    // Called on a worker. Folder traversal has already checked file type and extension.
    fn prepare(mut paths: Vec<PathBuf>, folder: bool) -> Self {
        if folder {
            paths = paths
                .first()
                .filter(|root| crate::resolume::plain_path(root))
                .map_or_else(Vec::new, |root| collect_media_files_recursive(root));
            paths.retain(|path| Self::supported(path));
        } else {
            paths.retain(|path| {
                Self::supported(path) && Self::regular_file(path)
            });
        }
        let total = paths.len();
        // Only one layer/deck can be filled. Drop large directory lists off the UI thread.
        paths.truncate(VISIBLE_COLS);
        Self { paths, total }
    }
}

/// Root GPUI view powering Resolume Arena 7 style VoidCast Studio.
pub struct VoidCastStudioView {
    theme: StudioTheme,
    locale: Locale,
    workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    gpu: GpuPreviewPipeline,
    file_browser: LocalFileBrowser,
    shelf: file_shelf::Shelf,
    file_search: Entity<InputState>,
    midi_host: RealMidiHost,
    midi_ports: MidiPorts,
    midi_router: UserMidiRouter,
    midi_banks: midi_banks::Banks,
    net_sync: Option<RealNetSyncHub>,
    prefs: Preferences,
    prefs_warning: Option<String>,
    drawer: Option<Drawer>,
    welcome: welcome::Welcome,
    settings_page: settings::Page,
    settings_ui: settings::State,
    settings_tool: bool,
    output_settings: output_settings::OutputSettings,
    /// Guard used only during the local-only first-run exercise; never persisted as an active session.
    beginner_practice: bool,
    practice_return_layout: Option<Layout>,
    beginner_step: usize,
    domo: domo::Companion,
    coach: guide::Coach,
    // In the narrow beginner desk both inspectors share one column.
    // Switching to a new pad restores its own controls.
    beginner_tools_for: Option<MediaTarget>,
    perform_inspector: bool,
    perform_decks_expanded: bool,
    exchange: Exchange,
    network_panel: NetworkPanel,
    resolume_import: resolume_import::ImportPanel,
    conversions: conversion::ConversionQueue,
    audio_processing: audio_processing::AudioProcessing,
    show_panel: show_library::ShowPanel,
    show_guard: show_guard::ShowGuard,
    #[cfg(windows)]
    local_status: tally::Link,
    fx_library: crate::fx::library::Library,
    /// Effects inspector target: composition, selected layer, or selected clip.
    /// Layer and clip racks are edited live; the existing audition draft remains composition-scoped.
    fx_scope: FxScope,
    fx_history: fx_history::History,
    fx_browser: fx_browser::Browser,
    fx_shelf: fx_shelf::Shelf,
    command_surface: Option<context_ui::Open>,
    fx_search: Entity<InputState>,
    window_size: (f32, f32),
    notice: Option<(String, f32)>,
    tap_times: Vec<Instant>,
    pad_clipboard: placement::PadClipboard,
    clip_gestures: clip_inspector::Gestures,
    pad_properties: Option<pad_properties::Editor>,
    column_rename: Option<column_menu::Rename>,
    net_snapshot: LiveNetSyncSnapshot,
    dj_coach: DjCoach,
    lyric_editor: lyric_editor::LyricEditor,
    recommendations: recommendations::Recommendations,
    stage_output: StageOutputChannel,
    picture_guard: last_picture::Guard,
    stage_disconnected: bool,
    logo_image: Option<Arc<RenderImage>>,
    search_input: Entity<InputState>,
    settings_search: Entity<InputState>,
    track_rename_index: Option<layer_strip::Rename>,
    focus_handle: FocusHandle,
    show_splash: bool,
    splash_frozen_demo: bool,
    splash_progress: f32,
    live_cue_only: bool,
    launch: monitors::Launch,
    lab: about::Lab,
    hardware_meter: hardware_meter::Meter,
    deck_editor: Option<deck_tabs::Editor>,
    monitor_focus: monitors::MonitorFocus,
    hover_preview: monitors::HoverPreview,
    stage_press: press::StagePress,
    button_press: press::Receipt,
    region: region::Region,
    dock: dock_tabs::Dock,
    rack_requested: Option<Instant>,
    pad_desk: drum::PadDesk,
    phrases: drum::PhraseDesk,
    metronome: metronome::Metronome,
    auto_drum: drum::auto::AutoDrum,
    live_drum_bank: bool,
    // Studio can audition the same pads without changing the locked desk.
    studio_drum_bank: bool,
    on_air_hold: on_air::SafetyHold,
    preflight: Option<on_air::OnAirPreflight>,
    resources: on_air::ResourceMonitor,
    output_delay: on_air::OutputDelay,
    emergency_cut_latched: bool,
    audio_meter: audio_meter::Meters,
    #[cfg(any(windows, target_os = "macos"))]
    reaction_draft: Option<reaction::Draft>,
    elapsed_sec: f32,
    last_ui_paint: Instant,
    desk_demand: monitors::DeskDemand,
    desk_active: bool,
    first_frame_pending: bool,
    theme_dirty: bool,
    capture_path: Option<WindowCapture>,
    capture_frames_waited: u32,
    sampled_capture_frames: u8,
    performance_queue_ready: bool,
    last_media_error: Option<file_shelf::Notice>,
}

/// Safe practice is an editor-only state, not a softer live mode.
pub(super) fn can_begin_beginner_practice(
    has_outputs: bool,
    on_air: bool,
    preflight: bool,
) -> bool {
    !has_outputs && !on_air && !preflight
}

/// Shared admission check for every code path that can create an external output.
pub(super) fn beginner_blocks_external_output(practice: bool) -> bool {
    practice
}

pub(super) fn should_auto_open_beginner(
    capture: bool,
    dismissed: bool,
    on_air: bool,
    explicit_drawer: bool,
) -> bool {
    !capture && !dismissed && !on_air && !explicit_drawer
}

impl Focusable for VoidCastStudioView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[derive(Clone)]
struct WindowCapture {
    path: String,
    completed: Arc<std::sync::atomic::AtomicBool>,
}

/// Launch configuration passed into [`VoidCastStudioView::new`].
pub struct StudioLaunchConfig {
    pub prefs: Preferences,
    pub prefs_warning: Option<String>,
    pub workspace: StudioWorkspace,
    pub telemetry: TelemetryBank,
    pub gpu: GpuPreviewPipeline,
    pub startup: StartupMode,
    practice: Option<PracticeLaunch>,
    capture_path: Option<WindowCapture>,
}

impl VoidCastStudioView {
    pub fn new(cfg: StudioLaunchConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let StudioLaunchConfig {
            prefs,
            prefs_warning,
            mut workspace,
            telemetry,
            mut gpu,
            startup,
            practice,
            capture_path,
        } = cfg;
        let local_practice = practice.is_some();
        let theme = prefs.theme();
        let locale = prefs.locale();
        workspace.arena.show_dj_booth = prefs.arrangement().booth;
        let logo_image = load_png_as_render_image(LOGO_PNG_BYTES);

        let s = strings(locale);
        let settings_search = settings::search_input(locale, window, cx);
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(s.search_placeholder)
                .clean_on_escape()
        });
        let fx_search = cx.new(|cx| InputState::new(window, cx)
            .placeholder(crate::msg::get(prefs.english, crate::msg::desk::FIND_EFFECT))
            .clean_on_escape());

        let samples_dir = crate::workspace::samples_dir();
        let initial_dir = if samples_dir.is_dir() {
            samples_dir
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        let file_browser = LocalFileBrowser::unscanned(std::path::absolute(&initial_dir).unwrap_or(initial_dir));
        let file_search = cx.new(|cx| InputState::new(window, cx)
            .placeholder(crate::msg::get(prefs.english, crate::msg::desk::FILTER_FOLDER))
            .clean_on_escape());

        let midi_host = RealMidiHost::new();
        let midi_router = default_user_midi_router();
        let routes = prefs.network;
        let net_sync = if local_practice {
            // Do not contend for the live instance's DJ/OSC ports or poll
            // saved connections when opening a local practice copy.
            None
        } else if capture_path.is_some() {
            Some(RealNetSyncHub::start_ephemeral())
        } else {
            Some(RealNetSyncHub::start_routed(routes.dj, routes.control))
        };

        // Only live layers and an explicitly chosen preview get real textures.
        gpu.sync_workspace_media(&workspace);

        let is_capture = capture_path.is_some();
        if is_capture && startup == StartupMode::NoSplash {
            if let Some(hub) = &net_sync {
                let _ = hub.send_loopback_demo_burst();
            }
            if workspace.mode == StudioMode::OnAir {
                workspace.arena.slice_warp_enabled = true;
                workspace.arena.browser_tab = ArenaBrowserTab::Outputs;
            }
        }
        let net_snapshot = net_sync.as_ref().map(|hub| hub.poll_snapshot())
            .unwrap_or_else(LiveNetSyncSnapshot::offline);
        let mut dj_coach = DjCoach::default();
        dj_coach.prime(&net_snapshot.decks);

        let (show_splash, splash_frozen_demo, splash_progress) = match startup {
            StartupMode::AnimatedSplash => (true, false, 0.04),
            StartupMode::DemoSplash72 => (true, true, 0.76),
            StartupMode::NoSplash => (false, false, 1.0),
        };

        let launch_args = std::env::args().skip(1).filter(|_| !local_practice).collect::<Vec<_>>();
        let launch = launch_args.iter().find_map(|arg| match arg.as_str() {
            "--community" => Some(Drawer::Community),
            "--beginner" => Some(Drawer::Beginner),
            "--customize" => Some(Drawer::Layout),
            "--network" => Some(Drawer::Network),
            "--resolume" => Some(Drawer::Resolume),
            "--convert" => Some(Drawer::Conversion),
            "--show" => Some(Drawer::Shows),
            _ if arg.starts_with("--show=") => Some(Drawer::Shows),
            _ if arg.starts_with("--resolume=") => Some(Drawer::Resolume),
            _ => None,
        });
        let initial_drawer = launch.or_else(|| {
            should_auto_open_beginner(
                is_capture || local_practice,
                prefs.beginner_dismissed,
                workspace.mode == StudioMode::OnAir,
                launch.is_some() || !welcome::normal_launch(&launch_args),
            )
            .then_some(Drawer::Welcome)
        });
        let cache_path = studio_dir().join("cache");
        let mut view = Self {
            prefs,
            prefs_warning,
            drawer: initial_drawer,
            welcome: Default::default(),
            settings_page: Default::default(),
            settings_ui: Default::default(),
            settings_tool: false,
            output_settings: output_settings::OutputSettings::new(window, cx),
            beginner_practice: false,
            practice_return_layout: None,
            beginner_step: 0,
            domo: domo::Companion::new(is_capture),
            coach: guide::Coach::default(),
            beginner_tools_for: None,
            perform_inspector: false,
            perform_decks_expanded: false,
            exchange: Exchange::new(locale == Locale::EnUs, window, cx),
            network_panel: NetworkPanel::new(routes),
            resolume_import: Default::default(),
            conversions: Default::default(),
            audio_processing: Default::default(),
            show_panel: Default::default(),
            show_guard: Default::default(),
            #[cfg(windows)]
            local_status: Default::default(),
            fx_library: crate::fx::library::Library::open(studio_dir().join("fx-library.json")),
            fx_scope: FxScope::Composition,
            fx_history: fx_history::History::default(),
            fx_browser: Default::default(),
            fx_shelf: Default::default(),
            command_surface: None,
            fx_search,
            window_size: (1600., 960.),
            notice: None,
            tap_times: Vec::new(),
            pad_clipboard: Default::default(),
            clip_gestures: Default::default(),
            pad_properties: None,
            column_rename: None,
            theme,
            locale,
            workspace,
            telemetry,
            gpu,
            file_browser,
            file_search,
            shelf: Default::default(),
            midi_host,
            midi_ports: MidiPorts::default(),
            midi_router,
            midi_banks: Default::default(),
            net_sync,
            net_snapshot,
            dj_coach,
            lyric_editor: lyric_editor::LyricEditor::default(),
            recommendations: recommendations::Recommendations::new(is_capture),
            stage_output: StageOutputChannel::new(),
            picture_guard: Default::default(),
            stage_disconnected: false,
            logo_image,
            search_input,
            settings_search,
            track_rename_index: None,
            focus_handle: cx.focus_handle(),
            show_splash,
            splash_frozen_demo,
            splash_progress,
            live_cue_only: false,
            launch: Default::default(),
            lab: Default::default(),
            hardware_meter: Default::default(),
            deck_editor: None,
            monitor_focus: Default::default(),
            hover_preview: Default::default(),
            stage_press: Default::default(),
            button_press: Default::default(),
            region: Default::default(),
            dock: Default::default(),
            rack_requested: None,
            pad_desk: Default::default(),
            phrases: Default::default(),
            metronome: Default::default(),
            auto_drum: Default::default(),
            live_drum_bank: !std::env::args().any(|arg| arg == "--decks"),
            studio_drum_bank: !std::env::args().any(|arg| arg == "--decks"),
            on_air_hold: Default::default(),
            preflight: None,
            resources: on_air::ResourceMonitor::new(cache_path),
            output_delay: on_air::OutputDelay::default(),
            emergency_cut_latched: false,
            audio_meter: Default::default(),
            #[cfg(any(windows, target_os = "macos"))]
            reaction_draft: None,
            elapsed_sec: 0.42,
            last_ui_paint: Instant::now(),
            desk_demand: Default::default(),
            desk_active: window.is_window_active(),
            first_frame_pending: true,
            theme_dirty: true,
            capture_path,
            capture_frames_waited: 0,
            sampled_capture_frames: 0,
            performance_queue_ready: !show_splash && !is_capture,
            last_media_error: None,
        };
        view.stage_output.set_on_air(view.workspace.mode == StudioMode::OnAir);
        view.show_guard.loaded(&view.workspace);
        view.output_delay.set_delay(view.prefs.output_delay_ms);
        view.load_pad_desk();
        view.load_phrase_desk();
        // Includes the native dropdowns, not just our context menus.
        cx.on_blur(&view.focus_handle, window, |this, _, cx| {
            this.phrase_focus(false);
            // Text inputs and native menus consume their own Escape action
            // before key capture. Revoke at focus handoff, not the next tick.
            if this.launch.pending() || this.workspace.arena.audition.next_beat {
                this.cancel_take_on_press();
                this.workspace.arena.audition.next_beat = false;
                this.rack_requested = None;
                this.flash(this.tr(crate::msg::desk::BEAT_ACTION_CANCELLED));
                cx.notify();
            }
        }).detach();
        cx.on_focus(&view.focus_handle, window, |this, _, _| this.phrase_focus(true)).detach();
        if view.drawer == Some(Drawer::Welcome) {
            view.begin_welcome(cx);
        }
        view.gpu.set_monitor_quality(view.prefs.monitor_quality);
        cx.observe_window_activation(window, |this, window, cx| {
            this.domo.activity();
            this.desk_active = window.is_window_active();
            if !this.desk_active {
                this.stage_output.cancel_console_exit();
                this.launch.clear();
                this.stage_press = Default::default();
                this.button_press = Default::default();
                this.network_panel.cancel_ndi_actions();
                this.hover_preview.suspend();
                this.lab.disarm();
                this.workspace.arena.audition.next_beat = false;
                this.phrase_focus_lost();
                this.close_pad_editor();
                this.output_settings.cancel();
                this.stop_auto_drum();
                this.workspace.arena.drum.end_rehearsal();
                this.picture_guard.reset();
                this.cancel_midi_assignment();
                this.cancel_safety_gesture();
            }
            // Restore the foreground view on the activation event itself.
            cx.notify();
        })
        .detach();
        // Intercept ordinary window-close requests, not application shutdown
        // or Windows session termination. The closure must not own the view.
        let owner = cx.weak_entity();
        #[cfg(target_os = "macos")]
        mac_window::install(window.window_handle(), owner.clone(), view.prefs.english, cx);
        window.on_window_should_close(cx, move |_, cx| {
            owner
                .update(cx, |this, cx| this.allow_studio_close(cx))
                .unwrap_or(true)
        });
        cx.on_release(|this, _| {
            this.stage_output.close();
            this.recommendations.finish();
        }).detach();
        if launch == Some(Drawer::Conversion) {
            view.check_profiles(cx);
        }
        if let Some(path) =
            launch_args.iter().find_map(|a| a.strip_prefix("--resolume=").map(PathBuf::from))
        {
            view.open_resolume(path, cx);
        }
        if let Some(path) =
            launch_args.iter().find_map(|a| a.strip_prefix("--show=").map(PathBuf::from))
        {
            view.open_show_file(path, cx);
        }
        if launch_args.iter().any(|arg| arg == "--effects") {
            view.workspace.arena.inspector_tab = ArenaInspectorTab::Effects;
            view.beginner_tools_for = MediaTarget::current(&view.workspace);
            view.workspace.arena.browser_tab = ArenaBrowserTab::Effects;
        } else if launch_args.iter().any(|arg| arg == "--sources") {
            view.workspace.arena.browser_tab = ArenaBrowserTab::Sources;
        }
        // Snapshot-only navigation for narrow-screen visual regression. Do not
        // start a device, launch a pad or write real practice preferences.
        if let Some(practice) = practice {
            practice.start(&mut view, window, cx);
        } else if is_capture && view.workspace.mode == StudioMode::Authoring && launch.is_none() {
            if let Some(step) = std::env::args().find_map(|arg| {
                arg.strip_prefix("--lesson=")?.parse::<usize>().ok()
            }) {
                view.beginner_practice = true;
                view.prefs.layout = Layout::Beginner;
                view.workspace.arena.show_dj_booth = false;
                view.coach.start(&view.workspace);
                view.focus_lesson(step.saturating_sub(1), window, cx);
            }
        }
        if is_capture && view.workspace.mode == StudioMode::Authoring
            && launch_args.iter().any(|a| a == "--midi-map")
        {
            view.workspace.arena.show_midi_map = true;
            view.workspace.arena.browser_tab = ArenaBrowserTab::MidiMap;
        }
        if launch == Some(Drawer::Network) {
            view.refresh_adapters(cx);
            #[cfg(any(windows, target_os = "macos"))]
            view.prepare_audio_choices();
        }
        if !is_capture && !local_practice {
            if routes.p2p {
                view.restart_transfer();
            }
            if !routes.ndi.is_unspecified() {
                view.apply_ndi(false, cx);
            }
        }
        if view.prefs.program_size != view.workspace.arena.program_size() {
            // A temporary GPU failure must not erase the saved canvas when
            // another preference is edited during this session.
            view.flash(view.tr(crate::msg::desk::GPU_UNAVAILABLE_SAVED_SIZE_USING_768432));
        }
        view.start_animation_loop(cx);
        view
    }

    #[inline]
    fn desk_copy(&self) -> &'static Strings {
        strings(self.locale)
    }

    // A minimized control window can stop receiving paint requests. External
    // outputs always run from the existing transport clock, never from paint.
    fn pump_external_outputs(&mut self, elapsed: f32, beat: metronome::DeskBeat) {
        self.poll_ndi();
        self.poll_spout();
        #[cfg(windows)]
        self.poll_capture();
        self.sync_practice_pulse();
        self.workspace.arena.blackout |= self.emergency_cut_latched;
        self.step_auto_drum(elapsed, beat);
        if !self.has_outputs() {
            self.output_delay.clear();
            self.gpu.retire_unpresented();
            return;
        }
        let now = Instant::now();
        let visible = self.desk_demand.sample(self.last_ui_paint, now);
        if !visible
            && self.preflight.is_none()
            && !self.launch.pending()
            && !self.on_air_hold.armed()
            && self.picture_warning().is_none()
            && self.output_delay.only_immediate_ndi(self.output_sessions())
            && self.network_panel.ndi_between_heartbeats(now)
            && self.gpu.rest_unused_program(&self.workspace, self.elapsed_sec)
        {
            // Never dispatch a cached frame here. Feedback is sampled again
            // next tick, before composing the first newly subscribed frame.
            return;
        }
        self.gpu
            .output_tick(&self.workspace, self.elapsed_sec, visible);
        self.dispatch_program();
    }

    fn start_animation_loop(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(30))
                .await;
            win_icon::apply_current_thread_window_icons();

            let mut last_tick = Instant::now();
            let mut cadence = monitors::FrameCadence::new(last_tick);
            loop {
                // Use a phase-locked deadline, not a new delay based on each
                // late timer wake. Transport still measures real elapsed time.
                let wait = cadence.wait(Instant::now());
                cx.background_executor().timer(wait).await;
                let now = Instant::now();
                cadence.woke(now);
                let elapsed = now.duration_since(last_tick).as_secs_f32();
                let dt = elapsed.clamp(0.001, 0.1);
                last_tick = now;

                let keep_going = this
                    .update(cx, |view, cx| {
                        // Stage may own keyboard focus while the Studio window
                        // is minimized and not painting. Consume its cut on
                        // whichever comes first: this timer or the next render.
                        view.stage_output.set_on_air(view.workspace.mode == StudioMode::OnAir);
                        if view.stage_output.take_unexpected_close() {
                            view.stage_disconnected = true;
                            view.picture_guard.reset();
                            view.flash(view.tr(crate::msg::desk::STAGE_DISCONNECTED_CHECK_DISPLAY));
                            cx.notify();
                        } else if view.stage_disconnected && view.stage_output.is_open() {
                            view.stage_disconnected = false;
                        }
                        if view.stage_output.take_cut_request() {
                            view.emergency_cut(cx);
                        } else if view.stage_output.take_pad_stop_request() {
                            view.stop_pad_performance_now(cx);
                        }
                        if let Some(error) = view.stage_output.take_topmost_error() {
                            view.flash(format!(
                                "{}: {error}",
                                view.tr(crate::msg::desk::STAGE_WINDOW_LEVEL_UNCHANGED)
                            ));
                        }
                        if let Some(error) = view.stage_output.take_window_error() {
                            view.flash(format!(
                                "{}: {error}",
                                view.tr(crate::msg::desk::STAGE_WINDOW_ERROR)
                            ));
                            cx.notify();
                        }
                        view.elapsed_sec += dt;
                        if view.show_splash && !view.splash_frozen_demo {
                            view.splash_progress += dt / SPLASH_DURATION_SECS;
                            if view.splash_progress >= 1.0 {
                                view.splash_progress = 1.0;
                                view.show_splash = false;
                                view.domo.hello();
                            }
                        }

                        if !view.show_splash {
                            // Freeze holds Program pixels, not clocks. Advance the
                            // decoder and transport together, cancelling queued
                            // beat FX while a previously frozen scene is held.
                            view.workspace.arena.clip_duration_sec = view
                                .workspace
                                .arena
                                .selected_clip
                                .and_then(|(l, c)| view.workspace.clip_matrix.slot(l, c))
                                .and_then(|slot| view.gpu.media_info(slot))
                                .map(|m| m.duration_sec)
                                .filter(|v| v.is_finite() && *v > 0.)
                                .unwrap_or(4.);
                            view.sync_phrase_desk(elapsed, cx);
                            let signals = if view.workspace.arena.take_active {
                                view.picture_signals()
                            } else {
                                Default::default()
                            };
                            if view.workspace.arena.take_active
                                && (!view.gpu.cue_ready(&view.workspace)
                                    || view.workspace.take_would_blank(view.has_outputs(), signals))
                            {
                                view.workspace.cancel_take();
                                view.flash(view.tr(crate::msg::desk::PREVIEW_BECAME_UNAVAILABLE_TAKE_CANCELLED));
                            }
                            view.gpu.sync_transport_clocks(&mut view.workspace);
                            view.workspace.advance_desk_transports(dt, elapsed, signals);
                            if view.beginner_tools_for.is_some()
                                && view.beginner_tools_for != MediaTarget::current(&view.workspace)
                            {
                                view.beginner_tools_for = None;
                            }
                            view.refresh_midi_ports(now, cx);
                            view.poll_real_io();
                            view.dock.sync(&view.workspace);
                            if view.editing_phrases() || view.preflight.is_some() || view.beginner_practice || view.coach.active {
                                view.dock.close();
                                view.region.close();
                            } else {
                                view.region.sync(&view.workspace);
                            }
                            view.sync_clip_gestures();
                            view.poll_transfer(cx);
                            view.poll_conversions();
                            view.poll_audio_processing(cx);
                            view.poll_warm_stills();
                            view.sync_pad_desk(cx);
                            // Consume the newest audio snapshot before driving the grid and FX.
                            #[cfg(any(windows, target_os = "macos"))]
                            view.poll_audio_input(view.drawer == Some(Drawer::Network));
                            let beat = view.step_metronome(cx);
                            view.poll_quantized_changes(beat, Instant::now());
                            view.pump_external_outputs(elapsed, beat);
                            view.tick_ndi_meter(cx);
                            view.stage_output.notify_pending(cx);
                            view.step_domo(elapsed, cx);
                            if view.has_outputs() {
                                view.poll_recommendations(now);
                            } else if view.last_ui_paint.elapsed() > Duration::from_millis(300) {
                                view.pause_hidden_recommendations(now);
                            }
                            #[cfg(windows)]
                            view.publish_local_status();
                            if matches!(view.drawer, Some(Drawer::Shows | Drawer::Resolume)) {
                                view.show_guard.observe(&view.workspace, false);
                            }
                            if let Some(error) = view.gpu.media_notice.take() {
                                view.report_media(error);
                            }
                        }

                        if view.capture_path.is_some() {
                            view.capture_frames_waited += 1;
                            let sampled = view.workspace.mode != StudioMode::OnAir
                                || view.live_metrics().rates_ready;
                            // PrintWindow reads an already-presented frame. Let the
                            // renderer present a telemetry sample before capturing it.
                            if sampled {
                                view.sampled_capture_frames =
                                    view.sampled_capture_frames.saturating_add(1);
                            }
                            if view.capture_frames_waited >= 10
                                && (view.sampled_capture_frames >= 3
                                    || view.capture_frames_waited >= 120)
                            {
                                if let Some(WindowCapture { path, completed }) =
                                    view.capture_path.take()
                                {
                                    #[cfg(target_os = "windows")]
                                    if let Err(err) =
                                        win_icon::capture_current_thread_window_png(&path)
                                    {
                                        eprintln!("capture failed ({path}): {err}");
                                    } else {
                                        completed.store(true, std::sync::atomic::Ordering::Release);
                                    }
                                    #[cfg(not(target_os = "windows"))]
                                    let _ = (path, completed);
                                    cx.quit();
                                }
                            }
                        }

                        // Focus loss is not occlusion. The desk may remain visible on
                        // a second monitor while the operator works in the DJ app.
                        cx.notify();
                    })
                    .is_ok();

                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn refresh_midi_ports(&mut self, now: Instant, cx: &mut Context<Self>) {
        // Never enumerate OS MIDI devices in render() or at the animation frame rate.
        if self.capture_path.is_some()
            || self.midi_ports.scanning
            || self.midi_ports.next_scan.is_some_and(|next| now < next)
            || (self.workspace.arena.browser_tab != ArenaBrowserTab::MidiMap
                && self.midi_host.active_input_name().is_none()
                && self.midi_host.active_output_name().is_none())
        {
            return;
        }
        self.midi_ports.scanning = true;
        self.midi_ports.next_scan = Some(now + Duration::from_secs(2));
        cx.spawn(async move |this, cx| {
            let (inputs, outputs) = cx
                .background_executor()
                .spawn(async {
                    (
                        crate::real_midi::list_input_ports(),
                        crate::real_midi::list_output_ports(),
                    )
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.midi_ports.scanning = false;
                // Switching a port invalidates snapshots started before the click.
                if view.midi_ports.next_scan.is_none() {
                    return;
                }
                let (lost_in, lost_out) = view.midi_host.reconcile_ports(&inputs, &outputs);
                view.midi_ports.inputs = inputs;
                view.midi_ports.outputs = outputs;
                if lost_in {
                    view.midi_banks.dismiss();
                    view.midi_router.reset_input_state();
                    view.pause_midi_transport();
                }
                if lost_in || lost_out {
                    view.flash(view.tr(crate::msg::desk::MIDI_DISCONNECTED_SELECT_PORT_AGAIN));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn switch_midi_port(&mut self, input: bool, index: usize, name: &str) {
        if self.workspace.mode != StudioMode::Authoring || self.midi_routing() == MidiRouting::Suspended {
            return;
        }
        self.midi_ports.next_scan = None;
        let active = if input { self.midi_host.active_input_name() } else { self.midi_host.active_output_name() };
        if active == Some(name) {
            if input {
                self.midi_host.close_input();
                self.midi_banks.dismiss();
                self.midi_router.reset_input_state();
                self.pause_midi_transport();
            } else {
                self.midi_host.close_output();
            }
            self.flash(format!("{}: {name}", self.tr(crate::msg::desk::MIDI_DISCONNECTED)));
            return;
        }
        let ports = if input { &self.midi_ports.inputs } else { &self.midi_ports.outputs };
        if ports.iter().filter(|v| v.as_str() == name).count() > 1 {
            self.flash(self.tr(crate::msg::desk::DUPLICATE_MIDI_PORT_NAME_GIVE_EACH));
            return;
        }
        if ports.get(index).map(String::as_str) != Some(name) {
            self.flash(self.tr(crate::msg::desk::MIDI_PORTS_CHANGED_CHOOSE_AGAIN));
            return;
        }
        let opened = if input {
            let result = self.midi_host.open_input_port_checked(index, name);
            if result.is_ok() || self.midi_host.active_input_name().is_none() {
                self.midi_banks.dismiss();
                self.midi_router.reset_input_state();
                self.pause_midi_transport();
            }
            result
        } else {
            self.midi_host.open_output_port_checked(index, name)
        };
        match opened {
            Ok(actual) if actual == name && input => {
                // A controller may emit its entire state at connect. Let the
                // VJ inspect the map before deliberately enabling live input.
                if !self.workspace.arena.show_midi_map {
                    self.toggle_midi_map();
                }
                self.flash(format!("{} · {name}", self.tr(crate::msg::desk::CONNECTED_LEARN_M_PLAY)));
            }
            Ok(actual) if actual == name => {
                self.flash(format!(
                    "{}: {name}",
                    self.tr(crate::msg::desk::MIDI_CONNECTED)
                ));
            }
            Ok(_) => {
                // A hot-plug can also happen during the driver's open call.
                if input {
                    self.midi_host.close_input();
                } else {
                    self.midi_host.close_output();
                }
                self.flash(self.tr(crate::msg::desk::MIDI_PORTS_CHANGED_CHOOSE_AGAIN));
            }
            Err(err) => self.flash(format!(
                "{}: {err}",
                self.tr(crate::msg::desk::MIDI_CONNECTION_FAILED)
            )),
        }
    }

    fn cancel_midi_assignment(&mut self) {
        if self.workspace.arena.show_midi_map {
            self.midi_banks.dismiss();
            self.drain_midi_before_mapping_change();
        }
    }

    fn toggle_shortcut_overlay(&mut self, window: &mut Window) {
        self.launch.clear();
        self.domo.close();
        self.coach.pause();
        self.focus_handle.focus(window);
        self.cancel_midi_assignment();
        self.workspace.arena.show_shortcuts = !self.workspace.arena.show_shortcuts;
    }

    fn midi_routing(&self) -> MidiRouting {
        if self.preflight.is_some()
            || self.show_guard.reviewing()
            || self.emergency_cut_latched
            || self.show_splash
            || self.capture_path.is_some()
            || self.show_panel.busy()
            || (self.workspace.arena.show_midi_map &&
                (self.drawer.is_some() || self.workspace.arena.show_shortcuts))
        {
            MidiRouting::Suspended
        } else if midi_mapping_active(&self.workspace, false) {
            MidiRouting::LearnOnly
        } else {
            MidiRouting::Perform
        }
    }

    // Empty the callback queue at the UI boundary. A last test strike must
    // neither fire when leaving Learn nor get assigned to the next target.
    fn drain_midi_before_mapping_change(&mut self) {
        let mut queued = Vec::new();
        self.midi_host.drain_packets(&mut queued);
        self.midi_router.cancel_learn();
        for packet in queued {
            self.midi_router.ingest_packet(packet, MidiRouting::Suspended, self.editing_phrases());
        }
    }

    fn toggle_midi_map(&mut self) {
        if self.workspace.mode == StudioMode::OnAir || self.midi_routing() == MidiRouting::Suspended {
            return;
        }
        self.drain_midi_before_mapping_change();
        if let Some(net) = self.net_sync.as_ref() {
            let mut snap = net.poll_snapshot();
            let _rejected = snap.discard_controls();
            #[cfg(windows)]
            self.local_status.count_rejected(_rejected);
            self.net_snapshot = snap;
        }
        self.region.close();
        self.launch.clear();
        self.toggle_midi_browser();
        self.performance_queue_ready = !self.workspace.arena.show_midi_map;
        if self.workspace.arena.show_midi_map {
            self.pause_midi_transport();
            self.flash(self.tr(crate::msg::desk::MIDI_LEARN_CLICK_CONTROL_THEN_USE));
        } else {
            self.flash(self.tr(crate::msg::desk::LEARN_OFF_MIDI_LIVE));
        }
    }

    fn poll_real_io(&mut self) {
        // 1. Route a complete batch together. Learn must never turn into live
        // control halfway through a burst, even when the first packet binds.
        let route = performance_batch(self.midi_routing(), &mut self.performance_queue_ready);
        if route != MidiRouting::LearnOnly {
            self.midi_router.cancel_learn();
        }
        let armed = self.midi_router.armed_target();
        let issue = self.midi_router.learn_issue();
        let mut midi_pkts = Vec::new();
        self.midi_host.drain_packets(&mut midi_pkts);
        if route == MidiRouting::Perform && !midi_pkts.is_empty() {
            sync_midi_values(&mut self.midi_router, &self.workspace);
        }
        let mut phrase_notes = self.phrase_notes(route);
        for pkt in midi_pkts {
            let actions = self.midi_router.ingest_packet(pkt, route, self.editing_phrases());
            let mut reject_phrase_light = false;
            for act in actions {
                match act {
                    MidiAction::Drum { pad, velocity } => self.play_midi_drum(pad, velocity),
                    MidiAction::SetFloat { target, value } => {
                        apply_midi_fader(&mut self.workspace, target, value, false);
                    }
                    MidiAction::StepRelative { target, delta } => {
                        apply_midi_fader(&mut self.workspace, target, delta, true);
                    }
                    MidiAction::Trigger { target, pressed: true }
                        if target.available_in(self.workspace.stage_columns()) => match target {
                        t if t.is_phrase() => {
                            reject_phrase_light = !self.handle_phrase_note(t, &mut phrase_notes);
                        }
                        MidiTarget::ClipTrigger(l, c) => {
                            self.fire_live_pad(l as u16, c as u16);
                        }
                        MidiTarget::BpmTap => self.tap_tempo(),
                        MidiTarget::ColumnTrigger(c) => self.fire_live_column(c as u16),
                        MidiTarget::Blackout => {
                            self.toggle_blackout();
                        }
                        MidiTarget::Freeze => {
                            self.toggle_freeze();
                        }
                        _ => {}
                    },
                    MidiAction::Toggle { target } => match target {
                        MidiTarget::LayerBypass(l) if track_index_for_layer(l).is_some() => {
                            self.toggle_layer_bypass(l, true);
                        }
                        MidiTarget::Blackout => {
                            self.toggle_blackout();
                        }
                        MidiTarget::Freeze => {
                            self.toggle_freeze();
                        }
                        _ => {}
                    },
                    MidiAction::LedFeedback {
                        status,
                        data1,
                        velocity,
                    } => {
                        if self.midi_host.active_output_name().is_some() {
                            // Phrase notes have momentary feedback: acknowledge
                            // accepted gestures only; never latch a rejected launch.
                            let velocity = if std::mem::take(&mut reject_phrase_light) { 0 } else {
                                midi_feedback::led_velocity(
                                    &self.midi_router, &self.workspace, status, data1, velocity,
                                )
                            };
                            if let Err(err) =
                                self.midi_host.send_led_feedback(status, data1, velocity)
                            {
                                self.flash(format!(
                                    "{}: {err}",
                                    self.tr(crate::msg::desk::MIDI_OUTPUT_DISCONNECTED)
                                ));
                            }
                        }
                    }
                    MidiAction::Trigger { .. } => {}
                }
            }
        }

        if let Some(target) = armed {
            if self.midi_router.armed_target().is_none() {
                self.midi_banks.learned(&self.midi_router);
                let label = target.label_ui(self.prefs.english);
                self.flash(crate::msg::desk::MAPPED_SAVE_MIDI_PRESS_M_PLAY!(self.prefs.english, label = label));
            } else if issue != self.midi_router.learn_issue() {
                if let Some(hint) = self.midi_router.learn_issue_hint(self.prefs.english) {
                    self.flash(hint);
                }
            }
        }

        // 2. Poll real UDP Network Sync Hub (`Pro DJ Link`, `StageLinQ`, `OSC`, `Art-Net`)
        let Some(net) = self.net_sync.as_ref() else {
            return;
        };
        let mut snap = net.poll_snapshot();
        self.dj_coach.update(&snap.decks, Instant::now());
        for (ui, deck) in self
            .workspace
            .arena
            .pro_link
            .decks
            .iter_mut()
            .zip(&snap.decks)
        {
            ui.bpm = deck.effective_bpm;
            ui.pitch_pct = deck.pitch_pct;
            ui.on_air = deck.online && deck.on_air;
            ui.is_master = deck.online && deck.master;
            ui.sync_locked = deck.online && deck.sync;
            ui.playing = deck.online && deck.playing;
            ui.fader_level = if deck.online { deck.fader_volume } else { 0. };
            ui.beat_in_bar = deck.beat_in_bar;
            ui.remaining_sec = deck.remaining_ms as f32 / 1000.;
        }
        // Keep deck telemetry fresh behind confirmations and Learn, but never
        // let a fader or a queued column silently change Program underneath.
        if route == MidiRouting::Perform {
            let outputs_active = self.has_outputs();
            let signals = if snap.commands.is_empty() { Default::default() } else { self.picture_signals() };
            let rejected = snap.apply_controls_with_media(
                &mut self.workspace, outputs_active, signals,
                |key| self.gpu.media_retry_error(key).is_some(),
            );
            #[cfg(windows)]
            self.local_status.count_rejected(rejected);
            if rejected > 0 {
                self.flash(self.tr(crate::msg::desk::OSC_GROUP_SKIPPED_UNAVAILABLE_PAD_NO));
            } else if snap.osc_dropped != self.net_snapshot.osc_dropped {
                self.flash(self.tr(crate::msg::desk::OSC_GROUP_SKIPPED_INVALID_PACKET_FULL));
            }
        } else {
            let _rejected = snap.discard_controls();
            #[cfg(windows)]
            self.local_status.count_rejected(_rejected);
        }
        self.net_snapshot = snap;
    }

    fn dismiss_splash(&mut self, cx: &mut Context<Self>) {
        self.show_splash = false;
        self.domo.hello();
        self.splash_progress = 1.0;
        cx.notify();
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.prefs.light = !self.prefs.light;
        self.theme = self.prefs.theme();
        self.persist_preferences();
        self.theme_dirty = true;
        cx.notify();
    }

    fn toggle_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_locale(self.locale.toggle(), window, cx);
        self.persist_preferences();
    }

    // Updating a group of preferences must not save a half-applied page.
    fn set_locale(&mut self, locale: Locale, window: &mut Window, cx: &mut Context<Self>) {
        if self.locale == locale {
            return;
        }
        self.locale = locale;
        self.prefs.english = self.locale == Locale::EnUs;
        #[cfg(target_os = "macos")]
        mac_window::menu(self.prefs.english, cx);
        let fx_hint = self.tr(crate::msg::desk::FIND_EFFECT);
        self.fx_search.update(cx, |input, cx| input.set_placeholder(fx_hint, window, cx));
        let file_hint = self.tr(crate::msg::desk::FILTER_FOLDER);
        self.file_search.update(cx, |input, cx| input.set_placeholder(file_hint, window, cx));
        self.update_settings_search_locale(window, cx);
        self.exchange.localize(self.prefs.english, window, cx);
        let placeholder = self.desk_copy().search_placeholder;
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
        });
        cx.notify();
    }

    fn load_file_into_slot(&mut self, path: &Path) -> bool {
        if !MediaBatch::supported(path) {
            self.flash(self.tr(crate::msg::desk::CHOOSE_SUPPORTED_LOCAL_IMAGE_VIDEO_CONVERT));
            return false;
        }
        let Some((layer, col)) = self.pick_target_slot() else {
            return false;
        };
        self.place_file_in_pad(path, layer, col)
    }

    fn media_grid_ready(&self) -> bool {
        self.context_editable()
            && !self.selecting()
            && !self.launch.pending()
            && !self.editing_phrases()
            && !self.conversions.pending_trim_update()
    }

    fn added_visual(&mut self, layer: u16, col: u16) {
        self.gpu.clear_slot_media(layer, col);
        self.gpu.queue_poster(&self.workspace, (layer, col));
        self.last_media_error = None;
        self.beginner_tools_for = None;
    }

    fn place_file_in_pad(&mut self, path: &Path, layer: u16, col: u16) -> bool {
        if self.midi_routing() != MidiRouting::Perform
            || self.selecting()
            || self.launch.pending()
            || self.gpu.live_input_layer() == Some(layer)
            || self.conversions.pending_trim_update()
            || !MediaTarget::file(&mut self.workspace, path, layer, col)
        {
            return false;
        }
        self.added_visual(layer, col);
        true
    }

    fn import_media_paths(
        &mut self,
        batch: &MediaBatch,
        dest: &MediaDestination,
    ) -> Option<(usize, usize)> {
        if !self.media_grid_ready() {
            return None;
        }
        let imported = dest.commit(&mut self.workspace, self.gpu.live_input_layer(), &batch.paths)?;
        for &(col, _) in dest.slots.iter().take(imported) {
            self.added_visual(dest.layer, col);
        }
        Some((imported, batch.total - imported))
    }

    fn import_media_status(&self, imported: usize, skipped: usize, none_message: &str) -> String {
        match (imported, skipped) {
            (0, 0) => none_message.to_owned(),
            (0, _) if !matches!(self.workspace.track_role(self.workspace.arena.selected_layer as u16), Some(TrackRole::Material | TrackRole::Overlay)) =>
                self.tr(crate::msg::desk::SELECT_MATERIAL_OVERLAY_LAYER_FIRST).to_owned(),
            (0, skipped) => format!(
                "{} {skipped}",
                self.tr(crate::msg::desk::LAYER_FULL_SKIPPED_MEDIA)
            ),
            (imported, 0) => format!("{} {imported}", self.tr(crate::msg::desk::IMPORTED_MEDIA)),
            (imported, skipped) => format!(
                "{} {imported} · {} {skipped}",
                self.tr(crate::msg::desk::IMPORTED),
                self.tr(crate::msg::desk::SKIPPED_NO_FREE_SLOTS)
            ),
        }
    }

    fn prompt_import_media(&mut self, folder: bool, cx: &mut Context<Self>) {
        if !self.show_action_allowed(false, cx) || !self.media_grid_ready() {
            return;
        }
        let layer = self.workspace.arena.selected_layer as u16;
        let Some(target) =
            MediaDestination::new(&self.workspace, self.gpu.live_input_layer(), layer, true)
        else {
            self.flash(self.tr(crate::msg::desk::CHOOSE_FREE_MATERIAL_OVERLAY_PAD_BATCH));
            return;
        };
        let prompt = if folder {
            self.tr(crate::msg::desk::SELECT_MEDIA_FOLDER_RECURSIVE_IMPORT)
        } else {
            self.tr(crate::msg::desk::SELECT_MEDIA_FILES_MULTI_SELECT)
        };
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: !folder,
            prompt: Some(SharedString::from(prompt)),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let batch = cx
                .background_executor()
                .spawn(async move { MediaBatch::prepare(paths, folder) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if !view.media_grid_ready() || !view.show_action_allowed(false, cx) {
                    return;
                }
                if let Some((count, skipped)) = view.import_media_paths(&batch, &target) {
                    let status = if folder && count > 0 && skipped == 0 {
                        format!(
                            "{} {count}",
                            view.tr(crate::msg::desk::IMPORTED_MEDIA_FROM_FOLDER)
                        )
                    } else {
                        view.import_media_status(
                            count,
                            skipped,
                            view.tr(crate::msg::desk::NO_SUPPORTED_MEDIA_IMPORTED),
                        )
                    };
                    view.flash(status);
                } else {
                    view.flash(view.tr(crate::msg::shared::IMPORT_CANCELLED_CHOOSE_DESTINATION_AGAIN));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.show_guard.reviewing() || self.preflight.is_some() {
            return;
        }
        let ext = path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        self.cancel_midi_assignment();
        if ext == "voidshow" {
            self.show_panel.reset_confirmation();
            self.drawer = Some(Drawer::Shows);
            self.open_show_file(path.to_owned(), cx);
        } else if matches!(ext.as_str(), "avc" | "avc6" | "avc7") {
            self.resolume_import.reset_confirmation();
            self.drawer = Some(Drawer::Resolume);
            self.open_resolume(path.to_owned(), cx);
        } else if ext == "lrc" {
            self.import_lyric_path(path.to_owned(), cx);
        } else {
            self.load_file_into_slot(path);
        }
    }

    fn pick_target_slot(&mut self) -> Option<(u16, u16)> {
        if self.workspace.mode == StudioMode::OnAir
            || self.midi_routing() != MidiRouting::Perform
            || self.launch.pending()
            || self.selecting()
            || self.conversions.pending_trim_update()
            || self.gpu.live_input_layer() == Some(self.workspace.arena.selected_layer as u16)
        {
            self.flash(self.tr(crate::msg::desk::LAYER_CANNOT_BE_EDITED_RIGHT_NOW));
            return None;
        }
        let layer = self.workspace.arena.selected_layer as u16;
        if !matches!(self.workspace.track_role(layer), Some(TrackRole::Material | TrackRole::Overlay)) {
            self.flash(self.tr(crate::msg::desk::SELECT_MATERIAL_OVERLAY_LAYER_FIRST));
            return None;
        }
        if let Some(target) = MediaTarget::current(&self.workspace) {
            if let Some((c, _)) = target.destination {
                return Some((layer, c));
            }
        }
        self.flash(self.tr(crate::msg::desk::NO_FREE_PADS_HERE_CHECK_TRANSITION));
        None
    }

    fn open_browser_media(&mut self, row: usize, path: PathBuf, cx: &mut Context<Self>) {
        if !self.media_grid_ready() || !self.show_action_allowed(false, cx) {
            return;
        }
        let Some((layer, _)) = self.pick_target_slot() else {
            return;
        };
        let Some(target) =
            MediaDestination::new(&self.workspace, self.gpu.live_input_layer(), layer, false)
        else {
            return;
        };
        let Some(token) = self.file_browser.begin_file_check(row, &path) else {
            self.flash(self.tr(crate::msg::desk::PLEASE_WAIT_REFRESH_FILES));
            return;
        };
        cx.spawn(async move |this, cx| {
            let file = cx
                .background_executor()
                .spawn(async move { MediaBatch::regular_file(&path).then_some(path) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if !view.file_browser.finish_file_check(token) {
                    return;
                }
                if !view.media_grid_ready() || !view.show_action_allowed(false, cx) {
                    return;
                }
                if view.workspace.arena.browser_tab != ArenaBrowserTab::Files
                    || !target.current(&view.workspace, view.gpu.live_input_layer())
                {
                    view.flash(view.tr(crate::msg::desk::TARGET_CHANGED_IMPORT_CANCELLED));
                } else if let Some(path) = file {
                    view.load_file_into_slot(&path);
                } else {
                    view.flash(view.tr(crate::msg::desk::FILE_MISSING_LINKED_REFRESH_FILES));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prompt_open_local_file(&mut self, cx: &mut Context<Self>) {
        if !self.media_grid_ready() || !self.show_action_allowed(false, cx) {
            return;
        }
        let Some(target) = MediaTarget::current(&self.workspace) else {
            return;
        };
        // This picker also accepts show files and lyrics, which need no visual pad.
        let tab = self.workspace.arena.browser_tab;
        let destination = MediaDestination::new(
            &self.workspace, self.gpu.live_input_layer(), target.layer as u16, false,
        );
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from(self.desk_copy().open_local_file)),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(first) = paths.into_iter().next() {
                    let file = cx
                        .background_executor()
                        .spawn(async move {
                            MediaBatch::regular_file(&first).then_some(first)
                        })
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if !view.media_grid_ready() || !view.show_action_allowed(false, cx) {
                            return;
                        }
                        let visual = file.as_deref().is_some_and(MediaBatch::supported);
                        if MediaTarget::current(&view.workspace) == Some(target)
                            && view.workspace.arena.browser_tab == tab
                            && (!visual || destination.as_ref().is_some_and(|dest| {
                                dest.current(&view.workspace, view.gpu.live_input_layer())
                            }))
                        {
                            if let Some(path) = file {
                                view.open_file(&path, cx);
                            } else {
                                view.flash(view.tr(crate::msg::desk::FILE_MISSING_LINKED_CHOOSE_LOCAL_ORIGINAL));
                            }
                        } else {
                            view.flash(view.tr(crate::msg::desk::TARGET_CHANGED_LOCKED_IMPORT_CANCELLED));
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn mount_source_to_slot(&mut self, shader_id: u8, label: &str) {
        if !self.media_grid_ready() {
            return;
        }
        let Some((l, c)) = self.pick_target_slot() else {
            return;
        };
        if self.workspace.place_slot_shader(l, c, shader_id, label).is_ok() {
            self.added_visual(l, c);
        } else {
            self.flash(self.tr(crate::msg::desk::CANNOT_ADD_VISUAL_CHECK_LAYER_TYPE));
        }
    }

    fn midi_badge_for(&self, target: MidiTarget) -> (Option<SharedString>, bool) {
        if !midi_mapping_active(&self.workspace, self.preflight.is_some()) {
            return (None, false);
        }
        let is_armed = self.midi_router.armed_target() == Some(target);
        if is_armed {
            let badge = if self.midi_router.learn_conflict().is_some() {
                self.tr(crate::msg::desk::USE)
            } else if self.midi_router.learn_issue().is_some() {
                self.tr(crate::msg::desk::TRY_AGAIN_GPUI_APP)
            } else {
                self.desk_copy().midi_waiting_badge
            };
            return (Some(SharedString::from(badge)), true);
        }
        let lbl = self
            .midi_router
            // Matrix cells are as narrow as 70 px; full localized names go
            // in the scrollable mapping list, never across adjacent pads.
            .describe_binding(&target)
            .unwrap_or_else(|| "+MIDI".to_string());
        (Some(SharedString::from(lbl)), false)
    }

    fn maybe_arm_midi(&mut self, target: MidiTarget) -> bool {
        if !midi_mapping_active(&self.workspace, self.preflight.is_some()) {
            return false;
        }
        if self.midi_routing() == MidiRouting::LearnOnly {
            self.midi_banks.dismiss();
            let cancel = self.midi_router.armed_target() == Some(target);
            self.drain_midi_before_mapping_change();
            if !cancel {
                self.midi_banks.arm(&mut self.midi_router, target);
            }
        }
        true
    }

    fn button_variant(
        cx: &App,
        bg: Color,
        fg: Color,
        border: Option<Color>,
    ) -> ButtonCustomVariant {
        let mut variant = ButtonCustomVariant::new(cx)
            .color(to_gpui_rgb(bg).into())
            .foreground(to_gpui_rgb(fg).into())
            .hover(to_gpui_rgb(bg).into())
            .active(to_gpui_rgb(bg).into());
        if let Some(b) = border {
            variant = variant.border(to_gpui_rgb(b).into());
        }
        variant
    }

    fn tap_tempo(&mut self) {
        self.tap_metronome();
    }

    fn handle_global_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        // Plain Escape cancels before an editor or IME can consume it. Leave
        // Shift+Esc for the Stage/desk pad stop, even during hover preview.
        let cancel = keymap::cancel_escape(ev);
        let cancelled_take = cancel && self.launch.pending();
        if cancel {
            self.cancel_take_on_press();
            self.picture_guard.reset();
            self.cancel_safety_gesture();
            if self.hover_preview.showing() {
                self.hover_preview.suspend();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            cx.notify();
        }
        if crate::stage_output::emergency_shortcut(ev)
            && (self.workspace.mode == StudioMode::OnAir || self.has_outputs())
        {
            self.emergency_cut(cx);
            cx.stop_propagation();
            return;
        }
        if self.covered_stage_key(ev, window, cx) {
            return;
        }
        if self.stop_pad_performance(ev, cx) {
            return;
        }
        if self.show_guard.reviewing() {
            if key == "escape" {
                self.show_guard.cancel();
                self.focus_handle.focus(window);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if self.preflight.is_some() {
            if key == "escape" {
                self.preflight = None;
                self.focus_handle.focus(window);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if self.drawer == Some(Drawer::Deck) {
            if key == "escape" {
                self.show_drawer(None, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.column_rename.is_some() {
            // Keep typing, IME and Enter in the field; never fire global pads.
            if key == "escape" {
                self.close_column_rename(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        // Leave menu navigation to GPUI, never play a pad behind a menu.
        if self.command_surface.is_some() {
            if key == "escape" {
                self.close_command_surface(window);
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if self.pad_editor_key(ev, window, cx) {
            return;
        }
        if self.phrase_key(ev, window, cx) {
            return;
        }
        if self.pad_properties_key(ev, window, cx) {
            return;
        }
        if self.workspace.arena.show_shortcuts {
            if !ev.is_held && matches!(key, "escape" | "f1") {
                self.workspace.arena.show_shortcuts = false;
                self.focus_handle.focus(window);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if self.track_rename_key(ev, window, cx) {
            return;
        }
        if key == "escape" && (self.domo.close() || self.coach.pause()) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.coach.active && key.len() == 1 && key.as_bytes()[0].is_ascii_digit()
            && !ev.keystroke.modifiers.control && !ev.keystroke.modifiers.platform
        {
            cx.stop_propagation();
            return;
        }
        if self.ndi_filter_key(ev, window, cx) {
            return;
        }
        if self.settings_search_key(ev, window, cx) {
            return;
        }
        if self.search_input.read(cx).focus_handle(cx).is_focused(window)
            || self.fx_search.read(cx).focus_handle(cx).is_focused(window)
            || self.fx_shelf.is_typing(window, cx)
            || (self.workspace.arena.browser_tab == ArenaBrowserTab::Files
                && self.shelf.search_visible()
                && self.file_search.read(cx).focus_handle(cx).is_focused(window))
        {
            if key == "escape" {
                self.focus_handle.focus(window);
            }
            return;
        }
        // Return to the dock before closing its editor. A modal surface or
        // a queued launch keeps its existing Escape priority.
        if key == "escape" && !cancelled_take && !ev.is_held && self.restore_monitor() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.dock_key(ev, window, cx) { return; }
        // The Windows key belongs to the OS (Win+D, Win+I, etc.). Do not
        // accidentally edit a show while switching to the desktop.
        let command = if cfg!(target_os = "macos") {
            ev.keystroke.modifiers.platform && !ev.keystroke.modifiers.control
        } else {
            ev.keystroke.modifiers.control && !ev.keystroke.modifiers.platform
        };
        if self.deck_shortcut(ev, command, window, cx) {
            return;
        }
        if matches!(key, "," | "comma")
            && !ev.is_held
            && !ev.keystroke.modifiers.alt && !ev.keystroke.modifiers.shift
            && command
            && self.workspace.mode == StudioMode::Authoring
            && self.focus_handle.is_focused(window) && self.drawer.is_none() && !self.show_splash
        {
            self.show_drawer(Some(Drawer::Preferences), window, cx);
            cx.stop_propagation();
            return;
        }
        if !ev.is_held
            && !ev.keystroke.modifiers.alt
            && !ev.keystroke.modifiers.shift
            && command
            && self.workspace.mode == StudioMode::Authoring
            && self.focus_handle.is_focused(window)
            && self.drawer.is_none()
            && !self.show_splash
            && !self.workspace.arena.show_shortcuts
        {
            if self.region_key(key, window, cx) {
                cx.stop_propagation();
                return;
            }
            if let Some(command) = PadAction::shortcut(key) {
                self.run_pad_action(command, None, window, cx);
                cx.stop_propagation();
                return;
            }
        }
        if key == "s"
            && !ev.is_held
            && !ev.keystroke.modifiers.alt
            && command
            && matches!(self.drawer, None | Some(Drawer::Shows))
            && !self.show_splash
        {
            self.save_shortcut(ev.keystroke.modifiers.shift, window, cx);
            cx.stop_propagation();
            return;
        }
        if ev.is_held
            || ev.keystroke.modifiers.control
            || ev.keystroke.modifiers.platform
            || ev.keystroke.modifiers.alt
        {
            return;
        }
        if self.drawer.is_some() {
            // Match the destinations advertised by the settings sidebar. Never
            // steal function keys from text fields, IMEs or an on-air lock.
            if self.settings_visible()
                && self.focus_handle.is_focused(window)
                && self.workspace.mode != StudioMode::OnAir
                && !self.show_splash
                && !ev.keystroke.modifiers.shift
                && matches!(key, "f6" | "f8")
            {
                if key == "f6" {
                    self.settings_layout(window, cx);
                } else {
                    self.open_routes_at(routing::Section::Audio, window, cx);
                }
                cx.stop_propagation();
                return;
            }
            if key == "escape" && self.drawer == Some(Drawer::Community)
                && self.close_packs(window, cx)
            {
                cx.stop_propagation();
                return;
            }
            if self.welcome_key(ev, window, cx) {
                return;
            }
            if key == "escape" {
                self.leave_tool(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.show_splash {
            if matches!(key, "escape" | "enter" | "space") {
                self.dismiss_splash(cx);
            }
            return;
        }
        if self.workspace.mode == StudioMode::OnAir
            && matches!(
                key,
                "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11"
            )
        {
            return;
        }
        if key == "escape" {
            if cancelled_take || self.board_open() {
                self.launch.clear();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.selecting() {
                self.region.close();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.workspace.arena.show_midi_map {
                self.toggle_midi_map();
                cx.notify();
            } else if self.workspace.arena.edit_pad.take().is_some() {
                cx.notify();
            }
            return;
        }
        // Don't fire a hidden column while editing a crop or a group.
        if self.region.captures_transport(&self.workspace, key)
            || (self.focused_editor()
                && (matches!(key, "[" | "]") || (key.len() == 1 && key.as_bytes()[0].is_ascii_digit())))
        {
            cx.stop_propagation();
            return;
        }
        // Trying a shortcut while assigning controls must not put a column,
        // a freeze or a blackout on Program. Emergency Cut was handled above.
        if self.workspace.arena.show_midi_map
            && matches!(key, "space" | "b" | "f" | "[" | "]" | "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
        {
            cx.stop_propagation();
            return;
        }
        if self.drum_key_down(ev, window, cx) {
            return;
        }
        if key == "j" {
            self.phrase_shortcut(ev.keystroke.modifiers.shift, window, cx);
            return;
        }
        match key {
            "f1" => self.toggle_shortcut_overlay(window),
            "f2" => self.layout(Layout::Studio),
            "f3" => self.layout(Layout::Perform),
            "f4" => self.layout(Layout::Browse),
            "f5" => self.layout(Layout::Custom),
            "f6" => self.show_drawer(Some(Drawer::Layout), window, cx),
            "f7" => self.show_drawer(Some(Drawer::Community), window, cx),
            "f8" => self.show_drawer(Some(Drawer::Network), window, cx),
            "f11" => self.show_drawer(Some(Drawer::Shows), window, cx),
            "f9" => self.show_drawer(Some(Drawer::Resolume), window, cx),
            "f10" => self.show_drawer(Some(Drawer::Conversion), window, cx),
            _ => {}
        }
        cx.notify();
        if key == "m" {
            self.toggle_midi_map();
            cx.notify();
            return;
        }
        match key {
            "space" => {
                if !self.workspace.toggle_transport_from_keyboard() {
                    self.flash(self.tr(crate::msg::desk::PREVIEW_CLIP_BY_NAME_PRESS_ESC));
                }
                cx.notify();
            }
            "b" => {
                self.toggle_blackout();
                cx.notify();
            }
            "f" => {
                self.toggle_freeze();
                cx.notify();
            }
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "0" => {
                let column = if key == "0" { 9 } else { u16::from(key.as_bytes()[0] - b'1') };
                self.fire_live_column(self.workspace.deck_start() + column);
                cx.notify();
            }
            _ => {}
        }
    }

    // =========================================================================
    // 1. COMMERCIAL SPLASH SCREEN (760x430)
    // =========================================================================
    fn render_splash_screen(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let pct = (self.splash_progress * 100.0).round() as u32;
        let gpu_spec = format!("{} · {}", self.gpu.adapter_name(), self.gpu.backend_name());
        let driver: SharedString = self.gpu.driver_info().trim().to_owned().into();
        let driver = if driver.is_empty() {
            s.splash_driver_unavailable.into()
        } else {
            driver
        };
        let phase = ((self.splash_progress.clamp(0.0, 0.999) * 4.0) as usize).min(3);
        let work_status = s.splash_work_states[phase];
        let [width, height] = self.workspace.arena.program_size();
        let hw_line = format!(
            "{} · {} · {width}×{height}",
            self.gpu.adapter_name(),
            self.gpu.backend_name()
        );

        let spec_items: [(&str, SharedString); 3] = [
            (s.splash_spec_labels[0], gpu_spec.into()),
            (s.splash_spec_labels[1], driver),
            (s.splash_spec_labels[2], work_status.into()),
        ];

        let mut spec_strip = h_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .rounded(px(8.0))
            .overflow_hidden();

        for (idx, (lbl, val)) in spec_items.into_iter().enumerate() {
            let mut cell = v_flex()
                .flex_1()
                .px(px(12.0))
                .py(px(8.0))
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(crate::theme::ui_px(9.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(to_gpui_rgb(p.arena_muted()))
                        .child(lbl),
                )
                .child(
                    div()
                        .text_size(crate::theme::ui_px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(to_gpui_rgb(p.arena_text()))
                        .truncate()
                        .child(val),
                );
            if idx < 2 {
                cell = cell.border_r_1().border_color(to_gpui_rgb(p.arena_seam()));
            }
            spec_strip = spec_strip.child(cell);
        }

        let hero_banner = div()
            .relative()
            .w_full()
            .h(px(250.0))
            .bg(to_gpui_rgb(p.arena_well()))
            .overflow_hidden()
            .when_some(self.gpu.splash_hero_image.clone(), |this, hero| {
                this.child(
                    img(ImageSource::Render(hero))
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(136.0))
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(to_gpui_hsla_alpha(p.arena_well(), 0.0), 0.0),
                        gpui::linear_color_stop(to_gpui_hsla_alpha(p.arena_well(), 0.96), 1.0),
                    )),
            )
            .child(
                h_flex()
                    .absolute()
                    .left(px(24.0))
                    .right(px(24.0))
                    .bottom(px(18.0))
                    .items_center()
                    .gap(px(14.0))
                    .when_some(self.logo_image.clone(), |this, logo| {
                        this.child(
                            img(ImageSource::Render(logo))
                                .w(px(38.0))
                                .h(px(38.0))
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(
                        v_flex()
                            .gap(px(3.0))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(to_gpui_rgb(p.arena_text()))
                                            .child(s.splash_title),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .bg(to_gpui_rgb(p.arena_header()))
                                            .border_1()
                                            .border_color(to_gpui_rgb(p.arena_seam()))
                                            .font_family(crate::theme::mono_family())
                                            .text_size(crate::theme::ui_px(9.5))
                                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                            .child(format!(
                                                "{} · v{}",
                                                s.splash_version_badge,
                                                env!("CARGO_PKG_VERSION")
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(to_gpui_rgb(p.arena_muted()))
                                    .child(s.splash_subtitle),
                            ),
                    ),
            );

        let splash_card = v_flex()
            .w(px(760.0))
            .h(px(430.0))
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .rounded(px(14.0))
            .shadow(vec![BoxShadow {
                color: gpui::rgba(0x000000cc).into(),
                offset: point(px(0.0), px(18.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
            }])
            .overflow_hidden()
            .child(hero_banner)
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .bg(to_gpui_rgb(p.arena_panel()))
                    .border_t_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .px(px(24.0))
                    .py(px(16.0))
                    .justify_between()
                    .child(spec_strip)
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(6.0))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(to_gpui_rgb(p.arena_text()))
                                            .child(s.splash_init_label),
                                    )
                                    .child(
                                        div()
                                            .font_family(crate::theme::mono_family())
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                                            .child(SharedString::from(format!("{pct}%"))),
                                    ),
                            )
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .h(px(2.0))
                                    .bg(to_gpui_rgb(p.arena_well()))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui::relative(
                                                self.splash_progress.clamp(0.02, 1.0),
                                            ))
                                            .bg(to_gpui_rgb(p.arena_teal_bright())),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .font_family(crate::theme::mono_family())
                                    .text_size(crate::theme::ui_px(10.0))
                                    .text_color(to_gpui_rgb(p.arena_dim()))
                                    .child(hw_line),
                            )
                            .child(
                                flat_btn(
                                    "splash-skip-btn",
                                    s.splash_skip,
                                    p.arena_control(),
                                    p.arena_text(),
                                    p.arena_seam(),
                                )
                                .px(px(10.0))
                                .py(px(7.0))
                                .text_size(crate::theme::ui_px(12.0))
                                .rounded(px(7.0))
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.dismiss_splash(cx);
                                    },
                                )),
                            ),
                    ),
            );

        div()
            .id("splash-root")
            .font(crate::theme::desk_font())
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .flex()
            .items_center()
            .justify_center()
            .when_some(self.gpu.splash_backdrop_image.clone(), |this, bg_img| {
                this.child(
                    img(ImageSource::Render(bg_img))
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(to_gpui_hsla_alpha(p.arena_well(), 0.78)),
            )
            .child(div().relative().child(splash_card))
    }

    // =========================================================================
    // 2. TOP NATIVE MENU BAR (22px, #242424, 1px #0e0e0e bottom)
    // =========================================================================
    fn can_pin_stage(&self) -> bool {
        !self.beginner_practice && self.stage_output.topmost_supported()
    }

    fn toggle_stage_pin(&mut self, cx: &mut Context<Self>) {
        if self.can_pin_stage() {
            if let Err(error) = self.stage_output.set_topmost(!self.stage_output.is_topmost()) {
                self.flash(error);
            }
            cx.notify();
        }
    }

    fn stage_pin_button(&self, id: &'static str, short: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.theme.palette;
        let pinned = self.stage_output.is_topmost();
        let label = if short {
            self.tr(crate::msg::desk::PIN)
        } else {
            self.tr(crate::msg::shared::ALWAYS_TOP)
        };
        flat_btn(
            id,
            label,
            if pinned { p.arena_teal() } else { p.arena_control() },
            if pinned { p.arena_active_clip_text() } else { p.arena_text() },
            p.arena_seam(),
        )
        .h(px(20.))
        .px(px(7.))
        .flex_shrink_0()
        .text_size(crate::theme::compact_px(10.5))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_stage_pin(cx)))
    }

    fn open_stage(&mut self, display: Option<&DisplayTarget>, cx: &mut App) {
        if beginner_blocks_external_output(self.beginner_practice) {
            self.flash(self.tr(crate::msg::desk::STAGE_OUTPUT_LOCKED_DURING_SAFE_PRACTICE));
            return;
        }
        if self.emergency_cut_latched || self.workspace.mode == StudioMode::OnAir {
            self.flash(self.tr(crate::msg::desk::UNLOCK_AIR_RESET_CUT_BEFORE_STARTING));
            return;
        }
        self.network_panel.meter.stop_local_test();
        let result = match display {
            Some(target) => self.stage_output.open_window_on(target, true, cx),
            None => self.stage_output.open_window(None, false, cx),
        };
        if let Err(error) = result {
            self.flash(format!(
                "{}: {error}",
                self.tr(crate::msg::desk::CANNOT_OPEN_STAGE_OUTPUT)
            ));
        }
    }

    fn render_top_menu_bar(&self, feedback: Option<console::Feedback>, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;
        let show_test_card = arena.show_test_card;
        let show_dj = arena.show_dj_booth;
        let strip_title = self.strip_title();
        let warp_on = arena.slice_warp_enabled;
        let show_midi_map = arena.show_midi_map;
        let view = cx.entity().clone();
        let fullscreen_label = self.tr(crate::msg::shared::FULLSCREEN);

        let make_menu_btn = |idx: usize, label: &'static str| {
            let v = view.clone();
            Button::new(SharedString::from(format!("arena-menu-{idx}")))
                .label(label)
                .xsmall()
                .compact()
                .custom(Self::button_variant(
                    cx,
                    p.arena_menu_bar(),
                    p.arena_text(),
                    None,
                ))
                .dropdown_menu(move |menu, window, cx| {
                    let menu = menu.min_w(px(230.)).check_side(gpui_component::Side::Right);
                    let editable = v.read(cx).context_editable();
                    let v0 = v.clone();
                    let v1 = v.clone();
                    let v2 = v.clone();
                    let v3 = v.clone();
                    match idx {
                        0 => menu
                            .map(|menu| {
                                // Read labels on open; click handlers use the live desk, not a cached page.
                                let cancel = v.read(cx).gpu.generating_posters();
                                let label = if cancel {
                                    v.read(cx).tr(crate::msg::desk::STOP_MAKING_THUMBNAILS)
                                } else {
                                    v.read(cx).tr(crate::msg::shared::FILL_MISSING_THUMBNAILS)
                                };
                                let target = v.downgrade();
                                let menu = menu.item(context_ui::action(p,"icons/image.svg",label,"").on_click(move |_, window, cx| {
                                    let _ = target.update(cx, |this, cx| {
                                        this.page_posters(cancel, window, cx);
                                    });
                                }));
                                let (warm, release) = v.read(cx).warm_stills_menu();
                                let view = v.downgrade();
                                menu.item(context_ui::action(p, "icons/zap.svg", warm, "").on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.warm_current_stills(window, cx);
                                    });
                                }))
                                .when_some(release, |menu, label| {
                                    let view = v.downgrade();
                                    menu.item(context_ui::action(p,"icons/refresh.svg",label,"").on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            this.release_warm_stills(window, cx);
                                        });
                                    }))
                                })
                            })
                            .separator()
                            .item(context_ui::danger(p, "icons/refresh.svg", s.menu_reset_comp, "").on_click(
                                move |_, _, cx| {
                                    v0.update(cx, |this, cx| {
                                        this.request_show_reset(cx);
                                    });
                                },
                            ))
                            .item(
                                context_ui::danger(p, "icons/stop.svg", s.menu_eject_all, "").on_click(move |_, _, cx| {
                                    v1.update(cx, |this, cx| {
                                        if this.workspace.mode == StudioMode::OnAir {
                                            return;
                                        }
                                        this.stop_all_layers();
                                        cx.notify();
                                    });
                                }),
                            ),
                        1 => Self::deck_actions(menu, window, cx, &v),
                        2 => Self::layer_actions(menu, window, cx, &v),
                        3 => {
                            let ws = &v.read(cx).workspace;
                            let selected = ws.pad_address(None).ok().and_then(|(l,c)| {
                                Some((l,c,ws.arena.project_generation,ws.clip_matrix.slot(l,c)?.transport.media_epoch))
                            });
                            if let Some(origin) = selected.filter(|_| editable) {
                                return Self::clip_menu(menu, window, cx, &v, origin);
                            }
                            let target = MediaTarget::current(ws);
                            let ready = editable && target.is_some_and(|t| {
                                t.destination.is_some() && matches!(t.role,TrackRole::Material | TrackRole::Overlay)
                            });
                            menu.item(context_ui::action(p,"icons/folder.svg",s.open_local_file,"")
                                .disabled(!ready).on_click(move |_, _, cx| {
                                    v0.update(cx, |this, cx| {
                                        if ready && this.context_editable() && MediaTarget::current(&this.workspace) == target {
                                            this.prompt_open_local_file(cx);
                                        }
                                    });
                                }))
                                .separator()
                                .item(PadAction::Properties.item(&v,None,false,cx))
                                .item(PadAction::Copy.item(&v,None,false,cx))
                                .item(PadAction::Paste.item(&v,None,false,cx))
                                .item(PadAction::Clone.item(&v,None,false,cx))
                        }
                        4 => {
                            let output_settings = v.read(cx).tr(crate::msg::shared::OUTPUT_SETTINGS);
                            let preflight = v.read(cx).tr(crate::msg::desk::PREFLIGHT_GPUI_APP);
                            let stage = v.read(cx).stage_shortcut();
                            let card_project = v.read(cx).workspace.arena.project_generation;
                            let card_sessions = v.read(cx).output_sessions();
                            let opened = v.read(cx).stage_output.is_open();
                            let window_intent = if opened {
                                v.read(cx).tr(crate::msg::shared::CLOSE_STAGE)
                            } else {
                                v.read(cx).tr(crate::msg::shared::WINDOW_DISPLAY)
                            };
                            let mut m = menu
                                .item(context_ui::action(p, "icons/settings.svg", output_settings, "").on_click({
                                    let view = v.clone();
                                    move |_, window, cx| {
                                        view.update(cx, |this, cx| {
                                            this.open_output_settings(window, cx)
                                        })
                                    }
                                }))
                                .item(context_ui::action(p, "icons/play.svg", preflight, "").on_click({
                                    let target = v.downgrade();
                                    move |_, _, cx| {
                                        let _ = target.update(cx, |this, cx| {
                                            if this.workspace.mode == StudioMode::Authoring
                                                && this.workspace.arena.project_generation == card_project
                                                && this.output_sessions() == card_sessions
                                                && this.drawer.is_none() && this.preflight.is_none()
                                            {
                                                this.begin_on_air_preflight(cx);
                                            }
                                        });
                                    }
                                }))
                                .separator()
                                .item(context_ui::action(p, "icons/monitor.svg", window_intent, "").on_click(
                                    move |_, window, cx| {
                                        v0.update(cx, |this, cx| {
                                            if opened {
                                                this.close_stage_shortcut(stage, window, cx);
                                            } else {
                                                this.run_stage_shortcut(stage, None, window, cx);
                                            }
                                        });
                                    },
                                ));
                            if v.read(cx).can_pin_stage() {
                                let target = v.downgrade();
                                let label = v.read(cx).tr(crate::msg::desk::STAGE_ALWAYS_TOP);
                                m = m.item(
                                    context_ui::action(p,"icons/arrow-up.svg",label,"")
                                        .checked(v.read(cx).stage_output.is_topmost())
                                        .on_click(move |_, _, cx| {
                                            let _ = target.update(cx, |this, cx| this.toggle_stage_pin(cx));
                                        }),
                                );
                            }
                            for d in enumerate_displays(cx) {
                                let vd = v.clone();
                                m = m.item(
                                    PopupMenuItem::new(SharedString::from(format!(
                                        "{} → {}",
                                        fullscreen_label, d.label
                                    )))
                                    .disabled(!d.can_project())
                                    .on_click(
                                        move |_, window, cx| {
                                            vd.update(cx, |this, cx| {
                                                this.run_stage_shortcut(stage, Some(&d), window, cx);
                                            });
                                        },
                                    ),
                                );
                            }
                            m.separator()
                                .item(
                                    context_ui::action(p, "icons/grid.svg", s.adv_warp_enable, "")
                                        .checked(warp_on)
                                        .on_click(move |_, _, cx| {
                                            v1.update(cx, |this, cx| {
                                                if this.workspace.mode == StudioMode::OnAir {
                                                    return;
                                                }
                                                this.workspace.arena.slice_warp_enabled =
                                                    !this.workspace.arena.slice_warp_enabled;
                                                this.reveal_browser(ArenaBrowserTab::Outputs);
                                                cx.notify();
                                            });
                                        }),
                                )
                                .item(
                                    context_ui::action(p, "icons/image.svg", s.menu_toggle_test_card, "")
                                        .checked(show_test_card)
                                        .on_click(move |_, _, cx| {
                                            v2.update(cx, |this, cx| {
                                                this.toggle_test_signal(show_test_card, card_project, card_sessions, cx);
                                            });
                                        }),
                                )
                                .item(context_ui::action(p, "icons/plus.svg", s.menu_new_slice, "").on_click(
                                    move |_, _, cx| {
                                        v3.update(cx, |this, cx| {
                                            let _ = this.workspace.reset_slice_warp();
                                            cx.notify();
                                        });
                                    },
                                ))
                        }
                        5 => menu
                            .item(context_ui::action(p, "icons/play.svg", v.read(cx).tr(crate::msg::desk::PRACTICE_DOMO), "").on_click(
                                move |_, window, cx| {
                                    v2.update(cx, |this, cx| {
                                        if this.context_editable() {
                                            this.show_drawer(Some(Drawer::Beginner), window, cx);
                                        }
                                    });
                                },
                            ))
                            .item(
                                context_ui::action(p, "icons/midi.svg", v.read(cx).tr(crate::msg::desk::MIDI_MAP), "M")
                                    .checked(show_midi_map)
                                    .on_click(move |_, _, cx| {
                                        v0.update(cx, |this, cx| {
                                            this.toggle_midi_map();
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(context_ui::action(p, "icons/help.svg", s.menu_shortcuts, "F1").on_click(
                                move |_, window, cx| {
                                    v1.update(cx, |this, cx| {
                                        this.toggle_shortcut_overlay(window);
                                        cx.notify();
                                    });
                                },
                            )),
                        _ => menu
                            .map(|menu| Self::phrase_entry_menu(menu, &v, cx).separator())
                            .item(
                                context_ui::action(p, "icons/grid.svg", strip_title, "")
                                    .checked(show_dj)
                                    .on_click(move |_, _, cx| {
                                        v0.update(cx, |this, cx| {
                                            this.customize(|a| a.booth = !a.booth);
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(context_ui::action(p, "icons/refresh.svg", s.menu_toggle_lang, "").on_click(
                                move |_, window, cx| {
                                    v1.update(cx, |this, cx| {
                                        this.toggle_locale(window, cx);
                                    });
                                },
                            )),
                    }
                })
        };

        let mut left_group = h_flex().items_center().gap(px(4.0));
        if let Some(logo) = self.logo_image.clone() {
            left_group = left_group.child(
                img(ImageSource::Render(logo))
                    .w(px(13.0))
                    .h(px(13.0))
                    .object_fit(ObjectFit::Contain),
            );
        }
        let mut menus = h_flex().items_center().gap(px(1.0));
        for (idx, item) in s.menu_items.iter().enumerate() {
            menus = menus.child(make_menu_btn(idx, item));
        }
        left_group = left_group
            .child(self.title_file_tools(cx))
            .child(menus)
            .child(self.title_layout(cx))
            .child(self.render_global_tools(cx));

        // Honest live hardware/protocol indicators
        let midi_live = self.midi_host.active_input_name().is_some()
            || self.midi_host.active_output_name().is_some();

        // Keep the LED strip and all buttons anchored while a message is visible.
        let compact_lights = console::compact_title_lights(self.window_size.0, feedback.is_some());
        let proto_indicator = |label: &'static str, active: bool, has_traffic: bool, valid: Color| {
            console::title_region(h_flex())
                .items_center()
                .gap(px(3.0))
                .px(px(4.0))
                .child(led_dot(
                    active,
                    if has_traffic { valid } else { p.arena_amber() },
                    p,
                ))
                .when(!compact_lights, |indicator| {
                    indicator.child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .text_size(crate::theme::compact_px(9.5))
                            .text_color(to_gpui_rgb(if has_traffic {
                                p.arena_text()
                            } else {
                                p.arena_muted()
                            }))
                            .child(label),
                    )
                })
        };

        let network_light = |label: &'static str, state: ReceiveState| {
            let legend = self.tr(crate::msg::desk::GREEN_RECENT_VALID_DATA_AMBER_LISTENING);
            let status = match state {
                ReceiveState::Off => self.tr(crate::msg::desk::NOT_LISTENING),
                ReceiveState::Listening => self.tr(crate::msg::desk::WAITING_DATA),
                ReceiveState::Receiving => self.tr(crate::msg::desk::DATA_RECEIVED),
            };
            proto_indicator(
                label,
                state != ReceiveState::Off,
                state == ReceiveState::Receiving,
                p.signal_ok,
            )
            .id(label)
            .tooltip(move |w, cx| {
                gpui_component::tooltip::Tooltip::new(format!("{label} · {status}\n{legend}"))
                    .build(w, cx)
            })
        };

        let show_preflight = !self.beginner_practice
            && (self.has_outputs() || self.prefs.layout == Layout::Perform
                || self.emergency_cut_latched || self.preflight.is_some());

        let right_group = h_flex()
            .items_center()
            .gap(px(5.0))
            .child(proto_indicator(
                "MIDI",
                midi_live,
                self.midi_host.active_input_name().is_some(),
                p.arena_teal_bright(),
            ))
            .when_some(self.net_sync.as_ref(), |group, hub| {
                let [prolink, stage, osc, dmx] = hub.indicators(&self.net_snapshot, Instant::now());
                group
                    .child(network_light("ProLink", prolink))
                    .child(network_light("StageLinQ", stage))
                    .child(network_light("OSC", osc))
                    .child(network_light("DMX", dmx))
            })
            .child(div().w(px(1.0)).h(px(12.0)).bg(to_gpui_rgb(p.arena_seam())))
            .child(
                flat_btn(
                    "top-midi-overlay",
                    s.midi_map_btn,
                    if arena.show_midi_map {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.show_midi_map {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    if arena.show_midi_map {
                        p.arena_teal_bright()
                    } else {
                        p.arena_seam()
                    },
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_midi_map();
                    cx.notify();
                })),
            )
            .when(self.beginner_practice, |group| {
                let label = if self.emergency_cut_latched {
                    self.tr(crate::msg::desk::END_PRACTICE_RESET)
                } else {
                    self.tr(crate::msg::desk::EXTERNAL_OUTPUTS_LOCKED)
                };
                group.child(div().px(px(6.)).text_size(crate::theme::compact_px(11.)).text_color(to_gpui_rgb(
                    if self.emergency_cut_latched { p.arena_amber() } else { p.arena_teal_bright() }
                )).child(label))
            })
            .when(show_preflight, |group| group.child(
                self.hold_button(
                    flat_btn(
                        "top-onair-lock-btn",
                        self.hold_caption(if self.emergency_cut_latched {
                            self.tr(crate::msg::desk::RESET_CUT)
                        } else {
                            self.tr(crate::msg::desk::PREFLIGHT)
                        }),
                        p.arena_control(),
                        p.arena_text(),
                        p.arena_seam(),
                    )
                    .h(px(28.))
                    .w(px(132.))
                    .text_size(crate::theme::compact_px(11.)),
                    cx,
                ),
            ));

        h_flex()
            .w_full()
            .h(px(30.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .px(px(10.0))
            .justify_between()
            .items_center()
            .child(left_group.flex_none())
            .child(feedback.map_or_else(console::title_spacer, |note| note.caption(p, self.window_size.0, compact_lights)))
            .child(right_group.flex_none())
    }

    // =========================================================================
    // 2B. ON-AIR LOCK TALLY STRIP (ONLY WHEN ON-AIR LOCK IS ACTIVE)
    // =========================================================================
    // =========================================================================
    // 3. UPPER DECK MATRIX (ROW 0 COMP+COLS + 4x10 MATRIX + MATRIX FOOTER)
    // =========================================================================
    fn render_clip_matrix_section(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        // Row 0 (22px): Left 220px Comp Controls + Right 10 Column Trigger Headers
        let live = self.workspace.mode == StudioMode::OnAir;
        let master_op = arena.master_opacity;
        let master_pct = (master_op * 100.0).round() as u32;
        let (master_midi, master_armed) = self.midi_badge_for(MidiTarget::MasterOpacity);
        let v_mst = view.clone();
        let v_mst_r = view.clone();
        let master_slider = compact_inline_fader(
            CompactFaderSpec {
                elem_id: "comp-master-m",
                drag_id: ParamDragId::MasterOpacity,
                norm: master_op,
                value_text: Some(SharedString::from(format!("{master_pct}%"))),
                height_px: if live {
                    crate::workspace::ON_AIR_MIN_HIT_TARGET_PX
                } else {
                    16.
                },
                fill_color: p.arena_teal(),
                danger_mode: master_op < 0.995,
                midi_badge: master_midi,
                midi_armed: master_armed,
            },
            p,
            move |val, _, cx| {
                v_mst.update(cx, |this, cx| {
                    if !this.maybe_arm_midi(MidiTarget::MasterOpacity) {
                        this.workspace.arena.master_opacity = val;
                    }
                    cx.notify();
                });
            },
            move |_, cx| {
                v_mst_r.update(cx, |this, cx| {
                    this.workspace.arena.master_opacity = 1.0;
                    cx.notify();
                });
            },
        );

        let comp_left = h_flex()
            .w(px(LAYER_STRIP_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_clip_title()))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .px(px(4.0))
            .gap(px(3.0))
            .items_center()
            .when(!live, |row| {
                row.child(
                    arena_square_btn(
                        "comp-bypass-all",
                        16.0,
                        if arena.global_bypass {
                            p.arena_teal()
                        } else {
                            p.arena_control()
                        },
                        p.arena_seam(),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::compact_px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(if arena.global_bypass {
                                p.arena_active_clip_text()
                            } else {
                                p.arena_text()
                            }))
                            .child("B"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.midi_routing() != MidiRouting::Perform { return; }
                        this.workspace.arena.global_bypass = !this.workspace.arena.global_bypass;
                        cx.notify();
                    })),
                )
            })
            .when(self.workspace.mode != StudioMode::OnAir, |row| {
                row.child(
                    arena_square_btn(
                        "comp-midi-toggle",
                        16.0,
                        if arena.show_midi_map {
                            p.arena_teal()
                        } else {
                            p.arena_control()
                        },
                        p.arena_seam(),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::compact_px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(to_gpui_rgb(if arena.show_midi_map {
                                p.arena_active_clip_text()
                            } else {
                                p.arena_text()
                            }))
                            .child("M"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_midi_map();
                        cx.notify();
                    })),
                )
            })
            .child(
                div()
                    .text_size(crate::theme::compact_px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(if live {
                        self.tr(crate::msg::desk::MASTER_GPUI_APP)
                    } else {
                        s.composition
                    }),
            )
            .child(master_slider);

        let mut col_headers_row = h_flex().flex_1().h_full().min_w_0();
        let scene_column = self.workspace.current_scene_column();
        let board_column = self.board_column();
        let cue_only = (self.pad_preview_only() || self.selecting()) && !arena.show_midi_map;
        let broadcast = live || self.has_outputs();
        let signals = if broadcast { self.picture_signals() } else { Default::default() };
        for col in 0..VISIBLE_COLS {
            let col_u16 = self.workspace.deck_start() + col as u16;
            let is_active_col = scene_column == Some(col_u16);
            let previewed = board_column == Some(col_u16);
            let inspect = cue_only && !self.selecting() && self.workspace.column_has_content(col_u16);
            let ready = if broadcast {
                !cue_only && self.workspace.is_launchable_with(col_u16, signals)
            } else {
                !cue_only && self.workspace.is_launchable_column(col_u16)
            };
            let (col_midi, col_armed) =
                self.midi_badge_for(MidiTarget::ColumnTrigger(usize::from(col_u16)));
            let mut hdr = div()
                .id(("arena-col-hdr", usize::from(col_u16)))
                .children(self.guide_pin(Spot::Scene(col_u16)))
                .relative()
                .flex_1()
                .h_full()
                .min_w_0()
                .bg(to_gpui_rgb(if is_active_col {
                    p.arena_teal()
                } else {
                    p.arena_clip_title()
                }))
                .border_r_1()
                .border_color(to_gpui_rgb(p.arena_seam()))
                .px(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(previewed, |hdr| hdr.border_b_2().border_color(to_gpui_rgb(p.arena_amber())))
                .when(!is_active_col && (ready || inspect), |hdr| hdr.hover(move |style| {
                    style.bg(to_gpui_rgb(p.arena_control_hover()))
                }))
                .stage_control(press::Hit::Column(col_u16), cx, move |this, event: &gpui::ClickEvent, _, cx| {
                    if this.selecting() || region::modified(event) || event.click_count() > 1 || this.pad_preview_only() != cue_only && !this.workspace.arena.show_midi_map {
                        return;
                    }
                    if cue_only {
                        this.inspect_column(col_u16);
                    } else if !this.maybe_arm_midi(MidiTarget::ColumnTrigger(usize::from(col_u16))) {
                        this.fire_live_column(col_u16);
                    }
                    cx.notify();
                })
                .when(!self.selecting() && !arena.show_midi_map, |hdr| {
                    let owner = cx.weak_entity();
                    let surface = if live { context_ui::Surface::Timing } else { context_ui::Surface::Workspace };
                    hdr.studio_menu_for(surface, cx, move |menu, _, cx| {
                        let Some(desk) = owner.upgrade() else {
                            return menu;
                        };
                        if live {
                            Self::column_preview_menu(menu, &desk, col_u16, cx)
                        } else {
                            Self::column_menu(menu, &desk, col_u16, cx)
                        }
                    })
                })
                .when(col_midi.is_none(), |this| {
                    this.child(
                        div()
                            .min_w_0()
                            .text_size(crate::theme::compact_px(if live { 12. } else { 11. }))
                            .font_weight(if is_active_col {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(to_gpui_rgb(if is_active_col {
                                p.arena_active_clip_text()
                            } else if previewed {
                                p.arena_amber_text()
                            } else if !ready && !inspect {
                                p.arena_dim()
                            } else {
                                p.arena_text()
                            }))
                            .truncate()
                            .child(
                                if let Some(name) = &arena.column_names[usize::from(col_u16)] {
                                    format!("{}  {name}", col + 1)
                                } else if arena.active_deck == 0 {
                                    s.col_headers[col].to_string()
                                } else {
                                    (col + 1).to_string()
                                },
                            ),
                    )
                });
            if let Some(badge) = col_midi {
                hdr = hdr.child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(to_gpui_hsla_alpha(
                            if col_armed {
                                p.arena_teal()
                            } else {
                                Color::hex(0x134e54)
                            },
                            if col_armed { 0.92 } else { 0.88 },
                        ))
                        .border_1()
                        .border_color(to_gpui_rgb(p.arena_teal_bright()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .font_family(crate::theme::mono_family())
                                .text_size(crate::theme::compact_px(8.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(to_gpui_rgb(Color::hex(0xfafafa)))
                                .child(badge),
                        ),
                );
            }
            col_headers_row = col_headers_row.child(hdr);
        }

        let row0 = h_flex()
            .w_full()
            .h(px(if live {
                crate::workspace::ON_AIR_MIN_HIT_TARGET_PX + 1.
            } else {
                22.
            }))
            .flex_shrink_0()
            .border_b_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(comp_left)
            .child(
                div()
                    .id("comp-eject-all")
                    .w(px(STOP_COLUMN_PX))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_r_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .bg(to_gpui_rgb(p.arena_clip_title()))
                    .text_size(crate::theme::compact_px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if live { self.tr(crate::msg::desk::STOP) } else { self.tr(crate::msg::desk::STOP_ALL) })
                    .when(!live && !self.selecting() && self.midi_routing() == MidiRouting::Perform, |button| {
                        button.cursor_pointer()
                            .hover(|s| s.bg(to_gpui_rgb(p.arena_red())).text_color(to_gpui_rgb(p.destructive_foreground)))
                            .stage_control(press::Hit::StopAll, cx, |this, _, window, cx| {
                                if this.workspace.mode == StudioMode::Authoring && this.midi_routing() == MidiRouting::Perform {
                                    this.stop_all_layers();
                                    this.focus_handle.focus(window);
                                    cx.notify();
                                }
                            })
                    }),
            )
            .child(col_headers_row);

        // Rows 1..4 (4 Layers, each 90px tall -> 4x10 flush 16:9 clip cells)
        let mut rows_col = v_flex().w_full().flex_1().min_h_0();
        for layer_idx in self.workspace.layer_order().into_iter().rev().map(usize::from) {
            rows_col = rows_col.child(self.render_matrix_layer_row(layer_idx, cx));
        }

        // Matrix Footer (23px): Deck tabs | Horizontal A/B Crossfader | Global BPM + 4 beat LEDs
        let footer = self.render_matrix_footer(cx);

        v_flex()
            .w_full()
            .h(px(self.desk_matrix_height()))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_b_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(row0)
            .child(rows_col)
            .child(footer)
    }

    fn select_desk_deck(&mut self, deck: usize) {
        if deck < self.workspace.deck_count() && self.workspace.arena.active_deck != deck {
            // Reprise targets are absolute, so changing the visible page
            // would not otherwise invalidate a cross-deck beat reservation.
            self.cancel_take_on_press();
            self.workspace.select_deck(deck);
        }
    }

    // A Spout receiver owns the destination even during WAIT. Do not
    // pass this as an uploaded live frame: the visible picture is the
    // underlying clip until the next texture arrives.
    fn waiting_spout_layer(&self) -> Option<u16> {
        let layer = self.network_panel.spout.reserved_layer()?;
        (self.gpu.live_stage_layer(&self.workspace) != Some(layer)).then_some(layer)
    }

    fn picture_signals(&self) -> crate::workspace::PictureSignals {
        let ws = &self.workspace;
        crate::workspace::PictureSignals::observe(
            ws,
            self.gpu.live_stage_layer(ws),
            STAGE_LAYERS.map(|l| self.gpu.picture_uploaded(ws, l)),
        )
    }

    fn fire_live_column(&mut self, col: u16) {
        if col >= self.workspace.stage_columns() || self.midi_routing() != MidiRouting::Perform {
            return;
        }
        self.launch.clear();
        if self.waiting_spout_layer().is_some_and(|layer| {
            self.workspace.column_check(col, self.picture_signals()).lanes.iter()
                .any(|lane| lane.layer == layer && lane.changed)
        }) {
            self.flash(self.tr(crate::msg::shared::SPOUT_WAITING_STOP_RECEIVING_FIRST));
            return;
        }
        if self.workspace.failed_column(col, |k| self.gpu.media_retry_error(k).is_some()) {
            self.flash(self.tr(crate::msg::desk::COLUMN_HELD_RETRY_FAILED_CLIP_PREVIEW));
            return;
        }
        self.picture_guard.reset();
        if (self.workspace.mode == StudioMode::OnAir || self.has_outputs())
            && self.workspace.would_blank_column_with(col, self.picture_signals())
        {
            self.flash(self.tr(crate::msg::desk::NO_VISIBLE_PICTURE_COLUMN_CHECK_BYPASS));
            return;
        }
        if self.workspace.commit_preflighted_column(col).is_err() {
            use crate::workspace::column_check::LaneAction;
            let review = self.workspace.column_check(col, self.picture_signals());
            let note = if review.lanes.iter().any(|lane| lane.action == LaneAction::Offline) {
                self.tr(crate::msg::desk::RELINK_MISSING_MEDIA)
            } else if !self.workspace.column_has_content(col) {
                self.tr(crate::msg::desk::EMPTY_COLUMN_NO_CUT)
            } else if review.lanes.iter().any(|lane| lane.action == LaneAction::KeepManual) {
                self.tr(crate::msg::desk::TAP_LYRICS_AUDIO_SEPARATELY)
            } else {
                self.tr(crate::msg::shared::NO_PLAYABLE_VISUAL)
            };
            self.flash(note);
        } else {
            self.guide_action(Spot::Scene(col));
        }
    }

    // Pointer and mapped MIDI pads share this gate. In particular, restoring
    // an unbound show placeholder must not open a default input.
    fn fire_live_pad(&mut self, layer: u16, col: u16) {
        if col >= self.workspace.stage_columns()
            || !STAGE_LAYERS.contains(&layer)
            || self.midi_routing() != MidiRouting::Perform
        {
            return;
        }
        let Some(slot) = self.workspace.clip_matrix.slot(layer, col) else { return; };
        self.launch.clear();
        if self.waiting_spout_layer() == Some(layer) {
            self.flash(self.tr(crate::msg::shared::SPOUT_WAITING_STOP_RECEIVING_FIRST));
            return;
        }
        if slot.lyrics.is_some() && self.gpu.live_input_layer() == Some(layer) {
            if slot.active {
                self.workspace.eject_arena_layer(layer);
            } else {
                self.flash(self.tr(crate::msg::desk::RELEASE_LIVE_VIDEO_LAYER_FIRST));
            }
            return;
        }
        #[cfg(any(windows, target_os = "macos"))]
        let is_audio = slot.audio_input.is_some();
        if let Some(pad) = &slot.audio_input {
            if !cfg!(any(windows, target_os = "macos")) || pad.source.is_none() {
                if self.workspace.mode == StudioMode::Authoring && !self.workspace.arena.take_active {
                    let _ = self.operator_preview(layer, col);
                    self.reveal_browser(ArenaBrowserTab::Sources);
                }
                self.flash(self.tr(crate::msg::desk::BIND_LOCAL_AUDIO_INPUT_SOURCES_FIRST));
                return;
            }
        }
        if !slot.has_media && slot.offline_path.is_none() { return; }
        if !self.workspace.slot_role_compatible(layer, col) {
            self.flash(self.tr(crate::msg::desk::PAD_PARKED_SWITCH_BACK_COMPATIBLE_LAYER));
            return;
        }
        if self.workspace.failed_launch(layer, col, |k| self.gpu.media_retry_error(k).is_some()) {
            self.flash(self.tr(crate::msg::desk::CLIP_UNAVAILABLE_CLICK_PAD_RETRY_PREVIEW));
            return;
        }
        // Committing a new audio pad also releases the old cell and linked
        // lyrics. Check for an unavailable route before any of those changes.
        #[cfg(any(windows, target_os = "macos"))]
        if !slot.active {
            if let Some(reason) = slot.audio_input.as_ref()
                .and_then(|pad| pad.source.as_ref())
                .and_then(|source| self.audio_pad_warning(source))
            {
                self.flash(reason);
                return;
            }
        }
        self.picture_guard.reset();
        if (self.workspace.mode == StudioMode::OnAir || self.has_outputs())
            && self.workspace.would_blank_clip(layer, col, self.picture_signals())
        {
            self.flash(if slot.lyrics.is_some() {
                self.tr(crate::msg::desk::LAYER_HOLDS_ONLY_PICTURE_USE_SEPARATE)
            } else {
                self.tr(crate::msg::desk::PICTURE_HELD_CHECK_NEW_CLIPS_OPACITY)
            });
            return;
        }
        if self.workspace.commit_preflighted_clip(layer, col).is_err() {
            self.flash(self.tr(crate::msg::desk::PAD_UNAVAILABLE_CHECK_SOURCE_TRANSITION));
            return;
        }
        #[cfg(any(windows, target_os = "macos"))]
        if is_audio {
            self.sync_audio_pad_event();
        }
        self.guide_action(Spot::Thumb(layer, col));
    }

    fn render_matrix_footer(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;
        let view = cx.entity().clone();

        let decks = self.render_deck_tabs(cx);
        if self.selecting() {
            return self.region_footer(decks, cx);
        }

        // Center horizontal A/B crossfader
        let (xf_midi, xf_armed) = self.midi_badge_for(MidiTarget::Crossfader);
        let vx = view.clone();
        let vxr = view.clone();
        let xf = h_flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .font_family(crate::theme::mono_family())
                    .text_size(crate::theme::compact_px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child("A"),
            )
            .child(
                horizontal_crossfader(
                    arena.crossfader,
                    p,
                    xf_midi,
                    xf_armed,
                    move |val, _, cx| {
                        vx.update(cx, |this, cx| {
                            if !this.maybe_arm_midi(MidiTarget::Crossfader) {
                                this.workspace.arena.crossfader = val;
                            }
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        vxr.update(cx, |this, cx| {
                            this.workspace.arena.crossfader = 0.5;
                            cx.notify();
                        });
                    },
                )
                .when(self.workspace.mode == StudioMode::OnAir, |el| {
                    el.h(px(crate::workspace::ON_AIR_MIN_HIT_TARGET_PX))
                }),
            )
            .child(
                div()
                    .font_family(crate::theme::mono_family())
                    .text_size(crate::theme::compact_px(9.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(p.arena_amber()))
                    .child("B"),
            );

        if self.workspace.mode == StudioMode::OnAir {
            return self.render_live_footer(xf, cx);
        }

        // The clock, click, beat LEDs and musical gestures share one phase.
        let bpm_group = h_flex()
            .items_center()
            .gap(px(3.0))
            .child(
                div()
                    .px(px(6.0))
                    .py(px(1.5))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .border_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .font_family(crate::theme::mono_family())
                    .text_size(crate::theme::compact_px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(to_gpui_rgb(if self.holding_tempo() {
                        p.arena_amber_text()
                    } else {
                        p.arena_teal_bright()
                    }))
                    .child(SharedString::from(if self.holding_tempo() {
                        format!("≈{:.1}", arena.bpm)
                    } else {
                        format!("{:.2}", arena.bpm)
                    })),
            )
            .child(
                flat_btn(
                    "bpm-minus",
                    "-",
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.adjust_bpm(-1.0);
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "bpm-plus",
                    "+",
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.adjust_bpm(1.0);
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "bpm-half",
                    "÷2",
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.scale_bpm(0.5);
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "bpm-double",
                    "×2",
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.workspace.scale_bpm(2.0);
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "bpm-tap",
                    s.bpm_tap,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.maybe_arm_midi(MidiTarget::BpmTap) {
                        this.tap_tempo();
                    }
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "bpm-resync",
                    s.bpm_resync,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.launch.clear();
                    this.workspace.arena.beat_phase = 0.0;
                    this.reset_metronome_phase();
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "bpm-link-tog",
                    "Link",
                    if arena.pro_link.lock_to_master_bpm {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.pro_link.lock_to_master_bpm {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_muted()
                    },
                    p.arena_seam(),
                )
                .h(px(17.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_dj_link(cx);
                })),
            )
            .child(self.metronome_button(cx));

        h_flex()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_menu_bar()))
            .px(px(6.0))
            .justify_between()
            .items_center()
            .child(decks)
            .child(xf)
            .child(bpm_group)
    }

    // =========================================================================
    // 4. LOWER 4-COLUMN RESOLUME ARENA 7 DOCK
    // =========================================================================
    fn render_lower_dock(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.workspace.mode == StudioMode::OnAir || self.board_open() {
            return self.render_col1_monitors(self.window_size.0, cx).into_any_element();
        }
        if let Some(panel) = self.pad_properties_dock(cx) {
            return panel;
        }
        if let Some(page) = self.expanded_page() {
            return self.render_focused_dock(page, cx);
        }
        let screen = self.window_size.0;
        let mut plan = self.prefs.dock_plan(screen);
        self.include_transient_browser(&mut plan.layout);
        let panels = plan.layout.sizes(screen);
        let mut group = h_resizable(("desk", plan.group_id(screen)));
        for (kind, width) in &panels {
            let panel = match kind {
                Panel::Monitors => self.render_col1_monitors(*width, cx),
                Panel::Mixer => self.render_col2_inspector(false, *width, cx),
                Panel::Clip if plan.tabs => self.render_col2_inspector(true, *width, cx),
                Panel::Clip => self.render_col3_clip_inspector(cx),
                Panel::Browser => self.render_col4_browser(*width, cx),
            };
            group = group.child(
                resizable_panel()
                    .size(px(*width))
                    .size_range(px(kind.min_width())..px(32768.))
                    .child(panel),
            );
        }
        let view = cx.weak_entity();
        group
            .on_resize(move |state, _, cx| {
                let sizes: Vec<f32> = state.read(cx).sizes().iter().copied().map(f32::from).collect();
                let _ = view.update(cx, |this, cx| {
                    if this.workspace.mode == StudioMode::Authoring
                        && !this.beginner_practice && !this.focused_editor()
                        && !this.transient_browser_visible()
                        && this.prefs.resize_dock(this.window_size.0, plan, &sizes)
                    {
                        // Do not call layout(): dragging a divider is not a tab switch.
                        this.persist_preferences();
                        cx.notify();
                    }
                });
            })
            .into_any_element()
    }

    // ---- Col 2: Composition / Layer / Knobs Parameter Tree ----
    fn render_fx_scope(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let s = self.desk_copy();
        let mut row = h_flex().flex_wrap().items_center().gap(px(3.0));
        for (scope, label) in [
            (FxScope::Composition, s.tab_composition),
            (FxScope::Layer, s.tab_layer),
            (FxScope::Clip, self.tr(crate::msg::shared::CLIP)),
        ] {
            row = row.child(
                self.keycap(format!("fx-{id}-{scope:?}"), label, self.fx_scope == scope)
                    .h(px(21.0))
                    .px(px(6.0))
                    .text_size(crate::theme::compact_px(10.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_browser_scope(scope, cx);
                    })),
            );
        }
        let target = self.fx_scope.resolve(&self.workspace);
        let label = match target {
            Some(FxTarget::Preview) => self.tr(crate::msg::shared::PREVIEW_QUICK_PREVIEW).to_owned(),
            Some(FxTarget::Program) => self.tr(crate::msg::desk::PROGRAM).to_owned(),
            Some(FxTarget::Layer(track)) => format!("L{}", track + 1),
            Some(FxTarget::Clip { layer, column, .. }) => format!(
                "{} · {} {}",
                ui_layer_name(usize::from(layer), s),
                self.tr(crate::msg::shared::COLUMN),
                column % DECK_COLUMNS + 1
            ),
            None if self.workspace.arena.audition.draft.is_some() => self
                .tr(crate::msg::desk::RETURN_COMPOSITION_REVIEW_PREVIEW)
                .to_owned(),
            None if self.fx_scope == FxScope::Clip => self
                .tr(crate::msg::desk::SELECT_VISUAL_CLIP_LAYER)
                .to_owned(),
            None => self.tr(crate::msg::desk::SELECT_STAGE_LAYER).to_owned(),
        };
        row.px(px(5.0))
            .py(px(3.0))
            .child(self.body_text(label))
            .when(
                self.workspace.mode == StudioMode::Authoring
                    && target.is_some_and(|t| t != FxTarget::Preview),
                |row| row.child(self.fx_history_controls(id, cx)),
            )
    }

    fn render_fx_trigger(
        &self,
        target: FxTarget,
        kind: u8,
        trigger: crate::fx::Trigger,
        cx: &mut Context<Self>,
    ) -> Div {
        use crate::fx::Trigger::*;
        let p = self.theme.palette;
        let key = fx_history::Key::new(target, &self.workspace);
        let id = fx_identity((key, kind));
        let mut choices = h_flex().w_full().flex_wrap().items_center().gap(px(2.));
        for (source, label) in [
            (Off, self.tr(crate::msg::shared::FREE)),
            (Hit, self.tr(crate::msg::shared::HIT)),
            (Band, self.tr(crate::msg::shared::F8)),
            (Drum, self.tr(crate::msg::shared::DRUM)),
            (Inst, self.tr(crate::msg::shared::INST)),
            (Vocal, self.tr(crate::msg::shared::VOCAL)),
            (BassLine, self.tr(crate::msg::shared::BASS)),
            (Kick, self.tr(crate::msg::shared::KICK)),
            (Snare, self.tr(crate::msg::shared::SNARE)),
            (Hats, self.tr(crate::msg::shared::HATS)),
            (Bass, self.tr(crate::msg::shared::LOW)),
            (Mids, self.tr(crate::msg::shared::MID_BANDS)),
            (Treble, self.tr(crate::msg::shared::HIGH)),
        ] {
            // An older show can still indicate its precise saved filter. New
            // narrow-band gates are configured once in F8, not on every slot.
            if matches!(source, Kick | Snare | Hats | Bass | Mids | Treble) && source != trigger {
                continue;
            }
            choices = choices.child(
                self.keycap(format!("fx-listen-{id}-{source:?}"), label, source == trigger)
                    .h(px(22.))
                    .px(px(5.))
                    .text_size(crate::theme::compact_px(10.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.edit_fx(key, kind, FxEdit::Listen(source)) {
                            this.flash(this.tr(crate::msg::desk::FX_TARGET_CHANGED_LOCKED));
                        }
                        cx.notify();
                    })),
            );
        }
        if let Some(order) = self.fx_order(key, kind, cx) {
            choices = choices.child(div().flex_1()).child(order);
        }
        let mut panel = v_flex().w_full().gap(px(3.)).pb(px(3.)).child(choices);
        if trigger != Off {
            let meter = match self.gpu.fx_trigger_level(trigger) {
                Some(amount) => div()
                    .w_full()
                    .h(px(3.))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(div().h_full().w(gpui::relative(amount)).bg(to_gpui_rgb(p.arena_teal()))),
                None => div()
                    .text_size(crate::theme::compact_px(10.))
                    .text_color(to_gpui_rgb(p.arena_amber()))
                    .child(self.tr(crate::msg::desk::WAITING_AUDIO_F8)),
            };
            panel = panel.child(meter);
        }
        panel
    }

    fn render_col2_inspector(&self, combined: bool, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;
        let sel_layer = arena.selected_layer.min(4);
        let strip = &arena.layer_strips[sel_layer];
        let layer_op = self
            .workspace
            .clip_matrix
            .layer_opacity
            .get(sel_layer)
            .copied()
            .unwrap_or(1.0);
        let view = cx.entity().clone();

        let active = self.editor_page(combined);
        let show_jam = active == dock_tabs::Page::Pads;
        let show_clip = active == dock_tabs::Page::Clip;
        let tab_bar = self.inspector_tabs(active, width, combined, cx);
        if show_jam {
            return v_flex()
                .size_full()
                .bg(to_gpui_rgb(p.arena_panel()))
                .children(tab_bar)
                .child(div().flex_1().min_h_0().w_full().child(self.render_jam_panel(cx)));
        }

        if show_clip {
            return v_flex()
                .size_full()
                .bg(to_gpui_rgb(p.arena_panel()))
                .children(tab_bar)
                .child(div().flex_1().min_h_0().w_full().child(self.render_col3_clip_inspector(cx)));
        }

        let body: AnyElement = match arena.inspector_tab {
            ArenaInspectorTab::Composition => {
                let (mst_midi, mst_armed) = self.midi_badge_for(MidiTarget::MasterOpacity);
                let (xf_midi, xf_armed) = self.midi_badge_for(MidiTarget::Crossfader);
                let v1 = view.clone();
                let v1r = view.clone();
                let v2 = view.clone();
                let v2r = view.clone();
                v_flex()
                    .w_full()
                    .p(px(6.0))
                    .gap(px(4.0))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "comp-mst-op",
                            drag_id: ParamDragId::MasterOpacity,
                            label: s.comp_master_opacity.into(),
                            value_text: format!(
                                "{}%",
                                (arena.master_opacity * 100.0).round() as u32
                            )
                            .into(),
                            norm: arena.master_opacity,
                            fill_color: p.arena_teal(),
                            danger_mode: arena.master_opacity < 0.995,
                            bipolar: false,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 82.0,
                            value_width_px: 48.0,
                            show_mod_badge: false,
                            midi_badge: mst_midi,
                            midi_armed: mst_armed,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            v1.update(cx, |this, cx| {
                                if !this.maybe_arm_midi(MidiTarget::MasterOpacity) {
                                    this.workspace.arena.master_opacity = val;
                                }
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            v1r.update(cx, |this, cx| {
                                this.workspace.arena.master_opacity = 1.0;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(recessed_slider(
                        RecessedSliderSpec {
                            elem_id: "comp-xfader",
                            drag_id: ParamDragId::Crossfader,
                            label: s.crossfader_label.into(),
                            value_text: format!("{}%", (arena.crossfader * 100.0).round() as u32)
                                .into(),
                            norm: arena.crossfader,
                            fill_color: p.arena_teal(),
                            danger_mode: false,
                            bipolar: true,
                            mod_source: ModSource::None,
                            mod_level: 0.0,
                            track_height_px: 17.0,
                            label_width_px: 82.0,
                            value_width_px: 48.0,
                            show_mod_badge: false,
                            midi_badge: xf_midi,
                            midi_armed: xf_armed,
                        },
                        p,
                        s,
                        move |val, _, cx| {
                            v2.update(cx, |this, cx| {
                                if !this.maybe_arm_midi(MidiTarget::Crossfader) {
                                    this.workspace.arena.crossfader = val;
                                }
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            v2r.update(cx, |this, cx| {
                                this.workspace.arena.crossfader = 0.5;
                                cx.notify();
                            });
                        },
                        None,
                    ))
                    .child(self.render_program_settings("composition", cx))
                    .into_any_element()
            }
            ArenaInspectorTab::Knobs => {
                let mut grid = v_flex().w_full().p(px(6.0)).gap(px(6.0));
                for row_idx in 0..2usize {
                    let mut row = h_flex().w_full().gap(px(6.0));
                    for col_idx in 0..4usize {
                        let k_idx = row_idx * 4 + col_idx;
                        let knob = &arena.knobs[k_idx];
                        let vk = view.clone();
                        let vkr = view.clone();
                        let (k_midi, _) = self.midi_badge_for(MidiTarget::DashboardKnob(k_idx));
                        row = row.child(
                            rotary_knob_widget(
                                RotaryKnobSpec {
                                    elem_id: &format!("dial-{k_idx}"),
                                    idx: k_idx,
                                    label: s.knob_names[k_idx].into(),
                                    show_midi_badge: k_midi.is_some(),
                                    cc_tag: k_midi.unwrap_or_default(),
                                    value: knob.value,
                                    mod_source: knob.mod_source,
                                    mod_level: self.audio_mod_level(knob.mod_source),
                                    accent: p.arena_teal_bright(),
                                },
                                p,
                                move |val, _, cx| {
                                    vk.update(cx, |this, cx| {
                                        if !this.maybe_arm_midi(MidiTarget::DashboardKnob(k_idx)) {
                                            this.workspace.arena.knobs[k_idx].value = val;
                                        }
                                        cx.notify();
                                    });
                                },
                                move |_, cx| {
                                    vkr.update(cx, |this, cx| {
                                        let def = this.workspace.arena.knobs[k_idx].default_value;
                                        this.workspace.arena.knobs[k_idx].value = def;
                                        cx.notify();
                                    });
                                },
                            )
                            .flex_1()
                            .h(px(86.0)),
                        );
                    }
                    grid = grid.child(row);
                }
                grid.into_any_element()
            }
            #[cfg(any(windows, target_os = "macos"))]
            ArenaInspectorTab::Layer | ArenaInspectorTab::NodeGraph
                if self.workspace.track_role(sel_layer as u16) == Some(TrackRole::Audio) =>
            {
                self.render_audio_bus_inspector(cx).into_any_element()
            }
            ArenaInspectorTab::Layer | ArenaInspectorTab::NodeGraph => {
                let mut tree = v_flex().w_full();

                // 1. Dashboard (4 compact full-bar sliders)
                tree = tree.child(
                    arena_section_header(
                        "sec-hdr-dash",
                        s.layer_section_dashboard,
                        arena.sec_dashboard,
                        Some("D1–D4".into()),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.sec_dashboard = !this.workspace.arena.sec_dashboard;
                        cx.notify();
                    })),
                );
                if arena.sec_dashboard {
                    let mut dash_box = v_flex().w_full().px(px(6.0)).py(px(4.0)).gap(px(2.0));
                    for k_idx in 0..4usize {
                        let knob = &arena.knobs[k_idx];
                        let (k_midi, k_armed) =
                            self.midi_badge_for(MidiTarget::DashboardKnob(k_idx));
                        let vk = view.clone();
                        let vkr = view.clone();
                        let vkm = view.clone();
                        dash_box = dash_box.child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: &format!("dash-dial-{k_idx}"),
                                drag_id: ParamDragId::Knob(k_idx),
                                label: s.knob_names[k_idx].into(),
                                value_text: format!("{}%", (knob.value * 100.0).round() as u32)
                                    .into(),
                                norm: knob.value,
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: false,
                                mod_source: knob.mod_source,
                                mod_level: self.audio_mod_level(knob.mod_source),
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: k_midi,
                                midi_armed: k_armed,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vk.update(cx, |this, cx| {
                                    if !this.maybe_arm_midi(MidiTarget::DashboardKnob(k_idx)) {
                                        this.workspace.arena.knobs[k_idx].value = val;
                                    }
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vkr.update(cx, |this, cx| {
                                    let def = this.workspace.arena.knobs[k_idx].default_value;
                                    this.workspace.arena.knobs[k_idx].value = def;
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vkm.update(cx, |this, cx| {
                                    let m = this.workspace.arena.knobs[k_idx].mod_source;
                                    this.workspace.arena.knobs[k_idx].mod_source = m.cycle();
                                    cx.notify();
                                });
                            })),
                        ));
                    }
                    tree = tree.child(dash_box);
                }

                #[cfg(any(windows, target_os = "macos"))]
                {
                    tree = tree.child(self.render_layer_audio_response(cx));
                }
                // 2. 视频变换 (Transform)
                tree = tree.child(
                    arena_section_header(
                        "sec-hdr-xform",
                        s.layer_section_transform,
                        arena.sec_transform,
                        Some(
                            arena.imported_layers[arena.active_deck.min(self.workspace.deck_count() - 1)][sel_layer]
                                .as_deref()
                                .unwrap_or(ui_layer_name(sel_layer, s))
                                .to_owned()
                                .into(),
                        ),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.workspace.arena.sec_transform = !this.workspace.arena.sec_transform;
                        cx.notify();
                    })),
                );
                if arena.sec_transform {
                    let (op_midi, op_armed) =
                        self.midi_badge_for(MidiTarget::LayerOpacity(sel_layer));
                    let vop = view.clone();
                    let vopr = view.clone();
                    let vopm = view.clone();
                    let vsc = view.clone();
                    let vscr = view.clone();
                    let vscm = view.clone();
                    let vpx = view.clone();
                    let vpxr = view.clone();
                    let vpy = view.clone();
                    let vpyr = view.clone();
                    let vrot = view.clone();
                    let vrotr = view.clone();
                    let vrotm = view.clone();

                    let blend_row = h_flex()
                        .w_full()
                        .h(px(18.0))
                        .items_center()
                        .gap(px(4.0))
                        .child(div().w(px(11.0)))
                        .child(
                            div()
                                .w(px(82.0))
                                .text_size(crate::theme::compact_px(10.5))
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .child(s.blend_mode_label),
                        )
                        .child(self.layer_blend_menu(sel_layer, "inspector", cx));

                    let wh_row = h_flex()
                        .w_full()
                        .h(px(17.0))
                        .items_center()
                        .gap(px(4.0))
                        .child(div().w(px(11.0)))
                        .child(
                            div()
                                .w(px(82.0))
                                .text_size(crate::theme::compact_px(10.5))
                                .text_color(to_gpui_rgb(p.arena_text()))
                                .child(format!("{} / {}", s.comp_width_label, s.comp_height_label)),
                        )
                        .child(
                            h_flex()
                                .flex_1()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(16.0))
                                        .bg(to_gpui_rgb(p.arena_well()))
                                        .border_1()
                                        .border_color(to_gpui_rgb(Color::hex(0x0c0c0c)))
                                        .px(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .font_family(crate::theme::mono_family())
                                        .text_size(crate::theme::compact_px(9.5))
                                        .text_color(to_gpui_rgb(p.arena_text()))
                                        .child(format!("{}", arena.program_size()[0])),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(16.0))
                                        .bg(to_gpui_rgb(p.arena_well()))
                                        .border_1()
                                        .border_color(to_gpui_rgb(Color::hex(0x0c0c0c)))
                                        .px(px(5.0))
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .font_family(crate::theme::mono_family())
                                        .text_size(crate::theme::compact_px(9.5))
                                        .text_color(to_gpui_rgb(p.arena_text()))
                                        .child(format!("{}", arena.program_size()[1])),
                                ),
                        );

                    let xform_box = v_flex()
                        .w_full()
                        .px(px(6.0))
                        .py(px(2.5))
                        .gap(px(1.5))
                        .child(blend_row)
                        .child(wh_row)
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-op",
                                drag_id: ParamDragId::LayerOpacity(sel_layer),
                                label: s.opacity_label.into(),
                                value_text: format!("{}%", (layer_op * 100.0).round() as u32)
                                    .into(),
                                norm: layer_op,
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: false,
                                mod_source: strip.mod_opacity,
                                mod_level: self.audio_mod_level(strip.mod_opacity),
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: op_midi,
                                midi_armed: op_armed,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vop.update(cx, |this, cx| {
                                    if !this.maybe_arm_midi(MidiTarget::LayerOpacity(sel_layer)) {
                                        let _ = this
                                            .workspace
                                            .clip_matrix
                                            .set_layer_opacity(sel_layer as u16, val);
                                    }
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vopr.update(cx, |this, cx| {
                                    let _ = this
                                        .workspace
                                        .clip_matrix
                                        .set_layer_opacity(sel_layer as u16, 1.0);
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vopm.update(cx, |this, cx| {
                                    let m =
                                        this.workspace.arena.layer_strips[sel_layer].mod_opacity;
                                    this.workspace.arena.layer_strips[sel_layer].mod_opacity =
                                        m.cycle();
                                    cx.notify();
                                });
                            })),
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-sc",
                                drag_id: ParamDragId::LayerScale(sel_layer),
                                label: s.scale_label.into(),
                                value_text: format!("{:.0}%", strip.scale * 100.0).into(),
                                norm: ((strip.scale - 0.25) / 2.75).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: false,
                                mod_source: strip.mod_scale,
                                mod_level: self.audio_mod_level(strip.mod_scale),
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vsc.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].scale =
                                        0.25 + val * 2.75;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vscr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].scale = 1.0;
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vscm.update(cx, |this, cx| {
                                    let m = this.workspace.arena.layer_strips[sel_layer].mod_scale;
                                    this.workspace.arena.layer_strips[sel_layer].mod_scale =
                                        m.cycle();
                                    cx.notify();
                                });
                            })),
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-px",
                                drag_id: ParamDragId::LayerPosX(sel_layer),
                                label: s.position_x_label.into(),
                                value_text: format!("{:+.1}", strip.pos_x * 960.0).into(),
                                norm: (strip.pos_x + 0.5).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: true,
                                mod_source: ModSource::None,
                                mod_level: 0.0,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vpx.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_x = val - 0.5;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vpxr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_x = 0.0;
                                    cx.notify();
                                });
                            },
                            None,
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-py",
                                drag_id: ParamDragId::LayerPosY(sel_layer),
                                label: s.position_y_label.into(),
                                value_text: format!("{:+.1}", strip.pos_y * 540.0).into(),
                                norm: (strip.pos_y + 0.5).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: true,
                                mod_source: ModSource::None,
                                mod_level: 0.0,
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vpy.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_y = val - 0.5;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vpyr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].pos_y = 0.0;
                                    cx.notify();
                                });
                            },
                            None,
                        ))
                        .child(recessed_slider(
                            RecessedSliderSpec {
                                elem_id: "lyr-xform-rot",
                                drag_id: ParamDragId::LayerRotZ(sel_layer),
                                label: s.rotation_z_label.into(),
                                value_text: format!("{:.1}°", strip.rotation_deg).into(),
                                norm: ((strip.rotation_deg + 180.0) / 360.0).clamp(0.0, 1.0),
                                fill_color: p.arena_teal(),
                                danger_mode: false,
                                bipolar: true,
                                mod_source: strip.mod_rotation,
                                mod_level: self.audio_mod_level(strip.mod_rotation),
                                track_height_px: 17.0,
                                label_width_px: 82.0,
                                value_width_px: 48.0,
                                show_mod_badge: false,
                                midi_badge: None,
                                midi_armed: false,
                            },
                            p,
                            s,
                            move |val, _, cx| {
                                vrot.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].rotation_deg =
                                        val * 360.0 - 180.0;
                                    cx.notify();
                                });
                            },
                            move |_, cx| {
                                vrotr.update(cx, |this, cx| {
                                    this.workspace.arena.layer_strips[sel_layer].rotation_deg = 0.0;
                                    cx.notify();
                                });
                            },
                            Some(Box::new(move |_, cx| {
                                vrotm.update(cx, |this, cx| {
                                    let m =
                                        this.workspace.arena.layer_strips[sel_layer].mod_rotation;
                                    this.workspace.arena.layer_strips[sel_layer].mod_rotation =
                                        m.cycle();
                                    cx.notify();
                                });
                            })),
                        ));
                    tree = tree.child(xform_box);
                }

                tree.into_any_element()
            }
            ArenaInspectorTab::Effects if self.fx_name_pending() => {
                self.fx_name_panel(cx).into_any_element()
            }
            ArenaInspectorTab::Effects => {
                let mut tree = v_flex().w_full();
                let selected = self.fx_scope.resolve(&self.workspace);
                let clip_scope = self.fx_scope == FxScope::Clip;
                let layer_scope = self.fx_scope == FxScope::Layer;
                let audition_active = selected == Some(FxTarget::Preview);
                let rack = selected
                    .and_then(|target| target.rack(&self.workspace))
                    .map_or(&[][..], Vec::as_slice);
                tree = tree.child(
                    arena_section_header(
                        "sec-hdr-fx",
                        if clip_scope {
                            self.tr(crate::msg::desk::CLIP_FX)
                        } else if layer_scope {
                            self.tr(crate::msg::desk::LAYER_FX)
                        } else {
                            s.layer_section_fx
                        },
                        arena.sec_fx,
                        Some(
                            format!(
                                "{} FX{}",
                                rack.len(),
                                if audition_active {
                                    self.tr(crate::msg::desk::PREVIEW)
                                } else {
                                    ""
                                }
                            )
                            .into(),
                        ),
                        p,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.resume_fx_name(window, cx) { return; }
                        this.workspace.arena.sec_fx = !this.workspace.arena.sec_fx;
                        cx.notify();
                    })),
                );
                tree = tree.child(self.render_fx_scope("inspector", cx));
                if let Some(target) = selected.filter(|_| arena.sec_fx) {
                    let key = fx_history::Key::new(target, &self.workspace);
                    let mut fx_box = v_flex().w_full().px(px(6.0)).py(px(4.0)).gap(px(3.0))
                        .capture_any_mouse_down(cx.listener(|this, event, _, _| {
                            this.fx_history.pointer_down(event);
                        }));
                    fx_box = fx_box.child(
                        h_flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(5.))
                            .py(px(4.))
                            .child(
                                self.keycap("fx-browse", self.tr(crate::msg::desk::ADD_FX), false)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if !this.focus_fx(true, window, cx) {
                                            this.reveal_browser(ArenaBrowserTab::Effects);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                self.keycap(
                                    "fx-global",
                                    self.tr(crate::msg::desk::GLOBAL_BYPASS),
                                    arena.global_bypass,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.workspace.arena.global_bypass =
                                            !this.workspace.arena.global_bypass;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                self.keycap(
                                    "fx-audio-input",
                                    self.tr(crate::msg::desk::BEAT_GATE_F8),
                                    false,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_drawer(Some(Drawer::Network), window, cx);
                                })),
                            ),
                    );
                    if layer_scope || clip_scope {
                        fx_box = fx_box.child(
                            div()
                                .px(px(5.0))
                                .py(px(3.0))
                                .text_size(crate::theme::compact_px(9.0))
                                .text_color(to_gpui_rgb(p.arena_muted()))
                                .child(if clip_scope {
                                    self.tr(crate::msg::desk::CLIP_FX_RUN_BEFORE_LAYER_FX)
                                } else {
                                    self.tr(crate::msg::desk::LAYER_FX_APPLY_LIVE_SELECTED_LAYER)
                                }),
                        );
                    } else {
                        fx_box = fx_box.child(self.rack_buttons(key, cx));
                    }
                    let presets_open = self.fx_browser.presets;
                    fx_box = fx_box.child(self.keycap(
                        "fx-show-presets",
                        if presets_open { self.tr(crate::msg::desk::HIDE_PRESETS) } else { self.tr(crate::msg::desk::PRESETS_SAVE) },
                        presets_open,
                    ).h(px(24.)).on_click(cx.listener(|this,_,window,cx| {
                        if this.resume_fx_name(window, cx) { return; }
                        this.fx_shelf.close();
                        this.fx_browser.presets = !this.fx_browser.presets;
                        cx.notify();
                    })));
                    if presets_open {
                        fx_box = fx_box.child(self.fx_preset_shelf(target, key, cx));
                    }
                    let expanded = self.fx_browser.open
                        .filter(|(owner, which)| *owner == key && which.is_none_or(|id| rack.iter().any(|fx| fx.kind_id == id)))
                        .map_or_else(|| rack.first().map(|fx| fx.kind_id), |(_, which)| which);
                    for fx in rack {
                        let kind = fx.kind_id;
                        // Drag handlers are looked up again on redraw, so include the rack and kind.
                        let fx_idx = fx_identity((key, kind)) as usize;
                        let Some(control) = crate::fx::CONTROLS.get(kind as usize) else {
                            continue;
                        };
                        let control_label = control.label(self.locale);
                        let control_value = control.display(fx.param_value, self.locale);
                        let control_norm = control.norm(fx.param_value);
                        let control_reset = control.reset;
                        let fx_title = s
                            .browser_effects
                            .get(fx.kind_id as usize)
                            .map(|row| row.0)
                            .unwrap_or(fx.name);
                        let v_mod = view.clone();
                        let v_tog = view.clone();
                        let v_op = view.clone();
                        let v_opr = view.clone();
                        let v_par = view.clone();
                        let v_parr = view.clone();
                        let v_blend = view.clone();
                        let blend_label: SharedString =
                            format!("{} {}", self.tr(crate::msg::shared::BLEND), fx.blend_mode.label()).into();
                        let open = expanded == Some(kind);
                        let menu_owner = view.clone();
                        let fx_hdr = h_flex()
                            .id(SharedString::from(format!("fx-row-{fx_idx}")))
                            .w_full()
                            .h(px(30.))
                            .rounded(px(4.))
                            .items_center()
                            .justify_between()
                            .bg(to_gpui_rgb(p.arena_header()))
                            .px(px(4.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .id(SharedString::from(format!("fx-fold-{fx_idx}")))
                                    .cursor_pointer()
                                    .text_size(crate::theme::ui_px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(if fx.bypassed {
                                        p.arena_muted()
                                    } else {
                                        p.arena_text()
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if key.matches(this.fx_scope, &this.workspace) {
                                            this.fx_browser.open = Some((key, (!open).then_some(kind)));
                                            cx.notify();
                                        }
                                    }))
                                    .child(format!("{}  {fx_title}", if open { "▾" } else { "▸" })),
                            )
                            .when(open, |row| row.child(
                                self.keycap(format!("fx-blend-{fx_idx}"), blend_label, false)
                                    .h(px(19.0))
                                    .on_click(move |_, _, cx| {
                                        v_blend.update(cx, |this, cx| {
                                            this.edit_fx(key, kind, FxEdit::Blend);
                                            cx.notify();
                                        });
                                    }),
                            ))
                            .child(
                                flat_btn(
                                    format!("fx-tog-{fx_idx}"),
                                    if fx.bypassed {
                                        s.fx_bypassed_label
                                    } else {
                                        s.fx_active_label
                                    },
                                    if fx.bypassed {
                                        p.arena_control()
                                    } else {
                                        p.arena_teal()
                                    },
                                    if fx.bypassed {
                                        p.arena_muted()
                                    } else {
                                        p.arena_active_clip_text()
                                    },
                                    p.arena_seam(),
                                )
                                .h(px(19.0))
                                .on_click(move |_, _, cx| {
                                    v_tog.update(cx, |this, cx| {
                                        this.edit_fx(key, kind, FxEdit::Bypass);
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                flat_btn(
                                    format!("fx-remove-{fx_idx}"),
                                    "×",
                                    p.arena_control(),
                                    p.arena_muted(),
                                    p.arena_seam(),
                                )
                                .ml(px(4.))
                                .h(px(19.))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if !this.edit_fx(key, kind, FxEdit::Remove) {
                                            this.flash(this.tr(crate::msg::desk::FX_TARGET_CHANGED_LOCKED));
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .on_drag(FxDrag { kind, project: arena.project_generation }, move |_,_,_,cx| {
                                cx.new(|_| fx_browser::DragLabel { label: fx_title, p })
                            })
                            .studio_menu(cx, move |menu, window, cx| {
                                Self::fx_menu(menu, window, cx, &menu_owner, kind)
                            });
                        fx_box = fx_box.child(fx_hdr);
                        if !open { continue; }
                        fx_box = fx_box
                            .child(recessed_slider(
                                RecessedSliderSpec {
                                    elem_id: &format!("fx-mix-{fx_idx}"),
                                    drag_id: ParamDragId::EffectOpacity(fx_idx),
                                    label: s.fx_opacity_label.into(),
                                    value_text: format!("{}%", (fx.opacity * 100.0).round() as u32)
                                        .into(),
                                    norm: fx.opacity,
                                    fill_color: p.arena_teal(),
                                    danger_mode: false,
                                    bipolar: false,
                                    mod_source: ModSource::None,
                                    mod_level: 0.5,
                                    track_height_px: 17.0,
                                    label_width_px: 82.0,
                                    value_width_px: 48.0,
                                    show_mod_badge: false,
                                    midi_badge: None,
                                    midi_armed: false,
                                },
                                p,
                                s,
                                move |val, _, cx| {
                                    v_op.update(cx, |this, cx| {
                                        this.edit_fx(key, kind, FxEdit::Opacity(val));
                                        cx.notify();
                                    });
                                },
                                move |_, cx| {
                                    v_opr.update(cx, |this, cx| {
                                        this.edit_fx(key, kind, FxEdit::Opacity(0.75));
                                        cx.notify();
                                    });
                                },
                                None,
                            ))
                            .child(recessed_slider(
                                RecessedSliderSpec {
                                    elem_id: &format!("fx-param-{fx_idx}"),
                                    drag_id: ParamDragId::EffectParam(fx_idx),
                                    label: control_label.into(),
                                    value_text: control_value.into(),
                                    norm: control_norm,
                                    fill_color: p.arena_teal(),
                                    danger_mode: false,
                                    bipolar: false,
                                    mod_source: fx.mod_source,
                                    mod_level: self.audio_mod_level(fx.mod_source),
                                    track_height_px: 17.0,
                                    label_width_px: 82.0,
                                    value_width_px: 48.0,
                                    show_mod_badge: false,
                                    midi_badge: None,
                                    midi_armed: false,
                                },
                                p,
                                s,
                                move |val, _, cx| {
                                    v_par.update(cx, |this, cx| {
                                        this.edit_fx(key, kind, FxEdit::Param(control.value(val)));
                                        cx.notify();
                                    });
                                },
                                move |_, cx| {
                                    v_parr.update(cx, |this, cx| {
                                        this.edit_fx(key, kind, FxEdit::Param(control_reset));
                                        cx.notify();
                                    });
                                },
                                Some(Box::new(move |_, cx| {
                                    v_mod.update(cx, |this, cx| {
                                        this.edit_fx(key, kind, FxEdit::Modulate);
                                        cx.notify();
                                    });
                                })),
                            ))
                            .child(self.render_fx_trigger(target, kind, fx.trigger, cx))
                            .child(self.render_fx_sequence(key, kind, fx.sequence, cx));
                    }
                    tree = tree.child(fx_box);
                }
                tree.into_any_element()
            }
        };

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_r_2()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .children(tab_bar)
            .child(
                div()
                    .id(("col2-insp-scroll", arena.inspector_tab as usize))
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
    }

    // ---- Col 4: Files | Effects | Sources | MIDI | Advanced Output Browser ----
    fn render_col4_browser(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let arena = &self.workspace.arena;
        let tab_bar = self.browser_tabs(width, cx);
        let body: AnyElement = match arena.browser_tab {
            ArenaBrowserTab::Files => self.render_browser_files(width, cx),
            ArenaBrowserTab::Effects => self.render_browser_effects(cx),
            ArenaBrowserTab::Sources => self.render_browser_sources(cx),
            ArenaBrowserTab::MidiMap => self.render_browser_midi(cx),
            ArenaBrowserTab::Outputs => self.render_browser_outputs(cx),
        };

        v_flex()
            .size_full()
            .bg(to_gpui_rgb(p.arena_panel()))
            .children(tab_bar)
            .when(arena.browser_tab == ArenaBrowserTab::Effects, |browser| {
                browser.children(self.fx_drop_strip(cx))
                    .children(self.fx_browser_toolbar(cx))
            })
            .child(
                div()
                    // A guided action must be visible even when this tab was last
                    // scrolled far down. Keep the operator's own scroll position.
                    .id(SharedString::from(if self.coach.active {
                        format!("lesson-scroll-{:?}-{:?}", arena.browser_tab, self.coach.spot())
                    } else if arena.browser_tab == ArenaBrowserTab::Effects {
                        self.fx_scroll_id(cx)
                    } else {
                        format!("browser-scroll-{:?}", arena.browser_tab)
                    }))
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(body),
            )
    }

    fn render_browser_files(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let compact = width < 450. || self.window_size.1 < 740.;
        let files_first = self.window_size.1 < 700. && self.quiet_suggestions();

        let mut root_bar = h_flex().w_full().flex_shrink_0().gap(px(3.0)).flex_wrap();
        root_bar = root_bar
            .child(self.file_import_button(compact, cx))
            .child(
                flat_btn(
                    "fb-import-folder",
                    self.tr(if compact {
                        crate::msg::clips::FOLDER_COMPACT
                    } else {
                        crate::msg::clips::IMPORT_FOLDER
                    }),
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(19.0))
                .text_size(crate::theme::ui_px(10.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.prompt_import_media(true, cx);
                })),
            );
        root_bar = self.add_folder_shortcuts(root_bar, compact, width, cx);

        let nav_bar = self.folder_nav_bar(cx);

        let wrap = v_flex()
            // The scroll wrapper can measure a wrapped root bar with an
            // indefinite cross size. Supply the same width as the dock.
            .h_full()
            .w(px(width))
            .max_w_full()
            .min_w_0()
            .min_h_0()
            .p(px(5.0))
            .gap(px(4.0))
            .child(root_bar)
            .when_some(self.media_warning(width, cx), |el, row| el.child(row))
            .when(!files_first, |el| el.child(self.render_recommendations(cx)))
            .child(nav_bar)
            .when(self.shelf.search_visible(), |el| el.child(self.browser_filter_for(&self.file_search)))
            .child(self.visible_files(cx))
            .when(files_first, |el| el.child(self.render_recommendations(cx)));

        wrap.into_any_element()
    }

    fn render_browser_sources(&self, cx: &mut Context<Self>) -> AnyElement {
        self.render_input_catalog(cx)
    }

    fn render_browser_midi(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let mapping = midi_mapping_active(&self.workspace, self.preflight.is_some());
        let in_ports = &self.midi_ports.inputs;
        let out_ports = &self.midi_ports.outputs;

        let learn_bar = h_flex()
            .w_full()
            .gap(px(4.0))
            .items_center()
            .child(
                flat_btn(
                    "midi-panel-learn",
                    s.midi_map_btn,
                    if mapping {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if mapping {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    p.arena_seam(),
                )
                .flex_1()
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_midi_map();
                    cx.notify();
                })),
            )
            .when(
                mapping && self.midi_router.armed_target().is_some(),
                |row| {
                    row.child(
                        flat_btn(
                            "midi-panel-clear",
                            self.tr(crate::msg::desk::CANCEL_LEARN),
                            p.arena_control(),
                            p.arena_text(),
                            p.arena_seam(),
                        )
                        .h(px(18.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.midi_router.cancel_learn();
                            cx.notify();
                        })),
                    )
                },
            );

        let mut in_list = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(2.0))
                    .bg(to_gpui_rgb(p.arena_header()))
                    .text_size(crate::theme::ui_px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(s.midi_in_ports_label),
            );
        if in_ports.is_empty() {
            in_list = in_list.child(
                div()
                    .px(px(5.0))
                    .py(px(3.0))
                    .text_size(crate::theme::ui_px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.midi_no_ports),
            );
        } else {
            for (idx, name) in in_ports.iter().cloned().enumerate() {
                let expected = name.clone();
                let connected = self.midi_host.active_input_name() == Some(name.as_str());
                in_list = in_list.child(
                    h_flex()
                        .id(SharedString::from(format!("midi-in-{idx}")))
                        .px(px(5.0))
                        .h(px(18.0))
                        .justify_between()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switch_midi_port(true, idx, &expected);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(crate::theme::ui_px(9.5))
                                .text_color(to_gpui_rgb(if connected {
                                    p.arena_teal_bright()
                                } else {
                                    p.arena_text()
                                }))
                                .truncate()
                                .child(name),
                        )
                        .child(led_dot(connected, p.arena_teal_bright(), p)),
                );
            }
        }

        let mut out_list = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(2.0))
                    .bg(to_gpui_rgb(p.arena_header()))
                    .text_size(crate::theme::ui_px(9.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(s.midi_out_ports_label),
            );
        if out_ports.is_empty() {
            out_list = out_list.child(
                div()
                    .px(px(5.0))
                    .py(px(3.0))
                    .text_size(crate::theme::ui_px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.midi_no_ports),
            );
        } else {
            for (idx, name) in out_ports.iter().cloned().enumerate() {
                let expected = name.clone();
                let connected = self.midi_host.active_output_name() == Some(name.as_str());
                out_list = out_list.child(
                    h_flex()
                        .id(SharedString::from(format!("midi-out-{idx}")))
                        .px(px(5.0))
                        .h(px(18.0))
                        .justify_between()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switch_midi_port(false, idx, &expected);
                            cx.notify();
                        }))
                        .child(
                            div()
                                .text_size(crate::theme::ui_px(9.5))
                                .text_color(to_gpui_rgb(if connected {
                                    p.arena_teal_bright()
                                } else {
                                    p.arena_text()
                                }))
                                .truncate()
                                .child(name),
                        )
                        .child(led_dot(connected, p.arena_teal_bright(), p)),
                );
            }
        }

        let panel = v_flex().w_full().p(px(5.)).gap(px(4.)).child(learn_bar);
        if !mapping {
            return panel
                .child(self.body_text(self.tr(crate::msg::desk::INPUT_OPENS_LEARN_M_PLAY_CLICK)).text_size(crate::theme::ui_px(11.)))
                .child(in_list).child(out_list).into_any_element();
        }
        let hint = if let Some(conflict) = self.midi_router.learn_issue_hint(self.prefs.english) {
            conflict
        } else if let Some(target) = self.midi_router.armed_target() {
            let action = midi_learn_gesture(target, self.prefs.english);
            format!("{} · {action}", target.label_ui(self.prefs.english))
        } else {
            self.tr(crate::msg::desk::NO_LIVE_TRIGGERS_CHOOSE_CONTROL_M).to_owned()
        };
        let panel = panel
            .child(self.body_text(hint).text_size(crate::theme::ui_px(11.)))
            .child(self.render_midi_memory(cx))
            .child(in_list)
            .child(out_list);

        // Keep the panel compact without hiding bindings beyond the first six.
        let binds_box = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                div()
                    .px(px(5.0))
                    .py(px(2.0))
                    .bg(to_gpui_rgb(p.arena_header()))
                    .font_family(crate::theme::mono_family())
                    .text_size(crate::theme::ui_px(9.0))
                    .text_color(to_gpui_rgb(p.arena_text()))
                    .child(format!(
                        "{} ({})",
                        self.tr(crate::msg::desk::ACTIVE_BINDINGS),
                        self.midi_router.bindings().len()
                    )),
            );
        let mut bindings = v_flex()
            .w_full()
            .id("midi-binding-list")
            .max_h(px(102.))
            .overflow_y_scrollbar();
        for b in self.midi_router.bindings() {
            let tag = self
                .midi_router
                .describe_binding_ui(&b.target, self.prefs.english)
                .unwrap_or_default();
            bindings = bindings.child(
                h_flex()
                    .flex_shrink_0()
                    .px(px(5.0))
                    .h(px(22.0))
                    .border_b_1()
                    .border_color(to_gpui_rgb(p.arena_seam()))
                    .gap(px(5.0))
                    .items_center()
                    .child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .text_size(crate::theme::ui_px(9.0))
                            .text_color(to_gpui_rgb(p.arena_text()))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(b.target.label_ui(self.prefs.english)),
                    )
                    .child(
                        div()
                            .font_family(crate::theme::mono_family())
                            .text_size(crate::theme::ui_px(9.0))
                            .text_color(to_gpui_rgb(p.arena_teal_bright()))
                            .child(tag),
                    )
                    .child(self.unbind_key(b, cx)),
            );
        }

        // Live MIDI Log
        let mut log_box = v_flex()
            .w_full()
            .bg(to_gpui_rgb(p.arena_well()))
            .border_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .p(px(4.0))
            .gap(px(1.0))
            .child(
                div()
                    .text_size(crate::theme::ui_px(9.0))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.midi_live_log_label),
            );
        for line in self.midi_router.recent_log().iter().rev().take(4) {
            log_box = log_box.child(
                div()
                    .font_family(crate::theme::mono_family())
                    .text_size(crate::theme::ui_px(9.0))
                    .text_color(to_gpui_rgb(p.arena_teal_bright()))
                    .child(UserMidiRouter::format_log_ui(line, self.prefs.english)),
            );
        }

        panel
            .child(self.phrase_midi_targets(cx))
            .child(binds_box.child(bindings))
            .child(log_box)
            .into_any_element()
    }

    fn render_browser_outputs(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.theme.palette;
        let s = self.desk_copy();
        let arena = &self.workspace.arena;
        let slice = self
            .workspace
            .slices
            .first()
            .copied()
            .unwrap_or(OutputSlice {
                id: 0,
                offset_x_px: 0.0,
                offset_y_px: 0.0,
                width_px: 1920.0,
                height_px: 1080.0,
            });
        let view = cx.entity().clone();
        let displays = enumerate_displays(cx);

        let top_controls = h_flex()
            .w_full()
            .gap(px(4.0))
            .child(
                flat_btn(
                    "adv-warp-toggle",
                    s.adv_warp_enable,
                    if arena.slice_warp_enabled {
                        p.arena_teal()
                    } else {
                        p.arena_control()
                    },
                    if arena.slice_warp_enabled {
                        p.arena_active_clip_text()
                    } else {
                        p.arena_text()
                    },
                    if arena.slice_warp_enabled {
                        p.arena_teal_bright()
                    } else {
                        p.arena_seam()
                    },
                )
                .flex_1()
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.workspace.mode == StudioMode::OnAir {
                        return;
                    }
                    this.workspace.arena.slice_warp_enabled =
                        !this.workspace.arena.slice_warp_enabled;
                    cx.notify();
                })),
            )
            .child(
                flat_btn(
                    "adv-warp-reset",
                    s.adv_warp_reset,
                    p.arena_control(),
                    p.arena_text(),
                    p.arena_seam(),
                )
                .h(px(18.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.workspace.reset_slice_warp();
                    cx.notify();
                })),
            );

        let vw = view.clone();
        let warp_canvas = div()
            .w_full()
            .h(px(138.0))
            .child(interactive_slice_warp_canvas(
                slice,
                arena,
                p,
                move |corner_idx, pos, _, cx| {
                    vw.update(cx, |this, cx| {
                        if corner_idx < 4 && this.workspace.mode == StudioMode::Authoring {
                            this.workspace.arena.slice_corners[corner_idx] = pos;
                            this.workspace.arena.slice_warp_enabled = true;
                        }
                        cx.notify();
                    });
                },
            ));

        let edge_labels = [
            s.adv_edge_left,
            s.adv_edge_right,
            s.adv_edge_top,
            s.adv_edge_bottom,
        ];
        let mut blend_sliders = v_flex().w_full().gap(px(2.0));
        for (idx, lbl) in edge_labels.into_iter().enumerate() {
            let val = arena.edge_blend_4[idx];
            let ve = view.clone();
            let ver = view.clone();
            blend_sliders = blend_sliders.child(recessed_slider(
                RecessedSliderSpec {
                    elem_id: &format!("adv-edge-{idx}"),
                    drag_id: ParamDragId::EdgeBlendEdge(idx),
                    label: lbl.into(),
                    value_text: format!("{:.0}%", val * 100.0).into(),
                    norm: (val / 0.45).clamp(0.0, 1.0),
                    fill_color: p.arena_teal(),
                    danger_mode: false,
                    bipolar: false,
                    mod_source: ModSource::None,
                    mod_level: 0.0,
                    track_height_px: 17.0,
                    label_width_px: 76.0,
                    value_width_px: 44.0,
                    show_mod_badge: false,
                    midi_badge: None,
                    midi_armed: false,
                },
                p,
                s,
                move |n, _, cx| {
                    ve.update(cx, |this, cx| {
                        if this.workspace.mode == StudioMode::OnAir {
                            return;
                        }
                        this.workspace.arena.edge_blend_4[idx] = n * 0.45;
                        this.workspace.arena.slice_warp_enabled = true;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    ver.update(cx, |this, cx| {
                        if this.workspace.mode == StudioMode::OnAir {
                            return;
                        }
                        this.workspace.arena.edge_blend_4[idx] = 0.0;
                        cx.notify();
                    });
                },
                None,
            ));
        }

        let targets_row = self.render_mapping_targets(displays, cx);
        v_flex()
            .w_full()
            .p(px(5.0))
            .gap(px(4.0))
            .child(self.render_program_settings("mapping", cx))
            .child(top_controls)
            .child(warp_canvas)
            .child(blend_sliders)
            .child(
                div()
                    .pt(px(2.0))
                    .text_size(crate::theme::ui_px(9.5))
                    .text_color(to_gpui_rgb(p.arena_muted()))
                    .child(s.adv_targets_label),
            )
            .child(targets_row)
            .into_any_element()
    }

    // =========================================================================
    // 5. BOTTOM COLLAPSIBLE DJ BOOTH SYNC STRIP (58px, #161616)
    // =========================================================================
    fn strip_title(&self) -> &'static str {
        if self.instruments_strip() {
            self.tr(crate::msg::desk::PERFORMANCE_STRIP)
        } else {
            self.desk_copy().dj_booth_toggle
        }
    }

    fn instruments_strip(&self) -> bool {
        let kind = self.prefs.desk_kind();
        self.workspace.mode == StudioMode::OnAir || kind == Layout::Studio
            || (kind == Layout::Perform && !self.prefs.arrangement().visible[Panel::Mixer as usize])
    }

    fn strip_height(&self) -> f32 {
        if self.workspace.mode == StudioMode::OnAir {
            if self.window_size.1 >= 720. { 112. } else { 76. }
        } else if !self.workspace.arena.show_dj_booth {
            0.
        } else if self.prefs.desk_kind() == Layout::Perform
            && !self.instruments_strip() && !self.perform_decks_expanded
        {
            32.
        } else {
            76.
        }
    }

    fn desk_matrix_height(&self) -> f32 {
        let on_air = self.workspace.mode == StudioMode::OnAir;
        let density = if on_air {
            crate::preferences::Density::Large
        } else {
            self.prefs.arrangement().density
        };
        density.matrix_height(
            self.window_size.1 - if self.beginner_practice { 40. } else { 0. },
            self.strip_height(),
            on_air,
        )
    }

    fn render_dj_booth_strip(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let height = self.strip_height();
        let content = if self.instruments_strip() {
            self.render_live_instruments(height > 76., cx)
        } else if height < 76. {
            return self.compact_decks(cx);
        } else {
            self.render_deck_cards(cx)
        };
        v_flex()
            .w_full()
            .h(px(height))
            .flex_shrink_0()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_t_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(content)
    }

    fn render_deck_cards(&self, cx: &mut Context<Self>) -> Div {
        let p = self.theme.palette;
        let snap = &self.net_snapshot;
        let on_air = self.workspace.mode == StudioMode::OnAir;
        let expanded = on_air && self.window_size.1 >= 720.;
        let status_width = if self.window_size.0 < 1180. {
            208.
        } else {
            292.
        };

        let mut status = v_flex()
            .w(px(status_width))
            .h_full()
            .flex_shrink_0()
            .px(px(9.))
            .py(px(4.))
            .gap(px(2.))
            .justify_center()
            .bg(to_gpui_rgb(p.arena_panel()))
            .border_r_1()
            .border_color(to_gpui_rgb(p.arena_seam()))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(12.))
                            .child(self.tr(crate::msg::desk::DJ_MONITOR)),
                    )
                    .when(!on_air && self.prefs.desk_kind() == Layout::Perform
                        && self.perform_decks_expanded && !self.instruments_strip(), |row| {
                        row.child(
                            self.keycap("dj-collapse", self.tr(crate::msg::desk::FOLD), false)
                                .h(px(24.)).px(px(4.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.perform_decks_expanded = false;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!on_air, |row| {
                        row.child(
                            self.keycap("dj-network", self.tr(crate::msg::shared::CONNECT), false)
                                .h(px(24.))
                                .px(px(8.))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.workspace.mode == StudioMode::Authoring {
                                        this.open_routes_at(routing::Section::Adapters, window, cx);
                                    }
                                })),
                        )
                    }),
            );

        let route_state = [
            (
                "Pro DJ Link",
                snap.ports.prolink_50001.is_listening(),
                snap.prolink_packets,
            ),
            (
                "StageLinQ",
                snap.ports.stagelinq_51337.is_listening(),
                snap.stagelinq_packets,
            ),
            ("OSC", snap.ports.osc_7000.is_listening(), snap.osc_packets),
            (
                "Art-Net",
                snap.ports.artnet_6454.is_listening(),
                snap.artnet_packets,
            ),
        ];
        for routes in route_state.chunks(2) {
            let mut route_row = h_flex().w_full().gap(px(5.)).items_center();
            for &(label, listening, packets) in routes {
                route_row = route_row.child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .items_center()
                        .child(led_dot(
                            listening,
                            if packets > 0 {
                                p.arena_teal_bright()
                            } else {
                                p.arena_amber()
                            },
                            p,
                        ))
                        .child(
                            div()
                                .text_size(crate::theme::compact_px(9.5))
                                .text_color(to_gpui_rgb(p.arena_muted()))
                                .truncate()
                                .child(format!("{label} · {packets}")),
                        ),
                );
            }
            status = status.child(route_row);
        }

        let mut cards = h_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .gap(px(6.))
            .px(px(6.))
            .py(px(4.));
        for ui_deck in &self.workspace.arena.pro_link.decks {
            let live = snap
                .decks
                .iter()
                .find(|deck| deck.deck_number == ui_deck.deck_id);
            let online = live.is_some_and(|deck| deck.online);
            if !online {
                cards = cards.child(
                    h_flex().flex_1().min_w_0().h_full().gap(px(8.))
                        .items_center().justify_center().overflow_hidden()
                        .rounded(px(9.)).bg(to_gpui_rgb(p.arena_well()))
                        .child(div().font_family(crate::theme::mono_family()).text_size(px(17.))
                            .font_weight(FontWeight::SEMIBOLD).text_color(to_gpui_rgb(p.arena_muted()))
                            .child(format!("{:02}", ui_deck.deck_id)))
                        .child(div().text_size(crate::theme::compact_px(11.)).text_color(to_gpui_rgb(p.arena_dim()))
                            .child(self.tr(crate::msg::desk::OFFLINE_GPUI_APP))),
                );
                continue;
            }
            let live = live.filter(|deck| deck.online);
            let on_air_deck = live.is_some_and(|deck| deck.on_air);
            let protocol = live.map_or_else(
                || self.tr(crate::msg::desk::WAITING),
                |deck| match deck.protocol {
                    NetDeckProtocol::ProDjLink => "Pro DJ Link",
                    NetDeckProtocol::StageLinQ => "StageLinQ",
                    NetDeckProtocol::None => self.tr(crate::msg::desk::DISCOVERED),
                },
            );
            let title = live.map_or_else(
                || self.tr(crate::msg::desk::WAITING_PLAYER).to_owned(),
                |deck| {
                    if !deck.track_title.is_empty() {
                        deck.track_title.clone()
                    } else if deck.track_id != 0 {
                        format!("{} {}", self.tr(crate::msg::shared::TRACK), deck.track_id)
                    } else {
                        self.tr(crate::msg::desk::CONNECTED_WAITING_TRACK)
                            .to_owned()
                    }
                },
            );
            let artist = live
                .map(|deck| deck.track_artist.as_str())
                .filter(|s| !s.is_empty());
            let title = match artist {
                Some(name) if !expanded => format!("{title} · {name}"),
                _ => title,
            };
            let (tempo, beat) = live.map_or((None, None), |deck| {
                deck_timing(deck.playing, deck.effective_bpm, deck.beat_in_bar)
            });
            let tempo = tempo.map_or_else(|| "— BPM".to_owned(), |bpm| format!("{bpm:.1} BPM"));
            let player = format!("{} {:02}", self.tr(crate::msg::desk::PLAYER), ui_deck.deck_id);
            let mut beat_marks = h_flex().w_full().gap(px(3.));
            for bar in 1..=4 {
                beat_marks = beat_marks.child(
                    div()
                        .flex_1()
                        .h(px(if expanded { 5. } else { 3. }))
                        .rounded(px(2.))
                        .bg(to_gpui_rgb(if beat == Some(bar) {
                            p.arena_teal_bright()
                        } else {
                            p.arena_seam()
                        })),
                );
            }

            cards = cards.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .justify_between()
                    .px(px(if on_air { 8. } else { 5. }))
                    .py(px(if expanded { 7. } else { 3. }))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(to_gpui_rgb(if on_air_deck {
                        p.arena_red()
                    } else if online {
                        p.arena_teal()
                    } else {
                        p.arena_seam()
                    }))
                    .bg(to_gpui_rgb(p.arena_well()))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(crate::theme::compact_px(if expanded { 11.5 } else { 10. }))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(to_gpui_rgb(if online {
                                        p.arena_text()
                                    } else {
                                        p.arena_muted()
                                    }))
                                    .child(player),
                            )
                            .when(live.is_some_and(|deck| deck.master), |row| {
                                row.child(
                                    div()
                                        .text_size(crate::theme::compact_px(9.))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(to_gpui_rgb(p.arena_amber_text()))
                                        .child(self.tr(crate::msg::desk::MASTER)),
                                )
                            })
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .bg(to_gpui_rgb(if on_air_deck {
                                        p.arena_red()
                                    } else {
                                        p.arena_control()
                                    }))
                                    .text_size(crate::theme::compact_px(9.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(to_gpui_rgb(if on_air_deck {
                                        p.destructive_foreground
                                    } else {
                                        p.arena_muted()
                                    }))
                                    .child(if on_air_deck {
                                        self.tr(crate::msg::desk::AIR)
                                    } else {
                                        protocol
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::compact_px(if expanded { 12. } else { 10.5 }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .when(expanded, |card| {
                        card.child(
                            self.body_text(
                                artist
                                    .unwrap_or_else(|| {
                                        self.tr(crate::msg::desk::ARTIST_UNAVAILABLE)
                                    })
                                    .to_owned(),
                            )
                            .truncate(),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_family(crate::theme::mono_family())
                                    .text_size(crate::theme::compact_px(if on_air { 11. } else { 9.5 }))
                                    .text_color(to_gpui_rgb(if online {
                                        p.arena_teal_bright()
                                    } else {
                                        p.arena_muted()
                                    }))
                                    .child(tempo),
                            )
                            .when_some(live, |row, deck| {
                                let transport = if deck.playing {
                                    self.tr(crate::msg::shared::PLAYING)
                                } else {
                                    self.tr(crate::msg::shared::IDLE)
                                };
                                let sync = if deck.sync {
                                    self.tr(crate::msg::desk::SYNC)
                                } else {
                                    self.tr(crate::msg::desk::UNSYNCED)
                                };
                                row.child(
                                    div()
                                        .text_size(crate::theme::compact_px(if on_air { 10.5 } else { 9.5 }))
                                        .text_color(to_gpui_rgb(if deck.playing {
                                            p.arena_text()
                                        } else {
                                            p.arena_muted()
                                        }))
                                        .truncate()
                                        .child(format!("{transport} · {sync}")),
                                )
                            }),
                    )
                    .child(beat_marks),
            );
        }

        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(!on_air || self.window_size.0 >= 1280., |row| row.child(status))
            .child(cards)
    }

    fn format_dj_hint(&self, hint: &DjHint) -> String {
        let player = |deck: u8| format!("PLAYER {deck:02}");
        let bpm_text = |bpm: Option<f32>| {
            bpm.map_or_else(
                || self.tr(crate::msg::desk::BPM_UNAVAILABLE).to_owned(),
                |value| format!("{value:.1} BPM"),
            )
        };
        let tempo_advice = || {
            let Some(match_info) = hint.bpm_match else {
                return self
                    .tr(crate::msg::desk::BPM_DATA_UNAVAILABLE_PREVIEW_HEADPHONES)
                    .to_owned();
            };
            if match_info.relation == crate::smart_assist::BpmRelation::Mismatch {
                format!(
                    "{} {:.1}% · {}",
                    self.tr(crate::msg::desk::TEMPO_GAP),
                    match_info.delta_percent,
                    self.tr(crate::msg::desk::PREVIEW_BEATMATCH_BY_EAR),
                )
            } else {
                format!(
                    "{} {:.1}% · {}",
                    self.tr(crate::msg::desk::TEMPO_MATCH),
                    match_info.delta_percent,
                    self.tr(crate::msg::desk::SMOOTH_HANDOFF_MAY_FIT_MOMENT),
                )
            }
        };

        match hint.kind {
            DjHintKind::TrackLoaded => {
                let title = hint
                    .track_title
                    .as_deref()
                    .filter(|title| !title.trim().is_empty())
                    .map(|title| format!(" · {title}"))
                    .unwrap_or_default();
                let reference = hint.other_deck.map_or_else(
                    || bpm_text(hint.bpm),
                    |deck| {
                        format!(
                            "{} / {} · {}",
                            bpm_text(hint.bpm),
                            player(deck),
                            bpm_text(hint.other_bpm),
                        )
                    },
                );
                format!(
                    "{} {}{} · {} · {} · {}",
                    self.tr(crate::msg::desk::NEW_TRACK_LOADED),
                    player(hint.deck),
                    title,
                    reference,
                    tempo_advice(),
                    self.tr(crate::msg::desk::NO_AUTOMATIC_SCENE_CHANGE),
                )
            }
            DjHintKind::TwoDeckBlend => format!(
                "{} {} + {} · {} / {} · {} · {}",
                self.tr(crate::msg::desk::POSSIBLE_MIX_BOTH_DECKS_AIR),
                player(hint.deck),
                player(hint.other_deck.unwrap_or(hint.deck)),
                bpm_text(hint.bpm),
                bpm_text(hint.other_bpm),
                tempo_advice(),
                self.tr(crate::msg::desk::VISUALS_STAY_UNDER_CONTROL),
            ),
            DjHintKind::NearEnd => format!(
                "{} {} · {} {}s · {} {} · {} · {}",
                self.tr(crate::msg::desk::TRACK_NEARING_ITS_END),
                player(hint.deck),
                self.tr(crate::msg::desk::ABOUT_GPUI_APP),
                hint.remaining_seconds.unwrap_or(0),
                self.tr(crate::msg::desk::OTHER_DECK),
                player(hint.other_deck.unwrap_or(hint.deck)),
                tempo_advice(),
                self.tr(crate::msg::desk::PREVIEW_FOLLOW_ROOM),
            ),
        }
    }


    fn render_workspace(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let p = self.theme.palette;
        let is_on_air = self.workspace.mode == StudioMode::OnAir;

        let mut root = v_flex()
            .id("arena-workspace-root")
            .font(crate::theme::desk_font())
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(to_gpui_rgb(p.arena_seam()))
            .text_color(to_gpui_rgb(p.arena_text()))
            .capture_any_mouse_up(cx.listener(|this, _, _, _| this.hover_preview.pointer_up()))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.hover_preview.pointer_down();
                this.button_press = Default::default();
                this.stage_press = Default::default();
                this.domo.activity();
            }))
            .on_scroll_wheel(cx.listener(|this, _, _, _| this.domo.activity()))
            .capture_key_up(cx.listener(|this, ev: &gpui::KeyUpEvent, window, cx| {
                this.covered_stage_key_up(ev, window, cx);
                this.drum_key_up(ev, window, cx);
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.domo.activity();
                this.handle_global_key(ev, window, cx);
            }));

        let caption_visible = !is_on_air && self.drawer.is_none()
            && !self.workspace.arena.show_shortcuts && self.preflight.is_none()
            && !self.show_guard.reviewing() && !self.pad_editor_open()
            && !(self.coach.active && self.coaching_allowed());
        let header = if is_on_air {
            self.render_on_air_bar(cx)
        } else {
            v_flex()
                .w_full()
                .child(self.render_top_menu_bar(caption_visible.then(|| self.desk_feedback()).flatten(), cx))
                .child(self.render_console_bar(cx))
        };
        root = root.child(
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(8.))
                .pt(px(8.))
                .pb(px(4.))
                .child(
                    v_flex()
                        .w_full()
                        .flex_shrink_0()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(to_gpui_rgb(if is_on_air {
                            p.arena_red()
                        } else {
                            p.arena_seam()
                        }))
                        .bg(to_gpui_rgb(p.arena_panel()))
                        .overflow_hidden()
                        .child(header),
                ),
        );

        if is_on_air {
            root = root.child(self.render_on_air_tally_strip(cx));
        } else if self.beginner_practice {
            root = root.child(self.render_beginner_practice_banner(cx));
        }

        if self.expanded_monitor() {
            root = root.child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .child(self.render_col1_monitors(self.window_size.0, cx)),
            );
        } else if self.editing_phrases() {
            root = root.child(self.render_phrase_studio(cx))
                .child(self.phrase_hands_strip(cx));
        } else if self.focused_editor() {
            root = root.child(
                div().flex_1().w_full().min_h_0().child(self.render_lower_dock(cx)),
            );
        } else {
            root = root.child(self.render_clip_matrix_section(cx)).child(
                div().flex_1().w_full().min_h_0().child(self.render_lower_dock(cx)),
            );
            if self.workspace.arena.show_dj_booth || is_on_air {
                root = root.child(self.render_dj_booth_strip(cx));
            }
        }
        if self.phrase_strip_open() {
            root = root.child(self.render_phrase_live(cx));
        }

        root = root.children(self.diagnostics_overlay());
        if let Some(guide) = self.render_guide_mask(cx) {
            root = root.child(guide);
        }
        if let Some(panel) = self.render_domo_panel(cx) {
            root = root.child(panel);
        }
        if let Some(panel) = self.render_pad_editor(cx) {
            root = root.child(panel);
        }
        if self.workspace.arena.show_shortcuts {
            root = root.child(self.render_shortcuts_overlay(cx));
        } else if let Some(drawer) = self.drawer {
            root = root.child(self.render_drawer(drawer, cx));
        }
        if !caption_visible {
            if let Some(warning) = self.picture_warning().filter(|_| !is_on_air) {
                root = root.child(self.render_notice(warning).border_color(to_gpui_rgb(p.arena_red())));
            } else if let Some((text, until)) = &self.notice {
                if (!is_on_air || self.preflight.is_some() || self.show_guard.reviewing()) && *until > self.elapsed_sec {
                    if !self.obsolete_notice(text) {
                        root = root.child(self.render_notice(text));
                    }
                }
            }
        }
        root
    }
}

impl Render for VoidCastStudioView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_ui_paint = Instant::now();
        self.desk_active = window.is_window_active();
        self.prune_pad_properties(window, cx);
        self.prune_column_rename(window, cx);
        self.prune_track_rename(window, cx);
        let viewport = window.viewport_size();
        self.window_size = (viewport.width.into(), viewport.height.into());
        self.prune_monitor_focus();
        self.tick_hover_preview(window, cx, self.prefs.hover_preview);
        self.tick_diagnostics();
        self.hardware_meter.update(
            self.prefs.hardware_meter,
            self.gpu.adapter_name(),
            self.gpu.is_gpu_accelerated(),
        );
        self.gpu.set_monitor_viewport(
            self.window_size.0 * window.scale_factor(),
            window.is_fullscreen() || self.expanded_monitor(),
        );
        crate::theme::begin_ui_frame(self.prefs.text_density, self.window_size.0, window.scale_factor());
        if self.first_frame_pending {
            self.first_frame_pending = false;
            win_icon::apply_current_thread_window_icons();
            self.focus_handle.focus(window);
        }
        self.phrase_focus(self.focus_handle.is_focused(window));
        if self.theme_dirty {
            self.theme_dirty = false;
            sync_gpui_component_theme(&self.theme, cx);
        }

        if self.show_splash {
            if self.gpu.splash_hero_image.is_none() || !self.splash_frozen_demo {
                self.gpu.render_splash_assets(self.elapsed_sec);
            }
        } else {
            if self.stage_output.take_cut_request() {
                self.emergency_cut(cx);
            } else if self.stage_output.take_pad_stop_request() {
                self.stop_pad_performance_now(cx);
            }
            self.update_on_air_preflight();
            self.workspace.arena.blackout |= self.emergency_cut_latched;
            if !self.has_outputs() {
                self.gpu.render_tick(
                    &self.workspace,
                    &self.telemetry,
                    self.elapsed_sec,
                    self.workspace.arena.freeze_hold,
                );
                // Record the test-card flag belonging to this frame, even
                // before a user opens an output on a frozen composition.
                self.dispatch_program();
                // The preview-only clock also observes the result of compose,
                // never a trigger that has not produced a Program frame yet.
                self.poll_recommendations(Instant::now());
            }
        }
        self.gpu.flush_dropped_images(window);
        self.sync_clip_gestures();

        if self.show_splash {
            self.command_surface = None;
            return self.render_splash_screen(cx).into_any_element();
        }
        if self.capture_path.is_some() {
            self.gpu.prime_capture_thumbnails(&self.workspace, self.elapsed_sec);
        }
        self.refresh_audio_meters();
        self.files_ready(cx);
        self.prepare_guide();
        self.prepare_domo(window);
        let mut workspace = self.render_workspace(cx);
        if self.preflight.is_some() {
            workspace = workspace.child(self.render_on_air_preflight(cx));
        } else if self.show_guard.reviewing() {
            workspace = workspace.child(self.render_show_review(cx));
        } else if let Some(dialog) = self.column_name_dialog(cx) {
            workspace = workspace.child(dialog);
        }
        if self.command_surface.is_some() {
            workspace = workspace.children(self.command_overlay(window, cx));
        }
        if self.show_output_guard() {
            return v_flex()
                .size_full()
                .child(self.render_output_guard(cx))
                .child(div().w_full().min_h_0().flex_1().child(workspace))
                .into_any_element();
        }
        workspace.into_any_element()
    }
}

// Resolution is an authoring setting. Locking first made demo/On-Air
// captures silently fall back to 432p even on a supported adapter.
fn prepare_startup_workspace(
    workspace: &mut StudioWorkspace,
    supported: Option<[u32; 2]>,
    demo_on_air: bool,
) -> bool {
    if let Some(size) = supported {
        workspace.set_program_size(size);
    }
    !demo_on_air || workspace.enter_on_air().is_ok()
}

/// Launches the native VoidCast Studio desktop window (up to `1600x960` by default).
pub fn launch_native_studio(
    mut workspace: StudioWorkspace,
    telemetry: TelemetryBank,
    window_title: String,
    startup: StartupMode,
    demo_on_air: bool,
    locale: Locale,
    capture_path: Option<String>,
) -> bool {
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let status = completed.clone();
    let result = completed.clone();
    let capture_path = capture_path.map(|path| WindowCapture { path, completed });
    let args: Vec<_> = std::env::args().collect();
    let practicing = PracticeLaunch::requested(&args);
    if practicing && (demo_on_air || startup == StartupMode::DemoSplash72) {
        eprintln!("Practice cannot be combined with a demo lock or splash");
        return false;
    }
    let startup = if practicing { StartupMode::NoSplash } else { startup };
    let (mut prefs, prefs_warning, fresh_profile) =
        match Preferences::load_existing(&studio_dir().join("studio.json")) {
            Ok(Some(p)) => (p, None, false),
            Ok(None) => (Preferences::default(), None, true),
            Err(e) => (Preferences::default(), Some(e.to_string()), false),
        };
    if args
        .iter()
        .any(|a| a == "--lang" || a.starts_with("--lang="))
    {
        prefs.english = locale == Locale::EnUs;
    }
    if let Some(layout) = args
        .iter()
        .find_map(|a| a.strip_prefix("--layout=").and_then(Layout::parse))
    {
        prefs.layout = layout;
    }
    if args.iter().any(|a| a == "--light") {
        prefs.light = true;
    }
    let theme = prefs.theme();
    let launch = move |cx: &mut App| {
        let practice = practicing.then(|| PracticeLaunch::prepare(&mut workspace, &args));
        let launch_time = Instant::now();
        let mut gpu = GpuPreviewPipeline::new();
        if capture_path.is_some() {
            eprintln!(
                "GPU init {:?} · {} / {}",
                launch_time.elapsed(),
                gpu.adapter_name(),
                gpu.backend_name()
            );
        }
        // Only new operator profiles opt into 720p. Leave captures, practice,
        // demos and legacy profiles at their authored or compatibility size.
        let startup_size = if fresh_profile
            && !practicing
            && !demo_on_air
            && capture_path.is_none()
            && gpu.prepare_program_size(crate::workspace::PROGRAM_SIZES[1])
        {
            prefs.program_size = crate::workspace::PROGRAM_SIZES[1];
            Some(prefs.program_size)
        } else {
            gpu.prepare_program_size(prefs.program_size)
                .then_some(prefs.program_size)
        };
        if !prepare_startup_workspace(&mut workspace, startup_size, demo_on_air) {
            eprintln!("Cannot enter On-Air demo: preflight failed");
            cx.quit();
            return;
        }
        if startup != StartupMode::NoSplash {
            gpu.render_splash_assets(0.42);
        }
        gpu.render_tick(&workspace, &telemetry, 0.42, false);
        if capture_path.is_some() {
            eprintln!("First composite {:?}", launch_time.elapsed());
        }
        let mut dims = size(px(1600.), px(960.));
        if let Some((width, height)) = args.iter().find_map(|arg| {
            let (w, h) = arg.strip_prefix("--size=")?.split_once('x')?;
            Some((w.parse::<u16>().ok()?, h.parse::<u16>().ok()?))
        }) {
            dims = size(
                px(width.clamp(960, 7680) as f32),
                px(height.clamp(600, 4320) as f32),
            );
        }
        if let Some(display) = cx.primary_display() {
            let screen = display.bounds().size;
            dims.width = dims.width.min((screen.width - px(24.)).max(px(960.)));
            dims.height = dims.height.min((screen.height - px(96.)).max(px(600.)));
        }
        let bounds = WindowBounds::Windowed(gpui::Bounds::centered(None, dims, cx));
        let capturing = capture_path.is_some();
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                focus: !capturing,
                window_min_size: Some(size(px(960.), px(600.))),
                // AppKit uses the native title bar for dragging and resizing.
                #[cfg(not(target_os = "macos"))]
                titlebar: None,
                #[cfg(not(target_os = "macos"))]
                window_decorations: Some(WindowDecorations::Client),
                ..Default::default()
            },
            move |window, cx| {
                win_icon::apply_current_thread_window_icons();
                // A custom title bar does not populate the native Alt+Tab label.
                // Keep a lesson distinguishable from the operator's live desk.
                if practicing {
                    let suffix = crate::msg::get(prefs.english, crate::msg::shared::PRACTICE);
                    window.set_window_title(&format!("{window_title} · {suffix}"));
                } else {
                    window.set_window_title(&window_title);
                }
                if !capturing {
                    window.activate_window();
                }
                #[cfg(target_os = "windows")]
                if capturing {
                    win_icon::prepare_studio_capture();
                }
                let view = cx.new(|cx| {
                    VoidCastStudioView::new(
                        StudioLaunchConfig {
                            prefs: prefs.clone(),
                            prefs_warning: prefs_warning.clone(),
                            workspace: workspace.clone(),
                            telemetry: telemetry.clone(),
                            gpu,
                            startup,
                            practice: practice.clone(),
                            capture_path: capture_path.clone(),
                        },
                        window,
                        cx,
                    )
                });
                cx.new(|cx| Root::new(view, window, cx))
            },
        );
        if let Err(err) = opened {
            eprintln!("无法创建 Studio 窗口 · {err}");
            cx.quit();
        } else if capturing {
            eprintln!("Window ready {:?}", launch_time.elapsed());
        } else {
            #[cfg(target_os = "macos")]
            cx.activate(true);
            status.store(true, std::sync::atomic::Ordering::Release);
        }
    };
    gpui::Application::new()
        .with_assets(StudioAssets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            sync_gpui_component_theme(&theme, cx);
            launch(cx);
        });
    result.load(std::sync::atomic::Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_air_demo_uses_supported_resolution_before_the_lock() {
        for size in [None, Some([1920, 1080]), Some([2500, 600]), Some([1080, 1920])] {
            let mut ws = StudioWorkspace::new();
            ws.apply_default_scene();
            assert!(prepare_startup_workspace(&mut ws, size, true));
            assert_eq!(ws.mode, StudioMode::OnAir);
            assert_eq!(ws.arena.program_size(), size.unwrap_or([768, 432]));
            assert!(!ws.set_program_size([1280, 720]));
        }
    }

    #[test]
    fn beginner_intro_auto_opens_only_on_an_unseen_normal_start() {
        assert!(should_auto_open_beginner(false, false, false, false));
        assert!(
            !should_auto_open_beginner(true, false, false, false),
            "capture surfaces must stay deterministic"
        );
        assert!(
            !should_auto_open_beginner(false, true, false, false),
            "dismissal survives restart"
        );
        assert!(
            !should_auto_open_beginner(false, false, true, false),
            "never cover an active show"
        );
        assert!(
            !should_auto_open_beginner(false, false, false, true),
            "explicit launch workflows win"
        );
    }

    #[test]
    fn beginner_practice_requires_all_external_outputs_and_on_air_to_be_idle() {
        assert!(can_begin_beginner_practice(false, false, false));
        assert!(
            !can_begin_beginner_practice(true, false, false),
            "Stage/NDI/Spout activity blocks entry"
        );
        assert!(
            !can_begin_beginner_practice(false, true, false),
            "On-Air blocks entry"
        );
        assert!(
            !can_begin_beginner_practice(false, false, true),
            "preflight in progress blocks entry"
        );
        assert!(!can_begin_beginner_practice(true, true, true));
    }

    #[test]
    fn safe_practice_blocks_only_new_external_starts() {
        assert!(
            !beginner_blocks_external_output(false),
            "normal output behavior is unchanged"
        );
        assert!(
            beginner_blocks_external_output(true),
            "Stage, NDI, Spout and On-Air share the practice guard"
        );
        // The local Program render path remains independent of this external-start guard.
        let ws = StudioWorkspace::new();
        assert!(!ws.arena.blackout);
        assert!(ws.arena.program_size()[0] > 0);
    }

    #[test]
    fn suspended_inputs_drain_the_modal_tail_before_live_changes_resume() {
        use MidiRouting::*;
        for modal in [Suspended, LearnOnly] {
            let mut ready = true;
            assert_eq!(performance_batch(Perform, &mut ready), Perform);
            assert_eq!(performance_batch(modal, &mut ready), modal);
            assert_eq!(performance_batch(modal, &mut ready), modal);
            assert!(!ready);
            assert_eq!(performance_batch(Perform, &mut ready), Suspended);
            assert_eq!(performance_batch(Perform, &mut ready), Perform);
        }
    }

    #[test]
    fn audio_pads_have_no_invisible_midi_opacity_state() {
        let mut ws = StudioWorkspace::new();
        ws.set_track_role(1, TrackRole::Audio).unwrap();
        let before = ws.clip_matrix.layer_opacity[1];
        apply_midi_fader(&mut ws, MidiTarget::LayerOpacity(1), 0.25, false);
        apply_midi_fader(&mut ws, MidiTarget::LayerOpacity(1), -0.1, true);
        assert_eq!(ws.clip_matrix.layer_opacity[1], before);
        ws.set_track_role(1, TrackRole::Overlay).unwrap();
        apply_midi_fader(&mut ws, MidiTarget::LayerOpacity(1), 0.25, false);
        assert_eq!(ws.clip_matrix.layer_opacity[1], 0.25);
    }

    #[test]
    fn midi_learn_hints_match_the_kind_of_control() {
        for english in [false, true] {
            for fader in [MidiTarget::MasterOpacity, MidiTarget::Crossfader, MidiTarget::LayerOpacity(0), MidiTarget::DashboardKnob(2)] {
                let hint = midi_learn_gesture(fader, english);
                assert!(hint.contains("CC") && !hint.contains("64"));
            }
            for button in [MidiTarget::ClipTrigger(0, 0), MidiTarget::LayerBypass(1), MidiTarget::ColumnTrigger(2), MidiTarget::Blackout] {
                assert!(midi_learn_gesture(button, english).contains("64–127"));
            }
            assert!(!midi_learn_gesture(MidiTarget::DrumPad(0), english).contains("CC"));
        }
    }

    #[test]
    fn ce_midi_mapping_requires_unlocked_settings_and_default_bindings_round_trip() {
        let mut ws = StudioWorkspace::new();
        assert!(!midi_mapping_active(&ws, false));
        ws.arena.show_midi_map = true;
        assert!(midi_mapping_active(&ws, false));
        assert!(!midi_mapping_active(&ws, true));
        ws.mode = StudioMode::OnAir;
        assert!(!midi_mapping_active(&ws, false));
        let defaults = default_user_midi_router();
        let mut restored = UserMidiRouter::new();
        restored.import_json(&defaults.export_json()).unwrap();
        assert_eq!(restored.bindings(), defaults.bindings());
    }

    #[test]
    fn displayed_clip_time_carries_at_minutes_and_uses_the_real_fraction() {
        assert_eq!(clip_time(0.), "00:00.00");
        assert_eq!(clip_time(3.27), "00:03.27");
        assert_eq!(clip_time(59.999), "01:00.00");
        assert_eq!(clip_time(3602.25), "60:02.25");
    }

    #[test]
    fn ce_midi_encoders_update_matching_faders_but_never_the_scratch_row() {
        let mut ws = StudioWorkspace::new();
        let hidden = ws.clip_matrix.layer_opacity[2];
        for target in [
            MidiTarget::Crossfader,
            MidiTarget::MasterOpacity,
            MidiTarget::LayerOpacity(3),
            MidiTarget::DashboardKnob(7),
            MidiTarget::LayerOpacity(2),
        ] {
            apply_midi_fader(&mut ws, target, 0.25, false);
            apply_midi_fader(&mut ws, target, 0.5, true);
        }
        assert_eq!(ws.arena.crossfader, 0.75);
        assert_eq!(ws.arena.master_opacity, 0.75);
        assert_eq!(ws.clip_matrix.layer_opacity[3], 0.75);
        assert_eq!(ws.arena.knobs[7].value, 0.75);
        assert_eq!(ws.clip_matrix.layer_opacity[2], hidden);
        apply_midi_fader(&mut ws, MidiTarget::MasterOpacity, 1.0, true);
        assert_eq!(ws.arena.master_opacity, 1.);
    }

    #[test]
    fn ce_booth_only_lights_valid_beats_while_playing() {
        assert_eq!(deck_timing(false, 0., 1), (None, None));
        assert_eq!(deck_timing(false, 126., 2), (Some(126.), None));
        assert_eq!(deck_timing(true, f32::NAN, 1), (None, None));
        for beat in [0, 5, 255] {
            assert_eq!(deck_timing(true, 126., beat), (Some(126.), None));
        }
        for beat in 1..=4 {
            assert_eq!(deck_timing(true, 126., beat), (Some(126.), Some(beat)));
        }
    }

    #[test]
    fn fx_targets_reject_hidden_rows_blank_pads_and_stale_selections() {
        let mut ws = StudioWorkspace::new();
        let browse = FxEdit::Browse("FX", "test");
        ws.select_clip_for_preview(3, 0).unwrap();
        let layer = FxScope::Layer.resolve(&ws).unwrap();
        assert_eq!(layer, FxTarget::Layer(2));
        assert!(layer.edit(FxScope::Layer, &mut ws, 8, browse));
        assert_eq!(ws.arena.layer_effects[2][0].mod_source, ModSource::Bpm);
        let clip = FxScope::Clip.resolve(&ws).unwrap();
        assert!(!layer.edit(FxScope::Clip, &mut ws, 8, FxEdit::Remove));
        ws.arena.selected_layer = 2;
        assert_eq!(FxScope::Layer.resolve(&ws), None);
        assert_eq!(FxScope::Clip.resolve(&ws), None);
        ws.arena.selected_layer = 0;
        assert_eq!(FxScope::Clip.resolve(&ws), None);
        assert!(!layer.edit(FxScope::Layer, &mut ws, 8, FxEdit::Remove));
        assert!(!clip.edit(FxScope::Clip, &mut ws, 8, browse));
        assert!(ws.arena.layer_effects[0].is_empty());
        assert_eq!(ws.arena.layer_effects[2].len(), 1);
        for (row, col) in [(0, 9), (4, 0), (0, DECK_COLUMNS)] {
            ws.select_clip_for_preview(row, col).unwrap();
            assert_eq!(FxScope::Clip.resolve(&ws), None);
        }
        ws.select_clip_for_preview(3, 0).unwrap();
        let slot = ws.clip_matrix.slot_mut(3, 0).unwrap();
        slot.shader_kind = Some((slot.shader_kind.unwrap() + 1) % 12);
        assert!(!clip.edit(FxScope::Clip, &mut ws, 8, browse));
        ws.clip_matrix.slot_mut(3, 0).unwrap().offline_path = Some("offline".into());
        assert_eq!(FxScope::Clip.resolve(&ws), None);
    }

    #[test]
    fn changing_a_zoom_trigger_preserves_its_motion_source_and_other_racks() {
        use crate::fx::{Trigger, FRAME_ZOOM};
        let mut ws = StudioWorkspace::new();
        let program = ws.arena.effects_stack.clone();
        ws.select_clip_for_preview(0, 0).unwrap();
        let scope = FxScope::Clip;
        let clip = scope.resolve(&ws).unwrap();
        let add = FxEdit::Browse("Frame Zoom", "Geometry");
        assert!(clip.edit(scope, &mut ws, FRAME_ZOOM, add));
        assert!(clip.edit(scope, &mut ws, FRAME_ZOOM, FxEdit::Modulate));
        let listen = FxEdit::Listen(Trigger::Band);
        assert!(clip.edit(scope, &mut ws, FRAME_ZOOM, listen));
        let slot = &clip.rack(&ws).unwrap()[0];
        assert_eq!(slot.trigger, Trigger::Band);
        assert_eq!(slot.mod_source, ModSource::Fft);
        assert!(!clip.edit(FxScope::Layer, &mut ws, FRAME_ZOOM, listen));
        assert_eq!(ws.arena.effects_stack, program);
        assert!(ws.arena.layer_effects[0].is_empty());
    }

    #[test]
    fn fx_presets_and_live_bypass_stay_on_the_rack_being_edited() {
        let mut ws = StudioWorkspace::new();
        ws.select_clip_for_preview(0, 0).unwrap();
        let clip = FxScope::Clip.resolve(&ws).unwrap();
        let preset = &crate::fx::PRESETS[0];
        assert!(clip.apply_preset(FxScope::Clip, &mut ws, preset.rack()));
        let kind = clip.rack(&ws).unwrap()[0].kind_id;
        assert!(ws.arena.layer_effects[0].is_empty());
        assert!(ws.arena.audition.draft.is_none());
        ws.mode = StudioMode::OnAir;
        for action in [
            FxEdit::Opacity(0.1),
            FxEdit::Param(0.2),
            FxEdit::Remove,
            FxEdit::Blend,
            FxEdit::Modulate,
            FxEdit::Listen(crate::fx::Trigger::Band),
        ] {
            assert!(!clip.edit(FxScope::Clip, &mut ws, kind, action));
        }
        assert!(!clip.apply_preset(FxScope::Clip, &mut ws, Vec::new()));
        assert!(clip.edit(FxScope::Clip, &mut ws, kind, FxEdit::Bypass));
        assert!(clip.rack(&ws).unwrap()[0].bypassed);
        let layer = FxScope::Layer.resolve(&ws).unwrap();
        assert!(!layer.edit(FxScope::Layer, &mut ws, kind, FxEdit::Browse("FX", "test")));
        assert!(ws.arena.layer_effects[0].is_empty());
    }

    #[test]
    fn fx_preview_browse_never_reorders_program_or_retargets_an_old_control() {
        let mut ws = StudioWorkspace::new();
        ws.arena.effects_stack = crate::fx::PRESETS[0].rack();
        let live_ids = |ws: &StudioWorkspace| {
            ws.arena
                .effects_stack
                .iter()
                .map(|fx| fx.kind_id)
                .collect::<Vec<_>>()
        };
        let before = live_ids(&ws);
        let scope = FxScope::Composition;
        assert!(FxTarget::Program.apply_preset(scope, &mut ws, Vec::new()));
        let target = scope.resolve(&ws).unwrap();
        assert_eq!(target, FxTarget::Preview);
        assert!(target.edit(scope, &mut ws, 9, FxEdit::Browse("FX", "test")));
        assert_eq!(ws.edited_rack()[0].kind_id, 9);
        assert!(ws.arm_rack());
        assert!(!target.edit(scope, &mut ws, 3, FxEdit::Remove));
        assert!(ws.arena.audition.next_beat);
        assert!(target.edit(scope, &mut ws, 9, FxEdit::Param(0.2)));
        assert!(!ws.arena.audition.next_beat);
        ws.cancel_rack();
        assert!(!target.edit(scope, &mut ws, before[0], FxEdit::Remove));
        assert_eq!(live_ids(&ws), before);
    }

    #[test]
    fn fx_local_save_uses_next_free_name() {
        let rack = crate::fx::PRESETS[0].rack();
        let entries = ["my fx rack", "My FX rack 2", "My FX rack 4"]
            .map(|name| crate::fx::library::Entry::create(name, &rack).unwrap());
        assert_eq!(next_fx_name("My FX rack", &entries), "My FX rack 3");
    }

    #[test]
    fn midi_pickup_tracks_manual_changes_and_input_switches() {
        let mut ws = StudioWorkspace::new();
        let mut router = default_user_midi_router();
        ws.arena.master_opacity = 1.0;
        sync_midi_values(&mut router, &ws);
        assert!(router.ingest_bytes([0xb0, 14, 0]).is_empty());
        assert!(!router.ingest_bytes([0xb0, 14, 127]).is_empty());
        ws.arena.master_opacity = 0.5;
        sync_midi_values(&mut router, &ws);
        assert!(router.ingest_bytes([0xb0, 14, 120]).is_empty());
        assert!(!router.ingest_bytes([0xb0, 14, 64]).is_empty());
        router.reset_input_state();
        sync_midi_values(&mut router, &ws);
        assert!(router.ingest_bytes([0xb0, 14, 0]).is_empty());
    }

    #[test]
    fn media_import_rechecks_its_original_destination() {
        let mut ws = StudioWorkspace::new();
        let target = MediaTarget::current(&ws);
        assert!(target.is_some());
        ws.select_deck(1);
        assert!(MediaTarget::current(&ws) != target);
        ws.arena.selected_layer = 2;
        assert!(MediaTarget::current(&ws).is_none());
        ws.arena.selected_layer = 0;
        ws.mode = StudioMode::OnAir;
        assert!(MediaTarget::current(&ws).is_none());
    }

    #[test]
    fn browser_media_check_rejects_a_removed_file_or_a_replacement_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("selected.mov");
        std::fs::write(&path, []).unwrap();
        assert!(MediaBatch::regular_file(&path));
        std::fs::remove_file(&path).unwrap();
        assert!(!MediaBatch::regular_file(&path));
        std::fs::create_dir(&path).unwrap();
        assert!(!MediaBatch::regular_file(&path));
    }

    #[test]
    fn media_picker_rejects_files_that_would_break_project_saving() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let clip = root.join("舞池.MOV");
        let note = root.join("notes.txt");
        let partial = root.join(".voidcast-012.partial.mp4");
        for path in [&clip, &note, &partial] {
            std::fs::write(path, []).unwrap();
        }
        assert!(MediaBatch::supported(&clip));
        assert!(!MediaBatch::supported(&note));
        assert!(!MediaBatch::supported(&partial));
        #[cfg(unix)]
        assert!(!MediaBatch::supported(&root.join(r"mix\01.mov")));
        let selected = MediaBatch::prepare(vec![note, partial, clip.clone()], false);
        assert_eq!(selected.paths, vec![clip]);
    }

    #[cfg(unix)]
    #[test]
    fn media_picker_rejects_linked_ancestors_even_with_a_regular_file() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        let alias = dir.path().join("alias");
        std::fs::create_dir_all(real.join("show")).unwrap();
        std::fs::write(real.join("show/clip.mov"), []).unwrap();
        symlink(&real, &alias).unwrap();
        assert!(MediaBatch::prepare(vec![alias.join("show/clip.mov")], false).paths.is_empty());
        assert!(MediaBatch::prepare(vec![alias.join("show")], true).paths.is_empty());
    }

    #[test]
    fn media_batch_retains_one_deck_and_counts_all_supported_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut paths = Vec::new();
        for n in 0..VISIBLE_COLS + 3 {
            let path = root.join(format!("{n:02}.png"));
            std::fs::write(&path, []).unwrap();
            paths.push(path);
        }
        let unsupported = root.join("test.voidshow");
        std::fs::write(&unsupported, []).unwrap();
        paths.push(unsupported);
        paths.push(root.join("missing.png"));
        let selected = MediaBatch::prepare(paths, false);
        let folder = MediaBatch::prepare(vec![root.to_owned()], true);
        assert_eq!(selected.total, VISIBLE_COLS + 3);
        assert_eq!(selected.paths.len(), VISIBLE_COLS);
        assert_eq!(folder.total, selected.total);
        assert_eq!(folder.paths, selected.paths);
    }

    #[test]
    fn shader_metadata_helpers_cover_all_starters_and_fx() {
        let s = strings(Locale::ZhCn);
        assert_eq!(shader_title(crate::workspace::BEAT_DOT_SHADER, s), "旧版光球");
        for id in 0..crate::workspace::SHADER_COUNT {
            assert!(!shader_title(id, s).is_empty());
        }
        assert!(!fx_clip_title(EffectClipKind::Kaleidoscope, s).is_empty());
        assert_eq!(
            localized_blend_label(BlendMode::Multiply, s),
            s.blend_multiply
        );
    }
}
