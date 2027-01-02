#requires -Version 5.1
<#
C1 lifted boot smoke in Chrome (wasm64):
  - builds libnxrt.a (web/c1/build_nxrt_wasm64.ps1)
  - links nxrt_lifted_boot.cpp + fefw_hle/core/data sources with libnxrt.a + zstd + SDL3 and ALL six lifted
    wasm64 NX_GUEST_PAGED modules (main 154, sdk 183, subsdk0 18, subsdk1 52, subsdk2 9, rtld 3 objects)
  - preloads the uncompressed ExeFS, loads/registers all six modules, gives the main guest thread to rtld and
    enters lifted rtld at 0x7700000000; runtime logs are mirrored into the page output through log_set_sink
  - the run ends when "NXRT PROCESS EXIT" is printed (normal rtld return or a platform process_exit from a trap)
Usage: powershell -ExecutionPolicy Bypass -File web\c1\run_nxrt_lifted_boot.ps1
#>
param(
    [string]$Repo = "",
    [string]$Emsdk = "",
    [string]$Chrome = "C:\Program Files\Google\Chrome\Application\chrome.exe",
    [int]$Port = 8802,
    [int]$Jobs = 6,
    [string]$RomfsDir = "",
    [int]$ProbeTimeoutMs = 180000,
    [switch]$AttachWorkers,
    [switch]$SkipBuild,
    [switch]$LinkOnly
)
$ErrorActionPreference = "Stop"
if (-not $Repo) { $Repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path }
Set-Location $Repo
$workRel = "work/web-c1"
$work = Join-Path $Repo $workRel
New-Item -ItemType Directory -Force -Path $work | Out-Null

$venvPy = Join-Path $Repo "work\web-c0\venv\Scripts\python.exe"
if (-not (Test-Path $venvPy)) { throw "missing work\web-c0\venv; create it as described in web/README.md" }
if (-not $Emsdk) { $Emsdk = if ($env:EMSDK) { $env:EMSDK } else { Join-Path $env:USERPROFILE "emsdk" } }
if (-not (Test-Path (Join-Path $Emsdk "emsdk_env.bat"))) {
    throw "Emscripten SDK not found at $Emsdk (set EMSDK or pass -Emsdk <emsdk folder>)"
}

if (-not $SkipBuild) {
    & powershell -NoProfile -ExecutionPolicy Bypass -File "web\c1\build_nxrt_wasm64.ps1" -Repo $Repo -Emsdk $Emsdk -Jobs $Jobs
    if ($LASTEXITCODE -ne 0) { throw "libnxrt.a wasm64 build failed" }
}

if (-not $RomfsDir) {
    foreach ($cand in @((Join-Path $Repo "game\dump\romfs"), (Join-Path $Repo "work\web-c0\romfs"))) {
        if (Test-Path $cand) { $RomfsDir = $cand; break }
    }
}
if (-not $RomfsDir -or -not (Test-Path $RomfsDir)) { throw "RomFS dump folder not found (pass -RomfsDir <romfs folder>)" }
& $venvPy "web\c1\make_romfs_manifest.py" "$RomfsDir" "$work\romfs_manifest.bin"
if ($LASTEXITCODE -ne 0) { throw "romfs manifest generation failed" }

