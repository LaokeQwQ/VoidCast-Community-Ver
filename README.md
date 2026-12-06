<div align="center">
  <img src="./assets/brand/voidcast-logo.png" alt="VoidCast Brand Mark" width="140" height="140" />
  <h1>VoidCast</h1>
  <p><strong>Broadcast-Grade, Three-Tier Isolated Real-Time Visual Engine for Live Stages, Theater, and Digital Exhibitions</strong></p>
  <p>
    <code>Go 1.26 (CGO_ENABLED=0)</code> &bull;
    <code>Rust 1.95 (wgpu / wgpu-hal)</code> &bull;
    <code>Native GPU ShadCN UI (Zero WebView)</code> &bull;
    <code>Windows / Linux / macOS</code>
  </p>
</div>

---

## Overview

**VoidCast** (`github.com/LaokeQwQ/VoidCast`) is a cross-platform real-time media server, clip-matrix VJ controller, and pull-based node compositing engine engineered around one uncompromising stage requirement: **the LED wall must never go black.**

Instead of bundling a fragile monolithic process or a bloated Chromium/WebView desktop shell, VoidCast enforces a physically isolated **3-Tier Broadcast Architecture**:

| Tier | Component | Runtime | Responsibility & Blast Radius |
| :--- | :--- | :--- | :--- |
| **Tier 0** | `voidcast-presenter` | Rust 1.95 | **Freeze-Hold Output Keeper.** Zero plugins, zero video decoders, zero render graph. Latches `LastGoodFrame` in VRAM on heartbeat loss (`>3` frames), holds stage output with **0 black frames**, and performs a smooth `300–1000ms` GPU crossfade when `voidcastd` recovers. Manages EDID-bound virtual outputs and swapchain hot-plugging. |
| **Tier 1** | `voidcastd` | Go 1.26 (`CGO_ENABLED=0`) | **Headless Main Engine.** Pull-based lazy TOP/CHOP/Compute render graph, off-heap `VirtualAlloc`/`Mmap` frame arenas, pure-Go HAP/Q/Alpha/R decoding, pure-Go LTC/OSC/Art-Net 4/sACN/MIDI, `.voidproj/` WAL persistence, and `.voidpkg` WGSL/WASM sandbox. |
| **Native Core** | `voidcast-native` | Rust 1.95 `cdylib` | **Coarse-Batch Hardware Bridge.** Invoked `1–3` times/frame (`<1 µs`) via `ebitengine/purego`. Houses `wgpu`/`wgpu-hal` zero-copy external texture handles (`NT HANDLE` / `DMA-BUF` / `IOSurface`), LRU VRAM budget pool, FFmpeg HW decode bridge, `miniaudio` lock-free SPSC audio clock, and `msdfgen`. |
| **Tier 2** | `voidcast-studio` | Rust 1.95 (Native GPU UI) | **Zero-WebView ShadCN Control Surface.** Native GPU UI (`GPUI` + `gpui-component` / WCAG AA verified tokens). Connects via `AF_UNIX` control plane + Drop-Oldest SHM preview ring. Crashing `voidcast-studio` has **0ms** impact on stage output. |

---

## The 12 Non-Negotiable Redlines (R1–R12)

Every pull request and release is gated by VoidCast's engineering constitution ([`docs/architecture/REDLINES.md`](./docs/architecture/REDLINES.md)):

1. **R1 — Three-Tier Isolation & Zero-Black-Frame Freeze-Hold**: `voidcastd` crash triggers VRAM `LastGoodFrame` latch + GPU crossfade recovery; `voidcast-studio` crash has `0ms` stage impact.
2. **R2 — Zero WebView / Zero Chromium Native GPU UI**: Zero `tauri`/`wry`/`webview2`/`cef`/`webkit2gtk`; ShadCN Dark Studio (`#141413`) + Warm Light (`#faf9f5`) themes with WCAG 2.1 AA (`>= 4.5:1`) verified contrast (`#141413` foreground on `#d97757`, `#6a9bcc`, `#788c5d`).
3. **R3 — Off-Heap Data Plane & Zero-Allocation Hot Path**: Video/HAP/PCM live in OS 64KiB-aligned arenas; hot structs are pointer-free `noscan`; zero `runtime.SetFinalizer`; `0 B/op, 0 allocs/op` enforced by Go benchmarks.
4. **R4 — Go Zero-CGO & Coarse STW-Free FFI**: Mandatory `CGO_ENABLED=0`, zero `import "C"`, coarse `purego` batching (`<= 3` calls/frame), and lock-free native audio ring.
5. **R5 — Cross-Platform Zero-Copy & Hard-Capped LRU VRAM Pool**: `NT HANDLE` (Win), `DMA-BUF` (Linux), `IOSurface` + `CAMetalDisplayLink` (macOS; no `CVDisplayLink`, no forced `Mailbox`).
6. **R6 — Decoupled Multi-Output & EDID Hot-Plug Immunity**: Per-output present threads + EDID-bound virtual offscreen fallback on `Lost`/`Occluded`/`width==0`.
7. **R7 — Authoring / On-Air Dual-Mode & Pre-Flight Check**: Pre-Flight gate before On-Air; On-Air applies `GOGC=off` + `GOMEMLIMIT` and returns `ErrOnAirLocked` on structural mutations.
8. **R8 — Broadcast OS Service Priority & Anti-Kill Isolation**: OS-native service templates (`Windows Service` + DACL, `systemd` `SCHED_RR` + `OOMScoreAdjust=-1000`, `launchd` `KeepAlive`). Zero kernel hooks/rootkits.
9. **R9 — Drop-Oldest Zero-Backpressure Preview Stream**: Lock-free cross-process SHM ring (`IOSurface` on macOS) overwrites old frames if Studio stalls.
10. **R10 — Directory-Based Project Format & Atomic WAL**: `.voidproj/` modular JSON/TOML + WAL `fsync` + atomic `rename` for Git-friendly diffs and crash recovery.
11. **R11 — Sandboxed Plugin Isolation**: `.voidpkg` WGSL (Naga-checked) + WASM (fuel/memory-capped, zero fs/net by default) + SHA-256 verification.
12. **R12 — Open-Core Physical Separation & Clean Third-Party Licensing**: Zero proprietary Pro source or closed SDK binaries (`NDI`, etc.) in the public repo; GPLv2+ Ableton Link isolated in an external optional sidecar.

