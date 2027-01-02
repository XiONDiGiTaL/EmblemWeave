#requires -Version 5.1
<#
Real-game mod integration harness for EmblemWeave / WeaveCore.

Stages fixture mods into a temporary mods folder, starts the real game with
--max-seconds for each scenario, and checks the runtime mods report and log.
The game dump is only read; all writes stay in the work folder.

Exit codes: 0 = all scenarios passed, 1 = a check failed, 2 = prerequisites
missing (SKIP).
#>
[CmdletBinding()]
param(
    [string]$WeaveCoreExe = "",
    [string]$Exefs = "",
    [string]$Romfs = "",
    [string]$UncompressedMain = "",
    [string]$BuildDir = "",
    [string]$WorkDir = "",
    [string]$ExtraIni = "",
    [int]$Seconds = 15,
    [switch]$Headless,
    [switch]$Keep
)

$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$runtimeDir = (Resolve-Path (Join-Path $scriptDir "..\..")).Path

function Fail-Skip([string]$message) {
    Write-Host "SKIP: $message"
    exit 2
}

if (-not $WeaveCoreExe) { Fail-Skip "-WeaveCoreExe was not given (path to the built game executable)." }
if (-not (Test-Path -LiteralPath $WeaveCoreExe -PathType Leaf)) { Fail-Skip "game executable not found: $WeaveCoreExe" }
$WeaveCoreExe = (Resolve-Path -LiteralPath $WeaveCoreExe).Path

if (-not $Exefs) { Fail-Skip "-Exefs was not given (real game dump ExeFS folder)." }
if (-not (Test-Path -LiteralPath $Exefs -PathType Container)) { Fail-Skip "ExeFS folder not found: $Exefs" }
$Exefs = (Resolve-Path -LiteralPath $Exefs).Path
$mainName = if ($UncompressedMain) { $UncompressedMain } else { Join-Path $Exefs "main" }
if (-not (Test-Path -LiteralPath $mainName -PathType Leaf)) {
    Fail-Skip "no game main executable: $mainName (pass -UncompressedMain for a ZBIC-compressed ExeFS main)."
}
# The harness knows whether the main is an NSO binary, so it can require the authoritative nso: identity for it.
$expectNso = $false
try {
    $stream = [System.IO.File]::OpenRead($mainName)
    try {
        $magic = New-Object byte[] 4
        if ($stream.Read($magic, 0, 4) -eq 4 -and $magic[0] -eq 0x4E -and $magic[1] -eq 0x53 -and $magic[2] -eq 0x4F -and $magic[3] -eq 0x30) {
            $expectNso = $true
        }
    } finally { $stream.Dispose() }
} catch { }

if (-not $Romfs) { Fail-Skip "-Romfs was not given (real game dump RomFS folder)." }
if (-not (Test-Path -LiteralPath $Romfs -PathType Container)) { Fail-Skip "RomFS folder not found: $Romfs" }
$Romfs = (Resolve-Path -LiteralPath $Romfs).Path

if (-not $BuildDir) { $BuildDir = Join-Path $runtimeDir "build\release" }
if (-not (Test-Path -LiteralPath $BuildDir -PathType Container)) { Fail-Skip "fixture build folder not found: $BuildDir" }
$BuildDir = (Resolve-Path -LiteralPath $BuildDir).Path

$isWindowsExe = $WeaveCoreExe.ToLowerInvariant().EndsWith(".exe")
if ($isWindowsExe) {
    $compatLib = Join-Path $BuildDir "nxrt_test_mod.dll"
    $exceptionLib = Join-Path $BuildDir "nxrt_test_exception_mod.dll"
} else {
    $compatLib = Join-Path $BuildDir "libnxrt_test_mod.so"
    $exceptionLib = Join-Path $BuildDir "libnxrt_test_exception_mod.so"
}
if (-not (Test-Path -LiteralPath $compatLib -PathType Leaf)) { Fail-Skip "fixture library not found: $compatLib (build nxrt_tests first)." }
if (-not (Test-Path -LiteralPath $exceptionLib -PathType Leaf)) { Fail-Skip "fixture library not found: $exceptionLib (build nxrt_tests first)." }

