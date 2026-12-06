<#
.SYNOPSIS
    Installs VoidCast Tier 0 (voidcast-presenter) and Tier 1 (voidcastd) as
    broadcast-grade Windows Services with restricted non-admin DACL and 0ms SCM recovery.
.DESCRIPTION
    Implements Redline R8 without kernel drivers or rootkits:
      - Registers VoidCastPresenter (Tier 0) and VoidCastDaemon (Tier 1) as Windows Services.
      - Configures Service Control Manager (SCM) 0ms instant restart on failure.
      - Applies an explicit SDDL DACL allowing LocalSystem (SY) and Builtin Administrators (BA)
        full control while restricting Authenticated Users (AU) to read/query only
        (denying non-admin service stop, pause, or PROCESS_TERMINATE rights).
      - Notes HIGH_PRIORITY_CLASS and MMCSS ("Pro Audio") runtime elevation handled internally
        by voidcast-presenter / voidcastd at startup.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$InstallDir = "$env:ProgramFiles\VoidCast",
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# SDDL breakdown:
#   SY (LocalSystem):   Full service rights (GA / all control)
#   BA (Administrators): Full service rights
#   AU (Auth Users):    CC (QueryConfig), LC (QueryStatus), SW (EnumDependents), LO (Interrogate), CR (UserDefined), RC (ReadControl)
#                       NO WP (Stop), NO DT (Pause/Continue), NO RP (Start), NO WD/WO (WriteDAC/Owner)
$RestrictedServiceSddl = 'D:(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLOCRRC;;;AU)'

$Services = @(
    @{
        Name        = 'VoidCastPresenter'
        DisplayName = 'VoidCast Tier 0 Stage Presenter'
        Binary      = "`"$(Join-Path $InstallDir 'voidcast-presenter.exe')`" --service"
        Description = 'Tier 0 freeze-hold stage output keeper (Redline R1/R8). Holds LastGoodFrame on engine restart.'
        DependsOn   = ''
    },
    @{
        Name        = 'VoidCastDaemon'
        DisplayName = 'VoidCast Tier 1 Engine Daemon'
        Binary      = "`"$(Join-Path $InstallDir 'voidcastd.exe')`" --mode=on-air --service"
        Description = 'Tier 1 headless Go real-time visual engine (Redline R1/R8). Runs with HIGH_PRIORITY_CLASS and MMCSS Pro Audio.'
        DependsOn   = 'VoidCastPresenter'
    }
)

function Invoke-ScCommand {
    param([string[]]$Arguments)
    if ($DryRun) {
        Write-Host "[DRY-RUN] sc.exe $($Arguments -join ' ')"
        return
    }
    & sc.exe @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "sc.exe failed with exit code $LASTEXITCODE for args: $($Arguments -join ' ')"
    }
}

foreach ($svc in $Services) {
    $name = $svc.Name
    Write-Host "Configuring service: $name"

    $createArgs = @(
        'create', $name,
        'binPath=', $svc.Binary,
        'start=', 'auto',
        'DisplayName=', $svc.DisplayName
    )
    if ($svc.DependsOn) {
        $createArgs += @('depend=', $svc.DependsOn)
    }

    if ($DryRun -or -not (Get-Service -Name $name -ErrorAction SilentlyContinue)) {
        Invoke-ScCommand -Arguments $createArgs
    } else {
        Invoke-ScCommand -Arguments @('config', $name, 'binPath=', $svc.Binary, 'start=', 'auto')
    }

    Invoke-ScCommand -Arguments @('description', $name, $svc.Description)

    # 0ms instant SCM restart on first, second, and subsequent failures; reset counter immediately.
    Invoke-ScCommand -Arguments @('failure', $name, 'reset=', '0', 'actions=', 'restart/0/restart/0/restart/0')
    Invoke-ScCommand -Arguments @('failureflag', $name, '1')

    # Restrict non-admin stop/terminate permissions via explicit SDDL DACL.
    Invoke-ScCommand -Arguments @('sdset', $name, $RestrictedServiceSddl)
}

Write-Host @"
VoidCast Windows services configured.
Runtime process priority notes (Redline R8):
  - Tier 0 / Tier 1 binaries elevate to HIGH_PRIORITY_CLASS and register MMCSS ('Pro Audio') tasks at startup.
  - Non-admin user sessions cannot stop services or invoke PROCESS_TERMINATE on service processes.
"@
