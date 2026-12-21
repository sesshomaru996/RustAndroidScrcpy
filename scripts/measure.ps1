param(
    [string[]]$ProcessName = 'RustAndroidScrcpy',
    [ValidateRange(1, 3600)][int]$Seconds = 15
)

$ErrorActionPreference = 'Stop'
$cores = [Environment]::ProcessorCount
$before = @(Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
if (-not $before.Count) { throw "No process named '$ProcessName' is running." }
$cpuBefore = @{}
foreach ($p in $before) { $cpuBefore[$p.Id] = $p.TotalProcessorTime.TotalSeconds }
$clock = [Diagnostics.Stopwatch]::StartNew()
Start-Sleep -Seconds $Seconds
$clock.Stop()
$after = @(Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
$cpuDelta = 0.0
foreach ($p in $after) {
    if ($cpuBefore.ContainsKey($p.Id)) {
        $cpuDelta += [Math]::Max(0, $p.TotalProcessorTime.TotalSeconds - $cpuBefore[$p.Id])
    }
}
$workingSet = ($after | Measure-Object -Property WorkingSet64 -Sum).Sum
$privateBytes = ($after | Measure-Object -Property PrivateMemorySize64 -Sum).Sum
[pscustomobject]@{
    ProcessName = $ProcessName -join " + "
    MatchingProcesses = $after.Count
    SampleSeconds = [Math]::Round($clock.Elapsed.TotalSeconds, 2)
    CpuPercentOfMachine = [Math]::Round(100 * $cpuDelta / $clock.Elapsed.TotalSeconds / $cores, 2)
    LogicalProcessors = $cores
    WorkingSetMiB = [Math]::Round($workingSet / 1MB, 1)
    PrivateMiB = [Math]::Round($privateBytes / 1MB, 1)
}

