<#
.SYNOPSIS
    Check or restore runtime\build, the junction that keeps the runtime test build
    (and its nxrt_tests.exe) on another drive.
.DESCRIPTION
    runtime\build is deliberately a junction to a build folder outside the checkout,
    so the test artifacts survive updates that replace the source tree. Anything that
    follows the junction when copying, or that deletes the folder it points at, can
    remove the link; the next build then quietly configures a fresh folder inside the
    checkout and the artifacts on the other drive are no longer used or updated.

    This reports which of those happened and, when it knows the target, puts the
    junction back. It never deletes or moves anything.
.PARAMETER Mode
    Check: report the state only. Ensure: restore a missing junction when the target
    is known. Both exit non-zero when the folder is not the junction it should be.
.PARAMETER Target
    The junction's target. Defaults to $env:NXRUNTIME_BUILD_DIR, else the target of
    the link that is (or was) there.
.EXAMPLE
    powershell -File runtime\scripts\runtime_build_link.ps1 -Mode Ensure -Target D:\build\runtime
#>
param(
    [ValidateSet('Check', 'Ensure')][string]$Mode = 'Check',
    [string]$Target = $env:NXRUNTIME_BUILD_DIR
)

$ErrorActionPreference = 'Stop'

$link = Join-Path (Split-Path -Parent $PSScriptRoot) 'build'

function Get-LinkTarget {
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item) { return $null }
    if (-not $item.LinkType) { return $null }
    # LinkType is Junction, SymbolicLink or HardLink; Target is the destination.
    $target = $item.Target
    if ($target -is [array]) { $target = $target[0] }
    if ($target) { return [string]$target }
    return 'unknown'
}

$existing = Get-LinkTarget -Path $link

if ($existing) {
    if ($Target -and ($existing -ne $Target)) {
        Write-Warning "runtime\build points at $existing, not $Target"
        exit 2
    }
    Write-Host "runtime\build is the junction to $existing"
    exit 0
}

if (Test-Path -LiteralPath $link) {
    # A real folder here: a copy followed the junction, or a build made its own.
    # The test artifacts on the other drive are no longer what a build uses.
    Write-Warning ("runtime\build is a real folder, not the junction to the runtime test build; " +
        "a build here will not update the artifacts that were on the other drive")
    exit 1
}

if (-not $Target) {
    Write-Warning "runtime\build is missing and no target is known (set NXRUNTIME_BUILD_DIR or pass -Target)"
    exit 1
}

if ($Mode -eq 'Check') {
    Write-Warning "runtime\build is missing; it should be the junction to $Target (pass -Mode Ensure to restore it)"
    exit 1
}

New-Item -ItemType Junction -Path $link -Target $Target -ErrorAction Stop | Out-Null
Write-Host "restored runtime\build as the junction to $Target"
exit 0
