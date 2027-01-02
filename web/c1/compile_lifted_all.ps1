#requires -Version 5.1
<#
Compile every lifted module (or -Only a comma list) into wasm64 objects with -DNX_GUEST_PAGED using
web/c1/compile_lifted.py. Default input work\web-c0\lift (from web\c1\lift_all.ps1) and output
work\web-c1\obj-<name>-paged.
Usage: powershell -ExecutionPolicy Bypass -File web\c1\compile_lifted_all.ps1 [-Only sdk] [-Jobs 8]
#>
param(
    [string]$Repo = "",
    [string]$Lift = "",
    [string]$Out = "",
    [int]$Jobs = 8,
    [string]$Only = "",
    [switch]$KeepExisting
)
$ErrorActionPreference = "Stop"
if (-not $Repo) { $Repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path }
Set-Location $Repo
if (-not $Lift) { $Lift = Join-Path $Repo "work\web-c0\lift" }
if (-not $Out) { $Out = Join-Path $Repo "work\web-c1" }
$py = Join-Path $Repo "work\web-c0\venv\Scripts\python.exe"
if (-not (Test-Path $py)) { throw "missing work\web-c0\venv; create it as described in web/README.md" }
$mods = @(
    @{ src = "main";      obj = "obj-main-paged" },
    @{ src = "sdk";       obj = "obj-sdk-paged" },
    @{ src = "subsdk0";   obj = "obj-subsdk0-paged" },
    @{ src = "subsdk1";   obj = "obj-subsdk1-paged" },
    @{ src = "subsdk2";   obj = "obj-subsdk2-paged" },
    @{ src = "rtld-orig"; obj = "obj-rtld-paged" }
)
$onlySet = @{}
if ($Only) { foreach ($n in $Only.Split(",")) { $onlySet[$n.Trim()] = $true } }
$t0 = Get-Date
foreach ($m in $mods) {
    if ($onlySet.Count -gt 0 -and -not $onlySet.ContainsKey($m.src)) { continue }
    $args = @("web\c1\compile_lifted.py", (Join-Path $Lift $m.src), (Join-Path $Out $m.obj), "--jobs", "$Jobs")
    if (-not $KeepExisting) { $args += "--force" }
    & $py @args 2>&1 | Select-Object -Last 2 | ForEach-Object { Write-Host $_ }
    if ($LASTEXITCODE -ne 0) { throw "compile_lifted failed for $($m.src)" }
}
Write-Host ("C1 LIFTED COMPILE ALL COMPLETE in {0:N0}s" -f ((Get-Date) - $t0).TotalSeconds)
