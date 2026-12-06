//! Extensible Localization Catalog (`zh-CN` default, `en-US` secondary).
//!
//! All visible UI copy in `voidcast-studio` (Splash Screen, Authoring Arena Workspace,
//! and On-Air Performance Console) is sourced from [`Strings`] so zero hardcoded
//! strings leak into `gpui_app.rs` and new locales can be added cleanly.

/// Supported studio UI locales (`ZhCn` is the default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Locale {
    #[default]
    ZhCn,
    EnUs,
}

impl Locale {
    /// Toggles between Simplified Chinese (`zh-CN`) and English (`en-US`).
    pub const fn toggle(self) -> Self {
        match self {
            Self::ZhCn => Self::EnUs,
            Self::EnUs => Self::ZhCn,
        }
    }

    /// Parses CLI `--lang=` / `--lang` argument values.
    pub fn from_arg(raw: &str) -> Option<Self> {
        let norm = raw.trim().to_ascii_lowercase();
        match norm.as_str() {
            "zh" | "zh-cn" | "zh_cn" | "cn" => Some(Self::ZhCn),
            "en" | "en-us" | "en_us" => Some(Self::EnUs),
            _ => None,
        }
    }

    /// Returns the BCP-47 tag for this locale.
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    /// Returns the compact toggle label shown in the top bar.
    pub const fn toggle_label(self) -> &'static str {
        match self {
            Self::ZhCn => "中 / EN",
            Self::EnUs => "EN / 中",
        }
    }
}

