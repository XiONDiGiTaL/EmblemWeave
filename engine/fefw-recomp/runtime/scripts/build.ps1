<#
.SYNOPSIS
    Configure + build (+ test) the fefw-recomp runtime with structured build events.
.DESCRIPTION
    Builds the C++ runtime using clang-cl, CMake, and Ninja.
    Emits JSON Lines structured build events for monitoring and CI integration.
    Uses adaptive memory-aware concurrency calculation.

    The MSVC + LLVM + CMake + Ninja environment from scripts\env.cmd is imported into this
    PowerShell process, and cmake, ninja and ctest are then started directly. The earlier version
    ran everything through `cmd /c "call env.cmd && cmake ..."`, where the nested quotes made cmd
    fail before cmake ever started; the captured output was thrown away and the script exited with
    that raw code, so a broken configure looked like an empty run with no build directory.
.OUTPUTS
    <checkout>\build\<config>
    JSON Lines events on stdout when -StructuredEvents is specified.
#>

param(
    [string]$Config = "Release",
    [switch]$Test,
    [switch]$Clean,
    [string]$Filter = "",
    [switch]$Verbose,
    [int]$Jobs = 0,
    [string]$CMakeArgs = "",
    [ValidateSet('conservative','aggressive','max')][string]$ConcurrencyMode = 'conservative',
    [switch]$StructuredEvents,
    [string]$BuildId = $([guid]::NewGuid().ToString()),
    [string]$ToolchainLockPath = "$PSScriptRoot\..\tools.lock"
)

$ErrorActionPreference = "Stop"

# Import build events module if structured events requested
if ($StructuredEvents) {
    Import-Module "$PSScriptRoot\BuildEvents.psm1" -ArgumentList $BuildId
    Initialize-EventWriter
}

