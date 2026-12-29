# ND-Astralan · Windows PowerShell 5.1 / PowerShell 7。按顺序显示可观察的对照窗口。
param([ValidateRange(1,5)][int]$Rounds=1)
$ErrorActionPreference = 'Stop'
$folder = Join-Path $PSScriptRoot ('results-' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
New-Item -ItemType Directory -Path $folder | Out-Null

function Get-UiProcesses([int]$RootId) {
    # 限定父子关系，避免把其他应用的 WebView2 统计进来。
    $children = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -Property ProcessId,ParentProcessId)
    $ids = @($RootId)
    do {
        $found = @($children | Where-Object { $_.ParentProcessId -in $ids -and $_.ProcessId -notin $ids } |
            ForEach-Object { [int]$_.ProcessId })
        $ids += $found
    } while ($found.Count -gt 0)
    Get-Process -Id $ids -ErrorAction SilentlyContinue
}

function Measure-UiPrototype([string]$Variant, [int]$Round) {
    $report = Join-Path $folder "run-$Round-$Variant.txt"
    $exe = Join-Path $PSScriptRoot "aetherisle-$Variant.exe"
    $samples = [Collections.Generic.List[object]]::new()
    $clock = [Diagnostics.Stopwatch]::StartNew()
    # 观察滚动和闪烁需要让被测窗口正常显示；程序自行结束，脚本不终止进程。
    $app = Start-Process -FilePath $exe -ArgumentList ('--bench "' + $report + '"') -WorkingDirectory $PSScriptRoot -PassThru
    $stage = ''
    $group = @()
    while (!$app.HasExited -and $clock.Elapsed.TotalSeconds -lt 60) {
        Start-Sleep -Milliseconds 200
        if (!(Test-Path -LiteralPath $report)) {continue}
        $latest = Get-Content -LiteralPath $report -Tail 1
        if (!$latest) {continue}
        $next = ($latest -split ' ')[1]
        if ($next -eq 'done' -or $next -like '*error') {break}
        if ($next -ne $stage) {
            $stage = $next
            $group = @(Get-UiProcesses $app.Id)
            if ($Variant -eq 'wry' -and $group.Count -lt 2) {throw 'WebView2 child processes not detected'}
        }
        $cpu = 0.0
        $private = 0.0
        $count = 0
        foreach ($item in $group) {
            $item.Refresh()
            if ($item.HasExited) {continue}
            $cpu += $item.TotalProcessorTime.TotalMilliseconds
            $private += $item.PrivateMemorySize64
            $count++
        }
        $samples.Add([pscustomobject]@{ Stage=$stage; TimeMs=$clock.ElapsedMilliseconds; Processes=$count;
            CPUms=$cpu; PrivateMiB=[math]::Round($private/1MB,2) })
    }
    if (!$app.WaitForExit(3000)) {throw "Timeout, inspect the prototype window: $Variant"}
    $marks = @{}
    foreach ($line in (Get-Content -LiteralPath $report)) {
        $split = $line -split ' '
        $marks[$split[1]] = $split
    }
    $samples | Export-Csv -LiteralPath (Join-Path $folder "samples-$Round-$Variant.csv") -NoTypeInformation -Encoding UTF8
    if ($app.ExitCode -ne 0 -or !$marks.ContainsKey('done')) {throw "Incomplete run: $report"}
    $result = [ordered]@{Round=$Round; UI=$Variant; ReadyMs=[int]$marks.ready[0]}
    foreach ($part in @('ready','scroll','stream')) {
        $points = @($samples | Where-Object Stage -eq $part)
        if ($points.Count -lt 5) {throw "Insufficient samples for $part"}
        # 选用同一批进程的连续样本，CPU 以每秒消耗的核心毫秒表示。
        $first = $points[1]
        $last = $points[-1]
        if ($first.Processes -ne $last.Processes -or $last.CPUms -lt $first.CPUms) { throw "Process set changed in $part" }
        if ($part -eq 'ready') {
            $result.Processes = $last.Processes
            $result.IdleMiB = $last.PrivateMiB
        }
        $result[$part+'CpuMsPerSec']=[math]::Round(1000*($last.CPUms-$first.CPUms)/($last.TimeMs-$first.TimeMs),1)
    }
    $result.PeakMiB=($samples | Measure-Object PrivateMiB -Maximum).Maximum
    $result.ScrollMs=[int]$marks.stream[0]-[int]$marks.scroll[0]
    $result.StreamMs=[int]$marks.done[0]-[int]$marks.stream[0]
    $result.ScrollMaxGapMs=[int]$marks.stream[2]
    $result.StreamMaxGapMs=[int]$marks.done[2]
    [pscustomobject]$result
}

for ($round=1; $round -le $Rounds; $round++) {
    $order = if ($round%2 -eq 1) {@('wry','slint')} else {@('slint','wry')}
    foreach ($variant in $order) {
        $result = Measure-UiPrototype $variant $round
        $result | Export-Csv -LiteralPath (Join-Path $folder 'summary.csv') -Append -NoTypeInformation -Encoding UTF8
        $result | Format-List
        Start-Sleep -Milliseconds 700
    }
}
Write-Output $folder
