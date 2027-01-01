# Community vs Pro · 版本对比

**VoidCast 0.3.0** · [English](../README.md) · [简体中文](../README.zh-CN.md) · [Download Community / 下载社区版](https://github.com/LaokeQwQ/VoidCast-Community-Ver/releases/tag/v0.3.0)

**Choose Community** to prepare a set, play it from a keyboard or MIDI controller and send video to a screen or another computer. **Choose Pro** if your setup also needs Domo AI, MCP, Windows ASIO/JACK inputs or offline VST3 audio processing.

**Community 可以直接用来排练和演出。** 用键盘或 MIDI 控制器打效果，把画面送到现场屏幕或另一台电脑，都不需要 Pro。需要 Domo AI、MCP、Windows 上的 ASIO/JACK 输入，或用 VST3 离线处理音频时，再考虑 Pro。

This repository builds the open-source Community edition. Pro is a separate commercial subscription, not a feature flag in this checkout. See the [license notice](../LICENSE).<br>
本仓库构建的是开源的 Community 版。Pro 单独提供商业订阅，不能通过本仓库的编译选项启用。详见[许可声明](../LICENSE)。

## What’s included · 功能对照

| In the booth / 现场工作 | Community | Pro |
| --- | :---: | :---: |
| Four layers, adjustable stacking order / 四层混合，可调叠放顺序 | ✓ | ✓ |
| 2–6 Decks, 10 columns each, page names and colors / 2–6 页 Deck，每页十列，可命名、标色 | ✓ | ✓ |
| Video, stills, generators and manual LRC lyrics / 视频、图片、生成器和手动切换的 LRC 歌词 | ✓ | ✓ |
| Hover previews, TAKE, column review and Reprise / 悬停预览、单层上屏、整列分镜和返场 | ✓ | ✓ |
| FX list and cards, keyboard hits and MIDI velocity / 特效列表与卡片、键盘打击、MIDI 力度 | ✓ | ✓ |
| Audio analysis, beat tracking and metronome / 音频分析、跟拍与节拍器 | ✓ | ✓ |
| Windowed and full-screen output / 窗口与全屏输出 | ✓ | ✓ |
| Full NDI® output, high-bandwidth input, throughput tests / Full NDI® 输出、高带宽接收与测速 | ✓ | ✓ |
| Syphon input and output / Syphon 收发 | macOS | macOS |
| Spout 2 input and output / Spout 2 收发 | Windows | Windows |
| Offline Look marketplace and preset import / 离线场景插件市场和预设导入 | ✓ | ✓ |
| Domo guided practice / Domo 新手教学 | ✓ | ✓ |
| Domo AI chat, conversation notes and MCP tools / Domo AI 对话、对话笔记和 MCP 工具 | — | ✓ |
| ASIO and JACK audio input / ASIO 和 JACK 音频输入 | — | Windows x64 |
| Offline audio processing with VST3 / 用 VST3 离线处理音频副本 | — | Windows · macOS |

## Check before the show · 演出前核对

- **Audio / 音频**<br>
  Both editions accept a microphone or audio interface. On Windows, capturing **one app** requires build 20348 or later. Start playback in the app before scanning. On Mac, capturing **system or app audio** requires macOS 14.2 or later and permission. These limits don’t apply to microphone input. Pro’s ASIO input needs a compatible driver; JACK needs a running server.<br>
  两个版本都能用麦克风或声卡驱动画面。Windows **单独采集某个应用的声音**需要系统内部版本 20348 或更高，先让目标应用播放声音再扫描。Mac **采集系统或应用声音**需要 macOS 14.2 或更新版本并授予相应权限。麦克风输入不受这两项版本限制。Pro 使用 ASIO 时需安装兼容驱动，使用 JACK 时需先启动服务。
- **Video / 视频**<br>
  NDI sends video only. Check the runtime, network adapter and receiving screen. On Mac, allow Local Network access. Share pictures between apps on one computer with Syphon on Mac or Spout on Windows. [Test local processing and measure live traffic separately](./vj-live.md#troubleshoot-ndi-stutter).<br>
  NDI 只传视频。请核对运行库、网卡和接收端画面，Mac 需允许本地网络访问。同机共享用 Syphon（Mac）或 Spout（Windows）。[测本机处理速度和网卡流量](./vj-live.zh-CN.md#排查-ndi-卡顿)。
- **Plugins / 插件**<br>
  The F7 marketplace includes offline Looks. Community can also import [preset packages](./PLUGINS.md) from local files. Opening a package does not run code. Pro’s VST3 option processes audio copies offline. It does not insert a plug-in into the live mix.<br>
  F7 的插件市场内置离线场景。Community 也能从本机导入[预设包](./PLUGINS.zh-CN.md)，打开预设包不会执行代码。Pro 的 VST3 用于离线处理音频副本，不能插入现场混音。
- **Domo / 助手**<br>
  Guided practice works offline in both editions. In Pro, connect a model for AI chat. Check the permission beside Send before asking Domo to change your show. For long chats, choose **Auto** or **Notebook** in Domo settings.<br>
  两个版本都能跟着 Domo 离线练习。Pro 的 AI 对话需要连接模型。让 Domo 改工程前，先看「发送」旁的操作权限。长对话可在 Domo 设置中选「自动」或「笔记接续」。

[First show](./vj-live.md) · [第一场演出](./vj-live.zh-CN.md)
