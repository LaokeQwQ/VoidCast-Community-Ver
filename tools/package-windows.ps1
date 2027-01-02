# Build a Windows x64 VoidCast Community payload from this source checkout.
# Keep optional FFmpeg and NDI redistribution in the Windows installer pipeline.
# Offline builds use the toolchain caches and target/spout2.zip (pinned by CMake).
[CmdletBinding()]
param(
    [string]$OutputDir = "",
    [string]$ExpectedVersion = "",
    [switch]$Offline,
    [switch]$SkipSpout,
    [switch]$SkipGo,
    [switch]$Zip
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..")).ProviderPath
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $repo "target\voidcast-release"
} elseif (-not [System.IO.Path]::IsPathRooted($OutputDir)) {
    $OutputDir = Join-Path $repo $OutputDir
}
$OutputDir = [IO.Path]::GetFullPath($OutputDir)
$crate = Get-Content -LiteralPath (Join-Path $repo "crates\voidcast-studio\Cargo.toml") -Raw -Encoding utf8
if ($crate -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?)"') {
    throw "Missing or invalid Studio package version."
}
$version = $Matches[1]
if (-not [string]::IsNullOrWhiteSpace($ExpectedVersion)) {
    $ExpectedVersion = $ExpectedVersion -creplace '^v', ''
    if ($ExpectedVersion -cne $version) { throw "Release version $ExpectedVersion does not match crate version $version" }
}

function Invoke-Checked([string]$File, [string[]]$CommandArgs) {
    Write-Host "> $File $($CommandArgs -join ' ')" -ForegroundColor DarkGray
    # Pipe even GUI-subsystem binaries so PowerShell waits for their exit.
    & $File @CommandArgs | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$File failed with exit code $LASTEXITCODE" }
}

# The standalone verifier owns the public allowlist. Share it without
# executing the archive verifier or importing a second list of file names.
. (Join-Path $PSScriptRoot "verify-package.ps1") -LoadPackageFunctions
$layout = Get-CommunityPackageLayout

# Keep the release version in the workspace, never in the package scripts.
foreach ($crateName in @("voidcast-abi", "voidcast-native", "voidcast-presenter")) {
    $metadata = Get-Content -LiteralPath (Join-Path $repo "crates\$crateName\Cargo.toml") -Raw -Encoding utf8
    if ($metadata -notmatch '(?m)^version\s*=\s*"([^"]+)"' -or $Matches[1] -cne $version) {
        throw "$crateName must have the same version as Studio ($version)."
    }
}

function Get-SpoutPin([string]$Root) {
    # CMake and this cache must verify exactly the same pinned source snapshot.
    $path = Join-Path $Root "tools\spout\CMakeLists.txt"
    Assert-PlainPath $path
    $cmake = Get-Content -LiteralPath $path -Raw -Encoding utf8
    $urls = [regex]::Matches($cmake, '(?m)^\s*set\(SPOUT_ARCHIVE\s+"(https://codeload\.github\.com/leadedge/Spout2/zip/[0-9a-f]{40})"')
    $pins = [regex]::Matches($cmake, '(?m)^\s*URL_HASH\s+SHA256=([0-9a-fA-F]{64})\s*$')
    if ($urls.Count -ne 1 -or $pins.Count -ne 1) {
        throw "Expected one pinned Spout archive URL and SHA256 in $path."
    }
    return @{ Url = $urls[0].Groups[1].Value; Sha256 = $pins[0].Groups[1].Value.ToLowerInvariant() }
}

function Get-ReleaseTriple {
    $triple = $env:CARGO_BUILD_TARGET
    if (-not $triple) {
        $versionInfo = & rustc -vV | Out-String
        if ($LASTEXITCODE -or $versionInfo -notmatch '(?m)^host: (\S+)') {
            throw "Unable to determine the Rust target for packaging."
        }
        $triple = $Matches[1]
    }
    return $triple
}

