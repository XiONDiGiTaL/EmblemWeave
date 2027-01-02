param(
    [string]$Exe = '',
    [string]$PlayDir = ''
)
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $repo 'engine\weavecore\game-build\weavecore\build\release\weavecore.exe' }
if (-not $PlayDir) { $PlayDir = Join-Path $env:APPDATA 'EmblemWeave\play' }
$p = Start-Process -FilePath $Exe -WorkingDirectory $PlayDir -PassThru
Start-Sleep -Seconds 50
if (-not $p.HasExited) {
  Write-Output 'still running; stopping it now'
  $p.Kill()
} else {
  Write-Output ('exited with ' + $p.ExitCode)
}
