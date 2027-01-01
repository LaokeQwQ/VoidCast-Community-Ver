//! Honest, user-facing inventory of visual sources and audio analysis inputs.
//!
//! A catalog entry is a capability statement, not a mock device. `Available`
//! means a real path ships in this build, `Experimental` means the path exists
//! but has external or platform limits, and `NotIntegrated` means the UI must
//! not imply that selecting it can currently produce frames or audio features.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceMaturity {
    Available,
    Experimental,
    NotIntegrated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceGroup {
    File,
    Generator,
    Audio,
    Network,
    Capture,
    Desktop,
    Mobile,
    Document,
    Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceDirection {
    Input,
    Output,
}

#[derive(Debug, Clone, Copy)]
pub struct SourceCapability {
    pub id: &'static str,
    pub direction: SourceDirection,
    pub group: SourceGroup,
    pub name_zh: &'static str,
    pub name_en: &'static str,
    pub maturity: SourceMaturity,
    pub backend_zh: &'static str,
    pub backend_en: &'static str,
    pub detail_zh: &'static str,
    pub detail_en: &'static str,
    pub latency_zh: &'static str,
    pub latency_en: &'static str,
}

impl SourceCapability {
    pub fn name(self, english: bool) -> &'static str {
        if english {
            self.name_en
        } else {
            self.name_zh
        }
    }

    pub fn backend(self, english: bool) -> &'static str {
        if english {
            self.backend_en
        } else {
            self.backend_zh
        }
    }

    pub fn detail(self, english: bool) -> &'static str {
        if english {
            self.detail_en
        } else {
            self.detail_zh
        }
    }

    pub fn status(self, english: bool) -> &'static str {
        let labels = match self.maturity {
            SourceMaturity::Available => STATUS_AVAILABLE,
            SourceMaturity::Experimental => STATUS_EXPERIMENTAL,
            SourceMaturity::NotIntegrated => STATUS_UNAVAILABLE,
        };
        labels[usize::from(english)]
    }

    pub fn searchable_text(self, english: bool) -> String {
        format!(
            "{} {} {} {}",
            self.name(english),
            self.backend(english),
            self.detail(english),
            if english {
                self.latency_en
            } else {
                self.latency_zh
            }
        )
        .to_lowercase()
    }

    /// Search a protocol name with or without the trademark sign / spaces.
    /// Keep names of live devices out of this static inventory.
    pub fn matches_search(self, english: bool, query: &str) -> bool {
        if query.is_empty() || self.searchable_text(english).contains(query) {
            return true;
        }
        let aliases = source_aliases(self.id);
        if aliases.is_empty() {
            return false;
        }
        let compact = query.replace([' ', '®'], "");
        !compact.is_empty() && aliases.iter().any(|alias| alias.contains(&compact))
    }
}

const LOCAL_INPUT: SourceMaturity = if cfg!(all(windows, feature = "gpui-ui")) {
    SourceMaturity::Experimental
} else {
    SourceMaturity::NotIntegrated
};

// The helper can be absent or the runtime offline at run time. Neither
// condition changes whether the Studio build implements video I/O.
const NDI_IO: SourceMaturity = if cfg!(all(feature = "gpui-ui", target_pointer_width = "64")) {
    SourceMaturity::Experimental
} else {
    SourceMaturity::NotIntegrated
};

// These gates refer to the target, not the host running build.rs. The catalog
// cannot enable a backend that isn't actually present in this build.
const GUI_AVAILABLE: SourceMaturity = if cfg!(feature = "gpui-ui") {
    SourceMaturity::Available
} else {
    SourceMaturity::NotIntegrated
};

#[cfg(any(windows, target_os = "macos"))]
const GUI_EXPERIMENTAL: SourceMaturity = if cfg!(feature = "gpui-ui") {
    SourceMaturity::Experimental
} else {
    SourceMaturity::NotIntegrated
};

const fn audio_input(_id: &str, built_in: bool) -> SourceMaturity {
    if built_in {
        return LOCAL_INPUT;
    }
    SourceMaturity::NotIntegrated
}

include!(concat!(env!("OUT_DIR"), "/sources_catalog.rs"));

