param(
    [string]$ExePath = "",
    [int]$WarmupSec = 4,
    [int]$SampleSec = 15,
    [switch]$FailOnRegression
)

$ErrorActionPreference = "SilentlyContinue"
if ([string]::IsNullOrWhiteSpace($ExePath)) {
    $ExePath = (Resolve-Path (Join-Path $PSScriptRoot "..\target\release\frameguardia.exe")).Path
}
$logicalCpus = [Environment]::ProcessorCount

function Measure-Mode {
    param(
        [string]$Name,
        [string[]]$ArgsList
    )

    Get-Process -Name "frameguardia" -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Sleep -Milliseconds 500

    $proc = if ($ArgsList -and $ArgsList.Count -gt 0) {
        Start-Process -FilePath $ExePath -ArgumentList $ArgsList -PassThru
    } else {
        Start-Process -FilePath $ExePath -PassThru
    }

    Start-Sleep -Seconds $WarmupSec
    $proc.Refresh()
    if ($proc.HasExited) {
        Write-Host ("{0,-24} | EXITED EARLY" -f $Name)
        return $null
    }

    $cpuStart = $proc.TotalProcessorTime.TotalSeconds
    $sw = [System.Diagnostics.Stopwatch]::StartNew()

    # Fast single-shot multi-sample counter collection for exact Task Manager Working Set - Private
    $ctrSamples = Get-Counter -Counter "\Process(frameguardia)\Working Set - Private" -SampleInterval 1 -MaxSamples $SampleSec -ErrorAction SilentlyContinue

    $sw.Stop()
    $proc.Refresh()
    $cpuEnd = $proc.TotalProcessorTime.TotalSeconds
    $wallSec = [math]::Max(0.1, $sw.Elapsed.TotalSeconds)

    $avgCpu = (($cpuEnd - $cpuStart) / ($wallSec * $logicalCpus)) * 100.0
    $privWsVals = @()
    if ($ctrSamples) {
        foreach ($s in $ctrSamples) {
            foreach ($cs in $s.CounterSamples) {
                $privWsVals += ($cs.CookedValue / 1MB)
            }
        }
    }

    $avgPrivWs = if ($privWsVals.Count -gt 0) { ($privWsVals | Measure-Object -Average).Average } else { 0.0 }
    $maxPrivWs = if ($privWsVals.Count -gt 0) { ($privWsVals | Measure-Object -Maximum).Maximum } else { 0.0 }
    $privBytes = $proc.PrivateMemorySize64 / 1MB
    $totalWs = $proc.WorkingSet64 / 1MB

    Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400

    $row = [PSCustomObject]@{
        Mode        = $Name
        AvgCpuPct   = [math]::Round($avgCpu, 3)
        AvgPrivWsMB = [math]::Round($avgPrivWs, 2)
        MaxPrivWsMB = [math]::Round($maxPrivWs, 2)
        PrivBytesMB = [math]::Round($privBytes, 2)
        TotalWsMB   = [math]::Round($totalWs, 2)
        PassCpu     = ($avgCpu -le 0.9)
        PassRam     = ($avgPrivWs -le 5.0)
    }
    Write-Host ("{0,-24} | CPU: {1,6:N3}% | PrivWS: {2,5:N2} MB (max {3,5:N2}) | PrivBytes: {4,5:N2} MB | TotalWS: {5,5:N2} MB | CPU:{6} RAM:{7}" -f $row.Mode, $row.AvgCpuPct, $row.AvgPrivWsMB, $row.MaxPrivWsMB, $row.PrivBytesMB, $row.TotalWsMB, $row.PassCpu, $row.PassRam)
    return $row
}

$exeInfo = Get-Item $ExePath
Write-Host ("Binary: {0} ({1:N0} KB) | Logical CPUs: {2}" -f $exeInfo.Name, ($exeInfo.Length / 1KB), $logicalCpus)
Write-Host ("Warmup: {0}s | Sample window: {1}s per mode" -f $WarmupSec, $SampleSec)
Write-Host ("-" * 118)

$results = @()
$results += Measure-Mode -Name "Tray Only" -ArgsList @("--minimized")
$results += Measure-Mode -Name "Active Window" -ArgsList @()
$results += Measure-Mode -Name "Tray + HUD + Xhair" -ArgsList @("--minimized", "--overlay", "--crosshair")
$results += Measure-Mode -Name "Window + HUD + Xhair" -ArgsList @("--overlay", "--crosshair")

if ($FailOnRegression) {
    $failed = $results | Where-Object { -not $_ -or -not $_.PassCpu -or -not $_.PassRam }
    if ($failed.Count -gt 0) {
        Write-Error "Footprint regression gate failed!"
        exit 1
    }
    Write-Host "Footprint regression gate PASSED (all modes <= 0.9% CPU & <= 5.0 MB PrivWS)."
}