function Get-AdaptiveJobCount {
    param(
        [ValidateSet('conservative','aggressive','max')][string]$Mode = 'conservative',
        [int]$ManualOverride = 0
    )
    if ($ManualOverride -gt 0) { return $ManualOverride }

    # Get logical processor count
    $cores = (Get-CimInstance Win32_Processor | Measure-Object -Property NumberOfLogicalProcessors -Sum).Sum
    if (-not $cores -or $cores -lt 1) { $cores = [Environment]::ProcessorCount }

    # Get available physical memory in GB
    $memGB = [math]::Floor((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)

    # Estimate memory per compile job (clang-cl with debug info can use 1-2 GB)
    $memPerJobGB = 1.5

    switch ($Mode) {
        'conservative' {
            # Leave 1-2 cores free for system, limit by RAM with 4GB headroom
            $byCores = [math]::Max(1, $cores - 2)
            $byMem = [math]::Max(1, [math]::Floor(($memGB - 4) / $memPerJobGB))
            return [math]::Min($byCores, $byMem)
        }
        'aggressive' {
            # Use all cores, limit by RAM with 2GB headroom
            $byCores = $cores
            $byMem = [math]::Max(1, [math]::Floor(($memGB - 2) / $memPerJobGB))
            return [math]::Min($byCores, $byMem)
        }
        'max' {
            # No RAM limit, all cores
            return $cores
        }
    }
}

function Get-ToolchainFingerprint {
    $vswhere = "$env:ProgramFiles(x86)\Microsoft Visual Studio\Installer\vswhere.exe"
    $vsPath = if (Test-Path $vswhere) {
        & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    } else { "" }

    $msvcVer = if (Test-Path "$vsPath\VC\Tools\MSVC") {
        Get-ChildItem "$vsPath\VC\Tools\MSVC" | Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty Name
    } else { "" }

    $clangVer = ""
    $lldPresent = $false
    $clangPaths = @("$env:NX_LLVM", "$env:ProgramFiles\LLVM\bin", "$env:LOCALAPPDATA\Microsoft\WinGet\Links")
    foreach ($p in $clangPaths) {
        if (Test-Path "$p\clang-cl.exe") {
            $clangVer = (& "$p\clang-cl.exe" --version 2>$null | Select-String -Pattern "clang version ([\d.]+)" | ForEach-Object { $_.Matches[0].Groups[1].Value })
            $lldPresent = Test-Path "$p\lld-link.exe"
            break
        }
    }

    $cmakeVer = (cmake --version 2>$null | Select-String -Pattern "cmake version ([\d.]+)" | ForEach-Object { $_.Matches[0].Groups[1].Value })
    $ninjaVer = (ninja --version 2>$null)

    return "$vsPath|$msvcVer|$clangVer|$lldPresent|$cmakeVer|$ninjaVer"
}

<#
    Runs env.cmd once and copies every variable it sets into this process, so the compiler,
    linker, CMake and Ninja it prepares are the ones the tools below actually use. cmake and
    ninja are then started without a cmd wrapper: a command line is not re-quoted, nothing
    between here and the tool can silently eat an argument, and a failure is a failure of the
    tool rather than of the shell that was supposed to launch it.
#>
function Import-BuildEnvironment {
    param([string]$Path)

    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Build environment script not found: $Path"
    }

    $lines = & cmd /c "call `"$Path`" >nul 2>&1 && set"
    if ($LASTEXITCODE -ne 0) {
        throw "env.cmd failed with exit code $LASTEXITCODE ($Path), so the compiler environment is not set up"
    }

    foreach ($line in $lines) {
        $split = $line.IndexOf('=')
        if ($split -le 0) { continue }
        $name = $line.Substring(0, $split)
        $value = $line.Substring($split + 1)
        Set-Item -Path "Env:$name" -Value $value -ErrorAction SilentlyContinue
    }

    foreach ($tool in @('cmake', 'ninja')) {
        $found = Get-Command $tool -ErrorAction SilentlyContinue
        if (-not $found) { throw "$tool is still not on PATH after $Path" }
    }
    $clang = Get-Command clang-cl -ErrorAction SilentlyContinue
    if (-not $clang) { throw "clang-cl is not on PATH after $Path (set NX_TOOLCHAIN or NX_LLVM_BIN)" }
    Write-Verbose "cmake $((Get-Command cmake).Source); ninja $((Get-Command ninja).Source); clang-cl $($clang.Source)"
}

<#
    Runs a native tool, streams its output, and returns its exit code. On failure the captured
    output is printed, because the reason a configure or a link stopped is in there.
#>
function Invoke-Tool {
    param(
        [string]$Name,
        [scriptblock]$Invoke
    )

    # A native tool writes warnings to stderr, and with ErrorActionPreference Stop that would end the
    # script as if the command had failed. The exit code decides, not the stream.
    $previousPreference = $ErrorActionPreference
    $previousNativePreference = $null
    if (Test-Path Variable:\PSNativeCommandUseErrorActionPreference) {
        $previousNativePreference = $PSNativeCommandUseErrorActionPreference
        $PSNativeCommandUseErrorActionPreference = $false
    }
    $ErrorActionPreference = 'Continue'
    try {
        $output = & $Invoke 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $previousPreference
        if ($null -ne $previousNativePreference) {
            $PSNativeCommandUseErrorActionPreference = $previousNativePreference
        }
    }
    if ($code -ne 0) {
        Write-Host "--- $Name output (exit $code) ---" -ForegroundColor Red
        $output | ForEach-Object { Write-Host $_ }
        Write-Host "--- end $Name output ---" -ForegroundColor Red
    }
    return [pscustomobject]@{ ExitCode = $code; Output = $output }
}

$root = Split-Path -Parent $PSScriptRoot
$bd = Join-Path $root ("build\" + $Config.ToLower())

# Emit build started event. The fingerprint is taken after the environment is imported, so the
# versions it records are the ones the build uses.
$env_cmd = Join-Path $PSScriptRoot "env.cmd"
Import-BuildEnvironment -Path $env_cmd

# runtime\build is usually the junction to a build folder on another drive, and that folder holds the test artifacts.
# When the junction is gone, this build would make its own folder inside the checkout and the artifacts would quietly
# stop being the ones a test run uses, so say which folder this run writes to before it starts.
$linkGuard = Join-Path $PSScriptRoot 'runtime_build_link.ps1'
if (Test-Path $linkGuard) {
    & $linkGuard -Mode Ensure -Target $env:NXRUNTIME_BUILD_DIR
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "this run builds into $bd, not the shared runtime test build (see the line above)"
    }
}

if ($StructuredEvents) {
    $fingerprint = Get-ToolchainFingerprint
    $buildConfig = @{
        jobs = 0  # Will be updated after job calculation
        memory_limit_mb = $null
        sccache_enabled = $false
        incremental = -not $Clean
        target = $Config
        features = @()
    }
    Start-BuildEvent -ToolchainFingerprint $fingerprint -Config $buildConfig
}

if ($Clean -and (Test-Path $bd)) {
    if ($StructuredEvents) { Warning-Event "Cleaning build directory: $bd" }
    Remove-Item -Recurse -Force $bd
}

# Resolve job count: explicit -Jobs > NX_JOBS env > adaptive
if ($Jobs -le 0) {
    $Jobs = if ($env:NX_JOBS) { [int]$env:NX_JOBS } else { Get-AdaptiveJobCount -Mode $ConcurrencyMode }
}

if ($StructuredEvents) {
    $cores = (Get-CimInstance Win32_Processor | Measure-Object -Property NumberOfLogicalProcessors -Sum).Sum
    $memGB = [math]::Floor((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
    Write-Host "Build concurrency: $Jobs jobs (mode: $ConcurrencyMode, cores: $cores, RAM: $memGB GB)" -ForegroundColor Cyan
    $buildConfig.jobs = $Jobs
}

$configureArgs = @(
    '-S', $root,
    '-B', $bd,
    '-G', 'Ninja',
    "-DCMAKE_BUILD_TYPE=$Config",
    '-DCMAKE_C_COMPILER=clang-cl',
    '-DCMAKE_CXX_COMPILER=clang-cl'
)

# Configure sccache
$sccache = (Get-Command sccache -ErrorAction SilentlyContinue).Source
if (-not $sccache -and $env:NX_TOOLCHAIN -and (Test-Path (Join-Path $env:NX_TOOLCHAIN 'bin\sccache.exe'))) {
    $sccache = Join-Path $env:NX_TOOLCHAIN 'bin\sccache.exe'
}
if ($sccache) {
    if ($StructuredEvents) { $buildConfig.sccache_enabled = $true }
    # one cache for every build folder, kept small (the disk is nearly full)
    if (-not $env:SCCACHE_DIR) { $env:SCCACHE_DIR = Join-Path $root "..\work\build\sccache" }
    if (-not $env:SCCACHE_CACHE_SIZE) { $env:SCCACHE_CACHE_SIZE = '4G' }
    # The paths in a command line are rewritten to paths under the source tree, so the objects of this checkout are the ones a
    # build from another folder (a worktree, a second drive) makes.
    if (-not $env:SCCACHE_BASEDIR) { $env:SCCACHE_BASEDIR = (Resolve-Path (Join-Path $root '..\..\..')).Path }
    $sccache = $sccache.Replace('\', '/')
    $configureArgs += "-DCMAKE_C_COMPILER_LAUNCHER=$sccache"
    $configureArgs += "-DCMAKE_CXX_COMPILER_LAUNCHER=$sccache"
}
if ($CMakeArgs) { $configureArgs += ($CMakeArgs -split '\s+' | Where-Object { $_ }) }

$buildArgs = @('--build', $bd, '-j', "$Jobs")
if ($Verbose) { $buildArgs += '--verbose' }

# Stage 1: Configure
if ($StructuredEvents) {
    Start-StageEvent -StageId "configure" -StageName "Configure (CMake)" -StageIndex 1 -TotalStages 3
    Progress-StageEvent -StageId "configure" -Progress 0.1 -Message "Running CMake configure"
}

$stage = Invoke-Tool -Name 'cmake configure' -Invoke { & cmake @configureArgs }
if ($stage.ExitCode -ne 0) {
    if ($StructuredEvents) {
        Fail-StageEvent -StageId "configure" -Error ($stage.Output -join "`n")
        Complete-BuildEvent -Success $false -Summary @{ stages_completed = 0; stages_failed = 1; total_warnings = 0; total_errors = 1; cache_hits = 0; cache_misses = 0; peak_memory_mb = 0 }
        Close-EventWriter
    }
    Write-Host "CMake configure failed with exit code $($stage.ExitCode). Build directory: $bd" -ForegroundColor Red
    exit 1
}
if ($StructuredEvents) {
    Progress-StageEvent -StageId "configure" -Progress 1.0 -Message "CMake configure completed"
    Complete-StageEvent -StageId "configure" -Success $true -Output "CMake configure successful"
}

