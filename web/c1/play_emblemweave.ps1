<#
Launch EmblemWeave (web build) in Chrome.

  - Starts the COOP/COEP static server if the port is not already in use (reuses a running server).
  - Opens Chrome with WebGPU + high-performance GPU and raises the Chrome processes to High priority
    (to hold 30 fps: the battle map is CPU-bound on the main worker).
  - If the build is missing (or the shell/presenter sources are newer), relinks from the already compiled
    objects via web\c1\run_nxrt_lifted_boot.ps1 -SkipBuild -LinkOnly.

Usage:
  - Double-click play.bat in the repo root, or:
      powershell -NoProfile -ExecutionPolicy Bypass -File web\c1\play_emblemweave.ps1
  - Options:
      -AutoStart        enter the game directly (skip the launcher; adds ?autostart=1)
      -Port 9390        local server port
      -DebugPort 9942   CDP port (for tools/tests)
      -Chrome <path>    path to chrome.exe
      -Emsdk <path>     Emscripten SDK folder (default: $env:EMSDK or %USERPROFILE%\emsdk)
      -RomfsDir <path>  dump romfs folder
      -ProfileDir <path> separate Chrome profile folder
      -Rebuild          force relink from existing objects before launching
#>
param(
    [int]$Port = 9390,
    [int]$DebugPort = 9942,
    [string]$Chrome = "C:\Program Files\Google\Chrome\Application\chrome.exe",
    [string]$Emsdk = "",
    [string]$RomfsDir = "",
    [string]$ProfileDir = "",
    [switch]$AutoStart,
    [switch]$Rebuild
)
$ErrorActionPreference = "Stop"
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch {}

function Test-Port([int]$p) {
    try {
        $c = [System.Net.Sockets.TcpClient]::new()
        $iar = $c.BeginConnect("127.0.0.1", $p, $null, $null)
        $ok = $iar.AsyncWaitHandle.WaitOne(250)
        if ($ok -and $c.Connected) { $c.EndConnect($iar); $c.Dispose(); return $true }
        $c.Close(); return $false
    } catch { return $false }
}

