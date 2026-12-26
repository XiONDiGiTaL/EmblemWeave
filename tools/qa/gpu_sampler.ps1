param([string]$Out, [string]$StopFile, [int]$IntervalMs = 1000)
# Sample GPU 3D engine utilization (sum of every engtype_3D instance, percent) into a CSV
# while the file $StopFile does not exist. Used beside a gameplay test run.
"t_epoch,gpu_3d_pct" | Set-Content -Encoding ascii $Out
$t0 = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
while (-not (Test-Path $StopFile)) {
  $now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
  $sum = 0.0
  try {
    $s = (Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction Stop).CounterSamples |
      Where-Object { $_.InstanceName -like '*engtype_3D*' }
    foreach ($x in $s) { $sum += $x.CookedValue }
  } catch { }
  $row = "{0:F1},{1:F1}" -f (($now - $t0) / 1000.0), $sum
  Add-Content -Encoding ascii $Out $row
  Start-Sleep -Milliseconds $IntervalMs
}
