# Contributing to VoidCast Community / 参与社区版开发

You can report a show-stopping bug, suggest a workflow or submit a plugin without writing code. Search existing issues first. Please use English or Chinese. / 报告缺陷、建议操作流程或提交插件都不要求写代码。请先搜索已有议题，中英文均可。

- **Bug / 缺陷** — Give the shortest rehearsal that reproduces it. Tell us what changed on the audience screen, not just in preview. / 写清最短复现步骤，区分预监和观众屏的实际表现。
- **Feature / 需求** — Describe one live operation and how you would know the change worked. / 说清演出时在做什么，以及怎样算改好了。
- **Plugin / 插件** — Use an issue for feedback. To list a Look, submit a PR following the [plugin guide](docs/PLUGINS.md). / 议题用于讨论。申请收录场景，请按[插件包指南](docs/PLUGINS.zh-CN.md)提交 PR。

Issues and pull requests are public. Use generated patterns or the bundled samples. Remove names, local paths, IPs, tokens and project history from screenshots and logs. Do not upload client shows, licensed media, crash dumps or private builds. / 议题和 PR 公开可见。请用合成图案或内置素材复现，遮去人名、路径、IP、令牌及工程历史。不要上传客户工程、受限素材、内存转储或内部版本。

## Scope / 贡献范围

| Area / 范围 | Start here / 入口 |
| --- | --- |
| Studio UI, preview and live controls / 控台、预监与演出操作 | [voidcast-studio](crates/voidcast-studio/) |
| Rendering and output recovery / 渲染与输出恢复 | [voidcast-native](crates/voidcast-native/), [voidcast-presenter](crates/voidcast-presenter/) |
| Go engine and IPC / 引擎与进程通信 | [internal](internal/), [IPC protocol](docs/architecture/IPC_PROTOCOL.md) |
| Plugin manifests and sandbox / 插件清单与沙箱 | [pkg/sdk](pkg/sdk/manifest.go), [internal/plugin](internal/plugin/) |

Public changes must build from a clean Community checkout. Use [pkg/prohook](pkg/prohook/) for shared contracts and test the Community provider. Do not introduce a private dependency or copy Pro implementations, release scripts, commercial SDKs, keys or installers here. See [edition boundaries](docs/architecture/OPEN_CORE_BOUNDARY.md), [LICENSE](LICENSE) and [NOTICE](NOTICE).

请从干净的社区版检出目录开发并验证。共用能力通过 `pkg/prohook` 约定，测试要覆盖社区版实现。不要引入私有依赖，也不要提交 Pro 实现、内部发版脚本、商业 SDK、密钥或安装包。

## Branches / 分支

`main` is the stable integration branch. Start from the latest public `main`, open a pull request **against `main`**, then remove your topic branch after merge. No permanent `develop` or parallel Pro branch is needed. / `main` 是稳定主线。从最新公开主线开短期分支，向 `main` 提交 PR，合并后清理工作分支。不另设常驻开发分支，不在这里维护 Pro 分支。

| Branch / 分支 | Purpose / 用途 |
| --- | --- |
| `feature/midi-velocity` | One new behavior / 一项新功能 |
| `fix/stuck-pad` | A reproducible fix with a regression test / 缺陷修复和回归测试 |
| `docs/first-show` | Instructions, examples or translations / 文档、示例或翻译 |
| `release/<version>` | Maintainers only, if release preparation needs isolation. Merge fixes back before tagging `main`. / 仅维护者在需要隔离发版准备时创建，修复合回主线后再打标签。 |

For example, in an up-to-date Community fork / 在已同步的社区版 fork 中：

```sh
git switch -c fix/stuck-pad main
# Make a focused change, run the relevant checks and stage only the intended files.
git diff --cached --check
git diff --cached --stat
git diff --cached
```

Keep one behavior per PR. Explain changes to formats, defaults, dependencies and rollback. For an incompatible IPC or project format change, agree on migration and mixed-version behavior in an issue first. / 一个 PR 只改一件事。说明格式、默认值、依赖和回退方式。协议或工程格式不兼容时，先在议题里约定迁移方式和新旧版本互通行为。

## Local checks / 本地检查

Run from the repository root. See [go.mod](go.mod) for the Go minimum and [CI](.github/workflows/ci-redlines.yml) for the Rust toolchain, platform matrix and exact gates. Install Clippy and rustfmt. Start with the affected packages; for docs alone, check links, examples and the rendered diff. Report checks you could not run.

