# Refuses a launcher whose embedded build commit is not HEAD.
#
# A reused `target/` can hold an executable built from a commit that no longer exists on this branch (a rewritten-away
# revision after a rebase, or a worktree build). Rebuilding does not necessarily replace it, and the tree alone cannot
# show the difference. The launcher embeds `ew-build-commit:<full sha>` (apps/emblemweave/build.rs), so the deploy path
# can compare the artifact itself with HEAD before anything is copied or packed.
#
#   pwsh -File tools/check_exe_revision.ps1 -Exe target\release\EmblemWeave.exe
#   pwsh -File tools/check_exe_revision.ps1 -Exe ... -ExpectedCommit <sha>   # an explicit expectation
#
# Throws (exit 1) when the executable is missing, carries no marker, or carries another commit.
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$Repo = '',
    [string]$ExpectedCommit = ''
)
$ErrorActionPreference = 'Stop'

# $PSScriptRoot is empty while -File binds parameters, so resolve the repository here instead of in the default.
if (-not $Repo) {
    $here = if ($PSScriptRoot) { $PSScriptRoot } else { Split-Path -Parent $MyInvocation.MyCommand.Path }
    $Repo = Split-Path -Parent $here
}

if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) { throw "no launcher at $Exe" }

if (-not $ExpectedCommit) {
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { throw 'git is needed to identify HEAD' }
    Push-Location $Repo
    try {
        $head = @(& git rev-parse HEAD 2>$null)
        if ($LASTEXITCODE -ne 0 -or $head.Count -eq 0) { throw "git rev-parse HEAD failed in $Repo" }
        $ExpectedCommit = $head[0].Trim()
    } finally {
        Pop-Location
    }
}
$ExpectedCommit = $ExpectedCommit.ToLowerInvariant()

# The marker is a plain UTF-8 string in the executable. Scan in chunks with a small overlap so a large launcher never
# becomes one string in memory, and so a marker split across a chunk boundary is still found.
$pattern = [regex]'ew-build-commit:([0-9a-f]{40})'
# One byte per character, so the marker stays whole. Encoding.Latin1 exists only in PowerShell 7; the code page form
# works in Windows PowerShell 5.1 too.
$latin1 = [System.Text.Encoding]::GetEncoding(28591)
$found = $null
$tail = ''
$stream = [System.IO.File]::OpenRead((Resolve-Path -LiteralPath $Exe).Path)
try {
    $buffer = New-Object byte[] (1MB)
    while (($read = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
        $text = $tail + $latin1.GetString($buffer, 0, $read)
        $m = $pattern.Match($text)
        if ($m.Success) { $found = $m.Groups[1].Value; break }
        $keep = [Math]::Min(80, $text.Length)
        $tail = if ($keep -gt 0) { $text.Substring($text.Length - $keep) } else { '' }
    }
} finally {
    $stream.Dispose()
}

if (-not $found) {
    throw "$Exe carries no ew-build-commit marker; it predates the build stamp. Rebuild it with: cargo build --release -p emblemweave"
}
if ($found -ne $ExpectedCommit) {
    throw ("$Exe was built from $found, but HEAD is $ExpectedCommit. Refusing to ship a stale launcher: " +
           "rebuild from this checkout (remove target\release\EmblemWeave.exe or run cargo clean -p emblemweave, then build).")
}
Write-Host "launcher revision verified: $found"
