<div align="center">
  <img src="./assets/brand/voidcast-logo.png" alt="VoidCast 品牌标志" width="140" height="140" />
  <h1>VoidCast（社区版）</h1>
  <p><strong>面向演出现场、剧场与数字展厅的三层物理隔离原生实时视觉引擎</strong></p>
  <p>
    <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a>
  </p>
</div>

---

## 概述

**VoidCast**（`github.com/LaokeQwQ/VoidCast-Community-Ver`）是一款运行在 Windows、Linux 和 macOS 上的跨平台实时视觉引擎，兼顾 Clip 矩阵播控、按需节点合成与舞台同步控制。它围绕演出行业最核心的要求而设计：无论主引擎出现异常、控制台界面卡顿，还是现场拔插显示线缆，舞台大屏都不能黑屏。

VoidCast 不把媒体解码、节点计算、控制界面和视频输出全塞进同一个进程，而是拆分成三个彼此独立的系统进程。第 0 层 `voidcast-presenter` 只负责守住视频输出，在引擎超时或重启时立刻锁住显存里的最后一帧，等引擎恢复后再用 GPU 渐变切回实时画面。第 1 层 `voidcastd` 配合轻量的 `voidcast-native` 硬件桥接库，承担按需渲染图、堆外帧内存池、解码和演出协议。第 2 层 `voidcast-studio` 是原生 GPU 渲染的控制界面，不内嵌 Chromium 或任何 WebView 组件。