在仓库根目录执行。Go 最低版本见 `go.mod`，Rust 工具链、平台和合并检查以当前分支的 CI 文件为准。安装 Clippy 和 rustfmt。先测改动涉及的模块；仅改文档时检查链接、示例和渲染结果即可。未验证的项目请标明。

### Go

Set `CGO_ENABLED=0` for this shell only, then run / 仅在当前终端设置环境变量后执行：

- PowerShell: `$env:CGO_ENABLED = "0"`
- Bash / zsh: `export CGO_ENABLED=0`

```sh
go build ./...
go test -v ./...
go test -bench=. -benchmem ./internal/arena ./internal/graph ./internal/sync ./internal/deck ./internal/mod ./pkg/protocol
```

Hot-path benchmarks must report `0 B/op` and `0 allocs/op`. Run `gofmt` on changed files. No CGO or finalizers in the engine. / 热路径基准必须保持零分配。用 `gofmt` 格式化改动文件，引擎不引入 CGO 或终结器。

### Rust

```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p voidcast-native -p voidcast-presenter -p voidcast-studio
```

In Bash / zsh, run the built-in checks below. In PowerShell, append `.exe` to each binary name. / 以下自检使用默认构建产物；Windows PowerShell 请给程序名加 `.exe`。

```sh
./target/debug/voidcast-presenter --self-test
./target/debug/voidcast-studio --self-test
```

Use rustfmt and avoid unrelated reformatting. Keep `Cargo.lock` and `go.sum` changes tied to the dependency update. Follow the [architecture rules](docs/architecture/REDLINES.md): no WebView, blocking preview work on the output path or bundled proprietary binaries. / 使用 rustfmt，不要夹带无关重排。锁文件只随对应依赖变更提交。不要引入 WebView、让预监阻塞输出或提交闭源二进制。

### Run the desktop from source / 从源码启动桌面版

The default workspace build above produces the command-line version of Studio. On Windows or macOS, enable `gpui-ui` for the desktop. If you installed Community from a release, skip these steps and follow the [first show guide](docs/vj-live.md). / 上面的默认构建只生成命令行版 Studio。Windows 和 macOS 的桌面版需要启用 `gpui-ui`。使用发布页安装包的用户可跳过这些步骤，直接看[第一场演出](docs/vj-live.zh-CN.md)。

- **Windows x64:** Use MSVC and the Windows SDK. If shader compilation cannot find `fxc.exe`, set `GPUI_FXC_PATH` to the full path of the SDK’s x64 `fxc.exe`. / 使用 MSVC 和 Windows SDK。着色器编译时若找不到 `fxc.exe`，请把 `GPUI_FXC_PATH` 设为 SDK 里 x64 版 `fxc.exe` 的完整路径。
- **macOS:** Install Xcode and its command-line tools. Without the optional Metal toolchain, replace `--features gpui-ui` below with `--features gpui-ui,gpui/runtime_shaders` as in [the Mac build](deploy/macos/build.sh). / 安装 Xcode 及其命令行工具。未安装可选的 Metal 工具链时，参照 Mac 构建脚本，把下列命令中的 `--features gpui-ui` 换成 `--features gpui-ui,gpui/runtime_shaders`。

```sh
cargo check --locked -p voidcast-studio --features gpui-ui --all-targets
cargo test --locked -p voidcast-studio --features gpui-ui
cargo run --locked -p voidcast-studio --features gpui-ui --bin voidcast-studio
```

**Optional tools for local testing / 按需补齐本地测试工具**

Built-in visuals need none of the tools below. For video files, set `VOIDCAST_FFMPEG_DIR` to the absolute path of the folder containing both `ffmpeg` and `ffprobe` before launching Studio. / 试用内置动画不需要下列工具。测试视频文件时，把 `ffmpeg` 和 `ffprobe` 放在同一目录，启动前将 `VOIDCAST_FFMPEG_DIR` 设为该目录的绝对路径。

For networking and file transfer, keep `CGO_ENABLED=0` and build both helpers. The earlier `go build ./...` checks compilation but does not save these executables. / 测试网络和文件传输时，保持 `CGO_ENABLED=0`，执行下面的命令生成两个辅助程序。前面的 `go build ./...` 只检查编译，不会留下这些程序。

```sh
go build -mod=readonly -o target/debug/ ./cmd/voidcast-network ./cmd/voidcast-transfer
```