if ($ExtraIni -and -not (Test-Path -LiteralPath $ExtraIni -PathType Leaf)) { Fail-Skip "-ExtraIni file not found: $ExtraIni" }

if (-not $WorkDir) {
    $WorkDir = Join-Path ([System.IO.Path]::GetTempPath()) ("ew-real-integration-" + (Get-Date -Format "yyyyMMdd-HHmmss"))
}
New-Item -ItemType Directory -Force -Path $WorkDir | Out-Null
$WorkDir = (Resolve-Path -LiteralPath $WorkDir).Path
$extraText = if ($ExtraIni) { Get-Content -LiteralPath $ExtraIni -Raw } else { "" }

$script:Failures = 0
$script:ScenariosRun = 0

function Assert-True([bool]$condition, [string]$label) {
    if ($condition) {
        Write-Host "    ok: $label"
    } else {
        Write-Host "    FAIL: $label"
        $script:Failures++
    }
}

function Get-Prop($object, [string]$name) {
    if ($null -eq $object) { return $null }
    $prop = $object.PSObject.Properties[$name]
    if ($null -eq $prop) { return $null }
    return $prop.Value
}

function Join-Text($value) {
    if ($null -eq $value) { return "" }
    if ($value -is [string]) { return $value }
    return (@($value) | ForEach-Object { [string]$_ }) -join "; "
}

function New-Manifest([string]$id, [string]$title, [hashtable]$extra) {
    $manifest = [ordered]@{
        id = $id
        title = $title
        version = "1.0.0"
        supported_api_versions = @("nxmod:3-7")
    }
    if ($extra) {
        foreach ($key in $extra.Keys) { $manifest[$key] = $extra[$key] }
    }
    return ($manifest | ConvertTo-Json -Depth 6)
}

function Add-Mod([string]$modsDir, [string]$folder, [string]$library, [string]$manifestJson, [string]$mode) {
    $dir = Join-Path $modsDir $folder
    $binDir = Join-Path $dir "exefs"
    New-Item -ItemType Directory -Force -Path $binDir | Out-Null
    $leaf = Split-Path -Leaf $library
    Copy-Item -LiteralPath $library -Destination (Join-Path $binDir $leaf)
    if ($manifestJson) {
        Set-Content -LiteralPath (Join-Path $dir "emblemweave.json") -Value $manifestJson -Encoding UTF8 -NoNewline
    }
    if ($mode) {
        Set-Content -LiteralPath (Join-Path $dir "mode.txt") -Value $mode -Encoding ASCII -NoNewline
    }
    return $dir
}