$objDirs = @("obj-rtld-paged", "obj-main-paged", "obj-subsdk0-paged", "obj-subsdk1-paged", "obj-subsdk2-paged", "obj-sdk-paged")
$objs = @()
foreach ($k in $objDirs) {
    $dir = Join-Path $work $k
    $list = @(Get-ChildItem -Path $dir -Filter *.o -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object { $_.FullName })
    if ($list.Count -eq 0) { throw "no objects in $dir; compile with web/c1/compile_lifted_all.ps1" }
    Write-Host ("  {0}: {1} objects" -f $k, $list.Count)
    $objs += $list
}
$nvnObjs = @(Get-ChildItem -Path (Join-Path $work "nvn-web-obj") -Filter *.o -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object { $_.FullName })
if ($nvnObjs.Count -eq 0) { throw "no NVN web objects in $work\nvn-web-obj; run web/c1/compile_nvn_web.py first" }
Write-Host ("  nvn-web-obj: {0} objects" -f $nvnObjs.Count)
$objs += $nvnObjs
Write-Host "== linking lifted boot smoke + six lifted modules ($($objs.Count) objects, wasm64, NX_GUEST_PAGED) =="
Copy-Item -Force "web\c2\presenter.js" (Join-Path $work "presenter.js")
$rsp = Join-Path $work "lifted_objs.rsp"
($objs | ForEach-Object { $_.Replace('\', '/') }) | Set-Content -Path $rsp -Encoding ascii

$flags = "-std=c++20 -O1 -msimd128 -fwasm-exceptions -DNX_GUEST_PAGED --no-wasm-opt --profiling-funcs -sMEMORY64=1 -sALLOW_MEMORY_GROWTH=1 -sINITIAL_MEMORY=134217728 -sMAXIMUM_MEMORY=6442450944 -sSTACK_SIZE=8388608 -sDEFAULT_PTHREAD_STACK_SIZE=2097152 " +
         "-pthread -sPROXY_TO_PTHREAD=1 -sENVIRONMENT=web -sEXIT_RUNTIME=1 " +
         "--use-port=emdawnwebgpu " +
         "--pre-js web/c2/wg_pre.js --pre-js web/c2/wasm_parts_pre.js --post-js web/c2/wg_post.js --post-js web/c2/save_persist.js --shell-file web/c2/boot_shell.html " +
         "-I engine/fefw-recomp/runtime/include -I engine/fefw-recomp/runtime/src/gfx -I engine/fefw-recomp/recomp/include -I work/web-c1 " +
         "-I $workRel/cmake-runtime64/_deps/zstd-src/lib --preload-file work/web-c0/exefs@/exefs --preload-file work/web-c1/romfs_manifest.bin@/romfs_manifest.bin --preload-file web/c1/web.ini@/tmp/nxrt-web.ini"
$libs = "$workRel/cmake-runtime64/libnxrt.a $workRel/cmake-runtime64/libnxrt_zstd.a $workRel/cmake-runtime64/_deps/sdl3-build/libSDL3.a"
$srcs = "web/c1/nxrt_lifted_boot.cpp engine/fefw-recomp/runtime/games/fefw/fefw_hle.cpp engine/fefw-recomp/runtime/games/fefw/fefw_core.cpp engine/fefw-recomp/runtime/games/fefw/fefw_data.cpp"
$cmd = "call `"$Emsdk\emsdk_env.bat`" >nul 2>&1 && em++ $flags $srcs @`"$rsp`" $libs -o $workRel/nxrt_lifted_boot.html 2>&1"
$t0 = Get-Date
cmd /c $cmd | ForEach-Object { Write-Host $_ }
if ($LASTEXITCODE -ne 0) { throw "nxrt lifted boot link failed" }
Write-Host ("== linked in {0:N0}s ==" -f ((Get-Date) - $t0).TotalSeconds)
if ($LinkOnly) {
    Write-Host "C1 NXRT LIFTED BOOT LINKED (wasm64, no probe)"
    exit 0
}

$shaderCacheDir = Join-Path $Repo "work\shaders\cache_web"
$server = Start-Process -FilePath $venvPy -ArgumentList @("web/c0/serve.py", $workRel, "$Port", "`"$RomfsDir`"", "`"$shaderCacheDir`"") `
    -PassThru -WindowStyle Hidden -RedirectStandardOutput "$work\server-lifted-boot.out" -RedirectStandardError "$work\server-lifted-boot.err"
try {
    for ($i = 0; $i -lt 30; $i++) {
        try { $c = [System.Net.Sockets.TcpClient]::new(); $c.Connect("127.0.0.1", $Port); $c.Dispose(); break } catch { Start-Sleep -Milliseconds 150 }
    }
    Write-Host "== Chrome trace probe: nxrt lifted boot =="
    $attach = if ($AttachWorkers) { "" } else { "noattach" }
    $pcmd = "node web\c1\chrome_trace_probe.mjs http://127.0.0.1:$Port/nxrt_lifted_boot.html `"$Chrome`" $ProbeTimeoutMs `"NXRT PROCESS EXIT`" $attach 2>&1"
    $out = @(cmd /c $pcmd)
    $out | Set-Content -Path "$workRel/nxrt_lifted_boot.out"
    $out | ForEach-Object { Write-Host $_ }
    if (($out -join "`n") -notmatch "NXRT PROCESS EXIT") { Write-Host "lifted boot did not reach NXRT PROCESS EXIT (see trace above)"; exit 1 }
} finally {
    if ($server -and -not $server.HasExited) { Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue }
}
Write-Host "C1 NXRT LIFTED BOOT PROBE COMPLETE (wasm64, Chrome)"