This writes `voidcast-network` and `voidcast-transfer` (with `.exe` on Windows) beside the default debug build of Studio. If you changed Cargo’s output directory, change `-o` too. Studio checks its own `Runtime/` subdirectory and then its own directory, not `PATH`. NDI® video also needs the NDI Runtime; check **F8**.

两个辅助程序默认与调试版 Studio 同在 `target/debug/`，Windows 下带 `.exe` 后缀。若改变了 Cargo 输出目录，请同步修改 `-o`。Studio 先查自身目录下的 `Runtime/`，再查自身目录，不从 `PATH` 查找这两个程序。NDI® 视频还需要 NDI 运行库，可按 **F8** 检查。

**Spout 2 (Windows only):** In an x64 Developer PowerShell with CMake 3.24+ and Ninja, build and install the bridge beside the debug binary. The first configure downloads the pinned Spout source. / **Spout 2（仅 Windows）**：在配好 CMake 3.24+ 和 Ninja 的 x64 开发者 PowerShell 里执行以下命令，把桥接程序放到调试版 Studio 旁。首次配置会下载指定版本的 Spout 源码。

```powershell
cmake -S tools/spout -B target/spout-dev -G Ninja -DCMAKE_BUILD_TYPE=Release
cmake --build target/spout-dev --target voidcast-spout
cmake --install target/spout-dev --prefix "$PWD/target/debug"
```

**Syphon (macOS only):** The DMG build includes the Metal bridge, framework and licenses. To test locally on a Mac with a Metal desktop, build from the repository root. Set `VOIDCAST_SYPHON_ARCHIVE` to the pinned source tarball for an offline build. The size, SHA-256 and license must match `deploy/macos/syphon.py`.

**Syphon（仅 macOS）**：DMG 自带 Metal 桥接程序、框架和许可。用带图形桌面的 Mac 在仓库根目录运行下列命令，可检查同名来源选择、尺寸切换、断线和像素一致性。离线构建时，把 `VOIDCAST_SYPHON_ARCHIVE` 指向固定版本的源码压缩包。打包测试会核对文件大小、摘要和许可。

```sh
python3 -B deploy/macos/syphon.py
python3 -B tools/syphon/check.py target/native/syphon/MacOS/voidcast-syphon
python3 -B deploy/macos/test_package.py
```

### Live changes / 演出操作回归

1. Start with a bundled loop and a still. Check the preview and program output separately. / 用内置循环片段和静帧分别检查预监与主输出。
2. Repeat the changed action, including release, cancellation or loss of focus. Check that the previous frame or intended output remains available. / 重复操作，覆盖松键、取消或窗口失焦，确认主输出符合预期。
3. For performance claims, compare the same scene, GPU, resolution, refresh rate and output count. Include a baseline and the observed change. / 性能对比固定场景、显卡、分辨率、刷新率和输出数量，附优化前后数据。

### Plugins / 插件

**Marketplace:** Submit the source directory (for example, `marketplace/community.my-look/`) and the updated `marketplace/index.json`, not a built `.voidpkg`. The catalog accepts only `show-template` with the `look-v1` profile. Run these checks with Python 3.9+, then [build and test the package](docs/PLUGINS.md) in F7. / **市场投稿**：提交源码目录（如 `marketplace/community.my-look/`）和更新后的 `marketplace/index.json`，不提交打好的 `.voidpkg`。市场只收录 `show-template` 下的 `look-v1` 场景。用 Python 3.9+ 完成下列检查，再按[插件包指南](docs/PLUGINS.zh-CN.md)打包，从 F7 打开实测。

```sh
python examples/plugin/look_pack.py check
python examples/plugin/look_pack.py test
```

The SDK recognizes `wgsl-effect`, `wasm-node`, `controller-map` and `show-template`. A valid manifest alone does not demonstrate runtime support. Include a relative `entry_point`, the payload's SHA-256, license and tested Community version. Keep filesystem and network access disabled. See the [plugin exception](LICENSE-EXCEPTION-PLUGINS.md) for its scope; it does not cover changes to the host.

SDK 识别以上四类清单。清单校验通过不等于已在宿主运行。请给出相对入口、入口载荷的 SHA-256、许可和实测社区版版本。默认沙箱不开放文件系统或网络。插件许可例外不适用于宿主改动。

```sh
go test ./pkg/sdk ./internal/plugin
```
