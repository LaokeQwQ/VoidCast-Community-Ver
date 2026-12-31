#requires -Version 7.2
# Test the space calculation against a real generated package without installing it.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BuildDir,
    [string]$Csc
)

$ErrorActionPreference = 'Stop'
$client = Split-Path -Parent $PSScriptRoot
$manifest = Get-Content -Raw -LiteralPath (Join-Path $BuildDir 'verified-build.json') | ConvertFrom-Json
$product = (Resolve-Path -LiteralPath (Join-Path $BuildDir 'Product.cs')).Path
if (!$Csc) {
    $Csc = Get-ChildItem -Path "$env:ProgramFiles\Microsoft Visual Studio\*\*\MSBuild\Current\Bin\Roslyn\csc.exe",
        "$([Environment]::GetEnvironmentVariable('ProgramFiles(x86)'))\Microsoft Visual Studio\*\*\MSBuild\Current\Bin\Roslyn\csc.exe" -File -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (!$Csc) { throw 'Please specify -Csc with a Roslyn csc.exe path.' }
$destination = Join-Path ([IO.Path]::GetTempPath()) ("vc-space-" + [guid]::NewGuid().ToString('N') + '.exe')
$src = 'NdiRuntime.cs', 'InstallPlan.cs', 'Setup.cs', 'Window.cs', 'FolderPicker.cs', 'Widgets.cs' | ForEach-Object { Join-Path $client $_ }
$options = @('/nologo', '/define:TEST_BUILD', '/platform:x64', '/target:exe', '/langversion:7.3', '/utf8output', '/codepage:65001',
    '/main:VoidCast.Client.SpaceTests', "/out:$destination", '/warnaserror+', '/r:System.dll', '/r:System.Core.dll',
    '/r:System.Drawing.dll', '/r:System.Windows.Forms.dll')
if ($manifest.ndi_runtime) { $options += '/define:NDI_RUNTIME' }
& $Csc @options $product @src (Join-Path $PSScriptRoot 'SpaceTests.cs')
if ($LASTEXITCODE) { throw 'Could not compile the space test.' }
& $destination
if ($LASTEXITCODE) { throw 'Space checks failed.' }