function Get-ReleasePathMap([string]$Root, [string]$TargetDir) {
    # rustc uses the last matching prefix. Cover both slash styles as well
    # as generated code in OUT_DIR. Do not put an absolute path in the alias.
    $profileDir = [Environment]::GetFolderPath("UserProfile")
    if ($profileDir -ceq $env:USERPROFILE) { $profileDir = $null }
    $cargoHome = $env:CARGO_HOME
    if (-not $cargoHome) {
        $homeDir = if ($env:USERPROFILE) { $env:USERPROFILE } else { $profileDir }
        if ($homeDir) { $cargoHome = Join-Path $homeDir ".cargo" }
    }
    foreach ($entry in @(
        @{ Path = $profileDir; Alias = "/home" },
        @{ Path = $env:USERPROFILE; Alias = "/home" },
        @{ Path = $cargoHome; Alias = "/cargo" },
        @{ Path = $Root; Alias = "/src" },
        @{ Path = $TargetDir; Alias = "/build" }
    )) {
        $path = $entry.Path
        if ([string]::IsNullOrWhiteSpace($path)) { continue }
        if (-not [IO.Path]::IsPathRooted($path)) { $path = Join-Path $Root $path }
        $full = [IO.Path]::GetFullPath($path).TrimEnd([char]92)
        @{ Original = $path; Full = $full; Alias = $entry.Alias }
    }
}

function Get-ReleaseRustFlags($PathMap, [string]$Triple) {
    # Cargo's encoded form preserves paths containing spaces and pre-existing
    # arguments as separate tokens. Use Cargo's precedence for environment flags.
    $separator = [char]31
    $flags = @()
    if ($null -ne $env:CARGO_ENCODED_RUSTFLAGS) {
        if ($env:CARGO_ENCODED_RUSTFLAGS) { $flags += $env:CARGO_ENCODED_RUSTFLAGS }
    } else {
        $plain = $env:RUSTFLAGS
        if ($null -eq $plain) {
            if (Get-Item -Path Env:\CARGO_TARGET_*_RUSTFLAGS -ErrorAction SilentlyContinue) {
                $key = $triple.ToUpperInvariant().Replace("-", "_")
                $plain = [Environment]::GetEnvironmentVariable("CARGO_TARGET_${key}_RUSTFLAGS")
            }
            if ($null -eq $plain) { $plain = $env:CARGO_BUILD_RUSTFLAGS }
        }
        if ($plain) { $flags += @($plain -split ' ' | Where-Object { $_ }) }
    }

    # Keep the Rust codegen flags identical when only native flags change.
    foreach ($entry in $PathMap) {
        $path = $entry.Original
        $full = $entry.Full
        $variants = @($path.TrimEnd([char]92, [char]47), $full, $full.Replace('\', '/'), "\\?\$full")
        foreach ($prefix in ($variants | Select-Object -Unique)) {
            $flags += "--remap-path-prefix=$prefix=$($entry.Alias)"
        }
    }
    return $flags -join $separator
}

function Quote-CcArgument([string]$Value) {
    return "'" + $Value.Replace("'", "'\''") + "'"
}

function Set-ReleaseNativeFlags($PathMap, [string]$Triple, [hashtable]$Saved) {
    if ($Triple -cne 'x86_64-pc-windows-gnu') { return }

    # cc-rs accumulates CPPFLAGS before CFLAGS and CXXFLAGS. Use the
    # exact GNU target so MSVC never sees GCC flags. Unlike setting CFLAGS,
    # this preserves default warnings. MinGW matches either slash style.
    $name = 'CPPFLAGS_x86_64_pc_windows_gnu'
    $flags = foreach ($entry in $PathMap) {
        "-ffile-prefix-map=$($entry.Full.Replace('\', '/'))=$($entry.Alias)"
    }
    $shell = $env:CC_SHELL_ESCAPED_FLAGS -and $env:CC_SHELL_ESCAPED_FLAGS -cnotin '0','false','no'
    if (-not $shell -and ($flags -match '\s')) {
        # cc-rs normally splits on ASCII whitespace. To pass a spaced path
        # as one argument, preserve the caller's original tokens before
        # enabling shlex; even unquoted Windows backslashes must survive.
        $Saved['CC_SHELL_ESCAPED_FLAGS'] = $env:CC_SHELL_ESCAPED_FLAGS
        $env:CC_SHELL_ESCAPED_FLAGS = '1'
        $shell = $true
        foreach ($item in Get-Item -Path Env:\*FLAGS* -ErrorAction SilentlyContinue) {
            if ($item.Name -notmatch '^(?:(?:HOST|TARGET)_)?(?:CPP|C|CXX|AR|RANLIB)FLAGS(?:_x86_64[_-]pc[_-]windows[_-]gnu)?$') { continue }
            if ($item.Value -notmatch '[\\''"#]') { continue }
            $Saved[$item.Name] = $item.Value
            $tokens = $item.Value -split '[\x09\x0a\x0c\x0d ]+' | Where-Object { $_ }
            $quoted = $tokens | ForEach-Object { Quote-CcArgument $_ }
            [Environment]::SetEnvironmentVariable($item.Name, ($quoted -join ' '))
        }
    }
    if ($shell) { $flags = $flags | ForEach-Object { Quote-CcArgument $_ } }
    $previous = [Environment]::GetEnvironmentVariable($name)
    if (-not $Saved.ContainsKey($name)) { $Saved[$name] = $previous }
    $combined = (@($previous) + $flags | Where-Object { $_ }) -join ' '
    [Environment]::SetEnvironmentVariable($name, $combined)
}

function Assert-PlainPath([string]$Path) {
    # Check each existing ancestor before traversing it, not just the leaf.
    $full = [IO.Path]::GetFullPath($Path)
    $part = [IO.Path]::GetPathRoot($full)
    foreach ($name in $full.Substring($part.Length).Split([char]92)) {
        if (-not $name) { continue }
        $part = [IO.Path]::Combine($part, $name)
        try { $attributes = [IO.File]::GetAttributes($part) }
        catch [IO.FileNotFoundException] { break }
        catch [IO.DirectoryNotFoundException] { break }
        if ($attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Refusing a linked package path: $part"
        }
    }
}

function Get-StagedFiles([string]$Directory) {
    foreach ($item in Get-ChildItem -LiteralPath $Directory -Force) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "Unexpected link in package: $($item.FullName)"
        }
        if ($item.PSIsContainer) { Get-StagedFiles $item.FullName }
        else { $item }
    }
}

