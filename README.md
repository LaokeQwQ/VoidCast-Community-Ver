<div align="center">
  <img src="./assets/brand/voidcast-logo.png" alt="VoidCast Brand Mark" width="140" height="140" />
  <h1>VoidCast (Community Edition)</h1>
  <p><strong>Broadcast-Grade, Three-Tier Isolated Real-Time Visual Engine for Live Stages, Theater, and Digital Exhibitions</strong></p>
  <p>
    <a href="README.md">English</a> | <a href="README.zh-CN.md">简体中文</a>
  </p>
</div>

---

## Overview

**VoidCast** (`github.com/LaokeQwQ/VoidCast-Community-Ver`) is a cross-platform real-time media server, clip-matrix VJ controller, and pull-based node compositing engine built for Windows, Linux, and macOS. It is engineered around one non-negotiable stage requirement: the stage LED wall must never go black during a live performance, regardless of engine faults, UI stalls, or display cable hot-plugs.

Instead of running media decoding, node evaluation, control interfaces, and physical video presentation inside a single fragile process, VoidCast enforces physical isolation across three cooperating OS processes. Tier 0 (`voidcast-presenter`) acts as an ultra-thin output keeper that latches the last good GPU frame in VRAM and smoothly crossfades back to live video whenever the engine restarts. Tier 1 (`voidcastd`, paired with the thin `voidcast-native` hardware library) drives the headless pull-based render graph, off-heap memory arenas, and show protocols. Tier 2 (`voidcast-studio`) delivers a native GPU ShadCN-styled desktop control surface with zero WebView or Chromium runtime overhead.

