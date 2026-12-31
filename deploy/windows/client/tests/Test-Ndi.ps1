#requires -Version 7.2
# Compile a non-launching test binary against a real bundled release manifest.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BuildDir,
    [string]$Csc
)
$ErrorActionPreference = 'Stop'
$client = Split-Path -Parent $PSScriptRoot
$manifest = Get-Content -Raw -LiteralPath (Join-Path $BuildDir 'verified-build.json') | ConvertFrom-Json
if (!$manifest.ndi_runtime -or $manifest.test) { throw 'Use a release build containing the NDI Runtime installer.' }
if (!$Csc) {
    $Csc = Get-ChildItem -Path "$env:ProgramFiles\Microsoft Visual Studio\*\*\MSBuild\Current\Bin\Roslyn\csc.exe",
        "$([Environment]::GetEnvironmentVariable('ProgramFiles(x86)'))\Microsoft Visual Studio\*\*\MSBuild\Current\Bin\Roslyn\csc.exe" -File -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (!$Csc) { throw 'Please specify -Csc with a Roslyn csc.exe path.' }
$parent = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$root = Join-Path $parent ("vc-ndi-" + [guid]::NewGuid().ToString('N'))
$runtime = Join-Path $root 'Client\Runtime'
$junction = Join-Path $root 'Junction'
$exe = Join-Path $root 'NdiTests.exe'
$src = 'InstallPlan.cs','Setup.cs','NdiRuntime.cs','Window.cs','FolderPicker.cs','Widgets.cs' |
    ForEach-Object { Join-Path $client $_ }
$src += (Join-Path $BuildDir 'Product.cs'),(Join-Path $PSScriptRoot 'NdiTests.cs')
New-Item -ItemType Directory -Path $root | Out-Null
try {
    & $Csc /nologo /platform:x64 /target:exe /langversion:7.3 /utf8output /codepage:65001 /warnaserror+ "/out:$exe" /main:VoidCast.Client.NdiTests /define:NDI_RUNTIME /define:TEST_BUILD /r:System.dll /r:System.Core.dll /r:System.Drawing.dll /r:System.Windows.Forms.dll @src
    if ($LASTEXITCODE) { throw 'Could not compile the NDI checks.' }
    New-Item -Path $runtime -ItemType Directory | Out-Null
    $vendor = Join-Path $runtime 'NDI 6 Runtime.exe'
    Copy-Item -LiteralPath (Join-Path $BuildDir 'Client\Runtime\NDI 6 Runtime.exe') -Destination $vendor
    New-Item -Path (Join-Path $root 'alias.exe') -ItemType HardLink -Target $vendor | Out-Null
    New-Item -Path $junction -ItemType Junction -Target (Join-Path $root 'Client') | Out-Null
    & $exe $root
    if ($LASTEXITCODE) { throw 'NDI checks failed.' }
} finally {
    if (Test-Path -LiteralPath $junction) { [IO.Directory]::Delete($junction) }
    $resolved = (Resolve-Path -LiteralPath $root).ProviderPath
    if ($resolved -ne $root -or [IO.Path]::GetDirectoryName($resolved) -ne [IO.Path]::TrimEndingDirectorySeparator($parent) -or
        [IO.Path]::GetFileName($resolved) -notmatch '^vc-ndi-[0-9a-f]{32}$') { throw 'Unexpected temporary test directory.' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