function Add-RustArtifact($Event, $Layout, [hashtable]$Products, [string]$Root, [string]$TargetDir) {
    # A fresh Cargo artifact is valid, but an unreported file left by a
    # different build in target/release is not. Do not guess the target triple.
    if ($Event.reason -ne "compiler-artifact" -or $Event.profile.test) { return }
    $name = $Event.target.name
    if ($Event.target.kind -contains "bin") {
        $bin = "$name.exe"
        $paths = @($Event.executable)
    } elseif ($Event.target.crate_types -contains "cdylib") {
        $bin = "$name.dll"
        $paths = @($Event.filenames | Where-Object { [IO.Path]::GetFileName($_) -eq $bin })
    } else { return }
    $Targets = $Layout.Rust
    if (-not $Targets.Contains($bin)) { return }
    $expected = Join-Path $Root "crates\$($Targets[$bin])\Cargo.toml"
    if ([IO.Path]::GetFullPath($Event.manifest_path) -ne $expected) {
        throw "Unexpected Rust package for $bin"
    }
    if ($bin -eq "voidcast-studio.exe") {
        if ($Event.features -cnotcontains $Layout.StudioFeature) {
            throw "Expected the Community desktop build of $bin"
        }
        foreach ($feature in $Event.features) {
            if ($feature -cnotin @("default", $Layout.StudioFeature)) {
                throw "Unexpected Studio feature '$feature' in Community."
            }
        }
    }
    if ($paths.Count -ne 1 -or -not $paths[0] -or [IO.Path]::GetFileName($paths[0]) -ne $bin) {
        throw "Expected a single Windows output for $bin"
    }
    $path = [IO.Path]::GetFullPath($paths[0])
    if (-not $path.StartsWith("$TargetDir\", [StringComparison]::OrdinalIgnoreCase) -or
        ($Products.ContainsKey($bin) -and $Products[$bin] -ne $path)) {
        throw "Ambiguous or unexpected Cargo output for $bin - $path"
    }
    $Products[$bin] = $path
}

# Match Cargo's invocation from the workspace root. Keep the public output
# default and the pinned Spout source cache independent of the build cache.
$target = $env:CARGO_TARGET_DIR
if ([string]::IsNullOrWhiteSpace($target)) {
    $target = Join-Path $repo "target"
} elseif (-not [IO.Path]::IsPathRooted($target)) {
    $target = Join-Path $repo $target
}
$target = [IO.Path]::GetFullPath($target)
if ($target -eq [IO.Path]::GetPathRoot($target)) { throw "Expected a Cargo target directory, not a volume root." }
$target = $target.TrimEnd([char]92)
Assert-PlainPath $target
Assert-PlainPath $OutputDir
foreach ($tree in @("assets", "docs", "marketplace")) {
    $source = Join-Path $repo $tree
    if ($OutputDir -eq $source -or $OutputDir.StartsWith("$source\", [StringComparison]::OrdinalIgnoreCase)) {
        throw "Choose an -OutputDir outside the public source directory: $source"
    }
}
$publicFiles = $layout.Docs + $layout.Assets + $layout.Marketplace + $layout.ShowGuides
foreach ($relative in $publicFiles) {
    $src = Join-Path $repo $relative
    Assert-PlainPath $src
    if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "Missing public package file: $relative" }
}

$packageName = $layout.PackageName
$packageDir = Join-Path $OutputDir $packageName
$zipName = "$packageName-$version-windows.zip"
$zipPath = Join-Path $OutputDir $zipName
$destinations = @($packageDir)
if ($Zip) { $destinations += @($zipPath, "$zipPath.sha256") }
foreach ($path in $destinations) {
    if (Test-Path -LiteralPath $path) {
        throw "Refusing to replace an existing artifact: $path. Choose a fresh -OutputDir."
    }
}

$spoutArchive = Join-Path $repo "target\spout2.zip"
if (-not $SkipSpout) {
    Assert-PlainPath $spoutArchive
    $spoutPin = Get-SpoutPin $repo
    if ((Test-Path -LiteralPath $spoutArchive -PathType Leaf) -and
        (Get-FileHash -LiteralPath $spoutArchive -Algorithm SHA256).Hash -ne $spoutPin.Sha256) {
        throw "Spout cache does not match the SHA256 in tools/spout/CMakeLists.txt."
    }
}
if ($Offline -and -not $SkipSpout -and -not (Test-Path -LiteralPath $spoutArchive -PathType Leaf)) {
    throw "Offline Spout build requires cached $spoutArchive. Supply the pinned archive or use -SkipSpout."
}
# Never recycle a previous staging or CMake directory. Failed runs leave
# uniquely named, unpublished intermediates for diagnosis.
$runId = [Guid]::NewGuid().ToString("N")
$stageName = ".voidcast-stage-$runId"
$stage = Join-Path $OutputDir $stageName
$oldGoOS = $env:GOOS
$oldGoArch = $env:GOARCH
$oldCgo = $env:CGO_ENABLED
$oldProxy = $env:GOPROXY
$oldToolchain = $env:GOTOOLCHAIN
$oldNoProxy = $env:GONOPROXY
Push-Location -LiteralPath $repo
try {
$profileArgs = @("build", "--locked", "--release", "--target-dir", $target, "--message-format=json-render-diagnostics",
    "-p", "voidcast-native", "-p", "voidcast-presenter", "-p", "voidcast-studio", "--features", $layout.StudioFeature)
if ($Offline) { $profileArgs += "--offline" }
$products = @{}
$finished = $false
Write-Host "> cargo $($profileArgs -join ' ')" -ForegroundColor DarkGray
# Cargo emits UTF-8 JSON even under the legacy Windows PowerShell console.
$previousEncoding = [Console]::OutputEncoding
$previousRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
$previousNativeFlags = @{}
try {
    $triple = Get-ReleaseTriple
    $pathMap = Get-ReleasePathMap $repo $target
    $env:CARGO_ENCODED_RUSTFLAGS = Get-ReleaseRustFlags $pathMap $triple
    Set-ReleaseNativeFlags $pathMap $triple $previousNativeFlags
    [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
    & cargo @profileArgs | ForEach-Object {
        $eventData = ConvertFrom-Json -InputObject $_ -ErrorAction Stop
        if ($eventData.reason -eq "build-finished") { $finished = $eventData.success -eq $true }
        elseif ($eventData.reason -eq "compiler-artifact") {
            Add-RustArtifact $eventData $layout $products $repo $target
        }
    }
    $cargoExit = $LASTEXITCODE
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousRustFlags
    [Console]::OutputEncoding = $previousEncoding
    foreach ($name in $previousNativeFlags.Keys) {
        if ($null -eq $previousNativeFlags[$name]) {
            Remove-Item -LiteralPath "Env:\$name" -ErrorAction SilentlyContinue
        } else {
            [Environment]::SetEnvironmentVariable($name, $previousNativeFlags[$name])
        }
    }
}
if ($cargoExit -ne 0 -or -not $finished) {
    # A cached GPUI build can succeed without the SDK shader compiler.
    if (-not ($env:GPUI_FXC_PATH -and (Test-Path -LiteralPath $env:GPUI_FXC_PATH -PathType Leaf)) -and
        -not (Get-Command fxc.exe -ErrorAction SilentlyContinue)) {
        Write-Warning "If GPUI shader compilation failed, set GPUI_FXC_PATH to the Windows SDK x64 fxc.exe."
    }
    throw "Cargo did not complete the release build successfully (exit code $cargoExit)."
}

[IO.Directory]::CreateDirectory($OutputDir) | Out-Null
Assert-PlainPath $OutputDir
New-Item -ItemType Directory -Path $stage | Out-Null
$expectedFiles = @($layout.Rust.Keys) + $publicFiles
foreach ($bin in $layout.Rust.Keys) {
    $src = $products[$bin]
    if (-not $src) { throw "Cargo did not report the required artifact: $bin" }
    Assert-PlainPath $src
    [IO.File]::Copy($src, (Join-Path $stage $bin), $false)
}

if (-not $SkipGo) {
    $env:GOOS = "windows"
    $env:GOARCH = "amd64"
    $env:CGO_ENABLED = "0"
    if ($Offline) {
        $env:GOPROXY = "off"
        $env:GOTOOLCHAIN = "local"
        $env:GONOPROXY = "none"
    }
    $expectedFiles += $layout.Components.go
    foreach ($bin in $layout.Components.go) {
        $name = [IO.Path]::GetFileNameWithoutExtension($bin)
        $dst = Join-Path $stage $bin
        $ldflags = "-s -w"
        if ($name -eq "voidcastd") { $ldflags += " -X main.daemonVersion=$version" }
        Invoke-Checked "go" @("build", "-mod=readonly", "-trimpath", "-ldflags", $ldflags, "-o", $dst, "./cmd/$name")
    }
}

if (-not $SkipGo) {
    $native = Join-Path $stage "voidcast_native.dll"
    $daemon = Join-Path $stage "voidcastd.exe"
    Invoke-Checked $daemon @("--probe-native=$native")
}
Invoke-Checked (Join-Path $stage "voidcast-presenter.exe") @("--self-test")
$presenterVersion = (& (Join-Path $stage "voidcast-presenter.exe") --version | Out-String)
if ($LASTEXITCODE -ne 0 -or $presenterVersion -notmatch "^voidcast-presenter\s+$([regex]::Escape($version))\s") {
    throw "Presenter version does not match package version $version - $presenterVersion"
}
Write-Host $presenterVersion.Trim()
# Cargo profiles share the release filename. Verify the *staged* executable
# as well as the build event, without scanning drivers or opening a device.
$studio = Join-Path $stage "voidcast-studio.exe"
$actualEdition = (& $studio --edition | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $actualEdition -cne "community") {
    throw "Staged Studio did not report the Community edition."
}
$actualAudio = (& $studio --audio-backends | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $actualAudio -cne ($layout.AudioBackends -join ",")) {
    throw "Staged Studio audio backends '$actualAudio' do not match $($layout.Product)."
}
Write-Host "Studio audio backends: $actualAudio"
Invoke-Checked $studio @("--self-test")
Invoke-Checked (Join-Path $stage "voidcast-convert.exe") @("--help")
if (-not $SkipGo) {
    $versionOutput = (& (Join-Path $stage "voidcastd.exe") --version | Out-String)
    if ($LASTEXITCODE -ne 0 -or $versionOutput -notmatch "voidcastd\s+$([regex]::Escape($version))\s") {
        throw "Go daemon version does not match package version ${version}: $versionOutput"
    }
    Write-Host $versionOutput.Trim()
}

if (-not $SkipSpout) {
    $cmake = Get-Command cmake -ErrorAction SilentlyContinue
    if ($null -ne $cmake) {
        $download = $null
        $spoutBuild = Join-Path $target "spout-$($runId.Substring(0,12))"
        New-Item -ItemType Directory -Path $spoutBuild | Out-Null
        if (-not (Test-Path -LiteralPath $spoutArchive -PathType Leaf)) {
            if ($Offline) { throw "Spout archive not available offline: $spoutArchive" }
            $download = Join-Path $spoutBuild "spout2.zip"
            Invoke-Checked "curl.exe" @("--fail", "--location", "--proto", "=https", "--output", $download, $spoutPin.Url)
        }
        $sourceArchive = if ($download) { $download } else { $spoutArchive }
        $actualSpoutHash = (Get-FileHash -LiteralPath $sourceArchive -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualSpoutHash -ne $spoutPin.Sha256) { throw "Spout source archive hash mismatch: $actualSpoutHash" }
        if ($download) {
            # With CARGO_TARGET_DIR on another drive, Cargo may never create this cache directory.
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($spoutArchive)) | Out-Null
            Assert-PlainPath $spoutArchive
            [IO.File]::Copy($download, $spoutArchive, $false)
        }
        Invoke-Checked "cmake" @("-S", (Join-Path $repo "tools\spout"), "-B", $spoutBuild, "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release", "-DSPOUT_ARCHIVE=$spoutArchive", "-DFETCHCONTENT_UPDATES_DISCONNECTED=ON")
        Invoke-Checked "cmake" @("--build", $spoutBuild, "--target", "voidcast-spout", "--parallel", "4")
        Invoke-Checked "cmake" @("--install", $spoutBuild, "--prefix", $stage)
        $expectedFiles += $layout.Components.spout
    } else {
        throw "cmake was not found. Install CMake and Ninja, or pass -SkipSpout to package without the Spout helper."
    }
}

# Only these public files may enter the package. Do not enumerate local
# sample directories, even for untracked/hidden files or linked directories.
foreach ($relative in $publicFiles) {
    $src = Join-Path $repo $relative
    $dst = Join-Path $stage $relative
    Assert-PlainPath $src
    Assert-PlainPath $dst
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
    [IO.File]::Copy($src, $dst, $false)
}

$commit = "working-tree"
if ((Test-Path -LiteralPath (Join-Path $repo ".git")) -and (Get-Command git -ErrorAction SilentlyContinue)) {
    $commit = (& git -C $repo rev-parse --short=12 HEAD | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $commit) { throw "Could not read repository revision." }
    $changes = (& git --no-optional-locks -C $repo status --porcelain | Out-String).Trim()
    if ($LASTEXITCODE -ne 0) { throw "Could not read repository status." }
    if ($changes) { $commit += "-dirty" }
}
Assert-PlainPath $stage
$entries = @(Get-StagedFiles $stage | Sort-Object FullName)
if ($entries.Count -ne $expectedFiles.Count) {
    throw "Expected $($expectedFiles.Count) package files, found $($entries.Count)."
}
$files = $entries | ForEach-Object {
    $relative = $_.FullName.Substring($stage.Length + 1).Replace([char]92, [char]47)
    if ($relative -cnotin $expectedFiles -or $_.Length -le 0) {
        throw "Unexpected or empty staged file: $relative"
    }
    if ($relative -match '\.(exe|dll)$') {
        $image = $_.OpenRead()
        try { Assert-WindowsX64Image $image $_.Length $relative }
        finally { $image.Dispose() }
    }
    $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    [ordered]@{ path = $relative; sha256 = $hash; bytes = $_.Length }
}
$manifest = [ordered]@{
    schema = 2
    architecture = "x64"
    components = [ordered]@{ go = -not $SkipGo; spout = -not $SkipSpout }
    product = $layout.Product
    audio_backends = $layout.AudioBackends
    guide_bundle = $layout.GuideBundle
    version = $version
    commit = $commit
    generated_utc = [DateTime]::UtcNow.ToString("o")
    platform = "windows"
    files = @($files)
}
$manifest | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $stage "BUILD-MANIFEST.json") -Encoding utf8
$manifestHash = (Get-FileHash -LiteralPath (Join-Path $stage "BUILD-MANIFEST.json") -Algorithm SHA256).Hash.ToLowerInvariant()
$checksums = @($files | ForEach-Object { "$($_.sha256)  $($_.path)" })
$checksums += "$manifestHash  BUILD-MANIFEST.json"
$checksums | Set-Content -LiteralPath (Join-Path $stage "SHA256SUMS.txt") -Encoding utf8

# Rename only this run's new, direct staging child. A concurrent publisher
# must not turn a move into a merge or overwrite an existing package.
$resolvedStage = (Resolve-Path -LiteralPath $stage).ProviderPath
if ($resolvedStage -ne [IO.Path]::Combine($OutputDir, $stageName) -or
    ((Get-Item -LiteralPath $resolvedStage -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
    (Get-ChildItem -LiteralPath $resolvedStage -Force -Recurse -Attributes ReparsePoint | Select-Object -First 1)) {
    throw "Unexpected staging path or directory link: $resolvedStage"
}
Rename-Item -LiteralPath $resolvedStage -NewName $packageName
if ($Zip) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $tempZip = Join-Path $OutputDir "$stageName.zip"
    [IO.Compression.ZipFile]::CreateFromDirectory($packageDir, $tempZip, [IO.Compression.CompressionLevel]::Optimal, $true)
    $zipHash = (Get-FileHash -LiteralPath $tempZip -Algorithm SHA256).Hash.ToLowerInvariant()
    $stream = [IO.File]::Open("$tempZip.sha256", [IO.FileMode]::CreateNew)
    try {
        $line = [Text.Encoding]::ASCII.GetBytes("$zipHash  $zipName" + [Environment]::NewLine)
        $stream.Write($line, 0, $line.Length)
    } finally { $stream.Dispose() }
    Rename-Item -LiteralPath $tempZip -NewName $zipName
    Rename-Item -LiteralPath "$tempZip.sha256" -NewName "$zipName.sha256"
    Write-Host "Package: $zipPath" -ForegroundColor Green
    Write-Host "SHA256: $zipHash" -ForegroundColor Green
}
Write-Host "Package directory: $packageDir" -ForegroundColor Green
} finally {
    $env:GOOS = $oldGoOS
    $env:GOARCH = $oldGoArch
    $env:CGO_ENABLED = $oldCgo
    $env:GOPROXY = $oldProxy
    $env:GOTOOLCHAIN = $oldToolchain
    $env:GONOPROXY = $oldNoProxy
    Pop-Location
}
