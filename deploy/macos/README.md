# macOS · Community

For the hosted build use **Actions -> Community macOS installers -> Run workflow**
on the revision to ship. Each native runner verifies its own DMG, checksum and
application before uploading a separate seven-day artifact. The workflow has no
release permission. Check both `verification.json` files: `NO_METAL` and a Syphon
loopback marked `not run` require testing on a GPU-equipped Mac. The bundled
NDI installer is verified, never executed. Test network video separately.

## Local build

Build one DMG per architecture, in separate worktrees. Run from the repository
root on a Mac with Xcode and its command-line tools, Rust, Go, CMake, pkg-config,
Python 3.11+ with `dmgbuild==2.0.0`, and NASM for Intel. The deployment target
defaults to macOS 12.0.

```bash
python3 -B deploy/macos/test_package.py
bash deploy/macos/build.sh --community
bash deploy/macos/media.sh target/media
python3 deploy/macos/package.py --community --arch "$(uname -m)"
```

The Python tests also run offline on other systems. Both build scripts target
the current architecture. Set `VOIDCAST_MEDIA_SOURCES` to a directory of local
source archives to reuse them with digest checks. The media script requires
a new destination; skip it when reusing verified media of the same architecture.

## Packaging existing Intel binaries on Apple silicon

Use an arm64 Python environment and a working Rosetta 2 installation. Stage
these **x86_64-only** binaries built from the same revision in an isolated tree:

| Directory | Files |
| --- | --- |
| `target/mac-community/release/` | `voidcast-studio` |
| `target/native/` | `voidcast-network`, `voidcast-transfer` |
| `target/media/` | `ffmpeg`, `ffprobe`, plus the matching `Licenses/` directory |

```bash
python3 deploy/macos/package.py --community --arch=x86_64
```

`--arch` selects a package target. It does not compile, merge, or thin binaries.
Without it the target is the Python process architecture. The packager rejects
mixed or universal inputs, verifies system-only dependencies, and checks all
five executables again after copying the app from the mounted image. For this
Intel-on-Apple-silicon path it first verifies Rosetta, then runs the copied
Studio and media probes with `/usr/bin/arch -x86_64`. This is a translated
smoke test, **not** a performance test on Intel hardware.

## Distribution checks

- Start with a new `dist-community/` directory. Save each DMG, its
  `.dmg.sha256`, and its `verification.json` together by target. The report
  separates the target slice, Python architecture, and smoke-test command.
- Use `--ndi-runtime /path/to/installer.pkg` to bundle the supported original
  signed runtime for manual installation. Packaging never runs the installer.
- Signing is ad hoc by default. For distribution, set `VOIDCAST_MAC_IDENTITY`
  and `VOIDCAST_MAC_NOTARY_PROFILE` to the configured Developer ID identity and
  notary keychain profile. Review `developer_id` and `notarized` in the report.
- The Swift window check runs under GitHub Actions. Only `WINDOW_OPEN`
  confirms the Studio and practice windows. `NO_METAL` is a skipped check.
