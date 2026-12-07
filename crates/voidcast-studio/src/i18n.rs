//! Extensible Localization Catalog (`zh-CN` default, `en-US` secondary).
//!
//! All visible UI copy in `voidcast-studio` (Splash Screen, FOH Authoring Cockpit,
//! Pro DJ Link / StageLinQ Booth Monitor, MIDI Surface, and On-Air Performance Console)
//! is sourced from [`Strings`] with authentic commercial VJ / broadcast terminology.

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
    pub splash_spec_labels: [&'static str; 3],
    pub splash_spec_sync: &'static str,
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

    // Authoring Clip Matrix & 4-Layer Strip
    pub composition: &'static str,
    pub col_prefix: &'static str,
    pub starter_deck_name: &'static str,
    pub deck_2_name: &'static str,
    pub midi_bank_badge: &'static str,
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

    // 12 Built-in Visual Generators + 5 Effect Clips
    pub shader_names_short: [&'static str; 12],
    pub shader_names_full: [&'static str; 12],
    pub shader_beat_tags: [&'static str; 12],
    pub fx_clip_names: [&'static str; 5],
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
    pub link_banner_title: &'static str,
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
    pub comp_failsafe_pill: &'static str,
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
    pub status_output_ready: &'static str,
}

pub const ZH_CN: Strings = Strings {
    app_name: "VoidCast",
    splash_title: "VoidCast Studio",
    splash_version_badge: "Version 1.0",
    splash_subtitle: "实时舞台视觉与演出播控系统",
    splash_spec_labels: ["图形设备", "同步协议", "输出保护"],
    splash_spec_sync: "Pro DJ Link · StageLinQ · Link · SMPTE",
    splash_spec_failsafe: "末帧定格 500ms 就绪",
    splash_init_label: "正在初始化图形管线与演出引擎...",
    splash_footer_text: "点击或按 ESC 进入工作区",
    splash_skip: "进入工作区",

    menu_items: ["合成", "片段池", "图层", "片段", "输出", "映射", "视图"],
    menu_reset_comp: "重置默认合成与片段池",
    menu_toggle_test_card: "切换广电基准测试卡",
    menu_eject_all: "清空全部图层输出",
    menu_toggle_lang: "切换语言 (中 / EN)",
    menu_toggle_theme: "切换主题 (暗黑 / 浅色)",
    menu_shortcuts: "快捷键一览",
    menu_enter_on_air: "进入演出模式 (On-Air)",
    menu_new_slice: "重置切片透视映射",
    menu_add_layer: "重置当前层变换参数",
    shortcuts_title: "现场播控快捷键",
    shortcuts_list: [
        ("Space", "渐变上屏 TAKE / 播放暂停"),
        ("B", "一键黑场 FTB"),
        ("F", "画面定格 FREEZE"),
        ("M", "开关 MIDI 映射叠加层"),
        ("1 - 8", "触发场景列 C1..C8"),
        ("Shift + 拖动", "推子/旋钮 0.1× 精细微调"),
    ],
    close_label: "关闭",
    bpm_label: "BPM",
    bpm_tap: "拍速",
    bpm_resync: "对齐",
    midi_map_btn: "[M] MIDI 映射",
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
    midi_bank_badge: "4×8 矩阵",
    empty_slot_hint: "+",
    crossfader_label: "A/B 交叉推子",
    layer_names: [
        "L1 主背景",
        "L2 几何律动",
        "L3 空间光束",
        "L4 全局特效",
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
        "谐波声场",
        "体积光束",
        "色散波纹",
        "雷达扫频",
        "广电基准",
        "建筑网格",
        "黑曜石光柱",
        "液态水银",
        "八角隧道",
        "激光晶格",
        "晶体折射",
        "动力学丝带",
    ],
    shader_names_full: [
        "谐波声场 · 4拍",
        "体积光束 · 8拍",
        "色散波纹 · 4拍",
        "雷达扫频 · 4拍",
        "广电基准 · 测试卡",
        "建筑网格 · 8拍",
        "黑曜石光柱 · 8拍",
        "液态水银 · 8拍",
        "八角隧道 · 8拍",
        "激光晶格 · 4拍",
        "晶体折射 · 8拍",
        "动力学丝带 · 8拍",
    ],
    shader_beat_tags: [
        "4拍", "8拍", "4拍", "4拍", "基准", "8拍", "8拍", "8拍", "8拍", "4拍", "8拍", "8拍",
    ],
    fx_clip_names: [
        "六角万花筒",
        "水平镜像",
        "RGB 色散",
        "节拍频闪",
        "光学辉光",
    ],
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
    link_banner_title: "Ableton Link · 网络节拍同步",
    smpte_lock_label: "30fps LTC 帧锁 · Art-Net / MTC",

    knobs_title: "旋钮控制器 · D1–D8",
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
    midi_learn_waiting: "点击学习后，轻触任意控制器或控件完成映射",
    midi_learn_btn: "学习",
    midi_clear_btn: "清除",
    midi_status_footer: "MIDI 自定义映射 (42)",

    piano_pad_names: ["白闪 BLIND", "频闪 STROBE", "色散 GLITCH", "反色 INVERT"],

    output_monitor: "主输出 · PROGRAM",
    preview_monitor: "预监 · PREVIEW",
    armed_badge: "输出保护就绪",
    blackout_active: "黑场已激活",
    freeze_active: "末帧定格",
    trigger_btn: "上屏",
    test_card_badge: "基准卡",

    tab_layer: "图层",
    tab_composition: "合成",
    tab_node_graph: "信号流",
    video_transform: "画面变换",
    opacity_label: "不透明度",
    position_x_label: "水平位置 X",
    position_y_label: "垂直位置 Y",
    scale_label: "缩放比例",
    rotation_z_label: "Z 轴旋转",
    effects_stack_title: "光学效果链",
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
    comp_vram_budget: "显存占用",
    comp_failsafe_pill: "末帧定格 500ms 就绪",
    comp_preflight_pill: "预检全部通过",
    ng_pull_eval: "信号流管线已就绪",
    ng_lazy_skipped: "低负载空闲旁路",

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
    tab_sources: "视觉源",
    tab_midi_map: "MIDI 映射",
    tab_outputs: "高级输出",
    search_placeholder: "筛选视觉素材与光学特效...",
    browser_mount_btn: "挂载到当前层",
    browser_cat_names: ["光学与色彩", "失真与故障", "几何与镜像", "舞台光效"],
    browser_effects: [
        ("色彩分级 Chroma", "光学", 0, "调整饱和度与电影级色调曲线"),
        ("色散偏移 RGB Shift", "色散", 1, "三通道径向色散位移（支持音频调制）"),
        ("舞台暗角 Vignette", "暗角", 0, "边缘渐晕收束聚焦主舞台视觉"),
        ("节拍频闪 Strobe", "频闪", 1, "严格锁相 BPM 的硬切频闪门"),
        ("舞台辉光 Bloom", "辉光", 0, "电影级高光溢出光学辉光"),
        ("六角万花筒 Kaleido", "几何", 2, "可调 6-12 瓣极坐标对称万花筒"),
        ("水平镜像 Mirror X", "镜像", 2, "双侧水平镜像对称舞台构图"),
        ("数字撕裂 Glitch", "故障", 1, "扫描线相位撕裂与色相脉冲"),
    ],
    browser_sources: [
        ("谐波声场", "4拍", 3, "音频驱动极坐标立体声场频谱"),
        ("体积光束", "8拍", 3, "桁架多束体积光束舞台扫描"),
        ("色散波纹", "4拍", 1, "高对比数字色散动态波纹"),
        ("雷达扫频", "4拍", 3, "同心圆战术雷达扫频与脉冲"),
        ("广电基准", "基准", 0, "EBU / SMPTE 高清广电校准测试卡"),
        ("建筑网格", "8拍", 2, "极简工业架构透视光柱网格"),
        ("黑曜石光柱", "8拍", 2, "悬浮黑曜石巨构建筑光柱空间"),
        ("液态水银", "8拍", 0, "丝滑高反光液态金属水银流体"),
        ("八角隧道", "8拍", 2, "八角几何无限纵深霓虹光廊"),
        ("激光晶格", "4拍", 3, "三维空间交错激光晶格阵列"),
        ("晶体折射", "8拍", 0, "玻璃棱镜次表面色散焦散光影"),
        ("动力学丝带", "8拍", 2, "雕塑感金属动力学空间丝带"),
    ],
    adv_output_title: "切片映射与软边融合",
    adv_edge_blend: "软边融合",
    adv_slice_offset_x: "水平偏移 X",

    on_air_tally: "● ON-AIR · 演出锁定",
    on_air_lock_badge: "输出保护就绪",
    hotfix_overlay_btn: "应急映射微调",
    hotfix_banner_text: "应急映射微调已展开：确认解锁后可像素微调切片偏移（合成拓扑保持锁定）",
    hotfix_confirm_btn: "确认解锁",
    hotfix_confirmed_badge: "微调已解锁",
    hotfix_nudge_label: "切片微调",
    program_hero_label: "主输出 · PROGRAM",
    preview_hero_label: "预监 · PREVIEW",
    cut_btn: "硬切 · CUT",
    take_big_btn: "渐变上屏 · TAKE 500ms",
    blackout_big_btn: "黑场 · FTB",
    freeze_big_btn: "定格 · FREEZE",
    cue_stack_title: "场景队列 · CUE STACK",
    cue_names: [
        "01 黑曜石光柱",
        "02 液态水银",
        "03 八角隧道",
        "04 建筑网格",
        "05 体积光束",
        "06 广电基准",
    ],
    live_bank_title: "视觉触发矩阵 · LIVE BANK",
    vertical_mixer_title: "通道推子台 · MIXER",
    master_fader_short: "主控",
    on_air_lock_strip: "演出拓扑已锁定 · 预检全部通过",
    status_output_ready: "输出保护就绪",
};

pub const EN_US: Strings = Strings {
    app_name: "VoidCast",
    splash_title: "VoidCast Studio",
    splash_version_badge: "Version 1.0",
    splash_subtitle: "Real-Time Stage Visuals & Broadcast Control",
    splash_spec_labels: ["GRAPHICS", "SHOW SYNC", "FAILSAFE"],
    splash_spec_sync: "Pro DJ Link · StageLinQ · Link · SMPTE",
    splash_spec_failsafe: "Freeze-Hold 500ms Ready",
    splash_init_label: "Initializing graphics pipeline & show engine...",
    splash_footer_text: "Click or press ESC to enter workspace",
    splash_skip: "Enter Studio",

    menu_items: ["Comp", "Deck", "Layer", "Clip", "Output", "MIDI", "View"],
    menu_reset_comp: "Reset Comp & Clip Matrix",
    menu_toggle_test_card: "Toggle Broadcast Test Bars",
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
    midi_map_btn: "[M] MIDI Map",
    blackout_btn: "[B] FTB",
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
    midi_bank_badge: "4×8 MATRIX",
    empty_slot_hint: "+",
    crossfader_label: "A/B XFADER",
    layer_names: [
        "L1 Main BG",
        "L2 Geometry",
        "L3 Beams",
        "L4 Global FX",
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
        "Harmonic Field",
        "Volumetric Beams",
        "Chromatic Ripple",
        "Radar Sweep",
        "Broadcast Bars",
        "Architectural Grid",
        "Obsidian Pillars",
        "Liquid Mercury",
        "Octagon Tunnel",
        "Laser Lattice",
        "Crystal Refraction",
        "Kinetic Ribbon",
    ],
    shader_names_full: [
        "Harmonic Field · 4 Bars",
        "Volumetric Beams · 8 Bars",
        "Chromatic Ripple · 4 Bars",
        "Radar Sweep · 4 Bars",
        "Broadcast Bars · Calibration",
        "Architectural Grid · 8 Bars",
        "Obsidian Pillars · 8 Bars",
        "Liquid Mercury · 8 Bars",
        "Octagon Tunnel · 8 Bars",
        "Laser Lattice · 4 Bars",
        "Crystal Refraction · 8 Bars",
        "Kinetic Ribbon · 8 Bars",
    ],
    shader_beat_tags: [
        "4B", "8B", "4B", "4B", "CAL", "8B", "8B", "8B", "8B", "4B", "8B", "8B",
    ],
    fx_clip_names: [
        "Hex Kaleidoscope",
        "Horizontal Mirror",
        "RGB Dispersion",
        "Beat Strobe",
        "Optical Bloom",
    ],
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
    link_banner_title: "Ableton Link · Network Beat Sync",
    smpte_lock_label: "30fps LTC Frame-Lock · Art-Net / MTC",

    knobs_title: "ROTARY ENCODERS · D1–D8",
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
    midi_learn_waiting: "Click Learn, then touch any control or hardware dial",
    midi_learn_btn: "Learn",
    midi_clear_btn: "Clear",
    midi_status_footer: "MIDI Custom Map (42)",

    piano_pad_names: ["BLIND", "STROBE", "GLITCH", "INVERT"],

    output_monitor: "PROGRAM · PGM",
    preview_monitor: "PREVIEW · PVW",
    armed_badge: "PROTECTED",
    blackout_active: "BLACKOUT",
    freeze_active: "FROZEN",
    trigger_btn: "TAKE",
    test_card_badge: "BARS",

    tab_layer: "Layer",
    tab_composition: "Comp",
    tab_node_graph: "Signal",
    video_transform: "TRANSFORM",
    opacity_label: "Opacity",
    position_x_label: "Pos X",
    position_y_label: "Pos Y",
    scale_label: "Scale",
    rotation_z_label: "Rot Z",
    effects_stack_title: "OPTICAL FX STACK",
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
    comp_failsafe_pill: "Freeze-Hold 500ms Ready",
    comp_preflight_pill: "Pre-Flight PASS",
    ng_pull_eval: "SIGNAL PIPELINE ACTIVE",
    ng_lazy_skipped: "Idle Branch Bypass",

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
    no_clip_selected: "Click clip title to preview",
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
    search_placeholder: "Filter visual sources & optical FX...",
    browser_mount_btn: "Mount to Layer",
    browser_cat_names: ["Optics & Color", "Glitch & Tear", "Geo & Mirror", "Stage Beams"],
    browser_effects: [
        ("Chroma Grade", "Optics", 0, "Filmic saturation & tonal curve"),
        ("RGB Shift", "Dispersion", 1, "Radial chromatic aberration (audio-ready)"),
        ("Vignette", "Optics", 0, "Stage perimeter optical falloff"),
        ("Beat Strobe", "Strobe", 1, "BPM phase-locked strobe shutter"),
        ("Stage Bloom", "Bloom", 0, "Cinematic highlight radiance bloom"),
        ("Hex Kaleido", "Geometry", 2, "6-to-12 fold radial mirror prism"),
        ("Mirror X", "Mirror", 2, "Bilateral horizontal stage symmetry"),
        ("Glitch Tear", "Glitch", 1, "Scanline phase tear & chroma pulse"),
    ],
    browser_sources: [
        ("Harmonic Field", "4B", 3, "Audio-reactive polar harmonic spectrum"),
        ("Volumetric Beams", "8B", 3, "Volumetric truss stage light beams"),
        ("Chromatic Ripple", "4B", 1, "High-contrast optical dispersion waves"),
        ("Radar Sweep", "4B", 3, "Tactical radial telemetry sweep"),
        ("Broadcast Bars", "CAL", 0, "EBU/SMPTE HD calibration test card"),
        ("Architectural Grid", "8B", 2, "Minimalist architectural perspective grid"),
        ("Obsidian Pillars", "8B", 2, "Floating obsidian architectural monoliths"),
        ("Liquid Mercury", "8B", 0, "High-gloss liquid chrome surface"),
        ("Octagon Tunnel", "8B", 2, "Infinite octagonal portal geometry"),
        ("Laser Lattice", "4B", 3, "Volumetric intersecting laser lattice"),
        ("Crystal Refraction", "8B", 0, "Subsurface prism dispersion caustics"),
        ("Kinetic Ribbon", "8B", 2, "Sculpted metallic kinetic wave"),
    ],
    adv_output_title: "Slice Warp & Edge Blend",
    adv_edge_blend: "Edge Blend",
    adv_slice_offset_x: "Offset X",

    on_air_tally: "● ON-AIR · LOCKED",
    on_air_lock_badge: "Failsafe Ready",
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
        "01 Obsidian Pillars",
        "02 Liquid Mercury",
        "03 Octagon Tunnel",
        "04 Architectural Grid",
        "05 Volumetric Beams",
        "06 Broadcast Bars",
    ],
    live_bank_title: "LIVE VISUAL MATRIX",
    vertical_mixer_title: "MIXER",
    master_fader_short: "MST",
    on_air_lock_strip: "Topology Locked · Pre-Flight ALL PASS",
    status_output_ready: "Failsafe Ready",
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

    fn collect_all_strings(s: &Strings) -> String {
        let mut out = Vec::new();
        out.extend([
            s.app_name,
            s.splash_title,
            s.splash_version_badge,
            s.splash_subtitle,
            s.splash_spec_sync,
            s.splash_spec_failsafe,
            s.splash_init_label,
            s.splash_footer_text,
            s.splash_skip,
            s.menu_reset_comp,
            s.menu_toggle_test_card,
            s.menu_eject_all,
            s.menu_toggle_lang,
            s.menu_toggle_theme,
            s.menu_shortcuts,
            s.menu_enter_on_air,
            s.menu_new_slice,
            s.menu_add_layer,
            s.shortcuts_title,
            s.close_label,
            s.bpm_label,
            s.bpm_tap,
            s.bpm_resync,
            s.midi_map_btn,
            s.blackout_btn,
            s.freeze_btn,
            s.bypass_btn,
            s.theme_dark,
            s.theme_light,
            s.mode_edit,
            s.mode_live,
            s.enter_on_air,
            s.exit_on_air,
            s.composition,
            s.col_prefix,
            s.starter_deck_name,
            s.deck_2_name,
            s.midi_bank_badge,
            s.empty_slot_hint,
            s.crossfader_label,
            s.blend_alpha,
            s.blend_add,
            s.blend_screen,
            s.blend_multiply,
            s.blend_50add,
            s.blend_luma_key,
            s.auto_trans_label,
            s.persistent_badge,
            s.ctx_trigger_live,
            s.ctx_preview_only,
            s.ctx_clear_slot,
            s.ctx_toggle_persistent,
            s.fx_badge,
            s.preview_badge,
            s.prolink_sync_btn,
            s.prolink_auto_trig,
            s.prolink_on_air_badge,
            s.prolink_master_badge,
            s.prolink_cue_badge,
            s.prolink_sync_badge,
            s.prolink_phrase_label,
            s.link_peers_label,
            s.link_banner_title,
            s.smpte_lock_label,
            s.knobs_title,
            s.midi_learn_waiting,
            s.midi_learn_btn,
            s.midi_clear_btn,
            s.midi_status_footer,
            s.output_monitor,
            s.preview_monitor,
            s.armed_badge,
            s.blackout_active,
            s.freeze_active,
            s.trigger_btn,
            s.test_card_badge,
            s.tab_layer,
            s.tab_composition,
            s.tab_node_graph,
            s.video_transform,
            s.opacity_label,
            s.position_x_label,
            s.position_y_label,
            s.scale_label,
            s.rotation_z_label,
            s.effects_stack_title,
            s.fx_active_label,
            s.fx_bypassed_label,
            s.fx_chroma_grade,
            s.fx_rgb_shift,
            s.fx_stage_bloom,
            s.fx_vignette,
            s.fx_opacity_label,
            s.fx_amount_label,
            s.comp_master_canvas,
            s.comp_master_opacity,
            s.comp_vram_budget,
            s.comp_failsafe_pill,
            s.comp_preflight_pill,
            s.ng_pull_eval,
            s.ng_lazy_skipped,
            s.mod_none,
            s.mod_fft,
            s.mod_bpm,
            s.mod_lfo,
            s.mod_env,
            s.bpm_sync_pill,
            s.cue_label,
            s.beat_loopr_label,
            s.play_mode_loop,
            s.play_mode_bounce,
            s.play_mode_oneshot,
            s.play_mode_pause,
            s.clip_speed_label,
            s.clip_in_label,
            s.clip_out_label,
            s.no_clip_selected,
            s.trig_props_title,
            s.trig_style_label,
            s.trig_style_normal,
            s.trig_style_piano,
            s.trig_snap_label,
            s.trig_snap_1beat,
            s.trig_snap_1bar,
            s.trig_auto_label,
            s.trig_auto_off,
            s.trig_auto_next,
            s.tab_effects,
            s.tab_sources,
            s.tab_midi_map,
            s.tab_outputs,
            s.search_placeholder,
            s.browser_mount_btn,
            s.adv_output_title,
            s.adv_edge_blend,
            s.adv_slice_offset_x,
            s.on_air_tally,
            s.on_air_lock_badge,
            s.hotfix_overlay_btn,
            s.hotfix_banner_text,
            s.hotfix_confirm_btn,
            s.hotfix_confirmed_badge,
            s.hotfix_nudge_label,
            s.program_hero_label,
            s.preview_hero_label,
            s.cut_btn,
            s.take_big_btn,
            s.blackout_big_btn,
            s.freeze_big_btn,
            s.cue_stack_title,
            s.live_bank_title,
            s.vertical_mixer_title,
            s.master_fader_short,
            s.on_air_lock_strip,
            s.status_output_ready,
        ]);
        out.extend(s.splash_spec_labels);
        out.extend(s.menu_items);
        out.extend(s.layer_names);
        out.extend(s.shader_names_short);
        out.extend(s.shader_names_full);
        out.extend(s.shader_beat_tags);
        out.extend(s.fx_clip_names);
        out.extend(s.sync_proto_names);
        out.extend(s.knob_names);
        out.extend(s.piano_pad_names);
        out.extend(s.browser_cat_names);
        out.extend(s.cue_names);
        for (k, d) in s.shortcuts_list {
            out.push(k);
            out.push(d);
        }
        for (n, c, _, d) in s.browser_effects {
            out.push(n);
            out.push(c);
            out.push(d);
        }
        for (n, c, _, d) in s.browser_sources {
            out.push(n);
            out.push(c);
            out.push(d);
        }
        out.join("\n")
    }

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

        // Distinct localization check across Splash, Authoring, and On-Air
        assert_ne!(zh.splash_init_label, en.splash_init_label);
        assert_ne!(zh.composition, en.composition);
        assert_ne!(zh.enter_on_air, en.enter_on_air);
        assert_ne!(zh.on_air_tally, en.on_air_tally);
        assert_ne!(zh.shader_names_short[0], en.shader_names_short[0]);
        assert_ne!(zh.take_big_btn, en.take_big_btn);
    }

    #[test]
    fn no_internal_engineering_jargon_in_ui_copy() {
        let banned = [
            "0 B/f",
            "GC=OFF",
            "零 WebView",
            "Zero WebView",
            "wgpu 31",
            "12 组 WGSL",
            "12 WGSL",
            "3D SDF",
            "FBM",
            "CHOP",
            "WGSL",
            "GEN",
            "Tier-0",
            "64 KiB",
            "0.08ms",
            "PRO ENGINE",
            "竞技场",
            "APC40",
            "卡座",
            "已武装",
            "紧急热修层",
            "命中热区",
            "R12 ISOLATED",
        ];
        for (label, corpus) in [
            ("ZH_CN", collect_all_strings(strings(Locale::ZhCn))),
            ("EN_US", collect_all_strings(strings(Locale::EnUs))),
        ] {
            for term in banned {
                assert!(
                    !corpus.contains(term),
                    "{label} must not contain banned engineering jargon '{term}'"
                );
            }
        }
    }
}
