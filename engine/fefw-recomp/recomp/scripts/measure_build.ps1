# SPDX-License-Identifier: GPL-3.0-or-later
#
# Measure one build command: wall clock, peak process-tree RAM, peak system RAM, CPU time, disk bytes and concurrency.
#
# The build reports times; this adds the resource side of a stage (docs/BUILD_VALIDATION.md).  It runs the command in its
# own cmd.exe shell and samples every 250 ms, summing the working set of the processes a lifted-code build starts and
# counting how many of each run at once.  Nothing is written outside the paths it is given.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File recomp/scripts/measure_build.ps1 `
#       -Command "cmake --build work/bench/x/build --target fefw_modules -- -j 12" -Label "cold compile" `
#       -Log work/bench/x/compile.log -Out work/bench/x/compile.json
#
# Start it from the folder the command should run in (recomp/ or the repository root).
param(
    [Parameter(Mandatory = $true)][string]$Command,
    [Parameter(Mandatory = $true)][string]$Label,
    [string]$Log = '',
    [string]$Out = '',
    [int]$IntervalMs = 250
)
$ErrorActionPreference = 'Stop'

# The processes this build starts.  A name not listed here is not attributed to the stage.
$tracked = @('clang-cl', 'clang', 'python', 'ninja', 'cmake', 'cmake-gui', 'llvm-lib', 'sccache', 'lld-link', 'link', 'clang++')

function Full([string]$p) {
    # relative to this process, not to PowerShell's location, which a redirected command can change
    if ([System.IO.Path]::IsPathRooted($p)) { return $p }
    return [System.IO.Path]::Combine((Get-Location).ProviderPath, $p)
}

function TrackedCounters {
    # One query for every process: working set, cumulative CPU (100 ns) and cumulative I/O bytes.  Name carries a #n
    # suffix for duplicate process names; IDProcess is the identity that survives it.
    $rows = @{}
    foreach ($p in Get-CimInstance Win32_PerfRawData_PerfProc_Process -ErrorAction SilentlyContinue) {
        $id = [int]$p.IDProcess
        if ($id -eq 0) { continue }
        $n = ($p.Name -split '#')[0]
        if ($tracked -notcontains $n) { continue }
        $rows[$id] = @{
            name  = $n
            ws    = [int64]$p.WorkingSet
            cpu   = [int64]$p.PercentProcessorTime
            read  = [int64]$p.IOReadBytesPersec
            write = [int64]$p.IOWriteBytesPersec
        }
    }
    return $rows
}

$totalRam = [int64](Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory

$psi = New-Object System.Diagnostics.ProcessStartInfo
if ($Log) {
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
} else {
    $psi.UseShellExecute = $true
}
$psi.FileName = 'cmd.exe'
$psi.Arguments = '/c ' + $Command
$psi.WorkingDirectory = (Get-Location).Path
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$proc = [System.Diagnostics.Process]::Start($psi)
if ($Log) {
    # Not $out/$err: PowerShell variable names are case-insensitive and $out would overwrite the -Out parameter.
    $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
    $stderrTask = $proc.StandardError.ReadToEndAsync()
}

$peakTree = [int64]0
$peakSystemUsed = [int64]0
$peakCpuBusy = 0.0
$cpuSeconds = 0.0
$readBytes = [int64]0
$writeBytes = [int64]0
$peakCounts = @{}
$samples = 0
$last = @{}
while (-not $proc.HasExited) {
    $now = TrackedCounters
    $sum = [int64]0
    $busy = [int64]0
    $counts = @{}
    foreach ($id in $now.Keys) {
        $row = $now[$id]
        $sum += $row.ws
        if ($counts.ContainsKey($row.name)) { $counts[$row.name]++ } else { $counts[$row.name] = 1 }
        if ($last.ContainsKey($id)) {
            $d = $last[$id]
            if ($row.cpu -ge $d.cpu) { $busy += $row.cpu - $d.cpu }
            if ($row.read -ge $d.read) { $readBytes += $row.read - $d.read }
            if ($row.write -ge $d.write) { $writeBytes += $row.write - $d.write }
        }
    }
    $last = $now
    if ($sum -gt $peakTree) { $peakTree = $sum }
    foreach ($k in $counts.Keys) {
        if (-not $peakCounts.ContainsKey($k) -or $counts[$k] -gt $peakCounts[$k]) { $peakCounts[$k] = $counts[$k] }
    }
    # busy CPU of the tracked processes over this interval, as a percentage of all logical cores
    $interval = $IntervalMs / 1000.0
    $pct = [math]::Round(100.0 * ($busy / 10000000.0) / $interval / [Environment]::ProcessorCount, 1)
    if ($pct -gt $peakCpuBusy) { $peakCpuBusy = $pct }
    $cpuSeconds += $busy / 10000000.0
    $free = [int64](Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory * 1024
    $used = $totalRam - $free
    if ($used -gt $peakSystemUsed) { $peakSystemUsed = $used }
    $samples++
    Start-Sleep -Milliseconds $IntervalMs
}
$proc.WaitForExit()
$sw.Stop()
if ($Log) {
    $text = $stdoutTask.Result + $stderrTask.Result
    [System.IO.File]::WriteAllText((Full $Log), $text)
}

$result = [ordered]@{
    label                = $Label
    command              = $Command
    exit_code            = $proc.ExitCode
    wall_seconds         = [math]::Round($sw.Elapsed.TotalSeconds, 2)
    peak_tree_ram_mb     = [math]::Round($peakTree / 1MB, 1)
    peak_system_ram_mb   = [math]::Round($peakSystemUsed / 1MB, 1)
    system_ram_mb        = [math]::Round($totalRam / 1MB, 1)
    cpu_seconds          = [math]::Round($cpuSeconds, 1)
    cpu_average_percent  = [math]::Round(100.0 * $cpuSeconds / [math]::Max(0.001, $sw.Elapsed.TotalSeconds) / [Environment]::ProcessorCount, 1)
    cpu_peak_percent     = $peakCpuBusy
    disk_read_mb         = [math]::Round($readBytes / 1MB, 1)
    disk_write_mb        = [math]::Round($writeBytes / 1MB, 1)
    peak_concurrency     = $peakCounts
    samples              = $samples
}
$json = $result | ConvertTo-Json -Depth 4
Write-Host $json
if ($Out) { [System.IO.File]::WriteAllText((Full $Out), $json) }
exit $proc.ExitCode
