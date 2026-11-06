[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$Executable,
  [Parameter(Mandatory = $true)][string]$DataDirectory,
  [int]$Seconds = 60,
  [int]$MemoryLimitMB = 768,
  [int]$CoreCpuLimitPercent = 180,
  [string]$ReportPath = 'src-tauri/target/resource-sample.csv'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($Seconds -lt 5 -or $Seconds -gt 600) { throw 'Use a sampling duration between 5 and 600 seconds' }
$executablePath = (Resolve-Path -LiteralPath $Executable).Path
$reportFullPath = [IO.Path]::GetFullPath($ReportPath)
New-Item -ItemType Directory -Force -Path (Split-Path $reportFullPath) | Out-Null
$previousDataDirectory = $env:GOLDPRICE_DATA_DIR
$previousWebviewDirectory = $env:WEBVIEW2_USER_DATA_FOLDER
$env:GOLDPRICE_DATA_DIR = [IO.Path]::GetFullPath($DataDirectory)
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $env:GOLDPRICE_DATA_DIR 'webview-resource-qa'
$client = $null
$samples = @()
$ownedProcesses = New-Object 'System.Collections.Generic.HashSet[int]'
$previousCpu = 0.0
$previousTime = [DateTime]::UtcNow
$highCpuSamples = 0
$started = [DateTime]::UtcNow
try {
  $client = Start-Process -FilePath $executablePath -WindowStyle Hidden -PassThru
  [void]$ownedProcesses.Add($client.Id)
  for ($second = 0; $second -lt $Seconds; $second++) {
    if (([DateTime]::UtcNow - $started).TotalSeconds -ge $Seconds) { break }
    Start-Sleep -Seconds 1
    # Track the launched process tree, including Chromium children in legacy builds.
    $tree = if (Get-Command Get-CimInstance -ErrorAction SilentlyContinue) {
      @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId | Select-Object ProcessId, ParentProcessId)
    } else {
      @(Get-WmiObject Win32_Process -Property ProcessId, ParentProcessId | Select-Object ProcessId, ParentProcessId)
    }
    do {
      $added = $false
      foreach ($entry in $tree) {
        if ($ownedProcesses.Contains([int]$entry.ParentProcessId)) {
          if ($ownedProcesses.Add([int]$entry.ProcessId)) { $added = $true }
        }
      }
    } while ($added)
    $processes = @(Get-Process -Id @($ownedProcesses) -ErrorAction SilentlyContinue)
    if (!$processes.Count) { throw 'Client exited during resource sampling' }
    $now = [DateTime]::UtcNow
    $cpu = ($processes | Measure-Object CPU -Sum).Sum
    $corePercent = [Math]::Max(0, ($cpu - $previousCpu) / ($now - $previousTime).TotalSeconds * 100)
    $percent = $corePercent / [Environment]::ProcessorCount
    $privateMB = ($processes | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB
    $workingMB = ($processes | Measure-Object WorkingSet64 -Sum).Sum / 1MB
    $shells = @($processes | Where-Object { $_.ProcessName -match '^(cmd|powershell|pwsh|conhost|OpenConsole|WindowsTerminal)$' })
    $samples += New-Object PSObject -Property @{ ElapsedSeconds = [Math]::Round(($now - $started).TotalSeconds, 2); CpuPercent = [Math]::Round($percent, 2); CoreCpuPercent = [Math]::Round($corePercent, 2); PrivateMB = [Math]::Round($privateMB, 2); WorkingSetMB = [Math]::Round($workingMB, 2); Processes = $processes.Count; ShellProcesses = $shells.Count; Threads = ($processes | ForEach-Object { $_.Threads.Count } | Measure-Object -Sum).Sum }
    $previousCpu = $cpu
    $previousTime = $now
    if ($corePercent -ge $CoreCpuLimitPercent) { $highCpuSamples++ } else { $highCpuSamples = 0 }
    if ($privateMB -gt $MemoryLimitMB -or $highCpuSamples -ge 5) { throw 'Resource safety threshold exceeded; stopping sampled process tree' }
  }
} finally {
  $samples | Export-Csv -LiteralPath $reportFullPath -NoTypeInformation -Encoding UTF8
  if ($null -ne $client) {
    Get-Process -Id @($ownedProcesses) -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
  }
  $env:GOLDPRICE_DATA_DIR = $previousDataDirectory
  $env:WEBVIEW2_USER_DATA_FOLDER = $previousWebviewDirectory
}
Write-Output $reportFullPath
