# VoidCast Community installer · Windows x64

The installer is a graphical, per-user setup with an embedded WiX MSI. Shortcuts
open `VoidCast Community.exe` directly. A fresh install creates a desktop shortcut
by default; launching at sign-in is opt-in. The Start menu includes two practice
shows and the Chinese user guide.

## Build from the repository root

Use Windows x64, Python 3.11+, x64 PowerShell 7.2+, WiX 3.14 with DTF, and
Visual Studio's Roslyn compiler with .NET Framework references. Prepare:

- A full Community package from `tools/package-windows.ps1`, including both Go
  bridges, Spout and `BUILD-MANIFEST.json`. Pass the **directory containing the
  manifest**, not the ZIP or its parent. The builder runs the staged Studio's
  edition and audio-backend probes. Use a trusted build.
- The pinned `ffmpeg.exe` and `ffprobe.exe` in one directory and their notices
  in another. See `MEDIA_SHA` and `NOTICES` in `build.py` for the required inputs.
- The two practice shows in `deploy/macos/Lessons` or an equivalent directory
  passed to `--practice`. Choose a new output directory for each build.

```powershell
$studio = 'D:\Build\Community'
$wix = 'D:\Build\wix314'
$out = 'D:\Build\community-setup'
python .\deploy\windows\client\build.py --studio $studio --wix $wix --out $out `
    --media D:\Build\ffmpeg\bin --notices D:\Build\ffmpeg\notices
if ($LASTEXITCODE) { throw 'Installer build failed' }
pwsh -NoProfile -File .\tools\verify-client.ps1 -BuildDir $out -StudioDir $studio -WixDir $wix
```

Community is the only edition. Existing scripts may still pass
`--edition Community` and `-Edition Community`. The version comes from the
package manifest. Distribute only `VoidCast-Community-Setup.exe` after verification
and installation testing. The verifier checks the package without launching it;
it does not sign it or test the installation.

**Optional NDI® runtime:** Add `--ndi-runtime 'D:\Build\NDI 6 Runtime.exe'` to
the build and `-RequireNdi` to verification. Use the unmodified installer matching
the size, checksum and publisher checks in the builder. The vendor wizard handles
license acceptance. Removing VoidCast does not remove a shared runtime.

**Isolated QA:** Add `--test-root D:\Build\vc-test-example` and verify with
`-Qa`. This yields `TestOnly-VoidCast-Community-Setup.exe` with a separate MSI
identity, registry branch, install location and shortcut directories. Reuse the
same test root across versions for upgrade tests. This is not a sandbox for
running Studio. Never distribute a QA build.

Run the packaging unit tests without running Studio, WiX or the installer:

```powershell
python -B -m unittest discover -s deploy/windows/client/tests -p "test*.py"
```
