# Packs the player zip described in docs/PACKAGE.md: the launcher, the README, the package manifest and the engine
# sources (GPL-3.0-or-later), with the shader translator published alongside so no player needs the .NET SDK.
#
#   pwsh -File tools/package_release.ps1                 # version from Cargo.toml, builds what is missing
#   pwsh -File tools/package_release.ps1 -Version 0.1.12
#   pwsh -File tools/package_release.ps1 -SkipBuild      # reuse target\release\EmblemWeave.exe
#   pwsh -File tools/package_release.ps1 -SkipConfigureCheck  # do not configure the extracted zip
#   pwsh -File tools/package_release.ps1 -RequireConfigureCheck # fail if that check cannot run
#   pwsh -File tools/package_release.ps1 -Deterministic   # fixed zip entry timestamps
#   pwsh -File tools/package_release.ps1 -AllowDirty      # explicitly package uncommitted changes
#   pwsh -File tools/package_release.ps1 -AllowStaleBuild  # reuse an executable whose stamp does not match
#   pwsh -File tools/package_release.ps1 -Candidate       # pack 0.1.43 without flipping the public 0.1.42 pointers
#
# Writes target\pkg\EmblemWeave-v<version>-windows-x64.zip, release-manifest.json, manifest.json and SHA256SUMS,
# then prints the zip's size and sha256. SHA256SUMS is regenerated from the finished artifacts on every run, so a
# direct package run cannot leave the previous build's checksums behind.
param(
    [string]$Version = '',
    [switch]$SkipBuild,
    [switch]$SkipConfigureCheck,
    [switch]$RequireConfigureCheck,
    [switch]$AllowStaleBuild,
    [switch]$AllowDirty,
    [switch]$Candidate,
    [switch]$Deterministic,
    [string]$RuntimeDir = ''
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
Push-Location $repo
try {
    # WeaveCore is the only source engine. The release stages it under
    # engine\weavecore and never ships engine\fefw-recomp engine files.
    $sourceEngineRel = 'engine\weavecore'
    $sourceGameBuildRel = 'game-build\weavecore'
    if (-not (Test-Path -LiteralPath (Join-Path $repo $sourceEngineRel) -PathType Container)) {
        throw "missing $sourceEngineRel; WeaveCore is the only supported engine"
    }
    if ($SkipConfigureCheck -and $RequireConfigureCheck) {
        throw '-SkipConfigureCheck and -RequireConfigureCheck cannot be used together'
    }
    if (-not $Version) {
        $line = Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
        if (-not $line) { throw 'no version in Cargo.toml' }
        $Version = $line.Matches[0].Groups[1].Value
    }
    # A version becomes a path segment and a zip entry prefix. tools/check_release.py checks it too; keep this guard local
    # so a caller cannot point the cleanup below outside target\pkg.
    if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?$') {
        throw "version '$Version' is not major.minor.patch or major.minor.patch-prerelease"
    }
    # The site, README, changelog index and release.json are edited by hand. Check them before building anything, so a
    # release cannot be packed with a download button or an updater pointer that still names the previous version.
    $pyCheck = Get-Command python -ErrorAction SilentlyContinue
    if (-not $pyCheck) { $pyCheck = Get-Command py -ErrorAction SilentlyContinue }
    if (-not $pyCheck) { throw 'python is needed to check the release metadata (tools/check_release.py)' }
    $checkArgs = @('tools/check_release.py', '--version', $Version)
    if ($Candidate) { $checkArgs += '--candidate' }
    & $pyCheck.Source @checkArgs
    if ($LASTEXITCODE -ne 0) {
        if ($Candidate) { throw "the $Version candidate and the published pointers do not agree; fix them before packing" }
        throw "release metadata does not agree on $Version; fix it before packing"
    }
    # The build drives two cmd scripts, and cmd parses a batch file whole before running any line of it: one
    # unbalanced parenthesis in build_game.cmd or nx_env.cmd stops every build, and a broken script cannot
    # report that about itself. Nothing else runs these checks automatically (there is no CI), so they run here,
    # before anything is built or packed. The check skips its Visual Studio case without the C++ tools.
    & powershell.exe -NoProfile -ExecutionPolicy Bypass `
        -File (Join-Path $repo "$sourceEngineRel\recomp\scripts\check_cmd_scripts.ps1")
    if ($LASTEXITCODE -ne 0) { throw "the cmd build scripts do not parse or answer as expected; fix $sourceEngineRel\recomp\scripts before packing" }
    $packageName = "EmblemWeave-v$Version"
    $pkgRoot = [System.IO.Path]::GetFullPath((Join-Path $repo 'target\pkg'))
    $pkg = Join-Path $pkgRoot $packageName
    $zip = Join-Path $pkgRoot "$packageName-windows-x64.zip"
    $pkgFull = [System.IO.Path]::GetFullPath($pkg)
    if (-not $pkgFull.StartsWith($pkgRoot.TrimEnd('\') + '\', [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "package path $pkgFull escapes $pkgRoot"
    }
    Write-Host "packing $packageName"

    # Provenance for the launcher. -SkipBuild must not silently package an executable from another version or tree.
    $commit = 'unknown'
    $dirty = $false
    $stamp = Join-Path $repo 'target\release\emblemweave-build.json'
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { throw 'git is needed to identify and copy the release tree' }
    $head = @(& git rev-parse HEAD 2>$null)
    if ($LASTEXITCODE -ne 0 -or $head.Count -eq 0) { throw 'git rev-parse HEAD failed; package from a Git checkout' }
    $commit = $head[0].Trim()
    $dirty = @(& git status --porcelain --untracked-files=normal 2>$null).Count -gt 0
    if ($dirty -and -not $AllowDirty) {
        throw 'the working tree has tracked or untracked changes; commit them, or pass -AllowDirty to build an explicitly dirty manifest'
    }
    $builtCommit = $commit
    $builtDirty = $dirty

    # 1. The launcher.
    $exe = Join-Path $repo 'target\release\EmblemWeave.exe'
    if (-not $SkipBuild) {
        cargo build --release -p emblemweave
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
        [ordered]@{
            version = $Version
            commit = $commit
            dirty = $dirty
            configuration = 'Release'
            target = 'windows-x64'
            builtUtc = (Get-Date).ToUniversalTime().ToString('o')
        } | ConvertTo-Json | Set-Content -Encoding utf8 $stamp
    } elseif (Test-Path -LiteralPath $stamp -PathType Leaf) {
        $built = Get-Content -LiteralPath $stamp -Raw | ConvertFrom-Json
        $why = @()
        if ($built.version -ne $Version) { $why += "version $($built.version), packing $Version" }
        if ($built.commit -ne $commit) { $why += "commit $($built.commit), tree $commit" }
        if ([bool]$built.dirty -ne $dirty) { $why += "dirty $($built.dirty), tree $dirty" }
        if ($why.Count -gt 0) {
            $message = "the existing launcher was not built from this tree: $($why -join '; ')"
            if ($AllowStaleBuild) { Write-Warning $message } else { throw "$message. Rebuild without -SkipBuild, or pass -AllowStaleBuild." }
        }
        $builtCommit = [string]$built.commit
        $builtDirty = [bool]$built.dirty
    } else {
        $message = "no build stamp at $stamp; cannot prove the existing launcher belongs to $Version"
        if ($AllowStaleBuild) { Write-Warning $message } else { throw "$message. Rebuild without -SkipBuild, or pass -AllowStaleBuild." }
    }
    if (-not (Test-Path $exe)) { throw "missing $exe (build it, or drop -SkipBuild)" }

    # The stamp above records what was intended; the executable records what it is. A reused target/ can hold a launcher
    # built from a commit this branch no longer has, and the stamp written by a "fresh" cargo run then describes a tree
    # the binary never saw. Compare the artifact itself with HEAD before it enters a package.
    try {
        & (Join-Path $PSScriptRoot 'check_exe_revision.ps1') -Exe $exe -ExpectedCommit $commit
    } catch {
        if ($AllowStaleBuild) { Write-Warning $_.Exception.Message } else { throw }
    }

    # 2. The shader translator, published once with its own .NET runtime. Kept out of git (engine .gitignore has *.exe).
    $translator = Join-Path $repo "$sourceEngineRel\tools\shaders\prebuilt\win-x64\spirv_harness.exe"
    if (-not (Test-Path $translator)) {
        dotnet publish (Join-Path $repo "$sourceEngineRel\tools\shaders\harness\SpirvHarness.csproj") -c Release -r win-x64 `
            --self-contained true -p:PublishSingleFile=true -p:IncludeNativeLibrariesForSelfExtract=true `
            -p:EnableCompressionInSingleFile=true -p:DebugType=None `
            -o (Join-Path $repo "$sourceEngineRel\tools\shaders\prebuilt\win-x64")
        if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed ($LASTEXITCODE)" }
    }
    if (-not (Test-Path $translator)) { throw "missing $translator" }

    # 2b. The prebuilt game runtime (weavecore.dll and its import library), compiled once here from the runtime sources.
    # A release package carries it under engine\weavecore\tools\build so a player build links the lifted game code
    # against it with Zig and never compiles the engine or installs Visual Studio / the Windows SDK.
    if (-not $RuntimeDir) { $RuntimeDir = Join-Path $repo "$sourceEngineRel\$sourceGameBuildRel\build\rtdll" }
    $rtDll = Join-Path $RuntimeDir 'weavecore.dll'
    $rtLib = Join-Path $RuntimeDir 'weavecore.lib'
    if (-not (Test-Path -LiteralPath $rtDll -PathType Leaf)) {
        throw "missing $rtDll. Build it first: pwsh $sourceEngineRel\game-build\scripts\build_weavecore.ps1 -Target weavecore_rt -BuildDir build\rtdll -CMakeArgs '-DWEAVECORE_RT_DLL=ON'"
    }
    if (-not (Test-Path -LiteralPath $rtLib -PathType Leaf)) {
        throw "missing $rtLib. Build it with: pwsh $sourceEngineRel\game-build\scripts\build_weavecore.ps1 -Target weavecore_rt -BuildDir build\rtdll -CMakeArgs '-DWEAVECORE_RT_DLL=ON'"
    }
    if (Select-String -LiteralPath $rtDll -SimpleMatch 'NXRT_ASTC2BC7=OFF' -Quiet) {
        throw 'weavecore.dll was built without the ASTC transcoder (NXRT_ASTC2BC7=OFF); rebuild with -DWEAVECORE_RT_DLL=ON alone or with -DNXRT_ASTC2BC7=ON'
    }

    # 3. The tree. Anything not listed here is not in the zip; docs/PACKAGE.md says why.
    if (Test-Path $pkg) { Remove-Item -Recurse -Force $pkg }
    New-Item -ItemType Directory -Force $pkg | Out-Null
    Copy-Item $exe (Join-Path $pkg 'EmblemWeave.exe')
    # A fresh download is portable without anyone finding the About page: every
    # path, save and build cache lives in `data` beside this file. An existing
    # profile is left alone by the launcher's own first-run check.
    New-Item -ItemType File -Force (Join-Path $pkg 'portable.txt') | Out-Null
    # recomplauncher.json beside the program: how RecompLauncher sets the game up and starts EmblemWeave.exe.
    foreach ($f in 'LICENSE', 'README.md', 'recomplauncher.json') { Copy-Item (Join-Path $repo $f) $pkg }
    # 3a. The bundled Windows Trinity Core. The launcher embeds the same release, and the archive also carries
    # the payload under TrinityCore/ so package checks and manual repair can inspect it. It must be a 64-bit
    # Windows DLL with the registry export; a newer release must also carry the version/ABI marker.
    $trinitySrc = Join-Path $repo 'assets\trinity'
    $trinityDll = Join-Path $trinitySrc 'Trinity.dll'
    $trinityPluginPath = Join-Path $trinitySrc 'plugin.json'
    $trinityEmblemPath = Join-Path $trinitySrc 'emblemweave.json'
    foreach ($f in $trinityDll, $trinityPluginPath, $trinityEmblemPath) {
        if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { throw "missing bundled Trinity file $f" }
    }
    $trinityPlugin = Get-Content -LiteralPath $trinityPluginPath -Raw | ConvertFrom-Json
    if (([string]$trinityPlugin.id).ToLowerInvariant() -ne 'org.xion.trinity.core') {
        throw "bundled Trinity plugin.json names $($trinityPlugin.id), not org.xion.trinity.core"
    }
    $trinityVersion = [string]$trinityPlugin.version
    if ($trinityVersion -notmatch '^\d+\.\d+\.\d+$') { throw "bundled Trinity version '$trinityVersion' is not a release version" }
    $trinityAbiMin = [int]$trinityPlugin.abi.min
    $trinityAbiMax = [int]$trinityPlugin.abi.max
    if ($trinityAbiMin -le 0 -or $trinityAbiMax -lt $trinityAbiMin) { throw 'bundled Trinity plugin.json has an invalid NXP ABI range' }
    $trinityBytes = [System.IO.File]::ReadAllBytes($trinityDll)
    if ($trinityBytes.Length -lt 0x200 -or $trinityBytes[0] -ne 0x4D -or $trinityBytes[1] -ne 0x5A) {
        throw 'bundled Trinity.dll is not a Windows PE image'
    }
    $peOffset = [BitConverter]::ToInt32($trinityBytes, 0x3c)
    if ($peOffset -lt 0 -or $peOffset + 26 -gt $trinityBytes.Length -or
        $trinityBytes[$peOffset] -ne 0x50 -or $trinityBytes[$peOffset + 1] -ne 0x45 -or
        $trinityBytes[$peOffset + 2] -ne 0 -or $trinityBytes[$peOffset + 3] -ne 0) {
        throw 'bundled Trinity.dll does not have a PE header'
    }
    if ([BitConverter]::ToUInt16($trinityBytes, $peOffset + 4) -ne 0x8664) { throw 'bundled Trinity.dll is not x86-64' }
    if (([BitConverter]::ToUInt16($trinityBytes, $peOffset + 22) -band 0x2000) -eq 0) { throw 'bundled Trinity.dll is not a DLL' }
    if ([BitConverter]::ToUInt16($trinityBytes, $peOffset + 24) -ne 0x20b) { throw 'bundled Trinity.dll is not a 64-bit PE image' }
    $trinityText = [System.Text.Encoding]::ASCII.GetString($trinityBytes)
    if (-not $trinityText.Contains('trinity_get_interface')) { throw 'bundled Trinity.dll does not export trinity_get_interface' }
    $trinityMarker = "TRINITY_CORE:version=$trinityVersion;abi=$trinityAbiMin;"
    if ($trinityText.Contains('trinity_version_string')) {
        if (-not $trinityText.Contains($trinityMarker)) {
            throw "bundled Trinity.dll exports the version interface but does not carry $trinityMarker"
        }
    } elseif ($trinityVersion -ne '0.3.0') {
        throw "bundled Trinity $trinityVersion Windows binary has no version marker; rebuild it from the updated Trinity source before packaging"
    } else {
        Write-Warning 'bundled Trinity 0.3.0 Windows DLL is the legacy build without the version export; version detection falls back to plugin.json metadata until it is rebuilt on Windows'
    }
    # A dynamic-CRT Trinity.dll imports MSVCP140/VCRUNTIME140 and fails on a clean PC without the Visual C++
    # Redistributable. The bundled 0.4.0 payload is built from Trinity v0.4.0 with CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
    # and has only KERNEL32.dll in its import table. Read the real PE import directory (not DLL-name strings embedded
    # in Trinity's compatibility tables) so a replacement that reintroduces the runtime DLLs is refused.
    & $pyCheck.Source 'tools/check_pe_imports.py' '--forbid-msvc' $trinityDll
    if ($LASTEXITCODE -ne 0) {
        throw "bundled Trinity.dll imports a separately installed runtime DLL; rebuild it from the Trinity v$trinityVersion source with CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded so players need no Visual C++ Redistributable"
    }
    $trinitySha = (Get-FileHash -LiteralPath $trinityDll -Algorithm SHA256).Hash.ToLowerInvariant()
    $trinityDst = Join-Path $pkg 'TrinityCore'
    New-Item -ItemType Directory -Force (Join-Path $trinityDst 'exefs') | Out-Null
    Copy-Item -LiteralPath $trinityDll -Destination (Join-Path $trinityDst 'exefs\Trinity.dll') -Force
    Copy-Item -LiteralPath $trinityPluginPath -Destination (Join-Path $trinityDst 'plugin.json') -Force
    Copy-Item -LiteralPath $trinityEmblemPath -Destination (Join-Path $trinityDst 'emblemweave.json') -Force
    # The README links docs/PACKAGE.md and the changelog, so both travel at the paths it names. Copying
    # `docs\PACKAGE.md` into the package root used to leave it as `PACKAGE.md`, where nothing looks for it;
    # tools/verify_archive.py is what noticed.
    New-Item -ItemType Directory -Force (Join-Path $pkg 'docs') | Out-Null
    # Every page the README links, not only PACKAGE. Read the list from Git so a local experimental .md file that is not in
    # the release commit cannot travel to players. The changelog and screenshots are tracked files too.
    $trackedDocs = @(& git ls-files -- 'docs/*.md' 'docs/changelog' 'docs/screenshots' 2>$null)
    if ($LASTEXITCODE -ne 0 -or $trackedDocs.Count -eq 0) { throw 'git ls-files found no tracked docs to package' }
    foreach ($rel in $trackedDocs) {
        $srcDoc = Join-Path $repo $rel
        $dstDoc = Join-Path $pkg $rel
        New-Item -ItemType Directory -Force (Split-Path $dstDoc) | Out-Null
        Copy-Item -LiteralPath $srcDoc -Destination $dstDoc -Force
    }
    # The same checks the release runner uses, shipped for an offline download or install check. They are standard-library
    # Python and import each other; keep all three together.
    New-Item -ItemType Directory -Force (Join-Path $pkg 'tools') | Out-Null
    foreach ($f in 'verify_archive.py', 'release_manifest.py', 'verify_install.py') {
        $srcTool = Join-Path $repo "tools\$f"
        if (-not (Test-Path -LiteralPath $srcTool -PathType Leaf)) { throw "missing release verifier $srcTool" }
        Copy-Item -LiteralPath $srcTool -Destination (Join-Path $pkg "tools\$f")
    }

    # 3b. The optional movie decoder's shared runtime. These are deliberately not taken from the player's machine:
    # a release must contain the exact ABI the runtime was compiled against, and the GPL build is easy to lose when
    # the FFmpeg download page only offers a monolithic ffmpeg.exe. The hashes pin the set in this release.
    $ffmpegSrc = Join-Path $repo 'upscalers\ffmpeg'
    $ffmpegHashes = @{
        'avcodec-62.dll'    = 'c202c131bb051e2298aaf5aca2571fc65d2e781ac07568c63c925b6d4e128877'
        'avutil-60.dll'     = '1645ea1d5774d07304731f842e6b16507f5000c331cca3cf6d71346ebc02541b'
        'swresample-6.dll'  = 'ce4dce3d71ea83c49cc332437fd61fe847fa055f4f25a9cf120fd4f41294f1c4'
    }
    $ffmpegDst = Join-Path $pkg 'upscalers\ffmpeg'
    New-Item -ItemType Directory -Force $ffmpegDst | Out-Null
    foreach ($f in $ffmpegHashes.Keys) {
        $src = Join-Path $ffmpegSrc $f
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
            throw "missing FFmpeg runtime $src; restore upscalers\ffmpeg from the repository before packing"
        }
        $got = (Get-FileHash -LiteralPath $src -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($got -ne $ffmpegHashes[$f]) {
            throw "FFmpeg runtime $f has sha256 $got, expected $($ffmpegHashes[$f]); use the pinned FFmpeg 8.1 shared build"
        }
        Copy-Item -LiteralPath $src -Destination (Join-Path $ffmpegDst $f) -Force
    }
    foreach ($f in 'README.md', 'SHA256SUMS', 'LICENSE.txt', 'COPYING.GPLv3') {
        $licenseFile = Join-Path $ffmpegSrc $f
        if (-not (Test-Path -LiteralPath $licenseFile -PathType Leaf)) { throw "missing FFmpeg notice $licenseFile" }
        Copy-Item -LiteralPath $licenseFile -Destination (Join-Path $ffmpegDst $f) -Force
    }
    # The folder's SHA256SUMS is what a player checks. It must pin the same three files the script just verified.
    $sumsPath = Join-Path $ffmpegSrc 'SHA256SUMS'
    $sums = @{}
    foreach ($line in (Get-Content -LiteralPath $sumsPath)) {
        if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+)$') { $sums[$matches[2].Trim()] = $matches[1].ToLowerInvariant() }
    }
    foreach ($f in $ffmpegHashes.Keys) {
        if ($sums[$f] -ne $ffmpegHashes[$f]) { throw "upscalers\ffmpeg\SHA256SUMS does not pin $f to $($ffmpegHashes[$f])" }
    }

    # The engine tree is copied from Git's tracked list, not from the working directory. An untracked object file,
    # fetched toolchain or experimental source file cannot silently enter a release. The only generated exceptions are
    # the Windows shader translator and its notices, which are added explicitly below; the verifier proves the copied
    # tree contains nothing else. The list is produced by the same Python tool that verifies it, so the excluded
    # fetched/generated paths are defined in one place.
    $engineRel = 'engine\weavecore'
    $engineRoot = Join-Path $repo $sourceEngineRel
    $engineDst = Join-Path $pkg $engineRel
    New-Item -ItemType Directory -Force $engineDst | Out-Null
    $engineList = @(& $pyCheck.Source 'tools/verify_engine_tree.py' 'list' '--source' $repo '--engine-dir' $sourceEngineRel)
    if ($LASTEXITCODE -ne 0) { throw 'could not enumerate the tracked engine tree (tools/verify_engine_tree.py list)' }
    $parsedEngine = $engineList | ConvertFrom-Json
    # Windows PowerShell can keep the JSON array as one nested object. Unwrap it before iterating, or every file is
    # treated as one path and the packager reports the whole tree as missing.
    if ($parsedEngine.Count -eq 1 -and $parsedEngine[0] -is [System.Array]) { $parsedEngine = $parsedEngine[0] }
    $engineFiles = @($parsedEngine)
    if ($engineFiles.Count -eq 0) { throw 'the tracked engine file list is empty' }
    foreach ($rel in $engineFiles) {
        $rel = [string]$rel
        $src = Join-Path $engineRoot $rel.Replace('/', '\')
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "tracked engine file is missing from the working tree: $src" }
        $dstFile = Join-Path $engineDst $rel.Replace('/', '\')
        New-Item -ItemType Directory -Force (Split-Path $dstFile) | Out-Null
        Copy-Item -LiteralPath $src -Destination $dstFile -Force
    }
    $translatorDir = Join-Path $engineDst 'tools\shaders\prebuilt\win-x64'
    $translatorDst = Join-Path $translatorDir 'spirv_harness.exe'
    New-Item -ItemType Directory -Force $translatorDir | Out-Null
    Copy-Item -LiteralPath $translator -Destination $translatorDst -Force
    # The translator binary carries Ryujinx and .NET code. These notices travel beside it; the source copies are also
    # tracked under tools/shaders/licenses, but a player looking at the binary must not have to find that tree.
    $translatorNoticeDir = Join-Path $engineRoot 'tools\shaders\licenses'
    $translatorNotices = @('LICENSE.Ryujinx.MIT.txt', 'DOTNET-LICENSE.txt', 'DOTNET-THIRD-PARTY-NOTICES.txt')
    foreach ($notice in $translatorNotices) {
        $noticeSrc = Join-Path $translatorNoticeDir $notice
        if (-not (Test-Path -LiteralPath $noticeSrc -PathType Leaf)) { throw "missing translator notice $noticeSrc" }
        Copy-Item -LiteralPath $noticeSrc -Destination (Join-Path $translatorDir $notice) -Force
    }
    # The prebuilt runtime payload: DLL, import library and the stub/source files the player build compiles against.
    $rtDst = Join-Path $engineDst 'tools\build'
    New-Item -ItemType Directory -Force (Join-Path $rtDst 'sdk') | Out-Null
    Copy-Item -LiteralPath $rtDll -Destination (Join-Path $rtDst 'weavecore.dll') -Force
    Copy-Item -LiteralPath $rtLib -Destination (Join-Path $rtDst 'sdk\weavecore.lib') -Force
    $rtAllowed = @('tools/build/weavecore.dll', 'tools/build/sdk/weavecore.lib')
    $sdkSources = @(
        @('weavecore_rt_api.h', 'fefw_rt_api.h'),
        @('weavecore_stub.cpp', 'fortunesweave_stub.cpp'),
        @('weavecore_fma.c', 'fortunesweave_fma.c')
    )
    foreach ($pair in $sdkSources) {
        $sdkName = $pair[0]
        $src = Join-Path $engineRoot "$sourceGameBuildRel\src\$sdkName"
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
            $src = Join-Path $engineRoot "$sourceGameBuildRel\src\$($pair[1])"
        }
        Copy-Item -LiteralPath $src -Destination (Join-Path $rtDst "sdk\$sdkName") -Force
        $rtAllowed += "tools/build/sdk/$sdkName"
    }
    $resSources = @(
        @('weavecore.rc', 'fortunesweave.rc'),
        @('weavecore.manifest', 'fortunesweave.manifest'),
        @('weavecore.ico', 'fortunesweave.ico')
    )
    foreach ($pair in $resSources) {
        $resName = $pair[0]
        $src = Join-Path $engineRoot "$sourceGameBuildRel\res\$resName"
        if (-not (Test-Path -LiteralPath $src -PathType Leaf)) {
            $src = Join-Path $engineRoot "$sourceGameBuildRel\res\$($pair[1])"
        }
        Copy-Item -LiteralPath $src -Destination (Join-Path $rtDst "sdk\$resName") -Force
        $rtAllowed += "tools/build/sdk/$resName"
    }
    $engineVerify = @('tools/verify_engine_tree.py', 'verify', '--source', $repo, '--engine-dir', $sourceEngineRel, '--root', $engineDst)
    foreach ($notice in @('spirv_harness.exe') + $translatorNotices) {
        $engineVerify += @('--allow', "tools/shaders/prebuilt/win-x64/$notice")
    }
    foreach ($entry in $rtAllowed) {
        $engineVerify += @('--allow', $entry)
    }
    & $pyCheck.Source @engineVerify
    if ($LASTEXITCODE -ne 0) { throw 'the copied engine tree contains missing or untracked files; refusing to package it' }

    # Older published launchers check for an engine\fefw-recomp directory
    # before accepting an update. This README-only marker keeps the one-time
    # WeaveCore migration path working; it ships no retired engine files.
    $legacyCompat = Join-Path $pkg 'engine\fefw-recomp'
    New-Item -ItemType Directory -Force $legacyCompat | Out-Null
    Set-Content -LiteralPath (Join-Path $legacyCompat 'README-LEGACY.txt') -Encoding ASCII -Value @(
        'This release stores the engine at engine/weavecore.',
        'This legacy folder is only a transition marker for older launchers; no fefw-recomp engine files are included.'
    )
    $legacyCompatFiles = @(Get-ChildItem -LiteralPath $legacyCompat -Recurse -File)
    if ($legacyCompatFiles.Count -ne 1 -or $legacyCompatFiles[0].Name -ne 'README-LEGACY.txt') {
        throw 'engine\fefw-recomp must contain only the README-LEGACY.txt transition marker'
    }

    # 4. The zip, written entry by entry. `Compress-Archive` decides its own separators, and Windows' own zippers have
    # written `engine\recomp\foo.cpp` for years: an archive of those unpacks on Linux and macOS as a flat pile of files
    # whose names contain backslashes. Every name here is relative, made from the package tree, with `/` separators;
    # folders get their own entries so an empty one survives and an extractor can create the tree in order.
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $rootLen = $pkg.TrimEnd('\').Length + 1
    # Every entry sits inside `EmblemWeave-v<version>/`: the folder every release zip has extracted to since
    # 0.1.5. Dropping it would scatter the tree into whatever folder a player unpacks beside an older one.
    $prefix = "$packageName/"
    $nFiles = 0
    # A stable timestamp makes two runs over the same tree produce the same entry metadata. The deflate stream itself is
    # .NET's; pinning the timestamp removes the checkout-time variation that otherwise changes the zip bytes.
    $fixedTime = [DateTimeOffset]::Parse('1980-01-01T00:00:00Z')
    $za = [System.IO.Compression.ZipFile]::Open($zip, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        # The wrapper itself gets an entry too, so an extractor creates it in order.
        $e = $za.CreateEntry($prefix, [System.IO.Compression.CompressionLevel]::NoCompression)
        $e.LastWriteTime = if ($Deterministic) { $fixedTime } else { [DateTimeOffset](Get-Item -LiteralPath $pkg).LastWriteTime }
        foreach ($d in (Get-ChildItem -LiteralPath $pkg -Recurse -Directory | Sort-Object FullName)) {
            $rel = $prefix + $d.FullName.Substring($rootLen).Replace('\', '/') + '/'
            $e = $za.CreateEntry($rel, [System.IO.Compression.CompressionLevel]::NoCompression)
            $e.LastWriteTime = if ($Deterministic) { $fixedTime } else { [DateTimeOffset]$d.LastWriteTime }
        }
        foreach ($f in (Get-ChildItem -LiteralPath $pkg -Recurse -File | Sort-Object FullName)) {
            $rel = $prefix + $f.FullName.Substring($rootLen).Replace('\', '/')
            $e = $za.CreateEntry($rel, [System.IO.Compression.CompressionLevel]::Optimal)
            $e.LastWriteTime = if ($Deterministic) { $fixedTime } else { [DateTimeOffset]$f.LastWriteTime }
            $out = $e.Open()
            try {
                $in = [System.IO.File]::OpenRead($f.FullName)
                try { $in.CopyTo($out) } finally { $in.Dispose() }
            } finally { $out.Dispose() }
            $nFiles++
        }
    } finally { $za.Dispose() }

    # 5. The archive is checked, not assumed: plain relative `/` paths, no `..`, no drive letters, no two names that
    # differ only in case, every file the launcher needs at the path it looks for, and a round-trip extraction whose
    # sizes match. tools/verify_archive.py is the same check a Linux release step runs, so both agree on what "ok" is.
    $py = Get-Command python -ErrorAction SilentlyContinue
    if (-not $py) { $py = Get-Command py -ErrorAction SilentlyContinue }
    if (-not $py) { throw 'python is needed to verify the release archive (tools/verify_archive.py)' }
    # Runtime dependency closure: none of the player-facing binaries may import the Visual C++ runtime DLLs.
    $dependencyFiles = @(
        (Join-Path $pkg 'EmblemWeave.exe'),
        (Join-Path $pkg 'TrinityCore\exefs\Trinity.dll'),
        (Join-Path $pkg "$engineRel\tools\build\weavecore.dll"),
        (Join-Path $pkg "$engineRel\tools\shaders\prebuilt\win-x64\spirv_harness.exe"),
        (Join-Path $pkg 'upscalers\ffmpeg\avcodec-62.dll'),
        (Join-Path $pkg 'upscalers\ffmpeg\avutil-60.dll'),
        (Join-Path $pkg 'upscalers\ffmpeg\swresample-6.dll')
    )
    $dependencyCheck = @('tools/check_pe_imports.py', '--forbid-msvc') + $dependencyFiles
    & $py.Source @dependencyCheck
    if ($LASTEXITCODE -ne 0) {
        throw 'a player-facing binary imports the Visual C++ runtime or UCRT; the package needs no separate Visual C++ Redistributable, so fix the dependency before packing'
    }
    $required = @(
        'EmblemWeave.exe', 'portable.txt', 'recomplauncher.json', 'README.md', 'LICENSE', 'docs/PACKAGE.md', 'docs/INSTALL.md',
        'TrinityCore/exefs/Trinity.dll', 'TrinityCore/plugin.json', 'TrinityCore/emblemweave.json',
        'docs/USAGE.md', 'docs/BUILDING.md', 'docs/SECURITY.md', 'docs/TERMS.md', 'docs/PRIVACY.md',
        'docs/LEGAL.md', 'docs/DMCA.md', 'docs/PORTABLE_INSTALLATION.md',
        'docs/UPGRADE_AND_RECOVERY.md',
        'docs/screenshots/overview.png', 'docs/changelog/README.md',
        'tools/verify_archive.py', 'tools/release_manifest.py', 'tools/verify_install.py',
        'engine/weavecore/runtime/CMakeLists.txt', 'engine/weavecore/game-build/weavecore/CMakeLists.txt',
        'engine/weavecore/recomp/requirements.txt', 'engine/weavecore/recomp/requirements-player.txt',
        'engine/weavecore/tools/shaders/harness/Program.cs',
        # The CMake configure reads this before it builds anything; a zip without it failed every build (issues #16, #17).
        'engine/weavecore/runtime/third_party/dav1d/CMakeLists.txt',
        # The configure check below fetches the pinned decoder sources; the script has to be in the zip even though
        # the fetched sources themselves are not.
        'engine/weavecore/tools/textures/scripts/fetch_third_party.ps1',
        # The optional FFmpeg movie decoder compiles against these; the license must travel with them.
        'engine/weavecore/runtime/third_party/ffmpeg/include/libavcodec/avcodec.h',
        'engine/weavecore/runtime/third_party/ffmpeg/COPYING.LGPLv2.1',
        # The shipped decoder itself, beside the launcher where sdk_dirs()/sdk_ffmpeg() looks for it. A zip without
        # these would silently fall back to dav1d even though the Graphics page offers FFmpeg.
        'upscalers/ffmpeg/avcodec-62.dll',
        'upscalers/ffmpeg/avutil-60.dll',
        'upscalers/ffmpeg/swresample-6.dll',
        'upscalers/ffmpeg/LICENSE.txt',
        'upscalers/ffmpeg/SHA256SUMS',
        'engine/weavecore/tools/shaders/ampere/extract_corpus.py',
        'engine/weavecore/tools/shaders/prebuilt/win-x64/spirv_harness.exe',
        'engine/weavecore/tools/shaders/prebuilt/win-x64/LICENSE.Ryujinx.MIT.txt',
        'engine/weavecore/tools/shaders/prebuilt/win-x64/DOTNET-LICENSE.txt',
        'engine/weavecore/tools/shaders/prebuilt/win-x64/DOTNET-THIRD-PARTY-NOTICES.txt',
        # The prebuilt game runtime: the player build links the lifted code against it with Zig.
        'engine/weavecore/tools/build/weavecore.dll',
        'engine/weavecore/tools/build/sdk/weavecore.lib',
        'engine/weavecore/tools/build/sdk/weavecore_rt_api.h',
        'engine/weavecore/tools/build/sdk/weavecore_stub.cpp',
        'engine/weavecore/tools/build/sdk/weavecore_fma.c',
        'engine/weavecore/tools/build/sdk/weavecore.rc',
        'engine/weavecore/tools/build/sdk/weavecore.manifest',
        'engine/weavecore/tools/build/sdk/weavecore.ico',
        # Legacy transition marker for launchers that still look for engine/fefw-recomp.
        'engine/fefw-recomp/README-LEGACY.txt'
    )
    # Keep the temporary extraction outside the checkout. A deep repository path plus the release folder can exceed
    # Windows' 260-character limit in CMake's object directory before the configure check starts.
    $unpacked = Join-Path ([System.IO.Path]::GetTempPath()) ("emblemweave-pkg-$Version-" + [guid]::NewGuid().ToString('N'))
    if (Test-Path $unpacked) { Remove-Item -Recurse -Force $unpacked }
    $verify = @('tools/verify_archive.py', $zip, '--extract', $unpacked)
    foreach ($r in $required) { $verify += @('--require', "$packageName/$r") }
    & $py.Source @verify
    if ($LASTEXITCODE -ne 0) { throw "the zip failed verification: $nFiles files written, tools/verify_archive.py is unhappy" }
    # RecompLauncher reads the manifest in the release zip/folder: check the actual
    # staged release and the finished zip resolve EmblemWeave.exe on Windows.
    & $py.Source 'tools/check_recomplauncher.py' '--dir' $pkg '--platform' 'windows' '--expect-program' 'EmblemWeave.exe'
    if ($LASTEXITCODE -ne 0) { throw 'staged Windows package failed RecompLauncher validation' }
    & $py.Source 'tools/check_recomplauncher.py' '--zip' $zip '--platform' 'windows' '--expect-program' 'EmblemWeave.exe'
    if ($LASTEXITCODE -ne 0) { throw 'Windows release zip failed RecompLauncher validation' }
    $unpackedCount = (Get-ChildItem -LiteralPath $unpacked -Recurse -File).Count
    if ($unpackedCount -ne $nFiles) { throw "the zip holds $nFiles files but extracted $unpackedCount" }
    Write-Host "zip verified: $nFiles files, extracted and compared in $unpacked"

    # 6. The zip is configured, not only listed. The engine's CMake configure is the first thing that a missing source
    # tree or a wrong path kills, and it is what issues #16 and #17 hit: dav1d was not in the download, and every
    # build from a zip stopped at `add_subdirectory ... third_party/dav1d`. Configure only: no lifted libraries, no
    # game data and no compile, just the step that proves the tree the player gets is the tree the build reads.
    # Skipped with its reason on a machine that has no Visual Studio C++ tools and LLVM to configure with, because
    # that says nothing about the zip; -SkipConfigureCheck turns it off deliberately.
    if ($SkipConfigureCheck) {
        Write-Host 'configure check: skipped (-SkipConfigureCheck)'
    } else {
        $engine = Join-Path $unpacked "$packageName\engine\weavecore"
        $src = Join-Path $engine 'game-build\weavecore'
        $envCmd = Join-Path $engine 'runtime\scripts\env.cmd'
        $bd = Join-Path $unpacked "$packageName\configure-check"
        $checkLog = Join-Path $repo 'target\pkg\configure-check.log'
        # tools/textures/third_party is deliberately fetched, not shipped. The engine now requires the ASTC
        # transcoder for a playable build, so fetch the same pinned sources here before configuring. This also
        # proves that the fetch path shipped in the zip works from a clean extraction.
        $fetch = Join-Path $engine 'tools\textures\scripts\fetch_third_party.ps1'
        if (-not (Test-Path -LiteralPath $fetch -PathType Leaf)) { throw "the package is missing $fetch" }
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $fetch
        if ($LASTEXITCODE -ne 0) { throw "fetching the pinned texture sources failed ($LASTEXITCODE)" }
        $envDump = & cmd /c "call `"$envCmd`" >nul 2>&1 && set" 2>$null
        $envOk = $LASTEXITCODE -eq 0
        $llvm = @($envDump | Where-Object { $_ -like 'NX_LLVM_BIN=*' })
        $llvm = if ($llvm.Count -gt 0) { $llvm[0].Substring('NX_LLVM_BIN='.Length) } else { '' }
        if (-not $envOk -or -not $llvm -or -not (Test-Path (Join-Path $llvm 'clang-cl.exe'))) {
            $why = 'runtime\scripts\env.cmd found no Visual Studio C++ tools and LLVM on this machine'
            if ($RequireConfigureCheck) { throw "configure check required but $why" }
            Write-Warning "configure check skipped: $why (that says nothing about the zip)"
        } else {
            # One child shell, so the configure sees the same INCLUDE, LIB and clang-cl the engine's own build script gives it.
            $clang = (Join-Path $llvm 'clang-cl.exe').Replace('\', '/')
            $cfg = "call `"$envCmd`" >nul 2>&1 && cmake -S `"$src`" -B `"$bd`" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_C_COMPILER=`"$clang`" -DCMAKE_CXX_COMPILER=`"$clang`""
            # CMake writes warnings to stderr; Windows PowerShell 5.1 turns a
            # native command's stderr into an error record, and $ErrorActionPreference
            # is Stop here. The exit code is the result, not the warning text.
            $oldErrorAction = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            & cmd /c $cfg *> $checkLog
            $configureExit = $LASTEXITCODE
            $ErrorActionPreference = $oldErrorAction
            if ($configureExit -ne 0) {
                $tail = @(Get-Content -LiteralPath $checkLog -Tail 30)
                Write-Host ($tail -join [Environment]::NewLine)
                throw "the zip does not configure: $bd (log: $checkLog). A source tree the build reads is missing from the package, or a path in it is wrong; do not publish this zip."
            }
            Write-Host "configure check: the extracted zip configures (engine CMake, log: $checkLog)"
            Remove-Item -Recurse -Force $bd -ErrorAction SilentlyContinue
            Remove-Item -Recurse -Force $unpacked -ErrorAction SilentlyContinue
        }
    }

    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    $mb = [math]::Round((Get-Item $zip).Length / 1MB, 1)
    Write-Host "$zip ($mb MB)"
    Write-Host "sha256: $hash"

    # 7. The per-file manifest: the zip hash alone cannot say which source files were in it or whether one changed after
    # download. tools/release_manifest.py hashes every entry and records the source commit and launcher build stamp. The
    # manifest is a sidecar, not a zip entry, so its own hash is not circular.
    $manifestPath = Join-Path (Split-Path $zip) 'release-manifest.json'
    $manifestArgs = @(
        'tools/release_manifest.py', 'create',
        '--archive', $zip,
        '--version', $Version,
        '--output', $manifestPath,
        '--source-commit', $commit,
        '--build-configuration', 'Release',
        '--build-target', 'windows-x64',
        '--launcher-commit', $builtCommit,
        '--trinity-version', $trinityVersion,
        '--trinity-abi-min', [string]$trinityAbiMin,
        '--trinity-abi-max', [string]$trinityAbiMax,
        '--trinity-binary', 'TrinityCore/exefs/Trinity.dll',
        '--trinity-platform', 'windows-x64',
        '--trinity-sha256', $trinitySha
    )
    if ($dirty) { $manifestArgs += '--source-dirty' } else { $manifestArgs += '--source-clean' }
    if ($builtDirty) { $manifestArgs += '--launcher-dirty' } else { $manifestArgs += '--launcher-clean' }
    foreach ($r in $required) { $manifestArgs += @('--require', "$packageName/$r") }
    & $py.Source @manifestArgs
    if ($LASTEXITCODE -ne 0) { throw "the zip failed manifest generation: $manifestPath" }
    & $py.Source 'tools/release_manifest.py' 'verify' '--archive' $zip '--manifest' $manifestPath
    if ($LASTEXITCODE -ne 0) { throw "the zip failed manifest verification: $manifestPath" }
    $manifestSha = (Get-FileHash $manifestPath -Algorithm SHA256).Hash.ToLowerInvariant()

    # 5. What was built, for the release script: names and hashes, so the notes and the upload cannot disagree. The
    # Linux translator is a separate job on an Ubuntu runner (`.github/workflows/release.yml`): it is the only place
    # that can write the executable bit without lying about it, and a Windows package run must not pretend to.
    $manifest = [ordered]@{
        version = $Version
        zip     = [System.IO.Path]::GetFileName($zip)
        zipSha  = $hash
        zipSize = (Get-Item $zip).Length
        sourceCommit = $commit
        sourceDirty = $dirty
        launcherCommit = $builtCommit
        launcherDirty = $builtDirty
        releaseManifest = [System.IO.Path]::GetFileName($manifestPath)
        releaseManifestSha256 = $manifestSha
        candidate = [bool]$Candidate
    }
    $packageManifest = Join-Path (Split-Path $zip) 'manifest.json'
    $manifest | ConvertTo-Json | Set-Content -Encoding utf8 $packageManifest

    # 8. The combined checksums are written only after the zip, the per-file manifest and manifest.json are final.
    # tools/release_sums.py replaces the file (never merges it), cross-checks manifest.json against the bytes on disk,
    # refuses a missing or unexpected artifact, excludes itself, and re-reads its own output before returning.
    $sums = Join-Path (Split-Path $zip) 'SHA256SUMS'
    & $py.Source 'tools/release_sums.py' 'finalize' `
        '--sums' $sums `
        '--artifact' $zip `
        '--artifact' $manifestPath `
        '--package-manifest' $packageManifest
    if ($LASTEXITCODE -ne 0) { throw "the release checksums could not be finalized: $sums" }
    Write-Host "manifest: $packageManifest"
    Write-Host "release manifest: $manifestPath"
    Write-Host "checksums: $sums"
} finally {
    Pop-Location
}
