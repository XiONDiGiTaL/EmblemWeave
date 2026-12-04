<#
.SYNOPSIS
    Run nxrt_gfx_tests with the cached Khronos validation layer.

.DESCRIPTION
    Points VK_LAYER_PATH at the project-local validation-layer cache
    (engine\fefw-recomp\.cache\vulkan-validation), enables the runtime's
    validation setting, and runs nxrt_gfx_tests.exe from build\release.

    If the cache is empty, the layer is copied into it from -LayerPath, the
    Vulkan SDK in VULKAN_SDK, VK_LAYER_PATH, or the old
    engine\fefw-recomp\work\vulkan-validation folder. The cache is outside
    work and build, so cleaning those folders does not remove the setup.

.PARAMETER BuildDir
    Folder holding nxrt_gfx_tests.exe. Defaults to build\release next to this
    script.

.PARAMETER LayerPath
    A folder holding VkLayer_khronos_validation.json and the matching DLL.
    When given, it is used directly instead of the project cache.

.PARAMETER List
    Print the test groups instead of running the suite.

.PARAMETER TestArgs
    Test group names or flags passed to nxrt_gfx_tests. Defaults to --all.

.EXAMPLE
    pwsh scripts\run_gfx_tests.ps1

.EXAMPLE
    pwsh scripts\run_gfx_tests.ps1 gfx_device

.EXAMPLE
    pwsh scripts\run_gfx_tests.ps1 gfx_nvn_scene_clear
#>
[CmdletBinding(PositionalBinding = $false)]
param(
    [Parameter(Position = 0, ValueFromRemainingArguments = $true)]
    [string[]]$TestArgs = @(),
    [string]$BuildDir = "",
    [string]$LayerPath = "",
    [switch]$List
)

$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$cacheDir = Join-Path $projectRoot ".cache\vulkan-validation"
$manifestName = "VkLayer_khronos_validation.json"
$dllName = "VkLayer_khronos_validation.dll"

function Test-LayerDir {
    param([string]$Dir)
    if ([string]::IsNullOrWhiteSpace($Dir)) { return $false }
    return (Test-Path -LiteralPath (Join-Path $Dir $manifestName) -PathType Leaf) -and
           (Test-Path -LiteralPath (Join-Path $Dir $dllName) -PathType Leaf)
}

function Copy-Layer {
    param([string]$From)
    New-Item -ItemType Directory -Force -Path $cacheDir | Out-Null
    Copy-Item -LiteralPath (Join-Path $From $manifestName) -Destination $cacheDir -Force
    Copy-Item -LiteralPath (Join-Path $From $dllName) -Destination $cacheDir -Force
}

if ($LayerPath) {
    $layerDir = (Resolve-Path -LiteralPath $LayerPath).Path
    if (-not (Test-LayerDir $layerDir)) {
        throw "LayerPath '$layerDir' must contain $manifestName and $dllName."
    }
} else {
    if (-not (Test-LayerDir $cacheDir)) {
        $sources = @()
        if ($env:VULKAN_SDK) { $sources += (Join-Path $env:VULKAN_SDK "Bin") }
        if ($env:VK_LAYER_PATH) { $sources += ($env:VK_LAYER_PATH -split [IO.Path]::PathSeparator) }
        $sources += (Join-Path $projectRoot "work\vulkan-validation")

        $seed = $sources | Where-Object {
            $_ -and (Test-LayerDir $_) -and ($_ -ne $cacheDir)
        } | Select-Object -First 1

        if (-not $seed) {
            throw "No cached $manifestName and $dllName. Install the Vulkan SDK, copy both files to '$cacheDir', or pass -LayerPath <dir>."
        }

        Copy-Layer $seed
        Write-Host "Cached validation layer from $seed"
    }
    $layerDir = $cacheDir
}

# Keep any layer paths already configured; ours is searched first.
$layerPath = $layerDir
if ($env:VK_LAYER_PATH) {
    $layerPath = "$layerDir$([IO.Path]::PathSeparator)$env:VK_LAYER_PATH"
}
$env:VK_LAYER_PATH = $layerPath
$env:NXRT_GFX_VALIDATION = "1"
# CTest runs the graphics tests with hidden windows; do the same by hand.
$env:NXRT_GFX_HIDDEN = "1"

if (-not $BuildDir) {
    $BuildDir = Join-Path $PSScriptRoot "..\build\release"
}
$buildDir = (Resolve-Path -LiteralPath $BuildDir).Path
$testExe = Join-Path $buildDir "nxrt_gfx_tests.exe"
if (-not (Test-Path -LiteralPath $testExe -PathType Leaf)) {
    throw "nxrt_gfx_tests.exe was not found in '$buildDir'. Build it first with: pwsh scripts\build.ps1 -Test"
}

if ($List) {
    $TestArgs = @("--list")
} elseif ($TestArgs.Count -eq 0) {
    $TestArgs = @("--all")
}

Write-Host "VK_LAYER_PATH=$env:VK_LAYER_PATH"
Write-Host "Running $testExe $($TestArgs -join ' ')"

$code = 1
Push-Location -LiteralPath $buildDir
try {
    & $testExe @TestArgs
    $code = $LASTEXITCODE
} finally {
    Pop-Location
}

exit $code
