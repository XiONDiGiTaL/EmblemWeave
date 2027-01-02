#requires -Version 5.1
<#
Lift all six Fire Emblem: Fortune's Weave ExeFS modules with the repo's nxrecomp at the bases/indexes of
recomp/games/fefw/config.py. The ExeFS folder must hold the uncompressed main (web/c0/prepare_exefs.py)
plus the plain NSOs (rtld, sdk, subsdk0, subsdk1, subsdk2).
Usage: powershell -ExecutionPolicy Bypass -File web\c1\lift_all.ps1 [-Exefs DIR] [-Out DIR] [-Jobs 8] [-Only sdk,main]
#>
param(
    [string]$Repo = "",
    [string]$Exefs = "",
    [string]$Out = "",
    [string]$Jobs = "8",
    [string]$Only = ""
)
$ErrorActionPreference = "Stop"
if (-not $Repo) { $Repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path }
Set-Location $Repo
if (-not $Exefs) { $Exefs = Join-Path $Repo "work\web-c0\exefs" }
if (-not $Out) { $Out = Join-Path $Repo "work\web-c0\lift" }
$venvPy = Join-Path $Repo "work\web-c0\venv\Scripts\python.exe"
if (-not (Test-Path $venvPy)) { throw "missing work\web-c0\venv; create it as described in web/README.md" }
$recomp = Join-Path $Repo "engine\fefw-recomp\recomp"

$mods = @(
    @{ name = "main";    base = "0x7100000000"; index = 0; dir = "main"; shards = 153 },
    @{ name = "sdk";     base = "0x7500000000"; index = 1; dir = "sdk"; shards = 0 },
    @{ name = "subsdk0"; base = "0x7600000000"; index = 2; dir = "subsdk0"; shards = 0 },
    @{ name = "subsdk1"; base = "0x7640000000"; index = 3; dir = "subsdk1"; shards = 0 },
    @{ name = "subsdk2"; base = "0x7680000000"; index = 4; dir = "subsdk2"; shards = 0 },
    @{ name = "rtld";    base = "0x7700000000"; index = 5; dir = "rtld-orig"; shards = 2 }
)
$onlySet = @{}
if ($Only) { foreach ($n in $Only.Split(",")) { $onlySet[$n.Trim()] = $true } }

Push-Location $recomp
try {
    foreach ($m in $mods) {
        if ($onlySet.Count -gt 0 -and -not $onlySet.ContainsKey($m.name)) { continue }
        $inputFile = Join-Path $Exefs $m.name
        if (-not (Test-Path $inputFile)) { throw "missing module input $inputFile" }
        $outDir = Join-Path $Out $m.dir
        Write-Host "== lifting $($m.name) at $($m.base) (index $($m.index)) =="
        $t0 = Get-Date
        $shardArg = @()
        if ($m.shards -gt 0) { $shardArg = @("--shards", "$($m.shards)") }
        & $venvPy -m nxrecomp lift $inputFile $outDir --game fefw --name $m.name --base $m.base --index $m.index --jobs $Jobs @shardArg --no-lift-cache 2>&1 |
            Where-Object { $_ -notmatch "nxrecomp: imported" } | ForEach-Object { Write-Host $_ }
        if ($LASTEXITCODE -ne 0) { throw "nxrecomp lift failed for $($m.name)" }
        Write-Host ("== lifted {0} in {1:N1}s ==" -f $m.name, ((Get-Date) - $t0).TotalSeconds)
    }
} finally {
    Pop-Location
}
Write-Host "C1 LIFT ALL COMPLETE"
