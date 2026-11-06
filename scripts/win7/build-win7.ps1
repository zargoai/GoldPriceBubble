[CmdletBinding()]
param(
  [switch]$SkipToolchainInstall,
  [switch]$SkipRuntimePreparation,
  [switch]$SkipFrontendBuild,
  [switch]$SkipBundle,
  [switch]$SignUpdater,
  [switch]$SkipCompile,
  [string]$Notes = "Win7 compatibility update",
  [string]$DownloadBaseUrl = $env:GOLDPRICE_DOWNLOAD_BASE_URL
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
if ($SignUpdater -and ([string]::IsNullOrWhiteSpace($DownloadBaseUrl) -or !$DownloadBaseUrl.StartsWith('https://'))) {
  throw 'Set GOLDPRICE_DOWNLOAD_BASE_URL to your own HTTPS artifact directory before signing.'
}

$repositoryRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$tauriRoot = Join-Path $repositoryRoot "src-tauri"
$win7ConfigPath = Join-Path $tauriRoot "tauri.win7.conf.json"
$target = "x86_64-win7-windows-msvc"
$tauriTarget = "x86_64-pc-windows-msvc"
$toolchain = "nightly-2026-07-22"
$patchedCrate = Join-Path $tauriRoot ".win7\vendor\webview2-com-sys"
$win7LockPath = Join-Path $tauriRoot ".win7\Cargo.lock"
$patchConfig = Join-Path $tauriRoot ".win7\patches.toml"
$tauriCli = Join-Path $repositoryRoot "node_modules\.bin\tauri.cmd"

Push-Location $repositoryRoot
try {
  if (!$SkipToolchainInstall) {
    & rustup toolchain install $toolchain --profile minimal --component rust-src
    if ($LASTEXITCODE -ne 0) { throw "Failed to install Rust toolchain $toolchain." }
  }

  if (!$SkipRuntimePreparation) {
    & (Join-Path $PSScriptRoot "prepare-webview2-runtime.ps1") -RepositoryRoot $repositoryRoot
    & (Join-Path $PSScriptRoot "prepare-webview2-loader.ps1") -RepositoryRoot $repositoryRoot
  }
  if (!(Test-Path -LiteralPath (Join-Path $tauriRoot "webview2-fixed-runtime\msedgewebview2.exe") -PathType Leaf)) {
    throw "WebView2 109 fixed runtime has not been prepared."
  }
  $runtimeVersion = (Get-Item -LiteralPath (Join-Path $tauriRoot "webview2-fixed-runtime\msedgewebview2.exe")).VersionInfo.FileVersion
  if ($runtimeVersion -notmatch '^109\.') {
    throw "Windows 7 requires WebView2 109; found runtime $runtimeVersion."
  }
  $signature = Get-AuthenticodeSignature -LiteralPath (Join-Path $tauriRoot "webview2-fixed-runtime\msedgewebview2.exe")
  if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'Microsoft Corporation') {
    throw "WebView2 109 runtime signature validation failed."
  }
  if (!(Test-Path -LiteralPath (Join-Path $patchedCrate "x64\WebView2LoaderStatic.lib") -PathType Leaf)) {
    throw "Win7-compatible WebView2 loader has not been prepared."
  }
  $loaderHash = (Get-FileHash -LiteralPath (Join-Path $patchedCrate "x64\WebView2LoaderStatic.lib") -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($loaderHash -ne "1d8977604839607a0d1563a305862ca31412469dbd88d7652bf42dcbef1dbaef") {
    throw "Win7-compatible WebView2 loader SHA256 mismatch. Prepare the legacy loader again."
  }
  & python (Join-Path $PSScriptRoot "prepare-compat.py")
  if ($LASTEXITCODE -ne 0) { throw "Unable to prepare isolated Win7 dependencies." }
  if (!(Test-Path -LiteralPath $tauriCli -PathType Leaf)) {
    throw "Tauri CLI is missing. Run npm install first."
  }

  Copy-Item -LiteralPath (Join-Path $tauriRoot "Cargo.lock") -Destination $win7LockPath -Force
  $previousRustFlags = $env:RUSTFLAGS
  $previousEncodedRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
  $previousTauriConfig = $env:TAURI_CONFIG
  $previousRustupToolchain = $env:RUSTUP_TOOLCHAIN
  $previousSigningKey = $env:TAURI_SIGNING_PRIVATE_KEY
  $previousSigningPassword = $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD
  try {
    $buildConfig = Get-Content -LiteralPath $win7ConfigPath -Raw | ConvertFrom-Json
    if ($SignUpdater) {
      $signingKey = $env:TAURI_SIGNING_PRIVATE_KEY
      if ([string]::IsNullOrWhiteSpace($signingKey)) { $signingKey = $env:TAURI_PRIVATE_KEY }
      if ([string]::IsNullOrWhiteSpace($signingKey)) { $signingKey = Join-Path $env:USERPROFILE '.tauri/goldprice-updater.key' }
      if (Test-Path -LiteralPath $signingKey -PathType Leaf -ErrorAction SilentlyContinue) {
        $signingKey = Get-Content -LiteralPath $signingKey -Raw
      }
      if ([string]::IsNullOrWhiteSpace($signingKey)) { throw 'Updater signing key is required.' }
      $env:TAURI_SIGNING_PRIVATE_KEY = $signingKey
      if ($null -eq $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) { $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $env:TAURI_KEY_PASSWORD }
      $buildConfig.bundle.createUpdaterArtifacts = 'v1Compatible'
    }
    $env:RUSTFLAGS = $null
    $env:CARGO_ENCODED_RUSTFLAGS = @(
      "-C",
      "target-feature=+crt-static",
      "--cfg",
      "windows_slim_errors",
      "-C",
      "link-arg=/NODEFAULTLIB:ucrt.lib",
      "-C",
      "link-arg=libucrt.lib"
    ) -join [char]31
    $env:TAURI_CONFIG = $buildConfig | ConvertTo-Json -Depth 20 -Compress
    $env:RUSTUP_TOOLCHAIN = $toolchain
    if (!$SkipFrontendBuild) {
      & npm.cmd run frontend:build
      if ($LASTEXITCODE -ne 0) { throw "Win7 frontend build failed." }
    }
    if (!$SkipCompile) {
    & cargo build --manifest-path (Join-Path $tauriRoot "Cargo.toml") --release --target $target `
      -Z build-std=std,panic_abort `
      --config $patchConfig
    if ($LASTEXITCODE -ne 0) { throw "Win7 Tauri build failed." }

    }

    $binaryPath = Join-Path $tauriRoot "target\$target\release\goldprice.exe"
    $reportPath = Join-Path $tauriRoot "target\$target\release\win7-pe-imports.txt"
    & (Join-Path $PSScriptRoot "assert-pe-compat.ps1") -BinaryPath $binaryPath -ReportPath $reportPath

    if (!$SkipBundle) {
      $declaredDirectory = Join-Path $tauriRoot "target\$tauriTarget\release"
      New-Item -ItemType Directory -Force -Path $declaredDirectory | Out-Null
      Copy-Item -LiteralPath $binaryPath -Destination (Join-Path $declaredDirectory "goldprice.exe") -Force
      $bundleConfigPath = Join-Path $tauriRoot '.win7/bundle-config.json'
      [IO.File]::WriteAllText($bundleConfigPath, $env:TAURI_CONFIG, [Text.UTF8Encoding]::new($false))
      & $tauriCli bundle --target $tauriTarget --bundles nsis --config $bundleConfigPath
      if ($LASTEXITCODE -ne 0) { throw "Win7 installer bundling failed." }
      $bundleDirectory = Join-Path $tauriRoot "target\$tauriTarget\release\bundle\nsis"
      $version = (Get-Content -LiteralPath (Join-Path $repositoryRoot "package.json") -Raw | ConvertFrom-Json).version
      $installer = Get-Item -LiteralPath (Join-Path $bundleDirectory "GoldPrice_${version}_x64-setup.exe")
      & (Join-Path $PSScriptRoot "assert-installer-content.ps1") -InstallerPath $installer.FullName

      $artifactDirectory = Join-Path $repositoryRoot "win7-artifacts"
      New-Item -ItemType Directory -Force -Path $artifactDirectory | Out-Null
      $artifactPath = Join-Path $artifactDirectory "GoldPrice_${version}_win7_x64-setup.exe"
      Move-Item -LiteralPath $installer.FullName -Destination $artifactPath -Force
      Copy-Item -LiteralPath $reportPath -Destination (Join-Path $artifactDirectory "win7-pe-imports.txt") -Force
      $hash = (Get-FileHash -LiteralPath $artifactPath -Algorithm SHA256).Hash.ToLowerInvariant()
      Set-Content -LiteralPath "$artifactPath.sha256" -Value "$hash  $([IO.Path]::GetFileName($artifactPath))" -Encoding ascii
      if ($SignUpdater) {
        $zipName = "GoldPrice_${version}_win7_x64-setup.nsis.zip"
        $zipPath = Join-Path $artifactDirectory $zipName
        Copy-Item -LiteralPath (Join-Path $bundleDirectory "GoldPrice_${version}_x64-setup.nsis.zip") -Destination $zipPath -Force
        Copy-Item -LiteralPath (Join-Path $bundleDirectory "GoldPrice_${version}_x64-setup.nsis.zip.sig") -Destination "$zipPath.sig" -Force
        $signatureText = (Get-Content -LiteralPath "$zipPath.sig" -Raw).Trim()
        $latest = [ordered]@{
          version = $version
          notes = $Notes
          pub_date = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
          platforms = @{ 'windows-win7-x86_64' = @{
            url = "$($DownloadBaseUrl.TrimEnd('/'))/$zipName"
            signature = $signatureText
          } }
        }
        $latest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $artifactDirectory 'latest-win7.json') -Encoding utf8
        Write-Host "Win7 signed updater package: $zipPath"
        Write-Host 'Upload artifacts first, then publish latest-win7.json as updates/win7/stable/latest.json.'
      }
      Write-Host "Win7 installer: $artifactPath"
    }
  }
  finally {
    Copy-Item -LiteralPath $win7LockPath -Destination (Join-Path $tauriRoot "Cargo.lock") -Force
    $env:RUSTFLAGS = $previousRustFlags
    $env:CARGO_ENCODED_RUSTFLAGS = $previousEncodedRustFlags
    $env:TAURI_CONFIG = $previousTauriConfig
    $env:RUSTUP_TOOLCHAIN = $previousRustupToolchain
    $env:TAURI_SIGNING_PRIVATE_KEY = $previousSigningKey
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = $previousSigningPassword
  }
}
finally {
  Pop-Location
}
