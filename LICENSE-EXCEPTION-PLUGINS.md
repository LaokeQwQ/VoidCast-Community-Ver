# VoidCast Plugin Interface Exception (`.voidpkg`)

**Additional Permission under GNU Affero General Public License, Version 3, Section 7**

As an additional permission under Section 7 of the GNU Affero General Public License, Version 3.0 ("AGPL-3.0"), the copyright holders of **VoidCast** grant any creator, studio, vendor, or developer permission to create, distribute, and commercially sell standalone plugin packages conforming to the **`.voidpkg`** specification (defined under `pkg/sdk/`), under any license of their choosing (including permissive open-source or proprietary commercial licenses), without triggering the copyleft source-disclosure requirements of AGPL-3.0 for the plugin's own code or shaders, **provided that all of the following conditions are satisfied**:

1. **Sanctioned Plugin Boundary Only (`pkg/sdk` & `.voidpkg`)**
   - The plugin executes exclusively inside VoidCast's sandboxed plugin interfaces as one of:
     - `wgsl-effect`: Pure WGSL shader modules validated statically by Naga;
     - `wasm-node`: Sandboxed WebAssembly modules executed inside VoidCast's fuel-metered, capability-restricted Wasmtime runtime (defaulting to zero filesystem and zero network access);
     - `controller-map`: Declarative MIDI / OSC / DMX / Art-Net / sACN controller mapping profiles;
     - `show-template`: Declarative `.voidproj/` scene/deck templates.

2. **No Core Engine Linkage or Modification**
   - The plugin does not statically or dynamically link into internal VoidCast engine internals (`internal/*` or `crates/voidcast-*`) outside the published `.voidpkg` manifest and sandbox ABI, and does not constitute a modified version of VoidCast itself.

3. **Non-Circumvention of VoidCast Licensing**
   - The plugin does not bypass, disable, or strip VoidCast's AGPL-3.0 source-availability obligations or `pkg/prohook` commercial licensing boundaries.

## Scope & Reservation

- Modifying VoidCast itself (`cmd/`, `pkg/`, `internal/`, `crates/`) or embedding VoidCast into a proprietary closed-source application or cloud service remains strictly governed by **AGPL-3.0** unless you hold an active **VoidCast Pro Commercial License**.
- This exception applies solely to conforming `.voidpkg` plugin artifacts and does not extend to third-party C++ FFGL 2.2 plugins or GPLv2+ sidecars unless separately licensed.
