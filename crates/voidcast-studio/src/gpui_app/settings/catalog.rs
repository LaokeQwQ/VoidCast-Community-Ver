//! The same ordered rows drive rendering and search. A hit never refers to
//! an ephemeral text input, device address, connection name or credential.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Language,
    Theme,
    Accent,
    Hardware,
    Layout,
    Panels,
    Guide,
    Text,
    Narrow,
    Hover,
    Quality,
    Program,
    Motion,
    Reactions,
    Local,
    Version,
    Attribution,
}

impl Page {
    pub(super) fn rows(self) -> &'static [Row] {
        use Row::*;
        match self {
            Self::General => &[Language, Theme, Accent, Hardware, Layout, Panels, Guide],
            Self::Picture => &[Text, Narrow, Hover, Quality, Program],
            Self::Domo => &[
                Motion,
                Reactions,
            ],
            Self::Account => &[Local, Version, Attribution],
            _ => &[],
        }
    }
}

impl Row {
    pub(super) fn page(self) -> Page {
        match self {
            Self::Language
            | Self::Theme
            | Self::Accent
            | Self::Hardware
            | Self::Layout
            | Self::Panels
            | Self::Guide => Page::General,
            Self::Text | Self::Narrow | Self::Hover | Self::Quality | Self::Program => Page::Picture,
            Self::Motion | Self::Reactions => Page::Domo,
            Self::Local | Self::Version | Self::Attribution => Page::Account,
        }
    }

    pub(super) fn title(self, locale: Locale) -> &'static str {
        let (zh, en) = match self {
            Self::Language => crate::msg::settings::LANGUAGE,
            Self::Theme => crate::msg::settings::THEME,
            Self::Accent => crate::msg::settings::ACCENT,
            Self::Hardware => crate::msg::settings::PERFORMANCE_METER,
            Self::Layout => crate::msg::shared::WORKSPACE_LAYOUT,
            Self::Panels => crate::msg::settings::ARRANGE_PANELS,
            Self::Guide => crate::msg::settings::WELCOME_GUIDE,
            Self::Text => crate::msg::settings::TEXT_SIZE,
            Self::Narrow => crate::msg::settings::NARROW_WINDOWS,
            Self::Hover => crate::msg::settings::CLIP_HOVER_PREVIEW,
            Self::Quality => crate::msg::settings::PREVIEW_QUALITY,
            Self::Program => crate::msg::settings::PROGRAM_SIZE,
            Self::Motion => crate::msg::settings::BEAT_RESPONSE,
            Self::Reactions => crate::msg::settings::REACTIONS,
            Self::Local => crate::msg::settings::LOCAL_MODE,
            Self::Version => crate::msg::settings::VERSION,
            Self::Attribution => crate::msg::shared::NETWORK_VIDEO,
        };
        if locale == Locale::ZhCn { zh } else { en }
    }

    pub(super) fn terms(self) -> &'static str {
        match self {
            Self::Language => "中文 简体中文 英文 english chinese language",
            Self::Theme => "主题外观 深色 浅色 暗色 亮色 appearance dark light",
            Self::Accent => "强调色 配色 主题颜色 青绿 冰蓝 琥珀 colour color jade ice amber",
            Self::Hardware => {
                "顶栏性能监视 性能监控 硬件监控 状态栏 处理器 显卡 内存占用 温度 top bar hardware monitor cpu gpu ram memory usage temperature"
            }
            Self::Layout => {
                "布局 工作区 入门 新手 编排 演奏 选片 自定义 workspace layout beginner studio live perform browse custom"
            }
            Self::Guide => "入门 向导 教程 教学 欢迎 welcome tutorial guide onboarding",
            Self::Text => {
                "界面 字体大小 字号 文字大小 文字缩放 大字 紧凑 标准 font size text zoom scale large compact standard"
            }
            Self::Narrow => {
                "窄屏 窄窗口 笔记本 图层 片段 合并 分开 标签 tabs combine merge split laptop narrow layer clip"
            }
            Self::Hover => {
                "鼠标悬停 悬停预监 素材预览 片段预览 视频预览 缩略图 1秒 mouse over pad thumbnail media video preview 1 second"
            }
            Self::Quality => {
                "预监画质 预览质量 解码 清晰度 显卡 性能 节能 自动 清晰 preview quality decoding decoder gpu performance economy auto detail"
            }
            Self::Motion => {
                "助手 动作 表情 磁流体 弹跳 静止 跟拍来源 动作幅度 灵敏度 节奏 domo assistant motion fluid bounce still sensitivity follow bpm"
            }
            Self::Reactions => {
                "助手 互动频率 表情 安静 舒缓 活泼 domo assistant expression quiet relaxed lively"
            }
            Self::Local => "账号 账户 登录 本机模式 同步 account login sign sync",
            Self::Version => {
                "版本 关于 软件信息 系统信息 平台 voidcast about version os edition information"
            }
            Self::Attribution => "商标 trademark",
            Self::Panels | Self::Program => "",
        }
    }

    // These local links have a more specific index entry at their destination.
    pub(super) fn searchable(self) -> bool {
        !matches!(self, Self::Panels | Self::Program)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editable_rows_have_one_unambiguous_scroll_target() {
        for page in [Page::General, Page::Picture, Page::Domo, Page::Account] {
            for (index, &row) in page.rows().iter().enumerate() {
                assert_eq!(row.page(), page);
                assert_eq!(page.rows().iter().position(|&it| it == row), Some(index));
                for locale in [Locale::ZhCn, Locale::EnUs] {
                    assert!(!row.title(locale).trim().is_empty());
                }
            }
        }
    }
}
