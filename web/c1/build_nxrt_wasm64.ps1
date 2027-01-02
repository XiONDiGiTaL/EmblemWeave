#requires -Version 5.1
<#
C1 compile milestone: configure and build the nxrt core static library for wasm64 with the Emscripten platform
backend (no graphics shell, no tests, no external video decoders). Produces work/web-c1/cmake-runtime64/libnxrt.a.

Usage (from repository root):
  powershell -ExecutionPolicy Bypass -File web\c1\build_nxrt_wasm64.ps1
#>
param(
    [string]$Repo = "",
    [string]$Emsdk = "",
    [string]$BuildDir = "work/web-c1/cmake-runtime64",
    [int]$Jobs = 6
)
$ErrorActionPreference = "Stop"
if (-not $Repo) { $Repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path }
Set-Location $Repo
if (-not $Emsdk) { $Emsdk = if ($env:EMSDK) { $env:EMSDK } else { Join-Path $env:USERPROFILE "emsdk" } }
if (-not (Test-Path (Join-Path $Emsdk "emsdk_env.bat"))) {
    throw "Emscripten SDK not found at $Emsdk (set EMSDK or pass -Emsdk <emsdk folder>)"
}
$venvScripts = Join-Path $Repo "work\web-c0\venv\Scripts"
$extraPath = if (Test-Path (Join-Path $venvScripts "cmake.exe")) { "$venvScripts;" } else { "" }
$cmd = @"
set PATH=${extraPath}%PATH% && call "$Emsdk\emsdk_env.bat" >nul 2>&1 && emcmake cmake -S engine/fefw-recomp/runtime -B $BuildDir -G Ninja -DCMAKE_BUILD_TYPE=Release -DNXRT_PLATFORM_ONLY=OFF -DNXRT_BUILD_GFX=OFF -DNXRT_BUILD_TESTS=OFF -DNXRT_PCH=OFF -DNXRT_DAV1D=OFF -DNXRT_LIBVPX=OFF "-DCMAKE_C_FLAGS=-sMEMORY64=1 -pthread -DNX_GUEST_PAGED -fwasm-exceptions" "-DCMAKE_CXX_FLAGS=-sMEMORY64=1 -pthread -DNX_GUEST_PAGED -fwasm-exceptions" && cmake --build $BuildDir --target nxrt -j $Jobs
"@
cmd /c $cmd
if ($LASTEXITCODE -ne 0) { throw "nxrt wasm64 build failed" }
$lib = Join-Path $Repo "$BuildDir\libnxrt.a"
if (-not (Test-Path $lib)) { throw "libnxrt.a not produced at $lib" }
$sizeMb = [math]::Round((Get-Item $lib).Length / 1MB, 2)
Write-Host "C1 NXRT WASM64 BUILD COMPLETE: $lib ($sizeMb MB)"
