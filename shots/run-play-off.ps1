param(
    [string]$Exe = '',
    [string]$PlayDir = ''
)
$env:DISABLE_VK_LAYER_reshade_1 = '1'
$env:DISABLE_VK_LAYER_reshade = '1'
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $repo 'engine\weavecore\game-build\weavecore\build\release\weavecore.exe' }
if (-not $PlayDir) { $PlayDir = Join-Path $env:APPDATA 'EmblemWeave\play' }
$p = Start-Process -FilePath $Exe -WorkingDirectory $PlayDir -PassThru
Start-Sleep -Seconds 40
if (-not $p.HasExited) {
  Write-Output 'still running; stopping it now'
  $p.Kill()
} else {
  Write-Output ('exited with ' + $p.ExitCode)
}
