# Verify the Community source build without extracting or running its binaries.
# For release payloads use -RequireFull to require both Go tools and Spout.
[CmdletBinding(DefaultParameterSetName = "Verify")]
param(
    [Parameter(Mandatory = $true, Position = 0, ParameterSetName = "Verify")]
    [ValidateNotNullOrEmpty()]
    [string]$ArchivePath,

    [string]$ChecksumPath = "",
    [string]$ExpectedVersion = "",
    [switch]$RequireFull,

    [Parameter(Mandatory = $true, ParameterSetName = "Library")]
    [switch]$LoadPackageFunctions
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.IO.Compression.FileSystem

# This file is also shipped as a standalone verifier. The builder dot-sources
# only the shared file layout and PE reader so the two lists cannot drift.
function Get-CommunityPackageLayout {
    $product = "VoidCast Community"
    return @{
        Product = $product
        PackageName = $product.Replace(" ", "-")
        StudioFeature = "gpui-ui"
        AudioBackends = @("dshow", "wasapi", "system-output", "app-output")
        Rust = [ordered]@{
            "voidcast-studio.exe" = "voidcast-studio"
            "voidcast-presenter.exe" = "voidcast-presenter"
            "voidcast-convert.exe" = "voidcast-native"
            "voidcast_native.dll" = "voidcast-native"
        }
        Components = @{
            go = @("voidcastd.exe", "voidcast-hub.exe", "voidcast-network.exe", "voidcast-sign.exe", "voidcast-transfer.exe")
            spout = @("voidcast-spout.exe", "Spout2-LICENSE.txt", "SpoutSDK-LICENSE.txt")
        }
        Docs = @(
            "LICENSE", "LICENSE-EXCEPTION-PLUGINS.md", "NOTICE", "CONTRIBUTING.md", "README.md", "README.zh-CN.md",
            "docs/EDITIONS.md", "docs/vj-live.md", "docs/vj-live.zh-CN.md",
            "docs/PLUGINS.md", "docs/PLUGINS.zh-CN.md", "docs/fx-catalog.md", "docs/transfers.md"
        )
        GuideBundle = "show-guides-v1"
        ShowGuides = @(
            "docs/AUTOSHOW.md", "docs/AUTOSHOW.zh-CN.md",
            "docs/LIGHTING.md", "docs/LIGHTING.zh-CN.md",
            "docs/MOVE.md", "docs/MOVE.zh-CN.md",
            "docs/RECOVERY.md", "docs/RECOVERY.zh-CN.md",
            "docs/EDITIONS.zh-CN.md", "docs/dmx/README.md",
            "docs/dmx/VoidCast-16.voiddmx.json", "docs/dmx/VoidCast-32.voiddmx.json",
            "docs/architecture/OPEN_CORE_BOUNDARY.md", "docs/video-routing.zh-CN.pdf"
        )
        Assets = @(
            "assets/brand/tokens.json", "assets/brand/voidcast-app-icon.png", "assets/brand/voidcast-icon.ico",
            "assets/brand/voidcast-logo-256.png", "assets/brand/voidcast-logo.png",
            "assets/community/night-signal.json", "assets/samples/stage_kinetic_loop.gif",
            "assets/samples/stage_monolith_still.png"
        )
        Marketplace = @(
            "marketplace/index.json",
            "marketplace/community.blue-hour/manifest.json", "marketplace/community.blue-hour/payload.json",
            "marketplace/community.mercury-fold/manifest.json", "marketplace/community.mercury-fold/payload.json",
            "marketplace/community.vanishing-point/manifest.json", "marketplace/community.vanishing-point/payload.json"
        )
    }
}

# Zip entry streams need not support seeking. Read only a bounded prefix; do
# not extract or execute the payload. Require PE32+, AMD64 and the right role.
function Assert-WindowsX64Image([IO.Stream]$Stream, [long]$Length, [string]$Name) {
    $reader = [IO.BinaryReader]::new($Stream, [Text.Encoding]::UTF8, $true)
    try {
        $dos = $reader.ReadBytes(64)
        if ($dos.Length -ne 64 -or [BitConverter]::ToUInt16($dos, 0) -ne 0x5a4d) {
            throw "Missing DOS header"
        }
        $offset = [BitConverter]::ToUInt32($dos, 60)
        if ($offset -lt 64 -or $offset -gt 1MB -or $offset + 24 -gt $Length) {
            throw "Invalid PE header offset"
        }
        $null = $reader.ReadBytes($offset - 64)
        $header = $reader.ReadBytes(24)
        if ($header.Length -ne 24 -or [BitConverter]::ToUInt32($header, 0) -ne 0x4550 -or
            [BitConverter]::ToUInt16($header, 4) -ne 0x8664) {
            throw "Expected an AMD64 PE signature"
        }
        $sections = [BitConverter]::ToUInt16($header, 6)
        $optional = [BitConverter]::ToUInt16($header, 20)
        $flags = [BitConverter]::ToUInt16($header, 22)
        if ($sections -lt 1 -or $optional -lt 112 -or $offset + 24 + $optional + 40 * $sections -gt $Length -or
            ($flags -band 2) -eq 0 -or [bool]($flags -band 0x2000) -ne ($Name -like "*.dll")) {
            throw "Invalid executable or DLL header"
        }
        $pe = $reader.ReadBytes(70)
        if ($pe.Length -ne 70 -or [BitConverter]::ToUInt16($pe, 0) -ne 0x20b -or
            [BitConverter]::ToUInt16($pe, 68) -notin @(2, 3)) {
            throw "Expected PE32+ Windows GUI or console subsystem"
        }
        # Studio is the desktop entry point. Console tools may still use subsystem 3.
        if ($Name -ieq "voidcast-studio.exe" -and [BitConverter]::ToUInt16($pe, 68) -ne 2) {
            throw "Studio requires the Windows GUI subsystem (2)"
        }
    } catch {
        throw "Invalid Windows x64 image $Name - $($_.Exception.Message)"
    } finally {
        $reader.Dispose()
    }
}

if ($PSCmdlet.ParameterSetName -eq "Library") {
    if ($MyInvocation.InvocationName -ne "." -or -not $LoadPackageFunctions) {
        throw "Package functions may only be dot-sourced by the builder."
    }
    return
}

function ConvertTo-SafePackagePath([string]$Path, [switch]$Directory) {
    if ([string]::IsNullOrWhiteSpace($Path) -or $Path.IndexOf([char]0) -ge 0) {
        throw "Package contains an empty or invalid path."
    }

    $normalized = $Path.Replace([char]92, [char]47)
    if ($normalized.StartsWith("/", [StringComparison]::Ordinal) -or $normalized -match '^[A-Za-z]:') {
        throw "Package contains a rooted path: $Path"
    }

    if ($Directory -and $normalized.EndsWith("/", [StringComparison]::Ordinal)) {
        $normalized = $normalized.Substring(0, $normalized.Length - 1)
    }
    $segments = $normalized.Split([char]47)
    foreach ($segment in $segments) {
        if ([string]::IsNullOrEmpty($segment) -or $segment -cmatch '[^A-Za-z0-9._-]|[.]$') {
            throw "Package contains an unsafe path: $Path"
        }
    }
    return [string]::Join("/", $segments)
}

function Get-ZipEntrySha256([System.IO.Compression.ZipArchiveEntry]$Entry) {
    $stream = $Entry.Open()
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        # Enforce the advertised size while inflating, not only before opening.
        $buffer = [byte[]]::new(128KB)
        $remaining = $Entry.Length
        while (($read = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
            $remaining -= $read
            if ($remaining -lt 0) { throw "Expanded length mismatch: $($Entry.FullName)" }
            $null = $sha.TransformBlock($buffer, 0, $read, $buffer, 0)
        }
        if ($remaining -ne 0) { throw "Truncated file: $($Entry.FullName)" }
        $null = $sha.TransformFinalBlock($buffer, 0, 0)
        $digest = $sha.Hash
        return [BitConverter]::ToString($digest).Replace("-", "").ToLowerInvariant()
    } finally {
        $sha.Dispose()
        $stream.Dispose()
    }
}

function Get-ZipEntryText([System.IO.Compression.ZipArchiveEntry]$Entry) {
    if ($Entry.Length -gt 8MB) { throw "Package metadata exceeds 8 MiB: $($Entry.FullName)" }
    $stream = $Entry.Open()
    $reader = [IO.BinaryReader]::new($stream)
    try {
        $bytes = $reader.ReadBytes([int]$Entry.Length)
        if ($bytes.Length -ne $Entry.Length -or $stream.ReadByte() -ne -1) {
            throw "Metadata length mismatch: $($Entry.FullName)"
        }
        return [Text.UTF8Encoding]::new($false, $true).GetString($bytes).TrimStart([char]0xfeff)
    } finally {
        $reader.Dispose()
    }
}

try {
    $archiveFullPath = (Resolve-Path -LiteralPath $ArchivePath).Path
    if (-not (Test-Path -LiteralPath $archiveFullPath -PathType Leaf)) {
        throw "Archive was not found: $ArchivePath"
    }
    if ([string]::IsNullOrWhiteSpace($ChecksumPath)) {
        $ChecksumPath = "$archiveFullPath.sha256"
    }
    $checksumFullPath = (Resolve-Path -LiteralPath $ChecksumPath).Path

    if ((Get-Item -LiteralPath $checksumFullPath).Length -gt 4KB) { throw "Oversized SHA256 sidecar." }
    $sidecar = Get-Content -LiteralPath $checksumFullPath -Raw -Encoding utf8
    if ($sidecar -notmatch '^\s*(?<hash>[0-9a-fA-F]{64})\s{2,}(?<name>.+?)\s*$') {
        throw "SHA256 sidecar has an unsupported format: $checksumFullPath"
    }
    if (-not [string]::Equals($Matches.name, [IO.Path]::GetFileName($archiveFullPath), [StringComparison]::OrdinalIgnoreCase)) {
        throw "SHA256 sidecar names a different archive: $($Matches.name)"
    }
    $expectedArchiveHash = $Matches.hash.ToLowerInvariant()
    $actualArchiveHash = (Get-FileHash -LiteralPath $archiveFullPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actualArchiveHash -ne $expectedArchiveHash) {
        throw "Archive SHA256 mismatch. Expected $expectedArchiveHash; got $actualArchiveHash."
    }

    $archive = [System.IO.Compression.ZipFile]::OpenRead($archiveFullPath)
    try {
        if ($archive.Entries.Count -gt 128) { throw "Too many archive entries." }
        $expanded = 0L
        $allPaths = @{}
        $files = @{}
        foreach ($entry in $archive.Entries) {
            $isDirectory = $entry.FullName.EndsWith("/", [StringComparison]::Ordinal) -or $entry.FullName.EndsWith("\", [StringComparison]::Ordinal)
            $mode = ($entry.ExternalAttributes -shr 16) -band 0xf000
            $expanded += $entry.Length
            if (($entry.ExternalAttributes -band 0x400) -or $mode -notin @(0, 0x4000, 0x8000) -or
                ($mode -eq 0x4000 -and -not $isDirectory) -or ($isDirectory -and $entry.Length -ne 0) -or
                $entry.Length -gt 1GB -or $expanded -gt 2GB) {
                throw "Unexpected ZIP entry type or size: $($entry.FullName)"
            }
            $safePath = ConvertTo-SafePackagePath $entry.FullName -Directory:$isDirectory
            if ($allPaths.ContainsKey($safePath)) {
                throw "Package contains a duplicate path: $safePath"
            }
            $allPaths[$safePath] = $true
            if (-not $isDirectory) { $files[$safePath] = $entry }
        }

        $manifestPaths = @($files.Keys | Where-Object { $_ -match '(^|/)BUILD-MANIFEST\.json$' })
        if ($manifestPaths.Count -ne 1) {
            throw "Package must contain exactly one BUILD-MANIFEST.json; found $($manifestPaths.Count)."
        }
        $manifestPath = [string]$manifestPaths[0]
        $prefix = $manifestPath.Substring(0, $manifestPath.Length - "BUILD-MANIFEST.json".Length)
        $layout = Get-CommunityPackageLayout
        if ($manifestPath -cne "$($layout.PackageName)/BUILD-MANIFEST.json") {
            throw "Expected the $($layout.PackageName) package root."
        }
        foreach ($path in $allPaths.Keys) {
            if ($path -cne $layout.PackageName -and -not $path.StartsWith($prefix, [StringComparison]::Ordinal)) {
                throw "Entry outside package root: $path"
            }
        }
        $checksumListPath = "${prefix}SHA256SUMS.txt"
        if ($checksumListPath -cnotin $files.Keys) {
            throw "Package is missing $checksumListPath."
        }

        try {
            $manifest = Get-ZipEntryText $files[$manifestPath] | ConvertFrom-Json -ErrorAction Stop
        } catch {
            throw "BUILD-MANIFEST.json is not valid JSON: $($_.Exception.Message)"
        }
        if ($manifest.product -isnot [string] -or $manifest.product -cne $layout.Product -or
            $manifest.platform -isnot [string] -or $manifest.platform -cne "windows" -or
            $manifest.version -isnot [string] -or
            $manifest.files -isnot [array] -or $manifest.files.Count -eq 0 -or
            $manifest.version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?$') {
            throw "BUILD-MANIFEST.json has an unsupported product, platform, version or file list."
        }
        if ($ExpectedVersion -and $manifest.version -cne ($ExpectedVersion -creplace '^v', '')) {
            throw "Unexpected package version: $($manifest.version), expected $ExpectedVersion."
        }
        if (($manifest.schema -isnot [int] -and $manifest.schema -isnot [long]) -or $manifest.schema -ne 2 -or
            $manifest.architecture -isnot [string] -or $manifest.architecture -cne "x64") {
            throw "This verifier requires an x64 schema 2 Windows manifest."
        }
        $hosts = $manifest.audio_backends
        if ($hosts -isnot [array] -or $hosts.Count -ne $layout.AudioBackends.Count) {
            throw "Unexpected audio backends for $($layout.Product)."
        }
        for ($i = 0; $i -lt $hosts.Count; $i++) {
            if ($hosts[$i] -isnot [string] -or $hosts[$i] -cne $layout.AudioBackends[$i]) {
                throw "Unexpected audio backend at position $i for $($layout.Product)."
            }
        }

        # Validate the exact release layout before processing binary payloads.
        # Extra files remain forbidden even if both hash lists mention them.
        $required = @($layout.Rust.Keys) + $layout.Docs + $layout.Assets + $layout.Marketplace
        # Older source ZIPs predate the show guides, even at the same version.
        if ($manifest.PSObject.Properties["guide_bundle"]) {
            if ($manifest.guide_bundle -isnot [string] -or $manifest.guide_bundle -cne $layout.GuideBundle) {
                throw "Unsupported Windows guide bundle."
            }
            $required += $layout.ShowGuides
        }
        $components = $manifest.components
        if ($null -eq $components -or @($components.PSObject.Properties).Count -ne $layout.Components.Count) {
            throw "Expected an exact component declaration."
        }
        foreach ($name in $layout.Components.Keys) {
            $enabled = $components.$name
            if ($enabled -isnot [bool] -or ($RequireFull -and -not $enabled)) {
                throw "Missing or disabled package component: $name"
            }
            if ($enabled) { $required += $layout.Components[$name] }
        }
        if ($required.Count -ne $manifest.files.Count -or $files.Count -ne ($required.Count + 2)) {
            throw "The package does not match the declared release layout."
        }
        foreach ($file in $required) {
            if ("$prefix$file" -cnotin $files.Keys -or $files["$prefix$file"].Length -le 0) {
                throw "Missing or empty package file: $file"
            }
        }
        foreach ($path in $allPaths.Keys) {
            if ($files.ContainsKey($path)) { continue }
            $children = @($files.Keys | Where-Object { $_.StartsWith("$path/", [StringComparison]::Ordinal) })
            if (-not $children.Count) { throw "Unexpected package directory: $path" }
        }

        $manifestFiles = @{}
        $expectedArchiveFiles = @{}
        $verifiedHashes = @{}
        foreach ($record in @($manifest.files)) {
            if ($record.path -isnot [string] -or $record.path -cnotin $required) {
                throw "Unexpected manifest path: $($record.path)"
            }
            $relativePath = ConvertTo-SafePackagePath $record.path
            if ($relativePath -in @("BUILD-MANIFEST.json", "SHA256SUMS.txt")) {
                throw "BUILD-MANIFEST.json must not list package metadata: $relativePath"
            }
            if ($manifestFiles.ContainsKey($relativePath)) {
                throw "BUILD-MANIFEST.json repeats a path: $relativePath"
            }
            if ($record.sha256 -isnot [string] -or $record.sha256 -notmatch '^[0-9a-fA-F]{64}$') {
                throw "BUILD-MANIFEST.json has an invalid SHA256 for $relativePath."
            }
            if ($record.bytes -isnot [int] -and $record.bytes -isnot [long]) {
                throw "BUILD-MANIFEST.json has a missing or invalid byte length for $relativePath."
            }
            $expectedBytes = [long]$record.bytes
            if ($expectedBytes -lt 0) { throw "BUILD-MANIFEST.json has a negative byte length for $relativePath." }

            $archiveRelativePath = "$prefix$relativePath"
            if (-not $files.ContainsKey($archiveRelativePath)) {
                throw "Package is missing manifest file: $relativePath"
            }
            $entry = $files[$archiveRelativePath]
            if ($entry.Length -ne $expectedBytes) {
                throw "File length mismatch for $relativePath. Expected $expectedBytes; got $($entry.Length)."
            }
            $actualHash = Get-ZipEntrySha256 $entry
            if ($actualHash -ne ([string]$record.sha256).ToLowerInvariant()) {
                throw "File SHA256 mismatch for $relativePath."
            }
            $manifestFiles[$relativePath] = $true
            $expectedArchiveFiles[$archiveRelativePath] = $true
            $verifiedHashes[$archiveRelativePath] = $actualHash
        }

        foreach ($file in $required) {
            if ($file -match '\.(exe|dll)$') {
                $entry = $files["$prefix$file"]
                $image = $entry.Open()
                try { Assert-WindowsX64Image $image $entry.Length $file }
                finally { $image.Dispose() }
            }
        }
        $expectedArchiveFiles[$manifestPath] = $true
        $expectedArchiveFiles[$checksumListPath] = $true
        if ($files.Count -ne $expectedArchiveFiles.Count) {
            throw "Package has $($files.Count) files, but the manifest and package checksum list account for $($expectedArchiveFiles.Count)."
        }
        foreach ($path in $expectedArchiveFiles.Keys) {
            if (-not $files.ContainsKey($path)) { throw "Package is missing expected file: $path" }
        }

        $checksumText = Get-ZipEntryText $files[$checksumListPath]
        $checksumRecords = @{}
        foreach ($line in ($checksumText -split '\r?\n' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })) {
            if ($line -notmatch '^(?<hash>[0-9a-fA-F]{64})\s{2,}(?<path>.+?)\s*$') {
                throw "SHA256SUMS.txt contains an invalid line."
            }
            $relativePath = ConvertTo-SafePackagePath $Matches.path
            if ($relativePath -eq "SHA256SUMS.txt" -or $checksumRecords.ContainsKey($relativePath)) {
                throw "SHA256SUMS.txt contains a duplicate or recursive path: $relativePath"
            }
            $archiveRelativePath = "$prefix$relativePath"
            if ($archiveRelativePath -cnotin $files.Keys) {
                throw "SHA256SUMS.txt references a missing file: $relativePath"
            }
            $expectedHash = $Matches.hash.ToLowerInvariant()
            if (-not $verifiedHashes.ContainsKey($archiveRelativePath)) {
                $verifiedHashes[$archiveRelativePath] = Get-ZipEntrySha256 $files[$archiveRelativePath]
            }
            if ($verifiedHashes[$archiveRelativePath] -ne $expectedHash) {
                throw "SHA256SUMS.txt hash mismatch for $relativePath."
            }
            $checksumRecords[$relativePath] = $true
        }

        $expectedChecksumCount = $files.Count - 1
        if ($checksumRecords.Count -ne $expectedChecksumCount) {
            throw "SHA256SUMS.txt accounts for $($checksumRecords.Count) files; expected $expectedChecksumCount."
        }
        foreach ($path in $files.Keys) {
            $relativePath = if ($path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { $path.Substring($prefix.Length) } else { $path }
            if ($path -ne $checksumListPath -and -not $checksumRecords.ContainsKey($relativePath)) {
                throw "SHA256SUMS.txt does not list $relativePath."
            }
        }

        Write-Host "Verified archive SHA256: $actualArchiveHash" -ForegroundColor Green
        Write-Host "Verified $($manifestFiles.Count) manifest files and $($checksumRecords.Count) package checksum entries." -ForegroundColor Green
        Write-Host "Product: $($manifest.product) $($manifest.version) ($($manifest.commit))"
    } finally {
        $archive.Dispose()
    }
} catch {
    Write-Error "Package verification failed: $($_.Exception.Message)" -ErrorAction Continue
    exit 1
}
# Do not leave a caller's stale native exit code in a successful CI step.
exit 0