---

## Open-Core Boundary (CE vs Pro)

VoidCast Community Edition (this repository) is licensed under **GNU AGPL-3.0 + Commercial Dual-License** ([`LICENSE`](./LICENSE)) with an explicit **`.voidpkg` Plugin Exception** ([`LICENSE-EXCEPTION-PLUGINS.md`](./LICENSE-EXCEPTION-PLUGINS.md)). Proprietary **VoidCast Pro** modules live exclusively in a separate private repository and integrate cleanly through [`pkg/prohook`](./pkg/prohook) — see [`docs/architecture/OPEN_CORE_BOUNDARY.md`](./docs/architecture/OPEN_CORE_BOUNDARY.md).

| Capability | VoidCast CE (Open Source) | VoidCast Pro (Commercial Subscription) |
| :--- | :--- | :--- |
| **Crash Freeze-Hold & Crossfade** | Single primary output freeze-hold + Studio isolation | Full multi-output freeze-hold, OS service installer, black-box diagnostics |
| **Layers & Outputs** | Up to **4 active layers** & **2 logical outputs** (max 4K60) | Unlimited layers, 8K/ultrawide matrix, 10-bit HDR LED pipeline |
| **Playback & Sync** | Clip matrix + sliding Deck pre-warm | Multi-track nonlinear timeline, Cue List, SMPTE LTC / PTP genlock |
| **Render Graph & Plugins** | Pull-based TOP/CHOP + WGSL + `.voidpkg` WASM sandbox | Nested subgraphs, Compute nodes, isolated FFGL 2.2 subprocess bridge |
| **Mapping & Laser** | 4-corner perspective warp | Multi-projector 3D edge-blend warp, glTF camera calibration, ILDA laser |
| **Redundancy & Licensing** | `ClusterSyncHook` no-op interface; no license required | Active-Active/Standby sync + offline Ed25519 lease (**30-day venue grace period**) |

---

## Quick Start & Redline Verification

### Prerequisites
- **Go**: `1.26+` (`CGO_ENABLED=0` enforced)
- **Rust**: `1.95+` (`cargo` workspace)

### 1. Build & Verify Go Engine (`CGO_ENABLED=0` + Zero-Alloc Gate)
```powershell
$env:CGO_ENABLED="0"
go build ./...
go test -v ./...
go test -bench=. -benchmem ./internal/arena ./internal/graph ./internal/sync ./pkg/protocol
```

### 2. Build & Verify Rust Workspace (Native Core, Presenter, Studio)
```powershell
cargo test --workspace
cargo build -p voidcast-native -p voidcast-presenter -p voidcast-studio
```

### 3. Cross-Language Native GPU Probe & Component Self-Tests
```powershell
# Windows (adjust shared library extension to .so on Linux / .dylib on macOS)
go run ./cmd/voidcastd --probe-native=target/debug/voidcast_native.dll
./target/debug/voidcast-presenter.exe --self-test
./target/debug/voidcast-studio.exe --self-test
```

---

## Architecture & Contracts
- [`docs/architecture/REDLINES.md`](./docs/architecture/REDLINES.md) — Complete R1–R12 specifications and automated CI gates
- [`docs/architecture/OPEN_CORE_BOUNDARY.md`](./docs/architecture/OPEN_CORE_BOUNDARY.md) — `pkg/prohook` boundary and Ed25519 offline lease design
- [`docs/architecture/IPC_PROTOCOL.md`](./docs/architecture/IPC_PROTOCOL.md) — `AF_UNIX` control plane, 64-byte telemetry frame, SHM Ring & `IOSurface` handoff
- [`proto/voidcast/v1/`](./proto/voidcast/v1/) — Protobuf v3 contracts (`control.proto`, `telemetry.proto`, `presenter.proto`)
- [`deploy/`](./deploy/) — Broadcast-grade Windows Service, Linux `systemd`, and macOS `launchd` templates
- [`NOTICE`](./NOTICE) — Mandatory NDI® trademark notice and third-party license attributions
