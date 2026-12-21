param(
    [Parameter(Mandatory)][int]$ProcessId,
    [ValidateRange(1,24)][int]$Hours = 8
)
$ErrorActionPreference = 'Stop'
$process = Get-Process -Id $ProcessId
if ($process.ProcessName -ne 'RustAndroidScrcpy') { throw 'Expected RustAndroidScrcpy' }
$path = Join-Path $PSScriptRoot "../target/soak-$ProcessId.csv"
$end = (Get-Date).AddHours($Hours)
do {
    $process.Refresh()
    if ($process.HasExited) { break }
    [pscustomobject]@{
        Time = (Get-Date).ToString('o')
        WorkingSetMiB = [math]::Round($process.WorkingSet64 / 1MB, 2)
        PrivateMiB = [math]::Round($process.PrivateMemorySize64 / 1MB, 2)
        CpuSeconds = $process.TotalProcessorTime.TotalSeconds
        Handles = $process.HandleCount
        Responding = $process.Responding
    } | Export-Csv -LiteralPath $path -NoTypeInformation -Append
    if ((Get-Date) -ge $end) { break }
} until ($process.WaitForExit(60000))