try {
    $repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
    $work = Join-Path $repo "work\web-c1"
    $venvPy = Join-Path $repo "work\web-c0\venv\Scripts\python.exe"
    $servePy = Join-Path $repo "web\c0\serve.py"
    $html = Join-Path $work "nxrt_lifted_boot.html"
    $wasm = Join-Path $work "nxrt_lifted_boot.wasm"
    $data = Join-Path $work "nxrt_lifted_boot.data"
    $presenterSrc = Join-Path $repo "web\c2\presenter.js"
    $presenterDst = Join-Path $work "presenter.js"
    $shell = Join-Path $repo "web\c2\boot_shell.html"
    $linkSources = @($shell, (Join-Path $repo "web\c2\wg_pre.js"), (Join-Path $repo "web\c2\wasm_parts_pre.js"),
        (Join-Path $repo "web\c2\wg_post.js"), (Join-Path $repo "web\c2\save_persist.js"),
        (Join-Path $repo "web\c1\web.ini"), (Join-Path $repo "web\c1\run_nxrt_lifted_boot.ps1"))

    if (-not (Test-Path $work)) { New-Item -ItemType Directory -Force -Path $work | Out-Null }

    # --- 1. Locate the RomFS dump --------------------------------------------------------------
    if (-not $RomfsDir) {
        foreach ($cand in @((Join-Path $repo "game\dump\romfs"), (Join-Path $repo "work\web-c0\romfs"))) {
            if (Test-Path $cand) { $RomfsDir = $cand; break }
        }
    }
    if (-not $RomfsDir -or -not (Test-Path $RomfsDir)) {
        throw "RomFS dump folder not found. Pass -RomfsDir <romfs folder>."
    }

    # --- 2. Build / link artefacts -------------------------------------------------------------
    $needLink = $Rebuild -or -not (Test-Path $html) -or -not (Test-Path $wasm) -or -not (Test-Path $data)
    if (-not $needLink) {
        $htmlTime = (Get-Item $html).LastWriteTimeUtc
        foreach ($src in $linkSources) {
            if ((Test-Path $src) -and ((Get-Item $src).LastWriteTimeUtc -gt $htmlTime)) { $needLink = $true; break }
        }
    }
    if (-not $needLink -and (Test-Path $presenterSrc)) {
        if (-not (Test-Path $presenterDst) -or
            (Get-FileHash $presenterSrc -Algorithm SHA256).Hash -ne (Get-FileHash $presenterDst -Algorithm SHA256).Hash) {
            Copy-Item -Force $presenterSrc $presenterDst
        }
    }
    if ($needLink) {
        $mainObjs = @(Get-ChildItem (Join-Path $work "obj-main-paged") -Filter *.o -ErrorAction SilentlyContinue)
        if ($mainObjs.Count -eq 0) {
            throw "No compiled objects in work\web-c1\obj-main-paged. Build the web runtime first (see web/README.md)."
        }
        Write-Host "== Relinking web build from existing objects ==" -ForegroundColor Cyan
        $linkArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $repo "web\c1\run_nxrt_lifted_boot.ps1"),
            "-SkipBuild", "-LinkOnly", "-RomfsDir", $RomfsDir)
        if ($Emsdk) { $linkArgs += @("-Emsdk", $Emsdk) }
        & powershell @linkArgs | Out-Null
        if (-not (Test-Path $html) -or -not (Test-Path $wasm)) {
            throw "Link failed. Run web\c1\run_nxrt_lifted_boot.ps1 directly to see the full log."
        }
    }

    # --- 3. Shader cache directory -------------------------------------------------------------
    $shaderCache = Join-Path $repo "work\shaders\cache_web"
    New-Item -ItemType Directory -Force -Path $shaderCache | Out-Null

    # --- 4. Local static server ----------------------------------------------------------------
    if (-not (Test-Path $servePy)) { throw "web\c0\serve.py not found" }
    if (Test-Port $Port) {
        Write-Host "Server already running on port $Port — reusing it." -ForegroundColor DarkGray
    } else {
        # pythonw (GUI-subsystem) is detached from this console, so the static server survives closing the play.bat window.
        $venvPyw = Join-Path $repo "work\web-c0\venv\Scripts\pythonw.exe"
        $py = if (Test-Path $venvPyw) { $venvPyw } elseif (Test-Path $venvPy) { $venvPy } else { "pythonw" }
        $srvOut = Join-Path $work "play-server.out"
        $srvErr = Join-Path $work "play-server.err"
        Start-Process -FilePath $py -ArgumentList @(
            "`"$servePy`"", "`"$work`"", "$Port", "`"$RomfsDir`"", "`"$shaderCache`""
        ) -WorkingDirectory $repo -WindowStyle Hidden -RedirectStandardOutput $srvOut -RedirectStandardError $srvErr | Out-Null
        $up = $false
        for ($i = 0; $i -lt 50; $i++) { Start-Sleep -Milliseconds 150; if (Test-Port $Port) { $up = $true; break } }
        if (-not $up) {
            $tail = ""
            if (Test-Path $srvErr) { $tail = (Get-Content $srvErr -Tail 5 -ErrorAction SilentlyContinue) -join "`n" }
            throw "Server did not start on port $Port. $tail"
        }
        Write-Host "Local server started: http://127.0.0.1:$Port" -ForegroundColor DarkGray
    }

    # --- 5. Chrome -----------------------------------------------------------------------------
    if (-not (Test-Path $Chrome)) {
        $alt = "${env:ProgramFiles(x86)}\Google\Chrome\Application\chrome.exe"
        if (Test-Path $alt) { $Chrome = $alt } else { throw "chrome.exe not found. Pass -Chrome <path>." }
    }
    if (-not $ProfileDir) { $ProfileDir = Join-Path $work "play-profile" }
    New-Item -ItemType Directory -Force -Path $ProfileDir | Out-Null
    $url = "http://127.0.0.1:$Port/nxrt_lifted_boot.html"
    if ($AutoStart) { $url += "?autostart=1" }

    $args = @(
        "--user-data-dir=`"$ProfileDir`"",
        "--no-first-run", "--no-default-browser-check",
        "--enable-unsafe-webgpu", "--force_high_performance_gpu",
        "--disable-background-timer-throttling",
        "--disable-renderer-backgrounding",
        "--disable-backgrounding-occluded-windows",
        "--autoplay-policy=no-user-gesture-required",
        "--remote-debugging-port=$DebugPort",
        "--window-size=1400,900", "--start-maximized",
        "`"$url`""
    )
    Start-Process -FilePath $Chrome -ArgumentList $args | Out-Null

    # Match foreground/full-turbo behaviour: raise this profile's Chrome processes to High priority.
    $profLeaf = Split-Path $ProfileDir -Leaf
    for ($i = 0; $i -lt 15; $i++) {
        Start-Sleep -Milliseconds 500
        $found = $false
        Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -and $_.CommandLine -like "*$profLeaf*" } |
            ForEach-Object {
                $found = $true
                try {
                    $gp = Get-Process -Id $_.ProcessId -ErrorAction Stop
                    if ($gp.PriorityClass -ne 'High') { $gp.PriorityClass = 'High' }
                } catch {}
            }
        if ($found -and $i -ge 3) { break }
    }

    Write-Host ""
    Write-Host "EmblemWeave is opening in Chrome:" -ForegroundColor Green
    Write-Host "  $url"
    Write-Host "  Profile : $ProfileDir"
    Write-Host "  Server  : http://127.0.0.1:$Port (log: work\web-c1\play-server.err)"
    Write-Host ""
    Write-Host "Tips:" -ForegroundColor Yellow
    Write-Host "  - Press 'Play now' on the home screen to enter the game; F1 opens the settings / controls menu in game."
    Write-Host "  - Plug in power and set Windows Power mode = Best performance to hold a stable 30 fps."
    Write-Host "  - The first wasm load takes a while (~40-60 seconds); the status on the right card shows 'Ready'."
} catch {
    $msg = "ERROR: " + $_.Exception.Message
    if ($Host.Name -and -not [Console]::IsOutputRedirected) { Write-Host $msg -ForegroundColor Red }
    try {
        Add-Type -AssemblyName System.Windows.Forms
        [System.Windows.Forms.MessageBox]::Show($msg, 'EmblemWeave', [System.Windows.Forms.MessageBoxButtons]::OK, [System.Windows.Forms.MessageBoxIcon]::Error) | Out-Null
    } catch {}
    exit 1
}
