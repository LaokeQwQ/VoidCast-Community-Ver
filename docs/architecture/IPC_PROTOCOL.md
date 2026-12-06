# VoidCast IPC, Telemetry & Shared-Memory Protocol

> **Repository**: `github.com/LaokeQwQ/VoidCast-Community-Ver`  
> **Cross-Language Contracts**:
> - Go: [`pkg/protocol/telemetry.go`](../../pkg/protocol/telemetry.go) & `internal/ipc`
> - Rust: [`crates/voidcast-abi/src/lib.rs`](../../crates/voidcast-abi/src/lib.rs)
> - Protobuf: [`proto/voidcast/v1/`](../../proto/voidcast/v1/)

VoidCast separates control messaging, high-frequency telemetry, live preview frames, and stage GPU textures into four purpose-built channels so UI stalls or disconnects never affect stage rendering.

---

## 1. Control Plane (`AF_UNIX` + Protobuf)

- **Transport**: Cross-platform `AF_UNIX` stream sockets (`net.Listen("unix", ...)` on Go 1.26; `std::os::unix::net` / Windows `AF_UNIX` via Winsock2 on Rust).
  - Windows socket path: `%LOCALAPPDATA%\VoidCast\run\voidcastd.sock` (or `%ProgramData%\VoidCast\run\voidcastd.sock` when running as a Windows Service).
  - Linux socket path: `/run/voidcast/voidcastd.sock` (system service) or `$XDG_RUNTIME_DIR/voidcast/voidcastd.sock` (user session).
  - macOS socket path: `/var/run/voidcast/voidcastd.sock` (LaunchDaemon) or `$TMPDIR/voidcastd.sock` (user session).
- **Framing**:
  ```text
  +-------------------+-------------------+---------------------------+
  | length (u32 LE)   | msg_type (u16 LE) | flags (u16 LE)            |
  +-------------------+-------------------+---------------------------+
  | payload (protobuf v3 encoded message, `length` bytes)             |
  +-------------------------------------------------------------------+
  ```
  - `msg_type` partitions envelopes across `control.proto` (`0x01xx`), `telemetry.proto` (`0x02xx`), and `presenter.proto` (`0x03xx`).
  - Maximum control frame size: `16 MiB` (`16 * 1024 * 1024` bytes) to bound socket memory.

---

## 2. 60Hz Fixed-Size Binary Telemetry (`TelemetryFrame64`)

High-frequency telemetry (FPS, frame time, GPU time, VRAM usage, audio clock, BPM, health flags) bypasses Protobuf serialization entirely and streams as a **cache-line-aligned 64-byte little-endian struct** (`unsafe.Sizeof == 64`, `#[repr(C)]`, `align == 8`), guaranteeing **0 B/op, 0 allocs/op** on both Go and Rust sides.

| Offset | Size | Field (Go / Rust) | Type | Description |
| :--- | :--- | :--- | :--- | :--- |
| `0` | `4` | `Magic` / `magic` | `uint32` | `0x56435431` (`"VCT1"` in little-endian) |
| `4` | `2` | `Version` / `version` | `uint16` | Protocol version (`1`) |
| `6` | `2` | `Mode` / `mode` | `uint16` | `0` = Authoring, `1` = OnAir, `2` = HotFixOverlay |
| `8` | `8` | `FrameSeq` / `frame_seq` | `uint64` | Monotonic rendered composition frame sequence |
| `16` | `4` | `FrameTimeUs` / `frame_time_us` | `uint32` | Total CPU+submit frame duration (microseconds) |
| `20` | `4` | `GpuTimeUs` / `gpu_time_us` | `uint32` | GPU pass execution duration (microseconds) |
| `24` | `4` | `VramUsedMB` / `vram_used_mb` | `uint32` | Current LRU VRAM pool usage (MiB) |
| `28` | `4` | `VramLimitMB` / `vram_limit_mb` | `uint32` | Configured hard VRAM budget cap (MiB) |
| `32` | `8` | `AudioClockNs` / `audio_clock_ns` | `uint64` | Monotonic lock-free `miniaudio` master sample clock (ns) |
| `40` | `4` | `MasterBpmX100` / `master_bpm_x100` | `uint32` | Master tempo in hundredths of BPM (e.g. `12850` = `128.50` BPM) |
| `44` | `2` | `ActiveLayers` / `active_layers` | `uint16` | Currently active composition layers |
| `46` | `2` | `DroppedFrames` / `dropped_frames` | `uint16` | Cumulative missed deadline count |
| `48` | `4` | `HealthFlags` / `health_flags` | `uint32` | Bitmask (`1<<0` ClockLocked, `1<<1` EdidAllOnline, `1<<2` VramWithinLimit, `1<<3` PresenterLinked) |
| `52` | `12` | `Reserved` / `reserved` | `[12]byte` | Zero-padded reserved bytes for forward compatibility |

---

## 3. Drop-Oldest SHM Preview Ring (`ShmRingHeader`, Redline R9)

