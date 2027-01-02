//! A local index of destinations, never of user inputs or model credentials.
//! A query only filters the sidebar. Opening a result goes through the same
//! tab/drawer transitions as a click elsewhere on the desk.
use super::*;
use gpui::EntityInputHandler as _;
use gpui_component::input::InputEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Destination {
    Row(Row),
    Output(Channel),
    Tab(Page),
    Audio,
    Video,
    Network,
    Sharing,
    Layout,
}

impl Destination {
    const INDEX: &'static [Self] = &[
        Self::Tab(Page::General),
        Self::Tab(Page::Picture),
        Self::Layout,
        Self::Tab(Page::Outputs),
        Self::Audio,
        Self::Video,
        Self::Network,
        Self::Tab(Page::Lighting),
        Self::Sharing,
        Self::Tab(Page::Domo),
        Self::Tab(Page::Account),
    ];

    fn available(self, offline: bool) -> bool {
        !offline || !matches!(self, Self::Video | Self::Network | Self::Sharing | Self::Tab(Page::Lighting))
    }

    pub(super) fn page(self) -> Option<Page> {
        match self {
            Self::Tab(page) => Some(page),
            Self::Row(row) => Some(row.page()),
            Self::Output(_) => Some(Page::Outputs),
            _ => None,
        }
    }

    pub(super) fn title(self, locale: Locale) -> &'static str {
        let (zh, en) = match self {
            Self::Tab(page) => return page.title(locale),
            Self::Row(row) => return row.title(locale),
            Self::Output(channel) => match channel {
                Channel::Program => crate::msg::settings::SIZE_DELAY,
                Channel::Stage => crate::msg::settings::DISPLAYS_WINDOWS,
                Channel::Ndi => crate::msg::settings::NDI_OUTPUT,
                Channel::Spout => crate::msg::settings::SPOUT_OUTPUT,
            },
            Self::Audio => crate::msg::shared::AUDIO_BEAT,
            Self::Video => crate::msg::settings::VIDEO_INPUTS,
            Self::Network => crate::msg::shared::INTERFACES,
            Self::Sharing => crate::msg::shared::SHARING_FILES,
            Self::Layout => crate::msg::settings::ARRANGE_PANELS,
        };
        if locale == Locale::ZhCn { zh } else { en }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Tab(page) => page.icon(),
            Self::Output(_) => Page::Outputs.icon(),
            Self::Row(row) => row.page().icon(),
            Self::Audio => "icons/mic.svg",
            Self::Video => "icons/film.svg",
            Self::Network => "icons/radio.svg",
            Self::Sharing => "icons/link.svg",
            Self::Layout => "icons/grid.svg",
        }
    }

    // Both languages are searchable regardless of the active locale. Keep a
    // separate index for output vs input, e.g. "ndi in" and "ndi 输出".
    fn terms(self) -> &'static str {
        match self {
            Self::Tab(Page::General) => "外观 工作台 general preferences",
            Self::Tab(Page::Picture) => "画面 picture",
            Self::Tab(Page::Outputs) => "输出设置 output",
            Self::Tab(Page::Lighting) => "灯光 灯具 灯控 控台 映射 时间码 学习 通道 联动 lighting fixture footprint universe patch dmx learn controller smpte ltc mtc timecode time code",
            Self::Tab(Page::Domo) => "助手 assistant",
            Self::Output(Channel::Program) => {
                "主画面输出 分辨率 尺寸 大小 宽度 高度 延迟 延时 program size dimensions resolution stage delay 4k 1080p"
            }
            Self::Output(Channel::Stage) => {
                "屏幕输出 显示器 主屏 真实屏 虚拟屏 舞台输出 演出窗口 置顶 全屏 fullscreen top display monitor screen window stage output"
            }
            Self::Output(Channel::Ndi) => "网络视频 发送 ndi sender send out",
            Self::Output(Channel::Spout) => "发送 sender send out",
            Self::Row(row) => row.terms(),
            Self::Tab(Page::Account) => "本机 profile",
            Self::Audio => {
                "音频输入 声音 频谱 麦克风 话筒 声卡 采样率 缓冲区 系统音频 监听 节拍器 时钟 跟拍 灵敏度 阈值 频段 底鼓 人声 贝斯 input device capture mic microphone system sound monitor metronome click clock tempo tap bpm sensitivity threshold drum vocal bass sample rate buffer f8"
            }
            Self::Video => "视频输入 视频源 接收 网络视频 input source receive ndi",
            Self::Network => {
                "网络 网卡分配 网络接口 连接 控制 端口 路由 监听 DJ 同步 network adapter port ethernet route dj link osc artnet art net stagelinq"
            }
            Self::Sharing => {
                "文件 素材 下载 局域网互传 共享 缓存 download cache transfer lan share"
            }
            Self::Layout => "面板排列 自定义布局 workspace panels custom f6",
        }
    }

    fn matches(self, query: &str) -> bool {
        let en = self.title(Locale::EnUs);
        let zh = self.title(Locale::ZhCn);
        let platform = match self {
            Self::Video if cfg!(windows) => {
                "采集卡 摄像头 屏幕捕获 窗口捕获 camera capture screen window spout"
            }
            Self::Video if cfg!(target_os = "macos") => "syphon metal 本机共享",
            Self::Audio if cfg!(windows) => "系统声音 回环 loopback wasapi",
            Self::Audio if cfg!(target_os = "macos") => "coreaudio",
            _ => "",
        };
        query.split_whitespace().all(|word| {
            [zh, en, self.terms(), platform, ]
                .into_iter()
                .any(|text| {
                    if word.is_ascii() {
                        text.split_whitespace().any(|part| {
                            part.get(..word.len())
                                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(word))
                        })
                    } else {
                        text.contains(word)
                    }
                })
        })
    }
}

