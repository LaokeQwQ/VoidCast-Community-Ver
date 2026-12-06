//! Extensible Localization Catalog (`zh-CN` default, `en-US` secondary).
//!
//! All visible UI copy in `voidcast-studio` (Splash Screen, FOH Authoring Cockpit,
//! Pro DJ Link Booth Monitor, APC40 MIDI Surface, and On-Air Performance Console) is
//! sourced from [`Strings`] so zero hardcoded strings leak into `gpui_app.rs`.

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
            Self::ZhCn => "中/EN",
            Self::EnUs => "EN/中",
        }
    }
}

/// Complete compile-time-verified translation table for `voidcast-studio`.
#[derive(Debug, Clone, Copy)]
pub struct Strings {
    // App & Splash Screen
    pub app_name: &'static str,
    pub splash_title: &'static str,
    pub splash_version_badge: &'static str,
    pub splash_subtitle: &'static str,
    pub splash_spec_labels: [&'static str; 4],
    pub splash_spec_shaders: &'static str,
    pub splash_spec_pool: &'static str,
    pub splash_spec_failsafe: &'static str,
    pub splash_init_label: &'static str,
    pub splash_footer_text: &'static str,
    pub splash_skip: &'static str,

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
    pub midi_map_btn: &'static str,
    pub blackout_btn: &'static str,
    pub freeze_btn: &'static str,
    pub bypass_btn: &'static str,
    pub theme_dark: &'static str,
    pub theme_light: &'static str,
    pub mode_edit: &'static str,
    pub mode_live: &'static str,
    pub enter_on_air: &'static str,
    pub exit_on_air: &'static str,

    // Authoring Clip Matrix & 5-Layer Strip
    pub composition: &'static str,
    pub col_prefix: &'static str,
    pub starter_deck_name: &'static str,
    pub deck_2_name: &'static str,
    pub midi_bank_badge: &'static str,
    pub empty_slot_hint: &'static str,
    pub crossfader_label: &'static str,
    pub layer_names: [&'static str; 5],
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

    // 12 Built-in Procedural WGSL Shaders + 5 Effect Clips
    pub shader_names_short: [&'static str; 12],
    pub shader_names_full: [&'static str; 12],
    pub fx_clip_names: [&'static str; 5],
    pub builtin_badge: &'static str,
    pub fx_badge: &'static str,
    pub preview_badge: &'static str,

    // Unified Multi-Protocol Show Sync & DJ Booth Monitor
    pub sync_proto_names: [&'static str; 4],
    pub prolink_sync_btn: &'static str,
    pub prolink_auto_trig: &'static str,
    pub prolink_on_air_badge: &'static str,
    pub prolink_master_badge: &'static str,
    pub prolink_cue_badge: &'static str,
    pub prolink_sync_badge: &'static str,
    pub prolink_phrase_label: &'static str,
    pub link_peers_label: &'static str,
    pub smpte_lock_label: &'static str,

    // 8-Knob User MIDI Dashboard & MIDI Learn
    pub knobs_title: &'static str,
    pub knob_names: [&'static str; 8],
    pub midi_learn_waiting: &'static str,
    pub midi_learn_btn: &'static str,
    pub midi_clear_btn: &'static str,
    pub midi_status_footer: &'static str,

    // Piano Momentary Strobe / Flash Pads
    pub piano_pad_names: [&'static str; 4],

    // Bottom Dock: Monitors & VU
    pub output_monitor: &'static str,
    pub preview_monitor: &'static str,
    pub armed_badge: &'static str,
    pub blackout_active: &'static str,
    pub freeze_active: &'static str,
    pub trigger_btn: &'static str,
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
    pub fx_rgb_shift: &'static str,
    pub fx_stage_bloom: &'static str,
    pub fx_vignette: &'static str,
    pub fx_opacity_label: &'static str,
    pub fx_amount_label: &'static str,
    pub comp_master_canvas: &'static str,
    pub comp_master_opacity: &'static str,
    pub comp_vram_budget: &'static str,
    pub comp_tier0_pill: &'static str,
    pub comp_preflight_pill: &'static str,
    pub ng_pull_eval: &'static str,
    pub ng_lazy_skipped: &'static str,

    // Modulation Sources
    pub mod_none: &'static str,
    pub mod_fft: &'static str,
    pub mod_bpm: &'static str,
    pub mod_lfo: &'static str,
    pub mod_env: &'static str,

    // Bottom Dock: Clip Transport & Trigger Properties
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
    pub trig_props_title: &'static str,
    pub trig_style_label: &'static str,
    pub trig_style_normal: &'static str,
    pub trig_style_piano: &'static str,
    pub trig_snap_label: &'static str,
    pub trig_snap_1beat: &'static str,
    pub trig_snap_1bar: &'static str,
    pub trig_auto_label: &'static str,
    pub trig_auto_off: &'static str,
    pub trig_auto_next: &'static str,

    // Bottom Dock: Categorized Browser & Advanced Output
    pub tab_effects: &'static str,
    pub tab_sources: &'static str,
    pub tab_midi_map: &'static str,
    pub tab_outputs: &'static str,
    pub search_placeholder: &'static str,
    pub browser_mount_btn: &'static str,
    pub browser_cat_names: [&'static str; 4],
    pub browser_effects: [(&'static str, &'static str, u8, &'static str); 8],
    pub browser_sources: [(&'static str, &'static str, u8, &'static str); 12],
    pub adv_output_title: &'static str,
    pub adv_edge_blend: &'static str,
    pub adv_slice_offset_x: &'static str,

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
    pub cut_btn: &'static str,
    pub take_big_btn: &'static str,
    pub blackout_big_btn: &'static str,
    pub freeze_big_btn: &'static str,
    pub cue_stack_title: &'static str,
    pub cue_names: [&'static str; 6],
    pub live_bank_title: &'static str,
    pub vertical_mixer_title: &'static str,
    pub master_fader_short: &'static str,
    pub on_air_lock_strip: &'static str,
}

pub const ZH_CN: Strings = Strings {
    app_name: "VoidCast",
    splash_title: "VoidCast Studio",
    splash_version_badge: "0.1 · PRO ENGINE",
    splash_subtitle: "三层物理隔离 · 实时 GPU 舞台视觉合成引擎",
    splash_spec_labels: ["图形引擎", "着色器核", "热路径池", "防黑屏保底"],
    splash_spec_shaders: "wgpu 31 · 12 组 WGSL",
    splash_spec_pool: "64 KiB 堆外 · 0 B/f",
    splash_spec_failsafe: "Tier-0 末帧定格 500ms",
    splash_init_label: "正在预热 12 组内置 WGSL 舞台着色器与五轨合成管线...",
    splash_footer_text: "零 WebView 原生 GPU 渲染 · 点击或按 ESC 跳过",
    splash_skip: "跳过",

    menu_items: ["合成", "片段池", "图层", "片段", "输出", "映射", "视图"],
    menu_reset_comp: "重置默认五轨合成与片段池",
    menu_toggle_test_card: "切换广电校准测试卡",
    menu_eject_all: "清空全部图层输出",
    menu_toggle_lang: "切换语言 (中 / EN)",
    menu_toggle_theme: "切换主题 (暗黑 / 浅色)",
    menu_shortcuts: "快捷键一览",
    menu_enter_on_air: "进入演出模式 (On-Air)",
    menu_new_slice: "重置切片透视映射",
    menu_add_layer: "重置当前层变换参数",
    shortcuts_title: "现场控制快捷键",
    shortcuts_list: [
        ("Space", "渐变上屏 TAKE / 播放暂停"),
        ("B", "一键黑场 FTB"),
        ("F", "画面定格 FREEZE"),
        ("M", "开关 MIDI 硬件地址叠加层"),
        ("1 - 8", "触发场景列 C1..C8"),
        ("Shift + 拖动", "推子/旋钮 0.1× 精细微调"),
    ],
    close_label: "关闭",
    bpm_label: "BPM",
    bpm_tap: "拍速",
    bpm_resync: "对齐",
    midi_map_btn: "[M] MIDI 学习/映射",
    blackout_btn: "[B] 黑场",
    freeze_btn: "[F] 定格",
    bypass_btn: "[X] 跳过",
    theme_dark: "暗黑",
    theme_light: "浅色",
    mode_edit: "编排",
    mode_live: "演出",
    enter_on_air: "演出",
    exit_on_air: "退出演出",

    composition: "合成",
    col_prefix: "C",
    starter_deck_name: "Deck 1 · 主舞台",
    deck_2_name: "Deck 2 · 备用",
    midi_bank_badge: "自定义网格 · 5×8",
    empty_slot_hint: "+",
    crossfader_label: "A/B 交叉推子",
    layer_names: [
        "L1 主背景",
        "L2 几何叠加",
        "L3 音频律动",
        "L4 激光光束",
        "L5 全局特效",
    ],
    blend_alpha: "Alpha",
    blend_add: "相加",
    blend_screen: "滤色",
    blend_multiply: "正片叠底",
    blend_50add: "50叠加",
    blend_luma_key: "亮度抠像",
    auto_trans_label: "转场",
    persistent_badge: "常驻",

    ctx_trigger_live: "立即触发上屏",
    ctx_preview_only: "仅送入预监 PVW",
    ctx_clear_slot: "清空素材槽",
    ctx_toggle_persistent: "设为 / 取消常驻",

    shader_names_short: [
        "极坐标声场",
        "体积棱镜光阵",
        "色散数据波",
        "雷达脉冲扫频",
        "广电测试卡",
        "透视舞台网格",
        "黑曜石巨构",
        "液态铬流体",
        "超维隧道",
        "激光晶格",
        "棱镜焦散",
        "动力学金属带",
    ],
    shader_names_full: [
        "极坐标声场 · CHOP",
        "体积棱镜光阵 · WGSL",
        "色散数据波 · WGSL",
        "雷达脉冲扫频 · WGSL",
        "广电测试卡 · GEN",
        "透视舞台网格 · WGSL",
        "黑曜石巨构 · 3D SDF",
        "液态铬流体 · FBM",
        "超维隧道 · 3D SDF",
        "激光晶格 · 3D WGSL",
        "棱镜焦散 · WGSL",
        "动力学金属带 · 3D",
    ],
    fx_clip_names: [
        "六角万花筒 FX",
        "对称镜像 FX",
        "色散故障 FX",
        "节拍频闪 FX",
        "辉光过载 FX",
    ],
    builtin_badge: "WGSL",
    fx_badge: "FX",
    preview_badge: "PVW",

    sync_proto_names: ["Pro DJ Link", "StageLinQ", "Ableton Link", "SMPTE LTC"],
    prolink_sync_btn: "锁相主BPM",
    prolink_auto_trig: "曲目联动: 开",
    prolink_on_air_badge: "ON-AIR",
    prolink_master_badge: "MASTER",
    prolink_cue_badge: "CUE",
    prolink_sync_badge: "SYNC",
    prolink_phrase_label: "段落 PHRASE",
    link_peers_label: "3 个同步节点 · Quantum 4/4",
    smpte_lock_label: "30fps LTC 帧锁 · Art-Net / MTC",

    knobs_title: "用户映射旋钮组 · D1–D8 (MIDI Learn)",
    knob_names: [
        "D1 辉光",
        "D2 色散",
        "D3 饱和",
        "D4 万花筒",
        "D5 频闪",
        "D6 缩放",
        "D7 旋转",
        "D8 暗角",
    ],
    midi_learn_waiting: "等待 MIDI/OSC 输入... (点击任意控件学习)",
    midi_learn_btn: "学习",
    midi_clear_btn: "清除",
    midi_status_footer: "MIDI · 自定义映射 (已绑 42 项)",

    piano_pad_names: ["白闪 BLIND", "频闪 STROBE", "色散 GLITCH", "反色 INVERT"],

    output_monitor: "主输出 · PGM",
    preview_monitor: "预监 · PVW",
    armed_badge: "保底就绪",
    blackout_active: "黑场已激活",
    freeze_active: "末帧定格",
    trigger_btn: "上屏",
    test_card_badge: "测试卡",

    tab_layer: "图层",
    tab_composition: "合成",
    tab_node_graph: "节点图",
    video_transform: "画面变换",
    opacity_label: "不透明度",
    position_x_label: "水平位置 X",
    position_y_label: "垂直位置 Y",
    scale_label: "缩放比例",
    rotation_z_label: "Z 轴旋转",
    effects_stack_title: "WGSL 效果堆栈",
    fx_active_label: "开",
    fx_bypassed_label: "关",
    fx_chroma_grade: "色彩分级 Chroma",
    fx_rgb_shift: "色散偏移 RGB Shift",
    fx_stage_bloom: "舞台辉光 Bloom",
    fx_vignette: "舞台暗角 Vignette",
    fx_opacity_label: "混合度",
    fx_amount_label: "参数值",
    comp_master_canvas: "主合成画布",
    comp_master_opacity: "总输出推子 (M)",
    comp_vram_budget: "显存预算",
    comp_tier0_pill: "Tier-0 末帧保底 500ms",
    comp_preflight_pill: "预检全部通过",
    ng_pull_eval: "按需拉取求值已激活",
    ng_lazy_skipped: "空闲分支 0.00ms",

    mod_none: "—",
    mod_fft: "FFT",
    mod_bpm: "BPM",
    mod_lfo: "LFO",
    mod_env: "ENV",

    bpm_sync_pill: "节拍同步 · 16 拍",
    cue_label: "Cue 点",
    beat_loopr_label: "节拍切片",
    play_mode_loop: "循环",
    play_mode_bounce: "往返",
    play_mode_oneshot: "单次",
    play_mode_pause: "暂停",
    clip_speed_label: "倍速",
    clip_in_label: "入点 In",
    clip_out_label: "出点 Out",
    no_clip_selected: "点击素材标题预览",
    trig_props_title: "触发与联动属性",
    trig_style_label: "触发",
    trig_style_normal: "常规",
    trig_style_piano: "点按 Piano",
    trig_snap_label: "对齐",
    trig_snap_1beat: "1 拍",
    trig_snap_1bar: "1 小节",
    trig_auto_label: "导播",
    trig_auto_off: "关闭",
    trig_auto_next: "顺序下一轨",

    tab_effects: "特效",
    tab_sources: "内置源",
    tab_midi_map: "MIDI 映射",
    tab_outputs: "高级输出",
    search_placeholder: "筛选特效或 12 组 WGSL 视觉源...",
    browser_mount_btn: "挂载到当前层",
    browser_cat_names: ["光学与色彩", "失真与故障", "几何与镜像", "舞台光效"],
    browser_effects: [
        ("色彩分级 Chroma", "0.08ms", 0, "调整饱和度与电影级色调曲线"),
        ("色散偏移 RGB Shift", "0.11ms", 1, "三通道径向色散位移（支持 FFT 调制）"),
        ("舞台暗角 Vignette", "0.06ms", 0, "边缘渐晕收束聚焦主舞台视觉"),
        ("节拍频闪 Strobe", "0.05ms", 1, "严格锁相 BPM 的硬切频闪门"),
        ("舞台辉光 Bloom", "0.14ms", 0, "ACES 色调映射高光溢出辉光"),
        ("六角万花筒 Kaleido", "0.12ms", 2, "可调 6-12 瓣极坐标对称万花筒"),
        ("对称镜像 Mirror X", "0.04ms", 2, "双侧水平镜像对称舞台构图"),
        ("数字撕裂 Glitch", "0.09ms", 1, "扫描线相位撕裂与色相脉冲"),
    ],
    browser_sources: [
        ("极坐标声场", "0.18ms", 3, "CHOP 驱动 3D 极坐标声场频谱"),
        ("体积棱镜光阵", "0.24ms", 3, "Truss 桁架多束体积激光扫描"),
        ("色散数据波", "0.16ms", 1, "高对比赛博色散数据流波纹"),
        ("雷达脉冲扫频", "0.14ms", 3, "战术遥测同心圆扫描与冲击波"),
        ("广电测试卡", "0.04ms", 0, "EBU/SMPTE 高清广电校准测试卡"),
        ("透视舞台网格", "0.19ms", 2, "极简工业架构透视光柱网格"),
        ("黑曜石巨构", "0.42ms", 2, "3D SDF 光线步进悬浮黑曜石巨构"),
        ("液态铬流体", "0.38ms", 0, "多八度 FBM 域扭曲液态金属铬"),
        ("超维隧道", "0.44ms", 2, "3D 光线步进六角无限 LED 隧道"),
        ("激光晶格", "0.31ms", 3, "3D 体积交错激光晶格折射矩阵"),
        ("棱镜焦散", "0.29ms", 0, "玻璃棱镜次表面色散焦散波纹"),
        ("动力学金属带", "0.34ms", 2, "3D 扭曲雕塑金属带与音频律动"),
    ],
    adv_output_title: "切片映射与软边融合",
    adv_edge_blend: "软边融合",
    adv_slice_offset_x: "水平偏移 X",

    on_air_tally: "● ON-AIR · 演出锁定",
    on_air_lock_badge: "Tier-0 保底就绪 · GC=OFF",
    hotfix_overlay_btn: "应急映射微调",
    hotfix_banner_text: "应急映射微调已展开：确认解锁后可像素微调切片偏移（合成拓扑保持锁定）",
    hotfix_confirm_btn: "确认解锁",
    hotfix_confirmed_badge: "微调已解锁",
    hotfix_nudge_label: "切片微调",
    program_hero_label: "主输出 · PGM",
    preview_hero_label: "预监 · PVW",
    cut_btn: "硬切 · CUT",
    take_big_btn: "渐变上屏 · TAKE 500ms",
    blackout_big_btn: "黑场 · FTB",
    freeze_big_btn: "定格 · FREEZE",
    cue_stack_title: "场景队列 · CUE STACK",
    cue_names: [
        "01 黑曜石主秀",
        "02 液态铬流体",
        "03 超维激光阵",
        "04 棱镜焦散场",
        "05 暗场压台",
        "06 广电校准卡",
    ],
    live_bank_title: "视觉触发矩阵 · LIVE BANK",
    vertical_mixer_title: "通道推子台 · MIXER",
    master_fader_short: "主控",
    on_air_lock_strip: "演出拓扑已锁定 · 预检全部通过",
};

pub const EN_US: Strings = Strings {
    app_name: "VoidCast",
    splash_title: "VoidCast Studio",
    splash_version_badge: "0.1 · PRO ENGINE",
    splash_subtitle: "Three-Tier Physical Isolation · Real-Time GPU Stage Engine",
    splash_spec_labels: ["GPU ENGINE", "SHADERS", "HOT-PATH POOL", "FAILSAFE"],
    splash_spec_shaders: "wgpu 31 · 12 WGSL",
    splash_spec_pool: "64 KiB Off-Heap · 0 B/f",
    splash_spec_failsafe: "Tier-0 Freeze-Hold 500ms",
    splash_init_label: "Warming 12 built-in WGSL stage shaders & 5-layer compositor...",
    splash_footer_text: "Zero WebView Native GPU · Click or press ESC to skip",
    splash_skip: "SKIP",

    menu_items: ["Comp", "Deck", "Layer", "Clip", "Output", "MIDI", "View"],
    menu_reset_comp: "Reset 5-Layer Comp & Matrix",
    menu_toggle_test_card: "Toggle Broadcast Test Card",
    menu_eject_all: "Clear All Playing Layers",
    menu_toggle_lang: "Switch Language (中 / EN)",
    menu_toggle_theme: "Switch Theme (Dark / Light)",
    menu_shortcuts: "Keyboard Shortcuts",
    menu_enter_on_air: "Enter On-Air Console",
    menu_new_slice: "Reset 4-Corner Output Warp",
    menu_add_layer: "Reset Selected Layer Transform",
    shortcuts_title: "FOH Live Shortcuts",
    shortcuts_list: [
        ("Space", "TAKE 500ms / Play-Pause"),
        ("B", "Toggle FTB Blackout"),
        ("F", "Toggle Output Freeze"),
        ("M", "Toggle MIDI Address Overlay"),
        ("1 - 8", "Trigger Column C1..C8"),
        ("Shift + Drag", "0.1x Fine Fader/Knob Precision"),
    ],
    close_label: "Close",
    bpm_label: "BPM",
    bpm_tap: "TAP",
    bpm_resync: "SYNC",
    midi_map_btn: "[M] MIDI Learn",
    blackout_btn: "[B] Black",
    freeze_btn: "[F] Freeze",
    bypass_btn: "[X] Bypass",
    theme_dark: "Dark",
    theme_light: "Light",
    mode_edit: "Edit",
    mode_live: "Live",
    enter_on_air: "Live",
    exit_on_air: "Exit Live",

    composition: "COMP",
    col_prefix: "C",
    starter_deck_name: "Deck 1 · Main",
    deck_2_name: "Deck 2 · Spare",
    midi_bank_badge: "USER GRID · 5×8",
    empty_slot_hint: "+",
    crossfader_label: "A/B XFADER",
    layer_names: [
        "L1 Main BG",
        "L2 Geo Mix",
        "L3 Audio FFT",
        "L4 Beam FX",
        "L5 Global FX",
    ],
    blend_alpha: "Alpha",
    blend_add: "Add",
    blend_screen: "Screen",
    blend_multiply: "Multiply",
    blend_50add: "50 Add",
    blend_luma_key: "LumaKey",
    auto_trans_label: "Trans",
    persistent_badge: "PIN",

    ctx_trigger_live: "Trigger Live",
    ctx_preview_only: "Preview Only (Keep PGM)",
    ctx_clear_slot: "Clear Clip Slot",
    ctx_toggle_persistent: "Toggle Persistent Clip",

    shader_names_short: [
        "Polar Acoustic",
        "Prism Beams",
        "Chromatic Wave",
        "Lidar Pulse",
        "SMPTE Bars",
        "Stage Grid",
        "Obsidian SDF",
        "Liquid Chrome",
        "Hyper Tunnel",
        "Laser Lattice",
        "Caustic Glass",
        "Kinetic Ribbon",
    ],
    shader_names_full: [
        "Polar Acoustic · CHOP",
        "Prism Beams · WGSL",
        "Chromatic Wave · WGSL",
        "Lidar Pulse · WGSL",
        "SMPTE Bars · GEN",
        "Stage Grid · WGSL",
        "Obsidian Monolith · 3D",
        "Liquid Chrome · FBM",
        "Hyper Tunnel · 3D",
        "Laser Lattice · 3D",
        "Caustic Glass · WGSL",
        "Kinetic Ribbon · 3D",
    ],
    fx_clip_names: [
        "Hex Kaleido FX",
        "Mirror X FX",
        "RGB Glitch FX",
        "Beat Strobe FX",
        "Bloom Surge FX",
    ],
    builtin_badge: "WGSL",
    fx_badge: "FX",
    preview_badge: "PVW",

    sync_proto_names: ["Pro DJ Link", "StageLinQ", "Ableton Link", "SMPTE LTC"],
    prolink_sync_btn: "Lock Master",
    prolink_auto_trig: "Track Trig: ON",
    prolink_on_air_badge: "ON-AIR",
    prolink_master_badge: "MASTER",
    prolink_cue_badge: "CUE",
    prolink_sync_badge: "SYNC",
    prolink_phrase_label: "PHRASE",
    link_peers_label: "3 Peers · Quantum 4/4",
    smpte_lock_label: "30fps LTC Frame-Lock · Art-Net / MTC",

    knobs_title: "USER MAPPED KNOBS · D1–D8 (MIDI Learn)",
    knob_names: [
        "D1 Bloom",
        "D2 RGB",
        "D3 Chroma",
        "D4 Kaleid",
        "D5 Strobe",
        "D6 Zoom",
        "D7 Rotate",
        "D8 Vig",
    ],
    midi_learn_waiting: "Waiting for MIDI/OSC input... (click any control)",
    midi_learn_btn: "Learn",
    midi_clear_btn: "Clear",
    midi_status_footer: "MIDI · Custom User Map (42 bound)",

    piano_pad_names: ["BLIND", "STROBE", "GLITCH", "INVERT"],

    output_monitor: "PROGRAM · PGM",
    preview_monitor: "PREVIEW · PVW",
    armed_badge: "STANDBY",
    blackout_active: "BLACKOUT",
    freeze_active: "FROZEN",
    trigger_btn: "TAKE",
    test_card_badge: "TEST",

    tab_layer: "Layer",
    tab_composition: "Comp",
    tab_node_graph: "Nodes",
    video_transform: "TRANSFORM",
    opacity_label: "Opacity",
    position_x_label: "Pos X",
    position_y_label: "Pos Y",
    scale_label: "Scale",
    rotation_z_label: "Rot Z",
    effects_stack_title: "WGSL FX STACK",
    fx_active_label: "ON",
    fx_bypassed_label: "OFF",
    fx_chroma_grade: "Chroma Grade",
    fx_rgb_shift: "RGB Shift",
    fx_stage_bloom: "Stage Bloom",
    fx_vignette: "Vignette",
    fx_opacity_label: "Mix",
    fx_amount_label: "Amount",
    comp_master_canvas: "Master Canvas",
    comp_master_opacity: "Master Fader (M)",
    comp_vram_budget: "VRAM Budget",
    comp_tier0_pill: "Tier-0 Standby 500ms",
    comp_preflight_pill: "Pre-Flight PASS",
    ng_pull_eval: "PULL-BASED EVAL ACTIVE",
    ng_lazy_skipped: "Idle: 0.00ms",

    mod_none: "—",
    mod_fft: "FFT",
    mod_bpm: "BPM",
    mod_lfo: "LFO",
    mod_env: "ENV",

    bpm_sync_pill: "BPM Sync · 16 Beat",
    cue_label: "CUE",
    beat_loopr_label: "Loopr",
    play_mode_loop: "Loop",
    play_mode_bounce: "Bounce",
    play_mode_oneshot: "1-Shot",
    play_mode_pause: "Pause",
    clip_speed_label: "Speed",
    clip_in_label: "In",
    clip_out_label: "Out",
    no_clip_selected: "Click clip header to preview",
    trig_props_title: "TRIGGER PROPERTIES",
    trig_style_label: "Trigger",
    trig_style_normal: "Normal",
    trig_style_piano: "Piano",
    trig_snap_label: "Snap",
    trig_snap_1beat: "1 Beat",
    trig_snap_1bar: "1 Bar",
    trig_auto_label: "Auto",
    trig_auto_off: "Off",
    trig_auto_next: "Next Clip",

    tab_effects: "FX",
    tab_sources: "Sources",
    tab_midi_map: "MIDI Map",
    tab_outputs: "Output",
    search_placeholder: "Filter FX or 12 WGSL sources...",
    browser_mount_btn: "Mount to Layer",
    browser_cat_names: ["Optics & Color", "Glitch & Tear", "Geo & Mirror", "Stage Beams"],
    browser_effects: [
        ("Chroma Grade", "0.08ms", 0, "Filmic saturation & tonal curve"),
        ("RGB Shift", "0.11ms", 1, "Radial chromatic aberration (FFT-ready)"),
        ("Vignette", "0.06ms", 0, "Stage perimeter optical falloff"),
        ("Beat Strobe", "0.05ms", 1, "BPM phase-locked strobe shutter"),
        ("Stage Bloom", "0.14ms", 0, "ACES highlight radiance bloom"),
        ("Hex Kaleido", "0.12ms", 2, "6-to-12 fold radial mirror prism"),
        ("Mirror X", "0.04ms", 2, "Bilateral horizontal stage symmetry"),
        ("Glitch Tear", "0.09ms", 1, "Scanline phase tear & chroma pulse"),
    ],
    browser_sources: [
        ("Polar Acoustic", "0.18ms", 3, "CHOP-driven 3D polar audio spectrum"),
        ("Prism Beams", "0.24ms", 3, "Volumetric truss stage laser beams"),
        ("Chromatic Wave", "0.16ms", 1, "High-contrast cyber data ribbons"),
        ("Lidar Pulse", "0.14ms", 3, "Tactical radial radar telemetry sweep"),
        ("SMPTE Bars", "0.04ms", 0, "EBU/SMPTE HD calibration test card"),
        ("Stage Grid", "0.19ms", 2, "Brutalist architectural perspective grid"),
        ("Obsidian Monolith", "0.42ms", 2, "3D SDF raymarched floating monoliths"),
        ("Liquid Chrome", "0.38ms", 0, "Multi-octave FBM liquid dark chrome"),
        ("Hyper Tunnel", "0.44ms", 2, "3D raymarched infinite hex LED portal"),
        ("Laser Lattice", "0.31ms", 3, "3D volumetric intersecting laser cage"),
        ("Caustic Glass", "0.29ms", 0, "Subsurface prism dispersion caustics"),
        ("Kinetic Ribbon", "0.34ms", 2, "3D sculpted metallic Lissajous wave"),
    ],
    adv_output_title: "Slice Warp & Edge Blend",
    adv_edge_blend: "Edge Blend",
    adv_slice_offset_x: "Offset X",

    on_air_tally: "● ON-AIR · LOCKED",
    on_air_lock_badge: "Tier-0 Standby · GC=OFF",
    hotfix_overlay_btn: "Mapping Nudge",
    hotfix_banner_text: "Emergency Mapping Overlay: confirm unlock to pixel-nudge slice (topology locked)",
    hotfix_confirm_btn: "Unlock",
    hotfix_confirmed_badge: "UNLOCKED",
    hotfix_nudge_label: "Slice Nudge",
    program_hero_label: "PROGRAM · PGM",
    preview_hero_label: "PREVIEW · PVW",
    cut_btn: "CUT",
    take_big_btn: "TAKE · 500ms",
    blackout_big_btn: "FTB · BLACK",
    freeze_big_btn: "FREEZE",
    cue_stack_title: "CUE STACK",
    cue_names: [
        "01 Obsidian Show",
        "02 Liquid Chrome",
        "03 Hyper Laser",
        "04 Caustic Prism",
        "05 Dim Stage",
        "06 SMPTE Card",
    ],
    live_bank_title: "LIVE VISUAL MATRIX",
    vertical_mixer_title: "MIXER",
    master_fader_short: "MST",
    on_air_lock_strip: "Topology Locked · Pre-Flight ALL PASS",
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
        assert!(!s.splash_title.trim().is_empty(), "{tag}: splash_title");
        assert!(!s.splash_subtitle.trim().is_empty(), "{tag}: splash_subtitle");
        assert!(!s.splash_init_label.trim().is_empty(), "{tag}: splash_init_label");
        assert!(!s.splash_footer_text.trim().is_empty(), "{tag}: splash_footer_text");
        assert!(!s.splash_skip.trim().is_empty(), "{tag}: splash_skip");
        for m in s.menu_items {
            assert!(!m.trim().is_empty(), "{tag}: menu_item");
        }
        for l in s.layer_names {
            assert!(!l.trim().is_empty(), "{tag}: layer_name");
        }
        for sh in s.shader_names_short {
            assert!(!sh.trim().is_empty(), "{tag}: shader_names_short");
        }
        for sh in s.shader_names_full {
            assert!(!sh.trim().is_empty(), "{tag}: shader_names_full");
        }
        for k in s.knob_names {
            assert!(!k.trim().is_empty(), "{tag}: knob_names");
        }
        for sc in s.cue_names {
            assert!(!sc.trim().is_empty(), "{tag}: cue_names");
        }
        for (name, cost, _, desc) in s.browser_effects {
            assert!(!name.trim().is_empty() && !cost.trim().is_empty() && !desc.trim().is_empty(), "{tag}: fx");
        }
        for (name, cost, _, desc) in s.browser_sources {
            assert!(!name.trim().is_empty() && !cost.trim().is_empty() && !desc.trim().is_empty(), "{tag}: src");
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
            "{} {} {} {} {} {} {} {} {}",
            zh.menu_items.join(" "),
            zh.starter_deck_name,
            zh.armed_badge,
            zh.hotfix_overlay_btn,
            zh.cue_stack_title,
            zh.on_air_lock_strip,
            zh.comp_tier0_pill,
            zh.splash_spec_pool,
            zh.splash_init_label,
        );
        for banned in ["卡座", "已武装", "紧急热修层", "命中热区", "RTX 3050", "竞技场", "APC40"] {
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
        assert_ne!(zh.shader_names_short[0], en.shader_names_short[0]);
        assert_ne!(zh.take_big_btn, en.take_big_btn);
    }
}
