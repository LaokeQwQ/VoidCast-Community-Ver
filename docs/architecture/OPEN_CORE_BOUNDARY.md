# Community source and capability boundaries

For a user-facing comparison of Studio 0.3.2, see [Editions](../EDITIONS.md)
or [版本对比](../EDITIONS.zh-CN.md). A Go interface, a reserved field or
an SDK example alone does not establish that a desktop feature is available.

## Building the open repository

The public tree contains the Community desktop, native rendering and the Go
helpers. The checkout must compile without a private workspace, a licence key
or a special environment variable. Third-party runtimes, local profiles,
private projects and signing material do not belong in source control.

- See [Build and contribute](../../CONTRIBUTING.md) for Go, Rust and desktop setup.
- See [the plugin guide](../PLUGINS.md) for the formats Studio can use now.
- See [LICENSE](../../LICENSE), the [plugin exception](../../LICENSE-EXCEPTION-PLUGINS.md)
  and [NOTICE](../../NOTICE) for terms and third-party notices.

## What the Go contract means

[`pkg/prohook`](../../pkg/prohook/hooks.go) declares a capability provider for
Go consumers. The bundled `CEProvider` reports four active layers, two logical
outputs, a 3840 × 2160 limit at 60 Hz and no nested subgraphs or HDR10. Those
are the values returned by this provider, **not** benchmarks or a description
of every renderer. Do not use a hook to infer which physical screens, frame
rates or formats a user's machine supports.

In this Go package, cluster sync, mapping, laser and FFGL are extension points.
Community’s built-in image correction does not require the mapping hook.
Callers must handle unavailable capabilities. A lease interface does not impose a subscription or trial on Community.

## Compatibility and review

Community can run [AutoShow](../AUTOSHOW.md) from the editor. The locked desk does not offer a separate AutoShow start control. The On-Air lock and the visual layout are separate controls. [Art-Net input](../LIGHTING.md) lets a console drive visual parameters; it is not a transmitter for fixtures.

A two-Deck show with default tabs and layer order and no timeline or show phrases saves as v7. Custom tabs, additional Decks, non-default stacking, AutoShow or show phrases require v8. Older v8 readers may reject timeline and phrase fields. Preserve the original and test both [media collection](../MOVE.md) and [recovery](../RECOVERY.md). On Windows, status sharing follows the column count, not the file version: VCT1 for two Decks, VCT2 for three to six.

Project fields and local preferences can outlive a build. Reading and writing
a shared setting must not activate a device, start a network service or grant
assistant privileges. Keep unsupported media or driver choices distinguishable
from working ones; never substitute an unrelated live input.

Before release, run `go test ./...`, `cargo test --locked --workspace` and the
desktop tests in [CONTRIBUTING.md](../../CONTRIBUTING.md) from a fresh checkout. Check the actual
staged files, including untracked assets, notices and helper sources. No
proprietary binaries or edition-specific commercial implementation should be
required to build the public targets.

## 给贡献者

先看[版本对比](../EDITIONS.zh-CN.md)和[构建说明](../../CONTRIBUTING.md)，不要从接口名推断现场可用的功能。
比如 `FFGLBridgeHook` 只是 Go 的扩展接口，社区版不会因此加载 FFGL。
Community 从编排工作台启动 [AutoShow](../AUTOSHOW.zh-CN.md)，锁定演出后不另设启动编排的按钮。布局与锁定分开操作。[Art-Net 输入](../LIGHTING.zh-CN.md)只让控台调画面，不向灯具发送通道值。

[换机](../MOVE.zh-CN.md)和[恢复](../RECOVERY.zh-CN.md)都要验证。工程含时间线或工程乐句时写入扩展 v8，部分旧版读取器不能打开。Windows 本机状态共享按素材页数选协议：两页用 VCT1，三到六页用 VCT2。加载工程不应自动打开设备或输出。

发布前从干净的 Community 源码目录构建，核对安装包、示例工程、双语界面和帮助文件。
