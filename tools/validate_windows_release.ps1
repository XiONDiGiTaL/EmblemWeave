# Validates a packaged Windows release on a Windows 11 machine before or during a clean-install trial:
#   - extracts the zip into a path that contains spaces (unless -InstallRoot is given);
#   - finds EmblemWeave.exe inside the extracted release;
#   - verifies the zip hash and every listed file against release-manifest.json when present;
#   - runs the packaged launcher's read-only --print-requirements command.
# It never changes saves, game data, settings or the installed folder's contents beyond extraction.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools/validate_windows_release.ps1 `
#       -Zip target\pkg\EmblemWeave-v0.1.47-windows-x64.zip
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools/validate_windows_release.ps1 `
#       -InstallRoot "<extraction-folder-with-spaces>\EmblemWeave-v0.1.47" -SkipExtract
param(
    [string]$Zip = '',
    [string]$InstallRoot = '',
    [string]$Manifest = '',
    [switch]$SkipExtract,
    [switch]$KeepExtracted,
    [switch]$SkipLauncherSmoke
)
$ErrorActionPreference = 'Stop'
$failures = New-Object System.Collections.Generic.List[string]
$warnings = New-Object System.Collections.Generic.List[string]
function Add-Failure([string]$m) { $script:failures.Add($m) | Out-Null; Write-Host "FAIL: $m" -ForegroundColor Red }
function Add-Warning([string]$m) { $script:warnings.Add($m) | Out-Null; Write-Host "WARN: $m" -ForegroundColor Yellow }
function Add-Pass([string]$m) { Write-Host "PASS: $m" -ForegroundColor Green }

$tempRoot = ''
$zipPath = ''
$install = ''
try {
    if ($SkipExtract) {
        if (-not $InstallRoot) { throw '-SkipExtract needs -InstallRoot' }
        $install = (Resolve-Path -LiteralPath $InstallRoot).Path
    }
    else {
        if (-not $Zip -or -not (Test-Path -LiteralPath $Zip -PathType Leaf)) { throw "missing release zip: $Zip" }
        $zipPath = (Resolve-Path -LiteralPath $Zip).Path
        if (-not $InstallRoot) {
            $tempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("EmblemWeave Validation " + [guid]::NewGuid().ToString('N'))
            $extractTo = $tempRoot
        }
        else {
            $extractTo = $InstallRoot
        }
        New-Item -ItemType Directory -Force -Path $extractTo | Out-Null
        Write-Host "extracting $zipPath into $extractTo"
        Expand-Archive -LiteralPath $zipPath -DestinationPath $extractTo -Force
        $found = @(Get-ChildItem -LiteralPath $extractTo -Recurse -Filter 'EmblemWeave.exe' -File -ErrorAction SilentlyContinue)
        if ($found.Count -eq 0) {
            Add-Failure "EmblemWeave.exe not found under $extractTo"
            $install = $extractTo
        }
        else {
            if ($found.Count -gt 1) { Add-Warning 'more than one EmblemWeave.exe was extracted; using the first' }
            $install = $found[0].Directory.FullName
        }
        if (-not $Manifest) {
            $sidecar = Join-Path (Split-Path -Parent $zipPath) 'release-manifest.json'
            if (Test-Path -LiteralPath $sidecar -PathType Leaf) { $Manifest = $sidecar }
        }
    }
    if (-not $install -or -not (Test-Path -LiteralPath $install -PathType Container)) { throw "install folder not found: $install" }
    Write-Host "install folder: $install"
    if ($install -match ' ') { Add-Pass 'install path contains spaces' }
    else { Add-Warning 'install path has no space; run once under an extraction folder whose path contains spaces for the clean-install scenario' }
    if ($install.Length -gt 220) { Add-Warning "install path is $($install.Length) characters; use a deep path below 260 characters for the long-path scenario" }

    $exe = Join-Path $install 'EmblemWeave.exe'
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { Add-Failure 'EmblemWeave.exe is missing' }
    else {
        $info = Get-Item -LiteralPath $exe
        Add-Pass "EmblemWeave.exe present ($($info.Length) bytes)"
        if ($info.VersionInfo.FileVersion) { Add-Pass "file version $($info.VersionInfo.FileVersion)" }
    }

    if ($Manifest) {
        if (-not (Test-Path -LiteralPath $Manifest -PathType Leaf)) { Add-Failure "manifest not found: $Manifest" }
        else {
            $m = Get-Content -LiteralPath $Manifest -Raw | ConvertFrom-Json
            Write-Host "manifest version: $($m.version)"
            if ($m.archive -and $m.archive.sha256 -and $zipPath) {
                $actual = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLower()
                if ($actual -eq ([string]$m.archive.sha256).ToLower()) { Add-Pass 'archive SHA-256 matches manifest' }
                else { Add-Failure "archive SHA-256 $actual does not match manifest $($m.archive.sha256)" }
            }
            $prefix = ''
            if ($m.archive -and $m.archive.prefix) { $prefix = ([string]$m.archive.prefix).Replace('/', '\').TrimEnd('\') }
            $files = @($m.files)
            $checked = 0
            foreach ($f in $files) {
                $rel = ([string]$f.path).Replace('/', '\')
                if ($prefix -and $rel.StartsWith($prefix + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
                    $rel = $rel.Substring($prefix.Length + 1)
                }
                $target = Join-Path $install $rel
                if (-not (Test-Path -LiteralPath $target -PathType Leaf)) { Add-Failure "manifest file missing: $rel"; continue }
                $size = (Get-Item -LiteralPath $target).Length
                if ($null -ne $f.size -and [int64]$f.size -ne $size) { Add-Failure "$rel is $size bytes, manifest says $($f.size)" }
                if ($f.sha256) {
                    $hash = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLower()
                    if ($hash -ne ([string]$f.sha256).ToLower()) { Add-Failure "$rel hash $hash does not match manifest" }
                }
                $checked++
            }
            if ($files.Count -eq 0) { Add-Warning 'manifest lists no files' }
            else { Add-Pass "checked $checked manifest file(s) ($($files.Count) listed)" }
        }
    }
    else { Add-Warning 'no release-manifest.json found; file-level hashes were not checked' }

    if (-not $SkipLauncherSmoke -and (Test-Path -LiteralPath $exe -PathType Leaf)) {
        $out = Join-Path ([System.IO.Path]::GetTempPath()) ("ew-validate-out-" + [guid]::NewGuid().ToString('N') + '.txt')
        $err = $out + '.err'
        $p = Start-Process -FilePath $exe -ArgumentList '--print-requirements' -PassThru -WindowStyle Hidden -RedirectStandardOutput $out -RedirectStandardError $err
        if (-not $p.WaitForExit(30000)) {
            try { $p.Kill() } catch {}
            Add-Failure 'EmblemWeave.exe --print-requirements did not finish in 30 s'
        }
        elseif ($p.ExitCode -ne 0) {
            $msg = Get-Content -LiteralPath $err -Raw -ErrorAction SilentlyContinue
            Add-Failure "EmblemWeave.exe --print-requirements exited $($p.ExitCode): $msg"
        }
        else {
            $text = Get-Content -LiteralPath $out -Raw -ErrorAction SilentlyContinue
            if ($text -and $text.Trim().Length -gt 0) { Add-Pass 'packaged launcher --print-requirements answered' }
            else { Add-Failure 'packaged launcher --print-requirements printed nothing' }
        }
        Remove-Item -LiteralPath $out -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $err -Force -ErrorAction SilentlyContinue
    }
}
catch {
    Add-Failure $_.Exception.Message
}
finally {
    if ($tempRoot -and (Test-Path -LiteralPath $tempRoot)) {
        if ($KeepExtracted) { Write-Host "kept extracted release at $tempRoot" }
        else { Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue }
    }
}
Write-Host ""
foreach ($w in $warnings) { Write-Host "warning: $w" }
if ($failures.Count -gt 0) {
    Write-Host "release validation FAILED: $($failures.Count) problem(s)" -ForegroundColor Red
    exit 1
}
Write-Host "release validation passed ($($warnings.Count) warning(s))" -ForegroundColor Green
exit 0
