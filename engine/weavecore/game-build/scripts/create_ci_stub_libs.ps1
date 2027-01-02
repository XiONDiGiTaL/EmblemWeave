# Creates the six imported lifted-module libraries as CI-only placeholders. The real fortunesweave_*.lib files are produced from a
# game dump and are not in the repository, but weavecore.exe needs their nxmod_* descriptors at link time. These placeholders let
# CI compile the whole runtime and link the complete executable; the resulting exe is a link check, not a playable build.
#
# Run this after runtime\scripts\env.cmd has put clang-cl, llvm-lib and the MSVC environment on PATH.
param(
    [Parameter(Mandatory = $true)][string]$OutDir
)

$ErrorActionPreference = 'Stop'
$recomp = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$runtimeInclude = Join-Path $recomp 'runtime\include'
$recompInclude = Join-Path $recomp 'recomp\include'
$out = [IO.Path]::GetFullPath($OutDir)
New-Item -ItemType Directory -Force -Path $out | Out-Null

$source = Join-Path $out 'nxmods_ci_stub.cpp'
@'
// CI-only link fixture: the game-derived lifted modules are not available to CI. The runtime only needs these descriptors
// to resolve weavecore_main.cpp's references while linking; it never runs a game with them in this job.
#include "nxrt/nxmodule.h"

extern "C" {
extern const NxModule nxmod_main = {};
extern const NxModule nxmod_sdk = {};
extern const NxModule nxmod_subsdk0 = {};
extern const NxModule nxmod_subsdk1 = {};
extern const NxModule nxmod_subsdk2 = {};
extern const NxModule nxmod_rtld = {};
extern const uint32_t nxmod_main_abi = 0;
extern const uint32_t nxmod_sdk_abi = 0;
extern const uint32_t nxmod_subsdk0_abi = 0;
extern const uint32_t nxmod_subsdk1_abi = 0;
extern const uint32_t nxmod_subsdk2_abi = 0;
extern const uint32_t nxmod_rtld_abi = 0;
}
'@ | Set-Content -LiteralPath $source -Encoding ascii

# Use the same toolchain build_weavecore.ps1 will use. The runner also has clang-cl in Visual Studio and Program Files;
# asking Get-Command for "clang-cl.exe" without selecting one returns all of them and makes an invalid path.
$llvmBin = $env:NX_LLVM_BIN
if (-not $llvmBin) {
    $llvmBin = Split-Path -Parent (Get-Command clang-cl.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
}
$clang = Join-Path $llvmBin 'clang-cl.exe'
$llvmLib = Join-Path $llvmBin 'llvm-lib.exe'
if (-not (Test-Path -LiteralPath $clang)) { throw "clang-cl.exe not found at $clang" }
if (-not (Test-Path -LiteralPath $llvmLib)) { throw "llvm-lib.exe not found at $llvmLib" }
$object = Join-Path $out 'nxmods_ci_stub.obj'

& $clang /nologo /std:c++20 "/I$runtimeInclude" "/I$recompInclude" /c $source "/Fo$object"
if ($LASTEXITCODE -ne 0) { throw "compiling the CI link fixture failed ($LASTEXITCODE)" }

$mainLib = Join-Path $out 'fortunesweave_main.lib'
& $llvmLib /nologo "/out:$mainLib" $object
if ($LASTEXITCODE -ne 0) { throw "archiving $mainLib failed ($LASTEXITCODE)" }

foreach ($name in 'sdk', 'subsdk0', 'subsdk1', 'subsdk2', 'rtld') {
    $emptyLib = Join-Path $out "fortunesweave_$name.lib"
    & $llvmLib /nologo /llvmlibempty "/out:$emptyLib"
    if ($LASTEXITCODE -ne 0) { throw "archiving $emptyLib failed ($LASTEXITCODE)" }
}

Write-Host "CI link fixture libraries created in $out"