This public repository hosts **VoidCast Community Edition (CE)** under an Open-Core dual-license model. Proprietary commercial capabilities—including active-active dual-machine failover, multi-projector curved warping, nonlinear timeline genlock, ILDA laser output, and offline Ed25519 venue licensing—are physically separated in [`github.com/LaokeQwQ/VoidCast-Pro`](https://github.com/LaokeQwQ/VoidCast-Pro) and integrate through the open `pkg/prohook` boundary.

## Why VoidCast?

Live visual operators, touring VJs, and theater systems integrators have long been forced into an artificial compromise between clip-playback media servers that suffer from legacy OpenGL bottlenecks and annual renewal fees, and general-purpose node environments that lack a live show deck, stutter under Python GIL locks, and store shows in opaque binary files. VoidCast bridges that gap by combining immediate clip-matrix performance ergonomics, pull-based lazy TOP/CHOP node cooking, true zero-copy GPU texture sharing across all three desktop operating systems, and transparent directory-based show files built for Git collaboration.

| Stage Pain Point | Resolume Arena + Wire | TouchDesigner | VoidCast (CE + Pro) |
| :--- | :--- | :--- | :--- |
| **3-Year Cost & Renewal Tax** | High upfront license + annual update renewal required for new builds | High Commercial/Pro seat pricing + annual update subscription | **CE free & open-source (AGPL-3.0)**; Pro offers predictable commercial subscription with zero plugin tax |
| **Single-Process Crash & Plugin Blast Radius** | Monolithic app; bad FFGL plugin or driver fault blacks out the stage immediately | Monolithic `.toe` process; GPU/Python stall or crash drops output | **3-Tier physical isolation**: `voidcast-presenter` latches `LastGoodFrame` (0 black frames) + `300–1000ms` GPU crossfade; UI crash has `0ms` stage impact |
| **OpenGL Legacy / Python GIL Bottlenecks** | Legacy OpenGL pipeline limits modern compute & multi-GPU scaling | Single-threaded Python GIL stalls main cook loop during logic spikes | **Modern `wgpu` (DX12 / Vulkan / Metal 3)** + zero-CGO Go `CGO_ENABLED=0` + `GOGC=off` On-Air execution & 0-alloc hot path |
| **HDMI / DP Hot-Plug Blackouts** | Display disconnect often freezes composition or scrambles slice outputs | Output window loss stalls swapchain or requires manual recovery | **EDID-bound per-output present threads** transition cleanly to virtual offscreen clocking and reattach in `<1s` |
| **VRAM Leaks & Deck Switching Stutter** | Unbounded deck textures risk VRAM thrashing on 4–8 GB GPUs | Unmanaged TOP caches spike memory on scene switches | **Hard-capped LRU VRAM budget pool** + OS 64 KiB off-heap arenas + sliding deck pre-warm |
| **Giant XML / Binary `.toe` Git Hostility** | Monolithic `.avc` XML composition files resist diffing and merge review | Opaque binary `.toe` files cannot be diffed, merged, or audited | **Modular `.voidproj/` directory format** (JSON/TOML) + CRC32 WAL `fsync`/`rename` recovery; natively Git-diffable |
| **Missing CJK MSDF & Native Timeline** | Weak dynamic CJK typography and limited nonlinear cue timeline | No built-in VJ deck or native MSDF CJK subtitle pipeline | **Pure-Go HarfBuzz (`typesetting`) + async `msdfgen`** crisp 800%-zoom CJK titles + Pro nonlinear timeline & SMPTE/PTP genlock |
| **Dual-Machine HA Failover** | Relies on external SDI/matrix switchers with manual cutover | Custom scripts required; no built-in broadcast hot-standby contract | **Built-in `ClusterSyncHook` contract** (Pro: Active-Active / Active-Standby heartbeat & deterministic failover) |
| **Linux Media Server Gap** | Windows & macOS only; no native Linux media server support | Windows & macOS only (no Linux Desktop/Engine release) | **Tier-1 native Linux support** (`Vulkan` + `DMA-BUF` + `systemd` `SCHED_RR` & `OOMScoreAdjust=-1000`) |
| **WebView / Chromium Bloat** | Heavy legacy desktop framework / external web tooling | Custom UI renders inside heavy main process | **100% native GPU ShadCN UI (`GPUI`)**: zero Electron, zero WebView2, zero Chromium |
| **Closed Plugin Marketplace Fees** | Closed binary FFGL ecosystem & Wire marketplace lock-in | Proprietary `.tox` commercial barriers | **Explicit `.voidpkg` AGPL plugin exception**: creators publish/sell WGSL & sandboxed WASM plugins with **0% fee** |

---

## Interface Preview

Captured directly from the live `1600×960` native GPU **`voidcast-studio`** Resolume Arena-class industrial workstation (`GPUI 0.2.2` + `wgpu 31.0.1` DX12 on NVIDIA GeForce RTX 3050 — zero WebView, zero Chromium, with real local `.mp4`/`.mov`/`.hap`/`.gif`/`.png` GPU texture compositing, real `midir` OS hardware MIDI Learn & LED feedback, live UDP **Pioneer Pro DJ Link / Denon StageLinQ / OSC / Art-Net** listeners, real GPU 4-corner projective slice warping + physical multi-monitor fullscreen Stage Output Window, embedded Windows PE/HWND icon, and `zh-CN` / `en-US` live i18n).

### Engine Boot Splash Animation

![VoidCast Studio Animated Splash Screen](./assets/screenshots/voidcast-splash.png)

### Resolume Arena-Class Native Industrial Workstation (4×10 Matrix, Real Local Media GPU Textures, Live Pro DJ Link / StageLinQ Booth)

![VoidCast Studio Authoring Mode](./assets/screenshots/voidcast-studio-authoring.png)

### On-Air Lock + Interactive Advanced Output 4-Corner Slice Warp + Live MIDI Shortcut Mapping Overlay

![VoidCast Studio On-Air Locked Mode](./assets/screenshots/voidcast-studio-onair.png)

---

## Architecture & The 12 Redlines

VoidCast isolates stage presentation, engine orchestration, and UI rendering behind strict cross-process boundaries:

| Tier | Binary / Library | Runtime | Core Responsibility |
| :--- | :--- | :--- | :--- |
| **Tier 0** | `voidcast-presenter` | Rust 1.95 | Freeze-hold output keeper (`LastGoodFrame` latch, smoothstep crossfade recovery, EDID virtual outputs). Zero plugins, decoders, or render graphs. |
| **Tier 1** | `voidcastd` | Go 1.26 (`CGO_ENABLED=0`) | Headless visual engine: pull-based lazy TOP/CHOP graph, 64 KiB off-heap arenas, pure-Go HAP decoder, LTC/OSC/Art-Net/sACN/MIDI, `.voidproj/` WAL, `.voidpkg` sandbox. |
| **Native Bridge** | `voidcast-native` | Rust 1.95 `cdylib` | Coarse-batch hardware core (`<= 3` `purego` calls/frame, `<1 µs`): `wgpu` zero-copy external textures (`NT HANDLE` / `DMA-BUF` / `IOSurface`), LRU VRAM pool, FFmpeg HW decode, `miniaudio` SPSC clock, `msdfgen`. |
| **Tier 2** | `voidcast-studio` | Rust 1.95 (Native GPU UI) | Zero-WebView ShadCN Dark Studio (`#141413`) / Warm Light (`#faf9f5`) control client consuming `AF_UNIX` commands, 64-byte `TelemetryFrame64`, and Drop-Oldest SHM preview rings. |

All code and CI checks enforce the **12 Non-Negotiable Redlines (R1–R12)** documented in [`docs/architecture/REDLINES.md`](./docs/architecture/REDLINES.md):
- **R1–R2**: Three-tier freeze-hold isolation; zero WebView/Chromium crates; WCAG 2.1 AA (`>= 4.5:1`) verified UI contrast.
- **R3–R4**: Off-heap data plane (`noscan` value structs, zero `runtime.SetFinalizer`, `0 B/op` hot-path benchmarks); mandatory `CGO_ENABLED=0` and zero `import "C"`.
- **R5–R6**: Native zero-copy GPU texture handles + hard-capped LRU VRAM pool; decoupled per-output present loops + EDID hot-plug recovery.
- **R7–R8**: Pre-Flight gated `On-Air` mode (`GOGC=off`, `ErrOnAirLocked`); broadcast OS service templates (`deploy/windows/`, `deploy/linux/`, `deploy/macos/`).
- **R9–R10**: Drop-Oldest SHM preview ring (`IOSurface` on macOS) with zero stage backpressure; `.voidproj/` directory projects with atomic WAL recovery.
- **R11–R12**: Sandboxed `.voidpkg` WGSL/WASM plugins; physical Open-Core separation, zero committed NDI/proprietary binaries, and GPLv2+ Ableton Link sidecar isolation.

---

## Open-Core Boundary (`VoidCast-Community-Ver` vs `VoidCast-Pro`)

| Capability Domain | VoidCast CE (`VoidCast-Community-Ver`) | VoidCast Pro ([`VoidCast-Pro`](https://github.com/LaokeQwQ/VoidCast-Pro)) | Contract (`pkg/prohook`) |
| :--- | :--- | :--- | :--- |
| **Layers & Graph** | Up to **4 active layers**; flat graph | Unlimited layers + nested subgraphs | `LayerCap` |
| **Outputs & Color** | Up to **2 logical outputs** (max 4K60 SDR) | Unlimited output matrix, 8K/ultrawide, 10-bit HDR10 LED | `OutputCap` |
| **Crash Recovery** | Single primary output freeze-hold + UI isolation | Multi-output freeze-hold, OS anti-kill service installer, black-box telemetry | `voidcast-presenter` |
| **Playback & Sync** | Clip matrix + sliding Deck pre-warm | Nonlinear multi-track timeline, Cue List, SMPTE LTC / PTP genlock | Engine / `internal/sync` |
| **Mapping & Laser** | Single-slice 4-corner perspective warp | Multi-projector curved warp/edge-blend, 3D glTF calibration, ILDA laser | `MappingHook`, `LaserHook` |
| **Legacy Plugins** | `.voidpkg` WGSL + WASM fuel sandbox | Out-of-process isolated C++ FFGL 2.2 bridge | `FFGLBridgeHook` |
| **High Availability & Licensing** | Standalone mode; no license required | Active-Active / Standby failover + offline Ed25519 lease (**30-day venue grace**) | `ClusterSyncHook`, `LicenseLease` |

See [`docs/architecture/OPEN_CORE_BOUNDARY.md`](./docs/architecture/OPEN_CORE_BOUNDARY.md) and [`docs/architecture/IPC_PROTOCOL.md`](./docs/architecture/IPC_PROTOCOL.md) for contract details.

---

## Quick Start & Redline Verification

```powershell
# 1. Go Engine: CGO_ENABLED=0 build, unit tests, and 0-alloc hot-path benchmarks
$env:CGO_ENABLED="0"
go build ./...
go test -v ./...
go test -bench=. -benchmem ./internal/arena ./internal/graph ./internal/sync ./internal/deck ./internal/mod ./pkg/protocol

# 2. Rust Workspace: ABI layout, native core, presenter, and studio WCAG/On-Air tests
cargo test --workspace
cargo build -p voidcast-native -p voidcast-presenter -p voidcast-studio

# 3. Cross-language hardware GPU probe & component self-tests (Windows paths shown)
go run ./cmd/voidcastd --probe-native=target/debug/voidcast_native.dll
./target/debug/voidcast-presenter.exe --self-test
./target/debug/voidcast-studio.exe --self-test
```

---

## Tech Stack

- **Tier 1 Control & Render Graph Engine**: Go `1.26+` (`CGO_ENABLED=0`, Green Tea GC with `GOGC=off` On-Air mode, `noscan` off-heap arenas via `golang.org/x/sys`, coarse `ebitengine/purego` FFI, pure-Go HAP decoder, `go-text/typesetting` HarfBuzz shaping)
- **Tier 0 Presenter & Native Hardware Core**: Rust `1.95+` (`wgpu` / `wgpu-hal` over DX12 / Vulkan / Metal 3, `NT HANDLE` / `DMA-BUF` / `IOSurface`, FFmpeg HW decode bridge, `miniaudio` lock-free SPSC audio clock, `msdfgen` glyph rasterizer)
- **Tier 2 Native Desktop UI**: Rust native GPU rendering (`GPUI` + `gpui-component` ShadCN tokens with WCAG 2.1 AA contrast verification, zero WebView/Chromium)
- **IPC & Contracts**: `AF_UNIX` length-prefixed Protobuf v3 (`proto/voidcast/v1/`), fixed 64-byte `TelemetryFrame64`, Drop-Oldest 64-byte `ShmRingHeader`, and 48-byte `ExternalTextureDesc`
- **CI & Deployment**: GitHub Actions 3-OS redline matrix (`.github/workflows/ci-redlines.yml`), Dependabot (`.github/dependabot.yml`), Windows Service DACL, Linux `systemd` (`SCHED_RR`), and macOS `launchd` templates (`deploy/`)

---

**License & Trademarks**: VoidCast Community Edition is licensed under **GNU AGPL-3.0 + Commercial Dual-License** ([`LICENSE`](./LICENSE)) with an explicit **`.voidpkg` Plugin Exception** ([`LICENSE-EXCEPTION-PLUGINS.md`](./LICENSE-EXCEPTION-PLUGINS.md)). NDI® is a registered trademark of Vizrt NDI AB — see [`NOTICE`](./NOTICE) for full attributions and GPLv2+ Ableton Link sidecar isolation terms.