# Stage 2: Build
if ($StructuredEvents) {
    Start-StageEvent -StageId "build" -StageName "Build (Ninja)" -StageIndex 2 -TotalStages 3
    Progress-StageEvent -StageId "build" -Progress 0.1 -Message "Starting Ninja build with $Jobs jobs"
}

$stage = Invoke-Tool -Name 'cmake build' -Invoke { & cmake @buildArgs }
if ($stage.ExitCode -ne 0) {
    if ($StructuredEvents) {
        Fail-StageEvent -StageId "build" -Error ($stage.Output -join "`n")
        Complete-BuildEvent -Success $false -Summary @{ stages_completed = 1; stages_failed = 1; total_warnings = 0; total_errors = 1; cache_hits = 0; cache_misses = 0; peak_memory_mb = 0 }
        Close-EventWriter
    }
    Write-Host "Ninja build failed with exit code $($stage.ExitCode). Build directory: $bd" -ForegroundColor Red
    exit 1
}
if ($StructuredEvents) {
    Progress-StageEvent -StageId "build" -Progress 1.0 -Message "Ninja build completed"
    Complete-StageEvent -StageId "build" -Success $true -Output "Build successful"
}

# Stage 3: Test (if requested)
$testSuccess = $true
$testOutput = ""
if ($Test) {
    if ($StructuredEvents) {
        Start-StageEvent -StageId "test" -StageName "Test (CTest)" -StageIndex 3 -TotalStages 3
        Progress-StageEvent -StageId "test" -Progress 0.1 -Message "Running CTest"
    }
    $ctestArgs = @('--test-dir', $bd, '--output-on-failure')
    if ($Filter) { $ctestArgs += @('-R', $Filter) }
    $stage = Invoke-Tool -Name 'ctest' -Invoke { & ctest @ctestArgs }
    $testOutput = $stage.Output -join "`n"
    # A passing run is the result somebody asked for, so it is printed as well: the per-test lines
    # and the summary are the only record of what ran.
    $stage.Output | ForEach-Object { Write-Host $_ }
    if ($stage.ExitCode -ne 0) {
        $testSuccess = $false
        if ($StructuredEvents) { Fail-StageEvent -StageId "test" -Error $testOutput }
    } elseif ($StructuredEvents) {
        Progress-StageEvent -StageId "test" -Progress 1.0 -Message "Tests completed"
        Complete-StageEvent -StageId "test" -Success $true -Output "Tests passed"
    }
}

# Finalize
if ($StructuredEvents) {
    $stagesCompleted = if ($Test) { if ($testSuccess) { 3 } else { 2 } } else { 2 }
    $stagesFailed = if ($Test -and -not $testSuccess) { 1 } else { 0 }
    $summary = @{
        stages_completed = $stagesCompleted
        stages_failed = $stagesFailed
        total_warnings = 0
        total_errors = if ($testSuccess) { 0 } else { 1 }
        cache_hits = 0  # Would need sccache stats
        cache_misses = 0
        peak_memory_mb = 0
    }
    Complete-BuildEvent -Success $testSuccess -Summary $summary
    Close-EventWriter
}

if (-not $testSuccess) {
    Write-Host "Tests failed (filter: '$Filter'). Build directory: $bd" -ForegroundColor Red
    exit 1
}

exit 0
