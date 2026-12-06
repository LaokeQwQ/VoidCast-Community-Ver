# VoidCast Architecture Redlines (R1–R12)

> **Status**: Enforced Engineering Constitution (Phase 0 Baseline)  
> **Scope**: All binaries, crates, packages, deployment manifests, and pull requests in `github.com/LaokeQwQ/VoidCast-Community-Ver`

Any code change, dependency addition, or architectural shortcut that violates any of the 12 non-negotiable redlines below **must be rejected** by automated CI (`ci-redlines.yml`) and architecture review.

---

## R1 — Three-Tier Physical Isolation & Zero-Black-Frame Freeze-Hold

- **Requirement**: VoidCast is physically split into three isolated OS processes:
  - **Tier 0 (`voidcast-presenter`)**: Ultra-thin Rust output keeper. Contains **zero** plugins, **zero** video decoders, **zero** render graph, and **zero** WebView/UI runtime.
  - **Tier 1 (`voidcastd`)**: Headless Go engine (`CGO_ENABLED=0`) paired with the thin `voidcast-native` Rust `cdylib` (`wgpu` / `wgpu-hal` + HW decode + `miniaudio` + `msdfgen`).
  - **Tier 2 (`voidcast-studio`)**: Native GPU ShadCN UI client.
- **Failure Isolation**:
  - When `voidcastd` crashes, panics, or misses heartbeat/fence deadlines for `> 3` consecutive frames (configurable), `voidcast-presenter` immediately latches `LastGoodFrame` in VRAM and re-presents it on every VSync with **0 black frames**.
  - When the OS supervisor respawns `voidcastd` and a new shared texture handle signals ready, `voidcast-presenter` executes a smooth GPU crossfade (`smoothstep`, configurable `300–1000ms`, default `500ms`) back to live output.
  - Crashing or killing `voidcast-studio` has **0ms** impact on stage output.
- **Automated Verification**:
  - `cargo test -p voidcast-presenter` verifies `FreezeHold` latching, zero black frame transitions, and monotonic `0.0 -> 1.0` crossfade math.
  - Chaos integration gate (M0+): `SIGKILL` / `TerminateProcess` injected against `voidcastd` confirms uninterrupted frame presentation and smooth recovery.

---

## R2 — Zero WebView / Zero Chromium Native GPU UI

- **Requirement**: `voidcast-studio` MUST render natively on the GPU (`GPUI` + `gpui-component` / native GPU primitives). It MUST NOT depend on `WebView2`, `WKWebView`, `WebKitGTK`, `Electron`, `Chromium`, `CEF`, `tauri`, or `wry`.
- **Visual & Accessibility Standards**:
  - Implements ShadCN Dark Studio (`#141413` background, `#1c1c1a` card, `#242421` popover, `#2e2e2a` border) + Warm Light Rehearsal (`#faf9f5` background, `#e8e6dc` card) themes.
  - Modern radius scale: `4px` badge, `6px` control, `8px` panel.
  - **Mandatory WCAG 2.1 AA (`>= 4.5:1`) Contrast**: Filled accent tokens (`primary #d97757`, `preview #6a9bcc`, `signal-ok #788c5d`) MUST pair with dark foreground `#141413` (achieving `5.90:1`, `6.30:1`, `5.01:1`), never `#faf9f5` (`2.96:1`, `2.78:1`, `3.49:1` — fail).
- **Automated Verification**:
  - CI scans `Cargo.toml`, `Cargo.lock`, and `crates/` for forbidden crates (`tauri`, `wry`, `webview2`, `cef`, `webkit2gtk`, `electron`).
  - `cargo test -p voidcast-studio` executes sRGB linearized WCAG 2.1 contrast assertions across every semantic token pair and explicitly asserts `#faf9f5` on accent colors fails AA.

---

## R3 — Off-Heap Data Plane & Zero-Allocation Hot Path

- **Requirement**:
  - Video pixel buffers, HAP compressed blocks, GPU staging slabs, and audio PCM MUST reside outside the Go garbage-collected heap in OS off-heap arenas (`VirtualAlloc`/`VirtualFree` on Windows, `mmap`/`munmap` on Unix, `64 KiB` aligned).
  - Hot-path structs (`internal/arena`, `internal/graph`, `internal/sync`, `pkg/protocol`) MUST be pointer-free `noscan` value types (integer slot IDs, fixed byte arrays, zero Go pointers/slices/interfaces/maps) so Go 1.26 Green Tea GC skips their spans in `O(1)`.
  - `runtime.SetFinalizer` is **strictly forbidden** in `pkg/` and `internal/`. Off-heap slots and GPU resources use explicit atomic refcounting + GPU fence-delayed reclamation (`ReleaseAfterFence` / `CompleteFence`).
