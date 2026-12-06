# VoidCast Open-Core Boundary Specification

> **Public Repository**: `github.com/LaokeQwQ/VoidCast-Community-Ver` (VoidCast Community Edition)  
> **Private Repository**: `github.com/LaokeQwQ/VoidCast-Pro` (VoidCast Pro Commercial Distribution)  
> **Contract Package**: [`pkg/prohook`](../../pkg/prohook/hooks.go)

---

## 1. Physical Separation Principle (Redline R12)

VoidCast enforces Open-Core boundaries through **two orthogonal defenses**:

1. **Legal Defense**:
   - Public source code is dual-licensed under **GNU AGPL-3.0** and a **Commercial License** ([`LICENSE`](../../LICENSE)).
   - Community `.voidpkg` plugins (WGSL shaders, sandboxed WASM nodes, controller maps, show templates) are explicitly exempted from AGPL-3.0 copyleft propagation under [`LICENSE-EXCEPTION-PLUGINS.md`](../../LICENSE-EXCEPTION-PLUGINS.md), allowing creators to publish or sell plugins freely.
2. **Physical Defense**:
   - Commercial Pro modules (active-active/standby cluster redundancy, multi-projector curved mesh warp & edge-blend, 3D glTF camera calibration, ILDA laser vector output, isolated C++ FFGL 2.2 bridge, multi-track nonlinear timeline, signed OS anti-kill installers, and Ed25519 license verification) **do not exist anywhere in the public repository**.
   - The public codebase defines only pure Go interfaces in `pkg/prohook` and injects the stateless `CEProvider` by default.

---

## 2. Capability Matrix (CE vs Pro)

| Domain | VoidCast CE (`CEProvider`) | VoidCast Pro (`VoidCast-Pro` private repo) | Contract Interface (`pkg/prohook`) |
| :--- | :--- | :--- | :--- |
| **Active Layers** | Up to **4 active layers**; flat graph only (`AllowNestedSubgraphs() == false`) | Unlimited active layers + nested subgraphs | `LayerCap` |
| **Logical Outputs** | Up to **2 logical outputs**, max **3840×2160 @ 60Hz**, SDR (`AllowHDR10() == false`) | Unlimited output matrix, 8K/ultrawide, 10-bit HDR10 LED pipeline | `OutputCap` |
| **Crash Freeze-Hold** | Single primary output freeze-hold + Studio isolation | Full multi-output freeze-hold + OS anti-kill service installers + diagnostic black box | Tier 0 `voidcast-presenter` |
| **Playback & Sync** | Clip matrix + sliding Deck pre-warm | Nonlinear multi-track timeline, Cue List, hardware SMPTE LTC / PTP genlock | Engine / `internal/sync` |
| **Projection & Laser** | Single-slice 4-corner perspective (`MaxProjectors() == 1`, `SupportsEdgeBlend() == false`) | Multi-projector curved warp/edge-blend, 3D camera calibration, ILDA laser frames | `MappingHook`, `LaserHook` |
| **Legacy Plugins** | `.voidpkg` WGSL + WASM sandbox only (`FFGLBridge().Enabled() == false`) | Isolated child-process C++ FFGL 2.2 bridge (`SpawnIsolatedPlugin`) | `FFGLBridgeHook` |
| **Dual-Machine Redundancy** | No-op (`ClusterSync().Enabled() == false`, role `"standalone"`) | Active-Active / Active-Standby heartbeat & frame-accurate failover | `ClusterSyncHook` |
| **Licensing** | Free, no license check (`VerifyOfflineLease() == nil`) | Offline Ed25519 signed lease + device binding + **30-day venue grace period** | `LicenseLease` |

---

## 3. `pkg/prohook` Integration Contract

All Go engine subsystems (`cmd/voidcastd`, `internal/state`, `internal/graph`) accept a `prohook.CapabilityProvider` dependency at startup:

- **Community Builds**: Instantiate `prohook.NewCEProvider()`, enforcing `MaxActiveLayers() == 4`, `MaxLogicalOutputs() == 2`, `3840x2160@60Hz`, and returning `prohook.ErrProFeatureRequired` if Pro-only capabilities (such as `FFGLBridge().SpawnIsolatedPlugin`) are invoked.
- **Commercial Pro Builds**: Link the private `github.com/LaokeQwQ/VoidCast-Pro` implementation module during commercial CI releases, supplying `ProProvider` which implements `CapabilityProvider` and backs `ClusterSyncHook`, `MappingHook`, `LaserHook`, `FFGLBridgeHook`, and `LicenseLease`.
- **Helper Guards**:
  - `prohook.CheckLayerAllocation(provider, activeLayers)` validates layer budgets consistently across CE and Pro.
  - `prohook.CheckOutputSpec(provider, outputCount, width, height, hz)` validates output matrix budgets before Pre-Flight / surface creation.

---

## 4. Offline Ed25519 Subscription Lease & 30-Day Venue Grace Period

Live venues, theaters, and touring rigs frequently operate in air-gapped FOH networks. VoidCast Pro licensing is explicitly designed so **an active show is never interrupted or blacked out by network loss**:

1. **Signed Offline Lease**:
   - The license file is a compact JSON/CBOR payload signed with **Ed25519** by the VoidCast Pro licensing authority, containing `license_id`, `org`, `tier`, `device_fingerprint_hash`, `issued_at_utc`, `expires_at_utc`, and `grace_days` (default `30`).
   - Verification runs 100% locally against the embedded Ed25519 public key without making blocking HTTP calls during show startup or On-Air runtime.
2. **30-Day Venue Grace Period**:
   - If the signed lease has passed `expires_at_utc` but remains within `expires_at_utc + 30 days`:
     - `LicenseLease.InVenueGracePeriod()` returns `true` and `GraceDaysRemaining()` reports remaining days.
     - `voidcastd` and `voidcast-studio` surface a non-blocking warning banner in Authoring mode while preserving **full On-Air capability**.
3. **Never Lock Mid-Show**:
   - Once `voidcastd` enters `On-Air` mode, lease expiry checks NEVER degrade, watermark, or terminate stage output. Any license expiration transitions are evaluated solely at cold start or upon returning to `Authoring` mode.
