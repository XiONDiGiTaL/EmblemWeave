# Fetch the pinned third-party sources into tools\textures\third_party (git-ignored). Versions: THIRD_PARTY.md.
# The player build uses CMake's default A2B_BC7E=cpp, so it needs only astc-encoder and bc7enc_rdo. ISPC (158 MB) is
# fetched only with -Ispc, for the developer build that compiles bc7e.ispc (tools/textures/build.ps1 -Ispc).
param([switch]$Ispc)
# The two sources come down as release archives and are unpacked with Windows' own curl.exe and tar.exe, so a build needs
# no Git install; the archives are pinned by URL and checked against their SHA-256 before anything is unpacked.
$ErrorActionPreference = 'Stop'
$tp = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\third_party'))
New-Item -ItemType Directory -Force $tp | Out-Null

# Use Windows' own tools, not a Git Bash/MSYS curl or tar that happens to be earlier on PATH. The MSYS tar
# treats the C: in a Windows archive path as a remote host and refuses it (and the launcher adopts this PATH).
function Windows-Tool {
    param([string]$Name)
    $system = Join-Path $env:SystemRoot "System32\$Name"
    if (Test-Path -LiteralPath $system -PathType Leaf) { return $system }
    return $Name
}
$curl = Windows-Tool 'curl.exe'
$tar = Windows-Tool 'tar.exe'

function Get-Source {
    param([string]$Url, [string]$Sha256, [string]$Name, [string]$Inner, [string]$Folder)
    if (Test-Path "$tp\$Folder") { return }
    $archive = Join-Path $env:TEMP "$Name.tar.gz"
    & $curl -L --fail -o $archive $Url
    if ($LASTEXITCODE -ne 0) { throw "downloading $Url failed ($LASTEXITCODE)" }
    $h = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLower()
    if ($h -ne $Sha256) { throw "$Name archive hash mismatch: $h" }
    $stage = Join-Path $tp "_unpack-$Name"
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Force $stage | Out-Null
    & $tar -xzf $archive -C $stage
    if ($LASTEXITCODE -ne 0) { throw "unpacking $Name failed ($LASTEXITCODE)" }
    Move-Item (Join-Path $stage $Inner) (Join-Path $tp $Folder)
    Remove-Item -Recurse -Force $stage
    Remove-Item -Force $archive
}

Get-Source -Url 'https://github.com/ARM-software/astc-encoder/archive/refs/tags/5.7.1.tar.gz' `
    -Sha256 '37ff3928c4c156fb3ac0d1adb5df144ff9c5cdbc8a8e1ffeb20229cc7f35c767' `
    -Name 'astc-encoder-5.7.1' -Inner 'astc-encoder-5.7.1' -Folder 'astc-encoder'

Get-Source -Url 'https://github.com/richgel999/bc7enc_rdo/archive/b9438627eef73a1157e84201b6fa6eb2ffd6d9f0.tar.gz' `
    -Sha256 'bbb33d1dbb6178a3a2c044956c3cc0b8ea9fc2f2903824379dd86f87d53b64c6' `
    -Name 'bc7enc_rdo-b9438627' -Inner 'bc7enc_rdo-b9438627eef73a1157e84201b6fa6eb2ffd6d9f0' -Folder 'bc7enc_rdo'

if ($Ispc) {
    if (-not (Test-Path "$tp\ispc\ispc-v1.32.0-windows\bin\ispc.exe")) {
        $zip = Join-Path $env:TEMP 'ispc-v1.32.0-windows.zip'
        & $curl -L --fail -o $zip https://github.com/ispc/ispc/releases/download/v1.32.0/ispc-v1.32.0-windows.zip
        if ($LASTEXITCODE -ne 0) { throw "downloading ispc failed ($LASTEXITCODE)" }
        $h = (Get-FileHash $zip -Algorithm SHA256).Hash
        if ($h -ne '148D5CD96ABE7501C730D5FBD00F1F0C893B96BFEADA38D1811C9B6251E86A5C') { throw "ispc zip hash mismatch: $h" }
        Expand-Archive $zip "$tp\ispc"
    }
} else {
    Write-Output "ISPC skipped: the player build uses A2B_BC7E=cpp (pass -Ispc for the developer ISPC build)"
}
Write-Output "third_party ready in $tp"