- **Automated Verification**:
  - Static grep CI gate fails if `runtime.SetFinalizer` appears in `pkg/` or `internal/`.
  - `go test -bench=. -benchmem ./internal/arena ./internal/graph ./internal/sync ./pkg/protocol` MUST report `0 B/op` and `0 allocs/op` on hot-path benchmarks (`testing.AllocsPerRun == 0`).

---

## R4 — Go Zero-CGO & Coarse STW-Free FFI Boundary

- **Requirement**:
  - All Go builds and tests run with `CGO_ENABLED=0`. `import "C"` is **strictly forbidden** anywhere in the repository.
  - Go communicates with `voidcast-native` (`cdylib`) exclusively via `github.com/ebitengine/purego` using coarse-grained batch submissions (`<= 3` FFI crossings per frame, `< 1 µs` overhead) and verified C-ABI handshake (`voidcast_abi_version() == 0x00010000`).
  - OS real-time audio callbacks MUST NOT re-enter the Go runtime (avoiding GC STW stalls); `miniaudio` writes into a native lock-free SPSC ring buffer inside `voidcast-native`.
- **Automated Verification**:
  - CI matrix runs `CGO_ENABLED=0 go build ./...` and `CGO_ENABLED=0 go test ./...` on Windows, Linux, and macOS.
  - Static check fails on any `import "C"` in `cmd/`, `pkg/`, or `internal/`.
  - Cross-language smoke test runs `voidcastd --probe-native=<cdylib>` and validates ABI `0x00010000` + real GPU enumeration.

---

## R5 — Cross-Platform Zero-Copy Texture Sharing & Hard-Capped LRU VRAM Pool

- **Requirement**:
  - Stage textures pass between `voidcast-native` and `voidcast-presenter` via OS-native zero-copy external handles:
    - Windows: DX12/Vulkan `NT HANDLE` + Timeline Semaphore (pinned to discrete GPU; bounded NVDEC session pool).
    - Linux: Vulkan `DMA-BUF` fd with explicit multi-plane format modifiers.
    - macOS: Metal `IOSurface` + `CAMetalDisplayLink` (deprecated `CVDisplayLink` and forced `PresentMode::Mailbox` are prohibited).
  - GPU memory allocations MUST respect a user-configurable hard VRAM cap managed by an LRU eviction pool. HAP (`Hap1`/`Hap5`/`HapY`/`HapM`/`HapA`/`Hap7`/`HapH`) compressed DXT/BC1–BC7 blocks upload directly without CPU RGBA expansion.
- **Automated Verification**:
  - `crates/voidcast-abi` compile-time & unit tests assert `ExternalHandleKind` and `ExternalTextureDesc` layout (`48` bytes).
  - `crates/voidcast-native` unit tests verify hard-capped LRU VRAM eviction and zero-leak accounting.

---

## R6 — Decoupled Multi-Output & EDID Hot-Plug Immunity

- **Requirement**:
  - Physical outputs MUST NOT be serialized in a single blocking `Fifo` VSync loop; Master Composition is decoupled from per-output present threads.
  - Logical outputs bind to physical displays by EDID/port identity. On `Suboptimal`, `Occluded`, `Outdated` (including `width == 0 || height == 0` minimize guard), or `Lost`, the output transitions cleanly to virtual offscreen clocking with zero frame drops and reattaches `< 1s` on reconnect.
- **Automated Verification**:
  - `cargo test -p voidcast-presenter` validates all swapchain state transitions (`Success`, `Suboptimal`, `Occluded`, `Timeout`, `Outdated`, `Lost -> OffscreenVirtual -> ReattachByEdid`) and macOS present-mode constraints.

---

## R7 — Authoring / On-Air Dual-Mode & Pre-Flight Check

- **Requirement**:
  - Entering `On-Air` mode requires passing `PreFlightReport` (assets verified, WGSL shaders compiled, EDID targets online, VRAM within budget, master clock locked).
  - `On-Air` mode switches Go runtime GC (`runtime/debug`) to `GOGC=off` (`-1`) with a generous `GOMEMLIMIT` headroom, disables non-stage preview cooking and background transcodes, and locks graph/layer/slice topology (`ErrOnAirLocked` on structural mutations). Live performance controls (clip triggers, faders, BPM, OSC) and two-step confirmed `HotFixOverlay` calibration remain permitted.