function Invoke-GameRun([string]$runDir, [string]$modsDir, [bool]$startsWithMods) {
    New-Item -ItemType Directory -Force -Path $runDir | Out-Null
    $ini = Join-Path $runDir "emblemweave.ini"
    $lines = @(
        "[log]",
        "path = weavecore.log",
        "[fs]",
        "exefs = $Exefs",
        "romfs = $Romfs",
        "mods = $modsDir",
        "save_dir = $(Join-Path $runDir 'save')"
    )
    if ($UncompressedMain) {
        $mainPath = (Resolve-Path -LiteralPath $UncompressedMain).Path
        $lines += "main = $mainPath"
    }
    if ($extraText) { $lines += $extraText }
    Set-Content -LiteralPath $ini -Value ($lines -join "`r`n") -Encoding UTF8

    $marker = Join-Path $runDir "shutdown-marker.txt"
    if (Test-Path -LiteralPath $marker) { Remove-Item -LiteralPath $marker -Force }
    $env:NXRT_TEST_SHUTDOWN_MARKER = $marker
    $weavecoreArgs = @("--ini", $ini, "--log", (Join-Path $runDir "weavecore.log"), "--max-seconds", "$Seconds")
    if ($Headless) { $weavecoreArgs += "--headless" } else { $weavecoreArgs += "--window" }
    $quotedArgs = @($weavecoreArgs | ForEach-Object { if ([string]$_ -match '\s') { '"' + ([string]$_ -replace '"', '\"') + '"' } else { [string]$_ } })
    $process = Start-Process -FilePath $WeaveCoreExe -ArgumentList $quotedArgs -WorkingDirectory $runDir -PassThru
    if (-not $process.WaitForExit($Seconds * 1000 + 60000)) {
        try { $process.Kill() } catch { }
        Write-Host "    FAIL: game did not exit within the harness timeout"
        $script:Failures++
    }
    $exitCode = $process.ExitCode
    Remove-Item Env:\NXRT_TEST_SHUTDOWN_MARKER -ErrorAction SilentlyContinue

    $reportPath = Join-Path $runDir "weavecore.mods.json"
    $logPath = Join-Path $runDir "weavecore.log"
    $report = $null
    if (Test-Path -LiteralPath $reportPath -PathType Leaf) {
        try { $report = Get-Content -LiteralPath $reportPath -Raw | ConvertFrom-Json } catch { }
    }
    $log = ""
    if (Test-Path -LiteralPath $logPath -PathType Leaf) { $log = Get-Content -LiteralPath $logPath -Raw }
    $markerCount = 0
    if (Test-Path -LiteralPath $marker -PathType Leaf) {
        $markerCount = ((Get-Content -LiteralPath $marker -Raw) -replace "[^x]", "").Length
    }
    return [pscustomobject]@{
        RunDir = $runDir
        ReportPath = $reportPath
        LogPath = $logPath
        Report = $report
        Log = $log
        ExitCode = $exitCode
        ShutdownMarkerCount = $markerCount
    }
}

function Get-Rows($report) {
    if ($null -eq $report) { return @() }
    return @($report.mods)
}

function Get-Discovered($report) {
    if ($null -eq $report) { return @() }
    return @($report.discovered)
}

function Test-Common([string]$name, $run) {
    Assert-True ($run.ExitCode -eq 0 -or $run.ExitCode -eq 124) "game reached end-of-run teardown (exit code $($run.ExitCode))"
    Assert-True ($null -ne $run.Report) "mods report written: $($run.ReportPath)"
    if ($null -eq $run.Report) { return }
    $build = [string](Get-Prop $run.Report "game_build")
    Assert-True ($build -match '^(nso:[0-9A-F]{40}|exefs-fnv1a64:[0-9a-f]{16})$') "report meta has a valid game build identity: '$build'"
    if ($expectNso) {
        Assert-True ($build -match '^nso:[0-9A-F]{40}$') "the NSO main produced the authoritative nso: build ID"
    }
}