fn normalize(query: &str) -> String {
    // A common mixed-script query is “NDI输入”, without an intervening space.
    let mut out = String::with_capacity(query.len());
    let mut was_ascii = None;
    for ch in query.chars() {
        if !ch.is_alphanumeric() {
            was_ascii = None;
            continue;
        }
        if !out.is_empty() && was_ascii != Some(ch.is_ascii()) {
            out.push(' ');
        }
        was_ascii = Some(ch.is_ascii());
        out.push(ch);
    }
    out
}

pub(super) fn results(query: &str, offline: bool) -> Vec<Destination> {
    let mut hits = Vec::new();
    for &dest in Destination::INDEX {
        if !dest.available(offline) {
            continue;
        }
        if query.is_empty() {
            hits.push(dest);
            continue;
        }
        let before = hits.len();
        if let Destination::Tab(page) = dest {
            if page == Page::Outputs {
                for ch in [
                    Channel::Program,
                    Channel::Stage,
                    Channel::Ndi,
                    Channel::Spout,
                ] {
                    if ch == Channel::Spout && !crate::gpui_app::spout::SUPPORTED {
                        continue;
                    }
                    let to = Destination::Output(ch);
                    if to.matches(query) {
                        hits.push(to);
                    }
                }
            } else {
                for &row in page.rows() {
                    if row.searchable() && Destination::Row(row).matches(query) {
                        hits.push(Destination::Row(row));
                    }
                }
            }
        }
        if hits.len() == before && dest.matches(query) {
            hits.push(dest);
        }
    }
    hits
}

fn selected_result(query: &str, offline: bool, cursor: Option<Destination>) -> Option<Destination> {
    if query.is_empty() {
        return None;
    }
    let hits = results(query, offline);
    match (cursor, hits.as_slice()) {
        (Some(item), _) => hits.contains(&item).then_some(item),
        (None, [only]) => Some(*only),
        _ => None,
    }
}