- **Automated Verification**:
  - `go test ./internal/state ./internal/runtimecfg` validates Pre-Flight gating, `ErrOnAirLocked` enforcement, and `GOGC=-1` profile transitions.

---

## R8 — Broadcast OS Service Priority & Anti-Kill Isolation

- **Requirement**:
  - No kernel drivers or rootkits. Show-time resilience uses sanctioned OS service controls:
    - Windows: Service + restricted non-admin `PROCESS_TERMINATE` DACL + SCM `0ms` restart + `HIGH_PRIORITY_CLASS` / MMCSS.
    - Linux: `systemd` dedicated unprivileged service UID + `CPUSchedulingPolicy=rr` + `OOMScoreAdjust=-1000` + `Restart=always` / `RestartSec=0`.
    - macOS: `launchd` `LaunchDaemon` with `KeepAlive` and real-time time-constraint scheduling hooks.
  - `On-Air` mode suppresses system sleep/display-off and guards exit hotkeys (`Alt+F4` / `Cmd+Q`).
- **Automated Verification**:
  - Deploy templates in `deploy/windows/`, `deploy/linux/`, and `deploy/macos/` are audited for required priority, restart, and DACL directives.

---

## R9 — Drop-Oldest Zero-Backpressure Preview Stream

- **Requirement**:
  - Live Program, Preview, and 4×4 Multiview Atlas streams from `voidcastd`/`voidcast-native` to `voidcast-studio` use a lock-free cross-process SHM BGRA ring (`ShmRingHeader`, magic `0x56435331`, `64` bytes; `IOSurface` preferred on macOS) with **Drop-Oldest** overwrite semantics.
  - If `voidcast-studio` stalls, pauses, or disconnects, old preview slots are overwritten without ever blocking `voidcastd` or `voidcast-presenter`.
- **Automated Verification**:
  - `crates/voidcast-abi` verifies `ShmRingHeader` atomic slot/sequence operations and 64-byte layout; `crates/voidcast-studio` tests non-blocking Drop-Oldest polling.

---

## R10 — Directory-Based Project Format & Atomic WAL

- **Requirement**:
  - Monolithic opaque binary or single-XML show files are forbidden. `.voidproj/` uses modular human-diffable JSON/TOML subdirectories (`project.json`, `decks/`, `graph/`, `outputs/`) paired with an append-only `wal.log`.
  - Saves flush via `fsync` and atomic temp-file `rename` so power loss or mid-write crashes replay cleanly from WAL with zero project corruption.
- **Automated Verification**:
  - `go test ./internal/project` includes crash-truncation fault-injection tests confirming atomic recovery.

---

## R11 — Sandboxed Plugin Isolation (`.voidpkg`)

- **Requirement**:
  - Community `.voidpkg` plugins (`wgsl-effect`, `wasm-node`, `controller-map`, `show-template`) require SHA-256 verification, static Naga WGSL validation, and Wasmtime fuel + memory hard caps with **default zero filesystem and zero network permissions**.
  - Legacy C++ FFGL 2.2 plugins (VoidCast Pro, `github.com/LaokeQwQ/VoidCast-Pro`) run exclusively in isolated child processes over shared GPU texture handles so plugin crashes degrade gracefully to pass-through.
- **Automated Verification**:
  - `go test ./pkg/sdk ./internal/plugin` validates permission denials, SHA-256 verification, and sandbox limits.

---

## R12 — Open-Core Physical Separation & Third-Party License Hygiene

- **Requirement**:
  - The public `VoidCast-Community-Ver` repository (`AGPL-3.0 + Commercial Dual-License + .voidpkg Exception`) MUST NOT contain proprietary `VoidCast-Pro` business implementations; it exposes only the clean `pkg/prohook` contract with `CEProvider` defaults.
  - Proprietary third-party binaries (`*.dll`, `*.so`, `*.dylib`, including NDI SDK libraries) MUST NOT be committed to git. NDI is loaded dynamically at runtime via `NDI_RUNTIME_DIR_V6` / `NDI_RUNTIME_DIR_V5` with mandatory Vizrt NDI AB trademark attribution in `NOTICE`.
  - GPLv2+ Ableton Link MUST remain isolated in an optional external sidecar process (`voidcast-link-bridge`), never statically or dynamically linked into core binaries.
- **Automated Verification**:
  - CI checks that zero `*.dll`, `*.so`, `*.dylib`, `*.lib`, or `*.a` files are tracked in git, verifies `NOTICE` contains the NDI® attribution, and audits `Cargo.lock` / `go.mod` for forbidden licenses or Pro package leaks.
