<#
.SYNOPSIS
    Copy the repository's runtime sources over an installed engine tree, keeping the
    installed runtime\build junction intact.
.DESCRIPTION
    The installed engine tree is a copy of engine\fefw-recomp; its runtime\build is a
    junction to the runtime test build, which holds nxrt_tests.exe and is deliberately
    outside the checkout. A plain recursive copy follows that junction: it copies the
    other drive's contents into the checkout's place and leaves the link pointing at
    nothing useful, so the next build writes a folder nobody reads.

    This copies files only, never the junction, records the junction's target before
    the copy, and verifies (restoring it if needed) afterwards. It refuses to run when
    the destination runtime\build is a real folder, because that means the artifacts
    already moved and copying over it would hide the fact.
.PARAMETER Source
    The repository's runtime folder. Defaults to ..\engine\fefw-recomp\runtime beside
    this script.
.PARAMETER Destination
    The installed runtime folder, for example <install-folder>\engine\fefw-recomp\runtime.
.PARAMETER DryRun
    List what would be copied without writing anything.
#>
param(
    [string]$Source = '',
    [Parameter(Mandatory = $true)][string]$Destination,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

# $PSScriptRoot is not filled in a param default, so the default source is worked out here.
if (-not $Source) {
    $repo = Split-Path -Parent $PSScriptRoot   # this script lives in the repository's tools folder
    $Source = Join-Path $repo 'engine\fefw-recomp\runtime'
}

if (-not (Test-Path -LiteralPath $Source)) { throw "source runtime folder not found: $Source" }
if (-not (Test-Path -LiteralPath $Destination)) { throw "installed runtime folder not found: $Destination" }

$link = Join-Path $Destination 'build'
$guard = Join-Path $Source 'scripts\runtime_build_link.ps1'

function Get-LinkTarget {
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item -or -not $item.LinkType) { return $null }
    $target = $item.Target
    if ($target -is [array]) { $target = $target[0] }
    if ($target) { return [string]$target }
    return 'unknown'
}

$linkTarget = Get-LinkTarget -Path $link
if (-not $linkTarget -and (Test-Path -LiteralPath $link)) {
    throw "runtime\build in $Destination is a real folder, not the junction to the runtime test build. " +
        "Move its contents to the build folder you want and recreate the junction first; copying over it would hide that."
}

$copied = 0
$skipped = 0
Get-ChildItem -LiteralPath $Source -Recurse -File -Force | ForEach-Object {
    $relative = $_.FullName.Substring($Source.Length).TrimStart('\')
    if ($relative -like 'build\*' -or $relative -like 'build_output*.log' -or $relative -eq 'build') { $skipped++; return }
    $to = Join-Path $Destination $relative
    if ($DryRun) { Write-Host "would copy $relative"; return }
    $parent = Split-Path -Parent $to
    if (-not (Test-Path -LiteralPath $parent)) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
    if (-not (Test-Path -LiteralPath $to) -or (Get-FileHash $_.FullName).Hash -ne (Get-FileHash $to).Hash) {
        Copy-Item -LiteralPath $_.FullName -Destination $to -Force
        $copied++
    }
}

if ($DryRun) { Write-Host "dry run: $skipped build files skipped"; exit 0 }

Write-Host "copied $copied file(s) into $Destination; $skipped build file(s) skipped"

# The junction has to be the junction after the copy, not a folder the copy made.
if ($guard -and (Test-Path -LiteralPath $guard)) {
    & $guard -Mode Ensure -Target $linkTarget
    $state = $LASTEXITCODE
} else {
    $state = if (Get-LinkTarget -Path $link) { 0 } else { 1 }
}
if ($state -ne 0) {
    throw "runtime\build is not the junction to the runtime test build after copying (see the warning above). " +
        "Pass -Target or set NXRUNTIME_BUILD_DIR to the build folder so it can be restored."
}

exit 0