本公开仓库承载 **VoidCast 社区版（CE）**，采用开源与商业双授权模式。双机热备切换、多投影曲面融合、非线性时间轴与硬件锁相、ILDA 激光输出及离线 Ed25519 授权等商业模块，独立存放在私有仓库 [`github.com/LaokeQwQ/VoidCast-Pro`](https://github.com/LaokeQwQ/VoidCast-Pro) 中，并通过公开的 `pkg/prohook` 接口与社区版对接。

## 为什么选择 VoidCast？

长期以来，演出视觉团队经常要在两类工具之间妥协。一类是传统播控软件，上手快但受限于老旧 OpenGL 管线，单进程崩溃会直接拖黑大屏，且需要持续支付版本续费。另一类是通用节点软件，自由度高却缺少现成的演播矩阵，容易受 Python 全局锁拖累，二进制工程文件也难以用 Git 协作。VoidCast 把直观的播控矩阵、按需拉取计算（Pull-Based Lazy Cooking）、三端硬件零拷贝纹理共享，以及基于目录文本的 Git 友好工程格式结合在一起，专门解决演出现场的稳定性与运维痛点。

| 现场痛点 | Resolume Arena + Wire | TouchDesigner | VoidCast（社区版 + Pro） |
| :--- | :--- | :--- | :--- |
| **3 年使用成本与续费门槛** | 初始授权费用高，且每年需为大版本更新续费 | 商业版按席位定价高，同样存在年度更新订阅费 | **社区版免费开源（AGPL-3.0）**，Pro 版提供透明商业订阅，社区插件零抽成 |
| **单进程崩溃与插件连带风险** | 单进程架构，任意 FFGL 插件或驱动异常都会立刻黑屏 | 单进程运行 `.toe`，Python 阻塞或显存异常直接中断输出 | **三层物理隔离**：`voidcast-presenter` 锁死最后一帧（0 黑帧）并做 300–1000 ms 平滑恢复，UI 崩溃对舞台影响为 0 ms |
| **老旧 OpenGL 与 Python GIL 瓶颈** | 依赖传统 OpenGL 管线，现代计算管线与多卡扩展受限 | 主线程依赖单线程 Python，逻辑复杂时容易掉帧 | **现代 `wgpu`（DX12 / Vulkan / Metal 3）** 搭配零 CGO 的 Go 1.26，演出模式启用 `GOGC=off` 与热路径零堆分配 |
| **HDMI / DP 线缆热插拔黑屏** | 显示器断开常导致合成暂停或切片映射错位 | 输出窗口丢失后交换链中断，常需人工恢复 | **输出通道按 EDID 绑定并独立运行**，断线自动切入离屏维持内部时钟，重连在 1 秒内恢复 |
| **显存泄漏与切换 Deck 卡顿** | 频繁切换 Deck 容易在 4–8 GB 显卡上触发显存溢出 | 节点缓存缺少硬上限，切场时内存与显存波动大 | **硬上限 LRU 显存池**配合 64 KiB 堆外内存池，支持 Deck 滑动窗口预热 |
| **巨型 XML / 二进制工程难协作** | 整场演出打包为庞大 `.avc` XML 文件，很难 diff 与合并 | 二进制 `.toe` 文件无法做文本对比、代码审查或版本回溯 | **模块化 `.voidproj/` 目录工程**（JSON/TOML），配合 CRC32 预写日志（WAL）与原子重命名，原生支持 Git 协作 |
| **中文字幕与内置时间轴短板** | 动态中文排版支持弱，非线性时间轴与 Cue 能力有限 | 缺少开箱即用的 VJ 播控台与高质量中文 MSDF 字幕 | **纯 Go HarfBuzz 排版 + 异步 `msdfgen` 图集**，800% 放大仍保持边缘锐利，Pro 版内置多轨时间轴与锁相 |
| **双机热备切换（HA）** | 需依赖外部矩阵切换器并手工切换信号 | 需要自行编写同步脚本，缺少现成的主备接管机制 | **内置 `ClusterSyncHook` 契约**（Pro 版支持主备心跳同步与确定性无缝接管） |
| **Linux 媒体服务器缺失** | 仅支持 Windows 与 macOS，无法原生部署到 Linux 机柜 | 仅支持 Windows 与 macOS，无 Linux 桌面或引擎版 | **原生支持 Linux 一等运行环境**（Vulkan + DMA-BUF + `systemd` 实时调度与防 OOM 保护） |
| **WebView / Chromium 资源臃肿** | 界面基于传统桌面框架或外部网页方案 | 自定义界面与主计算循环耦合在重进程中 | **纯原生 GPU ShadCN 界面（GPUI）**：不依赖 Electron、WebView2 或 Chromium |
| **封闭插件市场与抽成壁垒** | 闭源二进制 FFGL 与 Wire 生态受平台约束 | `.tox` 商业复用受制于封闭运行环境 | **明确授予 `.voidpkg` 插件接口豁免**：作者可自由发布或售卖 WGSL 与 WASM 沙箱插件，平台零抽成 |

---

## 实际界面演示

以下截图直接采集自本机运行的 `1600×960` 原生 GPU **`voidcast-studio`** FOH 现场控台窗口（基于 `GPUI 0.2.2` + `gpui-component 0.5.1` + 真实 `wgpu 31.0.1` 12 组 3D 光线步进 / FBM WGSL 着色器与 ACES 电影级五轨合成管线，DX12 后端 / NVIDIA GeForce RTX 3050 —— 零 WebView、零 Chromium，内置 **Pioneer Pro DJ Link / Denon StageLinQ / Ableton Link / SMPTE LTC** 多协议 DJ 台实时监控、通用 **用户自定义 MIDI Learn 映射**、Windows EXE/窗口图标、`zh-CN` / `en-US` 实时切换与纯程序化 WGSL 示例素材）。

### 原生 GPU 引擎启动开屏动画

![VoidCast Studio 启动开屏动画](./assets/screenshots/voidcast-splash.png)

### 高密度 FOH VJ 编排驾驶舱（4×8 标准 16:9 矩阵、Pro DJ Link / StageLinQ 高精度波形监控、实体刻度旋钮）

![VoidCast Studio 编排模式](./assets/screenshots/voidcast-studio-authoring.png)

### 现场演出控台（On-Air Mode · 拓扑只读锁定 · 高精度 DJ 台波形 · 金属 T-Bar / 实体推子帽 / Piano 爆闪）

![VoidCast Studio 演播锁定模式](./assets/screenshots/voidcast-studio-onair.png)

---

## 三层架构与 12 条架构约束

VoidCast 将舞台呈现、主引擎计算与桌面控制拆分为清晰边界：

| 层级 | 组件 | 运行时 | 核心职责 |
| :--- | :--- | :--- | :--- |
| **Tier 0** | `voidcast-presenter` | Rust 1.95 | 舞台保底呈现器（锁住 `LastGoodFrame`、300–1000 ms 平滑渐变恢复、EDID 虚拟输出），不包含任何插件、解码器或节点图。 |
| **Tier 1** | `voidcastd` | Go 1.26 (`CGO_ENABLED=0`) | 无头主引擎：按需渲染图（TOP/CHOP/Compute）、64 KiB 堆外内存池、纯 Go HAP 解码、LTC/OSC/Art-Net/sACN/MIDI、`.voidproj/` 原子持久化、`.voidpkg` 沙箱。 |
| **原生硬件核** | `voidcast-native` | Rust 1.95 `cdylib` | 每帧通过 `ebitengine/purego` 批量调用 1–3 次（`<1 µs`）：封装 `wgpu` 跨进程零拷贝纹理（`NT HANDLE` / `DMA-BUF` / `IOSurface`）、LRU 显存池、FFmpeg 硬解桥、无锁音频主时钟与 `msdfgen`。 |
| **Tier 2** | `voidcast-studio` | Rust 1.95（原生 GPU UI） | 零 WebView 的 ShadCN 暗黑（`#141413`）/ 暖白（`#faf9f5`）控制端，通过 `AF_UNIX`、定长 64 字节遥测包和 Drop-Oldest 共享内存环接收预览流。 |

仓库内所有代码与持续集成检查都遵守 **12 条架构硬性约束（R1–R12）**，完整细则见 [`docs/architecture/REDLINES.md`](./docs/architecture/REDLINES.md)：
- **R1–R2**：三层物理隔离与断连定格；禁用任何 WebView/Chromium 依赖；UI 配色满足 WCAG 2.1 AA（对比度 `>= 4.5:1`）。
- **R3–R4**：音视频数据留在堆外内存池，热路径结构体保持无指针 `noscan`，禁用 `runtime.SetFinalizer`，热路径基准测试强制 `0 B/op, 0 allocs/op`；全量强制 `CGO_ENABLED=0`，禁止 `import "C"`。
- **R5–R6**：三端原生零拷贝共享纹理与硬上限 LRU 显存池；多输出线程与合成循环解耦，支持 EDID 热插拔自愈。
- **R7–R8**：切入 `On-Air` 前必须通过起飞自检（Pre-Flight Check），演出态开启 `GOGC=off` 并用 `ErrOnAirLocked` 锁定拓扑；提供 Windows Service、Linux `systemd` 与 macOS `launchd` 服务模板。
- **R9–R10**：预览流采用 Drop-Oldest 共享内存覆盖写，不反压舞台主循环；`.voidproj/` 目录化工程配合 WAL 原子写入。
- **R11–R12**：`.voidpkg` WGSL/WASM 插件在燃料与权限沙箱中运行；社区版与商业版物理分仓，仓库不提交 NDI 或闭源二进制文件，GPLv2+ Ableton Link 仅通过独立可选辅助进程通信。

---

## Open-Core 边界（VoidCast-Community-Ver 与 VoidCast-Pro）

| 能力域 | VoidCast 社区版（`VoidCast-Community-Ver`） | VoidCast Pro（[`VoidCast-Pro`](https://github.com/LaokeQwQ/VoidCast-Pro)） | 契约接口（`pkg/prohook`） |
| :--- | :--- | :--- | :--- |
| **合成图层与节点图** | 最多 **4 个活跃图层**，平面节点图 | 无限图层 + 无限嵌套子图 | `LayerCap` |
| **输出矩阵与色彩** | 最多 **2 路逻辑输出**（最高 4K60 SDR） | 无限多屏输出、8K/超宽带鱼屏、10-bit HDR10 LED 管线 | `OutputCap` |
| **崩溃定格与服务防误杀** | 单主屏定格恢复 + UI 崩溃零影响 | 全输出多路定格渐变 + 三端系统服务防误杀安装包 + 诊断黑匣子 | `voidcast-presenter` |
| **播控与硬件同步** | Clip 矩阵 + Deck 滑动窗口预热 | 多轨非线性时间轴、Cue 列表、SMPTE LTC / PTP 硬件锁相 | 主引擎 / `internal/sync` |
| **投影映射与激光** | 单切片四角透视校正 | 多投影曲面融合（Warp/Edge-Blend）、glTF 3D 校准、ILDA 激光输出 | `MappingHook`、`LaserHook` |
| **插件扩展** | `.voidpkg` WGSL + WASM 沙箱 | 独立子进程隔离的遗留 C++ FFGL 2.2 桥接 | `FFGLBridgeHook` |
| **高可用与离线授权** | 单机运行，无需联网或授权文件 | 双机主备心跳切换 + 离线 Ed25519 签名租约（含 **30 天断网演出宽限期**） | `ClusterSyncHook`、`LicenseLease` |

详细契约与协议说明见 [`docs/architecture/OPEN_CORE_BOUNDARY.md`](./docs/architecture/OPEN_CORE_BOUNDARY.md) 和 [`docs/architecture/IPC_PROTOCOL.md`](./docs/architecture/IPC_PROTOCOL.md)。

---

## 快速开始与本地验证

```powershell
# 1. Go 主引擎：强制 CGO_ENABLED=0 构建、全量测试与热路径零分配基准检查
$env:CGO_ENABLED="0"
go build ./...
go test -v ./...
go test -bench=. -benchmem ./internal/arena ./internal/graph ./internal/sync ./internal/deck ./internal/mod ./pkg/protocol

# 2. Rust 工作区：ABI 内存布局、原生核、保底呈现器与控制端测试
cargo test --workspace
cargo build -p voidcast-native -p voidcast-presenter -p voidcast-studio

# 3. 跨语言 GPU 硬件探测与各组件自检（以 Windows 路径为例）
go run ./cmd/voidcastd --probe-native=target/debug/voidcast_native.dll
./target/debug/voidcast-presenter.exe --self-test
./target/debug/voidcast-studio.exe --self-test
```

---

## 技术栈

- **Tier 1 控台与渲染图主引擎**：Go `1.26+`（`CGO_ENABLED=0`、Green Tea GC 与 `GOGC=off` 演出模式、`golang.org/x/sys` 堆外内存池、`ebitengine/purego` 粗粒度 FFI、纯 Go HAP 解码、`go-text/typesetting` 排版）
- **Tier 0 呈现器与原生硬件核心**：Rust `1.95+`（基于 DX12 / Vulkan / Metal 3 的 `wgpu` 与 `wgpu-hal`、`NT HANDLE` / `DMA-BUF` / `IOSurface` 共享纹理、FFmpeg 硬解桥接、`miniaudio` 无锁 SPSC 音频时钟、`msdfgen` 字形光栅化）
- **Tier 2 原生桌面界面**：Rust 原生 GPU 界面（`GPUI` + `gpui-component` ShadCN 语义令牌，全量通过 WCAG 2.1 AA 对比度测试，零 WebView / Chromium）
- **进程间通信与契约**：`AF_UNIX` 长度前缀 Protobuf v3（`proto/voidcast/v1/`）、定长 64 字节 `TelemetryFrame64`、Drop-Oldest 64 字节 `ShmRingHeader` 与 48 字节 `ExternalTextureDesc`
- **自动化验证与系统服务部署**：GitHub Actions 三端约束检查矩阵（`.github/workflows/ci-redlines.yml`）、Dependabot 依赖巡检（`.github/dependabot.yml`）、Windows 服务 DACL 脚本、Linux `systemd`（`SCHED_RR`）与 macOS `launchd` 部署模板（`deploy/`）

---

**开源协议与商标声明**：VoidCast 社区版基于 **GNU AGPL-3.0 与商业双授权协议**发布（见 [`LICENSE`](./LICENSE)），并对 `.voidpkg` 社区插件提供明确的协议豁免（见 [`LICENSE-EXCEPTION-PLUGINS.md`](./LICENSE-EXCEPTION-PLUGINS.md)）。NDI® 是 Vizrt NDI AB 的注册商标，完整第三方归属与 GPLv2+ Ableton Link 隔离说明见 [`NOTICE`](./NOTICE)。