fn step_result(
    hits: &[Destination],
    cursor: Option<Destination>,
    backwards: bool,
) -> Option<(usize, Destination)> {
    let last = hits.len().checked_sub(1)?;
    let index = match (
        cursor.and_then(|it| hits.iter().position(|&hit| hit == it)),
        backwards,
    ) {
        (None, true) => last,
        (None, false) => 0,
        (Some(i), true) => i.saturating_sub(1),
        (Some(i), false) => (i + 1).min(last),
    };
    Some((index, hits[index]))
}

fn placeholder(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "搜索设置",
        Locale::EnUs => "Find settings",
    }
}

pub(in crate::gpui_app) fn search_input(
    locale: Locale,
    window: &mut Window,
    cx: &mut Context<VoidCastStudioView>,
) -> Entity<InputState> {
    let field = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder(locale))
            .validate(|s, _| s.len() <= 256)
    });
    cx.subscribe_in(
        &field,
        window,
        |view, field, event: &InputEvent, window, cx| {
            if !view.settings_visible() || view.settings_search != *field {
                return;
            }
            match event {
                InputEvent::Focus => {
                    view.settings_ui.reset = None;
                    view.cancel_settings_actions();
                    cx.notify();
                }
                InputEvent::Change => {
                    view.settings_ui.cursor = None;
                    view.settings_ui.hits_scroll.set_offset(Default::default());
                    cx.notify();
                }
                InputEvent::Blur => {
                    if view.settings_ui.cursor.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { secondary: false }
                    if field.read(cx).focus_handle(cx).is_focused(window) =>
                {
                    if field.update(cx, |input, cx| {
                        input.marked_text_range(window, cx).is_some()
                    }) {
                        return;
                    }
                    let query = view.settings_query(cx);
                    if let Some(target) =
                        selected_result(&query, view.settings_offline(), view.settings_ui.cursor)
                    {
                        view.open_setting(target, window, cx);
                    }
                }
                _ => {}
            }
        },
    )
    .detach();
    field
}

impl VoidCastStudioView {
    // Match routing::offline_lesson: practice never exposes a network shortcut.
    pub(super) fn settings_offline(&self) -> bool {
        self.beginner_practice && self.net_sync.is_none()
    }

    pub(super) fn settings_query(&self, cx: &App) -> String {
        let field = self.settings_search.read(cx);
        if field.text().len() == 0 {
            return String::new();
        }
        normalize(&field.value())
    }

    pub(in crate::gpui_app) fn update_settings_search_locale(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_search.update(cx, |input, cx| {
            input.set_placeholder(placeholder(self.locale), window, cx)
        });
    }

    pub(in crate::gpui_app) fn clear_settings_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_ui.reset = None;
        self.settings_ui.cursor = None;
        if self.settings_search.read(cx).text().len() != 0 {
            self.settings_search
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
    }

