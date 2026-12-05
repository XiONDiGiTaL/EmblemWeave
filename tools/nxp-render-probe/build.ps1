<#
.SYNOPSIS
    Builds the nxp.render/nxp.capture probe mod.
.DESCRIPTION
    Compiles probe.cpp into nxp_probe.dll with the runtime's own clang-cl, using the same env.cmd the engine build
    uses so the MSVC headers and libraries are the ones the runtime is built with.
.PARAMETER OutDir
    Where nxp_probe.dll is written. Defaults to out\ beside this script.
#>
param([string]$OutDir = (Join-Path $PSScriptRoot 'out'))

$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$runtime = Join-Path $repo 'engine\fefw-recomp\runtime'
$envcmd = Join-Path $runtime 'scripts\env.cmd'
$source = Join-Path $PSScriptRoot 'probe.cpp'
$include = Join-Path $runtime 'include'

if (-not (Test-Path $envcmd)) { throw "runtime environment script not found: $envcmd" }
if (-not (Test-Path $source)) { throw "probe source not found: $source" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$dll = Join-Path $OutDir 'nxp_probe.dll'

# mod_api.h pulls nxrecomp/ctx.h, which lives in the recomp subtree beside the runtime.
$recompInclude = Join-Path $repo 'engine\fefw-recomp\recomp\include'
$line = 'call "' + $envcmd + '" >nul && clang-cl /nologo /LD /O2 /std:c++17 /I "' + $include + '" /I "' + $recompInclude + '" "' + $source + '" /link /NOIMPLIB /OUT:"' + $dll + '"'
& cmd /c $line
if ($LASTEXITCODE -ne 0) { throw "clang-cl failed with exit code $LASTEXITCODE" }
if (-not (Test-Path $dll)) { throw "the build reported success but $dll is missing" }

Write-Host "built $dll"