`voidcastd` / `voidcast-native` publishes Program, Preview, and 4×4 Multiview Atlas thumbnails to `voidcast-studio` via a lock-free cross-process shared-memory ring (`CreateFileMappingW`/`MapViewOfFile` on Windows; `shm_open`/`memfd_create` + `mmap` on Linux; `IOSurface` preferred on macOS with SHM fallback).

### Header Layout (64 Bytes, `#[repr(C)]`, `align == 8`)

| Offset | Size | Field | Type | Description |
| :--- | :--- | :--- | :--- | :--- |
| `0` | `4` | `magic` | `u32` | `0x56435331` (`"VCS1"`) |
| `4` | `4` | `version` | `u32` | Ring layout version (`1`) |
| `8` | `4` | `slot_count` | `u32` | Number of frame slots (default `3` for triple-buffered Drop-Oldest) |
| `12` | `4` | `width` | `u32` | Frame width in pixels |
| `16` | `4` | `height` | `u32` | Frame height in pixels |
| `20` | `4` | `stride` | `u32` | Row byte stride (`>= width * 4`) |
| `24` | `4` | `pixel_format` | `u32` | `1` = BGRA8, `2` = RGBA8, `3` = NV12, `4` = P010 |
| `28` | `4` | `active_slot` | `AtomicU32` | Index of most recently completed slot (`0..slot_count-1`) |
| `32` | `8` | `write_seq` | `AtomicU64` | Monotonic frame sequence published by producer (`Release` store) |
| `40` | `4` | `flags` | `u32` | Stream flags (e.g., sRGB/linear, multiview grid layout) |
| `44` | `20` | `reserved` | `[u8; 20]` | Zero-initialized padding |

### Lock-Free Drop-Oldest Protocol

1. **Producer (`voidcast-native` / `voidcastd`)**:
   - Selects `next_slot = (active_slot + 1) % slot_count` (never blocks waiting on any consumer).
   - Writes BGRA pixels into `base + 64 + next_slot * (stride * height)`.
   - Stores `active_slot = next_slot` (`Ordering::Release`), then increments `write_seq` (`Ordering::Release`).
2. **Consumer (`voidcast-studio`)**:
   - Loads `seq_before = write_seq` (`Ordering::Acquire`). If `seq_before == last_seen_seq`, skips polling.
   - Reads `slot = active_slot` (`Ordering::Acquire`) and copies/uploads slot pixels.
   - Re-reads `seq_after = write_seq` (`Ordering::Acquire`). If `seq_after - seq_before >= slot_count - 1` (slot was lapped during copy), retries once or drops to the latest slot.
3. **macOS `IOSurface` Zero-Copy Path**:
   - On macOS, `voidcast-native` shares an `IOSurfaceID` (or `Mach` port / `IOSurface` lookup token) in `ExternalTextureDesc` so `voidcast-studio` binds the preview surface directly into Metal without CPU pixel copies, while retaining `ShmRingHeader` metadata for sequence/drop-oldest coordination.

---

## 4. Stage GPU Handle Handoff (`ExternalTextureDesc`, Redline R1 & R5)

Tier 1 (`voidcast-native`) hands off finalized stage frames to Tier 0 (`voidcast-presenter`) using `ExternalTextureDesc` (48 bytes, `#[repr(C)]`, `align == 8`):

| Offset | Size | Field | Type | Description |
| :--- | :--- | :--- | :--- | :--- |
| `0` | `4` | `kind` | `u32` (`ExternalHandleKind`) | `1` = `WinNtHandle`, `2` = `LinuxDmaBufFd`, `3` = `MacIoSurfaceId` |
| `4` | `4` | `flags` | `u32` | Color space / HDR10 / synchronization flags |
| `8` | `8` | `handle` | `u64` | Windows `HANDLE` (duplicated into presenter), Linux `fd`, or macOS `IOSurfaceID` |
| `16` | `4` | `width` | `u32` | Texture width |
| `20` | `4` | `height` | `u32` | Texture height |
| `24` | `4` | `format` | `u32` | `1` = BGRA8, `2` = RGBA8, `3` = NV12, `4` = P010 |
| `28` | `4` | `stride` | `u32` | Pitch/stride in bytes |
| `32` | `8` | `modifier` | `u64` | DRM format modifier (Linux `DMA-BUF`) or `0` |
| `40` | `8` | `fence_value` | `u64` | Timeline semaphore / sync fence value signaled upon GPU completion |

- **Freeze-Hold Guarantee**: `voidcast-presenter` retains an independent GPU handle/reference to `LastGoodFrame`. If `voidcastd` fails to advance `frame_seq` or signal `fence_value` within `watchdog_threshold_frames` (default `3`), `voidcast-presenter` stops sampling incoming handles and re-presents `LastGoodFrame` indefinitely until `voidcastd` restarts and signals `PRESENTER_HANDOFF_READY`.