    pub(in crate::gpui_app) fn settings_search_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.drawer == Some(Drawer::Network)
            && !self.settings_tool
            && !self.focus_handle.is_focused(window)
        {
            // The same native dropdowns also appear in standalone F8. Do
            // not close the entire drawer on the menu's own Escape.
            return true;
        }
        if !self.settings_visible() || ev.is_held {
            return false;
        }
        let key = &ev.keystroke;
        let mods = &key.modifiers;
        if key.key == "escape"
            && !mods.shift
            && !mods.alt
            && !mods.control
            && !mods.platform
            && self.settings_ui.reset.take().is_some()
        {
            self.focus_handle.focus(window);
            cx.notify();
            cx.stop_propagation();
            return true;
        }
        let find = if cfg!(target_os = "macos") {
            mods.platform && !mods.control
        } else {
            mods.control && !mods.platform
        };
        let field = self.settings_search.read(cx);
        let focused = field.focus_handle(cx).is_focused(window);
        let typed = field.text().len() != 0;
        if key.key == "f"
            && find
            && !mods.alt
            && !mods.shift
            && (self.focus_handle.is_focused(window) || focused)
        {
            // Never steal a provider or output editor's own find command.
            field.focus_handle(cx).focus(window);
            if typed
                && !self.settings_search.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                })
            {
                window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
            }
        } else if (focused
            || (typed && self.focus_handle.is_focused(window) && key.key == "escape"))
            && !mods.control
            && !mods.platform
            && !mods.alt
            && !mods.shift
            && matches!(key.key.as_str(), "up" | "down" | "escape")
        {
            // Let the IME keep its own candidate cursor and cancellation.
            if self.settings_search.update(cx, |input, cx| {
                input.marked_text_range(window, cx).is_some()
            }) {
                return true;
            }
            if key.key == "escape" {
                self.clear_settings_search(window, cx);
                self.focus_handle.focus(window);
                cx.notify();
            } else {
                let query = self.settings_query(cx);
                if query.is_empty() {
                    return false;
                }
                let hits = results(&query, self.settings_offline());
                let Some((index, item)) =
                    step_result(&hits, self.settings_ui.cursor, key.key == "up")
                else {
                    return false;
                };
                self.settings_ui.cursor = Some(item);
                // Item zero is the result count.
                self.settings_ui.hits_scroll.scroll_to_item(index + 1);
                cx.notify();
            }
        } else {
            // Capture runs before the focused control: a dropdown owns
            // Escape and arrows; text edits and IME own their function keys.
            // Return without stop_propagation so the actual editor sees them.
            return focused
                || (self.inline_device().is_some() && !self.focus_handle.is_focused(window));
        }
        cx.stop_propagation();
        true
    }

    pub(super) fn open_setting(
        &mut self,
        dest: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings_visible()
            || self.workspace.mode != StudioMode::Authoring
            || self.preflight.is_some()
            || self.show_guard.reviewing()
            || !dest.available(self.settings_offline())
        {
            return;
        }
        self.clear_settings_search(window, cx);
        self.cancel_settings_actions();
        if let Some(page) = dest.page() {
            if self.drawer == Some(Drawer::Preferences) && self.settings_page == page {
                self.focus_handle.focus(window);
            } else {
                self.settings_tab(page, window, cx);
            }
            if self.drawer != Some(Drawer::Preferences) || self.settings_page != page {
                return;
            }
            let row = match dest {
                Destination::Row(row) => Some(row),
                Destination::Output(ch) => {
                    self.select_output_section(ch, window, cx);
                    None
                }
                _ => None,
            };
            self.settings_ui.jump(page, row);
            cx.notify();
            return;
        }
        if let Some(section) = dest.route() {
            self.open_routes_at(section, window, cx);
            // Both a search hit and a direct click on the *active* device
            // take the operator to the top without re-enumerating anything.
            if self.inline_device() == Some(dest) {
                self.settings_scroll().set_offset(Default::default());
                self.focus_handle.focus(window);
                cx.notify();
            }
        } else if dest == Destination::Layout {
            self.settings_layout(window, cx);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn unique_result(query: &str, offline: bool) -> Option<Destination> {
        selected_result(query, offline, None)
    }

    #[test]
    fn matching_a_device_in_either_language_resolves_the_same_inline_page() {
        use crate::gpui_app::routing::Section;
        for (query, section) in [
            ("视频输入", Section::Video),
            ("Video inputs", Section::Video),
            ("音频与节拍", Section::Audio),
            ("audio & beat", Section::Audio),
            ("网卡与端口", Section::Adapters),
            ("interfaces", Section::Adapters),
            ("共享与下载", Section::Sharing),
            ("sharing & files", Section::Sharing),
            ("NDI输入", Section::Video),
            ("F8", Section::Audio),
        ] {
            let query = normalize(query);
            assert_eq!(
                unique_result(&query, false).and_then(Destination::route),
                Some(section),
                "{query}"
            );
            assert_eq!(
                unique_result(&query, true).and_then(Destination::route),
                (section == Section::Audio).then_some(section),
                "{query}"
            );
        }
    }

    #[test]
    fn explicit_keyboard_selection_never_activates_a_stale_result() {
        let ndi = Destination::Output(Channel::Ndi);
        let hits = results("ndi", false);
        assert_eq!(selected_result("ndi", false, None), None);
        assert_eq!(step_result(&hits, None, false), Some((0, ndi)));
        assert_eq!(step_result(&hits, Some(ndi), true), Some((0, ndi)));
        assert_eq!(
            step_result(&hits, None, true),
            Some((1, Destination::Video))
        );
        assert_eq!(step_result(&[], None, true), None);
        assert_eq!(selected_result("ndi", false, Some(ndi)), Some(ndi));
        assert_eq!(selected_result("ndi", true, Some(Destination::Video)), None);
        assert_eq!(selected_result("mic", false, Some(ndi)), None);
        assert_eq!(selected_result("", false, Some(ndi)), None);
    }

    #[test]
    fn settings_find_both_languages_and_keep_input_output_distinct() {
        use Destination::{Audio, Layout, Network, Output, Video};
        for (query, target) in [
            (" Font Size ", Destination::Row(Row::Text)),
            ("界面 字号", Destination::Row(Row::Text)),
            ("MIC", Audio),
            ("节拍器", Audio),
            ("NDI® 输入", Video),
            ("ndi IN", Video),
            ("NDI输入", Video),
            ("输入/NDI", Video),
            ("NDI 输出", Output(Channel::Ndi)),
            ("NDI输出", Output(Channel::Ndi)),
            ("Stage  4K", Output(Channel::Program)),
            ("置顶", Output(Channel::Stage)),
            ("program size", Output(Channel::Program)),
            ("画质", Destination::Row(Row::Quality)),
            ("顶栏性能监视", Destination::Row(Row::Hardware)),
            ("CPU 温度", Destination::Row(Row::Hardware)),
            ("GPU memory", Destination::Row(Row::Hardware)),
            ("performance meter", Destination::Row(Row::Hardware)),
            ("悬停预览素材", Destination::Row(Row::Hover)),
            ("鼠标 悬停", Destination::Row(Row::Hover)),
            ("clip hover", Destination::Row(Row::Hover)),
            ("thumbnail preview", Destination::Row(Row::Hover)),
            ("Amber", Destination::Row(Row::Accent)),
            ("大字", Destination::Row(Row::Text)),
            ("字体大小", Destination::Row(Row::Text)),
            ("主题颜色", Destination::Row(Row::Accent)),
            ("延时", Output(Channel::Program)),
            ("Domo 跟拍", Destination::Row(Row::Motion)),
            ("软件信息", Destination::Row(Row::Version)),
            ("互动频率", Destination::Row(Row::Reactions)),
            ("弹跳", Destination::Row(Row::Motion)),
            ("新手 布局", Destination::Row(Row::Layout)),
            ("软件版本", Destination::Row(Row::Version)),
            ("Art-Net", Network),
            ("F6", Layout),
            ("F8", Audio),
            ("窄屏", Destination::Row(Row::Narrow)),
            ("laptop", Destination::Row(Row::Narrow)),
        ] {
            assert_eq!(
                unique_result(&normalize(query), false),
                Some(target),
                "{query}"
            );
        }
    }

    #[test]
    fn enter_never_guesses_between_destinations_and_practice_hides_network() {
        for query in ["", "  /  ", "ndi", "output", "no such setting"] {
            assert_eq!(unique_result(&normalize(query), false), None, "{query}");
        }
        let available = results("", true);
        assert!(available.contains(&Destination::Audio));
        assert!(!available.contains(&Destination::Network));
        assert!(!available.contains(&Destination::Sharing));
        for query in ["DMX Learn", "灯具", "灯控", "MTC", "LTC", "timecode"] {
            assert_eq!(unique_result(&normalize(query), false), Some(Destination::Tab(Page::Lighting)));
            assert_eq!(unique_result(&normalize(query), true), None);
        }
        assert!(!available.contains(&Destination::Video));
        assert_eq!(unique_result("ndi input", true), None);
    }


}