function Start-Scenario([string]$name) {
    $script:ScenariosRun++
    Write-Host ""
    Write-Host "[$($script:ScenariosRun)] $name"
    $runDir = Join-Path $WorkDir ("{0:D2}-{1}" -f $script:ScenariosRun, $name)
    $modsDir = Join-Path $runDir "mods"
    if (Test-Path -LiteralPath $runDir) { Remove-Item -LiteralPath $runDir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $modsDir | Out-Null
    return [pscustomobject]@{ RunDir = $runDir; ModsDir = $modsDir }
}

# 1. No mods.
$s = Start-Scenario "no_mods"
$run = Invoke-GameRun $s.RunDir $s.ModsDir $false
Test-Common "no_mods" $run ""
Assert-True ((Get-Rows $run.Report).Count -eq 0) "no mod rows"
Assert-True ((Get-Discovered $run.Report).Count -eq 0) "no discovered mods"

# 2. Compatible mod.
$s = Start-Scenario "compatible_mod"
Add-Mod $s.ModsDir "A_Compatible" $compatLib (New-Manifest "fixture.compatible" "Compatible Fixture" @{}) "" | Out-Null
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "compatible_mod" $run ""
$rows = Get-Rows $run.Report
$disc = Get-Discovered $run.Report
$disk = @($disc | Where-Object { (Get-Prop $_ "folder") -eq "A_Compatible" }) | Select-Object -First 1
Assert-True ($rows.Count -eq 1) "one code-mod row"
if ($rows.Count -ge 1) {
    Assert-True ((Get-Prop $rows[0] "status") -eq "started") "row status is started (got '$(Get-Prop $rows[0] "status")')"
    Assert-True (-not (Get-Prop $rows[0] "rejected")) "row is not rejected"
    Assert-True ((Join-Text (Get-Prop $rows[0] "compatibility_errors")).Length -eq 0) "no blocking compatibility errors"
}
Assert-True ($null -ne $disk -and (Get-Prop $disk "validated") -eq $true -and (Get-Prop $disk "eligible") -eq $true -and (Get-Prop $disk "rejected") -eq $false) "discovered entry is validated and eligible"
Assert-True ($run.ShutdownMarkerCount -eq 1) "shutdown export called once on teardown (got $($run.ShutdownMarkerCount))"

# 3. Incompatible API requirement.
$s = Start-Scenario "incompatible_api"
Add-Mod $s.ModsDir "A_BadApi" $compatLib (New-Manifest "fixture.badapi" "Bad API Fixture" @{ supported_api_versions = @("nxmod:1-3") }) "" | Out-Null
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "incompatible_api" $run ""
$rows = Get-Rows $run.Report
Assert-True ($rows.Count -eq 1) "one rejected row"
if ($rows.Count -eq 1) {
    $why = Join-Text (Get-Prop $rows[0] "compatibility_errors")
    Assert-True ((Get-Prop $rows[0] "rejected") -eq $true) "row rejected"
    Assert-True ((Get-Prop $rows[0] "status") -eq "rejected") "row status is rejected"
    Assert-True ($why -match "NxModApi") "reason names the NxModApi requirement: '$why'"
}
Assert-True ($run.ShutdownMarkerCount -eq 0) "rejected library was not loaded (no shutdown export)"
Assert-True ($run.Log -match "rejected by compatibility check") "log explains the rejection"

# 4. Missing dependency.
$s = Start-Scenario "missing_dependency"
Add-Mod $s.ModsDir "A_MissingDep" $compatLib (New-Manifest "fixture.missingdep" "Missing Dependency Fixture" @{ dependencies = @("fixture.missing") }) "" | Out-Null
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "missing_dependency" $run ""
$rows = Get-Rows $run.Report
Assert-True ($rows.Count -eq 1) "one rejected row"
if ($rows.Count -eq 1) {
    $why = Join-Text (Get-Prop $rows[0] "compatibility_errors")
    Assert-True ((Get-Prop $rows[0] "rejected") -eq $true -and (Get-Prop $rows[0] "status") -eq "rejected") "row rejected"
    Assert-True ($why -match "missing dependency: fixture\.missing") "reason names the missing dependency: '$why'"
}
Assert-True ($run.ShutdownMarkerCount -eq 0) "no rejected library loaded"

# 5. Active conflict: both sides rejected.
$s = Start-Scenario "conflict"
Add-Mod $s.ModsDir "A_Conflict" $compatLib (New-Manifest "fixture.conflict.a" "Conflict A" @{ conflicts = @("fixture.conflict.b") }) "" | Out-Null
Add-Mod $s.ModsDir "B_Conflict" $compatLib (New-Manifest "fixture.conflict.b" "Conflict B" @{ conflicts = @("fixture.conflict.a") }) "" | Out-Null
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "conflict" $run ""
$rows = Get-Rows $run.Report
Assert-True ($rows.Count -eq 2) "two rejected rows"
foreach ($row in $rows) {
    $why = Join-Text (Get-Prop $row "compatibility_errors")
    Assert-True ((Get-Prop $row "rejected") -eq $true -and (Get-Prop $row "status") -eq "rejected") "folder '$((Get-Prop $row 'folder'))' rejected"
    Assert-True ($why -match "conflicts with enabled mod") "conflict reason present: '$why'"
}
Assert-True ($run.ShutdownMarkerCount -eq 0) "no conflicting library loaded"

# 6. Malformed manifest.
$s = Start-Scenario "malformed_manifest"
Add-Mod $s.ModsDir "A_Malformed" $compatLib "{ not json" "" | Out-Null
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "malformed_manifest" $run ""
$rows = Get-Rows $run.Report
Assert-True ($rows.Count -eq 1) "one rejected row"
if ($rows.Count -eq 1) {
    $why = Join-Text (Get-Prop $rows[0] "compatibility_errors")
    Assert-True ((Get-Prop $rows[0] "rejected") -eq $true -and (Get-Prop $rows[0] "status") -eq "rejected") "row rejected"
    Assert-True (([string](Get-Prop $rows[0] "manifest_error")).Length -gt 0) "manifest_error present"
    Assert-True ($why -match "invalid manifest") "reason names the invalid manifest: '$why'"
}
Assert-True ($run.ShutdownMarkerCount -eq 0) "malformed manifest did not load the library"
Assert-True ($run.Log -match "rejected by compatibility check") "log explains the rejection"

# 7. Mod fails during initialization.
$s = Start-Scenario "init_failure"
$dir = Add-Mod $s.ModsDir "A_InitThrow" $exceptionLib (New-Manifest "fixture.initthrow" "Init Throw Fixture" @{}) "init_throw"
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "init_failure" $run ""
$rows = Get-Rows $run.Report
Assert-True ($rows.Count -eq 1) "one declined row"
if ($rows.Count -eq 1) {
    $why = Join-Text (Get-Prop $rows[0] "compatibility_errors")
    Assert-True ((Get-Prop $rows[0] "status") -eq "declined" -and (Get-Prop $rows[0] "state") -eq "declined") "row is declined after the caught init exception (status '$(Get-Prop $rows[0] "status")', state '$(Get-Prop $rows[0] "state")')"
    Assert-True ($why -match "fixture nxmod_init failure") "reason records the caught init failure: '$why'"
}
Assert-True (-not (Test-Path -LiteralPath (Join-Path $dir "shutdown.txt"))) "declined init did not get nxmod_shutdown"

# 8. Mod repeatedly fails during callbacks.
$s = Start-Scenario "repeated_callback_failure"
Add-Mod $s.ModsDir "A_FrameThrow" $exceptionLib (New-Manifest "fixture.framethrow" "Frame Throw Fixture" @{}) "frame_throw" | Out-Null
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "repeated_callback_failure" $run ""
$rows = Get-Rows $run.Report
Assert-True ($rows.Count -eq 1) "one started row"
if ($rows.Count -eq 1) {
    $warn = Join-Text (Get-Prop $rows[0] "compatibility_warnings")
    $errors = [int](Get-Prop $rows[0] "callback_errors")
    Assert-True ((Get-Prop $rows[0] "status") -eq "started") "mod stays started while callback is disabled"
    Assert-True ($errors -ge 2) "callback_errors counted repeatedly (got $errors)"
    Assert-True ($warn -match "callback error\(s\) caught") "report warning names the caught callback errors: '$warn'"
}
Assert-True ($run.Log -match "disabled after .* exceptions|callback error|exception") "log records the callback failure"
Assert-True ($run.ShutdownMarkerCount -eq 1) "initialized mod got nxmod_shutdown once (got $($run.ShutdownMarkerCount))"

# 9. Runtime shutdown with active mods.
$s = Start-Scenario "shutdown_active"
Add-Mod $s.ModsDir "A_Active" $compatLib (New-Manifest "fixture.active" "Active Fixture" @{}) "" | Out-Null
$run = Invoke-GameRun $s.RunDir $s.ModsDir $true
Test-Common "shutdown_active" $run ""
Assert-True ($run.ShutdownMarkerCount -eq 1) "active mod got nxmod_shutdown once on shutdown (got $($run.ShutdownMarkerCount))"
if ($run.Report) {
    $rows = Get-Rows $run.Report
    Assert-True ($rows.Count -eq 1 -and (Get-Prop $rows[0] "status") -eq "started") "report keeps the started row through shutdown"
}

Write-Host ""
Write-Host "Scenarios run: $script:ScenariosRun, failed checks: $script:Failures"
Write-Host "Work folder: $WorkDir"
if (-not $Keep) {
    try { Remove-Item -LiteralPath $WorkDir -Recurse -Force } catch { Write-Host "Note: could not remove work folder: $($_.Exception.Message)" }
}
if ($script:Failures -gt 0) { exit 1 }
exit 0