/// Complete compile-time-verified translation table for `voidcast-studio`.
#[derive(Debug, Clone, Copy)]
pub struct Strings {
    // App & Splash Screen
    pub app_name: &'static str,
    pub splash_badge: &'static str,
    pub splash_tier0_tag: &'static str,
    pub splash_subtitle: &'static str,
    pub splash_init_label: &'static str,
    pub splash_step1_prefix: &'static str,
    pub splash_steps_tail: [&'static str; 4],
    pub splash_hint: &'static str,
    pub splash_skip: &'static str,
    pub splash_footer_left: &'static str,
    pub splash_footer_right: &'static str,

    // Top Bar, Menus & Transport
    pub menu_items: [&'static str; 7],
    pub menu_reset_comp: &'static str,
    pub menu_toggle_test_card: &'static str,
    pub menu_eject_all: &'static str,
    pub menu_toggle_lang: &'static str,
    pub menu_toggle_theme: &'static str,
    pub menu_shortcuts: &'static str,
    pub menu_enter_on_air: &'static str,
    pub menu_new_slice: &'static str,
    pub menu_add_layer: &'static str,
    pub shortcuts_title: &'static str,
    pub shortcuts_list: [(&'static str, &'static str); 6],
    pub close_label: &'static str,
    pub bpm_label: &'static str,
    pub bpm_tap: &'static str,
    pub bpm_resync: &'static str,
    pub blackout_btn: &'static str,
    pub bypass_btn: &'static str,
    pub theme_dark: &'static str,
    pub theme_light: &'static str,
    pub enter_on_air: &'static str,
    pub exit_on_air: &'static str,

    // Authoring Clip Matrix & Layers
    pub composition: &'static str,
    pub col_prefix: &'static str,
    pub starter_deck_name: &'static str,
    pub deck_2_name: &'static str,
    pub empty_slot_hint: &'static str,
    pub crossfader_label: &'static str,
    pub layer_names: [&'static str; 4],
    pub blend_alpha: &'static str,
    pub blend_add: &'static str,
    pub blend_screen: &'static str,
    pub blend_multiply: &'static str,
    pub blend_50add: &'static str,
    pub blend_luma_key: &'static str,
    pub auto_trans_label: &'static str,
    pub persistent_badge: &'static str,

    // Clip Context Menu
    pub ctx_trigger_live: &'static str,
    pub ctx_preview_only: &'static str,
    pub ctx_clear_slot: &'static str,
    pub ctx_toggle_persistent: &'static str,

    // Built-in Starter Sample Clips (6 genuine WGSL shaders)
    pub sample_audio_fft_short: &'static str,
    pub sample_audio_fft_full: &'static str,
    pub sample_test_bars_short: &'static str,
    pub sample_test_bars_full: &'static str,
    pub sample_prism_beams_short: &'static str,
    pub sample_prism_beams_full: &'static str,
    pub sample_pulse_scan_short: &'static str,
    pub sample_pulse_scan_full: &'static str,
    pub sample_glitch_wave_short: &'static str,
    pub sample_glitch_wave_full: &'static str,
    pub sample_stage_title_short: &'static str,
    pub sample_stage_title_full: &'static str,
    pub builtin_badge: &'static str,
    pub preview_badge: &'static str,

    // Bottom Dock: Monitors & VU
    pub output_monitor: &'static str,
    pub preview_monitor: &'static str,
    pub armed_badge: &'static str,
    pub blackout_active: &'static str,
    pub blackout_muted: &'static str,
    pub freeze_active: &'static str,
    pub freeze_held: &'static str,
    pub trigger_btn: &'static str,
    pub vu_label: &'static str,
    pub test_card_badge: &'static str,

    // Bottom Dock: Layer / Composition / Node Graph Inspector
    pub tab_layer: &'static str,
    pub tab_composition: &'static str,
    pub tab_node_graph: &'static str,
    pub video_transform: &'static str,
    pub opacity_label: &'static str,
    pub position_x_label: &'static str,
    pub position_y_label: &'static str,
    pub scale_label: &'static str,
    pub rotation_z_label: &'static str,
    pub effects_stack_title: &'static str,
    pub fx_active_label: &'static str,
    pub fx_bypassed_label: &'static str,
    pub fx_chroma_grade: &'static str,
    pub fx_chroma_summary: &'static str,
    pub fx_rgb_shift: &'static str,
    pub fx_rgb_summary: &'static str,
    pub fx_vignette: &'static str,
    pub fx_vignette_summary: &'static str,
    pub fx_opacity_label: &'static str,
    pub fx_amount_label: &'static str,
    pub comp_master_canvas: &'static str,
    pub comp_master_opacity: &'static str,
    pub comp_audio_pll: &'static str,
    pub comp_vram_budget: &'static str,
    pub comp_tier0_pill: &'static str,
    pub comp_preflight_pill: &'static str,
    pub ng_pull_eval: &'static str,
    pub ng_lazy_skipped: &'static str,
    pub ng_selected_node: &'static str,

    // Modulation Sources
    pub mod_none: &'static str,
    pub mod_fft: &'static str,
    pub mod_bpm: &'static str,
    pub mod_lfo: &'static str,
    pub mod_env: &'static str,

    // Bottom Dock: Clip Transport Inspector
    pub clip_badge: &'static str,
    pub bpm_sync_pill: &'static str,
    pub cue_label: &'static str,
    pub beat_loopr_label: &'static str,
    pub play_mode_loop: &'static str,
    pub play_mode_bounce: &'static str,
    pub play_mode_oneshot: &'static str,
    pub play_mode_pause: &'static str,
    pub clip_speed_label: &'static str,
    pub clip_in_label: &'static str,
    pub clip_out_label: &'static str,
    pub no_clip_selected: &'static str,

    // Bottom Dock: Browser & Advanced Output
    pub tab_effects: &'static str,
    pub tab_sources: &'static str,
    pub tab_files: &'static str,
    pub tab_outputs: &'static str,
    pub filter_all: &'static str,
    pub search_placeholder: &'static str,
    pub drop_import_hint: &'static str,
    pub browser_effects: [(&'static str, &'static str); 6],
    pub browser_sources: [(&'static str, &'static str); 6],
    pub adv_output_title: &'static str,
    pub adv_input_stage: &'static str,
    pub adv_output_stage: &'static str,
    pub adv_edge_blend: &'static str,
    pub adv_slice_offset_x: &'static str,
    pub adv_slice_offset_y: &'static str,
    pub adv_nudge_hint: &'static str,

    // Dedicated On-Air Performance Console
    pub on_air_tally: &'static str,
    pub on_air_lock_badge: &'static str,
    pub hotfix_overlay_btn: &'static str,
    pub hotfix_banner_text: &'static str,
    pub hotfix_confirm_btn: &'static str,
    pub hotfix_confirmed_badge: &'static str,
    pub hotfix_nudge_label: &'static str,
    pub program_hero_label: &'static str,
    pub preview_hero_label: &'static str,
    pub take_big_btn: &'static str,
    pub blackout_big_btn: &'static str,
    pub freeze_big_btn: &'static str,
    pub master_crossfader_label: &'static str,
    pub scene_triggers_title: &'static str,
    pub scene_names: [&'static str; 4],
    pub active_samples_title: &'static str,
    pub layer_faders_title: &'static str,
    pub on_air_lock_strip: &'static str,
}

pub const ZH_CN: Strings = Strings {
    app_name: "VoidCast",
    splash_badge: "VOIDCAST STUDIO · 原生 GPU 舞台视觉工作台",
    splash_tier0_tag: "Tier-0 末帧定格保底",
    splash_subtitle: "STUDIO · 实时 GPU 合成与舞台视觉引擎",
    splash_init_label: "正在初始化实时渲染与着色器管线",
    splash_step1_prefix: "[01] 探测 wgpu v31 硬件适配器 ->",
    splash_steps_tail: [
        "[02] 分配 64KiB 堆外帧竞技场（热路径 0 B/frame）",
        "[03] 编译 6 路内置 WGSL 片段着色器与多层合成管线",
        "[04] 准备 Tier-0 末帧定格保底呈现器（3帧 / 500ms）",
        "[05] 载入内置示例片段池与舞台合成工程",
    ],
    splash_hint: "点击任意位置或按 Esc 跳过开屏",
    splash_skip: "跳过开屏 ->",
    splash_footer_left: "热路径 0 B/frame · 无锁 SHM 环形队列 · 零 WebView",
    splash_footer_right: "专业级实时演播与 VJ 控台",

    menu_items: ["合成", "片段池", "图层", "素材", "输出", "视图", "快捷键"],
    menu_reset_comp: "重置默认合成与片段池",
    menu_toggle_test_card: "切换广电级校准测试卡",
    menu_eject_all: "清空全部图层输出",
    menu_toggle_lang: "切换界面语言 (中 / EN)",
    menu_toggle_theme: "切换界面主题 (暗黑 / 浅色)",
    menu_shortcuts: "查看快捷键一览",
    menu_enter_on_air: "进入演出控台 (On-Air)",
    menu_new_slice: "重置切片 4 角透视映射",
    menu_add_layer: "重置当前层变换参数",
    shortcuts_title: "现场快捷键一览",
    shortcuts_list: [
        ("Space", "切换上屏 TAKE / 播放暂停"),
        ("B", "一键黑场 (Blackout)"),
        ("X", "全局跳过 (Bypass)"),
        ("1 - 8", "触发场景列 1..8"),
        ("Shift + 拖动", "参数 0.1× 精细微调"),
        ("右键滑块", "复位参数默认值"),
    ],
    close_label: "关闭",
    bpm_label: "BPM",
    bpm_tap: "拍速",
    bpm_resync: "对齐",
    blackout_btn: "[B] 黑场",
    bypass_btn: "[X] 跳过",
    theme_dark: "暗黑",
    theme_light: "浅色",
    enter_on_air: "进入演出",
    exit_on_air: "退出演出",

    composition: "合成",
    col_prefix: "场景",
    starter_deck_name: "示例片段池 · Deck 1",
    deck_2_name: "备用片段池 · Deck 2",
    empty_slot_hint: "+ 拖入素材",
    crossfader_label: "A/B 交叉推子",
    layer_names: ["L1 主画面", "L2 光束层", "L3 特效层", "L4 网格层"],
    blend_alpha: "Alpha",
    blend_add: "相加",
    blend_screen: "滤色",
    blend_multiply: "正片叠底",
    blend_50add: "50叠加",
    blend_luma_key: "亮度抠像",
    auto_trans_label: "转场",
    persistent_badge: "常驻",

    ctx_trigger_live: "触发上屏",
    ctx_preview_only: "仅预监（不打断主输出）",
    ctx_clear_slot: "清空素材槽",
    ctx_toggle_persistent: "设为 / 取消常驻片段",

    sample_audio_fft_short: "音频极坐标频谱",
    sample_audio_fft_full: "音频极坐标频谱 · WGSL",
    sample_test_bars_short: "广电校准测试卡",
    sample_test_bars_full: "广电校准测试卡 · GEN",
    sample_prism_beams_short: "体积棱镜光束",
    sample_prism_beams_full: "体积棱镜光束 · WGSL",
    sample_pulse_scan_short: "径向雷达脉冲",
    sample_pulse_scan_full: "径向雷达脉冲 · WGSL",
    sample_glitch_wave_short: "色散故障波纹",
    sample_glitch_wave_full: "色散故障波纹 · WGSL",
    sample_stage_title_short: "光影透视网格",
    sample_stage_title_full: "光影透视网格 · WGSL",
    builtin_badge: "WGSL",
    preview_badge: "预监",

    output_monitor: "主输出 · PROGRAM",
    preview_monitor: "预监 · PREVIEW",
    armed_badge: "保底就绪",
    blackout_active: "黑场已激活",
    blackout_muted: "0.00 IRE · 主输出黑场",
    freeze_active: "画面已定格",
    freeze_held: "Tier-0 末帧锁定保持",
    trigger_btn: "触发上屏",
    vu_label: "电平",
    test_card_badge: "校准卡",

    tab_layer: "图层",
    tab_composition: "合成",
    tab_node_graph: "节点图",
    video_transform: "画面与变换",
    opacity_label: "不透明度",
    position_x_label: "水平位置 X",
    position_y_label: "垂直位置 Y",
    scale_label: "缩放比例",
    rotation_z_label: "Z 轴旋转",
    effects_stack_title: "效果堆栈",
    fx_active_label: "启",
    fx_bypassed_label: "跳",
    fx_chroma_grade: "色彩分级 Chroma",
    fx_chroma_summary: "饱和度 · 暖调",
    fx_rgb_shift: "RGB 色散偏移",
    fx_rgb_summary: "色散像素偏移",
    fx_vignette: "舞台暗角 Vignette",
    fx_vignette_summary: "渐晕衰减半径",
    fx_opacity_label: "混合度",
    fx_amount_label: "强度",
    comp_master_canvas: "主合成画布",
    comp_master_opacity: "合成总不透明度 (M)",
    comp_audio_pll: "音频时钟 PLL",
    comp_vram_budget: "显存预算",
    comp_tier0_pill: "Tier-0 保底就绪: 3帧 / 500ms",
    comp_preflight_pill: "预检全部通过",
    ng_pull_eval: "按需拉取求值已激活",
    ng_lazy_skipped: "空闲分支懒跳过 0.00ms",
    ng_selected_node: "当前节点",

    mod_none: "定值",
    mod_fft: "FFT",
    mod_bpm: "BPM",
    mod_lfo: "LFO",
    mod_env: "ENV",

    clip_badge: "素材",
    bpm_sync_pill: "节拍同步 · 16 拍",
    cue_label: "Cue 点",
    beat_loopr_label: "节拍切片",
    play_mode_loop: "循环",
    play_mode_bounce: "往返",
    play_mode_oneshot: "单次",
    play_mode_pause: "暂停",
    clip_speed_label: "播放倍速",
    clip_in_label: "入点 In",
    clip_out_label: "出点 Out",
    no_clip_selected: "点击素材标题条在此预监编辑",

    tab_effects: "特效",
    tab_sources: "内置源",
    tab_files: "示例素材",
    tab_outputs: "高级输出",
    filter_all: "全部",
    search_placeholder: "筛选特效或内置视觉源...",
    drop_import_hint: "点击条目挂载至当前层 / 选中空素材槽",
    browser_effects: [
        ("色彩分级 Chroma", "WGSL"),
        ("RGB 色散偏移", "WGSL"),
        ("舞台暗角 Vignette", "WGSL"),
        ("节拍频闪 Strobe", "WGSL"),
        ("激光辉光 Bloom", "WGSL"),
        ("故障撕裂 Glitch", "WGSL"),
    ],
    browser_sources: [
        ("音频极坐标频谱", "CHOP"),
        ("体积棱镜光束", "WGSL"),
        ("色散故障波纹", "WGSL"),
        ("径向雷达脉冲", "WGSL"),
        ("广电校准测试卡", "GEN"),
        ("光影透视网格", "WGSL"),
    ],
    adv_output_title: "切片映射与软边融合",
    adv_input_stage: "阶段 1 · 输入裁剪",
    adv_output_stage: "阶段 2 · 输出透视",
    adv_edge_blend: "软边融合宽度",
    adv_slice_offset_x: "切片水平偏移 X",
    adv_slice_offset_y: "切片垂直偏移 Y",
    adv_nudge_hint: "主舞台 LED 切片 0 · 3840×2160@60",

    on_air_tally: "● 演出中 · ON-AIR",
    on_air_lock_badge: "保底就绪 · GC=OFF",
    hotfix_overlay_btn: "应急映射微调",
    hotfix_banner_text: "应急映射微调已展开：确认解锁后可对输出切片执行像素级偏移微调（不改动合成拓扑）",
    hotfix_confirm_btn: "确认解锁微调",
    hotfix_confirmed_badge: "微调已解锁",
    hotfix_nudge_label: "切片像素微调",
    program_hero_label: "主输出 · PROGRAM",
    preview_hero_label: "预监 · PREVIEW",
    take_big_btn: "切换上屏 · TAKE (500ms)",
    blackout_big_btn: "一键黑场",
    freeze_big_btn: "画面定格",
    master_crossfader_label: "A/B 主交叉推子",
    scene_triggers_title: "场景快速触发",
    scene_names: [
        "场景 1 · 音频主秀",
        "场景 2 · 雷达校准",
        "场景 3 · 舞台压暗",
        "场景 4 · 备用待命",
    ],
    active_samples_title: "已载入视觉素材（点击即切）",
    layer_faders_title: "图层推子（只读拓扑）",
    on_air_lock_strip: "演出锁定中 · 防误触保护已开启 · 预检通过",
};

pub const EN_US: Strings = Strings {
    app_name: "VoidCast",
    splash_badge: "VOIDCAST STUDIO · NATIVE GPU STAGE INSTRUMENT",
    splash_tier0_tag: "Tier-0 Freeze-Hold Ready",
    splash_subtitle: "STUDIO · REAL-TIME GPU COMPOSITOR & VJ ENGINE",
    splash_init_label: "INITIALIZING COMPOSITOR & WGSL SHADER PIPELINE",
    splash_step1_prefix: "[01] Probing wgpu v31 adapter ->",
    splash_steps_tail: [
        "[02] Allocating 64KiB Off-Heap Arena (0 B/frame hot-path)",
        "[03] Compiling 6 Built-in WGSL Shaders & Multi-Layer Compositor",
        "[04] Arming Tier-0 Freeze-Hold Presenter (3f / 500ms)",
        "[05] Loading Built-in Starter Deck & Composition",
    ],
    splash_hint: "Click anywhere or press Esc to skip intro",
    splash_skip: "SKIP INTRO ->",
    splash_footer_left: "0 B/frame hot-path · Lock-Free SHM Ring · Zero WebView",
    splash_footer_right: "Pro Native Real-Time Show Console",

    menu_items: ["Comp", "Deck", "Layer", "Clip", "Output", "View", "Keys"],
    menu_reset_comp: "Reset Composition & Starter Deck",
    menu_toggle_test_card: "Toggle Broadcast Test Card",
    menu_eject_all: "Clear All Playing Layers",
    menu_toggle_lang: "Switch Language (中 / EN)",
    menu_toggle_theme: "Switch Theme (Dark / Light)",
    menu_shortcuts: "Keyboard Shortcuts",
    menu_enter_on_air: "Enter On-Air Console",
    menu_new_slice: "Reset 4-Corner Output Warp",
    menu_add_layer: "Reset Selected Layer Transform",
    shortcuts_title: "Live Show Shortcuts",
    shortcuts_list: [
        ("Space", "TAKE 500ms / Play-Pause"),
        ("B", "Toggle Blackout"),
        ("X", "Toggle Global Bypass"),
        ("1 - 8", "Trigger Scene Col 1..8"),
        ("Shift + Drag", "0.1x Fine Slider Precision"),
        ("Right-Click Slider", "Reset Parameter Default"),
    ],
    close_label: "Close",
    bpm_label: "BPM",
    bpm_tap: "TAP",
    bpm_resync: "RESYNC",
    blackout_btn: "[B] Blackout",
    bypass_btn: "[X] Bypass",
    theme_dark: "Dark",
    theme_light: "Light",
    enter_on_air: "On-Air",
    exit_on_air: "Exit On-Air",

    composition: "COMP",
    col_prefix: "Col",
    starter_deck_name: "Starter Deck · Deck 1",
    deck_2_name: "Backup Deck · Deck 2",
    empty_slot_hint: "+ Drop Media",
    crossfader_label: "A/B CROSSFADER",
    layer_names: ["L1 Main", "L2 Prism", "L3 Glitch", "L4 Grid"],
    blend_alpha: "Alpha",
    blend_add: "Add",
    blend_screen: "Screen",
    blend_multiply: "Multiply",
    blend_50add: "50 Add",
    blend_luma_key: "LumaKey",
    auto_trans_label: "Trans",
    persistent_badge: "PIN",

    ctx_trigger_live: "Trigger Live",
    ctx_preview_only: "Preview Only (Keep Program)",
    ctx_clear_slot: "Clear Clip Slot",
    ctx_toggle_persistent: "Toggle Persistent Clip",

    sample_audio_fft_short: "Audio Polar FFT",
    sample_audio_fft_full: "Audio Polar FFT · WGSL",
    sample_test_bars_short: "Broadcast Test Card",
    sample_test_bars_full: "Broadcast Test Card · GEN",
    sample_prism_beams_short: "Volumetric Prism",
    sample_prism_beams_full: "Volumetric Prism · WGSL",
    sample_pulse_scan_short: "Radial Pulse Scan",
    sample_pulse_scan_full: "Radial Pulse Scan · WGSL",
    sample_glitch_wave_short: "Chromatic Glitch",
    sample_glitch_wave_full: "Chromatic Glitch · WGSL",
    sample_stage_title_short: "Laser Stage Grid",
    sample_stage_title_full: "Laser Stage Grid · WGSL",
    builtin_badge: "WGSL",
    preview_badge: "PVW",

    output_monitor: "OUTPUT · PROGRAM",
    preview_monitor: "PREVIEW",
    armed_badge: "STANDBY OK",
    blackout_active: "BLACKOUT ACTIVE",
    blackout_muted: "0.00 IRE · OUTPUT MUTED",
    freeze_active: "OUTPUT FROZEN",
    freeze_held: "Tier-0 LastGoodFrame Latched",
    trigger_btn: "TRIGGER",
    vu_label: "VU",
    test_card_badge: "TEST CARD",

    tab_layer: "Layer",
    tab_composition: "Composition",
    tab_node_graph: "Node Graph",
    video_transform: "VIDEO & TRANSFORM",
    opacity_label: "Opacity",
    position_x_label: "Position X",
    position_y_label: "Position Y",
    scale_label: "Scale",
    rotation_z_label: "Rotation Z",
    effects_stack_title: "EFFECTS STACK",
    fx_active_label: "ON",
    fx_bypassed_label: "BYP",
    fx_chroma_grade: "Chroma Grade",
    fx_chroma_summary: "Saturation · Warmth",
    fx_rgb_shift: "RGB Shift",
    fx_rgb_summary: "Chromatic Offset px",
    fx_vignette: "Vignette",
    fx_vignette_summary: "Radial Falloff",
    fx_opacity_label: "Mix",
    fx_amount_label: "Amount",
    comp_master_canvas: "Master Canvas",
    comp_master_opacity: "Master Opacity (M)",
    comp_audio_pll: "Audio Clock PLL",
    comp_vram_budget: "VRAM Budget",
    comp_tier0_pill: "Tier-0 Standby: 3f / 500ms",
    comp_preflight_pill: "Pre-Flight PASS",
    ng_pull_eval: "PULL-BASED EVAL ACTIVE",
    ng_lazy_skipped: "Idle Branch: LAZY SKIPPED 0.00ms",
    ng_selected_node: "Selected",

    mod_none: "FIX",
    mod_fft: "FFT",
    mod_bpm: "BPM",
    mod_lfo: "LFO",
    mod_env: "ENV",

    clip_badge: "CLIP",
    bpm_sync_pill: "BPM Sync · 16 Beats",
    cue_label: "CUE",
    beat_loopr_label: "BeatLoopr",
    play_mode_loop: "Loop",
    play_mode_bounce: "Bounce",
    play_mode_oneshot: "One-Shot",
    play_mode_pause: "Pause",
    clip_speed_label: "Speed",
    clip_in_label: "Trim In",
    clip_out_label: "Trim Out",
    no_clip_selected: "Click any clip name bar to preview & inspect",

    tab_effects: "Effects",
    tab_sources: "Sources",
    tab_files: "Samples",
    tab_outputs: "Adv Output",
    filter_all: "All",
    search_placeholder: "Filter FX or built-in sources...",
    drop_import_hint: "Click an item to mount to selected Layer / Clip",
    browser_effects: [
        ("Chroma Grade", "WGSL"),
        ("RGB Shift", "WGSL"),
        ("Vignette", "WGSL"),
        ("Beat Strobe", "WGSL"),
        ("Laser Bloom", "WGSL"),
        ("Glitch Tear", "WGSL"),
    ],
    browser_sources: [
        ("Audio Polar FFT", "CHOP"),
        ("Volumetric Prism", "WGSL"),
        ("Chromatic Glitch", "WGSL"),
        ("Radial Pulse Scan", "WGSL"),
        ("Broadcast Test Card", "GEN"),
        ("Laser Stage Grid", "WGSL"),
    ],
    adv_output_title: "Slice Warp & Edge Blend",
    adv_input_stage: "Stage 1 · Input Crop",
    adv_output_stage: "Stage 2 · Output Warp",
    adv_edge_blend: "Edge Blend Feather",
    adv_slice_offset_x: "Slice Offset X",
    adv_slice_offset_y: "Slice Offset Y",
    adv_nudge_hint: "Main Stage Slice 0 · 3840x2160@60",

    on_air_tally: "● LIVE · ON-AIR",
    on_air_lock_badge: "STANDBY OK · GC=OFF",
    hotfix_overlay_btn: "Mapping Nudge",
    hotfix_banner_text: "Emergency Mapping Overlay: confirm unlock to pixel-nudge output slice (topology remains locked)",
    hotfix_confirm_btn: "Confirm Unlock",
    hotfix_confirmed_badge: "UNLOCKED",
    hotfix_nudge_label: "Slice Pixel Nudge",
    program_hero_label: "PROGRAM",
    preview_hero_label: "PREVIEW",
    take_big_btn: "TAKE · 500ms",
    blackout_big_btn: "BLACKOUT",
    freeze_big_btn: "FREEZE HOLD",
    master_crossfader_label: "MASTER A/B CROSSFADER",
    scene_triggers_title: "SCENE TRIGGERS",
    scene_names: [
        "Scene 1 · Audio Main",
        "Scene 2 · Pulse Scan",
        "Scene 3 · Dim Stage",
        "Scene 4 · Standby",
    ],
    active_samples_title: "LOADED VISUALS (ONE-TAP TRIGGER)",
    layer_faders_title: "LAYER FADERS (TOPOLOGY LOCKED)",
    on_air_lock_strip: "On-Air Locked · Safeguards Active · Pre-Flight ALL PASS",
};

/// Returns the immutable compile-time translation table for `locale`.
#[inline]
pub const fn strings(locale: Locale) -> &'static Strings {
    match locale {
        Locale::ZhCn => &ZH_CN,
        Locale::EnUs => &EN_US,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_all_non_empty(s: &Strings, tag: &str) {
        assert!(!s.app_name.trim().is_empty(), "{tag}: app_name");
        assert!(!s.splash_badge.trim().is_empty(), "{tag}: splash_badge");
        assert!(!s.splash_subtitle.trim().is_empty(), "{tag}: splash_subtitle");
        assert!(!s.splash_init_label.trim().is_empty(), "{tag}: splash_init_label");
        assert!(!s.splash_hint.trim().is_empty(), "{tag}: splash_hint");
        assert!(!s.splash_skip.trim().is_empty(), "{tag}: splash_skip");
        for step in s.splash_steps_tail {
            assert!(!step.trim().is_empty(), "{tag}: splash_step");
        }
        for m in s.menu_items {
            assert!(!m.trim().is_empty(), "{tag}: menu_item");
        }
        for l in s.layer_names {
            assert!(!l.trim().is_empty(), "{tag}: layer_name");
        }
        for sc in s.scene_names {
            assert!(!sc.trim().is_empty(), "{tag}: scene_name");
        }
        for (name, kind) in s.browser_effects {
            assert!(!name.trim().is_empty() && !kind.trim().is_empty(), "{tag}: fx");
        }
        for (name, kind) in s.browser_sources {
            assert!(!name.trim().is_empty() && !kind.trim().is_empty(), "{tag}: src");
        }
        assert!(!s.on_air_tally.trim().is_empty(), "{tag}: on_air_tally");
        assert!(!s.take_big_btn.trim().is_empty(), "{tag}: take_big_btn");
        assert!(!s.blackout_big_btn.trim().is_empty(), "{tag}: blackout_big_btn");
        assert!(!s.freeze_big_btn.trim().is_empty(), "{tag}: freeze_big_btn");
        assert!(!s.on_air_lock_strip.trim().is_empty(), "{tag}: on_air_lock_strip");
    }

    #[test]
    fn default_locale_is_zh_cn_and_terminology_is_authentic() {
        assert_eq!(Locale::default(), Locale::ZhCn);
        assert_eq!(Locale::from_arg("zh"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_arg("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_arg("en"), Some(Locale::EnUs));
        assert_eq!(Locale::from_arg("en-US"), Some(Locale::EnUs));
        assert_eq!(Locale::ZhCn.toggle(), Locale::EnUs);
        assert_eq!(Locale::EnUs.toggle(), Locale::ZhCn);

        let zh = strings(Locale::ZhCn);
        let en = strings(Locale::EnUs);
        assert_all_non_empty(zh, "zh-CN");
        assert_all_non_empty(en, "en-US");

        // Ensure banned machine-translation / debug copy does NOT exist in ZH_CN
        let joined_zh = format!(
            "{} {} {} {} {} {} {}",
            zh.menu_items.join(" "),
            zh.starter_deck_name,
            zh.armed_badge,
            zh.hotfix_overlay_btn,
            zh.scene_triggers_title,
            zh.on_air_lock_strip,
            zh.comp_tier0_pill,
        );
        for banned in ["卡座", "已武装", "紧急热修层", "命中热区", "RTX 3050"] {
            assert!(
                !joined_zh.contains(banned),
                "ZH_CN must not contain banned term '{banned}'"
            );
        }

        // Distinct localization check across Splash, Authoring, and On-Air
        assert_ne!(zh.splash_init_label, en.splash_init_label);
        assert_ne!(zh.composition, en.composition);
        assert_ne!(zh.enter_on_air, en.enter_on_air);
        assert_ne!(zh.on_air_tally, en.on_air_tally);
        assert_ne!(zh.sample_audio_fft_short, en.sample_audio_fft_short);
        assert_ne!(zh.take_big_btn, en.take_big_btn);
    }
}
