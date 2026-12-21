# "<CPU milliseconds> <process count>" of the Windows process trees rooted at
# -Roots (comma-separated pids): the roots and every process below them by
# Windows parent id. watchdog.sh calls it on every tick of a silence.
#
# A parent id is the creator's pid at creation and is never updated, so once
# the creator exits Windows may give that pid to an unrelated process. A
# process is a child only of a live process created before it: wininit and
# csrss name an smss instance gone since boot, and a guarded command once
# given that pid adopted the whole system through them.
#
# -ProcessList reads the process table from a CSV with the Win32_Process
# columns instead of the system, for the tests.
param(
    [Parameter(Mandatory = $true)][string]$Roots,
    [string]$ProcessList
)
$ErrorActionPreference = 'Stop'
if ($ProcessList) {
    $all = @(Import-Csv -LiteralPath $ProcessList)
} else {
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, CreationDate, KernelModeTime, UserModeTime)
}
$born = @{}
foreach ($p in $all) {
    $born[[int]$p.ProcessId] = if ($p.CreationDate) { [datetime]$p.CreationDate } else { [datetime]::MinValue }
}
$in = @{}
foreach ($r in $Roots.Split(',')) { if ($r) { $in[[int]$r] = $true } }
do {
    $added = 0
    foreach ($p in $all) {
        $id = [int]$p.ProcessId
        $parent = [int]$p.ParentProcessId
        if ($in.ContainsKey($parent) -and -not $in.ContainsKey($id) -and
            $born.ContainsKey($parent) -and $born[$id] -ge $born[$parent]) {
            $in[$id] = $true
            $added++
        }
    }
} while ($added)
$t = [int64]0
$n = 0
foreach ($p in $all) {
    if ($in.ContainsKey([int]$p.ProcessId)) {
        $t += [int64]$p.KernelModeTime + [int64]$p.UserModeTime
        $n++
    }
}
Write-Output ('{0} {1}' -f [int64]($t / 10000), $n)
