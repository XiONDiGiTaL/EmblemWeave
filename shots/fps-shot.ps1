param(
    [string]$Exe = '',
    [string]$PlayDir = ''
)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $repo 'engine\weavecore\game-build\weavecore\build\release\weavecore.exe' }
if (-not $PlayDir) { $PlayDir = Join-Path $env:APPDATA 'EmblemWeave\play' }
$p = Start-Process -FilePath $Exe -WorkingDirectory $PlayDir -PassThru
Start-Sleep -Seconds 24
$bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen
$bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($bounds.Left, $bounds.Top, 0, 0, $bmp.Size)
$out = Join-Path $PSScriptRoot 'fps-counter.png'
$bmp.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
Write-Output "saved $out"
if (-not $p.HasExited) { $p.Kill() }
