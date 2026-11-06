[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)]
  [string]$InstallerPath,
  [switch]$Native
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$sevenZipCommand = Get-Command 7z.exe -ErrorAction SilentlyContinue
$sevenZip = if ($null -ne $sevenZipCommand) { $sevenZipCommand.Source } else { $null }
if ([string]::IsNullOrWhiteSpace($sevenZip)) {
  $repositoryRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
  $sevenZip = @(
    (Join-Path $env:ProgramFiles "7-Zip\7z.exe"),
    (Join-Path ${env:ProgramFiles(x86)} "7-Zip\7z.exe"),
    (Join-Path $repositoryRoot "src-tauri\.win7\7zip-full\7z.exe")
  ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
}
if ([string]::IsNullOrWhiteSpace($sevenZip)) { throw "7-Zip is required to inspect the Win7 NSIS installer." }
if (!(Test-Path -LiteralPath $InstallerPath -PathType Leaf)) {
  throw "Win7 installer does not exist: $InstallerPath"
}
$listing = (& $sevenZip l $InstallerPath 2>&1 | Out-String)
if ($LASTEXITCODE -ne 0) { throw "7-Zip failed while inspecting $InstallerPath" }
if ($Native) {
  if ($listing -notmatch 'goldprice\.exe' -or $listing -match '(?i)webview2|msedgewebview|\.asar') {
    throw 'Native installer must contain goldprice.exe and no browser runtime'
  }
  Write-Host "Native installer contains no WebView runtime: $InstallerPath"
  return
}
if ($listing -notmatch "webview2-fixed-runtime.*msedgewebview2\.exe") {
  throw "Win7 installer does not contain the WebView2 fixed runtime."
}
foreach ($required in @('goldprice.exe', 'msedge.dll', 'msedge_elf.dll', 'icudtl.dat', 'v8_context_snapshot.bin',
  'resources.pak', 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll', 'LICENSE.txt', 'THIRD_PARTY_NOTICES.txt')) {
  if ($listing -notmatch [regex]::Escape($required)) { throw "Win7 installer is missing $required" }
}
Write-Host "Win7 installer contains the WebView2 fixed runtime: $InstallerPath"