#[cfg(test)]
#[allow(dead_code)]
mod catalog_build {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/catalog/sources_build.rs"
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_exposes_only_the_matching_system_audio_labels() {
        let find = |id: &str| SOURCE_CAPABILITIES.iter().find(|source| source.id == id);
        assert_eq!(find("audio-wasapi").is_some(), cfg!(windows));
        assert_eq!(find("audio-coreaudio").is_some(), cfg!(target_os = "macos"));
        let tap = find("audio-output-analysis");
        assert_eq!(tap.is_some(), cfg!(any(windows, target_os = "macos")));
        if let Some(tap) = tap {
            for en in [false, true] {
                assert!(tap.backend(en).contains(if cfg!(windows) {
                    "WASAPI"
                } else {
                    "Core Audio Tap"
                }));
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for row in SOURCE_CAPABILITIES {
            assert!(ids.insert(row.id));
            for en in [false, true] {
                assert!(!row.name(en).is_empty() && !row.status(en).is_empty());
            }
        }
    }

    #[test]
    fn manual_sources_match_the_build_and_do_not_imply_caption_streaming() {
        let capability = |id: &str| SOURCE_CAPABILITIES.iter().find(|s| s.id == id).unwrap();
        let expected = [
            #[cfg(target_os = "macos")]
            ("audio-coreaudio", cfg!(feature = "gpui-ui")),
            ("audio-dshow", cfg!(all(windows, feature = "gpui-ui"))),
        ];
        for (id, compiled) in expected {
            let cap = capability(id);
            assert_eq!(cap.direction, SourceDirection::Input);
            assert_eq!(cap.group, SourceGroup::Audio);
            assert_eq!(cap.maturity != SourceMaturity::NotIntegrated, compiled);
        }
        let lyrics = capability("lyrics");
        assert_eq!(
            lyrics.maturity == SourceMaturity::Available,
            cfg!(feature = "gpui-ui")
        );
        assert_eq!(capability("text").maturity, SourceMaturity::NotIntegrated);
        for english in [false, true] {
            assert!(lyrics.searchable_text(english).contains("lrc"));
        }
    }

    #[test]
    fn local_outputs_do_not_imply_video_input() {
        let capability = |id: &str| SOURCE_CAPABILITIES.iter().find(|s| s.id == id).unwrap();
        for id in [
            "window-capture",
            "game-capture",
            "usb-capture",
            "powerpoint",
            "browser",
            "android-scrcpy",
        ] {
            let cap = capability(id);
            assert_eq!(cap.direction, SourceDirection::Input);
            assert_eq!(
                cap.maturity == SourceMaturity::Experimental,
                cfg!(all(windows, feature = "gpui-ui"))
            );
        }
        if cfg!(any(windows, target_os = "macos")) {
            let output = capability("spout-output");
            assert_eq!(output.direction, SourceDirection::Output);
            assert_eq!(output.maturity, SourceMaturity::Experimental);
            assert_eq!(capability("spout-receive").direction, SourceDirection::Input);
            let brand = if cfg!(target_os = "macos") { "Syphon" } else { "Spout" };
            for id in ["spout-output", "spout-receive"] {
                for english in [true, false] {
                    let row = capability(id);
                    assert!(row.name(english).starts_with(brand));
                    assert!(row.backend(english).contains(brand));
                    assert!(row.matches_search(english, &brand.to_lowercase()));
                }
            }
        } else {
            assert!(!SOURCE_CAPABILITIES.iter().any(|s| s.id.starts_with("spout-")));
        }
    }

    #[test]
    fn ndi_catalog_distinguishes_camera_preview_from_program_output() {
        let capability = |id: &str| SOURCE_CAPABILITIES.iter().find(|s| s.id == id).unwrap();
        let input = capability("ndi-receive");
        let output = capability("ndi-output");
        assert_eq!(input.direction, SourceDirection::Input);
        assert_eq!(output.direction, SourceDirection::Output);
        let expected = if cfg!(all(feature = "gpui-ui", target_pointer_width = "64")) {
            SourceMaturity::Experimental
        } else {
            SourceMaturity::NotIntegrated
        };
        for cap in [input, output] {
            assert_eq!(cap.group, SourceGroup::Network);
            assert_eq!(cap.maturity, expected);
            for english in [false, true] {
                let text = cap.searchable_text(english);
                assert!(text.contains("ndi") && text.contains("f8"));
            }
        }
        for (english, query) in [
            (true, "ndi input"),
            (false, "ndi® 接收"),
            (false, "ndi输入"),
        ] {
            assert!(input.matches_search(english, query));
            assert!(!output.matches_search(english, query));
        }
        assert!(!input.matches_search(true, "ndi output"));
        assert!(output.matches_search(false, "ndi 发送"));
        assert!(input.searchable_text(false).contains("预监"));
        assert!(input.searchable_text(true).contains("preview"));
        assert!(output.searchable_text(false).contains("voidcast program"));
        assert!(output.searchable_text(true).contains("voidcast program"));
    }
}
