//! Static workspace labels (`zh-CN` by default, `en-US` optional).
//!
//! Edit `catalog/<locale>/desk.json` for text and keep [`Strings`] as the
//! compile-time field and array-length contract. FX labels share the FX catalog.

/// Shared by the boot screen and the native task switcher.
pub const APP_NAME: &str = if cfg!(feature = "gpui-ui") {
    "VoidCast Community"
} else {
    "VoidCast Studio"
};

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
    pub splash_driver_unavailable: &'static str,
    pub splash_work_states: [&'static str; 4],
    pub splash_init_label: &'static str,
    pub splash_footer_text: &'static str,
    pub splash_skip: &'static str,

    // Top Bar, Menus & Transport
    pub menu_items: [&'static str; 7],
    pub menu_reset_comp: &'static str,
    pub menu_toggle_test_card: &'static str,
    pub menu_eject_all: &'static str,
    pub menu_toggle_lang: &'static str,
    pub menu_shortcuts: &'static str,
    pub menu_enter_on_air: &'static str,
    pub menu_new_slice: &'static str,
    pub menu_add_layer: &'static str,
    pub shortcuts_title: &'static str,
    pub shortcuts_list: [(&'static str, &'static str); 16],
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

    // Built-in visual generators + 5 effect clips
    pub shader_names_short: [&'static str; crate::workspace::SHADER_COUNT as usize],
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
    pub browser_effects: [(&'static str, &'static str, u8, &'static str); crate::fx::COUNT],
    /// Insertion IDs are array indices. The legacy orb keeps its title, not a source entry.
    pub browser_sources: [(&'static str, &'static str, u8, &'static str);
        crate::workspace::BEAT_DOT_SHADER as usize],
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

    // Resolume Arena 7 Industrial UI Additions
    pub col_headers: [&'static str; 10],
    pub tab_knobs: &'static str,
    pub tab_files: &'static str,
    pub tab_midi: &'static str,
    pub stage_out_idle: &'static str,
    pub stage_out_live: &'static str,
    pub open_stage_window: &'static str,
    pub on_air_lock_btn: &'static str,
    pub on_air_unlock_btn: &'static str,
    pub on_air_banner_full: &'static str,
    pub dj_strip_title: &'static str,
    pub dj_send_loopback: &'static str,
    pub dj_booth_toggle: &'static str,
    pub open_local_file: &'static str,
    pub clip_section_transport: &'static str,
    pub clip_section_video: &'static str,
    pub clip_fit_label: &'static str,
    pub clip_fit_modes: [&'static str; 3],
    pub layer_section_dashboard: &'static str,
    pub layer_section_transform: &'static str,
    pub layer_section_fx: &'static str,
    pub comp_width_label: &'static str,
    pub comp_height_label: &'static str,
    pub midi_in_ports_label: &'static str,
    pub midi_out_ports_label: &'static str,
    pub midi_no_ports: &'static str,
    pub midi_live_log_label: &'static str,
    pub midi_waiting_badge: &'static str,
    pub adv_warp_enable: &'static str,
    pub adv_warp_reset: &'static str,
    pub adv_edge_left: &'static str,
    pub adv_edge_right: &'static str,
    pub adv_edge_top: &'static str,
    pub adv_edge_bottom: &'static str,
    pub adv_targets_label: &'static str,
    pub adv_window_btn: &'static str,
    pub file_up_btn: &'static str,
    pub file_refresh_btn: &'static str,
    pub file_empty_hint: &'static str,
    pub blend_mode_label: &'static str,
    pub file_samples_btn: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/desk_catalog.rs"));

// Exercise the build-time validators under the normal Studio test target.
#[cfg(test)]
#[allow(dead_code)]
mod desk_catalog {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/catalog/desk_build.rs"));
}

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
            s.splash_driver_unavailable,
            s.splash_init_label,
            s.splash_footer_text,
            s.splash_skip,
            s.menu_reset_comp,
            s.menu_toggle_test_card,
            s.menu_eject_all,
            s.menu_toggle_lang,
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
            s.tab_knobs,
            s.tab_files,
            s.tab_midi,
            s.stage_out_idle,
            s.stage_out_live,
            s.open_stage_window,
            s.on_air_lock_btn,
            s.on_air_unlock_btn,
            s.on_air_banner_full,
            s.dj_strip_title,
            s.dj_send_loopback,
            s.dj_booth_toggle,
            s.open_local_file,
            s.clip_section_transport,
            s.clip_section_video,
            s.clip_fit_label,
            s.layer_section_dashboard,
            s.layer_section_transform,
            s.layer_section_fx,
            s.comp_width_label,
            s.comp_height_label,
            s.midi_in_ports_label,
            s.midi_out_ports_label,
            s.midi_no_ports,
            s.midi_live_log_label,
            s.midi_waiting_badge,
            s.adv_warp_enable,
            s.adv_warp_reset,
            s.adv_edge_left,
            s.adv_edge_right,
            s.adv_edge_top,
            s.adv_edge_bottom,
            s.adv_targets_label,
            s.adv_window_btn,
            s.file_up_btn,
            s.file_refresh_btn,
            s.file_empty_hint,
            s.blend_mode_label,
            s.file_samples_btn,
        ]);
        out.extend(s.col_headers);
        out.extend(s.clip_fit_modes);
        out.extend(s.splash_spec_labels);
        out.extend(s.splash_work_states);
        out.extend(s.menu_items);
        out.extend(s.layer_names);
        out.extend(s.shader_names_short);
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
    fn legacy_orb_has_a_clip_title_but_no_source_entry() {
        let legacy = usize::from(crate::workspace::BEAT_DOT_SHADER);
        for (locale, label) in [(Locale::ZhCn, "旧版光球"), (Locale::EnUs, "Legacy Orb")] {
            let s = strings(locale);
            assert_eq!(s.shader_names_short[legacy], label);
            assert_eq!(s.browser_sources.len(), legacy);
            assert!(s.browser_sources.iter().all(|source| source.0 != label));
        }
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
            "STUDIO ENGINE",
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
