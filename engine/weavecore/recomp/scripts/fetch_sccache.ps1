# SPDX-License-Identifier: GPL-3.0-or-later
#
# Fetch the sccache release the build uses for object caching into tools/sccache.
#
# cmake/clang-cl.cmake looks for `sccache` in the WinGet links folder and in tools/sccache; a machine that has neither
# builds without object caching (NX_SCCACHE-NOTFOUND in CMakeCache.txt), which is correct but slow.  This script is the
# reproducible way to provide it without an installer or administrator rights: a pinned version, its published SHA-256
# checked before anything is unpacked, one file written, and nothing else touched.  tools/sccache is not committed.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File recomp/scripts/fetch_sccache.ps1
#
# Winget users can instead run `winget install Mozilla.sccache`; both locations are searched.
param(
    [string]$Version = '0.21.0',
    [string]$Dest = (Join-Path $PSScriptRoot '..\..\tools\sccache')
)
$ErrorActionPreference = 'Stop'
$asset = "sccache-v$Version-x86_64-pc-windows-msvc.zip"
$base = "https://github.com/mozilla/sccache/releases/download/v$Version/$asset"
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) $asset
$tmpSum = "$tmp.sha256"

Write-Host "sccache $Version -> $Dest"
Invoke-WebRequest -Uri $base -OutFile $tmp -UseBasicParsing
Invoke-WebRequest -Uri "$base.sha256" -OutFile $tmpSum -UseBasicParsing
$expected = (Get-Content $tmpSum -Raw).Trim().Split(' ')[0].ToLower()
$actual = (Get-FileHash $tmp -Algorithm SHA256).Hash.ToLower()
if ($expected -ne $actual) {
    Remove-Item $tmp, $tmpSum -ErrorAction SilentlyContinue
    throw "SHA-256 mismatch for ${asset}: expected $expected, got $actual"
}
New-Item -ItemType Directory -Force -Path $Dest | Out-Null
$unpack = Join-Path ([System.IO.Path]::GetTempPath()) "sccache-$Version"
if (Test-Path $unpack) { Remove-Item $unpack -Recurse -Force }
Expand-Archive -Path $tmp -DestinationPath $unpack -Force
Copy-Item (Join-Path $unpack "sccache-v$Version-x86_64-pc-windows-msvc\sccache.exe") (Join-Path $Dest 'sccache.exe') -Force
Remove-Item $tmp, $tmpSum -ErrorAction SilentlyContinue
Remove-Item $unpack -Recurse -Force
& (Join-Path $Dest 'sccache.exe') --version
