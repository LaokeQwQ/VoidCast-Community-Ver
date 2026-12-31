# Community source and capability boundaries

[Editions · 版本对比](../EDITIONS.md) lists the features people can use in the
current desktop release. Use that page for product comparisons. A Go interface
name, a reserved project field or an SDK example is not an announcement that a
desktop feature ships.

## Building the open repository

The public tree contains the Community desktop, native rendering and the Go
helpers. The checkout must compile without a private workspace, a licence key
or a special environment variable. Third-party runtimes, local profiles,
private projects and signing material do not belong in source control.

- See [the build instructions](../../README.md) for Go, Rust and platform tools.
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

Cluster sync, mapping, laser and FFGL are extension points, not processors in
this checkout. Callers must handle unavailable capabilities. A lease interface
does not impose a subscription or a trial on Community.

## Compatibility and review

Project fields and local preferences can outlive a build. Reading and writing
a shared setting must not activate a device, start a network service or grant
assistant privileges. Keep unsupported media or driver choices distinguishable
from working ones; never substitute an unrelated live input.

Before release, run `go test ./...`, `cargo test --locked --workspace` and the
desktop tests described in the README from a fresh checkout. Check the actual
staged files, including untracked assets, notices and helper sources. No
proprietary binaries or edition-specific commercial implementation should be
required to build the public targets.

## 给贡献者

要判断某项功能能不能在现场用，请看[版本对比](../EDITIONS.md)，不要从接口名推断。
比如 `FFGLBridgeHook` 只是 Go 的扩展接口，社区版不会因此加载 FFGL。
两版能读取相同的显示偏好，不代表会共享聊天、激活设备或启动服务。
发布前请用干净检出的社区源码构建，并核对安装器、示例工程与双语目录是否齐全。
