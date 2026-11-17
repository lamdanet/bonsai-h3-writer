# clean-target.ps1: frees the disk space taken by old build files in target\.
#
# Cargo keeps every older copy of a build (each code change, each cargo-watch rebuild, each test
# build), so target\ grows by gigabytes a week: on 2026-11-17 it held 32 GB, of which under 6 GB
# was the current build. This deletes every file under target\ not written in the last -Days days
# (default 3), in every profile (debug, release, ...), then the empty folders. Cargo rebuilds
# anything it still needs on the next build. Files in use (the running app) are skipped.
#
#   powershell -ExecutionPolicy Bypass -File scripts\clean-target.ps1 [-Days 3] [-WhatIf]
param([int]$Days = 3, [switch]$WhatIf)

$target = Join-Path (Split-Path -Parent $PSScriptRoot) 'target'
if (-not (Test-Path $target)) { Write-Host "No target folder at $target"; exit 0 }
$cut = (Get-Date).AddDays(-$Days)
$old = Get-ChildItem $target -Recurse -File -Force -ErrorAction SilentlyContinue |
  Where-Object { $_.LastWriteTime -lt $cut -and $_.Name -ne 'CACHEDIR.TAG' }
$bytes = ($old | Measure-Object Length -Sum).Sum
if ($WhatIf) {
  Write-Host ("Would delete {0} files, {1:N1} GB, not written since {2:yyyy-MM-dd HH:mm}." -f $old.Count, ($bytes / 1GB), $cut)
  exit 0
}
$skipped = 0
foreach ($f in $old) {
  try { Remove-Item -LiteralPath $f.FullName -Force -ErrorAction Stop } catch { $skipped++ }
}
Get-ChildItem $target -Recurse -Directory -Force -ErrorAction SilentlyContinue |
  Sort-Object { $_.FullName.Length } -Descending |
  Where-Object { -not (Get-ChildItem -LiteralPath $_.FullName -Force) } |
  Remove-Item -Force -ErrorAction SilentlyContinue
Write-Host ("Deleted {0} files ({1:N1} GB) older than {2} days; {3} in use and skipped." -f ($old.Count - $skipped), ($bytes / 1GB), $Days, $skipped)
