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

    /// Returns the compact toggle pill label shown in the top bar.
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
    pub splash_gpu_tag: &'static str,
    pub splash_tier0_tag: &'static str,
    pub splash_subtitle: &'static str,
    pub splash_init_label: &'static str,
    pub splash_steps: [&'static str; 5],
    pub splash_hint: &'static str,
    pub splash_skip: &'static str,
    pub splash_footer_left: &'static str,
    pub splash_footer_right: &'static str,

    // Top Bar & Transport
    pub menu_items: [&'static str; 7],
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
    pub empty_slot_hint: &'static str,
    pub crossfader_label: &'static str,
    pub layer_names: [&'static str; 4],
    pub blend_alpha: &'static str,
    pub blend_add: &'static str,
    pub blend_screen: &'static str,
    pub blend_50add: &'static str,

    // Built-in Starter Sample Clips (6 genuine procedural samples)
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

    // Bottom Dock: Layer / Composition / Node Graph Inspector
    pub tab_layer: &'static str,
    pub tab_composition: &'static str,
    pub tab_node_graph: &'static str,
    pub dashboard_macros: &'static str,
    pub macro_pills: [&'static str; 4],
    pub video_transform: &'static str,
    pub opacity_label: &'static str,
    pub position_xy_label: &'static str,
    pub scale_label: &'static str,
    pub rotation_z_label: &'static str,
    pub effects_stack_title: &'static str,
    pub effects_3_wgsl: &'static str,
    pub fx_chroma_grade: &'static str,
    pub fx_chroma_summary: &'static str,
    pub fx_rgb_shift: &'static str,
    pub fx_rgb_summary: &'static str,
    pub fx_vignette: &'static str,
    pub fx_vignette_summary: &'static str,
    pub fx_bypass_short: &'static str,
    pub fx_active_short: &'static str,
    pub comp_master_canvas: &'static str,
    pub comp_master_opacity: &'static str,
    pub comp_audio_pll: &'static str,
    pub comp_vram_budget: &'static str,
    pub comp_tier0_pill: &'static str,
    pub comp_preflight_pill: &'static str,
    pub ng_pull_eval: &'static str,
    pub ng_lazy_skipped: &'static str,
    pub ng_shader_comment: &'static str,
    pub ng_node_titles: [&'static str; 4],
    pub ng_node_stats: [&'static str; 4],

    // Bottom Dock: Clip Transport Inspector
    pub clip_badge: &'static str,
    pub bpm_sync_pill: &'static str,
    pub cue_label: &'static str,
    pub play_mode_loop: &'static str,
    pub play_mode_bounce: &'static str,
    pub play_mode_oneshot: &'static str,
    pub play_mode_pause: &'static str,
    pub position_label: &'static str,
    pub rotation_label: &'static str,

    // Bottom Dock: Browser
    pub tab_effects: &'static str,
    pub tab_sources: &'static str,
    pub tab_files: &'static str,
    pub tab_outputs: &'static str,
    pub search_placeholder: &'static str,
    pub drop_import_hint: &'static str,
    pub browser_effects: [(&'static str, &'static str); 6],
    pub browser_sources: [(&'static str, &'static str); 5],
    pub browser_outputs: [(&'static str, &'static str); 5],

    // Dedicated On-Air Performance Console
    pub on_air_tally: &'static str,
    pub on_air_safety_telemetry: &'static str,
    pub hotfix_overlay_btn: &'static str,
    pub hotfix_banner_text: &'static str,
    pub hotfix_confirm_btn: &'static str,
    pub hotfix_confirmed_badge: &'static str,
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
    pub on_air_hit_target_badge: &'static str,
}

pub const ZH_CN: Strings = Strings {
    app_name: "VoidCast",
    splash_badge: "VOIDCAST STUDIO · 零 WebView 原生 GPU",
    splash_gpu_tag: "DX12 · WGPU v31",
    splash_tier0_tag: "Tier-0 崩溃定格保底",
    splash_subtitle: "STUDIO · 实时视觉引擎 v0.1",
    splash_init_label: "正在初始化实时渲染与着色器管线",
    splash_steps: [
        "[01] 探测 wgpu v31 DX12 显卡 -> NVIDIA GeForce RTX 3050",
        "[02] 分配 64KiB 堆外帧竞技场（0 B/frame）",
        "[03] 预编译按需渲染图与 WGSL 缓存",
        "[04] 武装 Tier-0 崩溃定格保底呈现器（3帧 / 500ms）",
        "[05] 载入内置示例编排工程",
    ],
    splash_hint: "点击任意位置或按 Esc 跳过开屏",
    splash_skip: "跳过开屏 ->",
    splash_footer_left: "热路径 0 B/frame · 无锁 SHM 环形队列 · 双层容灾",
    splash_footer_right: "专业级原生实时演播控台",

    menu_items: ["编排", "卡座", "图层", "素材", "输出", "视图", "快捷键"],
    bpm_label: "BPM",
    bpm_tap: "拍速",
    bpm_resync: "对齐",
    blackout_btn: "[B] 黑场",
    bypass_btn: "[X] 旁通",
    theme_dark: "暗黑",
    theme_light: "浅色",
    enter_on_air: "进入演出模式",
    exit_on_air: "退出演出模式",

    composition: "合成总控",
    col_prefix: "场景",
    starter_deck_name: "示例编排",
    empty_slot_hint: "+ 拖入素材",
    crossfader_label: "A/B 交叉推子",
    layer_names: ["L1 主画面", "L2 光束层", "L3 特效层", "L4 舞台字"],
    blend_alpha: "Alpha",
    blend_add: "相加",
    blend_screen: "滤色",
    blend_50add: "50叠加",

    sample_audio_fft_short: "示例·音频频谱",
    sample_audio_fft_full: "内置示例 · 音频频谱 (Audio FFT)",
    sample_test_bars_short: "示例·校准彩条",
    sample_test_bars_full: "内置示例 · 校准彩条 (Test Bars)",
    sample_prism_beams_short: "示例·棱镜光束",
    sample_prism_beams_full: "内置示例 · 棱镜光束 (Prism Beams)",
    sample_pulse_scan_short: "示例·脉冲扫描",
    sample_pulse_scan_full: "内置示例 · 脉冲扫描 (Pulse Scan)",
    sample_glitch_wave_short: "示例·故障波纹",
    sample_glitch_wave_full: "内置示例 · 故障波纹 (Glitch Wave)",
    sample_stage_title_short: "示例·舞台字幕",
    sample_stage_title_full: "内置示例 · 舞台字幕 (Stage Title)",
    builtin_badge: "内置示例",
    preview_badge: "预监",

    output_monitor: "主输出",
    preview_monitor: "预监",
    armed_badge: "已武装",
    blackout_active: "黑场已激活",
    blackout_muted: "0.00 IRE · 输出已黑场",
    freeze_active: "画面已定格",
    freeze_held: "Tier-0 末帧锁定保持",
    trigger_btn: "触发上屏",
    vu_label: "电平",

    tab_layer: "图层",
    tab_composition: "合成",
    tab_node_graph: "节点图",
    dashboard_macros: "控制台宏旋钮",
    macro_pills: ["M1 色相 +14°", "M2 频闪 0%", "M3 缩放 1.04", "M4 声控 72%"],
    video_transform: "画面与变换",
    opacity_label: "不透明度",
    position_xy_label: "位置 X / Y",
    scale_label: "缩放比例",
    rotation_z_label: "Z 轴旋转",
    effects_stack_title: "效果堆栈",
    effects_3_wgsl: "3 个 WGSL 效果",
    fx_chroma_grade: "色彩分级",
    fx_chroma_summary: "饱和 1.18 · 暖色",
    fx_rgb_shift: "RGB 色散",
    fx_rgb_summary: "偏移 2.4px",
    fx_vignette: "暗角压暗",
    fx_vignette_summary: "半径 0.78",
    fx_bypass_short: "旁通",
    fx_active_short: "B",
    comp_master_canvas: "主合成画布",
    comp_master_opacity: "合成总不透明度",
    comp_audio_pll: "音频时钟 PLL",
    comp_vram_budget: "显存占用预算",
    comp_tier0_pill: "Tier-0 保底呈现: 3帧 / 500ms",
    comp_preflight_pill: "Pre-Flight 检查: 全部通过",
    ng_pull_eval: "按需拉取求值已激活",
    ng_lazy_skipped: "空闲分支: 懒跳过 0.00ms",
    ng_shader_comment: "// chroma_grade.wgsl · 启动期预编译零卡顿",
    ng_node_titles: ["[TOP] 频谱示例", "[TOP] WGSL 特效", "[TOP] 图层合成", "[OUT] 主屏输出"],
    ng_node_stats: ["已求值 0.28ms", "已求值 0.41ms", "已求值 0.19ms", "60Hz 锁定"],

    clip_badge: "片段",
    bpm_sync_pill: "BPM 节拍同步 · 16 拍",
    cue_label: "Cue 点",
    play_mode_loop: "循环",
    play_mode_bounce: "往返",
    play_mode_oneshot: "单次",
    play_mode_pause: "暂停",
    position_label: "画面位置",
    rotation_label: "旋转角度",

    tab_effects: "特效",
    tab_sources: "来源",
    tab_files: "文件",
    tab_outputs: "输出",
    search_placeholder: "筛选内置特效、信号源或示例...",
    drop_import_hint: "拖入 HAP / MP4 / MOV 素材到左侧任意空槽位",
    browser_effects: [
        ("色彩分级 Chroma", "WGSL"),
        ("RGB 色散偏移", "WGSL"),
        ("激光辉光 Bloom", "WGSL"),
        ("故障撕裂 Glitch", "WGSL"),
        ("暗角压暗 Vignette", "WGSL"),
        ("四象限镜像 Mirror", "WGSL"),
    ],
    browser_sources: [
        ("音频频谱生成器", "CHOP"),
        ("棱镜光束生成器", "WGSL"),
        ("MSDF 舞台字幕", "MSDF"),
        ("校准彩条信号", "GEN"),
        ("NDI / 采集卡接入槽", "EXT"),
    ],
    browser_outputs: [
        ("EDID-DP1 · 3840x2160@60", "在线"),
        ("EDID-HDMI2 · 1920x1080@60", "在线"),
        ("切片 0: 主舞台 LED 屏", "已武装"),
        ("SHM 环形队列: 丢旧保新", "0ms"),
        ("崩溃定格保底呈像器", "3帧/500ms"),
    ],

    on_air_tally: "● 演出中 · ON-AIR",
    on_air_safety_telemetry: "RTX 3050 · 60.0 FPS · 0 丢帧 · 定格保底武装 · GC=OFF",
    hotfix_overlay_btn: "紧急热修层",
    hotfix_banner_text: "紧急映射微调已展开：仅允许授权操作员微调输出切片偏移（不影响结构拓扑）",
    hotfix_confirm_btn: "确认解锁热修",
    hotfix_confirmed_badge: "热修已授权",
    program_hero_label: "主输出 · PROGRAM (4K60 · DX12)",
    preview_hero_label: "预监 · PREVIEW",
    take_big_btn: "切换上屏 · TAKE 500ms",
    blackout_big_btn: "一键黑场 · BLACKOUT",
    freeze_big_btn: "画面定格 · FREEZE",
    master_crossfader_label: "主交叉推子",
    scene_triggers_title: "整列场景触发（安全防误触 >= 48px）",
    scene_names: [
        "场景 1 · 音频主秀",
        "场景 2 · 校准脉冲",
        "场景 3 · 舞台压暗",
        "场景 4 · 备用待命",
    ],
    active_samples_title: "已载入内置示例素材（点击即切）",
    layer_faders_title: "演出图层推子（结构只读）",
    on_air_lock_strip: "结构只读已锁死 · 后台转码与节点预览已挂起 · 退出快捷键已拦截 · Pre-Flight 全部通过",
    on_air_hit_target_badge: "命中热区 >= 48px",
};

pub const EN_US: Strings = Strings {
    app_name: "VoidCast",
    splash_badge: "VOIDCAST STUDIO · ZERO-WEBVIEW NATIVE GPU",
    splash_gpu_tag: "DX12 · WGPU v31",
    splash_tier0_tag: "Tier-0 Freeze-Hold",
    splash_subtitle: "STUDIO · REAL-TIME VISUAL ENGINE v0.1",
    splash_init_label: "INITIALIZING COMPOSITOR & SHADER PIPELINE",
    splash_steps: [
        "[01] Probing wgpu v31 DX12 -> NVIDIA GeForce RTX 3050",
        "[02] Allocating 64KiB Off-Heap Arena (0 B/frame)",
        "[03] Pre-compiling Pull-Based Render Graph & WGSL Cache",
        "[04] Arming Tier-0 Freeze-Hold Presenter (3f / 500ms)",
        "[05] Loading Built-in Starter Sample Composition",
    ],
    splash_hint: "Click anywhere or press Esc to skip intro",
    splash_skip: "SKIP INTRO ->",
    splash_footer_left: "0 B/frame hot-path · Lock-Free SHM Ring · Dual-Layer Fail-Safe",
    splash_footer_right: "Native Real-Time Broadcast Console",

    menu_items: ["Comp", "Deck", "Layer", "Clip", "Output", "View", "Keys"],
    bpm_label: "BPM",
    bpm_tap: "TAP",
    bpm_resync: "RESYNC",
    blackout_btn: "[B] Blackout",
    bypass_btn: "[X] Bypass",
    theme_dark: "Dark",
    theme_light: "Light",
    enter_on_air: "Go On-Air",
    exit_on_air: "Exit On-Air",

    composition: "COMPOSITION",
    col_prefix: "Col",
    starter_deck_name: "Starter Deck",
    empty_slot_hint: "+ Drop Media",
    crossfader_label: "CROSSFADER",
    layer_names: ["L1 Main", "L2 Tunnel", "L3 FX", "L4 Title"],
    blend_alpha: "Alpha",
    blend_add: "Add",
    blend_screen: "Screen",
    blend_50add: "50 Add",

    sample_audio_fft_short: "Sample · FFT",
    sample_audio_fft_full: "Built-in Sample · Audio FFT",
    sample_test_bars_short: "Sample · Bars",
    sample_test_bars_full: "Built-in Sample · Test Bars",
    sample_prism_beams_short: "Sample · Prism",
    sample_prism_beams_full: "Built-in Sample · Prism Beams",
    sample_pulse_scan_short: "Sample · Scan",
    sample_pulse_scan_full: "Built-in Sample · Pulse Scan",
    sample_glitch_wave_short: "Sample · Glitch",
    sample_glitch_wave_full: "Built-in Sample · Glitch Wave",
    sample_stage_title_short: "Sample · Title",
    sample_stage_title_full: "Built-in Sample · Stage Title",
    builtin_badge: "SAMPLE",
    preview_badge: "PVW",

    output_monitor: "OUTPUT",
    preview_monitor: "PREVIEW",
    armed_badge: "ARMED",
    blackout_active: "BLACKOUT ACTIVE",
    blackout_muted: "0.00 IRE · OUTPUT MUTED",
    freeze_active: "OUTPUT FROZEN",
    freeze_held: "Tier-0 LastGoodFrame Latched",
    trigger_btn: "TRIGGER",
    vu_label: "VU",

    tab_layer: "Layer",
    tab_composition: "Composition",
    tab_node_graph: "Node Graph",
    dashboard_macros: "DASHBOARD MACROS",
    macro_pills: ["M1 Hue +14°", "M2 Strobe 0%", "M3 Zoom 1.04", "M4 React 72%"],
    video_transform: "VIDEO & TRANSFORM",
    opacity_label: "Opacity",
    position_xy_label: "Position X / Y",
    scale_label: "Scale",
    rotation_z_label: "Rotation Z",
    effects_stack_title: "EFFECTS STACK",
    effects_3_wgsl: "3 WGSL FX",
    fx_chroma_grade: "Chroma Grade",
    fx_chroma_summary: "Sat 1.18 · Warm",
    fx_rgb_shift: "RGB Shift",
    fx_rgb_summary: "Offset 2.4px",
    fx_vignette: "Vignette",
    fx_vignette_summary: "Radius 0.78",
    fx_bypass_short: "BYP",
    fx_active_short: "B",
    comp_master_canvas: "Master Canvas",
    comp_master_opacity: "Master Opacity",
    comp_audio_pll: "Audio Clock PLL",
    comp_vram_budget: "VRAM Budget",
    comp_tier0_pill: "Tier-0 Presenter: 3f / 500ms",
    comp_preflight_pill: "Pre-Flight: ALL PASS",
    ng_pull_eval: "PULL-BASED EVAL ACTIVE",
    ng_lazy_skipped: "Idle Branch: LAZY SKIPPED 0.00ms",
    ng_shader_comment: "// chroma_grade.wgsl · Pre-Compiled Zero-Stutter",
    ng_node_titles: ["[TOP] FFT Sample", "[TOP] WGSL FX", "[TOP] Layer Comp", "[OUT] Main Out"],
    ng_node_stats: ["COOKED 0.28ms", "COOKED 0.41ms", "COOKED 0.19ms", "60Hz LOCK"],

    clip_badge: "CLIP",
    bpm_sync_pill: "BPM Sync · 16 Beats",
    cue_label: "CUE",
    play_mode_loop: "Loop",
    play_mode_bounce: "Bounce",
    play_mode_oneshot: "One-Shot",
    play_mode_pause: "Pause",
    position_label: "Position",
    rotation_label: "Rotation",

    tab_effects: "Effects",
    tab_sources: "Sources",
    tab_files: "Files",
    tab_outputs: "Outputs",
    search_placeholder: "Filter built-in FX, sources, samples...",
    drop_import_hint: "Drop HAP / MP4 / MOV media into any empty slot",
    browser_effects: [
        ("Chroma Grade", "WGSL"),
        ("RGB Shift", "WGSL"),
        ("Laser Bloom", "WGSL"),
        ("Glitch Tear", "WGSL"),
        ("Vignette", "WGSL"),
        ("Mirror Quad", "WGSL"),
    ],
    browser_sources: [
        ("Audio FFT Generator", "CHOP"),
        ("Prism Beam Generator", "WGSL"),
        ("MSDF Stage Title", "MSDF"),
        ("Test Pattern Bars", "GEN"),
        ("NDI / Capture Input Slot", "EXT"),
    ],
    browser_outputs: [
        ("EDID-DP1 · 3840x2160@60", "ONLINE"),
        ("EDID-HDMI2 · 1920x1080@60", "ONLINE"),
        ("Slice 0: Main LED Wall", "ARMED"),
        ("SHM Ring: Drop-Oldest", "0ms"),
        ("Freeze-Hold Presenter", "3f/500ms"),
    ],

    on_air_tally: "● LIVE · ON-AIR",
    on_air_safety_telemetry: "RTX 3050 · 60.0 FPS · 0 DROPS · FREEZE ARMED · GC=OFF",
    hotfix_overlay_btn: "Hot-Fix Overlay",
    hotfix_banner_text: "Emergency Mapping Overlay: operator-confirmed micro-nudge only (topology stays locked)",
    hotfix_confirm_btn: "Confirm Hot-Fix",
    hotfix_confirmed_badge: "HOT-FIX ARMED",
    program_hero_label: "PROGRAM · 4K60 · DX12",
    preview_hero_label: "PREVIEW",
    take_big_btn: "TAKE · 500ms",
    blackout_big_btn: "BLACKOUT",
    freeze_big_btn: "FREEZE HOLD",
    master_crossfader_label: "MASTER A/B",
    scene_triggers_title: "SCENE COLUMN TRIGGERS (>= 48px SAFE TARGETS)",
    scene_names: [
        "Scene 1 · Audio Main",
        "Scene 2 · Test Scan",
        "Scene 3 · Dim Stage",
        "Scene 4 · Standby",
    ],
    active_samples_title: "LOADED STARTER SAMPLES (ONE-TAP TRIGGER)",
    layer_faders_title: "LIVE LAYER FADERS (READ-ONLY TOPOLOGY)",
    on_air_lock_strip: "Topology Locked · Background Transcode & Node Previews Suspended · Exit Hotkey Inhibited · Pre-Flight ALL PASS",
    on_air_hit_target_badge: "HIT TARGET >= 48px",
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
        for step in s.splash_steps {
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
        for (name, kind) in s.browser_outputs {
            assert!(!name.trim().is_empty() && !kind.trim().is_empty(), "{tag}: out");
        }
        assert!(!s.on_air_tally.trim().is_empty(), "{tag}: on_air_tally");
        assert!(!s.take_big_btn.trim().is_empty(), "{tag}: take_big_btn");
        assert!(!s.blackout_big_btn.trim().is_empty(), "{tag}: blackout_big_btn");
        assert!(!s.freeze_big_btn.trim().is_empty(), "{tag}: freeze_big_btn");
        assert!(!s.on_air_lock_strip.trim().is_empty(), "{tag}: on_air_lock_strip");
    }

    #[test]
    fn default_locale_is_zh_cn_and_both_catalogs_are_complete_and_distinct() {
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

        // Distinct localization check across Splash, Authoring, and On-Air
        assert_ne!(zh.splash_init_label, en.splash_init_label);
        assert_ne!(zh.composition, en.composition);
        assert_ne!(zh.enter_on_air, en.enter_on_air);
        assert_ne!(zh.on_air_tally, en.on_air_tally);
        assert_ne!(zh.sample_audio_fft_short, en.sample_audio_fft_short);
        assert_ne!(zh.take_big_btn, en.take_big_btn);
    }
}
